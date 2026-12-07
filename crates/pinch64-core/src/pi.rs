// SPDX-License-Identifier: GPL-3.0-or-later

use crate::PhysicalAddress;

/// Defined timing fields in address order for PI bus domains 1 and 2.
#[derive(Clone, Copy, Default)]
pub(crate) struct PiDomains([u8; 8]);

impl PiDomains {
    fn index(physical: PhysicalAddress) -> Option<usize> {
        const BASE: u32 = 0x0460_0000;
        const END: u32 = 0x046f_ffff;
        let address = physical.0;
        if !(BASE..=END).contains(&address) {
            return None;
        }
        // N64brew Memory Map rev. 5763 mirrors the 64-byte register unit.
        let offset = address & 0x3f;
        if !(0x14..=0x30).contains(&offset) || !offset.is_multiple_of(4) {
            return None;
        }
        Some(((offset - 0x14) / 4) as usize)
    }

    pub(crate) fn read_word(&self, physical: PhysicalAddress) -> Option<u32> {
        Some(u32::from(self.0[Self::index(physical)?]))
    }

    pub(crate) fn write_word(&mut self, physical: PhysicalAddress, word: u32) -> bool {
        let Some(index) = Self::index(physical) else {
            return false;
        };
        // LAT, PWD, PGS and RLS are 8, 8, 4 and 2 bits respectively.
        const FIELD_MASKS: [u8; 4] = [0xff, 0xff, 0xf, 0x3];
        self.0[index] = word as u8 & FIELD_MASKS[index % FIELD_MASKS.len()];
        true
    }

    pub(crate) fn fields(&self) -> &[u8; 8] {
        &self.0
    }
}
