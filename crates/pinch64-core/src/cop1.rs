// SPDX-License-Identifier: GPL-3.0-or-later

use rustc_apfloat::{
    Float, FloatConvert, Round, Status, StatusAnd,
    ieee::{Double, IeeeFloat, Semantics, Single},
};

/// Raw floating-point register storage. FR changes which slices are named by
/// transfer instructions without relocating bits.
#[derive(Clone, Copy, Default, serde::Serialize, serde::Deserialize)]
pub(crate) struct Cop1 {
    registers: [u64; 32],
    fcsr: u32,
}

/// Successful latency includes the retirement clock. Traps keep the
/// existing precise exception boundary without a retirement.
#[must_use]
pub(crate) enum Computation {
    Complete { clocks: u32 },
    Exception { clocks: u32 },
}

pub(crate) struct Cop1Binary {
    destination: usize,
    left: usize,
    right: usize,
    single: bool,
    operation: BinaryOperation,
}

#[cfg(feature = "native-cpu")]
pub(crate) enum Cop1Arithmetic {
    Binary(Cop1Binary),
    Unary(Cop1Unary),
    Compare(Cop1Compare),
}

#[cfg(feature = "native-cpu")]
impl Cop1Arithmetic {
    pub(crate) fn max_clocks(&self) -> u32 {
        match self {
            Self::Binary(op) => op.operation.long_clocks(op.single),
            Self::Unary(op) => op.operation.long_clocks(),
            Self::Compare(_) => 1,
        }
    }

    /// Arithmetic only commits the destination on success. Restore causes
    /// and flags before retrying a trap through ordinary exception delivery.
    pub(crate) fn try_retire(&self, cop1: &mut Cop1, full: bool) -> Option<u32> {
        let old = cop1.fcsr;
        let result = match self {
            Self::Binary(op) => cop1.binary_operation::<true>(op, full),
            Self::Unary(op) => op.compute::<true>(cop1, full),
            Self::Compare(op) => op.execute(cop1, full)?,
        };
        match result {
            Computation::Complete { clocks } => Some(clocks),
            Computation::Exception { .. } => {
                cop1.fcsr = old;
                None
            }
        }
    }
}

impl Cop1Binary {
    pub(crate) fn decode(instruction: u32) -> Option<Self> {
        let single = match instruction & 0xffe0_003c {
            0x4600_0000 => true,
            0x4620_0000 => false,
            _ => return None,
        };
        let operation = match instruction & 3 {
            0 => BinaryOperation::Add,
            1 => BinaryOperation::Subtract,
            2 => BinaryOperation::Multiply,
            _ => BinaryOperation::Divide,
        };
        Some(Self {
            destination: ((instruction >> 6) & 31) as usize,
            left: ((instruction >> 11) & 31) as usize,
            right: ((instruction >> 16) & 31) as usize,
            single,
            operation,
        })
    }

    pub(crate) fn execute(&self, cop1: &mut Cop1, full: bool) -> Computation {
        cop1.binary_operation::<false>(self, full)
    }
}

pub(crate) struct Cop1Unary {
    operation: UnaryOperation,
    destination: usize,
    source: usize,
}

enum UnaryOperation {
    Move,
    SquareRoot {
        single: bool,
    },
    Sign {
        single: bool,
        negate: bool,
    },
    ToFixed {
        single: bool,
        function: u32,
    },
    FromFixed {
        long: bool,
        single: bool,
    },
    ConvertPrecision {
        source_single: bool,
        destination_single: bool,
    },
}

const FIXED_CLOCKS: u32 = 5;

fn root_clocks(single: bool) -> u32 {
    if single { 29 } else { 58 }
}

impl UnaryOperation {
    fn long_clocks(&self) -> u32 {
        match *self {
            Self::SquareRoot { single } => root_clocks(single),
            Self::ToFixed { .. } | Self::FromFixed { .. } => FIXED_CLOCKS,
            // Only narrowing D to S takes a second clock.
            Self::ConvertPrecision {
                source_single: false,
                destination_single: true,
            } => 2,
            Self::Move | Self::Sign { .. } | Self::ConvertPrecision { .. } => 1,
        }
    }
}

impl Cop1Unary {
    pub(crate) fn decode(word: u32) -> Option<Self> {
        let narrow_source = word & 0x0020_0000 == 0;
        // SQRT, MOV, ABS, NEG and floating-source conversions use
        // only fs for their data even with a nonzero ft. Keep requiring
        // zero for the other forms until their encodings are qualified.
        let canonical = word & 0x001f_0000 == 0;
        let operation = match word & 0xffc0_003f {
            0x4600_0004 => UnaryOperation::SquareRoot {
                single: narrow_source,
            },
            0x4600_0006 => UnaryOperation::Move,
            0x4600_0005 | 0x4600_0007 => UnaryOperation::Sign {
                single: narrow_source,
                negate: word & 2 != 0,
            },
            0x4600_0008..=0x4600_000f if !canonical => return None,
            0x4600_0008..=0x4600_000f | 0x4600_0024 | 0x4600_0025 => UnaryOperation::ToFixed {
                single: narrow_source,
                function: word & 63,
            },
            0x4680_0020 | 0x4680_0021 if canonical => UnaryOperation::FromFixed {
                long: !narrow_source,
                single: word & 1 == 0,
            },
            0x4600_0020 | 0x4600_0021 if canonical || narrow_source == (word & 1 != 0) => {
                UnaryOperation::ConvertPrecision {
                    source_single: narrow_source,
                    destination_single: word & 1 == 0,
                }
            }
            _ => return None,
        };
        Some(Self {
            operation,
            destination: ((word >> 6) & 31) as usize,
            source: ((word >> 11) & 31) as usize,
        })
    }

    pub(crate) fn execute(&self, cop1: &mut Cop1, full: bool) -> Computation {
        self.compute::<false>(cop1, full)
    }

