// SPDX-License-Identifier: GPL-3.0-or-later

//! Compiles a validated, bounded integer loop on a borrowed register file and
//! optional data-cache line. There are no callbacks, guest pointers or persistent
//! entry points.

#![deny(unsafe_op_in_unsafe_fn)]

use std::num::NonZeroU32;

use cranelift_codegen::ir::{AbiParam, InstBuilder, MemFlagsData, Value, condcodes::IntCC, types};
use cranelift_codegen::settings::{self, Configurable};
use cranelift_frontend::{FunctionBuilder, FunctionBuilderContext, Variable};
use cranelift_jit::{JITBuilder, JITModule};
use cranelift_module::{Module, default_libcall_names};

const LINE_BYTES: usize = 16;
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
    DivideSignedWord {
        dividend: Operand,
        divisor: Operand,
    },
    ReadHi {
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
            // SAFETY: Entry points never leave CompiledLoop. Its synchronous
            // call borrows that owner, so no code can be executing during Drop.
            unsafe { module.free_memory() };
        }
    }
}

type Entry = unsafe extern "C" fn(*mut u64, *mut u8, usize, u32) -> u64;

pub struct CompiledLoop {
    _allocation: Allocation,
    entry: Entry,
    data_span: usize,
    code_bytes: usize,
    uses_hi_lo: bool,
    rejoins: bool,
}

impl CompiledLoop {
    pub fn compile(spec: Loop<'_>) -> Result<Self, String> {
        let mut writes = [false; STATE_WORDS];
        let mut data_span = 0;
        let mut has_store = false;
        let mut uses_hi_lo = false;
        for operation in spec.body.iter().copied().chain([spec.delay_slot]) {
            let output = match operation {
                Operation::Write { output, expression } => {
                    validate_expression(expression)?;
                    output
                }
                Operation::LoadWord { output, offset } => {
                    data_span = data_span.max(validate_offset(offset)?);
                    output
                }
                Operation::StoreWord { source, offset } => {
                    data_span = data_span.max(validate_offset(offset)?);
                    validate_operand(source)?;
                    has_store = true;
                    continue;
                }
                Operation::DivideSignedWord { dividend, divisor } => {
                    validate_operand(dividend)?;
                    validate_operand(divisor)?;
                    writes[HI] = true;
                    writes[LO] = true;
                    uses_hi_lo = true;
                    continue;
                }
                Operation::ReadHi { output } => {
                    uses_hi_lo = true;
                    output
                }
            };
            *writes[..REGISTER_COUNT]
                .get_mut(output)
                .ok_or("invalid output register")? = output != 0;
        }
        validate_expression(spec.condition)?;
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
            validate_expression(exit.condition)?;
        }

        // Match the released JIT defaults for relocation. Build the host ISA
        // explicitly so an unsupported host can return to ordinary execution.
        let mut flags = settings::builder();
        flags.set("opt_level", "speed").expect("Cranelift setting");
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
        let mut allocation = Allocation(Some(JITModule::new(builder)));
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
        let [registers, data, offset, limit]: [Value; 4] = builder
            .block_params(entry_block)
            .try_into()
            .expect("signature");
        let data = builder.ins().iadd(data, offset);
        let variables: [Variable; STATE_WORDS] = std::array::from_fn(|index| {
            let variable = builder.declare_var(types::I64);
            let value = if index == 0 || (index >= REGISTER_COUNT && !uses_hi_lo) {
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
        });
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
                    emit_operation(&mut builder, &variables, data, operation);
                    let executed = builder.use_var(extra);
                    let incremented = builder.ins().iadd_imm_u(executed, 1);
                    builder.def_var(extra, incremented);
                    builder.ins().jump(resume, &[]);
                    builder.switch_to_block(resume);
                    continue;
                }
                if exit.slot == ExitSlot::Always {
                    emit_operation(&mut builder, &variables, data, operation);
                }
                let resume = builder.create_block();
                let iterations = builder.use_var(count);
                let side = builder.ins().iconst(types::I32, exit_index as i64 + 2);
                let result = [iterations.into(), side.into()];
                if exit.slot == ExitSlot::ExitOnly {
                    let slot = builder.create_block();
                    builder.ins().brif(taken, slot, &[], resume, &[]);
                    builder.switch_to_block(slot);
                    emit_operation(&mut builder, &variables, data, operation);
                    builder.ins().jump(exit_block, &result);
                } else {
                    builder.ins().brif(taken, exit_block, &result, resume, &[]);
                }
                builder.switch_to_block(resume);
                if exit.slot == ExitSlot::ContinueOnly {
                    emit_operation(&mut builder, &variables, data, operation);
                }
            } else {
                emit_operation(&mut builder, &variables, data, operation);
            }
        }
        // Capture the branch decision before the slot can change its inputs.
        let taken = emit_branch(
            &mut builder,
            &variables,
            spec.condition,
            spec.take_when_true,
        );
        emit_operation(&mut builder, &variables, data, spec.delay_slot);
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
        module
            .define_function(id, &mut context)
            .map_err(|error| error.to_string())?;
        module
            .finalize_definitions()
            .map_err(|error| error.to_string())?;
        let code_bytes = context
            .compiled_code()
            .expect("defined function")
            .code_buffer()
            .len();
        let address = module.get_finalized_function(id);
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
        self.call(registers, data, offset, limit)
    }

    pub fn run_with_hi_lo(
        &self,
        registers: &mut [u64; REGISTER_COUNT],
        hi_lo: &mut [u64; 2],
        data: &mut [u8; LINE_BYTES],
        limit: NonZeroU32,
    ) -> LoopProgress {
        let mut state = [0; STATE_WORDS];
        state[..REGISTER_COUNT].copy_from_slice(registers);
        state[REGISTER_COUNT..].copy_from_slice(hi_lo);
        let result = self.call(&mut state, data, 0, limit);
        registers.copy_from_slice(&state[..REGISTER_COUNT]);
        hi_lo.copy_from_slice(&state[REGISTER_COUNT..]);
        result
    }

    fn call(
        &self,
        registers: &mut [u64],
        data: &mut [u8; LINE_BYTES],
        offset: u8,
        limit: NonZeroU32,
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
        // SAFETY: The two disjoint mutable arrays remain live during this
        // borrow. Code can address only validated constant offsets within the
        // arrays, runs a finite loop, and cannot retain the pointers or call out.
        let result = unsafe {
            (self.entry)(
                registers.as_mut_ptr(),
                data.as_mut_ptr(),
                usize::from(offset),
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

fn validate_offset(offset: u8) -> Result<usize, &'static str> {
    let end = usize::from(offset) + 4;
    (end <= LINE_BYTES)
        .then_some(end)
        .ok_or("invalid word offset")
}

fn validate_operand(operand: Operand) -> Result<(), &'static str> {
    match operand {
        Operand::Register(index) if index >= REGISTER_COUNT => Err("invalid input register"),
        _ => Ok(()),
    }
}

fn validate_expression(expression: Expression) -> Result<(), &'static str> {
    match expression {
        Expression::Value(value) => validate_operand(value),
        Expression::Binary(_, left, right) => {
            validate_operand(left)?;
            validate_operand(right)
        }
    }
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

fn emit_operation(
    builder: &mut FunctionBuilder<'_>,
    registers: &[Variable; STATE_WORDS],
    data: Value,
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
    };
    if output != 0 {
        builder.def_var(registers[output], value);
    }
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
                    &mut hi_lo,
                    &mut [0; LINE_BYTES],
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
