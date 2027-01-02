// SPDX-License-Identifier: GPL-3.0-or-later

//! A diagnostic on a real cartridge machine. Compiled only in the research
//! copy of reference::fast. Use that copy's takeover, scheduling, reference
//! steps and device handling. CPU bursts use C and optional prepared
//! functions. Local RSP words can use C and prepared regions.

use super::burst::{Burst, End, GUARD_READ, GUARD_WRITE, NO_READ, NO_WRITE, UNFILLED};
use super::{Engine, LINE_FILL, PageMap};
use crate::fallback::{Capture, FallbackSampler};
use crate::reference::{InstructionFlow, Step};
use crate::tlb::Translation;
use crate::{BusIdentity, FallbackRecord};
use crate::{
    ControllerState, CpuObservation, DebugRegisters, ExecutionExit, GuestTime, Machine,
    PhysicalAddress, RdpCapture, RdpCompletion, RdpCompletionError, RdpStateRecord, RunReport,
    RunRequest, Snapshot, SnapshotError, VirtualAddress,
};
use pinch64_hybrid::{
    Access, Exit, Interpreter, Interrupts, Page, compile::Prepared as CpuFunctions, rsp::Prepared,
};
use std::io::{self, Write};
use std::sync::Arc;

/// CPU position since takeover, for ordering bus events within one run.
/// A faulting instruction does not retire. Successive exceptions at the
/// same retirement count must remain distinguishable. Guest time can also
/// advance with neither counter changing.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Position {
    /// Instructions retired in bursts and by reference steps.
    pub retired: u64,
    /// Synchronous instruction exceptions, including fetch faults.
    pub faults: u64,
}

// The scheduler may skip the burst entirely, or synchronize devices after
// a refusal. Check the live code here, before a store can replace itself.
// Fast has no I-cache. Only consider direct RDRAM, without MI overrides,
// and never lift the read guard on any page of the part.
fn inside_function(m: &Machine) -> bool {
    let Some(cpu) = m.fast_map.as_ref().and_then(|map| map.research.as_ref()) else {
        return false;
    };
    let translate = |address: u32| {
        let address = VirtualAddress(address as i32 as u64);
        // With ERL set, KUSEG does not go through the TLB.
        let cop0 = m.cop0.as_ref().filter(|cop0| !cop0.error_level())?;
        match cop0.tlb.translate(address, crate::Access::Load) {
            Translation::Mapped(mapping) => Some(mapping.physical.0),
            _ => None,
        }
    };
    let mut guarded = [(0, 0); 32]; // For the most RDRAM, 8 MiB.
    if let Some(dp) = &m.dp {
        dp.guarded_pages(&mut guarded);
    }
    let readable = |page: usize| {
        m.rdram_map().is_identity(m.ram.len())
            && !m.mi_repeat_active()
            && !m.mi_upper_active()
            && guarded[page / 64].0 & (1 << (page % 64)) == 0
    };
    cpu.interpreter
        .covers_step(m.cpu.pc.0, &m.ram, translate, readable)
}

// These four words are never CPU-local. The scheduler has synchronized
// devices and sampled interrupts. Recheck the live word, run only that
// word, and leave DMA, stall payment and the slice end to run_fast.
fn compiled_merge(m: &mut Machine) -> bool {
    if m.replay.is_some()
        || m.cpu.delay_slot.is_some()
        || !m.can_burst()
        || m.rdp_output_deferred()
        || m.cpu.time.checked_next().is_none()
    {
        return false;
    }
    let map = m.fast_map.as_mut().unwrap();
    map.update(m.dp.as_mut());
    let Some(word) = map.word(&m.ram, m.cpu.pc.0) else {
        return false;
    };
    if !matches!(word >> 26, 0x1a | 0x1b | 0x2c | 0x2d) {
        return false;
    }
    let now = m.cpu.time.ticks();
    map.research.as_mut().unwrap().merge = Some([0; 2]);
    let request = RunRequest {
        instruction_budget: 1,
        stop_at: None,
        event_at: None,
    };
    let progress = m.burst_fast(&request, 0);
    let cpu = m.fast_map.as_mut().unwrap().research.as_mut().unwrap();
    let [at, n] = cpu.merge.take().unwrap();
    if !matches!(progress, super::Progress::Used(1)) {
        return false;
    }
    let wait = if n == 0 {
        crate::cpu_stall::UNCACHED_ACCESS + m.store_buffer.read_wait(now)
    } else {
        m.fast
            .as_mut()
            .unwrap()
            .show_unwritten(at as usize..(at + n) as usize);
        m.store_buffer.post(now, n as usize)
    };
    cpu.stats.stalls += u64::from(wait);
    m.cpu_stall.as_mut().unwrap().pending = wait;
    true
}