    // Let the native callback keep the common register move inline.
    #[inline]
    fn compute<const FAST: bool>(&self, cop1: &mut Cop1, full: bool) -> Computation {
        let destination = self.destination;
        let source = self.source;
        let exception = match self.operation {
            UnaryOperation::Move => {
                cop1.move_register(destination, source, full);
                false
            }
            UnaryOperation::SquareRoot { single } => {
                return cop1.square_root(destination, source, full, single);
            }
            UnaryOperation::Sign { single, negate } => {
                cop1.sign_operation(destination, source, full, single, negate)
            }
            UnaryOperation::ToFixed { single, function } => {
                return cop1.convert_to_fixed::<FAST>(destination, source, full, single, function);
            }
            UnaryOperation::FromFixed { long, single } => {
                return cop1.convert_from_fixed(destination, source, full, long, single);
            }
            UnaryOperation::ConvertPrecision {
                source_single,
                destination_single,
            } => cop1.convert_precision::<FAST>(
                destination,
                source,
                full,
                source_single,
                destination_single,
            ),
        };
        let clocks = self.operation.long_clocks();
        if exception {
            Computation::Exception { clocks }
        } else {
            Computation::Complete { clocks }
        }
    }
}

pub(crate) enum Cop1Condition {
    Branch {
        take_when_true: bool,
        likely: bool,
        displacement: i16,
    },
    Compare(Cop1Compare),
}

pub(crate) struct Cop1Compare {
    fs: usize,
    ft: usize,
    single: bool,
    predicate: u32,
}

impl Cop1Compare {
    pub(crate) fn execute(&self, cop1: &mut Cop1, full: bool) -> Option<Computation> {
        // The FR-clear odd double-compare operand behavior is
        // undefined in the manual and has no pinned hardware case.
        if !self.single && !full && (self.fs | self.ft) & 1 != 0 {
            return None;
        }
        let exception = cop1.compare(self.fs, self.ft, full, self.single, self.predicate);
        Some(if exception {
            Computation::Exception { clocks: 1 }
        } else {
            Computation::Complete { clocks: 1 }
        })
    }
}

impl Cop1Condition {
    pub(crate) fn decode(word: u32) -> Option<Self> {
        if word & 0xfffc_0000 == 0x4500_0000 {
            return Some(Self::Branch {
                take_when_true: word & (1 << 16) != 0,
                likely: word & (1 << 17) != 0,
                displacement: word as i16,
            });
        }
        let single = match word & 0xffe0_07f0 {
            0x4600_0030 => true,
            0x4620_0030 => false,
            _ => return None,
        };
        Some(Self::Compare(Cop1Compare {
            fs: ((word >> 11) & 31) as usize,
            ft: ((word >> 16) & 31) as usize,
            single,
            predicate: word & 15,
        }))
    }
}

pub(crate) enum Cop1MemoryOp {
    LoadWord,
    LoadDoubleword,
    StoreWord,
    StoreDoubleword,
}

impl Cop1MemoryOp {
    pub(crate) fn decode(opcode: u32) -> Option<Self> {
        match opcode {
            0x31 => Some(Self::LoadWord),
            0x35 => Some(Self::LoadDoubleword),
            0x39 => Some(Self::StoreWord),
            0x3d => Some(Self::StoreDoubleword),
            _ => None,
        }
    }
}

pub(crate) enum Cop1TransferKind {
    ReadWord,
    ReadDoubleword,
    ReadControl,
    WriteWord,
    WriteDoubleword,
    WriteControl,
}

pub(crate) struct Cop1Transfer {
    pub(crate) kind: Cop1TransferKind,
    pub(crate) gpr: usize,
    register: usize,
}

pub(crate) enum TransferResult {
    Read(u64),
    Written,
    Exception,
}

impl Cop1Transfer {
    /// Move the selected register bits in the current FR mode. A trapping
    /// control write still commits FCSR on the ordinary exception path.
    pub(crate) fn execute(&self, cop1: &mut Cop1, full: bool, value: u64) -> TransferResult {
        let index = self.register;
        let word = |bits: u32| TransferResult::Read(bits as i32 as u64);
        match self.kind {
            Cop1TransferKind::ReadWord => return word(cop1.read_word(index, full)),
            Cop1TransferKind::ReadDoubleword => {
                return TransferResult::Read(cop1.read_doubleword(index, full));
            }
            Cop1TransferKind::ReadControl => {
                return word(if index == 0 {
                    Cop1::IMPLEMENTATION
                } else {
                    cop1.fcsr()
                });
            }
            Cop1TransferKind::WriteWord => cop1.write_word(index, full, value as u32),
            Cop1TransferKind::WriteDoubleword => cop1.write_doubleword(index, full, value),
            Cop1TransferKind::WriteControl => {
                if index == 31 && cop1.write_fcsr(value as u32) {
                    return TransferResult::Exception;
                }
            }
        }
        TransferResult::Written
    }

    /// Only CTC1 can fault, and its sole change on failure is FCSR.
    #[cfg(feature = "native-cpu")]
    pub(crate) fn try_retire(&self, cop1: &mut Cop1, full: bool, value: u64) -> Option<u64> {
        let old = cop1.fcsr;
        match self.execute(cop1, full, value) {
            TransferResult::Read(value) => Some(value),
            TransferResult::Written => Some(0),
            TransferResult::Exception => {
                cop1.fcsr = old;
                None
            }
        }
    }

    pub(crate) fn decode(instruction: u32) -> Option<Self> {
        let register = ((instruction >> 11) & 31) as usize;
        let kind = match instruction & 0xffe0_07ff {
            0x4400_0000 => Cop1TransferKind::ReadWord,
            0x4420_0000 => Cop1TransferKind::ReadDoubleword,
            0x4440_0000 if matches!(register, 0 | 31) => Cop1TransferKind::ReadControl,
            0x4480_0000 => Cop1TransferKind::WriteWord,
            0x44a0_0000 => Cop1TransferKind::WriteDoubleword,
            0x44c0_0000 if matches!(register, 0 | 31) => Cop1TransferKind::WriteControl,
            _ => return None,
        };
        Some(Self {
            kind,
            gpr: ((instruction >> 16) & 31) as usize,
            register,
        })
    }
}

#[derive(Clone, Copy)]
enum BinaryOperation {
    Add,
    Subtract,
    Multiply,
    Divide,
}

impl BinaryOperation {
    fn long_clocks(self, single: bool) -> u32 {
        match self {
            BinaryOperation::Add | BinaryOperation::Subtract => 3,
            BinaryOperation::Multiply if single => 5,
            BinaryOperation::Multiply => 8,
            BinaryOperation::Divide if single => 29,
            BinaryOperation::Divide => 58,
        }
    }

