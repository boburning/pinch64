// SPDX-License-Identifier: GPL-3.0-or-later

use crate::{
    ExecutionExit, GuestTime, PhysicalAddress,
    rsp_pipeline::{Pipeline, vector_compute},
    rsp_vector::VectorUnit,
    sp_dma::SpDma,
    sp_memory::SpLocalMemory,
};
use sha2::{Digest, Sha256};

#[cfg(feature = "native-rsp")]
mod blocks;
pub(crate) mod camera;
#[cfg(test)]
mod current_poll_tests;
#[cfg(test)]
mod idle_lap_tests;
#[cfg(test)]
mod issue_timing_tests;
mod local_vector_runs;

#[cfg(feature = "native-rsp")]
pub(crate) use blocks::Blocks;
#[cfg(feature = "native-rsp")]
pub use blocks::{RspBlockStats, RspCompilationStats, RspIssueStats, RspPrepared};

/// Without `native-rsp`, local windows always interpret.
#[cfg(not(feature = "native-rsp"))]
#[derive(Default)]
pub(crate) struct Blocks;

#[cfg(not(feature = "native-rsp"))]
impl Blocks {
    pub(crate) fn record_outside(&mut self, _: u64, _: u64) {}
    pub(crate) fn save_lead_issues(&mut self) {}
    pub(crate) fn discard_lead_issues(&mut self) {}
}

impl Blocks {
    /// One completed clock, including both words on a successful pair retry.
    #[inline]
    pub(crate) fn record_tick(&mut self, words: u64) {
        self.record_outside(words, u64::from(words == 2));
    }
}

#[cfg(all(test, not(feature = "native-rsp")))]
impl Blocks {
    pub(crate) fn interpreter() -> Self {
        Self
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RspExit {
    Halted,
    Break,
    BudgetExhausted,
    UnsupportedInstruction {
        pc: u16,
        word: u32,
    },
    /// An MTC0 to the DPC submitted commands whose RDRAM effects the host must
    /// apply with `Machine::complete_rdp`. The MTC0 has retired.
    RdpOutputPending,
}

/// The DPC registers as the RSP reaches them through COP0 $c8–$c15 (N64brew
/// Reality Display Processor/Interface rev. 5765). Register offsets are the CPU's, 0x00–0x1c.
pub(crate) trait DpcPort {
    /// `None` for a register read this machine does not support.
    fn read(&mut self, register: u32) -> Option<u32>;
    /// `false`, with no effect, for an unsupported write. XBUS transfers fetch
    /// from `dmem`. `sp_dma` is the RDRAM the RSP's own DMA may still access.
    fn write(
        &mut self,
        register: u32,
        value: u32,
        dmem: &SpLocalMemory,
        sp_dma: [Option<crate::dp::DmaSpan>; 2],
    ) -> bool;
    /// Whether an SP DMA over `span` must wait until deferred RDP output is
    /// published. The refused COP0 move then remains owed.
    fn refuse_dma(&mut self, span: crate::dp::DmaSpan) -> bool;
    /// An SP DMA with `length` starts or queues beside the RDP's work.
    fn dma_started(&mut self, length: u32);
    /// Whether a submission's RDRAM effects await the host.
    fn output_pending(&self) -> bool;
}

/// A local issue prefix checks the live opcode before using this port.
struct NoLocalDpc;

/// MFC0 of DPC_CURRENT with only the destination unspecified.
fn current_read(word: u32) -> bool {
    word & 0xffe0_ffff == 0x4000_5000
}

/// The same for DPC_STATUS.
pub(crate) fn status_read(word: u32) -> bool {
    word & 0xffe0_ffff == 0x4000_5800
}

/// A loop that polls DPC_CURRENT until it differs from another register:
/// the read into `r`, an optional LW of the other register `s`, then BEQ
/// back to the read with a NOP slot. Nothing in it writes memory, and no
/// register but the two changes.
#[derive(Clone, Copy)]
struct CurrentPoll {
    r: usize,
    s: usize,
    words: u64,
    /// The LW's base register and offset.
    load: Option<(usize, i16)>,
}

impl CurrentPoll {
    fn at(memory: &SpLocalMemory, pc: u16, read: u32) -> Option<Self> {
        let r = (read >> 16) & 31;
        let word = |i: u16| memory.instruction((pc + 4 * i) & Rsp::PC_MASK);
        let beq_back = |word: u32, s: u32, back: u32| {
            word == 0x1000_0000 | r << 21 | s << 16 | (0x1_0000 - back)
                || word == 0x1000_0000 | s << 21 | r << 16 | (0x1_0000 - back)
        };
        if r == 0 {
            return None;
        }
        let first = word(1);
        let (s, words, load) = if first >> 26 == 0x23 {
            // LW s, offset(base) with neither register the read's.
            let (base, s) = ((first >> 21) & 31, (first >> 16) & 31);
            let load = Some((base as usize, first as u16 as i16));
            (base != r && s != r && s != 0 && beq_back(word(2), s, 3) && word(3) == 0)
                .then_some((s, 4, load))?
        } else {
            let s = (first >> 16) & 31;
            let s = if (first >> 21) & 31 == r {
                s
            } else {
                (first >> 21) & 31
            };
            (s != r && beq_back(first, s, 2) && word(2) == 0).then_some((s, 3, None))?
        };
        Some(Self {
            r: r as usize,
            s: s as usize,
            words,
            load,
        })
    }

    /// Whether the lap after the read that left `registers` branches back
    /// to the read without changing a register: the read returned `s`'s
    /// value, and the LW reloads it.
    fn returns(&self, registers: &[u32; 32], memory: &SpLocalMemory) -> bool {
        let loaded = self.load.is_none_or(|(base, offset)| {
            let address = registers[base].wrapping_add_signed(offset.into());
            u32::from_be_bytes(memory.read_dmem(address)) == registers[self.s]
        });
        loaded && registers[self.r] == registers[self.s]
    }
}

#[cfg(test)]
thread_local!(pub(crate) static SKIPPED_POLL_LAPS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) });

/// The state at a DPC_CURRENT poll's read, kept while every lap since
/// has returned to it.
#[derive(Clone, Copy)]
struct PollLap {
    pc: u16,
    next: u64,
    registers: [u32; 32],
    pipeline: Pipeline,
}

/// The DPC as a local prefix sees it: DPC_CURRENT at the issuing tick, and on
/// the fast engine DPC_STATUS.
/// The prefix issues nothing else through this port.
struct CurrentDpc<'a> {
    view: &'a crate::dp::CurrentView,
    tick: u64,
}

impl DpcPort for CurrentDpc<'_> {
    fn read(&mut self, register: u32) -> Option<u32> {
        if register == 0x0c {
            return self.view.status(self.tick).map(|(value, _)| value);
        }
        debug_assert_eq!(register, 0x08, "other reads aren't local");
        Some(self.view.read(self.tick))
    }

    fn write(
        &mut self,
        _: u32,
        _: u32,
        _: &SpLocalMemory,
        _: [Option<crate::dp::DmaSpan>; 2],
    ) -> bool {
        unreachable!("local RSP slice excludes DPC writes")
    }

    fn refuse_dma(&mut self, _: crate::dp::DmaSpan) -> bool {
        unreachable!("local RSP slice excludes DMA starts")
    }

    fn dma_started(&mut self, _: u32) {
        unreachable!("local RSP slice excludes DMA starts")
    }

    fn output_pending(&self) -> bool {
        unreachable!("local RSP slice cannot submit output")
    }
}

