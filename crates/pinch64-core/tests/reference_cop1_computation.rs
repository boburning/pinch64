// SPDX-License-Identifier: GPL-3.0-or-later

use pinch64_core::{
    ExecutionExit, Machine, PhysicalAddress, RunReport, RunRequest, VirtualAddress,
};

const ENTRY: u64 = 0xffff_ffff_a000_1000;
const VECTOR: VirtualAddress = VirtualAddress(0xffff_ffff_8000_0180);
const CONDITION: u32 = 1 << 23;
const INVALID_CAUSE_AND_FLAG: u32 = 0x0001_0040;
const PREPARE: [u32; 6] = [
    0x3c08_a000, // lui t0, $a000
    0xdd01_2000, // ld at, $2000(t0)
    0xdd02_2008, // ld v0, $2008(t0)
    0x3c04_2400, // lui a0, $2400 (CU1 and FR)
    0x4084_6000, // mtc0 a0, Status
    0x44a1_0000, // dmtc1 at, f0
];
const READ_FCSR: u32 = 0x4445_f800; // cfc1 a1, FCSR

fn load(words: &[u32], operands: [u64; 2]) -> Machine {
    let mut image = vec![0; 0x2010];
    let handler = [
        READ_FCSR,
        0x4006_6800, // mfc0 a2, Cause
        0x4007_7000, // mfc0 a3, EPC
        0x4429_1000, // dmfc1 t1, f2 (unary destination before retry)
    ];
    for (address, code) in [(0x180, handler.as_slice()), (0x1000, words)] {
        for (target, word) in image[address..].as_chunks_mut::<4>().0.iter_mut().zip(code) {
            *target = word.to_be_bytes();
        }
    }
    for (bytes, operand) in image[0x2000..]
        .as_chunks_mut::<8>()
        .0
        .iter_mut()
        .zip(operands)
    {
        *bytes = operand.to_be_bytes();
    }
    Machine::load_kernel_test_program(PhysicalAddress(0), VirtualAddress(ENTRY), &image).unwrap()
}

fn run(machine: &mut Machine, stop_at: Option<VirtualAddress>, budget: u64) -> RunReport {
    machine.run(RunRequest {
        stop_at,
        instruction_budget: budget,
        event_at: None,
    })
}

fn compare_program(compare: u32, fcsr: u32) -> Vec<u32> {
    [
        PREPARE.as_slice(),
        &[
            0x44a2_1000, // dmtc1 v0, f2
            0x3c04_0000 | (fcsr >> 16),
            0x3484_0000 | (fcsr & 0xffff),
            0x44c4_f800, // ctc1 a0, FCSR
            0,
            0,
            compare,
            READ_FCSR,
        ],
    ]
    .concat()
}

#[test]
fn compare_predicates_order_raw_values_and_report_masked_invalid() {
    // Each 16-bit bitmap gives the predicates that are true or raise
    // masked Invalid. Expectations use NEC C.cond and pinned nemu64-test
    // compare cases. Bit 0 is C.F and bit 15 is C.NGT.
    let cases = [
        (0x4602_0030, [0x8000_0000, 0], 0xcccc_u16, 0u16), // signed zeros
        (0x4602_0030, [0x8000_0001, 0x0000_0001], 0xf0f0, 0), // subnormals
        (0x4602_0030, [0x807f_ffff, 0x8000_0001], 0xf0f0, 0), // negative magnitude reverses
        (0x4602_0030, [0x7f80_0000, 0x3f80_0000], 0, 0),   // infinity > 1
        (0x4602_0030, [0x7f80_0001, 0x3f80_0000], 0xaaaa, 0xff00),
        (0x4602_0030, [0x3f80_0000, 0xffc0_1234], 0xaaaa, 0xffff),
        (0x4622_0030, [0x8000_0000_0000_0000, 0], 0xcccc, 0),
        (0x4622_0030, [0x8000_0000_0000_0001, 1], 0xf0f0, 0),
        (
            0x4622_0030,
            [0xbff0_0000_0000_0000, 0xc000_0000_0000_0000],
            0,
            0,
        ), // -1 > -2
        (
            0x4622_0030,
            [0x7ff0_0000_0000_0000, 0x3ff0_0000_0000_0000],
            0,
            0,
        ),
        (
            0x4622_0030,
            [0x7ff0_0000_0000_0001, 0x3ff0_0000_0000_0000],
            0xaaaa,
            0xff00,
        ),
        (
            0x4622_0030,
            [0x3ff0_0000_0000_0000, 0xfff8_0000_1234_abcd],
            0xaaaa,
            0xffff,
        ),
    ];
    for (base, operands, truth, invalid) in cases {
        for predicate in 0..16 {
            let word = base | predicate;
            // Seed FS, condition, a stale Overflow cause, sticky Inexact and RM=1.
            let words = compare_program(word, 0x0180_4005);
            let mut machine = load(&words, operands);
            let end = VirtualAddress(ENTRY + 4 * words.len() as u64);
            assert_eq!(
                run(&mut machine, Some(end), words.len() as u64),
                RunReport {
                    exit: ExecutionExit::ReachedPc,
                    retired: words.len() as u64
                },
                "word {word:08x}, operands {operands:016x?}"
            );
            let mut expected = 0x0100_0005;
            if truth & (1 << predicate) != 0 {
                expected |= CONDITION;
            }
            if invalid & (1 << predicate) != 0 {
                expected |= INVALID_CAUSE_AND_FLAG;
            }
            assert_eq!(
                machine.observe_cpu().register(5),
                Some(u64::from(expected)),
                "word {word:08x}, operands {operands:016x?}"
            );
        }
    }
}