    // Compute normal single results with an exact intermediate and
    // handle zero operands by bits. The caller owns FCSR and timing.
    fn nearest_single(self, left: u32, right: u32) -> Option<StatusAnd<u64>> {
        let a = (left >> 23) & 0xff;
        let b = (right >> 23) & 0xff;
        if a == 255 || b == 255 {
            return None;
        }
        // Preserve the sign of exact zero without consulting the host
        // rounding mode. Both operands must still be normal or zero.
        if a == 0 || b == 0 {
            const SIGN: u32 = 1 << 31;
            if (a == 0 && left & !SIGN != 0) || (b == 0 && right & !SIGN != 0) {
                return None;
            }
            let bits = match self {
                Self::Multiply => (left ^ right) & SIGN,
                Self::Add | Self::Subtract => {
                    let right = if matches!(self, Self::Subtract) {
                        right ^ SIGN
                    } else {
                        right
                    };
                    if a != 0 {
                        left
                    } else if b != 0 {
                        right
                    } else {
                        // Opposite signs cancel to +0 under nearest-even.
                        left & right
                    }
                }
                Self::Divide => return None,
            };
            return Some(Status::OK.and(u64::from(bits)));
        }
        if matches!(self, Self::Divide) {
            // Normal 24-bit significands give a ratio in (1/2, 2).
            // Shift one more place when the quotient needs normalizing.
            let x = u64::from((left & 0x007f_ffff) | 0x0080_0000);
            let y = u64::from((right & 0x007f_ffff) | 0x0080_0000);
            let shift = u32::from(x < y);
            let exponent = a as i32 - b as i32 + 127 - shift as i32;
            if !(1..=253).contains(&exponent) {
                return None;
            }
            // At most 48 bits. Even a carry leaves a normal result.
            let dividend = x << (23 + shift);
            let quotient = dividend / y;
            let remainder = dividend % y;
            let up = 2 * remainder > y || (2 * remainder == y && quotient & 1 != 0);
            let status = if remainder == 0 {
                Status::OK
            } else {
                Status::INEXACT
            };
            let sign = u64::from((left ^ right) & (1 << 31));
            // The leading quotient bit supplies one unit of exponent.
            let bits = ((exponent as u64 - 1) << 23) + quotient + u64::from(up);
            return Some(status.and(sign | bits));
        }
        let x = f64::from(f32::from_bits(left));
        let y = f64::from(f32::from_bits(right));

        // A product needs at most 48 bits. Align two 24-bit significands
        // by at most 28 places and even a carry fits in 53. Binary64's
        // normal exponent range covers every nonzero intermediate here.
        let exact = match self {
            Self::Multiply => x * y,
            Self::Add if a.abs_diff(b) <= 28 => x + y,
            Self::Subtract if a.abs_diff(b) <= 28 => x - y,
            _ => return None,
        };
        let magnitude = exact.abs();
        if !(f64::from(f32::MIN_POSITIVE)..=f64::from(f32::MAX)).contains(&magnitude) {
            return None;
        }

        // Rebase the exponent and round the 52 fraction bits to 23.
        // Rounding up can carry directly into the exponent.
        const DISCARDED: u32 = 52 - 23;
        const HALF: u64 = 1 << (DISCARDED - 1);
        let packed = magnitude.to_bits() - ((1023 - 127) << 52);
        let high = packed >> DISCARDED;
        let low = packed & ((1 << DISCARDED) - 1);
        let up = low > HALF || (low == HALF && high & 1 != 0);
        let sign = (exact.to_bits() >> 32) & (1 << 31);
        let status = if low == 0 {
            Status::OK
        } else {
            Status::INEXACT
        };
        Some(status.and(sign | (high + u64::from(up))))
    }

    // Normal products of a power of two and a normal input, or
    // two widened singles, need at most 53 or 48 significant bits.
    fn exact_double_product(self, left: u64, right: u64) -> Option<StatusAnd<u64>> {
        if !matches!(self, Self::Multiply) {
            return None;
        }
        let a = (left >> 52) & 2047;
        let b = (right >> 52) & 2047;
        // Even normalization by one further bit must leave a finite
        // normal result. Keep exceptional cases in the general path.
        if !(1..2047).contains(&a) || !(1..2047).contains(&b) || !(1024..=3068).contains(&(a + b)) {
            return None;
        }
        const FRACTION: u64 = (1 << 52) - 1;
        const TAIL: u64 = (1 << (52 - 23)) - 1;
        if left & FRACTION != 0 && right & FRACTION != 0 && (left | right) & TAIL != 0 {
            return None;
        }
        let result = f64::from_bits(left) * f64::from_bits(right);
        Some(Status::OK.and(result.to_bits()))
    }

    fn round<F: Float>(self, left: F, right: F, mode: Round) -> StatusAnd<F> {
        match self {
            Self::Add => left.add_r(right, mode),
            Self::Subtract => left.sub_r(right, mode),
            Self::Multiply => left.mul_r(right, mode),
            Self::Divide => left.div_r(right, mode),
        }
    }
}

// An IEEE exponent range wide enough for any finite binary32/binary64
// product or quotient, with each original significand precision intact.
struct ExtendedSingle;

impl Semantics for ExtendedSingle {
    const BITS: usize = 1 + 15 + 23;
    const EXP_BITS: usize = 15;
}

struct ExtendedDouble;

impl Semantics for ExtendedDouble {
    const BITS: usize = 1 + 15 + 52;
    const EXP_BITS: usize = 15;
}

struct FloatFormat {
    sign: u64,
    infinity: u64,
    min_normal: u64,
    leading_fraction: u64,
    min_normal_extended: u128,
    overflow_extended: u128,
}

impl FloatFormat {
    fn for_width(single: bool) -> Self {
        if single {
            Self {
                sign: 1 << 31,
                infinity: 0x7f80_0000,
                min_normal: 0x0080_0000,
                leading_fraction: 1 << 22,
                min_normal_extended: (16383 - 126) << 23,
                overflow_extended: (16383 + 128) << 23,
            }
        } else {
            Self {
                sign: 1 << 63,
                infinity: 0x7ff0_0000_0000_0000,
                min_normal: 0x0010_0000_0000_0000,
                leading_fraction: 1 << 51,
                min_normal_extended: (16383 - 1022) << 52,
                overflow_extended: (16383 + 1024) << 52,
            }
        }
    }

    fn bits(&self, storage: u64) -> u64 {
        storage & (self.sign | (self.sign - 1))
    }

    fn is_subnormal(&self, bits: u64) -> bool {
        let magnitude = bits & !self.sign;
        magnitude != 0 && magnitude < self.min_normal
    }

