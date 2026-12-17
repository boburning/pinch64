// SPDX-License-Identifier: GPL-3.0-or-later

use pinch64_core::{
    ExecutionExit, IntegerIrReport, Machine, PhysicalAddress, RunReport, RunRequest, VirtualAddress,
};
use sha2::{Digest, Sha256};

const ENTRY: u64 = 0xffff_ffff_a000_1000;
const MFHI_R3: u32 = 0x0000_1810;
const MFLO_R4: u32 = 0x0000_2012;

fn program(operations: &[u32], operands: [u64; 2]) -> Vec<u8> {
    let mut image = vec![0; 0x50];
    let setup = [
        0x3c08_a000, // lui r8, $a000
        0xdd01_1040, // ld r1, $1040(r8)
        0xdd02_1048, // ld r2, $1048(r8)
    ];
    for (dst, word) in image
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .zip(setup.iter().chain(operations))
    {
        *dst = word.to_be_bytes();
    }
    image[0x40..0x48].copy_from_slice(&operands[0].to_be_bytes());
    image[0x48..0x50].copy_from_slice(&operands[1].to_be_bytes());
    image
}

fn load(operations: &[u32], operands: [u64; 2]) -> Machine {
    Machine::load_kernel_test_program(
        PhysicalAddress(0x1000),
        VirtualAddress(ENTRY),
        &program(operations, operands),
    )
    .unwrap()
}

fn stop(machine: &mut Machine, offset: u64, budget: u64) -> RunReport {
    machine.run(RunRequest {
        stop_at: Some(VirtualAddress(ENTRY + offset)),
        instruction_budget: budget,
        event_at: None,
    })
}

fn stop_ir(machine: &mut Machine, offset: u64, budget: u64) -> IntegerIrReport {
    machine.run_integer_ir(RunRequest {
        stop_at: Some(VirtualAddress(ENTRY + offset)),
        instruction_budget: budget,
        event_at: None,
    })
}

#[test]
fn multiplication_preserves_both_product_halves_across_restore() {
    // MIPS IV rev. 3.2 Appendix A. Word products split at 32 bits and
    // sign-extend each half, including for MULTU. Doubleword products
    // split at 64 bits without a subsequent width conversion.
    for (instruction, left, right, hi, lo) in [
        (0x0022_0018, 0xffff_ffff_8000_0000, 2, u64::MAX, 0),
        (0x0022_0018, 0x7fff_ffff, 2, 0, 0xffff_ffff_ffff_fffe),
        (0x0022_0019, u64::MAX, u64::MAX, 0xffff_ffff_ffff_fffe, 1),
        // Pinned Nemu VR4300 MULT cases. Swapping the operands changes
        // HI because RT supplies the signed 35-bit multiplier.
        (
            0x0022_0018,
            0x0000_00ee_ffff_ffff,
            0x10,
            0x0eef,
            0xffff_ffff_ffff_fff0,
        ),
        (
            0x0022_0018,
            0x10,
            0x0000_00ee_ffff_ffff,
            0xffff_ffff_ffff_ffef,
            0xffff_ffff_ffff_fff0,
        ),
        (0x0022_0018, 1, 0x0000_0002_0000_0000, 2, 0),
        (
            0x0022_0018,
            1,
            0x0000_0004_0000_0000,
            0xffff_ffff_ffff_fffc,
            0,
        ),
        (0x0022_0018, 1, 0x0000_0008_0000_0000, 0, 0),
        // MULTU takes both low words and still sign-extends the LO word.
        (
            0x0022_0019,
            0x0000_00ee_ffff_ffff,
            0x10,
            0xf,
            0xffff_ffff_ffff_fff0,
        ),
        (
            0x0022_0019,
            0x10,
            0x0000_00ee_ffff_ffff,
            0xf,
            0xffff_ffff_ffff_fff0,
        ),
        (0x0022_001c, 0x8000_0000_0000_0000, 2, u64::MAX, 0),
        (0x0022_001d, u64::MAX, u64::MAX, u64::MAX - 1, 1),
    ] {
        let mut reference = load(&[instruction, MFHI_R3, MFLO_R4], [left, right]);
        let mut machine = Machine::new(VirtualAddress(0));
        machine.restore(&reference.snapshot());
        let prefix = stop_ir(&mut machine, 16, 4);
        assert_eq!(prefix.run, stop(&mut reference, 16, 4));
        assert_eq!(
            prefix.run,
            RunReport {
                exit: ExecutionExit::ReachedPc,
                retired: 4,
            }
        );
        assert_eq!(machine.state_digest(), reference.state_digest());
        let snapshot = machine.snapshot();
        let expected = stop(&mut reference, 24, 2);
        for _ in 0..2 {
            let mut restored = Machine::new(VirtualAddress(0));
            restored.restore(&snapshot);
            let result = stop_ir(&mut restored, 24, 2);
            assert_eq!(result.run, expected);
            assert_eq!(result.run.exit, ExecutionExit::ReachedPc);
            let cpu = restored.observe_cpu();
            assert_eq!(cpu.register(3), Some(hi), "word {instruction:08x}: HI");
            assert_eq!(cpu.register(4), Some(lo), "word {instruction:08x}: LO");
            assert_eq!(restored.state_digest(), reference.state_digest());
            assert_eq!(result.ir_retired, 2);
        }
        assert_eq!(prefix.ir_retired, 4);
    }
}

