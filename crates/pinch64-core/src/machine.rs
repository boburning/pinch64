// SPDX-License-Identifier: GPL-3.0-or-later

pub(crate) const PIF_ROM_BYTES: usize = 0x7c0;
pub(crate) const RDRAM_ROW_BYTES: u32 = 0x800;

/// A VR4300 virtual address in the CPU's 64-bit register representation.
#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct VirtualAddress(pub u64);

impl VirtualAddress {
    const KSEG0_START: u64 = 0xffff_ffff_8000_0000;

    pub(crate) fn is_sign_extended_32(self) -> bool {
        self.0 == self.0 as i32 as i64 as u64
    }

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
#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct PhysicalAddress(pub u32);

/// The guest-time coordinate: nominal CPU PClock ticks since reset.
///
/// Each retirement takes one tick. Under the cartridge CPU stall model,
/// memory and integer multiply/divide stalls add ticks in which no
/// instruction retires. Other profiles use one tick per retirement.
#[derive(
    Clone,
    Copy,
    Debug,
    Default,
    Eq,
    Ord,
    PartialEq,
    PartialOrd,
    serde::Serialize,
    serde::Deserialize,
)]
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
#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct DelaySlot {
    pub branch_pc: VirtualAddress,
    pub resume_pc: VirtualAddress,
}

/// Architectural registers sampled at a CPU exception boundary.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ExceptionRegisters {
    pub time: GuestTime,
    /// Can name a branch or an earlier exception on nested delivery.
    pub epc: VirtualAddress,
    pub cause: u32,
    pub fcsr: u32,
}

/// Registers a debugger shows beside the GPRs, sampled without a guest
/// access. `status`, `bad_vaddr` and `cause` are absent without CP0.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DebugRegisters {
    pub hi: u64,
    pub lo: u64,
    pub status: Option<u32>,
    pub bad_vaddr: Option<VirtualAddress>,
    pub cause: Option<u32>,
}

/// Explicit CPU fields at an instruction boundary. `pc` is the next instruction.
#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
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

/// Why [`Machine::load_for_host`] or [`Machine::store_for_host`] refused.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HostAccessError {
    /// The size is not 1, 2, 4 or 8 bytes, or the address is not aligned to it.
    Unaligned,
    /// No installed RDRAM backs the whole access.
    OutsideRdram,
}

impl std::fmt::Display for HostAccessError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Unaligned => "the access is not 1, 2, 4 or 8 bytes aligned to its size",
            Self::OutsideRdram => "no installed RDRAM backs the address",
        })
    }
}

impl std::error::Error for HostAccessError {}

#[derive(Clone, Copy, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub(crate) struct HiLo {
    pub(crate) hi: u64,
    pub(crate) lo: u64,
}

/// Derived until the next device advance or register write. Both bounds
/// start at zero so the first tick rebuilds them from guest state.
#[derive(Clone, Copy, Default)]
pub(crate) struct DeviceDeadlines {
    /// First scheduled service, including individual VI read groups.
    pub(crate) next: u64,
    /// First service other than a VI read. Only an interval proven free
    /// of RDRAM traffic can consume the intervening reads at its end.
    pub(crate) idle: u64,
}

