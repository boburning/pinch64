// SPDX-License-Identifier: GPL-3.0-or-later

//! Compiles integer loops and blocks on borrowed register files. Loops may
//! borrow cache lines directly. Blocks resolve each data access through a
//! synchronous host transfer. No guest value supplies a host pointer.

#![deny(unsafe_op_in_unsafe_fn)]

use std::num::NonZeroU32;

use cranelift_codegen::ir::{AbiParam, InstBuilder, MemFlagsData, Value, condcodes::IntCC, types};
use cranelift_codegen::settings::{self, Configurable};
use cranelift_frontend::{FunctionBuilder, FunctionBuilderContext, Variable};
use cranelift_jit::{JITBuilder, JITModule};
use cranelift_module::{Module, ModuleError, default_libcall_names};

pub mod block;
pub mod rsp;

/// Only a failed publication rules out further compilation on this engine.
/// Rejection during validation or lowering is specific to the attempted plan.
#[derive(Debug, Eq, PartialEq)]
pub enum CompileError {
    Code(String),
    Publication(String),
}

impl From<&'static str> for CompileError {
    fn from(reason: &'static str) -> Self {
        Self::Code(reason.to_owned())
    }
}

impl From<String> for CompileError {
    fn from(reason: String) -> Self {
        Self::Code(reason)
    }
}

impl std::fmt::Display for CompileError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Code(reason) | Self::Publication(reason) => f.write_str(reason),
        }
    }
}

impl std::error::Error for CompileError {}

const LINE_BYTES: usize = 16;
const BYTE_INDEX_MASK: i64 = (LINE_BYTES - 1) as i64;
const HALFWORD_INDEX_MASK: i64 = (LINE_BYTES - 2) as i64;
const WORD_INDEX_MASK: i64 = (LINE_BYTES - 4) as i64;
const REGISTER_COUNT: usize = 32;
const HI: usize = REGISTER_COUNT;
const LO: usize = REGISTER_COUNT + 1;
const STATE_WORDS: usize = REGISTER_COUNT + 2;

#[derive(Clone, Copy)]
pub enum Operand {
    Immediate(u64),
    Register(usize),
}

#[derive(Clone, Copy)]
pub enum Binary {
    Equal,
    SignedLessThan,
    UnsignedLessThan,
    And,
    Or,
    Xor,
    Nor,
    WordAdd,
    WordSubtract,
    DoublewordAdd,
    DoublewordSubtract,
    WordShiftLeft,
    WordShiftRightLogical,
    WordShiftRightArithmetic,
    DoublewordShiftLeft,
    DoublewordShiftRightLogical,
    DoublewordShiftRightArithmetic,
}

#[derive(Clone, Copy)]
pub enum Expression {
    Value(Operand),
    Binary(Binary, Operand, Operand),
}

/// An indexed store within a borrowed 16-byte line. Previous stores
/// address the element immediately before an already advanced cursor.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum IndexedStore {
    Byte,
    PreviousByte,
    PreviousHalfword,
    PreviousWord,
}

impl IndexedStore {
    pub fn stride(self) -> usize {
        match self {
            Self::Byte | Self::PreviousByte => 1,
            Self::PreviousHalfword => 2,
            Self::PreviousWord => 4,
        }
    }
}

#[derive(Clone, Copy)]
pub enum Operation {
    Write {
        output: usize,
        expression: Expression,
    },
    LoadWord {
        output: usize,
        offset: u8,
    },
    StoreWord {
        source: Operand,
        offset: u8,
    },
    /// Load an unsigned byte at the low four bits of the current index register.
    LoadByte {
        output: usize,
        index: usize,
    },
    /// Load a signed big-endian halfword from the indexed source line.
    /// The index is rounded down to an even offset within the line.
    LoadSignedHalfword {
        output: usize,
        index: usize,
    },
    /// As LoadSignedHalfword, with zero extension.
    LoadUnsignedHalfword {
        output: usize,
        index: usize,
    },
    /// Load a signed big-endian word from the indexed source line.
    /// The low four bits of the index are rounded down to a multiple of four.
    LoadIndexedWord {
        output: usize,
        index: usize,
    },
    /// Store in big-endian order, wrapping and aligning within the line.
    StoreIndexed {
        access: IndexedStore,
        source: Operand,
        index: usize,
    },
    MultiplyWord {
        left: Operand,
        right: Operand,
        signed: bool,
    },
    DivideSignedWord {
        dividend: Operand,
        divisor: Operand,
    },
    ReadHi {
        output: usize,
    },
    ReadLo {
        output: usize,
    },
}

pub struct Loop<'a> {
    pub body: &'a [Operation],
    pub condition: Expression,
    pub take_when_true: bool,
    pub delay_slot: Operation,
    pub side_exits: &'a [SideExit],
}

/// Which path executes the operation at a side exit. The condition
/// is always evaluated before the operation.
#[derive(Clone, Copy, Eq, PartialEq)]
pub enum ExitSlot {
    Always,
    ContinueOnly,
    ExitOnly,
    /// Execute a taken register slot and continue on both paths.
    /// Only supported at the head, at most once per iteration.
    Rejoin,
}

