// SPDX-License-Identifier: GPL-3.0-or-later

//! A burst: an interpreter for ordinary instructions over live RDRAM words.
//!
//! Each word either completes with the exact architectural result (less the
//! FPU Inexact flag, see [`Burst::compute_in_mode`]) or is refused before any
//! effect, and then goes to the exact step. Refused are every device address but
//! that of MI's interrupt mask in a load, every exception, subnormal, NaN,
//! infinity and reserved encoding, and every COP0 word but reads of Count,
//! writes of EPC, and the moves of Status and ERET that
//! [`Burst::change_status`] allows.

use super::{DATA_LINES, FETCH_LINES, LINE_FILL};
use crate::cop0::Cop0;
use crate::cpu_stall;
#[cfg(feature = "compiled-cpu")]
pub(super) use compiled::{LAYOUT, Posted, Use};

#[cfg(feature = "compiled-cpu")]
use super::compiled::Compiled;
#[cfg(feature = "compiled-cpu")]
mod compiled;
// The path also holds where research/pinch64-hybrid includes this file.
#[path = "burst/modes.rs"]
mod modes;

/// A running RSP can assert SP or submit SyncFull inside a slice. Closing
/// the CPU gate must sample the old line first. Opening it must see a
/// pending request for the Status write hazard (or immediate ERET return).
pub(super) fn changes_rcp_gate(before: u32, after: u32) -> bool {
    let open = |status| Cop0::interrupt_enabled(status, 1 << 10);
    open(before) != open(after)
}

/// Whether a load or store names MI_INTR_MASK.
pub(super) fn names_interrupt_mask(word: u32, gpr: &[u64; 32]) -> bool {
    let base = gpr[(word >> 21 & 31) as usize];
    base.wrapping_add(word as i16 as u64) == 0xffff_ffff_a430_000c
}

/// Whether a new Status only enables or disables interrupts, if by the
/// exception level in kernel mode, and lets in none.
pub(super) fn only_sets_mask(before: u32, after: u32, cause: u32) -> bool {
    let level = if after & Cop0::KSU == 0 { Cop0::EXL } else { 0 };
    (before ^ after) & !(Cop0::IE | Cop0::INTERRUPT_MASK | level) == 0
        && !Cop0::interrupt_enabled(after, cause)
}

pub(super) const PAGES: usize = 1 << 20;
/// Page map flags beside the physical page base.
pub(super) const NO_READ: u32 = 1;
pub(super) const NO_WRITE: u32 = 2;
pub(super) const UNFILLED: u32 = 4;
/// Deferred RDP output is the only reason for `NO_READ` or `NO_WRITE`.
pub(super) const GUARD_READ: u32 = NO_READ << 3;
pub(super) const GUARD_WRITE: u32 = NO_WRITE << 3;

/// The Inexact enable in FCSR. Its cause and flag are bits 12 and 2.
const INEXACT_ENABLE: u32 = 1 << 7;

/// Whether FCSR asks for nearest rounding and leaves Inexact disabled.
#[inline(always)]
pub(super) fn has_fast_fp(fcsr: u32) -> bool {
    fcsr & (3 | INEXACT_ENABLE) == 0
}

/// Whether FCSR asks for another mode than nearest and leaves Inexact disabled.
#[inline(always)]
pub(super) fn has_other_mode(fcsr: u32) -> bool {
    fcsr & 3 != 0 && fcsr & INEXACT_ENABLE == 0
}

/// Whether a burst runs a word in another rounding mode as
/// [`Burst::compute_in_mode`] does, if at all: a COP1 computation or comparison
/// but not MOV.S or MOV.D, which round nothing.
pub(super) fn computes(word: u32) -> bool {
    word & 0xfe00_0000 == 0x4600_0000 && word & 0xffdf_003f != 0x4600_0006
}

/// In a data line record: the line was written since it was filled. Only
/// CACHE looks at it.
pub(super) const CHANGED: u32 = 1 << 30;
/// Also in a data line record: [`Burst::unwritten`] keeps what RDRAM would
/// hold, since the line was not written back after a store. Only stores
/// through KSEG0 set it, so the physical address gives such a line's index.
pub(super) const UNWRITTEN: u32 = 1 << 29;
/// The rest of the record.
pub(super) const LINE: u32 = !(CHANGED | UNWRITTEN);

/// What CACHE takes to write back a changed line in a row of them, with a loop
/// of four instructions: 17. One on its own takes 10.
const WRITE_BACK_IN_A_ROW: u32 = cpu_stall::IndexWriteback::SERVICE as u32 - 4;

/// The most entries in [`Burst::posted`].
pub(super) const POSTED: usize = 128;

/// One burst's view of the machine. Every reference is to guest state except
/// the page map, which holds host translations.
pub(super) struct Burst<'a> {
    pub gpr: &'a mut [u64; 32],
    pub fpr: &'a mut [u64; 32],
    pub hi: &'a mut u64,
    pub lo: &'a mut u64,
    pub fcsr: &'a mut u32,
    /// COP0's Status and the last value written to any COP0 register. The
    /// caller puts them back.
    pub status: u32,
    pub write_latch: u64,
    /// COP0's EPC, which the caller puts back too.
    pub epc: u64,
    /// An ERET has run, which clears COP0's LLbit.
    pub returned: bool,
    /// An ERET runs only while more than this is left. A later one is for the
    /// caller, which then looks for rounds of a waiting thread.
    pub returns_above: i64,
    /// MI's interrupt mask, which nothing in a burst changes.
    pub interrupt_mask: u8,
    /// COP0's Cause, which nothing in a burst changes.
    pub cause: u32,
    pub ram: &'a mut [u8],
    /// Hidden RDRAM values and the written-page bitmap, kept as
    /// `hidden_rdram::transfer` does for each store.
    pub hidden: &'a mut [u8],
    pub written: &'a mut [u64],
    /// One entry per 4 KiB virtual page of the 32-bit address space.
    pub map: &'a mut [u32; PAGES],
    /// The map entry of an [`UNFILLED`] page.
    pub fill: &'a mut dyn FnMut(u32) -> u32,
    /// Whether deferred RDP output leaves alone the bytes from a physical
    /// address, of a length, for a load or (`true`) a store.
    pub clear: &'a dyn Fn(u32, usize, bool) -> bool,
    pub pc: u64,
    /// `(branch_pc, resume_pc)` when the PC is a live delay slot.
    pub slot: Option<(u64, u64)>,
    /// Time left, in ticks. A final delay slot, fill or wait can pass zero.
    pub left: i64,
    /// What COP0 Count reads when this much is left.
    pub count: &'a dyn Fn(i64) -> u32,
    /// The physical line, plus one, that each instruction cache line would
    /// hold, indexed by virtual address. An instruction from another line
    /// replaces it once it completes.
    pub fetched: &'a mut [u32; FETCH_LINES],
    /// The same for the data cache and the loads and stores that complete.
    pub data: &'a mut [u32; DATA_LINES],
    /// For each data line that is [`UNWRITTEN`], what SP DMA reads.
    pub unwritten: &'a mut [[u8; 16]; DATA_LINES],
    /// The lines of RDRAM that changed after the time that the running RSP has
    /// reached, oldest first, what each held before, and how many entries.
    pub posted: &'a mut [u32; POSTED],
    pub posted_old: &'a mut [[u8; 16]; POSTED],
    pub posts: &'a mut u32,
    pub rsp_runs: bool,
    pub rsp_can_signal: bool,
    /// It can, but owes less than a word at the burst's start.
    pub rsp_is_current: bool,
    /// The top three bits of a KSEG0 address, or 8 if KSEG0 is uncached, which
    /// no address has.
    pub cached_segment: u32,
    /// Lines replaced.
    pub fills: u64,
    pub data_fills: u64,
    /// Other time taken from `left` beyond one for each instruction.
    pub stalls: u64,
    pub cop1: bool,
    /// What [`has_fast_fp`] says of `fcsr`, if COP1 is usable.
    pub fast_fp: bool,
    /// Whether FCSR asks for another rounding mode and leaves Inexact
    /// disabled, if COP1 is usable. See [`Self::compute_in_mode`].
    pub other_mode: bool,
    /// The register that a computation in another mode wrote, and the PC after
    /// it, where another one runs next that can wait for it. At the start, what
    /// an exact step wrote, and PC.
    pub computed: Option<(u8, u64)>,
    /// A bit for each MiB of RDRAM, a bank, from which such a computation, CTC1,
    /// a move of Status, a read of Count or a write of EPC came. An exact
    /// step's fetch closes the bank's row.
    pub stepped_banks: u8,
    /// Create Dirty Exclusive has added a line, which costs no fill, or a word
    /// ran that no line holds. Rounds then can't be told to repeat.
    pub breaks_round: bool,
    pub full_fpr: bool,
    /// An access must wait for the deferred RDP output at this physical
    /// address. Whether it is a store. `None` at the start.
    pub publish: Option<(u32, bool)>,
    /// The last short loop's turn. `None` at the start.
    pub turn: Option<Turn>,
    /// Made for `left` at the start.
    pub rounds: Rounds,
    #[cfg(feature = "compiled-cpu")]
    pub compiled: Use<'a>,
}

/// Where a short loop branched back, and the counts at that time.
#[derive(Clone, Copy)]
pub(super) struct Turn {
    branch: u64,
    target: u64,
    spent: i64,
    left: i64,
    stalls: u64,
    /// What [`Burst::repeats`] said of the loop as it was at that time: the
    /// word that counts its laps, empty if none does. `None` stays until
    /// another loop runs, to save host time.
    repeats: Option<Word>,
}

/// The most instructions before the branch in a loop that [`Turn`] follows.
const SHORT_LOOP: u64 = 6;