    fn is_nan(&self, bits: u64) -> bool {
        (bits & !self.sign) > self.infinity
    }

    fn unimplemented_input(&self, bits: u64) -> bool {
        self.is_subnormal(bits) || (self.is_nan(bits) && bits & self.leading_fraction == 0)
    }

    fn default_nan(&self) -> u64 {
        self.infinity | (self.leading_fraction - 1)
    }

    fn rounded_binary<F: Float + FloatConvert<W>, W: Float>(
        &self,
        left: u64,
        right: u64,
        round: Round,
        operation: BinaryOperation,
    ) -> StatusAnd<u64> {
        let left = F::from_bits(u128::from(left));
        let right = F::from_bits(u128::from(right));
        let result = operation
            .round(left, right, round)
            .map(|value| value.to_bits() as u64);
        self.correct_packed_range(result, || {
            let wide_left: StatusAnd<W> = left.convert(&mut false);
            let wide_right: StatusAnd<W> = right.convert(&mut false);
            operation
                .round(wide_left.value, wide_right.value, round)
                .value
        })
    }

    fn correct_packed_range<W: Float>(
        &self,
        mut result: StatusAnd<u64>,
        wide_result: impl FnOnce() -> W,
    ) -> StatusAnd<u64> {
        let magnitude = result.value & !self.sign;
        if result.status == Status::INEXACT
            && (magnitude == self.infinity - 1 || magnitude == self.min_normal)
        {
            // Distinguish results inside the normal range from results
            // packed to an endpoint using the same significand precision.
            let wide_magnitude = wide_result().to_bits() & !(1 << (W::BITS - 1));
            if wide_magnitude >= self.overflow_extended {
                result.status |= Status::OVERFLOW;
            } else if wide_magnitude < self.min_normal_extended {
                result.status |= Status::UNDERFLOW;
            }
        }
        result
    }
}

impl Cop1 {
    /// The caller has checked CU1. The resident loop, unlike a compiled
    /// callback, delivers a trap here and keeps its FCSR effects.
    #[inline]
    pub(crate) fn resident_arithmetic(&mut self, word: u32, full: bool) -> Option<Computation> {
        if let Some(op) = Cop1Binary::decode(word) {
            return Some(self.binary_operation::<true>(&op, full));
        }
        Cop1Unary::decode(word).map(|op| op.compute::<true>(self, full))
    }

    pub(crate) const IMPLEMENTATION: u32 = 0x0a00;
    const FCSR_WRITABLE: u32 = 0x0183_ffff;
    const ENABLE_MASK: u32 = 0x1f;
    const UNIMPLEMENTED_CAUSE: u32 = 1 << 17;
    const ROUNDING_MODES: [Round; 4] = [
        Round::NearestTiesToEven,
        Round::TowardZero,
        Round::TowardPositive,
        Round::TowardNegative,
    ];
    const CONDITION: u32 = 1 << 23;
    const CAUSES: u32 = 0x3f << 12;
    const FLUSH: u32 = 1 << 24;
    const INEXACT: u32 = 1;
    const UNDERFLOW: u32 = 1 << 1;
    const OVERFLOW: u32 = 1 << 2;
    const DIVIDE_BY_ZERO: u32 = 1 << 3;
    const INVALID: u32 = 1 << 4;

    pub(crate) fn fcsr(&self) -> u32 {
        self.fcsr
    }

    /// Commit a control-register write and report the resulting synchronous FPE.
    #[must_use = "true means an enabled FPE was raised and the instruction must not retire"]
    pub(crate) fn write_fcsr(&mut self, value: u32) -> bool {
        self.fcsr = value & Self::FCSR_WRITABLE;
        let enables = (self.fcsr >> 7) & Self::ENABLE_MASK;
        let causes = (self.fcsr >> 12) & Self::ENABLE_MASK;
        (enables & causes) != 0 || (self.fcsr & Self::UNIMPLEMENTED_CAUSE) != 0
    }

    pub(crate) fn signal_unimplemented(&mut self) {
        self.fcsr = (self.fcsr & !Self::CAUSES) | Self::UNIMPLEMENTED_CAUSE;
    }

    fn location(register: usize, full: bool) -> (usize, u32) {
        if full {
            (register, 0)
        } else {
            (register & !1, (register & 1) as u32 * 32)
        }
    }

    pub(crate) fn read_word(&self, register: usize, full: bool) -> u32 {
        let (index, shift) = Self::location(register, full);
        (self.registers[index] >> shift) as u32
    }

    pub(crate) fn write_word(&mut self, register: usize, full: bool, value: u32) {
        let (index, shift) = Self::location(register, full);
        let mask = u64::from(u32::MAX) << shift;
        self.registers[index] = (self.registers[index] & !mask) | (u64::from(value) << shift);
    }

    pub(crate) fn read_doubleword(&self, register: usize, full: bool) -> u64 {
        self.registers[Self::location(register, full).0]
    }

    pub(crate) fn write_doubleword(&mut self, register: usize, full: bool, value: u64) {
        self.registers[Self::location(register, full).0] = value;
    }

    pub(crate) fn move_register(&mut self, destination: usize, source: usize, full: bool) {
        // With FR clear, the source uses the even alias and the destination
        // still addresses its own entire raw register.
        self.registers[destination] = self.read_doubleword(source, full);
    }

    pub(crate) fn condition(&self) -> bool {
        self.fcsr & Self::CONDITION != 0
    }

    /// Compare the named operands and report an enabled Invalid exception.
    #[must_use = "true means an enabled FPE was raised and the instruction must not retire"]
    fn compare(&mut self, fs: usize, ft: usize, full: bool, single: bool, predicate: u32) -> bool {
        let fs = self.read_doubleword(fs, full);
        // In FR-clear single compares, only fs selects the even alias.
        let ft = self.read_doubleword(ft, full || single);
        let format = FloatFormat::for_width(single);
        let fs = format.bits(fs);
        let ft = format.bits(ft);
        let fs_nan = format.is_nan(fs);
        let ft_nan = format.is_nan(ft);
        self.fcsr &= !Self::CAUSES;
        let relation = if fs_nan || ft_nan {
            // The VR4300 treats a set leading fraction bit in a NaN as
            // signaling. Predicates with bit 3 set signal for either NaN.
            let invalid = (predicate & 8 != 0)
                || (fs_nan && fs & format.leading_fraction != 0)
                || (ft_nan && ft & format.leading_fraction != 0);
            if invalid && self.signal_flags(Self::INVALID) {
                return true;
            }
            1 // unordered
        } else {
            match Self::ordered_rank(fs, format.sign).cmp(&Self::ordered_rank(ft, format.sign)) {
                std::cmp::Ordering::Less => 4,
                std::cmp::Ordering::Equal => 2,
                std::cmp::Ordering::Greater => 0,
            }
        };
        self.fcsr &= !Self::CONDITION;
        if predicate & relation != 0 {
            self.fcsr |= Self::CONDITION;
        }
        false
    }

