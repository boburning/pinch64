// SPDX-License-Identifier: GPL-3.0-or-later

use rustc_apfloat::{
    Float, FloatConvert, Round, Status, StatusAnd,
    ieee::{Double, Quad, Single},
};

/// Raw floating-point register storage. FR changes which slices are named by
/// transfer instructions without relocating bits.
#[derive(Clone, Copy, Default)]
pub(crate) struct Cop1 {
    registers: [u64; 32],
    fcsr: u32,
}

struct FloatFormat {
    sign: u64,
    infinity: u64,
    min_normal: u64,
    leading_fraction: u64,
    overflow_in_quad: u128,
}

impl FloatFormat {
    fn for_width(single: bool) -> Self {
        if single {
            Self {
                sign: 1 << 31,
                infinity: 0x7f80_0000,
                min_normal: 0x0080_0000,
                leading_fraction: 1 << 22,
                overflow_in_quad: (16383 + 128) << 112,
            }
        } else {
            Self {
                sign: 1 << 63,
                infinity: 0x7ff0_0000_0000_0000,
                min_normal: 0x0010_0000_0000_0000,
                leading_fraction: 1 << 51,
                overflow_in_quad: (16383 + 1024) << 112,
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

    fn rounded_add<F: Float + FloatConvert<Quad>>(
        &self,
        left: u64,
        right: u64,
        round: Round,
    ) -> StatusAnd<u64> {
        let left = F::from_bits(u128::from(left));
        let right = F::from_bits(u128::from(right));
        let mut sum = left.add_r(right, round).map(|value| value.to_bits() as u64);
        if sum.status == Status::INEXACT && sum.value & !self.sign == self.infinity - 1 {
            // APFloat can omit Overflow for directed finite saturation.
            // The wider format represents both inputs and the exact power of
            // two at the target limit. Rounding toward zero in that format
            // cannot move a sum to the other side of that limit.
            let wide_left: StatusAnd<Quad> = left.convert(&mut false);
            let wide_right: StatusAnd<Quad> = right.convert(&mut false);
            let magnitude = wide_left
                .value
                .add_r(wide_right.value, Round::TowardZero)
                .value
                .to_bits()
                & !(1 << 127);
            if magnitude >= self.overflow_in_quad {
                sum.status |= Status::OVERFLOW;
            }
        }
        sum
    }
}

impl Cop1 {
    pub(crate) const IMPLEMENTATION: u32 = 0x0a00;
    const FCSR_WRITABLE: u32 = 0x0183_ffff;
    const ENABLE_MASK: u32 = 0x1f;
    const UNIMPLEMENTED_CAUSE: u32 = 1 << 17;
    const CONDITION: u32 = 1 << 23;
    const CAUSES: u32 = 0x3f << 12;
    const FLUSH: u32 = 1 << 24;
    const INEXACT: u32 = 1;
    const UNDERFLOW: u32 = 1 << 1;
    const OVERFLOW: u32 = 1 << 2;
    const INVALID: u32 = 1 << 4;

    pub(crate) fn fcsr(&self) -> u32 {
        self.fcsr
    }

    /// Commit a control-register write and report the resulting synchronous FPE.
    pub(crate) fn write_fcsr(&mut self, value: u32) -> bool {
        self.fcsr = value & Self::FCSR_WRITABLE;
        let enables = (self.fcsr >> 7) & Self::ENABLE_MASK;
        let causes = (self.fcsr >> 12) & Self::ENABLE_MASK;
        (enables & causes) != 0 || (self.fcsr & Self::UNIMPLEMENTED_CAUSE) != 0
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
    pub(crate) fn compare(
        &mut self,
        fs: usize,
        ft: usize,
        full: bool,
        single: bool,
        predicate: u32,
    ) -> bool {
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

    /// Execute ADD or SUB with the guest rounding and exception controls.
    pub(crate) fn add_sub(
        &mut self,
        destination: usize,
        fs: usize,
        ft: usize,
        full: bool,
        single: bool,
        subtract: bool,
    ) -> bool {
        let format = FloatFormat::for_width(single);
        let left = format.bits(self.read_doubleword(fs, full));
        let right = format.bits(self.read_doubleword(ft, true));
        self.fcsr &= !Self::CAUSES;
        if format.unimplemented_input(left) || format.unimplemented_input(right) {
            self.fcsr |= Self::UNIMPLEMENTED_CAUSE;
            return true;
        }
        let round = [
            Round::NearestTiesToEven,
            Round::TowardZero,
            Round::TowardPositive,
            Round::TowardNegative,
        ][(self.fcsr & 3) as usize];
        let mut sum = if format.is_nan(left) || format.is_nan(right) {
            Status::INVALID_OP.and(format.default_nan())
        } else {
            let right = if subtract { right ^ format.sign } else { right };
            if single {
                format.rounded_add::<Single>(left, right, round)
            } else {
                format.rounded_add::<Double>(left, right, round)
            }
        };

        let flags = if sum.status.contains(Status::INVALID_OP) {
            sum.value = format.default_nan();
            Self::INVALID
        } else if format.is_subnormal(sum.value) {
            if self.fcsr & Self::FLUSH == 0
                || self.fcsr & ((Self::UNDERFLOW | Self::INEXACT) << 7) != 0
            {
                self.fcsr |= Self::UNIMPLEMENTED_CAUSE;
                return true;
            }
            let sign = sum.value & format.sign;
            sum.value = sign;
            if (round == Round::TowardPositive && sign == 0)
                || (round == Round::TowardNegative && sign != 0)
            {
                sum.value |= format.min_normal;
            }
            Self::UNDERFLOW | Self::INEXACT
        } else {
            (u32::from(sum.status.contains(Status::INEXACT)) * Self::INEXACT)
                | (u32::from(sum.status.contains(Status::OVERFLOW)) * Self::OVERFLOW)
        };
        if self.signal_flags(flags) {
            return true;
        }
        self.registers[destination] = sum.value;
        false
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

    pub(crate) fn registers(&self) -> &[u64; 32] {
        &self.registers
    }
}
