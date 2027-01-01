// SPDX-License-Identifier: GPL-3.0-or-later

//! RSP region lowering from #2040 at 35781b48. A single entry runs a
//! whole number of blocks. Return the remaining budget to the caller.
//! Flags use the ordinary compiler's packed banks in the checked C context.

use super::{Action, Block as RegionBlock, Burst, Ctx, End};
use cranelift_codegen::ir::{
    AbiParam, Block, BlockArg, BlockCall, InstBuilder, JumpTableData, MemFlagsData, StackSlotData,
    StackSlotKind, Type, Value, condcodes::IntCC, types,
};
use cranelift_frontend::{FunctionBuilder, FunctionBuilderContext, Variable};
use std::collections::{BTreeMap, BTreeSet};
use std::mem::{offset_of, size_of};
use vectors::Vectors;
pub(super) use vectors::{Comparison, Logic, ProductKind, Vector, VectorOp};

#[path = "file.rs"]
mod file;
use file::File;

// See build/rsp.rs for the exact items shared with pinch64-native.
include!(concat!(env!("OUT_DIR"), "/jit.rs"));
include!(concat!(env!("OUT_DIR"), "/operations.rs"));

struct Emitter<'a> {
    builder: FunctionBuilder<'a>,
    scalars: File,
    dmem: Variable,
    pointer_type: Type,
}

impl Emitter<'_> {
    fn register(&mut self, register: u8) -> Value {
        if register == 0 {
            self.builder.ins().iconst(types::I32, 0)
        } else {
            self.scalars.read(&mut self.builder, register)
        }
    }

    fn write(&mut self, register: u8, value: Value) {
        if register != 0 {
            self.scalars.write(register, value);
        }
    }
}

unsafe extern "C" {
    fn hybrid_rsp_word(
        context: *mut Ctx,
        memory: *mut u8,
        registers: *mut u32,
        vectors: *mut [u16; 8],
        accumulator: *mut [u16; 8],
        word: u32,
    ) -> i32;
}

type Entry =
    unsafe extern "C" fn(*mut Ctx, *mut u8, *mut u32, *mut [u16; 8], *mut [u16; 8], i64) -> i64;

pub(super) struct CompiledRegion {
    _allocation: Allocation,
    entry: Entry,
}

