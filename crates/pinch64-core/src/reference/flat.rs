// SPDX-License-Identifier: GPL-3.0-or-later

//! Research hook for a coarser CPU runtime (feature `flat-runtime`).
//!
//! The guest keeps its own kernel. An external engine runs bounded bursts of
//! ordinary instructions over this machine's registers and RDRAM. Anything
//! it does not implement, including every device register, COP0 operation,
//! exception and unusual arithmetic case, returns to [`Machine::step`].
//! Nothing recognizes a title, a library or a routine. On the RSP, the one
//! word that is looked for is the read of DPC_CURRENT, for the wait described
//! below.
//!
//! The declared contract (C2) differs from the reference one:
//! * no guest cache holds data, so memory is coherent;
//! * each engine instruction takes [`Contract::cpu_quarter_ticks`]. One whose
//!   line is not among those that the VR4300's instruction cache would hold
//!   ([`FETCH_LINES`]) also takes the time of [`Contract::fill_instructions`],
//!   and a load or store whose line is not among those that its data cache
//!   would hold ([`DATA_LINES`]) that of [`Contract::data_fill_instructions`].
//!   Uncached code and data count as cached, and a fill that replaces a
//!   changed line costs nothing more. CACHE drops lines from the two records,
//!   or adds one for Create Dirty Exclusive, and otherwise only takes time. An
//!   Index Store Tag drops its line whatever the tag, and Fill I fills none.
//!   Reference steps neither read nor change them;
//! * integer multiplies and divides, floating-point operations, CACHE, a load
//!   whose register the next word names and a store before another load or
//!   store take the clocks that the core charges for them. The crate's README
//!   lists what is simpler;
//! * no operation sets the FPU Inexact cause or flag while its exception is
//!   off, whether the engine or a reference step runs it, so FCSR does not
//!   depend on which of them did;
//! * the CPU runs a slice of up to [`Contract::slice`] ticks, then the RSP
//!   runs to the same time, then the devices due by then act. A slice ends
//!   early at a timer, video line, interrupt or transfer completion;
//! * every reference step (a device access, COP0 operation or exception)
//!   first brings the RSP and then the devices to the CPU's time, and ends
//!   the slice. An interrupt that this raises comes before the step. The
//!   step costs the reference step's own tick and stall time;
//! * a reference step that only the CPU can see ([`cpu_local`]) costs the
//!   same, but the RSP and the devices stay where they are and the slice
//!   goes on. It ends there if the step lets a waiting interrupt in;
//! * a CPU that only waits for an interrupt goes on to the next edge above,
//!   which can be past the slice's end;
//! * an RSP word costs [`Contract::rsp_half_ticks`] with no pipeline, and SP
//!   DMA copies at once.
//!
//! While DPC_CURRENT holds, whole laps of an RSP wait for it to change pass
//! without running. That changes host time only: each lap would leave every
//! register and memory byte as it found them. No shape of loop is looked
//! for. After a read of DPC_CURRENT, the core's own step runs the next words
//! ahead. If they lead back to the read and have set nothing but scalar
//! registers, back to what these held, the lap is idle. The registers and
//! the position are then put back. The words tried are bounded at a count
//! above the waits seen in shipped microcode. A longer wait runs every lap.
//!
//! All guest state stays in [`Machine`], so a snapshot needs no engine state.

use super::*;

pub(crate) mod bus;
mod replay;
pub use bus::{BusLog, BusLogSummary, Divergence, Mismatch, Position};
pub use replay::{Replay, Replayed};

/// The timing parameters under test, one set of values for every title.
#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Contract {
    /// Longest time in CPU ticks that the CPU runs ahead of the RSP. At least 1.
    pub slice: u32,
    /// Cost of an engine instruction in quarter CPU ticks. At least 4, so that
    /// a resumed delay slot always ends the slice that its branch ended. At
    /// most 65,536.
    pub cpu_quarter_ticks: u32,
    /// Cost of an instruction line fill, in engine instructions. At most
    /// 65,536, so that a burst's time cannot overflow.
    pub fill_instructions: u32,
    /// The same for a data line.
    pub data_fill_instructions: u32,
    /// Cost of an RSP word in half CPU ticks. At least 1.
    pub rsp_half_ticks: u32,
    /// How much of the RDP's time after issue a triangle, or a rectangle
    /// outside fill cycle, takes, in percent. At most 100, which is what the
    /// reference machine charges.
    pub drawing_percent: u32,
}

impl Contract {
    fn valid(self) -> bool {
        self.slice != 0
            && (4..=1 << 16).contains(&self.cpu_quarter_ticks)
            && self.fill_instructions <= 1 << 16
            && self.data_fill_instructions <= 1 << 16
            && self.rsp_half_ticks != 0
            && self.drawing_percent <= 100
    }
}

impl Default for Contract {
    fn default() -> Self {
        Self {
            slice: 3072,
            cpu_quarter_ticks: 4,
            fill_instructions: 44,
            data_fill_instructions: 44,
            rsp_half_ticks: 3,
            drawing_percent: 100,
        }
    }
}

/// Work done by any machine in this process, for comparing runs.
pub static GRAPHICS_TASKS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
pub static FULL_SYNCS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
pub static AUDIO_TASKS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
pub static RDP_WORDS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// Research: give the renderer no texture rectangles, to see what a game draws
/// with them.
pub static HIDE_RECTANGLES: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// Research: change the commands of each capture before the renderer takes it.
/// The guest does not see the change, except in the pixels.
pub static RESHAPE: std::sync::OnceLock<fn(&mut crate::RdpCapture)> = std::sync::OnceLock::new();

thread_local! {
    /// Whether the machines on this thread keep what they draw from the
    /// renderer.
    pub static HIDE_DRAWS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Graphics tasks that the machines on this thread have started.
    pub static OWN_GRAPHICS_TASKS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    static AUDIT: std::cell::RefCell<Option<Audit>> = const { std::cell::RefCell::new(None) };
}

/// Everything that the engine did a second time on the core's own step, with
/// the results compared.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Audit {
    pub cpu_instructions: u64,
    pub rsp_words: u64,
    /// CPU instructions that could not be compared.
    pub left_out: u64,
    pub differences: u64,
    /// The first differences, for a report.
    pub first: Vec<String>,
}

impl Audit {
    fn found(&mut self, what: String) {
        self.differences += 1;
        if self.first.len() < 8 {
            self.first.push(what);
        }
    }
}

/// From here on, check what engines on this thread do. Takes far longer than
/// play, and changes nothing that the guest sees.
pub fn start_audit() {
    AUDIT.set(Some(Audit::default()));
}

/// Stop checking, and return what was found.
pub fn end_audit() -> Audit {
    AUDIT.take().unwrap_or_default()
}

fn auditing() -> bool {
    AUDIT.with_borrow(Option::is_some)
}

fn audited(note: impl FnOnce(&mut Audit)) {
    AUDIT.with_borrow_mut(|audit| audit.as_mut().map(note));
}

/// The engine stops before words that reach the display processor, so the core
/// only meets one here after a difference. Both refuse.
struct RefuseDpc;

impl crate::rsp::DpcPort for RefuseDpc {
    fn read(&mut self, _: u32) -> Option<u32> {
        None
    }

    fn write(
        &mut self,
        _: u32,
        _: u32,
        _: &crate::sp_memory::SpLocalMemory,
        _: [Option<crate::dp::DmaSpan>; 2],
    ) -> bool {
        false
    }

    fn refuse_dma(&mut self, _: crate::dp::DmaSpan) -> bool {
        true
    }

    fn output_pending(&self) -> bool {
        false
    }
}

fn audit_rsp(other: &mut crate::rsp::Rsp, engine: &mut crate::rsp::Rsp, words: u64) {
    let start = other.flat_view(0).map(|view| view.pc);
    let refused = (0..words).any(|_| other.flat_step(&mut RefuseDpc).is_err());
    audited(|audit| audit.rsp_words += words);
    let (Some(a), Some(b)) = (other.flat_view(0), engine.flat_view(0)) else {
        return;
    };
    let same = [
        a.registers == b.registers,
        a.vectors == b.vectors,
        a.accumulator == b.accumulator,
        (*a.vco, *a.vcc, *a.vce) == (*b.vco, *b.vcc, *b.vce),
        a.memory == b.memory,
        (a.pc, a.resume, a.taken) == (b.pc, b.resume, b.taken),
    ];
    if refused || same.contains(&false) {
        audited(|audit| {
            audit.found(format!(
                "rsp {start:x?} words {words} refused {refused} same {same:?}"
            ));
        });
    }
}

