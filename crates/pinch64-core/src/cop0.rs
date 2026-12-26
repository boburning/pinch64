// SPDX-License-Identifier: GPL-3.0-or-later

use crate::{
    Access, CpuObservation, GuestTime, PhysicalAddress, TlbFault, VirtualAddress, tlb::Tlb,
};

#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) enum OperatingMode {
    Kernel,
    Supervisor,
    User,
}

pub(crate) struct Cop0Move {
    pub(crate) register: u32,
    pub(crate) doubleword: bool,
    pub(crate) write: bool,
}

impl Cop0Move {
    pub(crate) fn decode(instruction: u32) -> Option<Self> {
        let (doubleword, write) = match instruction & 0xffe0_07ff {
            0x4000_0000 => (false, false), // MFC0
            0x4020_0000 => (true, false),  // DMFC0
            0x4080_0000 => (false, true),  // MTC0
            0x40a0_0000 => (true, true),   // DMTC0
            _ => return None,
        };
        Some(Self {
            register: (instruction >> 11) & 31,
            doubleword,
            write,
        })
    }
}

/// A data watch that matched while EXL was set. Its access took effect;
/// the exception waits for the first instruction boundary with EXL clear.
#[derive(Clone, Copy, serde::Serialize, serde::Deserialize)]
pub(crate) struct PendingWatch {
    pub(crate) address: VirtualAddress,
    pub(crate) store: bool,
}

/// COP0 register subset for the 32-bit kernel test profile.
#[derive(Clone, Copy, serde::Serialize, serde::Deserialize)]
pub(crate) struct Cop0 {
    pub(crate) bad_vaddr: VirtualAddress,
    pub(crate) status: u32,
    pub(crate) cause: u32,
    pub(crate) epc: VirtualAddress,
    pub(crate) error_epc: VirtualAddress,
    pub(crate) count_offset: u32,
    /// Tick from which Count advances every two clocks. Zero until a
    /// cartridge Count write, including throughout direct diagnostics.
    pub(crate) count_origin: u64,
    pub(crate) compare: u32,
    pub(crate) config: u32,
    pub(crate) ll_addr: u32,
    pub(crate) ll_bit: bool,
    pub(crate) tag_lo: u32,
    pub(crate) watch_lo: u32,
    pub(crate) watch_hi: u8,
    pub(crate) watch_pending: Option<PendingWatch>,
    pub(crate) parity_error: u8,
    pub(crate) write_latch: u64,
    pub(crate) tlb: Tlb,
    pub(crate) context: u64,
    pub(crate) xcontext: u64,
}

impl Default for Cop0 {
    fn default() -> Self {
        Self {
            bad_vaddr: VirtualAddress(0),
            status: 0,
            cause: 0,
            epc: VirtualAddress(0),
            error_epc: VirtualAddress(0),
            count_offset: 0,
            count_origin: 0,
            compare: 0,
            config: Self::CONFIG_FIXED | 2,
            ll_addr: 0,
            ll_bit: false,
            tag_lo: 0,
            watch_lo: 0,
            watch_hi: 0,
            watch_pending: None,
            parity_error: 0,
            write_latch: 0,
            tlb: Tlb::default(),
            context: 0,
            xcontext: 0,
        }
    }
}

impl Cop0 {
    // COP0 CO decodes the low function field and ignores bits 24:6.
    pub(crate) const CO_FUNCTION_MASK: u32 = 0xfe00_003f;
    pub(crate) const ERET: u32 = 0x4200_0018;
    pub(crate) const RFE: u32 = 0x4200_0010;