impl DpcPort for NoLocalDpc {
    fn read(&mut self, _: u32) -> Option<u32> {
        unreachable!("local RSP slice excludes DPC reads")
    }

    fn write(
        &mut self,
        _: u32,
        _: u32,
        _: &SpLocalMemory,
        _: [Option<crate::dp::DmaSpan>; 2],
    ) -> bool {
        unreachable!("local RSP slice excludes DPC writes")
    }

    fn refuse_dma(&mut self, _: crate::dp::DmaSpan) -> bool {
        unreachable!("local RSP slice excludes DMA starts")
    }

    fn dma_started(&mut self, _: u32) {
        unreachable!("local RSP slice excludes DMA starts")
    }

    fn output_pending(&self) -> bool {
        unreachable!("local RSP slice cannot submit output")
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RspRunReport {
    pub exit: RspExit,
    pub retired: u64,
}

#[derive(Clone, Copy, serde::Serialize, serde::Deserialize)]
enum ExecutionClock {
    Manual,
    CpuRetirement { tick_pending: bool },
}

#[derive(Clone, Copy)]
struct UnsupportedInstruction {
    pc: u16,
    word: u32,
}

/// What one local issue covered.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct LocalIssue {
    /// Words issued: two for a pair, or every word of a busy poll's laps.
    pub(crate) words: u64,
    /// Whole busy-poll laps, whose remaining ticks the caller advances DMA through.
    pub(crate) poll: bool,
}

#[derive(serde::Serialize, serde::Deserialize)]
pub(crate) struct Rsp {
    memory: SpLocalMemory,
    dma: SpDma,
    clock: ExecutionClock,
    pc: u16,
    resume_pc: Option<u16>,
    // The next instruction is the delay slot of a taken branch.
    taken_slot: bool,
    pipeline: Pipeline,
    registers: [u32; 32],
    vector: VectorUnit,
    halted: bool,
    broke: bool,
    interrupt_on_break: bool,
    single_step: bool,
    interrupt_pending: bool,
    signals: u8,
    semaphore: bool,
    /// The pending tick's move was refused only to publish deferred RDP
    /// output. Transient and not hashed: it is set only between that stop and
    /// the next run, which retries the move first, and no request ends with
    /// it set except at that stop.
    publication_owed: bool,
}

// `clone_from` reuses the local memory allocation, so the reference
// engine can save an RSP at the start of every lead without allocating.
impl Clone for Rsp {
    fn clone(&self) -> Self {
        let mut clone = Self::default();
        clone.clone_from(self);
        clone
    }

    fn clone_from(&mut self, source: &Self) {
        let Self {
            memory,
            dma,
            clock,
            pc,
            resume_pc,
            taken_slot,
            pipeline,
            registers,
            vector,
            halted,
            broke,
            interrupt_on_break,
            single_step,
            interrupt_pending,
            signals,
            semaphore,
            publication_owed,
        } = source;
        self.memory.clone_from(memory);
        self.vector.clone_from(vector);
        self.dma = *dma;
        self.clock = *clock;
        self.pc = *pc;
        self.resume_pc = *resume_pc;
        self.taken_slot = *taken_slot;
        self.pipeline.clone_from(pipeline);
        self.registers = *registers;
        self.halted = *halted;
        self.broke = *broke;
        self.interrupt_on_break = *interrupt_on_break;
        self.single_step = *single_step;
        self.interrupt_pending = *interrupt_pending;
        self.signals = *signals;
        self.semaphore = *semaphore;
        self.publication_owed = *publication_owed;
    }
}

impl Default for Rsp {
    fn default() -> Self {
        Self {
            memory: SpLocalMemory::default(),
            dma: SpDma::default(),
            clock: ExecutionClock::Manual,
            pc: 0,
            resume_pc: None,
            taken_slot: false,
            pipeline: Pipeline::default(),
            registers: [0; 32],
            vector: VectorUnit::default(),
            halted: true,
            broke: false,
            interrupt_on_break: false,
            single_step: false,
            interrupt_pending: false,
            signals: 0,
            semaphore: false,
            publication_owed: false,
        }
    }
}

impl Rsp {
    const PC_MASK: u16 = 0x0ffc;
    const STEP_COMMANDS: u32 = 0x60;
    const SP_REGISTER_BASE: u32 = 0x0404_0000;
    pub(crate) const SP_STATUS: PhysicalAddress = PhysicalAddress(0x0404_0010);
    pub(crate) const SP_DMA_BUSY: PhysicalAddress = PhysicalAddress(0x0404_0018);
    const SP_SEMAPHORE: PhysicalAddress = PhysicalAddress(0x0404_001c);
    const SP_PC: PhysicalAddress = PhysicalAddress(0x0408_0000);

    /// SP local memory, which the DPC reads over XBUS.
    pub(crate) fn local_memory(&self) -> &SpLocalMemory {
        &self.memory
    }

    /// A CPU word read of DMEM or IMEM, running or halted. CPU accesses
    /// at a tick complete before that tick's RSP issue.
    pub(crate) fn read_local_word(&self, address: PhysicalAddress) -> Option<u32> {
        self.memory.read_word(address)
    }

    /// A CPU word write of DMEM or IMEM, running or halted.
    pub(crate) fn write_local_word(&mut self, address: PhysicalAddress, value: u32) -> bool {
        self.memory.write_word(address, value)
    }

    fn status(&self) -> u16 {
        u16::from(self.halted)
            | (u16::from(self.broke) << 1)
            | self.dma.status()
            | (u16::from(self.single_step) << 5)
            | (u16::from(self.interrupt_on_break) << 6)
            | (u16::from(self.signals) << 7)
    }

    #[cfg(feature = "graphics-tasks")]
    pub(crate) fn halted(&self) -> bool {
        self.halted
    }

    #[cfg(feature = "graphics-tasks")]
    pub(crate) fn observe_tasks(&mut self, tasks: crate::graphics_tasks::Tap) {
        self.memory.tasks = tasks;
    }

    /// A copy that only its owner follows.
    #[cfg(feature = "graphics-tasks")]
    pub(crate) fn unobserved(&self) -> Self {
        let mut copy = self.clone();
        copy.memory.tasks = Default::default();
        copy.memory.camera = None;
        copy
    }

    #[cfg(feature = "graphics-tasks")]
    pub(crate) fn dmem_and_registers(
        &mut self,
    ) -> (&mut [u8; crate::sp_memory::BANK_BYTES], &[u32; 32]) {
        (self.memory.dmem_mut(), &self.registers)
    }

    /// Complete DMA up to and including the next transfer whose last row
    /// lands in DMEM, or all of it if there is none.
    #[cfg(feature = "graphics-tasks")]
    pub(crate) fn finish_dma_to_landing(
        &mut self,
        dram: &mut [u8],
    ) -> Option<crate::sp_dma::Landing> {
        self.dma.finish_to_landing(&mut self.memory, dram)
    }

    pub(crate) fn interrupt_pending(&self) -> bool {
        self.interrupt_pending
    }