const PAGES: usize = 1 << 20;
/// Page map flags beside the physical page base.
pub const NO_READ: u32 = 1;
pub const NO_WRITE: u32 = 2;
pub const UNFILLED: u32 = 4;
/// Deferred RDP output is the only reason for `NO_READ` or `NO_WRITE`.
pub const GUARD_READ: u32 = NO_READ << 3;
pub const GUARD_WRITE: u32 = NO_WRITE << 3;

/// Lines in the VR4300's direct-mapped instruction cache.
pub const FETCH_LINES: usize = 512;
/// Bytes in each.
pub const FETCH_LINE: usize = 32;
/// Lines in its direct-mapped data cache.
pub const DATA_LINES: usize = 512;
/// Bytes in each.
pub const DATA_LINE: usize = 16;

/// One burst's view of the machine. Every field is guest state except the
/// page map, which holds host translations.
pub struct FlatBurst<'a> {
    pub gpr: &'a mut [u64; 32],
    pub fpr: &'a mut [u64; 32],
    pub hi: &'a mut u64,
    pub lo: &'a mut u64,
    pub fcsr: &'a mut u32,
    /// Whether a read of FCSR now would miss an Inexact that was kept out of
    /// it, and how many reads the engine ran.
    pub inexact_missing: bool,
    pub inexact_reads: u64,
    pub ram: &'a mut [u8],
    /// Hidden RDRAM values and the written-page bitmap, kept as
    /// `hidden_rdram::transfer` does for each store.
    pub hidden: &'a mut [u8],
    pub written: &'a mut [u64],
    /// One entry per 4 KiB virtual page of the 32-bit address space.
    pub map: &'a mut [u32],
    /// The map entry of an [`UNFILLED`] page.
    pub fill: &'a mut dyn FnMut(u32) -> u32,
    /// Whether deferred RDP output leaves alone the bytes from a physical
    /// address, of a length, for a load or (`true`) a store.
    pub clear: &'a dyn Fn(u32, usize, bool) -> bool,
    pub pc: u64,
    /// `(branch_pc, resume_pc)` when the PC is a live delay slot.
    pub slot: Option<(u64, u64)>,
    /// Time left, in instructions. A final delay slot or fill can pass zero.
    pub left: i64,
    /// The physical line, plus one, that each instruction cache line holds,
    /// indexed by virtual address.
    /// An instruction from another line replaces it once it completes.
    pub fetched: &'a mut [u32; FETCH_LINES],
    /// What each replacement takes from `left`.
    pub fill_instructions: u32,
    /// Replacements made.
    pub fills: u64,
    /// The same three for the data cache and the loads and stores that
    /// complete.
    pub data: &'a mut [u32; DATA_LINES],
    pub data_fill_instructions: u32,
    pub data_fills: u64,
    /// Other time taken from `left` beyond one for each instruction.
    pub stalls: u64,
    pub cop1: bool,
    /// Nearest rounding with Inexact not enabled.
    pub fast_fp: bool,
    pub full_fpr: bool,
    /// Run exactly one instruction and leave the slot of a branch to come.
    /// Otherwise a branch and its slot run together, one past `left` if need
    /// be.
    pub single: bool,
    /// While set, call it once for each instruction that the engine retires,
    /// in order, with the low 32 bits of its PC, the word that ran and, for
    /// a call, the target (see the `retire_record` module notes).
    pub observe: Option<&'a mut dyn FnMut(u32, u32, Option<u32>)>,
}

/// Why a burst ended.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FlatExit {
    Quantum,
    /// The instruction at the PC needs the reference step.
    Step,
    /// The PC names a branch to itself with an empty slot.
    Idle,
    /// The instruction at the PC needs deferred RDP output first, for a load
    /// or (`store`) a store at this physical address.
    Publish {
        physical: u32,
        store: bool,
    },
}

/// The running RSP. It has the halt and single-step bits clear.
pub struct FlatRsp<'a> {
    pub registers: &'a mut [u32; 32],
    /// Lanes as host integers, lane 0 first.
    pub vectors: &'a mut [[u16; 8]; 32],
    /// High, middle and low accumulator slices.
    pub accumulator: &'a mut [[u16; 8]; 3],
    pub vco: &'a mut u16,
    pub vcc: &'a mut u16,
    pub vce: &'a mut u8,
    pub divider: &'a mut crate::rsp_divider::Divider,
    /// DMEM, then IMEM, in guest byte order.
    pub memory: &'a mut [u8; 0x2000],
    /// Equal values mean equal IMEM contents.
    pub imem: u64,
    pub pc: u16,
    /// Where execution continues after a delay slot at the PC.
    pub resume: Option<u16>,
    /// Whether that slot belongs to a taken branch.
    pub taken: bool,
    /// SP COP0 registers 0 to 6, which only a word that the engine refuses or
    /// the CPU can change.
    pub cop0: [u32; 7],
    /// Words left.
    pub left: u64,
}

/// A CPU engine for [`Machine::set_flat_engine`].
pub trait FlatEngine: Send {
    fn burst(&mut self, burst: &mut FlatBurst<'_>) -> FlatExit;
    /// Run RSP words until none are left or the word at the PC needs
    /// [`crate::rsp::Rsp`]'s own step, which COP0 moves and BREAK do.
    fn rsp(&mut self, rsp: &mut FlatRsp<'_>);
    /// RDRAM pages (a bitmap) written since the last burst other than by it.
    fn pages_written(&mut self, pages: &[u64]);
    /// RSP programs seen in use since this was last called, for the machine
    /// that may take the game back.
    #[cfg(feature = "native-rsp")]
    fn learned_rsp(&mut self) -> Vec<crate::RspProgram> {
        Vec::new()
    }
    /// The instruction at `pc`, with this word if it is in RDRAM, retired in a
    /// reference step. Host attribution.
    fn stepped(&mut self, _pc: u64, _word: u32) {}
    /// Whether steady DPC_CURRENT poll laps pass without running. Guest
    /// state is the same either way, so refusing is only for comparing.
    fn pass_polls(&self) -> bool {
        true
    }
    fn as_any(&mut self) -> &mut dyn std::any::Any;
}

/// Host attribution, not guest state.
#[derive(Clone, Copy, Debug)]
pub struct FlatStats {
    pub bursts: u64,
    pub burst_instructions: u64,
    /// Instruction lines filled.
    pub fills: u64,
    pub data_fills: u64,
    /// Time beyond one for each instruction, line fills apart.
    pub stalls: u64,
    pub steps: u64,
    /// Reference steps by primary opcode.
    pub step_opcodes: [u64; 64],
    /// Reference steps of floating-point operations whose Inexact was kept out
    /// of FCSR. The engine's own are not counted, since it never finds out.
    pub inexact_dropped: u64,
    /// Guest reads of FCSR at which it would have shown such an Inexact. None
    /// means that keeping it out has changed nothing the guest could see. It
    /// does not mean that FCSR is what hardware has, since Inexact of the
    /// engine's own operations never was in it. A kernel that saves FCSR for a
    /// thread switch counts too, and so may a read after an operation of the
    /// engine cleared the cause, and every read between a restore and the next
    /// write of FCSR. Reads by the reference machine, once it takes over, do
    /// not count.
    pub inexact_reads: u64,
    pub idle_ticks: u64,
    pub slices: u64,
    pub rsp_words: u64,
    /// RSP words that took the core's own step.
    pub rsp_steps: u64,
    pub rsp_runs: u64,
    /// DPC_CURRENT poll laps that passed without running.
    pub rsp_poll_laps: u64,
    /// Guest time at which the caches were last dropped.
    pub engaged_at: Option<u64>,
    /// Guest time at which the reference machine last took the guest back.
    pub released_at: Option<u64>,
    /// Times that either machine took over, and of these the ones with the
    /// RSP running and with an SP DMA under way.
    pub changes: [u64; 3],
}

impl Default for FlatStats {
    fn default() -> Self {
        Self {
            bursts: 0,
            burst_instructions: 0,
            fills: 0,
            data_fills: 0,
            stalls: 0,
            steps: 0,
            step_opcodes: [0; 64],
            inexact_dropped: 0,
            inexact_reads: 0,
            idle_ticks: 0,
            slices: 0,
            rsp_words: 0,
            rsp_steps: 0,
            rsp_runs: 0,
            rsp_poll_laps: 0,
            engaged_at: None,
            released_at: None,
            changes: [0; 3],
        }
    }
}

/// The runtime's own guest-visible state, which snapshots and digests carry.
/// A request, drawing pause or stop address can leave a slice unfinished. It
/// continues from here, so guest timing does not depend on the host.
#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub(crate) struct FlatMode {
    contract: Contract,
    engaged: bool,
    /// The slice is over once guest time reaches this tick.
    slice_end: u64,
    /// Time the running RSP has reached, in half ticks.
    rsp_time: u64,
    /// Quarter ticks of engine instructions that guest time does not show yet.
    cpu_carry: u64,
    /// [`FlatBurst::fetched`]. Empty until the runtime takes over.
    fetched: Vec<u32>,
    /// [`FlatBurst::data`], likewise.
    data: Vec<u32>,
    /// What has run under this runtime. Digests leave it out: a machine that
    /// took over later can otherwise be in the same state.
    position: Position,
}

impl FlatMode {
    pub(crate) fn engaged(&self) -> bool {
        self.engaged
    }