#[test]
fn enabled_invalid_compare_preserves_condition_and_delivers_precise_fpe() {
    for (compare, operands) in [
        (0x4602_0031, [0x7fc0_0001, 1]),
        (0x4622_0031, [1, 0x7ff8_0000_0000_0001]),
    ] {
        for condition in [0, CONDITION] {
            let words = compare_program(compare, condition | 0x0100_4805);
            let mut machine = load(&words, operands);
            let before = words.len() as u64 - 2;
            assert_eq!(run(&mut machine, None, before).retired, before);
            let cpu_before = machine.observe_cpu();
            assert_eq!(
                run(&mut machine, None, 1),
                RunReport {
                    exit: ExecutionExit::FloatingPointExceptionDelivered,
                    retired: 0
                }
            );
            let cpu = machine.observe_cpu();
            assert_eq!(cpu.pc, VECTOR);
            assert_eq!(cpu.time, cpu_before.time);
            assert_eq!(cpu.registers(), cpu_before.registers());
            assert_eq!(run(&mut machine, None, 3).retired, 3);
            let cpu = machine.observe_cpu();
            assert_eq!(cpu.register(5), Some(u64::from(condition | 0x0101_0805)));
            assert_eq!(cpu.register(6), Some(0x3c));
            assert_eq!(cpu.register(7), Some(cpu_before.pc.0));
        }
    }
}

#[test]
fn fr_clear_single_compare_uses_even_fs_and_exact_ft() {
    // nemu64-test ComparisonInHalfModeWithOddRegisters distinguishes the
    // two raw sources. C.EQ.S f1, f1 sees f0 on the left and f1 on the right.
    let words = [
        PREPARE.as_slice(),
        &[
            0x44a2_0800, // dmtc1 v0, f1 (full mode)
            0x3c04_2000, // lui a0, $2000 (CU1, FR clear)
            0x4084_6000, // mtc0 a0, Status
            0,
            0,
            0x4601_0832, // c.eq.s f1, f1
            0x4446_f800, // cfc1 a2, FCSR
            0x4601_0834, // c.olt.s f1, f1
            READ_FCSR,
        ],
    ]
    .concat();
    let mut machine = load(&words, [0xabcd_1234_3f80_0000, 0x9876_eedc_4000_0000]);
    assert_eq!(
        run(&mut machine, None, words.len() as u64).retired,
        words.len() as u64
    );
    assert_eq!(machine.observe_cpu().register(6), Some(0));
    assert_eq!(
        machine.observe_cpu().register(5),
        Some(u64::from(CONDITION))
    );
}

