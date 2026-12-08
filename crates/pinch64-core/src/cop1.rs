// SPDX-License-Identifier: GPL-3.0-or-later

/// Raw floating-point register storage. FR changes which slices are named by
/// transfer instructions without relocating bits.
#[derive(Clone, Copy, Default)]
pub(crate) struct Cop1 {
    registers: [u64; 32],
    fcsr: u32,
}

impl Cop1 {
    pub(crate) const IMPLEMENTATION: u32 = 0x0a00;
    const FCSR_WRITABLE: u32 = 0x0183_ffff;
    const ENABLE_MASK: u32 = 0x1f;
    const UNIMPLEMENTED_CAUSE: u32 = 1 << 17;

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
        self.fcsr & (1 << 23) != 0
    }

    pub(crate) fn registers(&self) -> &[u64; 32] {
        &self.registers
    }
}
