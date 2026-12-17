// SPDX-License-Identifier: GPL-3.0-or-later

//! Incremental guest time to raw MI.DP: issue, PipeSync, fill rectangles,
//! ordinary 16-bit texture uploads and the SyncFull drain. Command fetch
//! and RDRAM publication still happen at the submitting write.
//! Keep this estimate separate from both host work and DPC_TMEM, which
//! measures a different interval on hardware.

use super::{
    Dpc, GuestTime, OutputStage, SYNC_FULL, accesses_rdram, fill, framed_headers, rcp_counter_clock,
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
/// ticks would. For unmodeled draws this is only a lower bound.
pub(super) const COMMAND_TICKS: u64 = 4;

/// N64Research ac4def44, rdp_timing_005 cases 405 and 418. For both
/// RDRAM and XBUS, 256 PipeSyncs add 12,800 RCP clocks to BUFBUSY over
/// the empty list. At 3:2 that is 75 CPU clocks each, including issue.
const PIPE_SYNC_EXTRA: u64 = 75 - COMMAND_TICKS;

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
/// separate row transfers need. Assume aligned rows and no contention.
fn upload_ticks(image: u32, [high, low]: [u32; 2]) -> Option<u64> {
    if image >> 19 & 3 != 2 {
        return None;
    }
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
    let row_words = width.div_ceil(4);
    let words = row_words * rows;
    if words > super::RDP_TMEM_BYTES as u32 / 8 {
        return None;
    }
    let extra_blocks = row_words.div_ceil(8) * rows - words.div_ceil(8);
    Some(u64::from(
        32 + 5 * words + 9 * (rows - 1) + 27 * extra_blocks,
    ))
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
    /// When each framed command starts, in order.
    pub(super) starts: Vec<u64>,
    /// TMEM_BUSY for each modeled upload, in order.
    pub(super) uploads: Vec<super::tmem::Busy>,
}

impl Dpc {
    pub(super) fn plan(&self, data: &[[u8; 8]], time: GuestTime) -> Option<Transfer> {
        let mut plan = Transfer {
            through: self.load_through,
            ..Transfer::default()
        };
        if data.is_empty() {
            return Some(plan);
        }
        let mut image = self.state.register(0x3d).map_or(0, |header| header[0]);
        let mut color = self.state.register(0x3f).unwrap_or_default();
        let mut modes = self.state.register(0x2f).unwrap_or_default();
        let mut scissor = self.state.register(0x2d).unwrap_or_default();
        for header in framed_headers(&self.partial, data) {
            let opcode = header[0] >> 24 & 63;
            plan.rdram_access |= accesses_rdram(opcode);
            // Each command waits for the work before it, then takes its own
            // issue cost and any additional service.
            plan.through = plan.through.max(time.ticks());
            plan.starts.push(plan.through);
            plan.through = plan.through.checked_add(COMMAND_TICKS)?;
            plan.cmd_through = plan.through;
            match opcode {
                0x27 => plan.through = plan.through.checked_add(PIPE_SYNC_EXTRA)?,
                0x2d => scissor = header,
                0x2f => modes = header,
                0x36 => {
                    let cost = fill::extra_ticks(header, color, modes, scissor);
                    plan.through = plan.through.checked_add(cost)?;
                }
                0x3f => color = header,
                0x3d => image = header[0],
                0x33 | 0x34 => {
                    if let Some(cost) = upload_ticks(image, header) {
                        let start = plan.through;
                        plan.through = plan.through.checked_add(cost)?;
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
    pub(crate) fn next_due(&self) -> Option<u64> {
        self.syncs.front().copied()
    }

    /// Outstanding work that still delays later commands at `now`. An end at
    /// or before `now` no longer matters, whenever `advance` clears it.
    pub(super) fn work_through(&self, now: u64) -> Option<u64> {
        (self.load_through > now).then_some(self.load_through)
    }

    pub(crate) fn valid_completion(&self, now: u64) -> bool {
        if !self.valid_intakes(now) || !self.valid_tmem() || !self.valid_cmd() {
            return false;
        }
        let Some(&first) = self.syncs.front() else {
            // Work still running past its last SyncFull keeps the pipe open.
            return self.load_through <= now || self.pipe_open;
        };
        // A CPU store held for publication still owes its device tick.
        let tail_owed = matches!(
            self.stage,
            OutputStage::Pending { tail_owed: true } | OutputStage::Applied
        );
        first != 0
            && (first > now || (first == now && tail_owed))
            && self.syncs.len() <= MAX_PENDING_SYNCS
            && self.syncs.iter().is_sorted_by(|a, b| a < b)
            && self
                .syncs
                .back()
                .is_some_and(|&last| last <= self.load_through)
            && (self.pipe_open || self.syncs.back() == Some(&self.load_through))
    }

    pub(crate) fn advance(&mut self, time: GuestTime) {
        self.retire_intakes(time.ticks());
        self.retire_tmem(time.ticks());
        self.retire_cmd(time.ticks());
        if self.load_through == 0 {
            return;
        }
        while let Some(&due) = self.syncs.front() {
            if due > time.ticks() {
                return;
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
        if time.ticks() >= self.load_through {
            self.load_through = 0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dp::{RdpOutput, Submitter};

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
                Submitter::Cpu,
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
        assert!(dpc.plan(&[image, block], now).is_some()); // no new edge
        assert!(dpc.plan(&[sync], now).is_none());
        dpc.advance(GuestTime::from_ticks(1));
        let plan = dpc.plan(&[image, block, sync], GuestTime::from_ticks(1));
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
}
