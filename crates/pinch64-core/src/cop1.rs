// SPDX-License-Identifier: GPL-3.0-or-later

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
}

impl FloatFormat {
    fn for_width(single: bool) -> Self {
        if single {
            Self {
                sign: 1 << 31,
                infinity: 0x7f80_0000,
                min_normal: 0x0080_0000,
                leading_fraction: 1 << 22,
            }
        } else {
            Self {
                sign: 1 << 63,
                infinity: 0x7ff0_0000_0000_0000,
                min_normal: 0x0010_0000_0000_0000,
                leading_fraction: 1 << 51,
            }
        }
    }

    fn bits(&self, storage: u64) -> u64 {
        storage & (self.sign | (self.sign - 1))
    }
}

impl Cop1 {
    pub(crate) const IMPLEMENTATION: u32 = 0x0a00;
    const FCSR_WRITABLE: u32 = 0x0183_ffff;
    const ENABLE_MASK: u32 = 0x1f;
    const UNIMPLEMENTED_CAUSE: u32 = 1 << 17;
    const CONDITION: u32 = 1 << 23;
    const CAUSES: u32 = 0x3f << 12;
    const INVALID_CAUSE: u32 = 1 << 16;
    const INVALID_ENABLE: u32 = 1 << 11;
    const INVALID_FLAG: u32 = 1 << 6;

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
        let fs_nan = (fs & !format.sign) > format.infinity;
        let ft_nan = (ft & !format.sign) > format.infinity;
        self.fcsr &= !Self::CAUSES;
        let relation = if fs_nan || ft_nan {
            // The VR4300 treats a set leading fraction bit in a NaN as
            // signaling. Predicates with bit 3 set signal for either NaN.
            let invalid = (predicate & 8 != 0)
                || (fs_nan && fs & format.leading_fraction != 0)
                || (ft_nan && ft & format.leading_fraction != 0);
            if invalid && self.signal_invalid() {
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
        let nan = magnitude > format.infinity;
        self.fcsr &= !Self::CAUSES;
        if (magnitude != 0 && magnitude < format.min_normal)
            || (nan && magnitude & format.leading_fraction == 0)
        {
            self.fcsr |= Self::UNIMPLEMENTED_CAUSE;
            return true;
        }
        self.registers[destination] = if nan {
            if self.signal_invalid() {
                return true;
            }
            format.infinity | (format.leading_fraction - 1)
        } else if negate {
            bits ^ format.sign
        } else {
            magnitude
        };
        false
    }

    fn signal_invalid(&mut self) -> bool {
        self.fcsr |= Self::INVALID_CAUSE;
        if self.fcsr & Self::INVALID_ENABLE != 0 {
            return true;
        }
        self.fcsr |= Self::INVALID_FLAG;
        false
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