#[derive(Clone, Copy)]
pub struct SideExit {
    pub operation: usize,
    pub condition: Expression,
    pub take_when_true: bool,
    pub slot: ExitSlot,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoopExit {
    Fallthrough,
    BackEdge,
    SideExit(u8),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LoopProgress {
    pub iterations: u32,
    pub exit: LoopExit,
    /// Taken rejoining head slots, including a partial final iteration.
    pub extra_slots: u32,
}

struct Allocation(Option<JITModule>);

impl Drop for Allocation {
    fn drop(&mut self) {
        if let Some(module) = self.0.take() {
            // SAFETY: Entry points never leave their owners. Each synchronous
            // call borrows its owner, so no code can be executing during Drop.
            unsafe { module.free_memory() };
        }
    }
}

/// A JIT module for the host ISA. Match the released JIT defaults for
/// relocation. Build the host ISA explicitly so an unsupported host can
/// return to ordinary execution.
fn host_module() -> Result<Allocation, String> {
    let mut flags = settings::builder();
    flags.set("opt_level", "speed").expect("Cranelift setting");
    // The IR verifier is a development check and nearly half of
    // Cranelift's compile time. Debug builds and their tests keep it.
    flags
        .set("enable_verifier", &cfg!(debug_assertions).to_string())
        .expect("Cranelift setting");
    flags
        .set("use_colocated_libcalls", "false")
        .expect("Cranelift setting");
    flags
        .set(
            "is_pic",
            if cfg!(target_arch = "x86_64") {
                "true"
            } else {
                "false"
            },
        )
        .expect("Cranelift setting");
    let isa = cranelift_native::builder()?
        .finish(settings::Flags::new(flags))
        .map_err(|error| error.to_string())?;
    let builder = JITBuilder::with_isa(isa, default_libcall_names());
    Ok(Allocation(Some(JITModule::new(builder))))
}

type Entry = unsafe extern "C" fn(*mut u64, *mut u8, *const u8, u32) -> u64;

pub struct CompiledLoop {
    _allocation: Allocation,
    entry: Entry,
    data_span: usize,
    code_bytes: usize,
    uses_hi_lo: bool,
    rejoins: bool,
}

impl CompiledLoop {
    pub fn compile(spec: Loop<'_>) -> Result<Self, CompileError> {
        let mut writes = [false; STATE_WORDS];
        let mut data_span = 0;
        let mut has_store = false;
        let mut uses_hi_lo = false;
        let mut used = RegisterSet::default();
        for operation in spec.body.iter().copied().chain([spec.delay_slot]) {
            let output = match operation {
                Operation::Write { output, expression } => {
                    used.expression(expression)?;
                    output
                }
                Operation::LoadWord { output, offset } => {
                    data_span = data_span.max(validate_offset(offset)?);
                    output
                }
                Operation::StoreWord { source, offset } => {
                    data_span = data_span.max(validate_offset(offset)?);
                    used.operand(source)?;
                    has_store = true;
                    continue;
                }
                Operation::LoadByte { output, index }
                | Operation::LoadUnsignedHalfword { output, index }
                | Operation::LoadSignedHalfword { output, index }
                | Operation::LoadIndexedWord { output, index } => {
                    used.operand(Operand::Register(index))?;
                    data_span = LINE_BYTES;
                    output
                }
                Operation::StoreIndexed { source, index, .. } => {
                    used.operand(source)?;
                    used.operand(Operand::Register(index))?;
                    data_span = LINE_BYTES;
                    has_store = true;
                    continue;
                }
                Operation::MultiplyWord { left, right, .. }
                | Operation::DivideSignedWord {
                    dividend: left,
                    divisor: right,
                } => {
                    used.operand(left)?;
                    used.operand(right)?;
                    writes[HI] = true;
                    writes[LO] = true;
                    uses_hi_lo = true;
                    continue;
                }
                Operation::ReadHi { output } | Operation::ReadLo { output } => {
                    uses_hi_lo = true;
                    output
                }
            };
            *writes[..REGISTER_COUNT]
                .get_mut(output)
                .ok_or("invalid output register")? = output != 0;
            // An early exit can reach the writeback before the first assignment.
            used.gprs[output] = true;
        }
        used.expression(spec.condition)?;
        if (has_store && !spec.side_exits.is_empty())
            || spec.side_exits.len() > 254
            || spec
                .side_exits
                .windows(2)
                .any(|pair| pair[0].operation >= pair[1].operation)
        {
            return Err("invalid loop exits".into());
        }
        for exit in spec.side_exits {
            if exit.operation >= spec.body.len() {
                return Err("invalid loop exit operation".into());
            }
            if exit.slot == ExitSlot::Rejoin
                && (exit.operation != 0 || !matches!(spec.body[0], Operation::Write { .. }))
            {
                return Err("only a leading register slot can rejoin".into());
            }
            used.expression(exit.condition)?;
        }

        let mut allocation = host_module()?;
        let module = allocation.0.as_mut().expect("new module");
        let target = module.target_config();
        let pointer_type = target.pointer_type();
        let mut context = module.make_context();
        let mut signature = module.make_signature();
        signature
            .params
            .extend([pointer_type, pointer_type, pointer_type, types::I32].map(AbiParam::new));
        signature.returns.push(AbiParam::new(types::I64));
        let id = module
            .declare_anonymous_function(&signature)
            .map_err(|error| error.to_string())?;
        context.func.signature = signature;
        let mut frontend = FunctionBuilderContext::new();
        let mut builder = FunctionBuilder::new(&mut context.func, &mut frontend);
        let entry_block = builder.create_block();
        let body_block = builder.create_block();
        let exit_block = builder.create_block();
        let completed = builder.append_block_param(exit_block, types::I32);
        let disposition = builder.append_block_param(exit_block, types::I32);
        builder.append_block_params_for_function_params(entry_block);
        builder.switch_to_block(entry_block);
        let [registers, data, source_line, limit]: [Value; 4] = builder
            .block_params(entry_block)
            .try_into()
            .expect("signature");
        let variables = used.variables(&mut builder, registers, uses_hi_lo);
        let count = builder.declare_var(types::I32);
        let zero = builder.ins().iconst(types::I32, 0);
        builder.def_var(count, zero);
        let rejoins = spec
            .side_exits
            .first()
            .is_some_and(|exit| exit.slot == ExitSlot::Rejoin);
        let extra = builder.declare_var(types::I32);
        builder.def_var(extra, zero);
        builder.ins().jump(body_block, &[]);

        builder.switch_to_block(body_block);
        let mut side_exits = spec.side_exits.iter().enumerate().peekable();
        for (index, &operation) in spec.body.iter().enumerate() {
            if side_exits
                .peek()
                .is_some_and(|(_, exit)| exit.operation == index)
            {
                let (exit_index, exit) = side_exits.next().expect("matched loop exit");
                let taken = emit_branch(
                    &mut builder,
                    &variables,
                    exit.condition,
                    exit.take_when_true,
                );
                if exit.slot == ExitSlot::Rejoin {
                    let slot = builder.create_block();
                    let resume = builder.create_block();
                    builder.ins().brif(taken, slot, &[], resume, &[]);
                    builder.switch_to_block(slot);
                    emit_operation(&mut builder, &variables, data, source_line, operation);
                    let executed = builder.use_var(extra);
                    let incremented = builder.ins().iadd_imm_u(executed, 1);
                    builder.def_var(extra, incremented);
                    builder.ins().jump(resume, &[]);
                    builder.switch_to_block(resume);
                    continue;
                }
                if exit.slot == ExitSlot::Always {
                    emit_operation(&mut builder, &variables, data, source_line, operation);
                }
                let resume = builder.create_block();
                let iterations = builder.use_var(count);
                let side = builder.ins().iconst(types::I32, exit_index as i64 + 2);
                let result = [iterations.into(), side.into()];
                if exit.slot == ExitSlot::ExitOnly {
                    let slot = builder.create_block();
                    builder.ins().brif(taken, slot, &[], resume, &[]);
                    builder.switch_to_block(slot);
                    emit_operation(&mut builder, &variables, data, source_line, operation);
                    builder.ins().jump(exit_block, &result);
                } else {
                    builder.ins().brif(taken, exit_block, &result, resume, &[]);
                }
                builder.switch_to_block(resume);
                if exit.slot == ExitSlot::ContinueOnly {
                    emit_operation(&mut builder, &variables, data, source_line, operation);
                }
            } else {
                emit_operation(&mut builder, &variables, data, source_line, operation);
            }
        }
        // Capture the branch decision before the slot can change its inputs.
        let taken = emit_branch(
            &mut builder,
            &variables,
            spec.condition,
            spec.take_when_true,
        );
        emit_operation(&mut builder, &variables, data, source_line, spec.delay_slot);
        let iterations = builder.use_var(count);
        let iterations = builder.ins().iadd_imm_u(iterations, 1);
        builder.def_var(count, iterations);
        let has_room = builder
            .ins()
            .icmp(IntCC::UnsignedLessThan, iterations, limit);
        let continue_loop = builder.ins().band(taken, has_room);
        let taken = builder.ins().uextend(types::I32, taken);
        builder.ins().brif(
            continue_loop,
            body_block,
            &[],
            exit_block,
            &[iterations.into(), taken.into()],
        );

        builder.switch_to_block(exit_block);
        for (index, variable) in variables
            .into_iter()
            .enumerate()
            .filter(|(index, _)| writes[*index])
        {
            let value = builder.use_var(variable);
            builder.ins().store(
                MemFlagsData::trusted(),
                value,
                registers,
                (index * 8) as i32,
            );
        }
        let completed = builder.ins().uextend(types::I64, completed);
        let disposition = builder.ins().uextend(types::I64, disposition);
        let completed = builder.ins().ishl_imm_u(completed, 8);
        let result = builder.ins().bor(completed, disposition);
        // One return word: 8 disposition bits, 32 complete iterations,
        // and 24 extra slots. The call limit bounds the latter too.
        let result = if rejoins {
            let executed = builder.use_var(extra);
            let executed = builder.ins().uextend(types::I64, executed);
            let executed = builder.ins().ishl_imm_u(executed, 40);
            builder.ins().bor(result, executed)
        } else {
            result
        };
        builder.ins().return_(&[result]);
        builder.seal_all_blocks();
        builder.finalize(target);
        let (address, code_bytes) = finish_code(module, id, &mut context)?;
        // SAFETY: This finalized function has exactly the Entry signature
        // using the native platform ABI. Allocation owns it for all calls.
        let entry = unsafe { std::mem::transmute::<*const u8, Entry>(address) };
        Ok(Self {
            _allocation: allocation,
            entry,
            data_span,
            code_bytes,
            uses_hi_lo,
            rejoins,
        })
    }

    pub fn rejoins(&self) -> bool {
        self.rejoins
    }

    pub fn code_bytes(&self) -> usize {
        self.code_bytes
    }

    pub fn run(
        &self,
        registers: &mut [u64; REGISTER_COUNT],
        data: &mut [u8; LINE_BYTES],
        offset: u8,
        limit: NonZeroU32,
    ) -> LoopProgress {
        self.call(registers, data, offset, limit, None)
    }

    /// Run at offset zero with indexed loads reading from `source`.
    /// Fixed-offset loads and all stores use `data`.
    pub fn run_with_source_line(
        &self,
        registers: &mut [u64; REGISTER_COUNT],
        data: &mut [u8; LINE_BYTES],
        source: &[u8; LINE_BYTES],
        limit: NonZeroU32,
    ) -> LoopProgress {
        self.call(registers, data, 0, limit, Some(source))
    }

    /// Pack the extra state only for code that can read or write HI/LO.
    /// The generated entry point keeps the same bounded register file ABI.
    pub fn run_with_hi_lo(
        &self,
        registers: &mut [u64; REGISTER_COUNT],
        [hi, lo]: [&mut u64; 2],
        data: &mut [u8; LINE_BYTES],
        offset: u8,
        limit: NonZeroU32,
    ) -> LoopProgress {
        if !self.uses_hi_lo {
            return self.run(registers, data, offset, limit);
        }
        let mut state = [0; STATE_WORDS];
        state[..REGISTER_COUNT].copy_from_slice(registers);
        state[HI] = *hi;
        state[LO] = *lo;
        let result = self.call(&mut state, data, offset, limit, None);
        registers.copy_from_slice(&state[..REGISTER_COUNT]);
        *hi = state[HI];
        *lo = state[LO];
        result
    }

    fn call(
        &self,
        registers: &mut [u64],
        data: &mut [u8; LINE_BYTES],
        offset: u8,
        limit: NonZeroU32,
        source: Option<&[u8; LINE_BYTES]>,
    ) -> LoopProgress {
        assert!(
            registers.len()
                >= if self.uses_hi_lo {
                    STATE_WORDS
                } else {
                    REGISTER_COUNT
                }
        );
        assert!(usize::from(offset) + self.data_span <= data.len());
        // Apply the validated word offset here so the entry keeps four
        // arguments even when indexed loads need a separate source line.
        let data = data[usize::from(offset)..].as_mut_ptr();
        let source = source.map_or(data.cast_const(), |line| line.as_ptr());
        // SAFETY: The register file and writable data line are disjoint and
        // live throughout the call. The source is either a borrowed read-only
        // line or derived from the same mutable data pointer. Indexed
        // accesses mask to a valid offset for their access width and
        // require offset zero via data_span. Word and register accesses use
        // validated offsets within their arrays.
        // The code runs a finite loop and cannot retain pointers or call out.
        let result = unsafe {
            (self.entry)(
                registers.as_mut_ptr(),
                data,
                source,
                if self.rejoins {
                    limit.get().min(0x00ff_ffff)
                } else {
                    limit.get()
                },
            )
        };
        let exit = match result as u8 {
            0 => LoopExit::Fallthrough,
            1 => LoopExit::BackEdge,
            side => LoopExit::SideExit(side - 2),
        };
        LoopProgress {
            iterations: (result >> 8) as u32,
            exit,
            extra_slots: (result >> 40) as u32,
        }
    }
}

// Collect GPRs during validation so Cranelift needn't process dead loads
// for every register at each entry. Include destinations that may need
// their incoming value, including the implicit operand of a merge load.
#[derive(Default)]
struct RegisterSet {
    gprs: [bool; REGISTER_COUNT],
}

impl RegisterSet {
    fn operand(&mut self, operand: Operand) -> Result<(), &'static str> {
        if let Operand::Register(index) = operand {
            *self.gprs.get_mut(index).ok_or("invalid input register")? = true;
        }
        Ok(())
    }

    fn expression(&mut self, expression: Expression) -> Result<(), &'static str> {
        match expression {
            Expression::Value(value) => self.operand(value),
            Expression::Binary(_, left, right) => {
                self.operand(left)?;
                self.operand(right)
            }
        }
    }

