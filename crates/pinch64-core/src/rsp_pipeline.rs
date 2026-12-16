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
struct Operands {
    /// GPRs the instruction reads, as a bit mask.
    reads: u32,
    /// What this issue leaves in the scalar pipeline.
    stage: Stage,
    store: bool,
}

impl Operands {
    fn decode(word: u32) -> Self {
        Self::decode_mode::<true>(word)
    }

    fn decode_mode<const READ_SOURCES: bool>(word: u32) -> Self {
        let rs = if READ_SOURCES {
            1 << ((word >> 21) & 31)
        } else {
            0
        };
        let rt = ((word >> 16) & 31) as u8;
        let read_rt = if READ_SOURCES { 1 << rt } else { 0 };
        let none = Self::default();
        let reads = |reads| Self { reads, ..none };
        let moves = |reads, destination| Self {
            reads,
            stage: Stage::load_to(destination),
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
                stage: Stage::load_to(rt),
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
                stage: Stage::load_to(0),
                ..none
            },
            0x3a => Self {
                reads: rs,
                store: true,
                ..none
            },
            _ => none,
        }
    }
}

/// Only loads and coprocessor moves leave a hazard. Each can write
/// at most one late GPR. A zero destination retains just the load.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
struct Stage(u8);

impl Stage {
    fn load_to(register: u8) -> Self {
        // Bit 5 marks a load even if the five-bit GPR number is zero.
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

/// A stall advances at most two stages. Its first clock is consumed
/// immediately, so at most one idle clock can remain. A taken slot
/// also leaves one idle clock, without paying the next interlock.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
enum Pending {
    #[default]
    Ready,
    Idle,
    Paid,
    PaidIdle,
}

impl Pending {
    fn owes_idle(self) -> bool {
        matches!(self, Self::Idle | Self::PaidIdle)
    }

    fn paid(self) -> bool {
        matches!(self, Self::Paid | Self::PaidIdle)
    }

    fn after_idle(self) -> Self {
        if self.paid() { Self::Paid } else { Self::Ready }
    }
}

/// Recent issue history and pending idle cycles.
#[derive(Clone, Debug, Default, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
pub(crate) struct Pipeline {
    previous: [Stage; 3],
    pending: Pending,
}

impl Pipeline {
    /// Compare all three stages and the pending clock at each block
    /// entry in a single word. This key stays in the local block cache.
    #[cfg(feature = "native-rsp")]
    pub(crate) fn key(&self) -> u32 {
        let Self {
            previous: [first, second, third],
            pending,
        } = self;
        u32::from_ne_bytes([*pending as u8, first.0, second.0, third.0])
    }

    fn advance(previous: &mut [Stage; 3], stage: Stage) {
        *previous = [stage, previous[0], previous[1]];
    }

    /// Two idle clocks clear both hazards. After one, the newest
    /// stage has become the two-back load that can still delay a store.
    fn interlock_with(&self, operands: Operands) -> u8 {
        let [newest, older, _] = self.previous;
        if operands.reads & newest.late_writes() != 0 {
            2
        } else if operands.reads & older.late_writes() != 0 || (operands.store && older.load()) {
            1 + u8::from(operands.store && newest.load())
        } else {
            0
        }
    }

    /// Prepare one CPU-clocked issue. Idle cycles and a paid interlock
    /// survive a refused instruction, but issue history changes only on
    /// success. A retry uses the live IMEM word to rebuild that history.
    pub(crate) fn prepare(&mut self, word: u32, taken_slot: bool) -> Option<Self> {
        if self.pending.owes_idle() {
            self.pending = self.pending.after_idle();
            return None;
        }
        let mut previous = self.previous;
        let paid = std::mem::replace(&mut self.pending, Pending::Paid).paid();
        let stage = if previous[0].destination() == 0 && !previous[1].load() {
            // Neither recent stage can cause a register wait. The two-back
            // stage has no load to delay a store. Keep the new load and late write.
            Operands::decode_mode::<false>(word).stage
        } else {
            let operands = Operands::decode(word);
            let cycles = self.interlock_with(operands);
            if !paid && cycles > 0 {
                if cycles == 2 {
                    self.pending = Pending::PaidIdle;
                }
                return None;
            }
            for _ in 0..cycles {
                Self::advance(&mut previous, Stage::default());
            }
            operands.stage
        };
        Self::advance(&mut previous, stage);
        if taken_slot {
            Self::advance(&mut previous, Stage::default());
        }
        Some(Self {
            previous,
            pending: if taken_slot {
                Pending::Idle
            } else {
                Pending::Ready
            },
        })
    }

    pub(crate) fn empty_issues_ready(&self) -> bool {
        !self.pending.owes_idle()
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
        self.pending = Pending::Ready;
    }

    /// Halting drops idle cycles that would elapse while halted.
    pub(crate) fn halt(&mut self) {
        self.pending = self.pending.after_idle();
    }

    /// A new PC holds a new instruction, whose interlock is still due.
    pub(crate) fn restart(&mut self) {
        self.pending = if self.pending.owes_idle() {
            Pending::Idle
        } else {
            Pending::Ready
        };
    }

    pub(crate) fn is_idle(&self) -> bool {
        *self == Self::default()
    }

    pub(crate) fn encode(&self, output: &mut impl Extend<u8>) {
        for stage in self.previous {
            output.extend([u8::from(stage.load())]);
            output.extend(stage.late_writes().to_be_bytes());
        }
        output.extend([
            u8::from(self.pending.owes_idle()),
            u8::from(self.pending.paid()),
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

    /// Idle cycles before each word issues, for a straight-line run.
    fn issue(pipeline: &mut Pipeline, word: u32, taken_slot: bool) -> u8 {
        let mut waits = 0;
        loop {
            if let Some(issued) = pipeline.prepare(word, taken_slot) {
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
        assert!(pipeline.prepare(ADDU_1, false).is_none());
        let mut bytes = Vec::new();
        pipeline.encode(&mut bytes);
        assert_eq!(
            bytes,
            [
                1, 0, 0, 0, 2, // lw $1
                1, 0, 0, 0, 0, // lw $0
                1, 0x80, 0, 0, 0, // lw $31
                1, 1, // one idle clock left, interlock already charged
            ]
        );
    }

    #[test]
    fn restoring_a_partial_wait_keeps_the_idle_clock_and_the_paid_interlock_separate() {
        let mut pipeline = Pipeline::default();
        assert_eq!(issue(&mut pipeline, LW_1, false), 0);
        assert!(pipeline.prepare(ADDU_1, false).is_none());
        let bytes = postcard::to_allocvec(&pipeline).unwrap();
        let mut restored: Pipeline = postcard::from_bytes(&bytes).unwrap();
        let mut halted = restored.clone();
        let mut restarted = restored.clone();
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
        assert!(keys.insert(Pipeline::default().key()));
        // Move one load through all three ages. Even the oldest stage
        // is visible when the guest stops at the entry.
        for register in 0..32 {
            let mut pipeline = Pipeline::default();
            issue(&mut pipeline, LW_ZERO | (register << 16), false);
            for _ in 0..3 {
                assert!(keys.insert(pipeline.key()));
                issue(&mut pipeline, NOP, false);
            }
        }
        let mut pipeline = Pipeline::default();
        issue(&mut pipeline, LW_1, false);
        assert!(pipeline.prepare(ADDU_1, false).is_none());
        assert!(keys.insert(pipeline.key()));
        let mut restarted = pipeline.clone();
        restarted.restart();
        assert!(keys.insert(restarted.key()));
        pipeline.halt();
        assert!(keys.insert(pipeline.key()));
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
        pipeline = pipeline.prepare(NOP, true).unwrap();
        pipeline.halt();
        assert!(pipeline.prepare(NOP, false).is_some());

        let mut pipeline = Pipeline::default();
        pipeline = pipeline.prepare(LW_1, false).unwrap();
        assert!(pipeline.prepare(ADDU_1, false).is_none());
        assert!(pipeline.prepare(ADDU_1, false).is_none());
        assert!(pipeline.prepare(ADDU_1, false).is_some(), "paid once");
        pipeline.restart();
        assert!(
            pipeline.prepare(ADDU_1, false).is_none(),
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
        while pipeline.prepare(NOP, false).is_none() {
            cycles += 1;
        }
        assert_eq!(cycles, 4 * 7);
    }
}