struct Lowering<'a> {
    emitter: Emitter<'a>,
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
    exit: Block,
    /// Goes to the PC it is given, inside the region if that can be entered.
    dispatch: Block,
    helper: cranelift_codegen::ir::SigRef,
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

    fn leave(&mut self, pc: Value) {
        self.emitter
            .builder
            .ins()
            .jump(self.exit, &[BlockArg::from(pc)]);
    }

    /// A system read or a vector helper can refuse. Restore credit for
    /// that word and every later word charged at block entry.
    fn check(&mut self, accepted: Value, pc: u16, uncounted: u32, slot: Option<End>) {
        let builder = &mut self.emitter.builder;
        let (stay, go) = (builder.create_block(), builder.create_block());
        builder.set_cold_block(go);
        builder.ins().brif(accepted, stay, &[], go, &[]);
        builder.switch_to_block(go);
        let left = builder.use_var(self.left);
        let left = builder.ins().iadd_imm_s(left, i64::from(uncounted));
        builder.def_var(self.left, left);
        if let Some(end) = slot {
            self.enter_slot(end);
        }
        let pc = self.word(pc.into());
        self.leave(pc);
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
        self.store(one, offset_of!(Ctx, slot) as i32);
        self.store(taken, offset_of!(Ctx, taken) as i32);
        self.store(resume, offset_of!(Ctx, resume) as i32);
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
            Operation::Transfer(op) => match op.kind {
                TransferKind::Lpv | TransferKind::Luv => {
                    let address = emitter.address(op.base, op.offset);
                    // Each half must fit in DMEM even when the second
                    // starts at zero. Never read through the bank end.
                    let first = emitter.builder.ins().band_imm_u(address, DMEM_MASK & !7);
                    let next = emitter.builder.ins().iadd_imm_s(first, 8);
                    let next = emitter.builder.ins().band_imm_u(next, DMEM_MASK);
                    let halves = [emitter.dmem_address(first), emitter.dmem_address(next)];
                    vectors.packed(&mut emitter.builder, frame, halves, address, op);
                }
                TransferKind::Load(16) | TransferKind::Store(16) | TransferKind::Lrv => {
                    let address = emitter.address(op.base, op.offset);
                    let row = emitter.builder.ins().band_imm_u(address, DMEM_MASK & !15);
                    let dmem = emitter.dmem_address(row);
                    vectors.quad(&mut emitter.builder, frame, dmem, address, op);
                }
                TransferKind::Load(bytes) | TransferKind::Store(bytes) => {
                    vectors.before_transfer(&mut emitter.builder, op.vector, op.is_store());
                    emitter.transfer(frame, op, bytes);
                }
            },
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

    fn action(
        &mut self,
        vectors: &mut Vectors,
        action: Action,
        pc: u16,
        remaining: u32,
        slot: Option<End>,
    ) {
        match action {
            Action::Operation(operation) => self.operation(vectors, operation),
            Action::ReadSystem { output, index } => {
                self.publish(vectors);
                let mask = self.load(offset_of!(Ctx, cop0_known) as i32);
                let known = self.emitter.builder.ins().band_imm_u(mask, 1 << index);
                self.check(known, pc, remaining, slot);
                let value = self.load(offset_of!(Ctx, cop0) as i32 + 4 * i32::from(index));
                self.emitter.write(output, value);
            }
            Action::WriteControl { input, destination } => {
                vectors.flush(&mut self.emitter.builder);
                let input = self.emitter.register(input);
                let (offset, mask) = match destination {
                    Control::Vco => (offset_of!(Ctx, vco), 0xffff),
                    Control::Vcc => (offset_of!(Ctx, vcc), 0xffff),
                    Control::Vce => (offset_of!(Ctx, vce), 0xff),
                };
                let value = self.emitter.builder.ins().band_imm_u(input, mask);
                self.store(value, offset as i32);
            }
            Action::Helper(word) => {
                self.publish(vectors);
                let word = self.word(word);
                let builder = &mut self.emitter.builder;
                let address = builder
                    .ins()
                    .iconst(self.pointer, hybrid_rsp_word as *const () as usize as i64);
                let call = builder.ins().call_indirect(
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
                let accepted = builder.inst_results(call)[0];
                self.check(accepted, pc, remaining, slot);
            }
        }
    }

    fn publish(&mut self, vectors: &mut Vectors) {
        vectors.flush(&mut self.emitter.builder);
        self.emitter.scalars.publish(&mut self.emitter.builder);
    }

    fn block(&mut self, pc: u16, block: &RegionBlock, labels: &BTreeMap<u16, Block>) {
        let count = block.words.len() as u32;
        if count != 0 {
            let builder = &mut self.emitter.builder;
            let left = builder.use_var(self.left);
            let enough =
                builder
                    .ins()
                    .icmp_imm_s(IntCC::SignedGreaterThanOrEqual, left, i64::from(count));
            let (run, short) = (builder.create_block(), builder.create_block());
            builder.set_cold_block(short);
            builder.ins().brif(enough, run, &[], short, &[]);
            builder.switch_to_block(short);
            let here = self.word(pc.into());
            self.leave(here);
            let builder = &mut self.emitter.builder;
            builder.switch_to_block(run);
            let left = builder.ins().iadd_imm_s(left, -i64::from(count));
            builder.def_var(self.left, left);
        }
        let mut vectors = Vectors::default();
        let last = block.words.len().wrapping_sub(1);
        for (index, word) in block.words.iter().enumerate() {
            let slot = (index == last
                && block.open_slot.is_none()
                && matches!(block.end, End::Branch { .. } | End::Jump(_) | End::Register))
            .then_some(block.end);
            for &action in &word.actions {
                self.action(&mut vectors, action, word.pc, count - index as u32, slot);
            }
        }
        vectors.flush(&mut self.emitter.builder);
        self.emitter.scalars.leave(&mut self.emitter.builder);
        if let Some(pc) = block.open_slot {
            self.enter_slot(block.end);
            let pc = self.word(pc.into());
            self.leave(pc);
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
                self.leave(pc);
            }
        }
    }
}