    fn variables(
        self,
        builder: &mut FunctionBuilder<'_>,
        registers: Value,
        uses_hi_lo: bool,
    ) -> [Variable; STATE_WORDS] {
        std::array::from_fn(|index| {
            let variable = builder.declare_var(types::I64);
            // Only loops pass HI/LO in the register array. Blocks use separate pointers.
            if !self.gprs.get(index).copied().unwrap_or(uses_hi_lo) {
                return variable;
            }
            let value = if index == 0 {
                builder.ins().iconst(types::I64, 0)
            } else {
                builder.ins().load(
                    types::I64,
                    MemFlagsData::trusted(),
                    registers,
                    (index * 8) as i32,
                )
            };
            builder.def_var(variable, value);
            variable
        })
    }
}

fn definition_error(error: ModuleError) -> CompileError {
    // The JIT allocates executable storage during definition. A host may
    // refuse that allocation before we ever get to finalization.
    match error {
        ModuleError::Allocation { .. } => CompileError::Publication(error.to_string()),
        _ => CompileError::Code(error.to_string()),
    }
}

fn finish_code(
    module: &mut JITModule,
    id: cranelift_module::FuncId,
    context: &mut cranelift_codegen::Context,
) -> Result<(*const u8, usize), CompileError> {
    module
        .define_function(id, context)
        .map_err(definition_error)?;
    module
        .finalize_definitions()
        .map_err(|error| CompileError::Publication(error.to_string()))?;
    let code_bytes = context
        .compiled_code()
        .expect("defined function")
        .code_buffer()
        .len();
    let address = module.get_finalized_function(id);
    Ok((address, code_bytes))
}