// Count here, before the scheduler folds different exits together. A
// watch delivered by this step faults. One postponed under EXL and later
// sampled between steps does not. A drawing retry may never reach execute.
pub(super) fn step(m: &mut Machine) -> Result<Step, ExecutionExit> {
    let inside = inside_function(m);
    if inside && compiled_merge(m) {
        return Ok(Step::Retired { used_ir: false });
    }
    let before = m.begin_bus_step();
    let result = m.step::<false, false>(None);
    if let Some(cpu) = m.fast_map.as_mut().and_then(|map| map.research.as_mut()) {
        if let Some(capture) = &mut cpu.fallback {
            capture.step(inside, matches!(result, Ok(Step::Retired { .. })));
        }
        let position = &mut m.fast.as_mut().expect("active scheduler").position;
        match result {
            Ok(Step::Retired { .. }) => {
                position.retired += 1;
                if inside {
                    cpu.share.stepped_inside += 1;
                } else {
                    cpu.share.stepped_outside += 1;
                }
            }
            // The cartridge always has COP0. The scheduler vectors a
            // pending address error immediately on return.
            Err(
                ExecutionExit::AddressError { .. }
                | ExecutionExit::AddressErrorDelivered { .. }
                | ExecutionExit::WatchpointDelivered { .. }
                | ExecutionExit::ArithmeticOverflowDelivered
                | ExecutionExit::Cop0UnusableDelivered
                | ExecutionExit::Cop1UnusableDelivered
                | ExecutionExit::Cop2UnusableDelivered
                | ExecutionExit::FloatingPointExceptionDelivered
                | ExecutionExit::SoftwareExceptionDelivered { .. }
                | ExecutionExit::ReservedInstructionDelivered { .. }
                | ExecutionExit::TlbFaultDelivered { .. },
            ) => position.faults += 1,
            // Keep this exhaustive so a new exception needs a decision.
            Ok(Step::Waiting)
            | Err(
                ExecutionExit::RdpOutputPending
                | ExecutionExit::UnsupportedAddress { .. }
                | ExecutionExit::UnsupportedInstruction { .. }
                | ExecutionExit::RspUnsupportedInstruction { .. }
                | ExecutionExit::TlbShutdown
                | ExecutionExit::InterruptDelivered
                | ExecutionExit::EventDue { .. }
                | ExecutionExit::ReachedPc
                | ExecutionExit::BudgetExhausted
                | ExecutionExit::RetirementExhausted
                | ExecutionExit::UnknownTarget
                | ExecutionExit::RejectedAssumption,
            ) => {}
        }
    }
    m.bus_step_finished(before);
    result
}

/// Retirements since takeover. The four paths partition the position.
/// A step is inside only when its PC belongs to a matching function part.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, serde::Serialize)]
pub struct CpuShare {
    pub compiled: u64,
    pub interpreted: u64,
    pub stepped_inside: u64,
    pub stepped_outside: u64,
    /// Subset of `compiled` checked one instruction at a time.
    pub by_word: u64,
}

/// Host observations of CPU bursts, including prepared code. Fills and waits take
/// guest time but do not retire instructions. A step request may also
/// stop the machine without retiring anything.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct InterpreterStats {
    pub first_pc: Option<VirtualAddress>,
    pub retired: u64,
    pub fills: u64,
    pub data_fills: u64,
    pub stalls: u64,
    /// CFC1 reads by C after a known reference omission or an active
    /// restore (which may have omitted Inexact), until CTC1.
    pub inexact_reads: u64,
}

pub(super) struct Cpu {
    interpreter: Interpreter,
    merge: Option<[u32; 2]>,
    stats: InterpreterStats,
    share: CpuShare,
    fallback: Option<Box<Capture>>,
    inexact_missing: bool,
    rsp: Option<RspHost>,
}

