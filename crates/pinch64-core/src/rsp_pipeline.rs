// SPDX-License-Identifier: GPL-3.0-or-later

//! RSP scalar-unit interlocks under the CPU-retirement clock.
//!
//! The model follows the pinned ares RSP pipeline
//! (`ares/n64/rsp/rsp.hpp`, `Pipeline`, and the operand table in
//! `decoder.cpp` at 99a40a48677075c4b6b120ef69c656fe48fbed98):
//!
//! - A scalar load, MFC0, MFC2 or CFC2 result reaches a dependent
//!   instruction two cycles late when that instruction follows it
//!   directly, and one cycle late with one instruction between them.
//!   ALU results and links bypass.
//! - A store, a vector store or a COP0/COP2 move waits while the
//!   instruction two stages back was a load or a COP0/COP2 move.
//! - The instruction in a taken branch's delay slot is followed by one
//!   idle cycle.
//!
//! Vector-register dependencies and dual issue are not modeled.

/// The pipeline-relevant operands of one RSP instruction word.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct Operands {
    /// GPRs the instruction reads, as a bit mask.
    reads: u32,
    /// GPRs it writes late, without bypass, as a bit mask.
    late_writes: u32,
    load: bool,
    store: bool,
}

impl Operands {
    pub(crate) fn decode(word: u32) -> Self {
        Self::decode_mode::<true>(word)
    }

    fn decode_mode<const READ_SOURCES: bool>(word: u32) -> Self {
        let rs = if READ_SOURCES {
            1 << ((word >> 21) & 31)
        } else {
            0
        };
        let rt = 1 << ((word >> 16) & 31);
        let read_rt = if READ_SOURCES { rt } else { 0 };
        let none = Self::default();
        let reads = |reads| Self { reads, ..none };
        let moves = |reads, late_writes| Self {
            reads,
            late_writes,
            load: true,
            store: true,
        };
        match word >> 26 {
            0 => match word & 63 {
                0x00 | 0x02 | 0x03 => reads(read_rt),
                0x08 | 0x09 => reads(rs),
                0x0d => none,
                _ => reads(rs | read_rt),
            },
            1 | 6 | 7 | 8..=0x0e => reads(rs),
            4 | 5 => reads(rs | read_rt),
            0x10 | 0x12 => match (word >> 21) & 31 {
                0 | 2 => moves(0, rt),
                4 | 6 => moves(read_rt, 0),
                _ => none,
            },
            0x20..=0x27 => Self {
                reads: rs,
                late_writes: rt,
                load: true,
                store: false,
            },
            0x28..=0x2b => Self {
                reads: rs | read_rt,
                store: true,
                ..none
            },
            // LWV (subtype 0x0a) retires without a transfer and has no operands.
            0x32 if !matches!((word >> 11) & 31, 0x0a | 0x0c..) => Self {
                reads: rs,
                load: true,
                ..none
            },
            0x3a => Self {
                reads: rs,
                store: true,
                ..none
            },
            _ => none,
        }
        .without_zero()
    }

