// SPDX-License-Identifier: GPL-3.0-or-later

//! Compiles a straight-line RSP block into one function on a
//! borrowed register file and the [`Banks`] of a [`Host`]. The caller decodes
//! guest words, owns timing and control flow, and checks that the block's
//! words are still in IMEM. Words the generated code does not implement are
//! [`Operation::Call`]s to the host, in program order. The code runs to
//! completion with no guest pointers or persistent entry points.

use std::{marker::PhantomData, mem::MaybeUninit};

use cranelift_codegen::Context;
use cranelift_codegen::ir::{
    AbiParam, Block, InstBuilder, MemFlagsData, Value, condcodes::IntCC, types,
};
use cranelift_frontend::{FunctionBuilder, FunctionBuilderContext, Variable};
use cranelift_jit::JITModule;
use cranelift_module::{FuncId, Module};

use super::{Allocation, CompileError, finish_code, host_module};

mod marks;
mod vectors;
pub use vectors::{Comparison, Logic, ProductKind, Vector, VectorOp};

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

/// Contiguous transfers use their nominal width in bytes. Loads stop
/// at the vector end and stores wrap their source. At width 16 both
/// stop at the DMEM row end. LRV takes bytes before the address in that
/// row. Packed loads replace all eight lanes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TransferKind {
    Load(u8),
    Store(u8),
    /// Load from the beginning of the row into the tail of the vector.
    Lrv,
    Lpv,
    Luv,
}

impl TransferKind {
    /// The x86 backend can request a byte-shuffle libcall without
    /// SSSE3. This JIT does not install that libcall.
    pub fn supported(self) -> bool {
        match self {
            Self::Load(16) | Self::Store(16) | Self::Lrv | Self::Lpv | Self::Luv => {
                #[cfg(target_arch = "x86_64")]
                {
                    std::is_x86_feature_detected!("ssse3")
                }
                #[cfg(not(target_arch = "x86_64"))]
                {
                    cfg!(all(target_arch = "aarch64", target_endian = "little"))
                }
            }
            Self::Load(bytes) | Self::Store(bytes) => matches!(bytes, 1 | 2 | 4 | 8),
        }
    }
}

/// An LWC2 or SWC2 transfer. The caller scales the signed displacement.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Transfer {
    pub base: u8,
    pub offset: i16,
    pub vector: u8,
    pub element: u8,
    pub kind: TransferKind,
}

impl Transfer {
    fn validate(self) -> Result<(), String> {
        if self.vector >= 32 || self.element >= 16 || !self.kind.supported() {
            return Err("invalid RSP vector transfer".to_owned());
        }
        Ok(())
    }

    fn is_store(self) -> bool {
        matches!(self.kind, TransferKind::Store(_))
    }
}

/// Start of an MFC2 or MTC2 halfword, in guest byte order.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct VectorByte {
    pub register: u8,
    pub element: u8,
}

impl VectorByte {
    pub const SUPPORTED: bool = cfg!(any(
        target_arch = "x86_64",
        all(target_arch = "aarch64", target_endian = "little")
    ));

    fn validate(self) -> Result<(), String> {
        if !Self::SUPPORTED || self.register >= 32 || self.element >= 16 {
            return Err("invalid RSP scalar move".to_owned());
        }
        Ok(())
    }
}

/// A vector control register after decoding its aliases.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Control {
    Vco,
    Vcc,
    Vce,
}

/// What one vector word leaves in a slice of the accumulator or in VD.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Slice {
    Keep,
    Clear,
    Join,
}

/// Words that write one lane of VD.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Lane {
    Move,
    /// Take the last output and leave an input for a double word.
    High,
    Single,
    Double,
}

/// An update of the host's second banks. A scalar mask is a word, and
/// register zero has none. Addresses come from the guest's registers.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Mark {
    Join {
        output: u8,
        left: u8,
        right: u8,
    },
    /// Any mark in the bytes marks the whole register.
    Load {
        output: u8,
        base: u8,
        offset: i16,
        width: Width,
    },
    Store {
        source: u8,
        base: u8,
        offset: i16,
        width: Width,
    },
    Transfer(Transfer),
    ReadVector {
        output: u8,
        source: VectorByte,
    },
    WriteVector {
        input: u8,
        destination: VectorByte,
    },
    ReadControl {
        output: u8,
        source: Control,
    },
    /// Join the masks of VS and the routed VT, of the accumulator, or of both.
    /// `high` names the two upper slices, which always hold the same mask.
    Vector {
        vd: u8,
        vs: u8,
        vt: u8,
        element: u8,
        sources: bool,
        accumulator: bool,
        high: Slice,
        low: Slice,
        output: Slice,
    },
    Lane {
        kind: Lane,
        vd: u8,
        lane: u8,
        vt: u8,
        element: u8,
    },
    ReadAccumulator {
        vd: u8,
        element: u8,
    },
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
    /// Write the supplied SP_STATUS value to the destination register.
    ReadStatus { output: u8 },
    /// Record a branch decision from the current register values.
    /// The block's result holds its last decision.
    Decide {
        condition: Condition,
        left: u8,
        right: u8,
    },
    /// Record the current value of a register as a jump target.
    /// The block's result holds its last target.
    Target { register: u8 },
    /// Update eight lanes, the affected accumulator slices and flags.
    Vector(Vector),
    /// Move bytes between DMEM and a vector register.
    Transfer(Transfer),
    /// Read two bytes, wrapping at the vector end, and sign-extend.
    ReadVector { output: u8, source: VectorByte },
    /// Write the low halfword, stopping at the vector end.
    WriteVector { input: u8, destination: VectorByte },
    /// Read a vector control register without consuming its flags.
    ReadControl { output: u8, source: Control },
    /// End a segment. Leave the block here when the segment's last decision was
    /// taken or when [`CompiledBlock::run`]'s limit is below `needs`. A jump
    /// is no decision.
    Boundary { needs: u32 },
    /// Call [`Host::call`] with `index` and the value of `input`, then
    /// write its result to `output`. Register zero reads zero and discards.
    Call { index: u32, input: u8, output: u8 },
    /// Save the low half of an address for a later pair in this segment.
    SaveBase(u8),
    /// Pass two addresses to the host, earlier one in the low half.
    CallPair { index: u32, input: u8 },
    /// Update the banks of [`Host::marks`]. No effect on the guest's.
    Mark(Mark),
}

/// The disjoint storage a block borrows between host calls. Lane zero is
/// the first element. Lane values have native byte order.
pub struct Banks<'a> {
    pub dmem: &'a mut [u8; DMEM_BYTES],
    pub vectors: &'a mut [[u16; 8]; 32],
    /// High, middle and low slices in that order.
    pub accumulator: &'a mut [[u16; 8]; 3],
    /// Packed VCO. Bit i carries into lane i for lanes 0..8.
    pub vco: &'a mut u16,
    /// Packed VCC. Bit i selects VS in lane i of VMRG.
    pub vcc: &'a mut u16,
    /// VCE has one extension bit per lane.
    pub vce: &'a mut u8,
    /// The high half of a double-precision input with bit 16 set, or zero, and
    /// the high half of the divider's last result.
    pub divider: &'a mut [u32; 2],
}

/// Banks for [`Operation::Mark`] and one mask for each scalar register.
/// The divider holds the masks of its pending input and of its last output.
pub struct MarkBanks<'a> {
    pub banks: Banks<'a>,
    pub scalars: &'a mut [u32; REGISTERS],
}

/// The state a compiled block borrows beyond the scalar registers.
pub trait Host {
    /// What the call indices of one block mean.
    type Calls;
    /// The current banks, which may move during a call.
    fn banks(&mut self) -> Banks<'_>;
    /// The second banks, disjoint from the first ones. Required to run a block
    /// with an [`Operation::Mark`].
    fn marks(&mut self) -> Option<MarkBanks<'_>> {
        None
    }
    /// Run call `index` with its input register's value and return the
    /// value for its output register. It is called from generated code, so a
    /// panic here aborts the process.
    fn call(&mut self, calls: &Self::Calls, index: u32, operand: u32) -> u32;
}

/// The DMEM pointer is first. All other offsets use `offset_of!`.
#[repr(C)]
struct Frame<H, C = ()> {
    dmem: *mut u8,
    vectors: *mut [u16; 8],
    accumulator: *mut [u16; 8],
    vco: *mut u16,
    vcc: *mut u16,
    vce: *mut u8,
    divider: *mut u32,
    host: *mut H,
    calls: *const C,
}

impl<H: Host> Frame<H, H::Calls> {
    fn new(host: *mut H, banks: Banks<'_>, calls: *const H::Calls) -> Self {
        Self {
            dmem: banks.dmem.as_mut_ptr(),
            vectors: banks.vectors.as_mut_ptr(),
            accumulator: banks.accumulator.as_mut_ptr(),
            vco: banks.vco,
            vcc: banks.vcc,
            vce: banks.vce,
            divider: banks.divider.as_mut_ptr(),
            host,
            calls,
        }
    }
}

/// The guest's banks and, once a block uses them, the second ones. Generated
/// code reaches all of it from the address of the guest's frame.
#[repr(C)]
struct Frames<H, C = ()> {
    guest: Frame<H, C>,
    /// Initialized unless `scalars` is null. Its calls are never used.
    marks: MaybeUninit<Frame<H, C>>,
    scalars: *mut u32,
}

