// SPDX-License-Identifier: GPL-3.0-or-later

//! Passing whole rounds of a thread that waits by yielding to itself.
//!
//! The operating system saves the thread, finds it next in the queue, loads it
//! again and returns to it, thousands of times a field. A burst can pass
//! rounds of its own ([`super::burst`]), but this one takes exact steps for
//! stores to MI's interrupt mask and some moves of COP0 registers.
//!
//! So this looks at the machine after an ERET, which also takes an exact step
//! while rounds are followed or about to be. A round leads back to the same
//! PC and repeats if it changed nothing that it can read, met no device and
//! took only the steps that [`repeats`] names. Then every later round does the
//! same up to the next edge of a device, the timer or the request, and passes
//! without running.
//!
//! A running RSP goes ahead for this, and rounds pass up to the first word that
//! could be noticed. The round that meets it runs. What repeats after it is the
//! same as before, unless the word wrote or drew over memory that a round
//! reads. A round that fills no line, creates none and runs no word from outside
//! them reads only lines that the caches hold.

use std::ops::Range;

use super::{FastState, burst::LINE};
use crate::cop0::Cop0;
use crate::{
    GuestTime, RunRequest,
    hidden_rdram::WRITTEN_PAGE_BYTES,
    machine::{HiLo, Machine},
};

/// Host state. It never changes a guest result.
pub(crate) struct Yields {
    /// Start of the slice, which is also when the devices last caught up.
    pub(super) slice: u64,
    /// The current round can't repeat, whatever it leaves.
    pub(super) broken: bool,
    /// The RSP ran a word in the current round that could be noticed. The
    /// devices may have caught up for that alone, which rounds that pass don't.
    pub(super) rsp_acted: bool,
    /// When the devices caught up in the current round, and how often. A
    /// store to MI's mask has them do so before it and after it.
    syncs: [u64; 4],
    synced: usize,
    /// Where the rounds followed start, or [`Self::NOWHERE`].
    pc: u64,
    /// ERETs that can still lead elsewhere, or back with a change.
    tries: u32,
    /// When to follow another PC, and how long to wait after that one fails.
    pub(super) due: u64,
    pause: u64,
    gpr: [u64; 32],
    kept: Option<Box<Kept>>,
    /// Pages that were in the record of written ones before this round, which
    /// starts it empty. They go back at the end of the request.
    written: Vec<u64>,
    /// Those of this round, while the RSP writes.
    aside: Vec<u64>,
}

/// A round that repeats.
#[derive(Clone, Copy)]
struct Round {
    ticks: u64,
    instructions: u64,
    /// How long before its end the devices caught up, and how often.
    syncs: [u64; 4],
    synced: usize,
}

impl Round {
    /// The last time before `due`, and the first from then on, at which rounds
    /// that follow one that ended at `end` have the devices catch up.
    fn syncs_around(&self, due: u64, end: u64) -> (u64, u64) {
        self.syncs[..self.synced]
            .iter()
            .fold((0, u64::MAX), |(before, after), sync| {
                let first = end - sync;
                let next = first + (due - first).div_ceil(self.ticks) * self.ticks;
                (before.max(next - self.ticks), after.min(next))
            })
    }
}

/// What a round can read, at its start.
struct Kept {
    time: u64,
    retired: u64,
    /// The next device edge.
    edge: u64,
    round: Option<Round>,
    state: State,
    /// Every page that a round writes, and its bytes.
    written: Vec<u64>,
    pages: Vec<u8>,
    lines: Lines,
    /// Every page with a line in those records.
    held: Vec<u64>,
}

/// The records of the caches and of recent stores.
struct Lines {
    fetched: Vec<u32>,
    data: Vec<u32>,
    unwritten: Vec<[u8; 16]>,
    posted: Vec<u32>,
    posted_old: Vec<[u8; 16]>,
}

impl Lines {
    fn of(fast: &FastState) -> Self {
        let posts = fast.posts as usize;
        Self {
            fetched: fast.fetched.clone(),
            data: fast.data.clone(),
            unwritten: fast.unwritten.clone(),
            posted: fast.posted[..posts].to_vec(),
            posted_old: fast.posted_old[..posts].to_vec(),
        }
    }

