// SPDX-License-Identifier: GPL-3.0-or-later

//! The fast engine: the same guest on coarser, fixed timing.
//!
//! Bounded bursts of ordinary instructions run over this machine's registers
//! and RDRAM in [`burst`]. Anything that a burst does not implement, including
//! every exception, unusual arithmetic case, device register but MI's interrupt
//! mask in a load, and COP0 operation but the usual moves of Status, reads of
//! Count, writes of EPC and ERET, goes to [`Machine::step`]. Nothing recognizes a
//! title, a library or a routine.
//!
//! The timing differs from the exact engine's and is part of the guest's
//! state, as [`PROFILE`]:
//! * no guest cache holds data, so memory is coherent, except that SP DMA
//!   can read older bytes. Those from before a store through cached KSEG0
//!   last for it until the store's line leaves the data line record below or
//!   is written back, or a store through another segment reaches the line.
//!   While the RSP runs, it sees these three, and that other store itself,
//!   only once it has caught up with the CPU, which is ahead of it. A write
//!   near the line by SP DMA, PI, SI or an exact step ends all this for the
//!   whole line. Drawing over the line does not. The CPU always reads its own
//!   stores, also after an invalidation without a write-back;
//! * at most [`POSTED`] such changes wait for the RSP. Stores in a row to one
//!   line count once. A store or CACHE that would add one more first ends the
//!   slice. A fill that would shows them all;
//! * an instruction in a burst takes one tick. One whose line is not among
//!   those that the VR4300's instruction cache would hold also takes
//!   [`LINE_FILL`], and so does a load or store for the data cache. Uncached
//!   code and data count as cached, and a fill that replaces a changed line
//!   costs nothing more. CACHE drops lines from the two records, or adds one
//!   for Create Dirty Exclusive, and otherwise only takes time. An Index Store
//!   Tag drops its line whatever the tag, and Fill I fills none. Exact steps
//!   neither read nor change the records, except to end what SP DMA reads and
//!   for Index Load Tag, which finds the lines there;
//! * integer multiplies and divides, floating-point operations, CACHE, a load
//!   whose register the next word names and a store before another load or
//!   store take the clocks that the exact engine charges for them. Three
//!   CACHE costs are fixed or simpler. A changed line under Hit Writeback or
//!   Index Writeback Invalidate always takes what one in a row does, and under
//!   Hit Writeback Invalidate what one alone does. Fill I leaves its time to
//!   the next fetch. Create Dirty Exclusive leaves a changed line, so the next
//!   operation on it costs as much as after a store;
//! * line fills delay the RDP's work as the exact engine's do, once for all
//!   fills since the last time the devices caught up;
//! * a burst does not maintain the FPU Inexact flag, except for CTC1 to FCSR
//!   and for computations in another rounding mode than nearest. Those two, the
//!   moves of Status, the reads of Count, the writes of EPC, ERET and the loads
//!   of MI's interrupt mask run in a burst only to save host time, and cost and
//!   record what an exact step would, but for a result that the next word can't
//!   wait for;
//! * the CPU runs a slice of up to [`SLICE`] ticks, then the RSP runs to the
//!   same time, then the devices due by then act. A slice ends early at a
//!   timer, video line, interrupt or transfer completion. So an interrupt that
//!   the RSP raises can reach the CPU a slice late, 33 microseconds;
//! * a slice that begins with no work for the RSP or the RDP can take
//!   [`IDLE_SLICE`], and goes on over video lines that the CPU could notice
//!   only by reading a register. What starts that work ends the slice. Of the
//!   lines that it passed, the VI makes the RDRAM reads of the last alone;
//! * every exact step first brings the RSP and then the devices to the CPU's
//!   time, and ends the slice. An interrupt that this raises comes before the
//!   step. The step costs its own tick and stall time;
//! * an exact step that only the CPU can see ([`cpu_local`]) costs the same,
//!   but the RSP and the devices stay where they are and the slice goes on. It
//!   ends there if the step lets a waiting interrupt in;
//! * a Status write or ERET that opens or closes the CPU's gate for the RCP's
//!   interrupts ends the slice first, if MI admits those of a running RSP and
//!   it owes a word that the CPU or a device could notice or that depends on
//!   one. A read of DPC_CURRENT, or of DPC_STATUS before the next SyncFull,
//!   is no such word ([`ahead`]);
//! * a CPU that only waits for an interrupt goes on to the next edge above,
//!   which can be past the slice's end;
//! * an RSP word costs [`RSP_WORD`] with no pipeline, and SP DMA copies at
//!   once.
//!
//! The RSP runs the exact engine's compiled blocks (`native-rsp`), built
//! without the pipeline, where it has them. While DPC_CURRENT or DPC_STATUS holds,
//! whole laps of an RSP loop that waits for it to change pass without running
//! ([`Machine::run_fast_rsp`]). So do whole laps of a CPU loop that waits for a
//! word in RDRAM to change, to the end of its burst, and whole rounds of a
//! thread that yields to itself, to the next edge ([`yields`]). All of these
//! change host time only.
//!
//! All guest state stays in [`Machine`]. [`FastState`] holds what the fast
//! engine adds, and is there exactly while it runs the guest. Either engine
//! can take over from the other between two instructions.

use super::*;
use crate::dp::contention;
pub(crate) use ahead::Ahead;
use burst::{
    Burst, End, GUARD_READ, GUARD_WRITE, NO_READ, NO_WRITE, PAGES, POSTED, Rounds, UNFILLED,
};
pub(crate) use yields::Yields;

mod ahead;
mod burst;
#[cfg(test)]
mod cache_times;
#[cfg(feature = "compiled-cpu")]
pub(crate) mod compiled;
#[cfg(test)]
mod tests;
mod yields;

/// What runs the guest. Host policy: see [`Machine::set_engine`].
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Engine {
    /// The reference timing of every device, cache and pipeline modeled.
    #[default]
    Exact,
    /// Coarser timing for much less host time.
    Fast,
}

/// Names the timing below, which a snapshot continues under. Any change to it
/// needs a new number, and a new look at [`CONTINUES`].
const PROFILE: u8 = 8;
/// The earliest version whose states this one goes on from, under its own
/// timing. Versions 5 to 8 changed when the RSP and the devices catch up, not
/// what [`FastState`] or other stored state means. Set this to [`PROFILE`] if
/// a change to the timing does change that.
const CONTINUES: u8 = 4;
/// Longest time in CPU ticks that the CPU runs ahead of the RSP.
const SLICE: u64 = 3072;
/// The same while neither the RSP nor the RDP has work. Until it ends, the AI
/// has not read the samples due in it, which the CPU could still change.
const IDLE_SLICE: u64 = 8 * SLICE;
/// More ticks than a slice, the instruction at its end and what that owes can
/// put a running RSP and the devices behind the CPU. It only refuses damaged
/// states, which would make them catch up without end.
pub(crate) const MOST_BEHIND: u64 = 1 << 20;
/// Ticks that a line fill takes, for code and for data.
const LINE_FILL: u32 = 44;
/// Half ticks that an RSP word takes.
const RSP_WORD: u64 = 3;

/// The guest timing rules an engine applies. Costs list fixed overrides
/// only. The exact machine supplies the underlying device and stall costs.
#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize)]
pub struct TimingProfile {
    pub name: &'static str,
    pub version: u8,
    pub costs: std::collections::BTreeMap<&'static str, u64>,
}

