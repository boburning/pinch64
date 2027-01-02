// SPDX-License-Identifier: GPL-3.0-or-later

//! DPC_CURRENT in guest time. Commands are still fetched, framed and
//! published at the submitting write; only the address that DPC_CURRENT
//! reports follows the command intake.
//!
//! Accu64 8dd51ed7, docs/qualification/rdp-texture.md, closed scanout, CP0
//! Count after END (1 Count = 2 ticks). LBI1 and LIA1 offer 128-command
//! lists whose LoadBlock is the fourth command. CURRENT first moves at
//! +11..48 and, in LIA1, first reads at least START + 240 at +43..79 or
//! +43..82. At +64 every arm reads exactly START + 240. The no-upload masks
//! go past +240 at +58..98. With a 16-bit upload CURRENT holds at +240
//! until the upload ends, then refills at +1,090..1,131 (3,200 B RGBA16),
//! +730..771 (2,048 B RGBA16), +418..458 (1,024 B IA16) and +732..792
//! (2,048 B IA16). Terminal CURRENT reads +1,252..1,360, +868..979,
//! +580..690 and +868..978. SFR1 reads a FullSync's terminal CURRENT at
//! +1..36 and RFO1 at +12..36. The nemu64-test FREEZE note also expects a
//! 240-byte fetch ahead.
//!
//! Model: the DPC takes up to [`BUFFER_DOUBLEWORDS`] of one transfer at a
//! time. The first arrives [`LATENCY_TICKS`] after the fetch begins, the
//! rest every [`TICKS_PER_DOUBLEWORD`]. An incremental END may fill the
//! unused part of this group once CURRENT reaches the prior END. A fresh
//! group waits until issue completes and the command holding the last
//! word starts, as [`super::texture`] times commands. CURRENT never
//! moves back, so the next fetch's doublewords and a new transfer's START
//! show only from the tick after this fetch's last doubleword. Against
//! those command times the brackets above admit a latency of 48..68 ticks at 2 ticks per
//! doubleword: the IA16 1,024-byte refill bounds it below, and SFR1's
//! three-command list and the +64 cut above. Over that range the +240
//! bracket and the +64 cut bound the rate to about 0.62..2.76 ticks.
//! Not modeled: visible-scanout delays to the intake itself (uploads take
//! theirs in [`super::texture`]), command execution waiting for
//! intake, fetch-ahead while FREEZE holds a transfer, and FREEZE set after
//! a fetch (CURRENT still runs through the intakes already scheduled). A
//! fetch never joins doublewords from different DPC writes or transfers.
//! Accu64 3aba06e2 FEP1 offers 10, 6, 6 and 7 doublewords at intervals of
//! 2,048 Count. The console reaches terminal CURRENT 5..46 Count after
//! the last END, during the first fill. Waiting for consumption at each
//! END would delay that fetch by several full rectangles.
//!
//! DMA_BUSY is set while fetched doublewords have not reached CURRENT,
//! also while their fetch waits for the buffer. CBUF_READY is clear only
//! while such a fetch has not begun, so it reads 1 when idle and through a
//! fetch's latency. Accu64 rdp-texture.md, two-upload fixture (2,048 and
//! 3,200-byte width-one RGBA16 LoadBlocks): before the second data END the
//! console reads `170` or `178` during the upload and `0A8` once the
//! first group has finished. The model reads the same, START_GCLK aside,
//! at every tick of each bracket. After the second END the console reads
//! `170` at +893..971 Count, `0E8` at +989..1,005 and `0A8` at
//! +1,022..1,037. The model reads `170`, `160`, `1E0`, `0E0` and `0A0`
//! (START_GCLK aside), so the console's readings come in order but late:
//! TMEM_BUSY falls at +1,041, DMA_BUSY at +1,079 and CMD_BUSY at +1,081,
//! and `0E0` lasts 4 ticks. With CURRENT still at START the model reads
//! `1A8`, as #1023 does (rdp-commands.md). Not modeled: START_GCLK, which
//! follows PIPE_BUSY while the console's differs with read order (`170`
//! or `178` at one cut); the PipeSync arm's `1F8`; and CBUF_READY clear
//! with no fetch pending (#1023's `068`, #1035's `060` and `068`), which
//! this definition cannot produce: together with the two-upload `0E8` the
//! console's bit looks closer to buffer occupancy.

use super::{Dpc, command, edges::Edge, texture};

/// Doublewords the DPC takes into its command buffer at a time.
const BUFFER_DOUBLEWORDS: usize = 30;
/// CPU ticks from the start of a fetch to its first doubleword in CURRENT.
const LATENCY_TICKS: u64 = 56;
/// CPU ticks between later doublewords of one fetch.
const TICKS_PER_DOUBLEWORD: u64 = 2;
/// Host budget in intakes. A write adds at most one per fetch, two per
/// transfer it begins and a closing one, so a transfer through the whole
/// 24-bit range fits from empty.
const MAX_INTAKES: usize = (1 << 24) / 8;

/// Doublewords that reach DPC_CURRENT one by one from `tick`. With none,
/// CURRENT reads `first` from `tick`, as when a transfer begins.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(super) struct Intake {
    tick: u64,
    first: u32,
    doublewords: u32,
}

impl Edge for Intake {
    fn later(self, ticks: u64) -> Self {
        Self {
            tick: self.tick.wrapping_add(ticks),
            ..self
        }
    }
}

impl Intake {
    fn span(self) -> u64 {
        TICKS_PER_DOUBLEWORD * u64::from(self.doublewords.saturating_sub(1))
    }

    fn last_arrival(self) -> u64 {
        self.tick + self.span()
    }

    fn end(self) -> u32 {
        self.first + 8 * self.doublewords
    }

    /// A fetch that has not begun moves with the commands it waits for. A
    /// START moves by the same rule, so it cannot pass a fetch that stays.
    fn delayed(self, delay: super::contention::Delay) -> Self {
        let begins = self.tick.saturating_sub(LATENCY_TICKS);
        Self {
            tick: self.tick + (delay.intake(begins) - begins),
            ..self
        }
    }

    /// CURRENT at `now`, which must not precede `tick`.
    fn current(self, now: u64) -> u32 {
        let arrived = (now - self.tick) / TICKS_PER_DOUBLEWORD + 1;
        let arrived = u32::try_from(arrived).map_or(self.doublewords, |n| n.min(self.doublewords));
        self.first + 8 * arrived
    }
}

