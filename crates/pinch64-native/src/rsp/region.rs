// SPDX-License-Identifier: GPL-3.0-or-later

//! Compiles RSP blocks with their control flow into one function. The caller
//! describes its context by offsets and decides what a block contains. The
//! function counts words, not clocks, and leaves whenever the budget is short
//! or a word needs the caller.

use super::file::File;
use super::vectors::Vectors;
use super::{
    Allocation, CompileError, Control, Emitter, Frame, Operation, Scalars, finish_code, host_module,
};
use cranelift_codegen::ir::{
    AbiParam, BlockArg, BlockCall, InstBuilder, JumpTableData, MemFlagsData, StackSlotData,
    StackSlotKind, Type, Value, condcodes::IntCC, types,
};
use cranelift_frontend::{FunctionBuilder, FunctionBuilderContext, Variable};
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
    /// The delay slot, if the caller runs that word. `words` end before it.
    pub open_slot: Option<u16>,
}

/// Byte offsets into the caller's context.
#[derive(Clone, Copy, Debug)]
pub struct Layout {
    /// Carry, not-equal, compare, clip and extension flags in turn, each
    /// eight u16 lanes of 0 or 0xffff.
    pub flags: i32,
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
    /// Goes to the PC it is given, inside the region if that can be entered.
    dispatch: cranelift_codegen::ir::Block,
    helper: cranelift_codegen::ir::SigRef,
    helper_address: i64,
}

const TRUSTED: MemFlagsData = MemFlagsData::trusted();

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
        file(&mut self.emitter.scalars).clone().publish(builder);
        let left = builder.use_var(self.left);
        let left = builder.ins().iadd_imm_s(left, i64::from(uncounted));
        builder.def_var(self.left, left);
        if let Some(end) = slot {
            self.enter_slot(end);
        }
        let pc = self.word(pc.into());
        self.leave(pc, Exit::Step);
        self.emitter.builder.switch_to_block(stay);
    }

    /// Tell the caller that the next word is a delay slot, and where `end`
    /// goes from there.
    fn enter_slot(&mut self, end: End) {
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
                *vectors = Vectors::with_wide_flags();
                vectors.write_control(builder, self.frame, destination, value);
            }
            Action::Helper { word, base } => {
                let word = self.word(word);
                let builder = &mut self.emitter.builder;
                vectors.flush(builder);
                if base != 0 {
                    file(&mut self.emitter.scalars).publish(builder);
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
        let mut vectors = Vectors::with_wide_flags();
        let last = block.words.len().wrapping_sub(1);
        for (index, word) in block.words.iter().enumerate() {
            let slot = (index == last
                && block.open_slot.is_none()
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
        file(&mut self.emitter.scalars).leave(&mut self.emitter.builder);
        if let Some(pc) = block.open_slot {
            self.enter_slot(block.end);
            let pc = self.word(pc.into());
            self.leave(pc, Exit::Step);
            return;
        }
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
                let go = self.dispatch;
                self.emitter.builder.ins().jump(go, &[target.into()]);
            }
            End::Leave(pc) => {
                let pc = self.word(pc.into());
                self.leave(pc, Exit::Step);
            }
        }
    }
}

fn file(scalars: &mut Scalars) -> &mut File {
    match scalars {
        Scalars::File(file) => file,
        Scalars::Variables(_) => unreachable!("a region uses the register file"),
    }
}

impl CompiledRegion {
    /// Compile `blocks`, each named by its first PC, to be entered at any of
    /// `entries`, by the caller or a register jump. Every goto and branch must name a block.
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

        for word in blocks.values().flat_map(|block| &block.words) {
            for action in &word.actions {
                if matches!(
                    action,
                    Action::Operation(Operation::Call { .. } | Operation::ReadStatus { .. })
                ) {
                    return Err("a region has no host calls".to_owned().into());
                }
            }
        }

        let entry = builder.create_block();
        builder.append_block_params_for_function_params(entry);
        builder.switch_to_block(entry);
        let [state, memory, registers, vectors, accumulator]: [Value; 5] =
            builder.block_params(entry).try_into().expect("signature");
        // The vector lowering finds its banks through a frame.
        let slot = builder.create_sized_stack_slot(StackSlotData::new(
            StackSlotKind::ExplicitSlot,
            size_of::<Frame<()>>() as u32,
            3,
        ));
        let frame = builder.ins().stack_addr(pointer, slot, 0);
        let flags = [0, 32, 64].map(|at| {
            builder
                .ins()
                .iadd_imm_s(state, i64::from(layout.flags + at))
        });
        for (value, offset) in [
            (memory, offset_of!(Frame<()>, dmem)),
            (vectors, offset_of!(Frame<()>, vectors)),
            (accumulator, offset_of!(Frame<()>, accumulator)),
            (flags[0], offset_of!(Frame<()>, vco)),
            (flags[1], offset_of!(Frame<()>, vcc)),
            (flags[2], offset_of!(Frame<()>, vce)),
        ] {
            builder.ins().store(TRUSTED, value, frame, offset as i32);
        }
        let dmem = builder.declare_var(pointer);
        builder.def_var(dmem, memory);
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
        let dispatch = builder.create_block();
        builder.append_block_param(dispatch, types::I32);
        let pc = builder.ins().load(types::I32, TRUSTED, state, layout.pc);
        builder.ins().jump(dispatch, &[pc.into()]);

        // PCs are multiples of 4 below 4096.
        builder.switch_to_block(dispatch);
        let pc = builder.block_params(dispatch)[0];
        let index = builder.ins().ushr_imm_u(pc, 2);
        let outside = builder.create_block();
        builder.set_cold_block(outside);
        let mut table = vec![
            outside;
            entries
                .iter()
                .max()
                .map_or(0, |last| usize::from(*last) / 4 + 1)
        ];
        for pc in entries {
            table[usize::from(*pc) / 4] = labels[pc];
        }
        let pool = &mut builder.func.dfg.value_lists;
        let table: Vec<_> = table
            .into_iter()
            .map(|block| BlockCall::new(block, [], pool))
            .collect();
        let other = BlockCall::new(outside, [], pool);
        let table = builder.create_jump_table(JumpTableData::new(other, &table));
        builder.ins().br_table(index, table);
        builder.switch_to_block(outside);
        let why = builder.ins().iconst(types::I32, Exit::Next as i64);
        builder.ins().jump(exit, &[pc.into(), why.into()]);

        let helper_signature = builder.import_signature(helper_signature);
        let mut lowering = Lowering {
            emitter: Emitter {
                builder,
                scalars: Scalars::File(File::new(registers)),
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
            dispatch,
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