impl<H: Host> Frames<H, H::Calls> {
    /// Take the current second banks from `host`, which is the guest frame's.
    fn take_marks(&mut self, host: &mut H) {
        let MarkBanks { banks, scalars } = host.marks().expect("a host with marks");
        let frame = Frame::new(self.guest.host, banks, self.guest.calls);
        self.marks.write(frame);
        self.scalars = scalars.as_mut_ptr();
    }
}

/// Called from generated code with the block's frame.
extern "C" fn call_host<H: Host, const REFRESH: bool>(
    frame: *mut Frames<H, H::Calls>,
    index: u32,
    operand: u32,
) -> u32 {
    // SAFETY: `Runner::run` passes a frame that lives for the whole call,
    // holds the only pointer to its host and borrows the calls. Generated
    // code holds no reference to the host itself. It publishes lane and flag
    // writes before a call. If generated code can access any bank again, REFRESH is
    // set for the whole block and the code reloads from this frame.
    let frame = unsafe { &mut *frame };
    let host = unsafe { &mut *frame.guest.host };
    let calls = unsafe { &*frame.guest.calls };
    let result = host.call(calls, index, operand);
    if REFRESH {
        frame.guest = Frame::new(frame.guest.host, host.banks(), frame.guest.calls);
        if !frame.scalars.is_null() {
            frame.take_marks(host);
        }
    }
    result
}

/// How a block ended.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Outcome {
    /// The boundaries passed.
    pub segment: u32,
    /// The last segment's decision.
    pub taken: bool,
    /// The recorded jump target.
    pub target: u32,
}

type Entry = unsafe extern "C" fn(*mut u32, *mut u8, *const u8, u32, u32) -> u64;

/// One straight-line block compiled as one function.
pub struct CompiledBlock {
    _allocation: Allocation,
    entry: Entry,
    code_bytes: usize,
    refresh_banks: bool,
    /// Whether a callback may move the banks without refreshing the frame.
    leaves_banks: bool,
    marks: bool,
}

impl CompiledBlock {
    pub fn compile(operations: &[Operation]) -> Result<Self, CompileError> {
        let mut allocation = host_module()?;
        let module = allocation.0.as_mut().expect("new module");
        let mut context = module.make_context();
        let mut frontend = FunctionBuilderContext::new();
        let (id, refresh_banks) = lower(module, &mut context, &mut frontend, operations)?;
        let (address, code_bytes) = finish_code(module, id, &mut context)?;
        // SAFETY: This finalized function has exactly the Entry signature
        // using the native platform ABI. Allocation owns it for all calls.
        let entry = unsafe { std::mem::transmute::<*const u8, Entry>(address) };
        Ok(Self {
            _allocation: allocation,
            entry,
            code_bytes,
            refresh_banks,
            marks: operations.iter().any(|op| matches!(op, Operation::Mark(_))),
            leaves_banks: !refresh_banks
                && operations
                    .iter()
                    .any(|op| matches!(op, Operation::Call { .. } | Operation::CallPair { .. })),
        })
    }

    pub fn code_bytes(&self) -> usize {
        self.code_bytes
    }

    /// Run the block alone. See [`Runner`].
    pub fn run<H: Host>(
        &self,
        registers: &mut [u32; REGISTERS],
        host: &mut H,
        calls: &H::Calls,
        status: u32,
        limit: u32,
    ) -> Outcome {
        Runner::new(registers, host, status).run(self, calls, limit)
    }
}

/// Runs blocks one after another on the same borrowed state.
pub struct Runner<'a, H: Host> {
    registers: &'a mut [u32; REGISTERS],
    frame: Frames<H, H::Calls>,
    status: u32,
    /// Whether the last block may have left the frame's bank pointers behind.
    stale: bool,
    host: PhantomData<&'a mut H>,
}

impl<'a, H: Host> Runner<'a, H> {
    /// SP_STATUS must hold `status` through every run. Only the caller
    /// determines when a new observation is due.
    #[inline]
    pub fn new(registers: &'a mut [u32; REGISTERS], host: &'a mut H, status: u32) -> Self {
        let host: *mut H = host;
        // SAFETY: `host` comes from a live exclusive reference.
        let guest = Frame::new(host, unsafe { &mut *host }.banks(), std::ptr::null());
        let frame = Frames {
            guest,
            marks: MaybeUninit::uninit(),
            scalars: std::ptr::null_mut(),
        };
        Self {
            registers,
            frame,
            status,
            stale: false,
            host: PhantomData,
        }
    }

    /// Run `block`, whose call indices `calls` explains. The caller gives
    /// `limit` its unit, which is that of each boundary's `needs`.
    #[inline]
    pub fn run(&mut self, block: &CompiledBlock, calls: &H::Calls, limit: u32) -> Outcome {
        if self.stale {
            // SAFETY: The runner still holds the exclusive borrow of the host,
            // and no other reference to it is live between runs.
            let banks = unsafe { &mut *self.frame.guest.host }.banks();
            self.frame.guest = Frame::new(self.frame.guest.host, banks, calls);
        }
        self.frame.guest.calls = calls;
        if block.marks {
            // SAFETY: As above.
            let host = unsafe { &mut *self.frame.guest.host };
            self.frame.take_marks(host);
        }
        self.stale = block.leaves_banks;
        let call: extern "C" fn(*mut Frames<H, H::Calls>, u32, u32) -> u32 = if block.refresh_banks
        {
            call_host::<H, true>
        } else {
            call_host::<H, false>
        };
        // SAFETY: Status and the limit are passed by value. The register file and host
        // are disjoint and live throughout the call. Every DMEM address
        // is masked into the bank. A full row starts at a multiple of
        // 16 no greater than 4080, so all 16 bytes are in bounds.
        // Register and lane indices were checked at compile time. Each
        // vector access fits a single eight-lane row and does not require
        // SIMD alignment. VCO and VCC accesses each use one aligned u16.
        // VCE accesses only its single byte. The second banks have the same
        // layout, and a block that uses them has just had them taken.
        // At each call_host boundary generated code drops
        // its bank pointers. The callback supplies fresh pointers whenever
        // the code can use them, and the next run otherwise.
        // None escapes this synchronous call.
        let result = unsafe {
            (block.entry)(
                self.registers.as_mut_ptr(),
                (&raw mut self.frame).cast(),
                call as *const u8,
                self.status,
                limit,
            )
        };
        Outcome {
            segment: (result as u32) >> 1,
            taken: result & 1 != 0,
            target: (result >> 32) as u32,
        }
    }
}

