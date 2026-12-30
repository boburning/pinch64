// SPDX-License-Identifier: GPL-3.0-or-later

//! Incremental guest time to raw MI.DP: issue, PipeSync, SyncTile,
//! draws, ordinary texture and palette uploads and the SyncFull drain.
//! Command fetch and RDRAM publication still happen at the submitting write.
//! Keep this estimate separate from both host work and DPC_TMEM, which
//! measures a different interval on hardware.

use super::{
    Dpc, GuestTime, OutputStage, SYNC_FULL, accesses_rdram, fill, framed_commands, intake, raster,
    rcp_counter_clock,
};

// Host budget in distinct future edges. Every framed SyncFull takes one,
// so a single transfer of SyncFulls through the whole 24-bit range of
// END - START fits from empty, at 16 MiB of host memory at worst.
// Draining the host capture does not discard any outstanding event.
const MAX_PENDING_SYNCS: usize = (1 << 24) / 8;

/// Guest CPU ticks each framed command occupies the DPC before additional
/// service. Accu64 8dd51ed7 docs/qualification/rdp-texture.md, closed
/// scanout: LBI1 and LIA1 lists of 128 commands with one upload raise raw
/// MI.DP 1,252..1,357 Count (3,200-byte RGBA16), 867..972 (2,048-byte
/// RGBA16), 579..684 (1,024-byte IA16) and 964..1,069 (2,048-byte IA16)
/// after END. Less each [`upload_ticks`] estimate, they leave 616..632
/// ticks for 128 commands and [`SYNC_DRAIN_TICKS`] together. Jointly with
/// the SyncFull brackets below, that allows 3.71..4.08 ticks per command,
/// and 4 is the only whole value. In LBI1 the no-upload LBC1 and LBL1
/// masks refill past 240 bytes at +58..98 Count, as 30 commands at 4
/// ticks would. Draws add their own service.
pub(super) const COMMAND_TICKS: u64 = 4;

/// N64Research ac4def44, rdp_timing_005 cases 405 and 418. For both
/// RDRAM and XBUS, 256 PipeSyncs add 12,800 RCP clocks to BUFBUSY over
/// the empty list. At 3:2 that is 75 CPU clocks each, including issue.
const PIPE_SYNC_EXTRA: u64 = 75 - COMMAND_TICKS;

/// The same for 256 SyncTiles from RDRAM (case 406): 8,448 RCP clocks, 33 or
/// 49.5 ticks each. After a texture load v34b and v34d give 46 ticks, issue
/// included: 1,113.06 clocks per LoadTile with a SyncTile and 1,082.43
/// without. Both syncs cost less after blended depth draws, which is not
/// modeled (docs/ARCHITECTURE.md).
const TILE_SYNC_EXTRA: u64 = 50 - COMMAND_TICKS;

/// Further guest CPU ticks before a SyncFull completes, over its command
/// time. Accu64 8dd51ed7 rdp-texture.md, VI stopped: SFR1 raises raw MI.DP
/// +54..76 Count after END for a bare FullSync and for NoOp, NoOp,
/// FullSync, and RFO1 +57..80 for a FullSync from a CPU END. With the
/// LBI1 and LIA1 arms at 4 ticks per command, these bound the drain to
/// 110..120 ticks. Use 58 Count. Later commands wait for the drain.
/// Not modeled: the extra delay SFR1 shows after LoadSync,
/// TMS1's 512-byte arm (+246..268 Count, 6..28 later than this model),
/// and the much larger shortfall of #1408's lists of 16 LoadSyncs.
const SYNC_DRAIN_TICKS: u64 = 116;

/// Accu64 8dd51ed7, docs/qualification/rdp-texture.md, #1128. Across 16
/// LoadBlocks the 128 to 2048 byte contrast gives about five CPU ticks
/// per additional doubleword. At that slope the observed raw-DP brackets
/// admit 11..=20 whole Count per upload for fixed cost. Use the rounded
/// midpoint, 16 Count (32 ticks). See the MI and DPC architecture notes.
///
/// Programming Manual §13.9: a LoadTile transfers separate rows padded to
/// doublewords. N64Research ac4def44 v3, NTSC VI-off cases 390..397:
/// LoadTile minus LoadBlock adds about 9 ticks per extra long row.
/// The 8x8 residual gives 27 ticks for each extra 64-byte block that
/// separate row transfers need. Assume aligned rows and no contention
/// beyond [`scanout_ticks`].
///
/// Only bytes and rows count, not the texel size: cases 398..401 (RGBA32
/// and CI8 tiles) fit the 16-bit cost within 2%, and v34b to v34d time I8,
/// CI8, RGBA32 and RGBA16 loads of the same shape alike. With the picture on,
/// those four cases take 7 to 11 ticks more per load for up to 256
/// doublewords and 43 for 512, so they get no [`scanout_ticks`]. That cost
/// rests on lone 16-bit loads; its residuals are noted there.
fn upload_ticks(image: u32, [high, low]: [u32; 2], scanout: bool) -> Option<u64> {
    let size = image >> 19 & 3;
    let texels_per_word = match size {
        // A load declared 4-bit hangs the console in v34. Accu64 #1410
        // completes 4x4 ones. None of 22 retail games sampled used one.
        0 => return None,
        _ => 16 >> size,
    };
    let (sl, tl) = (high >> 12 & 0xfff, high & 0xfff);
    let (sh, th) = (low >> 12 & 0xfff, low & 0xfff);
    // Commands rev. 5947. Block S is integral and the low field is DXT.
    // Tile endpoints are inclusive 10.2 coordinates. Skip reversed spans
    // and payloads beyond TMEM, whose behavior this estimate cannot cover.
    let (width, rows) = if high >> 24 & 63 == 0x33 {
        (sh.checked_sub(sl)? + 1, 1)
    } else {
        (
            (sh >> 2).checked_sub(sl >> 2)? + 1,
            (th >> 2).checked_sub(tl >> 2)? + 1,
        )
    };
    let row_words = width.div_ceil(texels_per_word);
    let words = row_words * rows;
    if words > super::RDP_TMEM_BYTES as u32 / 8 {
        return None;
    }
    let extra_blocks = row_words.div_ceil(8) * rows - words.div_ceil(8);
    let contention = if scanout && size == 2 {
        scanout_ticks(words)
    } else {
        0
    };
    Some(u64::from(
        32 + 5 * words + 9 * (rows - 1) + 27 * extra_blocks + contention,
    ))
}