    fn without_zero(mut self) -> Self {
        self.late_writes &= !1;
        self
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
struct Stage(u32);

impl Stage {
    // Register zero never receives a late result, so its bit is free for
    // the load interlock, including a load that discards its result.
    fn new(operands: Operands) -> Self {
        Self(operands.late_writes | u32::from(operands.load))
    }

    fn load(self) -> bool {
        self.0 & 1 != 0
    }

    fn late_writes(self) -> u32 {
        self.0 & !1
    }
}

/// Recent issue history and pending idle cycles.
#[derive(Clone, Debug, Default, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
pub(crate) struct Pipeline {
    previous: [Stage; 3],
    /// Idle cycles still to elapse before the next issue.
    idle: u8,
    /// The interlock for the instruction at the current PC has elapsed.
    interlock_paid: bool,
}

impl Pipeline {
    fn advance(previous: &mut [Stage; 3], stage: Stage) {
        *previous = [stage, previous[0], previous[1]];
    }

    /// Cycles `operands` waits before it can issue, given the history.
    fn interlock_with(previous: &mut [Stage; 3], operands: Operands) -> u8 {
        let mut cycles = if operands.reads & previous[0].late_writes() != 0 {
            2
        } else if operands.reads & previous[1].late_writes() != 0 {
            1
        } else {
            0
        };
        for _ in 0..cycles {
            Self::advance(previous, Stage::default());
        }
        if operands.store {
            while previous[1].load() {
                Self::advance(previous, Stage::default());
                cycles += 1;
            }
        }
        cycles
    }

    /// Issue one CPU-clocked instruction in place. Return false while idle
    /// or interlock cycles elapse. Idle cycles and a paid interlock survive
    /// a refused instruction, but issue history changes only on success: a
    /// caller whose instruction is refused after issuing restores the
    /// history with [`Self::refuse`]. A retry uses the live IMEM word to
    /// rebuild that history.
    pub(crate) fn issue(&mut self, word: u32, taken_slot: bool) -> bool {
        if self.idle > 0 {
            self.idle -= 1;
            return false;
        }
        let paid = std::mem::replace(&mut self.interlock_paid, true);
        let stage = if self.previous[0].late_writes() == 0 && self.previous[1] == Stage::default() {
            // Neither recent stage can cause a register wait. The two-back
            // stage has no load to delay a store. Keep the new load and late write.
            Stage::new(Operands::decode_mode::<false>(word))
        } else {
            let operands = Operands::decode(word);
            let mut previous = self.previous;
            let cycles = Self::interlock_with(&mut previous, operands);
            if !paid && cycles > 0 {
                self.idle = cycles - 1;
                return false;
            }
            self.previous = previous;
            Stage::new(operands)
        };
        Self::advance(&mut self.previous, stage);
        if taken_slot {
            Self::advance(&mut self.previous, Stage::default());
        }
        self.idle = u8::from(taken_slot);
        self.interlock_paid = false;
        true
    }

    /// Undo a successful [`Self::issue`] whose instruction was refused,
    /// given the pipeline from before it. Its interlock stays paid.
    pub(crate) fn refuse(&mut self, before: &Self) {
        debug_assert!(before.empty_issues_ready());
        self.clone_from(before);
        self.interlock_paid = true;
    }

    pub(crate) fn empty_issues_ready(&self) -> bool {
        self.idle == 0
    }

    pub(crate) fn commit_empty_issues(&mut self, issued: u64) {
        debug_assert!(self.empty_issues_ready());
        if issued == 0 {
            return;
        }
        // Empty scalar operands have no interlock or late writes. The
        // canonical issue shifts a default stage in and clears the paid bit.
        if issued >= 3 {
            self.previous = [Stage::default(); 3];
        } else {
            for _ in 0..issued {
                Self::advance(&mut self.previous, Stage::default());
            }
        }
        self.interlock_paid = false;
    }

    /// Halting drops idle cycles that would elapse while halted.
    pub(crate) fn halt(&mut self) {
        self.idle = 0;
    }

    /// A new PC holds a new instruction, whose interlock is still due.
    pub(crate) fn restart(&mut self) {
        self.interlock_paid = false;
    }

    pub(crate) fn is_idle(&self) -> bool {
        *self == Self::default()
    }

    pub(crate) fn encode(&self, output: &mut impl Extend<u8>) {
        for stage in self.previous {
            output.extend([u8::from(stage.load())]);
            output.extend(stage.late_writes().to_be_bytes());
        }
        output.extend([self.idle, u8::from(self.interlock_paid)]);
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

    /// Idle cycles before each word issues, for a straight-line run.
    fn issue(pipeline: &mut Pipeline, word: u32, taken_slot: bool) -> u8 {
        let mut waits = 0;
        while !pipeline.issue(word, taken_slot) {
            waits += 1;
        }
        waits
    }

    fn waits(words: &[u32]) -> Vec<u8> {
        let mut pipeline = Pipeline::default();
        words
            .iter()
            .map(|&word| issue(&mut pipeline, word, false))
            .collect()
    }

    #[test]
    fn a_load_to_zero_still_delays_a_store_two_stages_later() {
        assert_eq!(waits(&[LW_ZERO, NOP, SW_2]), [0, 0, 1]);
    }

    #[test]
    fn operands_follow_the_pinned_ares_table() {
        let op = |reads: u32, late_writes: u32, load, store| Operands {
            reads,
            late_writes,
            load,
            store,
        };
        let (r1, r2, r3) = (1 << 1, 1 << 2, 1 << 3);
        for (word, expected) in [
            (0x0002_1840, op(r2, 0, false, false)),      // sll $3, $2, 1
            (0x0062_0821, op(r2 | r3, 0, false, false)), // addu $1, $3, $2
            (0x0020_0008, op(r1, 0, false, false)),      // jr $1
            (0x0020_1809, op(r1, 0, false, false)),      // jalr $3, $1
            (0x0000_000d, op(0, 0, false, false)),       // break
            (0x0c00_0010, op(0, 0, false, false)),       // jal
            (0x1022_0004, op(r1 | r2, 0, false, false)), // beq $1, $2
            (0x0420_0004, op(r1, 0, false, false)),      // bltz $1
            (0x3c01_1234, op(0, 0, false, false)),       // lui $1
            (0x2422_0001, op(r1, 0, false, false)),      // addiu $2, $1, 1
            (0x8c22_0000, op(r1, r2, true, false)),      // lw $2, 0($1)
            (0x9022_0000, op(r1, r2, true, false)),      // lbu $2, 0($1)
            (0xa022_0000, op(r1 | r2, 0, false, true)),  // sb $2, 0($1)
            (0x4002_2000, op(0, r2, true, true)),        // mfc0 $2, $c4
            (0x4082_2000, op(r2, 0, true, true)),        // mtc0 $2, $c4
            (0x4802_0800, op(0, r2, true, true)),        // mfc2 $2, $v1[0]
            (0x4842_0800, op(0, r2, true, true)),        // cfc2 $2, $vcc
            (0x4882_0800, op(r2, 0, true, true)),        // mtc2 $2, $v1[0]
            (0x48c2_0800, op(r2, 0, true, true)),        // ctc2 $2, $vcc
            (0x4a00_0010, op(0, 0, false, false)),       // vadd
            (0xc821_2000, op(r1, 0, true, false)),       // lqv $v1, 0($1)
            (0xc821_5000, op(0, 0, false, false)),       // lwv retires as a no-op
            (0xe821_2000, op(r1, 0, false, true)),       // sqv $v1, 0($1)
            (0x8c00_0000, op(1, 0, true, false)),        // lw $0, 0($0): r0 never late
        ] {
            assert_eq!(Operands::decode(word), expected, "{word:#010x}");
        }
    }

    #[test]
    fn halting_drops_idle_cycles_and_a_new_pc_rechecks() {
        let mut pipeline = Pipeline::default();
        assert!(pipeline.issue(NOP, true));
        pipeline.halt();
        assert!(pipeline.issue(NOP, false));

        let mut pipeline = Pipeline::default();
        assert!(pipeline.issue(LW_1, false));
        assert!(!pipeline.issue(ADDU_1, false));
        assert!(!pipeline.issue(ADDU_1, false));
        // A refused instruction keeps its paid interlock but not its issue.
        let before = pipeline.clone();
        assert!(pipeline.issue(ADDU_1, false), "paid once");
        pipeline.refuse(&before);
        assert!(pipeline.issue(ADDU_1, false), "still paid after refusal");
        pipeline.refuse(&before);
        pipeline.restart();
        assert!(!pipeline.issue(ADDU_1, false), "a new PC checks again");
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
        while !pipeline.issue(NOP, false) {
            cycles += 1;
        }
        assert_eq!(cycles, 4 * 7);
    }
}