impl Engine {
    /// The rule version is independent of the build and of the host's
    /// choice of interpreter or compiled code.
    pub fn timing_profile(self) -> TimingProfile {
        match self {
            Self::Exact => TimingProfile {
                name: "exact",
                version: 1,
                costs: Default::default(),
            },
            Self::Fast => TimingProfile {
                name: "fast",
                version: PROFILE,
                costs: [
                    ("slice_ticks", SLICE),
                    ("idle_slice_ticks", IDLE_SLICE),
                    ("burst_instruction_ticks", 1),
                    ("line_fill_ticks", u64::from(LINE_FILL)),
                    ("rsp_half_ticks", RSP_WORD),
                ]
                .into(),
            },
        }
    }
}

/// The VR4300's direct-mapped instruction cache, in lines of 32 bytes.
const FETCH_LINES: usize = 512;
/// Its direct-mapped data cache, in lines of 16 bytes.
const DATA_LINES: usize = 512;

/// The guest state that the fast engine adds, which snapshots and digests
/// carry. A request, drawing pause or stop address can leave a slice
/// unfinished. It continues from here, so guest timing does not depend on the
/// host.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub(crate) struct FastState {
    profile: u8,
    /// The slice is over once guest time reaches this tick.
    slice_end: u64,
    /// Time the running RSP has reached, in half ticks.
    rsp_time: u64,
    /// The physical line, plus one, that each instruction cache line would
    /// hold, indexed by virtual address.
    fetched: Vec<u32>,
    /// The same for the data cache.
    data: Vec<u32>,
    /// What RDRAM would still hold of each line that the CPU has changed and
    /// not written back, for SP DMA.
    unwritten: Vec<[u8; 16]>,
    /// What the RSP has not reached yet: the first `posts` entries.
    posted: Vec<u32>,
    posted_old: Vec<[u8; 16]>,
    posts: u32,
    /// What line fills will take from the RDP's work, in ticks. Counted at the
    /// next [`Machine::sync_fast`], whose time is the same for every host.
    traffic: u32,
    /// Whether the host's [`PageMap::hits`] still follow `data`. Anything but a
    /// burst that changes a record takes this back.
    #[serde(skip)]
    followed: bool,
}

impl FastState {
    fn new(now: crate::GuestTime) -> Self {
        Self {
            profile: PROFILE,
            slice_end: 0,
            rsp_time: 2 * now.ticks(),
            fetched: vec![0; FETCH_LINES],
            data: vec![0; DATA_LINES],
            unwritten: vec![[0; 16]; DATA_LINES],
            posted: vec![0; POSTED],
            posted_old: vec![[0; 16]; POSTED],
            posts: 0,
            traffic: 0,
            followed: false,
        }
    }

    /// Go on from a restored state under this version's timing. Returns
    /// false, with no change, for a version that this one can't continue.
    #[must_use]
    pub(crate) fn adopt(&mut self) -> bool {
        let known = (CONTINUES..=PROFILE).contains(&self.profile);
        if known {
            self.profile = PROFILE;
        }
        known
    }

    /// Whether a restored state is one that a machine can reach at `now`.
    pub(crate) fn valid(&self, now: crate::GuestTime, rsp_active: bool) -> bool {
        let now = now.ticks();
        self.fetched.len() == FETCH_LINES
            && self.data.len() == DATA_LINES
            && self.unwritten.len() == DATA_LINES
            && self.posted.len() == POSTED
            && self.posted_old.len() == POSTED
            && self.posts as usize <= POSTED
            && self.data.iter().enumerate().all(|(index, held)| {
                let line = (held & burst::LINE) as usize;
                held & burst::UNWRITTEN == 0 || line != 0 && (line - 1) % DATA_LINES == index
            })
            && now < u64::MAX / 4
            && self.slice_end <= now + IDLE_SLICE
            && self.rsp_time <= 2 * now
            && (!rsp_active || self.rsp_time / 2 >= now.saturating_sub(MOST_BEHIND))
    }

    /// The earliest time at which the guest can next observe the DPC. The
    /// RSP can be behind the CPU within a slice.
    pub(crate) fn dpc_time(&self, cpu: crate::GuestTime) -> crate::GuestTime {
        cpu.min(crate::GuestTime::from_ticks(self.rsp_time / 2))
    }

    pub(crate) fn hash_state(&self, now: crate::GuestTime, hash: &mut sha2::Sha256) {
        use sha2::Digest;
        hash.update(b"FAST\0");
        hash.update([self.profile]);
        // Where a slice that is over ended does not matter, and a drawing
        // pause can move it.
        let rest = self.slice_end.saturating_sub(now.ticks());
        hash.update(rest.to_be_bytes());
        hash.update(self.rsp_time.to_be_bytes());
        hash.update(self.traffic.to_be_bytes());
        for line in self.fetched.iter().chain(&self.data) {
            hash.update(line.to_be_bytes());
        }
        for (line, bytes) in self.data.iter().zip(&self.unwritten) {
            if line & burst::UNWRITTEN != 0 {
                hash.update(bytes);
            }
        }
        hash.update(self.posts.to_be_bytes());
        for (line, old) in self
            .posted
            .iter()
            .zip(&self.posted_old)
            .take(self.posts as usize)
        {
            hash.update(line.to_be_bytes());
            hash.update(old);
        }
    }

    /// Call `each` with the record of every line in a span of RDRAM that a
    /// store changed and nothing wrote back, the bytes kept for it and its
    /// offset. Only stores through KSEG0 leave such a line, so its physical
    /// address gives its index.
    fn for_unwritten(
        &mut self,
        span: std::ops::Range<usize>,
        mut each: impl FnMut(&mut u32, &mut [u8; 16], usize),
    ) {
        let lines = Lines::new(&span);
        // Few spans hold such a line, so look at many records at once.
        const AT_ONCE: usize = 16;
        let first = lines.first as usize % DATA_LINES;
        let end = first + (lines.count as usize).min(DATA_LINES);
        for part in [
            first..end.min(DATA_LINES),
            0..end.saturating_sub(DATA_LINES),
        ] {
            let records = self.data[part.clone()].chunks_mut(AT_ONCE);
            let kept = self.unwritten[part].chunks_mut(AT_ONCE);
            for (records, kept) in records.zip(kept) {
                let within = |held: u32| {
                    // Without a line, this is beyond every span.
                    let line = (held & burst::LINE).wrapping_sub(1);
                    (held & burst::UNWRITTEN != 0) & lines.contains(line)
                };
                if records.iter().fold(false, |any, &held| any | within(held)) {
                    for (held, kept) in records.iter_mut().zip(kept) {
                        if within(*held) {
                            let line = (*held & burst::LINE) as usize - 1;
                            each(held, kept, line << 4);
                        }
                    }
                }
            }
        }
    }

    /// Put what the RSP finds in this span into RDRAM.
    fn hide(&mut self, ram: &mut [u8], span: std::ops::Range<usize>) {
        self.swap_unwritten(ram, span.clone());
        if self.posts_within(&span) {
            for index in (0..self.posts as usize).rev() {
                self.swap_posted(ram, &span, index);
            }
        }
    }

    /// Undo [`Self::hide`].
    fn reveal(&mut self, ram: &mut [u8], span: std::ops::Range<usize>) {
        if self.posts_within(&span) {
            for index in 0..self.posts as usize {
                self.swap_posted(ram, &span, index);
            }
        }
        self.swap_unwritten(ram, span);
    }

    /// Whether any posted line lies in this span.
    fn posts_within(&self, span: &std::ops::Range<usize>) -> bool {
        let lines = Lines::new(span);
        let posted = &self.posted[..self.posts as usize];
        posted
            .iter()
            .fold(false, |any, &line| any | lines.contains(line))
    }

    fn swap_posted(&mut self, ram: &mut [u8], span: &std::ops::Range<usize>, index: usize) {
        let start = (self.posted[index] as usize) << 4;
        if start < span.end
            && start + 16 > span.start
            && let Some(line) = ram.get_mut(start..start + 16)
        {
            line.swap_with_slice(&mut self.posted_old[index]);
        }
    }

