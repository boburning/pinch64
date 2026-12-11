// SPDX-License-Identifier: GPL-3.0-or-later

use super::Rsp;

pub(super) fn vector_compute(word: u32) -> bool {
    // COP2 with the vector-compute bit set has empty scalar pipeline operands.
    word >> 25 == 0x25
}

fn sequential_pc(pc: u16) -> u16 {
    pc.wrapping_add(4) & Rsp::PC_MASK
}

impl Rsp {
    /// Read candidate words from live IMEM. Return the next word for the
    /// raw driver, or `None` when every due clock fits inside the vector run.
    pub(super) fn try_local_vector_run(
        &mut self,
        first: u32,
        next: &mut u64,
        step: &mut u64,
        limit: u64,
    ) -> Option<u32> {
        let second_pc = sequential_pc(self.pc);
        let second = self.memory.instruction(second_pc);
        if !vector_compute(second) {
            return Some(first);
        }
        let third = self.memory.instruction(sequential_pc(second_pc));
        if !vector_compute(third) {
            return Some(first);
        }

        // The following clock is 1 or 2 CPU ticks away. After each pair
        // the same phase repeats 3 CPU ticks later.
        let remaining = limit - *next;
        let available = 2 * (remaining / 3) + 1 + u64::from(remaining % 3 >= *step);
        let mut issued = 0;
        let mut pc = self.pc;
        let mut fallback = None;
        for word in [first, second, third] {
            if !self.vector.execute(word) {
                fallback = Some(word);
                break;
            }
            issued += 1;
            pc = sequential_pc(pc);
        }
        if fallback.is_none() {
            while issued < available {
                let word = self.memory.instruction(pc);
                if !vector_compute(word) || !self.vector.execute(word) {
                    fallback = Some(word);
                    break;
                }
                issued += 1;
                pc = sequential_pc(pc);
            }
        }

        // A refused vector word has made no changes. Leave its clock and
        // the canonical refusal/retry to the raw driver.
        self.pipeline.commit_empty_issues(issued);
        self.pc = pc;
        *next += 3 * (issued / 2);
        if issued % 2 != 0 {
            *next += *step;
            *step = 3 - *step;
        }
        fallback
    }
}

#[cfg(test)]
mod tests;