    /// Whether an Inexact may have been kept out of FCSR before a state that
    /// came from elsewhere, which does not say so. It may once the runtime has
    /// run anything, also if the reference machine has the guest back.
    fn may_miss_inexact(&self) -> bool {
        self.position != Position::default()
    }

    /// Whether a restored contract, carry and line records are in range.
    pub(crate) fn valid(&self) -> bool {
        !self.engaged
            || self.contract.valid()
                && self.cpu_carry < 4
                && self.fetched.len() == FETCH_LINES
                && self.data.len() == DATA_LINES
    }

    /// The earliest time at which the guest can next observe the DPC. The
    /// RSP can be behind the CPU within a slice.
    pub(crate) fn dpc_time(&self, cpu: crate::GuestTime) -> crate::GuestTime {
        if self.engaged {
            cpu.min(crate::GuestTime::from_ticks(self.rsp_time / 2))
        } else {
            cpu
        }
    }

    pub(crate) fn hash_state(&self, now: crate::GuestTime, hash: &mut sha2::Sha256) {
        use sha2::Digest;
        if self.engaged {
            hash.update(b"FLAT\0");
            hash.update(self.contract.slice.to_be_bytes());
            hash.update(self.contract.cpu_quarter_ticks.to_be_bytes());
            hash.update(self.contract.fill_instructions.to_be_bytes());
            hash.update(self.contract.data_fill_instructions.to_be_bytes());
            hash.update(self.contract.rsp_half_ticks.to_be_bytes());
            // Absent at the reference cost, so earlier digests still hold.
            if self.contract.drawing_percent != 100 {
                hash.update(b"DRAW\0");
                hash.update(self.contract.drawing_percent.to_be_bytes());
            }
            // Where a slice that is over ended does not matter, and a drawing
            // pause can move it.
            let rest = self.slice_end.saturating_sub(now.ticks());
            hash.update(rest.to_be_bytes());
            hash.update(self.rsp_time.to_be_bytes());
            hash.update(self.cpu_carry.to_be_bytes());
            for line in self.fetched.iter().chain(&self.data) {
                hash.update(line.to_be_bytes());
            }
        }
    }
}

/// Whether the RSP and the devices can neither see nor influence this
/// instruction: MFC0 or MTC0 of Index, EntryLo0, EntryLo1, PageMask, EntryHi,
/// Status or EPC, MFC0 of Count, which follows the CPU's own time, TLBR,
/// TLBWI, TLBP, ERET, any COP1 operation but a load or store, or LW and SW of
/// MI_INTR_MASK, which only the CPU reads and writes. Others end the slice,
/// though some of them could be here too.
fn cpu_local(word: u32, gpr: &[u64; 32]) -> bool {
    const MI_INTR_MASK: u64 = 0xffff_ffff_a430_000c;
    match word >> 21 {
        0x200 if word & 0xffff == 9 << 11 => true,
        0x200 | 0x204 => {
            word & 0x7ff == 0 && matches!(word >> 11 & 31, 0 | 2 | 3 | 5 | 10 | 12 | 14)
        }
        0x210 => matches!(word, 0x4200_0001 | 0x4200_0002 | 0x4200_0008 | 0x4200_0018),
        _ if matches!(word >> 26, 0x23 | 0x2b) => {
            let base = gpr[(word >> 21 & 31) as usize];
            base.wrapping_add(word as i16 as u64) == MI_INTR_MASK
        }
        _ => word >> 26 == 0x11,
    }
}

/// Whether an instruction ended in an exception that the guest now handles.
fn delivered(exit: ExecutionExit) -> bool {
    matches!(
        exit,
        ExecutionExit::AddressErrorDelivered { .. }
            | ExecutionExit::WatchpointDelivered { .. }
            | ExecutionExit::ArithmeticOverflowDelivered
            | ExecutionExit::Cop0UnusableDelivered
            | ExecutionExit::Cop1UnusableDelivered
            | ExecutionExit::Cop2UnusableDelivered
            | ExecutionExit::FloatingPointExceptionDelivered
            | ExecutionExit::SoftwareExceptionDelivered { .. }
            | ExecutionExit::ReservedInstructionDelivered { .. }
            | ExecutionExit::TlbFaultDelivered { .. }
    )
}

/// FCSR after a reference step, without the Inexact that the operation set.
/// `before` is its value before the step.
pub(super) fn without_inexact(word: u32, before: u32, after: u32) -> u32 {
    const CAUSE: u32 = 1 << 12;
    const ENABLE: u32 = 1 << 7;
    const FLAG: u32 = 1 << 2;
    let operation = word >> 26 == 0x11 && word >> 25 & 1 != 0;
    // MOV leaves the causes as they are.
    let moves = word & 0x3f == 6;
    if !operation || moves || after & ENABLE != 0 {
        return after;
    }
    after & !(CAUSE | FLAG) | before & FLAG
}

/// What an engine did in one burst.
struct Burst {
    exit: FlatExit,
    /// Instructions retired.
    count: u64,
    /// Time taken, in instructions.
    time: u64,
}

pub(crate) struct Flat {
    engine: Option<Box<dyn FlatEngine>>,
    /// The host wants the reference machine to run the guest.
    held: bool,
    map: Box<[u32]>,
    mapped: Vec<u32>,
    pub(crate) tlb_dirty: bool,
    /// The engine left the instruction at the PC to the reference step, and
    /// it is [`cpu_local`].
    at_local: bool,
    /// Pages whose map entries now refuse loads and stores because deferred
    /// RDP output may depend on them.
    guarded: Vec<(u64, u64)>,
    any_guarded: bool,
    /// Scratch for what DPC_CURRENT reports during a poll.
    current: crate::dp::CurrentView,
    /// The address of the last DPC_CURRENT read and the half tick up to which
    /// it and its passed repeats ran.
    last_read: (u16, u64),
    /// See [`FlatStats::inexact_reads`].
    inexact_missing: bool,
    stats: FlatStats,
}

impl Flat {
    /// Follow the Inexact kept out of FCSR through a reference step of `word`,
    /// which `dropped` one or not.
    pub(super) fn follow_inexact(&mut self, word: u32, dropped: bool) {
        self.stats.inexact_dropped += u64::from(dropped);
        self.inexact_missing |= dropped;
        match word & 0xffe0_ffff {
            // CFC1 and CTC1 of FCSR.
            0x4440_f800 => self.stats.inexact_reads += u64::from(self.inexact_missing),
            0x44c0_f800 => self.inexact_missing = false,
            _ => {}
        }
    }

    fn direct_map(ram_bytes: usize) -> Box<[u32]> {
        let mut map = vec![UNFILLED | NO_READ | NO_WRITE; PAGES].into_boxed_slice();
        for page in 0..0x20000 {
            let physical = page << 12;
            let entry = if physical < ram_bytes {
                physical as u32
            } else {
                NO_READ | NO_WRITE
            };
            map[0x80000 + page] = entry;
            map[0xa0000 + page] = entry;
        }
        map
    }

    fn new(engine: Box<dyn FlatEngine>, ram_bytes: usize) -> Self {
        Self {
            engine: Some(engine),
            held: false,
            map: Self::direct_map(ram_bytes),
            mapped: Vec::new(),
            tlb_dirty: false,
            at_local: false,
            guarded: vec![(0, 0); (ram_bytes / 0x1000).div_ceil(64)],
            any_guarded: false,
            current: crate::dp::CurrentView::default(),
            inexact_missing: false,
            last_read: (0, 0),
            stats: FlatStats::default(),
        }
    }

