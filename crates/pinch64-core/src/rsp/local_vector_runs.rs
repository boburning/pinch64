// SPDX-License-Identifier: GPL-3.0-or-later

use super::Rsp;
use crate::rsp_pipeline::vector_compute;

fn sequential_pc(pc: u16) -> u16 {
    pc.wrapping_add(4) & Rsp::PC_MASK
}

impl Rsp {
    /// Return the number of successful issues and the next live word for the
    /// raw driver, or `None` when every due clock fits inside the vector run.
    /// Each word waits for the vector registers it reads. The run leaves a
    /// word that would pair with a following scalar word to the raw driver.
    pub(super) fn try_local_vector_run(
        &mut self,
        first: u32,
        next: &mut u64,
        step: &mut u64,
        limit: u64,
    ) -> (u64, Option<u32>) {
        let second_pc = sequential_pc(self.pc);
        let second = self.memory.instruction(second_pc);
        if !vector_compute(second) {
            return (0, Some(first));
        }
        let third = self.memory.instruction(sequential_pc(second_pc));
        if !vector_compute(third) {
            return (0, Some(first));
        }

        let available = super::clocks_until(limit, *next, *step);
        let mut clocks = 0;
        let mut issued = 0;
        let mut word = first;
        let fallback = loop {
            if clocks == available {
                break None;
            }
            let following = self.memory.instruction(sequential_pc(self.pc));
            if !vector_compute(word)
                || (!vector_compute(following)
                    && self.pipeline.pair(word, self.pc, Some(following)).is_some())
            {
                break Some(word);
            }
            // Keep the advanced history only if this issue fits and succeeds.
            let mut issued_pipeline = self.pipeline;
            let cost = issued_pipeline.issue_vector(word);
            if clocks + cost > available || !self.vector.execute(word) {
                // A refused vector word has made no changes. Leave its
                // clocks and the canonical refusal/retry to the raw driver.
                break Some(word);
            }
            self.pipeline = issued_pipeline;
            clocks += cost;
            issued += 1;
            self.pc = sequential_pc(self.pc);
            word = following;
        };
        super::advance_clocks(next, step, clocks);
        (issued, fallback)
    }
}

#[cfg(test)]
mod tests;