/// Looks for a round, through any code, that leaves everything as it was.
/// Every later round in the burst then does the same.
///
/// It keeps the state after one branch, and compares when control comes back
/// there. The next one to keep comes after twice as much time, so that long
/// rounds get their turn and a burst keeps only a few. A try fails if
/// that branch belongs to an inner loop with more turns than [`Self::TRIES`].
pub(super) struct Rounds {
    /// Where the kept state was. Without one, an address at which the loop
    /// hardly ever looks for it.
    pc: u64,
    /// Time left at the start of the burst, and when to keep the next state.
    start: i64,
    due: i64,
    /// CACHE has changed the records of lines since, or stores more words than
    /// `stored` holds, or no state is kept. Later stores then need no
    /// comparison.
    changed: bool,
    /// The words of RDRAM that stores have changed since, and what was there.
    /// Functions called from two places in a round save another return address
    /// in the same place each time. The round then ends as it began.
    stored: [(u32, u32); Self::STORED],
    stores: usize,
    /// Comparisons left. Then the state is dropped, to save host time.
    tries: u32,
    kept: Option<State>,
}

/// What instructions in a burst can read, but for memory, and the counts.
struct State {
    gpr: [u64; 32],
    fpr: [u64; 32],
    hi_lo: (u64, u64),
    fcsr: u32,
    status: u32,
    left: i64,
    fills: u64,
    stalls: u64,
}

impl Rounds {
    /// Not a multiple of four.
    const NOWHERE: u64 = 1;
    /// The time after which the first state is kept.
    const FIRST: i64 = 128;
    const TRIES: u32 = 8;
    /// A saved return address is one word, or two as a doubleword. Longer lists
    /// cost every burst some host time and no wait seen needs them.
    const STORED: usize = 2;

    pub fn new(left: i64) -> Self {
        Self {
            pc: Self::NOWHERE,
            start: left,
            due: left.saturating_sub(Self::FIRST),
            changed: true,
            stored: [(0, 0); Self::STORED],
            stores: 0,
            tries: 0,
            kept: None,
        }
    }

    fn forget(&mut self) {
        self.pc = Self::NOWHERE;
        self.changed = true;
        self.kept = None;
    }

    /// Before a store changes the word at `at`, which holds `old`.
    #[cold]
    fn store(&mut self, at: u32, old: u32) {
        if self.stored[..self.stores]
            .iter()
            .any(|&(kept, _)| kept == at)
        {
            return;
        }
        if let Some(place) = self.stored.get_mut(self.stores) {
            *place = (at, old);
            self.stores += 1;
        } else {
            self.changed = true;
        }
    }
}

/// MFC0 of Count, without the register that it sets.
pub(super) const READS_COUNT: u32 = 0x4000_4800;

/// MTC0 to EPC, without the register that it reads.
pub(super) const WRITES_EPC: u32 = 0x4080_7000;

/// Why a burst ended.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum End {
    /// The time is over.
    Time,
    /// The instruction at the PC needs the exact step.
    Step,
    /// The PC names a branch to itself with an empty slot.
    Idle,
    /// The instruction at the PC needs deferred RDP output first, for a load
    /// or (`store`) a store at this physical address.
    Publish { physical: u32, store: bool },
}

/// Why the exact step has to run a word.
struct Refused;

type Done = Result<(), Refused>;

/// What a word did, for the word after it.
enum Flow {
    Next,
    /// It read or wrote memory. Whether the next word waits for it.
    Transfer(bool),
    /// It cost and recorded only what an exact step would. A read of Count has
    /// yet to set its register, by the time taken until then.
    Stepped,
    /// ERET, which has yet to run, by the time taken until then.
    Return,
    Branch {
        target: u64,
        /// The next word is a delay slot, not one that a likely branch skips.
        slot: bool,
        /// A branch to itself does nothing else if its slot is empty.
        idles: bool,
        /// The register that takes the return address.
        link: usize,
    },
}

/// The fields of an instruction word.
#[derive(Clone, Copy)]
struct Word(u32);

impl Word {
    #[inline(always)]
    fn opcode(self) -> u32 {
        self.0 >> 26
    }

    #[inline(always)]
    fn rs(self) -> usize {
        (self.0 >> 21 & 31) as usize
    }

    #[inline(always)]
    fn rt(self) -> usize {
        (self.0 >> 16 & 31) as usize
    }

    #[inline(always)]
    fn rd(self) -> usize {
        (self.0 >> 11 & 31) as usize
    }

    #[inline(always)]
    fn sa(self) -> u32 {
        self.0 >> 6 & 31
    }

    #[inline(always)]
    fn immediate(self) -> u64 {
        self.0 as i16 as u64
    }

    /// Its primary opcode, or for SPECIAL 64 above its function.
    #[inline(always)]
    fn entry(self) -> u32 {
        match self.opcode() {
            0 => 64 | self.0 & 63,
            opcode => opcode,
        }
    }

    /// Whether this is LDL, LDR or any other load or store of the data cache.
    fn transfers(self) -> bool {
        matches!(
            self.opcode(),
            0x1a | 0x1b | 0x20..=0x2e | 0x31 | 0x35 | 0x37 | 0x39 | 0x3d | 0x3f
        )
    }

    /// Whether this names the register that a load just before it wrote.
    fn names_loaded(self, register: usize) -> bool {
        let (first, second) = (self.rs() == register, self.rt() == register);
        if !(first || second) || register == 0 {
            return false;
        }
        match self.opcode() {
            // J and JAL.
            2 | 3 => false,
            0x10 | 0x11 => second && self.rs() < 8,
            // Here rt is an FPR.
            0x31 | 0x35 | 0x39 | 0x3d => first,
            0x2f => first && self.rt() == 5,
            _ => true,
        }
    }
}

#[inline(always)]
fn sign(value: u32) -> u64 {
    value as i32 as u64
}

/// A word that ends a page is taken not to wait.
#[inline(always)]
fn ends_page(pc: u64) -> bool {
    pc & 0xffc == 0xffc
}

#[inline(always)]
fn require(condition: bool) -> Done {
    if condition { Ok(()) } else { Err(Refused) }
}

/// The bits of a hidden halfword, which both copy the last one of its data.
#[inline(always)]
fn hidden(value: u64) -> u8 {
    (value & 1) as u8 * 3
}