    /// Swap what RDRAM would hold in this span with what the CPU stored. A
    /// second call swaps them back.
    fn swap_unwritten(&mut self, ram: &mut [u8], span: std::ops::Range<usize>) {
        self.for_unwritten(span, |_, kept, start| {
            if let Some(line) = ram.get_mut(start..start + 16) {
                line.swap_with_slice(kept);
            }
        });
    }

    /// A device transfer is about to copy.
    pub(super) fn device_writes(&mut self, (start, bytes, access): crate::dp::DmaSpan) {
        if access == crate::rdp_footprint::Access::Write {
            let start = start as usize;
            self.show_unwritten(start..start + bytes as usize);
        }
    }

    /// CACHE ran as an exact step. Write back what it would, or drop it, which
    /// here shows the line too.
    pub(super) fn cache_step(&mut self, address: u64, physical: u32, operation: usize) {
        match operation {
            0x01 | 0x09 => {
                self.followed = false;
                self.data[(address >> 4) as usize % DATA_LINES] &= !burst::UNWRITTEN;
            }
            0x11 | 0x15 | 0x19 => {
                let start = physical as usize;
                self.show_unwritten(start..start + 1);
            }
            _ => {}
        }
    }

    /// What Index Load Tag finds: TagLo of the line held at this index. A guest
    /// can write back its changed lines by the tags that it finds there.
    pub(super) fn index_tag(&self, address: u64, operation: usize) -> u32 {
        let (record, line_bits, valid) = if operation == 4 {
            (self.fetched[(address >> 5) as usize % FETCH_LINES], 5, 0x80)
        } else {
            let record = self.data[(address >> 4) as usize % DATA_LINES];
            (record & burst::LINE, 4, 0xc0)
        };
        (record.checked_sub(1)).map_or(0, |line| line << line_bits >> 12 << 8 | valid)
    }

    /// RDRAM in this span is written by a device or an exact step, and shows
    /// all that the CPU stored there before.
    pub(crate) fn show_unwritten(&mut self, span: std::ops::Range<usize>) {
        let lines = Lines::new(&span);
        for line in &mut self.posted[..self.posts as usize] {
            *line = if lines.contains(*line) {
                NOTHING
            } else {
                *line
            };
        }
        let mut any = false;
        self.for_unwritten(span, |held, _, _| {
            *held &= !burst::UNWRITTEN;
            any = true;
        });
        self.followed &= !any;
    }
}

/// The 16-byte lines of RDRAM that a span touches. One comparison finds
/// whether a line is among them. Scans look at every entry and store without a
/// condition, so that the compiler tests several at once.
#[derive(Clone, Copy)]
struct Lines {
    first: u32,
    count: u32,
}

impl Lines {
    fn new(span: &std::ops::Range<usize>) -> Self {
        let (first, end) = (span.start >> 4, span.end.div_ceil(16));
        Self {
            first: first as u32,
            count: end.saturating_sub(first) as u32,
        }
    }

    #[inline(always)]
    fn contains(self, line: u32) -> bool {
        line.wrapping_sub(self.first) < self.count
    }
}

/// An entry of [`FastState::posted`] that names no line of RDRAM.
const NOTHING: u32 = u32::MAX;

/// What ERET or MTC0 to Status leaves there. Only these local instructions
/// can change whether IP2 is visible. can_burst excludes ERL, so ERET clears
/// EXL.
fn status_after(word: u32, gpr: &[u64; 32], status: u32) -> Option<u32> {
    match word {
        Cop0::ERET => Some(status & !Cop0::EXL),
        _ if word & 0xffe0_ffff == 0x4080_6000 => Some(gpr[(word >> 16 & 31) as usize] as u32),
        _ => None,
    }
}

/// After checking for a change to the RCP interrupt gate, whether
/// the RSP and devices can neither see nor influence this
/// instruction: MFC0 or MTC0 of Index, EntryLo0, EntryLo1, PageMask, EntryHi,
/// Status, EPC or TagLo, MFC0 of Count, which follows the CPU's own time, TLBR,
/// TLBWI, TLBP, ERET, Index Load Tag, any COP1 operation but a load or store, or
/// LW of MI_INTR_MASK. A store to that mask must first let the RSP and DP
/// catch up: an interrupt they raised under the old mask can precede the
/// store, even when no device deadline was known at the start of the slice.
fn cpu_local(word: u32, gpr: &[u64; 32]) -> bool {
    match word >> 21 {
        0x200 if word & 0xffff == 9 << 11 => true,
        0x200 | 0x204 => {
            word & 0x7ff == 0 && matches!(word >> 11 & 31, 0 | 2 | 3 | 5 | 10 | 12 | 14 | 28)
        }
        0x210 => matches!(word, 0x4200_0001 | 0x4200_0002 | 0x4200_0008 | 0x4200_0018),
        _ if word >> 26 == 0x23 => burst::names_interrupt_mask(word, gpr),
        _ if word >> 26 == 0x2f => matches!(word >> 16 & 31, 4 | 5),
        _ => word >> 26 == 0x11,
    }
}

/// Host translations for bursts, derived from the machine and not guest
/// state.
pub(crate) struct PageMap {
    /// One entry per 4 KiB virtual page of the 32-bit address space: the
    /// physical page base and flags.
    entries: Box<[u32; PAGES]>,
    /// Entries filled from the TLB.
    mapped: Vec<u32>,
    /// The TLB changed since the last burst.
    tlb_changed: bool,
    /// Pages whose entries now refuse loads and stores because deferred RDP
    /// output may depend on them.
    guarded: Vec<(u64, u64)>,
    /// The same as of now, before the entries follow.
    wanted: Vec<(u64, u64)>,
    any_guarded: bool,
    /// What compiled code may access by itself, and the cached segment that
    /// this follows.
    #[cfg(feature = "compiled-cpu")]
    hits: pinch64_native::cpu::Hits,
    #[cfg(feature = "compiled-cpu")]
    hits_segment: u32,
    #[cfg(feature = "compiled-cpu")]
    hits_posted: burst::Posted,
}

impl PageMap {
    fn new(ram_bytes: usize) -> Self {
        let mut entries = vec![UNFILLED | NO_READ | NO_WRITE; PAGES];
        // KSEG0 and KSEG1.
        for page in 0..0x20000 {
            let physical = page << 12;
            let entry = if physical < ram_bytes {
                physical as u32
            } else {
                NO_READ | NO_WRITE
            };
            entries[0x80000 + page] = entry;
            entries[0xa0000 + page] = entry;
        }
        Self {
            entries: entries.try_into().expect("one for each page"),
            mapped: Vec::new(),
            tlb_changed: false,
            guarded: vec![(0, 0); (ram_bytes / 0x1000).div_ceil(64)],
            wanted: vec![(0, 0); (ram_bytes / 0x1000).div_ceil(64)],
            any_guarded: false,
            #[cfg(feature = "compiled-cpu")]
            hits: pinch64_native::cpu::Hits::new(ram_bytes),
            #[cfg(feature = "compiled-cpu")]
            hits_segment: 0,
            #[cfg(feature = "compiled-cpu")]
            hits_posted: burst::Posted::Any,
        }
    }

    /// Bring the entries up to date before a burst.
    fn update(&mut self, dp: Option<&mut crate::dp::Dpc>) {
        if std::mem::take(&mut self.tlb_changed) {
            self.forget_mapped();
        }
        self.guard(dp);
    }