    /// Apply ABS or NEG and report whether FPE prevents the destination write.
    #[must_use = "true means an enabled FPE was raised and the instruction must not retire"]
    pub(crate) fn sign_operation(
        &mut self,
        destination: usize,
        source: usize,
        full: bool,
        single: bool,
        negate: bool,
    ) -> bool {
        let format = FloatFormat::for_width(single);
        let bits = format.bits(self.read_doubleword(source, full));
        let magnitude = bits & !format.sign;
        let nan = format.is_nan(bits);
        self.fcsr &= !Self::CAUSES;
        if format.unimplemented_input(bits) {
            self.fcsr |= Self::UNIMPLEMENTED_CAUSE;
            return true;
        }
        self.registers[destination] = if nan {
            if self.signal_flags(Self::INVALID) {
                return true;
            }
            format.default_nan()
        } else if negate {
            bits ^ format.sign
        } else {
            magnitude
        };
        false
    }

    /// Compute the guest square root and report an enabled FPE.
    fn square_root(
        &mut self,
        destination: usize,
        source: usize,
        full: bool,
        single: bool,
    ) -> Computation {
        let format = FloatFormat::for_width(single);
        let bits = format.bits(self.read_doubleword(source, full));
        self.fcsr &= !Self::CAUSES;
        if format.unimplemented_input(bits) {
            self.fcsr |= Self::UNIMPLEMENTED_CAUSE;
            return Computation::Exception { clocks: 2 };
        }
        let magnitude = bits & !format.sign;
        let (result, flags, clocks) = if format.is_nan(bits) || bits > format.sign {
            (format.default_nan(), Self::INVALID, 2)
        } else if magnitude == 0 || magnitude == format.infinity {
            (bits, 0, 2)
        } else {
            let (fraction, bias) = if single { (23, 127) } else { (52, 1023) };
            let implicit_bit = 1u64 << fraction;
            let significand = (bits & (implicit_bit - 1)) | implicit_bit;
            let exponent = (bits >> fraction) as i32 - bias;
            // Make the exponent even and scale the significand to the square
            // of the result's units. Binary64 needs at most 106 bits.
            let radicand = u128::from(significand) << (fraction + (exponent & 1));
            let root = radicand.isqrt();
            let remainder = radicand - root * root;
            let round_up = match self.rounding_mode() {
                // The squared midpoint is root² + root + 1/4. An integer
                // radicand cannot land on it, so root is the last lower case.
                Round::NearestTiesToEven => remainder > root,
                Round::TowardPositive => remainder != 0,
                _ => false,
            };
            let exponent_bits = ((exponent.div_euclid(2) + bias) as u64) << fraction;
            // Adding the fraction also carries a rounded significand of 2.0
            // into the next exponent. Roots of positive normals stay normal.
            let result = exponent_bits + (root as u64 - implicit_bit) + u64::from(round_up);
            (
                result,
                u32::from(remainder != 0) * Self::INEXACT,
                root_clocks(single),
            )
        };
        if self.signal_flags(flags) {
            return Computation::Exception { clocks };
        }
        self.registers[destination] = result;
        Computation::Complete { clocks }
    }

    // A valid input has magnitude below 2^53. Normalize both
    // significands to bit 52, split at the binary point and
    // leave all discarded bits in the Inexact decision.
    fn truncated(bits: u64, magnitude: u64, single: bool) -> StatusAnd<i128> {
        let (raw, bias) = if single {
            (magnitude << 29, 127)
        } else {
            (magnitude, 1023)
        };
        let shift = (52 + bias) - (raw >> 52);
        if shift > 52 {
            return if magnitude == 0 {
                Status::OK
            } else {
                Status::INEXACT
            }
            .and(0);
        }
        let mantissa = (raw & ((1 << 52) - 1)) | (1 << 52);
        let integer = mantissa >> shift;
        let status = if integer << shift == mantissa {
            Status::OK
        } else {
            Status::INEXACT
        };
        let value = i128::from(integer);
        status.and(if bits == magnitude { value } else { -value })
    }

    /// Convert a floating-point operand to a signed word or long.
    fn convert_to_fixed<const FAST: bool>(
        &mut self,
        destination: usize,
        source: usize,
        full: bool,
        single: bool,
        function: u32,
    ) -> Computation {
        let long = matches!(function, 0x08..=0x0b | 0x25);
        let round = if function >= 0x24 {
            self.rounding_mode()
        } else {
            Self::ROUNDING_MODES[(function & 3) as usize]
        };
        let format = FloatFormat::for_width(single);
        let bits = format.bits(self.read_doubleword(source, full));
        let magnitude = bits & !format.sign;
        let limit = match (single, long) {
            (true, false) => 0x4f00_0000,            // +2^31 as binary32
            (false, false) => 0x41e0_0000_0000_0000, // +2^31 as binary64
            (true, true) => 0x5a00_0000,             // +2^53 as binary32
            (false, true) => 0x4340_0000_0000_0000,  // +2^53 as binary64
        };
        self.fcsr &= !Self::CAUSES;
        // The word source range includes the negative endpoint. The long
        // range excludes both endpoints, including the representable -2^53.
        // Infinity and either guest NaN have magnitudes above these bounds.
        if format.is_subnormal(bits)
            || magnitude > limit
            || (magnitude == limit && (long || bits == magnitude))
        {
            self.fcsr |= Self::UNIMPLEMENTED_CAUSE;
            // Word overflow is rejected at +2^31 but takes the full
            // conversion until the magnitude reaches 2^32.
            let early = long || format.is_subnormal(bits) || magnitude >= limit + format.min_normal;
            return Computation::Exception {
                clocks: if early { 2 } else { FIXED_CLOCKS },
            };
        }
        let width = if long { 64 } else { 32 };
        let result = if FAST && round == Round::TowardZero {
            Self::truncated(bits, magnitude, single)
        } else if single {
            Single::from_bits(u128::from(bits)).to_i128_r(width, round, &mut false)
        } else {
            Double::from_bits(u128::from(bits)).to_i128_r(width, round, &mut false)
        };
        // Rounding can still put an in-range word source outside the result range.
        if result.status.contains(Status::INVALID_OP) {
            self.fcsr |= Self::UNIMPLEMENTED_CAUSE;
            return Computation::Exception {
                clocks: FIXED_CLOCKS,
            };
        }
        if result.status.contains(Status::INEXACT) && self.signal_flags(Self::INEXACT) {
            return Computation::Exception {
                clocks: FIXED_CLOCKS,
            };
        }
        // A word result replaces the entire raw destination and clears its high word.
        self.registers[destination] = if long {
            result.value as u64
        } else {
            u64::from(result.value as u32)
        };
        Computation::Complete {
            clocks: FIXED_CLOCKS,
        }
    }

