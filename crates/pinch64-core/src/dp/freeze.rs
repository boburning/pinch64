// SPDX-License-Identifier: GPL-3.0-or-later

//! What FREEZE does to command work that was already scheduled when it set.
//!
//! Accu64 11c0fa1b, docs/qualification/rdp-texture.md "Freeze during a
//! short LoadBlock" (TFR1), and the guest score in
//! src/rdp_load_pipe_freeze.inc. VI stopped, SP halted, Count after a CPU
//! END (1 Count = 2 ticks). A primed RGBA16 image offers LoadSync, a
//! 512-byte LoadBlock (DXT 256) and FullSync, or LoadSync, NoOp and FullSync.
//! FREEZE is written at +48 (early) or +136 (active), each write landing up
//! to 24 Count late, and cleared at +432.
//!
//! - Early, upload: TMEM_BUSY stays clear and DPC_TMEM unchanged at the
//!   +176 and +336 cuts, and raw MI.DP is still clear at +400. After thaw
//!   TMEM_BUSY is set at +496. Raw MI.DP must rise after the thaw; the
//!   calibration runs put it +142..166 Count after the thaw.
//! - Early, NoOp list: raw MI.DP is clear at +400 and rises after the thaw,
//!   +10..34 Count in the calibration runs.
//! - Active, upload (TMEM_BUSY already set at +104): FROZEN and TMEM_BUSY
//!   stay set through the hold, DPC_TMEM gains 210 RCP clocks between cuts
//!   near +181 and +338 (the unfrozen control 52..68, then finished). After
//!   thaw STATUS reads `0x0F0`, CURRENT is at END and raw MI.DP stays clear
//!   past +32,768 Count while the counter keeps growing.
//! - Active, NoOp list: already finished, raw MI.DP set at +400.
//!
//! Model. When FREEZE sets with work outstanding, that work stands still
//! from a hold point until FREEZE clears, then every later edge moves by the
//! length of the hold. The hold point is the FREEZE write, except that a
//! 16-bit upload whose service began but whose TMEM_BUSY has not risen
//! ([`super::tmem`]) runs on until just before the rise. That exception is
//! fitted to the +142..166 calibration: a hold at the write gives +192.
//! Reads during the hold see CMD_BUSY, TMEM_BUSY, DPC_TMEM and the SyncFull
//! edges as of the hold point. Intakes already scheduled (CURRENT, DMA_BUSY,
//! CBUF_READY) are not held; the next fetch group's start waits for the held
//! commands. A thaw that would move an edge past guest time stops. FREEZE set while
//! TMEM_BUSY reads set stalls the DPC for good: that window, and CMD_BUSY if
//! set, never end, PIPE_BUSY stays set with START_GCLK clear, and nothing
//! later runs or raises MI.DP. Against the model's TMS1 schedule (window
//! from +79 to +224.5 Count, MI.DP at +240) this gives the early upload's
//! MI.DP +161.5 Count after the thaw with TMEM_BUSY set from the thaw, the
//! early NoOp list's +16, and the active control's held gain 58.
//!
//! Not qualified, and extrapolated or stopped: the hold point of PipeSync,
//! SyncTile, draw and SyncFull drain service other than TFR1's NoOp list, and of
//! palette, 8-bit and 32-bit loads, which have no TMEM_BUSY window (all
//! stand still at the write as that drain does); FREEZE set in the window's
//! 89-tick fall after the service ended (it stalls, as TMEM_BUSY reads set);
//! START_GCLK during a stall's hold (TFR1 reads it only after the thaw); a
//! START or END written after a stall, which stops. The model's LoadSync
//! list drains early (SFR1's further LoadSync delay is not modeled), so an
//! early FREEZE written +55 Count or later, inside TFR1's 24-Count write
//! aperture, falls outside the NoOp calibration, and from +64 finds the list
//! already finished. Command fetch and
//! DPC_CURRENT keep their own FREEZE rules in [`super`]. One TFR1
//! calibration read DPC_TMEM still zero 23..38 Count after a thaw, where the
//! model counts from the thaw; the scored cuts at +64 agree.