// A host choice, outside guest state. A fresh attachment after reset or
// restore starts cold even if the saved IMEM matches the current image.
#[derive(Default)]
struct RspHost {
    code: Option<Box<Prepared>>,
    interpreted: u64,
    region_words: u64,
}

// None selects the original Rust path. Some(0) leaves the next word for
// the scheduler's reference step, including any device effects.
pub(super) fn rsp_words(
    map: Option<&mut PageMap>,
    rsp: &mut crate::rsp::Rsp,
    words: u64,
) -> Option<u64> {
    let host = map?.research.as_mut()?.rsp.as_mut()?;
    let ran = rsp.run_cartridge(words, host.code.as_deref());
    host.interpreted += u64::from(ran.retired - ran.region_words);
    host.region_words += u64::from(ran.region_words);
    Some(u64::from(ran.retired))
}

pub(super) fn idle(m: &mut Machine, ticks: u64, charged: u64) {
    if let Some(cpu) = m.fast_map.as_mut().and_then(|map| map.research.as_mut())
        && let Some(capture) = &mut cpu.fallback
    {
        capture.idle(ticks, charged);
    }
}

// The exact machine still executes every refused instruction. Only an
// active research cartridge applies the kernel's Inexact rule afterward.
pub(in crate::reference) fn reference(
    m: &mut Machine,
    word: u32,
) -> Result<InstructionFlow, ExecutionExit> {
    if m.fast.is_none() {
        return m.execute(word);
    }
    // Save the fetched word before a possible self-store. Only step()
    // commits it, after the machine confirms retirement.
    if let Some(cpu) = m.fast_map.as_mut().and_then(|map| map.research.as_mut())
        && let Some(capture) = &mut cpu.fallback
    {
        capture.fetched = Some((m.cpu.pc.0, word));
    }
    if word >> 26 != 0x11 {
        return m.execute(word);
    }
    let before = m.cop1.fcsr();
    let flow = m.execute(word)?;
    if matches!(
        flow,
        InstructionFlow::Sequential
            | InstructionFlow::GeneralException {
                exit: ExecutionExit::FloatingPointExceptionDelivered,
                ..
            }
    ) && let Some(cpu) = m.fast_map.as_mut().and_then(|map| map.research.as_mut())
    {
        crate::kernel::reference_inexact(&mut m.cop1, word, before, &mut cpu.inexact_missing);
    }
    Ok(flow)
}

fn permission(entry: u32, denied: u32, guarded: u32) -> Access {
    if entry & denied == 0 {
        Access::Ready
    } else if entry & guarded != 0 {
        Access::Deferred
    } else {
        Access::Refuse
    }
}

fn interpreter(bytes: usize, code: Option<Arc<CpuFunctions>>) -> Interpreter {
    match code {
        Some(code) => Interpreter::with_functions(bytes, code),
        None => Interpreter::new(bytes),
    }
}

impl Cpu {
    // Both a TLB change and a change of deferred pages forget translations
    // in the scheduler. Discard the C interpreter's entries at the same
    // boundary, including negative entries and both direct aliases.
    pub(super) fn invalidate(&mut self) {
        self.interpreter.invalidate();
    }

