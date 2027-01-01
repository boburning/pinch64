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
//! fourth command: the bit is clear at the +64 cut (and set at +96 in
//! LBI1), rises
//! at +66..112, +68..99 (1,024-byte IA16) and +83..130 (2,048-byte IA16),
//! and falls at +978..1,072 (3,200-byte RGBA16), +651..752 (2,048-byte
//! RGBA16), +386..433 and +484..737.
//!
//! Model: TMEM_BUSY is set from [`RISE_TICKS`] after an upload's modeled
//! service begins until [`FALL_TICKS`] after it ends, and DPC_TMEM counts
//! RCP clocks while it is set. Against the upload estimate the owner
//! brackets allow a rise delay of 150..176 ticks (the floor from LIA1's
//! 2,048-byte arm) and a fall delay of 84..96. TMS1's counter cuts pin the
//! rise near the floor: at the +88 cut (+92..93 Count) the console reads
//! 19 and the model 17..19, and at the 512-byte +197..198 cut 161 against
//! 157..159. The settled counts fix the fall at 61 ticks less than the
//! rise plus the service: 128 bytes settle at 34, as on console, while the
//! estimate's 5 ticks per doubleword, slightly above the counters' slope,
//! leaves 512 bytes at 194 (console 190 or 192). DPC_STATUS bit 6 restarts
//! the count also inside a window, as for the pipe counter; that is
//! extrapolated. Visible scanout lengthens the service
//! ([`super::texture`]) and the window with it. Not modeled: the source
//! page phase (LIA1's +160 cut reads 109..112 for 1,024 bytes but 89..90
//! for 2,048, the model 103 for both); back-to-back 2 KiB uploads, where the
//! two-upload sweep reads the bit clear at +989..1,005 Count after the
//! second END but the model falls at +1,041. Accu64 #1405's lone 512-byte
//! load (paced END-only LoadBlock redirect) reads the bit clear (`0A0`)
//! before the +96 arm's append. The model sets it at +122.5 Count after
//! the prefix END. The exact read tick is unqualified.
//! FREEZE holds or stalls the window ([`super::freeze`]). It ignores
//! uploads from other than 16-bit images, palettes and loads the estimate
//! does not cover. The console does set TMEM_BUSY for those: N64Research
//! ac4def44 cases 398..403 count within 8% of what this window would give,
//! except 16 RCP clocks against 28 for 16 palette entries and 128 against
//! about 880 for a CI8 32x32 tile. FREEZE inside a window stalls the DPC for
//! good and was measured for one 16-bit LoadBlock only, so it pauses these
//! loads instead. Rows under 64 bytes count one clock per doubleword, and
//! 16-bit tiles share that: 8x8 counts 16 against the model's 184 and 16x16
//! 64 against 428 (cases 390 and 391).
//! Loads whose modeled service is 61 ticks or less (a
//! LoadBlock of 40 bytes or less) get no window.

use super::{COUNTER_MASK, Dpc, GuestTime, counter_elapsed, edges::Edge, rcp_counter_clock};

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

