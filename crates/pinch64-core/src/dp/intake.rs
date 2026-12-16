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
//! rest every [`TICKS_PER_DOUBLEWORD`]. The next fetch begins once this
//! one has issued its doublewords and the command holding the last of
//! them has started, as [`super::texture`] times commands. CURRENT never
//! moves back, so the next fetch's doublewords and a new transfer's START
//! show only from the tick after this fetch's last doubleword. Against
//! those command times the brackets above admit a latency of 48..68 ticks at 2 ticks per
//! doubleword: the IA16 1,024-byte refill bounds it below, and SFR1's
//! three-command list and the +64 cut above. Over that range the +240
//! bracket and the +64 cut bound the rate to about 0.62..2.76 ticks.
//! Not modeled: visible-scanout delays, command execution waiting for
//! intake, fetch-ahead while FREEZE holds a transfer, and FREEZE set after
//! a fetch (CURRENT still runs through the intakes already scheduled). A
//! fetch never joins doublewords from different DPC writes or transfers.

use super::Dpc;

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

impl Intake {
    fn last_arrival(self) -> u64 {
        self.tick + TICKS_PER_DOUBLEWORD * u64::from(self.doublewords.saturating_sub(1))
    }

    fn end(self) -> u32 {
        self.first + 8 * self.doublewords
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
    pub(super) address: u32,
    /// The first doubleword of a transfer.
    pub(super) begins: bool,
    /// When the command holding it starts, once framed.
    pub(super) consumed: Option<u64>,
}

impl Dpc {
    /// The address DPC_CURRENT reports at tick `now`.
    pub(super) fn reported_current(&self, now: u64) -> u32 {
        let shown = self.intakes.partition_point(|intake| intake.tick <= now);
        match shown.checked_sub(1) {
            Some(last) => self.intakes[last].current(now),
            None => self.shown_current,
        }
    }

    /// Schedules what CURRENT reports for a write's fetch at `now`. `idle`
    /// stands in for the start of a command not framed yet. `cursor` is
    /// the address the fetch left, which CURRENT reports at the end.
    /// [`Self::intake_room`] must have allowed the fetch.
    pub(super) fn schedule_intake(
        &mut self,
        fetched: &[Fetched],
        now: u64,
        idle: u64,
        cursor: u32,
    ) {
        self.retire_intakes(now);
        let mut added = Vec::new();
        let mut free = self.intake_free.max(now);
        // CURRENT never moves back: a new transfer's START shows only a tick
        // after the last doubleword fetched before it.
        let mut shown = self
            .intakes
            .back()
            .map_or(0, |last| last.last_arrival() + 1);
        let mut rest = fetched;
        while let Some(first) = rest.first() {
            let span = rest
                .iter()
                .take(BUFFER_DOUBLEWORDS)
                .skip(1)
                .position(|next| next.begins)
                .map_or(rest.len().min(BUFFER_DOUBLEWORDS), |at| at + 1);
            let (fetch, later) = rest.split_at(span);
            if first.begins {
                shown = shown.max(free);
                added.push(Intake {
                    tick: shown,
                    first: first.address,
                    doublewords: 0,
                });
                shown += 1;
            }
            let intake = Intake {
                tick: (free + LATENCY_TICKS).max(shown),
                first: first.address,
                doublewords: span as u32,
            };
            added.push(intake);
            shown = intake.last_arrival() + 1;
            // The next fetch waits for this one to finish and for the
            // command holding its last doubleword to start.
            let consumed = fetch.last().and_then(|last| last.consumed).unwrap_or(idle);
            free = consumed.max(free + TICKS_PER_DOUBLEWORD * span as u64);
            rest = later;
        }
        // A transfer that begins with nothing to fetch, or none fetched.
        let end = added
            .last()
            .or(self.intakes.back())
            .map_or(self.shown_current, |intake| intake.end());
        if end != cursor {
            added.push(Intake {
                tick: free.max(shown),
                first: cursor,
                doublewords: 0,
            });
        }
        debug_assert!(self.intakes.len() + added.len() <= MAX_INTAKES);
        self.intakes.extend(added);
        self.intake_free = free;
    }