    pub(super) fn run(&mut self, b: &mut Burst<'_>, position: &mut Position, single: bool) -> End {
        let mut guest = pinch64_hybrid::Burst {
            gpr: b.gpr,
            fpr: b.fpr,
            hi: b.hi,
            lo: b.lo,
            fcsr: b.fcsr,
            // The C burst cannot test for a change to the IP2 gate.
            // Leave Status moves to the scheduler while the RSP can
            // signal. Only a gate change can force a catch-up there.
            interrupts: (!b.rsp_can_signal).then_some(Interrupts {
                status: &mut b.status,
                write_latch: &mut b.write_latch,
                cause: b.cause,
            }),
            cop1: b.cop1,
            full_fpr: b.full_fpr,
            inexact_missing: self.inexact_missing,
            pc: b.pc,
            slot: b.slot,
            ram: b.ram,
            hidden: b.hidden,
            written: b.written,
            // Use the scheduler's translations, including write permission
            // and output guards. Also fill its map: a refused word can need
            // inspection there before a reference step. The private C map
            // still validates page bounds before granting access.
            fill: &mut |va| {
                let entry = &mut b.map[(va >> 12) as usize];
                if *entry & UNFILLED != 0 {
                    *entry = (b.fill)(va);
                }
                Some(Page {
                    physical: *entry & !0xfff,
                    read: permission(*entry, NO_READ, GUARD_READ),
                    write: permission(*entry, NO_WRITE, GUARD_WRITE),
                })
            },
            clear: &|at, store| (b.clear)(at, 8, store),
            fetched: b.fetched,
            data: b.data,
            unwritten: b.unwritten,
            cached_segment: b.cached_segment,
            posted: b.posted,
            posted_old: b.posted_old,
            posts: b.posts,
            rsp_runs: b.rsp_runs,
            fill_cost: LINE_FILL,
            data_fill_cost: LINE_FILL,
            budget: b.left.try_into().expect("positive, slice-bounded budget"),
            single,
        };
        let report = match (&mut self.merge, &mut self.fallback) {
            (Some(lanes), _) => self.interpreter.run_merge(&mut guest, lanes),
            (_, Some(capture)) => capture.run(&mut self.interpreter, &mut guest),
            _ => self.interpreter.run(&mut guest),
        };
        if report.retired > 0 {
            self.stats.first_pc.get_or_insert(VirtualAddress(b.pc));
        }
        self.stats.retired += report.retired;
        self.share.compiled += report.native.retired;
        self.share.by_word += report.native.by_word;
        self.share.interpreted += report.retired - report.native.retired;
        position.retired += report.retired;
        self.stats.fills += report.fills;
        self.stats.data_fills += report.data_fills;
        self.stats.stalls += report.stalls;
        self.stats.inexact_reads += report.inexact_reads;
        b.pc = guest.pc;
        b.slot = guest.slot;
        b.left = report.left;
        b.fills = report.fills;
        b.data_fills = report.data_fills;
        b.stalls = report.stalls;
        b.stepped_banks = report.stepped_banks;
        match report.exit {
            Exit::Quantum => End::Time,
            Exit::Step => End::Step,
            Exit::Idle => End::Idle,
            Exit::Publish { physical, store } => End::Publish { physical, store },
        }
    }
}

// Even this crate's plain Machine can run a different COP1 policy. Its
// strict snapshot sits inside this diagnostic's own versioned envelope.
const CHECKPOINT: &[u8] = b"pinch64/hybrid-cartridge/v1\0";

/// Exclusive ownership keeps engine requests and restores within this
/// diagnostic. The host owns launch media and any renderer.
pub struct CartridgeCpu {
    machine: Machine,
    // Draining the capture transfers ownership to the host. Keep it here
    // until the machine accepts the result, including across a failed draw.
    capture: Option<RdpCapture>,
}

/// The host budget did not cover the entire command stream. The machine
/// stays stopped because a partial draw cannot supply all its effects.
#[derive(Debug, PartialEq, Eq)]
pub struct IncompleteCapture;

impl std::fmt::Display for IncompleteCapture {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("incomplete RDP command capture")
    }
}

impl std::error::Error for IncompleteCapture {}

/// One pending publication. The borrow ties the input bytes and completion
/// to this cartridge. Dropping the borrow leaves the commands available.
pub struct PendingDraw<'a> {
    cpu: &'a mut CartridgeCpu,
}

impl PendingDraw<'_> {
    /// All commands in guest order, including pass boundaries.
    pub fn capture(&self) -> &RdpCapture {
        self.cpu.capture.as_ref().expect("pending draw")
    }

    /// Read through the submission's RDRAM map, in guest byte order.
    /// Returns false if the range lacks contiguous backing.
    pub fn read_rdram(&self, physical: u32, output: &mut [u8]) -> bool {
        self.cpu.machine.read_rdram_for_rdp(physical, output)
    }

    /// Read one pair of ninth bits per halfword, starting at a byte address.
    /// Returns false for an odd address or a range without contiguous backing.
    pub fn read_hidden_rdram(&self, physical: u32, output: &mut [u8]) -> bool {
        self.cpu.machine.read_hidden_rdram_for_rdp(physical, output)
    }

    /// Return the effects of the whole capture. A rejected completion
    /// changes nothing. Acquire the same draw again to retry it.
    pub fn finish(self, completion: RdpCompletion<'_>) -> Result<(), RdpCompletionError> {
        self.cpu.machine.finish_rdp_submission(completion)?;
        self.cpu.capture = None;
        Ok(())
    }
}