    pub(crate) const BOOTSTRAP_STATUS: u32 = Self::BEV | Self::ERL;
    const BEV: u32 = 1 << 22;
    pub(crate) const IE: u32 = 1;
    const EXL: u32 = 1 << 1;
    const ERL: u32 = 1 << 2;
    const KSU: u32 = 3 << 3;
    const UX: u32 = 1 << 5;
    const SX: u32 = 1 << 6;
    const KX: u32 = 1 << 7;
    const CU0: u32 = 1 << 28;
    const CU1: u32 = 1 << 29;
    const CU2: u32 = 1 << 30;
    const CU3: u32 = 1 << 31;
    const FR: u32 = 1 << 26;
    const RE: u32 = 1 << 25;
    const INTERRUPT_MASK: u32 = 0xff << 8;
    const SOFTWARE_DIAGNOSTIC_BITS: u32 = 7 << 16; // CH, CE, DE
    const STATUS_RESERVED_BIT_19: u32 = 1 << 19;
    const SOFT_RESET: u32 = 1 << 20;
    const TLB_SHUTDOWN: u32 = 1 << 21;
    const SOFTWARE_PENDING: u32 = 3 << 8;
    const RCP_PENDING: u32 = 1 << 10;
    /// Bit 11, the cartridge interrupt line (libultra's `CAUSE_IP4`).
    const CARTRIDGE_PENDING: u32 = 1 << 11;
    const TIMER_PENDING: u32 = 1 << 15;
    const BD: u32 = 1 << 31;
    const CONFIG_FIXED: u32 = 0x7006_e460;
    const CONFIG_BE_EP: u32 = 0x0f00_8000;
    const CE: u32 = 3 << 28;
    const EXC_CODE: u32 = 0x1f << 2;
    const PROCESSOR_REVISION_ID: u32 = 0x0b22;
    const CONTEXT_PTE_BASE: u64 = !0x007f_ffff;
    const XCONTEXT_PTE_BASE: u64 = !0x0000_0001_ffff_ffff;

    pub(crate) fn control_nop(word: u32) -> bool {
        // CFC0 and CTC0 have no control register effects. The four BC0
        // selectors leave the next instruction sequential.
        matches!(word & 0xffe0_07ff, 0x4040_0000 | 0x40c0_0000) || word & 0xfffc_0000 == 0x4100_0000
    }

    pub(crate) fn write_cartridge_count(&mut self, value: u32, time: GuestTime) {
        // The four successive reads after MTC0 observe +0, +0, +0, +1.
        // Count then continues on that phase, independent of the old one.
        self.count_origin = time.ticks().saturating_add(2);
        self.count_offset = value;
    }

    fn count(&self, time: GuestTime) -> u32 {
        let elapsed = time.ticks().saturating_sub(self.count_origin);
        self.count_offset.wrapping_add((elapsed / 2) as u32)
    }

    /// Time to a strictly future Count transition, including the hold
    /// following a write. Callers bound the distance to 2^32 increments.
    pub(crate) fn ticks_until_count(&self, now: GuestTime, increments: u64) -> u64 {
        let elapsed = now.ticks().saturating_sub(self.count_origin);
        self.count_origin
            .saturating_sub(now.ticks())
            .saturating_add(2 * increments - (elapsed & 1))
    }

    pub(crate) fn read_word(
        &self,
        register: u32,
        time: GuestTime,
        rcp_interrupt: bool,
    ) -> Option<u32> {
        match register {
            4 => Some(self.context as u32),
            7 | 21..=25 | 31 => Some(self.write_latch as u32),
            8 => Some(self.bad_vaddr.0 as u32),
            9 => Some(self.count(time)),
            11 => Some(self.compare),
            12 => Some(self.status),
            13 => Some(self.cause(rcp_interrupt)),
            14 => Some(self.epc.0 as u32),
            15 => Some(Self::PROCESSOR_REVISION_ID),
            16 => Some(self.config),
            17 => Some(self.ll_addr),
            18 => Some(self.watch_lo),
            19 => Some(u32::from(self.watch_hi)),
            20 => Some(self.xcontext as u32),
            26 => Some(u32::from(self.parity_error)),
            27 => Some(0),
            28 => Some(self.tag_lo),
            29 => Some(0),
            30 => Some(self.error_epc.0 as u32),
            _ => self.tlb.read_word(register),
        }
    }

