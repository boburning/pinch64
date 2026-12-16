// SPDX-License-Identifier: GPL-3.0-or-later

//! TMEM_BUSY and the DPC_TMEM counter in guest time, from the upload
//! estimate in [`super::texture`].
//!
//! Accu64 8dd51ed7, docs/qualification/rdp-texture.md, Count after END
//! (1 Count = 2 ticks), VI stopped or scanout closed. TMS1 offers LoadSync,
//! a 16-bit LoadBlock and FullSync: TMEM_BUSY rises at +77..109 for 128
//! and 512 bytes and clears at +95..133 and +208..241. A NoOp in its place
//! leaves the bit clear and DPC_TMEM unchanged. The settled DPC_TMEM
//! increment is 34 (310 of 336 loads) or 36 for 128 bytes and 190 or 192
//! (146 of 168) for 512 bytes. LBI1 and LIA1 offer the upload as their
//! fourth command: the bit is clear at the +64 cut and set at +96, rises
//! at +66..112, +68..99 (1,024-byte IA16) and +83..130 (2,048-byte IA16),
//! and falls at +978..1,072 (3,200-byte RGBA16), +651..752 (2,048-byte
//! RGBA16), +386..433 and +484..737.
//!
//! Model: TMEM_BUSY is set from [`RISE_TICKS`] after an upload's modeled
//! service begins until [`FALL_TICKS`] after it ends, and DPC_TMEM counts
//! RCP clocks while it is set. Against the upload estimate the rise
//! brackets allow 150..176 ticks and the fall brackets 84..96. The
//! settled TMS1 counts choose the ends of those ranges. Because the
//! estimate's 5 ticks per doubleword slightly exceeds the counters'
//! slope, the 512-byte count is 2..4 RCP clocks above the console's.
//! Not modeled: visible scanout, the source page phase (LIA1's +160 cut
//! reads 109..112 for 1,024 bytes but 89..90 for 2,048, while the model
//! gives 103 for both), uploads the estimate does not cover (4-bit and
//! 8-bit images, oversized loads) and TLUT loads.

use super::{COUNTER_MASK, Dpc, GuestTime, counter_elapsed, rcp_counter_clock};

/// CPU ticks from the start of an upload's modeled service to TMEM_BUSY.
const RISE_TICKS: u64 = 150;
/// CPU ticks TMEM_BUSY stays set after the modeled service ends.
const FALL_TICKS: u64 = 89;
/// Host budget: one interval per upload command of a whole 24-bit transfer.
const MAX_INTERVALS: usize = (1 << 24) / 8;

/// A TMEM_BUSY interval in CPU ticks, `rise` inclusive, `fall` exclusive.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(super) struct Busy {
    rise: u64,
    fall: u64,
}

fn rcp(tick: u64) -> u32 {
    rcp_counter_clock(GuestTime::from_ticks(tick))
}

/// The TMEM_BUSY interval of an upload whose service spans `service`.
pub(super) fn busy(service: std::ops::Range<u64>) -> Option<Busy> {
    Some(Busy {
        rise: service.start.checked_add(RISE_TICKS)?,
        fall: service.end.checked_add(FALL_TICKS)?,
    })
}

impl Dpc {
    pub(super) fn tmem_busy(&self, now: u64) -> bool {
        self.tmem
            .iter()
            .any(|busy| busy.rise <= now && now < busy.fall)
    }

    /// DPC_TMEM at `now`.
    pub(super) fn tmem_counter(&self, now: u64) -> u32 {
        let running =
            self.tmem
                .iter()
                .filter(|busy| busy.rise < now)
                .fold(0, |total: u32, busy| {
                    total.wrapping_add(counter_elapsed(rcp(busy.fall.min(now)), rcp(busy.rise)))
                });
        self.tmem_accumulated.wrapping_add(running) & COUNTER_MASK
    }

    /// Whether the host budget holds `added` more intervals.
    pub(super) fn tmem_room(&self, added: usize) -> bool {
        self.tmem.len() + added <= MAX_INTERVALS
    }

    /// CLR_TMEM_CTR at `now`: the count restarts from zero there.
    pub(super) fn clear_tmem_counter(&mut self, now: u64) {
        self.tmem_accumulated = 0;
        self.tmem.retain(|busy| busy.fall > now);
        for busy in &mut self.tmem {
            busy.rise = busy.rise.max(now);
        }
    }