#[test]
fn hi_lo_transfers_preserve_full_width_and_suppress_zero_writes() {
    let hi = 0x0123_4567_89ab_cdef;
    let lo = 0xfedc_ba98_7654_3210;
    let mut machine = load(
        &[
            0x0020_0011, // mthi r1
            0x0040_0013, // mtlo r2
            0x0000_0010, // mfhi zero
            MFHI_R3,
            MFLO_R4,
        ],
        [hi, lo],
    );
    let mut mixed = Machine::new(VirtualAddress(0));
    mixed.restore(&machine.snapshot());
    let result = stop_ir(&mut mixed, 32, 8);
    assert_eq!(result.run, stop(&mut machine, 32, 8));
    assert_eq!(
        result.run,
        RunReport {
            exit: ExecutionExit::ReachedPc,
            retired: 8
        }
    );
    assert_eq!(mixed.state_digest(), machine.state_digest());
    let cpu = mixed.observe_cpu();
    assert_eq!(cpu.register(0), Some(0));
    assert_eq!(cpu.register(3), Some(hi));
    assert_eq!(cpu.register(4), Some(lo));
    assert_eq!(result.ir_retired, 8);
}

#[test]
fn extra_register_fields_do_not_supply_move_values() {
    let hi = 0x0123_4567_89ab_cdef;
    let lo = 0xfedc_ba98_7654_3210;
    let mut reference = load(
        &[
            0x0020_1011, // mthi r1, extra rd=r2 must preserve r2
            0x0041_0013, // mtlo r2, extra rt=r1
            0x0040_1810, // mfhi r3, extra rs=r2
            0x0001_2012, // mflo r4, extra rt=r1
            0x3c25_8001, // lui r5, $8001 with rs=r1
            0x3c46_1234, // lui r6, $1234 with rs=r2
        ],
        [hi, lo],
    );
    let mut ir = Machine::new(VirtualAddress(0));
    ir.restore(&reference.snapshot());
    let result = stop_ir(&mut ir, 36, 9);
    assert_eq!(result.run, stop(&mut reference, 36, 9));
    assert_eq!(result.run.exit, ExecutionExit::ReachedPc);
    assert_eq!(result.ir_retired, 9);
    assert_eq!(ir.state_digest(), reference.state_digest());
    let cpu = reference.observe_cpu();
    for (i, value) in (1..).zip([hi, lo, hi, lo, 0xffff_ffff_8001_0000, 0x1234_0000]) {
        assert_eq!(cpu.register(i), Some(value));
    }
}