/// One doubleword of a DPC write's fetch.
pub(super) struct Fetched {
    pub(super) words: [u32; 2],
    pub(super) address: u32,
    /// The first doubleword of a transfer.
    pub(super) begins: bool,
    /// When the command holding it starts, once framed.
    pub(super) consumed: Option<u64>,
}

impl Fetched {
    pub(super) fn new(address: u32, begins: bool, bytes: [u8; 8]) -> Self {
        Self {
            address,
            begins,
            words: [
                u32::from_be_bytes(bytes[..4].try_into().unwrap()),
                u32::from_be_bytes(bytes[4..].try_into().unwrap()),
            ],
            consumed: None,
        }
    }
}

/// Only new effects. No existing intakes are copied or retired during
/// planning, including when a later observation cannot be represented.
pub(super) struct Schedule<'a> {
    added: &'a mut Vec<Intake>,
    free: u64,
    used: u8,
    cmd: Option<command::Busy>,
}

/// DPC_CURRENT as a local RSP lead may read it, and on the fast engine
/// DPC_STATUS. Only a DPC write changes what CURRENT reports at a tick,
/// and a lead ends before any: the CPU's DPC writes catch a lead up first,
/// and the RSP's own are not local. Device ticks during a lead retire
/// intakes, which keeps later reads but not earlier ones, so a lead and its
/// replay read this copy taken when the lead began.
#[derive(Default)]
pub(crate) struct CurrentView {
    known: bool,
    shown: u32,
    intakes: Vec<Intake>,
    /// What DPC_STATUS reads where the lead met it, in order.
    statuses: Vec<Steady>,
}

/// DPC_STATUS over ticks in which nothing moves it.
struct Steady {
    from: u64,
    to: u64,
    value: u32,
}

impl CurrentView {
    /// Whether [`Self::read`] reports CURRENT.
    pub(crate) fn known(&self) -> bool {
        self.known
    }

    /// CURRENT at tick `now`. Only for a known view.
    pub(crate) fn read(&self, now: u64) -> u32 {
        debug_assert!(self.known);
        let shown = self.intakes.partition_point(|intake| intake.tick <= now);
        shown
            .checked_sub(1)
            .map_or(self.shown, |last| self.intakes[last].current(now))
    }

    /// The last tick before the next arrival or intake in this view.
    /// Only for a known view. The caller also limits poll laps to the
    /// window, since the next intake beyond it is absent here.
    pub(crate) fn steady_through(&self, now: u64) -> u64 {
        debug_assert!(self.known);
        let shown = self.intakes.partition_point(|intake| intake.tick <= now);
        let arrival = shown
            .checked_sub(1)
            .map(|last| self.intakes[last])
            .filter(|intake| now < intake.last_arrival())
            .map(|intake| {
                intake.tick
                    + ((now - intake.tick) / TICKS_PER_DOUBLEWORD + 1) * TICKS_PER_DOUBLEWORD
            });
        let next = self.intakes.get(shown).map(|intake| intake.tick);
        arrival
            .into_iter()
            .chain(next)
            .min()
            .map_or(u64::MAX, |change| change - 1)
    }

    /// DPC_STATUS at tick `now` and the last tick through which it holds, if
    /// [`Dpc::status_view`] has added that.
    pub(crate) fn status(&self, now: u64) -> Option<(u32, u64)> {
        let added = self.statuses.partition_point(|steady| steady.from <= now);
        let steady = &self.statuses[added.checked_sub(1)?];
        (now < steady.to).then_some((steady.value, steady.to - 1))
    }

    /// Whether STATUS moved after a tick from `reached` on that the lead may
    /// have read it at, and by `time`.
    pub(crate) fn status_moves(&self, reached: u64, time: u64) -> bool {
        let passed = self.statuses.partition_point(|steady| steady.to <= reached);
        let next = self.statuses.get(passed);
        next.is_some_and(|steady| steady.from < time && steady.to <= time)
    }
}

impl Dpc {
    /// A known CURRENT before intakes of `(tick, first, doublewords)` in order.
    #[cfg(test)]
    pub(crate) fn with_intakes(shown: u32, intakes: &[(u64, u32, u32)]) -> Self {
        let mut dp = Self {
            shown_current: shown,
            ..Self::default()
        };
        for &(tick, first, doublewords) in intakes {
            dp.intakes.push_back(Intake {
                tick,
                first,
                doublewords,
            });
        }
        dp.cursor.current = dp.intakes.back().map_or(shown, |last| last.end());
        assert!(dp.valid_intakes(0));
        dp
    }

    /// The address DPC_CURRENT reports at tick `now`.
    pub(super) fn reported_current(&self, now: u64) -> u32 {
        let shown = self.intakes.partition_point(|intake| intake.tick <= now);
        match shown.checked_sub(1).and_then(|last| self.intakes.get(last)) {
            Some(last) => last.current(now),
            None => self.shown_current,
        }
    }

    /// Copy what DPC_CURRENT can report through the last tick of this
    /// lead. Intakes are ordered by first arrival. Keep even a partial
    /// fetch if its first doubleword can show by then.
    pub(crate) fn current_view(&self, view: &mut CurrentView, through: u64) {
        view.known = !self.current_unknown();
        view.shown = self.shown_current;
        view.statuses.clear();
        view.intakes.clear();
        view.intakes.extend(
            self.intakes
                .iter()
                .take_while(|intake| intake.tick <= through),
        );
    }

    /// Add what STATUS reports from `now` until it can change, but no further
    /// than `through`. Returns whether that is known. A SyncFull that comes
    /// ends it, because the DPC has to advance to one. Until then no debt
    /// settles, so the schedule is what a later read would see.
    pub(crate) fn status_view(&self, view: &mut CurrentView, now: u64, through: u64) -> bool {
        let end = self.next_due().map_or(through, |due| due.min(through));
        let Some(steady) = self.status_steady_through(now).filter(|_| now < end) else {
            return false;
        };
        view.statuses.push(Steady {
            from: now,
            to: end.min(steady.saturating_add(1)),
            value: self.status(now),
        });
        true
    }