impl CartridgeCpu {
    /// Request a handoff from an exact IPL3 cartridge. The exact CPU runs
    /// until a safe boundary at an eligible RDRAM instruction. Refusal
    /// returns the original machine intact, without changing host policy.
    pub fn request(machine: Machine) -> Result<Self, Box<Machine>> {
        Self::enter(machine, false)
    }

    /// Also interpret local RSP words in C once the CPU changes hands.
    /// A host without the required instructions keeps the input machine.
    pub fn request_with_rsp(machine: Machine) -> Result<Self, Box<Machine>> {
        if !pinch64_hybrid::rsp::supported() {
            return Err(Box::new(machine));
        }
        Self::enter(machine, true)
    }

    fn enter(mut machine: Machine, with_rsp: bool) -> Result<Self, Box<Machine>> {
        if machine.cartridge.is_none()
            || machine.disk_drive.is_some()
            || machine.hidden_rdram.is_none()
            || machine.cpu_stall.is_none()
            || machine.code_observer.is_some()
            || machine.ai_observer.is_some()
            || machine.rdp_output_pending()
            || machine.rdp_output_deferred()
            || machine.engine != Engine::Exact
            || machine.fast.is_some()
            || machine.fast_map.is_some()
        {
            return Err(Box::new(machine));
        }
        Self::attach(&mut machine, with_rsp, None);
        machine.set_engine(Engine::Fast);
        Ok(Self {
            machine,
            capture: None,
        })
    }

    fn attach(machine: &mut Machine, with_rsp: bool, code: Option<Arc<CpuFunctions>>) {
        let bytes = machine.ram.len();
        let mut map = Box::new(PageMap::new(bytes));
        map.research = Some(Cpu {
            interpreter: interpreter(bytes, code),
            merge: None,
            stats: InterpreterStats::default(),
            share: CpuShare::default(),
            fallback: None,
            // After an active restore we cannot rule out an earlier
            // omission. This affects the read counter only, never FCSR.
            inexact_missing: machine.fast.is_some(),
            rsp: with_rsp.then(RspHost::default),
        });
        machine.fast_map = Some(map);
    }

    /// Replace the session with a fresh exact IPL3 boot of the same image.
    /// The host supplies the complete new launch, including committed saves,
    /// peripherals and a fresh renderer if selected. Keep the RSP choice
    /// and discard prepared code.
    /// Refuse a changed output mode, an outstanding draw or a running input
    /// without disturbing either machine.
    pub fn reset(&mut self, boot: Machine) -> Result<(), Box<Machine>> {
        if boot.cpu.time != GuestTime::default()
            || boot.cartridge_image().map(|image| image.sha256())
                != self.machine.cartridge_image().map(|image| image.sha256())
            || !self.accepts_output(boot.rdp_state())
        {
            return Err(Box::new(boot));
        }
        let mut fresh = Self::enter(boot, self.cpu().rsp.is_some())?;
        fresh.machine.bus_log = self.machine.take_bus_log();
        *self = fresh;
        Ok(())
    }

    fn accepts_output(&self, saved: Option<RdpStateRecord<'_>>) -> bool {
        matches!((self.rdp_state(), saved), (Some(live), Some(saved)) if live.output == saved.output)
    }

    /// A same-build guest checkpoint, only between submissions. Publish
    /// deferred work and finish every pending draw before taking one.
    pub fn snapshot_bytes(&self) -> Option<Vec<u8>> {
        self.rdp_state()?;
        let mut bytes = self.machine.snapshot_bytes();
        bytes.splice(..0, CHECKPOINT.iter().copied());
        Some(bytes)
    }

    /// Rewind to trusted bytes from [`Self::snapshot_bytes`]. Require the
    /// same build, compatible machine, Paks and matching output mode. Refusal
    /// leaves the session, including any outstanding draw, untouched.
    /// On success the host must rebuild any renderer from [`Self::rdp_state`]
    /// before continuing. The destination's RSP choice and deferral policy
    /// stay in force. Rewind the CPU position and discard prepared code,
    /// host counters and translations.
    pub fn restore(&mut self, bytes: &[u8]) -> Result<(), SnapshotError> {
        let bytes = bytes
            .strip_prefix(CHECKPOINT)
            .ok_or(SnapshotError::Incompatible)?;
        let saved = Snapshot::from_bytes(bytes, &self.machine)?;
        if !saved.matches_cartridge_paks(&self.machine) || !self.accepts_output(saved.rdp_state()) {
            return Err(SnapshotError::Incompatible);
        }
        let with_rsp = self.cpu().rsp.is_some();
        let log = self.machine.take_bus_log();
        self.machine.restore_owned(saved);
        Self::attach(&mut self.machine, with_rsp, None);
        self.machine.bus_log = log;
        self.machine.begin_bus_segment();
        Ok(())
    }

