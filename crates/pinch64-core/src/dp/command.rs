// SPDX-License-Identifier: GPL-3.0-or-later

//! CMD_BUSY in guest time, from the command times in [`super::texture`]
//! and the intake in [`super::intake`].
//!
//! Model: a DPC write that frames commands keeps CMD_BUSY set from the
//! arrival of its first fetched doubleword in DPC_CURRENT until the later
//! of the last framed command's issue ([`COMMAND_TICKS`] after it starts)
//! and [`COMMAND_TICKS`] after that command's last doubleword arrives. A
//! write whose interval overlaps or touches the previous one extends it;
//! otherwise CMD_BUSY reads clear in between.
//!
//! Accu64 165a09e (Count after END, 1 Count = 2 ticks). The last command's
//! additional service and a final SyncFull's drain are excluded. #1405
//! (rdp-texture.md, paced END-only LoadBlock redirect) reads `0A0` with
//! CURRENT at the prefix END while its final 512-byte LoadBlock is still
//! running, and VYR1 (graphics-scheduling.md) never reads CMD_BUSY set
//! after raw MI.DP and on 8 of 48 visits reads it clear 25..115 Count
//! before. The model clears it 30..32 Count before SFR1's bare and NoOp
//! edges, 58 Count before its PipeSync edge.
//! #1023 (rdp-commands.md) reads `1A8`, CMD_BUSY clear, with CURRENT still at
//! START. In the two-upload fixture the NoOps queued behind each upload keep
//! CMD_BUSY set through it, as the console's `170` shows (see
//! [`super::intake`]). #1023's and #1035's CMD_BUSY at END has not been
//! compared with the draw times ([`super::raster`]). The model still lacks
//! #1124's list that settles with CMD_BUSY and DMA_BUSY held after a FullSync
//! (the model runs on to END), and #1144's frozen offer that reads CMD_BUSY
//! set because hardware fetched while frozen. The DPC_CMD_BUSY counter reads
//! zero: no counter evidence fixes it against these intervals.

use super::texture::COMMAND_TICKS;
use super::{Dpc, edges::Edge};

/// Host budget: one interval per DPC write, as for the TMEM windows.
const MAX_INTERVALS: usize = (1 << 24) / 8;

/// A CMD_BUSY interval in CPU ticks, `rise` inclusive, `fall` exclusive.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(super) struct Busy {
    rise: u64,
    fall: u64,
}

/// The CMD_BUSY interval of a write whose first fetched doubleword arrives
/// at `first`, whose last framed command issues by `issued` and whose last
/// framed doubleword arrives at `framed`.
pub(super) fn busy(first: u64, framed: u64, issued: u64) -> Option<Busy> {
    Some(Busy {
        rise: first,
        fall: issued.max(framed.checked_add(COMMAND_TICKS)?),
    })
}

impl Edge for Busy {
    fn later(self, ticks: u64) -> Self {
        Self {
            rise: self.rise.wrapping_add(ticks),
            fall: self.fall.wrapping_add(ticks),
        }
    }
}

impl Dpc {
    /// One whose CMD_BUSY clears at `fall`.
    #[cfg(test)]
    pub(crate) fn with_cmd_busy(fall: u64) -> Self {
        let mut dp = Self::default();
        dp.cmd.push_back(Busy { rise: 0, fall });
        dp
    }

    pub(super) fn cmd_busy(&self, now: u64) -> bool {
        self.cmd
            .iter()
            .take_while(|busy| busy.rise <= now)
            .any(|busy| self.work_pending(busy.fall, now))
    }