    /// Forget everything derived from the machine, whose state was replaced.
    /// The engine keeps code it can check again.
    fn reset(&mut self, ram_bytes: usize) {
        self.map = Self::direct_map(ram_bytes);
        self.mapped.clear();
        self.guarded.fill((0, 0));
        self.any_guarded = false;
        if let Some(engine) = &mut self.engine {
            engine.pages_written(&vec![!0; self.guarded.len()]);
        }
    }

    /// Follow the RDRAM pages that deferred RDP output guards. An access
    /// there tests its exact address with [`FlatBurst::clear`].
    fn guard(&mut self, dp: Option<&crate::dp::Dpc>) {
        let deferred = dp.is_some_and(crate::dp::Dpc::output_deferred);
        if !deferred && !self.any_guarded {
            return;
        }
        self.any_guarded = deferred;
        let mut changed = false;
        for (index, held) in self.guarded.iter_mut().enumerate() {
            let wanted = dp.map_or((0, 0), |dp| dp.guarded_page_words(index));
            let mut bits = (held.0 ^ wanted.0) | (held.1 ^ wanted.1);
            *held = wanted;
            changed |= bits != 0;
            while bits != 0 {
                let bit = bits.isolate_lowest_one();
                let page = index * 64 + bits.trailing_zeros() as usize;
                bits ^= bit;
                let entry = (page as u32) << 12
                    | if wanted.0 & bit != 0 {
                        NO_READ | GUARD_READ
                    } else {
                        0
                    }
                    | if wanted.1 & bit != 0 {
                        NO_WRITE | GUARD_WRITE
                    } else {
                        0
                    };
                self.map[0x80000 + page] = entry;
                self.map[0xa0000 + page] = entry;
            }
        }
        if changed {
            self.forget_mapped();
        }
    }

    fn forget_mapped(&mut self) {
        for page in self.mapped.drain(..) {
            self.map[page as usize] = UNFILLED | NO_READ | NO_WRITE;
        }
    }
}

/// The map entry of a page outside KSEG0 and KSEG1.
fn fill(cop0: &Cop0, guarded: &[(u64, u64)], address: u32) -> u32 {
    let ram_bytes = guarded.len() * 64 * 0x1000;
    let address = VirtualAddress(address as i32 as u64);
    let page = |access| match cop0.tlb.translate(address, access) {
        Translation::Mapped(mapped) if (mapped.physical.0 as usize) < ram_bytes => {
            Some(mapped.physical.0 & !0xfff)
        }
        _ => None,
    };
    let guards = |base: u32| {
        let page = (base >> 12) as usize;
        let (read, write) = guarded[page / 64];
        let flags = |pages: u64, flags| {
            if pages >> (page % 64) & 1 != 0 {
                flags
            } else {
                0
            }
        };
        (
            flags(read, NO_READ | GUARD_READ),
            flags(write, NO_WRITE | GUARD_WRITE),
        )
    };
    match (page(Access::Load), page(Access::Store)) {
        (Some(base), Some(_)) => base | guards(base).0 | guards(base).1,
        (Some(base), None) => base | guards(base).0 | NO_WRITE,
        _ => NO_READ | NO_WRITE,
    }
}

impl Machine {
    /// Attach a research CPU engine. It takes over at the first instruction
    /// the guest runs from KSEG0 RDRAM above the exception vectors, or from
    /// RDRAM that the TLB maps.
    ///
    /// # Panics
    ///
    /// Panics if a field of `contract` is out of the range it documents.
    pub fn set_flat_engine(&mut self, engine: Box<dyn FlatEngine>, contract: Contract) {
        assert!(contract.valid(), "{contract:?}");
        let mut flat = Flat::new(engine, self.ram.len());
        flat.inexact_missing = self.flat_mode.may_miss_inexact();
        self.flat = Some(Box::new(flat));
        if !self.flat_mode.engaged {
            self.flat_mode.contract = contract;
        }
    }

    pub fn has_flat_engine(&self) -> bool {
        self.flat.is_some()
    }

    pub fn flat_engine(&mut self) -> Option<(&mut dyn FlatEngine, FlatStats)> {
        let flat = self.flat.as_mut()?;
        Some((flat.engine.as_mut()?.as_mut(), flat.stats))
    }

    /// Choose which machine runs the guest from here on: the reference one
    /// (`held`) or the engine, which does otherwise. The other one takes over
    /// at the next place where it can, with the guest as it stands.
    pub fn hold_flat(&mut self, held: bool) {
        if let Some(flat) = &mut self.flat {
            flat.held = held;
        }
    }

    pub(crate) fn flat_engaged(&self) -> bool {
        self.flat_mode.engaged
    }

    /// The timing contract that the runtime has, or will take over with. A
    /// restore brings the snapshot's. [`Machine::set_flat_engine`] replaces it
    /// unless the runtime already runs the guest.
    pub fn flat_contract(&self) -> Contract {
        self.flat_mode.contract
    }

    /// Give the RDP the contract's drawing time while the runtime runs the
    /// guest, and the reference one otherwise. Due when either changes.
    fn set_drawing_time(&mut self) {
        let percent = self
            .flat_mode
            .engaged
            .then_some(self.flat_mode.contract.drawing_percent);
        if let Some(dp) = &mut self.dp {
            dp.set_drawing_percent(percent);
        }
    }

    /// Restore replaced the machine state.
    /// A snapshot keeps the contract that it was taken under.
    pub(crate) fn flat_restored(&mut self, mode: FlatMode) {
        self.flat_mode = mode;
        self.set_drawing_time();
        if let Some(flat) = self.flat.as_mut() {
            flat.inexact_missing = self.flat_mode.may_miss_inexact();
        }
        if self
            .flat
            .as_ref()
            .is_some_and(|flat| flat.guarded.len() != (self.ram.len() / 0x1000).div_ceil(64))
        {
            self.flat = None;
        }
        if let Some(flat) = &mut self.flat {
            flat.reset(self.ram.len());
        }
    }

    /// Publish dirty data lines to RDRAM and drop both caches.
    fn engage_flat(&mut self) -> bool {
        if self.mi_repeat_active()
            || self.mi_upper_active()
            || self
                .cpu_stall
                .is_none_or(|stall| stall.invalidated_fetch || stall.pending != 0)
            || !self.rdram_map().is_identity(self.ram.len())
        {
            return false;
        }
        self.catch_up_rsp_lead(false);
        self.rsp_lead.close();
        if let Some(cache) = self.dcache.take() {
            for (physical, bytes) in cache.dirty_lines() {
                let start = physical.0 as usize;
                let range = start..start + bytes.len();
                if range.end > self.ram.len() {
                    continue;
                }
                self.ram[range.clone()].copy_from_slice(&bytes);
                crate::hidden_rdram::transfer(self.hidden_rdram.as_mut(), &self.ram, range);
            }
        }
        self.icache = None;
        self.count_flat_change();
        self.finish_sp_dma();
        let now = self.cpu.time.ticks();
        self.flat_mode = FlatMode {
            contract: self.flat_mode.contract,
            engaged: true,
            slice_end: 0,
            rsp_time: 2 * now,
            cpu_carry: 0,
            fetched: vec![0; FETCH_LINES],
            data: vec![0; DATA_LINES],
            position: self.flat_mode.position,
        };
        self.set_drawing_time();
        if let Some(flat) = self.flat.as_mut() {
            flat.stats.engaged_at = Some(now);
        }
        true
    }

    fn count_flat_change(&mut self) {
        let (Some(flat), Some(rsp)) = (self.flat.as_mut(), self.rsp.as_ref()) else {
            return;
        };
        let [changes, running, moving] = &mut flat.stats.changes;
        *changes += 1;
        *running += u64::from(rsp.cpu_clock_active());
        *moving += u64::from(rsp.dma_active());
    }

