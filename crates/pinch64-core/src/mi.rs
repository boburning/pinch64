// SPDX-License-Identifier: GPL-3.0-or-later

use crate::PhysicalAddress;

/// Cartridge-profile RCP interrupt mask and MI register mirrors.
#[derive(Clone, Copy, Default)]
pub(crate) struct MipsInterface {
    mask: u8,
}

impl MipsInterface {
    pub(crate) const PI_INTERRUPT: u8 = 1 << 4;

    pub(crate) fn read_word(&self, physical: PhysicalAddress, sources: u8) -> Option<u32> {
        match physical.0 & 0xfff0_000f {
            0x0430_0004 => Some(0x0202_0102),
            0x0430_0008 => Some(u32::from(sources)),
            0x0430_000c => Some(u32::from(self.mask)),
            _ => None,
        }
    }

    pub(crate) fn write_word(&mut self, physical: PhysicalAddress, word: u32) -> bool {
        if physical.0 & 0xfff0_000f != 0x0430_000c {
            return false;
        }

        // Each source has consecutive clear and set command bits.
        for source in 0..6 {
            if word & (1 << (2 * source)) != 0 {
                self.mask &= !(1 << source);
            }
            if word & (2 << (2 * source)) != 0 {
                self.mask |= 1 << source;
            }
        }
        true
    }

    pub(crate) fn interrupt_requested(&self, sources: u8) -> bool {
        self.mask & sources != 0
    }

    pub(crate) fn mask(&self) -> u8 {
        self.mask
    }
}