    #[must_use = "false means the operation is unsupported and must stop before any effect"]
    pub(crate) fn write_word(&mut self, register: u32, source: u64, time: GuestTime) -> bool {
        let value = source as u32;
        match register {
            4 | 7..=9 | 11..=15 | 20..=31 => {
                return self.write_doubleword(register, source, time);
            }
            16 if value & Self::CONFIG_BE_EP == Self::CONFIG_FIXED & Self::CONFIG_BE_EP => {
                self.config = Self::CONFIG_FIXED | (value & 15);
            }
            17 => self.ll_addr = value,
            18 if self.watch_hi == 0 || value & 3 == 0 => self.watch_lo = value & !4,
            19 if self.watch_lo & 3 == 0 || value & 0xf == 0 => {
                self.watch_hi = value as u8 & 0xf;
            }
            _ => return self.tlb.write_word(register, source),
        }
        true
    }

    pub(crate) fn cached_kseg0(&self) -> bool {
        self.config & 7 != 2
    }

    pub(crate) fn cop1_usable(&self) -> bool {
        self.status & Self::CU1 != 0
    }

    pub(crate) fn cop0_usable(&self) -> bool {
        self.operating_mode() == OperatingMode::Kernel || self.status & Self::CU0 != 0
    }

    pub(crate) fn cop2_usable(&self) -> bool {
        self.status & Self::CU2 != 0
    }

    pub(crate) fn full_fpr_width(&self) -> bool {
        self.status & Self::FR != 0
    }

    pub(crate) fn reverse_endian(&self) -> bool {
        self.status & Self::RE != 0 && self.operating_mode() == OperatingMode::User
    }

    pub(crate) fn set_coprocessor_error(&mut self, coprocessor: u32) {
        self.cause = (self.cause & !Self::CE) | (coprocessor << 28);
    }

    pub(crate) fn operating_mode(&self) -> OperatingMode {
        match self.status & (Self::KSU | Self::EXL | Self::ERL) {
            0x08 => OperatingMode::Supervisor,
            // Keep reserved KSU=3 in Status but use the user access rules.
            0x10 | Self::KSU => OperatingMode::User,
            _ => OperatingMode::Kernel,
        }
    }

    fn extended_addressing(&self, mode: OperatingMode) -> bool {
        let bit = match mode {
            OperatingMode::Kernel => Self::KX,
            OperatingMode::Supervisor => Self::SX,
            OperatingMode::User => Self::UX,
        };
        self.status & bit != 0
    }

    pub(crate) fn address_mode(&self) -> (OperatingMode, bool) {
        let mode = self.operating_mode();
        (mode, self.extended_addressing(mode))
    }

    pub(crate) fn restrict_doubleword_operations(&self) -> bool {
        let (mode, extended) = self.address_mode();
        mode != OperatingMode::Kernel && !extended
    }

    pub(crate) fn error_level(&self) -> bool {
        self.status & Self::ERL != 0
    }

    pub(crate) fn exception_level(&self) -> bool {
        self.status & Self::EXL != 0
    }

    pub(crate) fn tlb_shut_down(&self) -> bool {
        self.status & Self::TLB_SHUTDOWN != 0
    }

    pub(crate) fn shut_down_tlb(&mut self) {
        self.status |= Self::TLB_SHUTDOWN;
    }

    pub(crate) fn watch_matches(&self, physical: PhysicalAddress, access: Access) -> bool {
        let enable = match access {
            Access::Store => 1,
            Access::Load => 2,
            Access::Fetch => return false,
        };
        self.watch_lo & enable != 0 && self.watch_lo & !7 == physical.0 & !7
    }

    pub(crate) fn enter_nmi(&mut self, restart: VirtualAddress) {
        self.error_epc = restart;
        self.status =
            (self.status & !Self::TLB_SHUTDOWN) | Self::SOFT_RESET | Self::BOOTSTRAP_STATUS;
    }

    /// Follow the level of the cartridge interrupt line.
    pub(crate) fn set_cartridge_interrupt(&mut self, raised: bool) {
        self.cause =
            (self.cause & !Self::CARTRIDGE_PENDING) | (u32::from(raised) * Self::CARTRIDGE_PENDING);
    }