    fn write_status(&mut self, commands: u32) {
        // Only bits 24:0 drive commands. RSPQ packs a command tag above them.
        match commands & 3 {
            1 => {
                if self.halted
                    && let Some(m) = self.memory.camera.as_mut()
                {
                    m.restart();
                }
                self.halted = false;
            }
            2 => {
                self.halted = true;
                self.pipeline.halt();
            }
            _ => {}
        }
        if commands & 4 != 0 {
            self.broke = false;
        }
        match commands & 0x18 {
            0x08 => self.interrupt_pending = false,
            0x10 => self.interrupt_pending = true,
            _ => {}
        }
        match commands & Self::STEP_COMMANDS {
            0x20 => self.single_step = false,
            0x40 => self.single_step = true,
            _ => {}
        }
        match commands & 0x180 {
            0x080 => self.interrupt_on_break = false,
            0x100 => self.interrupt_on_break = true,
            _ => {}
        }
        for signal in 0..8 {
            let pair = (commands >> (9 + 2 * signal)) & 3;
            match pair {
                1 => self.signals &= !(1 << signal),
                2 => self.signals |= 1 << signal,
                _ => {}
            }
        }
    }

    fn read_semaphore(&mut self) -> u32 {
        u32::from(std::mem::replace(&mut self.semaphore, true))
    }

    pub(crate) fn register_address(physical: PhysicalAddress) -> Option<PhysicalAddress> {
        let offset = physical.0 & 0x1c;
        match physical.0 {
            0x0404_0000..=0x0407_ffff => Some(PhysicalAddress(Self::SP_REGISTER_BASE + offset)),
            0x0408_0000..=0x040b_ffff if offset == 0 => Some(Self::SP_PC),
            _ => None,
        }
    }

    /// Side-effect-free control words at a decoded SP register address.
    pub(crate) fn status_or_pc(&self, address: PhysicalAddress) -> Option<u32> {
        match address {
            Self::SP_STATUS => Some(u32::from(self.status())),
            // Running reads complete with unspecified data. Use the modeled
            // PC as a deterministic sample without disturbing execution.
            Self::SP_PC => Some(u32::from(self.pc)),
            _ => None,
        }
    }

    pub(crate) fn read_reg(&mut self, physical: PhysicalAddress) -> Option<u32> {
        let address = Self::register_address(physical)?;
        if address == Self::SP_SEMAPHORE {
            return Some(self.read_semaphore());
        }
        self.status_or_pc(address).or_else(|| {
            self.dma
                .read(address.0.wrapping_sub(Self::SP_REGISTER_BASE))
        })
    }

    pub(crate) fn write_reg(&mut self, physical: PhysicalAddress, value: u32) -> bool {
        let Some(address) = Self::register_address(physical) else {
            return false;
        };
        match address {
            Self::SP_STATUS => self.write_status(value),
            Self::SP_SEMAPHORE => self.semaphore = false,
            Self::SP_PC if self.halted => {
                self.pc = value as u16 & Self::PC_MASK;
                // A taken branch still redirects after one instruction at
                // the new PC. Discard only a sequential fallthrough.
                if !self.taken_slot {
                    self.resume_pc = None;
                }
                self.pipeline.restart();
            }
            _ => {
                return self
                    .dma
                    .write(address.0.wrapping_sub(Self::SP_REGISTER_BASE), value);
            }
        }
        true
    }

    pub(crate) fn dma_active(&self) -> bool {
        self.dma.active()
    }

    pub(crate) fn dma_holds_dmem(&self) -> bool {
        self.dma.holds_dmem()
    }

    /// Extra ticks for a CPU DMEM read granted at `now`.
    pub(crate) fn dmem_turnaround(&self, now: u64) -> u32 {
        self.dma.dmem_turnaround(now)
    }

    /// RDRAM the active and queued SP DMA may still access.
    pub(crate) fn dma_spans(&self) -> [Option<crate::dp::DmaSpan>; 2] {
        self.dma.rdram_spans()
    }

    /// RDRAM a CPU write of `value` to `physical` would start SP DMA over.
    pub(crate) fn requested_dma_span(
        &self,
        physical: PhysicalAddress,
        value: u32,
    ) -> Option<crate::dp::DmaSpan> {
        let address = Self::register_address(physical)?;
        self.dma
            .requested_span(address.0.wrapping_sub(Self::SP_REGISTER_BASE), value)
    }

    #[cfg(feature = "rdp-output-window")]
    pub(crate) fn due_dma_beat(&self) -> Option<(PhysicalAddress, bool)> {
        self.dma.due_beat()
    }

    // Keep the common countdown inside the tick loop, even in larger RSP builds.
    #[inline]
    pub(crate) fn advance_dma(
        &mut self,
        now: u64,
        dram: &mut [u8],
        hidden: Option<&mut crate::hidden_rdram::HiddenRdram>,
        layout: impl FnOnce() -> crate::ri::RdramMap,
        observer: Option<&mut crate::ai_activity::AiObserver>,
    ) {
        if let Some(offset) = self
            .dma
            .advance(now, &mut self.memory, dram, hidden, layout)
            && let Some(observer) = observer
        {
            observer.sp_write(offset, dram);
        }
    }

    pub(crate) fn track_camera(&mut self, enabled: bool, resume: bool) {
        if enabled != self.memory.camera.is_some() {
            self.memory.camera = enabled.then(Box::default);
            if resume && let Some(camera) = &mut self.memory.camera {
                camera.resume();
            }
        }
    }

    /// Every list that existed when tracking started late is drawn.
    pub(crate) fn forget_unknown_camera(&mut self) {
        if let Some(camera) = &mut self.memory.camera {
            camera.forget_unknown();
        }
    }

    pub(crate) fn set_wider_view(&mut self, wider: bool) {
        self.dma.wider_view = wider;
    }

    pub(crate) fn wider_view(&self) -> bool {
        self.dma.wider_view
    }

    /// Complete every DMA transfer now.
    pub(crate) fn finish_dma(
        &mut self,
        dram: &mut [u8],
        hidden: Option<&mut crate::hidden_rdram::HiddenRdram>,
        layout: crate::ri::RdramMap,
        mut observer: Option<&mut crate::ai_activity::AiObserver>,
    ) {
        self.dma
            .finish(&mut self.memory, dram, hidden, layout, |dram, range| {
                if let Some(observer) = observer.as_deref_mut() {
                    for offset in range.step_by(crate::sp_dma::BEAT_BYTES as usize) {
                        observer.sp_write(offset, dram);
                    }
                }
            });
    }

    /// Whether the word at the PC is a COP0 move to or from the DPC.
    pub(crate) fn next_moves_dpc(&self) -> bool {
        let word = self.memory.instruction(self.pc);
        word >> 26 == 0x10 && word >> 11 & 0x18 == 8
    }

    /// Run up to `words` words with no pipeline model, and stop before one that
    /// the CPU or a device could notice. Returns how many ran.
    #[inline]
    pub(crate) fn run_untimed(&mut self, words: u64, blocks: &mut Blocks) -> u64 {
        if self.halted || self.single_step {
            return 0;
        }
        // The caller probes again at a device word after a local run.
        // Keep that empty window out of the block runner.
        if words == 0 || !Self::local_word(self.memory.instruction(self.pc)) {
            self.empty_pipeline();
            return 0;
        }
        self.run_local_words(words, blocks)
    }

    fn run_local_words(&mut self, words: u64, blocks: &mut Blocks) -> u64 {
        let mut done = 0;
        // Try a block where the run begins, which is often inside a longer
        // one that the last run couldn't finish, and after each jump.
        #[cfg(feature = "native-rsp")]
        let mut arrived = true;
        while done < words {
            let word = self.memory.instruction(self.pc);
            if !Self::local_word(word) {
                break;
            }
            #[cfg(feature = "native-rsp")]
            if arrived
                && self.resume_pc.is_none()
                && !self.taken_slot
                && let Some(ran) = self.try_untimed_block(blocks, words - done)
            {
                done += ran;
                continue;
            }
            #[cfg(feature = "native-rsp")]
            let ends = self.resume_pc.is_some();
            if self.step(word, &mut NoLocalDpc).is_err() {
                break;
            }
            #[cfg(feature = "native-rsp")]
            {
                arrived = ends;
            }
            done += 1;
            blocks.record_outside(1, 0);
        }
        self.empty_pipeline();
        done
    }