/// Lower the function and report whether its callbacks must refresh
/// the frame. The same decision governs the generated reloads.
fn lower(
    module: &mut JITModule,
    context: &mut Context,
    frontend: &mut FunctionBuilderContext,
    operations: &[Operation],
) -> Result<(FuncId, bool), String> {
    // Only skip refreshes when the first call is followed exclusively by
    // scalar register operations or more calls. New operations require
    // fresh bank pointers until explicitly excluded.
    let refresh_banks = operations
        .iter()
        .skip_while(|op| !matches!(op, Operation::Call { .. } | Operation::CallPair { .. }))
        .any(|op| {
            !matches!(
                op,
                Operation::Alu { .. }
                    | Operation::Decide { .. }
                    | Operation::ReadStatus { .. }
                    | Operation::Target { .. }
                    | Operation::Boundary { .. }
                    | Operation::Call { .. }
                    | Operation::SaveBase(_)
                    | Operation::CallPair { .. }
            )
        });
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
            Operation::Transfer(op) => {
                read(op.base)?;
                op.validate()?;
                continue;
            }
            Operation::Vector(op) => {
                op.validate()?;
                continue;
            }
            Operation::Boundary { .. } => continue,
            Operation::Mark(mark) => {
                if let Some(base) = mark.validate()? {
                    read(base)?;
                }
                continue;
            }
            Operation::ReadVector { output, source } => {
                source.validate()?;
                output
            }
            Operation::WriteVector { input, destination } => {
                destination.validate()?;
                read(input)?;
                continue;
            }
            Operation::ReadStatus { output } | Operation::ReadControl { output, .. } => output,
            Operation::SaveBase(input) | Operation::CallPair { input, .. } => {
                read(input)?;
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
    signature.params.extend(
        [
            pointer_type,
            pointer_type,
            pointer_type,
            types::I32,
            types::I32,
        ]
        .map(AbiParam::new),
    );
    signature.returns.push(AbiParam::new(types::I64));
    let id = module
        .declare_anonymous_function(&signature)
        .map_err(|error| error.to_string())?;
    context.func.signature = signature;
    let mut builder = FunctionBuilder::new(&mut context.func, frontend);
    let entry_block = builder.create_block();
    builder.append_block_params_for_function_params(entry_block);
    builder.switch_to_block(entry_block);
    builder.seal_block(entry_block);
    let [registers, frame, call, status, limit]: [Value; 5] = builder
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
        written: [false; REGISTERS],
    };
    let mut vectors = vectors::Vectors::default();
    let mut marks = operations
        .iter()
        .any(|op| matches!(op, Operation::Mark(_)))
        .then(|| marks::Marks::new(&mut emitter, frame));
    let mut segment = 0;
    let mut saved = None;
    for &operation in operations {
        match operation {
            Operation::Boundary { needs } => {
                saved = None;
                vectors.flush(&mut emitter.builder);
                if let Some(marks) = &mut marks {
                    marks.flush(&mut emitter.builder);
                }
                let builder = &mut emitter.builder;
                let [leave, stay] = [builder.create_block(), builder.create_block()];
                let decision = builder.use_var(taken);
                let short =
                    builder
                        .ins()
                        .icmp_imm_u(IntCC::UnsignedLessThan, limit, i64::from(needs));
                let short = builder.ins().uextend(types::I32, short);
                let leaves = builder.ins().bor(decision, short);
                builder.ins().brif(leaves, leave, &[], stay, &[]);
                // Sealing each block at once saves parameters for every
                // register, and most of the compile time with them.
                builder.seal_block(leave);
                builder.seal_block(stay);
                builder.switch_to_block(leave);
                emitter.leave(registers, segment, taken, jump);
                emitter.builder.switch_to_block(stay);
                let zero = emitter.builder.ins().iconst(types::I32, 0);
                emitter.builder.def_var(taken, zero);
                segment += 1;
            }
            Operation::Decide {
                condition,
                left,
                right,
            } => {
                let decision = emitter.decide(condition, left, right);
                emitter.builder.def_var(taken, decision);
            }
            Operation::ReadStatus { output } => emitter.write(output, status),
            Operation::ReadControl { output, source } => {
                let value = vectors.read_control(&mut emitter.builder, frame, source);
                emitter.write(output, value);
            }
            Operation::Target { register } => {
                let value = emitter.register(register);
                emitter.builder.def_var(jump, value);
            }
            Operation::Transfer(op) => {
                let address = emitter.address(op.base, op.offset);
                emitter.move_row(&mut vectors, frame, address, op);
            }
            Operation::Mark(mark) => marks
                .as_mut()
                .expect("declared above")
                .emit(&mut emitter, mark),
            Operation::Vector(op) => {
                vectors.emit(&mut emitter.builder, frame, op);
            }
            Operation::ReadVector { output, source } => {
                let value = vectors.read_scalar(&mut emitter.builder, frame, source);
                emitter.write(output, value);
            }
            Operation::WriteVector { input, destination } => {
                let value = emitter.register(input);
                vectors.write_scalar(&mut emitter.builder, frame, destination, value);
            }
            Operation::SaveBase(input) => saved = Some(emitter.register(input)),
            Operation::Call { index, input, .. } | Operation::CallPair { index, input } => {
                vectors.flush(&mut emitter.builder);
                if let Some(marks) = &mut marks {
                    marks.flush(&mut emitter.builder);
                }
                let mut operand = emitter.register(input);
                let output = if let Operation::Call { output, .. } = operation {
                    output
                } else {
                    let first = saved.take().ok_or("missing earlier base")?;
                    let lo = emitter.builder.ins().band_imm_u(first, 65535);
                    let hi = emitter.builder.ins().ishl_imm_u(operand, 16);
                    operand = emitter.builder.ins().bor(lo, hi);
                    0
                };
                let index = emitter.builder.ins().iconst(types::I32, i64::from(index));
                let inst = emitter.builder.ins().call_indirect(
                    call_signature,
                    call,
                    &[frame, index, operand],
                );
                let result = emitter.builder.inst_results(inst)[0];
                emitter.write(output, result);
                if refresh_banks {
                    // The host may have moved DMEM. Vectors load their
                    // own fresh pointers on first use after the flush.
                    let pointer =
                        emitter
                            .builder
                            .ins()
                            .load(pointer_type, MemFlagsData::trusted(), frame, 0);
                    emitter.builder.def_var(dmem, pointer);
                    if let Some(marks) = &mut marks {
                        marks.refresh(&mut emitter);
                    }
                }
            }
            _ => emitter.operation(operation),
        }
    }
    vectors.flush(&mut emitter.builder);
    if let Some(marks) = &mut marks {
        marks.flush(&mut emitter.builder);
    }
    emitter.leave(registers, segment, taken, jump);
    emitter.builder.finalize(target);
    Ok((id, refresh_banks))
}

struct Emitter<'a> {
    builder: FunctionBuilder<'a>,
    variables: [Variable; REGISTERS],
    dmem: Variable,
    pointer_type: types::Type,
    written: [bool; REGISTERS],
}

