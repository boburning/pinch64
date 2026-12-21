//! E20 research hooks (#4): a parked-CPU RCP host experiment.
//!
//! Research branch only. Nothing here is part of the player, the snapshot
//! format or any ordinary machine contract.

use crate::{Machine, PhysicalAddress, VirtualAddress};

impl Machine {
    /// SP_STATUS as the CPU would read it, or `None` without an RSP.
    pub fn e20_sp_status(&self) -> Option<u16> {
        self.rsp.as_ref().map(crate::rsp::Rsp::e20_status)
    }

    /// A word of SP DMEM or IMEM at SP physical address `address`
    /// (0x0400_0000-0x0400_1FFF).
    pub fn e20_sp_word(&self, address: PhysicalAddress) -> Option<u32> {
        self.rsp.as_ref()?.e20_local_word(address)
    }

    /// Move the CPU to `pc` outside any delay slot with interrupts disabled
    /// (Status.IE clear), so a parked stub polls MI_INTR instead of taking
    /// exceptions.
    pub fn e20_park(&mut self, pc: VirtualAddress) {
        self.cpu.pc = pc;
        self.cpu.delay_slot = None;
        if let Some(cop0) = self.cop0.as_mut() {
            cop0.status &= !1;
        }
    }

    /// Store aligned words straight to RDRAM (uncached), as a DMA would.
    pub fn e20_store_words(&mut self, address: PhysicalAddress, words: &[u32]) -> bool {
        words.iter().enumerate().all(|(index, word)| {
            self.store_for_host(
                PhysicalAddress(address.0 + 4 * index as u32),
                &word.to_be_bytes(),
                false,
            )
            .is_ok()
        })
    }

    /// Installed RDRAM bytes as devices see them (no dirty cache lines).
    pub fn e20_rdram(&self) -> &[u8] {
        &self.ram
    }
}