    /// Give the guest back to the reference machine if the host asks for it
    /// and nothing of an instruction is still to come. The slice is over, and
    /// the RSP and the devices have reached the CPU's time. RDRAM is current,
    /// so the caches start empty, as they do at the first cached access.
    fn release_flat(&mut self) -> bool {
        if !self.flat.as_ref().is_some_and(|flat| flat.held)
            || self.cpu.delay_slot.is_some()
            || self
                .cpu_stall
                .is_none_or(|stall| stall != crate::cpu_stall::CpuStall::default())
            || self
                .rsp
                .as_ref()
                .is_some_and(crate::rsp::Rsp::cpu_clock_tick_pending)
        {
            return false;
        }
        debug_assert!(self.icache.is_none() && self.dcache.is_none());
        self.end_logged_state();
        self.count_flat_change();
        if let Some(rsp) = self.rsp.as_mut() {
            rsp.empty_pipeline();
        }
        if let Some(ri) = self.ri.as_mut() {
            ri.forget_read_rows();
        }
        self.flat_mode = FlatMode {
            contract: self.flat_mode.contract,
            position: self.flat_mode.position,
            ..FlatMode::default()
        };
        self.set_drawing_time();
        self.reschedule_devices();
        self.idle_hint = false;
        let now = self.cpu.time.ticks();
        if let Some(flat) = self.flat.as_mut() {
            flat.at_local = false;
            flat.stats.released_at = Some(now);
        }
        true
    }

    /// Whether the PC is in a page that the TLB maps to RDRAM. Some games run
    /// everything there, their exception handler included.
    fn runs_mapped_ram(&self) -> bool {
        self.cop0.as_ref().is_some_and(|cop0| {
            matches!(
                cop0.tlb.translate(self.cpu.pc, Access::Load),
                Translation::Mapped(mapped) if (mapped.physical.0 as usize) < self.ram.len()
            )
        })
    }

    /// Take over if the PC and machine state allow it here. The reference
    /// loop calls this between instructions until it succeeds.
    pub(super) fn try_engage_flat(&mut self) -> bool {
        let pc = self.cpu.pc.0;
        if !self.awaits_flat()
            || !(0xffff_ffff_8000_0400..0xffff_ffff_8000_0000 + self.ram.len() as u64).contains(&pc)
                && !self.runs_mapped_ram()
            || self.cpu.delay_slot.is_some()
        {
            return false;
        }
        // Dropping the caches writes RDRAM. The loop comes back here once
        // the host has drawn.
        if self
            .dp
            .as_mut()
            .is_some_and(crate::dp::Dpc::publish_deferred)
        {
            return false;
        }
        self.engage_flat()
    }

    /// Whether an engine waits to take over. It does so at a fixed place in
    /// the guest program, which batched instructions could pass.
    pub(super) fn awaits_flat(&self) -> bool {
        self.flat.as_ref().is_some_and(|flat| !flat.held) && !self.flat_mode.engaged
    }

    /// Complete every SP DMA transfer now.
    fn finish_sp_dma(&mut self) {
        if !self.rsp.as_ref().is_some_and(crate::rsp::Rsp::dma_active) {
            return;
        }
        let layout = self.rdram_map();
        let rsp = self.rsp.as_mut().expect("checked");
        rsp.finish_dma(&mut self.ram, self.hidden_rdram.as_mut(), layout);
        if let Some(ri) = self.ri.as_mut() {
            ri.forget_read_rows();
        }
    }

    /// Move guest time to `to` and note a timer match on the way.
    fn pass_flat_time(&mut self, to: u64) {
        let now = self.cpu.time;
        if let Some(cop0) = self.cop0.as_mut() {
            cop0.pass(now, to);
        }
        self.cpu.time = crate::GuestTime::from_ticks(to);
    }

    /// Bring the RSP and then the devices to the CPU's time. Returns false
    /// when the host must first draw what the RSP submitted.
    fn sync_flat(&mut self) -> Result<bool, ExecutionExit> {
        self.run_flat_rsp()?;
        if self.rdp_output_pending() {
            return Ok(false);
        }
        let time = self.cpu.time;
        while self.device_deadlines.next <= time.ticks() {
            self.advance_devices(time);
            if let Some(vi) = self.vi.as_mut() {
                let bytes = self.ram.len();
                while let Some(address) = vi.take_read(time.ticks()) {
                    if (address.0 as usize) < bytes
                        && let Some(ri) = &mut self.ri
                    {
                        ri.video_read(address.0 as usize);
                    }
                }
            }
            self.device_deadlines = self.next_device_deadlines();
        }
        Ok(true)
    }

    fn run_flat_rsp(&mut self) -> Result<(), ExecutionExit> {
        let target = 2 * self.cpu.time.ticks();
        let cost = u64::from(self.flat_mode.contract.rsp_half_ticks);
        loop {
            let Some(rsp) = self.rsp.as_mut().filter(|rsp| rsp.cpu_clock_active()) else {
                self.flat_mode.rsp_time = target;
                return Ok(());
            };
            let words = target.saturating_sub(self.flat_mode.rsp_time) / cost;
            if words == 0 {
                return Ok(());
            }
            let before = auditing().then(|| rsp.clone());
            if let Some(mut view) = rsp.flat_view(words)
                && let Some(flat) = self.flat.as_mut()
                && let Some(engine) = flat.engine.as_mut()
            {
                engine.rsp(&mut view);
                #[cfg(feature = "native-rsp")]
                for program in engine.learned_rsp() {
                    self.rsp_blocks.expect_program(program);
                }
                let (pc, resume, taken) = (view.pc, view.resume, view.taken);
                let ran = words - view.left;
                rsp.set_flat_position(pc, resume, taken);
                if let Some(mut other) = before {
                    audit_rsp(&mut other, rsp, ran);
                }
                self.flat_mode.rsp_time += ran * cost;
                flat.stats.rsp_runs += 1;
                flat.stats.rsp_words += ran;
                if ran == words {
                    return Ok(());
                }
            }
            let read = self
                .rsp
                .as_ref()
                .and_then(crate::rsp::Rsp::flat_current_read);
            let read_at = self.flat_mode.rsp_time;
            let now = crate::GuestTime::from_ticks(read_at / 2);
            if self
                .rsp
                .as_ref()
                .is_some_and(crate::rsp::Rsp::next_moves_dpc)
                && let Some(dp) = self.dp.as_mut()
            {
                dp.advance(now);
            }
            let (rsp, mut dpc) = self.rsp_with_dpc_at(now).expect("checked");
            if let Err(exit) = rsp.flat_step(&mut dpc) {
                return match self.rsp_exit(exit) {
                    ExecutionExit::RdpOutputPending => Ok(()),
                    exit => Err(exit),
                };
            }
            self.flat_mode.rsp_time += cost;
            if let Some(flat) = self.flat.as_mut() {
                flat.stats.rsp_steps += 1;
            }
            self.finish_sp_dma();
            if self.rdp_output_pending() {
                return Ok(());
            }
            if let Some(read) = read {
                self.pass_steady_polls(read, read_at, target, cost);
            }
        }
    }

    /// After the DPC_CURRENT `read` ran at half tick `read_at`, pass the
    /// whole idle laps after it that end by `target` and read the same value.
    /// Only a DPC write changes what CURRENT will report, and a lap makes
    /// none, so the view taken now is what each passed read would have seen.
    ///
    /// Each passed read would also have advanced the RDP to its own tick,
    /// which retires arrived commands and raises the interrupt of a due
    /// Sync Full. Nothing sees that earlier than it sees the next advance:
    /// a lap reads no other device register, and such a command is a
    /// device deadline, so the devices advance to the CPU's time before
    /// the CPU runs on. Digests and snapshots take the RDP at that time.
    fn pass_steady_polls(&mut self, read: (u16, u32), read_at: u64, target: u64, cost: u64) {
        let (Some(rsp), Some(dp), Some(flat)) =
            (self.rsp.as_mut(), self.dp.as_ref(), self.flat.as_mut())
        else {
            return;
        };
        if !flat
            .engine
            .as_ref()
            .is_some_and(|engine| engine.pass_polls())
        {
            return;
        }
        // Graphics code reads CURRENT once for each output it writes and
        // rarely waits, so look for a lap only when the read has come back
        // as soon as a lap would.
        let (address, ran) = std::mem::replace(&mut flat.last_read, (read.0, read_at));
        let longest = crate::rsp::Rsp::LONGEST_IDLE_LAP * cost;
        if address != read.0 || read_at.wrapping_sub(ran) > longest {
            return;
        }
        let current = &mut flat.current;
        let (pass, laps) = rsp.flat_poll_pass(read, read_at, target, cost, || {
            dp.current_view(current, u64::MAX);
            current
        });
        self.flat_mode.rsp_time += pass;
        flat.last_read.1 += pass;
        flat.stats.rsp_poll_laps += laps;
    }