    fn same(&self, fast: &FastState) -> bool {
        let posts = fast.posts as usize;
        self.fetched == fast.fetched
            && self.data == fast.data
            && self.unwritten == fast.unwritten
            && self.posted == fast.posted[..posts]
            && self.posted_old == fast.posted_old[..posts]
    }
}

/// All state of the CPU, MI and [`super::FastState`] but the registers, Random
/// and [`Lines`]. Much of it can only differ if something else here does too.
#[derive(PartialEq)]
struct State {
    hi_lo: HiLo,
    cop1: crate::cop1::Cop1,
    cop0: Cop0,
    stall: Option<crate::cpu_stall::CpuStall>,
    /// Equal ones are empty: these steps add none, and the buffer drains.
    stores: [u8; 4],
    mi: Option<crate::mi::MipsInterface>,
    interrupts: u8,
    rsp_runs: bool,
    /// How long the slice has run.
    slice: u64,
}

impl Default for Yields {
    fn default() -> Self {
        Self {
            slice: 0,
            broken: false,
            rsp_acted: false,
            syncs: [0; 4],
            synced: 0,
            pc: Self::NOWHERE,
            tries: 0,
            due: 0,
            pause: Self::PAUSE,
            gpr: [0; 32],
            kept: None,
            written: Vec::new(),
            aside: Vec::new(),
        }
    }
}

impl Yields {
    /// Not a multiple of four.
    const NOWHERE: u64 = 1;
    const TRIES: u32 = 8;
    /// The pause after a failure doubles between these, in ticks. A try costs
    /// some microseconds of host time, and a field has 1.5 million ticks.
    const PAUSE: u64 = 1 << 12;
    const LONGEST_PAUSE: u64 = 1 << 18;
    /// A context, the thread's stack and the queues.
    const PAGES: u32 = 8;

    /// The pages kept out of the record of written ones.
    #[cfg(feature = "graphics-tasks")]
    pub(crate) fn pages_aside(&self) -> &[u64] {
        &self.written
    }

    /// For how long an ERET needs no look at the machine, if at all.
    pub(super) fn ignores_returns_for(&self, now: u64) -> Option<u64> {
        let time = self.due.checked_sub(now)?;
        (time != 0 && !self.follows()).then_some(time)
    }

    pub(super) fn follows(&self) -> bool {
        self.pc != Self::NOWHERE
    }

    /// The RSP is about to write `span`, which doesn't count as written by the
    /// round.
    pub(super) fn before_rsp_write(
        &mut self,
        fast: &FastState,
        span: &Range<usize>,
        pages: &mut [u64],
    ) {
        let reaches = |kept: &Kept| {
            (span.start / WRITTEN_PAGE_BYTES..span.end.div_ceil(WRITTEN_PAGE_BYTES)).any(|page| {
                // A transfer can run past the end of memory.
                let pages = kept.held.get(page / 64).copied().unwrap_or(0);
                pages >> (page % 64) & 1 != 0
            }) && fast
                .lines_held()
                .any(|line| line.start < span.end && span.start < line.end)
        };
        if self.kept.as_deref().is_some_and(reaches) {
            self.kept = None;
        }
        self.aside.clear();
        self.aside.extend(pages.iter_mut().map(std::mem::take));
    }

    pub(super) fn after_rsp_write(&mut self, pages: &mut [u64]) {
        for ((all, page), own) in self.written.iter_mut().zip(pages).zip(&self.aside) {
            *all |= std::mem::replace(page, *own);
        }
    }
}

impl FastState {
    /// The physical lines in the records of the caches.
    fn lines_held(&self) -> impl Iterator<Item = Range<usize>> {
        let lines = |held: u32, bytes: usize| {
            let line = (held as usize).checked_sub(1)?;
            Some(line * bytes..(line + 1) * bytes)
        };
        let code = self.fetched.iter().filter_map(move |&held| lines(held, 32));
        let data = self
            .data
            .iter()
            .filter_map(move |held| lines(held & LINE, 16));
        code.chain(data)
    }
}

