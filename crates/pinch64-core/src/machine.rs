// SPDX-License-Identifier: GPL-3.0-or-later

pub(crate) const PIF_ROM_BYTES: usize = 0x7c0;
pub(crate) const RDRAM_ROW_BYTES: u32 = 0x800;

/// A VR4300 virtual address in the CPU's 64-bit register representation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct VirtualAddress(pub u64);

impl VirtualAddress {
    const KSEG0_START: u64 = 0xffff_ffff_8000_0000;

    /// Translate a sign-extended 32-bit KSEG1 address in kernel mode.
    pub fn kseg1_physical(self) -> Option<PhysicalAddress> {
        const KSEG1_START: u64 = 0xffff_ffff_a000_0000;
        const KSEG1_END: u64 = 0xffff_ffff_bfff_ffff;
        if !(KSEG1_START..=KSEG1_END).contains(&self.0) {
            return None;
        }
        u32::try_from(self.0 - KSEG1_START)
            .ok()
            .map(PhysicalAddress)
    }

    pub(crate) fn is_kseg0(self) -> bool {
        (Self::KSEG0_START..=0xffff_ffff_9fff_ffff).contains(&self.0)
    }

    pub(crate) fn direct_physical(self, kseg0_enabled: bool) -> Option<PhysicalAddress> {
        if kseg0_enabled && self.is_kseg0() {
            Some(PhysicalAddress((self.0 - Self::KSEG0_START) as u32))
        } else {
            self.kseg1_physical()
        }
    }
}

/// A guest bus address. Host indexing requires a checked range conversion.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhysicalAddress(pub u32);

/// The guest-time coordinate: nominal CPU PClock ticks since reset.
///
/// Each retirement takes one tick. Under the cartridge CPU stall model,
/// memory stalls add ticks in which no instruction retires, so ticks can
/// exceed retirements there; every other profile has one tick per
/// retirement.
#[derive(Clone, Copy, Debug, Default, Eq, Ord, PartialEq, PartialOrd)]
pub struct GuestTime(u64);

impl GuestTime {
    /// The time `ticks` nominal PClocks after reset.
    pub const fn from_ticks(ticks: u64) -> Self {
        Self(ticks)
    }

    /// Nominal PClock ticks since reset.
    pub const fn ticks(self) -> u64 {
        self.0
    }

    /// Returns `None` when the diagnostic counter cannot represent another tick.
    pub fn checked_next(self) -> Option<Self> {
        self.0.checked_add(1).map(Self)
    }
}

/// State retained between a branch and the retirement of its delay-slot instruction.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DelaySlot {
    pub branch_pc: VirtualAddress,
    pub resume_pc: VirtualAddress,
}

/// Explicit CPU fields at an instruction boundary. `pc` is the next instruction.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CpuObservation {
    pub pc: VirtualAddress,
    pub time: GuestTime,
    pub delay_slot: Option<DelaySlot>,
    pub(crate) gpr: [u64; 32],
}

impl CpuObservation {
    /// General-purpose register `index`, or `None` for an index above 31.
    pub fn register(&self, index: u8) -> Option<u64> {
        self.gpr.get(usize::from(index)).copied()
    }

    /// Registers in architectural index order.
    pub fn registers(&self) -> &[u64; 32] {
        &self.gpr
    }
}

#[derive(Clone, Copy, Default)]
pub(crate) struct HiLo {
    pub(crate) hi: u64,
    pub(crate) lo: u64,
}