    /// Whether the host budget holds the intakes of a fetch of
    /// `doublewords` that begins `transfers` transfers.
    pub(super) fn intake_room(&self, doublewords: usize, transfers: usize, now: u64) -> bool {
        let added = doublewords.div_ceil(BUFFER_DOUBLEWORDS) + 2 * transfers + 1;
        self.intakes.len() - self.retired(now) + added <= MAX_INTAKES
    }

    /// Whether CURRENT no longer changes after `now`.
    pub(super) fn intake_idle(&self, now: u64) -> bool {
        self.retired(now) == self.intakes.len() && self.intake_free <= now
    }

    /// How many leading intakes no longer change CURRENT at `now`: each is
    /// complete or followed by one already shown.
    fn retired(&self, now: u64) -> usize {
        let intakes = &self.intakes;
        (0..intakes.len())
            .take_while(|&at| {
                let next_shown = intakes.get(at + 1).is_some_and(|next| next.tick <= now);
                intakes[at].tick <= now && (intakes[at].last_arrival() <= now || next_shown)
            })
            .count()
    }

    /// Forgets intakes that no longer change CURRENT at `now`.
    pub(super) fn retire_intakes(&mut self, now: u64) {
        let retired = self.retired(now);
        if let Some(last) = retired.checked_sub(1) {
            self.shown_current = self.intakes[last].end();
            self.intakes.drain(..retired);
        }
    }

    /// Whether restored intakes are ordered, within budget and end at
    /// `cursor`, the address the fetch reached.
    pub(super) fn valid_intakes(&self, cursor: u32) -> bool {
        let end = self.intakes.back().map_or(self.shown_current, |i| i.end());
        self.intakes.len() <= MAX_INTAKES
            && end == cursor
            && self
                .intakes
                .iter()
                .all(|i| u64::from(i.first) + 8 * u64::from(i.doublewords) <= u64::from(u32::MAX))
            && self
                .intakes
                .iter()
                .zip(self.intakes.iter().skip(1))
                .all(|(a, b)| a.last_arrival() < b.tick)
    }

    pub(super) fn hash_intakes(&self, hash: &mut sha2::Sha256, now: u64) {
        use sha2::Digest;
        if self.intake_idle(now) {
            return;
        }
        let retired = self.retired(now);
        hash.update(b"DPIN\0");
        hash.update(self.reported_current(now).to_be_bytes());
        hash.update(self.intake_free.max(now).to_be_bytes());
        for intake in self.intakes.iter().skip(retired) {
            hash.update(intake.tick.to_be_bytes());
            hash.update(intake.first.to_be_bytes());
            hash.update(intake.doublewords.to_be_bytes());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::GuestTime;
    use crate::dp::{RdpOutput, Submitter};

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
                Submitter::Cpu,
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
            Submitter::Cpu,
            None,
        )
    }

    fn reads(dpc: &Dpc, ticks: std::ops::Range<u64>) -> Vec<u32> {
        ticks
            .map(|tick| dpc.read(8, GuestTime::from_ticks(tick)).unwrap())
            .collect()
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
        assert!(dpc.valid_intakes(0x320));
        assert!(!dpc.valid_intakes(0x318));
        let mut unordered = dpc.clone();
        unordered.intakes.swap(1, 2);
        assert!(!unordered.valid_intakes(0x320));
    }

    #[test]
    fn a_transfer_through_the_whole_address_range_fits_the_budget() {
        let mut dpc = Dpc::default();
        let noop = |_, _| Some([0; 8]);
        assert!(dpc.write(0, 0, GuestTime::from_ticks(0), noop, Submitter::Cpu, None));
        assert!(dpc.write(
            4,
            0xff_fff8,
            GuestTime::from_ticks(0),
            noop,
            Submitter::Cpu,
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
}