/// Whether a round with this exact step can repeat: ERET, a move of Status or
/// EPC, a COP1 operation, or LW or SW of MI_INTR_MASK. These read only what
/// [`State`] holds, and take the same time whenever they run. Reads of other
/// RCP registers don't.
pub(super) fn repeats(word: u32, gpr: &[u64; 32]) -> bool {
    match word >> 26 {
        0x10 => {
            word == Cop0::ERET
                || matches!(word >> 21 & 31, 0 | 4)
                    && word & 0x7ff == 0
                    && matches!(word >> 11 & 31, 12 | 14)
        }
        0x11 => true,
        0x23 | 0x2b => super::burst::names_interrupt_mask(word, gpr),
        _ => false,
    }
}

impl Machine {
    /// After an ERET that lets the slice go on. Returns the instructions that
    /// passed.
    pub(super) fn pass_yields(&mut self, request: &RunRequest, retired: u64) -> u64 {
        let (now, pc) = (self.cpu.time.ticks(), self.cpu.pc.0);
        let yields = &mut self.yields;
        if yields.pc != pc {
            if yields.pc != Yields::NOWHERE {
                yields.tries -= 1;
                if yields.tries == 0 {
                    self.give_up_yields();
                }
            } else if now >= yields.due {
                yields.pc = pc;
                yields.tries = Yields::TRIES;
                yields.gpr = self.cpu.gpr;
                self.start_round();
            }
            return 0;
        }
        let same = !yields.broken
            && yields.gpr == self.cpu.gpr
            && self.fast.as_ref().is_some_and(|fast| fast.traffic == 0);
        // Comparing costs far more than asking for room, and most rounds that
        // repeat have none. What is kept stays, and what this round did counts
        // as part of the next one. Several rounds make one longer round.
        let round = self.yields.kept.as_ref().and_then(|kept| kept.round);
        if same && round.is_some_and(|round| self.rounds_with_room(request, retired, round) == 0) {
            self.count_idle_try();
            return 0;
        }
        if !same || !self.compare_round(retired) {
            let yields = &mut self.yields;
            yields.tries -= 1;
            yields.gpr = self.cpu.gpr;
            yields.kept = None;
            if yields.tries == 0 {
                self.give_up_yields();
                return 0;
            }
            if same {
                self.keep_round(retired);
            }
            self.start_round();
            return 0;
        }
        self.start_round();
        let passed = self.pass_rounds(request, retired);
        if passed == 0 {
            self.count_idle_try();
        }
        passed
    }

    /// No round passed. Rounds too long for the time between two edges never do.
    fn count_idle_try(&mut self) {
        if !self.rsp_runs() {
            self.yields.tries -= 1;
            if self.yields.tries == 0 {
                self.give_up_yields();
            }
        }
    }

    /// Forget the rounds followed, at the end of a request.
    pub(super) fn leave_yields(&mut self) {
        if self.yields.pc != Yields::NOWHERE {
            self.start_round();
            let (_, pages) = self.hidden_rdram.as_mut().expect("kept").values_and_pages();
            pages.copy_from_slice(&self.yields.written);
            self.yields.written.fill(0);
            self.yields.pc = Yields::NOWHERE;
            self.yields.kept = None;
        }
    }

    fn rsp_runs(&self) -> bool {
        let rsp = self.rsp.as_ref();
        rsp.is_some_and(crate::rsp::Rsp::cpu_clock_active)
    }

    /// Whether the word at `pc`, which an exact step fetches, is in a line that
    /// the caches hold.
    pub(super) fn holds_code(&self, pc: u64) -> bool {
        let (Some(map), Some(fast)) = (&self.fast_map, &self.fast) else {
            return false;
        };
        let at = map.entries[(pc as u32 >> 12) as usize] & !0xfff | pc as u32 & 0xfff;
        fast.fetched[(pc >> 5) as usize % super::FETCH_LINES] == (at >> 5) + 1
    }

    /// Whether deferred drawing guards a page with a line that a round may read.
    fn drawing_reaches_round(&mut self) -> bool {
        let map = self.fast_map.as_mut().expect("a burst ran");
        map.update(self.dp.as_mut());
        let held = &self.yields.kept.as_ref().expect("compared").held;
        let mut pairs = map.guarded.iter().zip(held);
        map.any_guarded && pairs.any(|((read, write), held)| (read | write) & held != 0)
    }

    /// The devices catch up now.
    pub(super) fn note_sync(&mut self) {
        let yields = &mut self.yields;
        if let Some(sync) = yields.syncs.get_mut(yields.synced) {
            *sync = self.cpu.time.ticks();
        }
        yields.synced = yields.synced.saturating_add(1);
    }