#[test]
fn compare_condition_drives_a_guest_branch_with_its_delay_slot() {
    let mut words = compare_program(0x4602_0032, 0); // c.eq.s f0, f2
    words.extend([
        0x4501_0002, // bc1t +2 after the intervening cfc1
        0x3407_0001, // ori a3, zero, 1 (delay slot)
        0x3406_0001, // ori a2, zero, 1 (fall-through only)
        0,
    ]);
    let mut machine = load(&words, [0x8000_0000, 0]);
    let stop = VirtualAddress(ENTRY + 4 * words.len() as u64);
    assert_eq!(
        run(&mut machine, Some(stop), words.len() as u64),
        RunReport {
            exit: ExecutionExit::ReachedPc,
            retired: words.len() as u64 - 1
        }
    );
    let cpu = machine.observe_cpu();
    assert_eq!(cpu.register(5), Some(u64::from(CONDITION)));
    assert_eq!(cpu.register(6), Some(0));
    assert_eq!(cpu.register(7), Some(1));
}

#[test]
fn fr_clear_double_compare_covers_even_names_and_stops_before_odd_names() {
    for word in [0x4622_0832, 0x4623_0032] {
        // odd fs or odd ft
        let words = [
            PREPARE.as_slice(),
            &[
                0x44a2_1000, // dmtc1 v0, f2 (full mode)
                0x3c04_2000, // lui a0, $2000 (CU1, FR clear)
                0x4084_6000, // mtc0 a0, Status
                0,
                0,
                0x4622_0032, // c.eq.d f0, f2
                READ_FCSR,
                word,
            ],
        ]
        .concat();
        let mut machine = load(&words, [0x3ff0_0000_0000_0000; 2]);
        let before_odd = words.len() as u64 - 1;
        assert_eq!(run(&mut machine, None, before_odd).retired, before_odd);
        assert_eq!(
            machine.observe_cpu().register(5),
            Some(u64::from(CONDITION))
        );
        let digest = machine.state_digest();
        assert_eq!(
            run(&mut machine, None, 1),
            RunReport {
                exit: ExecutionExit::UnsupportedInstruction { word },
                retired: 0
            }
        );
        assert_eq!(machine.state_digest(), digest);
    }
}

fn sign_program(instruction: u32, fcsr: u32) -> Vec<u32> {
    let mut program = compare_program(instruction, fcsr);
    program.push(0x4429_1000); // dmfc1 t1, f2
    program
}

#[test]
fn abs_and_neg_apply_guest_sign_semantics_and_masked_invalid_payload() {
    // NEC ABS.fmt/NEG.fmt and pinned nemu64-test AbsS/AbsD/NegS/NegD.
    // FPR f2 has a nonzero high word before every single result.
    let cases = [
        (0x4600_0085, 0xdead_beef_8000_0000, 0, false), // abs.s -0
        (0x4600_0087, 0xdead_beef_0000_0000, 0x8000_0000, false), // neg.s +0
        (0x4600_0087, 0xff80_0000, 0x7f80_0000, false), // neg.s -inf
        (0x4600_0085, 0x8080_0000, 0x0080_0000, false), // abs.s -min normal
        (0x4600_0085, 0xffc0_0123, 0x7fbf_ffff, true),  // abs.s masked Invalid
        (0x4600_0087, 0xffc0_0123, 0x7fbf_ffff, true),  // neg.s masked Invalid
        (0x4620_0085, 0x8000_0000_0000_0000, 0, false),
        (0x4620_0087, 0, 0x8000_0000_0000_0000, false),
        (
            0x4620_0085,
            0xfff0_0000_0000_0000,
            0x7ff0_0000_0000_0000,
            false,
        ),
        (
            0x4620_0087,
            0x0010_0000_0000_0000,
            0x8010_0000_0000_0000,
            false,
        ),
        (
            0x4620_0085,
            0xfff8_0000_0000_0123,
            0x7ff7_ffff_ffff_ffff,
            true,
        ),
        (
            0x4620_0087,
            0xfff8_0000_0000_0123,
            0x7ff7_ffff_ffff_ffff,
            true,
        ),
    ];
    for (word, operand, expected, invalid) in cases {
        let words = sign_program(word, 0x0180_4005);
        let mut machine = load(&words, [operand, 0x1234_5678_9abc_def0]);
        let stop = VirtualAddress(ENTRY + 4 * words.len() as u64);
        assert_eq!(
            run(&mut machine, Some(stop), words.len() as u64),
            RunReport {
                exit: ExecutionExit::ReachedPc,
                retired: words.len() as u64
            },
            "word {word:08x}, operand {operand:016x}"
        );
        let mut expected_fcsr = 0x0180_0005;
        if invalid {
            expected_fcsr |= INVALID_CAUSE_AND_FLAG;
        }
        let cpu = machine.observe_cpu();
        assert_eq!(
            cpu.register(9),
            Some(expected),
            "word {word:08x}, operand {operand:016x}"
        );
        assert_eq!(cpu.register(5), Some(u64::from(expected_fcsr)));
    }
}