fn validate_offset(offset: u8) -> Result<usize, &'static str> {
    let end = usize::from(offset) + 4;
    (end <= LINE_BYTES)
        .then_some(end)
        .ok_or("invalid word offset")
}

fn emit_operand(
    builder: &mut FunctionBuilder<'_>,
    registers: &[Variable; STATE_WORDS],
    operand: Operand,
) -> Value {
    match operand {
        Operand::Immediate(value) => builder.ins().iconst(types::I64, value as i64),
        Operand::Register(index) => builder.use_var(registers[index]),
    }
}

fn emit_branch(
    builder: &mut FunctionBuilder<'_>,
    registers: &[Variable; STATE_WORDS],
    condition: Expression,
    take_when_true: bool,
) -> Value {
    let condition = emit_expression(builder, registers, condition);
    let compare = if take_when_true {
        IntCC::NotEqual
    } else {
        IntCC::Equal
    };
    builder.ins().icmp_imm_u(compare, condition, 0)
}

fn emit_expression(
    builder: &mut FunctionBuilder<'_>,
    registers: &[Variable; STATE_WORDS],
    expression: Expression,
) -> Value {
    use Binary::*;
    let (operation, left, right) = match expression {
        Expression::Value(value) => return emit_operand(builder, registers, value),
        Expression::Binary(operation, left, right) => (operation, left, right),
    };
    let left = emit_operand(builder, registers, left);
    let right = emit_operand(builder, registers, right);
    match operation {
        Equal | SignedLessThan | UnsignedLessThan => {
            let condition = match operation {
                Equal => IntCC::Equal,
                SignedLessThan => IntCC::SignedLessThan,
                UnsignedLessThan => IntCC::UnsignedLessThan,
                _ => unreachable!(),
            };
            let result = builder.ins().icmp(condition, left, right);
            builder.ins().uextend(types::I64, result)
        }
        And => builder.ins().band(left, right),
        Or => builder.ins().bor(left, right),
        Xor => builder.ins().bxor(left, right),
        Nor => {
            let either = builder.ins().bor(left, right);
            builder.ins().bnot(either)
        }
        DoublewordAdd => builder.ins().iadd(left, right),
        DoublewordSubtract => builder.ins().isub(left, right),
        DoublewordShiftLeft => builder.ins().ishl(left, right),
        DoublewordShiftRightLogical => builder.ins().ushr(left, right),
        DoublewordShiftRightArithmetic => builder.ins().sshr(left, right),
        WordShiftRightArithmetic => {
            // The VR4300 shifts the full input with a five-bit count, then
            // sign-extends the low word. Reducing the input first differs.
            let count = builder.ins().band_imm_u(right, 31);
            let result = builder.ins().sshr(left, count);
            let word = builder.ins().ireduce(types::I32, result);
            builder.ins().sextend(types::I64, word)
        }
        WordAdd | WordSubtract | WordShiftLeft | WordShiftRightLogical => {
            let left = builder.ins().ireduce(types::I32, left);
            let right = builder.ins().ireduce(types::I32, right);
            let result = match operation {
                WordAdd => builder.ins().iadd(left, right),
                WordSubtract => builder.ins().isub(left, right),
                WordShiftLeft => builder.ins().ishl(left, right),
                WordShiftRightLogical => builder.ins().ushr(left, right),
                _ => unreachable!(),
            };
            builder.ins().sextend(types::I64, result)
        }
    }
}

fn emit_word_product(
    builder: &mut FunctionBuilder<'_>,
    registers: &[Variable; STATE_WORDS],
    left: Operand,
    right: Operand,
    signed: bool,
) -> [Value; 2] {
    let mut left = emit_operand(builder, registers, left);
    let mut right = emit_operand(builder, registers, right);
    if signed {
        // VR4300 MULT uses full RS but sign-extends RT from bit 34.
        // IMUL keeps the low 64 bits, including for non-word inputs.
        right = builder.ins().ishl_imm_u(right, 29);
        right = builder.ins().sshr_imm_u(right, 29);
    } else {
        let a = builder.ins().ireduce(types::I32, left);
        let b = builder.ins().ireduce(types::I32, right);
        left = builder.ins().uextend(types::I64, a);
        right = builder.ins().uextend(types::I64, b);
    }
    let product = builder.ins().imul(left, right);
    // Both halves are sign-extended even for MULTU.
    let hi = builder.ins().sshr_imm_u(product, 32);
    let word = builder.ins().ireduce(types::I32, product);
    let lo = builder.ins().sextend(types::I64, word);
    [hi, lo]
}