#[test]
fn reserved_encodings_and_legacy_profiles_exit_before_multiplication() {
    for (word, inputs) in [
        (0x0022_0058, [0x0000_0001_8000_0000, 2]), // reserved MULT shift
        (0x0022_0819, [2, 2]),                     // reserved MULTU rd
    ] {
        let mut machine = load(&[word], inputs);
        assert_eq!(stop(&mut machine, 12, 3).exit, ExecutionExit::ReachedPc);
        let before = machine.state_digest();
        let report = stop_ir(&mut machine, 16, 1);
        assert_eq!(
            report.run,
            RunReport {
                exit: ExecutionExit::UnsupportedInstruction { word },
                retired: 0
            }
        );
        assert_eq!(report.ir_retired, 0);
        assert_eq!(machine.state_digest(), before);
    }

    for word in [0x0022_0018, 0x0022_0019] {
        let base = program(&[word], [2, 3]);
        for mut legacy in [
            Machine::load_test_program(PhysicalAddress(0x1000), VirtualAddress(ENTRY), &base)
                .unwrap(),
            Machine::load_m1_program(PhysicalAddress(0x1000), VirtualAddress(ENTRY), &base)
                .unwrap(),
        ] {
            assert_eq!(
                stop_ir(&mut legacy, 16, 4).run,
                RunReport {
                    exit: ExecutionExit::UnsupportedInstruction { word },
                    retired: 3,
                }
            );
        }
    }
}

const DIV: u32 = 0x0022_001a;
const DIVU: u32 = 0x0022_001b;
const DDIV: u32 = 0x0022_001e;
const DDIVU: u32 = 0x0022_001f;
const WORD_MIN: u64 = 0xffff_ffff_8000_0000;
const DOUBLE_MIN: u64 = 0x8000_0000_0000_0000;