impl CompiledRegion {
    /// Compile `blocks`, each named by its first PC, to be entered at any of
    /// `entries`, by the caller or a register jump. Every goto and branch must name a block.
    pub(super) fn compile(
        entries: &BTreeSet<u16>,
        blocks: &BTreeMap<u16, RegionBlock>,
    ) -> Result<Self, CompileError> {
        let mut allocation = host_module()?;
        let module = allocation.0.as_mut().expect("new module");
        let pointer = module.target_config().pointer_type();
        let mut signature = module.make_signature();
        signature.params.extend([AbiParam::new(pointer); 5]);
        let mut helper_signature = signature.clone();
        signature.params.push(AbiParam::new(types::I64));
        signature.returns.push(AbiParam::new(types::I64));
        helper_signature.returns.push(AbiParam::new(types::I32));
        helper_signature.params.push(AbiParam::new(types::I32));
        let id = module
            .declare_anonymous_function(&signature)
            .map_err(|error| error.to_string())?;
        let mut context = module.make_context();
        context.func.signature = signature;
        let mut frontend = FunctionBuilderContext::new();
        let mut builder = FunctionBuilder::new(&mut context.func, &mut frontend);

        for action in blocks
            .values()
            .flat_map(|b| &b.words)
            .flat_map(|w| &w.actions)
        {
            if let Action::Operation(op) = *action {
                match op {
                    Operation::Call { .. }
                    | Operation::SaveBase(_)
                    | Operation::CallPair { .. }
                    | Operation::ReadStatus { .. } => {
                        return Err("unexpected ordinary RSP host operation".into());
                    }
                    Operation::Vector(v) => v.validate()?,
                    Operation::ReadVector { source, .. } => source.validate()?,
                    Operation::WriteVector { destination, .. } => destination.validate()?,
                    _ => {}
                }
            }
        }

        let entry = builder.create_block();
        builder.append_block_params_for_function_params(entry);
        builder.switch_to_block(entry);
        let [state, memory, registers, vectors, accumulator, budget]: [Value; 6] =
            builder.block_params(entry).try_into().expect("signature");
        // The vector lowering finds its banks through a frame.
        let slot = builder.create_sized_stack_slot(StackSlotData::new(
            StackSlotKind::ExplicitSlot,
            size_of::<Frame<()>>() as u32,
            3,
        ));
        let frame = builder.ins().stack_addr(pointer, slot, 0);
        // On the supported little-endian host, the low halfwords and byte
        // of these u32 fields are the packed banks. Their upper bits start
        // zero and both the helpers and CTC2 preserve that invariant.
        let flags = [
            offset_of!(Ctx, vco),
            offset_of!(Ctx, vcc),
            offset_of!(Ctx, vce),
        ]
        .map(|at| builder.ins().iadd_imm_s(state, at as i64));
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
        builder.def_var(left, budget);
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
        let dispatch = builder.create_block();
        builder.append_block_param(dispatch, types::I32);
        let pc = builder
            .ins()
            .load(types::I32, TRUSTED, state, offset_of!(Ctx, pc) as i32);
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
        builder.ins().jump(exit, &[pc.into()]);

        let helper_signature = builder.import_signature(helper_signature);
        let mut lowering = Lowering {
            emitter: Emitter {
                builder,
                scalars: File::new(registers),
                dmem,
                pointer_type: pointer,
            },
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
        };
        for (&pc, block) in blocks {
            lowering.emitter.builder.switch_to_block(labels[&pc]);
            lowering.block(pc, block, &labels);
        }

        let mut builder = lowering.emitter.builder;
        builder.switch_to_block(exit);
        let pc = builder.block_params(exit)[0];
        builder
            .ins()
            .store(TRUSTED, pc, state, offset_of!(Ctx, pc) as i32);
        let value = builder.use_var(left);
        builder.ins().return_(&[value]);
        builder.seal_all_blocks();
        builder.finalize(module.target_config());
        let (address, _) = finish_code(module, id, &mut context)?;
        // SAFETY: The entry just published has five data pointers, an i64
        // word budget and an i64 result in the native C calling convention.
        // The entry never leaves the owner of this allocation.
        let entry = unsafe { std::mem::transmute::<*const u8, Entry>(address) };
        Ok(Self {
            _allocation: allocation,
            entry,
        })
    }

    pub(super) fn run(&self, b: &mut Burst<'_>, c: &mut Ctx, words: u32) -> u32 {
        // SAFETY: The caller validated the host, C layout, entry state
        // and immutable IMEM image. Five disjoint borrows live throughout
        // this synchronous call. Only decoded operations reach lowering.
        // Scalar and vector indices are bounded, DMEM addresses wrap within
        // the low bank and vector loads require just halfword alignment.
        // Helper calls use these same pointers and retain none.
        let left = unsafe {
            (self.entry)(
                c,
                b.memory.as_mut_ptr(),
                b.registers.as_mut_ptr(),
                b.vectors.as_mut_ptr(),
                b.accumulator.as_mut_ptr(),
                i64::from(words),
            )
        };
        assert!((0..=i64::from(words)).contains(&left));
        words - left as u32
    }
}