fn emit_operation(
    builder: &mut FunctionBuilder<'_>,
    registers: &[Variable; STATE_WORDS],
    data: Value,
    source_line: Value,
    operation: Operation,
) {
    let memory = MemFlagsData::new();
    let (output, value) = match operation {
        Operation::Write { output, expression } => {
            (output, emit_expression(builder, registers, expression))
        }
        Operation::LoadWord { output, offset } => {
            let word = builder
                .ins()
                .load(types::I32, memory, data, i32::from(offset));
            let word = big_endian(builder, word);
            (output, builder.ins().sextend(types::I64, word))
        }
        Operation::StoreWord { source, offset } => {
            let value = emit_operand(builder, registers, source);
            let word = builder.ins().ireduce(types::I32, value);
            let word = big_endian(builder, word);
            builder.ins().store(memory, word, data, i32::from(offset));
            return;
        }
        Operation::LoadByte { output, index } => {
            let index = builder.use_var(registers[index]);
            let address = emit_line_address(builder, source_line, index, BYTE_INDEX_MASK);
            let byte = builder.ins().load(types::I8, memory, address, 0);
            (output, builder.ins().uextend(types::I64, byte))
        }
        Operation::LoadUnsignedHalfword { output, index }
        | Operation::LoadSignedHalfword { output, index } => {
            let index = builder.use_var(registers[index]);
            let address = emit_line_address(builder, source_line, index, HALFWORD_INDEX_MASK);
            let halfword = builder.ins().load(types::I16, memory, address, 0);
            let halfword = big_endian(builder, halfword);
            let value = if matches!(operation, Operation::LoadUnsignedHalfword { .. }) {
                builder.ins().uextend(types::I64, halfword)
            } else {
                builder.ins().sextend(types::I64, halfword)
            };
            (output, value)
        }
        Operation::LoadIndexedWord { output, index } => {
            let index = builder.use_var(registers[index]);
            let address = emit_line_address(builder, source_line, index, WORD_INDEX_MASK);
            let word = builder.ins().load(types::I32, memory, address, 0);
            let word = big_endian(builder, word);
            (output, builder.ins().sextend(types::I64, word))
        }
        Operation::StoreIndexed {
            access,
            source,
            index,
        } => {
            let index = builder.use_var(registers[index]);
            let index = if access == IndexedStore::Byte {
                index
            } else {
                builder.ins().iadd_imm_s(index, -(access.stride() as i64))
            };
            let (ty, mask) = match access {
                IndexedStore::Byte | IndexedStore::PreviousByte => (types::I8, BYTE_INDEX_MASK),
                IndexedStore::PreviousHalfword => (types::I16, HALFWORD_INDEX_MASK),
                IndexedStore::PreviousWord => (types::I32, WORD_INDEX_MASK),
            };
            let address = emit_line_address(builder, data, index, mask);
            let value = emit_operand(builder, registers, source);
            let mut value = builder.ins().ireduce(ty, value);
            if ty != types::I8 {
                value = big_endian(builder, value);
            }
            builder.ins().store(memory, value, address, 0);
            return;
        }
        Operation::MultiplyWord {
            left,
            right,
            signed,
        } => {
            let [hi, lo] = emit_word_product(builder, registers, left, right, signed);
            builder.def_var(registers[HI], hi);
            builder.def_var(registers[LO], lo);
            return;
        }
        Operation::DivideSignedWord { dividend, divisor } => {
            let dividend = emit_operand(builder, registers, dividend);
            let dividend = builder.ins().ireduce(types::I32, dividend);
            let dividend = builder.ins().sextend(types::I64, dividend);
            let divisor = emit_operand(builder, registers, divisor);
            let divisor = builder.ins().ireduce(types::I32, divisor);
            let divisor = builder.ins().sextend(types::I64, divisor);
            // The widened operation cannot overflow. The selected divisor
            // prevents a host trap and leaves the guest zero case explicit.
            let divisor_zero = builder.ins().icmp_imm_u(IntCC::Equal, divisor, 0);
            let one = builder.ins().iconst(types::I64, 1);
            let safe_divisor = builder.ins().select(divisor_zero, one, divisor);
            let quotient = builder.ins().sdiv(dividend, safe_divisor);
            let product = builder.ins().imul(quotient, safe_divisor);
            let remainder = builder.ins().isub(dividend, product);
            let quotient = builder.ins().ireduce(types::I32, quotient);
            let quotient = builder.ins().sextend(types::I64, quotient);
            let negative = builder.ins().icmp_imm_s(IntCC::SignedLessThan, dividend, 0);
            let minus_one = builder.ins().iconst(types::I64, -1);
            let zero_quotient = builder.ins().select(negative, one, minus_one);
            let lo = builder.ins().select(divisor_zero, zero_quotient, quotient);
            let hi = builder.ins().select(divisor_zero, dividend, remainder);
            builder.def_var(registers[HI], hi);
            builder.def_var(registers[LO], lo);
            return;
        }
        Operation::ReadHi { output } => (output, builder.use_var(registers[HI])),
        Operation::ReadLo { output } => (output, builder.use_var(registers[LO])),
    };
    if output != 0 {
        builder.def_var(registers[output], value);
    }
}

fn emit_line_address(
    builder: &mut FunctionBuilder<'_>,
    line: Value,
    index: Value,
    mask: i64,
) -> Value {
    let index = builder.ins().band_imm_u(index, mask);
    let pointer_type = builder.func.dfg.value_type(line);
    let index = if pointer_type == types::I64 {
        index
    } else {
        builder.ins().ireduce(pointer_type, index)
    };
    builder.ins().iadd(line, index)
}

