// SPDX-License-Identifier: GPL-3.0-or-later

//! What other RDRAM traffic costs the RDP work in progress, and what cache
//! line fills wait for it.
//!
//! Nekokabu/N64Research ac4def44, `3_DK64_Desync`, NTSC with the VI off, in
//! RCP clocks that a game list's end moves for each transfer beside it:
//!
//! - `hw/v42_ntsc_001.txt`, means of ten lists: a data cache fill 10.4, an
//!   instruction cache fill 6.4, a fill with a writeback 13.8, a 64-byte RSP
//!   DMA 9.4 and a 512-byte one 71.9.
//! - `hw/v57_ntsc_001.txt`, four lists and three places in RDRAM: an RSP DMA
//!   of 168 bytes 26 to 34, of 344 bytes 45 to 53 and of 1,024 bytes 145 to
//!   155. The line chosen for v42's lengths gives 25, 49 and 144.
//!
//! Model: a transfer that is requested while command work is outstanding adds
//! its cost to a debt. The debt moves the later edges when guest time reaches
//! the next SyncFull, or at the next DPC write, whichever comes first. Until
//! then STATUS, DPC_TMEM and DPC_CURRENT read the old schedule. The intake
//! (DPC_CURRENT, DMA_BUSY and CBUF_READY) follows only at a DPC write, so CPU
//! traffic cannot change what a local RSP lead reads
//! ([`super::intake::CurrentView`]).
//!
//! While the VI reads a picture, each transfer costs more
//! ([`crate::vi::PictureScan::traffic_ticks`]). Beside a plain triangle it
//! costs less ([`plain_ticks`]).
//!
//! Not modeled: other kinds of command in work (beside mostly loads and
//! state commands, patch 0060 of the study has 6.9 to 7.5 for a fill with
//! its writeback), where in RDRAM the transfer lies, the writebacks of Create
//! Dirty Exclusive and Hit Writeback I, Fill I, uncached CPU accesses, PI, SI
//! and AI DMA, and the time that Fill I, writebacks without a fill, uncached
//! accesses and RSP DMA wait for the RDP.

use super::{Dpc, edges::Edge, freeze::Hold};

/// CPU ticks for one 16-byte data cache fill.
pub(crate) const DATA_FILL: u32 = 16;
/// CPU ticks for one 32-byte instruction cache fill.
pub(crate) const INSTRUCTION_FILL: u32 = 10;
/// CPU ticks for one 16-byte data cache writeback.
pub(crate) const WRITE_BACK: u32 = 5;

/// CPU ticks that a cache line fill waits for the RDP's work, and one more while
/// the VI reads the picture. N64Research ac4def44 times fills at uneven
/// intervals beside two game lists (`hw/task_timing_v96_ntsc_001.txt`). Its
/// report puts the average wait of a data and an instruction fill, in CPU
/// cycles, at:
///
/// - VI off: 4.8 and 4.6 beside drawing, 3.7 and 4.5 beside other commands;
/// - the VI reading the picture: 5.95 and 5.95, 5.6 and 5.9.
///
/// A store with a writeback waits like a data fill. One value for all of them
/// is up to 1.3 too high beside other commands with the VI off.
const FILL_WAIT: u32 = 5;
pub(crate) const MAX_FILL_WAIT: u32 = FILL_WAIT + 1;

/// CPU ticks for an RSP DMA started with `length` in SP_RD_LEN or SP_WR_LEN.
pub(crate) fn sp_dma(length: u32) -> u32 {
    let beats = (length >> 3 & 0x1ff) + 1;
    let rows = (length >> 12 & 0xff) + 1;
    rows * (3 + 5 * beats / 3)
}

/// What a transfer that costs `ticks` beside other work takes from a plain
/// triangle ([`super::raster::plain_triangle`]), whose writes are the RDP's
/// only accesses. N64Research ac4def44, the 25 triangles without depth of a
/// game list, 16 of them large and plain, with traffic beside them. In RCP
/// clocks a transfer, VI off and reading the picture, first on the console,
/// then in the study's model without this rule:
///
/// - `hw/task_timing_v95_ntsc_001.txt`: a data fill in the row used last 1.1
///   and 2.6 (5.0, 7.6), in another row 2.3 and 4.7 (9.4, 13.0), an
///   instruction fill 1.1 and 2.1 (5.5, 8.2), a store with its writeback 4.0
///   and 8.4 (15.1, 20.8);
/// - `hw/task_timing_v93_ntsc_001.txt`: an RSP DMA 19 and 33 (37, 44).
///
/// These are differences between the files' rows, as patches 0072 and 0073 of
/// the study give them. So are the shares: 0.24 and 0.35 for the CPU, 0.55
/// and 0.75 for the RSP. The picture was read in anti-aliasing mode 0 only.
fn plain_ticks(ticks: u32, dma: bool, picture: bool) -> u32 {
    let share = match (dma, picture) {
        (false, false) => 15,
        (false, true) => 22,
        (true, false) => 35,
        (true, true) => 48,
    };
    (ticks * share + 32) / 64
}

/// Host budget for `Dpc::plain`: a draw of at least 4 doublewords in every
/// place of a whole 24-bit transfer. Draws past it count as others do.
const MAX_PLAIN: usize = (1 << 24) / 32;

/// Consecutive plain triangles in the schedule, in CPU ticks.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(super) struct Plain {
    start: u64,
    end: u64,
}