    /// Uses the scheduler's request boundaries after takeover (see
    /// [`Machine::set_engine`]). For host rendering, select
    /// [`crate::RdpOutput::Host`] on the machine at reset. On
    /// [`ExecutionExit::RdpOutputPending`] finish [`Self::pending_draw`]
    /// before resuming with the remaining budget.
    pub fn run(&mut self, request: RunRequest) -> RunReport {
        self.machine.run(request)
    }

    /// Run to the next active VI field or an earlier exit, with the same
    /// budget and publication rules as [`Machine::run_to_field`].
    pub fn run_to_field(&mut self, instruction_budget: u64) -> RunReport {
        self.machine
            .run_to_field(instruction_budget)
            .expect("cartridge VI")
    }

    /// Set the controllers a Joybus read samples, or empty their ports. See
    /// [`Machine::set_cartridge_controller`]. False if any was refused.
    pub fn set_controllers(&mut self, ports: [Option<ControllerState>; 4]) -> bool {
        ports
            .into_iter()
            .enumerate()
            .all(|(port, state)| self.machine.set_cartridge_controller(port, state))
    }

    /// Make deferred work pending. Before observing the resulting memory,
    /// finish any pending draw, even if this returned false because the draw
    /// was already pending. Neither operation advances guest time.
    pub fn publish_rdp_output(&mut self) -> bool {
        self.machine.publish_rdp_output()
    }