    /// Follow the RDRAM pages that deferred RDP output guards. An access
    /// there tests its exact address with [`Burst::clear`].
    fn guard(&mut self, dp: Option<&mut crate::dp::Dpc>) {
        let deferred = dp.as_ref().is_some_and(|dp| dp.output_deferred());
        // Most bursts find the guards of the one before.
        let current = if self.any_guarded {
            dp.as_ref().is_some_and(|dp| dp.guards_followed())
        } else {
            !deferred
        };
        if current {
            #[cfg(debug_assertions)]
            if let Some(dp) = dp {
                dp.guarded_pages(&mut self.wanted);
                assert_eq!(self.wanted, self.guarded, "the guards that bursts follow");
            }
            return;
        }
        self.any_guarded = deferred;
        match dp {
            Some(dp) => {
                dp.guarded_pages(&mut self.wanted);
                dp.follow_guards();
            }
            None => self.wanted.fill((0, 0)),
        }
        self.follow_wanted();
    }

    fn follow_wanted(&mut self) {
        let pages = || self.guarded.iter().zip(&self.wanted);
        if pages().fold(0, |bits, (held, now)| {
            bits | held.0 ^ now.0 | held.1 ^ now.1
        }) == 0
        {
            return;
        }
        for (index, (held, &wanted)) in self.guarded.iter_mut().zip(&self.wanted).enumerate() {
            let mut bits = (held.0 ^ wanted.0) | (held.1 ^ wanted.1);
            *held = wanted;
            while bits != 0 {
                let bit = bits.isolate_lowest_one();
                let page = index * 64 + bits.trailing_zeros() as usize;
                bits ^= bit;
                let entry = (page as u32) << 12 | guards(wanted, bit);
                self.entries[0x80000 + page] = entry;
                self.entries[0xa0000 + page] = entry;
            }
        }
        self.forget_mapped();
    }

    /// Every change of entries outside a burst ends here.
    fn forget_mapped(&mut self) {
        #[cfg(feature = "compiled-cpu")]
        self.hits.clear();
        for page in self.mapped.drain(..) {
            self.entries[page as usize] = UNFILLED | NO_READ | NO_WRITE;
        }
    }

    /// The instruction at an address that a burst has just looked at.
    /// Deferred RDP output does not matter, since the burst had it drawn.
    fn word(&self, ram: &[u8], pc: u64) -> Option<u32> {
        let entry = self.entries[(pc as u32 >> 12) as usize];
        if pc as i32 as i64 as u64 != pc
            || pc & 3 != 0
            || entry & UNFILLED != 0
            || entry & (NO_READ | GUARD_READ) == NO_READ
        {
            return None;
        }
        let at = (entry & !0xfff | pc as u32 & 0xfff) as usize;
        let bytes = ram.get(at..)?.first_chunk::<4>()?;
        Some(u32::from_be_bytes(*bytes))
    }
}

/// The entry flags of the page at `bit` of the two guarded words.
fn guards((read, write): (u64, u64), bit: u64) -> u32 {
    let flags = |pages: u64, flags| if pages & bit != 0 { flags } else { 0 };
    flags(read, NO_READ | GUARD_READ) | flags(write, NO_WRITE | GUARD_WRITE)
}

/// The map entry of a page outside KSEG0 and KSEG1.
fn mapped_entry(cop0: &Cop0, guarded: &[(u64, u64)], address: u32) -> u32 {
    let ram_bytes = guarded.len() * 64 * 0x1000;
    let address = VirtualAddress(address as i32 as u64);
    let page = |access| match cop0.tlb.translate(address, access) {
        Translation::Mapped(mapped) if (mapped.physical.0 as usize) < ram_bytes => {
            Some(mapped.physical.0 & !0xfff)
        }
        _ => None,
    };
    let Some(base) = page(Access::Load) else {
        return NO_READ | NO_WRITE;
    };
    let index = (base >> 12) as usize;
    let guards = guards(guarded[index / 64], 1 << (index % 64));
    if page(Access::Store).is_some() {
        base | guards
    } else {
        base | guards & !GUARD_WRITE | NO_WRITE
    }
}

/// Where code in RDRAM starts for a handover, above the exception vectors.
const RAM_CODE: u64 = 0xffff_ffff_8000_0400;

/// What [`Machine::burst_fast`] did.
enum Progress {
    /// How much of the request's budget it used: the retired instructions, or
    /// the ticks that the CPU waited.
    Used(u64),
    /// It retired this many instructions. Until the devices change, any
    /// burst would leave the word at the PC to an exact step.
    Stopped(u64),
    /// Nothing: the word at the PC needs an exact step. Whether that step is
    /// [`cpu_local`], and whether it is an ERET.
    Step { local: bool, returns: bool },
}

impl Machine {
    /// Choose what runs the guest from here on. The other engine takes over at
    /// the next place where it can, with the guest as it stands: usually within
    /// a few instructions. The first time, the fast engine waits for code in
    /// RDRAM, which the boot code reaches within a second. The exact engine
    /// keeps the guest while a code record or replay observes it, and runs any
    /// machine that is no whole console. While the fast engine waits, only code
    /// in the exception vectors runs in batches, so a guest that never runs
    /// from other RDRAM is slow.
    ///
    /// On the fast engine a [`RunRequest`] ends less exactly: an event is
    /// reported at the end of its slice, `stop_at` does not stop at a delay
    /// slot that runs with its branch, and a request can retire one instruction
    /// more than its budget. An event that ends a wait starts a slice there, so
    /// the next event can be reported later than it would be alone. It can
    /// also change which video reads count toward the open RDRAM rows.
    ///
    /// This is host policy. Snapshots carry the state of either engine, and
    /// [`Self::restore`] keeps the choice made here.
    pub fn set_engine(&mut self, engine: Engine) {
        self.engine = engine;
    }

    /// The engine that runs the guest now.
    pub fn engine(&self) -> Engine {
        if self.fast.is_some() {
            Engine::Fast
        } else {
            Engine::Exact
        }
    }

    /// Guest time of the last handover, or the start of this boot or
    /// restore if there has been none since. A request to switch may
    /// precede the handover. Exact steps within fast timing never count.
    pub fn engine_since(&self) -> crate::GuestTime {
        self.engine_since
    }

    fn wants_fast(&self) -> bool {
        self.engine == Engine::Fast && self.code_observer.is_none()
    }

    /// Whether the fast engine waits to take over. It does so at a fixed place
    /// in the guest program, which batched instructions could pass. So only
    /// code that [`Self::precedes_fast`] covers runs in batches meanwhile.
    pub(super) fn awaits_fast(&self) -> bool {
        self.fast.is_none() && self.wants_fast() && self.hidden_rdram.is_some()
    }

    pub(super) fn fast_mapping_changed(&mut self) {
        if let Some(map) = self.fast_map.as_mut() {
            map.tlb_changed = true;
        }
    }

    /// Restore is replacing the machine's state, with RDRAM of this size.
    pub(crate) fn fast_restored(&mut self, ram_bytes: usize) {
        self.engine_since = self.cpu.time;
        self.yields = Yields::default();
        if self.ram.len() != ram_bytes {
            self.forget_fast_ram(ram_bytes);
        }
        self.fast_mapping_changed();
    }

    /// Drop what is derived from RDRAM, which gets another size.
    pub(crate) fn forget_fast_ram(&mut self, ram_bytes: usize) {
        self.fast_map = None;
        #[cfg(not(feature = "compiled-cpu"))]
        let _ = ram_bytes;
        #[cfg(feature = "compiled-cpu")]
        if let Some(code) = self.compiled_cpu.take() {
            self.compiled_cpu = compiled::Compiled::new(code.0.mode(), ram_bytes);
        }
    }