    pub(crate) fn cause(&self, rcp_interrupt: bool) -> u32 {
        self.cause | (u32::from(rcp_interrupt) * Self::RCP_PENDING)
    }

    /// Whether [`Self::interrupt_ready`] can depend on the RCP line: the
    /// interrupt gate is open and IM2 is set. Otherwise any line value gives
    /// the same answer, so callers can skip evaluating the RCP sources.
    pub(crate) fn rcp_interrupt_observable(&self) -> bool {
        Self::interrupt_gate_open(self.status) && self.status & Self::RCP_PENDING != 0
    }

    fn interrupt_gate_open(status: u32) -> bool {
        status & (Self::IE | Self::EXL | Self::ERL) == Self::IE
    }

    fn interrupt_ready_at(&self, status: u32, rcp_interrupt: bool) -> bool {
        Self::interrupt_gate_open(status)
            && status & self.cause(rcp_interrupt) & Self::INTERRUPT_MASK != 0
    }

    pub(crate) fn interrupt_ready(&self, rcp_interrupt: bool) -> bool {
        self.interrupt_ready_at(self.status, rcp_interrupt)
    }

    fn written_status(&self, word: u32) -> Option<u32> {
        if word
            & !(Self::CU0
                | Self::CU1
                | Self::CU2
                | Self::CU3
                | Self::FR
                | Self::RE
                | Self::IE
                | Self::EXL
                | Self::ERL
                | Self::KSU
                | Self::UX
                | Self::SX
                | Self::KX
                | Self::SOFTWARE_DIAGNOSTIC_BITS
                | Self::STATUS_RESERVED_BIT_19
                | Self::SOFT_RESET
                | Self::TLB_SHUTDOWN
                | Self::BEV
                | Self::INTERRUPT_MASK)
            == 0
        {
            let shutdown = self.status & Self::TLB_SHUTDOWN;
            Some((word & !(Self::STATUS_RESERVED_BIT_19 | Self::TLB_SHUTDOWN)) | shutdown)
        } else {
            None
        }
    }

    /// A block may only change IE. Leave writes that expose a pending
    /// interrupt and the following instruction to ordinary stepping.
    #[cfg(feature = "native-cpu")]
    pub(crate) fn try_write_interrupt_enable(&mut self, source: u64, rcp_interrupt: bool) -> bool {
        let Some(status) = self.written_status(source as u32) else {
            return false;
        };
        if (status ^ self.status) & !Self::IE != 0 || self.interrupt_ready_at(status, rcp_interrupt)
        {
            return false;
        }
        self.status = status;
        self.write_latch = source;
        true
    }

    pub(crate) fn read_doubleword(
        &self,
        register: u32,
        time: GuestTime,
        rcp_interrupt: bool,
    ) -> Option<u64> {
        match register {
            4 => Some(self.context),
            7 | 21..=25 | 31 => Some(self.write_latch),
            8 => Some(self.bad_vaddr.0),
            9 => Some(u64::from(self.count(time))),
            // Random and Wired hold six bits, EntryLo0/1 hold 30.
            1..=3 | 6 => self.tlb.read_word(register).map(u64::from),
            10 => Some(self.tlb.entry_hi()),
            11 => Some(u64::from(self.compare)),
            12 | 13 => self.read_word(register, time, rcp_interrupt).map(u64::from),
            14 => Some(self.epc.0),
            15 => Some(u64::from(Self::PROCESSOR_REVISION_ID)),
            17 => Some(u64::from(self.ll_addr)),
            20 => Some(self.xcontext),
            26 => Some(u64::from(self.parity_error)),
            27 => Some(0),
            28 => Some(u64::from(self.tag_lo)),
            29 => Some(0),
            30 => Some(self.error_epc.0),
            _ => None,
        }
    }