    /// Convert a signed word or long to single or double precision.
    fn convert_from_fixed(
        &mut self,
        destination: usize,
        source: usize,
        full: bool,
        long: bool,
        single: bool,
    ) -> Computation {
        let raw = self.read_doubleword(source, full);
        let value = if long {
            raw as i64
        } else {
            i64::from(raw as i32)
        };
        self.fcsr &= !Self::CAUSES;
        // CVT.S.L and CVT.D.L accept sign-extended 56-bit integers.
        const LIMIT: i64 = 1 << 55;
        if !(-LIMIT..LIMIT).contains(&value) {
            self.fcsr |= Self::UNIMPLEMENTED_CAUSE;
            return Computation::Exception { clocks: 2 };
        }
        let round = self.rounding_mode();
        let result = if single {
            Single::from_i128_r(i128::from(value), round).map(|float| float.to_bits())
        } else {
            Double::from_i128_r(i128::from(value), round).map(|float| float.to_bits())
        };
        if result.status.contains(Status::INEXACT) && self.signal_flags(Self::INEXACT) {
            return Computation::Exception {
                clocks: FIXED_CLOCKS,
            };
        }
        self.registers[destination] = result.value as u64;
        Computation::Complete {
            clocks: if value == 0 { 2 } else { FIXED_CLOCKS },
        }
    }

    /// Convert between the guest single and double formats.
    #[must_use = "true means an enabled FPE was raised and the instruction must not retire"]
    fn convert_precision<const FAST: bool>(
        &mut self,
        destination: usize,
        source: usize,
        full: bool,
        source_single: bool,
        destination_single: bool,
    ) -> bool {
        let source_format = FloatFormat::for_width(source_single);
        let bits = source_format.bits(self.read_doubleword(source, full));
        if source_single == destination_single || source_format.unimplemented_input(bits) {
            self.signal_unimplemented();
            return true;
        }
        self.fcsr &= !Self::CAUSES;

        let target_format = FloatFormat::for_width(destination_single);
        let round = self.rounding_mode();
        let result = if source_format.is_nan(bits) {
            Status::INVALID_OP.and(target_format.default_nan())
        } else if destination_single {
            let input = Double::from_bits(u128::from(bits));
            let converted: StatusAnd<Single> = input.convert_r(round, &mut false);
            target_format.correct_packed_range(
                converted.map(|value| value.to_bits() as u64),
                || {
                    let widened: StatusAnd<IeeeFloat<ExtendedSingle>> =
                        input.convert_r(round, &mut false);
                    widened.value
                },
            )
        } else if FAST {
            // Widen a normal, infinity or signed zero exactly. Exceptional
            // inputs and invalid source formats have already been handled.
            Status::OK.and(f64::from(f32::from_bits(bits as u32)).to_bits())
        } else {
            let converted: StatusAnd<Double> =
                Single::from_bits(u128::from(bits)).convert_r(round, &mut false);
            converted.map(|value| value.to_bits() as u64)
        };
        self.write_computation_result(destination, &target_format, round, result)
    }

    /// Execute an arithmetic operation with guest rounding and exceptions.
    /// Keep the binary computation out of the common callback for
    /// moves, unary operations and comparisons.
    #[inline(never)]
    fn binary_operation<const FAST: bool>(&mut self, op: &Cop1Binary, full: bool) -> Computation {
        let Cop1Binary {
            destination,
            left: fs,
            right: ft,
            single,
            operation,
        } = *op;
        let format = FloatFormat::for_width(single);
        let left = format.bits(self.read_doubleword(fs, full));
        let right = format.bits(self.read_doubleword(ft, true));
        self.fcsr &= !Self::CAUSES;
        if format.unimplemented_input(left) || format.unimplemented_input(right) {
            self.fcsr |= Self::UNIMPLEMENTED_CAUSE;
            return Computation::Exception { clocks: 2 };
        }
        let round = self.rounding_mode();
        let result = if format.is_nan(left) || format.is_nan(right) {
            Status::INVALID_OP.and(format.default_nan())
        } else if FAST
            && single
            && round == Round::NearestTiesToEven
            && let Some(result) = operation.nearest_single(left as u32, right as u32)
        {
            result
        } else if FAST
            && !single
            && let Some(result) = operation.exact_double_product(left, right)
        {
            result
        } else if single {
            format
                .rounded_binary::<Single, IeeeFloat<ExtendedSingle>>(left, right, round, operation)
        } else {
            format
                .rounded_binary::<Double, IeeeFloat<ExtendedDouble>>(left, right, round, operation)
        };

        // Classify the original operands, including on a result exception.
        // For MUL a normal power of two needs only exponent adjustment.
        let short = |bits: u64| {
            let magnitude = bits & !format.sign;
            magnitude == 0
                || magnitude >= format.infinity
                || (matches!(operation, BinaryOperation::Multiply)
                    && magnitude & (format.min_normal - 1) == 0)
        };
        let clocks = if short(left) || short(right) {
            2
        } else {
            operation.long_clocks(single)
        };
        if self.write_computation_result(destination, &format, round, result) {
            Computation::Exception { clocks }
        } else {
            Computation::Complete { clocks }
        }
    }