    /// Whether [`Self::run_foreseen`] can run the word at the PC.
    pub(crate) fn goes_ahead(&self) -> bool {
        let word = self.memory.instruction(self.pc);
        let foreseen = Self::local_word(word) || current_read(word) || status_read(word);
        !self.halted && !self.single_step && foreseen
    }

    /// Like [`Self::run_untimed`], from one half tick towards another with
    /// words costing `cost`, also reading DPC_CURRENT and DPC_STATUS from
    /// `view`, which must hold until the end. Returns the half tick reached,
    /// and whether it read.
    pub(crate) fn run_foreseen(
        &mut self,
        mut reached: u64,
        end: u64,
        cost: u64,
        view: &crate::dp::CurrentView,
        blocks: &mut Blocks,
    ) -> (u64, bool) {
        let mut last_read = None;
        loop {
            let words = end.saturating_sub(reached) / cost;
            reached += cost * self.run_untimed(words, blocks);
            let tick = reached / 2;
            let steady = |word| {
                if status_read(word) {
                    view.status(tick).map(|(_, through)| through)
                } else {
                    view.known().then(|| view.steady_through(tick))
                }
            };
            let read = self
                .next_poll()
                .filter(|_| !self.halted && !self.single_step && reached + cost <= end)
                .and_then(|read| Some((read, steady(read.1)?)));
            let Some((read, steady)) = read else {
                return (reached, last_read.is_some());
            };
            self.step_untimed(&mut CurrentDpc { view, tick })
                .expect("a foreseen read runs");
            // Look for a lap only when the read has come back as soon as one
            // would.
            let last = last_read.replace((read.0, reached));
            let again = last.is_some_and(|(address, ran)| {
                address == read.0 && reached - ran <= Self::LONGEST_IDLE_LAP * cost
            });
            let passed = if again {
                self.idle_poll_laps(read, reached, end, cost, |_| Some(steady))
            } else {
                0
            };
            reached += passed;
            last_read = Some((read.0, reached));
            reached += cost;
        }
    }

    /// The DPC_CURRENT or DPC_STATUS read at the PC, as its address and word.
    pub(crate) fn next_poll(&self) -> Option<(u16, u32)> {
        let word = self.memory.instruction(self.pc);
        (current_read(word) || status_read(word)).then_some((self.pc, word))
    }

    pub(crate) fn next_status_read(&self) -> bool {
        status_read(self.memory.instruction(self.pc))
    }

    /// The half ticks to pass after `read`, from [`Self::next_poll`], ran at
    /// half tick `read_at` with words costing `cost`: the whole idle laps that
    /// end by `target` and whose reads return the same value. `steady` gives
    /// the last tick through which the register holds what it held at the tick
    /// it gets, if that is known. It is asked only when the lap is idle.
    pub(crate) fn idle_poll_laps(
        &mut self,
        read: (u16, u32),
        read_at: u64,
        target: u64,
        cost: u64,
        steady: impl FnOnce(u64) -> Option<u64>,
    ) -> u64 {
        let Some(words) = self.idle_lap(read) else {
            return 0;
        };
        let Some(steady) = steady(read_at / 2) else {
            return 0;
        };
        let lap = words * cost;
        let room = target.saturating_sub(read_at + cost);
        // The read `k` laps later runs at half tick `read_at + k * lap`.
        let last = steady.saturating_mul(2).saturating_add(1);
        (last.saturating_sub(read_at) / lap).min(room / lap) * lap
    }

    /// More words than any wait seen takes, and few enough to try often.
    pub(crate) const LONGEST_IDLE_LAP: u64 = 16;

    /// The words in one lap after the `read` that has just run,
    /// when the words after it lead back to the read and leave everything
    /// as it is now once the read returns the same value again. They may
    /// change the register that the read sets, which the read sets again.
    ///
    /// This runs the words ahead with the ordinary step and then puts the
    /// registers and the position back. It runs only words that can set
    /// nothing but a scalar register or the position, so memory, vectors
    /// and devices need no putting back, and the words see the same memory
    /// on every lap. Nothing about their order or meaning is assumed.
    fn idle_lap(&mut self, (pc, word): (u16, u32)) -> Option<u64> {
        // The read is no branch, so no slot is pending after it.
        let pending = self.taken_slot || self.resume_pc.is_some();
        let follows = self.pc == (pc + 4) & Self::PC_MASK;
        if self.halted || self.single_step || pending || !follows {
            return None;
        }
        let (registers, position) = (self.registers, self.pc);
        let read_register = ((word >> 16) & 31) as usize;
        let mut words = 1;
        let lap = loop {
            if self.pc == pc && self.resume_pc.is_none() {
                // The read sets its own register again.
                let same = (0..32).all(|index| {
                    index == read_register || self.registers[index] == registers[index]
                });
                break same.then_some(words);
            }
            let next = self.memory.instruction(self.pc);
            if words == Self::LONGEST_IDLE_LAP
                || !Self::sets_only_scalars(next)
                || self.step(next, &mut NoLocalDpc).is_err()
            {
                break None;
            }
            words += 1;
        };
        self.registers = registers;
        self.pc = position;
        self.resume_pc = None;
        self.taken_slot = false;
        lap
    }

    /// Whether `word`, if [`Self::step`] runs it, can change only scalar
    /// registers and the position: arithmetic, loads, jumps and branches.
    /// BREAK, stores and every coprocessor word are not such words. The
    /// step may still refuse one of these, which sets nothing else either.
    fn sets_only_scalars(word: u32) -> bool {
        match word >> 26 {
            // The shifts, JR, JALR and ADD to SLTU.
            0 => matches!(word & 63, 0 | 2..=4 | 6..=9 | 0x20..=0x27 | 0x2a | 0x2b),
            1..=0x0f | 0x20 | 0x21 | 0x23..=0x25 | 0x27 => true,
            _ => false,
        }
    }

    /// Run the word at the PC with no pipeline model. An error leaves it to
    /// be tried again.
    pub(crate) fn step_untimed(&mut self, dpc: &mut dyn DpcPort) -> Result<(), ExecutionExit> {
        let word = self.memory.instruction(self.pc);
        let result = self.step(word, dpc);
        self.empty_pipeline();
        result
            .map(|_| ())
            .map_err(|UnsupportedInstruction { pc, word }| {
                ExecutionExit::RspUnsupportedInstruction { pc, word }
            })
    }

    /// Forget what issued last.
    pub(crate) fn empty_pipeline(&mut self) {
        self.pipeline = Pipeline::default();
    }

    /// Advance DMA over ticks already covered by a whole busy poll.
    #[inline(never)]
    pub(crate) fn advance_poll_dma(
        &mut self,
        ticks: u64,
        ram: crate::hidden_rdram::Rdram<'_>,
        layout: impl FnOnce() -> crate::ri::RdramMap,
        observer: Option<&mut crate::ai_activity::AiObserver>,
    ) -> u64 {
        let (elapsed, writes) =
            self.dma
                .advance_poll(ticks, &mut self.memory, ram.data, ram.hidden, layout);
        if let (Some(range), Some(observer)) = (writes, observer) {
            for offset in range.step_by(crate::sp_dma::BEAT_BYTES as usize) {
                observer.sp_write(offset, ram.data);
            }
        }
        elapsed
    }