/// LoadTLUT: 77 ticks, then 13/8 for each 16-bit palette entry.
/// N64Research ac4def44 cases 402 and 403 (eight loads of 16 or 256
/// entries) and v34d (512 loads) both give 1.62 ticks per entry. Accu64
/// d5bf30a7 rdp-texture.md #1119 and #1120: a list with one 33-entry load
/// raises raw MI.DP 158..184 Count after END, which leaves 51..103 ticks
/// for the fixed cost beside the modeled commands. The midpoint, 77, also
/// gives the whole lists of cases 402 and 403, 3 or 4 ticks per load long
/// once the empty list's time is taken off. It may therefore hold part of
/// the LoadSync's unmodeled time. Each v34d load, which also has a PipeSync
/// and a SyncTile, takes 6 or 7 ticks less than the model. Visible
/// scanout added nothing to cases 402 and 403.
///
/// A load of 45 rows hung the console (#1119). With S reversed it loaded
/// nothing but took roughly 600 ticks (#1120). Leave both kinds, and other
/// image sizes, at their issue time.
fn palette_ticks(image: u32, [high, low]: [u32; 2]) -> Option<u64> {
    let whole = |word: u32, shift: u32| word >> shift & 0x3ff;
    if image >> 19 & 3 != 2 || whole(high, 2) != whole(low, 2) {
        return None;
    }
    let entries = whole(low, 14).checked_sub(whole(high, 14))? + 1;
    (entries <= 256).then(|| u64::from(77 + (entries * 13).div_ceil(8)))
}

/// Further upload service while the VI scans a picture line: 7/8 tick for
/// each doubleword past the first 56. Accu64 165a09e,
/// docs/qualification/rdp-texture.md, width-one 16-bit LoadBlocks launched
/// at halfline 192 on a 320-wide RGBA16 NTSC plane, visible (H_START
/// `0x006C02EC`) minus closed. DPC_TMEM in RCP clocks (1.5 CPU ticks
/// each): LBL1 +190..202 for 3,200 bytes and +106..118 for 2,048, inside
/// LBC1's +178..206 and +92..138; LPO1's single 2,048-byte grade bands
/// are 800..860 closed and 900..1,024 visible. LIA1's visible 1,024-byte
/// TMEM_BUSY clear (+418..497 Count) needs at least 59 ticks there. At
/// 7/8 these allow thresholds of 53..60 doublewords; the model adds 301,
/// 175 and 63 ticks for 400, 256 and 128. The DPC_TMEM fit uses
/// contrasts only; the LIA1 bound compares the visible clear with the
/// model's closed fall (777 ticks, inside LIA1's closed +386..433 Count).
/// The closed 3,200-byte DPC_TMEM is already 16..26 above LBC1's, and the
/// visible one 13..45.
///
/// Residuals. The model's command intake and NoOp tail take no
/// contention, so in the visible LBI1 and LIA1 arms the later refill
/// (up to 21 Count), terminal CURRENT (5) and raw MI.DP (4) read early.
/// Repeated loads take less: rdp-raster.md MTV2 and MTE1 run 16 such
/// 2 KiB loads per list, and opening scanout adds +1,270..1,660 and
/// +1,068..1,480 DPC_TMEM where the model adds 1,867. No per-upload
/// cost fits both a lone and a repeated load. MTV2 also adds +546..1,316
/// more when the scan plane shares the texture's 1 MiB group, which the
/// model ignores. The whole upload takes the line state at
/// the write; one that starts later or crosses into or out of the
/// picture is not split. 32-bit and other-width VI modes, interlace,
/// PAL and IA16 beyond LIA1 use the same cost unmeasured. N64Research
/// ac4def44 rdp_timing_005 shows far less for eight loads that start with
/// the picture: 11 and 50 ticks per LoadBlock of 256 and 512 doublewords
/// (cases 396 and 397), 23 and 50 per LoadTile (392 and 393).
fn scanout_ticks(words: u32) -> u32 {
    words.saturating_sub(56) * 7 / 8
}

/// Only new effects. Discarded if any check on the transfer fails.
#[derive(Default)]
pub(super) struct Transfer {
    pub(super) rdram_access: bool,
    pub(super) through: u64,
    /// When the last framed command has issued, before its additional
    /// service or SyncFull drain. Zero without commands.
    pub(super) cmd_through: u64,
    pub(super) syncs: Vec<u64>,
    pub(super) plain: Vec<super::contention::Plain>,
    /// TMEM_BUSY for each modeled 16-bit upload, in order.
    pub(super) uploads: Vec<super::tmem::Busy>,
    /// The pictures beside the new work.
    pub(super) scan: Option<crate::vi::PictureScan>,
}