impl Edge for Plain {
    fn later(self, ticks: u64) -> Self {
        Self {
            start: self.start.wrapping_add(ticks),
            end: self.end.wrapping_add(ticks),
        }
    }
}

/// Adds a plain triangle's service. In a run only their issue separates the
/// triangles. Another transfer begins a new run.
pub(super) fn plan_plain(plain: &mut Vec<Plain>, service: std::ops::Range<u64>) {
    match plain.last_mut() {
        Some(last) if service.start <= last.end + super::texture::COMMAND_TICKS => {
            last.end = service.end;
        }
        _ if service.is_empty() => {}
        _ => plain.push(Plain {
            start: service.start,
            end: service.end,
        }),
    }
}

/// Ticks that later edges still have to move by.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(super) struct Debt {
    /// Not yet in the command work's edges.
    work: u32,
    /// Not yet in DPC_CURRENT's.
    intake: u32,
}

/// Edges after `now` move by the debt. An edge at `now` already shows.
#[derive(Clone, Copy, Default)]
pub(super) struct Delay {
    now: u64,
    debt: Debt,
}

/// The leading edges that stay put when settling contention. Frequent END
/// writes usually find none or just the interval in progress, even with
/// thousands of edges queued. Keep the logarithmic bound after a long gap.
pub(super) fn kept_prefix<T: Edge>(
    edges: &super::edges::Edges<T>,
    stays: impl Fn(T) -> bool,
) -> usize {
    if !edges.front().is_some_and(&stays) {
        0
    } else if !edges.get(1).is_some_and(&stays) {
        1
    } else {
        edges.partition_point(stays)
    }
}

impl Delay {
    #[cfg(test)]
    pub(super) fn of(now: u64, work: u32, intake: u32) -> Self {
        let debt = Debt { work, intake };
        Self { now, debt }
    }

    /// A command work edge after the delay. [`Dpc::delay`] has checked the
    /// latest one.
    pub(super) fn work(self, tick: u64) -> u64 {
        if tick > self.now {
            tick + u64::from(self.debt.work)
        } else {
            tick
        }
    }

    /// A SyncFull edge. One due at `now` has yet to raise MI.DP.
    fn sync(self, due: u64) -> u64 {
        if due == self.now {
            due + u64::from(self.debt.work)
        } else {
            self.work(due)
        }
    }

    /// What a command work edge after `now` moves by.
    pub(super) fn works(self) -> u64 {
        self.debt.work.into()
    }

    /// What an intake edge after `now` moves by.
    pub(super) fn intakes(self) -> u64 {
        self.debt.intake.into()
    }

    pub(super) fn intake(self, tick: u64) -> u64 {
        if tick > self.now {
            tick + u64::from(self.debt.intake)
        } else {
            tick
        }
    }
}

impl Dpc {
    /// The end of the outstanding work, or zero.
    pub(super) fn work_end(&self) -> u64 {
        if self.load_through == 0 {
            return 0;
        }
        self.load_through.saturating_add(self.debt.work.into())
    }

    /// Whether command work is in progress. Held work uses no RDRAM.
    #[inline]
    fn working(&self, now: u64) -> bool {
        self.work_end() > now && self.hold == Hold::None
    }

    /// Whether no scheduled work or edge is left at `now`.
    pub(crate) fn rests(&self, now: u64) -> bool {
        self.hold == Hold::None && self.last_edge().max(self.work_end()) <= now
    }

    /// CPU ticks that a cache line fill at `now` waits for the work in progress.
    #[inline]
    pub(crate) fn fill_wait(&self, now: u64) -> u32 {
        if !self.working(now) {
            return 0;
        }
        FILL_WAIT + u32::from(self.scan.is_some_and(|scan| scan.reads(now)))
    }

    /// A cache transfer starts at `now` and takes `ticks` from the work in
    /// progress, or more beside a picture. Returns what it took, for
    /// [`Self::refund`].
    #[inline]
    pub(crate) fn contend(&mut self, now: u64, ticks: u32) -> u32 {
        self.take(now, ticks, false)
    }

    /// The same for an RSP DMA of `length`, as written to SP_RD_LEN or
    /// SP_WR_LEN.
    pub(crate) fn contend_dma(&mut self, now: u64, length: u32) {
        self.take(now, sp_dma(length), true);
    }

    #[inline]
    fn take(&mut self, now: u64, ticks: u32, dma: bool) -> u32 {
        if !self.working(now) {
            return 0;
        }
        let ticks = self
            .scan
            .map_or(ticks, |scan| scan.traffic_ticks(now, ticks, dma));
        let ticks = if self.beside_plain(now) {
            plain_ticks(ticks, dma, self.scan.is_some_and(|scan| scan.reads(now)))
        } else {
            ticks
        };
        self.add_debt(ticks)
    }

    /// How far the work has come at `now` in the schedule, which does not
    /// show the debt yet.
    fn scheduled(&self, now: u64) -> u64 {
        now.saturating_sub(self.debt.work.into())
    }

    /// Whether a plain triangle is in work. The debt that a transfer adds puts
    /// the schedule back by as much, so forget what is done first: it must not
    /// count again. Just after a triangle begins, the debt can put the schedule
    /// back before its start, and the next transfers then cost the full amount.
    #[inline]
    fn beside_plain(&mut self, now: u64) -> bool {
        self.retire_plain(now);
        let at = self.scheduled(now);
        self.plain.front().is_some_and(|plain| plain.start <= at)
    }

