// SPDX-License-Identifier: GPL-3.0-or-later

//! Incremental guest time to raw MI.DP for ordinary 16-bit texture uploads.
//! Command fetch and RDRAM publication still happen at the submitting write.
//! Keep this estimate separate from both host work and DPC_TMEM, which
//! measures a different interval on hardware.

use super::{
    Dpc, GuestTime, OutputStage, SYNC_FULL, accesses_rdram, framed_headers, rcp_counter_clock,
};

// Host budget in distinct future edges. Even a full 24-bit address
// space of alternating 8-byte uploads and SyncFulls fits from empty.
// Draining the host capture does not discard any outstanding event.
const MAX_PENDING_SYNCS: usize = (1 << 24) / 16;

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
    pub(super) interrupt: bool,
    pub(super) through: u64,
    pub(super) syncs: Vec<u64>,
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
        let mut last = self.syncs.back().copied();
        for header in framed_headers(&self.partial, data) {
            let opcode = header[0] >> 24 & 63;
            plan.rdram_access |= accesses_rdram(opcode);
            match opcode {
                0x3d => image = header[0],
                0x33 | 0x34 => {
                    if let Some(cost) = upload_ticks(image, header) {
                        plan.through = plan.through.max(time.ticks()).checked_add(cost)?;
                    }
                }
                SYNC_FULL if plan.through == 0 => plan.interrupt = true,
                SYNC_FULL if last != Some(plan.through) => {
                    if self.syncs.len() + plan.syncs.len() >= MAX_PENDING_SYNCS {
                        return None;
                    }
                    plan.syncs.push(plan.through);
                    last = Some(plan.through);
                }
                _ => {}
            }
        }
        Some(plan)
    }

    pub(crate) fn next_due(&self) -> Option<u64> {
        self.syncs
            .front()
            .copied()
            .or_else(|| (self.load_through != 0).then_some(self.load_through))
    }

    pub(crate) fn valid_completion(&self, now: u64) -> bool {
        if self.load_through == 0 {
            return self.syncs.is_empty();
        }
        // A CPU store held for publication still owes its device tick.
        let first = self.next_due().expect("outstanding load");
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
                .is_none_or(|&last| last <= self.load_through)
            && (self.pipe_open || self.syncs.back() == Some(&self.load_through))
    }

    pub(crate) fn advance(&mut self, time: GuestTime) {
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
        assert!(!write(&mut dpc, u64::MAX - 1));
        assert!(!dpc.interrupt_pending());
        assert_eq!(dpc.next_due(), None);
        assert!(!dpc.pipe_busy());
        assert!(!dpc.output_pending());
        assert_eq!(dpc.cursor.current, 0);
        assert!(dpc.take_capture().commands.is_empty());
        assert!(write(&mut dpc, 0));
        assert!(dpc.interrupt_pending());
        dpc.clear_interrupt();
        dpc.advance(GuestTime::from_ticks(112));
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
    fn pending_edges_must_fit_and_be_strictly_ordered_inside_the_upload_interval() {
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
        assert!(dpc.plan(&[sync], now).is_some()); // same edge
        assert!(dpc.plan(&[image, block, sync], now).is_none());
        dpc.advance(GuestTime::from_ticks(1));
        assert!(
            dpc.plan(&[image, block, sync], GuestTime::from_ticks(1))
                .is_some()
        );
    }
}