impl Burst<'_> {
    /// Run ordinary instructions until the time is over or something else has
    /// to act first. At least one completes unless the end says why not.
    pub fn run(&mut self) -> End {
        if self.computed.is_some() && !self.computes_first() {
            self.computed = None;
        }
        let end;
        (end, self.pc) = self.run_from(self.pc);
        match self.publish {
            Some((physical, store)) => End::Publish { physical, store },
            None => end,
        }
    }

    /// Whether the first word runs as [`Self::compute_in_mode`] does, if at all,
    /// and so can wait for the result of an exact step before it.
    fn computes_first(&mut self) -> bool {
        self.other_mode
            && self.slot.is_none()
            && (self.fetch(self.pc)).is_some_and(|at| computes(self.word(at).0))
    }

    /// Returns also where to go on.
    fn run_from(&mut self, pc: u64) -> (End, u64) {
        if self.slot.is_none() {
            let pc = self.change_gate_first(pc);
            return self.go_on(pc);
        }
        let word = self.fetch(pc).map(|at| (at, self.word(at)));
        match word {
            Some((at, word)) if self.delay_slot(word).is_ok() => {
                self.left -= 1;
                self.fetched(pc, at);
                let (_, resume) = self.slot.take().expect("tested above");
                self.go_on(resume)
            }
            _ => (End::Step, pc),
        }
    }

    /// Run a move to Status at the start, where the RSP owes no whole word and
    /// so can't have raised anything since the devices last caught up. Returns
    /// where to go on.
    fn change_gate_first(&mut self, pc: u64) -> u64 {
        if !self.rsp_is_current || self.map[page_of(pc)] & NO_READ != 0 {
            return pc;
        }
        let Some(at) = self.fetch(pc) else {
            return pc;
        };
        let word = self.word(at);
        if word.0 & 0xffe0_ffff != 0x4080_6000 {
            return pc;
        }
        let can_signal = std::mem::replace(&mut self.rsp_can_signal, false);
        let done = self.write_status(self.b(word));
        self.rsp_can_signal = can_signal;
        if done.is_err() {
            return pc;
        }
        self.left -= 1;
        self.stepped(pc, at);
        pc.wrapping_add(4)
    }

    /// The word at PC, at `at` in RDRAM, completed and leaves what the exact
    /// step's fetch leaves, which fills no line.
    #[inline(always)]
    fn stepped(&mut self, pc: u64, at: u32) {
        self.stepped_banks |= 1 << (at >> 20);
        self.breaks_round |= self.fetched[(pc >> 5) as usize % FETCH_LINES] != (at >> 5) + 1;
    }

    #[inline(never)]
    fn go_on(&mut self, mut pc: u64) -> (End, u64) {
        // Time taken and not yet in `left`.
        let mut spent = 0;
        // Where compiled code has just stopped. No PC at first.
        let mut stopped = 1;
        let exit = 'burst: loop {
            if self.left <= spent {
                break End::Time;
            }
            if pc != stopped && self.has_compiled(pc) {
                self.left -= std::mem::take(&mut spent);
                pc = self.run_compiled(pc);
                stopped = pc;
                continue;
            }
            stopped = 1;
            let Some(mut at) = self.fetch(pc) else {
                break End::Step;
            };
            // Fetches from a page that nothing guards stay possible until the
            // burst ends.
            let open = self.map[page_of(pc)] & NO_READ == 0;
            // Until control leaves the page, or for one word of a guarded one.
            loop {
                let word = self.word(at);
                if !open && !self.next_is_ready(pc, word) {
                    break 'burst End::Step;
                }
                let Ok(flow) = self.operate::<true>(word, pc, at) else {
                    break 'burst End::Step;
                };
                let left_page = match flow {
                    Flow::Stepped => {
                        if word.0 & 0xffe0_ffff == READS_COUNT {
                            self.read_count(word, self.left - spent);
                        }
                        spent += 1;
                        self.stepped(pc, at);
                        pc = pc.wrapping_add(4);
                        at += 4;
                        if self.has_compiled(pc) {
                            self.left -= std::mem::take(&mut spent);
                            let went = self.run_compiled(pc);
                            if went != pc {
                                (pc, stopped) = (went, went);
                                continue 'burst;
                            }
                        }
                        pc & 0xffc == 0
                    }
                    Flow::Return => {
                        if self.return_with(self.left - spent).is_err() {
                            break 'burst End::Step;
                        }
                        spent += 1;
                        self.stepped(pc, at);
                        pc = self.epc;
                        continue 'burst;
                    }
                    Flow::Next | Flow::Transfer(false) => {
                        spent += 1;
                        self.fetched(pc, at);
                        pc = pc.wrapping_add(4);
                        at += 4;
                        pc & 0xffc == 0
                    }
                    Flow::Transfer(true) => {
                        spent += 2;
                        self.stalls += 1;
                        self.fetched(pc, at);
                        pc = pc.wrapping_add(4);
                        at += 4;
                        pc & 0xffc == 0
                    }
                    Flow::Branch {
                        target,
                        slot,
                        idles,
                        link,
                    } => {
                        let place = if ends_page(pc) {
                            let place = self.fetch(pc.wrapping_add(4));
                            if self.publish.is_some() {
                                break 'burst End::Step;
                            }
                            place
                        } else {
                            Some(at + 4)
                        };
                        if slot {
                            let next = place.map(|place| self.word(place).0);
                            if idles && target == pc && next == Some(0) {
                                break 'burst End::Idle;
                            }
                            self.set(link, pc.wrapping_add(8));
                            spent += 1;
                            self.fetched(pc, at);
                            let done = match next {
                                Some(0) => true,
                                Some(next) => self.delay_slot(Word(next)).is_ok(),
                                None => false,
                            };
                            let (true, Some(place)) = (done, place) else {
                                self.slot = Some((pc, target));
                                pc = pc.wrapping_add(4);
                                break 'burst End::Step;
                            };
                            self.fetched(pc.wrapping_add(4), place);
                        } else {
                            self.set(link, pc.wrapping_add(8));
                            self.fetched(pc, at);
                        }
                        spent += 1;
                        let before = pc;
                        pc = target;
                        // What waits for deferred output cannot change within a
                        // burst, so a lap that ran whole can run again, also in
                        // a guarded page.
                        if before.wrapping_sub(pc) <= 4 * SHORT_LOOP {
                            spent = self.pass_laps(before, pc, link, at, spent);
                        }
                        if pc == self.rounds.pc || self.left - spent <= self.rounds.due {
                            spent = self.pass_rounds(pc, spent);
                        }
                        if self.reaches_compiled(pc, link != 0) {
                            self.left -= std::mem::take(&mut spent);
                            let went = self.run_compiled(pc);
                            if went != pc {
                                (pc, stopped) = (went, went);
                                continue 'burst;
                            }
                        }
                        at = at & !0xfff | pc as u32 & 0xffc;
                        (pc ^ before) & !0xffc != 0
                    }
                };
                if left_page || !open {
                    break;
                }
                if self.left <= spent {
                    break 'burst End::Time;
                }
            }
        };
        self.left -= spent;
        (exit, pc)
    }

    /// After a branch back to `target`, which wrote `link`, and its slot, pass
    /// the laps that a short loop would repeat until the burst's time is over.
    /// Returns the time taken and not yet in `left`.
    ///
    /// Games wait like this for a flag that an interrupt handler or a DMA
    /// sets. Neither happens within a burst. Some also count the laps, to
    /// measure how idle they are. Only host time changes.
    #[inline(never)]
    fn pass_laps(&mut self, branch: u64, target: u64, link: usize, at: u32, mut spent: i64) -> i64 {
        let mut repeats = None;
        if let Some(last) = self.turn
            && (last.branch, last.target) == (branch, target)
        {
            let (lap, waits) = (spent - last.spent, self.stalls - last.stalls);
            let words = branch.wrapping_sub(target).cast_signed() / 4 + 2;
            if last.repeats.is_none() {
                repeats = Some(None);
            } else if let Some(count) = last.repeats
                && last.left == self.left
                && lap - waits.cast_signed() == words
            {
                // The loop has no other way back to its branch, so this lap
                // ran it whole and as it was. No later lap fills a line,
                // because this one filled none.
                let laps = (self.left - spent).max(0) / lap;
                spent += laps * lap;
                self.stalls += laps.cast_unsigned() * waits;
                let added = laps.cast_unsigned().wrapping_mul(count.immediate());
                let sum = self.b(count).wrapping_add(added);
                // ADDIU left a sign-extended word there in this lap.
                let whole = count.opcode() == 0x19;
                self.set(count.rt(), if whole { sum } else { sign(sum as u32) });
                repeats = Some(last.repeats);
            }
        }
        self.turn = Some(Turn {
            branch,
            target,
            spent,
            left: self.left,
            stalls: self.stalls,
            repeats: repeats.unwrap_or_else(|| self.repeats(branch, target, link, at)),
        });
        spent
    }

    /// Whether every lap from `target` through the slot of the branch, at
    /// `at` in RDRAM, does the same: it only loads and sets registers, and no
    /// value comes from the lap before. One register may count the laps if
    /// nothing else in the loop names it or, as `link`, writes it. Returns the
    /// ADDIU or DADDIU that counts, or an empty word.
    fn repeats(&self, branch: u64, target: u64, link: usize, at: u32) -> Option<Word> {
        let first = at.wrapping_sub(branch.wrapping_sub(target) as u32);
        let page = at & !0xfff;
        if first & !0xfff != page || (at + 4) & !0xfff != page {
            return None;
        }
        let words = || {
            (first..=at + 4)
                .step_by(4)
                .map(|place| (place, self.word(place)))
        };
        let writes = |place: u32, word: Word| if place == at { 0 } else { 1_u32 << word.rt() };
        let names = |word: Word| 1_u32 << word.rs() | 1 << word.rt();
        let all = words().fold(0, |all, (place, word)| all | writes(place, word)) & !1;
        let mut done = 0;
        let mut count = Word(0);
        words()
            .all(|(place, word)| {
                let sources = match word.opcode() {
                    // Some branches have no second register. Naming one here
                    // only refuses more loops.
                    _ if place == at => names(word),
                    0 if word.0 == 0 => 0,
                    // ADDIU, SLTI, SLTIU, ANDI, ORI, XORI, LUI, DADDIU and the
                    // loads of whole values.
                    0x09..=0x0f | 0x19 | 0x20 | 0x21 | 0x23..=0x25 | 0x27 | 0x37 => 1 << word.rs(),
                    _ => return false,
                };
                let mut own = sources & all & !done == 0;
                if !own && matches!(word.opcode(), 0x09 | 0x19) && word.rs() == word.rt() {
                    let mut others = words().filter(|&(other, _)| other != place);
                    own = count.0 == 0
                        && word.rt() != link
                        && others.all(|(_, other)| names(other) & sources == 0);
                    count = word;
                }
                done |= writes(place, word);
                own
            })
            .then_some(count)
    }

    /// After a branch to `pc` and its slot, see [`Rounds`]. Returns the time
    /// taken and not yet in `left`.
    ///
    /// Games wait like this in a loop that calls functions, which save
    /// registers on the stack and turn interrupts off and on. Only host time
    /// changes.
    #[inline(never)]
    fn pass_rounds(&mut self, pc: u64, mut spent: i64) -> i64 {
        let left = self.left - spent;
        if self.rounds.pc == pc
            && let Some(kept) = &self.rounds.kept
        {
            // No line was filled, so none will be. Nothing in a round reads
            // the hidden bits, EPC or COP0's last write. This round has left
            // them as any later one would.
            let same = !self.rounds.changed
                && kept.fills == self.fills + self.data_fills
                && kept.gpr == *self.gpr
                && kept.fpr == *self.fpr
                && kept.hi_lo == (*self.hi, *self.lo)
                && kept.fcsr == *self.fcsr
                && kept.status == self.status
                && self.rounds.stored[..self.rounds.stores]
                    .iter()
                    .all(|&(at, old)| self.word(at).0 == old);
            if same {
                let round = kept.left - left;
                let rounds = left.max(0) / round;
                spent += rounds * round;
                self.stalls += rounds.cast_unsigned() * (self.stalls - kept.stalls);
                self.rounds.forget();
                return spent;
            }
            self.rounds.tries -= 1;
            if self.rounds.changed || self.rounds.tries == 0 {
                self.rounds.forget();
            }
        }
        if left <= self.rounds.due {
            self.rounds = Rounds {
                pc,
                start: self.rounds.start,
                due: left.saturating_sub(self.rounds.start - left),
                changed: false,
                stored: self.rounds.stored,
                stores: 0,
                tries: Rounds::TRIES,
                kept: Some(State {
                    gpr: *self.gpr,
                    fpr: *self.fpr,
                    hi_lo: (*self.hi, *self.lo),
                    fcsr: *self.fcsr,
                    status: self.status,
                    left,
                    fills: self.fills + self.data_fills,
                    stalls: self.stalls,
                }),
            };
        }
        spent
    }

    /// On a page with deferred RDP output, whether the word after PC can be
    /// read where the one at PC needs it.
    #[cold]
    #[inline(never)]
    fn next_is_ready(&mut self, pc: u64, word: Word) -> bool {
        let branch = matches!(word.entry(), 1..=7 | 0x14..=0x17 | 0x48 | 0x49)
            || word.opcode() == 0x11 && word.rs() == 8;
        // CACHE has no wait that depends on the next instruction. Even
        // checking its availability could publish output before a refusal.
        let peek =
            word.opcode() >= 0x20 && word.opcode() != 0x2f || self.other_mode && computes(word.0);
        if branch || peek && !ends_page(pc) {
            let _ = self.fetch(pc.wrapping_add(4));
        }
        self.publish.is_none()
    }

    /// Run a word in a delay slot. Refuses those that transfer control.
    #[inline(never)]
    fn delay_slot(&mut self, word: Word) -> Done {
        match self.operate::<false>(word, 0, 0)? {
            Flow::Branch { .. } | Flow::Return => Err(Refused),
            Flow::Next | Flow::Transfer(_) | Flow::Stepped => Ok(()),
        }
    }

    /// Where the instruction at PC is in RDRAM.
    #[inline(always)]
    fn fetch(&mut self, pc: u64) -> Option<u32> {
        if pc & 3 != 0 {
            return None;
        }
        self.place(pc, NO_READ).ok()
    }

    /// Where a virtual address is in RDRAM, for a load (`NO_READ`) or a store
    /// (`NO_WRITE`).
    #[inline(always)]
    fn place(&mut self, address: u64, refuse: u32) -> Result<u32, Refused> {
        if sign(address as u32) != address {
            return Err(Refused);
        }
        let mut entry = self.map[page_of(address)];
        if entry & refuse != 0 {
            entry = self.examine(address as u32, entry, refuse)?;
        }
        Ok(entry & !0xfff | address as u32 & 0xfff)
    }

    /// The map entry of a page that refuses, if this access is possible.
    #[cold]
    #[inline(never)]
    fn examine(&mut self, address: u32, mut entry: u32, refuse: u32) -> Result<u32, Refused> {
        if entry & UNFILLED != 0 {
            entry = (self.fill)(address);
            self.map[(address >> 12) as usize] = entry;
        }
        if entry & refuse == 0 {
            return Ok(entry);
        }
        const { assert!(GUARD_READ == NO_READ << 3 && GUARD_WRITE == NO_WRITE << 3) }
        if entry & refuse << 3 != 0 {
            let physical = entry & !0xfff | address & 0xfff;
            let store = refuse == NO_WRITE;
            // The doubleword covers every access width.
            if (self.clear)(physical & !7, 8, store) {
                return Ok(entry);
            }
            self.publish = Some((physical, store));
        }
        Err(Refused)
    }

    /// The instruction at PC, at `at` in RDRAM, completed: fill its line if
    /// absent. The index is virtual and the tag physical, as in the VR4300.
    #[inline(always)]
    fn fetched(&mut self, pc: u64, at: u32) {
        let held = &mut self.fetched[(pc >> 5) as usize % FETCH_LINES];
        let line = (at >> 5) + 1;
        if *held != line {
            *held = line;
            self.left -= i64::from(LINE_FILL);
            self.fills += 1;
        }
    }

    /// The same for the data of a load or store. It must complete.
    #[inline(always)]
    fn accessed(&mut self, address: u64, at: u32, changed: u32) {
        let held = &mut self.data[(address >> 4) as usize % DATA_LINES];
        let line = (at >> 4) + 1;
        if *held & LINE == line {
            *held |= changed;
        } else {
            let replaced = std::mem::replace(held, line | changed);
            #[cfg(feature = "compiled-cpu")]
            self.forget_hit((address >> 4) as usize % DATA_LINES);
            if replaced & UNWRITTEN != 0 && self.rsp_runs {
                self.evict((address >> 4) as usize % DATA_LINES, replaced & LINE);
            }
            self.left -= i64::from(LINE_FILL);
            self.data_fills += 1;
        }
    }

    /// The whole pipeline waits after an instruction that completes. The
    /// costs are those of `cpu_stall`.
    #[inline(always)]
    fn stall(&mut self, clocks: u32) {
        self.left -= i64::from(clocks);
        self.stalls += u64::from(clocks);
    }

    #[inline(always)]
    fn read<const N: usize>(&self, at: u32) -> [u8; N] {
        let at = at as usize;
        self.ram[at..at + N].try_into().expect("N bytes")
    }

    #[inline(always)]
    fn word(&self, at: u32) -> Word {
        Word(u32::from_be_bytes(self.read(at)))
    }

    #[inline(always)]
    fn set(&mut self, register: usize, value: u64) {
        if register != 0 {
            self.gpr[register & 31] = value;
        }
    }

    #[inline(always)]
    fn load<const N: usize>(&mut self, word: Word) -> Result<[u8; N], Refused> {
        let address = self.address(word, N)?;
        let at = self.place(address, NO_READ)?;
        Ok(self.load_from(address, at))
    }

    /// Complete a load from an address, at `at` in RDRAM.
    #[inline(always)]
    fn load_from<const N: usize>(&mut self, address: u64, at: u32) -> [u8; N] {
        self.accessed(address, at, 0);
        self.read(at)
    }

    /// The address of a load or store, a multiple of its size.
    #[inline(always)]
    fn address(&self, word: Word, bytes: usize) -> Result<u64, Refused> {
        let address = self.gpr[word.rs()].wrapping_add(word.immediate());
        require(address & (bytes as u64 - 1) == 0)?;
        Ok(address)
    }

    /// Where the data of a store goes. It must complete.
    #[inline(always)]
    fn target(&mut self, address: u64) -> Result<u32, Refused> {
        let at = self.place(address, NO_WRITE)?;
        self.prepare_store(address, at)?;
        self.leave_changed_code(at);
        Ok(at)
    }

    /// The same for a store to `at` in RDRAM.
    #[inline(always)]
    fn prepare_store(&mut self, address: u64, at: u32) -> Done {
        if address as u32 >> 29 != self.cached_segment {
            self.post_store(at)?;
        }
        self.accessed(address, at, CHANGED);
        self.withhold(address, at);
        self.written[(at >> 18) as usize] |= 1 << (at >> 12 & 63);
        Ok(())
    }

    /// Before a store through cached KSEG0: keep what RDRAM holds until the line is
    /// written back.
    #[inline(always)]
    fn withhold(&mut self, address: u64, at: u32) {
        let index = (at >> 4) as usize % DATA_LINES;
        let held = &mut self.data[index];
        if address as u32 >> 29 == self.cached_segment && *held & UNWRITTEN == 0 {
            *held |= UNWRITTEN;
            let start = (at & !15) as usize;
            self.unwritten[index] = self.ram[start..start + 16].try_into().expect("a line");
            #[cfg(feature = "compiled-cpu")]
            self.forget_stores(at >> 4);
        }
    }

    /// Before any other store, which can be uncached: show the line, once the
    /// RSP reaches the CPU's time.
    #[inline(never)]
    fn post_store(&mut self, at: u32) -> Done {
        let index = (at >> 4) as usize % DATA_LINES;
        let line = at >> 4;
        let kept = self.data[index] & UNWRITTEN != 0 && self.data[index] & LINE == line + 1;
        if self.rsp_runs {
            let last = (*self.posts as usize).checked_sub(1);
            if last.is_none_or(|last| self.posted[last] != line) {
                let old = if kept {
                    self.unwritten[index]
                } else {
                    let start = (at & !15) as usize;
                    self.ram[start..start + 16].try_into().expect("a line")
                };
                self.post(line, old)?;
            }
        }
        if kept {
            self.data[index] &= !UNWRITTEN;
            #[cfg(feature = "compiled-cpu")]
            self.forget_hit(index);
        }
        Ok(())
    }

    /// Even a store of the same value makes a round that no later one repeats.
    #[inline(always)]
    fn post(&mut self, line: u32, old: [u8; 16]) -> Done {
        self.rounds.changed = true;
        let next = *self.posts as usize;
        *self.posted.get_mut(next).ok_or(Refused)? = line;
        self.posted_old[next] = old;
        *self.posts += 1;
        #[cfg(feature = "compiled-cpu")]
        self.follow_posts();
        Ok(())
    }

    /// The record at `index` held a changed line, plus one, until another
    /// replaced it. A full list cannot stop that, so it then shows all.
    #[inline(never)]
    fn evict(&mut self, index: usize, line: u32) {
        if self.post(line - 1, self.unwritten[index]).is_err() {
            *self.posts = 0;
            #[cfg(feature = "compiled-cpu")]
            self.follow_posts();
        }
    }

    #[inline(always)]
    fn write<const N: usize>(&mut self, at: u32, bytes: [u8; N]) {
        if !self.rounds.changed && self.read(at) != bytes {
            for place in (at & !3..at + N as u32).step_by(4) {
                self.rounds.store(place, self.word(place).0);
            }
        }
        let at = at as usize;
        self.ram[at..at + N].copy_from_slice(&bytes);
    }

    #[inline(always)]
    fn store_byte(&mut self, at: u32, value: u8) {
        if !self.rounds.changed && self.ram[at as usize] != value {
            self.rounds.store(at & !3, self.word(at & !3).0);
        }
        self.ram[at as usize] = value;
        // Of the two hidden bits, an odd byte sets the lower one, and an even
        // one clears the upper one.
        let hidden = &mut self.hidden[(at >> 1) as usize];
        *hidden = if at & 1 != 0 {
            *hidden & 2 | value & 1
        } else {
            *hidden & 1
        };
    }

    #[inline(always)]
    fn store_word(&mut self, word: Word, value: u32) -> Done {
        let address = self.address(word, 4)?;
        let at = self.target(address)?;
        self.put_word(at, value);
        Ok(())
    }

    #[inline(always)]
    fn put_word(&mut self, at: u32, value: u32) {
        self.write(at, value.to_be_bytes());
        let bits = &mut self.hidden[(at >> 1) as usize..][..2];
        bits[0] = hidden(u64::from(value >> 16));
        bits[1] = hidden(u64::from(value));
    }

    #[inline(always)]
    fn store_doubleword(&mut self, word: Word, value: u64) -> Done {
        let address = self.address(word, 8)?;
        let at = self.target(address)?;
        self.put_doubleword(at, value);
        Ok(())
    }

    #[inline(always)]
    fn put_doubleword(&mut self, at: u32, value: u64) {
        self.write(at, value.to_be_bytes());
        for (index, bits) in self.hidden[(at >> 1) as usize..][..4]
            .iter_mut()
            .enumerate()
        {
            *bits = hidden(value >> (48 - 16 * index));
        }
    }

    #[inline(always)]
    fn put_halfword(&mut self, at: u32, value: u16) {
        self.write(at, value.to_be_bytes());
        self.hidden[(at >> 1) as usize] = hidden(u64::from(value));
    }

    /// SWL and SWR: bytes that do not cross a word.
    #[inline(never)]
    fn store_part(&mut self, word: Word, left: bool) -> Done {
        let address = self.address(word, 1)?;
        let at = self.target(address)?;
        let bytes = (self.gpr[word.rt()] as u32).to_be_bytes();
        let part = (at & 3) as usize;
        let (mut at, mut bytes) = if left {
            (at, &bytes[..4 - part])
        } else {
            (at & !3, &bytes[3 - part..])
        };
        while let Some((&first, rest)) = bytes.split_first() {
            if let (0, Some((&second, rest))) = (at & 1, rest.split_first()) {
                self.write(at, [first, second]);
                self.hidden[(at >> 1) as usize] = hidden(u64::from(second));
                (at, bytes) = (at + 2, rest);
            } else {
                self.store_byte(at, first);
                (at, bytes) = (at + 1, rest);
            }
        }
        Ok(())
    }

    /// The bits of a single-precision register, or a word of a paired one.
    #[inline(always)]
    fn single(&self, register: usize) -> u32 {
        if self.full_fpr {
            self.fpr[register] as u32
        } else {
            (self.fpr[register & !1] >> (32 * (register & 1))) as u32
        }
    }

    #[inline(always)]
    fn set_single(&mut self, register: usize, value: u32) {
        let (register, shift) = if self.full_fpr {
            (register, 0)
        } else {
            (register & !1, 32 * (register & 1))
        };
        let whole = &mut self.fpr[register];
        *whole = *whole & !(0xffff_ffff << shift) | u64::from(value) << shift;
    }

    /// A doubleword register, which is even if they are paired.
    #[inline(always)]
    fn double(&self, register: usize) -> usize {
        if self.full_fpr {
            register
        } else {
            register & !1
        }
    }

    /// The word after the one at PC. A word that ends a page is taken not to
    /// wait.
    #[inline(always)]
    fn next<const PEEK: bool>(&self, pc: u64, at: u32) -> Word {
        if PEEK && !ends_page(pc) {
            self.word(at + 4)
        } else {
            Word(0)
        }
    }

    #[inline(always)]
    fn a(&self, word: Word) -> u64 {
        self.gpr[word.rs()]
    }

    #[inline(always)]
    fn b(&self, word: Word) -> u64 {
        self.gpr[word.rt()]
    }

    /// Run a word, or for a branch find where it goes. A branch has no effect
    /// before its delay slot is known to be readable. `PEEK`: look at the word
    /// after this one, which can wait for it.
    #[inline(always)]
    fn operate<const PEEK: bool>(&mut self, word: Word, pc: u64, at: u32) -> Result<Flow, Refused> {
        let (into, value) = match word.entry() {
            0x40 => (word.rd(), sign((self.b(word) as u32) << word.sa())),
            0x42 => (word.rd(), sign(self.b(word) as u32 >> word.sa())),
            0x43 => (
                word.rd(),
                sign((self.b(word).cast_signed() >> word.sa()) as u32),
            ),
            0x44 => {
                require(word.sa() == 0)?;
                (
                    word.rd(),
                    sign((self.b(word) as u32) << (self.a(word) & 31)),
                )
            }
            0x46 => {
                require(word.sa() == 0)?;
                (word.rd(), sign(self.b(word) as u32 >> (self.a(word) & 31)))
            }
            0x47 => {
                require(word.sa() == 0)?;
                (
                    word.rd(),
                    sign((self.b(word).cast_signed() >> (self.a(word) & 31)) as u32),
                )
            }
            0x48 => {
                require(word.0 & 0x001f_ffc0 == 0)?;
                return Ok(Flow::Branch {
                    target: self.a(word),
                    slot: true,
                    idles: false,
                    link: 0,
                });
            }
            0x49 => {
                require(word.0 & 0x001f_07c0 == 0)?;
                return Ok(Flow::Branch {
                    target: self.a(word),
                    slot: true,
                    idles: false,
                    link: word.rd(),
                });
            }
            0x50 => {
                require(word.0 & 0x03ff_07c0 == 0)?;
                (word.rd(), *self.hi)
            }
            0x51 => {
                require(word.0 & 0x001f_ffc0 == 0)?;
                *self.hi = self.a(word);
                return Ok(Flow::Next);
            }
            0x52 => {
                require(word.0 & 0x03ff_07c0 == 0)?;
                (word.rd(), *self.lo)
            }
            0x53 => {
                require(word.0 & 0x001f_ffc0 == 0)?;
                *self.lo = self.a(word);
                return Ok(Flow::Next);
            }
            0x54 => {
                require(word.sa() == 0)?;
                (word.rd(), self.b(word) << (self.a(word) & 63))
            }
            0x56 => {
                require(word.sa() == 0)?;
                (word.rd(), self.b(word) >> (self.a(word) & 63))
            }
            0x57 => {
                require(word.sa() == 0)?;
                (
                    word.rd(),
                    (self.b(word).cast_signed() >> (self.a(word) & 63)).cast_unsigned(),
                )
            }
            0x58..=0x5f => {
                self.multiply_or_divide(word, self.a(word), self.b(word))?;
                return Ok(Flow::Next);
            }
            0x60 => {
                require(word.sa() == 0)?;
                let sum = (self.a(word) as i32)
                    .checked_add(self.b(word) as i32)
                    .ok_or(Refused)?;
                (word.rd(), sum as u64)
            }
            0x61 => {
                require(word.sa() == 0)?;
                (
                    word.rd(),
                    sign((self.a(word) as u32).wrapping_add(self.b(word) as u32)),
                )
            }
            0x62 => {
                require(word.sa() == 0)?;
                let difference = (self.a(word) as i32)
                    .checked_sub(self.b(word) as i32)
                    .ok_or(Refused)?;
                (word.rd(), difference as u64)
            }
            0x63 => {
                require(word.sa() == 0)?;
                (
                    word.rd(),
                    sign((self.a(word) as u32).wrapping_sub(self.b(word) as u32)),
                )
            }
            0x64 => {
                require(word.sa() == 0)?;
                (word.rd(), self.a(word) & self.b(word))
            }
            0x65 => {
                require(word.sa() == 0)?;
                (word.rd(), self.a(word) | self.b(word))
            }
            0x66 => {
                require(word.sa() == 0)?;
                (word.rd(), self.a(word) ^ self.b(word))
            }
            0x67 => {
                require(word.sa() == 0)?;
                (word.rd(), !(self.a(word) | self.b(word)))
            }
            0x6a => {
                require(word.sa() == 0)?;
                (
                    word.rd(),
                    u64::from(self.a(word).cast_signed() < self.b(word).cast_signed()),
                )
            }
            0x6b => {
                require(word.sa() == 0)?;
                (word.rd(), u64::from(self.a(word) < self.b(word)))
            }
            0x6d => {
                require(word.sa() == 0)?;
                (word.rd(), self.a(word).wrapping_add(self.b(word)))
            }
            0x6f => {
                require(word.sa() == 0)?;
                (word.rd(), self.a(word).wrapping_sub(self.b(word)))
            }
            // An untaken TEQ, as after a division.
            0x74 => {
                require(self.a(word) != self.b(word))?;
                return Ok(Flow::Next);
            }
            0x78 => {
                require(word.rs() == 0)?;
                (word.rd(), self.b(word) << word.sa())
            }
            0x7a => {
                require(word.rs() == 0)?;
                (word.rd(), self.b(word) >> word.sa())
            }
            0x7b => {
                require(word.rs() == 0)?;
                (
                    word.rd(),
                    (self.b(word).cast_signed() >> word.sa()).cast_unsigned(),
                )
            }
            0x7c => {
                require(word.rs() == 0)?;
                (word.rd(), self.b(word) << (word.sa() + 32))
            }
            0x7e => {
                require(word.rs() == 0)?;
                (word.rd(), self.b(word) >> (word.sa() + 32))
            }
            0x7f => {
                require(word.rs() == 0)?;
                (
                    word.rd(),
                    (self.b(word).cast_signed() >> (word.sa() + 32)).cast_unsigned(),
                )
            }
            0x01 => {
                // BLTZ and BGEZ, with bit 1 likely and bit 4 linking.
                require(word.rt() & !0x13 == 0 && (word.rt() & 0x10 == 0 || word.rs() != 31))?;
                let negative = self.a(word).cast_signed() < 0;
                let link = if word.rt() & 0x10 != 0 { 31 } else { 0 };
                return branch(
                    word,
                    pc,
                    negative != (word.rt() & 1 != 0),
                    word.rt() & 2 != 0,
                    link,
                );
            }
            0x02 => return jump(word, pc, 0),
            0x03 => return jump(word, pc, 31),
            0x04 => return branch(word, pc, self.a(word) == self.b(word), false, 0),
            0x05 => return branch(word, pc, self.a(word) != self.b(word), false, 0),
            0x06 => return branch(word, pc, self.a(word).cast_signed() <= 0, false, 0),
            0x07 => return branch(word, pc, self.a(word).cast_signed() > 0, false, 0),
            0x14 => return branch(word, pc, self.a(word) == self.b(word), true, 0),
            0x15 => return branch(word, pc, self.a(word) != self.b(word), true, 0),
            0x16 => return branch(word, pc, self.a(word).cast_signed() <= 0, true, 0),
            0x17 => return branch(word, pc, self.a(word).cast_signed() > 0, true, 0),
            0x08 => {
                let sum = (self.a(word) as i32)
                    .checked_add(word.immediate() as i32)
                    .ok_or(Refused)?;
                (word.rt(), sum as u64)
            }
            0x09 => (
                word.rt(),
                sign((self.a(word) as u32).wrapping_add(word.immediate() as u32)),
            ),
            0x0a => (
                word.rt(),
                u64::from(self.a(word).cast_signed() < word.immediate().cast_signed()),
            ),
            0x0b => (word.rt(), u64::from(self.a(word) < word.immediate())),
            0x0c => (word.rt(), self.a(word) & u64::from(word.0 as u16)),
            0x0d => (word.rt(), self.a(word) | u64::from(word.0 as u16)),
            0x0e => (word.rt(), self.a(word) ^ u64::from(word.0 as u16)),
            0x0f => (word.rt(), sign(word.0 << 16)),
            0x19 => (word.rt(), self.a(word).wrapping_add(word.immediate())),
            // Games turn interrupts off and on around much of what they do, and
            // change threads with the exception level set and a new EPC.
            // `Machine::needs_step` names the words of COP0 that run here.
            0x10 if PEEK && word.0 & 0xffe0_ffff == READS_COUNT => {
                return Ok(Flow::Stepped);
            }
            0x10 if PEEK && word.0 & 0xffe0_ffff == WRITES_EPC => {
                self.write_latch = self.b(word);
                self.epc = self.write_latch;
                self.stall(1);
                return Ok(Flow::Stepped);
            }
            0x10 if PEEK && word.0 == Cop0::ERET => return Ok(Flow::Return),
            0x10 if PEEK && word.0 & 0xffff == 12 << 11 => {
                match word.rs() {
                    0 => self.set(word.rt(), sign(self.status)),
                    4 => self.write_status(self.b(word))?,
                    _ => return Err(Refused),
                }
                return Ok(Flow::Stepped);
            }
            0x11 => {
                require(self.cop1)?;
                match word.rs() {
                    6 if PEEK => {
                        self.write_fcsr(word)?;
                        return Ok(Flow::Stepped);
                    }
                    16.. if PEEK && self.other_mode && computes(word.0) => {
                        self.compute_in_mode(word, pc, at)?;
                        return Ok(Flow::Stepped);
                    }
                    0..8 => self.move_float(word, self.b(word))?,
                    8 => {
                        require(word.rt() & !3 == 0)?;
                        let condition = *self.fcsr >> 23 & 1;
                        return branch(
                            word,
                            pc,
                            condition == word.rt() as u32 & 1,
                            word.rt() & 2 != 0,
                            0,
                        );
                    }
                    16 => self.single_operation(word)?,
                    _ => self.other_operation(word)?,
                }
                return Ok(Flow::Next);
            }
            0x20 => {
                let [value] = self.load(word)?;
                self.set(word.rt(), value as i8 as u64);
                return Ok(Flow::Transfer(
                    self.next::<PEEK>(pc, at).names_loaded(word.rt()),
                ));
            }
            0x24 => {
                let [value] = self.load(word)?;
                self.set(word.rt(), u64::from(value));
                return Ok(Flow::Transfer(
                    self.next::<PEEK>(pc, at).names_loaded(word.rt()),
                ));
            }
            0x21 => {
                let value = i16::from_be_bytes(self.load(word)?);
                self.set(word.rt(), value as u64);
                return Ok(Flow::Transfer(
                    self.next::<PEEK>(pc, at).names_loaded(word.rt()),
                ));
            }
            0x25 => {
                let value = u16::from_be_bytes(self.load(word)?);
                self.set(word.rt(), u64::from(value));
                return Ok(Flow::Transfer(
                    self.next::<PEEK>(pc, at).names_loaded(word.rt()),
                ));
            }
            0x23 => {
                let Ok(bytes) = self.load(word) else {
                    return self.load_interrupt_mask::<PEEK>(word);
                };
                let value = u32::from_be_bytes(bytes);
                self.set(word.rt(), sign(value));
                return Ok(Flow::Transfer(
                    self.next::<PEEK>(pc, at).names_loaded(word.rt()),
                ));
            }
            0x27 => {
                let value = u32::from_be_bytes(self.load(word)?);
                self.set(word.rt(), u64::from(value));
                return Ok(Flow::Transfer(
                    self.next::<PEEK>(pc, at).names_loaded(word.rt()),
                ));
            }
            0x37 => {
                let value = u64::from_be_bytes(self.load(word)?);
                self.set(word.rt(), value);
                return Ok(Flow::Transfer(
                    self.next::<PEEK>(pc, at).names_loaded(word.rt()),
                ));
            }
            0x22 | 0x26 => {
                self.load_part(word, self.b(word))?;
                return Ok(Flow::Transfer(
                    self.next::<PEEK>(pc, at).names_loaded(word.rt()),
                ));
            }
            0x28 => {
                let waits = self.next::<PEEK>(pc, at).transfers();
                let address = self.address(word, 1)?;
                let at = self.target(address)?;
                self.store_byte(at, self.b(word) as u8);
                return Ok(Flow::Transfer(waits));
            }
            0x29 => {
                let waits = self.next::<PEEK>(pc, at).transfers();
                let address = self.address(word, 2)?;
                let at = self.target(address)?;
                self.put_halfword(at, self.b(word) as u16);
                return Ok(Flow::Transfer(waits));
            }
            0x2b => {
                let waits = self.next::<PEEK>(pc, at).transfers();
                self.store_word(word, self.b(word) as u32)?;
                return Ok(Flow::Transfer(waits));
            }
            0x3f => {
                let waits = self.next::<PEEK>(pc, at).transfers();
                self.store_doubleword(word, self.b(word))?;
                return Ok(Flow::Transfer(waits));
            }
            0x2a | 0x2e => {
                let waits = self.next::<PEEK>(pc, at).transfers();
                self.store_part(word, word.opcode() == 0x2a)?;
                return Ok(Flow::Transfer(waits));
            }
            0x2f => {
                self.cache(word)?;
                return Ok(Flow::Next);
            }
            0x31 => {
                require(self.cop1)?;
                let value = u32::from_be_bytes(self.load(word)?);
                self.set_single(word.rt(), value);
                return Ok(Flow::Next);
            }
            0x35 => {
                require(self.cop1)?;
                let value = u64::from_be_bytes(self.load(word)?);
                let register = self.double(word.rt());
                self.fpr[register] = value;
                return Ok(Flow::Next);
            }
            0x39 => {
                let waits = self.next::<PEEK>(pc, at).transfers();
                require(self.cop1)?;
                self.store_word(word, self.single(word.rt()))?;
                return Ok(Flow::Transfer(waits));
            }
            0x3d => {
                let waits = self.next::<PEEK>(pc, at).transfers();
                require(self.cop1)?;
                self.store_doubleword(word, self.fpr[self.double(word.rt())])?;
                return Ok(Flow::Transfer(waits));
            }
            _ => return Err(Refused),
        };
        self.set(into, value);
        Ok(Flow::Next)
    }

    #[inline(never)]
    fn multiply_or_divide(&mut self, word: Word, a: u64, b: u64) -> Done {
        require(word.0 & 0xffc0 == 0)?;
        let (hi, lo, clocks) = match word.0 & 63 {
            // The VR4300 uses all of rs and 35 bits of rt.
            0x18 => {
                let b = (b << 29).cast_signed() >> 29;
                let product = a.wrapping_mul(b.cast_unsigned());
                (sign((product >> 32) as u32), sign(product as u32), 4)
            }
            0x19 => {
                let product = u64::from(a as u32) * u64::from(b as u32);
                (sign((product >> 32) as u32), sign(product as u32), 4)
            }
            0x1a => {
                // Mismatched divisor signs take the exact step's measured path.
                require(b != 0 && ((b as i32) < 0) == (b.cast_signed() < 0))?;
                let (a, b) = (i64::from(a as i32), b.cast_signed());
                (sign((a % b) as u32), sign((a / b) as u32), 36)
            }
            0x1b => {
                let (a, b) = (a as u32, b as u32);
                require(b != 0)?;
                (sign(a % b), sign(a / b), 36)
            }
            0x1c => {
                let product = i128::from(a.cast_signed()) * i128::from(b.cast_signed());
                ((product >> 64) as u64, product as u64, 7)
            }
            0x1d => {
                let product = u128::from(a) * u128::from(b);
                ((product >> 64) as u64, product as u64, 7)
            }
            0x1e => {
                require(b != 0 && b != u64::MAX)?;
                let (a, b) = (a.cast_signed(), b.cast_signed());
                ((a % b).cast_unsigned(), (a / b).cast_unsigned(), 68)
            }
            _ => {
                require(b != 0)?;
                (a % b, a / b, 68)
            }
        };
        (*self.hi, *self.lo) = (hi, lo);
        self.stall(clocks);
        Ok(())
    }

    /// LWL and LWR.
    #[inline(never)]
    fn load_part(&mut self, word: Word, old: u64) -> Done {
        let address = self.address(word, 1)?;
        let at = self.place(address, NO_READ)?;
        self.accessed(address, at, 0);
        let value = self.word(at & !3).0;
        let shift = 8 * (at & 3);
        let value = if word.opcode() == 0x22 {
            sign(value << shift | old as u32 & ((1 << shift) - 1))
        } else {
            let shift = 24 - shift;
            let low = old as u32 & !(u32::MAX >> shift) | value >> shift;
            if shift == 0 {
                sign(low)
            } else {
                old & 0xffff_ffff_0000_0000 | u64::from(low)
            }
        };
        self.set(word.rt(), value);
        Ok(())
    }

    /// Memory is coherent here, so apart from a bad address
    /// only the records of lines held can change.
    #[inline(never)]
    fn cache(&mut self, word: Word) -> Done {
        // Refuse an uncovered selector before even translating its operand.
        // Index Load Tag sets TagLo, which only the exact step does.
        let operation = word.rt();
        require(crate::integer_ir::supported_cache_op(operation) && !matches!(operation, 4 | 5))?;
        let address = self.address(word, 4)?;
        let physical = if sign(address as u32) == address && address as u32 >> 30 == 2 {
            address as u32 & 0x1fff_ffff
        } else {
            self.place(address, NO_READ)?
        };
        self.cache_line(operation, address, physical)
    }

    /// The operation on the line of an address that lies at `physical`.
    #[inline(always)]
    fn cache_line(&mut self, operation: usize, address: u64, physical: u32) -> Done {
        self.rounds.changed = true;
        #[cfg(feature = "compiled-cpu")]
        self.forget_hit((address >> 4) as usize % DATA_LINES);
        let data = &self.data[(address >> 4) as usize % DATA_LINES];
        let changed = *data & CHANGED != 0;
        let (code_line, data_line) = ((physical >> 5) + 1, (physical >> 4) + 1);
        let held = *data & LINE == data_line;
        // Every operation below that ends the record shows the line.
        let ends = match operation {
            0x01 | 0x09 => true,
            0x0d => !held,
            0x11 | 0x15 | 0x19 => held,
            _ => false,
        };
        if ends && *data & UNWRITTEN != 0 && self.rsp_runs {
            let (line, index) = (*data & LINE, (address >> 4) as usize % DATA_LINES);
            self.post(line - 1, self.unwritten[index])?;
        }
        let code = &mut self.fetched[(address >> 5) as usize % FETCH_LINES];
        let data = &mut self.data[(address >> 4) as usize % DATA_LINES];
        // The costs are the exact engine's, which depend on the write-backs
        // just before. Here Index Writeback Invalidate and Hit Writeback, which
        // mostly run over ranges, count as one of a row. Hit Writeback
        // Invalidate, mostly for the ends of a range, counts as alone.
        let clocks = match operation {
            // Index Invalidate and Index Store Tag.
            0x00 => {
                *code = 0;
                cpu_stall::INSTRUCTION_INDEX_INVALIDATE
            }
            0x08 => {
                *code = 0;
                cpu_stall::index_tag(operation)
            }
            0x09 => {
                *data = 0;
                cpu_stall::index_tag(operation)
            }
            // Hit Invalidate.
            0x10 if *code == code_line => {
                *code = 0;
                cpu_stall::INSTRUCTION_LINE_INVALIDATE
            }
            0x10 | 0x18 => cpu_stall::INSTRUCTION_HIT_OPERATION,
            // Fill I. The next fetch pays for the line.
            0x14 => 0,
            // Index Writeback Invalidate.
            0x01 => match (std::mem::take(data), changed) {
                (0, _) => cpu_stall::DATA_LINE_ABSENT,
                (_, true) => WRITE_BACK_IN_A_ROW,
                (_, false) => cpu_stall::data_write_back_invalidate(false),
            },
            // Create Dirty Exclusive.
            0x0d => {
                self.breaks_round |= !held;
                *data = if held { *data } else { data_line } | CHANGED;
                match (changed, held) {
                    (true, true) => cpu_stall::DATA_LINE_KEPT_DIRTY,
                    (true, false) => cpu_stall::data_write_back_invalidate(true),
                    (false, _) => cpu_stall::DATA_LINE_PRESENT,
                }
            }
            // Hit Invalidate, Hit Writeback Invalidate and Hit Writeback.
            _ if !held => cpu_stall::DATA_LINE_ABSENT,
            0x11 => {
                *data = 0;
                cpu_stall::DATA_LINE_PRESENT
            }
            0x15 => {
                *data = 0;
                cpu_stall::data_write_back_invalidate(changed)
            }
            _ => {
                *data = data_line;
                if changed {
                    WRITE_BACK_IN_A_ROW
                } else {
                    cpu_stall::data_write_back(false)
                }
            }
        };
        debug_assert!(clocks <= WRITE_BACK_IN_A_ROW);
        self.stall(clocks);
        Ok(())
    }

    #[inline(always)]
    fn move_float(&mut self, word: Word, value: u64) -> Done {
        require(word.0 & 0x7ff == 0)?;
        let (rt, rd) = (word.rt(), word.rd());
        match word.rs() {
            0 => self.set(rt, sign(self.single(rd))),
            1 => self.set(rt, self.fpr[self.double(rd)]),
            2 => {
                require(rd == 31)?;
                self.set(rt, sign(*self.fcsr));
            }
            4 => self.set_single(rd, value as u32),
            5 => {
                let register = self.double(rd);
                self.fpr[register] = value;
            }
            _ => return Err(Refused),
        }
        Ok(())
    }

    /// ADD, SUB, MUL and DIV of singles. The others are less frequent.
    #[inline(always)]
    fn single_operation(&mut self, word: Word) -> Done {
        let function = word.0 & 63;
        if function >= 4 {
            return self.other_operation(word);
        }
        require(self.fast_fp)?;
        let a = self.fpr[self.double(word.rd())] as u32;
        let b = self.fpr[word.rt()] as u32;
        let (result, clocks) = single_arithmetic(function, a, b)?;
        self.finish_float(word, result.into(), clocks);
        Ok(())
    }

    /// Write a result, clear the causes and take the time.
    #[inline(always)]
    fn finish_float(&mut self, word: Word, result: u64, clocks: u32) {
        *self.fcsr &= !0x0003_f000;
        self.fpr[word.sa() as usize & 31] = result;
        self.stall(clocks);
    }

    fn set_condition(&mut self, function: u32, order: std::cmp::Ordering) {
        let holds = match order {
            std::cmp::Ordering::Less => function & 4,
            std::cmp::Ordering::Equal => function & 2,
            std::cmp::Ordering::Greater => 0,
        };
        let condition = if holds != 0 { 1 << 23 } else { 0 };
        *self.fcsr = *self.fcsr & !0x0083_f000 | condition;
    }

    /// C.cond.S and C.cond.D, which round nothing.
    #[inline(always)]
    fn compare(&mut self, word: Word) -> Done {
        let (ft, fs) = (word.rt(), word.rd());
        require(word.sa() == 0)?;
        let (a, b) = (self.fpr[self.double(fs)], self.fpr[ft]);
        let order = if word.rs() == 16 {
            f32::from_bits(a as u32).partial_cmp(&f32::from_bits(b as u32))
        } else {
            require(self.full_fpr || (fs | ft) & 1 == 0)?;
            f64::from_bits(a).partial_cmp(&f64::from_bits(b))
        };
        self.set_condition(word.0 & 63, order.ok_or(Refused)?);
        Ok(())
    }

    #[inline(never)]
    fn other_operation(&mut self, word: Word) -> Done {
        self.other_operation_here(word)
    }

    #[inline(always)]
    fn other_operation_here(&mut self, word: Word) -> Done {
        let (format, function) = (word.rs(), word.0 & 63);
        let (ft, fs, fd) = (word.rt(), word.rd(), word.sa());
        let a = self.fpr[self.double(fs)];
        if function == 6 && ft == 0 && matches!(format, 16 | 17) {
            // MOV leaves the causes.
            self.fpr[fd as usize & 31] = a;
            return Ok(());
        }
        require(self.fast_fp)?;
        let (result, clocks) = match (format, function) {
            (16 | 17, 0x30..) => return self.compare(word),
            (17, 0..4) => double_arithmetic(function, a, self.fpr[ft])?,
            _ => {
                require(ft == 0)?;
                match format {
                    16 => convert_single(function, a as u32)?,
                    17 => convert_double(function, a)?,
                    20 => convert_integer(function, i64::from(a as i32))?,
                    21 => convert_integer(function, a.cast_signed())?,
                    _ => return Err(Refused),
                }
            }
        };
        self.finish_float(word, result, clocks);
        Ok(())
    }

    fn write_status(&mut self, value: u64) -> Done {
        self.change_status(value as u32)?;
        self.write_latch = value;
        Ok(())
    }

    /// MTC0 to Status or ERET, as [`only_sets_mask`] allows. One that lets an
    /// interrupt in goes to the exact step, which ends the slice for it.
    fn change_status(&mut self, status: u32) -> Done {
        require(only_sets_mask(self.status, status, self.cause))?;
        require(!self.rsp_can_signal || !changes_rcp_gate(self.status, status))?;
        self.status = status;
        self.stall(1);
        Ok(())
    }

    /// ERET to [`Self::epc`] with this much left.
    fn return_with(&mut self, left: i64) -> Done {
        require(left > self.returns_above)?;
        self.change_status(self.status & !Cop0::EXL)?;
        self.returned = true;
        // No round that reads EPC can be told to repeat.
        self.rounds.forget();
        Ok(())
    }

    /// LW of MI_INTR_MASK, which threads save and load with their registers.
    #[cold]
    #[inline(never)]
    fn load_interrupt_mask<const PEEK: bool>(&mut self, word: Word) -> Result<Flow, Refused> {
        require(PEEK && names_interrupt_mask(word.0, self.gpr))?;
        self.set(word.rt(), self.interrupt_mask.into());
        // This port takes the same time whenever it is read.
        self.stall(cpu_stall::RcpReadPort::Mips.word_read(0));
        Ok(Flow::Stepped)
    }

    /// MFC0 of Count with this much left. What a round does may follow from it,
    /// so none that reads it can be told to repeat.
    fn read_count(&mut self, word: Word, left: i64) {
        self.set(word.rt(), sign((self.count)(left)));
        self.rounds.forget();
        self.breaks_round = true;
    }

    /// CTC1 to FCSR.
    fn write_fcsr(&mut self, word: Word) -> Done {
        let (fcsr, raises) = crate::cop1::Cop1::written_fcsr(self.b(word) as u32);
        require(word.0 & 0xffff == 31 << 11 && !raises)?;
        *self.fcsr = fcsr;
        self.fast_fp = has_fast_fp(fcsr);
        self.other_mode = has_other_mode(fcsr);
        Ok(())
    }

    /// A word that [`computes`], in the mode that FCSR names. Some games keep
    /// one for all their arithmetic, and compilers select one to convert to an
    /// unsigned integer and then look at the flags. So unlike with nearest,
    /// Inexact is kept. This costs what the exact step does, with the wait for
    /// the result of such a word just before.
    #[inline(never)]
    fn compute_in_mode(&mut self, word: Word, pc: u64, at: u32) -> Done {
        // The next word can wait for the result only if it is known.
        require(!ends_page(pc))?;
        let (format, function) = (word.rs(), word.0 & 63);
        let (ft, fs, fd) = (word.rt(), word.rd(), word.sa() as u8 & 31);
        let waits = |(result, next)| next == pc && [fs, ft].contains(&usize::from(result));
        let wait = u32::from(self.computed.is_some_and(waits));
        let a = self.fpr[self.double(fs)];
        let compares = function >= 0x30;
        let (result, clocks, exact) = match format {
            16 | 17 if compares => (0, 0, true),
            16 if function < 4 => {
                modes::arithmetic(*self.fcsr, function, a as u32, self.fpr[ft] as u32)?
            }
            _ => {
                require(ft == 0)?;
                match format {
                    16 => modes::from_single(*self.fcsr, function, a as u32)?,
                    17 => modes::from_double(*self.fcsr, function, a)?,
                    20 => modes::from_integer(*self.fcsr, function, i64::from(a as i32))?,
                    21 => modes::from_integer(*self.fcsr, function, a.cast_signed())?,
                    _ => return Err(Refused),
                }
            }
        };
        if compares {
            self.compare(word)?;
        } else {
            self.finish_float(word, result, clocks);
            if !exact {
                *self.fcsr |= 1 << 12 | 1 << 2;
            }
        }
        self.stall(wait);
        let next = self.word(at + 4).0;
        self.computed = (!compares && computes(next)).then(|| (fd, pc.wrapping_add(4)));
        Ok(())
    }
}

