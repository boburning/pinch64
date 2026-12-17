// SPDX-License-Identifier: GPL-3.0-or-later

//! RSP issue timing under the CPU-retirement clock.
//!
//! The model follows the pinned ares RSP pipeline
//! (`ares/n64/rsp/rsp.hpp`, `canDualIssue` and `Pipeline`, `rsp.cpp`
//! `instruction` and `instructionBranchEpilogue`, and the operand table in
//! `decoder.cpp` at 99a40a48677075c4b6b120ef69c656fe48fbed98). Accu64 RVI1
//! console captures confirm its dual-issue and vector-dependency clocks.
//!
//! - One scalar-unit (SU) and one vector-unit (VU) instruction issue in
//!   the same clock when the second neither reads nor writes a vector
//!   register or vector control register that the first writes. A branch
//!   or BREAK never starts a pair, the next issue after one is alone, and
//!   so is the first instruction at an odd-word target after a taken
//!   delay slot.
//! - A scalar load, MFC0, MFC2 or CFC2 result reaches a dependent
//!   instruction two cycles late when that instruction follows it
//!   directly, and one cycle late with one instruction between them.
//!   ALU results and links bypass.
//! - A vector register written by an issue is read three, two or one
//!   cycles late by the next three issues.
//! - A store, a vector store or a COP0/COP2 move waits while the issue
//!   two stages back was a load or a COP0/COP2 move.
//! - The instruction in a taken branch's delay slot is followed by one
//!   idle cycle.
//!
//! These waits apply in that order to a whole issue, before it executes.

pub(crate) fn vector_compute(word: u32) -> bool {
    // COP2 with the vector-compute bit set has empty scalar pipeline operands.
    word >> 25 == 0x25
}

/// The pipeline-relevant fields of one instruction word.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
struct Operands {
    /// GPRs the instruction reads, as a bit mask.
    reads: u32,
    /// What this issue leaves in the scalar pipeline.
    stage: Stage,
    store: bool,
    branch: bool,
    /// A VU instruction rather than an SU one.
    vector: bool,
    /// MTC2, LTV and VNOP, whose false conflicts differ.
    nop_group: bool,
    vector_reads: u32,
    vector_writes: u32,
    /// VCO, VCC and VCE as bits 0, 1 and 2. CFC2 and CTC2 use the low
    /// two bits of RD, so bit 3 is possible.
    control_reads: u8,
    control_writes: u8,
    /// Register fields that the dual-issue check misreads as uses.
    fake_reads: u32,
}

impl Operands {
    fn decode(word: u32) -> Self {
        let rs = (word >> 21) & 31;
        let rt = (word >> 16) & 31;
        let rd = (word >> 11) & 31;
        let none = Self::default();
        let reads = |reads| Self { reads, ..none };
        let branch = |reads| Self {
            reads,
            branch: true,
            ..none
        };
        match word >> 26 {
            0 => match word & 63 {
                0x00 | 0x02 | 0x03 => reads(1 << rt),
                0x08 | 0x09 => branch(1 << rs),
                0x0d => branch(0),
                _ => reads(1 << rs | 1 << rt),
            },
            1 | 6 | 7 => branch(1 << rs),
            2 | 3 => branch(0),
            4 | 5 => branch(1 << rs | 1 << rt),
            8..=0x0e => reads(1 << rs),
            0x10 => match rs {
                0 => Self::moves(0, rt),
                4 => Self::moves(1 << rt, 0),
                _ => none,
            },
            0x12 if vector_compute(word) => Self::compute(word),
            0x12 => {
                let control = 1 << (rd & 3);
                match rs {
                    0 => Self {
                        vector_reads: 1 << rd,
                        ..Self::moves(0, rt)
                    },
                    2 => Self {
                        control_reads: control,
                        ..Self::moves(0, rt)
                    },
                    4 => Self {
                        vector_writes: 1 << rd,
                        nop_group: true,
                        ..Self::moves(1 << rt, 0)
                    },
                    6 => Self {
                        control_writes: control,
                        ..Self::moves(1 << rt, 0)
                    },
                    _ => none,
                }
            }
            0x20 | 0x21 | 0x23..=0x25 | 0x27 => Self {
                reads: 1 << rs,
                stage: Stage::load_to(rt as u8),
                ..none
            },
            0x28 | 0x29 | 0x2b => Self {
                reads: 1 << rs | 1 << rt,
                store: true,
                ..none
            },
            // LWV (0x0a) is absent from the table and retires as a no-op.
            0x32 if rd <= 0x0b && rd != 0x0a => Self {
                reads: 1 << rs,
                stage: Stage::load_to(0),
                vector_writes: if rd == 0x0b {
                    0xff << (rt & !7)
                } else {
                    1 << rt
                },
                nop_group: rd == 0x0b,
                ..none
            },
            0x3a if rd <= 0x0b => Self {
                reads: 1 << rs,
                store: true,
                vector_reads: if rd == 0x0b {
                    0xff << (rt & !7)
                } else {
                    1 << rt
                },
                ..none
            },
            _ => none,
        }
    }

    /// MFC0, MTC0 and the COP2 moves: a load and a store for the pipeline.
    fn moves(reads: u32, destination: u32) -> Self {
        Self {
            reads,
            stage: Stage::load_to(destination as u8),
            store: true,
            ..Self::default()
        }
    }