    /// The next device edge that the CPU could observe through an interrupt
    /// or memory: every one but video reads and audio samples.
    fn next_flat_edge(&mut self) -> u64 {
        [
            self.dp.as_ref().and_then(crate::dp::Dpc::next_due),
            self.cartridge_si.as_ref().and_then(Si::next_due),
            self.cartridge_ai.as_mut().and_then(Ai::buffer_end),
            self.pi
                .as_ref()
                .and_then(|pi| pi.next_due(self.cartridge_save.as_ref())),
            self.disk_drive
                .as_ref()
                .and_then(crate::disk_drive::DiskDrive::next_due),
            self.vi.as_ref().map(crate::vi::Vi::next_line_tick),
        ]
        .into_iter()
        .flatten()
        .min()
        .unwrap_or(u64::MAX)
    }

    /// Execute a request under the coarse contract. Returns the exit and the
    /// retired instructions. Without an exit, the reference machine goes on
    /// with the request.
    pub(super) fn run_flat(
        &mut self,
        request: &RunRequest,
        mut retired: u64,
        use_engine: bool,
    ) -> (Option<ExecutionExit>, u64) {
        let within_slice = RunRequest {
            event_at: None,
            ..*request
        };
        self.start_bus_log();
        let exit = loop {
            if self.rdp_output_pending() {
                break ExecutionExit::RdpOutputPending;
            }
            let ended = self.cpu.time.ticks() >= self.flat_mode.slice_end;
            if ended {
                match self.sync_flat() {
                    Ok(true) => {}
                    Ok(false) => continue,
                    Err(exit) => break exit,
                }
                // The devices are now past the event, so report it before
                // anything else can end the request.
                if let Some(at) = request.event_at
                    && at <= self.cpu.time
                {
                    break ExecutionExit::EventDue { at };
                }
                if self.rdp_output_pending() {
                    continue;
                }
            }
            // An event inside a slice waits for its end, which alone is the
            // same for every host.
            if let Some(exit) = within_slice.boundary(&self.cpu, retired) {
                break exit;
            }
            if ended {
                if let Some(exit) = self.sample_flat_events() {
                    break exit;
                }
                if self.release_flat() {
                    return (None, retired);
                }
                let now = self.cpu.time;
                let timer = self
                    .cop0
                    .as_ref()
                    .map_or(u64::MAX, |cop0| cop0.next_timer_tick(now));
                self.flat_mode.slice_end = self
                    .next_flat_edge()
                    .min(timer)
                    .min(now.ticks() + u64::from(self.flat_mode.contract.slice))
                    .max(now.ticks() + 1);
                if let Some(flat) = self.flat.as_mut() {
                    flat.stats.slices += 1;
                }
            }
            if use_engine
                && let Some(count) = if auditing() {
                    self.audited_burst(request, retired)
                } else {
                    self.burst_flat(request, retired)
                }
            {
                retired += count;
                continue;
            }
            let local = use_engine
                && self
                    .flat
                    .as_mut()
                    .is_some_and(|flat| std::mem::take(&mut flat.at_local));
            if !local {
                match self.sync_flat() {
                    Ok(true) => {}
                    Ok(false) => continue,
                    Err(exit) => break exit,
                }
                // An interrupt raised on the way was there before this step.
                // The step must not run first: a guest that starts an RSP
                // task clears what the last one left for the handler.
                if let Some(exit) = self.sample_flat_events() {
                    self.flat_mode.slice_end = 0;
                    break exit;
                }
            }
            let stepped = self.step_flat();
            let goes_on = local
                && stepped.is_ok()
                && !self
                    .cop0
                    .as_ref()
                    .is_some_and(|cop0| cop0.interrupt_ready(self.rcp_interrupt_requested()));
            if !goes_on && !matches!(stepped, Err(ExecutionExit::RdpOutputPending)) {
                // A refused step runs again after the host has drawn. Until
                // then its slice goes on, so that no interrupt comes first.
                self.flat_mode.slice_end = 0;
            }
            match stepped {
                Ok(Step::Waiting) => {}
                Ok(Step::Retired { .. }) => retired += 1,
                Err(exit) => {
                    if exit != ExecutionExit::RdpOutputPending {
                        self.pay_flat_stall();
                    }
                    break exit;
                }
            }
            if self.rdp_output_pending()
                && let Some(cop0) = self.cop0.as_mut()
            {
                // The rest of this tick waits for the host, but the owed
                // time below would pass over a timer match on it.
                cop0.advance(self.cpu.time, false);
            }
            self.finish_sp_dma();
            self.pay_flat_stall();
        };
        (Some(exit), retired)
    }

    /// The core's own step of the instruction at the PC, with an exception
    /// that it takes.
    fn step_flat(&mut self) -> Result<Step, ExecutionExit> {
        let pc = self.cpu.pc.0;
        let word = self.count_flat_step(pc);
        self.begin_logged_step();
        let stepped = self.step::<false, false>(None).map_err(|exit| {
            if let ExecutionExit::AddressError { address, access } = exit
                && let Some(cop0) = self.cop0.as_mut()
            {
                cop0.enter_address_error(&self.cpu, address, access);
                self.cpu.pc = cop0.general_vector();
                self.flush_cpu_pipeline();
                return ExecutionExit::AddressErrorDelivered { address, access };
            }
            exit
        });
        self.end_logged_step(!matches!(stepped, Err(ExecutionExit::RdpOutputPending)));
        let position = &mut self.flat_mode.position;
        match stepped {
            Ok(Step::Retired { .. }) => {
                position.retired += 1;
                if let Some(engine) = self.flat.as_mut().and_then(|flat| flat.engine.as_mut()) {
                    engine.stepped(pc, word);
                }
            }
            Err(exit) if delivered(exit) => position.faults += 1,
            _ => {}
        }
        stepped
    }

    /// Pass the time that a reference step owes, at once.
    fn pay_flat_stall(&mut self) {
        let owed = self
            .cpu_stall
            .as_mut()
            .map_or(0, |stall| std::mem::take(&mut stall.pending));
        if owed != 0 {
            self.pass_flat_time(self.cpu.time.ticks() + u64::from(owed));
        }
    }

    /// Deliver a postponed watch or an interrupt, between slices or before a
    /// step that brings the devices to the CPU's time.
    fn sample_flat_events(&mut self) -> Option<ExecutionExit> {
        let displaced = self.displaced_slot();
        let deferred = self.cpu_stall.is_some_and(|stall| stall.interrupt_delay);
        let requested = self.rcp_interrupt_requested();
        let cop0 = self.cop0.as_mut()?;
        if cop0.tlb_shut_down() {
            return Some(ExecutionExit::TlbShutdown);
        }
        if !cop0.exception_level() && !displaced && cop0.watch_pending.is_some() {
            self.log_event(&bus::Entry::Watch);
            return self.enter_flat_watch();
        }
        if !deferred && !displaced && cop0.interrupt_ready(requested) {
            let lines = cop0.cause(requested) & bus::LINES;
            self.log_event(&bus::Entry::Interrupt { lines });
            self.enter_flat_interrupt();
            return Some(ExecutionExit::InterruptDelivered);
        }
        None
    }

    /// Take the watch exception that waited for the end of a slice, if any.
    fn enter_flat_watch(&mut self) -> Option<ExecutionExit> {
        let cop0 = self.cop0.as_mut()?;
        let watch = cop0.watch_pending.take()?;
        cop0.enter_general_exception(&self.cpu, 23);
        self.cpu.pc = cop0.general_vector();
        self.flush_cpu_pipeline();
        Some(ExecutionExit::WatchpointDelivered {
            address: watch.address,
            access: if watch.store {
                Access::Store
            } else {
                Access::Load
            },
        })
    }

    fn enter_flat_interrupt(&mut self) {
        let cop0 = self.cop0.as_mut().expect("the full console profile");
        cop0.set_coprocessor_error(0);
        cop0.enter_general_exception(&self.cpu, 0);
        self.cpu.pc = cop0.general_vector();
        self.flush_cpu_pipeline();
    }

