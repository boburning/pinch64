// SPDX-License-Identifier: GPL-3.0-or-later

//! Compiles straight-line RSP scalar segments, one entry each, on a
//! borrowed register file and the DMEM bank of a [`Host`]. The caller decodes
//! guest words, owns timing and control flow, and checks that the block's
//! words are still in IMEM. Words the generated code does not implement are
//! [`Operation::Call`]s to the host, in program order. The code runs to
//! completion with no guest pointers or persistent entry points.

use cranelift_codegen::Context;
use cranelift_codegen::ir::{
    AbiParam, Block, InstBuilder, MemFlagsData, Value, condcodes::IntCC, types,
};
use cranelift_frontend::{FunctionBuilder, FunctionBuilderContext, Variable};
use cranelift_jit::JITModule;
use cranelift_module::{FuncId, Module};

use super::{Allocation, host_module};

const REGISTERS: usize = 32;
const DMEM_BYTES: usize = 0x1000;
const DMEM_MASK: i64 = (DMEM_BYTES - 1) as i64;

/// A register index below 32, or an immediate.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Operand {
    Register(u8),
    Immediate(u32),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Alu {
    Add,
    Subtract,
    And,
    Or,
    Xor,
    Nor,
    SignedLessThan,
    UnsignedLessThan,
    /// Shift the left operand by the low five bits of the right one.
    ShiftLeft,
    ShiftRightLogical,
    ShiftRightArithmetic,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Width {
    Byte,
    Halfword,
    Word,
}

impl Width {
    fn bytes(self) -> i64 {
        match self {
            Self::Byte => 1,
            Self::Halfword => 2,
            Self::Word => 4,
        }
    }

    fn integer(self) -> types::Type {
        match self {
            Self::Byte => types::I8,
            Self::Halfword => types::I16,
            Self::Word => types::I32,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Condition {
    Equal,
    NotEqual,
    /// Signed comparisons of the left operand with zero.
    LessThanZero,
    GreaterEqualZero,
    LessEqualZero,
    GreaterThanZero,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Operation {
    /// Register zero discards the result.
    Alu {
        output: u8,
        alu: Alu,
        left: Operand,
        right: Operand,
    },
    /// Read big-endian bytes at `(base + offset) mod 4096`, each byte
    /// wrapping within DMEM, then extend to a word.
    Load {
        output: u8,
        base: u8,
        offset: i16,
        width: Width,
        signed: bool,
    },
    /// Write the low bytes of `source` in big-endian order, wrapping as Load.
    Store {
        source: u8,
        base: u8,
        offset: i16,
        width: Width,
    },
    /// Record a branch decision from the current register values.
    /// The segment's result holds its last decision.
    Decide {
        condition: Condition,
        left: u8,
        right: u8,
    },
    /// Record the current value of a register as a jump target.
    /// The segment's result holds its last target.
    Target { register: u8 },
    /// Call [`Host::call`] with `index` and the value of `input`, then
    /// write its result to `output`. Register zero reads zero and discards.
    Call { index: u32, input: u8, output: u8 },
}

/// The state a compiled segment borrows beyond the scalar registers.
pub trait Host {
    /// The DMEM bank that loads and stores address.
    fn dmem(&mut self) -> &mut [u8; DMEM_BYTES];
    /// Run call `index` with its input register's value and return the
    /// value for its output register.
    fn call(&mut self, index: u32, operand: u32) -> u32;
}

/// What generated code reads after each call: the current DMEM bank.
#[repr(C)]
struct Frame<H> {
    dmem: *mut u8,
    host: *mut H,
}

/// Called from generated code with the segment's frame.
extern "C" fn call_host<H: Host>(frame: *mut Frame<H>, index: u32, operand: u32) -> u32 {
    // SAFETY: `CompiledBlock::run` passes a frame that lives for the whole
    // call and holds the only pointer to its host. Generated code holds no
    // reference to the host itself, and it reloads the DMEM pointer from
    // the frame after every call, so the pointer derived here replaces any
    // earlier one before it is used.
    let frame = unsafe { &mut *frame };
    let host = unsafe { &mut *frame.host };
    let result = host.call(index, operand);
    frame.dmem = host.dmem().as_mut_ptr();
    result
}

/// A block's recorded decision and target.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Outcome {
    pub taken: bool,
    pub target: u32,
}

type Entry = unsafe extern "C" fn(*mut u32, *mut u8, *const u8) -> u64;

/// Straight-line segments compiled together. Each segment is one entry.
pub struct CompiledBlock {
    _allocation: Allocation,
    entries: Vec<Entry>,
    code_bytes: usize,
}

impl CompiledBlock {
    pub fn compile(segments: &[&[Operation]]) -> Result<Self, String> {
        let mut allocation = host_module()?;
        let module = allocation.0.as_mut().expect("new module");
        let mut context = module.make_context();
        let mut frontend = FunctionBuilderContext::new();
        let mut ids = Vec::with_capacity(segments.len());
        let mut code_bytes = 0;
        for operations in segments {
            let id = define(module, &mut context, &mut frontend, operations)?;
            code_bytes += context
                .compiled_code()
                .expect("defined function")
                .code_buffer()
                .len();
            module.clear_context(&mut context);
            ids.push(id);
        }
        module
            .finalize_definitions()
            .map_err(|error| error.to_string())?;
        let entries = ids
            .into_iter()
            .map(|id| {
                let address = module.get_finalized_function(id);
                // SAFETY: This finalized function has exactly the Entry
                // signature using the native platform ABI. Allocation owns it
                // for all calls.
                unsafe { std::mem::transmute::<*const u8, Entry>(address) }
            })
            .collect();
        Ok(Self {
            _allocation: allocation,
            entries,
            code_bytes,
        })
    }

    pub fn code_bytes(&self) -> usize {
        self.code_bytes
    }

    /// Run one segment. Panics if `segment` is out of range.
    pub fn run<H: Host>(
        &self,
        segment: usize,
        registers: &mut [u32; REGISTERS],
        host: &mut H,
    ) -> Outcome {
        let entry = self.entries[segment];
        let host: *mut H = host;
        let mut frame = Frame {
            // SAFETY: `host` comes from a live exclusive reference.
            dmem: unsafe { &mut *host }.dmem().as_mut_ptr(),
            host,
        };
        let call: extern "C" fn(*mut Frame<H>, u32, u32) -> u32 = call_host::<H>;
        // SAFETY: The register file and the host are disjoint and live
        // throughout the call. Register indices were validated at compile
        // time and every DMEM access masks its address within the bank.
        // The code is straight-line, reaches the host only through
        // `call_host` with this frame, and retains no pointer.
        let result = unsafe {
            entry(
                registers.as_mut_ptr(),
                (&raw mut frame).cast(),
                call as *const u8,
            )
        };
        Outcome {
            taken: result & 1 != 0,
            target: (result >> 32) as u32,
        }
    }
}

/// Declare and define one segment's function in `module`, leaving its
/// compiled code in `context`.
fn define(
    module: &mut JITModule,
    context: &mut Context,
    frontend: &mut FunctionBuilderContext,
    operations: &[Operation],
) -> Result<FuncId, String> {
    let mut reads = [false; REGISTERS];
    let mut writes = [false; REGISTERS];
    let mut read = |register: u8| -> Result<(), String> {
        *reads
            .get_mut(usize::from(register))
            .ok_or("invalid input register")? |= register != 0;
        Ok(())
    };
    for operation in operations {
        let output = match *operation {
            Operation::Alu {
                output,
                left,
                right,
                ..
            } => {
                for operand in [left, right] {
                    if let Operand::Register(register) = operand {
                        read(register)?;
                    }
                }
                output
            }
            Operation::Load { output, base, .. } => {
                read(base)?;
                output
            }
            Operation::Store { source, base, .. } => {
                read(source)?;
                read(base)?;
                continue;
            }
            Operation::Decide { left, right, .. } => {
                read(left)?;
                read(right)?;
                continue;
            }
            Operation::Target { register } => {
                read(register)?;
                continue;
            }
            Operation::Call { input, output, .. } => {
                read(input)?;
                output
            }
        };
        *writes
            .get_mut(usize::from(output))
            .ok_or("invalid output register")? |= output != 0;
    }

    let target = module.target_config();
    let pointer_type = target.pointer_type();
    let mut signature = module.make_signature();
    signature
        .params
        .extend([pointer_type, pointer_type, pointer_type].map(AbiParam::new));
    signature.returns.push(AbiParam::new(types::I64));
    let id = module
        .declare_anonymous_function(&signature)
        .map_err(|error| error.to_string())?;
    context.func.signature = signature;
    let mut builder = FunctionBuilder::new(&mut context.func, frontend);
    let entry_block = builder.create_block();
    builder.append_block_params_for_function_params(entry_block);
    builder.switch_to_block(entry_block);
    let [registers, frame, call]: [Value; 3] = builder
        .block_params(entry_block)
        .try_into()
        .expect("signature");
    let dmem = builder.declare_var(pointer_type);
    let pointer = builder
        .ins()
        .load(pointer_type, MemFlagsData::trusted(), frame, 0);
    builder.def_var(dmem, pointer);
    let mut call_signature = module.make_signature();
    call_signature.params.extend([
        AbiParam::new(pointer_type),
        AbiParam::new(types::I32),
        AbiParam::new(types::I32),
    ]);
    call_signature.returns.push(AbiParam::new(types::I32));
    let call_signature = builder.import_signature(call_signature);
    let variables: [Variable; REGISTERS] = std::array::from_fn(|index| {
        let variable = builder.declare_var(types::I32);
        let value = if reads[index] || writes[index] {
            builder.ins().load(
                types::I32,
                MemFlagsData::trusted(),
                registers,
                (index * 4) as i32,
            )
        } else {
            builder.ins().iconst(types::I32, 0)
        };
        builder.def_var(variable, value);
        variable
    });
    let taken = builder.declare_var(types::I32);
    let jump = builder.declare_var(types::I32);
    let zero = builder.ins().iconst(types::I32, 0);
    builder.def_var(taken, zero);
    builder.def_var(jump, zero);
    let mut emitter = Emitter {
        builder,
        variables,
        dmem,
        pointer_type,
    };
    for &operation in operations {
        match operation {
            Operation::Decide {
                condition,
                left,
                right,
            } => {
                let decision = emitter.decide(condition, left, right);
                emitter.builder.def_var(taken, decision);
            }
            Operation::Target { register } => {
                let value = emitter.register(register);
                emitter.builder.def_var(jump, value);
            }
            Operation::Call {
                index,
                input,
                output,
            } => {
                let operand = emitter.register(input);
                let index = emitter.builder.ins().iconst(types::I32, i64::from(index));
                let inst = emitter.builder.ins().call_indirect(
                    call_signature,
                    call,
                    &[frame, index, operand],
                );
                let result = emitter.builder.inst_results(inst)[0];
                emitter.write(output, result);
                // The host may have moved the bank's pointer.
                let pointer =
                    emitter
                        .builder
                        .ins()
                        .load(pointer_type, MemFlagsData::trusted(), frame, 0);
                emitter.builder.def_var(dmem, pointer);
            }
            _ => emitter.operation(operation),
        }
    }
    let mut builder = emitter.builder;
    for (index, variable) in variables.into_iter().enumerate() {
        if writes[index] {
            let value = builder.use_var(variable);
            builder.ins().store(
                MemFlagsData::trusted(),
                value,
                registers,
                (index * 4) as i32,
            );
        }
    }
    let decision = builder.use_var(taken);
    let decision = builder.ins().uextend(types::I64, decision);
    let target_value = builder.use_var(jump);
    let target_value = builder.ins().uextend(types::I64, target_value);
    let target_value = builder.ins().ishl_imm_u(target_value, 32);
    let result = builder.ins().bor(decision, target_value);
    builder.ins().return_(&[result]);
    builder.seal_all_blocks();
    builder.finalize(target);
    module
        .define_function(id, context)
        .map_err(|error| error.to_string())?;
    Ok(id)
}

struct Emitter<'a> {
    builder: FunctionBuilder<'a>,
    variables: [Variable; REGISTERS],
    dmem: Variable,
    pointer_type: types::Type,
}

impl Emitter<'_> {
    fn register(&mut self, register: u8) -> Value {
        if register == 0 {
            self.builder.ins().iconst(types::I32, 0)
        } else {
            self.builder.use_var(self.variables[usize::from(register)])
        }
    }

    fn operand(&mut self, operand: Operand) -> Value {
        match operand {
            Operand::Register(register) => self.register(register),
            Operand::Immediate(value) => self.builder.ins().iconst(types::I32, i64::from(value)),
        }
    }

    fn write(&mut self, register: u8, value: Value) {
        if register != 0 {
            self.builder
                .def_var(self.variables[usize::from(register)], value);
        }
    }

    fn decide(&mut self, condition: Condition, left: u8, right: u8) -> Value {
        let left = self.register(left);
        let right = self.register(right);
        let (compare, right) = match condition {
            Condition::Equal => (IntCC::Equal, right),
            Condition::NotEqual => (IntCC::NotEqual, right),
            Condition::LessThanZero => (
                IntCC::SignedLessThan,
                self.builder.ins().iconst(types::I32, 0),
            ),
            Condition::GreaterEqualZero => (
                IntCC::SignedGreaterThanOrEqual,
                self.builder.ins().iconst(types::I32, 0),
            ),
            Condition::LessEqualZero => (
                IntCC::SignedLessThanOrEqual,
                self.builder.ins().iconst(types::I32, 0),
            ),
            Condition::GreaterThanZero => (
                IntCC::SignedGreaterThan,
                self.builder.ins().iconst(types::I32, 0),
            ),
        };
        let decision = self.builder.ins().icmp(compare, left, right);
        self.builder.ins().uextend(types::I32, decision)
    }

    fn operation(&mut self, operation: Operation) {
        match operation {
            Operation::Alu {
                output,
                alu,
                left,
                right,
            } => {
                let left = self.operand(left);
                let right = self.operand(right);
                let value = self.alu(alu, left, right);
                self.write(output, value);
            }
            Operation::Load {
                output,
                base,
                offset,
                width,
                signed,
            } => {
                let address = self.address(base, offset);
                let value = self.load(address, width);
                let value = match (width, signed) {
                    (Width::Word, _) => value,
                    (_, true) => self.builder.ins().sextend(types::I32, value),
                    (_, false) => self.builder.ins().uextend(types::I32, value),
                };
                self.write(output, value);
            }
            Operation::Store {
                source,
                base,
                offset,
                width,
            } => {
                let address = self.address(base, offset);
                let value = self.register(source);
                let value = if width == Width::Word {
                    value
                } else {
                    self.builder.ins().ireduce(width.integer(), value)
                };
                self.store(address, value, width);
            }
            Operation::Decide { .. } | Operation::Target { .. } | Operation::Call { .. } => {
                unreachable!("emitted by the segment")
            }
        }
    }

    fn alu(&mut self, alu: Alu, left: Value, right: Value) -> Value {
        let ins = self.builder.ins();
        match alu {
            Alu::Add => ins.iadd(left, right),
            Alu::Subtract => ins.isub(left, right),
            Alu::And => ins.band(left, right),
            Alu::Or => ins.bor(left, right),
            Alu::Xor => ins.bxor(left, right),
            Alu::Nor => {
                let either = ins.bor(left, right);
                self.builder.ins().bnot(either)
            }
            Alu::SignedLessThan | Alu::UnsignedLessThan => {
                let compare = if alu == Alu::SignedLessThan {
                    IntCC::SignedLessThan
                } else {
                    IntCC::UnsignedLessThan
                };
                let result = ins.icmp(compare, left, right);
                self.builder.ins().uextend(types::I32, result)
            }
            Alu::ShiftLeft | Alu::ShiftRightLogical | Alu::ShiftRightArithmetic => {
                let count = ins.band_imm_u(right, 31);
                let ins = self.builder.ins();
                match alu {
                    Alu::ShiftLeft => ins.ishl(left, count),
                    Alu::ShiftRightLogical => ins.ushr(left, count),
                    _ => ins.sshr(left, count),
                }
            }
        }
    }

    /// The DMEM offset `(base + offset) mod 4096` in the pointer type.
    fn address(&mut self, base: u8, offset: i16) -> Value {
        let base = self.register(base);
        let address = self.builder.ins().iadd_imm_s(base, i64::from(offset));
        let address = self.builder.ins().band_imm_u(address, DMEM_MASK);
        let pointer_type = self.pointer_type;
        if pointer_type == types::I32 {
            address
        } else {
            self.builder.ins().uextend(pointer_type, address)
        }
    }

    /// Branch to `fast` when an access of `width` bytes at `address` stays
    /// inside DMEM, otherwise to `wrap`; both continue at the returned join.
    fn split(&mut self, address: Value, width: Width) -> (Block, Block, Block) {
        let fast = self.builder.create_block();
        let wrap = self.builder.create_block();
        let join = self.builder.create_block();
        let fits = self.builder.ins().icmp_imm_u(
            IntCC::UnsignedLessThanOrEqual,
            address,
            DMEM_BYTES as i64 - width.bytes(),
        );
        self.builder.ins().brif(fits, fast, &[], wrap, &[]);
        (fast, wrap, join)
    }

    fn load(&mut self, address: Value, width: Width) -> Value {
        let memory = MemFlagsData::new();
        if width == Width::Byte {
            let byte_address = self.dmem_address(address);
            return self.builder.ins().load(types::I8, memory, byte_address, 0);
        }
        let integer = width.integer();
        let (fast, wrap, join) = self.split(address, width);
        let result = self.builder.append_block_param(join, integer);

        self.builder.switch_to_block(fast);
        let pointer = self.dmem_address(address);
        let value = self.builder.ins().load(integer, memory, pointer, 0);
        let value = big_endian(&mut self.builder, value);
        self.builder.ins().jump(join, &[value.into()]);

        self.builder.switch_to_block(wrap);
        let mut value = self.builder.ins().iconst(integer, 0);
        for index in 0..width.bytes() {
            let pointer = self.byte_pointer(address, index);
            let byte = self.builder.ins().load(types::I8, memory, pointer, 0);
            let byte = self.builder.ins().uextend(integer, byte);
            let shift = 8 * (width.bytes() - 1 - index);
            let byte = self.builder.ins().ishl_imm_u(byte, shift);
            value = self.builder.ins().bor(value, byte);
        }
        self.builder.ins().jump(join, &[value.into()]);

        self.builder.switch_to_block(join);
        result
    }

    fn store(&mut self, address: Value, value: Value, width: Width) {
        let memory = MemFlagsData::new();
        if width == Width::Byte {
            let pointer = self.dmem_address(address);
            self.builder.ins().store(memory, value, pointer, 0);
            return;
        }
        let (fast, wrap, join) = self.split(address, width);

        self.builder.switch_to_block(fast);
        let pointer = self.dmem_address(address);
        let swapped = big_endian(&mut self.builder, value);
        self.builder.ins().store(memory, swapped, pointer, 0);
        self.builder.ins().jump(join, &[]);

        self.builder.switch_to_block(wrap);
        for index in 0..width.bytes() {
            let pointer = self.byte_pointer(address, index);
            let shift = 8 * (width.bytes() - 1 - index);
            let byte = self.builder.ins().ushr_imm_u(value, shift);
            let byte = self.builder.ins().ireduce(types::I8, byte);
            self.builder.ins().store(memory, byte, pointer, 0);
        }
        self.builder.ins().jump(join, &[]);

        self.builder.switch_to_block(join);
    }

    fn dmem_address(&mut self, offset: Value) -> Value {
        let dmem = self.builder.use_var(self.dmem);
        self.builder.ins().iadd(dmem, offset)
    }

    fn byte_pointer(&mut self, address: Value, index: i64) -> Value {
        let address = self.builder.ins().iadd_imm_s(address, index);
        let address = self.builder.ins().band_imm_u(address, DMEM_MASK);
        self.dmem_address(address)
    }
}

fn big_endian(builder: &mut FunctionBuilder<'_>, value: Value) -> Value {
    if cfg!(target_endian = "little") {
        builder.ins().bswap(value)
    } else {
        value
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// DMEM and a log of calls; each call returns its operand plus one and
    /// moves the bank, as a host may.
    struct Bank {
        dmem: Box<[u8; DMEM_BYTES]>,
        calls: Vec<(u32, u32)>,
    }

    impl Bank {
        fn new() -> Self {
            Self {
                dmem: Box::new([0; DMEM_BYTES]),
                calls: Vec::new(),
            }
        }
    }

    impl Host for Bank {
        fn dmem(&mut self) -> &mut [u8; DMEM_BYTES] {
            &mut self.dmem
        }

        fn call(&mut self, index: u32, operand: u32) -> u32 {
            self.calls.push((index, operand));
            self.dmem[0] = index as u8;
            self.dmem = self.dmem.clone();
            operand + 1
        }
    }

    #[test]
    fn segments_share_a_module_and_run_independently() {
        let add = |output, value| Operation::Alu {
            output,
            alu: Alu::Add,
            left: Operand::Register(output),
            right: Operand::Immediate(value),
        };
        let block = CompiledBlock::compile(&[&[add(1, 5)], &[], &[add(1, 7), add(2, 1)]])
            .expect("RSP block must compile on the test host");
        let mut registers = [0; 32];
        let mut bank = Bank::new();
        block.run(2, &mut registers, &mut bank);
        block.run(0, &mut registers, &mut bank);
        assert_eq!(block.run(1, &mut registers, &mut bank), Outcome::default());
        assert_eq!(registers[1..3], [12, 1]);
        assert!(CompiledBlock::compile(&[]).is_ok());
    }

    #[test]
    fn wrapped_accesses_stay_inside_dmem_in_big_endian_order() {
        let block = CompiledBlock::compile(&[&[
            Operation::Load {
                output: 2,
                base: 1,
                offset: 0x7ff,
                width: Width::Word,
                signed: false,
            },
            Operation::Store {
                source: 2,
                base: 0,
                offset: -2,
                width: Width::Word,
            },
            Operation::Load {
                output: 3,
                base: 1,
                offset: 0x7ff,
                width: Width::Halfword,
                signed: true,
            },
            Operation::Decide {
                condition: Condition::LessThanZero,
                left: 3,
                right: 0,
            },
            Operation::Target { register: 2 },
        ]])
        .expect("RSP block must compile on the test host");
        let mut registers = [0; 32];
        registers[1] = 0x8000_07ff; // 0x7ff + 0x7ff = 0xffe
        let mut bank = Bank::new();
        bank.dmem[0xffe..].copy_from_slice(&[0x81, 0x02]);
        bank.dmem[..2].copy_from_slice(&[0x03, 0x04]);
        let outcome = block.run(0, &mut registers, &mut bank);
        let dmem = &bank.dmem;
        assert_eq!(registers[2], 0x8102_0304);
        assert_eq!(registers[3], 0xffff_8102);
        assert_eq!(
            outcome,
            Outcome {
                taken: true,
                target: 0x8102_0304
            }
        );
        // The store at -2 wraps to 0xffe and writes the same bytes back.
        assert_eq!(dmem[0xffe..], [0x81, 0x02]);
        assert_eq!(dmem[..2], [0x03, 0x04]);
    }

    #[test]
    fn calls_run_in_order_between_generated_operations() {
        let block = CompiledBlock::compile(&[&[
            Operation::Alu {
                output: 1,
                alu: Alu::Add,
                left: Operand::Register(1),
                right: Operand::Immediate(10),
            },
            Operation::Call {
                index: 7,
                input: 1,
                output: 2,
            },
            // Reads the bank the call left, at its new address.
            Operation::Load {
                output: 3,
                base: 0,
                offset: 0,
                width: Width::Byte,
                signed: false,
            },
            Operation::Call {
                index: 9,
                input: 2,
                output: 0,
            },
            Operation::Store {
                source: 2,
                base: 0,
                offset: 4,
                width: Width::Word,
            },
            Operation::Decide {
                condition: Condition::NotEqual,
                left: 2,
                right: 0,
            },
        ]])
        .expect("RSP block must compile on the test host");
        let mut registers = [0; 32];
        registers[1] = 5;
        let mut bank = Bank::new();
        let outcome = block.run(0, &mut registers, &mut bank);
        assert_eq!(bank.calls, [(7, 15), (9, 16)]);
        assert_eq!(registers[1..4], [15, 16, 7]);
        assert_eq!(bank.dmem[..8], [9, 0, 0, 0, 0, 0, 0, 16]);
        assert!(outcome.taken);
    }
}