    fn compute(word: u32) -> Self {
        const VCO: u8 = 1;
        const VCC: u8 = 2;
        const VCE: u8 = 4;
        let vd = 1 << ((word >> 6) & 31);
        let vs = 1 << ((word >> 11) & 31);
        let vt = 1 << ((word >> 16) & 31);
        let vector = Self {
            vector: true,
            ..Self::default()
        };
        let binary = Self {
            vector_reads: vs | vt,
            vector_writes: vd,
            ..vector
        };
        let with_control = |control| Self {
            control_reads: control,
            control_writes: control,
            ..binary
        };
        let single = |fake_reads| Self {
            vector_reads: vt,
            vector_writes: vd,
            fake_reads,
            ..vector
        };
        match word & 63 {
            0x00..=0x01 | 0x03..=0x09 | 0x0c..=0x0f | 0x28..=0x2d => binary,
            0x02 | 0x0a => single(0),
            0x0b | 0x1d => Self {
                vector_writes: vd,
                ..vector
            },
            0x10 | 0x11 | 0x13..=0x15 => with_control(VCO),
            0x20..=0x23 | 0x27 => with_control(VCO | VCC),
            0x24..=0x26 => with_control(VCO | VCC | VCE),
            0x30..=0x36 => single(vs),
            0x37 => Self {
                fake_reads: vd,
                nop_group: true,
                ..vector
            },
            _ => vector,
        }
    }

    /// Decode a potential partner only when it can use the other unit.
    fn decode_partner(&self, word: u32) -> Option<Self> {
        if self.branch || self.vector == vector_compute(word) {
            return None;
        }
        let second = Self::decode(word);
        let written = self.vector_writes;
        (written & (second.vector_reads | second.vector_writes) == 0
            && self.control_writes & (second.control_reads | second.control_writes) == 0
            && !((self.nop_group || !second.nop_group) && written & second.fake_reads != 0))
            .then_some(second)
    }

    /// The operands a pair waits on. Only the SU half has scalar operands.
    fn join(self, second: Self) -> Self {
        let scalar = if self.vector { second } else { self };
        Self {
            vector_reads: self.vector_reads | second.vector_reads,
            ..scalar
        }
    }
}

/// What one issue leaves for later readers: a load flag and at most one
/// late GPR, since only the SU half of a pair loads. A zero destination
/// retains just the load. Bit 5 marks a load even if the five-bit GPR
/// number is zero.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
struct Stage(u8);

impl Stage {
    fn load_to(register: u8) -> Self {
        Self(32 | register)
    }

    fn load(self) -> bool {
        self.0 != 0
    }

    fn destination(self) -> u8 {
        self.0 & 31
    }

    fn late_writes(self) -> u32 {
        (1 << self.destination()) & !1
    }
}

/// One issue, or an idle cycle: its scalar stage and the vector
/// registers it writes.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
struct Issue {
    scalar: Stage,
    vector: u32,
}

/// Effects held across one instruction. On refusal the wait stays paid
/// and these proposed changes are discarded. The full history stays in
/// the pipeline until the instruction succeeds.
pub(crate) struct PendingIssue {
    vector: u32,
    scalar: Stage,
    /// Issue plus preceding waits, or zero to finish an existing pair.
    advance: u8,
    paired: bool,
    branch: bool,
}

/// Recent issue history and the state of the next issue.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
pub(crate) struct Pipeline {
    previous: [Issue; 3],
    /// Idle clocks owed before the next issue. At most two remain after
    /// the first clock of a wait, and a taken slot owes one.
    idle: u8,
    /// The next issue's wait has started, so it issues when no idle
    /// clock remains. Its history still has to advance through the wait.
    paid: bool,
    /// The second word of a pair, whose clock and history are already
    /// committed, issues next in the same clock.
    second: bool,
    /// The last issue was a taken branch's delay slot.
    after_taken: bool,
    /// The last issue held a branch, jump or BREAK, so the next issues
    /// alone. Only a later issue clears it, not a halt or a new PC.
    after_branch: bool,
}

/// Complete pipeline state for entry and exit comparisons in the local
/// block cache. Expand it only when leaving a chain of ready blocks.
#[cfg(feature = "native-rsp")]
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub(crate) struct PipelineKey([u32; 4]);

#[cfg(feature = "native-rsp")]
impl PipelineKey {
    pub(crate) fn pipeline(self) -> Pipeline {
        let [scalar, first, second, third] = self.0;
        let [flags, a, b, c] = scalar.to_ne_bytes();
        let issue = |scalar, vector| Issue {
            scalar: Stage(scalar),
            vector,
        };
        Pipeline {
            previous: [issue(a, first), issue(b, second), issue(c, third)],
            idle: flags & 3,
            paid: flags & 4 != 0,
            second: flags & 8 != 0,
            after_taken: flags & 16 != 0,
            after_branch: flags & 32 != 0,
        }
    }
}

