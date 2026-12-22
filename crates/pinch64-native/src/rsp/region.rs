// SPDX-License-Identifier: GPL-3.0-or-later

//! Compiles RSP blocks with their control flow into one function. The caller
//! describes its context by offsets and decides what a block contains. The
//! function counts words, not clocks, and leaves whenever the budget is short
//! or a word needs the caller.

use super::vectors::Vectors;
use super::{
    Allocation, CompileError, Control, Emitter, Frame, Operand, Operation, REGISTERS, finish_code,
    host_module,
};
use cranelift_codegen::ir::{
    AbiParam, BlockArg, InstBuilder, MemFlagsData, StackSlotData, StackSlotKind, Type, Value,
    condcodes::IntCC, types,
};
use cranelift_frontend::{FunctionBuilder, FunctionBuilderContext, Switch, Variable};
use cranelift_module::Module;
use std::collections::BTreeMap;
use std::mem::{offset_of, size_of};

/// One word's effect, or a part of it.
#[derive(Clone, Copy, Debug)]
pub enum Action {
    Operation(Operation),
    /// Copy a system register of the context, or leave at this word if its
    /// bit in the known mask is clear.
    ReadSystem {
        output: u8,
        index: u8,
    },
    /// Replace a vector control register.
    WriteControl {
        input: u8,
        destination: Control,
    },
    /// Run the word with the helper, which may read scalar register `base`
    /// and change only vectors, the accumulator, the divider and DMEM.
    Helper {
        word: u32,
        base: u8,
    },
}

#[derive(Clone, Debug)]
pub struct Word {
    pub pc: u16,
    pub actions: Vec<Action>,
}

/// How a block goes on after its words.
#[derive(Clone, Copy, Debug)]
pub enum End {
    Goto(u16),
    /// By the last decision. The last word is the delay slot.
    Branch {
        taken: u16,
        otherwise: u16,
    },
    /// The last word is the delay slot.
    Jump(u16),
    /// To the last register target. The last word is the delay slot.
    Register,
    /// The caller runs the word here.
    Leave(u16),
}

#[derive(Clone, Debug)]
pub struct Block {
    pub words: Vec<Word>,
    /// What the block costs when it runs to its end.
    pub count: u32,
    pub end: End,
}

/// Byte offsets into the caller's context.
#[derive(Clone, Copy, Debug)]
pub struct Layout {
    /// Carry, not-equal, compare, clip and extension flags, each eight u16
    /// lanes of 0 or 0xffff.
    pub flags: [i32; 5],
    /// Remaining words, i64. The rest are u32.
    pub left: i32,
    pub pc: i32,
    /// Set when leaving at a delay slot, with whether the branch was taken
    /// and where it goes on.
    pub slot: i32,
    pub taken: i32,
    pub resume: i32,
    /// One bit for each valid entry of `system`.
    pub known: i32,
    pub system: i32,
}

/// Results of a region.
#[derive(Clone, Copy, Debug)]
#[repr(i32)]
pub enum Exit {
    /// The caller must run the word at the PC.
    Step = 1,
    /// Go on at the PC.
    Next = 2,
    /// Too few words are left for the block at the PC.
    Short = 3,
}

/// `helper(context, memory, registers, vectors, accumulator, word)`.
pub type Helper =
    unsafe extern "C" fn(*mut u8, *mut u8, *mut u32, *mut [u16; 8], *mut [u16; 8], u32) -> i32;

pub struct CompiledRegion {
    _allocation: Allocation,
    address: *const u8,
    code_bytes: usize,
}

// SAFETY: the code has no state of its own, and its module is only dropped.
unsafe impl Send for CompiledRegion {}

struct Lowering<'a> {
    emitter: Emitter<'a>,
    layout: Layout,
    context: Value,
    memory: Value,
    registers: Value,
    vectors: Value,
    accumulator: Value,
    frame: Value,
    pointer: Type,
    left: Variable,
    taken: Variable,
    jump: Variable,
    exit: cranelift_codegen::ir::Block,
    helper: cranelift_codegen::ir::SigRef,
    helper_address: i64,
}

const TRUSTED: MemFlagsData = MemFlagsData::trusted();