    pub(crate) fn enable_cpu_clock(&mut self) {
        self.clock = ExecutionClock::CpuRetirement {
            tick_pending: false,
        };
    }

    pub(crate) fn cpu_clock_active(&self) -> bool {
        !self.halted && matches!(self.clock, ExecutionClock::CpuRetirement { .. })
    }

    pub(crate) fn cpu_clock_phase(time: GuestTime) -> bool {
        // Two RSP ticks per three nominal CPU clocks, rounded down.
        time.ticks() % 3 != 1
    }

    /// Offset of the next RSP clock after `now` and distance to the one
    /// after it. Distances alternate between one and two CPU ticks.
    pub(crate) fn clock_offsets(now: GuestTime) -> (u64, u64) {
        match now.ticks() % 3 {
            0 => (2, 1),
            1 => (1, 1),
            _ => (1, 2),
        }
    }

    /// Whether CPU retirement can clock the RSP at no tick: it is halted or
    /// manually clocked, and owes no retried tick.
    pub(crate) fn cpu_clock_idle(&self) -> bool {
        !self.cpu_clock_tick_pending() && !self.cpu_clock_active()
    }

    pub(crate) fn cpu_clock_tick_pending(&self) -> bool {
        matches!(
            self.clock,
            ExecutionClock::CpuRetirement { tick_pending: true }
        )
    }

    /// Record that the pending tick waits only for deferred RDP output to
    /// be published, so it belongs to the tick that already ran.
    pub(crate) fn owe_publication(&mut self) {
        self.publication_owed = self.cpu_clock_tick_pending();
    }

    /// Whether the pending tick waits only for an RDP publication. Unlike
    /// an unsupported instruction, it then runs before the tick reports a
    /// request boundary.
    pub(crate) fn publication_owed(&self) -> bool {
        self.publication_owed
    }

    /// The words this tick issued: none for a pipeline wait, two for a pair.
    /// The retry of a refused second word also counts the pair's first.
    // Keep IMEM fetch out of the CPU loop when the RSP is inactive.
    #[inline(never)]
    pub(crate) fn cpu_clock_tick(&mut self, dpc: &mut dyn DpcPort) -> Result<u64, ExecutionExit> {
        self.cpu_clock_instruction(self.memory.instruction(self.pc), dpc)
    }

    /// Issue the word visible *after* this tick's DMA. Even an otherwise
    /// local instruction cannot be read ahead while IMEM may change.
    /// Advance the next issue offset and spacing through at most `limit`
    /// CPU ticks from the start of the window. Return the issued words,
    /// or None if the caller needs ordinary service on this tick.
    #[inline]
    pub(crate) fn issue_local(
        &mut self,
        next: &mut u64,
        step: &mut u64,
        limit: u64,
    ) -> Option<Result<LocalIssue, ExecutionExit>> {
        let word = self.memory.instruction(self.pc);
        if !self.local_issue(word) {
            return None;
        }
        // MFC0 r, SP_DMA_BUSY with only the destination unspecified.
        if word & 0xffe0_ffff == 0x4000_3000
            && let Some((span, words)) = self.poll_dma_busy(word, limit - *next + 1)
        {
            // A whole lap always returns to the same issue phase.
            *next += span;
            return Some(Ok(LocalIssue { words, poll: true }));
        }
        advance_clocks(next, step, 1);
        Some(
            self.cpu_clock_instruction(word, &mut NoLocalDpc)
                .map(|words| LocalIssue { words, poll: false }),
        )
    }

    /// At a due MFC0 of SP_DMA_BUSY, run whole laps that return to this
    /// read with the same pipeline, branch state and issue phase. Return
    /// CPU ticks covered (including this one) and issued words. The caller
    /// advances DMA through the remaining ticks.
    #[inline]
    fn poll_dma_busy(&mut self, word: u32, ticks: u64) -> Option<(u64, u64)> {
        let r = (word >> 16) & 31;
        if ticks < 6 || r == 0 || self.single_step || !self.pipeline.settled() {
            return None;
        }
        let available = ticks.min(self.dma.busy_with_stable_imem());
        let bne = 0x1400_0000 | (r << 21);
        let covered = match (self.resume_pc, self.taken_slot) {
            // Read, two interlock clocks, BNE back to the read, NOP slot
            // and taken-branch idle. Six RSP clocks take nine CPU ticks.
            (None, false)
                if available >= 9
                    && self.memory.instruction((self.pc + 4) & Self::PC_MASK) == bne | 0xfffe
                    && self.memory.instruction((self.pc + 8) & Self::PC_MASK) == 0 =>
            {
                let laps = available / 9;
                (laps * 9, laps * 3)
            }
            // Read in the slot, taken-branch idle, one interlock clock,
            // then BNE back to itself. That leaves this same slot due.
            // Check the saved target as well as the current IMEM word.
            (Some(target), true)
                if available >= 6
                    && target == self.pc.wrapping_sub(4) & Self::PC_MASK
                    && self.memory.instruction(target) == bne | 0xffff =>
            {
                let laps = available / 6;
                (laps * 6, laps * 2)
            }
            _ => return None,
        };
        // A lap ends at the read outside a slot after the taken slot, or
        // at the read in the slot after the branch.
        self.pipeline.settle_after(!self.taken_slot);
        self.write_register(r as usize, 1);
        Some(covered)
    }

    fn cpu_clock_instruction(
        &mut self,
        word: u32,
        dpc: &mut dyn DpcPort,
    ) -> Result<u64, ExecutionExit> {
        self.publication_owed = false;
        let result = self.issue_words(word, dpc);
        self.clock = ExecutionClock::CpuRetirement {
            tick_pending: result.is_err(),
        };
        result.map_err(|UnsupportedInstruction { pc, word }| {
            ExecutionExit::RspUnsupportedInstruction { pc, word }
        })
    }

    fn issue_words(
        &mut self,
        word: u32,
        dpc: &mut dyn DpcPort,
    ) -> Result<u64, UnsupportedInstruction> {
        // A branch idle or interlock can take the whole clock without
        // fetching a possible partner.
        if self.pipeline.spend_idle() {
            return Ok(0);
        }
        let Some(issue) = self.pipeline.pending(word, self.pc, self.pair_candidate()) else {
            return Ok(0);
        };
        // A refused second word left its committed first word uncounted.
        let mut words = 1 + u64::from(self.pipeline.owes_second());
        let slot = self.taken_slot;
        self.step(word, dpc)?;
        self.pipeline.commit(issue, slot);
        if self.pipeline.owes_second() {
            // Commit each word separately. On refusal only the second
            // retries, still using live IMEM and the same issue clock.
            let word = self.memory.instruction(self.pc);
            let partner = self
                .pipeline
                .pending(word, self.pc, None)
                .expect("an owed second word issues at once");
            self.step(word, dpc)?;
            self.pipeline.commit(partner, false);
            words = 2;
        }
        if self.halted {
            self.pipeline.halt();
        }
        Ok(words)
    }

    #[inline]
    pub(crate) fn local_clock_ready(&self) -> bool {
        matches!(
            self.clock,
            ExecutionClock::CpuRetirement {
                tick_pending: false
            }
        ) && !self.halted
            && !self.single_step
            && !self.dma_active()
    }

