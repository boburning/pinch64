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
    pub(crate) fn in_cpu_aperture(physical: PhysicalAddress) -> bool {
        (0x0400_0000..=0x0403_ffff).contains(&physical.0)
    }

    fn offset(physical: PhysicalAddress) -> Option<usize> {
        let address = physical.0;
        if !Self::in_cpu_aperture(physical) || !address.is_multiple_of(4) {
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

    pub(crate) fn instruction(&self, pc: u16) -> u32 {
        let offset = BANK_BYTES + usize::from(pc);
        let bytes = self.0[offset..offset + 4]
            .try_into()
            .expect("aligned RSP PC");
        u32::from_be_bytes(bytes)
    }

    /// A fixed-width byte range contained wholly in the canonical DMEM bank.
    pub(crate) fn contiguous_dmem<const WIDTH: usize>(&self, address: u32) -> Option<&[u8; WIDTH]> {
        let start = address as usize & (BANK_BYTES - 1);
        self.0[..BANK_BYTES]
            .get(start..start + WIDTH)?
            .try_into()
            .ok()
    }

    pub(crate) fn contiguous_dmem_mut<const WIDTH: usize>(
        &mut self,
        address: u32,
    ) -> Option<&mut [u8; WIDTH]> {
        let start = address as usize & (BANK_BYTES - 1);
        self.0[..BANK_BYTES]
            .get_mut(start..start + WIDTH)?
            .try_into()
            .ok()
    }

    // The RSP scalar data port supports misalignment and wraps each byte
    // within DMEM. CPU accesses use the separately decoded aperture above.
    pub(crate) fn read_dmem<const WIDTH: usize>(&self, address: u32) -> [u8; WIDTH] {
        let start = address as usize & (BANK_BYTES - 1);
        std::array::from_fn(|offset| self.0[(start + offset) & (BANK_BYTES - 1)])
    }

    pub(crate) fn write_dmem(&mut self, address: u32, bytes: &[u8]) {
        let start = address as usize & (BANK_BYTES - 1);
        for (offset, byte) in bytes.iter().enumerate() {
            self.0[(start + offset) & (BANK_BYTES - 1)] = *byte;
        }
    }

    pub(crate) fn dma_beat(&mut self, address: u16) -> &mut [u8] {
        let offset = usize::from(address);
        &mut self.0[offset..offset + 8]
    }

    pub(crate) fn bytes(&self) -> &[u8] {
        self.0.as_slice()
    }
}