#[test]
fn abs_and_neg_fpe_keep_the_destination_and_record_the_current_cause() {
    const SENTINEL: u64 = 0x1234_5678_9abc_def0;
    for (word, operand, enable, cause) in [
        (0x4600_0085, 1, 0, 0x0002_0000), // abs.s subnormal with FS set
        (0x4600_0087, 0x7f80_0001, 0, 0x0002_0000), // neg.s low leading NaN
        (0x4600_0085, 0x7fc0_0123, 0x800, 0x0001_0000), // abs.s enabled Invalid
        (0x4620_0085, 0x8000_0000_0000_0001, 0, 0x0002_0000),
        (0x4620_0087, 0x7ff0_0000_0000_0123, 0, 0x0002_0000),
        (0x4620_0087, 0x7ff8_0000_0000_0123, 0x800, 0x0001_0000),
    ] {
        let words = sign_program(word, 0x0180_4005 | enable);
        let mut machine = load(&words, [operand, SENTINEL]);
        let before = words.len() as u64 - 3;
        assert_eq!(run(&mut machine, None, before).retired, before);
        let saved = machine.observe_cpu();
        assert_eq!(
            run(&mut machine, None, 1),
            RunReport {
                exit: ExecutionExit::FloatingPointExceptionDelivered,
                retired: 0
            },
            "word {word:08x}, operand {operand:016x}"
        );
        assert_eq!(machine.observe_cpu().pc, VECTOR);
        assert_eq!(machine.observe_cpu().time, saved.time);
        assert_eq!(run(&mut machine, None, 4).retired, 4);
        let cpu = machine.observe_cpu();
        assert_eq!(
            cpu.register(5),
            Some(u64::from(0x0180_0005 | enable | cause))
        );
        assert_eq!(cpu.register(6), Some(0x3c));
        assert_eq!(cpu.register(7), Some(saved.pc.0));
        assert_eq!(cpu.register(9), Some(SENTINEL));
    }
}

#[test]
fn fr_clear_sign_instructions_read_even_source_and_write_exact_destination() {
    // Pinned UpperBitsOf32BitOperationHalf and the double mode case read
    // odd names after changing back to full width.
    let words = [
        PREPARE.as_slice(),
        &[
            0x44a2_0800, // dmtc1 v0, f1
            0x44a2_2000, // dmtc1 v0, f4
            0x44a2_3000, // dmtc1 v0, f6
            0x3c04_2000, // lui a0, $2000 (CU1, FR clear)
            0x4084_6000, // mtc0 a0, Status
            0,
            0,
            0x4600_0945, // abs.s f5, f1
            0x4620_09c7, // neg.d f7, f1
            0x3c04_2400, // lui a0, $2400 (CU1 and FR)
            0x4084_6000, // mtc0 a0, Status
            0,
            0,
            0x4424_2000, // dmfc1 a0, f4
            0x4425_2800, // dmfc1 a1, f5
            0x4426_3000, // dmfc1 a2, f6
            0x4427_3800, // dmfc1 a3, f7
        ],
    ]
    .concat();
    let mut machine = load(&words, [0xbff0_0000_bf80_0000, 0x4010_0000_4080_0000]);
    assert_eq!(
        run(&mut machine, None, words.len() as u64).retired,
        words.len() as u64
    );
    let cpu = machine.observe_cpu();
    assert_eq!(cpu.register(4), Some(0x4010_0000_4080_0000));
    assert_eq!(cpu.register(5), Some(0x3f80_0000));
    assert_eq!(cpu.register(6), Some(0x4010_0000_4080_0000));
    assert_eq!(cpu.register(7), Some(0x3ff0_0000_bf80_0000));
}