impl Dpc {
    /// Times `data`'s commands from `time`. While `vi` reads a picture, draws
    /// take longer. On a picture line at the write, 16-bit uploads take the
    /// [`scanout_ticks`] contention.
    pub(super) fn plan(
        &self,
        data: &mut [intake::Fetched],
        time: GuestTime,
        vi: Option<&crate::vi::Vi>,
        through: u64,
    ) -> Option<Transfer> {
        let mut plan = Transfer {
            through,
            ..Transfer::default()
        };
        if data.is_empty() {
            return Some(plan);
        }
        let scanout = vi.is_some_and(crate::vi::Vi::picture_line);
        plan.scan = vi.and_then(crate::vi::Vi::scan);
        let scan = plan.scan;
        let drawn = |ticks, start, image, light| {
            scan.as_ref().map_or(ticks, |scan| {
                ticks + scan.draw_ticks(start, ticks, image, light)
            })
        };
        let mut image = self.state.register(0x3d).map_or(0, |header| header[0]);
        let mut color = self.state.register(0x3f).unwrap_or_default();
        let mut modes = self.state.register(0x2f).unwrap_or_default();
        let mut scissor = self.state.register(0x2d).unwrap_or_default();
        // Only the first command can have begun in an earlier transfer.
        let mut earlier = self.partial.as_slice();
        for (header, words) in framed_commands(&self.partial, data) {
            let opcode = header[0] >> 24 & 63;
            let begun = std::mem::take(&mut earlier).as_chunks::<2>().0;
            plan.rdram_access |= accesses_rdram(opcode);
            // Each command waits for the work before it, then takes its own
            // issue cost and any additional service.
            plan.through = plan.through.max(time.ticks());
            for word in words.iter_mut() {
                word.consumed = Some(plan.through);
            }
            plan.through = plan.through.checked_add(COMMAND_TICKS)?;
            plan.cmd_through = plan.through;
            match opcode {
                0x27 => plan.through = plan.through.checked_add(PIPE_SYNC_EXTRA)?,
                0x28 => plan.through = plan.through.checked_add(TILE_SYNC_EXTRA)?,
                0x08..=0x0f | 0x24 | 0x25 => {
                    let mut edges = [[0; 2]; 4];
                    let command = begun.iter().chain(words.iter().map(|word| &word.words));
                    for (edge, word) in edges.iter_mut().zip(command) {
                        *edge = *word;
                    }
                    let (cost, hidden) = raster::extra_ticks(&edges, color, modes, scissor);
                    let light = opcode < 0x10 && raster::light_triangle(modes);
                    let cost = drawn(cost, plan.through, color[1], light);
                    let start = plan.through;
                    plan.through = plan.through.checked_add(cost + hidden)?;
                    if opcode < 0x10 && raster::plain_triangle(modes) {
                        super::contention::plan_plain(&mut plan.plain, start..plan.through);
                    }
                }
                0x2d => scissor = header,
                0x2f => modes = header,
                0x36 => {
                    let cost = if modes[0] >> 20 & 3 == 3 {
                        fill::extra_ticks(header, color, modes, scissor)
                    } else {
                        raster::extra_ticks(
                            &[header, [0; 2], [0; 2], [0; 2]],
                            color,
                            modes,
                            scissor,
                        )
                        .0
                    };
                    let cost = drawn(cost, plan.through, color[1], false);
                    plan.through = plan.through.checked_add(cost)?;
                }
                0x3f => color = header,
                0x3d => image = header[0],
                0x30 | 0x33 | 0x34 => {
                    let palette = opcode == 0x30;
                    let cost = if palette {
                        palette_ticks(image, header)
                    } else {
                        upload_ticks(image, header, scanout)
                    };
                    let start = plan.through;
                    plan.through = plan.through.checked_add(cost.unwrap_or(0))?;
                    if cost.is_some() && !palette && image >> 19 & 3 == 2 {
                        super::tmem::plan_window(&mut plan.uploads, start..plan.through)?;
                    }
                }
                _ => {}
            }
            // Every command takes time, so each SyncFull has its own edge.
            if opcode == SYNC_FULL {
                plan.through = plan.through.checked_add(SYNC_DRAIN_TICKS)?;
                if self.syncs.len() + plan.syncs.len() >= MAX_PENDING_SYNCS {
                    return None;
                }
                plan.syncs.push(plan.through);
            }
        }
        Some(plan)
    }

    /// The next guest-visible edge. Only a SyncFull raises MI.DP and closes
    /// the pipe, so the end of other outstanding work needs no event.
    /// Held work has none until FREEZE clears.
    pub(crate) fn next_due(&self) -> Option<u64> {
        let due = self.syncs.front().copied()?;
        (self.work_now(due) == due).then_some(due)
    }

    /// Outstanding work that still delays later commands at `now`. A finite
    /// end at or before `now` no longer matters, whenever `advance` clears it.
    pub(super) fn work_through(&self, now: u64) -> Option<u64> {
        let end = self.work_end();
        self.work_pending(end, now).then_some(end)
    }

    /// [`Self::valid_completion_since`] for a DPC that advanced to `now`.
    #[cfg(test)]
    pub(crate) fn valid_completion(&self, now: u64) -> bool {
        self.valid_completion_since(now, now)
    }

    /// Whether a restored DPC can go on at `now`, if it last advanced at some
    /// time from `since` on. Edges after that can be due.
    pub(crate) fn valid_completion_since(&self, since: u64, now: u64) -> bool {
        if !self.valid_intakes(since)
            || !self.valid_tmem()
            || !self.valid_cmd()
            || !self.valid_hold()
            || !self.valid_debt()
        {
            return false;
        }
        let work = self.work_now(now);
        let Some(&first) = self.syncs.front() else {
            // Work still running past its last SyncFull keeps the pipe open.
            return self.load_through <= work || self.pipe_open || self.stalled();
        };
        let work = self.work_now(since);
        // A CPU store held for publication still owes its device tick.
        let tail_owed = matches!(
            self.stage,
            OutputStage::Pending { tail_owed: true } | OutputStage::Applied
        );
        first != 0
            && (first > work || (first == work && tail_owed))
            && self.syncs.len() <= MAX_PENDING_SYNCS
            && self.syncs.iter().is_sorted_by(|a, b| a < b)
            && self
                .syncs
                .back()
                .is_some_and(|&last| last <= self.load_through)
            && (self.pipe_open || self.syncs.back() == Some(&self.load_through))
    }