fn unaligned() -> MemFlagsData {
    MemFlagsData::new().with_notrap()
}

impl Lowering<'_> {
    fn load(&mut self, offset: i32) -> Value {
        self.emitter
            .builder
            .ins()
            .load(types::I32, TRUSTED, self.context, offset)
    }

    fn store(&mut self, value: Value, offset: i32) {
        self.emitter
            .builder
            .ins()
            .store(TRUSTED, value, self.context, offset);
    }

    fn word(&mut self, value: u32) -> Value {
        self.emitter
            .builder
            .ins()
            .iconst(types::I32, i64::from(value))
    }

    fn leave(&mut self, pc: Value, why: Exit) {
        let why = self.word(why as u32);
        self.emitter
            .builder
            .ins()
            .jump(self.exit, &[BlockArg::from(pc), why.into()]);
    }

    /// Leave before a word whose system register is not known.
    fn check_known(
        &mut self,
        vectors: &Vectors,
        index: u8,
        pc: u16,
        uncounted: u32,
        slot: Option<End>,
    ) {
        let known = self.load(self.layout.known);
        let builder = &mut self.emitter.builder;
        let known = builder.ins().band_imm_u(known, 1 << index);
        let (stay, go) = (builder.create_block(), builder.create_block());
        builder.set_cold_block(go);
        builder.ins().brif(known, stay, &[], go, &[]);
        builder.switch_to_block(go);
        vectors.clone().flush(builder);
        let left = builder.use_var(self.left);
        let left = builder.ins().iadd_imm_s(left, i64::from(uncounted));
        builder.def_var(self.left, left);
        if let Some(end) = slot {
            let one = self.word(1);
            let (taken, resume) = match end {
                End::Branch { taken, otherwise } => {
                    let decision = self.emitter.builder.use_var(self.taken);
                    let (yes, no) = (self.word(taken.into()), self.word(otherwise.into()));
                    let resume = self.emitter.builder.ins().select(decision, yes, no);
                    (decision, resume)
                }
                End::Jump(target) => (one, self.word(target.into())),
                End::Register => (one, self.target()),
                End::Goto(_) | End::Leave(_) => unreachable!("no delay slot"),
            };
            self.store(one, self.layout.slot);
            self.store(taken, self.layout.taken);
            self.store(resume, self.layout.resume);
        }
        let pc = self.word(pc.into());
        self.leave(pc, Exit::Step);
        self.emitter.builder.switch_to_block(stay);
    }

    fn target(&mut self) -> Value {
        let target = self.emitter.builder.use_var(self.jump);
        self.emitter.builder.ins().band_imm_u(target, 0xffc)
    }

    fn operation(&mut self, vectors: &mut Vectors, operation: Operation) {
        let (emitter, frame) = (&mut self.emitter, self.frame);
        match operation {
            Operation::Decide {
                condition,
                left,
                right,
            } => {
                let decision = emitter.decide(condition, left, right);
                emitter.builder.def_var(self.taken, decision);
            }
            Operation::Target { register } => {
                let value = emitter.register(register);
                emitter.builder.def_var(self.jump, value);
            }
            Operation::ReadControl { output, source } => {
                let value = vectors.read_control(&mut emitter.builder, frame, source);
                emitter.write(output, value);
            }
            Operation::Transfer(op) => emitter.vector_transfer(vectors, frame, op),
            Operation::Vector(op) => vectors.emit(&mut emitter.builder, frame, op),
            Operation::ReadVector { output, source } => {
                let value = vectors.read_scalar(&mut emitter.builder, frame, source);
                emitter.write(output, value);
            }
            Operation::WriteVector { input, destination } => {
                let value = emitter.register(input);
                vectors.write_scalar(&mut emitter.builder, frame, destination, value);
            }
            _ => emitter.operation(operation),
        }
    }

    fn action(&mut self, vectors: &mut Vectors, action: Action) {
        match action {
            Action::Operation(operation) => self.operation(vectors, operation),
            Action::ReadSystem { output, index } => {
                let value = self.load(self.layout.system + 4 * i32::from(index));
                self.emitter.write(output, value);
            }
            Action::WriteControl { input, destination } => {
                let value = self.emitter.register(input);
                let builder = &mut self.emitter.builder;
                vectors.flush(builder);
                *vectors = Vectors::default();
                let (kind, offset) = match destination {
                    Control::Vco => (types::I16, offset_of!(Frame<()>, vco)),
                    Control::Vcc => (types::I16, offset_of!(Frame<()>, vcc)),
                    Control::Vce => (types::I8, offset_of!(Frame<()>, vce)),
                };
                let value = builder.ins().ireduce(kind, value);
                let address = builder
                    .ins()
                    .load(self.pointer, TRUSTED, self.frame, offset as i32);
                builder.ins().store(TRUSTED, value, address, 0);
            }
            Action::Helper { word, base } => {
                let value = self.emitter.register(base);
                let word = self.word(word);
                let builder = &mut self.emitter.builder;
                vectors.flush(builder);
                if base != 0 {
                    builder
                        .ins()
                        .store(TRUSTED, value, self.registers, 4 * i32::from(base));
                }
                let address = builder.ins().iconst(self.pointer, self.helper_address);
                builder.ins().call_indirect(
                    self.helper,
                    address,
                    &[
                        self.context,
                        self.memory,
                        self.registers,
                        self.vectors,
                        self.accumulator,
                        word,
                    ],
                );
            }
        }
    }

    fn block(
        &mut self,
        pc: u16,
        block: &Block,
        labels: &BTreeMap<u16, cranelift_codegen::ir::Block>,
    ) {
        if block.count != 0 {
            let count = i64::from(block.count);
            let builder = &mut self.emitter.builder;
            let left = builder.use_var(self.left);
            let enough = builder
                .ins()
                .icmp_imm_s(IntCC::SignedGreaterThanOrEqual, left, count);
            let (run, short) = (builder.create_block(), builder.create_block());
            builder.set_cold_block(short);
            builder.ins().brif(enough, run, &[], short, &[]);
            builder.switch_to_block(short);
            let here = self.word(pc.into());
            self.leave(here, Exit::Short);
            let builder = &mut self.emitter.builder;
            builder.switch_to_block(run);
            let left = builder.ins().iadd_imm_s(left, -count);
            builder.def_var(self.left, left);
        }
        let mut vectors = Vectors::default();
        let last = block.words.len().wrapping_sub(1);
        for (index, word) in block.words.iter().enumerate() {
            let slot = (index == last
                && matches!(block.end, End::Branch { .. } | End::Jump(_) | End::Register))
            .then_some(block.end);
            for &action in &word.actions {
                if let Action::ReadSystem { index: system, .. } = action {
                    let uncounted = block.count - index as u32;
                    self.check_known(&vectors, system, word.pc, uncounted, slot);
                }
                self.action(&mut vectors, action);
            }
        }
        vectors.flush(&mut self.emitter.builder);
        match block.end {
            End::Goto(pc) | End::Jump(pc) => {
                self.emitter.builder.ins().jump(labels[&pc], &[]);
            }
            End::Branch { taken, otherwise } => {
                let decision = self.emitter.builder.use_var(self.taken);
                self.emitter.builder.ins().brif(
                    decision,
                    labels[&taken],
                    &[],
                    labels[&otherwise],
                    &[],
                );
            }
            End::Register => {
                let target = self.target();
                self.leave(target, Exit::Next);
            }
            End::Leave(pc) => {
                let pc = self.word(pc.into());
                self.leave(pc, Exit::Step);
            }
        }
    }
}

