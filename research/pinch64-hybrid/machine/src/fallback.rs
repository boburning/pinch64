// SPDX-License-Identifier: GPL-3.0-or-later

//! Private, bounded observations for a single installation of the CPU
//! build. These are actual retirements. Whether a pair can extend a map
//! depends on the original map, plan and image.

use crate::CpuShare;
use pinch64_hybrid::{Burst, Interpreter, Report};
use std::collections::BTreeMap;

/// A bound on distinct (PC, word) pairs, independent of run length.
pub const MAX_FALLBACK_PAIRS: usize = 1 << 18;

/// Disjoint non-generated paths, in the units of [`CpuShare`].
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct FallbackCounts {
    pub interpreted: u64,
    pub stepped_inside: u64,
    pub stepped_outside: u64,
}

/// Sensitive guest code. Keep out of reports, logs and guest state.
#[derive(Default)]
pub struct FallbackRecord {
    /// Ascending pairs. Keep all variants at the same address separate.
    pub words: BTreeMap<(u32, u32), FallbackCounts>,
    /// The full PC could not be represented as an aligned sign-extended u32.
    pub unrepresentable: FallbackCounts,
    /// Retirements with no confirmed fetch.
    pub unknown: FallbackCounts,
    /// New pairs after reaching the limit, counted by retirements.
    pub dropped: FallbackCounts,
    /// Waiting at an idle loop can advance further than the caller's budget.
    /// Neither ticks nor charged units are instructions.
    pub idle_ticks: u64,
    pub idle_budget: u64,
}

/// Counts what some requests interpret. Move it into a machine for those and
/// out again for the rest: every counted instruction costs a lookup.
pub struct FallbackSampler(pub(crate) Box<Capture>);

impl FallbackSampler {
    /// Pairs of address and word since the last call, with their counts.
    /// This includes steps of the reference machine.
    pub fn take(&mut self) -> impl Iterator<Item = ((u32, u32), u64)> + use<> {
        self.0.fresh.clear();
        std::mem::take(&mut self.0.record)
            .words
            .into_iter()
            .map(|(pair, c)| {
                let count = c.interpreted + c.stepped_inside + c.stepped_outside;
                (pair, count)
            })
    }
}

pub(crate) struct Capture {
    limit: usize,
    burst: Vec<[u64; 2]>,
    pub(crate) fetched: Option<(u64, u32)>,
    /// Pairs first recorded since they were last taken.
    pub(crate) fresh: Vec<(u32, u32)>,
    record: FallbackRecord,
}

impl Capture {
    pub(crate) fn new(limit: usize, burst_words: usize) -> Option<Self> {
        (1..=MAX_FALLBACK_PAIRS).contains(&limit).then(|| Self {
            limit,
            burst: vec![[0; 2]; burst_words],
            fetched: None,
            fresh: Vec::new(),
            record: FallbackRecord::default(),
        })
    }

    fn pair(&mut self, pc: u64, word: u32) -> &mut FallbackCounts {
        if pc & 3 != 0 || pc as i32 as i64 as u64 != pc {
            return &mut self.record.unrepresentable;
        }
        let words = &mut self.record.words;
        let key = (pc as u32, word);
        if words.len() == self.limit && !words.contains_key(&key) {
            return &mut self.record.dropped;
        }
        words.entry(key).or_insert_with(|| {
            self.fresh.push(key);
            FallbackCounts::default()
        })
    }

    pub(crate) fn run(&mut self, cpu: &mut Interpreter, guest: &mut Burst<'_>) -> Report {
        let report = cpu.run_with_fallback(guest, &mut self.burst);
        let interpreted = report.retired - report.native.retired;
        let kept = interpreted.min(self.burst.len() as u64);
        for i in 0..kept as usize {
            let [pc, word] = self.burst[i];
            self.pair(pc, word as u32).interpreted += 1;
        }
        self.record.dropped.interpreted += interpreted - kept;
        report
    }

    pub(crate) fn step(&mut self, inside: bool, retired: bool) {
        let fetched = self.fetched.take();
        if !retired {
            return;
        }
        let counts = match fetched {
            Some((pc, word)) => self.pair(pc, word),
            None => &mut self.record.unknown,
        };
        if inside {
            counts.stepped_inside += 1;
        } else {
            counts.stepped_outside += 1;
        }
    }

    pub(crate) fn idle(&mut self, ticks: u64, charged: u64) {
        self.record.idle_ticks += ticks;
        self.record.idle_budget += charged;
    }

    // Reconcile against the independently maintained installation counts.
    // Each retirement belongs to one bucket. The number of buckets is
    // bounded, so even a full set of u64 counters fits the widened sum.
    pub(crate) fn finish(self, share: CpuShare) -> Option<FallbackRecord> {
        let record = self.record;
        let mut totals = [0_u128; 3];
        for row in
            record
                .words
                .values()
                .chain([&record.unrepresentable, &record.unknown, &record.dropped])
        {
            totals[0] += u128::from(row.interpreted);
            totals[1] += u128::from(row.stepped_inside);
            totals[2] += u128::from(row.stepped_outside);
        }
        let expected = [
            share.interpreted,
            share.stepped_inside,
            share.stepped_outside,
        ];
        (totals == expected.map(u128::from)).then_some(record)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_high_pc_and_an_unseen_step_never_alias_a_known_pair() {
        let mut capture = Capture::new(1, 1).unwrap();
        let pc = 0xffff_ffff_8000_1234;
        capture.pair(pc, 7).interpreted += 1;
        capture.pair(0x8000_1234, 7).interpreted += 1; // wrong sign extension
        capture.pair(pc + 2, 7).interpreted += 1;
        capture.fetched = Some((pc, 8));
        capture.step(true, false); // did not retire
        capture.step(false, true); // no saved fetch
        capture.fetched = Some((pc, 8));
        capture.step(true, true); // new variant exceeds the cap
        let record = capture
            .finish(CpuShare {
                interpreted: 3,
                stepped_inside: 1,
                stepped_outside: 1,
                ..Default::default()
            })
            .unwrap();
        assert_eq!(record.words.len(), 1);
        assert_eq!(record.words[&(0x8000_1234, 7)].interpreted, 1);
        assert_eq!(record.unrepresentable.interpreted, 2);
        assert_eq!(record.unknown.stepped_outside, 1);
        assert_eq!(record.dropped.stepped_inside, 1);
    }

    #[test]
    fn a_wrong_path_or_wrapped_total_cannot_balance_the_record() {
        let mut capture = Capture::new(1, 1).unwrap();
        capture.pair(0, 1).interpreted = 1;
        assert!(
            capture
                .finish(CpuShare {
                    stepped_outside: 1,
                    ..Default::default()
                })
                .is_none()
        );
        let mut capture = Capture::new(1, 1).unwrap();
        capture.pair(0, 1).interpreted = u64::MAX;
        capture.pair(0, 2).interpreted = 1;
        assert!(capture.finish(CpuShare::default()).is_none());
    }
}