// MIPS IV rev. 3.2 Appendix A and the directed VR4300 expectations in
// nemu64-test 9a8b9f7d src/tests/arithmetic/div.rs for zero and min / -1.
#[test]
fn division_preserves_quotient_and_remainder_across_restore() {
    for (word, dividend, divisor, hi, lo) in [
        (DIV, -17i64 as u64, 5, -2i64 as u64, -3i64 as u64),
        (DIV, 17, -5i64 as u64, 2, -3i64 as u64),
        (DIV, -17i64 as u64, -5i64 as u64, -2i64 as u64, 3),
        // NEC p. 416 and pinned ares agree on signed low-word RS with a
        // sign-extended divisor. These literals distinguish upper-word and
        // zero-extension mistakes, including both zero-divide signs.
        (DIV, 0x0000_0000_ffff_ffef, 5, -2i64 as u64, -3i64 as u64),
        (DIV, 0x8000_0000_0000_0011, -5i64 as u64, 2, -3i64 as u64),
        (DIV, 0x1234_5678_8000_0000, u64::MAX, 0, WORD_MIN),
        (DIV, 0x0000_0000_8000_0000, 0, WORD_MIN, 1),
        (DIV, 0x8000_0000_0000_0003, 0, 3, u64::MAX),
        // Matching signs. Truncating RT to 35 bits would give 18 / 2
        // in the first case and to 32 bits would give 3 / 0 in the second.
        (DIV, 18, 0x8_0000_0002, 18, 0),
        (DIV, 3, 0x1_0000_0000, 3, 0),
        (DIV, 0x8000_0000, 0xffff_fff7_ffff_fffe, WORD_MIN, 0),
        // Both measured pairs from Thar0/N64-IntegerMulDiv-Test
        // ba98a31f README, with the divisor's sign bits disagreeing.
        (DIV, 18, 0xffff_fffe, 0x5555_5568, 0xffff_ffff_aaaa_aaab),
        (DIV, 18, 0x8000_0000_3333_3333, 0x1111_1123, 0x5555_5555),
        // Inferred cases. Invert the dividend sign, vary its high word,
        // exercise repeated digits, and approach the unresolved boundary.
        (
            DIV,
            0x8000_0000,
            0x1_ffff_ffff,
            0xffff_ffff_d555_5555,
            0x5555_5555,
        ),
        (
            DIV,
            0x1234_5678_0000_0012,
            0x9400_0000_0000_0007,
            0xffff_ffff_a857_a86c,
            0x55aa_55aa,
        ),
        (DIV, 31, 0xffff_ffe8_0000_0030, 0x2f, 0x5555_5555),
        (
            DIV,
            0x0400_0000,
            0x9e79_e79e_79e7_9e7a,
            0xffff_ffff_efef_befc,
            0x52aa_aaaa,
        ),
        (DIVU, u64::MAX, 2, 1, 0x7fff_ffff),
        (DIVU, u64::MAX, 1, 0, u64::MAX),
        (DIVU, u64::MAX - 1, u64::MAX, u64::MAX - 1, 0),
        // NEC p. 418 uses both low words for DIVU. The HI and LO outputs
        // are each sign-extended, even though the operands are unsigned.
        (
            DIVU,
            0x0123_4567_ffff_ffff,
            0x89ab_cdef_0000_0002,
            1,
            0x7fff_ffff,
        ),
        (
            DIVU,
            0x0000_0000_8000_0000,
            0x0000_0001_0000_0001,
            0,
            WORD_MIN,
        ),
        (
            DIVU,
            0x1111_2222_f123_4567,
            0x3333_4444_ffff_ffff,
            0xffff_ffff_f123_4567,
            0,
        ),
        // Pinned ares tests the low-word divisor for zero.
        (
            DIVU,
            0x1111_2222_f123_4567,
            0x3333_4444_0000_0000,
            0xffff_ffff_f123_4567,
            u64::MAX,
        ),
        (DDIV, -17i64 as u64, 5, -2i64 as u64, -3i64 as u64),
        (DDIV, 0x1_0000_0001, 256, 1, 0x0100_0000),
        (DDIVU, u64::MAX, 2, 1, 0x7fff_ffff_ffff_ffff),
        (DDIVU, u64::MAX - 1, u64::MAX, u64::MAX - 1, 0),
        (DIV, 0, 0, 0, u64::MAX),
        (DIV, 3, 0, 3, u64::MAX),
        (DIV, -3i64 as u64, 0, -3i64 as u64, 1),
        (DIVU, WORD_MIN, 0, WORD_MIN, u64::MAX),
        (DDIV, 0, 0, 0, u64::MAX),
        (DDIV, 0x1_0000_0003, 0, 0x1_0000_0003, u64::MAX),
        (DDIV, DOUBLE_MIN + 3, 0, DOUBLE_MIN + 3, 1),
        (DDIVU, DOUBLE_MIN, 0, DOUBLE_MIN, u64::MAX),
        (DIV, WORD_MIN, u64::MAX, 0, WORD_MIN),
        (DDIV, DOUBLE_MIN, u64::MAX, 0, DOUBLE_MIN),
    ] {
        let mut reference = load(&[word, MFHI_R3, MFLO_R4], [dividend, divisor]);
        let mut machine = Machine::new(VirtualAddress(0));
        machine.restore(&reference.snapshot());
        let prefix = stop_ir(&mut machine, 16, 4);
        assert_eq!(prefix.run, stop(&mut reference, 16, 4));
        assert_eq!(
            prefix.run,
            RunReport {
                exit: ExecutionExit::ReachedPc,
                retired: 4,
            }
        );
        assert_eq!(machine.state_digest(), reference.state_digest());
        let snapshot = machine.snapshot();
        let expected = stop(&mut reference, 24, 2);
        for _ in 0..2 {
            let mut restored = Machine::new(VirtualAddress(0));
            restored.restore(&snapshot);
            let result = stop_ir(&mut restored, 24, 2);
            assert_eq!(result.run, expected);
            assert_eq!(result.run.exit, ExecutionExit::ReachedPc);
            let cpu = restored.observe_cpu();
            assert_eq!(cpu.register(3), Some(hi), "word {word:08x}: HI");
            assert_eq!(cpu.register(4), Some(lo), "word {word:08x}: LO");
            assert_eq!(restored.state_digest(), reference.state_digest());
            assert_eq!(result.ir_retired, 2);
        }
        assert_eq!(prefix.ir_retired, 4);
    }
}

