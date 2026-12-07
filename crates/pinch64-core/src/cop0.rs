// SPDX-License-Identifier: GPL-3.0-or-later

use crate::VirtualAddress;

/// COP0 register subset for the 32-bit kernel test profile.
#[derive(Clone, Copy)]
pub(crate) struct Cop0 {
    pub(crate) bad_vaddr: VirtualAddress,
    pub(crate) status: u32,
    pub(crate) cause: u32,
    pub(crate) epc: VirtualAddress,
}

impl Default for Cop0 {
    fn default() -> Self {
        Self {
            bad_vaddr: VirtualAddress(0),
            status: 0,
            cause: 0,
            epc: VirtualAddress(0),
        }
    }
}

impl Cop0 {
    pub(crate) const GENERAL_VECTOR: VirtualAddress = VirtualAddress(0xffff_ffff_8000_0180);
    const EXL: u32 = 1 << 1;
    const BD: u32 = 1 << 31;
    const EXC_CODE: u32 = 0x1f << 2;

    pub(crate) fn read_word(&self, register: u32) -> Option<u32> {
        match register {
            8 => Some(self.bad_vaddr.0 as u32),
            12 => Some(self.status),
            13 => Some(self.cause),
            14 => Some(self.epc.0 as u32),
            _ => None,
        }
    }

    pub(crate) fn enter_address_error(
        &mut self,
        cpu: &crate::CpuObservation,
        address: VirtualAddress,
        access: crate::Access,
    ) {
        if self.status & Self::EXL == 0 {
            self.epc = cpu.delay_slot.map_or(cpu.pc, |slot| slot.branch_pc);
            self.cause = (self.cause & !Self::BD) | (u32::from(cpu.delay_slot.is_some()) << 31);
        }
        let code = match access {
            crate::Access::Fetch | crate::Access::Load => 4,
            crate::Access::Store => 5,
        };
        self.cause = (self.cause & !Self::EXC_CODE) | (code << 2);
        self.bad_vaddr = address;
        self.status |= Self::EXL;
    }

    pub(crate) fn exception_return(&mut self) -> VirtualAddress {
        // The kernel test profile holds ERL clear.
        self.status &= !Self::EXL;
        self.epc
    }
}