    fn give_up_yields(&mut self) {
        self.leave_yields();
        let yields = &mut self.yields;
        yields.due = self.cpu.time.ticks() + yields.pause;
        yields.pause = (2 * yields.pause).min(Yields::LONGEST_PAUSE);
    }

    fn start_round(&mut self) {
        let hidden = self.hidden_rdram.as_mut();
        let (_, pages) = hidden.expect("the fast engine needs it").values_and_pages();
        let yields = &mut self.yields;
        (yields.broken, yields.rsp_acted, yields.synced) = (false, false, 0);
        self.yields.written.resize(pages.len(), 0);
        for (all, page) in self.yields.written.iter_mut().zip(pages) {
            *all |= std::mem::take(page);
        }
    }

    fn round_state(&self) -> State {
        let now = self.cpu.time.ticks();
        State {
            hi_lo: self.hi_lo,
            cop1: self.cop1,
            cop0: self.cop0.expect("an ERET ran"),
            stall: self.cpu_stall,
            stores: self.store_buffer.remaining(now),
            mi: self.mi,
            interrupts: self.mi_interrupt_sources(),
            rsp_runs: self.rsp_runs(),
            slice: now - self.yields.slice,
        }
    }

    /// Keep what the next round starts from, with the pages that the last one
    /// wrote.
    fn keep_round(&mut self, retired: u64) {
        let hidden = self.hidden_rdram.as_mut();
        let (_, written) = hidden.expect("the fast engine needs it").values_and_pages();
        if written.iter().map(|word| word.count_ones()).sum::<u32>() > Yields::PAGES {
            return;
        }
        let written = written.to_vec();
        let mut bytes = Vec::with_capacity(Yields::PAGES as usize * WRITTEN_PAGE_BYTES);
        for page in pages(&written) {
            bytes.extend_from_slice(&self.ram[page]);
        }
        let fast = self.fast.as_ref().expect("the fast engine runs");
        let mut held = vec![0; written.len()];
        let mut last = usize::MAX;
        fast.lines_held().for_each(|line| {
            let page = line.start / WRITTEN_PAGE_BYTES;
            // Most lines are in the same page as the one before.
            if page != last
                && let Some(word) = held.get_mut(page / 64)
            {
                *word |= 1 << (page % 64);
            }
            last = page;
        });
        self.yields.kept = Some(Box::new(Kept {
            time: self.cpu.time.ticks(),
            retired,
            edge: self.device_deadlines.idle,
            round: None,
            state: self.round_state(),
            written,
            pages: bytes,
            lines: Lines::of(fast),
            held,
        }));
    }

    /// Whether everything is as at the kept start of a round.
    fn compare_round(&mut self, retired: u64) -> bool {
        let Some(mut kept) = self.yields.kept.take() else {
            return false;
        };
        let hidden = self.hidden_rdram.as_mut();
        let (_, written) = hidden.expect("the fast engine needs it").values_and_pages();
        let mut pairs = kept.written.iter().zip(&*written);
        if pairs.any(|(kept, now)| now & !kept != 0) {
            return false;
        }
        let mut state = self.round_state();
        // Nothing in a round reads Random.
        state.cop0.tlb.take_random(&kept.state.cop0.tlb);
        let fast = self.fast.as_ref().expect("the fast engine runs");
        let same = state == kept.state
            && kept.lines.same(fast)
            && pages(&kept.written)
                .zip(kept.pages.as_chunks::<WRITTEN_PAGE_BYTES>().0)
                .all(|(page, bytes)| self.ram[page] == *bytes);
        if !same {
            return false;
        }
        let now = self.cpu.time.ticks();
        let edge = self.device_deadlines.idle;
        // A device that acted may have done so for this round alone.
        if edge == kept.edge && now < edge && !self.yields.rsp_acted {
            kept.round = Some(Round {
                ticks: now - kept.time,
                instructions: retired - kept.retired,
                syncs: self.yields.syncs.map(|sync| now.saturating_sub(sync)),
                synced: self.yields.synced,
            });
        }
        (kept.time, kept.retired, kept.edge) = (now, retired, edge);
        self.yields.kept = Some(kept);
        true
    }