use super::Dpc;

/// FREEZE's hold on scheduled command work.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(super) enum Hold {
    #[default]
    None,
    /// Work runs until tick `at`, then waits for FREEZE to clear.
    Paused { at: u64 },
    /// FREEZE caught an upload with TMEM_BUSY set. Nothing finishes again.
    Stalled,
}

/// A thaw at a hold point: later edges move by `delay`.
#[derive(Clone, Copy)]
pub(super) struct Thaw {
    at: u64,
    delay: u64,
}

impl Thaw {
    /// `tick` after the thaw.
    pub(super) fn shift(self, tick: u64) -> u64 {
        if tick > self.at {
            // [`Dpc::thaw_fits`] has checked the latest edge.
            tick + self.delay
        } else {
            tick
        }
    }
}

impl Dpc {
    /// The tick that command work has reached at `now`.
    pub(super) fn work_now(&self, now: u64) -> u64 {
        match self.hold {
            Hold::Paused { at } => now.min(at),
            Hold::None | Hold::Stalled => now,
        }
    }

    pub(super) fn stalled(&self) -> bool {
        self.hold == Hold::Stalled
    }

    /// A permanent stall and a real deadline on the last tick both use
    /// MAX. Only the real deadline expires when guest time reaches it.
    pub(super) fn work_pending(&self, end: u64, now: u64) -> bool {
        end > now || (end == u64::MAX && self.stalled())
    }

    /// The thaw a write clearing FREEZE at `now` makes, if work is held.
    pub(super) fn thaw(&self, now: u64) -> Option<Thaw> {
        match self.hold {
            Hold::Paused { at } => Some(Thaw {
                at,
                delay: now.saturating_sub(at),
            }),
            Hold::None | Hold::Stalled => None,
        }
    }

    /// Whether every held edge still fits in guest time after `thaw`.
    pub(super) fn thaw_fits(&self, thaw: Thaw) -> bool {
        let last = self.last_edge();
        last <= thaw.at || last.checked_add(thaw.delay).is_some()
    }

    /// The latest edge of the scheduled work.
    pub(super) fn last_edge(&self) -> u64 {
        [
            self.load_through,
            self.syncs.back().copied().unwrap_or(0),
            self.intake_free,
            self.cmd_last_fall(),
            self.tmem_last_fall(),
        ]
        .into_iter()
        .max()
        .unwrap_or(0)
    }

    /// Moves every edge after the hold point and releases the hold.
    pub(super) fn apply_thaw(&mut self, thaw: Thaw) {
        if self.load_through != 0 {
            self.load_through = thaw.shift(self.load_through);
        }
        self.intake_free = thaw.shift(self.intake_free);
        for due in &mut self.syncs {
            *due = thaw.shift(*due);
        }
        self.shift_cmd(|tick| thaw.shift(tick));
        self.shift_tmem(|tick| thaw.shift(tick));
        self.shift_plain(|tick| thaw.shift(tick));
        self.hold = Hold::None;
    }

    /// FREEZE has just set at `now`.
    pub(super) fn hold_on_freeze(&mut self, now: u64) {
        if self.hold != Hold::None {
            return;
        }
        if self.tmem_busy(now) {
            self.stall_tmem(now);
            self.stall_cmd(now);
            self.syncs.clear();
            self.load_through = u64::MAX;
            // Finished work may or may not have dropped its pictures yet.
            self.scan = None;
            self.plain.clear();
            self.hold = Hold::Stalled;
        } else if self.load_through > now {
            let at = self.tmem_rise_after(now).map_or(now, |rise| rise - 1);
            self.hold = Hold::Paused { at };
        }
    }

    /// A restored hold must match FREEZE and the work it holds.
    pub(super) fn valid_hold(&self) -> bool {
        match self.hold {
            Hold::None => true,
            Hold::Paused { .. } => self.freeze,
            Hold::Stalled => {
                self.syncs.is_empty() && self.load_through == u64::MAX && self.scan.is_none()
            }
        }
    }