/// Without compiled code.
#[cfg(not(feature = "compiled-cpu"))]
impl Burst<'_> {
    #[inline(always)]
    fn has_compiled(&self, _pc: u64) -> bool {
        false
    }

    #[inline(always)]
    fn reaches_compiled(&self, _pc: u64, _called: bool) -> bool {
        false
    }

    #[inline(always)]
    fn run_compiled(&self, pc: u64) -> u64 {
        pc
    }

    #[inline(always)]
    fn leave_changed_code(&self, _at: u32) {}
}

#[inline(always)]
fn branch(word: Word, pc: u64, taken: bool, likely: bool, link: usize) -> Result<Flow, Refused> {
    Ok(Flow::Branch {
        target: if taken {
            pc.wrapping_add(4).wrapping_add(word.immediate() << 2)
        } else {
            pc.wrapping_add(8)
        },
        slot: taken || !likely,
        idles: word.0 == 0x1000_ffff,
        link,
    })
}

#[inline(always)]
fn jump(word: Word, pc: u64, link: usize) -> Result<Flow, Refused> {
    Ok(Flow::Branch {
        target: pc.wrapping_add(4) & !0x0fff_ffff | u64::from(word.0 & 0x03ff_ffff) << 2,
        slot: true,
        idles: link == 0,
        link,
    })
}