/// Instance-owned guest state for diagnostic and cartridge execution.
pub struct Machine {
    pub(crate) cpu: CpuObservation,
    pub(crate) hi_lo: HiLo,
    pub(crate) cop1: crate::cop1::Cop1,
    pub(crate) cop2_latch: u64,
    pub(crate) ram: Box<[u8]>,
    pub(crate) devices: Option<crate::m1::Devices>,
    pub(crate) cop0: Option<crate::cop0::Cop0>,
    pub(crate) icache: Option<Box<crate::icache::InstructionCache>>,
    pub(crate) dcache: Option<Box<crate::dcache::DataCache>>,
    pub(crate) cartridge: Option<std::sync::Arc<crate::CartridgeImage>>,
    pub(crate) cartridge_save: Option<crate::cartridge::ParallelSave>,
    pub(crate) is_viewer: Option<crate::is_viewer::IsViewer>,
    pub(crate) pif_rom: Option<std::sync::Arc<[u8; PIF_ROM_BYTES]>>,
    pub(crate) rsp: Option<crate::rsp::Rsp>,
    pub(crate) pi: Option<crate::pi::Pi>,
    pub(crate) cartridge_si: Option<crate::m1::Si>,
    pub(crate) cartridge_ai: Option<crate::m1::Ai>,
    pub(crate) vi: Option<crate::vi::Vi>,
    pub(crate) mi: Option<crate::mi::MipsInterface>,
    pub(crate) dp: Option<crate::dp::Dpc>,
    /// Hidden RDRAM ("ninth bit") of a profile with an RDP: one value per RAM
    /// halfword, in `ram` order. Bit 1 belongs to the even byte, bit 0 to the odd.
    pub(crate) hidden_rdram: Option<crate::hidden_rdram::HiddenRdram>,
    pub(crate) ri: Option<crate::ri::RdramInterface>,
    /// The cartridge CPU stall model, or `None` for one tick per retirement.
    pub(crate) cpu_stall: Option<crate::cpu_stall::CpuStall>,
    /// Stall ticks the instruction being executed has incurred so far.
    /// Scratch within one step: committed to `cpu_stall` only when the
    /// instruction retires, so it is never encoded.
    pub(crate) stall_accrued: u32,
    /// No SI, AI, VI or PI advance is due before this tick unless a CPU
    /// access reprograms a device. Derived scheduling state: never encoded,
    /// and reset to 0 (recompute) at every access that can change a device.
    pub(crate) device_deadline: u64,
    /// In this request, the last retired instruction was a branch or jump to
    /// itself (cleared at each request start), so the next
    /// boundary at that branch may be an idle loop worth skipping. A hint
    /// only: the skip re-checks everything.
    pub(crate) idle_hint: bool,
    /// Host-side attribution, not guest state: ticks the reference retired
    /// by skipping idle loops instead of interpreting them.
    pub(crate) idle_ticks_skipped: u64,
    #[cfg(feature = "active-rsp-idle-probe")]
    pub(crate) idle_probe_retired: u64,
    #[cfg(feature = "active-rsp-idle-probe")]
    pub(crate) idle_probe_phases: [[u64; 2]; 4],
    #[cfg(feature = "active-rsp-idle-fast")]
    pub(crate) idle_fast_enabled: bool,
    #[cfg(feature = "active-rsp-idle-fast")]
    pub(crate) idle_fast_retired: u64,
}

/// A summary: the CPU boundary and which profile parts are present, without
/// dumping RAM, caches, or device state.
impl std::fmt::Debug for Machine {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Machine")
            .field("cpu", &self.cpu)
            .field("ram_bytes", &self.ram.len())
            .field("cop0", &self.cop0.is_some())
            .field("cartridge", &self.cartridge.is_some())
            .field("m1_devices", &self.devices.is_some())
            .finish_non_exhaustive()
    }
}

impl Machine {
    pub(crate) const M0_RAM_BYTES: usize = 0x4000;
    pub(crate) const BASE_RDRAM_BYTES: usize = 4 * 1024 * 1024;

    /// Create the direct-test reset state at the supplied entry PC.
    pub fn new(entry: VirtualAddress) -> Self {
        Self::with_ram(entry, Self::M0_RAM_BYTES)
    }