#[test]
fn signed_division_reproduces_the_recorded_vr4300_random_sweep() {
    // Thar0's CC0 generator (ba98a31f), with reversed seeds and one
    // advance before the first pair in div_data.bin (fca9f406). The
    // digest is from the hardware file itself. See docs/TESTING.md.
    let next = |n: u64| {
        n.wrapping_mul(2_862_933_555_777_941_757)
            .wrapping_add(3_037_000_493)
    };
    let (mut rs, mut rt) = (2, 65_521);
    let mut digest = Sha256::new();
    for row in 26..16_384 {
        rs = next(rs);
        rt = next(rt);
        let mut machine = load(&[DIV, MFLO_R4, MFHI_R3], [rs, rt]);
        let report = stop(&mut machine, 24, 6);
        assert_eq!(report.exit, ExecutionExit::ReachedPc, "row {row}");
        let cpu = machine.observe_cpu();
        for index in [1, 2, 4, 3] {
            digest.update(cpu.register(index).unwrap().to_be_bytes());
        }
    }
    let recorded = [
        0x99, 0x61, 0x3f, 0x9e, 0x70, 0xe2, 0x64, 0xe5, 0x85, 0x49, 0x46, 0x12, 0x9c, 0xa9, 0xe0,
        0x7f, 0x1f, 0x70, 0x98, 0xfe, 0x4a, 0x86, 0xe4, 0xb6, 0x5c, 0xcd, 0xf7, 0x41, 0x44, 0x01,
        0xae, 0x4c,
    ];
    let actual: [u8; 32] = digest.finalize().into();
    assert_eq!(actual, recorded);
}

#[test]
fn uncovered_division_inputs_exit_without_touching_hi_lo() {
    for (word, inputs) in [
        // At and across the last-digit boundary, then an earlier one.
        (DIV, [32, 0xffff_ffe8_0000_0030]),
        (DIV, [33, 0xffff_ffe8_0000_0030]),
        (DIV, [0x0800_0000, 0x9e79_e79e_79e7_9e7a]),
        (DIV, [0x0c00_0000, 0x9e79_e79e_79e7_9e7a]),
        (DIV | 0x40, [2, 2]),
        (DIVU | 0x0800, [2, 2]),
        (DDIV | 0x40, [2, 2]),
        (DDIVU | 0x0800, [2, 2]),
    ] {
        let mut machine = load(&[0x0020_0011, 0x0040_0013, word], inputs);
        assert_eq!(stop(&mut machine, 20, 5).exit, ExecutionExit::ReachedPc);
        let before = machine.state_digest();
        assert_eq!(
            stop(&mut machine, 24, 1),
            RunReport {
                exit: ExecutionExit::UnsupportedInstruction { word },
                retired: 0,
            }
        );
        assert_eq!(machine.state_digest(), before);
        let report = stop_ir(&mut machine, 24, 1);
        assert_eq!(
            report.run,
            RunReport {
                exit: ExecutionExit::UnsupportedInstruction { word },
                retired: 0
            }
        );
        assert_eq!(report.ir_retired, 0);
        assert_eq!(machine.state_digest(), before);
    }
    for word in [DIV, DIVU, DDIV, DDIVU] {
        let image = program(&[word], [4, 3]);
        for mut machine in [
            Machine::load_test_program(PhysicalAddress(0x1000), VirtualAddress(ENTRY), &image)
                .unwrap(),
            Machine::load_m1_program(PhysicalAddress(0x1000), VirtualAddress(ENTRY), &image)
                .unwrap(),
        ] {
            assert_eq!(stop(&mut machine, 12, 3).exit, ExecutionExit::ReachedPc);
            let before = machine.state_digest();
            assert_eq!(
                stop(&mut machine, 16, 1),
                RunReport {
                    exit: ExecutionExit::UnsupportedInstruction { word },
                    retired: 0,
                }
            );
            assert_eq!(machine.state_digest(), before);
        }
    }
}