    /// Borrow a complete pending capture. Leaves deferred work alone.
    pub fn pending_draw(&mut self) -> Result<Option<PendingDraw<'_>>, IncompleteCapture> {
        if !self.machine.rdp_output_pending() {
            return Ok(None);
        }
        let capture = self
            .capture
            .get_or_insert_with(|| self.machine.take_rdp_commands().expect("cartridge DPC"));
        if capture.incomplete {
            return Err(IncompleteCapture);
        }
        Ok(Some(PendingDraw { cpu: self }))
    }

    /// Renderer state and TMEM between submissions.
    pub fn rdp_state(&self) -> Option<RdpStateRecord<'_>> {
        self.machine.rdp_state()
    }

    /// Time of the actual transition, distinct from the request and from
    /// the first instruction that a CPU burst could retire. After
    /// restoring an active checkpoint, reports the restored guest time.
    pub fn takeover(&self) -> Option<GuestTime> {
        self.machine
            .fast
            .as_ref()
            .map(|_| self.machine.engine_since())
    }

    fn cpu(&self) -> &Cpu {
        self.machine
            .fast_map
            .as_ref()
            .and_then(|m| m.research.as_ref())
            .expect("exclusive cartridge")
    }

    fn cpu_mut(&mut self) -> &mut Cpu {
        self.machine
            .fast_map
            .as_mut()
            .and_then(|m| m.research.as_mut())
            .expect("exclusive cartridge")
    }

    /// Supply a fresh build, or withdraw it, between requests. Never install
    /// guest pointers or match results. Reset and restore discard this choice.
    pub fn set_cpu_functions(&mut self, code: Option<Arc<CpuFunctions>>) {
        self.cpu_mut().interpreter = interpreter(self.machine.ram.len(), code);
        self.cpu_mut().fallback = None;
    }

    /// Install a fresh CPU build and record actual fallback retirements
    /// from takeover. Start only before takeover, with no recorder already
    /// armed and a limit in 1..=MAX_FALLBACK_PAIRS. Changing the build,
    /// a successful reset or a successful restore discards the record.
    pub fn start_fallback_record(&mut self, code: Arc<CpuFunctions>, limit: usize) -> bool {
        if self.takeover().is_some() || self.cpu().fallback.is_some() {
            return false;
        }
        // The last branch can complete its slot beyond the slice budget.
        let Some(capture) = Capture::new(limit, super::IDLE_SLICE as usize + 1) else {
            return false;
        };
        self.set_cpu_functions(Some(code));
        self.cpu_mut().fallback = Some(Box::new(capture));
        true
    }

    /// Install code in place of the present one between requests, as often as
    /// wanted. Any sampler stays.
    pub fn replace_cpu_functions(&mut self, code: Arc<CpuFunctions>) {
        self.cpu_mut().interpreter = interpreter(self.machine.ram.len(), Some(code));
    }

    pub fn new_sampler() -> FallbackSampler {
        let capture = Capture::new(crate::MAX_FALLBACK_PAIRS, super::IDLE_SLICE as usize + 1);
        FallbackSampler(Box::new(capture.expect("the largest limit is valid")))
    }

    /// Install or remove a sampler between requests and return the one that
    /// was there. It takes the place of a fallback record, so use only one.
    pub fn exchange_sampler(
        &mut self,
        sampler: Option<FallbackSampler>,
    ) -> Option<FallbackSampler> {
        let new = sampler.map(|FallbackSampler(capture)| capture);
        std::mem::replace(&mut self.cpu_mut().fallback, new).map(FallbackSampler)
    }

    /// Pairs that the record first saw since the last call, in that order.
    pub fn take_new_fallback_pairs(&mut self) -> Vec<(u32, u32)> {
        let fallback = &mut self.cpu_mut().fallback;
        fallback
            .as_mut()
            .map_or_else(Vec::new, |capture| std::mem::take(&mut capture.fresh))
    }

    /// Finish the record for the current position without removing code.
    /// No result before takeover or if any path count fails to reconcile.
    pub fn finish_fallback_record(&mut self) -> Option<FallbackRecord> {
        let share = self.cpu_share()?;
        self.cpu_mut().fallback.take()?.finish(share)
    }

    /// Counts across all installations since takeover. No report before
    /// takeover or when the parts do not account for the whole run, e.g.
    /// after restoring a position that includes earlier retirements.
    pub fn cpu_share(&self) -> Option<CpuShare> {
        let position = self.machine.fast.as_ref()?.position;
        let share = self.cpu().share;
        let sum = share.compiled + share.interpreted + share.stepped_inside + share.stepped_outside;
        (sum == position.retired).then_some(share)
    }

    pub fn stats(&self) -> InterpreterStats {
        self.cpu().stats
    }

    /// Zero until actual takeover and after reset. A successful restore
    /// rewinds the position even though it clears [`Self::stats`]. Skipped
    /// idle laps consume request budget without advancing the position.
    pub fn position(&self) -> Position {
        self.machine
            .fast
            .as_ref()
            .map(|fast| fast.position)
            .unwrap_or_default()
    }

    /// Compare from actual takeover onward. Reads backing RAM as it stands,
    /// even at a drawing pause. Publish and finish deferred work first to
    /// include its pixels. This never advances the machine.
    pub fn replay_checkpoint(&self) -> Option<crate::ReplayCheckpoint> {
        let position = self.machine.fast.as_ref()?.position;
        Some(crate::ReplayCheckpoint::capture(&self.machine, position))
    }

    /// Begin at takeover, or now on an active machine. The log includes
    /// guest memory. Use a private destination for private inputs.
    pub fn start_bus_log(&mut self, sink: impl Write + Send + 'static) -> io::Result<()> {
        if self.machine.bus_log.is_some() {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "already recording",
            ));
        }
        self.machine.bus_log = Some(Box::new(crate::bus::Recorder::new(Box::new(sink))?));
        self.machine.begin_bus_segment();
        Ok(())
    }

    /// Request a checkpoint, for example after reaching a VI field. False
    /// before takeover or without a recording. Check I/O at finish.
    pub fn checkpoint_bus_log(&mut self) -> bool {
        self.machine.checkpoint_bus()
    }

    /// Include the last checkpoint, end the stream and flush. No identity
    /// is returned for a failed recording or one that never took over.
    pub fn finish_bus_log(&mut self) -> io::Result<BusIdentity> {
        self.machine
            .take_bus_log()
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no bus log"))?
            .finish()
    }

    /// Live instruction bytes in guest order for [`Prepared::compile`].
    /// Only available with [`Self::request_with_rsp`]. A host can take a
    /// copy, compile off the execution thread and deliver the result later.
    pub fn rsp_imem(&self) -> Option<&[u8; 4096]> {
        self.cpu().rsp.as_ref()?;
        let banks = self.machine.rsp.as_ref()?.local_memory().bytes();
        Some(banks[4096..].try_into().expect("one IMEM bank"))
    }

    /// Sample a running task between requests. Return its PC in bytes
    /// and full instruction image only after takeover, when the RSP can
    /// use a prepared region. The live IMEM check still applies on entry.
    pub fn running_rsp(&self) -> Option<(u16, &[u8; 4096])> {
        self.takeover()?;
        let pc = self.machine.rsp.as_ref()?.cartridge_entry()?;
        Some((pc, self.rsp_imem()?))
    }

    /// Supply or withdraw one region between requests. Returns false for
    /// a CPU-only request, which keeps the Rust RSP. A successful delivery
    /// need not match the current program. Every entry checks live IMEM.
    #[must_use]
    pub fn set_rsp_region(&mut self, code: Option<Prepared>) -> bool {
        let Some(host) = &mut self.cpu_mut().rsp else {
            return false;
        };
        host.code = code.map(Box::new);
        true
    }

    /// Withdraw the region between requests, to supply it again later.
    pub fn take_rsp_region(&mut self) -> Option<Prepared> {
        let code = self.cpu_mut().rsp.as_mut()?.code.take()?;
        Some(*code)
    }

    /// Words actually retired in the C RSP interpreter. Excludes region
    /// words, reference steps and skipped poll laps. None for CPU-only.
    pub fn rsp_retired(&self) -> Option<u64> {
        Some(self.cpu().rsp.as_ref()?.interpreted)
    }

    /// Words retired in a prepared region, including calls to its vector
    /// helpers. None for a CPU-only request.
    pub fn rsp_region_words(&self) -> Option<u64> {
        Some(self.cpu().rsp.as_ref()?.region_words)
    }

    pub fn observe_cpu(&self) -> CpuObservation {
        self.machine.observe_cpu()
    }

    /// Backing memory only. Publish and finish outstanding drawing work
    /// first to observe its results.
    pub fn observe_word(&self, address: PhysicalAddress) -> Option<u32> {
        self.machine.observe_word(address)
    }

    /// All installed RDRAM, with the limits of [`Self::observe_word`]. `None`
    /// if the guest has mapped its modules in more than one piece.
    pub fn observe_rdram(&self) -> Option<&[u8]> {
        self.machine
            .observe_bytes(PhysicalAddress(0), self.machine.ram.len())
    }

    pub fn debug_registers(&self) -> DebugRegisters {
        self.machine.debug_registers()
    }

    pub fn exception_registers(&self) -> crate::ExceptionRegisters {
        self.machine.exception_registers().expect("cartridge CP0")
    }

    pub fn state_digest(&self) -> [u8; 32] {
        self.machine.state_digest()
    }
}