    #[must_use = "false means the operation is unsupported and must stop before any effect"]
    pub(crate) fn write_doubleword(&mut self, register: u32, source: u64, time: GuestTime) -> bool {
        let word = source as u32;
        match register {
            4 => {
                self.context =
                    (self.context & !Self::CONTEXT_PTE_BASE) | (source & Self::CONTEXT_PTE_BASE);
            }
            9 => self.count_offset = word.wrapping_sub((time.ticks() / 2) as u32),
            // Random ignores either width. EntryLo0/1 keep only 30 bits.
            1..=3 | 10 => return self.tlb.write_word(register, source),
            11 => {
                self.compare = word;
                self.cause &= !Self::TIMER_PENDING;
            }
            12 => {
                let Some(status) = self.written_status(word) else {
                    return false;
                };
                self.status = status;
            }
            13 => {
                self.cause =
                    (self.cause & !Self::SOFTWARE_PENDING) | (word & Self::SOFTWARE_PENDING);
            }
            14 => self.epc = VirtualAddress(source),
            7 | 8 | 15 | 21..=25 | 27 | 29 | 31 => {}
            17 => self.ll_addr = source as u32,
            20 => {
                self.xcontext =
                    (self.xcontext & !Self::XCONTEXT_PTE_BASE) | (source & Self::XCONTEXT_PTE_BASE);
            }
            26 => self.parity_error = source as u8,
            28 => self.tag_lo = source as u32,
            30 => self.error_epc = VirtualAddress(source),
            _ => return false,
        }
        true
    }

    /// The first tick after `now` at which [`Self::advance`] finds Count
    /// equal to Compare and raises the timer interrupt.
    pub(crate) fn next_timer_tick(&self, now: GuestTime) -> u64 {
        let delta = self.compare.wrapping_sub(self.count(now));
        let increments = if delta == 0 {
            1 << 32
        } else {
            u64::from(delta)
        };
        now.ticks()
            .saturating_add(self.ticks_until_count(now, increments))
    }

    /// Equivalent to calling [`Self::advance`] at each of the `ticks` ticks
    /// after `now`, none of which may be [`Self::next_timer_tick`].
    pub(crate) fn advance_without_timer(&mut self, now: GuestTime, ticks: u64) {
        debug_assert!(self.next_timer_tick(now) > now.ticks() + ticks);
        self.tlb.advance_by(ticks);
    }

    /// Each named value of guest state, for comparing a replay. `inputs` are
    /// the bits of Cause that come from outside.
    #[cfg(feature = "flat-runtime")]
    pub(crate) fn replayed_values(&self, inputs: u32, add: &mut impl FnMut(&str, u64)) {
        let Self {
            bad_vaddr,
            status,
            cause,
            epc,
            error_epc,
            count_offset,
            count_origin,
            compare,
            config,
            ll_addr,
            ll_bit,
            tag_lo,
            watch_lo,
            watch_hi,
            watch_pending,
            parity_error,
            write_latch,
            tlb,
            context,
            xcontext,
        } = self;
        for (name, value) in [
            ("BadVAddr", bad_vaddr.0),
            ("Status", (*status).into()),
            ("Cause", (cause & !inputs).into()),
            ("EPC", epc.0),
            ("ErrorEPC", error_epc.0),
            ("Count offset", (*count_offset).into()),
            ("Count origin", *count_origin),
            ("Compare", (*compare).into()),
            ("Config", (*config).into()),
            ("LLAddr", (*ll_addr).into()),
            ("LLbit", (*ll_bit).into()),
            ("TagLo", (*tag_lo).into()),
            ("WatchLo", (*watch_lo).into()),
            ("WatchHi", (*watch_hi).into()),
            (
                "watch to come",
                watch_pending.map_or(!0, |watch| watch.address.0),
            ),
            ("PErr", (*parity_error).into()),
            ("write latch", *write_latch),
            ("Context", *context),
            ("XContext", *xcontext),
        ] {
            add(name, value);
        }
        tlb.replayed_values(add);
    }