impl Pipeline {
    #[cfg(feature = "native-rsp")]
    pub(crate) fn key(&self) -> PipelineKey {
        let Self {
            previous: [first, second_issue, third],
            idle,
            paid,
            second,
            after_taken,
            after_branch,
        } = *self;
        debug_assert!(idle <= 2);
        let flags = idle
            | u8::from(paid) << 2
            | u8::from(second) << 3
            | u8::from(after_taken) << 4
            | u8::from(after_branch) << 5;
        let scalar =
            u32::from_ne_bytes([flags, first.scalar.0, second_issue.scalar.0, third.scalar.0]);
        PipelineKey([scalar, first.vector, second_issue.vector, third.vector])
    }

    /// The newest matching write determines the wait in each unit.
    fn wait(previous: &[Issue; 3], operands: &Operands) -> u8 {
        let scalar = if operands.reads & previous[0].scalar.late_writes() != 0 {
            2
        } else {
            u8::from(operands.reads & previous[1].scalar.late_writes() != 0)
        };
        let vector = if operands.vector_reads == 0 {
            0
        } else if operands.vector_reads & previous[0].vector != 0 {
            3
        } else if operands.vector_reads & previous[1].vector != 0 {
            2
        } else {
            u8::from(operands.vector_reads & previous[2].vector != 0)
        };
        // A scalar wait has already aged all vector results by that
        // many clocks. A store checks the second stage only afterwards.
        let mut cycles = scalar.max(vector);
        if operands.store {
            if cycles == 0 && previous[1].scalar.load() {
                cycles = 1;
            }
            if cycles == 1 && previous[0].scalar.load() {
                cycles = 2;
            }
        }
        cycles
    }

    /// Advance by one issue plus any interlock clocks before it.
    fn push(&mut self, issue: Issue, clocks: u8) {
        debug_assert!((1..=4).contains(&clocks));
        let idle = Issue::default();
        self.previous = match clocks {
            1 => [issue, self.previous[0], self.previous[1]],
            2 => [issue, idle, self.previous[0]],
            _ => [issue, idle, idle],
        };
    }

    /// The word that would issue with `word` at `pc`, given the word
    /// after it if it may pair.
    pub(crate) fn pair(&self, word: u32, pc: u16, next: Option<u32>) -> Option<u32> {
        let next = next?;
        self.partner(&Operands::decode(word), pc, next)
            .map(|_| next)
    }

    fn partner(&self, first: &Operands, pc: u16, next: u32) -> Option<Operands> {
        if self.second || self.after_branch || (self.after_taken && pc & 4 != 0) {
            return None;
        }
        first.decode_partner(next)
    }

    /// Consume an idle clock before fetching a partner. An owed
    /// second word belongs to a clock already in progress.
    #[inline]
    pub(crate) fn spend_idle(&mut self) -> bool {
        if self.idle > 0 && !self.second {
            self.idle -= 1;
            return true;
        }
        false
    }

    /// Prepare the live word after checking for idle clocks. Both words
    /// of a pair wait together. A retry can observe a different instruction,
    /// so recompute the history to commit even after paying the wait.
    pub(crate) fn pending(
        &mut self,
        word: u32,
        pc: u16,
        next: Option<u32>,
    ) -> Option<PendingIssue> {
        debug_assert!(self.second || self.idle == 0);
        let first = Operands::decode(word);
        if self.second {
            return Some(PendingIssue {
                vector: first.vector_writes | self.previous[0].vector,
                scalar: if first.vector {
                    self.previous[0].scalar
                } else {
                    first.stage
                },
                advance: 0,
                paired: false,
                branch: first.branch,
            });
        }
        let paired = next.and_then(|next| self.partner(&first, pc, next));
        let cycles = Self::wait(
            &self.previous,
            &paired.map_or(first, |second| first.join(second)),
        );
        if cycles > 0 && !std::mem::replace(&mut self.paid, true) {
            self.idle = cycles - 1;
            return None;
        }
        Some(PendingIssue {
            scalar: first.stage,
            vector: first.vector_writes,
            advance: cycles + 1,
            paired: paired.is_some(),
            branch: first.branch,
        })
    }

    /// Apply the effects computed before execution. Use the saved advance
    /// even if a status write in this word just halted the RSP.
    #[inline]
    pub(crate) fn commit(&mut self, due: PendingIssue, taken_slot: bool) {
        let issue = Issue {
            scalar: due.scalar,
            vector: due.vector,
        };
        self.after_branch = due.branch;
        self.second = due.paired;
        if due.advance == 0 {
            self.previous[0] = issue;
            return;
        }
        self.push(issue, due.advance);
        if taken_slot {
            self.push(Issue::default(), 1);
        }
        self.idle = u8::from(taken_slot);
        self.paid = false;
        self.after_taken = taken_slot;
    }

    /// Simulate the issue when timing a block. Consume one clock of
    /// waiting in place or return the state after a successful word.
    #[cfg(any(feature = "native-rsp", test))]
    pub(crate) fn prepare(
        &mut self,
        word: u32,
        pc: u16,
        next: Option<u32>,
        taken_slot: bool,
    ) -> Option<Self> {
        if self.spend_idle() {
            return None;
        }
        let due = self.pending(word, pc, next)?;
        let mut issued = *self;
        issued.commit(due, taken_slot);
        Some(issued)
    }