    /// SP register reads, DMA address setup and semaphore effects
    /// stay inside the RSP. This says nothing about future fetches.
    /// Length writes start DMA, and status writes can signal or halt.
    /// Leave those, DPC moves, malformed COP0 moves and BREAK to a full tick.
    fn local_word(word: u32) -> bool {
        match word >> 26 {
            0 => word & 63 != 0x0d,
            0x10 => {
                let register = (word >> 11) & 31;
                let rs = (word >> 21) & 31;
                word & 0x7ff == 0 && matches!((register, rs), (0..=7, 0) | (0 | 1 | 7, 4))
            }
            _ => true,
        }
    }

    /// The word after the PC when the word at the PC may pair with it:
    /// not in a delay slot or single-step.
    fn pair_candidate(&self) -> Option<u32> {
        (self.resume_pc.is_none() && !self.single_step)
            .then(|| self.memory.instruction((self.pc + 4) & Self::PC_MASK))
    }

    /// Whether `word` at the PC, with any word paired with it, is local.
    #[inline]
    fn local_issue(&self, word: u32) -> bool {
        // A local scalar can only pair with a VU computation, which is
        // always local. A VU computation may pair with a non-local SU.
        if !vector_compute(word) {
            return Self::local_word(word);
        }
        self.pair_candidate().is_none_or(|next| {
            Self::local_word(next) || self.pipeline.pair(word, self.pc, Some(next)).is_none()
        })
    }

    /// Whether [`Self::run_local_clocks`] would clock the next issue.
    pub(crate) fn next_issue_local(&self) -> bool {
        self.local_clock_ready() && self.local_issue(self.memory.instruction(self.pc))
    }

    /// Advance the local prefix of an idle or stalled CPU window. The caller
    /// already bounded time and established that the CPU and devices cannot
    /// observe it.
    pub(crate) fn run_local_clocks(
        &mut self,
        now: GuestTime,
        limit: u64,
        blocks: &mut Blocks,
    ) -> (u64, Option<ExecutionExit>) {
        self.run_local_clocks_reading::<true>(now, limit, blocks, None)
    }

    /// Like [`Self::run_local_clocks`], also issuing DPC_CURRENT reads
    /// from `current`, which must hold until the end of the window.
    pub(crate) fn run_local_clocks_with_current(
        &mut self,
        now: GuestTime,
        limit: u64,
        blocks: &mut Blocks,
        current: &crate::dp::CurrentView,
    ) -> (u64, Option<ExecutionExit>) {
        let current = current.known().then_some(current);
        self.run_local_clocks_reading::<true>(now, limit, blocks, current)
    }

    // Tests also instantiate the ordinary single-issue path.
    #[cfg(test)]
    fn run_local_clocks_mode<const BATCH_VECTORS: bool>(
        &mut self,
        now: GuestTime,
        limit: u64,
        blocks: &mut Blocks,
    ) -> (u64, Option<ExecutionExit>) {
        self.run_local_clocks_reading::<BATCH_VECTORS>(now, limit, blocks, None)
    }

    fn run_local_clocks_reading<const BATCH_VECTORS: bool>(
        &mut self,
        now: GuestTime,
        limit: u64,
        blocks: &mut Blocks,
        current: Option<&crate::dp::CurrentView>,
    ) -> (u64, Option<ExecutionExit>) {
        debug_assert!(self.local_clock_ready());
        let (mut next, mut step) = Self::clock_offsets(now);
        #[cfg(feature = "native-rsp")]
        let mut follows_block = false;
        let mut kept: [Option<PollLap>; 2] = [None; 2];
        while next <= limit {
            let mut word = self.memory.instruction(self.pc);
            #[cfg(feature = "native-rsp")]
            {
                // A block exit is a useful entry point for a vector loop.
                // Leave other vector starts to batching so short windows
                // don't fill the cache with suffixes of the same loop.
                if blocks::may_start(word)
                    && (follows_block || !vector_compute(word))
                    && self.resume_pc.is_none()
                    && !self.taken_slot
                    && let Some(clocks) = self.try_block(blocks, clocks_until(limit, next, step))
                {
                    advance_clocks(&mut next, &mut step, clocks);
                    follows_block = true;
                    continue;
                }
                follows_block = false;
            }
            if BATCH_VECTORS
                && vector_compute(word)
                && limit - next >= 3
                && self.resume_pc.is_none()
                && !self.taken_slot
                && self.pipeline.issue_ready()
            {
                let (issued, fallback) =
                    self.try_local_vector_run(word, &mut next, &mut step, limit);
                blocks.record_outside(issued, 0);
                let Some(fallback) = fallback else {
                    break;
                };
                word = fallback;
            }
            let mut repeats = None;
            let issued = if self.local_issue(word) {
                self.cpu_clock_instruction(word, &mut NoLocalDpc)
            } else if let Some(view) = current.filter(|_| current_read(word)) {
                let tick = now.ticks() + next;
                let (pc, poll) = (self.pc, !self.taken_slot && self.resume_pc.is_none());
                // A DPC_CURRENT read is scalar: any partner is a local
                // vector computation.
                let issued = self.cpu_clock_instruction(word, &mut CurrentDpc { view, tick });
                if issued == Ok(1) && poll {
                    repeats =
                        self.repeat_current_polls(pc, word, view, tick, next, limit, &mut kept);
                }
                issued
            } else {
                return (next - 1, None);
            };
            match issued {
                Ok(issued) => blocks.record_tick(issued),
                Err(exit) => return (next, Some(exit)),
            }
            next += step;
            step = 3 - step;
            if let Some((ticks, words)) = repeats {
                next += ticks;
                blocks.record_outside(words, 0);
            }
        }
        (limit, None)
    }

    /// After a DPC_CURRENT read at `pc` at `tick` that starts a
    /// [`CurrentPoll`], find how many later laps would repeat the last
    /// ones. `kept` holds the states after the reads one and two laps back
    /// while every lap since has returned, so each read since returned
    /// this read's value. When the state and issue phase now equal one of
    /// those, each later lap or pair of laps issues the same words in the
    /// same clocks, ending in this state, as long as CURRENT still reads
    /// the same at its read. DMEM and IMEM don't change during a local
    /// run. Return the CPU ticks and words of the laps to skip, which end
    /// just after a read that saw that value.
    #[allow(clippy::too_many_arguments)]
    fn repeat_current_polls(
        &self,
        pc: u16,
        word: u32,
        view: &crate::dp::CurrentView,
        tick: u64,
        next: u64,
        limit: u64,
        kept: &mut [Option<PollLap>; 2],
    ) -> Option<(u64, u64)> {
        let Some(poll) = CurrentPoll::at(&self.memory, pc, word)
            .filter(|poll| poll.returns(&self.registers, &self.memory))
        else {
            *kept = [None; 2];
            return None;
        };
        let here = PollLap {
            pc,
            next,
            registers: self.registers,
            pipeline: self.pipeline,
        };
        // The issue phase repeats after an even number of RSP clocks,
        // which is a multiple of 3 CPU ticks.
        let repeat = (1..).zip(*kept).find_map(|(laps, earlier)| {
            let earlier = earlier.filter(|earlier| {
                earlier.pc == here.pc
                    && (next - earlier.next).is_multiple_of(3)
                    && earlier.registers == here.registers
                    && earlier.pipeline == here.pipeline
            })?;
            Some((next - earlier.next, laps * poll.words))
        });
        *kept = [Some(here), kept[0]];
        let (period, words) = repeat?;
        let steady = view.steady_through(tick).saturating_sub(tick) / period;
        let repeats = steady.min((limit - next) / period);
        // The kept states recur as many laps later.
        for lap in kept.iter_mut().flatten() {
            lap.next += repeats * period;
        }
        #[cfg(test)]
        SKIPPED_POLL_LAPS.with(|skipped| skipped.set(skipped.get() + repeats));
        (repeats != 0).then_some((repeats * period, repeats * words))
    }

