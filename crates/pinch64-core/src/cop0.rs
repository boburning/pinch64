// SPDX-License-Identifier: GPL-3.0-or-later

use crate::{GuestTime, VirtualAddress, tlb::Tlb};

/// COP0 register subset for the 32-bit kernel test profile.
#[derive(Clone, Copy)]
pub(crate) struct Cop0 {
    pub(crate) bad_vaddr: VirtualAddress,
    pub(crate) status: u32,
    pub(crate) cause: u32,
    pub(crate) epc: VirtualAddress,
    pub(crate) count_offset: u32,
    pub(crate) compare: u32,
    pub(crate) watch_lo: u32,
    pub(crate) watch_hi: u8,
    pub(crate) tlb: Tlb,
}

impl Default for Cop0 {
    fn default() -> Self {
        Self {
            bad_vaddr: VirtualAddress(0),
            status: 0,
            cause: 0,
            epc: VirtualAddress(0),
            count_offset: 0,
            compare: 0,
            watch_lo: 0,
            watch_hi: 0,
            tlb: Tlb::default(),
        }
    }
}

impl Cop0 {
    pub(crate) const GENERAL_VECTOR: VirtualAddress = VirtualAddress(0xffff_ffff_8000_0180);
    const EXL: u32 = 1 << 1;
    const SOFTWARE_PENDING: u32 = 3 << 8;
    const TIMER_PENDING: u32 = 1 << 15;
    const BD: u32 = 1 << 31;
    const EXC_CODE: u32 = 0x1f << 2;

    fn count_ticks(time: GuestTime) -> u32 {
        // One nominal PClock per retirement in the kernel test profile.
        (time.retired() / 2) as u32
    }

    fn count(&self, time: GuestTime) -> u32 {
        Self::count_ticks(time).wrapping_add(self.count_offset)
    }

    pub(crate) fn read_word(&self, register: u32, time: GuestTime) -> Option<u32> {
        match register {
            8 => Some(self.bad_vaddr.0 as u32),
            9 => Some(self.count(time)),
            11 => Some(self.compare),
            12 => Some(self.status),
            13 => Some(self.cause),
            14 => Some(self.epc.0 as u32),
            18 => Some(self.watch_lo),
            19 => Some(u32::from(self.watch_hi)),
            _ => self.tlb.read_word(register),
        }
    }

    pub(crate) fn write_word(&mut self, register: u32, source: u64, time: GuestTime) -> bool {
        let value = source as u32;
        match register {
            9 => self.count_offset = value.wrapping_sub(Self::count_ticks(time)),
            11 => {
                self.compare = value;
                self.cause &= !Self::TIMER_PENDING;
            }
            13 => {
                self.cause =
                    (self.cause & !Self::SOFTWARE_PENDING) | (value & Self::SOFTWARE_PENDING)
            }
            14 => self.epc = VirtualAddress(i64::from(value as i32) as u64),
            // Watch match and deferred delivery are not modeled yet.
            18 if value & 3 == 0 => self.watch_lo = value & !7,
            19 => self.watch_hi = value as u8 & 0xf,
            _ => return self.tlb.write_word(register, source),
        }
        true
    }

    pub(crate) fn advance(&mut self, time: GuestTime) {
        if time.retired().is_multiple_of(2) && self.count(time) == self.compare {
            self.cause |= Self::TIMER_PENDING;
        }
    }

    pub(crate) fn enter_address_error(
        &mut self,
        cpu: &crate::CpuObservation,
        address: VirtualAddress,
        access: crate::Access,
    ) {
        let code = match access {
            crate::Access::Fetch | crate::Access::Load => 4,
            crate::Access::Store => 5,
        };
        self.enter_general_exception(cpu, code);
        self.bad_vaddr = address;
    }

    pub(crate) fn enter_arithmetic_overflow(&mut self, cpu: &crate::CpuObservation) {
        self.enter_general_exception(cpu, 12);
    }

    fn enter_general_exception(&mut self, cpu: &crate::CpuObservation, code: u32) {
        if self.status & Self::EXL == 0 {
            self.epc = cpu.delay_slot.map_or(cpu.pc, |slot| slot.branch_pc);
            self.cause = (self.cause & !Self::BD) | (u32::from(cpu.delay_slot.is_some()) << 31);
        }
        self.cause = (self.cause & !Self::EXC_CODE) | (code << 2);
        self.status |= Self::EXL;
    }

    pub(crate) fn exception_return(&mut self) -> VirtualAddress {
        // The kernel test profile holds ERL clear.
        self.status &= !Self::EXL;
        self.epc
    }
}