#[test]
fn status_cannot_hide_a_break_during_a_c_burst() {
    let mut rom = vec![0; 4096];
    rom[..4].copy_from_slice(&0x8037_1240u32.to_be_bytes());
    let pc = VirtualAddress(0xffff_ffff_8001_0000);
    let mut m = Machine::cartridge_profile(
        crate::CartridgeImage::from_bytes(rom).unwrap().into(),
        pc,
        crate::Television::Ntsc,
        None,
    );
    m.cpu_stall = Some(Default::default());
    m.cop0.as_mut().unwrap().status = 0x401;
    assert!(
        m.mi.as_mut()
            .unwrap()
            .write_word(PhysicalAddress(0x0430_000c), 2)
    );
    let rsp = m.rsp.as_mut().unwrap();
    rsp.enable_cpu_clock();
    assert!(rsp.write_local_word(PhysicalAddress(0x0400_1000), 13));
    assert!(rsp.write_reg(crate::rsp::Rsp::SP_STATUS, 0x10d));
    // The cold NOP leaves BREAK due before MTC0 zero,Status.
    m.ram[0x10004..0x10008].copy_from_slice(&0x4080_6000u32.to_be_bytes());
    let mut cpu = CartridgeCpu::request(m).ok().unwrap();
    let result = cpu.run(RunRequest {
        instruction_budget: 3,
        stop_at: None,
        event_at: None,
    });
    assert_eq!(result.exit, ExecutionExit::InterruptDelivered);
    assert_eq!(cpu.stats().retired, 1);
    assert_eq!(cpu.machine.cop0.as_ref().unwrap().epc.0, pc.0 + 4);
}