    pub(crate) fn manually_clocked(&self) -> bool {
        matches!(self.clock, ExecutionClock::Manual)
    }

    pub(crate) fn run(&mut self, budget: u64, dpc: &mut dyn DpcPort) -> RspRunReport {
        if self.halted {
            return RspRunReport {
                exit: RspExit::Halted,
                retired: 0,
            };
        }
        for retired in 0..budget {
            let step = self.step(self.memory.instruction(self.pc), dpc);
            if step.is_ok() && dpc.output_pending() {
                return RspRunReport {
                    exit: RspExit::RdpOutputPending,
                    retired: retired + 1,
                };
            }
            match step {
                Ok(false) if self.halted => {
                    return RspRunReport {
                        exit: RspExit::Halted,
                        retired: retired + 1,
                    };
                }
                Ok(false) => {}
                Ok(true) => {
                    return RspRunReport {
                        exit: RspExit::Break,
                        retired: retired + 1,
                    };
                }
                Err(UnsupportedInstruction { pc, word }) => {
                    return RspRunReport {
                        exit: RspExit::UnsupportedInstruction { pc, word },
                        retired,
                    };
                }
            }
        }
        RspRunReport {
            exit: RspExit::BudgetExhausted,
            retired: budget,
        }
    }

    fn step(&mut self, word: u32, dpc: &mut dyn DpcPort) -> Result<bool, UnsupportedInstruction> {
        let pc = self.pc;
        let unsupported = UnsupportedInstruction { pc, word };
        let opcode = word >> 26;
        if self.single_step && matches!(opcode, 1 | 4..=7) {
            // Conditional branches can choose the wrong path in hardware SSTEP.
            return Err(unsupported);
        }
        let rs = ((word >> 21) & 31) as usize;
        let rt = ((word >> 16) & 31) as usize;
        let left = self.registers[rs];
        let right = self.registers[rt];
        let immediate = u32::from(word as u16);
        let offset = i32::from(word as i16);
        let address = left.wrapping_add_signed(offset);
        if let Some(camera) = self.memory.camera.as_mut() {
            camera.step(word, left);
        }
        let slot_pc = pc.wrapping_add(4) & Self::PC_MASK;
        let link_pc = slot_pc.wrapping_add(4) & Self::PC_MASK;
        let mut next_slot = None;
        let mut taken = false;
        let mut broke = false;

        match opcode {
            0 if word & 63 == 0x0d => broke = true,
            0 => {
                let rd = ((word >> 11) & 31) as usize;
                match word & 63 {
                    0x08 if self.resume_pc.is_none() && word & 0x001f_ffc0 == 0 => {
                        next_slot = Some(left as u16 & Self::PC_MASK);
                        taken = true;
                    }
                    0x09 if self.resume_pc.is_none() && word & 0x001f_07c0 == 0 => {
                        next_slot = Some(left as u16 & Self::PC_MASK);
                        taken = true;
                        self.write_register(rd, u32::from(link_pc));
                    }
                    _ => {
                        let value = Self::scalar_alu(word, left, right).ok_or(unsupported)?;
                        self.write_register(rd, value);
                    }
                }
            }
            2 | 3 if self.resume_pc.is_none() => {
                next_slot = Some((word << 2) as u16 & Self::PC_MASK);
                taken = true;
                if opcode == 3 {
                    self.write_register(31, u32::from(link_pc));
                }
            }
            1 | 4..=7 if self.resume_pc.is_none() => {
                let signed = left as i32;
                taken = match (opcode, rt) {
                    (1, 0 | 16) => signed < 0,
                    (1, 1 | 17) => signed >= 0,
                    (4, _) => left == right,
                    (5, _) => left != right,
                    (6, 0) => signed <= 0,
                    (7, 0) => signed > 0,
                    _ => return Err(unsupported),
                };
                if opcode == 1 && rt >= 16 {
                    self.write_register(31, u32::from(link_pc));
                }
                let resume = if taken {
                    slot_pc.wrapping_add((offset * 4) as u16)
                } else {
                    link_pc
                };
                next_slot = Some(resume & Self::PC_MASK);
            }
            8 | 9 => self.write_register(rt, left.wrapping_add_signed(offset)),
            0x0a => self.write_register(rt, u32::from((left as i32) < offset)),
            0x0b => self.write_register(rt, u32::from(left < offset as u32)),
            0x0c => self.write_register(rt, left & immediate),
            0x0d => self.write_register(rt, left | immediate),
            0x0e => self.write_register(rt, left ^ immediate),
            0x0f if rs == 0 => self.write_register(rt, immediate << 16),
            0x10 if word & 0x7ff == 0 => match ((word >> 11) & 31, rs) {
                // In SSTEP the delayed COP0 writeback is lost. MFC0 observes
                // the sequential IMEM word index instead of the register.
                (0..=7, 0) if self.single_step => {
                    // The anomalous readback is unqualified at the IMEM wrap.
                    if pc == Self::PC_MASK {
                        return Err(unsupported);
                    }
                    self.write_register(rt, u32::from(slot_pc) / 4);
                }
                (0..=7, 4) if self.single_step => {}
                (register @ 0..=7, 0) => {
                    let address = PhysicalAddress(Self::SP_REGISTER_BASE + 4 * register);
                    let value = self.read_reg(address).expect("covered RSP COP0 read");
                    self.write_register(rt, value);
                }
                (register @ 0..=7, 4) => {
                    let address = PhysicalAddress(Self::SP_REGISTER_BASE + 4 * register);
                    let span = self.dma.requested_span(4 * register, right);
                    if span.is_some_and(|span| dpc.refuse_dma(span))
                        || !self.write_reg(address, right)
                    {
                        return Err(unsupported);
                    }
                    if span.is_some() {
                        dpc.dma_started(right);
                    }
                }
                // $c8–$c15 are the DPC registers in CPU order. A single-stepped
                // DPC move is unqualified.
                (register @ 8..=15, 0) if !self.single_step => {
                    let value = dpc.read(4 * (register - 8)).ok_or(unsupported)?;
                    self.write_register(rt, value);
                }
                (register @ 8..=15, 4) if !self.single_step => {
                    if !dpc.write(
                        4 * (register - 8),
                        right,
                        &self.memory,
                        self.dma.rdram_spans(),
                    ) {
                        return Err(unsupported);
                    }
                }
                _ => return Err(unsupported),
            },
            0x12 if rs & 16 != 0 => {
                if !self.vector.execute(word) {
                    return Err(unsupported);
                }
            }
            0x12 if word & 0x7f == 0 => match move_vector(&mut self.vector, word, right) {
                Some(Some(value)) => self.write_register(rt, value),
                Some(None) => {}
                None => return Err(unsupported),
            },
            0x20 => self.write_register(
                rt,
                i8::from_be_bytes(self.memory.read_dmem(address)) as i32 as u32,
            ),
            0x21 => self.write_register(
                rt,
                i16::from_be_bytes(self.memory.read_dmem(address)) as i32 as u32,
            ),
            0x23 | 0x27 => {
                self.write_register(rt, u32::from_be_bytes(self.memory.read_dmem(address)));
            }
            0x24 => {
                self.write_register(rt, u8::from_be_bytes(self.memory.read_dmem(address)).into())
            }
            0x25 => self.write_register(
                rt,
                u16::from_be_bytes(self.memory.read_dmem(address)).into(),
            ),
            0x28 => self.memory.write_dmem(address, &[right as u8]),
            0x29 => self
                .memory
                .write_dmem(address, &(right as u16).to_be_bytes()),
            0x2b => self.memory.write_dmem(address, &right.to_be_bytes()),
            0x32 | 0x3a if self.transfer_vector_memory(word) => {}
            _ => return Err(unsupported),
        }

        self.pc = self.resume_pc.unwrap_or(slot_pc);
        self.resume_pc = next_slot;
        self.taken_slot = taken;
        self.halted |= self.single_step || broke;
        if broke {
            #[cfg(feature = "graphics-tasks")]
            self.memory.tasks.broke(self.signals);
            self.broke = true;
            self.interrupt_pending |= self.interrupt_on_break;
        }
        Ok(broke)
    }