    /// Moves guest time from `now` to `to` and notes a timer match on the way.
    #[cfg(feature = "flat-runtime")]
    pub(crate) fn pass(&mut self, now: GuestTime, to: u64) {
        if self.next_timer_tick(now) <= to {
            self.cause |= Self::TIMER_PENDING;
        }
    }

    /// Advances Count's timer to `time`, and Random when a retirement
    /// ends there.
    pub(crate) fn advance(&mut self, time: GuestTime, retirement: bool) {
        if retirement {
            self.tlb.advance();
        }
        let elapsed = time.ticks().saturating_sub(self.count_origin);
        if elapsed != 0 && elapsed.is_multiple_of(2) && self.count(time) == self.compare {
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
        // Accu64 JSI1 observes a new VPN2 even on a nested 32-bit AdES.
        // Keep the old tag for a failed sign-extension check in 32-bit mode.
        if self.extended_addressing(self.operating_mode()) || address.is_sign_extended_32() {
            self.tlb.record_fault_address(address);
        }
        self.set_coprocessor_error(0);
        self.enter_general_exception(cpu, code);
        self.record_address_fault(address);
    }

    fn exception_vector(&self, offset: u64) -> VirtualAddress {
        let base = if self.status & Self::BEV != 0 {
            0xffff_ffff_bfc0_0200
        } else {
            0xffff_ffff_8000_0000
        };
        VirtualAddress(base + offset)
    }

    pub(crate) fn general_vector(&self) -> VirtualAddress {
        self.exception_vector(0x180)
    }

    pub(crate) fn enter_tlb_fault(
        &mut self,
        cpu: &CpuObservation,
        address: VirtualAddress,
        access: Access,
        fault: TlbFault,
    ) -> VirtualAddress {
        let vector = if fault == TlbFault::Miss && !self.exception_level() {
            let offset = if self.extended_addressing(self.operating_mode()) {
                0x80
            } else {
                0
            };
            self.exception_vector(offset)
        } else {
            self.general_vector()
        };
        let code = match (fault, access) {
            (TlbFault::Modification, _) => 1,
            (_, Access::Store) => 3,
            (_, Access::Load | Access::Fetch) => 2,
        };
        self.set_coprocessor_error(0);
        self.enter_general_exception(cpu, code);
        self.record_address_fault(address);
        self.tlb.record_fault_address(address);
        vector
    }

    fn record_address_fault(&mut self, address: VirtualAddress) {
        self.bad_vaddr = address;
        self.context = (self.context & Self::CONTEXT_PTE_BASE) | ((address.0 & 0xffff_e000) >> 9);
        let region = (address.0 >> 62) << 31;
        let bad_vpn2 = (address.0 & 0xff_ffff_e000) >> 9;
        self.xcontext = (self.xcontext & Self::XCONTEXT_PTE_BASE) | region | bad_vpn2;
    }

    pub(crate) fn enter_general_exception(&mut self, cpu: &crate::CpuObservation, code: u32) {
        if !self.exception_level() {
            self.epc = cpu.delay_slot.map_or(cpu.pc, |slot| slot.branch_pc);
            self.cause = (self.cause & !Self::BD) | (u32::from(cpu.delay_slot.is_some()) << 31);
        }
        self.cause = (self.cause & !Self::EXC_CODE) | (code << 2);
        self.status |= Self::EXL;
    }

    /// Where the CPU stood when the exception that `vector` began was
    /// taken: the PC that EPC saved, or the delay slot after a saved branch.
    /// The cache-error vectors save ErrorEPC, which has no branch-delay
    /// indication, so Cause.BD does not apply to it.
    pub(crate) fn exception_pc(&self, vector: u32) -> u64 {
        if matches!(vector, 0xa000_0100 | 0xbfc0_0300) {
            return self.error_epc.0;
        }
        self.epc
            .0
            .wrapping_add(if self.cause & Self::BD != 0 { 4 } else { 0 })
    }

    pub(crate) fn exception_return(&mut self) -> VirtualAddress {
        self.ll_bit = false;
        if self.error_level() {
            self.status &= !Self::ERL;
            self.error_epc
        } else {
            self.status &= !Self::EXL;
            self.epc
        }
    }
}

#[cfg(test)]
mod timer_tests {
    use super::Cop0;
    use crate::GuestTime;