    /// Run one instruction, or a branch with its slot, on the engine. Then run
    /// the same on the core's own step from the same state and compare. The
    /// machine goes on with what the engine did.
    fn audited_burst(&mut self, request: &RunRequest, retired: u64) -> Option<u64> {
        let one = RunRequest {
            instruction_budget: request.instruction_budget.min(retired + 1),
            ..*request
        };
        let state = |m: &Self| (m.cpu, m.hi_lo, m.cop0, m.cop1, m.cpu_stall);
        let before = state(self);
        let pc = self.cpu.pc.0;
        let words = [pc, pc.wrapping_add(4)].map(|pc| self.flat_word(pc).unwrap_or(0));
        // The bytes around each address that the two words can reach.
        let near = words.map(|word| {
            if word >> 29 < 4 {
                return None;
            }
            let base = self.cpu.gpr[(word >> 21 & 31) as usize];
            let address = base.wrapping_add(word as i16 as u64);
            let entry = self.flat.as_ref()?.map[(address as u32 >> 12) as usize];
            let at = (entry & !0xfff | address as u32 & 0xff0) as usize;
            (entry & UNFILLED == 0 && at + 16 <= self.ram.len()).then_some(at)
        });
        let bytes = |m: &Self| {
            near.map(|at| at.map(|at| *m.ram[at..].first_chunk::<16>().expect("checked")))
        };
        let memory = bytes(self);
        let ran = |m: &Self| {
            m.flat
                .as_ref()
                .map_or(0, |flat| flat.stats.burst_instructions)
        };
        let start = ran(self);
        let result = self.burst_flat(&one, retired);
        let count = ran(self) - start;
        if count == 0 || self.rdp_output_pending() {
            return result;
        }
        // A first store has no filled map entry yet, so it is not compared.
        let after = state(self);
        let stored = bytes(self);
        let put = |m: &mut Self, state: &(_, _, _, _, _), memory: &[Option<[u8; 16]>; 2]| {
            (m.cpu, m.hi_lo, m.cop0, m.cop1, m.cpu_stall) = *state;
            for (at, bytes) in near.iter().zip(memory) {
                if let (Some(at), Some(bytes)) = (at, bytes) {
                    m.ram[*at..at + 16].copy_from_slice(bytes);
                }
            }
        };
        put(self, &before, &memory);
        let missed = [0, 1]
            .iter()
            .zip(words)
            .any(|(i, word)| *i < count && word >> 29 >= 4 && near[*i as usize].is_none());
        let mut refused = false;
        for _ in 0..count {
            refused |= !matches!(self.step::<false, false>(None), Ok(Step::Retired { .. }));
        }
        let mut own = state(self);
        let mut engine = after;
        // The engine does not keep the Inexact flags.
        const INEXACT: u32 = 1 << 12 | 1 << 2;
        let same = !refused
            && own.0.gpr == engine.0.gpr
            && own.0.pc == engine.0.pc
            && own.0.delay_slot.map(|slot| slot.resume_pc.0)
                == engine.0.delay_slot.map(|slot| slot.resume_pc.0)
            && (own.1.hi, own.1.lo) == (engine.1.hi, engine.1.lo)
            && own.3.registers_and_fcsr().0 == engine.3.registers_and_fcsr().0
            && (*own.3.registers_and_fcsr().1 ^ *engine.3.registers_and_fcsr().1) & !INEXACT == 0
            && bytes(self) == stored;
        audited(|audit| {
            audit.cpu_instructions += count;
            if missed {
                audit.left_out += 1;
            } else if !same {
                audit.found(format!(
                    "cpu {pc:x} {:08x} {:08x} refused {refused}",
                    words[0], words[1]
                ));
            }
        });
        put(self, &after, &stored);
        result
    }

    /// Give the engine `left` instructions of time at the PC, or a `single`
    /// instruction. Returns `None` if the machine is in a state that only
    /// reference steps handle.
    fn enter_engine(&mut self, left: i64, single: bool) -> Option<Burst> {
        let pc = self.cpu.pc.0;
        self.flat.as_ref()?;
        let displaced = self.displaced_slot();
        let cop0 = self.cop0.as_ref()?;
        let stall = self.cpu_stall.as_mut()?;
        if stall.count_writeback.is_some()
            || stall.invalidated_fetch
            || stall.interrupt_delay
            || displaced
            || cop0.address_mode().0 != OperatingMode::Kernel
            || cop0.error_level()
            || cop0.watch_lo & 3 != 0
            || cop0.watch_pending.is_some()
            || self.mi_repeat_active()
            || self.mi_upper_active()
            || !self.rdram_map().is_identity(self.ram.len())
        {
            return None;
        }
        self.log_device_writes();
        let mut flat = self.flat.take().expect("checked");
        if std::mem::take(&mut flat.tlb_dirty) {
            flat.forget_mapped();
        }
        flat.guard(self.dp.as_ref());
        let mut engine = flat.engine.take().expect("no nested burst");
        let cop0 = self.cop0.as_ref().expect("checked");
        let hidden = self
            .hidden_rdram
            .as_mut()
            .expect("the full console profile");
        if let Some(pages) = hidden.other_writes() {
            engine.pages_written(pages);
            hidden.clear_other_writes();
        }
        let (hidden, written) = hidden.values_and_pages();
        let (fpr, fcsr) = self.cop1.registers_and_fcsr();
        let cop1 = cop0.cop1_usable();
        let guarded = &flat.guarded;
        let dp = self.dp.as_ref();
        let mapped = &mut flat.mapped;
        let mut observe = self
            .code_observer
            .as_mut()
            .and_then(|observer| observer.retire.as_deref_mut())
            .map(|retire| move |pc, word, call| retire.retired(pc, word, call));
        let mut burst = FlatBurst {
            gpr: &mut self.cpu.gpr,
            fpr,
            hi: &mut self.hi_lo.hi,
            lo: &mut self.hi_lo.lo,
            ram: &mut self.ram,
            hidden,
            written,
            map: &mut flat.map,
            fill: &mut |address| {
                mapped.push(address >> 12);
                fill(cop0, guarded, address)
            },
            clear: &|physical, bytes, store| {
                let start = physical as usize;
                let access = if store {
                    crate::rdp_footprint::Access::Write
                } else {
                    crate::rdp_footprint::Access::Read
                };
                !dp.is_some_and(|dp| dp.output_blocks(&(start..start + bytes), access))
            },
            pc,
            slot: self
                .cpu
                .delay_slot
                .map(|slot| (slot.branch_pc.0, slot.resume_pc.0)),
            left,
            fetched: self
                .flat_mode
                .fetched
                .as_mut_slice()
                .try_into()
                .expect("engaged"),
            fill_instructions: self.flat_mode.contract.fill_instructions,
            fills: 0,
            data: self
                .flat_mode
                .data
                .as_mut_slice()
                .try_into()
                .expect("engaged"),
            data_fill_instructions: self.flat_mode.contract.data_fill_instructions,
            data_fills: 0,
            stalls: 0,
            inexact_missing: flat.inexact_missing,
            inexact_reads: 0,
            cop1,
            fast_fp: cop1 && *fcsr & (3 | 1 << 7) == 0,
            full_fpr: cop0.full_fpr_width(),
            fcsr,
            single,
            observe: observe
                .as_mut()
                .map(|observe| observe as &mut dyn FnMut(u32, u32, Option<u32>)),
        };
        let exit = engine.burst(&mut burst);
        let (fills, data_fills, stalls) = (burst.fills, burst.data_fills, burst.stalls);
        // Fills and waits take time, but only instructions count as retired.
        let time = (left - burst.left).cast_unsigned();
        let count = time
            - fills * u64::from(burst.fill_instructions)
            - data_fills * u64::from(burst.data_fill_instructions)
            - stalls;
        self.cpu.pc = VirtualAddress(burst.pc);
        self.cpu.delay_slot = burst.slot.map(|(branch, resume)| DelaySlot {
            branch_pc: VirtualAddress(branch),
            resume_pc: VirtualAddress(resume),
        });
        flat.stats.inexact_reads += burst.inexact_reads;
        flat.stats.bursts += 1;
        flat.stats.burst_instructions += count;
        flat.stats.fills += fills;
        flat.stats.data_fills += data_fills;
        flat.stats.stalls += stalls;
        flat.engine = Some(engine);
        self.flat = Some(flat);
        if count != 0 {
            self.cop0.as_mut().expect("checked").tlb.advance_by(count);
            self.cpu_stall.as_mut().expect("checked").cop1_result = None;
            self.flat_mode.position.retired += count;
        }
        Some(Burst { exit, count, time })
    }