#[inline(always)]
fn page_of(address: u64) -> usize {
    (address as u32 >> 12) as usize
}

/// Bits without the sign that need no exception as an operand: zero or
/// normal.
#[inline(always)]
fn ordinary32(bits: u32) -> bool {
    let bits = bits & 0x7fff_ffff;
    bits == 0 || bits.wrapping_sub(0x0080_0000) < 0x7f00_0000
}

#[inline(always)]
fn ordinary64(bits: u64) -> bool {
    let bits = bits & 0x7fff_ffff_ffff_ffff;
    bits == 0 || bits.wrapping_sub(0x0010_0000_0000_0000) < 0x7fe0_0000_0000_0000
}

/// A result strictly inside the normal range rounded there on its own.
#[inline(always)]
fn inside32(bits: u32) -> bool {
    (bits & 0x7fff_ffff).wrapping_sub(0x0080_0001) < 0x7eff_ffff
}

#[inline(always)]
fn inside64(bits: u64) -> bool {
    (bits & 0x7fff_ffff_ffff_ffff).wrapping_sub(0x0010_0000_0000_0001) < 0x7fdf_ffff_ffff_ffff
}

#[inline(always)]
fn zero32(bits: u32) -> bool {
    bits << 1 == 0
}

#[inline(always)]
fn zero64(bits: u64) -> bool {
    bits << 1 == 0
}