    /// Take over if the PC and machine state allow it here: between two
    /// instructions, in RDRAM above the exception vectors.
    pub(super) fn try_enter_fast(&mut self) -> bool {
        if self.cpu.delay_slot.is_some()
            || !self.runs_ram()
            || self.mi_repeat_active()
            || self.mi_upper_active()
            || self
                .cpu_stall
                .is_none_or(|stall| stall.invalidated_fetch || stall.pending != 0)
            || !self.rdram_map().is_identity(self.ram.len())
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
        self.finish_sp_dma();
        self.fast = Some(Box::new(FastState::new(self.cpu.time)));
        self.engine_since = self.cpu.time;
        true
    }

    /// Whether `pc` is in the exception vectors, where [`Self::runs_ram`]
    /// answers alike for every word because they share a page. IPL3 checks the
    /// game's first megabyte with code there. An instruction cache line holds
    /// only such words or none.
    pub(super) fn precedes_fast(pc: VirtualAddress) -> bool {
        (0xffff_ffff_8000_0000..RAM_CODE).contains(&pc.0)
    }

    /// Whether the PC is in RDRAM. Some games run everything from pages that
    /// the TLB maps, their exception handler included.
    pub(super) fn runs_ram(&self) -> bool {
        let pc = self.cpu.pc;
        let end = 0xffff_ffff_8000_0000 + self.ram.len() as u64;
        (RAM_CODE..end).contains(&pc.0)
            || self.cop0.as_ref().is_some_and(|cop0| {
                matches!(
                    cop0.tlb.translate(pc, Access::Load),
                    Translation::Mapped(mapped) if (mapped.physical.0 as usize) < self.ram.len()
                )
            })
    }

    /// Give the guest back to the exact engine if the host asks for it and
    /// nothing of an instruction is still to come. The slice is over, and the
    /// RSP and the devices have reached the CPU's time. RDRAM is current, so
    /// the caches start empty, as they do at the first cached access.
    fn leave_fast(&mut self) -> bool {
        if self.wants_fast()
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
        self.return_rsp();
        if let Some(rsp) = self.rsp.as_mut() {
            rsp.empty_pipeline();
        }
        if let Some(ri) = self.ri.as_mut() {
            ri.forget_read_rows();
        }
        self.fast = None;
        self.engine_since = self.cpu.time;
        self.fast_map = None;
        self.reschedule_devices();
        self.idle_hint = false;
        true
    }

    fn fast_state(&mut self) -> &mut FastState {
        self.fast.as_mut().expect("the fast engine runs")
    }

    /// Complete every SP DMA transfer now.
    fn finish_sp_dma(&mut self) {
        if !self.rsp.as_ref().is_some_and(crate::rsp::Rsp::dma_active) {
            return;
        }
        let layout = self.rdram_map();
        let rsp = self.rsp.as_mut().expect("checked");
        // It copies at once, so nothing waits behind it.
        let span = rsp.dma_spans()[0].map(|(start, bytes, access)| {
            let start = start as usize;
            (start..start + bytes as usize, access)
        });
        let mut read = None;
        let mut writes = false;
        if let (Some(fast), Some((span, access))) = (self.fast.as_mut(), span) {
            if access == crate::rdp_footprint::Access::Write {
                writes = self.yields.follows();
                if writes {
                    let hidden = self.hidden_rdram.as_mut();
                    let (_, pages) = hidden.expect("the fast engine needs it").values_and_pages();
                    self.yields.before_rsp_write(fast, &span, pages);
                }
                fast.show_unwritten(span);
            } else {
                fast.hide(&mut self.ram, span.clone());
                read = Some(span);
            }
        }
        rsp.finish_dma(
            &mut self.ram,
            self.hidden_rdram.as_mut(),
            layout,
            self.ai_observer.as_deref_mut(),
        );
        if let (Some(fast), Some(span)) = (self.fast.as_mut(), read) {
            fast.reveal(&mut self.ram, span);
        }
        if writes && let Some(hidden) = &mut self.hidden_rdram {
            self.yields.after_rsp_write(hidden.values_and_pages().1);
        }
        if let Some(ri) = self.ri.as_mut() {
            ri.forget_read_rows();
        }
    }

    /// Move guest time to `to` and note a timer match on the way.
    fn pass_fast_time(&mut self, to: u64) {
        let now = self.cpu.time;
        if let Some(cop0) = self.cop0.as_mut() {
            cop0.pass(now, to);
        }
        self.cpu.time = crate::GuestTime::from_ticks(to);
    }

    /// Bring the RSP and then the devices to the CPU's time. Returns false
    /// when the host must first draw what the RSP submitted.
    fn sync_fast(&mut self) -> Result<bool, ExecutionExit> {
        let traffic = std::mem::take(&mut self.fast_state().traffic);
        self.yields.broken |= traffic != 0;
        self.note_sync();
        if traffic != 0
            && let Some(dp) = self.dp.as_mut()
        {
            dp.contend(self.cpu.time.ticks(), traffic);
        }
        self.run_fast_rsp()?;
        if self.rdp_output_pending() {
            return Ok(false);
        }
        self.fast_state().posts = 0;
        let time = self.cpu.time;
        // A host's request makes the devices due at the next sync. The RDP
        // must get here without one too, or the RSP, which can be a tick
        // behind, would read another DPC_CURRENT next.
        self.catch_up_devices(time);
        Ok(true)
    }