    pub(crate) fn advance(&mut self, time: GuestTime) {
        let work = self.work_now(time.ticks());
        while let Some(&due) = self.syncs.front()
            && due <= work
        {
            // A single advance can span several SyncFulls. Retire only
            // through this one: the debt can move a later CMD or TMEM
            // fall past the requested time, even if it was due by then.
            self.retire_intakes(due);
            self.retire_tmem(due);
            self.retire_cmd(due);
            // What other traffic took from the work before this edge.
            let delay = self.delay(due);
            self.delay_work(delay);
            if self.syncs.front() != Some(&due) {
                continue;
            }
            let now = rcp_counter_clock(GuestTime::from_ticks(due));
            let total = self.pipe_counter(now);
            self.syncs.pop_front();
            self.interrupt = true;
            if !self.pipe_busy() {
                self.pipe_accumulated = total;
                self.pipe_origin = 0;
            }
        }
        self.retire_intakes(time.ticks());
        self.retire_tmem(work);
        self.retire_cmd(work);
        if self.load_through != 0 && self.work_through(work).is_none() {
            self.load_through = 0;
            self.clear_debt();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dp::{RdpOutput, Source, Submitter};

    #[test]
    fn a_rejected_upload_cannot_publish_an_earlier_sync_or_change_the_cursor() {
        let mut dpc = Dpc {
            output: RdpOutput::Host,
            ..Dpc::default()
        };
        let words = [
            0x2900_0000_0000_0000u64,
            0x3d10_0000_0000_1000,
            0x3300_0000_0703_f400,
            0x2900_0000_0000_0000,
        ];
        let write = |dp: &mut Dpc, now| {
            dp.write(
                4,
                32,
                GuestTime::from_ticks(now),
                |address, _| Some(words[address as usize / 8].to_be_bytes()),
                Submitter::Cpu.into(),
                None,
            )
        };
        // The first SyncFull fits; the upload's service overflows.
        assert!(!write(&mut dpc, u64::MAX - 200));
        assert!(!dpc.interrupt_pending());
        assert_eq!(dpc.next_due(), None);
        assert!(!dpc.pipe_busy());
        assert!(!dpc.output_pending());
        assert_eq!(dpc.cursor.current, 0);
        assert!(dpc.take_capture().commands.is_empty());
        // Four commands at 4 ticks each, a 116-tick drain at each SyncFull,
        // and 112 ticks of upload service.
        assert!(write(&mut dpc, 0));
        assert!(!dpc.interrupt_pending());
        dpc.advance(GuestTime::from_ticks(119));
        assert!(!dpc.interrupt_pending());
        dpc.advance(GuestTime::from_ticks(120));
        assert!(dpc.interrupt_pending());
        dpc.clear_interrupt();
        dpc.advance(GuestTime::from_ticks(359));
        assert!(!dpc.interrupt_pending());
        dpc.advance(GuestTime::from_ticks(360));
        assert!(dpc.interrupt_pending());
    }

    #[test]
    fn only_a_cpu_store_can_still_owe_the_edge_at_the_current_tick() {
        let mut dpc = Dpc {
            load_through: 112,
            syncs: [112].into(),
            ..Dpc::default()
        };
        for stage in [
            OutputStage::Idle,
            OutputStage::Deferred,
            OutputStage::Pending { tail_owed: false },
        ] {
            dpc.stage = stage;
            assert!(dpc.valid_completion(111));
            assert!(!dpc.valid_completion(112));
        }
        for stage in [
            OutputStage::Pending { tail_owed: true },
            OutputStage::Applied,
        ] {
            dpc.stage = stage;
            assert!(dpc.valid_completion(112));
            assert!(!dpc.valid_completion(113));
        }
    }

    #[test]
    fn pending_edges_must_fit_and_be_strictly_ordered_inside_the_work_interval() {
        let mut dpc = Dpc {
            load_through: 200,
            syncs: [100, 200].into(),
            ..Dpc::default()
        };
        assert!(dpc.valid_completion(99));
        assert!(!dpc.valid_completion(100));
        for times in [[0, 200], [200, 100], [100, 100], [100, 199], [100, 201]] {
            dpc.syncs = times.into();
            assert!(!dpc.valid_completion(0));
        }
        dpc.syncs = (1..=MAX_PENDING_SYNCS as u64).collect();
        dpc.load_through = MAX_PENDING_SYNCS as u64;
        assert!(dpc.valid_completion(0));
        let sync = 0x2900_0000_0000_0000u64.to_be_bytes();
        let image = 0x3d10_0000_0000_1000u64.to_be_bytes();
        let block = 0x3300_0000_0703_f400u64.to_be_bytes();
        let now = GuestTime::from_ticks(0);
        let fetched = |bytes| intake::Fetched::new(0, false, bytes);
        assert!(
            dpc.plan(
                &mut [image, block].map(fetched),
                now,
                None,
                dpc.load_through
            )
            .is_some()
        ); // no new edge
        assert!(
            dpc.plan(&mut [sync].map(fetched), now, None, dpc.load_through)
                .is_none()
        );
        dpc.advance(GuestTime::from_ticks(1));
        let plan = dpc.plan(
            &mut [image, block, sync].map(fetched),
            GuestTime::from_ticks(1),
            None,
            dpc.load_through,
        );
        assert_eq!(
            plan.unwrap().syncs,
            [MAX_PENDING_SYNCS as u64 + 12 + 112 + 116]
        );
    }

    #[test]
    fn finished_work_hashes_the_same_whenever_it_was_cleared() {
        use sha2::Digest;
        let digest = |dpc: &Dpc, now| {
            let mut hash = sha2::Sha256::new();
            dpc.hash_state(&mut hash, GuestTime::from_ticks(now));
            hash.finalize()
        };
        let stale = Dpc {
            load_through: 50,
            pipe_open: true,
            ..Dpc::default()
        };
        let mut cleared = stale.clone();
        cleared.advance(GuestTime::from_ticks(50));
        assert_eq!(cleared.load_through, 0);
        assert_ne!(digest(&stale, 49), digest(&cleared, 49));
        assert_eq!(digest(&stale, 50), digest(&cleared, 50));
        assert!(stale.valid_completion(60));
        assert!(stale.valid_completion(49), "the pipe is still open");
        let closed = Dpc {
            load_through: 50,
            ..Dpc::default()
        };
        assert!(!closed.valid_completion(49));
        assert!(closed.valid_completion(50));
        assert!(Dpc::default().valid_completion(60));
    }

    /// LBI1 and LIA1 (Accu64 rdp-texture.md): image, tile, LoadSync and the
    /// upload as the first four of 128 commands, NoOps, a final FullSync.
    /// Returns TMEM_BUSY's fall, CURRENT's refill past +240, terminal
    /// CURRENT and the FullSync's edge, in ticks after END.
    fn lbi1(image: u64, texels: u64, scanout: bool) -> [u64; 4] {
        let vi = crate::vi::Vi::showing(0x3302, 0, 0, scanout);
        let mut words = [0u64; 128];
        words[..4].copy_from_slice(&[
            image << 32 | 0x10_0000,
            0x3570_0000_0700_0000,
            0x2600_0000_0000_0000,
            0x3300_0000_0700_0000 | (texels - 1) << 12 | 0x103,
        ]);
        words[127] = 0x2900_0000_0000_0000;
        let mut dpc = Dpc {
            output: RdpOutput::Host,
            ..Dpc::default()
        };
        let fetch = |address: u32, _| Some(words[address as usize / 8].to_be_bytes());
        let time = GuestTime::from_ticks(0);
        assert!(dpc.write(
            0,
            0,
            time,
            fetch,
            Source {
                submitter: Submitter::Cpu,
                vi: Some(&vi)
            },
            None
        ));
        assert!(dpc.write(
            4,
            1024,
            time,
            fetch,
            Source {
                submitter: Submitter::Cpu,
                vi: Some(&vi)
            },
            None
        ));
        let current = |tick| dpc.read(8, GuestTime::from_ticks(tick)).unwrap();
        let fall = (200..4_000).find(|&t| !dpc.tmem_busy(t)).unwrap();
        let refill = (0..4_000).find(|&t| current(t) > 240).unwrap();
        let terminal = (0..4_000).find(|&t| current(t) == 1024).unwrap();
        [fall, refill, terminal, dpc.next_due().unwrap()]
    }

    fn within(tick: u64, [low, high]: [u64; 2]) -> bool {
        (2 * low..=2 * high).contains(&tick)
    }

    #[test]
    fn a_two_cycle_triangle_without_depth_loses_less_to_the_picture() {
        // Lines 18 to 255 of a field that began at tick 0.
        let vi = crate::vi::Vi::showing(0x1_3016, 0x30_0000, 18, true);
        let end = |draw: [u64; 4], modes: u64, vi| {
            let list = [
                &[0xff10_013f_0010_0000, 0xed00_0000_0050_03c0, modes][..],
                &draw.repeat(4),
                &[0x2900_0000_0000_0000],
            ]
            .concat();
            let mut dpc = Dpc {
                output: RdpOutput::Host,
                ..Dpc::default()
            };
            let time = GuestTime::from_ticks(100 * 5_958);
            let fetch = |address: u32, _| Some(list[address as usize / 8].to_be_bytes());
            let source = Source {
                submitter: Submitter::Cpu,
                vi,
            };
            assert!(dpc.write(0, 0, time, fetch, source, None));
            let bytes = 8 * list.len() as u32;
            assert!(dpc.write(4, bytes, time, fetch, source, None));
            dpc.next_due().unwrap() - time.ticks()
        };
        // Both draw 128 pixels on 128 lines.
        let triangle = [0x0880_0200_0200_0000, 0, 0, 128 << 48];
        let rectangle = [0xf620_0200_0000_0000, 0, 0, 0];
        let texture_rectangle = [0xe420_0200_0000_0000, 0, 0, 0];
        // The console's sky takes 1.052 times as long, other rows of v88
        // 1.10 to 1.14.
        let (sky, others) = (1.04..1.06, 1.10..1.14);
        for (draw, modes, expected) in [
            (triangle, 0xef10_0000_0000_0000, &sky),
            (triangle, 0xef00_0000_0000_0000, &others),
            (triangle, 0xef10_0000_0000_0010, &others),
            (triangle, 0xef10_0000_0000_0020, &others),
            (triangle, 0xef10_0000_0000_0030, &others),
            (rectangle, 0xef10_0000_0000_0000, &others),
            (texture_rectangle, 0xef10_0000_0000_0000, &others),
        ] {
            let ratio = end(draw, modes, Some(&vi)) as f64 / end(draw, modes, None) as f64;
            assert!(expected.contains(&ratio), "{draw:x?} {modes:x}: {ratio}");
        }
        // Wholly beside the scissor nothing is drawn, so nothing is lost.
        let hidden = [triangle[0], 0, 400 << 48, 528 << 48];
        let modes = 0xef00_0000_0000_0000;
        let alone = end(hidden, modes, None);
        assert!(alone > end([0x2700_0000_0000_0000; 4], modes, None));
        assert_eq!(end(hidden, modes, Some(&vi)), alone);
    }

    /// The service of one load command after its Set Texture Image, or `None`
    /// where it takes only its issue time.
    fn service(image: u64, load: u64) -> Option<u64> {
        let words = |command: u64| [(command >> 32) as u32, command as u32];
        let [image, load] = [words(image), words(load)];
        if load[0] >> 24 == 0x30 {
            palette_ticks(image[0], load)
        } else {
            upload_ticks(image[0], load, false)
        }
    }

    /// A list written with one CPU END at tick 0.
    fn submitted(words: &[u64]) -> Dpc {
        let mut dpc = Dpc {
            output: RdpOutput::Host,
            ..Dpc::default()
        };
        assert!(dpc.write(
            4,
            words.len() as u32 * 8,
            GuestTime::from_ticks(0),
            |address, _| Some(words[address as usize / 8].to_be_bytes()),
            Submitter::Cpu.into(),
            None
        ));
        dpc
    }

    const RGBA16: u64 = 0x3d10_0000_0000_0000;
    const RGBA32: u64 = 0x3d18_0000_0000_0000;
    const CI8: u64 = 0x3d48_0000_0000_0000;
    const I8: u64 = 0x3d88_0000_0000_0000;

    const fn tile(width: u64, rows: u64) -> u64 {
        0x3400_0000_0700_0000 | (width - 1) << 14 | (rows - 1) << 2
    }

    const fn block(texels: u64) -> u64 {
        0x3300_0000_0700_0000 | (texels - 1) << 12
    }

    #[test]
    fn advancing_past_syncfull_counts_the_delayed_tmem_window() {
        const SYNC: u64 = 0x2900_0000_0000_0000;
        let mut dp = submitted(&[SYNC, SYNC, RGBA16, block(64), SYNC]);
        assert_eq!(dp.contend(50, 16), 16);
        // Each SyncFull takes 120 ticks. The first settles 16 ticks of
        // traffic, so the upload starts at 256 + 8 and takes 112 ticks.
        // TMEM_BUSY spans [414, 465), or RCP clocks [276, 310).
        let mut split = dp.clone();
        for edge in [120, 136, 256] {
            assert_eq!(split.next_due(), Some(edge));
            split.advance(GuestTime::from_ticks(edge));
            assert_eq!(split.interrupt_pending(), edge != 120);
            split.clear_interrupt();
        }
        for state in [&mut split, &mut dp] {
            let now = GuestTime::from_ticks(456);
            state.advance(now);
            assert_ne!(state.read(0x0c, now).unwrap() & 0x10, 0);
            assert_eq!(state.read(0x1c, now), Some(28));
            assert_eq!(state.next_due(), Some(496));
            let end = GuestTime::from_ticks(465);
            state.advance(end);
            assert_eq!(state.read(0x0c, end).unwrap() & 0x10, 0);
            assert_eq!(state.read(0x1c, end), Some(34));
        }
    }

    const fn palette(first: u64, last: u64) -> u64 {
        0x3000_0000_0700_0000 | first << 46 | last << 14
    }

    #[test]
    fn loads_of_every_texel_size_match_the_n64research_cases() {
        // rdp_timing_005, eight cases of 390..401: RCP clocks of eight LoadSync and
        // load pairs. Every list has the same other work, so the smallest
        // LoadBlock (case 394, 841 clocks) stands for it.
        for (image, load, clocks) in [
            (RGBA16, tile(8, 8), 2_041),
            (RGBA16, tile(16, 16), 3_973),
            (RGBA16, tile(32, 32), 8_725),
            (RGBA16, tile(64, 32), 15_529),
            (RGBA32, tile(16, 16), 4_513),
            (RGBA32, tile(32, 16), 7_993),
            (CI8, tile(32, 32), 7_597),
            (CI8, tile(64, 64), 17_017),
        ] {
            let console = (clocks - 841) * 3 / 16;
            let model = service(image, load).unwrap() - service(RGBA16, block(64)).unwrap();
            assert!(
                model.abs_diff(console) * 100 <= console * 2,
                "{load:x}: {model} {console}"
            );
        }
        // v34b to v34d: the same bytes in the same rows take the same time.
        assert_eq!(service(I8, tile(64, 32)), service(RGBA16, tile(32, 32)));
        assert_eq!(service(CI8, tile(64, 32)), service(RGBA16, tile(32, 32)));
        for same in [(CI8, block(2_048)), (RGBA32, block(512))] {
            assert_eq!(service(same.0, same.1), service(RGBA16, block(1_024)));
        }
        // 128 doublewords. The model adds scanout time to 16-bit loads only.
        for (image, load, added) in [
            (RGBA16, tile(32, 16), 63),
            (RGBA32, tile(16, 16), 0),
            (CI8, tile(64, 16), 0),
        ] {
            let command = [(load >> 32) as u32, load as u32];
            let visible = upload_ticks((image >> 32) as u32, command, true);
            assert_eq!(visible, service(image, load).map(|ticks| ticks + added));
        }
        // 4-bit images and loads beyond TMEM keep their issue time.
        assert_eq!(service(0x3d40_0000_0000_0000, tile(32, 32)), None);
        assert_eq!(service(RGBA32, tile(64, 32)), None);
        assert_eq!(service(RGBA32, tile(32, 32)), Some(2_871));
    }

    #[test]
    fn palette_loads_match_two_console_studies() {
        // N64Research v34d: 159 and 418 RCP clocks for each LoadSync, Set
        // Texture Image, SetTile, LoadTLUT, PipeSync and SyncTile.
        for (entries, clocks) in [(16, 159), (256, 418)] {
            let model = 6 * COMMAND_TICKS
                + PIPE_SYNC_EXTRA
                + TILE_SYNC_EXTRA
                + service(RGBA16, palette(0, entries - 1)).unwrap();
            assert!((model - clocks * 3 / 2) < 8, "{entries}: {model}");
        }
        // rdp_timing_005 cases 402 and 403: 673 and 2,749 RCP clocks from END
        // to the end of eight LoadSync and LoadTLUT pairs and a SyncFull.
        for (entries, clocks) in [(16, 673), (256, 2_749)] {
            let load = service(RGBA16, palette(0, entries - 1)).unwrap();
            let model = 8 * (2 * COMMAND_TICKS + load) + COMMAND_TICKS + SYNC_DRAIN_TICKS;
            assert!(model.abs_diff(clocks * 3 / 2) <= 10, "{entries}: {model}");
        }
        // Accu64 #1119 and #1120: PipeSync, SetOtherModes, Set Texture Image, SetTile,
        // LoadTLUT of entries 52 to 84 in row 58, SyncFull. Raw MI.DP came
        // 158..203 and 151..184 Count after END on the two arms.
        let words = [
            0x2700_0000_0000_0000,
            0x2f00_0000_0000_0000,
            RGBA16,
            0x3500_0000_0100_0000,
            0x3000_0000_0100_0000 | 52 << 46 | 84 << 14 | 58 << 34 | 58 << 2,
            0x2900_0000_0000_0000,
        ];
        assert!(within(submitted(&words).next_due().unwrap(), [158, 184]));
    }

    #[test]
    fn a_tile_sync_takes_its_console_time_alone_and_after_a_load() {
        // rdp_timing_005 case 406: 8,448 RCP clocks for 256.
        let mut syncs = vec![0x2800_0000_0000_0000; 256];
        syncs.push(0x2900_0000_0000_0000);
        let alone = submitted(&syncs).next_due().unwrap()
            - submitted(&[0x2900_0000_0000_0000]).next_due().unwrap();
        let console = 8_448 * 3 / 2;
        assert!(alone.abs_diff(console) * 100 < console * 2, "{alone}");

        // N64Research v34b and v34d: 512 loads of a 32x32 RGBA16 tile, each
        // after LoadSync, Set Texture Image and SetTile, take 569,886 RCP
        // clocks with a SyncTile after every load and 554,202 without. That
        // is 46 ticks each, so the model is 9% long here.
        let list = |sync: Option<u64>| {
            let one = [0x2600_0000_0000_0000, RGBA16, 0x3510_1000_0700_0000];
            let one = one.into_iter().chain([tile(32, 32)]).chain(sync);
            let words: Vec<_> = std::iter::repeat_n(one, 512)
                .flatten()
                .chain([0x2900_0000_0000_0000])
                .collect();
            submitted(&words).next_due().unwrap()
        };
        let model = list(Some(0x2800_0000_0000_0000)) - list(None);
        let console = (569_886 - 554_202) * 3 / 2;
        assert!(
            model.abs_diff(console) * 100 < console * 10,
            "{model} {console}"
        );
    }

    #[test]
    fn only_16_bit_loads_set_tmem_busy() {
        let sync = 0x2900_0000_0000_0000;
        for (image, load, busy) in [
            (RGBA16, tile(32, 16), true),
            (CI8, tile(64, 16), false),
            (RGBA32, tile(16, 16), false),
            (RGBA16, palette(0, 255), false),
        ] {
            let dpc = submitted(&[image, load, sync]);
            let end = dpc.next_due().unwrap();
            assert_eq!((0..end).any(|tick| dpc.tmem_busy(tick)), busy, "{load:x}");
        }
    }

    #[test]
    fn unusual_palette_loads_keep_their_issue_time() {
        assert_eq!(service(RGBA16, palette(0, 255)), Some(77 + 416));
        assert_eq!(service(RGBA16, palette(0, 256)), None);
        // Reversed S loads nothing, and several rows hang the console.
        assert_eq!(service(RGBA16, palette(21, 13)), None);
        assert_eq!(service(RGBA16, palette(0, 15) | 4), None);
        assert_eq!(service(CI8, palette(0, 15)), None);
    }

    #[test]
    fn visible_uploads_follow_the_lbi1_and_lia1_brackets() {
        // Visible arms, Count after END: TMEM_BUSY clear, refill past
        // +240, terminal CURRENT and raw MI.DP. The model's intake and
        // NoOp tail take no contention, so some later edges read early
        // by the documented amounts (Count).
        let arms = [
            (
                0x3d10_0000,
                1_600,
                [
                    [1_171, 1_362],
                    [1_235, 1_345],
                    [1_444, 1_555],
                    [1_443, 1_548],
                ],
                [0, 0, 5, 0],
            ),
            (
                0x3d10_0000,
                1_024,
                [[738, 832], [850, 911], [964, 1_074], [1_061, 1_166]],
                [0, 21, 0, 4],
            ),
            (
                0x3d70_0000,
                512,
                [[418, 497], [468, 529], [579, 786], [675, 781]],
                [0, 15, 0, 0],
            ),
            (
                0x3d70_0000,
                1_024,
                [[771, 850], [826, 914], [965, 1_172], [1_061, 1_164]],
                [0, 0, 0, 4],
            ),
        ];
        for (image, texels, brackets, early) in arms {
            let closed = lbi1(image, texels, false);
            let visible = lbi1(image, texels, true);
            for edge in 0..4 {
                let [low, high] = brackets[edge];
                let tick = visible[edge];
                assert!(
                    within(tick, [low - early[edge], high])
                        && (early[edge] == 0 || !within(tick, [low, high])),
                    "{texels} edge {edge}: {tick}"
                );
                // The whole list moves by the upload's extension.
                let extension = 7 * (texels / 4 - 56) / 8;
                assert_eq!(
                    visible[edge] - closed[edge],
                    extension,
                    "{texels} edge {edge}"
                );
            }
        }
    }

    #[test]
    fn visible_scanout_adds_the_lbl1_and_lbc1_dpc_tmem_contrast() {
        // SetTextureImage, LoadSync and a width-one RGBA16 LoadBlock, NoOps
        // and a FullSync. Visible minus closed DPC_TMEM, RCP clocks: LBL1
        // +190..202 (3,200 bytes) and +106..118 (2,048), inside LBC1's
        // +178..206 and +92..138. LPO1's single 2,048-byte grade bands
        // are 800..860 closed and 900..1,024 visible.
        let settled = |texels: u64, scanout| {
            let vi = crate::vi::Vi::showing(0x3302, 0, 0, scanout);
            let mut words = [0u64; 128];
            words[..4].copy_from_slice(&[
                0x3d10_0000_0010_0000,
                0x3510_0000_0700_0000,
                0x2600_0000_0000_0000,
                0x3300_0000_0700_0000 | (texels - 1) << 12 | 0x103,
            ]);
            words[127] = 0x2900_0000_0000_0000;
            let mut dpc = Dpc {
                output: RdpOutput::Host,
                ..Dpc::default()
            };
            let fetch = |address: u32, _| Some(words[address as usize / 8].to_be_bytes());
            let time = GuestTime::from_ticks(0);
            assert!(dpc.write(
                0,
                0,
                time,
                fetch,
                Source {
                    submitter: Submitter::Cpu,
                    vi: Some(&vi)
                },
                None
            ));
            assert!(dpc.write(
                4,
                1024,
                time,
                fetch,
                Source {
                    submitter: Submitter::Cpu,
                    vi: Some(&vi)
                },
                None
            ));
            dpc.advance(GuestTime::from_ticks(10_000));
            dpc.tmem_counter(10_000)
        };
        for (texels, contrast) in [(1_600, 190..=202), (1_024, 106..=118)] {
            let added = settled(texels, true) - settled(texels, false);
            assert!(contrast.contains(&added), "{texels}: {added}");
        }
        assert!((800..=860).contains(&settled(1_024, false)));
        assert!((900..=1_024).contains(&settled(1_024, true)));
    }

    /// Accu64 8dd51ed7 width-one 4 KiB LoadBlock holdout (rdp-texture.md,
    /// ROM `baf677c9…`, `timed_list` in src/rdp_loadblock_4k.inc): 16
    /// LoadSync pairs, each followed by an RGBA16 LoadBlock or, in the
    /// NoOp arm, a NoOp. Aligned source, scanout closed (H_START zero).
    /// Returns terminal CURRENT and raw MI.DP in ticks after END, and the
    /// settled DPC_TMEM count.
    fn holdout(bytes: u64, dxt: u64, load: bool) -> [u64; 3] {
        let block = if load {
            0xf300_0000_0700_0000 | (bytes / 2 - 1) << 12 | dxt
        } else {
            0
        };
        let mut words = vec![
            0xe700_0000_0000_0000,
            0xfd10_0000_0002_8800,
            0xf510_0000_0700_0000,
        ];
        for _ in 0..16 {
            words.extend([0xe600_0000_0000_0000, block]);
        }
        words.extend([
            0xe600_0000_0000_0000,
            0xe700_0000_0000_0000,
            0xff10_001f_0010_0000,
            0xed00_0000_0008_0010,
            0xf510_0000_0008_0200 | (2_048 / dxt) << 41,
            0xf200_0000_0001_c004,
            0xef20_0000_0000_0000,
            0,
            0,
            0,
            0,
            0xe900_0000_0000_0000,
        ]);
        let end = 8 * words.len() as u32;
        let mut dpc = Dpc {
            output: RdpOutput::Host,
            ..Dpc::default()
        };
        let fetch = |address: u32, _| Some(words[address as usize / 8].to_be_bytes());
        let source = Source {
            submitter: Submitter::Cpu,
            vi: None,
        };
        let time = GuestTime::from_ticks(0);
        assert!(dpc.write(0, 0, time, fetch, source, None));
        assert!(dpc.write(4, end, time, fetch, source, None));
        let terminal = (0..100_000)
            .find(|&t| dpc.read(8, GuestTime::from_ticks(t)).unwrap() == end)
            .unwrap();
        let raw = dpc.next_due().unwrap();
        dpc.advance(GuestTime::from_ticks(100_000));
        [terminal, raw, u64::from(dpc.tmem_counter(100_000))]
    }

    #[test]
    fn the_4_kib_holdout_checks_upload_cost_and_records_refill_residuals() {
        // Console bands for the load arm, Count after END: terminal CURRENT
        // and raw MI.DP, then DPC_TMEM in RCP clocks. The raw-DP
        // load-minus-NoOp contrast is checked end to end by
        // tests/dp_registers.rs `texture_upload_cost_is_visible_at_raw_dp`.
        // Each arm also gives the model's DPC_TMEM shortfall and the Count
        // by which raw DP is early and CURRENT late (the residuals below).
        for (bytes, dxt, [current_band, raw_band], tmem, short, early, late) in [
            (
                2_048,
                256,
                [[4_668, 4_829], [10_887, 10_997]],
                [13_376, 13_460],
                32,
                168,
                3_836,
            ),
            (
                4_096,
                128,
                [[9_175, 9_408], [21_073, 21_430]],
                [26_902, 27_296],
                0,
                114,
                7_577,
            ),
        ] {
            let [current, raw, counted] = holdout(bytes, dxt, true);
            // DPC_TMEM matches at 4 KiB. The 2 KiB count reads 32 clocks
            // (0.24%) low.
            assert!(
                (tmem[0] - short..=tmem[1]).contains(&counted),
                "{bytes}: {counted}"
            );
            // A model invariant: LoadSync and NoOps open no TMEM window.
            assert_eq!(holdout(bytes, dxt, false)[2], 0);
            // Residual: raw DP is early by at least 168 (2 KiB) and 114
            // (4 KiB) Count, up to 278 and 471. This is consistent with the
            // unmodeled LoadSync service (SFR1's delay after LoadSync).
            assert!(
                (2 * early..2 * early + 100).contains(&(2 * raw_band[0] - raw)),
                "{bytes}: {raw}"
            );
            // Residual: the second fetch waits for the command holding the
            // last buffered doubleword, so CURRENT reaches END during the
            // 14th upload. The console reaches it during the eighth, at
            // least 3,836 (2 KiB) and 7,577 (4 KiB) Count earlier.
            assert!(
                (2 * late..2 * late + 100).contains(&(current - 2 * current_band[1])),
                "{bytes}: {current}"
            );
        }
    }
}