/// The result and the clocks beyond the first. Zero operands finish early, as
/// does a multiply by a power of two.
#[inline(always)]
fn single_arithmetic(function: u32, a: u32, b: u32) -> Result<(u32, u32), Refused> {
    require(ordinary32(a) && ordinary32(b))?;
    let (x, y) = (f32::from_bits(a), f32::from_bits(b));
    let zeros = zero32(a) || zero32(b);
    let (result, exact, clocks) = match function {
        0 => (x + y, false, 2),
        1 => (x - y, false, 2),
        2 => {
            let power = a & 0x007f_ffff == 0 || b & 0x007f_ffff == 0;
            (x * y, zeros, if power { 1 } else { 4 })
        }
        _ => {
            require(!zero32(b))?;
            (x / y, zeros, 28)
        }
    };
    let bits = result.to_bits();
    require(inside32(bits) || exact || function < 2 && zero32(bits))?;
    Ok((bits, if zeros { 1 } else { clocks }))
}

fn double_arithmetic(function: u32, a: u64, b: u64) -> Result<(u64, u32), Refused> {
    const FRACTION: u64 = 0x000f_ffff_ffff_ffff;
    require(ordinary64(a) && ordinary64(b))?;
    let (x, y) = (f64::from_bits(a), f64::from_bits(b));
    let zeros = zero64(a) || zero64(b);
    let (result, exact, clocks) = match function {
        0 => (x + y, false, 2),
        1 => (x - y, false, 2),
        2 => {
            let power = a & FRACTION == 0 || b & FRACTION == 0;
            (x * y, zeros, if power { 1 } else { 7 })
        }
        _ => {
            require(!zero64(b))?;
            (x / y, zeros, 57)
        }
    };
    let bits = result.to_bits();
    require(inside64(bits) || exact || function < 2 && zero64(bits))?;
    Ok((bits, if zeros { 1 } else { clocks }))
}