    pub(crate) fn with_ram(entry: VirtualAddress, ram_bytes: usize) -> Self {
        Self {
            cpu: CpuObservation {
                pc: entry,
                time: GuestTime::default(),
                delay_slot: None,
                gpr: [0; 32],
            },
            hi_lo: HiLo::default(),
            cop1: crate::cop1::Cop1::default(),
            cop2_latch: 0,
            ram: vec![0; ram_bytes].into_boxed_slice(),
            devices: None,
            cop0: None,
            icache: None,
            dcache: None,
            cartridge: None,
            cartridge_save: None,
            is_viewer: None,
            pif_rom: None,
            rsp: None,
            pi: None,
            cartridge_si: None,
            cartridge_ai: None,
            vi: None,
            mi: None,
            dp: None,
            hidden_rdram: None,
            ri: None,
            cpu_stall: None,
            stall_accrued: 0,
            device_deadline: 0,
            idle_hint: false,
            idle_ticks_skipped: 0,
            #[cfg(feature = "active-rsp-idle-probe")]
            idle_probe_retired: 0,
            #[cfg(feature = "active-rsp-idle-probe")]
            idle_probe_phases: [[0; 2]; 4],
            #[cfg(feature = "active-rsp-idle-fast")]
            idle_fast_enabled: false,
            #[cfg(feature = "active-rsp-idle-fast")]
            idle_fast_retired: 0,
        }
    }

    /// Ticks this instance retired by skipping guest idle loops rather than
    /// interpreting them. A host-side cost attribution: it is not guest
    /// state, so snapshots, restores and digests ignore it.
    pub fn idle_ticks_skipped(&self) -> u64 {
        self.idle_ticks_skipped
    }

    /// Scratch counters for successful reference retirements. Each row
    /// contains exact cached idle branch and delay-slot counts, respectively.
    /// Rows are ordered by RSP/DMA activity: neither, RSP only, DMA only, both.
    #[cfg(feature = "active-rsp-idle-probe")]
    pub fn active_idle_probe(&self) -> (u64, [[u64; 2]; 4]) {
        (self.idle_probe_retired, self.idle_probe_phases)
    }

    #[cfg(feature = "active-rsp-idle-fast")]
    pub fn enable_active_rsp_idle(&mut self) {
        self.idle_fast_enabled = true;
    }

    #[cfg(feature = "active-rsp-idle-fast")]
    pub fn active_rsp_idle_retired(&self) -> u64 {
        self.idle_fast_retired
    }

    /// The CPU's explicit fields at the current instruction boundary.
    pub fn observe_cpu(&self) -> CpuObservation {
        self.cpu
    }

    /// Inspect bytes in the implemented physical RAM window without a CPU access.
    /// The requested bytes must occupy a contiguous range of backing memory.
    pub fn observe_bytes(&self, address: PhysicalAddress, length: usize) -> Option<&[u8]> {
        self.ram.get(self.rdram_range(address, length)?)
    }

    /// Inspect an aligned big-endian physical word without advancing guest time.
    pub fn observe_word(&self, address: PhysicalAddress) -> Option<u32> {
        if !address.0.is_multiple_of(4) {
            return None;
        }
        let bytes = self.observe_bytes(address, 4)?;
        Some(u32::from_be_bytes(bytes.try_into().ok()?))
    }

    pub(crate) fn rdram_map(&self) -> crate::ri::RdramMap {
        self.ri
            .as_ref()
            .map_or(crate::ri::RdramMap::Linear(self.ram.len()), |ri| {
                ri.memory_map(self.ram.len(), self.cpu.time)
            })
    }

    pub(crate) fn rdram_range(
        &self,
        address: PhysicalAddress,
        length: usize,
    ) -> Option<std::ops::Range<usize>> {
        self.rdram_map().range(address, length)
    }

    pub(crate) fn ram_range(
        ram_bytes: usize,
        address: PhysicalAddress,
        length: usize,
    ) -> Option<std::ops::Range<usize>> {
        let start = usize::try_from(address.0).ok()?;
        let end = start.checked_add(length)?;
        (end <= ram_bytes).then_some(start..end)
    }
}
