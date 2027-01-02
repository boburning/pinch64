// SPDX-License-Identifier: GPL-3.0-or-later

use crate::{PhysicalAddress, machine::RDRAM_ROW_BYTES};

/// Cartridge-profile MI mode, interrupt mask and register mirrors.
#[derive(Clone, Copy, Default, PartialEq, serde::Serialize, serde::Deserialize)]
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

    /// The interrupts that reach the CPU.
    pub(crate) fn mask(&self) -> u8 {
        self.mask
    }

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
                // Setting and clearing Repeat together changes nothing, and
                // only a set takes the count.
                match word & 0x180 {
                    0x100 => {
                        self.repeat = true;
                        self.repeat_count = word as u8 & 0x7f;
                    }
                    0x80 => self.repeat = false,
                    _ => {}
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
        pattern: [u8; 8],
        ram: &mut [u8],
        mut hidden: Option<&mut crate::hidden_rdram::HiddenRdram>,
        layout: crate::ri::RdramMap,
    ) -> bool {
        let count = u32::from(self.repeat_count) + 1;
        let lane = physical.0 & 7;
        let bytes = count.saturating_sub(lane);
        let row_offset = physical.0 % RDRAM_ROW_BYTES;
        let first_bytes = bytes.min(RDRAM_ROW_BYTES - row_offset);
        let wrapped_bytes = bytes - first_bytes;
        // Validate both ranges before changing RAM or consuming Repeat.
        let Some(first) = layout.range(physical, first_bytes.max(1) as usize) else {
            return false;
        };
        let wrapped = if wrapped_bytes == 0 {
            None
        } else {
            let row = PhysicalAddress(physical.0 - row_offset);
            let Some(range) = layout.range(row, wrapped_bytes as usize) else {
                return false;
            };
            Some(range)
        };
        let first = first.start..first.start + first_bytes as usize;
        Self::repeat_pattern(&mut ram[first.clone()], pattern, lane as usize);
        // Each repeat is a doubleword transfer; only the edges can be partial.
        crate::hidden_rdram::transfer(hidden.as_deref_mut(), ram, first);
        if let Some(range) = wrapped {
            Self::repeat_pattern(&mut ram[range.clone()], pattern, 0);
            crate::hidden_rdram::transfer(hidden, ram, range);
        }
        self.consume_repeat();
        true
    }

    fn repeat_pattern(bytes: &mut [u8], pattern: [u8; 8], lane: usize) {
        let (first, rest) = bytes.split_at_mut(bytes.len().min(8 - lane));
        first.copy_from_slice(&pattern[lane..lane + first.len()]);
        for chunk in rest.chunks_mut(8) {
            chunk.copy_from_slice(&pattern[..chunk.len()]);
        }
    }

    pub(crate) fn interrupt_requested(&self, sources: u8) -> bool {
        self.mask & sources != 0
    }

    pub(crate) fn state_bytes(&self) -> [u8; 2] {
        [self.mask, self.mode() as u8]
    }
}