// Frontends keep sessions in statics and on worker threads.
const _: fn() = || {
    fn send<T: Send>() {}
    send::<Machine>();
};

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
    pub(crate) sc64: Option<crate::sc64::Sc64>,
    /// A 64DD on the cartridge bus.
    pub(crate) disk_drive: Option<crate::disk_drive::DiskDrive>,
    pub(crate) pif_rom: Option<std::sync::Arc<[u8; PIF_ROM_BYTES]>>,
    pub(crate) rsp: Option<crate::rsp::Rsp>,
    pub(crate) pi: Option<crate::pi::Pi>,
    pub(crate) cartridge_si: Option<crate::m1::Si>,
    pub(crate) cartridge_ai: Option<crate::m1::Ai>,
    pub(crate) ai_observer: Option<Box<crate::ai_activity::AiObserver>>,
    pub(crate) code_observer: Option<Box<crate::code_record::CodeObserver>>,
    pub(crate) vi: Option<crate::vi::Vi>,
    pub(crate) mi: Option<crate::mi::MipsInterface>,
    pub(crate) dp: Option<crate::dp::Dpc>,
    /// Hidden RDRAM ("ninth bit") of a profile with an RDP: one value per RAM
    /// halfword, in `ram` order. Bit 1 belongs to the even byte, bit 0 to the odd.
    pub(crate) hidden_rdram: Option<crate::hidden_rdram::HiddenRdram>,
    pub(crate) ri: Option<crate::ri::RdramInterface>,
    /// The cartridge CPU stall model, or `None` for one tick per retirement.
    pub(crate) cpu_stall: Option<crate::cpu_stall::CpuStall>,
    pub(crate) store_buffer: crate::cpu_stall::StoreBuffer,
    pub(crate) dirty_refill: crate::cpu_stall::DirtyRefill,
    pub(crate) index_writeback: crate::cpu_stall::IndexWriteback,
    pub(crate) sp_status_write: crate::cpu_stall::SpStatusWrite,
    /// Stall ticks the instruction being executed has incurred so far.
    /// Scratch within one step: committed to `cpu_stall` only when the
    /// instruction retires, so it is never encoded.
    pub(crate) stall_accrued: u32,
    /// Derived from SI, AI, VI, DP and PI. Never encoded.
    pub(crate) device_deadlines: DeviceDeadlines,
    /// Derived SI, AI, VI and PI interrupt bits between register writes and
    /// scheduled device advances. Rebuilt at each run request and never encoded.
    pub(crate) scheduled_device_interrupts: Option<u8>,
    /// A delay slot completed a possible wait-loop branch, or an
    /// idle window left another iteration to qualify. Cleared at each request
    /// start. The idle path always rechecks the cached instruction words.
    pub(crate) idle_hint: bool,
    /// Host observation only, excluded from guest state and snapshots.
    pub(crate) eeprom_activity: crate::EepromActivity,
    /// Host attribution for [`Self::idle_ticks_skipped`].
    pub(crate) idle_ticks_skipped: u64,
    /// Host-side attribution, not guest state: owed stall ticks the
    /// reference passed at once instead of one at a time.
    pub(crate) stall_ticks_skipped: u64,
    /// Host policy, not guest state: see [`Self::set_rdp_deferral`].
    pub(crate) rdp_deferral: bool,
    /// Whether the running request may defer RDP output.
    pub(crate) rdp_defer_active: bool,
    /// Host scheduling, not guest state: an RSP clocked ahead of the CPU
    /// inside a reference request. No lead is active between requests.
    pub(crate) rsp_lead: crate::reference::RspLead,
    pub(crate) rsp_ahead: crate::reference::fast::Ahead,
    pub(crate) yields: crate::reference::fast::Yields,
    /// Host observation only. See [`Self::record_graphics_tasks`].
    #[cfg(feature = "graphics-tasks")]
    pub(crate) graphics_tasks:
        Option<std::sync::Arc<std::sync::Mutex<crate::graphics_tasks::Recorder>>>,
    /// Host policy and code, not guest state: see [`Self::set_native_rsp`].
    pub(crate) rsp_blocks: crate::rsp::Blocks,
    /// Host policy, not guest state: see [`Self::set_engine`].
    pub(crate) engine: crate::Engine,
    /// Host observation only. See [`Self::engine_since`].
    pub(crate) engine_since: GuestTime,
    /// Guest state while the fast engine runs the guest.
    pub(crate) fast: Option<Box<crate::reference::fast::FastState>>,
    /// Host translations of the fast engine, made at its first burst.
    pub(crate) fast_map: Option<Box<crate::reference::fast::PageMap>>,
    /// Host policy and code: see [`Self::set_cpu_compilation`].
    #[cfg(feature = "compiled-cpu")]
    pub(crate) compiled_cpu: Option<
        Box<(
            crate::reference::fast::compiled::Compiled,
            pinch64_native::cpu::Code,
        )>,
    >,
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
    /// Whether the machine boots media on the cartridge bus: a cartridge,
    /// a 64DD, or both. Such a machine has the full console profile.
    pub(crate) fn has_cartridge_bus_media(&self) -> bool {
        self.cartridge.is_some() || self.disk_drive.is_some()
    }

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
            sc64: None,
            disk_drive: None,
            pif_rom: None,
            rsp: None,
            pi: None,
            cartridge_si: None,
            cartridge_ai: None,
            ai_observer: None,
            code_observer: None,
            vi: None,
            mi: None,
            dp: None,
            hidden_rdram: None,
            ri: None,
            cpu_stall: None,
            store_buffer: crate::cpu_stall::StoreBuffer::default(),
            dirty_refill: crate::cpu_stall::DirtyRefill::default(),
            index_writeback: crate::cpu_stall::IndexWriteback::default(),
            sp_status_write: crate::cpu_stall::SpStatusWrite::default(),
            stall_accrued: 0,
            device_deadlines: DeviceDeadlines::default(),
            scheduled_device_interrupts: None,
            idle_hint: false,
            eeprom_activity: Default::default(),
            idle_ticks_skipped: 0,
            stall_ticks_skipped: 0,
            rdp_deferral: false,
            rdp_defer_active: false,
            rsp_lead: Default::default(),
            rsp_ahead: Default::default(),
            yields: Default::default(),
            #[cfg(feature = "graphics-tasks")]
            graphics_tasks: None,
            rsp_blocks: Default::default(),
            engine: Default::default(),
            engine_since: GuestTime::default(),
            fast: None,
            fast_map: None,
            #[cfg(feature = "compiled-cpu")]
            compiled_cpu: None,
        }
    }

    /// Event-free idle-loop retirements advanced in bulk, one tick per
    /// retirement. The running instance keeps this counter across guest
    /// snapshot restores.
    pub fn idle_ticks_skipped(&self) -> u64 {
        self.idle_ticks_skipped
    }

    /// Owed CPU stall ticks this instance passed at once rather than one
    /// at a time. Like [`Self::idle_ticks_skipped`], a host-side attribution
    /// that snapshots, restores and digests ignore.
    pub fn stall_ticks_skipped(&self) -> u64 {
        self.stall_ticks_skipped
    }

    /// Host policy: whether local RSP windows run compiled blocks
    /// (`native-rsp`). Guest behavior is the same either way. Disabling
    /// frees the compiled code.
    #[cfg(feature = "native-rsp")]
    pub fn set_native_rsp(&mut self, enabled: bool) {
        self.rsp_blocks.set_enabled(enabled);
    }

    /// Host policy: whether the fast engine compiles busy CPU functions
    /// (`compiled-cpu`). Guest behavior is the same either way. A change frees
    /// the compiled code.
    #[cfg(feature = "compiled-cpu")]
    pub fn set_cpu_compilation(&mut self, mode: crate::CpuCompilation) {
        let now = self.compiled_cpu.as_ref().map(|compiled| compiled.0.mode());
        if now.unwrap_or_default() != mode {
            self.compiled_cpu =
                crate::reference::fast::compiled::Compiled::new(mode, self.ram.len());
        }
    }

    /// What compiled CPU code did since it was last turned on.
    #[cfg(feature = "compiled-cpu")]
    pub fn cpu_compilation_stats(&self) -> Option<crate::CpuCompilationStats> {
        let (compiled, code) = self.compiled_cpu.as_deref()?;
        Some(compiled.stats(code))
    }

    /// First returned code publication error that stopped new RSP compilations
    /// on this machine. Existing plans still run under their usual guards.
    #[cfg(feature = "native-rsp")]
    pub fn rsp_publication_failure(&self) -> Option<&str> {
        self.rsp_blocks.publication_failure()
    }

    /// Track successful CPU-clocked RSP issues from here. Guest restores
    /// preserve the accumulated counts and do not turn tracking on or off.
    #[cfg(feature = "native-rsp")]
    pub fn enable_rsp_issue_stats(&mut self) {
        self.rsp_blocks.enable_issue_stats();
    }

    /// Successful issues since tracking started, if requested.
    #[cfg(feature = "native-rsp")]
    pub fn rsp_issue_stats(&self) -> Option<crate::RspIssueStats> {
        self.rsp_blocks.issue_stats()
    }

    /// Record from here the words of each RSP plan compiled on demand that
    /// does not depend on its address, for [`Self::prepare_rsp_spans`].
    /// Plans taken from preparation are not recorded again.
    #[cfg(feature = "native-rsp")]
    pub fn record_rsp_spans(&mut self) {
        self.rsp_blocks.record_spans();
    }

    /// Distinct recorded word sequences, in the order they were compiled.
    #[cfg(feature = "native-rsp")]
    pub fn recorded_rsp_spans(&self) -> &[Box<[u32]>] {
        self.rsp_blocks.recorded_spans()
    }

    /// Host policy: compile RSP plans for these block word sequences now,
    /// so that a later block with the same words needs no compilation.
    /// Entries still check live IMEM, and anything else compiles on demand.
    /// Guest behavior is unchanged. A publication failure here stops later
    /// RSP compilation, as on demand. Disabling blocks frees unused plans.
    #[cfg(feature = "native-rsp")]
    pub fn prepare_rsp_spans(&mut self, spans: impl IntoIterator<Item = Box<[u32]>>) {
        self.rsp_blocks.prepare(spans);
    }

    /// Wait for the RSP plans that the Fast engine is having compiled, so that
    /// a tool can rely on the next blocks to run them. Ordinary hosts never
    /// need to: the guest goes on without a plan just as well.
    #[cfg(feature = "native-rsp")]
    pub fn finish_rsp_compilations(&mut self) {
        self.rsp_blocks.take_made(true);
    }

    /// Host policy: compile RSP blocks on the thread that runs the machine, on
    /// the Fast engine too. The host then does the same work in every run, as
    /// a compiler profile needs that is the same each time.
    #[cfg(feature = "native-rsp")]
    pub fn compile_rsp_in_place(&mut self) {
        self.rsp_blocks.compile_in_place();
    }

    /// What [`Self::prepare_rsp_spans`] compiled and how much blocks used.
    #[cfg(feature = "native-rsp")]
    pub fn rsp_prepared(&self) -> crate::RspPrepared {
        self.rsp_blocks.prepared()
    }

    /// Read the compiler counters from [`Self::rsp_block_stats`] without
    /// visiting resident plans or advancing the guest.
    #[cfg(feature = "native-rsp")]
    pub fn rsp_compilation_stats(&self) -> crate::RspCompilationStats {
        self.rsp_blocks.compilation_stats()
    }

    /// Inspect host RSP block work without advancing the guest. This visits
    /// the resident plans. Disabling blocks drops code and keeps the counts.
    #[cfg(feature = "native-rsp")]
    pub fn rsp_block_stats(&self) -> crate::RspBlockStats {
        self.rsp_blocks.stats()
    }

    /// The CPU's explicit fields at the current instruction boundary.
    pub fn observe_cpu(&self) -> CpuObservation {
        self.cpu
    }

    /// Current exception registers without a guest access. Absent without CP0.
    pub fn exception_registers(&self) -> Option<ExceptionRegisters> {
        let cp0 = self.cop0.as_ref()?;
        Some(ExceptionRegisters {
            time: self.cpu.time,
            epc: cp0.epc,
            cause: cp0.cause(self.rcp_interrupt_requested()),
            fcsr: self.cop1.fcsr(),
        })
    }

    /// HI, LO and the CP0 registers a debugger shows, without a guest access.
    pub fn debug_registers(&self) -> DebugRegisters {
        let cp0 = self.cop0.as_ref();
        DebugRegisters {
            hi: self.hi_lo.hi,
            lo: self.hi_lo.lo,
            status: cp0.map(|cp0| cp0.status),
            bad_vaddr: cp0.map(|cp0| cp0.bad_vaddr),
            cause: cp0.map(|cp0| cp0.cause(self.rcp_interrupt_requested())),
        }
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

    /// Read `output.len()` bytes (1, 2, 4 or 8, aligned to that size) of
    /// installed RDRAM at `address` as a cached CPU load would see them
    /// between requests: from a data-cache line that holds the address (the
    /// line at the address's KSEG0 index first, then its alias), otherwise
    /// from RDRAM as the RDRAM interface currently returns it. Nothing
    /// changes, including cache state. Publish all RDP output first.
    pub fn load_for_host(
        &self,
        address: PhysicalAddress,
        output: &mut [u8],
    ) -> Result<(), HostAccessError> {
        self.debug_assert_published();
        let range = self.host_access_range(address, output.len())?;
        match self.dcache.as_ref().and_then(|cache| cache.held(address)) {
            Some(line) => output.copy_from_slice(line.read_bytes(address, output.len())),
            None => self.rdram_map().copy_read(&self.ram, range, output),
        }
        Ok(())
    }

    /// Copy RDRAM from physical address 0 into `output`, as cached CPU
    /// loads would see it between requests: each address from a data-cache
    /// line that holds it (the line at its KSEG0 index first, then its
    /// alias), otherwise from RDRAM as the RDRAM interface currently
    /// returns it, as [`Self::load_for_host`] reads one address. Addresses
    /// that no RDRAM device answers read as zero. Nothing changes,
    /// including cache state.
    pub fn read_rdram_for_host(&self, output: &mut [u8]) {
        self.debug_assert_published();
        const CHIP_BYTES: usize = 1 << 21;
        let map = self.rdram_map();
        for (chip, chunk) in output.chunks_mut(CHIP_BYTES).enumerate() {
            let address = PhysicalAddress((chip * CHIP_BYTES) as u32);
            match map.range(address, chunk.len()) {
                Some(range) => map.copy_read(&self.ram, range, chunk),
                None => {
                    chunk.fill(0);
                    // Linear RDRAM can end inside a chip's span.
                    let start = chip * CHIP_BYTES;
                    if let crate::ri::RdramMap::Linear(bytes) = map
                        && let Some(ram) = self.ram.get(start..bytes.min(start + chunk.len()))
                    {
                        chunk[..ram.len()].copy_from_slice(ram);
                    }
                }
            }
        }
        if let Some(cache) = &self.dcache {
            cache.overlay_for_host(output, map, <[u8]>::copy_from_slice);
        }
    }

    /// Read the same physical memory as [`Self::read_rdram_for_host`], with
    /// each group of four guest bytes presented as one native-endian word.
    /// The destination need not be aligned for a host integer.
    pub fn read_rdram_words_for_host(&self, output: &mut [[u8; 4]]) {
        self.debug_assert_published();
        let map = self.rdram_map();
        // Leave unusual chip mappings, unstable current, partial RAM
        // words and outputs beyond the physical address space to the
        // byte reader before converting the result.
        if !map.is_identity(self.ram.len())
            || !self.ram.len().is_multiple_of(4)
            || u32::try_from(output.as_flattened().len()).is_err()
        {
            self.read_rdram_for_host(output.as_flattened_mut());
            for word in output {
                *word = u32::from_be_bytes(*word).to_ne_bytes();
            }
            return;
        }

        // Copy installed RAM and held cache lines straight into host order.
        // Both begin on word boundaries and the output ends on one too.
        fn copy_words(output: &mut [u8], bytes: &[u8]) {
            debug_assert_eq!(output.len(), bytes.len());
            debug_assert!(output.len().is_multiple_of(4));
            let words = output.as_chunks_mut::<4>().0;
            for (dest, src) in words.iter_mut().zip(bytes.as_chunks::<4>().0) {
                *dest = u32::from_be_bytes(*src).to_ne_bytes();
            }
        }

        let bytes = output.as_flattened_mut();
        let len = bytes.len().min(self.ram.len());
        copy_words(&mut bytes[..len], &self.ram[..len]);
        bytes[len..].fill(0);
        if let Some(cache) = &self.dcache {
            cache.overlay_for_host(bytes, map, copy_words);
        }
    }

    /// Store `bytes` (1, 2, 4 or 8, aligned to that size) to installed RDRAM
    /// at `address` between requests, on behalf of something outside the
    /// guest program, such as a cheat device.
    ///
    /// With `cached`, every data-cache line that holds the address takes
    /// the bytes and becomes dirty, so the program's later loads see them.
    /// Unlike a CPU store, an address no line holds does not allocate a
    /// line: RDRAM takes the bytes instead, which the program's later loads
    /// also see. Without `cached`, RDRAM takes them and a line that holds
    /// the address keeps its older bytes, as after an uncached store. Bytes
    /// written to RDRAM join the renderer's record of written RDRAM. The
    /// store takes no guest time and leaves the instruction cache and RDRAM
    /// timing state alone: code already in the instruction cache runs
    /// unchanged until it is refilled, as on the console. Call it only
    /// between requests, with all RDP output published.
    pub fn store_for_host(
        &mut self,
        address: PhysicalAddress,
        bytes: &[u8],
        cached: bool,
    ) -> Result<(), HostAccessError> {
        self.debug_assert_published();
        let range = self.host_access_range(address, bytes.len())?;
        let mut held = false;
        if cached && let Some(cache) = &mut self.dcache {
            for line in cache.holding(address) {
                line.write(address, bytes);
                held = true;
            }
        }
        if !cached && let Some(fast) = &mut self.fast {
            fast.show_unwritten(range.clone());
        }
        if !held {
            self.ram[range.clone()].copy_from_slice(bytes);
            crate::hidden_rdram::transfer(self.hidden_rdram.as_mut(), &self.ram, range);
        }
        Ok(())
    }

    /// Choose whether 3D scenes show 4/3 as much from side to side, for a host
    /// that shows the picture 4/3 as wide. It is off at first. It changes the
    /// matrices of recognized cameras as the RSP loads them, so scores and
    /// flat pictures only look wider, and a game that prepares its matrices in
    /// another way looks as before. It costs the guest time where more of a
    /// scene is drawn, so runs with and without it differ.
    ///
    /// This is host policy, no part of a snapshot, and [`Self::restore`] keeps
    /// the choice made here. A machine without an RSP ignores it.
    pub fn set_wider_view(&mut self, wider: bool) {
        if let Some(rsp) = &mut self.rsp {
            rsp.set_wider_view(wider);
            if !wider && self.flat_shape() {
                self.set_flat_shape(false);
            }
        }
    }

    /// The choice made with [`Self::set_wider_view`].
    pub fn wider_view(&self) -> bool {
        self.rsp.as_ref().is_some_and(crate::rsp::Rsp::wider_view)
    }

    /// RDRAM lacks unpublished RDP output, which would also undo a store.
    fn debug_assert_published(&self) {
        debug_assert!(
            !self
                .dp
                .as_ref()
                .is_some_and(crate::dp::Dpc::output_unpublished),
            "RDP output must be published before a host access"
        );
    }

    fn host_access_range(
        &self,
        address: PhysicalAddress,
        length: usize,
    ) -> Result<std::ops::Range<usize>, HostAccessError> {
        if !matches!(length, 1 | 2 | 4 | 8) || !(address.0 as usize).is_multiple_of(length) {
            return Err(HostAccessError::Unaligned);
        }
        self.rdram_range(address, length)
            .ok_or(HostAccessError::OutsideRdram)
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

#[cfg(test)]
#[path = "host_access_tests.rs"]
mod host_access_tests;
