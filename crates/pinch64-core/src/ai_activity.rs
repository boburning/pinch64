// SPDX-License-Identifier: GPL-3.0-or-later

use crate::{Machine, PhysicalAddress, m1::Ai, ri::RdramMap};
use std::collections::VecDeque;

/// Host observations of cartridge AI. A frame is silent only if both
/// channels are zero. Transitions compare backing RDRAM at AI_LEN with
/// the actual sample, before the host capture limit or any resampling.
/// The separate sp_* counters compare each submitted word with the last
/// SP DMA write to that backing word since its previous submission or
/// observer reset. Other writers may have intervened.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, serde::Serialize)]
pub struct AiActivity {
    pub sp_silent_to_silent: u64,
    pub sp_nonzero_to_silent: u64,
    pub sp_silent_to_nonzero: u64,
    pub sp_nonzero_to_nonzero: u64,
    pub submitted_buffers: u64,
    pub submitted_frames: u64,
    pub silent_to_silent: u64,
    pub silent_to_nonzero: u64,
    pub nonzero_to_silent: u64,
    pub nonzero_to_nonzero: u64,
    pub unpaired_silent: u64,
    pub unpaired_nonzero: u64,
}

#[derive(Default)]
pub(crate) struct AiObserver {
    counts: AiActivity,
    // Most recent SP write since each backing word was last submitted.
    sp: Vec<Option<bool>>,
    // One marker per outstanding stereo frame, bounded by both FIFO slots.
    // Empty entries do not consume samples. No audio payload is retained.
    pending: VecDeque<Option<bool>>,
}

impl AiObserver {
    pub(crate) fn sp_write(&mut self, offset: usize, ram: &[u8]) {
        // Allocate only on the first observed beat. A restore can change
        // the installed RAM size and invalidates every old observation.
        if self.sp.is_empty() {
            self.sp.resize(ram.len() / 4, None);
        }
        for pos in [offset, offset + 4] {
            self.sp[pos / 4] = Some(ram[pos..pos + 4] != [0; 4]);
        }
    }

    pub(crate) fn rebase(&mut self, ai: Option<&Ai>) {
        self.sp.clear();
        self.pending.clear();
        if let Some(ai) = ai {
            let bytes: u64 = ai.rdram_spans().into_iter().flatten().map(|s| s.1).sum();
            self.pending.resize((bytes / 4) as usize, None);
        }
    }

    pub(crate) fn submitted(&mut self, ai: &Ai, layout: RdramMap, ram: &[u8]) {
        let [active, queued] = ai.rdram_spans();
        let (start, bytes, _) = queued.or(active).expect("accepted AI buffer");
        self.counts.submitted_buffers += 1;
        self.counts.submitted_frames += bytes / 4;
        // The device has already applied its delayed carry and the CPU
        // write has passed normal RDP publication checks. Observe backing
        // bytes without a second bus access, cache fill or timing charge.
        for offset in (0..bytes as u32).step_by(4) {
            let word = layout.range(PhysicalAddress(start + offset), 4);
            let submitted = word.map(|range| {
                let nonzero = ram[range.clone()] != [0; 4];
                if let Some(written) = self.sp.get_mut(range.start / 4).and_then(Option::take) {
                    let counter = match (written, nonzero) {
                        (false, false) => &mut self.counts.sp_silent_to_silent,
                        (false, true) => &mut self.counts.sp_silent_to_nonzero,
                        (true, false) => &mut self.counts.sp_nonzero_to_silent,
                        (true, true) => &mut self.counts.sp_nonzero_to_nonzero,
                    };
                    *counter += 1;
                }
                nonzero
            });
            self.pending.push_back(submitted);
        }
    }

    pub(crate) fn sampled(&mut self, nonzero: bool) {
        let c = &mut self.counts;
        let count = match (self.pending.pop_front().flatten(), nonzero) {
            (Some(false), false) => &mut c.silent_to_silent,
            (Some(false), true) => &mut c.silent_to_nonzero,
            (Some(true), false) => &mut c.nonzero_to_silent,
            (Some(true), true) => &mut c.nonzero_to_nonzero,
            (None, false) => &mut c.unpaired_silent,
            (None, true) => &mut c.unpaired_nonzero,
        };
        *count += 1;
    }
}

impl Machine {
    /// Begin observing this machine's cartridge audio. Frames already
    /// pending at enable or restore are unpaired. Restore retains counts.
    pub fn enable_ai_activity(&mut self) {
        if self.ai_observer.is_none() && self.cartridge_ai.is_some() {
            let mut observer = Box::<AiObserver>::default();
            observer.rebase(self.cartridge_ai.as_ref());
            self.ai_observer = Some(observer);
        }
    }

    /// Drain counters without losing pending frame observations.
    pub fn take_ai_activity(&mut self) -> Option<AiActivity> {
        Some(std::mem::take(&mut self.ai_observer.as_mut()?.counts))
    }
}