    /// The ticks at which CMD_BUSY can change, in order.
    pub(super) fn cmd_edges(&self) -> impl Iterator<Item = u64> + '_ {
        self.cmd.iter().flat_map(|busy| [busy.rise, busy.fall])
    }

    /// Whether the host budget holds one more interval.
    pub(super) fn cmd_room(&self) -> bool {
        self.cmd.len() < MAX_INTERVALS
    }

    /// Adds a write's interval, later than any before it.
    pub(super) fn extend_cmd(&mut self, busy: Busy) {
        match self.cmd.back() {
            Some(last) if busy.rise <= last.fall => {
                let fall = last.fall.max(busy.fall);
                self.cmd.set(self.cmd.len() - 1, Busy { fall, ..last });
            }
            _ => self.cmd.push_back(busy),
        }
    }

    pub(super) fn retire_cmd(&mut self, now: u64) {
        while self
            .cmd
            .front()
            .is_some_and(|busy| !self.work_pending(busy.fall, now))
        {
            self.cmd.drop_front(1);
        }
    }

    /// A stall at `now`: CMD_BUSY, if set, never clears, and no later
    /// command issues.
    pub(super) fn stall_cmd(&mut self, now: u64) {
        let cmd = self.cmd.edit();
        cmd.retain(|busy| busy.rise <= now);
        if let Some(open) = cmd.back_mut().filter(|busy| now < busy.fall) {
            open.fall = u64::MAX;
        }
    }

    pub(super) fn cmd_last_fall(&self) -> u64 {
        self.cmd.back().map_or(0, |busy| busy.fall)
    }

    /// The same as [`Self::shift_cmd`] by `delay`, for long lists: the intervals
    /// are in order, so only one can lie across the delay's start.
    pub(super) fn delay_cmd(&mut self, delay: super::contention::Delay) {
        let kept =
            super::contention::kept_prefix(&self.cmd, |busy| delay.work(busy.rise) == busy.rise);
        self.cmd.delay(kept, delay.works());
        if let Some(at) = kept.checked_sub(1)
            && let Some(open) = self.cmd.get(at)
        {
            let fall = delay.work(open.fall);
            self.cmd.set(at, Busy { fall, ..open });
        }
    }

    pub(super) fn shift_cmd(&mut self, shift: impl Fn(u64) -> u64) {
        for busy in self.cmd.edit() {
            busy.rise = shift(busy.rise);
            busy.fall = shift(busy.fall);
        }
    }

    pub(super) fn valid_cmd(&self) -> bool {
        self.cmd.len() <= MAX_INTERVALS
            && self.cmd.iter().all(|busy| busy.rise < busy.fall)
            && self
                .cmd
                .iter()
                .zip(self.cmd.iter().skip(1))
                .all(|(a, b)| a.fall < b.rise)
    }

    /// Whether CMD_BUSY no longer changes after `now`.
    pub(super) fn cmd_idle(&self, now: u64) -> bool {
        self.cmd
            .iter()
            .all(|busy| !self.work_pending(busy.fall, now))
    }

    /// What can still change CMD_BUSY after `now`; the same whenever
    /// finished intervals were dropped.
    pub(super) fn hash_cmd(&self, hash: &mut sha2::Sha256, now: u64) {
        use sha2::Digest;
        if self.cmd_idle(now) {
            return;
        }
        hash.update(b"DPCB\0");
        for busy in self
            .cmd
            .iter()
            .filter(|busy| self.work_pending(busy.fall, now))
        {
            hash.update(busy.rise.max(now).to_be_bytes());
            hash.update(busy.fall.to_be_bytes());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::GuestTime;
    use crate::dp::{RdpOutput, Submitter};

    const SYNC_FULL: u64 = 0x2900_0000_0000_0000;

    fn host() -> Dpc {
        Dpc {
            output: RdpOutput::Host,
            ..Dpc::default()
        }
    }

    /// Writes `register` at `now`, fetching `words` from address 0.
    fn write(dpc: &mut Dpc, register: u32, value: u32, now: u64, words: &[u64]) {
        let fetch = |address: u32, _| Some(words[address as usize / 8].to_be_bytes());
        let time = GuestTime::from_ticks(now);
        assert!(dpc.write(register, value, time, fetch, Submitter::Cpu.into(), None));
        // As if the host had applied any effects.
        dpc.stage = crate::dp::OutputStage::Idle;
    }

    fn busy_ticks(dpc: &Dpc, ticks: std::ops::Range<u64>) -> Vec<u64> {
        ticks.filter(|&tick| dpc.cmd_busy(tick)).collect()
    }

    #[test]
    fn cmd_busy_clears_before_the_syncfull_raises_mi_dp() {
        // VYR1's bound (a draw workload), applied to SFR1's short lists: a
        // bare FullSync and NoOp, NoOp, FullSync.
        for words in [&[SYNC_FULL][..], &[0, 0, SYNC_FULL]] {
            let mut dpc = host();
            write(&mut dpc, 0, 0, 1_000, words);
            write(&mut dpc, 4, 8 * words.len() as u32, 1_000, words);
            let edge = dpc.next_due().unwrap();
            let busy = busy_ticks(&dpc, 1_000..edge + 100);
            let cleared = busy.last().unwrap() + 1;
            assert!(
                (2 * 26..=2 * 115).contains(&(edge - cleared)),
                "{words:x?} {cleared} {edge}"
            );
            // Set only once the list has reached DPC_CURRENT.
            assert_ne!(dpc.read(8, GuestTime::from_ticks(busy[0])), Some(0));
        }
    }

    #[test]
    fn a_final_upload_runs_with_cmd_busy_clear() {
        // #1405's prefix: PipeSync, SetOtherModes, SetTextureImage,
        // SetTile, LoadSync and a 512-byte width-one RGBA16 LoadBlock.
        // With CURRENT at END, a STATUS read at or after +96 Count, before
        // the append, while the load still runs, reads `0A0`: CMD_BUSY clear.
        let words = [
            0x2700_0000_0000_0000,
            0x2f00_0000_0000_0000,
            0x3d10_0000_0010_0000,
            0x3510_0000_0700_0000,
            0x2600_0000_0000_0000,
            0x3300_0000_070f_f200,
        ];
        let mut dpc = host();
        write(&mut dpc, 0, 0, 0, &words);
        write(&mut dpc, 4, 48, 0, &words);
        let ends = dpc.work_through(0).unwrap();
        assert!(ends > 2 * 96, "the load still runs at +96 Count");
        for tick in 2 * 96..ends {
            assert_eq!(dpc.read(8, GuestTime::from_ticks(tick)), Some(48));
            assert!(!dpc.cmd_busy(tick), "{tick}");
        }
    }

    #[test]
    fn separate_writes_keep_separate_intervals() {
        // One NoOp, then an incremental END for another. A write that
        // arrives after the first interval ends leaves CMD_BUSY clear in
        // between, however close it comes; one landing inside extends it.
        let words = [0, 0];
        let first = |dpc: &mut Dpc| {
            write(dpc, 0, 0, 0, &words);
            write(dpc, 4, 8, 0, &words);
        };
        let mut alone = host();
        first(&mut alone);
        let [rise, fall] = [56, 60];
        assert_eq!(busy_ticks(&alone, 0..200), (rise..fall).collect::<Vec<_>>());
        for later in [59, 60] {
            let mut dpc = host();
            first(&mut dpc);
            write(&mut dpc, 4, 16, later, &words);
            let arrival = (later..300)
                .find(|&tick| dpc.read(8, GuestTime::from_ticks(tick)) == Some(16))
                .unwrap();
            let mut expected: Vec<u64> = (rise..fall).collect();
            expected.extend(arrival..arrival + COMMAND_TICKS);
            assert_eq!(busy_ticks(&dpc, 0..300), expected, "{later}");
        }
        let mut dpc = host();
        dpc.extend_cmd(busy(10, 20, 0).unwrap());
        dpc.extend_cmd(busy(24, 30, 0).unwrap());
        assert_eq!(busy_ticks(&dpc, 0..100), (10..34).collect::<Vec<_>>());
    }

    #[test]
    fn intervals_reach_snapshots_the_digest_and_restore_checks() {
        use sha2::Digest;
        let digest = |dpc: &Dpc, now| {
            let mut hash = sha2::Sha256::new();
            dpc.hash_state(&mut hash, GuestTime::from_ticks(now));
            hash.finalize()
        };
        // Non-default otherwise, so the reset shortcut does not hide it.
        let open = Dpc {
            pipe_open: true,
            ..Dpc::default()
        };
        let mut busy = open.clone();
        busy.extend_cmd(super::busy(40, 56, 0).unwrap());
        let mut later = open.clone();
        later.extend_cmd(super::busy(45, 56, 0).unwrap());
        // A pending or running interval reaches the digest; a passed rise
        // is the same state, and a finished interval leaves no trace.
        assert_ne!(digest(&busy, 30), digest(&open, 30));
        assert_ne!(digest(&busy, 30), digest(&later, 30));
        let mut longer = open.clone();
        longer.extend_cmd(super::busy(40, 58, 0).unwrap());
        assert_ne!(digest(&busy, 50), digest(&longer, 50));
        assert_eq!(digest(&busy, 50), digest(&later, 50));
        assert_ne!(digest(&busy, 59), digest(&open, 59));
        assert_eq!(digest(&busy, 60), digest(&open, 60));
        let mut cleared = busy.clone();
        cleared.advance(GuestTime::from_ticks(59));
        assert!(cleared.cmd_busy(59));
        cleared.advance(GuestTime::from_ticks(60));
        assert!(cleared.cmd.len() == 0);
        assert!(busy.snapshot(GuestTime::from_ticks(60)).cmd.len() == 0);
        assert_eq!(busy.snapshot(GuestTime::from_ticks(59)).cmd, busy.cmd);
        // A reset DPC with a pending interval is not in its reset state.
        let mut reset = Dpc::default();
        reset.extend_cmd(super::busy(40, 56, 0).unwrap());
        assert_ne!(digest(&reset, 59), digest(&Dpc::default(), 59));
        // Restore checks: nonempty, ordered and separated intervals.
        let restored = |intervals: &[[u64; 2]]| Dpc {
            cmd: intervals
                .iter()
                .map(|&[rise, fall]| Busy { rise, fall })
                .collect(),
            ..Dpc::default()
        };
        assert!(restored(&[[10, 20], [21, 30]]).valid_completion(0));
        for bad in [&[[20, 20]][..], &[[10, 20], [20, 30]], &[[10, 20], [5, 8]]] {
            assert!(!restored(bad).valid_completion(0), "{bad:?}");
        }
    }

    #[test]
    fn the_digest_keeps_cmd_edges_a_due_syncfull_can_move() {
        use sha2::Digest;
        let now = GuestTime::from_ticks(141);
        let digest = |dp: &Dpc| {
            let mut hash = sha2::Sha256::new();
            dp.hash_state(&mut hash, now);
            hash.finalize()
        };
        let mut dp = host();
        write(&mut dp, 4, 24, 1, &[SYNC_FULL, 0, 0]);
        // SyncFull at 121, CMD fall at 129. Only advance settles the edge.
        let mut lost = dp.clone();
        lost.retire_cmd(141);
        assert_ne!(digest(&dp), digest(&lost));
        for state in [&mut dp, &mut lost] {
            state.contend_dma(4, 63);
        }
        assert_ne!(digest(&dp), digest(&lost));
        assert_eq!(digest(&dp), digest(&dp.snapshot(now)));
    }

    #[test]
    fn the_digest_does_not_depend_on_when_intervals_retire() {
        use sha2::Digest;
        let digest = |dpc: &Dpc, now| {
            let mut hash = sha2::Sha256::new();
            dpc.hash_state(&mut hash, GuestTime::from_ticks(now));
            hash.finalize()
        };
        let mut dpc = Dpc {
            pipe_open: true,
            ..Dpc::default()
        };
        dpc.extend_cmd(busy(10, 16, 0).unwrap());
        dpc.extend_cmd(busy(40, 56, 0).unwrap());
        assert!(dpc.valid_cmd());
        for now in [16, 20, 30, 45, 56, 60] {
            let mut retired = dpc.clone();
            retired.retire_cmd(now);
            assert!(retired.valid_cmd());
            assert_eq!(digest(&dpc, now), digest(&retired, now), "{now}");
        }
    }

    #[test]
    fn a_full_budget_refuses_a_write_before_any_effect() {
        let mut dpc = host();
        dpc.cmd = (0..MAX_INTERVALS as u64)
            .map(|at| Busy {
                rise: 10_000 + 2 * at,
                fall: 10_001 + 2 * at,
            })
            .collect();
        let fetch = |_, _| Some([0; 8]);
        let time = GuestTime::from_ticks(0);
        assert!(dpc.write(0, 0, time, fetch, Submitter::Cpu.into(), None));
        assert!(!dpc.write(4, 8, time, fetch, Submitter::Cpu.into(), None));
        assert_eq!(dpc.cursor.current, 0);
        assert_eq!(dpc.read(8, time), Some(0));
    }

    #[test]
    fn a_delay_moves_every_edge_after_its_start() {
        // Each interval ends before the next begins.
        let cmd: super::super::edges::Edges<Busy> = (1..5)
            .map(|at| 10 * at)
            .map(|rise| Busy {
                rise,
                fall: rise + 7,
            })
            .collect();
        for now in 0..60 {
            for work in [0, 1, 100] {
                let mut dp = Dpc {
                    cmd: cmd.clone(),
                    ..Dpc::default()
                };
                let mut each = dp.clone();
                // The second delay finds what the first one left.
                for now in [now, now + 8] {
                    dp.delay_cmd(super::super::contention::Delay::of(now, work, 200));
                    each.shift_cmd(|tick| {
                        if tick > now {
                            tick + u64::from(work)
                        } else {
                            tick
                        }
                    });
                    assert_eq!(dp.cmd, each.cmd, "{work} at {now}");
                }
            }
        }
    }
}