    #[test]
    fn an_exception_resumes_at_the_saved_pc_or_the_slot_after_its_branch() {
        let mut cop0 = Cop0 {
            epc: crate::VirtualAddress(0xffff_ffff_8000_1000),
            error_epc: crate::VirtualAddress(0xffff_ffff_8000_2000),
            ..Cop0::default()
        };
        assert_eq!(cop0.exception_pc(0x8000_0180), 0xffff_ffff_8000_1000);
        assert_eq!(cop0.exception_pc(0xa000_0100), 0xffff_ffff_8000_2000);
        cop0.cause |= Cop0::BD;
        assert_eq!(cop0.exception_pc(0x8000_0180), 0xffff_ffff_8000_1004);
        assert_eq!(cop0.exception_pc(0xa000_0100), 0xffff_ffff_8000_2000);
    }

    /// The first tick after `now` at which stepping `advance` raises IP7.
    fn stepped_timer_tick(cop0: &Cop0, now: u64, limit: u64) -> Option<u64> {
        let mut cop0 = *cop0;
        (now + 1..=now + limit).find(|&tick| {
            cop0.cause &= !Cop0::TIMER_PENDING;
            cop0.advance(GuestTime::from_ticks(tick), true);
            cop0.cause & Cop0::TIMER_PENDING != 0
        })
    }

    #[test]
    fn count_write_rebases_the_next_match_even_when_the_value_wraps() {
        for issue in [20, 21] {
            let mut cop0 = Cop0::default();
            cop0.write_cartridge_count(u32::MAX, GuestTime::from_ticks(issue));
            // Writing the matching value is not an increment. With no
            // intervening Compare write it takes a full wrap to match.
            cop0.compare = u32::MAX;
            assert_eq!(
                cop0.next_timer_tick(GuestTime::from_ticks(issue + 1)),
                issue + 2 + (1 << 33)
            );
            assert_eq!(stepped_timer_tick(&cop0, issue, 8), None);
            cop0.compare = 0;
            for now in issue..issue + 4 {
                assert_eq!(cop0.next_timer_tick(GuestTime::from_ticks(now)), issue + 4);
                assert_eq!(stepped_timer_tick(&cop0, now, 4), Some(issue + 4));
            }
            // A new write during the hold discards the previous phase.
            cop0.write_cartridge_count(u32::MAX, GuestTime::from_ticks(issue + 1));
            assert_eq!(stepped_timer_tick(&cop0, issue + 1, 6), Some(issue + 5));
        }
    }

    #[test]
    fn next_timer_tick_matches_stepping() {
        for now in [0, 1, 2, 3, 1_000, 1_001, u64::from(u32::MAX) * 2 - 3] {
            for count_offset in [0, 1, 0x8000_0000, u32::MAX, u32::MAX - 7] {
                let mut cop0 = Cop0 {
                    count_offset,
                    ..Cop0::default()
                };
                let count = cop0.count(GuestTime::from_ticks(now));
                // At, just after, ahead of and just behind the current Count.
                for delta in [0u32, 1, 2, 3, 40, u32::MAX] {
                    cop0.compare = count.wrapping_add(delta);
                    let expected = cop0.next_timer_tick(GuestTime::from_ticks(now));
                    let limit = 100;
                    match stepped_timer_tick(&cop0, now, limit) {
                        Some(tick) => assert_eq!(expected, tick, "now {now} delta {delta}"),
                        None => assert!(expected > now + limit, "now {now} delta {delta}"),
                    }
                    assert!(expected > now);
                    if delta == 0 {
                        // The match at `now` repeats after the 32-bit Count wraps.
                        assert_eq!(expected, (now & !1) + (1 << 33), "now {now}");
                    }
                }
            }
        }
    }
}