    /// Bring the devices to `time`.
    fn catch_up_devices(&mut self, time: crate::GuestTime) {
        self.advance_dpc(time);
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
                // advance_devices already scheduled every device. Only the
                // next VI read can have moved since then.
                self.device_deadlines.next = vi.next_service_tick().min(self.device_deadlines.idle);
            }
        }
    }

    /// Bring the RSP to the CPU's time.
    ///
    /// No shape of waiting loop is looked for. After a CURRENT or STATUS read, the
    /// words that follow run ahead for up to one lap. If they lead back to the
    /// read and have set nothing but scalar registers, back to what these held,
    /// each lap that reads the same value would leave everything as it is.
    fn run_fast_rsp(&mut self) -> Result<(), ExecutionExit> {
        let target = 2 * self.cpu.time.ticks();
        // The addresses of the last DPC_CURRENT and the last DPC_STATUS read,
        // and the half ticks up to which they and their passed repeats ran.
        // Track the two registers independently.
        let mut last_reads = [(u16::MAX, 0); 2];
        let mut current = crate::dp::CurrentView::default();
        loop {
            if !self
                .rsp
                .as_ref()
                .is_some_and(crate::rsp::Rsp::cpu_clock_active)
            {
                self.fast_state().rsp_time = target;
                return Ok(());
            }
            let reached = self.fast_state().rsp_time;
            let words = target.saturating_sub(reached) / RSP_WORD;
            if words == 0 {
                return Ok(());
            }
            if let Some(reached) = self.rsp_ahead.pass(reached, target) {
                self.fast_state().rsp_time = reached;
                continue;
            }
            let rsp = self.rsp.as_mut().expect("checked");
            let ran = rsp.run_untimed(words, &mut self.rsp_blocks);
            if ran != 0 {
                self.fast_state().rsp_time += ran * RSP_WORD;
                continue;
            }
            self.yields.rsp_acted = true;
            let read = rsp.next_poll();
            let now = crate::GuestTime::from_ticks(reached / 2);
            if rsp.next_moves_dpc()
                && let Some(dp) = self.dp.as_mut()
            {
                dp.advance(now);
            }
            let (rsp, mut dpc) = self.rsp_with_dpc_at(now).expect("checked");
            if let Err(exit) = rsp.step_untimed(&mut dpc) {
                return match self.rsp_exit(exit) {
                    ExecutionExit::RdpOutputPending => Ok(()),
                    exit => Err(exit),
                };
            }
            self.fast_state().rsp_time += RSP_WORD;
            self.finish_sp_dma();
            if self.rdp_output_pending() {
                return Ok(());
            }
            let Some(read) = read else { continue };
            // Graphics code reads these once for each output it writes and
            // often need not wait, so look for a lap only when the read has
            // come back as soon as a lap would.
            let status = crate::rsp::status_read(read.1);
            let last_read = &mut last_reads[usize::from(status)];
            let (address, ran) = std::mem::replace(last_read, (read.0, reached));
            let longest = crate::rsp::Rsp::LONGEST_IDLE_LAP * RSP_WORD;
            if address != read.0 || reached - ran > longest {
                continue;
            }
            // Only a DPC write changes what CURRENT will report, and a lap
            // makes none, so the view taken now is what each read would see.
            // A change after the window cannot matter to it. For STATUS the
            // same holds up to its next edge.
            // STATUS laps stop before SyncFull. CURRENT laps may cross it:
            // Dpc::advance settles each SyncFull along the way, just as
            // advancing at every read would.
            let (Some(rsp), Some(dp)) = (self.rsp.as_mut(), self.dp.as_ref()) else {
                continue;
            };
            let passed = rsp.idle_poll_laps(read, reached, target, RSP_WORD, |now| {
                if status {
                    return dp.status_steady_through(now);
                }
                dp.current_view(&mut current, target / 2);
                current.known().then(|| current.steady_through(now))
            });
            self.fast_state().rsp_time += passed;
            last_read.1 += passed;
        }
    }

    /// Whether neither the RSP nor the RDP has anything to do. Only an exact
    /// step that brings them to its time can change that.
    fn rcp_rests(&self, time: crate::GuestTime) -> bool {
        !self
            .rsp
            .as_ref()
            .is_some_and(crate::rsp::Rsp::cpu_clock_active)
            && self.dp.as_ref().is_none_or(|dp| dp.rests(time.ticks()))
    }

    /// The next device edge that the CPU could observe through an interrupt
    /// or memory: every one but video reads and audio samples. If the RCP
    /// `rests` or the CPU waits, only some video lines count.
    fn next_fast_edge(&mut self, rests: bool) -> u64 {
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
            self.vi.as_ref().map(|vi| {
                if rests {
                    vi.next_telling_line_tick()
                } else {
                    vi.next_line_tick()
                }
            }),
        ]
        .into_iter()
        .fold(u64::MAX, |edge, tick| edge.min(tick.unwrap_or(u64::MAX)))
    }

    /// The next edge at which a slice from `time` ends.
    fn slice_edge(&mut self, time: crate::GuestTime, rests: bool) -> u64 {
        let timer = self
            .cop0
            .as_ref()
            .map_or(u64::MAX, |cop0| cop0.next_timer_tick(time));
        self.next_fast_edge(rests).min(timer)
    }

    fn start_slice(&mut self, time: crate::GuestTime) {
        let rests = self.rcp_rests(time);
        let edge = self.slice_edge(time, rests);
        let now = time.ticks();
        let most = if rests { IDLE_SLICE } else { SLICE };
        self.fast_state().slice_end = edge.min(now + most).max(now + 1);
        self.yields.slice = now;
    }

    /// Execute a request on the fast engine. Returns the exit and the retired
    /// instructions. Without an exit, the exact engine goes on with the
    /// request.
    pub(super) fn run_fast(
        &mut self,
        request: &RunRequest,
        retired: u64,
    ) -> (Option<ExecutionExit>, u64) {
        let ran = self.run_slices(request, retired);
        self.leave_yields();
        ran
    }

    fn run_slices(
        &mut self,
        request: &RunRequest,
        mut retired: u64,
    ) -> (Option<ExecutionExit>, u64) {
        let within_slice = RunRequest {
            event_at: None,
            ..*request
        };
        // A burst has stopped at a word of the exact step, and nothing since.
        let mut stopped = false;
        let exit = loop {
            if self.rdp_output_pending() {
                break ExecutionExit::RdpOutputPending;
            }
            let ended = self.cpu.time.ticks() >= self.fast_state().slice_end;
            if ended {
                match self.sync_fast() {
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
                if let Some(exit) = self.sample_fast_events() {
                    break exit;
                }
                if self.leave_fast() {
                    return (None, retired);
                }
                self.start_slice(self.cpu.time);
            }
            let progress = if std::mem::take(&mut stopped) && !ended {
                if cfg!(debug_assertions) {
                    let now = self.cpu.time.ticks();
                    let progress = self.burst_fast(request, retired);
                    let stops = match progress {
                        Progress::Used(0) => {
                            self.fast_state().slice_end == 0 || self.rsp_ahead.quiet_ticks(now) > 0
                        }
                        Progress::Step { .. } => !self.rdp_output_pending(),
                        _ => false,
                    };
                    assert!(stops, "a burst runs the word at {:x}", self.cpu.pc.0);
                    progress
                } else {
                    self.stop_for_step()
                }
            } else {
                self.burst_fast(request, retired)
            };
            let (local, returns) = match progress {
                Progress::Used(count) => {
                    retired += count;
                    continue;
                }
                Progress::Stopped(count) => {
                    retired += count;
                    stopped = true;
                    continue;
                }
                Progress::Step { local, returns } => (local, returns),
            };
            if !local {
                match self.sync_fast() {
                    Ok(true) => {}
                    Ok(false) => continue,
                    Err(exit) => break exit,
                }
                // An interrupt raised on the way was there before this step.
                // The step must not run first: a guest that starts an RSP
                // task clears what the last one left for the handler.
                if let Some(exit) = self.sample_fast_events() {
                    self.fast_state().slice_end = 0;
                    break exit;
                }
            }
            let stepped = self.step::<false, false>(None);
            let goes_on = local
                && stepped.is_ok()
                && !self
                    .cop0
                    .as_ref()
                    .is_some_and(|cop0| cop0.interrupt_ready(self.rcp_interrupt_requested()));
            if !goes_on && !matches!(stepped, Err(ExecutionExit::RdpOutputPending)) {
                // A refused step runs again after the host has drawn. Until
                // then its slice goes on, so that no interrupt comes first.
                self.fast_state().slice_end = 0;
            }
            match stepped {
                Ok(Step::Waiting) => {}
                Ok(Step::Retired { .. }) => {
                    retired += 1;
                    if returns && goes_on {
                        retired += self.pass_yields(request, retired);
                    }
                }
                Err(exit) => {
                    let (ExecutionExit::AddressError { address, access }, Some(cop0)) =
                        (exit, self.cop0.as_mut())
                    else {
                        if exit != ExecutionExit::RdpOutputPending {
                            self.pay_fast_stall();
                        }
                        break exit;
                    };
                    cop0.enter_address_error(&self.cpu, address, access);
                    self.cpu.pc = cop0.general_vector();
                    self.flush_cpu_pipeline();
                    self.pay_fast_stall();
                    break ExecutionExit::AddressErrorDelivered { address, access };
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
            self.pay_fast_stall();
        };
        (Some(exit), retired)
    }

    /// Pass the time that an exact step owes, at once.
    fn pay_fast_stall(&mut self) {
        let owed = self
            .cpu_stall
            .as_mut()
            .map_or(0, |stall| std::mem::take(&mut stall.pending));
        if owed != 0 {
            self.pass_fast_time(self.cpu.time.ticks() + u64::from(owed));
        }
    }

    /// Deliver a postponed watch or an interrupt, between slices or before a
    /// step that brings the devices to the CPU's time.
    fn sample_fast_events(&mut self) -> Option<ExecutionExit> {
        let displaced = self.displaced_slot();
        let deferred = self.cpu_stall.is_some_and(|stall| stall.interrupt_delay);
        let requested = self.rcp_interrupt_requested();
        let cop0 = self.cop0.as_mut()?;
        if cop0.tlb_shut_down() {
            return Some(ExecutionExit::TlbShutdown);
        }
        if !cop0.exception_level()
            && !displaced
            && let Some(watch) = cop0.watch_pending.take()
        {
            cop0.enter_general_exception(&self.cpu, 23);
            self.cpu.pc = cop0.general_vector();
            self.flush_cpu_pipeline();
            return Some(ExecutionExit::WatchpointDelivered {
                address: watch.address,
                access: if watch.store {
                    Access::Store
                } else {
                    Access::Load
                },
            });
        }
        if !deferred && !displaced && cop0.interrupt_ready(requested) {
            cop0.set_coprocessor_error(0);
            cop0.enter_general_exception(&self.cpu, 0);
            self.cpu.pc = cop0.general_vector();
            self.flush_cpu_pipeline();
            return Some(ExecutionExit::InterruptDelivered);
        }
        None
    }

    /// Whether a burst can run in this machine state.
    fn can_burst(&self) -> bool {
        let (Some(cop0), Some(stall)) = (&self.cop0, &self.cpu_stall) else {
            return false;
        };
        stall.count_writeback.is_none()
            && !stall.invalidated_fetch
            && !stall.interrupt_delay
            && !self.displaced_slot()
            && cop0.address_mode().0 == OperatingMode::Kernel
            && !cop0.error_level()
            && cop0.watch_lo & 3 == 0
            && cop0.watch_pending.is_none()
            && !self.mi_repeat_active()
            && !self.mi_upper_active()
            && self.code_observer.is_none()
            && self.rdram_map().is_identity(self.ram.len())
    }

    /// Whether the RSP runs and the guest would see an interrupt of it or the
    /// RDP.
    fn rsp_can_signal(&self) -> bool {
        self.rsp
            .as_ref()
            .is_some_and(crate::rsp::Rsp::cpu_clock_active)
            && self.mi.as_ref().is_some_and(|mi| {
                mi.interrupt_requested(MipsInterface::SP_INTERRUPT | MipsInterface::DP_INTERRUPT)
            })
    }

    /// Whether the guest has yet to bring the RSP through a whole word.
    fn owes_rsp_word(&self) -> bool {
        let reached = self.fast.as_ref().expect("the fast engine runs").rsp_time;
        2 * self.cpu.time.ticks() >= reached + RSP_WORD
    }

    /// Whether the word that makes `after` of `status` must first know what
    /// the RSP has raised by now.
    fn gate_waits_for_rsp(&self, status: u32, after: u32) -> bool {
        burst::changes_rcp_gate(status, after)
            && self.rsp_can_signal()
            && self.rsp_ahead.quiet_ticks(self.cpu.time.ticks()) == 0
            && self.owes_rsp_word()
    }

    /// Run a burst toward the slice's end.
    fn burst_fast(&mut self, request: &RunRequest, retired: u64) -> Progress {
        if !self.can_burst() {
            self.yields.broken = true;
            return Progress::Step {
                local: false,
                returns: false,
            };
        }
        let rcp_interrupt = self.rcp_interrupt_requested();
        let rsp_runs = self
            .rsp
            .as_ref()
            .is_some_and(crate::rsp::Rsp::cpu_clock_active);
        let mut rsp_can_signal = self.rsp_can_signal();
        let pc = self.cpu.pc.0;
        let now = self.cpu.time.ticks();
        // A burst can end one instruction late, after a delay slot.
        let budget = request.instruction_budget - retired;
        let mut left = if request.stop_at.is_some() {
            1
        } else {
            let slice = self.fast_state().slice_end - now;
            slice.min(budget).cast_signed()
        };
        if rsp_can_signal {
            let quiet = self.rsp_ahead.quiet_ticks(now).cast_signed();
            if quiet > 0 {
                rsp_can_signal = false;
                left = left.min(quiet);
            }
        }
        let rsp_is_current = rsp_can_signal && !self.owes_rsp_word();
        let returns_above = self
            .yields
            .ignores_returns_for(now)
            .map_or(i64::MAX, |time| left.saturating_sub_unsigned(time));
        let map = self
            .fast_map
            .get_or_insert_with(|| Box::new(PageMap::new(self.ram.len())));
        map.update(self.dp.as_mut());
        #[cfg(feature = "compiled-cpu")]
        if let Some((compiled, code)) = self.compiled_cpu.as_deref_mut() {
            let hidden = self.hidden_rdram.as_mut();
            let moved = hidden.expect("the fast engine needs it").moved();
            compiled.begin(code, &self.ram, moved, &map.guarded);
        }
        let PageMap {
            entries,
            mapped,
            guarded,
            #[cfg(feature = "compiled-cpu")]
            hits,
            #[cfg(feature = "compiled-cpu")]
            hits_segment,
            #[cfg(feature = "compiled-cpu")]
            hits_posted,
            ..
        } = map.as_mut();
        let fast = self.fast.as_mut().expect("the fast engine runs");
        let cop0 = self.cop0.as_ref().expect("checked");
        let dp = self.dp.as_ref();
        let (hidden, written) = self
            .hidden_rdram
            .as_mut()
            .expect("the fast engine needs it")
            .values_and_pages();
        let (fpr, fcsr) = self.cop1.registers_and_fcsr();
        let cop1 = cop0.cop1_usable();
        let cached_segment = if cop0.cached_kseg0() { 4 } else { 8 };
        #[cfg(feature = "compiled-cpu")]
        if !std::mem::replace(&mut fast.followed, true)
            | (std::mem::replace(hits_segment, cached_segment) != cached_segment)
        {
            hits.clear();
        }
        let result = self.cpu_stall.as_ref().and_then(|stall| stall.cop1_result);
        let mut burst = Burst {
            gpr: &mut self.cpu.gpr,
            fpr,
            hi: &mut self.hi_lo.hi,
            lo: &mut self.hi_lo.lo,
            ram: &mut self.ram,
            hidden,
            written,
            map: entries,
            fill: &mut |address| {
                mapped.push(address >> 12);
                mapped_entry(cop0, guarded, address)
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
            count: &|now_left| {
                let taken = (left - now_left).cast_unsigned();
                cop0.count(crate::GuestTime::from_ticks(now + taken))
            },
            fetched: fast.fetched.as_mut_slice().try_into().expect("valid"),
            data: fast.data.as_mut_slice().try_into().expect("valid"),
            unwritten: fast.unwritten.as_mut_slice().try_into().expect("valid"),
            posted: fast.posted.as_mut_slice().try_into().expect("valid"),
            posted_old: fast.posted_old.as_mut_slice().try_into().expect("valid"),
            posts: &mut fast.posts,
            rsp_runs,
            rsp_can_signal,
            rsp_is_current,
            cached_segment,
            fills: 0,
            data_fills: 0,
            stalls: 0,
            cop1,
            fast_fp: cop1 && burst::has_fast_fp(*fcsr),
            other_mode: cop1 && burst::has_other_mode(*fcsr),
            computed: result.map(|fd| (fd, pc)),
            stepped_banks: 0,
            breaks_round: false,
            full_fpr: cop0.full_fpr_width(),
            fcsr,
            status: cop0.status,
            write_latch: cop0.write_latch,
            epc: cop0.epc.0,
            returned: false,
            returns_above,
            interrupt_mask: self.mi.as_ref().map_or(0, MipsInterface::mask),
            cause: cop0.cause(rcp_interrupt),
            publish: None,
            turn: None,
            rounds: Rounds::new(left),
            #[cfg(feature = "compiled-cpu")]
            compiled: burst::Use::new(
                self.compiled_cpu
                    .as_deref_mut()
                    .map(|(compiled, code)| (compiled, &*code)),
                hits,
                hits_posted,
            ),
        };
        let end = burst.run();
        // As the exact step leaves it, if the next word can wait for it.
        let result = burst
            .computed
            .and_then(|(fd, next)| (next == burst.pc).then_some(fd));
        let stepped_banks = burst.stepped_banks;
        self.yields.broken |= burst.breaks_round;
        let (status, write_latch) = (burst.status, burst.write_latch);
        let (epc, returned) = (VirtualAddress(burst.epc), burst.returned);
        // Fills and waits take time, but only instructions count as retired.
        let time = (left - burst.left).cast_unsigned();
        let count = time - (burst.fills + burst.data_fills) * u64::from(LINE_FILL) - burst.stalls;
        let traffic = burst.fills * u64::from(contention::INSTRUCTION_FILL)
            + burst.data_fills * u64::from(contention::DATA_FILL);
        fast.traffic = fast
            .traffic
            .saturating_add(u32::try_from(traffic).unwrap_or(u32::MAX));
        self.cpu.pc = VirtualAddress(burst.pc);
        self.cpu.delay_slot = burst.slot.map(|(branch, resume)| DelaySlot {
            branch_pc: VirtualAddress(branch),
            resume_pc: VirtualAddress(resume),
        });
        if count != 0 {
            let cop0 = self.cop0.as_mut().expect("checked");
            (cop0.status, cop0.write_latch, cop0.epc) = (status, write_latch, epc);
            cop0.ll_bit &= !returned;
            cop0.tlb.advance_by(count);
            self.cpu_stall.as_mut().expect("checked").cop1_result = result;
            if stepped_banks != 0
                && let Some(ri) = &mut self.ri
            {
                for bank in (0..8).filter(|bank| stepped_banks >> bank & 1 != 0) {
                    ri.forget_read_row(bank << 20);
                }
            }
            self.pass_fast_time(now + time);
        }
        match end {
            End::Publish { physical, store } => {
                let start = physical as usize & !7;
                let access = if store { Access::Store } else { Access::Load };
                // Deferred output becomes pending. The loop then asks the
                // host to draw it and comes back here.
                let waits = self.publish_before_access(&(start..start + 8), access);
                debug_assert!(waits.is_err() && self.rdp_output_pending());
                if self.cpu.delay_slot.is_some() {
                    // Without deferral the slot runs with its branch, even
                    // where the branch was the slice's last instruction.
                    let next = self.cpu.time.ticks() + 1;
                    let fast = self.fast_state();
                    fast.slice_end = fast.slice_end.max(next);
                }
                Progress::Used(count)
            }
            End::Idle if count == 0 => {
                self.yields.broken = true;
                let end = self.end_of_wait(request);
                self.pass_fast_time(end);
                // Waiting uses up the request as it does on the exact engine,
                // at an instruction a tick, or a request for a field would not
                // end while the video output is off.
                Progress::Used((end - now).min(budget))
            }
            End::Step if count == 0 => self.stop_for_step(),
            End::Step if self.needs_step() => Progress::Stopped(count),
            _ => Progress::Used(count),
        }
    }

    /// Whether no burst can run the word at the PC before the devices change or
    /// [`Self::stop_for_step`] has looked at it: one of COP0 that no burst runs
    /// or that waits for the RSP, or an access to a page that isn't in RDRAM.
    /// Saves the burst that would find out.
    fn needs_step(&self) -> bool {
        let map = self.fast_map.as_ref().expect("a burst ran");
        let Some(word) = map.word(&self.ram, self.cpu.pc.0) else {
            return false;
        };
        if self.cpu.delay_slot.is_some() {
            return false;
        }
        let cop0 = self.cop0.as_ref().expect("checked");
        if let Some(after) = status_after(word, &self.cpu.gpr, cop0.status) {
            let cause = cop0.cause(self.rcp_interrupt_requested());
            let now = self.cpu.time.ticks();
            return !burst::only_sets_mask(cop0.status, after, cause)
                || word == Cop0::ERET && self.yields.ignores_returns_for(now).is_none()
                || self.gate_waits_for_rsp(cop0.status, after);
        }
        match word >> 26 {
            // MFC0 of Count or Status, MTC0 to EPC.
            0x10 => !matches!(
                word & 0xffe0_ffff,
                burst::READS_COUNT | 0x4000_6000 | burst::WRITES_EPC
            ),
            0x23 if burst::names_interrupt_mask(word, &self.cpu.gpr) => false,
            0x20..=0x2e | 0x31 | 0x35 | 0x37 | 0x39 | 0x3d | 0x3f => {
                let base = self.cpu.gpr[(word >> 21 & 31) as usize];
                let address = base.wrapping_add(word as i16 as u64) as u32;
                let flags = NO_READ | NO_WRITE | UNFILLED | GUARD_READ | GUARD_WRITE;
                map.entries[(address >> 12) as usize] & flags == NO_READ | NO_WRITE
            }
            _ => false,
        }
    }

    /// The burst at the PC can't run the word there.
    fn stop_for_step(&mut self) -> Progress {
        let (now, pc) = (self.cpu.time.ticks(), self.cpu.pc.0);
        let status = self.cop0.as_ref().expect("checked").status;
        let word = self
            .fast_map
            .as_ref()
            .and_then(|map| map.word(&self.ram, pc));
        let after = word.and_then(|word| status_after(word, &self.cpu.gpr, status));
        if after.is_some_and(|after| self.gate_waits_for_rsp(status, after)) {
            if !self.owed_rsp_words_are_quiet() {
                // End the slice before catching up. If its last RSP word
                // needs drawing, the retry still has to sample interrupts
                // even though the RSP now owes no whole word.
                self.fast_state().slice_end = 0;
                return Progress::Used(0);
            }
            if self.rsp_ahead.quiet_ticks(now) > 0 && !self.needs_step() {
                // A burst can run the word now.
                return Progress::Used(0);
            }
        }
        let local = word.is_some_and(|word| cpu_local(word, &self.cpu.gpr));
        let fast = self.fast_state();
        if !local && fast.posts as usize == POSTED {
            // Perhaps only the full list refused this word. A step now
            // would sync first, which empties the list. If the word
            // then had to wait for drawing, a burst would run it after
            // that, so the host would decide which of them does.
            fast.slice_end = 0;
            return Progress::Used(0);
        }
        let repeats = word.is_some_and(|word| yields::repeats(word, &self.cpu.gpr));
        self.yields.broken |= !repeats || !self.holds_code(pc);
        Progress::Step {
            local,
            returns: word == Some(Cop0::ERET),
        }
    }

    /// Until when a CPU that only waits for an interrupt can pass time:
    /// nothing that it does can change what it waits for.
    fn end_of_wait(&mut self, request: &RunRequest) -> u64 {
        let time = self.cpu.time;
        let slice_end = self.fast_state().slice_end;
        let mut end = slice_end;
        // What line fills take from the RDP counts at the slice's end.
        let settled = self.fast_state().traffic == 0;
        if settled
            && !self
                .rsp
                .as_ref()
                .is_some_and(crate::rsp::Rsp::cpu_clock_active)
        {
            let timer = self
                .cop0
                .as_ref()
                .map_or(u64::MAX, |cop0| cop0.next_timer_tick(time));
            // A CPU that only waits notices no more lines beside drawing.
            let edge = self.next_fast_edge(true).min(timer);
            if edge != u64::MAX {
                end = edge;
            }
        }
        request
            .event_at
            .map_or(end, |at| end.min(at.ticks()))
            .max(slice_end)
            .max(time.ticks() + 1)
    }
}