    /// Whether the second word of a pair is due in this clock.
    pub(crate) fn owes_second(&self) -> bool {
        self.second
    }

    /// Whether the next issue owes no idle clock and has paid no wait,
    /// so it can be timed from the history alone.
    pub(crate) fn issue_ready(&self) -> bool {
        self.idle == 0 && !self.paid && !self.second
    }

    /// Commit a VU word that issues alone from a ready pipeline. Return
    /// the clocks it takes, including any wait.
    pub(crate) fn issue_vector(&mut self, word: u32) -> u64 {
        debug_assert!(self.issue_ready());
        debug_assert!(vector_compute(word));
        let operands = Operands::compute(word);
        let cycles = Self::wait(&self.previous, &operands);
        self.push(
            Issue {
                scalar: Stage::default(),
                vector: operands.vector_writes,
            },
            cycles + 1,
        );
        self.after_taken = false;
        self.after_branch = false;
        1 + u64::from(cycles)
    }

    /// Halting drops idle cycles that would elapse while halted, and an
    /// owed second word.
    pub(crate) fn halt(&mut self) {
        self.idle = 0;
        self.second = false;
    }

    /// A new PC holds a new instruction, whose wait is still due.
    pub(crate) fn restart(&mut self) {
        self.paid = false;
        self.second = false;
    }

    pub(crate) fn is_idle(&self) -> bool {
        *self == Self::default()
    }

    /// Whether only the flags left by the last issue can differ from an
    /// empty pipeline.
    pub(crate) fn settled(&self) -> bool {
        Self {
            after_taken: false,
            after_branch: false,
            ..*self
        }
        .is_idle()
    }

    /// Settle to an empty history after the last issue of a busy-poll lap:
    /// a taken delay slot, or the branch back to a read in its slot.
    pub(crate) fn settle_after(&mut self, taken_slot: bool) {
        *self = Self {
            after_taken: taken_slot,
            after_branch: !taken_slot,
            ..Self::default()
        };
    }