    fn write_computation_result(
        &mut self,
        destination: usize,
        format: &FloatFormat,
        round: Round,
        mut result: StatusAnd<u64>,
    ) -> bool {
        let flags = if result.status.contains(Status::INVALID_OP) {
            result.value = format.default_nan();
            Self::INVALID
        } else if format.is_subnormal(result.value) || result.status.contains(Status::UNDERFLOW) {
            if self.fcsr & Self::FLUSH == 0
                || self.fcsr & ((Self::UNDERFLOW | Self::INEXACT) << 7) != 0
            {
                self.fcsr |= Self::UNIMPLEMENTED_CAUSE;
                return true;
            }
            let sign = result.value & format.sign;
            result.value = sign;
            if (round == Round::TowardPositive && sign == 0)
                || (round == Round::TowardNegative && sign != 0)
            {
                result.value |= format.min_normal;
            }
            Self::UNDERFLOW | Self::INEXACT
        } else {
            (u32::from(result.status.contains(Status::INEXACT)) * Self::INEXACT)
                | (u32::from(result.status.contains(Status::OVERFLOW)) * Self::OVERFLOW)
                | (u32::from(result.status.contains(Status::DIV_BY_ZERO)) * Self::DIVIDE_BY_ZERO)
        };
        if self.signal_flags(flags) {
            return true;
        }
        self.registers[destination] = result.value;
        false
    }

    fn rounding_mode(&self) -> Round {
        Self::ROUNDING_MODES[(self.fcsr & 3) as usize]
    }

    fn signal_flags(&mut self, flags: u32) -> bool {
        let enables = (self.fcsr >> 7) & Self::ENABLE_MASK;
        self.fcsr |= flags << 12;
        self.fcsr |= (flags & !enables) << 2;
        flags & enables != 0
    }

    fn ordered_rank(bits: u64, sign: u64) -> i64 {
        let magnitude = (bits & !sign) as i64;
        if bits & sign != 0 {
            -magnitude
        } else {
            magnitude
        }
    }

    #[cfg(feature = "flat-runtime")]
    pub(crate) fn registers_and_fcsr(&mut self) -> (&mut [u64; 32], &mut u32) {
        (&mut self.registers, &mut self.fcsr)
    }

    pub(crate) fn registers(&self) -> &[u64; 32] {
        &self.registers
    }
}

#[cfg(test)]
mod tests {
    use super::BinaryOperation::*;
    use super::{Computation, Cop1};
    use rustc_apfloat::Status;

    #[test]
    fn exact_products_only_use_normal_inputs_and_safe_exponents() {
        const ONE: u64 = 0x3ff0_0000_0000_0000;
        const LOW: u64 = 0x0010_0000_0000_0000;
        const HIGH: u64 = 0x7fe0_0000_0000_0000;
        // The low term in (1 + 2^-23)^2 is 2^-46, bit 6.
        let wider = 0x3ff0_0000_2000_0000;
        for (a, b, product) in [
            (wider, wider, 0x3ff0_0000_4000_0040),
            (LOW, ONE, LOW),
            (ONE + 1, 0xc000_0000_0000_0000, 0xc000_0000_0000_0001),
            // 1.5 * 1.5 carries into the largest normal exponent.
            (
                0x7fd8_0000_0000_0000,
                0x3ff8_0000_0000_0000,
                0x7fe2_0000_0000_0000,
            ),
        ] {
            for (x, y) in [(a, b), (b, a)] {
                assert_eq!(
                    Multiply.exact_double_product(x, y),
                    Some(Status::OK.and(product))
                );
            }
        }
        for (a, b) in [
            (wider + 1, wider), // a discarded bit could change the answer
            (LOW, ONE - 1),
            (HIGH, ONE),
            (0, ONE),
            (LOW - 1, ONE),
            (0x7ff0_0000_0000_0000, ONE),
        ] {
            assert_eq!(Multiply.exact_double_product(a, b), None);
        }
        assert_eq!(Add.exact_double_product(ONE, ONE), None);
    }

    #[test]
    fn aliased_conversions_keep_signed_results_and_preserve_the_destination_on_a_trap() {
        // Source and destination alias. TRUNC ignores RM. CVT uses it.
        const WORD: u32 = 0x4620_108d; // trunc.w.d f2,f2
        const LONG: u32 = 0x4620_1089; // trunc.l.d f2,f2
        const SINGLE: u32 = 0x4600_108d; // trunc.w.s f2,f2
        const CVT: u32 = 0x4620_10a4; // cvt.w.d f2,f2
        const WIDEN: u32 = 0x4600_10a1; // cvt.d.s f2,f2
        let x = 0xbffc_0000_0000_0000; // -1.75
        for (op, input, mode, result, flags, clocks, trap) in [
            (WORD, x, 3, 0xffff_ffff, 0x1004, 5, false),
            (LONG, x, 0, u64::MAX, 0x1004, 5, false),
            (CVT, x, 1, 0xffff_ffff, 0x1004, 5, false),
            (CVT, x, 3, 0xffff_fffe, 0x1004, 5, false),
            (SINGLE, 0xbf7f_ffff, 0, 0, 0x1004, 5, false),
            (SINGLE, 0x8000_0000, 0, 0, 0, 5, false),
            (WORD, 0xc1e0_0000_0000_0000, 0, 0x8000_0000, 0, 5, false),
            (LONG, 0x433f_ffff_ffff_ffff, 0, (1 << 53) - 1, 0, 5, false),
            (WORD, x, 0x80, x, 0x1000, 5, true),
            (
                LONG,
                0x4340_0000_0000_0000,
                0,
                0x4340_0000_0000_0000,
                0x20000,
                2,
                true,
            ),
            (SINGLE, 1, 0, 1, 0x20000, 2, true),
            (WIDEN, 0x8000_0000, 2, 0x8000_0000_0000_0000, 0, 1, false),
            (WIDEN, 0xff80_0000, 3, 0xfff0_0000_0000_0000, 0, 1, false),
            (WIDEN, 0x0080_0000, 1, 0x3810_0000_0000_0000, 0, 1, false),
        ] {
            let mut cop1 = Cop1::default();
            cop1.registers[2] = input;
            cop1.fcsr = mode;
            #[cfg(feature = "native-cpu")]
            {
                let mut compiled = cop1;
                let callback = super::Cop1Arithmetic::Unary(super::Cop1Unary::decode(op).unwrap());
                let retired = callback.try_retire(&mut compiled, true);
                assert_eq!(retired, (!trap).then_some(clocks));
                assert_eq!(compiled.registers[2], result);
                // A compiled refusal must leave exception delivery to retry.
                assert_eq!(compiled.fcsr, if trap { mode } else { mode | flags });
            }
            let outcome = match cop1.resident_arithmetic(op, true).unwrap() {
                Computation::Complete { clocks } => (clocks, false),
                Computation::Exception { clocks } => (clocks, true),
            };
            assert_eq!(outcome, (clocks, trap));
            assert_eq!(cop1.registers[2], result);
            assert_eq!(cop1.fcsr, mode | flags);
        }
    }

