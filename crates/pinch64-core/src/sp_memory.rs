// SPDX-License-Identifier: GPL-3.0-or-later

use crate::PhysicalAddress;

const BANK_BYTES: usize = 0x1000;

/// The two SP local-memory banks in guest byte order, with DMEM first.
#[derive(Clone)]
pub(crate) struct SpLocalMemory(Box<[u8; 2 * BANK_BYTES]>);

impl Default for SpLocalMemory {
    fn default() -> Self {
        Self(Box::new([0; 2 * BANK_BYTES]))
    }
}

impl SpLocalMemory {
    // N64brew Memory map rev. 5763: bits 13–17 mirror both banks
    // within the CPU aperture. Bit 12 selects DMEM or IMEM.
    fn offset(physical: PhysicalAddress) -> Option<usize> {
        const BASE: u32 = 0x0400_0000;
        const END: u32 = 0x0403_ffff;
        let address = physical.0;
        if !(BASE..=END).contains(&address) || !address.is_multiple_of(4) {
            return None;
        }
        Some((address as usize) & (2 * BANK_BYTES - 1))
    }

    pub(crate) fn read_word(&self, address: PhysicalAddress) -> Option<u32> {
        let offset = Self::offset(address)?;
        let bytes = self.0[offset..offset + 4]
            .try_into()
            .expect("aligned SP word");
        Some(u32::from_be_bytes(bytes))
    }

    pub(crate) fn write_word(&mut self, address: PhysicalAddress, word: u32) -> bool {
        let Some(offset) = Self::offset(address) else {
            return false;
        };
        self.0[offset..offset + 4].copy_from_slice(&word.to_be_bytes());
        true
    }

    pub(crate) fn bytes(&self) -> &[u8] {
        self.0.as_slice()
    }
}