    /// Adds a transfer's plain triangles after the debt has settled at `now`,
    /// the tick that the work has reached.
    pub(super) fn extend_plain(&mut self, plain: Vec<Plain>, now: u64) {
        self.retire_plain(now);
        let room = MAX_PLAIN - self.plain.len();
        self.plain.extend(plain.into_iter().take(room));
    }

    /// Forgets the triangles that are done by `now`.
    pub(super) fn retire_plain(&mut self, now: u64) {
        let at = self.scheduled(now);
        while self.plain.front().is_some_and(|plain| plain.end <= at) {
            self.plain.drop_front(1);
        }
    }

    pub(super) fn shift_plain(&mut self, shift: impl Fn(u64) -> u64) {
        for plain in self.plain.edit() {
            *plain = Plain {
                start: shift(plain.start),
                end: shift(plain.end),
            };
        }
    }

    fn add_debt(&mut self, ticks: u32) -> u32 {
        // `intake` holds at least `work`.
        let ticks = ticks.min(u32::MAX - self.debt.intake);
        self.debt.work += ticks;
        self.debt.intake += ticks;
        ticks
    }

    /// Takes back a transfer whose instruction stops without an effect.
    pub(crate) fn refund(&mut self, ticks: u32) {
        self.debt.work -= ticks;
        self.debt.intake -= ticks;
    }

    /// The delay that the debt makes from `now`, if work is outstanding and
    /// every edge still fits in guest time.
    pub(super) fn delay(&self, now: u64) -> Delay {
        if self.debt == Debt::default()
            || self.work_through(now).is_none()
            || self
                .last_edge()
                .max(self.last_arrival(Delay::default()))
                .checked_add(self.debt.intake.into())
                .is_none()
        {
            return Delay::default();
        }
        Delay {
            now,
            debt: self.debt,
        }
    }

    /// The end of the work after `delay`.
    pub(super) fn delayed_end(&self, delay: Delay) -> u64 {
        self.load_through + u64::from(delay.debt.work)
    }

    /// Moves the command work's edges and leaves DPC_CURRENT's owed.
    pub(super) fn delay_work(&mut self, delay: Delay) {
        self.load_through = self.delayed_end(delay);
        // The triangle in work moves as a whole, so that it stays in work.
        self.retire_plain(delay.now);
        self.plain.delay(0, delay.works());
        for due in &mut self.syncs {
            *due = delay.sync(*due);
        }
        self.delay_cmd(delay);
        self.delay_tmem(delay);
        self.debt.work = 0;
    }

    /// Moves every edge at a DPC write. Debt without work is void.
    pub(super) fn settle(&mut self, delay: Delay) {
        if delay.debt == Debt::default() {
            self.debt = Debt::default();
            return;
        }
        self.delay_work(delay);
        self.intake_free = delay.intake(self.intake_free);
        self.shift_intakes(delay);
        self.debt = Debt::default();
    }

    pub(super) fn clear_debt(&mut self) {
        self.debt = Debt::default();
        self.scan = None;
        self.plain.clear();
    }

    /// Keeps the work in progress busy until `tick`.
    #[cfg(test)]
    pub(crate) fn outlast(&mut self, tick: u64) {
        self.load_through = tick;
    }

    /// Makes the work draw plain triangles in `run`.
    #[cfg(test)]
    pub(crate) fn draw_plain(&mut self, run: std::ops::Range<u64>) {
        self.plain.clear();
        self.plain.push_back(Plain {
            start: run.start,
            end: run.end,
        });
    }

    /// What the work in progress owes.
    #[cfg(test)]
    pub(crate) fn owed(&self) -> u32 {
        self.debt.work
    }

    /// Held work owes nothing, and what the work owes DPC_CURRENT owes too.
    pub(super) fn valid_debt(&self) -> bool {
        self.scan.is_none_or(|scan| scan.valid())
            && self.valid_plain()
            && (self.debt == Debt::default()
                || (self.hold == Hold::None && self.debt.work <= self.debt.intake))
    }

    fn valid_plain(&self) -> bool {
        self.plain.len() <= MAX_PLAIN
            && self.plain.iter().all(|plain| plain.start < plain.end)
            && self.plain.iter().is_sorted_by(|a, b| a.end <= b.start)
            && self
                .plain
                .back()
                .is_none_or(|plain| plain.end <= self.load_through && !self.stalled())
    }

    /// Triangles that are done by `now` no longer matter.
    pub(super) fn hash_plain(&self, hash: &mut sha2::Sha256, now: u64) {
        use sha2::Digest;
        let at = self.scheduled(now);
        let left = || self.plain.iter().filter(|plain| at < plain.end);
        if left().next().is_some() {
            hash.update(b"DPPL\0");
            hash.update((left().count() as u32).to_be_bytes());
            for plain in left() {
                hash.update(plain.start.to_be_bytes());
                hash.update(plain.end.to_be_bytes());
            }
        }
    }