/// A short upload (a LoadBlock of 40 bytes or less) has no window.
/// Any nonempty window must fit in guest time along with the upload.
pub(super) fn plan_window(uploads: &mut Vec<Busy>, service: std::ops::Range<u64>) -> Option<()> {
    if service.end - service.start > RISE_TICKS - FALL_TICKS {
        uploads.push(Busy {
            rise: service.start.checked_add(RISE_TICKS)?,
            fall: service.end.checked_add(FALL_TICKS)?,
        });
    }
    Some(())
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
    pub(super) fn tmem_busy(&self, now: u64) -> bool {
        // A stall always caught an active upload. Even folding or clearing
        // its last counter clock cannot release TMEM_BUSY.
        if now == u64::MAX {
            return self.stalled();
        }
        self.tmem
            .iter()
            .take_while(|busy| busy.rise <= now)
            .any(|busy| now < busy.fall)
    }

    /// The ticks at which TMEM_BUSY can change, in order.
    pub(super) fn tmem_edges(&self) -> impl Iterator<Item = u64> + '_ {
        self.tmem.iter().flat_map(|busy| [busy.rise, busy.fall])
    }

    /// DPC_TMEM at `now`.
    pub(super) fn tmem_counter(&self, now: u64) -> u32 {
        let running =
            self.tmem
                .iter()
                .take_while(|busy| busy.rise < now)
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
        let tmem = self.tmem.edit();
        tmem.retain(|busy| busy.fall > now);
        for busy in tmem {
            busy.rise = busy.rise.max(now);
        }
    }

    /// Folds intervals that ended by `now` into the counter.
    pub(super) fn retire_tmem(&mut self, now: u64) {
        while let Some(busy) = self.tmem.front().filter(|busy| busy.fall <= now) {
            let elapsed = counter_elapsed(rcp(busy.fall), rcp(busy.rise));
            self.tmem_accumulated = self.tmem_accumulated.wrapping_add(elapsed) & COUNTER_MASK;
            self.tmem.drop_front(1);
        }
    }

    /// The TMEM_BUSY rise of an upload whose service began by `now` but
    /// whose window has not opened yet.
    pub(super) fn tmem_rise_after(&self, now: u64) -> Option<u64> {
        self.tmem
            .iter()
            .find(|busy| busy.rise.saturating_sub(RISE_TICKS) <= now && now < busy.rise)
            .map(|busy| busy.rise)
    }

    /// FREEZE caught the window open at `now`: it never closes, and no
    /// later upload runs.
    pub(super) fn stall_tmem(&mut self, now: u64) {
        let tmem = self.tmem.edit();
        tmem.retain(|busy| busy.rise <= now);
        if let Some(open) = tmem.back_mut().filter(|busy| now < busy.fall) {
            open.fall = u64::MAX;
        }
    }

    pub(super) fn tmem_last_fall(&self) -> u64 {
        self.tmem.back().map_or(0, |busy| busy.fall)
    }

    /// The same as [`Self::shift_tmem`] by `delay`, for long lists: the intervals
    /// are in order, so only one can lie across the delay's start.
    pub(super) fn delay_tmem(&mut self, delay: super::contention::Delay) {
        let kept = self
            .tmem
            .partition_point(|busy| delay.work(busy.rise) == busy.rise);
        self.tmem.delay(kept, delay.works());
        if let Some(at) = kept.checked_sub(1)
            && let Some(open) = self.tmem.get(at)
        {
            let fall = delay.work(open.fall);
            self.tmem.set(at, Busy { fall, ..open });
        }
    }

    pub(super) fn shift_tmem(&mut self, shift: impl Fn(u64) -> u64) {
        for busy in self.tmem.edit() {
            busy.rise = shift(busy.rise);
            busy.fall = shift(busy.fall);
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
        self.tmem_last_fall() <= now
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
        assert!(dpc.write(0, start, time, fetch, Submitter::Cpu.into(), None));
        let end = start + 8 * words.len() as u32;
        assert!(dpc.write(4, end, time, fetch, Submitter::Cpu.into(), None));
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
        assert!(dpc.write(0xc, CLEAR, clear, fetch, Submitter::Cpu.into(), None));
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

    #[test]
    fn guest_reads_show_the_window_through_status_bit_4_and_dpc_tmem() {
        let end = 20_000;
        let mut dpc = primed(IMAGE_RGBA16);
        offer(&mut dpc, 0, &[LOAD_SYNC, load_block(512), SYNC_FULL], end);
        let read = |register, tick| dpc.read(register, GuestTime::from_ticks(tick)).unwrap();
        // The window opens at END + 158 (the load's service starts at +8).
        assert_eq!(read(0x0c, end + 157) & 1 << 4, 0);
        // With CMD_BUSY (6) for the SyncFull queued behind the running load;
        // every doubleword has arrived, so DMA_BUSY (8) is clear.
        assert_eq!(read(0x0c, end + 158) & 0x150, 0x50);
        assert_eq!(read(0x1c, end + 157), 0);
        assert_eq!(read(0x1c, end + 161), 2);
    }

    #[test]
    fn loads_with_at_most_61_ticks_of_service_add_none() {
        for bytes in [8, 16, 40] {
            let end = 20_000;
            let mut dpc = primed(IMAGE_RGBA16);
            offer(&mut dpc, 0, &[LOAD_SYNC, load_block(bytes), SYNC_FULL], end);
            assert!(dpc.tmem.len() == 0, "{bytes}");
            assert_eq!(dpc.tmem_counter(end + 300), 0);
        }
        let mut dpc = primed(IMAGE_RGBA16);
        offer(&mut dpc, 0, &[LOAD_SYNC, load_block(48), SYNC_FULL], 20_000);
        assert!(dpc.valid_tmem());
        assert_eq!(dpc.tmem.len(), 1);
    }

    #[test]
    fn pending_windows_reach_the_digest_and_restore_checks() {
        use sha2::Digest;
        let digest = |dpc: &Dpc, now| {
            let mut hash = sha2::Sha256::new();
            dpc.hash_state(&mut hash, GuestTime::from_ticks(now));
            hash.finalize()
        };
        let end = 20_000;
        let mut dpc = primed(IMAGE_RGBA16);
        offer(&mut dpc, 0, &[LOAD_SYNC, load_block(512), SYNC_FULL], end);
        // Before the window opens the count is zero either way.
        let mut later = dpc.clone();
        later.tmem.edit()[0].fall += 2;
        assert_eq!(later.tmem_counter(end + 100), dpc.tmem_counter(end + 100));
        assert_ne!(digest(&later, end + 100), digest(&dpc, end + 100));
        // A reset DPC with only a pending window still hashes it.
        let mut bare = Dpc::default();
        bare.tmem.push_back(Busy { rise: 10, fall: 20 });
        assert_ne!(digest(&bare, 5), digest(&Dpc::default(), 5));
        // Reversed or overlapping windows fail the restore check.
        let mut reversed = dpc.clone();
        reversed.tmem.edit()[0] = Busy { rise: 20, fall: 10 };
        assert!(!reversed.valid_tmem() && !reversed.valid_completion(end));
        let mut overlapping = dpc.clone();
        let first = overlapping.tmem.get(0).unwrap();
        overlapping.tmem.push_back(Busy {
            rise: first.fall - 1,
            fall: first.fall + 10,
        });
        assert!(!overlapping.valid_tmem());
        // The host budget refuses a write past it.
        assert!(dpc.tmem_room(MAX_INTERVALS - 1));
        assert!(!dpc.tmem_room(MAX_INTERVALS));
    }

    #[test]
    fn tms1_counter_cuts_read_close_to_the_console() {
        // +88 cut, opening +92..93 Count: console 19, model 17..19. 512-byte
        // +197..198 cut: console 161, model 157..159 (module notes).
        for (bytes, cut, model) in [(128, [92, 93], 17..=19), (512, [197, 198], 157..=159)] {
            let end = 20_000;
            let mut dpc = primed(IMAGE_RGBA16);
            offer(&mut dpc, 0, &[LOAD_SYNC, load_block(bytes), SYNC_FULL], end);
            for tick in 2 * cut[0]..=2 * cut[1] {
                let count = dpc.tmem_counter(end + tick);
                assert!(model.contains(&count), "{bytes} at {tick}: {count}");
            }
        }
    }

    #[test]
    fn a_full_budget_refuses_an_upload_before_any_effect() {
        let mut dpc = primed(IMAGE_RGBA16);
        dpc.tmem = (0..MAX_INTERVALS as u64)
            .map(|n| Busy {
                rise: 2 * n,
                fall: 2 * n + 1,
            })
            .collect();
        let words = [LOAD_SYNC, load_block(512), SYNC_FULL];
        let fetch = |address: u32, _| Some(words[address as usize / 8].to_be_bytes());
        let time = GuestTime::from_ticks(1);
        assert!(dpc.write(0, 0, time, fetch, Submitter::Cpu.into(), None));
        let before = dpc.cursor;
        assert!(!dpc.write(4, 24, time, fetch, Submitter::Cpu.into(), None));
        assert!(dpc.cursor == before);
        assert_eq!(dpc.tmem.len(), MAX_INTERVALS);
    }

    #[test]
    fn a_count_alone_keeps_the_dpc_out_of_its_reset_digest() {
        use sha2::Digest;
        let digest = |dpc: &Dpc| {
            let mut hash = sha2::Sha256::new();
            dpc.hash_state(&mut hash, GuestTime::from_ticks(0));
            hash.finalize()
        };
        let counted = Dpc {
            tmem_accumulated: 5,
            ..Dpc::default()
        };
        assert_ne!(digest(&counted), digest(&Dpc::default()));
    }

    #[test]
    fn a_clear_after_an_unretired_window_ends_drops_it() {
        let end = 20_000;
        let mut dpc = primed(IMAGE_RGBA16);
        offer(&mut dpc, 0, &[LOAD_SYNC, load_block(128), SYNC_FULL], end);
        let fetch = |_, _| None;
        let clear = GuestTime::from_ticks(end + 1_000);
        assert!(dpc.write(0xc, CLEAR, clear, fetch, Submitter::Cpu.into(), None));
        assert_eq!(dpc.tmem_counter(end + 2_000), 0);
        assert!(dpc.valid_tmem());
    }

    #[test]
    fn a_delay_moves_every_edge_after_its_start() {
        // Each interval ends where the next begins.
        let tmem: super::super::edges::Edges<Busy> = (1..5)
            .map(|at| 10 * at)
            .map(|rise| Busy {
                rise,
                fall: rise + 10,
            })
            .collect();
        for now in 0..60 {
            for work in [0, 1, 100] {
                let mut dp = Dpc {
                    tmem: tmem.clone(),
                    ..Dpc::default()
                };
                let mut each = dp.clone();
                // The second delay finds what the first one left.
                for now in [now, now + 8] {
                    dp.delay_tmem(super::super::contention::Delay::of(now, work, 200));
                    each.shift_tmem(|tick| {
                        if tick > now {
                            tick + u64::from(work)
                        } else {
                            tick
                        }
                    });
                    assert_eq!(dp.tmem, each.tmem, "{work} at {now}");
                }
            }
        }
    }
}