    /// Plan CURRENT and CMD_BUSY for a write's fetch at `now`. `cursor`
    /// is the address the fetch left, which CURRENT reports at the end.
    /// `earlier` is `intake_free` and the last arrival of the intakes before
    /// it, after whatever this write moves them by.
    /// [`Self::intake_room`] must have allowed the fetch.
    pub(super) fn plan_intake<'a>(
        &self,
        fetched: &[Fetched],
        now: u64,
        work: &texture::Transfer,
        cursor: u32,
        earlier: (u64, u64),
        added: &'a mut Vec<Intake>,
    ) -> Option<Schedule<'a>> {
        added.clear();
        let (intake_free, last_arrival) = earlier;
        // Held command work keeps its group, however late the write.
        let held = intake_free > self.work_now(now);
        let mut free = intake_free.max(now);
        let mut used = if held { self.intake_used } else { 0 };
        // Only advance past the last arrival when another address really
        // needs to be shown. The last tick itself is a valid arrival.
        let mut last = Some(last_arrival).filter(|&tick| tick > now);
        let next = |last: Option<u64>| last.map_or(Some(0), |tick| tick.checked_add(1));
        let (mut first_arrival, mut framed_arrival) = (None, None);
        let mut rest = fetched;
        while let Some(first) = rest.first() {
            // Only an extension of a completed fetch can use the slack.
            // An END offered while CURRENT trails it still queues a new
            // group, as in the two-upload control below.
            if !first.begins && last.is_none() && used != 0 {
                free = now;
            } else {
                used = 0;
            }
            let room = BUFFER_DOUBLEWORDS - usize::from(used);
            let span = rest
                .iter()
                .take(room)
                .skip(1)
                .position(|next| next.begins)
                .map_or(rest.len().min(room), |at| at + 1);
            let (fetch, later) = rest.split_at(span);
            if first.begins {
                let shown = next(last)?.max(free);
                added.push(Intake {
                    tick: shown,
                    first: first.address,
                    doublewords: 0,
                });
                last = Some(shown);
            }
            let intake = Intake {
                tick: free.checked_add(LATENCY_TICKS)?.max(next(last)?),
                first: first.address,
                doublewords: span as u32,
            };
            added.push(intake);
            let arrival = intake.tick.checked_add(intake.span())?;
            last = Some(arrival);
            first_arrival.get_or_insert(intake.tick);
            if let Some(at) = fetch.iter().rposition(|word| word.consumed.is_some()) {
                // The full span has just been checked.
                framed_arrival = Some(intake.tick + TICKS_PER_DOUBLEWORD * at as u64);
            }
            // An unframed command waits at least until earlier work ends.
            let consumed = fetch
                .last()
                .and_then(|word| word.consumed)
                .unwrap_or(work.through);
            free = consumed.max(free.checked_add(TICKS_PER_DOUBLEWORD * span as u64)?);
            // No extension can use this group if it drains before arrival.
            used = if span < room && arrival < consumed {
                used + span as u8
            } else {
                0
            };
            rest = later;
        }
        // A transfer that begins with nothing to fetch, or none fetched.
        let end = added
            .last()
            .copied()
            .or(self.intakes.back())
            .map_or(self.shown_current, |intake| intake.end());
        if end != cursor {
            added.push(Intake {
                tick: free.max(next(last)?),
                first: cursor,
                doublewords: 0,
            });
        }
        // Without a fetch the group is unchanged, also when FREEZE holds the
        // commands that will release it.
        if fetched.is_empty() {
            free = intake_free;
            used = if held { self.intake_used } else { 0 };
        }
        let cmd = match first_arrival.zip(framed_arrival) {
            Some((first, framed)) => Some(command::busy(first, framed, work.cmd_through)?),
            None => None,
        };
        Some(Schedule {
            added,
            free,
            used,
            cmd,
        })
    }

    pub(super) fn commit_intake(&mut self, schedule: Schedule<'_>, now: u64) {
        self.retire_intakes(now);
        debug_assert!(self.intakes.len() + schedule.added.len() <= MAX_INTAKES);
        self.intakes.extend(schedule.added.drain(..));
        self.intake_free = schedule.free;
        self.intake_used = schedule.used;
        if let Some(cmd) = schedule.cmd {
            self.extend_cmd(cmd);
        }
    }

    /// The first fetched doubleword that has not reached CURRENT by `now`.
    fn pending_intake(&self, now: u64) -> Option<Intake> {
        self.intakes
            .iter()
            .find(|intake| intake.doublewords > 0 && intake.last_arrival() > now)
    }

    /// DMA_BUSY: fetched doublewords are still on their way to CURRENT.
    pub(super) fn dma_busy(&self, now: u64) -> bool {
        self.pending_intake(now).is_some()
    }

    /// CBUF_READY: no fetch waits for the command buffer to drain, because
    /// none is pending or the pending one has begun.
    pub(super) fn cbuf_ready(&self, now: u64) -> bool {
        self.pending_intake(now)
            .is_none_or(|intake| intake.tick.saturating_sub(now) <= LATENCY_TICKS)
    }

    /// The ticks after `now` at which DMA_BUSY or CBUF_READY can change first.
    pub(super) fn intake_edges(&self, now: u64) -> impl Iterator<Item = u64> + use<> {
        self.pending_intake(now).into_iter().flat_map(|intake| {
            let begins = intake.tick.saturating_sub(LATENCY_TICKS);
            [begins, intake.last_arrival()]
        })
    }

    /// Whether the host budget holds the intakes of a fetch of
    /// `doublewords` that begins `transfers` transfers.
    pub(super) fn intake_room(&self, doublewords: usize, transfers: usize, now: u64) -> bool {
        let pending = self.intakes.len() - self.retired(now);
        // The first fetch may have less than a full group left.
        let used = if pending == 0 && self.intake_free > self.work_now(now) {
            usize::from(self.intake_used)
        } else {
            0
        };
        let added = (used + doublewords).div_ceil(BUFFER_DOUBLEWORDS) + 2 * transfers + 1;
        pending + added <= MAX_INTAKES
    }

    /// Whether CURRENT no longer changes after `now`.
    pub(super) fn intake_idle(&self, now: u64) -> bool {
        self.retired(now) == self.intakes.len() && self.intake_free <= self.work_now(now)
    }

    /// How many leading intakes no longer change CURRENT at `now`: each is
    /// complete or followed by one already shown.
    fn retired(&self, now: u64) -> usize {
        let shown = |intake: &Intake| intake.tick <= now;
        let mut retired = 0;
        let mut front = self.intakes.front().filter(shown);
        while let Some(intake) = front {
            front = self.intakes.get(retired + 1).filter(shown);
            if front.is_none() && intake.last_arrival() > now {
                break;
            }
            retired += 1;
        }
        retired
    }

    /// When the latest fetch or START shows in full after `delay`.
    pub(super) fn last_arrival(&self, delay: super::contention::Delay) -> u64 {
        self.intakes
            .back()
            .map_or(0, |last| last.delayed(delay).last_arrival())
    }

    pub(super) fn shift_intakes(&mut self, delay: super::contention::Delay) {
        // In order of `tick`. A long list waits behind slow drawing, and every
        // DPC write comes here.
        let kept = super::contention::kept_prefix(&self.intakes, |intake| {
            intake.delayed(delay).tick == intake.tick
        });
        self.intakes.delay(kept, delay.intakes());
    }

    /// Forgets intakes that no longer change CURRENT at `now`.
    pub(super) fn retire_intakes(&mut self, now: u64) {
        // A short fetch can still hold buffer space after CURRENT catches up.
        if self.intakes.len() == 0 && self.intake_used == 0 {
            return;
        }
        if self.intake_free <= self.work_now(now) {
            self.intake_used = 0;
        }
        let retired = self.retired(now);
        if let Some(last) = retired.checked_sub(1).and_then(|at| self.intakes.get(at)) {
            self.shown_current = last.end();
            self.intakes.drop_front(retired);
        }
    }

    /// Restored intakes must be ordered, within budget and end at the
    /// address the fetch reached. A partial group must still be in use.
    pub(super) fn valid_intakes(&self, now: u64) -> bool {
        if self.intakes.len() > MAX_INTAKES {
            return false;
        }
        let mut last = None;
        let mut end = self.shown_current;
        for intake in self.intakes.iter() {
            if intake.doublewords as usize > BUFFER_DOUBLEWORDS
                || last.is_some_and(|at| at >= intake.tick)
                || intake.first.checked_add(8 * intake.doublewords).is_none()
            {
                return false;
            }
            let Some(arrival) = intake.tick.checked_add(intake.span()) else {
                return false;
            };
            last = Some(arrival);
            end = intake.end();
        }
        end == self.cursor.current
            && (self.intake_used == 0
                || usize::from(self.intake_used) < BUFFER_DOUBLEWORDS
                    && 8 * u32::from(self.intake_used) <= end
                    && self.work_now(now) < self.intake_free
                    && last.is_none_or(|at| at < self.intake_free)
                    && self.intake_free <= self.load_through)
    }

    pub(super) fn hash_intakes(&self, hash: &mut sha2::Sha256, now: u64) {
        use sha2::Digest;
        if self.intake_idle(now) {
            return;
        }
        let retired = self.retired(now);
        hash.update(b"DPIN\0");
        hash.update(self.reported_current(now).to_be_bytes());
        let work = self.work_now(now);
        let free = if self.intake_free > work {
            self.intake_free
        } else {
            now
        };
        hash.update(free.to_be_bytes());
        for intake in self.intakes.iter().skip(retired) {
            hash.update(intake.tick.to_be_bytes());
            hash.update(intake.first.to_be_bytes());
            hash.update(intake.doublewords.to_be_bytes());
        }
        if self.intake_used != 0 && self.intake_free > work {
            hash.update(b"DPTL\0");
            hash.update([self.intake_used]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::GuestTime;
    use crate::dp::{RdpOutput, Submitter};

    #[test]
    fn the_current_view_stops_at_the_last_tick_of_the_lead() {
        // Put the three-doubleword fetch at the end of the ring, and the
        // next transfer and a long tail of later starts at the front.
        let mut dp = Dpc::with_intakes(0x80, &[]);
        dp.intakes.edit().reserve(1024);
        dp.intakes.extend((0..1000).map(|i| Intake {
            tick: 16 + u64::from(i),
            first: 0x200 + 8 * i,
            doublewords: 0,
        }));
        dp.intakes.edit().push_front(Intake {
            tick: 10,
            first: 0x100,
            doublewords: 3,
        });
        dp.cursor.current = 0x200 + 8 * 999;
        assert!(dp.valid_intakes(0));
        assert!(!dp.intakes.edit().as_slices().1.is_empty());
        let mut view = CurrentView::default();
        // Reuse the same storage through successively shorter limits.
        let expected = [0x80, 0x108, 0x108, 0x110, 0x110, 0x118, 0x118, 0x200, 0x208];
        for (through, count) in [(17, 3), (16, 2), (13, 1), (10, 1), (9, 0)] {
            dp.current_view(&mut view, through);
            assert!(view.known());
            assert_eq!(view.intakes.len(), count);
            for tick in 9..=through {
                assert_eq!(view.read(tick), expected[(tick - 9) as usize]);
            }
        }
    }

    /// Offers `words` at tick 0 and returns DPC_CURRENT at every tick.
    fn currents(words: &[u64], ticks: u64) -> Vec<u32> {
        let mut dpc = Dpc {
            output: RdpOutput::Host,
            ..Dpc::default()
        };
        let mut write = |register, value| {
            dpc.write(
                register,
                value,
                GuestTime::from_ticks(0),
                |address, _| Some(words[address as usize / 8].to_be_bytes()),
                Submitter::Cpu.into(),
                None,
            )
        };
        assert!(write(0, 0));
        assert!(write(4, 8 * words.len() as u32));
        (0..ticks)
            .map(|tick| dpc.read(8, GuestTime::from_ticks(tick)).unwrap())
            .collect()
    }

    /// The first tick at which `reached` holds.
    fn first(currents: &[u32], reached: impl Fn(u32) -> bool) -> u64 {
        currents
            .iter()
            .position(|&current| reached(current))
            .unwrap() as u64
    }

    /// Whether `tick` lies in a Count bracket, at 2 ticks per Count.
    fn within(tick: u64, [low, high]: [u64; 2]) -> bool {
        (2 * low..=2 * high).contains(&tick)
    }

    #[test]
    fn current_follows_the_loadblock_intake_brackets() {
        // Accu64 LBI1 and LIA1, closed scanout: SetTextureImage, SetTile,
        // LoadSync, LoadBlock, NoOps and a final FullSync, 128 commands.
        // Per upload: image header, texels, refill past +240 and terminal
        // CURRENT, in Count after END. `None` is the no-upload mask.
        // LBI1 and the masks give no +240 bracket of their own; the +64
        // cut applies.
        let arms = [
            (
                Some((0x3d10_0000u32, 1600u64)),
                [11, 64],
                [1_090, 1_131],
                [1_252, 1_360],
            ),
            (Some((0x3d10_0000, 1024)), [11, 64], [730, 771], [868, 979]),
            (Some((0x3d70_0000, 512)), [43, 82], [418, 458], [580, 690]),
            (Some((0x3d70_0000, 1024)), [43, 79], [732, 792], [868, 978]),
            (None, [11, 64], [58, 98], [0, u64::MAX / 2]),
        ];
        for (upload, reaches_240, refill, terminal) in arms {
            let mut words = [0u64; 128];
            words[1] = 0x3570_0000_0700_0000;
            words[2] = 0x2600_0000_0000_0000;
            if let Some((image, texels)) = upload {
                words[0] = u64::from(image) << 32 | 0x10_0000;
                words[3] = 0x3300_0000_0700_0000 | (texels - 1) << 12 | 0x103;
            }
            words[127] = 0x2900_0000_0000_0000;
            let currents = currents(&words, 3_000);
            let arm = format!("{upload:x?}");
            assert!(within(first(&currents, |c| c > 0), [11, 48]), "{arm}");
            let full = first(&currents, |c| c >= 240);
            assert!(within(full, reaches_240), "{arm} {full}");
            assert_eq!(currents[128], 240, "{arm}");
            let refilled = first(&currents, |c| c > 240);
            assert!(within(refilled, refill), "{arm} {refilled}");
            let done = first(&currents, |c| c == 1024);
            assert!(within(done, terminal), "{arm} {done}");
        }
    }

    #[test]
    fn a_short_list_reaches_end_inside_the_sync_brackets() {
        // SFR1 (+1..36 Count) and RFO1 (+12..36) terminal CURRENT.
        for words in [
            &[0x2900_0000_0000_0000u64][..],
            &[0, 0, 0x2900_0000_0000_0000],
        ] {
            let currents = currents(words, 200);
            let done = first(&currents, |c| c == 8 * words.len() as u32);
            assert!(within(done, [12, 36]), "{done}");
        }
    }

    fn write(dpc: &mut Dpc, register: u32, value: u32, now: u64, words: &[u64]) -> bool {
        dpc.write(
            register,
            value,
            GuestTime::from_ticks(now),
            |address, _| {
                Some(
                    words
                        .get(address as usize / 8)
                        .copied()
                        .unwrap_or(0)
                        .to_be_bytes(),
                )
            },
            Submitter::Cpu.into(),
            None,
        )
    }

    fn reads(dpc: &Dpc, ticks: std::ops::Range<u64>) -> Vec<u32> {
        ticks
            .map(|tick| dpc.read(8, GuestTime::from_ticks(tick)).unwrap())
            .collect()
    }

    #[test]
    fn a_refill_waits_for_the_triangle_spanning_the_fetch_groups() {
        let mut dp = Dpc {
            output: RdpOutput::Host,
            ..Dpc::default()
        };
        let mut words = [0; 36];
        words[0] = 0x0800_0000_0000_0000; // four doublewords
        words[3] = 0x2900_0000_0000_0000; // coefficient, not SyncFull
        words[4] = 0x2700_0000_0000_0000; // PipeSync
        words[31] = 0x0800_0000_0000_0000;
        words[35] = 0x2400_0000_0000_0000; // incomplete rectangle
        assert!(write(&mut dp, 4, 24, 0, &words));
        assert_eq!(reads(&dp, 60..61), [24]);
        assert_eq!(status(&dp, 60) & 0x40, 0);

        // The second END finishes the first triangle, then issues PipeSync
        // and 26 NoOps. The next triangle starts at +183 (4 + 75 + 26*4).
        // Fetch group one ends in its middle at byte 264, so the next
        // doubleword arrives at +239, one intake latency after +183.
        let now = 100;
        assert!(write(&mut dp, 4, 288, now, &words));
        assert_eq!(
            reads(&dp, now + 238..now + 244),
            [264, 272, 272, 280, 280, 288]
        );
        // CMD_BUSY ends four ticks after the last framed word at +241.
        // The rectangle header advanced CURRENT but cannot extend that tail.
        assert_eq!(status(&dp, now + 244) & 0x40, 0x40);
        assert_eq!(status(&dp, now + 245) & 0x40, 0);
    }

    #[test]
    fn a_late_refill_and_its_busy_tail_must_fit_before_committing() {
        let mut words = [0; 31];
        words[0] = 0x2700_0000_0000_0000;
        // The commands finish after 75 + 30*4 = 195 ticks. Word 30
        // starts at +187, so word 31 arrives at +243 and CMD_BUSY ends
        // at +247. Check both sides of those limits.
        for left in [200, 242, 243, 246, 247] {
            let now = u64::MAX - left;
            let mut dp = Dpc::default();
            assert!(write(&mut dp, 0, 0, now, &words));
            let accepted = write(&mut dp, 4, 248, now, &words);
            if left < 247 {
                assert!(!accepted, "{left} ticks left");
                assert!(dp.cursor.start_pending);
                assert_eq!(dp.cursor.end, 0);
                assert_eq!(dp.cursor.current, 0);
                assert!(!dp.pipe_busy());
                assert!(dp.take_capture().commands.is_empty());
                assert!(dp.intake_idle(now) && dp.cmd_idle(now));
                assert_eq!(dp.work_through(now), None);
            } else {
                assert!(accepted);
                let pending = GuestTime::from_ticks(u64::MAX - 30);
                let saved = dp.snapshot(pending);
                assert!(saved.valid_completion(pending.ticks()));
                // Word 31's fetch has begun but it has not arrived.
                assert_eq!(saved.read(8, pending), Some(240));
                assert_eq!(saved.read(12, pending).unwrap() & 0x180, 0x180);
                assert_eq!(saved.read(8, GuestTime::from_ticks(now + 243)), Some(248));
                assert!(saved.cmd_busy(u64::MAX - 1));
                assert!(!saved.cmd_busy(u64::MAX));
            }
        }
    }

    #[test]
    fn a_late_texture_window_cannot_disappear_at_the_time_limit() {
        // The 128-byte load finishes at +120 but TMEM_BUSY runs to +209.
        let words = [0x3d10_0000_0000_1000, 0x3300_0000_0703_f400];
        for left in [208, 209] {
            let now = u64::MAX - left;
            let mut dp = Dpc {
                output: RdpOutput::Host,
                ..Dpc::default()
            };
            assert!(write(&mut dp, 0, 0, now, &words));
            if left == 208 {
                assert!(!write(&mut dp, 4, 16, now, &words));
                assert!(dp.cursor.start_pending);
                assert!(!dp.output_pending() && !dp.pipe_busy());
                assert!(dp.take_capture().commands.is_empty());
            } else {
                assert!(write(&mut dp, 4, 16, now, &words));
                assert!(dp.tmem_busy(u64::MAX - 1));
                assert!(!dp.tmem_busy(u64::MAX));
            }
        }
    }

    #[test]
    fn short_fetch_space_survives_a_checkpoint_only_while_usable() {
        use sha2::Digest;
        let digest = |dp: &Dpc, tick| {
            let mut hash = sha2::Sha256::new();
            dp.hash_state(&mut hash, GuestTime::from_ticks(tick));
            hash.finalize()
        };
        let mut dp = Dpc::default();
        let mut words = [0; 10];
        words[0] = 0x2700_0000_0000_0000;
        assert!(write(&mut dp, 0, 0, 0, &words));
        assert!(write(&mut dp, 4, 80, 0, &words));
        // CURRENT has caught up, the trailing NoOps still await PipeSync.
        let saved = dp.snapshot(GuestTime::from_ticks(80));
        assert!(saved.valid_completion(80));
        assert_eq!(saved.intakes.len(), 0);
        assert_eq!(saved.intake_used, 10);
        let mut other = saved.clone();
        other.intake_used = 0;
        assert_ne!(digest(&saved, 80), digest(&other, 80));
        assert_eq!(
            digest(&saved, saved.intake_free),
            digest(&other, saved.intake_free)
        );
        other.intake_used = 30;
        assert!(!other.valid_completion(80));
        other.intake_used = 11; // Only ten words have been fetched.
        assert!(!other.valid_completion(80));
        assert!(!saved.valid_completion(saved.intake_free));
        let expired = saved.snapshot(GuestTime::from_ticks(saved.intake_free));
        assert!(expired.valid_completion(saved.intake_free));
        assert_eq!(expired.intake_used, 0);
        // A new, empty transfer must not inherit the earlier space.
        assert!(write(&mut dp, 0, 0x400, 80, &words));
        assert!(write(&mut dp, 4, 0x400, 80, &words));
        assert_eq!(dp.intake_used, 0);
    }

    #[test]
    fn a_later_transfer_shows_after_the_earlier_intake_and_never_moves_back() {
        // 40 NoOps at 0, then a 2-NoOp transfer at 0x800 written at tick 10.
        let words = vec![0; 0x900 / 8];
        let mut dpc = Dpc::default();
        assert!(write(&mut dpc, 0, 0, 0, &words));
        assert!(write(&mut dpc, 4, 0x140, 0, &words));
        assert!(write(&mut dpc, 0, 0x800, 10, &words));
        assert!(write(&mut dpc, 4, 0x810, 10, &words));
        let reads = reads(&dpc, 0..1_000);
        let second = reads.iter().position(|&current| current >= 0x800).unwrap();
        assert!(reads[..second].is_sorted());
        assert_eq!(
            reads[second - 1],
            0x140,
            "the first transfer completes first"
        );
        assert_eq!(reads[second], 0x800, "START shows before its fetch arrives");
        assert!(reads[second..].is_sorted());
        assert_eq!(reads.last(), Some(&0x810));
        // The 40 commands start every 4 ticks, so the second, 10-doubleword
        // fetch begins as command 29 starts at tick 116.
        assert_eq!(first(&reads, |current| current > 0xf0), 116 + 56);
    }

    #[test]
    fn a_transfer_promoted_by_unfreezing_shows_its_start() {
        let words = vec![0; 0x3010 / 8];
        let mut dpc = Dpc::default();
        assert!(write(&mut dpc, 0xc, 1 << 3, 0, &words)); // SET_FREEZE
        assert!(write(&mut dpc, 0, 0x1000, 0, &words));
        assert!(write(&mut dpc, 4, 0x1010, 0, &words));
        assert!(write(&mut dpc, 0, 0x3000, 0, &words));
        assert!(write(&mut dpc, 4, 0x3008, 0, &words));
        assert!(write(&mut dpc, 0xc, 1 << 2, 1_000, &words)); // CLR_FREEZE
        let reads = reads(&dpc, 1_000..1_400);
        assert!(reads.contains(&0x1010));
        assert!(reads.contains(&0x3000));
        assert_eq!(reads.last(), Some(&0x3008));
        assert!(reads.is_sorted());
    }

    #[test]
    fn the_digest_does_not_depend_on_when_intakes_retire() {
        use sha2::Digest;
        let digest = |dpc: &Dpc, now| {
            let mut hash = sha2::Sha256::new();
            dpc.hash_state(&mut hash, GuestTime::from_ticks(now));
            hash.finalize()
        };
        let words = vec![0; 100];
        let mut dpc = Dpc::default();
        assert!(write(&mut dpc, 0, 0, 0, &words));
        assert!(write(&mut dpc, 4, 0x320, 0, &words));
        for now in [0, 60, 116, 200, 400, 1_000] {
            let mut pruned = dpc.clone();
            pruned.advance(GuestTime::from_ticks(now));
            assert_eq!(digest(&pruned, now), digest(&dpc, now), "{now}");
            assert_eq!(
                pruned.read(8, GuestTime::from_ticks(now)),
                dpc.read(8, GuestTime::from_ticks(now))
            );
        }
        // Mid-intake the digest still changes as CURRENT moves.
        assert_ne!(digest(&dpc, 60), digest(&dpc, 200));
        assert!(!dpc.intake_idle(200));
        assert!(dpc.intake_idle(1_000));
    }

    #[test]
    fn restored_intakes_must_end_at_the_fetch_and_stay_ordered() {
        let words = vec![0; 100];
        let mut dpc = Dpc::default();
        assert!(write(&mut dpc, 0, 0, 0, &words));
        assert!(write(&mut dpc, 4, 0x320, 0, &words));
        assert!(dpc.valid_intakes(0));
        let mut shortened = dpc.clone();
        shortened.cursor.current = 0x318;
        assert!(!shortened.valid_intakes(0));
        let mut unordered = dpc.clone();
        unordered.intakes.edit().swap(1, 2);
        assert!(!unordered.valid_intakes(0));
        let mut beyond = dpc.clone();
        beyond.intakes.edit().back_mut().unwrap().tick = u64::MAX;
        assert!(!beyond.valid_intakes(0));
        dpc.intakes.edit().back_mut().unwrap().doublewords = u32::MAX;
        assert!(!dpc.valid_intakes(0));
    }

    #[test]
    fn a_transfer_through_the_whole_address_range_fits_the_budget() {
        let mut dpc = Dpc::default();
        let noop = |_, _| Some([0; 8]);
        assert!(dpc.write(
            0,
            0,
            GuestTime::from_ticks(0),
            noop,
            Submitter::Cpu.into(),
            None
        ));
        assert!(dpc.write(
            4,
            0xff_fff8,
            GuestTime::from_ticks(0),
            noop,
            Submitter::Cpu.into(),
            None
        ));
        assert_eq!(
            dpc.read(8, GuestTime::from_ticks(u64::MAX / 2)),
            Some(0xff_fff8)
        );
    }

    #[test]
    fn every_transfer_start_shows_even_right_after_an_empty_transfer() {
        let words = vec![0; 0x210 / 8];
        let mut dpc = Dpc::default();
        for (tick, start, end) in [(0, 0, 8), (1, 0x100, 0x100), (2, 0x200, 0x208)] {
            assert!(write(&mut dpc, 0, start, tick, &words));
            assert!(write(&mut dpc, 4, end, tick, &words));
        }
        let mut seen = reads(&dpc, 2..400);
        seen.dedup();
        assert_eq!(seen, [0, 8, 0x100, 0x200, 0x208]);
    }

    #[test]
    fn an_empty_transfer_still_to_show_keeps_dma_busy_clear() {
        let words = vec![0; 2];
        let mut dpc = Dpc::default();
        for (tick, start, end) in [(0, 0, 8), (1, 0x100, 0x100)] {
            assert!(write(&mut dpc, 0, start, tick, &words));
            assert!(write(&mut dpc, 4, end, tick, &words));
        }
        // The NoOp arrives at 56 and the empty START shows a tick later.
        let status = |tick| dpc.read(0x0c, GuestTime::from_ticks(tick)).unwrap();
        assert_eq!(reads(&dpc, 55..58), [0, 8, 0x100]);
        assert_ne!(status(55) & 1 << 8, 0);
        assert_eq!(status(56) & 1 << 8, 0);
    }

    /// Accu64 two-upload fixture (ID 1465/1467): a 4-command head offered
    /// at +384 Count after START, then two 32-command groups of LoadSync,
    /// a width-one RGBA16 LoadBlock and NoOps, each offered by its own END,
    /// the first at +768 Count and the second `gap` Count later. Returns
    /// the DPC after the first data END, that END's tick, and a closure
    /// that offers the second.
    fn two_upload(texels: u64, dxt: u64, gap: u64) -> (Dpc, u64, impl Fn(&mut Dpc) -> u64) {
        let mut words = [0u64; 68];
        words[..4].copy_from_slice(&[
            0x2700_0000_0000_0000,
            0x2f00_0000_0000_0000,
            0x3d10_0000_0010_0000,
            0x3510_0000_0700_0000,
        ]);
        for group in [4, 36] {
            words[group] = 0x2600_0000_0000_0000;
            words[group + 1] = 0x3300_0000_0700_0000 | (texels - 1) << 12 | dxt;
        }
        let offer = move |dpc: &mut Dpc, register, value, now| {
            assert!(write(dpc, register, value, now, &words));
            // As if the host had applied the loads' effects.
            dpc.stage = crate::dp::OutputStage::Idle;
        };
        let mut dpc = Dpc {
            output: RdpOutput::Host,
            ..Dpc::default()
        };
        let first = 2 * 768;
        for (register, value, now) in [(0, 0, 0), (4, 32, 768), (4, 288, first)] {
            offer(&mut dpc, register, value, now);
        }
        let second = first + 2 * gap;
        let offer_second = move |dpc: &mut Dpc| {
            offer(dpc, 4, 544, second);
            second
        };
        (dpc, first, offer_second)
    }

    /// DPC_STATUS at `tick` without START_GCLK, which on console differs
    /// with the read order (`170` or `178` at the same cut).
    fn status(dpc: &Dpc, tick: u64) -> u32 {
        dpc.read(0x0c, GuestTime::from_ticks(tick)).unwrap() & !8
    }

    #[test]
    fn busy_bits_follow_the_two_upload_status_grid() {
        // Before the second data END, in Count after the first: STATUS
        // `170` (also `178`), or `0A8` once the first group has finished.
        // Every bracket ends before its gap.
        let grid = [
            (1_024, 0x100, 384, [221, 332], 0x170),
            (1_024, 0x100, 384, [263, 326], 0x170),
            (1_600, 0x067, 384, [263, 327], 0x170),
            (1_024, 0x100, 1_024, [904, 965], 0x0a0),
            (1_600, 0x067, 1_024, [874, 969], 0x170),
        ];
        for (texels, dxt, gap, [low, high], expected) in grid {
            let (dpc, first, _) = two_upload(texels, dxt, gap);
            assert!(high < gap);
            for tick in first + 2 * low..=first + 2 * high {
                assert_eq!(status(&dpc, tick), expected, "{texels} {gap} {tick}");
            }
        }
    }

    #[test]
    fn after_the_second_end_the_bits_clear_in_console_order() {
        // 2,048-byte short-gap NOP arm, Count after the second END: `170`
        // at +893..971, `0E8` at +989..1,005 and `0A8` at +1,022..1,037.
        let (mut dpc, _, offer_second) = two_upload(1_024, 0x100, 384);
        let second = offer_second(&mut dpc);
        for tick in second + 2 * 893..=second + 2 * 971 {
            assert_eq!(status(&dpc, tick), 0x170, "{tick}");
        }
        // The model's falls come later (see the module notes), so check
        // the order of the readings rather than their cuts.
        let mut readings = vec![];
        for tick in second + 2 * 893..second + 4_000 {
            let value = status(&dpc, tick);
            if readings.last() != Some(&value) {
                readings.push(value);
            }
        }
        let mut console = [0x170, 0x0e0, 0x0a0].into_iter().peekable();
        for value in &readings {
            console.next_if_eq(value);
        }
        assert!(console.peek().is_none(), "{readings:x?}");
        assert_eq!(readings, [0x170, 0x160, 0x1e0, 0x0e0, 0x0a0]);
        // The documented lag: TMEM_BUSY, DMA_BUSY and CMD_BUSY fall at
        // +1,041, +1,079 and +1,081 Count.
        let fall = |bit: u32| {
            (second + 2 * 893..second + 4_000)
                .find(|&tick| status(&dpc, tick) & bit == 0)
                .map(|tick| tick - second)
        };
        assert_eq!(
            [fall(0x10), fall(0x100), fall(0x40)],
            [Some(2_081), Some(2_158), Some(2_162)]
        );
        // Only the late FullSync, in its own END, closes the pipe.
        dpc.advance(GuestTime::from_ticks(second + 4_000));
        assert!(dpc.pipe_busy());
    }

    #[test]
    fn status_holds_as_long_as_it_says() {
        let mut upload = two_upload(1_024, 0x100, 384);
        let second = (upload.2)(&mut upload.0);
        // A SyncFull after an upload, running and frozen.
        let words = [0, 0x3300_0000_070f_f200, 0, 0x2900_0000_0000_0000];
        let mut ended = Dpc {
            output: RdpOutput::Host,
            ..Dpc::default()
        };
        assert!(write(&mut ended, 0, 0, 10, &words));
        assert!(write(&mut ended, 4, 32, 10, &words));
        // As if the host had drawn it.
        ended.stage = crate::dp::OutputStage::Idle;
        let mut frozen = ended.clone();
        assert!(write(&mut frozen, 0x0c, 1 << 3, 100, &words));
        assert!(frozen.freeze);
        for (name, dpc, from) in [
            ("two uploads", upload.0, second),
            ("a SyncFull", ended, 10),
            ("frozen", frozen, 100),
        ] {
            let read = |dpc: &Dpc, tick| dpc.read(0x0c, GuestTime::from_ticks(tick)).unwrap();
            // What an RSP that never waits reads, and what one reads whose
            // DPC then stays as it was at `now`.
            let mut states = vec![dpc];
            for tick in from + 1..from + 5_000 {
                let mut next = states.last().unwrap().clone();
                next.advance(GuestTime::from_ticks(tick));
                states.push(next);
            }
            let values: Vec<_> = (from..).zip(&states).map(|(t, dpc)| read(dpc, t)).collect();
            assert_ne!(
                name != "frozen",
                values.iter().all(|&value| value == values[0])
            );
            for (at, dpc) in states.iter().enumerate() {
                let steady = dpc.status_steady_through(from + at as u64).unwrap();
                let through = usize::try_from(steady - from).unwrap_or(usize::MAX);
                assert!(through >= at);
                let held = &values[at..=through.min(values.len() - 1)];
                assert!(held.iter().all(|&value| value == values[at]), "{name} {at}");
                // A view of it says the same, up to the SyncFull.
                let (now, mut view) = (from + at as u64, CurrentView::default());
                let due = dpc.next_due().unwrap_or(u64::MAX);
                assert_eq!(dpc.status_view(&mut view, now, from + 5_000), now < due);
                if let [seen] = &view.statuses[..] {
                    assert_eq!((seen.from, seen.value), (now, values[at]), "{name}");
                    assert_eq!(
                        seen.to,
                        (steady.saturating_add(1)).min(due).min(from + 5_000)
                    );
                }
            }
            // It must not end at every tick either.
            let mut windows = 0;
            let mut at = from;
            while at < from + 5_000 {
                at = states[(at - from) as usize]
                    .status_steady_through(at)
                    .unwrap()
                    .saturating_add(1);
                windows += 1;
            }
            assert!(windows < 60, "{name} {windows}");
        }
    }

    #[test]
    fn status_reads_1a8_until_the_first_doubleword_arrives() {
        // Accu64 #1023: CURRENT still at START reads `1A8` (DMA_BUSY,
        // CBUF_READY, PIPE_BUSY and START_GCLK, no CMD_BUSY).
        let words = [0u64; 40];
        let mut dpc = Dpc {
            output: RdpOutput::Host,
            ..Dpc::default()
        };
        assert!(write(&mut dpc, 0, 0x100, 10, &words));
        assert!(write(&mut dpc, 4, 0x100 + 8 * 40, 10, &words));
        let mut at_start = 0;
        for tick in 10..200 {
            let time = GuestTime::from_ticks(tick);
            let value = dpc.read(0x0c, time).unwrap();
            if dpc.read(8, time) == Some(0x100) {
                assert_eq!(value, 0x1a8, "{tick}");
                at_start += 1;
            } else {
                assert_ne!(value & 0x40, 0, "{tick}");
            }
        }
        assert!(at_start > 0);
    }

    /// Wherever a lead begins, its view holds what reads of an untouched DPC
    /// return, and nothing from the SyncFull on or from an earlier lead.
    #[test]
    fn the_status_view_ends_at_the_sync_full() {
        let words = [0, 0x2900_0000_0000_0000];
        let mut dpc = Dpc {
            output: RdpOutput::Host,
            ..Dpc::default()
        };
        assert!(write(&mut dpc, 0, 0, 10, &words));
        assert!(write(&mut dpc, 4, 16, 10, &words));
        let due = dpc.next_due().unwrap();
        let mut view = CurrentView::default();
        let mut moves = 0;
        for from in 10..due + 5 {
            dpc.current_view(&mut view, due + 50);
            assert_eq!(view.status(from), None, "{from}");
            let mut now = from;
            while dpc.status_view(&mut view, now, due + 50) {
                let (value, last) = view.status(now).unwrap();
                for tick in now..=last {
                    let time = GuestTime::from_ticks(tick);
                    assert_eq!(Some(value), dpc.read(0x0c, time), "{tick}");
                    assert_eq!(view.status(tick), Some((value, last)), "{tick}");
                }
                assert!(!view.status_moves(now, last), "{now}");
                assert!(view.status_moves(now, last + 1), "{now}");
                now = last + 1;
                moves += 1;
            }
            assert_eq!(now, due.max(from), "{from}");
            assert_eq!(view.status(now), None, "{from}");
        }
        assert!(moves > due, "{moves} up to {due}");
    }

    #[test]
    fn a_delay_moves_every_fetch_that_has_not_begun() {
        let intakes: super::super::edges::Edges<Intake> = [30, 60, 61, 90, 200]
            .map(|tick| Intake {
                tick,
                first: 0,
                doublewords: 1,
            })
            .into_iter()
            .collect();
        for now in 0..220 {
            for owed in [0, 1, 100] {
                let mut dp = Dpc {
                    intakes: intakes.clone(),
                    ..Dpc::default()
                };
                dp.shift_intakes(super::super::contention::Delay::of(now, 0, owed));
                for (moved, intake) in dp.intakes.iter().zip(intakes.iter()) {
                    let waits = intake.tick.saturating_sub(LATENCY_TICKS) > now;
                    let by = if waits { u64::from(owed) } else { 0 };
                    assert_eq!(moved.tick, intake.tick + by, "{owed} at {now}");
                }
            }
        }
    }
}
