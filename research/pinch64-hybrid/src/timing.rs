// SPDX-License-Identifier: GPL-3.0-or-later

//! Time for interpreted bursts under the C2 research contract. The machine
//! supplies its next edge and applies the returned whole CPU ticks. There is
//! no host time here and no device or interrupt is serviced by a burst.

use crate::{Burst, Exit, Interpreter, Report, rsp};

/// Costs in the two interpreters. A fill costs the stated number of CPU
/// instructions, with the same multiplier as retirements and stalls.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Timing {
    pub slice: u32,
    pub cpu_quarter_ticks: u32,
    pub fill_instructions: u32,
    pub data_fill_instructions: u32,
    pub rsp_half_ticks: u32,
}

impl Default for Timing {
    fn default() -> Self {
        Self {
            slice: 3072,
            cpu_quarter_ticks: 4,
            fill_instructions: 44,
            data_fill_instructions: 44,
            rsp_half_ticks: 3,
        }
    }
}

/// One machine's progress between synchronization points. Start with both
/// processors at the same whole tick. Keep this state across host requests.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Clock {
    timing: Timing,
    remaining: u32,
    quarters: u32,
    due: u64,
}

#[derive(Debug, Eq, PartialEq)]
pub struct CpuRun {
    /// Whole CPU ticks to advance, even on a short run or overshoot.
    pub ticks: u64,
    pub report: Report,
}

#[derive(Debug, Eq, PartialEq)]
pub struct RspRun {
    /// A short count leaves the next word and its cost for the caller.
    pub offered: u32,
    pub retired: u32,
}

impl Clock {
    /// Reject costs outside the research contract before executing a word.
    pub fn new(timing: Timing) -> Option<Self> {
        if timing.slice == 0
            || !(4..=65536).contains(&timing.cpu_quarter_ticks)
            || timing.fill_instructions > 65536
            || timing.data_fill_instructions > 65536
            || timing.rsp_half_ticks == 0
        {
            return None;
        }
        Some(Self {
            timing,
            remaining: 0,
            quarters: 0,
            due: 0,
        })
    }

    /// Start after servicing due events. A host request must not reset a
    /// partial slice or drop work still owed to the RSP.
    #[must_use]
    pub fn begin_slice(&mut self, ticks_to_edge: u64) -> bool {
        if ticks_to_edge == 0
            || self.remaining != 0
            || self.due >= u64::from(self.timing.rsp_half_ticks)
        {
            return false;
        }
        self.remaining = ticks_to_edge.min(u64::from(self.timing.slice)) as u32;
        true
    }

    pub fn remaining_ticks(&self) -> u32 {
        self.remaining
    }

    /// End early for a reference action. Neither fractional time nor RSP
    /// work already owed belongs to the unused part of the slice.
    pub fn end_slice(&mut self) {
        self.remaining = 0;
    }

    /// Time already charged to the CPU short of the next whole tick.
    pub fn cpu_quarters(&self) -> u32 {
        self.quarters
    }

    /// Half ticks since the RSP's last retirement or halt, including any
    /// fraction of a word that did not fit at the last synchronization.
    pub fn rsp_due(&self) -> u64 {
        self.due
    }

    /// Set the burst's budget, fill costs and mode, and run it once. A
    /// one-unit request is still a normal burst with interlocks and slots.
    /// A zero request or exhausted slice leaves the entire view untouched.
    /// Only retirements count against the caller's instruction request.
    pub fn run_cpu(
        &mut self,
        cpu: &mut Interpreter,
        burst: &mut Burst<'_>,
        request: u64,
    ) -> Option<CpuRun> {
        if request == 0 || self.remaining == 0 {
            return None;
        }
        let rate = u64::from(self.timing.cpu_quarter_ticks);
        let left = 4 * u64::from(self.remaining) - u64::from(self.quarters);
        // At least four quarters per unit, so the ceiling fits u32.
        burst.budget = request.min(left.div_ceil(rate)) as u32;
        burst.fill_cost = self.timing.fill_instructions;
        burst.data_fill_cost = self.timing.data_fill_instructions;
        burst.single = false;
        let report = cpu.run(burst);
        // A last instruction can pay for its slot, fills and stalls even
        // when it starts with just one unit. Keep the signed balance.
        let spent = u64::try_from(i64::from(burst.budget) - report.left).expect("elapsed units");
        let elapsed = u64::from(self.quarters) + spent * rate;
        let ticks = elapsed / 4;
        self.quarters = (elapsed % 4) as u32;
        self.remaining = u64::from(self.remaining).saturating_sub(ticks) as u32;
        if matches!(report.exit, Exit::Publish { .. }) && burst.slot.is_some() {
            // Without deferral this slot would have run with the branch.
            // Leave it one last opportunity before the slice can end.
            self.remaining = self.remaining.max(1);
        }
        // A slice starts with less than one word owed. Even a u32::MAX
        // slice plus the last pair's fills and stalls at the highest rate
        // fits in u64 half ticks.
        self.due += ticks * 2;
        Some(CpuRun { ticks, report })
    }

    /// Synchronize when the caller requests it. A refused word stays due.
    /// If the word count did not fit in one call, run again before advancing
    /// devices. Do not count a refused word as a halt.
    pub fn run_rsp(&mut self, burst: &mut rsp::Burst<'_>) -> Result<RspRun, rsp::Error> {
        let cost = u64::from(self.timing.rsp_half_ticks);
        let offered = (self.due / cost).min(u64::from(u32::MAX)) as u32;
        let retired = if offered == 0 { 0 } else { burst.run(offered)? };
        self.due -= u64::from(retired) * cost;
        Ok(RspRun { offered, retired })
    }

    /// A halted RSP reaches the CPU's time without banking credit for
    /// execution after it restarts.
    pub fn halt_rsp(&mut self) {
        self.due = 0;
    }
}
