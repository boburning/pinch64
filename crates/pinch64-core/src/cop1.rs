// SPDX-License-Identifier: GPL-3.0-or-later

/// Raw floating-point register storage. FR changes which slices are named by
/// transfer instructions without relocating bits.
#[derive(Clone, Copy, Default)]
pub(crate) struct Cop1 {
    registers: [u64; 32],
}

impl Cop1 {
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

    pub(crate) fn registers(&self) -> &[u64; 32] {
        &self.registers
    }
}