    #[test]
    fn nearest_single_rounds_halfway_to_even_and_keeps_the_inexact_flag() {
        // At 1, half a single ULP is 2^-24. Test even and odd retained
        // bits, the carry to 2, and a product exactly between two singles.
        for (op, a, b, bits) in [
            (Add, 0x3f80_0000, 0x3380_0000, 0x3f80_0000),
            (Add, 0x3f80_0001, 0x3380_0000, 0x3f80_0002),
            (Add, 0x3fff_ffff, 0x3380_0000, 0x4000_0000),
            (Multiply, 0xbf80_0001, 0x3fc0_0000, 0xbfc0_0002),
            (Subtract, 0x3f80_0000, 0x3180_0000, 0x3f80_0000),
        ] {
            assert_eq!(op.nearest_single(a, b), Some(Status::INEXACT.and(bits)));
        }
        assert_eq!(
            Subtract.nearest_single(0x3fc0_0002, 0x3fc0_0000),
            Some(Status::OK.and(0x3480_0000)) // two ULPs at 1.5
        );
    }

    #[test]
    fn nearest_single_division_uses_the_remainder() {
        // 1/3 leaves 2/3 of a unit after truncation. The last two
        // quotients have twice the remainder one below and one above
        // the divisor, respectively. Exercise both normalization shifts.
        for (a, b, result, status) in [
            (0x3f80_0000, 0x4040_0000, 0x3eaa_aaab, Status::INEXACT),
            (0x3f80_0000, 0x4000_0000, 0x3f00_0000, Status::OK),
            (0x8080_0000, 0xbf80_0000, 0x0080_0000, Status::OK),
            (0x7eff_ffff, 0xbf80_0000, 0xfeff_ffff, Status::OK),
            (0x3fff_fffd, 0x3fff_efff, 0x3f80_07ff, Status::INEXACT),
            (0x3f80_0000, 0x3fff_ffff, 0x3f00_0001, Status::INEXACT),
        ] {
            assert_eq!(Divide.nearest_single(a, b), Some(status.and(result)));
        }
    }

    #[test]
    fn inexact_division_preserves_the_dividend_on_a_trap() {
        const DIV: u32 = 0x4604_1083; // div.s f2,f2,f4
        let mut cop1 = Cop1::default();
        cop1.registers[2] = 0x1234_5678_3f80_0000; // 1 with a nonzero upper word
        cop1.registers[4] = 0x4040_0000; // 3
        // Keep the condition and an earlier sticky flag, replace its cause.
        cop1.fcsr = 0x0080_80a0;
        #[cfg(feature = "native-cpu")]
        {
            let callback = super::Cop1Arithmetic::Binary(super::Cop1Binary::decode(DIV).unwrap());
            let mut compiled = cop1;
            assert_eq!(callback.try_retire(&mut compiled, true), None);
            assert_eq!(compiled.fcsr, cop1.fcsr);
            assert_eq!(compiled.registers, cop1.registers);
        }
        assert!(matches!(
            cop1.resident_arithmetic(DIV, true),
            Some(Computation::Exception { clocks: 29 })
        ));
        assert_eq!(cop1.registers[2], 0x1234_5678_3f80_0000);
        assert_eq!(cop1.fcsr, 0x0080_10a0);

        // Mask Inexact and retry the same operands. For positive 1/3
        // only nearest and upward round to the larger neighbor.
        for (mode, bits) in [
            (0, 0x3eaa_aaab),
            (1, 0x3eaa_aaaa),
            (2, 0x3eaa_aaab),
            (3, 0x3eaa_aaaa),
        ] {
            let mut retry = cop1;
            retry.fcsr = (retry.fcsr & !0x80) | mode;
            assert!(matches!(
                retry.resident_arithmetic(DIV, true),
                Some(Computation::Complete { clocks: 29 })
            ));
            assert_eq!(retry.registers[2], bits);
            assert_eq!(retry.fcsr, 0x0080_1024 | mode);
        }
    }

    #[test]
    fn nearest_single_keeps_the_sign_of_zero() {
        const NEG_ZERO: u32 = 0x8000_0000;
        const HALF: u32 = 0x3f00_0000;
        for (op, left, right, bits) in [
            (Add, NEG_ZERO, NEG_ZERO, NEG_ZERO),
            (Add, 0, NEG_ZERO, 0),
            (Subtract, NEG_ZERO, 0, NEG_ZERO),
            (Subtract, NEG_ZERO, NEG_ZERO, 0),
            (Subtract, 0, HALF, 0xbf00_0000),
            (Subtract, HALF, NEG_ZERO, HALF),
            (Multiply, NEG_ZERO, HALF, NEG_ZERO),
            (Multiply, 0xbf00_0000, NEG_ZERO, 0),
        ] {
            assert_eq!(
                op.nearest_single(left, right),
                Some(Status::OK.and(u64::from(bits)))
            );
        }
    }

    #[test]
    fn nearest_single_leaves_special_values_and_range_checks_to_apfloat() {
        for (op, a, b) in [
            (Add, 0x3f80_0000, 0x3100_0000), // exponent gap 29
            (Subtract, 0x3f80_0000, 0x3f80_0000),
            (Multiply, 0x0080_0000, 0x3f00_0000),
            (Multiply, 0x7f7f_ffff, 0x4000_0000),
            (Multiply, 0x0000_0001, 0x4000_0000),
            (Add, 0x8000_0000, 0x0000_0001),
            (Multiply, 0x7f80_0000, 0),
            (Multiply, 0, 0x7fc0_0000),
            (Divide, 0, 0x3f80_0000),
            (Add, 0x3f80_0000, 0x7f80_0000),
            (Add, 0x7fc0_0001, 0x3f80_0000),
            (Divide, 0x3f80_0000, 0),
            (Divide, 0x0080_0000, 0x3f80_0001),
            (Divide, 0x7f00_0000, 0x3f80_0000),
        ] {
            assert_eq!(op.nearest_single(a, b), None);
        }
    }
}