    pub(crate) fn encode(&self, output: &mut impl Extend<u8>) {
        for issue in self.previous {
            output.extend([u8::from(issue.scalar.load())]);
            output.extend(issue.scalar.late_writes().to_be_bytes());
            output.extend(issue.vector.to_be_bytes());
        }
        output.extend([
            self.idle,
            u8::from(self.paid),
            u8::from(self.second),
            u8::from(self.after_taken),
            u8::from(self.after_branch),
        ]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LW_1: u32 = 0x8c01_0000; // lw $1, 0($0)
    const LW_ZERO: u32 = 0x8c00_0000; // lw $0, 0($0)
    const MFC0_3: u32 = 0x4003_3800; // mfc0 $3, SP_SEMAPHORE
    const BNEZ_3: u32 = 0x1460_fffd; // bnez $3, -3
    const ADDI_5: u32 = 0x20a5_ffff; // addi $5, $5, -1
    const ADDU_1: u32 = 0x0021_0821; // addu $1, $1, $1
    const SW_2: u32 = 0xac02_0000; // sw $2, 0($0)
    const NOP: u32 = 0;

    /// Idle cycles before a single-issued word, as in a delay slot.
    fn issue(pipeline: &mut Pipeline, word: u32, taken_slot: bool) -> u8 {
        let mut waits = 0;
        loop {
            if let Some(issued) = pipeline.prepare(word, 0, None, taken_slot) {
                *pipeline = issued;
                return waits;
            }
            waits += 1;
        }
    }

    fn waits(words: &[u32]) -> Vec<u8> {
        let mut pipeline = Pipeline::default();
        words
            .iter()
            .map(|&word| issue(&mut pipeline, word, false))
            .collect()
    }

    /// Clocks for straight-line words from `pc`, pairing where allowed.
    fn clocks(pipeline: &mut Pipeline, pc: u16, words: &[u32]) -> u64 {
        let mut clocks = 0;
        for (index, &word) in words.iter().enumerate() {
            let next = words.get(index + 1).copied();
            let pc = pc + 4 * index as u16;
            if pipeline.owes_second() {
                *pipeline = pipeline.prepare(word, pc, next, false).unwrap();
                continue;
            }
            loop {
                clocks += 1;
                if let Some(issued) = pipeline.prepare(word, pc, next, false) {
                    *pipeline = issued;
                    break;
                }
            }
        }
        assert!(!pipeline.owes_second());
        clocks
    }

    fn straight(words: &[u32]) -> u64 {
        clocks(&mut Pipeline::default(), 0, words)
    }

    #[test]
    fn a_vector_interlock_can_put_a_load_in_the_way_of_a_move() {
        const MFC2_2_5: u32 = 0x4802_2800; // mfc2 $2, $v5[0]
        // v5 needs one more clock. That clock moves the adjacent load
        // into the stage checked by the move, costing a second clock.
        assert_eq!(waits(&[VMADN_5_1_2, NOP, LW_ZERO, MFC2_2_5]), [0, 0, 0, 2]);
        // Moving the load earlier clears that stage during the v5 wait.
        assert_eq!(waits(&[VMADN_5_1_2, LW_ZERO, NOP, MFC2_2_5]), [0, 0, 0, 1]);
        // With the move one issue earlier, both clocks go to v5.
        assert_eq!(waits(&[VMADN_5_1_2, LW_ZERO, MFC2_2_5]), [0, 0, 2]);
    }

    #[test]
    fn a_load_to_zero_still_delays_a_store_two_stages_later() {
        assert_eq!(waits(&[LW_ZERO, NOP, SW_2]), [0, 0, 1]);
    }

    #[test]
    fn both_loads_can_delay_a_store_even_when_one_discards_its_result() {
        // The first wait moves the second load into the store's way.
        assert_eq!(waits(&[LW_1, LW_ZERO, SW_2]), [0, 0, 2]);
        assert_eq!(waits(&[LW_1, LW_ZERO, 0xac01_0000]), [0, 0, 2]); // sw $1
        assert_eq!(waits(&[LW_1, LW_ZERO, ADDU_1]), [0, 0, 1]);
    }

    #[test]
    fn digest_keeps_all_three_loads_and_the_high_register_bit() {
        let mut pipeline = Pipeline::default();
        for word in [0x8c1f_0000, LW_ZERO, LW_1] {
            assert_eq!(issue(&mut pipeline, word, false), 0);
        }
        assert!(pipeline.prepare(ADDU_1, 0, None, false).is_none());
        let mut bytes = Vec::new();
        pipeline.encode(&mut bytes);
        assert_eq!(
            bytes,
            [
                1, 0, 0, 0, 2, 0, 0, 0, 0, // lw $1
                1, 0, 0, 0, 0, 0, 0, 0, 0, // lw $0
                1, 0x80, 0, 0, 0, 0, 0, 0, 0, // lw $31
                1, 1, 0, 0, 0, // one idle clock left, wait already charged
            ]
        );
    }

    #[test]
    fn restoring_a_partial_wait_keeps_the_idle_clock_and_the_paid_interlock_separate() {
        let mut pipeline = Pipeline::default();
        assert_eq!(issue(&mut pipeline, LW_1, false), 0);
        assert!(pipeline.prepare(ADDU_1, 0, None, false).is_none());
        let bytes = postcard::to_allocvec(&pipeline).unwrap();
        let mut restored: Pipeline = postcard::from_bytes(&bytes).unwrap();
        let mut halted = restored;
        let mut restarted = restored;
        halted.halt();
        restarted.restart();
        assert_eq!(issue(&mut halted, ADDU_1, false), 0);
        assert_eq!(issue(&mut restarted, ADDU_1, false), 3);
        assert_eq!(issue(&mut restored, ADDU_1, false), 1);
    }

    #[cfg(feature = "native-rsp")]
    #[test]
    fn block_entries_distinguish_each_stage_and_pending_clock() {
        let mut keys = std::collections::HashSet::new();
        let mut check = |pipeline: Pipeline| {
            let key = pipeline.key();
            assert_eq!(key.pipeline(), pipeline);
            assert!(keys.insert(key));
        };
        check(Pipeline::default());
        // Move one load through all three ages. Even the oldest stage
        // is visible when the guest stops at the entry.
        for register in 0..32 {
            let mut pipeline = Pipeline::default();
            issue(&mut pipeline, LW_ZERO | (register << 16), false);
            for _ in 0..3 {
                check(pipeline);
                issue(&mut pipeline, NOP, false);
            }
        }
        let mut pipeline = Pipeline::default();
        issue(&mut pipeline, LW_1, false);
        assert!(pipeline.prepare(ADDU_1, 0, None, false).is_none());
        check(pipeline);
        let mut restarted = pipeline;
        restarted.restart();
        check(restarted);
        pipeline.halt();
        check(pipeline);

        // A partial pair, then a stage with both a scalar load and a
        // vector write. Keep the branch and taken-slot flags distinct.
        let mut paired = Pipeline::default()
            .prepare(VXOR_5_1_2, 0, Some(LW_1), false)
            .unwrap();
        assert!(paired.owes_second());
        check(paired);
        issue(&mut paired, LW_1, false);
        check(paired);
        let mut waiting = paired;
        assert!(waiting.prepare(VMADH_6_5_4, 0, None, false).is_none());
        assert_eq!(waiting.idle, 2);
        check(waiting);
        issue(&mut paired, BNEZ_3, false);
        check(paired);
        issue(&mut paired, VXOR_6_3_4, true);
        check(paired);
    }

    #[test]
    fn operands_follow_the_pinned_ares_table() {
        let (r1, r2, r3) = (1 << 1, 1 << 2, 1 << 3);
        for (word, expected) in [
            (0x0002_1840, (r2, 0, false, false)),      // sll $3, $2, 1
            (0x0062_0821, (r2 | r3, 0, false, false)), // addu $1, $3, $2
            (0x0020_0008, (r1, 0, false, false)),      // jr $1
            (0x0020_1809, (r1, 0, false, false)),      // jalr $3, $1
            (0x0000_000d, (0, 0, false, false)),       // break
            (0x0c00_0010, (0, 0, false, false)),       // jal
            (0x1022_0004, (r1 | r2, 0, false, false)), // beq $1, $2
            (0x0420_0004, (r1, 0, false, false)),      // bltz $1
            (0x3c01_1234, (0, 0, false, false)),       // lui $1
            (0x2422_0001, (r1, 0, false, false)),      // addiu $2, $1, 1
            (0x8c22_0000, (r1, r2, true, false)),      // lw $2, 0($1)
            (0x9022_0000, (r1, r2, true, false)),      // lbu $2, 0($1)
            (0xa022_0000, (r1 | r2, 0, false, true)),  // sb $2, 0($1)
            (0x4002_2000, (0, r2, true, true)),        // mfc0 $2, $c4
            (0x4082_2000, (r2, 0, true, true)),        // mtc0 $2, $c4
            (0x4802_0800, (0, r2, true, true)),        // mfc2 $2, $v1[0]
            (0x4842_0800, (0, r2, true, true)),        // cfc2 $2, $vcc
            (0x4882_0800, (r2, 0, true, true)),        // mtc2 $2, $v1[0]
            (0x48c2_0800, (r2, 0, true, true)),        // ctc2 $2, $vcc
            (0x4a00_0010, (0, 0, false, false)),       // vadd
            (0xc821_2000, (r1, 0, true, false)),       // lqv $v1, 0($1)
            (0xc821_5000, (0, 0, false, false)),       // lwv retires as a no-op
            (0xe821_2000, (r1, 0, false, true)),       // sqv $v1, 0($1)
            (0x8c00_0000, (1, 0, true, false)),        // lw $0, 0($0): r0 never late
        ] {
            let Operands {
                reads,
                stage,
                store,
                ..
            } = Operands::decode(word);
            assert_eq!(
                (reads, stage.late_writes(), stage.load(), store),
                expected,
                "{word:#010x}"
            );
        }
    }

    #[test]
    fn halting_drops_idle_cycles_and_a_new_pc_rechecks() {
        let mut pipeline = Pipeline::default();
        pipeline = pipeline.prepare(NOP, 0, None, true).unwrap();
        pipeline.halt();
        assert!(pipeline.prepare(NOP, 0, None, false).is_some());

        let mut pipeline = Pipeline::default();
        pipeline = pipeline.prepare(LW_1, 0, None, false).unwrap();
        assert!(pipeline.prepare(ADDU_1, 0, None, false).is_none());
        assert!(pipeline.prepare(ADDU_1, 0, None, false).is_none());
        assert!(
            pipeline.prepare(ADDU_1, 0, None, false).is_some(),
            "paid once"
        );
        pipeline.restart();
        assert!(
            pipeline.prepare(ADDU_1, 0, None, false).is_none(),
            "a new PC checks again"
        );
    }

    #[test]
    fn a_late_result_stalls_its_next_two_readers() {
        assert_eq!(waits(&[LW_1, ADDU_1]), [0, 2]);
        assert_eq!(waits(&[LW_1, NOP, ADDU_1]), [0, 0, 1]);
        assert_eq!(waits(&[LW_1, NOP, NOP, ADDU_1]), [0, 0, 0, 0]);
        assert_eq!(waits(&[MFC0_3, BNEZ_3]), [0, 2]);
    }

    #[test]
    fn alu_results_bypass_and_r0_never_stalls() {
        assert_eq!(waits(&[ADDI_5, 0x04a0_001b]), [0, 0]); // bltz $5
        assert_eq!(waits(&[0x8c00_0000, 0x0000_0821]), [0, 0]); // lw $0; addu $1, $0, $0
    }

    #[test]
    fn a_store_waits_for_a_load_two_stages_back() {
        // A load then an unrelated store one later: the load is two stages
        // back when the store would issue.
        assert_eq!(waits(&[LW_1, NOP, SW_2]), [0, 0, 1]);
        assert_eq!(waits(&[LW_1, SW_2]), [0, 0]);
        // After a dependency stall the load has moved past that stage.
        assert_eq!(waits(&[LW_1, 0xac01_0000]), [0, 2]); // sw $1
    }

    #[test]
    fn the_x105_semaphore_spin_takes_seven_cycles_per_iteration() {
        // bltz $5; mfc0 $3 (slot, not taken); bnez $3 (stalls 2);
        // addi $5 (slot of the taken bnez, then one idle cycle).
        let mut pipeline = Pipeline::default();
        let mut cycles = 0;
        for _ in 0..4 {
            for (word, taken_slot) in [
                (0x04a0_001b, false),
                (MFC0_3, false),
                (BNEZ_3, false),
                (ADDI_5, true),
            ] {
                cycles += issue(&mut pipeline, word, taken_slot);
                cycles += 1;
            }
        }
        while pipeline.prepare(NOP, 0, None, false).is_none() {
            cycles += 1;
        }
        assert_eq!(cycles, 4 * 7);
    }

    const VXOR_5_1_2: u32 = 0x4a02_096c; // vxor $v5, $v1, $v2
    const VMADN_5_1_2: u32 = 0x4a02_094e; // vmadn $v5, $v1, $v2
    const VMADH_6_3_4: u32 = 0x4a04_198f; // vmadh $v6, $v3, $v4
    const VMADH_6_5_4: u32 = 0x4a04_298f; // vmadh $v6, $v5, $v4
    const ADDIU_4: u32 = 0x2484_0001; // addiu $4, $4, 1
    const LQV_9: u32 = 0xc809_2000; // lqv $v9[0], 0($0)
    const SQV_1: u32 = 0xe801_2000; // sqv $v1[0], 0($0)
    const VXOR_5_9_2: u32 = 0x4a02_496c; // vxor $v5, $v9, $v2
    const VXOR_6_3_4: u32 = 0x4a04_19ac; // vxor $v6, $v3, $v4
    const MTC2_1_V5: u32 = 0x4881_2800; // mtc2 $1, $v5[0]
    const VNOP_D5: u32 = 0x4a00_0177; // vnop with VD = 5
    const VMOV_7_S5: u32 = 0x4a00_29f3; // vmov $v7[0], $v0[0] with VS = 5
    const VADD_7_1_2: u32 = 0x4a02_09d0; // vadd $v7, $v1, $v2
    const CTC2_1_VCO: u32 = 0x48c1_0000; // ctc2 $1, $vco

    #[test]
    fn decoded_vector_operands_follow_the_pinned_ares_table() {
        let decoded = |word| {
            let o = Operands::decode(word);
            (
                o.vector,
                o.vector_reads,
                o.vector_writes,
                o.control_reads,
                o.control_writes,
            )
        };
        let v = |n: u32| 1u32 << n;
        assert_eq!(decoded(VXOR_5_1_2), (true, v(1) | v(2), v(5), 0, 0));
        assert_eq!(decoded(VADD_7_1_2), (true, v(1) | v(2), v(7), 1, 1));
        assert_eq!(decoded(0x4a02_09e0), (true, v(1) | v(2), v(7), 3, 3)); // vlt
        assert_eq!(decoded(0x4a02_09e4), (true, v(1) | v(2), v(7), 7, 7)); // vcl
        assert_eq!(decoded(VMOV_7_S5), (true, v(0), v(7), 0, 0));
        assert_eq!(decoded(0x4b00_015d), (true, 0, v(5), 0, 0)); // vsar
        assert_eq!(decoded(0x4a02_0952), (true, 0, 0, 0, 0)); // reserved vsut
        assert_eq!(decoded(LQV_9), (false, 0, v(9), 0, 0));
        assert_eq!(decoded(SQV_1), (false, v(1), 0, 0, 0));
        assert_eq!(decoded(0xc809_5800), (false, 0, 0xff00, 0, 0)); // ltv $v9: group 8-15
        assert_eq!(decoded(0xe809_5800), (false, 0xff00, 0, 0, 0)); // stv $v9
        assert_eq!(decoded(0xc809_5000), (false, 0, 0, 0, 0)); // lwv: absent
        assert_eq!(decoded(0x4801_2800), (false, v(5), 0, 0, 0)); // mfc2 $1, $v5
        assert_eq!(decoded(MTC2_1_V5), (false, 0, v(5), 0, 0));
        assert_eq!(decoded(0x4841_0800), (false, 0, 0, 2, 0)); // cfc2 $1, $vcc
        assert_eq!(decoded(CTC2_1_VCO), (false, 0, 0, 0, 1));
        assert!(Operands::decode(VNOP_D5).nop_group);
        assert_eq!(Operands::decode(VNOP_D5).fake_reads, v(5));
        assert_eq!(Operands::decode(VMOV_7_S5).fake_reads, v(5));
    }

    #[test]
    fn one_scalar_and_one_vector_word_share_a_clock_in_either_order() {
        assert_eq!(straight(&[ADDIU_4; 16]), 16);
        assert_eq!(straight(&[VXOR_5_1_2; 16]), 16);
        let mixed: Vec<u32> = [ADDIU_4, VXOR_5_1_2].repeat(8);
        assert_eq!(straight(&mixed), 8);
        let reversed: Vec<u32> = [VXOR_5_1_2, ADDIU_4].repeat(8);
        assert_eq!(straight(&reversed), 8);
        // A scalar load pairs too, before or after the vector word.
        assert_eq!(straight(&[LW_1, VXOR_5_1_2]), 1);
        assert_eq!(straight(&[VXOR_5_1_2, LW_1]), 1);
        assert_eq!(straight(&[ADDIU_4, SQV_1]), 2);
    }

    #[test]
    fn a_vector_read_waits_three_two_and_one_clocks_after_its_write() {
        assert_eq!(straight(&[VMADN_5_1_2, VMADH_6_3_4]), 2);
        assert_eq!(straight(&[VMADN_5_1_2, VMADH_6_5_4]), 5);
        assert_eq!(straight(&[VMADN_5_1_2, NOP, VMADH_6_5_4]), 5);
        assert_eq!(straight(&[VMADN_5_1_2, NOP, NOP, VMADH_6_5_4]), 5);
        assert_eq!(straight(&[VMADN_5_1_2, NOP, NOP, NOP, VMADH_6_5_4]), 5);
        // A paired NOP shares the vector word's clock and stage.
        assert_eq!(
            waits(&[VMADN_5_1_2, NOP, VMADH_6_5_4]),
            [0, 0, 2],
            "single issue"
        );
        // A vector store reads its register, and an LQV result is late.
        assert_eq!(waits(&[VXOR_5_1_2, 0xe805_2000]), [0, 3]); // sqv $v5
        assert_eq!(waits(&[LQV_9, VXOR_5_9_2]), [0, 3]);
    }

    #[test]
    fn a_pair_needs_no_shared_vector_write_and_follows_branch_rules() {
        // The second word may not touch a register or flag the first writes.
        assert_eq!(straight(&[LQV_9, 0x4a00_0277]), 1); // vnop with VD = 9
        assert_eq!(straight(&[MTC2_1_V5, VNOP_D5]), 2);
        assert_eq!(straight(&[MTC2_1_V5, VMOV_7_S5]), 2);
        assert_eq!(straight(&[CTC2_1_VCO, VADD_7_1_2]), 2);
        assert_eq!(straight(&[VXOR_6_3_4, 0xc806_2000]), 2); // lqv $v6
        assert_eq!(straight(&[VXOR_6_3_4, LQV_9]), 1);

        let ready = Pipeline::default();
        assert_eq!(ready.pair(BNEZ_3, 0, Some(VXOR_5_1_2)), None);
        assert_eq!(ready.pair(VXOR_5_1_2, 0, Some(BNEZ_3)), Some(BNEZ_3));
        assert_eq!(ready.pair(VXOR_5_1_2, 0, None), None);
        let after_taken = Pipeline {
            after_taken: true,
            ..ready
        };
        assert_eq!(after_taken.pair(ADDIU_4, 4, Some(VXOR_5_1_2)), None);
        assert_eq!(
            after_taken.pair(ADDIU_4, 8, Some(VXOR_5_1_2)),
            Some(VXOR_5_1_2)
        );
    }

    #[test]
    fn clips_pair_against_the_encoded_control_index() {
        // Indices 2 and 3 both access VCE. The pinned ares operand table
        // assigns different pairing masks to the two encodings.
        const VCH: u32 = 0x4a02_08e5; // vch v3, v1, v2
        const VCL: u32 = 0x4a02_08e4; // vcl v3, v1, v2
        assert_eq!(straight(&[VCH, 0x4841_1000]), 2); // cfc2 r1, 2
        assert_eq!(straight(&[VCH, 0x4841_1800]), 1); // cfc2 r1, 3
        assert_eq!(straight(&[0x48c1_1000, VCL]), 2); // ctc2 r1, 2
        assert_eq!(straight(&[0x48c1_1800, VCL]), 1); // ctc2 r1, 3
    }

    #[test]
    fn a_pair_waits_for_the_late_operands_of_both_words() {
        // The vector word's read delays the scalar word issued with it.
        let mut pipeline = Pipeline::default();
        assert_eq!(clocks(&mut pipeline, 0, &[VMADN_5_1_2]), 1);
        assert_eq!(clocks(&mut pipeline, 4, &[ADDIU_4, VMADH_6_5_4]), 4);
        // The second word issues in the first word's clock, even on retry.
        let mut pipeline = Pipeline::default();
        let mut first = pipeline
            .prepare(ADDIU_4, 0, Some(VXOR_5_1_2), false)
            .unwrap();
        assert!(first.owes_second());
        let retried = first;
        pipeline = first.prepare(VXOR_5_1_2, 4, Some(NOP), false).unwrap();
        assert_eq!(pipeline, first.prepare(VXOR_5_1_2, 4, None, false).unwrap());
        assert!(!pipeline.owes_second());
        assert_eq!(retried, first);
        let mut bytes = Vec::new();
        first.encode(&mut bytes);
        // Until it issues, the second word adds nothing to the history.
        assert_eq!(bytes[..9], [0; 9]);
        assert_eq!(bytes[27..], [0, 0, 1, 0, 0]);
        let mut bytes = Vec::new();
        pipeline.encode(&mut bytes);
        assert_eq!(bytes[..9], [0, 0, 0, 0, 0, 0, 0, 0, 0x20]);
        // Halting or a new PC drops the owed word.
        let mut halted = first;
        halted.halt();
        assert!(!halted.owes_second());
        first.restart();
        assert!(!first.owes_second());
    }

    #[test]
    fn the_issue_after_a_branch_or_break_is_alone_even_after_a_halt() {
        const BREAK: u32 = 0x0000_000d;
        let mut pipeline = Pipeline::default();
        // VADD pairs with BREAK, which completes the pair.
        assert_eq!(clocks(&mut pipeline, 0, &[VADD_7_1_2, BREAK]), 1);
        pipeline.halt();
        pipeline.restart();
        assert_eq!(pipeline.pair(ADDIU_4, 0, Some(VXOR_5_1_2)), None);
        assert_eq!(clocks(&mut pipeline, 0, &[ADDIU_4, VXOR_5_1_2]), 2);
        assert_eq!(
            pipeline.pair(ADDIU_4, 0, Some(VXOR_5_1_2)),
            Some(VXOR_5_1_2)
        );
        // A branch alone sets it too, and its delay slot clears it.
        let mut pipeline = Pipeline::default();
        assert_eq!(issue(&mut pipeline, BNEZ_3, false), 0);
        assert_eq!(pipeline.pair(VXOR_5_1_2, 0, Some(ADDIU_4)), None);
        assert_eq!(issue(&mut pipeline, NOP, false), 0);
        assert_eq!(pipeline.pair(VXOR_5_1_2, 0, Some(ADDIU_4)), Some(ADDIU_4));
    }
}