    /// How many rounds like this one can pass now, if it repeats.
    fn rounds_with_room(&mut self, request: &RunRequest, retired: u64, round: Round) -> u64 {
        let Round {
            ticks,
            instructions,
            ..
        } = round;
        // The slice goes on past AI samples. Between the rounds they find what
        // they would within one, unless a round writes what the AI plays.
        let playing = self
            .cartridge_ai
            .as_ref()
            .and_then(|ai| ai.rdram_spans()[0]);
        let playing = playing.map_or(0..0, |(start, bytes, _)| {
            start as usize..start as usize + bytes as usize
        });
        let kept = self.yields.kept.as_ref().expect("a round");
        let passes_samples = round.synced <= round.syncs.len()
            && pages(&kept.written)
                .all(|page| page.end <= playing.start || playing.end <= page.start);
        let now = self.cpu.time.ticks();
        let rests = self.rcp_rests(self.cpu.time);
        let mut edge = self
            .slice_edge(self.cpu.time, rests)
            .min(request.event_at.map_or(u64::MAX, GuestTime::ticks));
        if !passes_samples {
            edge = edge.min(self.device_deadlines.idle);
        }
        if self.rsp_runs() {
            // Two rounds have to fit, as below.
            if edge <= now + 2 * ticks || self.drawing_reaches_round() {
                return 0;
            }
            edge = edge.min(self.rsp_unnoticed_until(edge));
        }
        let budget = request.instruction_budget - retired;
        // An exact step closes the open RDRAM row of the bank that it came
        // from. VI reads can open one there again as they pass. So the last
        // round before the edge runs, and closes it before anything looks.
        let rounds = (edge.saturating_sub(now + 1) / ticks).min(budget / instructions);
        rounds.saturating_sub(1)
    }

    /// Pass the rounds that have room, after one that repeats.
    fn pass_rounds(&mut self, request: &RunRequest, retired: u64) -> u64 {
        let kept = self.yields.kept.as_ref().expect("compared");
        let Some(round) = kept.round else {
            return 0;
        };
        let rounds = self.rounds_with_room(request, retired, round);
        if rounds == 0 {
            return 0;
        }
        let (now, ticks, instructions) = (self.cpu.time.ticks(), round.ticks, round.instructions);
        let (passed, count) = (rounds * ticks, rounds * instructions);
        // The devices last caught up as the round did it, after a store to MI.
        let slice = self.yields.slice + passed;
        // A sample closes the rows that VI reads before it opened, so have
        // them catch up as the rounds would, before and with each sample.
        while self.device_deadlines.idle <= slice {
            let (before, with) = round.syncs_around(self.device_deadlines.idle, now);
            self.catch_up_at(before);
            self.catch_up_at(with);
        }
        self.catch_up_at(slice);
        self.start_slice(GuestTime::from_ticks(slice));
        self.cop0.as_mut().expect("compared").tlb.advance_by(count);
        self.pass_fast_time(now + passed);
        let yields = &mut self.yields;
        (yields.tries, yields.pause, yields.due) = (Yields::TRIES, Yields::PAUSE, 0);
        let kept = yields.kept.as_mut().expect("compared");
        (kept.time, kept.retired) = (now + passed, retired + count);
        kept.edge = self.device_deadlines.idle;
        count
    }

    /// Bring the RSP and the devices to `tick` with the CPU there.
    fn catch_up_at(&mut self, tick: u64) {
        self.cpu.time = GuestTime::from_ticks(tick);
        let ran = self.run_fast_rsp();
        debug_assert!(ran.is_ok() && !self.rdp_output_pending(), "unnoticed words");
        self.catch_up_devices(self.cpu.time);
    }
}

/// The byte ranges of the pages marked.
fn pages(marked: &[u64]) -> impl Iterator<Item = Range<usize>> {
    marked
        .iter()
        .enumerate()
        .flat_map(|(index, &word)| {
            // Each step clears the lowest bit.
            std::iter::successors(Some(word), |word| Some(word & word.wrapping_sub(1)))
                .take_while(|&word| word != 0)
                .map(move |word| 64 * index + word.trailing_zeros() as usize)
        })
        .map(|page| page * WRITTEN_PAGE_BYTES..(page + 1) * WRITTEN_PAGE_BYTES)
}