// Use native-endian memory operations and swap explicitly. Cranelift 0.138.1
// cannot lower big-endian flags on I32 loads/stores for all x64 hosts.
fn big_endian(builder: &mut FunctionBuilder<'_>, word: Value) -> Value {
    if cfg!(target_endian = "little") {
        builder.ins().bswap(word)
    } else {
        word
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jit_storage_failure_stops_publication_but_unsupported_code_does_not() {
        let refused = ModuleError::Allocation {
            err: std::io::ErrorKind::PermissionDenied.into(),
        };
        let unsupported = ModuleError::Compilation(cranelift_codegen::CodegenError::Unsupported(
            "unsupported operation".into(),
        ));
        assert!(matches!(
            definition_error(refused),
            CompileError::Publication(_)
        ));
        assert!(matches!(
            definition_error(unsupported),
            CompileError::Code(_)
        ));
    }

    #[test]
    fn loop_exit_before_assignments_preserves_write_only_destinations() {
        let block = CompiledLoop::compile(Loop {
            body: &[Operation::Write {
                output: 31,
                expression: Expression::Value(Operand::Immediate(5)),
            }],
            side_exits: &[SideExit {
                operation: 0,
                condition: Expression::Value(Operand::Register(1)),
                take_when_true: true,
                slot: ExitSlot::ContinueOnly,
            }],
            condition: Expression::Value(Operand::Immediate(0)),
            take_when_true: true,
            delay_slot: Operation::Write {
                output: 2,
                expression: Expression::Value(Operand::Immediate(7)),
            },
        })
        .unwrap();
        for (predicate, exit, iterations, expected) in [
            (1, LoopExit::SideExit(0), 0, (41, 43)),
            (0, LoopExit::Fallthrough, 1, (5, 7)),
        ] {
            let mut registers = [0; REGISTER_COUNT];
            registers[1] = predicate;
            registers[31] = 41;
            registers[2] = 43;
            let progress = block.run(&mut registers, &mut [0; LINE_BYTES], 0, NonZeroU32::MIN);
            assert_eq!(progress.exit, exit);
            assert_eq!(progress.iterations, iterations);
            assert_eq!((registers[31], registers[2]), expected);
        }
    }

    #[test]
    fn compiled_byte_accesses_mask_each_index_and_preserve_overlap() {
        let block = CompiledLoop::compile(Loop {
            body: &[
                Operation::LoadByte {
                    output: 2,
                    index: 1,
                },
                Operation::Write {
                    output: 3,
                    expression: Expression::Binary(
                        Binary::DoublewordAdd,
                        Operand::Register(2),
                        Operand::Immediate(0x100),
                    ),
                },
                Operation::Write {
                    output: 1,
                    expression: Expression::Binary(
                        Binary::DoublewordAdd,
                        Operand::Register(1),
                        Operand::Immediate(1),
                    ),
                },
            ],
            condition: Expression::Value(Operand::Immediate(1)),
            take_when_true: true,
            delay_slot: Operation::StoreIndexed {
                access: IndexedStore::Byte,
                source: Operand::Register(3),
                index: 1,
            },
            side_exits: &[],
        })
        .expect("native loop must compile on the test host");
        let limit = NonZeroU32::new(2).unwrap();
        let progress = LoopProgress {
            iterations: 2,
            exit: LoopExit::BackEdge,
            extra_slots: 0,
        };
        let source = std::array::from_fn(|index| 0x80 | index as u8);
        let mut registers = [0; REGISTER_COUNT];
        registers[1] = 0xffff_ffff_ffff_ffef;
        let mut data = source;
        assert_eq!(block.run(&mut registers, &mut data, 0, limit), progress);
        let mut expected = source;
        expected[..2].copy_from_slice(&[0x8f, 0x8f]);
        assert_eq!(data, expected);
        assert_eq!(registers[1..4], [0xffff_ffff_ffff_fff1, 0x8f, 0x18f]);

        registers[1] = 0xffff_ffff_ffff_ffef;
        let mut data = [0; LINE_BYTES];
        assert_eq!(
            block.run_with_source_line(&mut registers, &mut data, &source, limit),
            progress
        );
        let mut expected = [0; LINE_BYTES];
        expected[..2].copy_from_slice(&[0x8f, 0x80]);
        assert_eq!(data, expected);
        assert_eq!(registers[1..4], [0xffff_ffff_ffff_fff1, 0x80, 0x180]);
        assert_eq!(source, std::array::from_fn(|index| 0x80 | index as u8));
    }

    #[test]
    fn compiled_halfword_copy_sign_extends_and_preserves_line_aliasing() {
        let block = CompiledLoop::compile(Loop {
            body: &[
                Operation::LoadSignedHalfword {
                    output: 2,
                    index: 1,
                },
                Operation::Write {
                    output: 1,
                    expression: Expression::Binary(
                        Binary::DoublewordAdd,
                        Operand::Register(1),
                        Operand::Immediate(2),
                    ),
                },
                Operation::Write {
                    output: 3,
                    expression: Expression::Binary(
                        Binary::DoublewordAdd,
                        Operand::Register(3),
                        Operand::Immediate(2),
                    ),
                },
            ],
            condition: Expression::Value(Operand::Immediate(1)),
            take_when_true: true,
            delay_slot: Operation::StoreIndexed {
                access: IndexedStore::PreviousHalfword,
                source: Operand::Register(2),
                index: 3,
            },
            side_exits: &[],
        })
        .expect("native loop must compile on the test host");
        let limit = NonZeroU32::new(2).unwrap();
        let progress = LoopProgress {
            iterations: 2,
            exit: LoopExit::BackEdge,
            extra_slots: 0,
        };
        let source = [
            0x12, 0x34, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 0x80, 0xf1,
        ];
        let mut registers = [0; REGISTER_COUNT];
        registers[1] = u64::MAX - 1;
        let mut data = source;
        assert_eq!(block.run(&mut registers, &mut data, 0, limit), progress);
        let mut expected = source;
        expected[..4].copy_from_slice(&[0x80, 0xf1, 0x80, 0xf1]);
        assert_eq!(data, expected);
        assert_eq!(registers[1..4], [2, 0xffff_ffff_ffff_80f1, 4]);

        registers[1] = u64::MAX - 1;
        registers[3] = 0;
        let mut data = [0; LINE_BYTES];
        assert_eq!(
            block.run_with_source_line(&mut registers, &mut data, &source, limit),
            progress
        );
        let mut expected = [0; LINE_BYTES];
        expected[..4].copy_from_slice(&[0x80, 0xf1, 0x12, 0x34]);
        assert_eq!(data, expected);
        assert_eq!(registers[1..4], [2, 0x1234, 4]);
    }

    #[test]
    fn halfword_accesses_stay_within_unaligned_line_slices() {
        let block = CompiledLoop::compile(Loop {
            body: &[
                Operation::LoadSignedHalfword {
                    output: 2,
                    index: 1,
                },
                Operation::LoadUnsignedHalfword {
                    output: 4,
                    index: 1,
                },
            ],
            condition: Expression::Value(Operand::Immediate(0)),
            take_when_true: true,
            delay_slot: Operation::StoreIndexed {
                access: IndexedStore::PreviousHalfword,
                source: Operand::Register(2),
                index: 3,
            },
            side_exits: &[],
        })
        .expect("native loop must compile on the test host");
        #[repr(align(2))]
        struct GuardedLine([u8; LINE_BYTES + 2]);

        let mut source = GuardedLine([0xa5; LINE_BYTES + 2]);
        source.0[15..17].copy_from_slice(&[0xfe, 0xdc]);
        let mut registers = [0; REGISTER_COUNT];
        registers[1] = u64::MAX;
        for index in [0, 1] {
            registers[3] = index;
            let mut data = GuardedLine([0x5a; LINE_BYTES + 2]);
            assert_eq!(
                block.run_with_source_line(
                    &mut registers,
                    (&mut data.0[1..17]).try_into().unwrap(),
                    (&source.0[1..17]).try_into().unwrap(),
                    NonZeroU32::MIN,
                ),
                LoopProgress {
                    iterations: 1,
                    exit: LoopExit::Fallthrough,
                    extra_slots: 0,
                }
            );
            let mut expected = [0x5a; LINE_BYTES + 2];
            expected[15..17].copy_from_slice(&[0xfe, 0xdc]);
            assert_eq!(data.0, expected);
            assert_eq!(registers[2], 0xffff_ffff_ffff_fedc);
            assert_eq!(registers[4], 0xfedc);
        }
    }

    #[test]
    fn previous_stores_wrap_within_the_borrowed_line() {
        #[repr(align(4))]
        struct GuardedLine([u8; LINE_BYTES + 2]);

        for (access, index, expected) in [
            (IndexedStore::PreviousByte, 0, &[0x67][..]),
            (IndexedStore::PreviousWord, 3, &[0x81, 0x23, 0x45, 0x67][..]),
        ] {
            let block = CompiledLoop::compile(Loop {
                body: &[],
                condition: Expression::Value(Operand::Immediate(0)),
                take_when_true: true,
                delay_slot: Operation::StoreIndexed {
                    access,
                    source: Operand::Immediate(0xffff_ffff_8123_4567),
                    index: 3,
                },
                side_exits: &[],
            })
            .unwrap();
            let mut registers = [0; REGISTER_COUNT];
            registers[3] = index;
            let mut data = GuardedLine([0x5a; LINE_BYTES + 2]);
            let line = (&mut data.0[1..17]).try_into().unwrap();
            let result = block.run(&mut registers, line, 0, NonZeroU32::MIN);
            assert_eq!(result.iterations, 1);
            let mut bytes = [0x5a; LINE_BYTES + 2];
            bytes[17 - expected.len()..17].copy_from_slice(expected);
            assert_eq!(data.0, bytes);
        }
    }

    #[test]
    fn indexed_word_loads_mask_each_index_and_sign_extend_from_unaligned_source() {
        let condition = Expression::Value(Operand::Immediate(0));
        let block = CompiledLoop::compile(Loop {
            body: &[Operation::LoadIndexedWord {
                output: 2,
                index: 1,
            }],
            condition,
            take_when_true: true,
            delay_slot: Operation::Write {
                output: 0,
                expression: condition,
            },
            side_exits: &[],
        })
        .expect("native loop must compile on the test host");
        #[repr(align(4))]
        struct GuardedLine([u8; LINE_BYTES + 2]);

        let source = GuardedLine([
            0xa5, 0x01, 0x23, 0x45, 0x67, 0x80, 0, 0, 0, 0x7f, 0xff, 0xff, 0xff, 0x89, 0xab, 0xcd,
            0xef, 0x5a,
        ]);
        let source = (&source.0[1..17]).try_into().unwrap();
        let progress = LoopProgress {
            iterations: 1,
            exit: LoopExit::Fallthrough,
            extra_slots: 0,
        };
        for (index, expected) in [
            (0xffff_ffff_ffff_fff3, 0x0123_4567),
            (5, 0xffff_ffff_8000_0000),
            (0x8000_0000_0000_000a, 0x7fff_ffff),
            (12, 0xffff_ffff_89ab_cdef),
            (u64::MAX, 0xffff_ffff_89ab_cdef),
        ] {
            let mut registers = [0; REGISTER_COUNT];
            registers[1] = index;
            let mut data = [0x55; LINE_BYTES];
            assert_eq!(
                block.run_with_source_line(&mut registers, &mut data, source, NonZeroU32::MIN),
                progress
            );
            assert_eq!(registers[2], expected, "index {index:#x}");
            assert_eq!(data, [0x55; LINE_BYTES]);

            registers[2] = 0;
            let mut data = *source;
            assert_eq!(
                block.run(&mut registers, &mut data, 0, NonZeroU32::MIN),
                progress
            );
            assert_eq!(registers[2], expected, "index {index:#x}");
            assert_eq!(data, *source);
        }
    }

    #[test]
    fn invalid_indexed_operations_and_store_side_exits_are_rejected() {
        let condition = Expression::Value(Operand::Immediate(0));
        let nop = Operation::Write {
            output: 0,
            expression: condition,
        };
        for (operation, expected) in [
            (
                Operation::LoadByte {
                    output: REGISTER_COUNT,
                    index: 0,
                },
                "invalid output register",
            ),
            (
                Operation::LoadByte {
                    output: 0,
                    index: REGISTER_COUNT,
                },
                "invalid input register",
            ),
            (
                Operation::StoreIndexed {
                    access: IndexedStore::Byte,
                    source: Operand::Register(REGISTER_COUNT),
                    index: 0,
                },
                "invalid input register",
            ),
            (
                Operation::StoreIndexed {
                    access: IndexedStore::Byte,
                    source: Operand::Immediate(0),
                    index: REGISTER_COUNT,
                },
                "invalid input register",
            ),
            (
                Operation::LoadSignedHalfword {
                    output: REGISTER_COUNT,
                    index: 0,
                },
                "invalid output register",
            ),
            (
                Operation::LoadSignedHalfword {
                    output: 0,
                    index: REGISTER_COUNT,
                },
                "invalid input register",
            ),
            (
                Operation::LoadIndexedWord {
                    output: REGISTER_COUNT,
                    index: 0,
                },
                "invalid output register",
            ),
            (
                Operation::LoadIndexedWord {
                    output: 0,
                    index: REGISTER_COUNT,
                },
                "invalid input register",
            ),
            (
                Operation::StoreIndexed {
                    access: IndexedStore::PreviousHalfword,
                    source: Operand::Register(REGISTER_COUNT),
                    index: 0,
                },
                "invalid input register",
            ),
            (
                Operation::StoreIndexed {
                    access: IndexedStore::PreviousHalfword,
                    source: Operand::Immediate(0),
                    index: REGISTER_COUNT,
                },
                "invalid input register",
            ),
        ] {
            assert_eq!(
                CompiledLoop::compile(Loop {
                    body: &[operation],
                    condition,
                    take_when_true: true,
                    delay_slot: nop,
                    side_exits: &[],
                })
                .err(),
                Some(CompileError::Code(expected.to_owned()))
            );
        }
        for store in [
            Operation::StoreIndexed {
                access: IndexedStore::Byte,
                source: Operand::Immediate(0),
                index: 0,
            },
            Operation::StoreIndexed {
                access: IndexedStore::PreviousHalfword,
                source: Operand::Immediate(0),
                index: 0,
            },
        ] {
            assert_eq!(
                CompiledLoop::compile(Loop {
                    body: &[nop],
                    condition,
                    take_when_true: true,
                    delay_slot: store,
                    side_exits: &[SideExit {
                        operation: 0,
                        condition,
                        take_when_true: true,
                        slot: ExitSlot::Always,
                    }],
                })
                .err(),
                Some(CompileError::Code("invalid loop exits".to_owned()))
            );
        }
    }

    #[test]
    #[should_panic(expected = "usize::from(offset) + self.data_span <= data.len()")]
    fn byte_accesses_require_offset_zero() {
        let condition = Expression::Value(Operand::Immediate(0));
        let block = CompiledLoop::compile(Loop {
            body: &[],
            condition,
            take_when_true: true,
            delay_slot: Operation::StoreIndexed {
                access: IndexedStore::Byte,
                source: Operand::Immediate(0),
                index: 0,
            },
            side_exits: &[],
        })
        .expect("native loop must compile on the test host");
        block.run(
            &mut [0; REGISTER_COUNT],
            &mut [0; LINE_BYTES],
            1,
            NonZeroU32::MIN,
        );
    }

    #[test]
    #[should_panic(expected = "usize::from(offset) + self.data_span <= data.len()")]
    fn halfword_accesses_require_offset_zero() {
        let block = CompiledLoop::compile(Loop {
            body: &[],
            condition: Expression::Value(Operand::Immediate(0)),
            take_when_true: true,
            delay_slot: Operation::LoadSignedHalfword {
                output: 1,
                index: 0,
            },
            side_exits: &[],
        })
        .expect("native loop must compile on the test host");
        block.run(
            &mut [0; REGISTER_COUNT],
            &mut [0; LINE_BYTES],
            1,
            NonZeroU32::MIN,
        );
    }

    #[test]
    #[should_panic(expected = "usize::from(offset) + self.data_span <= data.len()")]
    fn indexed_word_loads_require_offset_zero() {
        let block = CompiledLoop::compile(Loop {
            body: &[],
            condition: Expression::Value(Operand::Immediate(0)),
            take_when_true: true,
            delay_slot: Operation::LoadIndexedWord {
                output: 1,
                index: 0,
            },
            side_exits: &[],
        })
        .expect("native loop must compile on the test host");
        block.run(
            &mut [0; REGISTER_COUNT],
            &mut [0; LINE_BYTES],
            1,
            NonZeroU32::MIN,
        );
    }

    #[test]
    fn compiled_signed_word_division_preserves_hilo_edges() {
        let block = CompiledLoop::compile(Loop {
            body: &[
                Operation::DivideSignedWord {
                    dividend: Operand::Register(1),
                    divisor: Operand::Register(2),
                },
                Operation::ReadHi { output: 3 },
            ],
            condition: Expression::Value(Operand::Immediate(0)),
            take_when_true: true,
            delay_slot: Operation::Write {
                output: 0,
                expression: Expression::Value(Operand::Immediate(0)),
            },
            side_exits: &[],
        })
        .expect("native loop must compile on the test host");
        for (left, right, hi, lo) in [
            (-22i64, 5i64, -2i64, -4i64),
            (22, -5, 2, -4),
            (-1, 0, -1, 1),
            (1, 0, 1, -1),
            (i64::from(i32::MIN), -1, 0, i64::from(i32::MIN)),
            (0x1_0000_0016, 5, 2, 4),
        ] {
            let mut registers = [0; REGISTER_COUNT];
            registers[1] = left as u64;
            registers[2] = right as u64;
            let mut hi_lo = [99, 100];
            assert_eq!(
                block.run_with_hi_lo(
                    &mut registers,
                    hi_lo.each_mut(),
                    &mut [0; LINE_BYTES],
                    0,
                    NonZeroU32::MIN,
                ),
                LoopProgress {
                    iterations: 1,
                    exit: LoopExit::Fallthrough,
                    extra_slots: 0
                }
            );
            assert_eq!(hi_lo, [hi as u64, lo as u64]);
            assert_eq!(registers[3], hi as u64);
        }
    }

    #[test]
    fn compiled_integer_values_match_word_and_doubleword_vectors() {
        use Binary::*;
        let cases = [
            (Equal, 0x100000000, 0, 0),
            (SignedLessThan, u64::MAX, 0, 1),
            (UnsignedLessThan, u64::MAX, 0, 0),
            (And, 0xf0f0, 0xff, 0xf0),
            (Or, 0xf0f0, 0xff, 0xf0ff),
            (Xor, 0xf0f0, 0xff, 0xf00f),
            (Nor, 0xf0f0, 0xff, 0xffff_ffff_ffff_0f00),
            (WordAdd, 0x1234_5678_7fff_ffff, 1, 0xffff_ffff_8000_0000),
            (WordSubtract, 0x8000_0000, 1, 0x7fff_ffff),
            (DoublewordAdd, u64::MAX, 1, 0),
            (DoublewordSubtract, 0, 1, u64::MAX),
            (
                WordShiftLeft,
                0xcafe_babe_4000_0000,
                33,
                0xffff_ffff_8000_0000,
            ),
            (WordShiftRightLogical, 0x8000_0000, 33, 0x4000_0000),
            (
                WordShiftRightArithmetic,
                0x1_8000_0000,
                33,
                0xffff_ffff_c000_0000,
            ),
            (DoublewordShiftLeft, 1, 127, 0x8000_0000_0000_0000),
            (
                DoublewordShiftRightLogical,
                1 << 63,
                65,
                0x4000_0000_0000_0000,
            ),
            (
                DoublewordShiftRightArithmetic,
                1 << 63,
                65,
                0xc000_0000_0000_0000,
            ),
        ];
        for (operation, left, right, expected) in cases {
            let block = CompiledLoop::compile(Loop {
                body: &[Operation::Write {
                    output: 3,
                    expression: Expression::Binary(
                        operation,
                        Operand::Register(1),
                        Operand::Register(2),
                    ),
                }],
                condition: Expression::Value(Operand::Immediate(0)),
                take_when_true: true,
                delay_slot: Operation::Write {
                    output: 0,
                    expression: Expression::Value(Operand::Immediate(1)),
                },
                side_exits: &[],
            })
            .expect("native loop must compile on the test host");
            let mut registers = [0; REGISTER_COUNT];
            registers[1] = left;
            registers[2] = right;
            assert_eq!(
                block.run(&mut registers, &mut [0; LINE_BYTES], 0, NonZeroU32::MIN),
                LoopProgress {
                    iterations: 1,
                    exit: LoopExit::Fallthrough,
                    extra_slots: 0
                }
            );
            assert_eq!(registers[0], 0);
            assert_eq!(registers[3], expected);
        }
    }
}
