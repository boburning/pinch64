// SPDX-License-Identifier: GPL-3.0-or-later

use crate::{PhysicalAddress, machine::RDRAM_ROW_BYTES};

/// Cartridge-profile MI mode, interrupt mask and register mirrors.
#[derive(Clone, Copy, Default)]
pub(crate) struct MipsInterface {
    mask: u8,
    repeat_count: u8,
    repeat: bool,
    upper: bool,
}

impl MipsInterface {
    pub(crate) const SP_INTERRUPT: u8 = 1;
    pub(crate) const SI_INTERRUPT: u8 = 1 << 1;
    pub(crate) const AI_INTERRUPT: u8 = 1 << 2;
    pub(crate) const VI_INTERRUPT: u8 = 1 << 3;
    pub(crate) const PI_INTERRUPT: u8 = 1 << 4;
    pub(crate) const DP_INTERRUPT: u8 = 1 << 5;

    pub(crate) fn read_word(&self, physical: PhysicalAddress, sources: u8) -> Option<u32> {
        match physical.0 & 0xfff0_000f {
            0x0430_0000 => Some(u32::from(self.mode())),
            0x0430_0004 => Some(0x0202_0102),
            0x0430_0008 => Some(u32::from(sources)),
            0x0430_000c => Some(u32::from(self.mask)),
            _ => None,
        }
    }

    pub(crate) fn write_word(&mut self, physical: PhysicalAddress, word: u32) -> bool {
        match physical.0 & 0xfff0_000f {
            0x0430_0000 if word & 0x0600 == 0 => {
                // ClearDP (bit 11) is applied to the DPC by the machine.
                self.repeat_count = word as u8 & 0x7f;
                if word & 0x100 != 0 {
                    self.repeat = true;
                } else if word & 0x80 != 0 {
                    self.repeat = false;
                }
                if word & 0x2000 != 0 {
                    self.upper = true;
                } else if word & 0x1000 != 0 {
                    self.upper = false;
                }
            }
            0x0430_0004 | 0x0430_0008 => {} // Read-only version and source registers.
            0x0430_000c => {
                // Each source has consecutive clear and set command bits.
                for source in 0..6 {
                    if word & (1 << (2 * source)) != 0 {
                        self.mask &= !(1 << source);
                    }
                    if word & (2 << (2 * source)) != 0 {
                        self.mask |= 1 << source;
                    }
                }
            }
            _ => return false,
        }
        true
    }

    fn mode(&self) -> u16 {
        u16::from(self.repeat_count) | (u16::from(self.repeat) << 7) | (u16::from(self.upper) << 9)
    }

    pub(crate) fn upper(&self) -> bool {
        self.upper
    }

    pub(crate) fn repeating(&self) -> bool {
        self.repeat
    }

    pub(crate) fn repeat_length(&self) -> Option<u32> {
        self.repeat.then_some(u32::from(self.repeat_count) + 1)
    }

    pub(crate) fn consume_repeat(&mut self) {
        self.repeat = false;
    }

    pub(crate) fn write_repeat(
        &mut self,
        physical: PhysicalAddress,
        bytes: &[u8],
        ram: &mut [u8],
        hidden: Option<&mut [u8]>,
        layout: crate::ri::RdramMap,
    ) -> bool {
        let count = u32::from(self.repeat_count) + 1;
        // The supported DBus start has no lane offset, and all repeats
        // stay within the selected RDRAM row.
        if !physical.0.is_multiple_of(8) || physical.0 % RDRAM_ROW_BYTES + count > RDRAM_ROW_BYTES {
            return false;
        }
        let Some(range) = layout.range(physical, count as usize) else {
            return false;
        };

        let mut pattern = [0; 8];
        pattern[..bytes.len()].copy_from_slice(bytes);
        if bytes.len() < 8 {
            pattern.copy_within(..4, 4);
        }
        for chunk in ram[range.clone()].chunks_mut(8) {
            chunk.copy_from_slice(&pattern[..chunk.len()]);
        }
        // Each repeat is a doubleword transfer; only the last can be partial.
        crate::hidden_rdram::transfer(hidden, ram, range);
        self.consume_repeat();
        true
    }

    pub(crate) fn interrupt_requested(&self, sources: u8) -> bool {
        self.mask & sources != 0
    }

    pub(crate) fn state_bytes(&self) -> [u8; 2] {
        [self.mask, self.mode() as u8]
    }
}