/// Scalar registers that an action reads and writes.
fn scalars(action: Action) -> ([u8; 2], u8) {
    let register = |operand| match operand {
        Operand::Register(register) => register,
        Operand::Immediate(_) => 0,
    };
    match action {
        Action::Operation(operation) => match operation {
            Operation::Alu {
                output,
                left,
                right,
                ..
            } => ([register(left), register(right)], output),
            Operation::Load { output, base, .. } => ([base, 0], output),
            Operation::Store { source, base, .. } => ([source, base], 0),
            Operation::Decide { left, right, .. } => ([left, right], 0),
            Operation::Target { register } => ([register, 0], 0),
            Operation::Transfer(op) => ([op.base, 0], 0),
            Operation::Vector(_) => ([0; 2], 0),
            Operation::WriteVector { input, .. } => ([input, 0], 0),
            Operation::ReadStatus { output }
            | Operation::ReadControl { output, .. }
            | Operation::ReadVector { output, .. } => ([0; 2], output),
            Operation::Call { input, output, .. } => ([input, 0], output),
        },
        Action::ReadSystem { output, .. } => ([0; 2], output),
        Action::WriteControl { input, .. } => ([input, 0], 0),
        Action::Helper { base, .. } => ([base, 0], 0),
    }
}

impl CompiledRegion {
    /// Compile `blocks`, each named by its first PC, to be entered at any of
    /// `entries`. Every goto and branch must name a block.
    pub fn compile(
        entries: &[u16],
        blocks: &BTreeMap<u16, Block>,
        layout: Layout,
        helper: Helper,
    ) -> Result<Self, CompileError> {
        let mut allocation = host_module()?;
        let module = allocation.0.as_mut().expect("new module");
        let pointer = module.target_config().pointer_type();
        let mut signature = module.make_signature();
        signature.params.extend([AbiParam::new(pointer); 5]);
        signature.returns.push(AbiParam::new(types::I32));
        let mut helper_signature = signature.clone();
        helper_signature.params.push(AbiParam::new(types::I32));
        let id = module
            .declare_anonymous_function(&signature)
            .map_err(|error| error.to_string())?;
        let mut context = module.make_context();
        context.func.signature = signature;
        let mut frontend = FunctionBuilderContext::new();
        let mut builder = FunctionBuilder::new(&mut context.func, &mut frontend);

        let (mut reads, mut writes) = ([false; REGISTERS], [false; REGISTERS]);
        for word in blocks.values().flat_map(|block| &block.words) {
            for &action in &word.actions {
                if matches!(
                    action,
                    Action::Operation(Operation::Call { .. } | Operation::ReadStatus { .. })
                ) {
                    return Err("a region has no host calls".to_owned().into());
                }
                let (inputs, output) = scalars(action);
                for input in inputs {
                    reads[usize::from(input)] = true;
                }
                writes[usize::from(output)] = true;
            }
        }
        writes[0] = false;

        let entry = builder.create_block();
        builder.append_block_params_for_function_params(entry);
        builder.switch_to_block(entry);
        let [state, memory, registers, vectors, accumulator]: [Value; 5] =
            builder.block_params(entry).try_into().expect("signature");
        // The vector lowering finds its banks through a frame. Its packed
        // flags live behind the pointers.
        let slot = builder.create_sized_stack_slot(StackSlotData::new(
            StackSlotKind::ExplicitSlot,
            size_of::<Frame<()>>() as u32 + 8,
            3,
        ));
        let packed = size_of::<Frame<()>>() as i32;
        let frame = builder.ins().stack_addr(pointer, slot, 0);
        for (value, offset) in [
            (memory, offset_of!(Frame<()>, dmem)),
            (vectors, offset_of!(Frame<()>, vectors)),
            (accumulator, offset_of!(Frame<()>, accumulator)),
        ] {
            builder.ins().store(TRUSTED, value, frame, offset as i32);
        }
        for (index, offset) in [
            offset_of!(Frame<()>, vco),
            offset_of!(Frame<()>, vcc),
            offset_of!(Frame<()>, vce),
        ]
        .into_iter()
        .enumerate()
        {
            let address = builder
                .ins()
                .iadd_imm_s(frame, i64::from(packed) + 2 * index as i64);
            builder.ins().store(TRUSTED, address, frame, offset as i32);
        }
        for (index, pair) in [[0, 1], [2, 3], [4, 4]].into_iter().enumerate() {
            let masks = pair.map(|flag: usize| {
                builder
                    .ins()
                    .load(types::I16X8, unaligned(), state, layout.flags[flag])
            });
            let bits = super::vectors::pack_flags(&mut builder, masks);
            builder
                .ins()
                .store(TRUSTED, bits, frame, packed + 2 * index as i32);
        }
        let dmem = builder.declare_var(pointer);
        builder.def_var(dmem, memory);
        let variables: [Variable; REGISTERS] = std::array::from_fn(|index| {
            let variable = builder.declare_var(types::I32);
            let value = if index != 0 && (reads[index] || writes[index]) {
                builder
                    .ins()
                    .load(types::I32, TRUSTED, registers, 4 * index as i32)
            } else {
                builder.ins().iconst(types::I32, 0)
            };
            builder.def_var(variable, value);
            variable
        });
        let left = builder.declare_var(types::I64);
        let value = builder.ins().load(types::I64, TRUSTED, state, layout.left);
        builder.def_var(left, value);
        let zero = builder.ins().iconst(types::I32, 0);
        let (taken, jump) = (
            builder.declare_var(types::I32),
            builder.declare_var(types::I32),
        );
        builder.def_var(taken, zero);
        builder.def_var(jump, zero);
        let labels: BTreeMap<_, _> = blocks
            .keys()
            .map(|&pc| (pc, builder.create_block()))
            .collect();
        let exit = builder.create_block();
        builder.append_block_param(exit, types::I32);
        builder.append_block_param(exit, types::I32);
        let mut switch = Switch::new();
        for pc in entries {
            switch.set_entry(u128::from(*pc), labels[pc]);
        }
        let pc = builder.ins().load(types::I32, TRUSTED, state, layout.pc);
        let why = builder.ins().iconst(types::I32, Exit::Step as i64);
        let unknown = builder.create_block();
        builder.set_cold_block(unknown);
        switch.emit(&mut builder, pc, unknown);
        builder.switch_to_block(unknown);
        builder.ins().jump(exit, &[pc.into(), why.into()]);

        let helper_signature = builder.import_signature(helper_signature);
        let mut lowering = Lowering {
            emitter: Emitter {
                builder,
                variables,
                dmem,
                pointer_type: pointer,
            },
            layout,
            context: state,
            memory,
            registers,
            vectors,
            accumulator,
            frame,
            pointer,
            left,
            taken,
            jump,
            exit,
            helper: helper_signature,
            helper_address: helper as usize as i64,
        };
        for (&pc, block) in blocks {
            lowering.emitter.builder.switch_to_block(labels[&pc]);
            lowering.block(pc, block, &labels);
        }

        let mut builder = lowering.emitter.builder;
        builder.switch_to_block(exit);
        let [pc, why]: [Value; 2] = builder.block_params(exit).try_into().expect("two");
        builder.ins().store(TRUSTED, pc, state, layout.pc);
        let value = builder.use_var(left);
        builder.ins().store(TRUSTED, value, state, layout.left);
        for (index, variable) in variables.into_iter().enumerate() {
            if writes[index] {
                let value = builder.use_var(variable);
                builder
                    .ins()
                    .store(TRUSTED, value, registers, 4 * index as i32);
            }
        }
        for (flag, offset) in layout.flags.into_iter().enumerate() {
            let bits =
                builder
                    .ins()
                    .load(types::I16, TRUSTED, frame, packed + 2 * (flag as i32 / 2));
            let bits = if flag % 2 == 1 {
                builder.ins().ushr_imm_u(bits, 8)
            } else {
                bits
            };
            let mask = super::vectors::lane_mask(&mut builder, bits);
            let mask = builder
                .ins()
                .bitcast(types::I16X8, MemFlagsData::new(), mask);
            builder.ins().store(unaligned(), mask, state, offset);
        }
        builder.ins().return_(&[why]);
        builder.seal_all_blocks();
        builder.finalize(module.target_config());
        let (address, code_bytes) = finish_code(module, id, &mut context)?;
        Ok(Self {
            _allocation: allocation,
            address,
            code_bytes,
        })
    }

    /// `fn(context, memory, registers, vectors, accumulator) -> i32` in the C
    /// ABI. It lives as long as this value, and expects the five pointers to
    /// be valid and disjoint, with 0x1000 bytes of DMEM at `memory`.
    pub fn address(&self) -> *const u8 {
        self.address
    }

    pub fn code_bytes(&self) -> usize {
        self.code_bytes
    }
}