    /// Folds intervals that ended by `now` into the counter.
    pub(super) fn retire_tmem(&mut self, now: u64) {
        while let Some(&busy) = self.tmem.front().filter(|busy| busy.fall <= now) {
            let elapsed = counter_elapsed(rcp(busy.fall), rcp(busy.rise));
            self.tmem_accumulated = self.tmem_accumulated.wrapping_add(elapsed) & COUNTER_MASK;
            self.tmem.pop_front();
        }
    }

    pub(super) fn valid_tmem(&self) -> bool {
        self.tmem.len() <= MAX_INTERVALS
            && self.tmem_accumulated <= COUNTER_MASK
            && self.tmem.iter().all(|busy| busy.rise < busy.fall)
            && self
                .tmem
                .iter()
                .zip(self.tmem.iter().skip(1))
                .all(|(a, b)| a.fall <= b.rise)
    }

    /// Whether TMEM_BUSY and DPC_TMEM no longer change after `now`.
    pub(super) fn tmem_idle(&self, now: u64) -> bool {
        self.tmem.iter().all(|busy| busy.fall <= now)
    }

    /// The counter at `now` and what can still change it; the same
    /// whenever finished intervals were folded in.
    pub(super) fn hash_tmem(&self, hash: &mut sha2::Sha256, now: u64) {
        use sha2::Digest;
        let counter = self.tmem_counter(now);
        if counter == 0 && self.tmem_idle(now) {
            return;
        }
        hash.update(b"DPTM\0");
        hash.update(counter.to_be_bytes());
        for busy in self.tmem.iter().filter(|busy| busy.fall > now) {
            hash.update(busy.rise.max(now).to_be_bytes());
            hash.update(busy.fall.to_be_bytes());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dp::{RdpOutput, Submitter};

    const LOAD_SYNC: u64 = 0x2600_0000_0000_0000;
    const SYNC_FULL: u64 = 0x2900_0000_0000_0000;
    /// Width-one RGBA16 Set Texture Image and a 16-bit Set Tile 7.
    const IMAGE_RGBA16: u64 = 0x3d10_0000_0010_0000;
    const IMAGE_IA16: u64 = 0x3d70_0000_0010_0000;
    const TILE: u64 = 0x3510_0000_0700_0000;

    /// LoadBlock of `bytes` 16-bit texels into tile 7 with DXT 0x103.
    fn load_block(bytes: u64) -> u64 {
        0x3300_0000_0700_0000 | (bytes / 2 - 1) << 12 | 0x103
    }

    /// Offers `words` at `tick` through a new transfer at `start`.
    fn offer(dpc: &mut Dpc, start: u32, words: &[u64], tick: u64) {
        let fetch = |address: u32, _| Some(words[(address - start) as usize / 8].to_be_bytes());
        let time = GuestTime::from_ticks(tick);
        assert!(dpc.write(0, start, time, fetch, Submitter::Cpu, None));
        let end = start + 8 * words.len() as u32;
        assert!(dpc.write(4, end, time, fetch, Submitter::Cpu, None));
        // As if the host had applied the load's effects.
        dpc.stage = crate::dp::OutputStage::Idle;
    }

    /// A DPC whose state already holds `image`, idle and counted from zero
    /// by tick 10,000.
    fn primed(image: u64) -> Dpc {
        let mut dpc = Dpc {
            output: RdpOutput::Host,
            ..Dpc::default()
        };
        offer(&mut dpc, 0x8000, &[image, TILE, SYNC_FULL], 0);
        dpc.advance(GuestTime::from_ticks(10_000));
        assert_eq!(dpc.tmem_counter(10_000), 0);
        dpc
    }

    /// TMEM_BUSY at each tick from `end` (the END offer) for `ticks`.
    fn busy_from(dpc: &Dpc, end: u64, ticks: u64) -> Vec<bool> {
        (end..end + ticks).map(|now| dpc.tmem_busy(now)).collect()
    }

    /// The rise and fall in ticks after END.
    fn edges(busy: &[bool]) -> [u64; 2] {
        let rise = busy.iter().position(|&set| set).unwrap();
        let fall = rise + busy[rise..].iter().position(|&set| !set).unwrap();
        [rise as u64, fall as u64]
    }

    fn within(tick: u64, [low, high]: [u64; 2]) -> bool {
        (2 * low..=2 * high).contains(&tick)
    }

    #[test]
    fn short_loads_follow_the_tms1_owner_and_counter_brackets() {
        // Fall bracket and settled DPC_TMEM increments per size. The
        // 512-byte count runs above the console's (see the module notes).
        for (bytes, fall, settled) in [(128, [95, 133], 34..=36), (512, [208, 241], 190..=196)] {
            let end = 20_000;
            let mut dpc = primed(IMAGE_RGBA16);
            offer(&mut dpc, 0, &[LOAD_SYNC, load_block(bytes), SYNC_FULL], end);
            let [rise, cleared] = edges(&busy_from(&dpc, end, 2_000));
            assert!(within(rise, [77, 109]), "{bytes}: rise {rise}");
            assert!(within(cleared, fall), "{bytes}: fall {cleared}");
            dpc.advance(GuestTime::from_ticks(end + 2_000));
            let count = dpc.tmem_counter(end + 2_000);
            assert!(settled.contains(&count), "{bytes}: {count}");
        }
        // A NoOp in the load's place never sets the bit or counts.
        let mut dpc = primed(IMAGE_RGBA16);
        offer(&mut dpc, 0, &[LOAD_SYNC, 0, SYNC_FULL], 20_000);
        assert!(!busy_from(&dpc, 20_000, 2_000).contains(&true));
        assert_eq!(dpc.tmem_counter(22_000), 0);
    }

    #[test]
    fn long_loads_follow_the_lbi1_and_lia1_owner_brackets() {
        // Image, texels, rise and fall brackets in Count after END.
        let arms = [
            (IMAGE_RGBA16, 3_200, [66, 112], [978, 1_072]),
            (IMAGE_RGBA16, 2_048, [66, 112], [651, 752]),
            (IMAGE_IA16, 1_024, [68, 99], [386, 433]),
            (IMAGE_IA16, 2_048, [83, 130], [484, 737]),
        ];
        for (image, bytes, rise, fall) in arms {
            let mut words = [0u64; 128];
            words[..4].copy_from_slice(&[image, TILE, LOAD_SYNC, load_block(bytes)]);
            words[127] = SYNC_FULL;
            let mut dpc = Dpc {
                output: RdpOutput::Host,
                ..Dpc::default()
            };
            offer(&mut dpc, 0, &words, 0);
            let busy = busy_from(&dpc, 0, 3_000);
            let [up, down] = edges(&busy);
            assert!(within(up, rise), "{bytes}: rise {up}");
            assert!(within(down, fall), "{bytes}: fall {down}");
            if image == IMAGE_RGBA16 {
                // LBI1: clear at the +64 cut, set at +96.
                assert!(!busy[128] && busy[192], "{bytes}");
            }
        }
    }

    #[test]
    fn clearing_the_counter_restarts_it_inside_an_interval() {
        let end = 20_000;
        let mut dpc = primed(IMAGE_RGBA16);
        offer(&mut dpc, 0, &[LOAD_SYNC, load_block(512), SYNC_FULL], end);
        dpc.advance(GuestTime::from_ticks(end + 2_000));
        let first = dpc.tmem_counter(end + 2_000);
        assert!(first > 150, "{first}");
        // A second load, cleared 142 ticks after its rise.
        let next = end + 3_000;
        offer(
            &mut dpc,
            0x100,
            &[LOAD_SYNC, load_block(512), SYNC_FULL],
            next,
        );
        let fetch = |_, _| None;
        let clear = GuestTime::from_ticks(next + 300);
        assert!(dpc.write(0xc, CLEAR, clear, fetch, Submitter::Cpu, None));
        assert_eq!(dpc.tmem_counter(next + 300), 0);
        assert_eq!(dpc.tmem_counter(next + 303), 2);
        // Only the rest of the second interval counts: it rose 158 ticks
        // after END, so 142 ticks (94 or 95 RCP clocks) are left out.
        let settled = dpc.tmem_counter(next + 2_000);
        assert!((94..=95).contains(&(first - settled)), "{first} {settled}");
    }
    const CLEAR: u32 = 1 << 6;

    #[test]
    fn the_digest_does_not_depend_on_when_intervals_retire() {
        use sha2::Digest;
        let digest = |dpc: &Dpc, now| {
            let mut hash = sha2::Sha256::new();
            dpc.hash_state(&mut hash, GuestTime::from_ticks(now));
            hash.finalize()
        };
        let end = 20_000;
        let mut dpc = primed(IMAGE_RGBA16);
        offer(&mut dpc, 0, &[LOAD_SYNC, load_block(512), SYNC_FULL], end);
        for now in [end, end + 200, end + 400, end + 500, end + 2_000] {
            let mut retired = dpc.clone();
            retired.retire_tmem(now);
            assert_eq!(digest(&retired, now), digest(&dpc, now), "{now}");
            assert_eq!(retired.tmem_counter(now), dpc.tmem_counter(now));
            assert!(retired.valid_tmem());
        }
        assert_ne!(digest(&dpc, end + 200), digest(&dpc, end + 400));
    }
}