    pub(super) fn hash_hold(&self, hash: &mut sha2::Sha256) {
        use sha2::Digest;
        match self.hold {
            Hold::None => {}
            Hold::Paused { at } => {
                hash.update(b"DPHP\0");
                hash.update(at.to_be_bytes());
            }
            Hold::Stalled => hash.update(b"DPHS\0"),
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::GuestTime;
    use crate::dp::{Dpc, RdpOutput, Submitter};

    const LOAD_SYNC: u64 = 0x2600_0000_0000_0000;
    const NO_OP: u64 = 0x0000_0000_0000_0000;
    const SYNC_FULL: u64 = 0x2900_0000_0000_0000;
    /// Width-one RGBA16 Set Texture Image and a 16-bit Set Tile 7.
    const IMAGE: u64 = 0x3d10_0000_0010_0000;
    const TILE: u64 = 0x3510_0000_0700_0000;
    /// TMS1's 512-byte LoadBlock into tile 7 at DXT 256.
    const LOAD_BLOCK: u64 = 0x3300_0000_070f_f100;
    const SET_FREEZE: u32 = 8;
    const CLEAR_FREEZE: u32 = 4;
    /// Count after END: FREEZE writes, thaw and observers.
    const EARLY: u64 = 48;
    const ACTIVE: u64 = 136;
    const THAW: u64 = 432;

    fn write(dpc: &mut Dpc, register: u32, value: u32, count: u64, words: &[u64]) -> bool {
        let fetch = |address: u32, _| Some(words[(address - 0x8000) as usize / 8].to_be_bytes());
        let time = GuestTime::from_ticks(count * 2);
        let ok = dpc.write(register, value, time, fetch, Submitter::Cpu.into(), None);
        // As if the host had applied any effects.
        dpc.stage = crate::dp::OutputStage::Idle;
        ok
    }

    /// A DPC holding the TMS1 image, then `list` offered by a CPU END at
    /// Count 0 (tick 20,000).
    fn offered(list: [u64; 3]) -> (Dpc, u64) {
        let mut dpc = Dpc {
            output: RdpOutput::Host,
            ..Dpc::default()
        };
        assert!(write(&mut dpc, 0, 0x8000, 0, &[]));
        assert!(write(&mut dpc, 4, 0x8018, 0, &[IMAGE, TILE, SYNC_FULL]));
        dpc.advance(GuestTime::from_ticks(10_000));
        dpc.clear_interrupt();
        let base = 10_000;
        assert!(write(&mut dpc, 0, 0x8000, base, &list));
        assert!(write(&mut dpc, 4, 0x8018, base, &list));
        (dpc, base)
    }

    /// The list with FREEZE written at `set` and cleared at [`THAW`] Count
    /// after END, or a sham, run to `until`. Returns the DPC.
    fn run(list: [u64; 3], set: Option<u64>, until: u64) -> Dpc {
        let (mut dpc, base) = offered(list);
        for count in base..=base + until {
            let time = GuestTime::from_ticks(2 * count);
            dpc.advance(time);
            if set == Some(count - base) {
                assert!(write(&mut dpc, 0x0c, SET_FREEZE, count, &list));
            }
            if set.is_some() && count - base == THAW {
                assert!(write(&mut dpc, 0x0c, CLEAR_FREEZE, count, &list));
            }
        }
        dpc
    }

    /// `count` after the offered END.
    fn at(count: u64) -> GuestTime {
        GuestTime::from_ticks(2 * (10_000 + count))
    }

    /// The first Count after END at which raw MI.DP is set.
    fn mi_dp(list: [u64; 3], set: Option<u64>) -> Option<u64> {
        let (mut dpc, base) = offered(list);
        for count in 0..40_000 {
            let tick = 2 * (base + count);
            dpc.advance(GuestTime::from_ticks(tick));
            if dpc.interrupt_pending() {
                return Some(count);
            }
            if set == Some(count) {
                assert!(write(&mut dpc, 0x0c, SET_FREEZE, base + count, &list));
            }
            if set.is_some() && count == THAW {
                assert!(write(&mut dpc, 0x0c, CLEAR_FREEZE, base + count, &list));
            }
            dpc.advance(GuestTime::from_ticks(tick + 1));
            if dpc.interrupt_pending() {
                return Some(count);
            }
        }
        None
    }

    fn status(dpc: &Dpc, count: u64) -> u32 {
        dpc.read(0x0c, at(count)).unwrap()
    }

    fn tmem(dpc: &Dpc, count: u64) -> u32 {
        dpc.read(0x1c, at(count)).unwrap()
    }

    const UPLOAD: [u64; 3] = [LOAD_SYNC, LOAD_BLOCK, SYNC_FULL];
    const NOOP: [u64; 3] = [LOAD_SYNC, NO_OP, SYNC_FULL];
    const FROZEN: u32 = 0x02;
    const TMEM_BUSY: u32 = 0x10;

    #[test]
    fn an_early_freeze_holds_the_upload_until_the_thaw() {
        // TMEM_BUSY is still clear when FREEZE lands, anywhere in TFR1's
        // 24-Count write aperture, and set by the active write.
        let (sham, _) = offered(UPLOAD);
        for count in EARLY..=EARLY + 24 {
            assert_eq!(status(&sham, count) & TMEM_BUSY, 0, "{count}");
        }
        assert_ne!(status(&sham, ACTIVE - 32) & TMEM_BUSY, 0);
        for set in [EARLY, EARLY + 24] {
            let held = run(UPLOAD, Some(set), 336);
            for cut in [176, 336] {
                assert_eq!(tmem(&held, cut), 0, "{set} {cut}");
            }
            assert_eq!(status(&held, 336) & (FROZEN | TMEM_BUSY), FROZEN);
            assert!(!held.interrupt_pending());
            let thawed = run(UPLOAD, Some(set), 496);
            assert_eq!(status(&thawed, 496) & (FROZEN | TMEM_BUSY), TMEM_BUSY);
            assert_ne!(tmem(&thawed, 496), 0);
            let edge = mi_dp(UPLOAD, Some(set)).unwrap() - THAW;
            assert!((142..=166).contains(&edge), "{set}: +{edge}");
        }
        // The unfrozen control finishes long before.
        assert!(mi_dp(UPLOAD, None).unwrap() < 400);
    }

    #[test]
    fn an_early_freeze_holds_the_syncfull_drain() {
        // The model's LoadSync list drains early: from +55 the edge falls
        // below the calibration, and from +64 the list has finished.
        for set in EARLY..=EARLY + 6 {
            let edge = mi_dp(NOOP, Some(set)).unwrap() - THAW;
            assert!((10..=34).contains(&edge), "{set}: +{edge}");
        }
        assert!(mi_dp(NOOP, Some(EARLY + 16)).unwrap() < THAW);
        let held = run(NOOP, Some(EARLY), 400);
        assert!(!held.interrupt_pending());
        assert_eq!(tmem(&held, 400), 0);
    }

    #[test]
    fn an_active_freeze_never_finishes_the_upload() {
        for set in [ACTIVE, ACTIVE + 24] {
            let held = run(UPLOAD, Some(set), 338);
            assert_eq!(
                status(&held, 338) & (FROZEN | TMEM_BUSY),
                FROZEN | TMEM_BUSY
            );
            let gain = tmem(&held, 338) - tmem(&run(UPLOAD, Some(set), 181), 181);
            assert!((205..=215).contains(&gain), "{gain}");
            let thawed = run(UPLOAD, Some(set), 496);
            let late = THAW + 32_768;
            assert_eq!(status(&thawed, late), 0x0f0);
            assert_eq!(thawed.read(0x08, at(late)), Some(0x8018));
            assert!(tmem(&thawed, late) > tmem(&thawed, 496));
            assert_eq!(mi_dp(UPLOAD, Some(set)), None);
        }
        // The unfrozen control finishes inside the same cuts.
        let sham = run(UPLOAD, None, 338);
        let gain = tmem(&sham, 338) - tmem(&run(UPLOAD, None, 181), 181);
        assert!((52..=68).contains(&gain), "{gain}");
        assert_eq!(status(&sham, 338) & TMEM_BUSY, 0);
    }

    #[test]
    fn an_active_freeze_after_the_noop_list_changes_nothing() {
        assert_eq!(mi_dp(NOOP, Some(ACTIVE)), mi_dp(NOOP, None));
        let held = run(NOOP, Some(ACTIVE), 400);
        assert!(held.interrupt_pending());
        assert_eq!(status(&held, 400) & (FROZEN | TMEM_BUSY), FROZEN);
    }

    #[test]
    fn a_stalled_dpc_refuses_new_transfers() {
        let mut dpc = run(UPLOAD, Some(ACTIVE), 496);
        assert!(!write(&mut dpc, 0, 0x8000, 10_600, &UPLOAD));
        assert!(!write(&mut dpc, 4, 0x8018, 10_600, &UPLOAD));
        assert!(dpc.valid_completion(2 * 10_600));
    }

    #[test]
    fn a_stalled_upload_survives_the_last_tick_and_restore() {
        use crate::{Machine, Snapshot, VirtualAddress};

        let last = GuestTime::from_ticks(u64::MAX);
        let prior = GuestTime::from_ticks(u64::MAX - 1);
        let mut dpc = run(UPLOAD, Some(ACTIVE), 496);
        dpc.advance(prior);
        assert_eq!(dpc.read(0x0c, prior), Some(0x0f0));
        // MAX is divisible by three. The last tick adds one RCP clock.
        let count = (dpc.read(0x1c, prior).unwrap() + 1) & crate::dp::COUNTER_MASK;
        let mut machine = Machine::new(VirtualAddress(0));
        machine.cpu.time = last;
        machine.dp = Some(dpc);
        for clear in [false, true] {
            if clear {
                assert!(machine.dp.as_mut().unwrap().write(
                    0x0c,
                    crate::dp::CLEAR_TMEM_COUNTER,
                    last,
                    |_, _| unreachable!(),
                    Submitter::Cpu.into(),
                    None,
                ));
            }
            let digest = machine.state_digest();
            let check = |machine: &Machine| {
                let state = machine.dp.as_ref().unwrap();
                assert!(state.valid_completion(last.ticks()));
                assert_eq!(state.read(0x0c, last), Some(0x0f0));
                assert_eq!(state.read(0x1c, last), Some(if clear { 0 } else { count }));
                assert!(!state.interrupt_pending());
                assert_eq!(machine.state_digest(), digest);
            };
            let bytes = machine.snapshot_bytes();
            let saved = Snapshot::from_bytes(&bytes, &machine).unwrap();
            machine.dp.as_mut().unwrap().advance(last);
            check(&machine);
            // With every other field equal, a stall that caught the
            // command unit idle reads a different status and must hash it.
            machine.dp.as_mut().unwrap().cmd.clear();
            assert_ne!(machine.state_digest(), digest);
            machine.restore_owned(saved);
            check(&machine);
        }
    }

    #[test]
    fn a_stall_does_not_reopen_an_already_idle_command_unit() {
        // The upload is last, so CMD_BUSY has fallen before FREEZE.
        let mut dpc = run([LOAD_SYNC, NO_OP, LOAD_BLOCK], Some(ACTIVE), 496);
        assert_eq!(status(&dpc, 496), 0x0b0);
        let last = GuestTime::from_ticks(u64::MAX);
        dpc.advance(last);
        assert_eq!(dpc.read(0x0c, last), Some(0x0b0));
    }

    #[test]
    fn a_finite_sync_due_on_the_last_tick_still_completes() {
        let mut dpc = Dpc {
            load_through: u64::MAX,
            syncs: [u64::MAX].into(),
            ..Default::default()
        };
        dpc.advance(GuestTime::from_ticks(u64::MAX - 1));
        assert_eq!(dpc.next_due(), Some(u64::MAX));
        assert!(!dpc.interrupt_pending());
        dpc.advance(GuestTime::from_ticks(u64::MAX));
        assert!(dpc.interrupt_pending());
        assert_eq!(dpc.next_due(), None);
        assert_eq!(dpc.work_through(u64::MAX), None);
        assert!(!dpc.pipe_busy());
    }

    #[test]
    fn a_freeze_shorter_than_the_upload_latency_delays_nothing() {
        let (mut dpc, base) = offered(UPLOAD);
        let normal = mi_dp(UPLOAD, None).unwrap();
        dpc.advance(GuestTime::from_ticks(2 * (base + EARLY)));
        assert!(write(&mut dpc, 0x0c, SET_FREEZE, base + EARLY, &UPLOAD));
        assert!(write(
            &mut dpc,
            0x0c,
            CLEAR_FREEZE,
            base + EARLY + 4,
            &UPLOAD
        ));
        assert_eq!(dpc.next_due(), Some(2 * (base + normal)));
    }

    #[test]
    fn retiring_during_a_hold_does_not_change_the_thawed_future() {
        const LIST: [u64; 4] = [LOAD_SYNC, LOAD_BLOCK, SYNC_FULL, NO_OP];
        let (mut dpc, base) = offered([LIST[0], LIST[1], LIST[2]]);
        dpc.advance(GuestTime::from_ticks(2 * (base + EARLY)));
        assert!(write(&mut dpc, 0x0c, SET_FREEZE, base + EARLY, &LIST));
        let untouched = dpc.clone();
        let mut advanced = dpc.clone();
        advanced.advance(at(300));
        let restored = dpc.snapshot(at(300));
        let digest = |dpc: &Dpc| {
            use sha2::Digest;
            let mut hash = sha2::Sha256::new();
            dpc.hash_state(&mut hash, at(300));
            hash.finalize()
        };
        assert_eq!(digest(&advanced), digest(&untouched));
        assert_eq!(digest(&restored), digest(&untouched));
        assert!(restored.valid_completion(at(300).ticks()));
        let future = |mut dpc: Dpc| {
            assert!(write(&mut dpc, 0x0c, CLEAR_FREEZE, base + THAW, &LIST));
            assert!(write(&mut dpc, 4, 0x8020, base + THAW + 5, &LIST));
            let reads: Vec<_> = (THAW + 5..THAW + 400)
                .map(|count| dpc.read(0x08, at(count)).zip(dpc.read(0x0c, at(count))))
                .collect();
            (reads, dpc.next_due())
        };
        let expected = future(untouched);
        assert_eq!(future(advanced), expected);
        assert_eq!(future(restored), expected);
    }

    #[test]
    fn a_stall_after_the_work_ended_forgets_its_pictures() {
        // TMEM_BUSY outlasts the upload, the list's last work, by 89 ticks.
        let list = [IMAGE, TILE, LOAD_SYNC, LOAD_BLOCK];
        let vi = crate::vi::Vi::showing(0x1_3016, 0, 18, true);
        let fetch = |address: u32, _| Some(list[address as usize / 8].to_be_bytes());
        let submit = |dpc: &mut Dpc, register, value, tick| {
            let source = crate::dp::Source {
                submitter: Submitter::Cpu,
                vi: Some(&vi),
            };
            let time = GuestTime::from_ticks(tick);
            assert!(dpc.write(register, value, time, fetch, source, None));
            dpc.stage = crate::dp::OutputStage::Idle;
        };
        let mut dpc = Dpc {
            output: RdpOutput::Host,
            ..Dpc::default()
        };
        submit(&mut dpc, 0, 0, 100);
        submit(&mut dpc, 4, 32, 100);
        assert!(dpc.scan.is_some());
        let ended = dpc.work_end() + 20;
        let mut restored = dpc.snapshot(GuestTime::from_ticks(ended));
        assert!(restored.scan.is_none());
        let digests = [&mut dpc, &mut restored].map(|dpc| {
            use sha2::Digest;
            submit(dpc, 0x0c, SET_FREEZE, ended + 20);
            assert!(dpc.stalled());
            assert!(dpc.valid_completion(ended + 20));
            let mut hash = sha2::Sha256::new();
            dpc.hash_state(&mut hash, GuestTime::from_ticks(ended + 20));
            hash.finalize()
        });
        assert_eq!(digests[0], digests[1]);
    }

    #[test]
    fn a_stall_forgets_the_triangles_after_its_upload() {
        // Two cycles without depth, then 128 pixels on each of 128 lines.
        let triangle = [
            0xef10_0000_0000_0000,
            0x0880_0200_0200_0000,
            0,
            0,
            128 << 48,
        ];
        let color = [0xff10_013f_0010_0000, 0xed00_0000_0050_03c0];
        let list = [&color[..], &[IMAGE, TILE, LOAD_SYNC, LOAD_BLOCK], &triangle].concat();
        let fetch = |address: u32, _| Some(list[address as usize / 8].to_be_bytes());
        let mut dpc = Dpc {
            output: RdpOutput::Host,
            ..Dpc::default()
        };
        let submit = |dpc: &mut Dpc, register, value, tick| {
            let time = GuestTime::from_ticks(tick);
            assert!(dpc.write(register, value, time, fetch, Submitter::Cpu.into(), None));
            dpc.stage = crate::dp::OutputStage::Idle;
        };
        submit(&mut dpc, 0, 0, 0);
        submit(&mut dpc, 4, 8 * list.len() as u32, 0);
        assert_eq!(dpc.plain.len(), 1);
        let busy = (0..10_000).find(|&at| dpc.tmem_busy(at)).unwrap();
        submit(&mut dpc, 0x0c, SET_FREEZE, busy);
        assert!(dpc.stalled() && dpc.valid_completion(busy));
    }

    #[test]
    fn a_thaw_past_guest_time_stops_before_any_effect() {
        let mut dpc = Dpc {
            output: RdpOutput::Host,
            ..Dpc::default()
        };
        let words = [IMAGE, TILE, LOAD_SYNC, LOAD_BLOCK, SYNC_FULL];
        let fetch = |address: u32, _| Some(words[(address - 0x8000) as usize / 8].to_be_bytes());
        let end = u64::MAX - 2_000;
        let write = |dpc: &mut Dpc, register, value, tick| {
            let time = GuestTime::from_ticks(tick);
            let ok = dpc.write(register, value, time, fetch, Submitter::Cpu.into(), None);
            dpc.stage = crate::dp::OutputStage::Idle;
            ok
        };
        assert!(write(&mut dpc, 0, 0x8000, end));
        assert!(write(&mut dpc, 4, 0x8028, end));
        assert!(write(&mut dpc, 0x0c, SET_FREEZE, end + 100));
        let before = dpc.clone();
        assert!(!write(&mut dpc, 0x0c, CLEAR_FREEZE, u64::MAX - 100));
        assert!(dpc.freeze && dpc.hold == before.hold && dpc.syncs == before.syncs);
        assert!(write(&mut dpc, 0x0c, CLEAR_FREEZE, end + 200));
    }

    #[test]
    fn a_held_sync_is_not_due_until_the_thaw() {
        let held = run(NOOP, Some(EARLY), 100);
        assert_eq!(held.next_due(), None);
        assert!(held.valid_completion(2 * (10_000 + 100)));
        let digest = |dpc: &Dpc| {
            use sha2::Digest;
            let mut hash = sha2::Sha256::new();
            dpc.hash_state(&mut hash, at(100));
            hash.finalize()
        };
        let sham = run(NOOP, Some(ACTIVE), 100);
        assert_ne!(digest(&held), digest(&sham));
    }
}