fn convert_single(function: u32, a: u32) -> Result<(u64, u32), Refused> {
    require(ordinary32(a))?;
    let x = f32::from_bits(a);
    Ok(match function {
        4 => {
            require(x >= 0.0)?;
            let clocks = if zero32(a) { 1 } else { 28 };
            (x.sqrt().to_bits().into(), clocks)
        }
        5 => (u64::from(a & 0x7fff_ffff), 0),
        7 => (u64::from(a ^ 0x8000_0000), 0),
        0x21 => (f64::from(x).to_bits(), 0),
        _ => (to_integer(function, x.into())?, 4),
    })
}

fn convert_double(function: u32, a: u64) -> Result<(u64, u32), Refused> {
    require(ordinary64(a))?;
    let x = f64::from_bits(a);
    Ok(match function {
        4 => {
            require(x >= 0.0)?;
            (x.sqrt().to_bits(), if zero64(a) { 1 } else { 57 })
        }
        5 => (a & 0x7fff_ffff_ffff_ffff, 0),
        7 => (a ^ 0x8000_0000_0000_0000, 0),
        0x20 => {
            let bits = (x as f32).to_bits();
            require(inside32(bits) || zero64(a))?;
            (bits.into(), 1)
        }
        _ => (to_integer(function, x)?, 4),
    })
}

fn convert_integer(function: u32, value: i64) -> Result<(u64, u32), Refused> {
    require((-1 << 55..1 << 55).contains(&value))?;
    let bits = match function {
        0x20 => (value as f32).to_bits().into(),
        0x21 => (value as f64).to_bits(),
        _ => return Err(Refused),
    };
    Ok((bits, if value == 0 { 1 } else { 4 }))
}

/// ROUND, TRUNC, CEIL, FLOOR and CVT to a word or a doubleword.
fn to_integer(function: u32, x: f64) -> Result<u64, Refused> {
    let rounded = match function {
        0x08 | 0x0c | 0x24 | 0x25 => x.round_ties_even(),
        0x09 | 0x0d => x.trunc(),
        0x0a | 0x0e => x.ceil(),
        0x0b | 0x0f => x.floor(),
        _ => return Err(Refused),
    };
    if matches!(function, 0x08..=0x0b | 0x25) {
        require(x.abs() < 9_007_199_254_740_992.0)?;
        Ok((rounded as i64).cast_unsigned())
    } else {
        require(x >= -2_147_483_648.0 && rounded < 2_147_483_648.0)?;
        Ok(u64::from((rounded as i32).cast_unsigned()))
    }
}