impl Emitter<'_> {
    /// Store the registers written so far and return the [`Outcome`].
    fn leave(&mut self, registers: Value, segment: u32, taken: Variable, jump: Variable) {
        let builder = &mut self.builder;
        for (index, variable) in self.variables.into_iter().enumerate() {
            if self.written[index] {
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
        let target = builder.use_var(jump);
        let target = builder.ins().uextend(types::I64, target);
        let target = builder.ins().ishl_imm_u(target, 32);
        let result = builder.ins().bor(decision, target);
        let result = builder.ins().bor_imm_u(result, i64::from(segment) << 1);
        builder.ins().return_(&[result]);
    }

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
            self.written[usize::from(register)] = true;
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
            Operation::ReadStatus { .. }
            | Operation::Boundary { .. }
            | Operation::Decide { .. }
            | Operation::Target { .. }
            | Operation::Call { .. }
            | Operation::SaveBase(_)
            | Operation::CallPair { .. }
            | Operation::ReadControl { .. }
            | Operation::ReadVector { .. }
            | Operation::WriteVector { .. }
            | Operation::Transfer(_)
            | Operation::Mark(_)
            | Operation::Vector(_) => {
                unreachable!("emitted by the block")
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
        self.builder.seal_block(fast);
        self.builder.seal_block(wrap);
        self.builder.set_cold_block(wrap);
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
        self.builder.seal_block(join);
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
        self.builder.seal_block(join);
    }

    /// Move bytes between a vector register and DMEM at `address`.
    fn move_row(
        &mut self,
        vectors: &mut vectors::Vectors,
        frame: Value,
        address: Value,
        op: Transfer,
    ) {
        match op.kind {
            TransferKind::Lpv | TransferKind::Luv => {
                // Each half must fit in DMEM even when the second
                // starts at zero. Never read through the bank end.
                let first = self.builder.ins().band_imm_u(address, DMEM_MASK & !7);
                let next = self.builder.ins().iadd_imm_s(first, 8);
                let next = self.builder.ins().band_imm_u(next, DMEM_MASK);
                let halves = [self.dmem_address(first), self.dmem_address(next)];
                vectors.packed(&mut self.builder, frame, halves, address, op);
            }
            TransferKind::Load(16) | TransferKind::Store(16) | TransferKind::Lrv => {
                let row = self.builder.ins().band_imm_u(address, DMEM_MASK & !15);
                let dmem = self.dmem_address(row);
                vectors.quad(&mut self.builder, frame, dmem, address, op);
            }
            TransferKind::Load(bytes) | TransferKind::Store(bytes) => {
                vectors.before_transfer(&mut self.builder, op.vector, op.is_store());
                self.transfer(frame, address, op, bytes);
            }
        }
    }

    fn transfer(&mut self, frame: Value, address: Value, op: Transfer, bytes: u8) {
        let vectors = self.builder.ins().load(
            self.pointer_type,
            MemFlagsData::trusted(),
            frame,
            std::mem::offset_of!(Frame<()>, vectors) as i32,
        );
        // Both banks hold bytes in guest order except that each vector
        // lane is a native u16. Resolve the element mapping at compile time.
        let count = if op.is_store() {
            bytes
        } else {
            bytes.min(16 - op.element)
        };
        let memory = MemFlagsData::new();
        for i in 0..count {
            let element = (op.element + i) & 15;
            let byte = element ^ u8::from(cfg!(target_endian = "little"));
            let offset = i32::from(op.vector) * 16 + i32::from(byte);
            let dmem = self.byte_pointer(address, i64::from(i));
            let (src, from, dst, to) = if op.is_store() {
                (vectors, offset, dmem, 0)
            } else {
                (dmem, 0, vectors, offset)
            };
            let value = self.builder.ins().load(types::I8, memory, src, from);
            self.builder.ins().store(memory, value, dst, to);
        }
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
    /// moves the bank, as a host may. Keep both lane banks eight bytes
    /// off SIMD alignment on x86-64 by placing the DMEM pointer first.
    #[repr(C, align(16))]
    struct Bank {
        dmem: Box<[u8; DMEM_BYTES]>,
        vectors: [[u16; 8]; 32],
        accumulator: [[u16; 8]; 3],
        vco: u16,
        vcc: u16,
        vce: u8,
        divider: [u32; 2],
        calls: Vec<(u32, u32)>,
        borrows: u32,
    }

    impl Bank {
        fn new() -> Self {
            Self {
                dmem: Box::new([0; DMEM_BYTES]),
                vectors: [[0; 8]; 32],
                accumulator: [[0; 8]; 3],
                vco: 0,
                vcc: 0,
                vce: 0,
                divider: [0; 2],
                calls: Vec::new(),
                borrows: 0,
            }
        }
    }

    impl Host for Bank {
        type Calls = ();

        fn banks(&mut self) -> Banks<'_> {
            self.borrows += 1;
            Banks {
                dmem: &mut self.dmem,
                vectors: &mut self.vectors,
                accumulator: &mut self.accumulator,
                vco: &mut self.vco,
                vcc: &mut self.vcc,
                vce: &mut self.vce,
                divider: &mut self.divider,
            }
        }

        fn call(&mut self, (): &(), index: u32, operand: u32) -> u32 {
            self.calls.push((index, operand));
            self.dmem[0] = index as u8;
            self.dmem = self.dmem.clone();
            operand + 1
        }
    }

    #[cfg(any(
        target_arch = "x86_64",
        all(target_arch = "aarch64", target_endian = "little")
    ))]
    #[test]
    fn products_match_signed_48_bit_lane_arithmetic() {
        use ProductKind::*;
        let left = [0x8000, 0x7fff, 0xffff, 0x8000, 0x7fff, 0xffff, 1, 0];
        let right = [0xffff, 0xffff, 0x8000, 0x8000, 0x7fff, 1, 0xffff, 1];
        let prior: [i64; 8] = [
            -(1 << 47),
            (1 << 47) - 1,
            0xffff,
            0x7fff_ffff,
            -0x8000_0001,
            -1,
            1 << 32,
            -(1 << 32),
        ];
        for kind in [L, M, N, H, F, U] {
            let mut prior = prior;
            if kind == U {
                // The first two doubled products wrap past MAX and MIN respectively.
                prior.swap(0, 1);
            }
            for accumulate in [false, true] {
                // Overwrite VS. Every accumulator slice is observable.
                let op = Vector {
                    op: VectorOp::Product { kind, accumulate },
                    vd: 0,
                    vs: 0,
                    vt: 31,
                    element: 0,
                };
                let code = CompiledBlock::compile(&[Operation::Vector(op)]).unwrap();
                let mut bank = Bank::new();
                bank.vectors[0] = left;
                bank.vectors[31] = right;
                bank.vco = 0xff01;
                bank.accumulator = [32, 16, 0].map(|shift| prior.map(|x| (x >> shift) as u16));
                code.run(&mut [0; 32], &mut bank, &(), 0, u32::MAX);
                assert_eq!(bank.vco, 0xff01);
                for i in 0..8 {
                    let (a, b) = (left[i], right[i]);
                    let signed = |x: u16| i64::from(x as i16);
                    let product = match kind {
                        F | U => 2 * signed(a) * signed(b) + if accumulate { 0 } else { 0x8000 },
                        L => (i64::from(a) * i64::from(b)) >> 16,
                        M => signed(a) * i64::from(b),
                        N => i64::from(a) * signed(b),
                        H => (signed(a) * signed(b)) << 16,
                    };
                    let sum = product + if accumulate { prior[i] } else { 0 };
                    let acc = (sum << 16) >> 16;
                    let expected = match kind {
                        M | H | F => (acc >> 16).clamp(-32768, 32767) as u16,
                        U if acc > 0x7fff_ffff => 0xffff,
                        U => (acc.max(0) >> 16) as u16,
                        L | N if acc < -0x8000_0000 => 0,
                        L | N if acc > 0x7fff_ffff => 0xffff,
                        L | N => acc as u16,
                    };
                    assert_eq!(bank.vectors[0][i], expected, "{op:?} lane {i}");
                    assert_eq!(
                        bank.accumulator.map(|row| row[i]),
                        [32, 16, 0].map(|shift| (acc >> shift) as u16),
                        "{op:?} lane {i}",
                    );
                }
            }
        }
    }

    #[cfg(any(
        target_arch = "x86_64",
        all(target_arch = "aarch64", target_endian = "little")
    ))]
    #[test]
    fn sums_saturate_after_carry_and_keep_the_wrapping_low_slice() {
        let left = [0x7fff, 0x8000, 0x8000, 0x7fff, 0, 0xffff, 0x8000, 0x7fff];
        let right = [0, 1, 0xffff, 0x8000, 0x7fff, 0x8000, 0x8000, 0x7fff];
        for op in [VectorOp::Add, VectorOp::Subtract] {
            let code = CompiledBlock::compile(&[Operation::Vector(Vector {
                op,
                vd: 2,
                vs: 1,
                vt: 2,
                element: 0,
            })])
            .unwrap();
            let mut bank = Bank::new();
            bank.vectors[1] = left;
            for flags in 0..=255u16 {
                bank.vectors[2] = right;
                bank.vco = flags | (!flags << 8);
                bank.accumulator = [[0x1234; 8], [0xabcd; 8], [0x5678; 8]];
                code.run(&mut [0; 32], &mut bank, &(), 0, u32::MAX);
                assert_eq!(bank.vco, 0);
                assert_eq!(bank.accumulator[0], [0x1234; 8]);
                assert_eq!(bank.accumulator[1], [0xabcd; 8]);
                for lane in 0..8 {
                    let a = i32::from(left[lane] as i16);
                    let b = i32::from(right[lane] as i16);
                    let c = i32::from((flags >> lane) & 1);
                    let wide = if op == VectorOp::Add {
                        a + b + c
                    } else {
                        a - b - c
                    };
                    assert_eq!(
                        bank.accumulator[2][lane], wide as u16,
                        "{op:?} {flags:#x} lane {lane}"
                    );
                    assert_eq!(
                        bank.vectors[2][lane],
                        wide.clamp(-32768, 32767) as u16,
                        "{op:?} {flags:#x} lane {lane}"
                    );
                }
            }
        }
    }

    #[cfg(any(
        target_arch = "x86_64",
        all(target_arch = "aarch64", target_endian = "little")
    ))]
    #[test]
    fn sums_consume_only_the_latest_low_flags_once() {
        use VectorOp::{Add, AddCarry, Subtract, SubtractCarry};
        let op = |op, vd, vs, vt| {
            Operation::Vector(Vector {
                op,
                vd,
                vs,
                vt,
                element: 15,
            })
        };
        let code = CompiledBlock::compile(&[
            op(SubtractCarry, 5, 1, 2), // borrow in 0, 5
            op(Add, 6, 0, 0),
            op(Add, 7, 6, 0), // must not add twice
            op(SubtractCarry, 5, 1, 2),
            op(AddCarry, 2, 1, 2), // replace both halves, carry in 2, 7
            op(Subtract, 8, 3, 0),
        ])
        .unwrap();
        let mut bank = Bank::new();
        bank.vco = 0xffff;
        bank.vectors[1] = [0, 1, 0xffff, 0x8000, 0x7fff, 0, 1, 0xffff];
        bank.vectors[2][7] = 1;
        bank.vectors[3] = [0x8000; 8];
        code.run(&mut [0; 32], &mut bank, &(), 0, u32::MAX);
        assert_eq!(bank.vectors[6], [1, 0, 0, 0, 0, 1, 0, 0]);
        assert_eq!(bank.vectors[7], bank.vectors[6]);
        assert_eq!(bank.vectors[2], [1, 2, 0, 0x8001, 0x8000, 1, 2, 0]);
        assert_eq!(bank.vectors[8], [0x8000; 8]);
        assert_eq!(
            bank.accumulator[2],
            [
                0x8000, 0x8000, 0x7fff, 0x8000, 0x8000, 0x8000, 0x8000, 0x7fff,
            ]
        );
        assert_eq!(bank.vco, 0);
    }

    /// Two sets of banks that move on every call.
    struct MarkedBank {
        guest: Bank,
        marks: Box<Bank>,
        scalars: Box<[u32; 32]>,
    }

    impl Host for MarkedBank {
        type Calls = ();

        fn banks(&mut self) -> Banks<'_> {
            self.guest.banks()
        }

        fn marks(&mut self) -> Option<MarkBanks<'_>> {
            Some(MarkBanks {
                banks: self.marks.banks(),
                scalars: &mut self.scalars,
            })
        }

        fn call(&mut self, calls: &(), index: u32, operand: u32) -> u32 {
            // Spoil the old banks, which stay allocated until all are replaced.
            let (mut marks, mut scalars) = (Box::new(Bank::new()), self.scalars.clone());
            marks.dmem.copy_from_slice(&*self.marks.dmem);
            marks.vectors = self.marks.vectors;
            std::mem::swap(&mut self.marks, &mut marks);
            std::mem::swap(&mut self.scalars, &mut scalars);
            marks.dmem.fill(0);
            marks.vectors = [[0; 8]; 32];
            scalars.fill(0);
            self.guest.call(calls, index, operand)
        }
    }

    #[cfg(any(
        target_arch = "x86_64",
        all(target_arch = "aarch64", target_endian = "little")
    ))]
    #[test]
    fn marks_stay_in_their_own_banks_when_a_call_moves_them() {
        let transfer = |offset, kind| {
            Mark::Transfer(Transfer {
                base: 1,
                offset,
                vector: 3,
                element: 0,
                kind,
            })
        };
        let [load, store] = [(4, true), (16, false)].map(|(offset, load)| {
            let (base, width) = (1, Width::Halfword);
            if load {
                let output = 2;
                Mark::Load {
                    output,
                    base,
                    offset,
                    width,
                }
            } else {
                let source = 2;
                Mark::Store {
                    source,
                    base,
                    offset,
                    width,
                }
            }
        });
        let block = CompiledBlock::compile(&[
            Operation::Mark(load),
            Operation::Mark(transfer(8, TransferKind::Load(8))),
            Operation::Call {
                index: 7,
                input: 0,
                output: 4,
            },
            Operation::Mark(store),
            Operation::Mark(transfer(24, TransferKind::Store(8))),
        ])
        .unwrap();
        let mut host = MarkedBank {
            guest: Bank::new(),
            marks: Box::new(Bank::new()),
            scalars: Box::new([0; 32]),
        };
        // One marked byte marks the whole scalar. A vector keeps its bytes.
        host.marks.dmem[0x105] = 1;
        host.marks.dmem[0x108..0x110].copy_from_slice(&[1, 2, 3, 4, 5, 6, 7, 8]);
        let mut registers = [0; 32];
        registers[1] = 0x100;
        block.run(&mut registers, &mut host, &(), 0, u32::MAX);
        assert_eq!(host.scalars[2], u32::MAX);
        assert_eq!(host.marks.dmem[0x110..0x113], [255, 255, 0]);
        assert_eq!(host.marks.dmem[0x118..0x120], [1, 2, 3, 4, 5, 6, 7, 8]);
        assert_eq!(host.guest.dmem[1..], [0; DMEM_BYTES - 1]);
        assert_eq!((registers[2], registers[4]), (0, 1));
    }

    #[test]
    fn address_pair_keeps_the_value_before_an_intervening_write() {
        let pair = Operation::CallPair { index: 2, input: 1 };
        let first = Operation::SaveBase(1);
        assert!(CompiledBlock::compile(&[Operation::SaveBase(32), pair]).is_err());
        assert!(CompiledBlock::compile(&[first, Operation::Boundary { needs: 1 }, pair]).is_err());
        let block = CompiledBlock::compile(&[
            first,
            Operation::Call {
                index: 1,
                input: 1,
                output: 1,
            },
            pair,
        ])
        .unwrap();
        let mut bank = Bank::new();
        let mut regs = [0; 32];
        regs[1] = 0x2345_ffff;
        block.run(&mut regs, &mut bank, &(), 0, u32::MAX);
        assert_eq!(bank.calls, [(1, 0x2345_ffff), (2, 0x0000_ffff)]);
        assert_eq!(regs[1], 0x2346_0000);
        regs[1] = 0x1234_5678;
        block.run(&mut regs, &mut bank, &(), 0, u32::MAX);
        assert_eq!(bank.calls[3], (2, 0x5679_5678));
    }

    #[test]
    fn paired_call_refreshes_the_host_banks() {
        for same_block in [true, false] {
            let mut host = Swap {
                banks: [Bank::new(), Bank::new()],
                active: 0,
            };
            host.banks[1].vce = 0x80;
            let read = Operation::ReadControl {
                output: 1,
                source: Control::Vce,
            };
            let mut ops = vec![
                Operation::SaveBase(0),
                Operation::CallPair { index: 0, input: 0 },
            ];
            if same_block {
                ops.push(read);
            }
            let block = CompiledBlock::compile(&ops).unwrap();
            let mut regs = [0; 32];
            let mut runner = Runner::new(&mut regs, &mut host, 0);
            runner.run(&block, &(), u32::MAX);
            if !same_block {
                let second = CompiledBlock::compile(&[read]).unwrap();
                runner.run(&second, &(), u32::MAX);
            }
            assert_eq!(regs[1], 0x80);
        }
    }

    struct Swap {
        banks: [Bank; 2],
        active: usize,
    }

    impl Host for Swap {
        type Calls = ();

        fn banks(&mut self) -> Banks<'_> {
            self.banks[self.active].banks()
        }
        fn call(&mut self, (): &(), _: u32, _: u32) -> u32 {
            self.active = 1;
            0
        }
    }

    #[test]
    fn control_reads_use_the_bank_after_a_call_even_without_lane_operations() {
        let mut host = Swap {
            banks: [Bank::new(), Bank::new()],
            active: 0,
        };
        host.banks[0].vce = 1;
        host.banks[1].vco = 0xafa0;
        host.banks[1].vcc = 0x1234;
        host.banks[1].vce = 0x80;
        let read = |output, source| Operation::ReadControl { output, source };
        assert!(CompiledBlock::compile(&[read(32, Control::Vcc)]).is_err());
        let code = CompiledBlock::compile(&[
            read(4, Control::Vce),
            Operation::Call {
                index: 0,
                input: 0,
                output: 0,
            },
            read(1, Control::Vco),
            read(2, Control::Vcc),
            read(3, Control::Vce),
        ])
        .unwrap();
        let mut regs = [0; 32];
        code.run(&mut regs, &mut host, &(), 0, u32::MAX);
        assert_eq!(&regs[1..=4], &[0xffff_afa0, 0x1234, 0x80, 1]);
    }

    #[test]
    fn a_later_block_uses_the_bank_that_the_last_call_left() {
        let mut host = Swap {
            banks: [Bank::new(), Bank::new()],
            active: 0,
        };
        host.banks[0].vce = 1;
        host.banks[1].vce = 0x80;
        // Nothing after the call reaches a bank, so the callback skips them.
        let moves = CompiledBlock::compile(&[Operation::Call {
            index: 0,
            input: 0,
            output: 0,
        }])
        .unwrap();
        let read = |output| {
            let source = Control::Vce;
            CompiledBlock::compile(&[Operation::ReadControl { output, source }]).unwrap()
        };
        let mut regs = [0; 32];
        let mut runner = Runner::new(&mut regs, &mut host, 0);
        runner.run(&read(1), &(), u32::MAX);
        runner.run(&moves, &(), u32::MAX);
        runner.run(&read(2), &(), u32::MAX);
        assert_eq!(&regs[1..=2], &[1, 0x80]);
    }

    #[cfg(any(
        target_arch = "x86_64",
        all(target_arch = "aarch64", target_endian = "little")
    ))]
    #[test]
    fn clips_publish_flags_before_a_call_and_read_the_new_bank() {
        // RSP Programmer's Guide pp. 37–38 and 70–72. The signed inputs
        // also appear in rsp_reference's nemu64-test based restore case.
        let left = [0, 1, 0x7fff, 0x8000, 0xffff, 0x4000, 0x8000, 0xfffe];
        let right = [0xffff, 0xffff, 0x8000, 0x7fff, 2, 0x7fff, 0xffff, 0xfffe];
        let mut host = Swap {
            banks: [Bank::new(), Bank::new()],
            active: 0,
        };
        let [first, second] = &mut host.banks;
        first.vectors[1] = left;
        first.vectors[2] = right;
        first.accumulator[0] = [0xabcd; 8];
        first.accumulator[1] = [0x1234; 8];

        // All eight lows are open. Only lane 0 has two zero halves.
        // VCE also accepts 2, 65536, 2 and 65535 in lanes 1, 2, 4 and 7,
        // but rejects 65537 in lane 3. The high half must survive.
        second.vco = 0x00ff;
        second.vcc = 0x9100;
        second.vce = 0x9e;
        second.vectors[1] = [0, 1, 1, 0xffff, 1, 0, 0xffff, 0xfffe];
        second.vectors[2] = [0, 1, 0xffff, 2, 1, 2, 1, 1];
        second.vectors[4] = left;
        second.vectors[5] = right;
        let clip = |op, vd, vs, vt| {
            Operation::Vector(Vector {
                op,
                vd,
                vs,
                vt,
                element: 0,
            })
        };
        let read = |output, source| Operation::ReadControl { output, source };
        let code = CompiledBlock::compile(&[
            clip(VectorOp::ClipHigh, 2, 1, 2),
            read(1, Control::Vco),
            read(2, Control::Vcc),
            read(3, Control::Vce),
            Operation::Call {
                index: 0,
                input: 0,
                output: 0,
            },
            read(4, Control::Vce),
            clip(VectorOp::ClipLow, 1, 1, 2),
            read(5, Control::Vcc),
            read(6, Control::Vce),
            clip(VectorOp::ClipReverse, 5, 4, 5),
        ])
        .unwrap();
        let mut regs = [0; 32];
        code.run(&mut regs, &mut host, &(), 0, u32::MAX);
        let [first, second] = &host.banks;
        assert_eq!(
            first.vectors[2],
            [1, 1, 0x8000, 0x8001, 0xffff, 0x4000, 0x8000, 0xfffe]
        );
        assert_eq!(
            first.accumulator,
            [[0xabcd; 8], [0x1234; 8], first.vectors[2]]
        );
        assert_eq!((first.vco, first.vcc, first.vce), (0x701f, 0x87cf, 0x0d));
        assert_eq!(
            &regs[1..=6],
            &[0x701f, 0xffff_87cf, 0x0d, 0x9e, 0xffff_9197, 0]
        );
        assert_eq!(
            second.vectors[1],
            [0, 0xffff, 1, 0xffff, 0xffff, 0, 0xffff, 0xffff]
        );
        assert_eq!(second.vectors[5], left);
        assert_eq!(second.accumulator[2], left);
        assert_eq!((second.vco, second.vcc, second.vce), (0, 0x87cd, 0));
    }

    #[cfg(any(
        target_arch = "x86_64",
        all(target_arch = "aarch64", target_endian = "little")
    ))]
    #[test]
    fn carry_is_consumed_once_and_reloaded_from_the_new_bank() {
        let mut host = Swap {
            banks: [Bank::new(), Bank::new()],
            active: 0,
        };
        host.banks[0].vectors[1] = [2; 8];
        host.banks[0].vectors[2][7] = 3;
        host.banks[0].vco = 0xff55;
        host.banks[1].vectors[1] = [0x8000; 8];
        host.banks[1].vectors[2][7] = 0x7fff;
        host.banks[1].vco = 0xff80;
        let add = Vector {
            op: VectorOp::Add,
            vd: 1,
            vs: 1,
            vt: 2,
            element: 15,
        };
        let sub = Vector {
            op: VectorOp::Subtract,
            vd: 2,
            ..add
        };
        let code = CompiledBlock::compile(&[
            Operation::Vector(add),
            Operation::Vector(sub),
            Operation::Call {
                index: 0,
                input: 0,
                output: 0,
            },
            Operation::Vector(sub),
        ])
        .unwrap();
        code.run(&mut [0; 32], &mut host, &(), 0, u32::MAX);
        let [first, second] = &host.banks;
        assert_eq!(first.vco, 0);
        assert_eq!(first.vectors[1], [6, 5, 6, 5, 6, 5, 6, 5]);
        assert_eq!(first.vectors[2], [3, 2, 3, 2, 3, 2, 3, 2]);
        assert_eq!(first.accumulator[2], first.vectors[2]);
        assert_eq!(second.vco, 0);
        assert_eq!(second.vectors[2], [0x8000; 8]);
        assert_eq!(second.accumulator[2], [1, 1, 1, 1, 1, 1, 1, 0]);
    }

    #[cfg(any(
        target_arch = "x86_64",
        all(target_arch = "aarch64", target_endian = "little")
    ))]
    #[test]
    fn comparison_consumes_pending_borrows_and_merge_reads_the_new_bank() {
        let mut host = Swap {
            banks: [Bank::new(), Bank::new()],
            active: 0,
        };
        let [first, second] = &mut host.banks;
        first.vectors[1] = [1; 8];
        first.vectors[2] = [2, 1, 0, 2, 1, 2, 0, 2];
        first.vco = 0xffff;
        first.vcc = 0xaa55;
        second.vectors[1] = [11; 8];
        second.vectors[2][7] = 22;
        second.vco = 0xffff;
        second.vcc = 0x90c6;
        let subtract = Vector {
            op: VectorOp::SubtractCarry,
            vd: 3,
            vs: 1,
            vt: 2,
            element: 0,
        };
        let code = CompiledBlock::compile(&[
            Operation::Vector(subtract),
            Operation::Vector(Vector {
                op: VectorOp::Compare(Comparison::Less),
                vd: 4,
                vt: 1,
                ..subtract
            }),
            Operation::Call {
                index: 0,
                input: 0,
                output: 0,
            },
            Operation::Vector(Vector {
                op: VectorOp::Merge,
                vd: 4,
                element: 15,
                ..subtract
            }),
        ])
        .unwrap();
        code.run(&mut [0; 32], &mut host, &(), 0, u32::MAX);
        let [first, second] = &host.banks;
        // All VLT operands tie. Only lanes 0, 3, 5 and 7 borrowed.
        assert_eq!(first.vcc, 0xa9);
        assert_eq!(first.vco, 0);
        assert_eq!(first.vectors[4], [1; 8]);
        assert_eq!(first.accumulator[2], [1; 8]);
        assert_eq!(second.vectors[4], [22, 11, 11, 22, 22, 22, 11, 11]);
        assert_eq!(second.accumulator[2], second.vectors[4]);
        assert_eq!(second.vcc, 0x90c6);
        assert_eq!(second.vco, 0);
    }

    #[cfg(any(
        target_arch = "x86_64",
        all(target_arch = "aarch64", target_endian = "little")
    ))]
    #[test]
    fn accumulator_reads_and_an_aliased_move_follow_a_bank_change() {
        let mut host = Swap {
            banks: [Bank::new(), Bank::new()],
            active: 0,
        };
        let [first, second] = &mut host.banks;
        first.vectors[1] = [0x8000, 0xffff, 0xf00f, 0xff, 0x5555, 0xcccc, 0xcc33, 0x1234];
        first.vectors[2] = [1, 2, 3, 4, 0x0405, 6, 7, 8];
        first.vco = 0x81a5;
        first.vcc = 0x8103;
        second.accumulator = [[0x1234; 8], [0x8000; 8], [0xabcd; 8]];
        second.vectors[2] = [11, 12, 13, 14, 15, 16, 17, 18];
        let vector = |op, vd, vs, vt, element| {
            Operation::Vector(Vector {
                op,
                vd,
                vs,
                vt,
                element,
            })
        };
        let read = |vd, element| vector(VectorOp::ReadAccumulator, vd, 0, 0, element);
        let multiply = VectorOp::Product {
            kind: ProductKind::H,
            accumulate: false,
        };
        let code = CompiledBlock::compile(&[
            vector(multiply, 3, 1, 2, 8), // Signed product by one
            read(3, 8),
            read(4, 9),
            vector(VectorOp::Logic(Logic::Nxor), 2, 1, 2, 12),
            read(5, 10),
            Operation::Call {
                index: 0,
                input: 0,
                output: 0,
            },
            read(3, 8),
            read(4, 9),
            read(5, 10),
            vector(VectorOp::Move, 2, 29, 2, 2),
            read(6, 10),
        ])
        .unwrap();
        code.run(&mut [0; 32], &mut host, &(), 0, u32::MAX);
        let [first, second] = &host.banks;
        assert_eq!(
            first.vectors[3],
            [0xffff, 0xffff, 0xffff, 0, 0, 0xffff, 0xffff, 0]
        );
        assert_eq!(first.vectors[4], first.vectors[1]);
        assert_eq!(
            first.vectors[5],
            [
                0x7bfa, 0x0405, 0x0bf5, 0xfb05, 0xaeaf, 0x3736, 0x37c9, 0xe9ce
            ]
        );
        assert_eq!(first.vectors[2], first.vectors[5]);
        assert_eq!(first.accumulator, first.vectors[3..=5]);
        assert_eq!((first.vco, first.vcc), (0x81a5, 0x8103));
        assert_eq!(
            second.vectors[3..=5],
            [[0x1234; 8], [0x8000; 8], [0xabcd; 8]]
        );
        // Selector 2 duplicates the even lanes. Only lane 29 & 7 changes in VD.
        assert_eq!(second.vectors[2], [11, 12, 13, 14, 15, 15, 17, 18]);
        assert_eq!(second.vectors[6], [11, 11, 13, 13, 15, 15, 17, 17]);
        assert_eq!(
            second.accumulator,
            [[0x1234; 8], [0x8000; 8], second.vectors[6]]
        );
    }

    #[cfg(any(
        target_arch = "x86_64",
        all(target_arch = "aarch64", target_endian = "little")
    ))]
    #[test]
    fn products_publish_and_reload_both_lane_banks_at_a_call() {
        let mut host = Swap {
            banks: [Bank::new(), Bank::new()],
            active: 0,
        };
        host.banks[0].vectors[1] = [2; 8];
        host.banks[0].vectors[2] = [3; 8];
        host.banks[1].vectors[1] = [0xfffe; 8];
        host.banks[1].vectors[2] = [7; 8];
        host.banks[1].accumulator = [[0; 8], [1; 8], [0x1234; 8]];
        let op = Vector {
            op: VectorOp::Product {
                kind: ProductKind::H,
                accumulate: false,
            },
            vd: 1,
            vs: 1,
            vt: 2,
            element: 15,
        };
        let code = CompiledBlock::compile(&[
            Operation::Vector(op),
            Operation::Call {
                index: 0,
                input: 0,
                output: 0,
            },
            Operation::Vector(Vector {
                op: VectorOp::Product {
                    kind: ProductKind::H,
                    accumulate: true,
                },
                ..op
            }),
        ])
        .unwrap();
        code.run(&mut [0; 32], &mut host, &(), 0, u32::MAX);
        assert_eq!(host.banks[0].vectors[1], [6; 8]);
        assert_eq!(host.banks[0].accumulator, [[0; 8], [6; 8], [0; 8]]);
        assert_eq!(host.banks[1].vectors[1], [0xfff3; 8]);
        assert_eq!(
            host.banks[1].accumulator,
            [[0xffff; 8], [0xfff3; 8], [0x1234; 8]]
        );
    }

    #[cfg(any(
        target_arch = "x86_64",
        all(target_arch = "aarch64", target_endian = "little")
    ))]
    #[test]
    fn all_arithmetic_selectors_compile_without_libcalls_on_baseline_isa() {
        use cranelift_codegen::settings::{self, Configurable};
        use cranelift_jit::JITBuilder;
        use cranelift_module::default_libcall_names;

        // Use only baseline instructions even on a host with extra features.
        // For example, the JIT has no X86Pshufb libcall for pre-SSSE3 hosts.
        let mut flags = settings::builder();
        flags.set("opt_level", "speed").unwrap();
        flags.set("use_colocated_libcalls", "false").unwrap();
        let isa = cranelift_native::builder_with_options(false)
            .unwrap()
            .finish(settings::Flags::new(flags))
            .unwrap();
        let builder = JITBuilder::with_isa(isa, default_libcall_names());
        let mut allocation = Allocation(Some(Box::new(JITModule::new(builder))));
        let module = allocation.0.as_mut().unwrap();
        let product = VectorOp::Product {
            kind: ProductKind::M,
            accumulate: false,
        };
        let fractional = VectorOp::Product {
            kind: ProductKind::F,
            accumulate: true,
        };
        for op in [
            product,
            fractional,
            VectorOp::Add,
            VectorOp::Subtract,
            VectorOp::AddCarry,
            VectorOp::SubtractCarry,
            VectorOp::Compare(Comparison::Less),
            VectorOp::Compare(Comparison::Equal),
            VectorOp::Compare(Comparison::NotEqual),
            VectorOp::Compare(Comparison::GreaterOrEqual),
            VectorOp::ClipLow,
            VectorOp::ClipHigh,
            VectorOp::ClipReverse,
            VectorOp::Merge,
            VectorOp::Logic(Logic::And),
            VectorOp::Logic(Logic::Nand),
            VectorOp::Logic(Logic::Or),
            VectorOp::Logic(Logic::Nor),
            VectorOp::Logic(Logic::Xor),
            VectorOp::Logic(Logic::Nxor),
            VectorOp::ReadAccumulator,
            VectorOp::Move,
        ] {
            let mut context = module.make_context();
            let mut frontend = FunctionBuilderContext::new();
            let operations = std::array::from_fn::<_, 16, _>(|i| {
                Operation::Vector(Vector {
                    op,
                    vd: i as u8,
                    vs: 30,
                    vt: 31,
                    element: i as u8,
                })
            });
            let (id, _) = lower(module, &mut context, &mut frontend, &operations).unwrap();
            module.define_function(id, &mut context).unwrap();
            let relocs = context.compiled_code().unwrap().buffer.relocs();
            assert!(relocs.is_empty(), "{op:?} {relocs:?}");
        }
    }

    #[test]
    fn reject_invalid_vector_indices_before_emission() {
        let op = Vector {
            op: VectorOp::Product {
                kind: ProductKind::H,
                accumulate: false,
            },
            vd: 1,
            vs: 1,
            vt: 2,
            element: 0,
        };
        for invalid in [
            Vector { vd: 32, ..op },
            Vector { vs: 32, ..op },
            Vector { vt: 32, ..op },
            Vector { element: 16, ..op },
        ] {
            assert!(CompiledBlock::compile(&[Operation::Vector(invalid)]).is_err());
        }
    }

    #[test]
    fn status_is_a_live_input_across_host_calls() {
        assert!(matches!(
            CompiledBlock::compile(&[Operation::ReadStatus { output: 32 }]),
            Err(CompileError::Code(_))
        ));
        let block = CompiledBlock::compile(&[
            Operation::ReadStatus { output: 31 },
            Operation::Call {
                index: 7,
                input: 31,
                output: 31,
            },
            Operation::ReadStatus { output: 0 },
            Operation::ReadStatus { output: 1 },
        ])
        .unwrap();
        let mut bank = Bank::new();
        let mut registers = [0; 32];
        for status in [0x4040, 0x80] {
            block.run(&mut registers, &mut bank, &(), status, u32::MAX);
            assert_eq!(registers[0], 0);
            assert_eq!(registers[1], status);
            assert_eq!(registers[31], status + 1);
        }
        assert_eq!(bank.calls, [(7, 0x4040), (7, 0x80)]);
    }

    #[test]
    fn blocks_compile_separately_and_run_repeatedly() {
        let add = |output, value| Operation::Alu {
            output,
            alu: Alu::Add,
            left: Operand::Register(output),
            right: Operand::Immediate(value),
        };
        let first = CompiledBlock::compile(&[add(1, 5)]).expect("RSP block must compile");
        let second =
            CompiledBlock::compile(&[add(1, 7), add(2, 1)]).expect("RSP block must compile");
        let mut registers = [0; 32];
        let mut bank = Bank::new();
        second.run(&mut registers, &mut bank, &(), 0, u32::MAX);
        first.run(&mut registers, &mut bank, &(), 0, u32::MAX);
        assert_eq!(
            second.run(&mut registers, &mut bank, &(), 0, u32::MAX),
            Outcome::default()
        );
        assert_eq!(registers[1..3], [19, 2]);
        assert!(CompiledBlock::compile(&[]).is_ok());
    }

    #[test]
    fn transfers_clip_loads_wrap_stores_and_use_the_bank_after_a_call() {
        let load = Transfer {
            base: 1,
            offset: -2,
            vector: 31,
            element: 13,
            kind: TransferKind::Load(8),
        };
        let block = CompiledBlock::compile(&[
            // The call moves DMEM and sets byte zero between accesses.
            Operation::Call {
                index: 0xf2,
                input: 0,
                output: 1,
            },
            Operation::Transfer(load),
            Operation::Transfer(Transfer {
                kind: TransferKind::Store(8),
                ..load
            }),
        ])
        .unwrap();
        let mut bank = Bank::new();
        bank.vectors[31] = [
            0x1020, 0x3040, 0x5060, 0x7080, 0x9010, 0x1122, 0xcdab, 0xbeef,
        ];
        bank.dmem[4095] = 0xa1;
        bank.dmem[1] = 0xc3;
        bank.dmem[7] = 0x55;
        block.run(&mut [0; 32], &mut bank, &(), 0, u32::MAX);
        // Base 1 starts the transfer at 4095. Load only bytes 13..15,
        // then store those three followed by bytes 0..4 from the old lanes.
        assert_eq!(
            bank.vectors[31],
            [
                0x1020, 0x3040, 0x5060, 0x7080, 0x9010, 0x1122, 0xcda1, 0xf2c3
            ]
        );
        assert_eq!(bank.dmem[4095], 0xa1);
        assert_eq!(
            bank.dmem[..8],
            [0xf2, 0xc3, 0x10, 0x20, 0x30, 0x40, 0x50, 0x55]
        );
        assert_eq!(bank.borrows, 2);
    }

    #[test]
    fn quads_stop_before_dmem_wrap_and_use_the_new_bank_after_a_call() {
        let load = Transfer {
            base: 1,
            offset: -16,
            vector: 31,
            element: 0,
            kind: TransferKind::Load(16),
        };
        let program = [
            Operation::Call {
                index: 0xf2,
                input: 1,
                output: 1,
            },
            Operation::Transfer(load),
            Operation::Transfer(Transfer {
                base: 2,
                vector: 30,
                element: 14,
                kind: TransferKind::Store(16),
                ..load
            }),
        ];
        let block = CompiledBlock::compile(&program);
        if !load.kind.supported() {
            assert!(block.is_err());
            return;
        }
        // Literal LQV and SQV expectations from the pinned RSP cases in
        // pinch64-core/tests/rsp_reference.rs, moved to DMEM's final row.
        let mut bank = Bank::new();
        bank.dmem[4080..].copy_from_slice(&std::array::from_fn::<_, 16, _>(|i| 0x10 + i as u8));
        bank.vectors[30] = [
            0xa0a1, 0xa2a3, 0xa4a5, 0xa6a7, 0xa8a9, 0xaaab, 0xacad, 0xaeaf,
        ];
        bank.vectors[31] = bank.vectors[30];
        let mut regs = [0; 32];
        regs[1] = 12; // The callback returns 13, giving address 0xffd.
        regs[2] = 11;
        block.unwrap().run(&mut regs, &mut bank, &(), 0, u32::MAX);
        assert_eq!(bank.borrows, 2);
        assert_eq!(
            bank.vectors[31],
            [
                0x1d1e, 0x1fa3, 0xa4a5, 0xa6a7, 0xa8a9, 0xaaab, 0xacad, 0xaeaf
            ]
        );
        assert_eq!(
            bank.dmem[4088..],
            [0x18, 0x19, 0x1a, 0xae, 0xaf, 0xa0, 0xa1, 0xa2]
        );
        assert_eq!(bank.dmem[0], 0xf2);
    }

    #[cfg(any(
        target_arch = "x86_64",
        all(target_arch = "aarch64", target_endian = "little")
    ))]
    #[test]
    fn quads_share_pending_vector_results_with_arithmetic_and_short_transfers() {
        if !TransferKind::Load(16).supported() {
            return;
        }
        let add = |vd, vs, vt| {
            Operation::Vector(Vector {
                op: VectorOp::Add,
                vd,
                vs,
                vt,
                element: 0,
            })
        };
        let move_bytes = |kind, offset, element| {
            Operation::Transfer(Transfer {
                base: 0,
                vector: 3,
                kind,
                offset,
                element,
            })
        };
        use TransferKind::{Load, Store};
        let block = CompiledBlock::compile(&[
            add(3, 1, 2),                  // v3 now holds bytes 11..20 (hex)
            move_bytes(Store(16), 11, 13), // SQV writes the last five bytes of row 0
            move_bytes(Load(16), 13, 1),   // LQV replaces v3 bytes 1..3
            add(4, 3, 0),                  // copy the merged register
            move_bytes(Store(8), 0, 0),    // SDV must see that register too
            move_bytes(Load(4), 0, 4),     // LLV overwrites bytes 4..7
            move_bytes(Store(16), 16, 0),  // SQV must reload after the short write
        ])
        .unwrap();
        let mut bank = Bank::new();
        bank.vectors[1] = [
            0x0102, 0x0304, 0x0506, 0x0708, 0x090a, 0x0b0c, 0x0d0e, 0x0f10,
        ];
        bank.vectors[2] = [0x1010; 8];
        block.run(&mut [0; 32], &mut bank, &(), 0, u32::MAX);
        assert_eq!(bank.dmem[11..16], [0x1e, 0x1f, 0x20, 0x11, 0x12]);
        assert_eq!(
            bank.vectors[4],
            [
                0x1120, 0x1112, 0x1516, 0x1718, 0x191a, 0x1b1c, 0x1d1e, 0x1f20
            ]
        );
        assert_eq!(
            bank.dmem[..8],
            [0x11, 0x20, 0x11, 0x12, 0x15, 0x16, 0x17, 0x18]
        );
        assert_eq!(
            bank.dmem[16..24],
            [0x11, 0x20, 0x11, 0x12, 0x11, 0x20, 0x11, 0x12]
        );
    }

    #[test]
    fn packed_loads_replace_all_lanes_across_a_bank_change() {
        // Literal LPV and LUV results from the pinned cases in
        // pinch64-core/tests/rsp_reference.rs. The callback switches
        // both DMEM and the vector bank between the loads.
        let load = Transfer {
            base: 1,
            offset: 8,
            vector: 31,
            element: 6,
            kind: TransferKind::Lpv,
        };
        let block = CompiledBlock::compile(&[
            Operation::Transfer(load),
            Operation::Call {
                index: 0,
                input: 0,
                output: 0,
            },
            Operation::Transfer(Transfer {
                base: 2,
                offset: -8,
                element: 1,
                kind: TransferKind::Luv,
                ..load
            }),
        ]);
        if !load.kind.supported() {
            assert!(block.is_err());
            return;
        }
        let mut host = Swap {
            banks: [Bank::new(), Bank::new()],
            active: 0,
        };
        for bank in &mut host.banks {
            bank.vectors[31] = [0xffff; 8];
        }
        host.banks[0].dmem[32..48].copy_from_slice(&[
            0x10, 0x20, 0x30, 0x40, 0x50, 0x60, 0x70, 0x80, 0x90, 0xa0, 0xb0, 0xc0, 0xd0, 0xe0,
            0xf0, 0xff,
        ]);
        host.banks[1].dmem[4090..].copy_from_slice(&[0x77, 0x88, 0x99, 0xaa, 0xbb, 0xcc]);
        host.banks[1].dmem[..2].copy_from_slice(&[0x11, 0x22]);
        let mut regs = [0; 32];
        regs[1] = 0x1b;
        regs[2] = 0x1003;
        block.unwrap().run(&mut regs, &mut host, &(), 0, u32::MAX);
        assert_eq!(
            host.banks[0].vectors[31],
            [
                0xe000, 0xf000, 0xff00, 0x1000, 0x2000, 0x3000, 0x4000, 0x5000
            ]
        );
        assert_eq!(
            host.banks[1].vectors[31],
            [
                0x3b80, 0x4400, 0x4c80, 0x5500, 0x5d80, 0x6600, 0x0880, 0x1100
            ]
        );
    }

    #[test]
    fn scalar_moves_wrap_only_reads_and_use_the_new_bank_after_a_call() {
        // Literal end-byte expectations from the pinned scalar move test
        // in pinch64-core/tests/rsp_reference.rs.
        let at = |element| VectorByte {
            register: 31,
            element,
        };
        let write = |input, element| Operation::WriteVector {
            input,
            destination: at(element),
        };
        let read = |output, element| Operation::ReadVector {
            output,
            source: at(element),
        };
        let block = CompiledBlock::compile(&[
            write(1, 0),
            write(2, 15),
            read(3, 15),
            read(4, 0),
            Operation::Call {
                index: 0,
                input: 0,
                output: 0,
            },
            read(5, 15),
            write(3, 1),
            read(6, 1),
        ]);
        if !VectorByte::SUPPORTED {
            assert!(block.is_err());
            return;
        }
        let mut host = Swap {
            banks: [Bank::new(), Bank::new()],
            active: 0,
        };
        host.banks[0].vectors[31] = [0x55aa; 8];
        host.banks[1].vectors[31] = [0x6443; 8];
        let mut regs = [0; 32];
        regs[1] = 0x7e12;
        regs[2] = 0xabcd_81a5;
        block.unwrap().run(&mut regs, &mut host, &(), 0, u32::MAX);
        assert_eq!(regs[3..=6], [0xffff_817e, 0x7e12, 0x4364, 0xffff_817e]);
        assert_eq!(host.banks[0].vectors[31][0], 0x7e12);
        assert_eq!(host.banks[0].vectors[31][7], 0x5581);
        assert_eq!(host.banks[1].vectors[31][..2], [0x6481, 0x7e43]);
    }

    #[test]
    fn right_load_merges_the_front_of_the_last_row_into_the_vector_tail() {
        // Same DMEM and vector bytes as the pinned LRV case, relocated
        // to the last DMEM row. The load must leave byte 7 alone.
        let op = Transfer {
            base: 1,
            offset: -16,
            vector: 31,
            element: 0,
            kind: TransferKind::Lrv,
        };
        let block = CompiledBlock::compile(&[Operation::Transfer(op)]);
        if !op.kind.supported() {
            assert!(block.is_err());
            return;
        }
        let mut bank = Bank::new();
        bank.dmem[4080..].copy_from_slice(&std::array::from_fn::<_, 16, _>(|i| 0x10 + i as u8));
        bank.vectors[31] = [
            0xa0a1, 0xa2a3, 0xa4a5, 0xa6a7, 0xa8a9, 0xaaab, 0xacad, 0xaeaf,
        ];
        let mut regs = [0; 32];
        regs[1] = 8;
        block.unwrap().run(&mut regs, &mut bank, &(), 0, u32::MAX);
        assert_eq!(
            bank.vectors[31],
            [
                0xa0a1, 0xa2a3, 0xa4a5, 0xa6a7, 0x1011, 0x1213, 0x1415, 0x1617
            ]
        );
    }

    #[test]
    fn reject_invalid_scalar_moves_before_emission() {
        for (scalar, register, element) in [(32, 0, 0), (0, 32, 0), (0, 0, 16)] {
            let byte = VectorByte { register, element };
            for op in [
                Operation::ReadVector {
                    output: scalar,
                    source: byte,
                },
                Operation::WriteVector {
                    input: scalar,
                    destination: byte,
                },
            ] {
                assert!(CompiledBlock::compile(&[op]).is_err());
            }
        }
    }

    #[test]
    fn reject_invalid_transfers_before_emission() {
        let op = Transfer {
            base: 31,
            offset: -8,
            vector: 31,
            element: 15,
            kind: TransferKind::Store(8),
        };
        for invalid in [
            Transfer { base: 32, ..op },
            Transfer { vector: 32, ..op },
            Transfer { element: 16, ..op },
            Transfer {
                kind: TransferKind::Load(0),
                ..op
            },
            Transfer {
                kind: TransferKind::Store(3),
                ..op
            },
            Transfer {
                kind: TransferKind::Load(32),
                ..op
            },
        ] {
            assert!(CompiledBlock::compile(&[Operation::Transfer(invalid)]).is_err());
        }
    }

    #[test]
    fn wrapped_accesses_stay_inside_dmem_in_big_endian_order() {
        let block = CompiledBlock::compile(&[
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
        ])
        .expect("RSP block must compile on the test host");
        let mut registers = [0; 32];
        registers[1] = 0x8000_07ff; // 0x7ff + 0x7ff = 0xffe
        let mut bank = Bank::new();
        bank.dmem[0xffe..].copy_from_slice(&[0x81, 0x02]);
        bank.dmem[..2].copy_from_slice(&[0x03, 0x04]);
        let outcome = block.run(&mut registers, &mut bank, &(), 0, u32::MAX);
        let dmem = &bank.dmem;
        assert_eq!(registers[2], 0x8102_0304);
        assert_eq!(registers[3], 0xffff_8102);
        assert_eq!(
            outcome,
            Outcome {
                segment: 0,
                taken: true,
                target: 0x8102_0304
            }
        );
        // The store at -2 wraps to 0xffe and writes the same bytes back.
        assert_eq!(dmem[0xffe..], [0x81, 0x02]);
        assert_eq!(dmem[..2], [0x03, 0x04]);
    }

    #[test]
    fn calls_after_the_last_bank_access_need_no_new_pointers() {
        let block = CompiledBlock::compile(&[
            Operation::Load {
                output: 1,
                base: 0,
                offset: 0,
                width: Width::Byte,
                signed: false,
            },
            Operation::Call {
                index: 7,
                input: 1,
                output: 2,
            },
            Operation::Alu {
                output: 2,
                alu: Alu::Add,
                left: Operand::Register(2),
                right: Operand::Immediate(10),
            },
            Operation::Call {
                index: 9,
                input: 2,
                output: 3,
            },
            Operation::Target { register: 3 },
        ])
        .unwrap();
        let mut registers = [0; 32];
        let mut bank = Bank::new();
        bank.dmem[0] = 5;
        let outcome = block.run(&mut registers, &mut bank, &(), 0, u32::MAX);
        assert_eq!(bank.calls, [(7, 5), (9, 16)]);
        assert_eq!(bank.dmem[0], 9);
        assert_eq!(registers[1..4], [5, 16, 17]);
        assert_eq!(outcome.target, 17);
        assert_eq!(bank.borrows, 1);
    }

    #[test]
    fn a_boundary_leaves_on_a_taken_branch_or_too_little_room() {
        let add = |output| Operation::Alu {
            output,
            alu: Alu::Add,
            left: Operand::Register(output),
            right: Operand::Immediate(1),
        };
        let block = CompiledBlock::compile(&[
            Operation::Decide {
                condition: Condition::Equal,
                left: 1,
                right: 0,
            },
            add(2),
            Operation::Boundary { needs: 5 },
            add(3),
            // A jump decides nothing.
            Operation::Boundary { needs: 7 },
            Operation::Target { register: 2 },
            add(4),
        ])
        .unwrap();
        for (first, limit, segment, taken, target, added) in [
            (0, u32::MAX, 0, true, 0, [1, 0, 0]),
            (1, 4, 0, false, 0, [1, 0, 0]),
            (0, 4, 0, true, 0, [1, 0, 0]),
            (1, 5, 1, false, 0, [1, 1, 0]),
            (1, 6, 1, false, 0, [1, 1, 0]),
            (1, 7, 2, false, 1, [1, 1, 1]),
            (1, u32::MAX, 2, false, 1, [1, 1, 1]),
        ] {
            let mut registers = [0; 32];
            registers[1] = first;
            let outcome = block.run(&mut registers, &mut Bank::new(), &(), 0, limit);
            let expected = Outcome {
                segment,
                taken,
                target,
            };
            assert_eq!(outcome, expected, "{first} {limit}");
            assert_eq!(registers[2..5], added, "{first} {limit}");
        }
    }

    #[test]
    fn calls_run_in_order_between_generated_operations() {
        let block = CompiledBlock::compile(&[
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
        ])
        .expect("RSP block must compile on the test host");
        let mut registers = [0; 32];
        registers[1] = 5;
        let mut bank = Bank::new();
        let outcome = block.run(&mut registers, &mut bank, &(), 0, u32::MAX);
        assert_eq!(bank.calls, [(7, 15), (9, 16)]);
        assert_eq!(registers[1..4], [15, 16, 7]);
        assert_eq!(bank.dmem[..8], [9, 0, 0, 0, 0, 0, 0, 16]);
        assert!(outcome.taken);
    }
}