    /// Run the engine toward the slice's end. Returns how much of the
    /// request's budget that used: the retired instructions, or the ticks
    /// that the CPU waited. Or `None` when the word at the PC needs a reference step.
    fn burst_flat(&mut self, request: &RunRequest, retired: u64) -> Option<u64> {
        let now = self.cpu.time.ticks();
        let cost = u64::from(self.flat_mode.contract.cpu_quarter_ticks);
        let slice =
            (4 * (self.flat_mode.slice_end - now) - self.flat_mode.cpu_carry).div_ceil(cost);
        // A burst can end one instruction late, after a delay slot.
        let budget = request.instruction_budget - retired;
        let left = if request.stop_at.is_some() {
            1
        } else {
            slice.min(budget).cast_signed()
        };
        let Burst { exit, count, time } = self.enter_engine(left, false)?;
        if count != 0 {
            let quarters = self.flat_mode.cpu_carry + time * cost;
            self.flat_mode.cpu_carry = quarters % 4;
            self.pass_flat_time(now + quarters / 4);
        }
        match exit {
            FlatExit::Publish { physical, store } => {
                let start = physical as usize & !7;
                let access = if store { Access::Store } else { Access::Load };
                // Deferred output becomes pending. The loop then asks the
                // host to draw it and comes back here.
                let waits = self.publish_before_access(&(start..start + 8), access);
                debug_assert!(waits.is_err() && self.rdp_output_pending());
                if self.cpu.delay_slot.is_some() {
                    // Without deferral the slot runs with its branch, even
                    // where the branch was the slice's last instruction.
                    self.flat_mode.slice_end =
                        self.flat_mode.slice_end.max(self.cpu.time.ticks() + 1);
                }
                Some(count)
            }
            FlatExit::Idle if count == 0 => {
                // Nothing the CPU does can change what it waits for.
                let end = if self
                    .rsp
                    .as_ref()
                    .is_some_and(crate::rsp::Rsp::cpu_clock_active)
                {
                    self.flat_mode.slice_end
                } else {
                    let time = self.cpu.time;
                    let timer = self.cop0.as_ref().expect("checked").next_timer_tick(time);
                    let end = self.next_flat_edge().min(timer);
                    if end == u64::MAX {
                        self.flat_mode.slice_end
                    } else {
                        end.max(self.flat_mode.slice_end)
                    }
                };
                let end = request
                    .event_at
                    .map_or(end, |at| end.min(at.ticks()))
                    .max(self.flat_mode.slice_end)
                    .max(now + 1);
                self.flat.as_mut().expect("restored").stats.idle_ticks += end - now;
                // The retirements passed, at an instruction a tick. The
                // request is charged the same number.
                self.observe_idle_skip(self.cpu.pc.0, (end - now).min(budget));
                self.pass_flat_time(end);
                // Waiting uses up the request as it does in the reference
                // loop, at an instruction a tick, or a request for a field
                // would not end while the video output is off.
                Some((end - now).min(budget))
            }
            FlatExit::Step if count == 0 => {
                let local = self
                    .flat_word(self.cpu.pc.0)
                    .is_some_and(|word| cpu_local(word, &self.cpu.gpr));
                self.flat.as_mut().expect("restored").at_local = local;
                None
            }
            _ => Some(count),
        }
    }

    /// The instruction at an address that the engine has just looked at.
    /// Deferred RDP output does not matter, since the engine had it drawn.
    fn flat_word(&self, pc: u64) -> Option<u32> {
        let entry = self.flat.as_ref()?.map[(pc as u32 >> 12) as usize];
        if pc as i32 as i64 as u64 != pc
            || pc & 3 != 0
            || entry & UNFILLED != 0
            || entry & (NO_READ | GUARD_READ) == NO_READ
        {
            return None;
        }
        let at = (entry & !0xfff | pc as u32 & 0xfff) as usize;
        let bytes = self.ram.get(at..)?.first_chunk::<4>()?;
        Some(u32::from_be_bytes(*bytes))
    }

    /// Returns the word at `pc`, or 0 if it is not in RDRAM.
    fn count_flat_step(&mut self, pc: u64) -> u32 {
        let word = self.flat_word(pc).unwrap_or(0);
        if let Some(flat) = self.flat.as_mut() {
            flat.stats.steps += 1;
            flat.stats.step_opcodes[(word >> 26) as usize] += 1;
        }
        word
    }
}

/// What DPC_CURRENT reports over time, for [`RspProbe::run_polling`].
pub struct CurrentProbe(crate::dp::CurrentView);

impl CurrentProbe {
    /// `shown` until the first of the transfers `(tick, first address,
    /// doublewords)`, which are in order. A transfer's doublewords arrive two
    /// ticks apart from its tick, and CURRENT follows the last arrival.
    pub fn new(shown: u32, transfers: &[(u64, u32, u32)]) -> Self {
        Self(crate::dp::CurrentView::of(shown, transfers))
    }
}

/// A bare running RSP, for comparing an engine with the core's own words.
#[derive(Clone)]
pub struct RspProbe(crate::rsp::Rsp);

impl RspProbe {
    pub fn new(memory: &[u8; 0x2000]) -> Self {
        let mut rsp = crate::rsp::Rsp::default();
        for (index, word) in memory.as_chunks::<4>().0.iter().enumerate() {
            let address = crate::PhysicalAddress(0x0400_0000 + 4 * index as u32);
            rsp.write_local_word(address, u32::from_be_bytes(*word));
        }
        rsp.write_reg(crate::rsp::Rsp::SP_STATUS, 1);
        Self(rsp)
    }

    pub fn view(&mut self, words: u64) -> FlatRsp<'_> {
        self.0.flat_view(words).expect("not in single-step")
    }

    pub fn set_position(&mut self, pc: u16, resume: Option<u16>, taken: bool) {
        self.0.set_flat_position(pc, resume, taken);
    }

    /// Run to `target` half ticks from `time` with every word taking the
    /// core's step at `cost` half ticks, as the machine does for words that
    /// an engine refuses. Reads of DPC_CURRENT see `current`. With `pass`,
    /// steady poll laps pass as they do in the machine. Returns the time
    /// reached and the laps passed.
    pub fn run_polling(
        &mut self,
        current: &CurrentProbe,
        time: u64,
        target: u64,
        cost: u64,
        pass: bool,
    ) -> (u64, u64) {
        self.0
            .flat_run_polling(&current.0, time, target, cost, pass)
    }

    /// Run one word as the core does. Returns false when it is refused.
    pub fn step(&mut self) -> bool {
        self.0.flat_step(&mut RefuseDpc).is_ok()
    }

    pub fn digest(&self) -> [u8; 32] {
        use sha2::Digest;
        let mut hash = sha2::Sha256::new();
        self.0.hash_state(&mut hash);
        hash.finalize().into()
    }
}

/// A bare CPU over RDRAM, for comparing an engine with [`Machine::run`].
#[derive(Clone, Debug, PartialEq)]
pub struct FlatProbe {
    pub gpr: [u64; 32],
    pub fpr: [u64; 32],
    pub hi: u64,
    pub lo: u64,
    pub fcsr: u32,
    pub pc: u64,
    pub slot: Option<(u64, u64)>,
    pub ram: Vec<u8>,
}

impl FlatProbe {
    /// Run `instructions` with the reference CPU under the given COP0 Status.
    pub fn run_reference(&mut self, status: u32, instructions: u64) -> crate::RunReport {
        let mut machine = Machine::with_ram(VirtualAddress(self.pc), 0);
        machine.ram = std::mem::take(&mut self.ram).into_boxed_slice();
        machine.cop0 = Some(Cop0 {
            status,
            ..Cop0::default()
        });
        machine.cpu.gpr = self.gpr;
        machine.cpu.delay_slot = self.slot.map(|(branch, resume)| DelaySlot {
            branch_pc: VirtualAddress(branch),
            resume_pc: VirtualAddress(resume),
        });
        machine.hi_lo.hi = self.hi;
        machine.hi_lo.lo = self.lo;
        let (fpr, fcsr) = machine.cop1.registers_and_fcsr();
        (*fpr, *fcsr) = (self.fpr, self.fcsr);
        let report = machine.run(RunRequest {
            stop_at: None,
            instruction_budget: instructions,
            event_at: None,
        });
        self.ram = vec![0; machine.ram.len()];
        machine.read_rdram_for_host(&mut self.ram);
        self.gpr = machine.cpu.gpr;
        (self.hi, self.lo) = (machine.hi_lo.hi, machine.hi_lo.lo);
        let (fpr, fcsr) = machine.cop1.registers_and_fcsr();
        (self.fpr, self.fcsr) = (*fpr, *fcsr);
        self.pc = machine.cpu.pc.0;
        self.slot = machine
            .cpu
            .delay_slot
            .map(|slot| (slot.branch_pc.0, slot.resume_pc.0));
        report
    }
}