    pub(super) fn hash_debt(&self, hash: &mut sha2::Sha256) {
        use sha2::Digest;
        if self.debt != Debt::default() {
            hash.update(b"DPCD\0");
            hash.update(self.debt.work.to_be_bytes());
            hash.update(self.debt.intake.to_be_bytes());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::GuestTime;
    use crate::dp::{OutputStage, RdpOutput, Submitter};

    const COLOR_IMAGE: u64 = 0xff10_013f_0010_0000;
    const FILL_CYCLE: u64 = 0xef30_0000_0000_0000;
    const SCISSOR: u64 = 0xed00_0000_0050_03c0;
    const FILL: u64 = 0xf64f_c3bc_0000_0000;
    const SYNC_FULL: u64 = 0xe900_0000_0000_0000;
    const SCREEN: [u64; 5] = [COLOR_IMAGE, FILL_CYCLE, SCISSOR, FILL, SYNC_FULL];

    fn write(dp: &mut Dpc, register: u32, value: u32, tick: u64, list: &[u64]) {
        let fetch = |at: u32, _| Some(list[at as usize / 8].to_be_bytes());
        let time = GuestTime::from_ticks(tick);
        assert!(dp.write(register, value, time, fetch, Submitter::Cpu.into(), None));
        dp.stage = OutputStage::Idle;
    }

    /// `list` offered at tick 0.
    fn drawing(list: &[u64]) -> Dpc {
        let mut dp = Dpc {
            output: RdpOutput::Host,
            ..Dpc::default()
        };
        write(&mut dp, 0, 0, 0, list);
        write(&mut dp, 4, 8 * list.len() as u32, 0, list);
        dp
    }

    /// The tick at which MI.DP rises.
    fn finish(dp: &mut Dpc) -> u64 {
        while let Some(due) = dp.next_due() {
            dp.advance(GuestTime::from_ticks(due));
            if dp.interrupt_pending() {
                return due;
            }
        }
        panic!("no SyncFull")
    }

    #[test]
    fn repeated_end_settles_the_same_work_as_an_empty_status_write() {
        use crate::dp::{Access, Deferral};

        // A no-op STATUS takes the full planning path. Neither write may
        // fetch again, but both must honor DMA and the time spent on fills.
        let mut deferral = Deferral {
            ram_bytes: 8 << 20,
            dma: [None; 6],
        };
        let list = [&SCREEN[..4], &[FILL; 90], &[SYNC_FULL]].concat();
        let end = 8 * list.len() as u32;
        let mut actual = Dpc {
            output: RdpOutput::Host,
            ..Dpc::default()
        };
        let source = Submitter::Rsp.into();
        assert!(actual.write(
            4,
            end,
            GuestTime::from_ticks(0),
            |at, _| Some(list[at as usize / 8].to_be_bytes()),
            source,
            Some(&deferral),
        ));
        assert_eq!(actual.stage, OutputStage::Deferred);
        let mut planned = actual.clone();
        for at in [1, 55, 56, 57, 115, 500, 1_000, 2_000] {
            if at == 2_000 {
                deferral.dma[0] = Some((0x0010_0000, 8, Access::Read));
            }
            if at % 2 == 0 {
                assert_eq!(
                    actual.contend(at, DATA_FILL),
                    planned.contend(at, DATA_FILL)
                );
            }
            let time = GuestTime::from_ticks(at);
            let no_fetch = |_, _| panic!("already fetched");
            assert!(actual.write(4, end, time, no_fetch, source, Some(&deferral)));
            assert!(planned.write(0x0c, 0, time, no_fetch, source, Some(&deferral)));
            assert_eq!(actual.next_due(), planned.next_due());
            assert_eq!(seen(&actual, at), seen(&planned, at));
            // Cloning materializes the lazy shifts before serialization.
            assert_eq!(
                postcard::to_allocvec(&actual.clone()).unwrap(),
                postcard::to_allocvec(&planned.clone()).unwrap(),
                "after write at tick {at}"
            );
        }
        assert_eq!(actual.stage, OutputStage::Pending { tail_owed: false });
    }

    #[test]
    fn short_prefix_matches_the_full_search_across_a_shifted_queue() {
        let mut edges = super::super::edges::Edges::default();
        for i in 0..64 {
            edges.push_back(Plain {
                start: 2 * i,
                end: 2 * i + 1,
            });
        }
        edges.delay(3, 11);
        for _ in 0..=64 {
            for at in 0..=140 {
                let reached = |edge: Plain| edge.start <= at;
                assert_eq!(kept_prefix(&edges, reached), edges.partition_point(reached));
            }
            if edges.len() != 0 {
                edges.drop_front(1);
            }
        }
    }

    #[test]
    fn costs_agree_with_a_second_console_run() {
        // N64Research ac4def44 hw/v56, VI off: means in RCP clocks over four
        // of the lists in v42, the source of the costs.
        for (ticks, clocks) in [
            (DATA_FILL, 10.24),
            (INSTRUCTION_FILL, 6.3),
            (DATA_FILL + WRITE_BACK, 13.47),
            (sp_dma(0x0a7), 27.92),
            (sp_dma(0x157), 47.20),
        ] {
            let model = f64::from(ticks) / 1.5;
            assert!((model / clocks - 1.0).abs() < 0.1, "{model} {clocks}");
        }
        // Two rows of 64 bytes cost what two transfers do.
        assert_eq!(sp_dma(0x103f), 2 * sp_dma(0x3f));
    }

    #[test]
    fn only_transfers_beside_the_work_delay_its_end() {
        let quiet = finish(&mut drawing(&SCREEN));
        let mut dp = drawing(&SCREEN);
        let mut taken = 0;
        for at in (0..2 * quiet).step_by(1_000) {
            while dp.next_due().is_some_and(|due| due <= at) {
                let due = dp.next_due().unwrap();
                dp.advance(GuestTime::from_ticks(due));
            }
            taken += u64::from(dp.contend(at, DATA_FILL));
            if dp.interrupt_pending() {
                break;
            }
            // The edge moves only when time reaches it.
            assert!(dp.next_due().unwrap() < quiet + taken + 1);
        }
        assert!(dp.interrupt_pending());
        // One fill in each 1,000 ticks of a list that they lengthen.
        let expected = (quiet + taken).div_ceil(1_000) * u64::from(DATA_FILL);
        assert_eq!(taken, expected);
        assert_eq!(dp.contend(3 * quiet, DATA_FILL), 0);
        // The next list starts without what the first one owed.
        write(&mut dp, 0, 0, 3 * quiet, &SCREEN);
        write(&mut dp, 4, 40, 3 * quiet, &SCREEN);
        dp.clear_interrupt();
        assert_eq!(finish(&mut dp), 4 * quiet);
    }

    #[test]
    fn debt_reaches_every_later_edge_once() {
        // Two lists' worth: the first SyncFull settles, the second only
        // moves by what the first took.
        let list = [&SCREEN[..], &[FILL, SYNC_FULL]].concat();
        let mut quiet = drawing(&list);
        let edges = [finish(&mut quiet), {
            quiet.clear_interrupt();
            finish(&mut quiet)
        }];
        let mut dp = drawing(&list);
        assert_eq!(dp.contend(100, DATA_FILL), DATA_FILL);
        let first = finish(&mut dp);
        assert_eq!(first, edges[0] + 16);
        dp.clear_interrupt();
        let saved = dp.clone();
        assert_eq!(dp.contend(first + 1, WRITE_BACK), WRITE_BACK);
        assert_eq!(finish(&mut dp), edges[1] + 21);
        // A refund takes back only its own transfer.
        let mut dp = saved;
        dp.contend(first + 1, WRITE_BACK);
        let taken = dp.contend(first + 2, INSTRUCTION_FILL);
        dp.refund(taken);
        assert_eq!(finish(&mut dp), edges[1] + 21);
    }

    #[test]
    fn current_waits_for_a_dpc_write_to_show_the_delay() {
        // The last 50 commands need a second and a third fetch.
        let list = [&SCREEN[..4], &[FILL; 60], &[SYNC_FULL]].concat();
        let quiet = drawing(&list);
        let mut dp = drawing(&list);
        let shows = |dp: &Dpc, from: u64| {
            let before = dp.reported_current(from);
            (from..).find(|&at| dp.reported_current(at) != before)
        };
        let next = shows(&quiet, 1_000).unwrap();
        dp.contend(500, DATA_FILL);
        assert_eq!(shows(&dp, 1_000), Some(next));
        // Clear the pipe counter: no effect on the work.
        write(&mut dp, 0x0c, 0x100, 1_000, &list);
        assert_eq!(shows(&dp, 1_000), Some(next + 16));
        assert_eq!(dp.next_due(), quiet.next_due().map(|due| due + 16));
        assert!(dp.valid_completion(1_000));
    }

    /// The registers that follow the schedule, and MI.DP.
    fn seen(dp: &Dpc, tick: u64) -> [u32; 4] {
        let time = GuestTime::from_ticks(tick);
        let [current, status, tmem] = [0x08, 0x0c, 0x1c].map(|at| dp.read(at, time).unwrap());
        [current, status, tmem, dp.interrupt.into()]
    }

    #[test]
    fn a_write_keeps_what_already_shows() {
        // A 16-bit LoadBlock of 512 bytes, then three fetches of draws.
        let image = [0xfd10_0000_0000_0000u64, 0xf510_0000_0700_0000];
        let load = [0xe600_0000_0000_0000, 0xf300_0000_070f_f100];
        let list = [&image[..], &load, &SCREEN[..4], &[FILL; 60], &[SYNC_FULL]].concat();
        let end = 2_000;
        for at in 1..end {
            let mut dp = drawing(&list);
            dp.contend(0, DATA_FILL);
            // The continuing machine has not retired its past edges.
            let mut restored = dp.snapshot(GuestTime::from_ticks(at));
            let before = seen(&dp, at);
            assert_eq!(seen(&restored, at), before);
            for dp in [&mut dp, &mut restored] {
                // Clear TMEM_CTR.
                write(dp, 0x0c, 0x40, at, &list);
                let after = seen(dp, at);
                assert_eq!(after[..2], before[..2], "tick {at}");
                assert_eq!(after[2], 0);
                assert!(dp.valid_completion(at));
            }
            for later in (at..end).step_by(61) {
                assert_eq!(seen(&dp, later), seen(&restored, later), "{at} {later}");
            }
            assert_eq!(finish(&mut dp), finish(&mut restored));
        }
    }

    #[test]
    fn a_new_transfer_shows_after_the_delayed_end_of_the_last() {
        // The second fetch holds the tail of the list. It waits for the
        // fill that ends the first and starts before that tail arrives.
        const STATE: u64 = 0xfa00_0000_0000_0000;
        let head = [&SCREEN[..3], &[STATE; 25], &[FILL], &[STATE; 3]].concat();
        let list = [&head[..], &[STATE, SYNC_FULL]].concat();
        let (start, end) = (8 * head.len() as u32, 8 * list.len() as u32);
        let quiet = drawing(&head).work_end();
        for at in (1..quiet + 200).step_by(97).chain(quiet - 200..quiet + 200) {
            for fills in 0..3 {
                let mut dp = drawing(&head);
                write(&mut dp, 0, start, 0, &list);
                for _ in 0..fills {
                    dp.contend(at - 1, DATA_FILL);
                }
                let mut restored = dp.snapshot(GuestTime::from_ticks(at));
                for dp in [&mut dp, &mut restored] {
                    write(dp, 4, end, at, &list);
                    assert!(dp.valid_completion(at), "tick {at} fills {fills}");
                    let mut shown = dp.reported_current(at);
                    for tick in at..dp.next_due().unwrap() {
                        let current = dp.reported_current(tick);
                        assert!((shown..=shown + 8).contains(&current), "{at} {tick}");
                        shown = current;
                        if shown == end {
                            break;
                        }
                    }
                    assert_eq!(shown, end);
                }
                assert_eq!(dp.next_due(), restored.next_due());
                assert_eq!(seen(&dp, at + 90), seen(&restored, at + 90));
            }
        }
    }

    #[test]
    fn a_delay_keeps_a_start_before_its_fetch() {
        // The second transfer starts while the first still arrives, so its
        // fetch can begin before its START shows.
        const START: u32 = 0x100;
        let end = START + 8 * SCREEN.len() as u32;
        for states in [0, 7, 28] {
            let first = [&SCREEN[..1], &vec![SCREEN[0]; states]].concat();
            let mut list = first.clone();
            list.resize(START as usize / 8, 0);
            list.extend(SCREEN);
            for second in (0..130).step_by(3) {
                for at in second + 1..260 {
                    let mut dp = drawing(&first);
                    write(&mut dp, 0, START, second, &list);
                    write(&mut dp, 4, end, second, &list);
                    dp.contend(second, INSTRUCTION_FILL);
                    let mut restored = dp.snapshot(GuestTime::from_ticks(at));
                    write(&mut dp, 0x0c, 0x40, at, &list);
                    write(&mut restored, 0x0c, 0x40, at, &list);
                    assert!(dp.valid_completion(at), "{states} {second} {at}");
                    let mut started = false;
                    for tick in at..at + 200 {
                        let current = dp.reported_current(tick);
                        assert_eq!(current, restored.reported_current(tick));
                        assert!(!started || current >= START, "{second} {at} {tick}");
                        started |= current >= START;
                    }
                    assert!(started);
                }
            }
        }
    }

    #[test]
    fn fills_wait_only_for_work_in_progress() {
        let mut dp = drawing(&SCREEN);
        assert_eq!(dp.fill_wait(1), FILL_WAIT);
        // Held work leaves RDRAM alone.
        let mut held = dp.clone();
        write(&mut held, 0xc, 8, 1, &SCREEN);
        assert_eq!(held.fill_wait(2), 0);
        let end = finish(&mut dp);
        assert_eq!(drawing(&SCREEN).fill_wait(end - 1), FILL_WAIT);
        assert_eq!(dp.fill_wait(end), 0);
    }

    #[test]
    fn traffic_costs_more_only_while_the_picture_is_read() {
        // Lines 18 to 255 of a field that began at tick 0.
        let vi = crate::vi::Vi::showing(0x1_3016, 0x30_0000, 18, true);
        const LINE: u64 = 5_958;
        let mut dp = Dpc {
            output: RdpOutput::Host,
            ..Dpc::default()
        };
        let list = [&SCREEN[..3], &[FILL; 60], &[SYNC_FULL]].concat();
        let end = 8 * list.len() as u32;
        write(&mut dp, 0, 0, 0, &list);
        let source = crate::dp::Source {
            submitter: Submitter::Cpu,
            vi: Some(&vi),
        };
        let fetch = |at: u32, _| Some(list[at as usize / 8].to_be_bytes());
        assert!(dp.write(4, end, GuestTime::from_ticks(0), fetch, source, None));
        dp.stage = OutputStage::Idle;
        assert_eq!(dp.contend(10 * LINE, DATA_FILL), 16);
        assert_eq!(dp.contend(100 * LINE, DATA_FILL), 22);
        // Before, in and after the picture.
        assert_eq!(
            [10, 100, 258].map(|line| dp.fill_wait(line * LINE)),
            [5, 6, 5]
        );
        assert_eq!(dp.contend(100 * LINE, INSTRUCTION_FILL), 13);
        let owed = dp.owed();
        dp.contend_dma(100 * LINE, 0x157);
        assert_eq!((sp_dma(0x157), dp.owed() - owed), (74, 93));
        assert_eq!(dp.contend(258 * LINE, DATA_FILL), 16);
        // The next field, also after a write without commands.
        write(&mut dp, 0x0c, 0x40, 260 * LINE, &list);
        let mut restored = dp.snapshot(GuestTime::from_ticks(260 * LINE));
        assert!(restored.valid_completion(260 * LINE));
        for dp in [&mut dp, &mut restored] {
            assert_eq!(dp.contend((263 + 10) * LINE, DATA_FILL), 16);
            assert_eq!(dp.contend((263 + 100) * LINE, DATA_FILL), 22);
        }
        assert_eq!(dp.owed(), restored.owed());
        // New work without a picture, while the old is not yet cleared.
        write(&mut dp, 0, 0, 5_000 * LINE, &list);
        write(&mut dp, 4, end, 5_000 * LINE, &list);
        assert_eq!(dp.contend((19 * 263 + 100) * LINE, DATA_FILL), 16);
    }

    /// 128 pixels on each of 128 lines.
    const TRIANGLE: [u64; 4] = [0x0880_0200_0200_0000, 0, 0, 128 << 48];
    /// Two cycles, opaque, without depth.
    const PLAIN: u64 = 0xef10_0000_0000_0000;

    /// Two triangles in `modes`, then a fill.
    fn triangles(modes: u64) -> Vec<u64> {
        let head = [COLOR_IMAGE, SCISSOR, modes];
        let tail = [FILL_CYCLE, FILL, SYNC_FULL];
        [&head[..], &TRIANGLE.repeat(2), &tail].concat()
    }

    #[test]
    fn traffic_costs_a_plain_triangle_less() {
        // Lines 18 to 255 of a field that began at tick 0.
        let vi = crate::vi::Vi::showing(0x1_3016, 0x30_0000, 18, true);
        const LINE: u64 = 5_958;
        let cost = |modes, line| {
            let list = triangles(modes);
            let mut dp = Dpc {
                output: RdpOutput::Host,
                ..Dpc::default()
            };
            let at = line * LINE;
            let source = crate::dp::Source {
                submitter: Submitter::Cpu,
                vi: Some(&vi),
            };
            let fetch = |at: u32, _| Some(list[at as usize / 8].to_be_bytes());
            let time = GuestTime::from_ticks(at);
            assert!(dp.write(0, 0, time, fetch, source, None));
            assert!(dp.write(4, 8 * list.len() as u32, time, fetch, source, None));
            dp.stage = OutputStage::Idle;
            let mut taken = Vec::new();
            for ticks in [DATA_FILL, INSTRUCTION_FILL, WRITE_BACK] {
                taken.push(dp.contend(at + 1_000, ticks));
            }
            let owed = dp.owed();
            dp.contend_dma(at + 1_000, 0x157);
            taken.push(dp.owed() - owed);
            taken
        };
        // The study's shares for the console, 0.24 and 0.35 for the CPU's and
        // 0.55 and 0.75 for the RSP's, of what other work loses.
        assert_eq!(cost(PLAIN, 2), [4, 2, 1, 40]);
        assert_eq!(cost(PLAIN, 100), [8, 4, 2, 70]);
        // One cycle, image read, depth compare and depth update.
        for modes in [0xef00 << 48, PLAIN | 0x40, PLAIN | 0x10, PLAIN | 0x20] {
            assert_eq!(cost(modes, 2), [16, 10, 5, 74], "{modes:x}");
            assert_eq!(cost(modes, 100), [22, 13, 7, 93], "{modes:x}");
        }
    }

    #[test]
    fn a_plain_triangle_stays_in_work_while_it_owes() {
        let list = triangles(PLAIN);
        let dp = drawing(&list);
        // The triangles are one run between the state and the fill.
        let plain = dp.plain.get(0).unwrap();
        assert_eq!((dp.plain.len(), plain.start), (1, 4 * 4));
        let takes = |dp: &Dpc, at| dp.clone().contend(at, DATA_FILL);
        assert_eq!(takes(&dp, plain.start - 1), 16);
        assert_eq!(takes(&dp, plain.start), 4);
        assert_eq!(takes(&dp, plain.end - 1), 4);
        assert_eq!(takes(&dp, plain.end), 16);

        // Traffic at `at` moves the end, before and after a DPC write or a
        // restore shows it.
        for at in [plain.start - 1, plain.start, plain.end - 1] {
            let mut dp = dp.clone();
            for _ in 0..10 {
                dp.contend(at, DATA_FILL);
            }
            let end = plain.end + u64::from(dp.owed());
            let mut restored = dp.snapshot(GuestTime::from_ticks(at));
            assert!(restored.valid_completion(at));
            for dp in [&mut dp, &mut restored] {
                assert_eq!([takes(dp, end - 1), takes(dp, end)], [4, 16], "{at}");
                // Clear TMEM_CTR.
                write(dp, 0x0c, 0x40, at, &list);
                assert!(dp.valid_completion(at));
                assert_eq!([takes(dp, end - 1), takes(dp, end)], [4, 16], "{at}");
            }
        }

        // FREEZE holds the rest of the triangle.
        let mut dp = dp;
        let held = plain.end;
        write(&mut dp, 0x0c, 8, 1_000, &list);
        // Clear TMEM_CTR after the triangle would have been done.
        write(&mut dp, 0x0c, 0x40, 1_000 + held, &list);
        write(&mut dp, 0x0c, 4, 1_000 + 2 * held, &list);
        assert!(dp.valid_completion(1_000 + 2 * held));
        let end = plain.end + 2 * held;
        assert_eq!([takes(&dp, end - 1), takes(&dp, end)], [4, 16]);
        // Finished work leaves nothing behind.
        finish(&mut dp);
        assert!(dp.plain.len() == 0);
    }

    #[test]
    fn a_restored_plain_triangle_costs_what_a_continuing_one_does() {
        use sha2::Digest;
        let digest = |dp: &Dpc, at| {
            let mut hash = sha2::Sha256::new();
            dp.hash_state(&mut hash, GuestTime::from_ticks(at));
            hash.finalize()
        };
        let list = [&triangles(PLAIN)[..], &triangles(PLAIN)].concat();
        let start = drawing(&list);
        let first = start.plain.get(0).unwrap();
        for at in [first.end - 1, first.end, first.end + 1] {
            let mut dp = start.clone();
            let mut restored = dp.snapshot(GuestTime::from_ticks(at));
            for step in 0..6 {
                let at = at + step;
                assert_eq!(dp.contend(at, DATA_FILL), restored.contend(at, DATA_FILL));
                assert_eq!(digest(&dp, at), digest(&restored, at), "{at}");
                for dp in [&mut dp, &mut restored] {
                    // Eight rows of 512 bytes.
                    dp.contend_dma(at, 0x71ff);
                }
                assert_eq!(dp.owed(), restored.owed(), "{at}");
                assert_eq!(digest(&dp, at), digest(&restored, at), "{at}");
            }
            // The triangle that was done before the traffic stays so.
            assert!(dp.plain.len() <= 1 + usize::from(at < first.end));
            assert_eq!(finish(&mut dp), finish(&mut restored));
        }
    }

    #[test]
    fn a_sync_moves_the_plain_triangles_after_it() {
        let list = [&SCREEN[..], &triangles(PLAIN)].concat();
        let mut dp = drawing(&list);
        let plain = dp.plain.get(0).unwrap();
        for _ in 0..10 {
            assert_eq!(dp.contend(100, DATA_FILL), 16);
        }
        finish(&mut dp);
        assert_eq!(dp.owed(), 0);
        let (start, end) = (plain.start + 160, plain.end + 160);
        assert!(dp.plain.iter().eq([Plain { start, end }]));
        let takes = |at| dp.clone().contend(at, DATA_FILL);
        assert_eq!([start - 1, start, end - 1, end].map(takes), [16, 4, 4, 16]);
    }

    #[test]
    fn a_plain_triangle_shows_in_the_state_only_while_it_lasts() {
        use sha2::Digest;
        let dp = drawing(&triangles(PLAIN));
        let mut without = dp.clone();
        without.plain.clear();
        let end = dp.plain.get(0).unwrap().end;
        let digest = |dp: &Dpc, at| {
            let mut hash = sha2::Sha256::new();
            dp.hash_state(&mut hash, GuestTime::from_ticks(at));
            hash.finalize()
        };
        assert_ne!(digest(&dp, end - 1), digest(&without, end - 1));
        assert_eq!(digest(&dp, end), digest(&without, end));
        assert!(dp.snapshot(GuestTime::from_ticks(end)).plain.len() == 0);

        // A state with a triangle past the end of the work is refused.
        let mut broken = dp.clone();
        broken.plain.edit()[0].end = broken.load_through + 1;
        assert!(dp.valid_completion(1) && !broken.valid_completion(1));
    }

    #[test]
    fn a_sync_due_at_a_write_moves_with_its_work() {
        let quiet = finish(&mut drawing(&SCREEN));
        let mut dp = drawing(&SCREEN);
        dp.contend(1, DATA_FILL);
        write(&mut dp, 0x0c, 0x40, quiet, &SCREEN);
        assert!(dp.valid_completion(quiet));
        assert_eq!(finish(&mut dp), quiet + 16);
    }

    #[test]
    fn held_and_finished_work_owes_nothing() {
        let mut dp = drawing(&SCREEN);
        dp.contend(10, DATA_FILL);
        write(&mut dp, 0x0c, 8, 100, &SCREEN); // set FREEZE
        assert_eq!(dp.contend(200, DATA_FILL), 0);
        write(&mut dp, 0x0c, 4, 300, &SCREEN);
        let quiet = finish(&mut drawing(&SCREEN));
        assert_eq!(finish(&mut dp), quiet + 200 + 16);
        // An edge that no longer fits in guest time stays.
        let mut dp = Dpc {
            load_through: u64::MAX - 1,
            pipe_open: true,
            syncs: [u64::MAX - 1].into(),
            ..Dpc::default()
        };
        dp.contend(1, DATA_FILL);
        assert_eq!(finish(&mut dp), u64::MAX - 1);
    }

    #[test]
    fn a_write_after_a_sync_full_still_moves_current() {
        let list = [&SCREEN[..], &[FILL; 60], &[SYNC_FULL]].concat();
        let shows = |dp: &Dpc, from: u64| {
            let before = dp.reported_current(from);
            (from..).find(|&at| dp.reported_current(at) != before)
        };
        let mut quiet = drawing(&list);
        let at = finish(&mut quiet) + 100;
        let mut dp = drawing(&list);
        dp.contend(500, DATA_FILL);
        finish(&mut dp);
        // The SyncFull took the work's part and left the intake's.
        assert_eq!((dp.debt.work, dp.debt.intake), (0, DATA_FILL));
        write(&mut dp, 0x0c, 0x100, at, &list);
        assert_eq!(dp.debt, Debt::default());
        assert_eq!(shows(&dp, at), shows(&quiet, at).map(|tick| tick + 16));
    }

    #[test]
    fn a_write_after_all_work_voids_the_debt() {
        let list = [&SCREEN[..], &[FILL; 60], &[SYNC_FULL]].concat();
        let mut dp = drawing(&list);
        dp.contend(500, DATA_FILL);
        let end = finish(&mut dp) + 100_000_000;
        assert_ne!(dp.debt, Debt::default());
        assert!(dp.delay(end).debt == Debt::default());
        write(&mut dp, 0x0c, 0x100, end, &list);
        assert_eq!(dp.debt, Debt::default());
    }
}