    /// LWC2 or SWC2 data effects only, with the live base register.
    #[inline(always)]
    fn transfer_vector_memory(&mut self, word: u32) -> bool {
        let base = self.registers[((word >> 21) & 31) as usize];
        transfer_vector(&mut self.vector, &mut self.memory, base, word)
    }

    fn scalar_alu(word: u32, left: u32, right: u32) -> Option<u32> {
        let shift = (word >> 6) & 31;
        let shift_register = left & 31;
        let rs_is_zero = word & 0x03e0_0000 == 0;
        let value = match word & 63 {
            0x00 if rs_is_zero => right << shift,
            0x02 if rs_is_zero => right >> shift,
            0x03 if rs_is_zero => ((right as i32) >> shift) as u32,
            0x04 if shift == 0 => right << shift_register,
            0x06 if shift == 0 => right >> shift_register,
            0x07 if shift == 0 => ((right as i32) >> shift_register) as u32,
            0x20 | 0x21 if shift == 0 => left.wrapping_add(right),
            0x22 | 0x23 if shift == 0 => left.wrapping_sub(right),
            0x24 if shift == 0 => left & right,
            0x25 if shift == 0 => left | right,
            0x26 if shift == 0 => left ^ right,
            0x27 if shift == 0 => !(left | right),
            0x2a if shift == 0 => u32::from((left as i32) < (right as i32)),
            0x2b if shift == 0 => u32::from(left < right),
            _ => return None,
        };
        Some(value)
    }

    fn write_register(&mut self, index: usize, value: u32) {
        if index != 0 {
            self.registers[index] = value;
        }
    }

    pub(crate) fn hash_state(&self, hash: &mut Sha256) {
        hash.update(self.memory.bytes());
        hash.update(self.pc.to_be_bytes());
        hash.update(self.status().to_be_bytes());
        hash.update([u8::from(self.semaphore)]);
        for value in self.registers {
            hash.update(value.to_be_bytes());
        }
        hash.update([u8::from(self.resume_pc.is_some())]);
        if let Some(pc) = self.resume_pc {
            hash.update(pc.to_be_bytes());
        }
        self.vector.hash_state(hash);
        self.dma.hash_state(hash);
        if self.interrupt_pending {
            hash.update(b"SPIR\0");
        }
        if self.taken_slot || !self.pipeline.is_idle() {
            let mut pipeline = b"SPPL\0".to_vec();
            self.pipeline.encode(&mut pipeline);
            pipeline.push(u8::from(self.taken_slot));
            hash.update(pipeline);
        }
        if let ExecutionClock::CpuRetirement { tick_pending } = self.clock {
            hash.update(b"SPCK\0");
            hash.update([u8::from(tick_pending)]);
        }
    }
}

/// RSP clocks due at CPU ticks `next`, `next + step`, `next + 3`, ... up to
/// `limit`. The following clock is 1 or 2 CPU ticks away. After each pair
/// the same phase repeats 3 CPU ticks later.
fn clocks_until(limit: u64, next: u64, step: u64) -> u64 {
    let remaining = limit - next;
    2 * (remaining / 3) + 1 + u64::from(remaining % 3 >= step)
}

/// Move `next` and `step` past `clocks` RSP clocks.
fn advance_clocks(next: &mut u64, step: &mut u64, clocks: u64) {
    *next += 3 * (clocks / 2);
    if !clocks.is_multiple_of(2) {
        *next += *step;
        *step = 3 - *step;
    }
}

/// LWC2 or SWC2 data effects with base register value `left`.
#[inline(always)]
fn transfer_vector(
    vector: &mut VectorUnit,
    memory: &mut SpLocalMemory,
    left: u32,
    word: u32,
) -> bool {
    let opcode = word >> 26;
    let rt = ((word >> 16) & 31) as usize;
    let subtype = (word >> 11) & 31;
    let offset = ((word << 25) as i32) >> 25; // signed seven-bit displacement
    let width = match subtype {
        0..=3 => 1usize << subtype,
        4 | 5 | 8..=11 => 16,
        6 | 7 => 8,
        _ => return false,
    };
    let address = left.wrapping_add_signed(offset * width as i32);
    let element = ((word >> 7) & 15) as usize;
    match (opcode, subtype) {
        (0x32, 0..=3) => {
            vector.load_bytes(memory, rt, element, address, width);
        }
        (0x3a, 0..=3) => {
            vector.store_bytes(memory, rt, element, address, width);
        }
        (0x32, 4 | 5) => {
            vector.load_quad(memory, rt, element, address, subtype == 5);
        }
        (0x3a, 4 | 5) => {
            vector.store_quad(memory, rt, element, address, subtype == 5);
        }
        (0x32, 6..=8) => {
            vector.load_packed(memory, rt, element, address, subtype);
        }
        (0x3a, 6 | 7) => {
            vector.store_packed(memory, rt, element, address, subtype == 7);
        }
        (0x3a, 8) => {
            vector.store_half_vector(memory, rt, element, address);
        }
        (0x32, 9) => {
            vector.load_fractional(memory, rt, element, address);
        }
        (0x3a, 9) => {
            vector.store_fractional(memory, rt, element, address);
        }
        (0x32, 10) => {} // The LWV encoding retires without a transfer.
        (0x3a, 10) => {
            vector.store_whole(memory, rt, element, address);
        }
        (0x32, 11) => {
            vector.load_transposed(memory, rt, element, address);
        }
        (0x3a, 11) => {
            vector.store_transposed(memory, rt, element, address);
        }
        _ => return false,
    }
    true
}

/// MFC2, CFC2, MTC2 or CTC2 with RT holding `right`: `Some` of the value
/// for RT, if the move writes one, or `None` for another COP2 move.
#[inline(always)]
fn move_vector(vector: &mut VectorUnit, word: u32, right: u32) -> Option<Option<u32>> {
    let register = ((word >> 11) & 31) as usize;
    let byte = ((word >> 7) & 15) as usize;
    Some(match (word >> 21) & 31 {
        0 => Some(vector.read_scalar(register, byte)),
        2 => Some(vector.read_control(register)),
        4 => {
            vector.write_scalar(register, byte, right);
            None
        }
        6 => {
            vector.write_control(register, right);
            None
        }
        _ => return None,
    })
}
