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

const READ_EXCEPTION: [u32; 5] = [
    READ_FCSR,
    0x4006_6800, // mfc0 a2, Cause
    0x4007_7000, // mfc0 a3, EPC
    0x4429_1000, // dmfc1 t1, f2 (unary destination before retry)
    0x442a_0000, // dmfc1 t2, f0 (source)
];

fn load(words: &[u32], operands: [u64; 2]) -> Machine {
    load_with_handler(words, operands, &READ_EXCEPTION)
}

fn load_with_handler(words: &[u32], operands: [u64; 2], handler: &[u32]) -> Machine {
    let mut image = vec![0; 0x2010];
    for (address, code) in [(0x180, handler), (0x1000, words)] {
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
            let before = words.len() as u64 - 2;
            assert_eq!(run(&mut machine, None, before).retired, before);
            let mut mixed = Machine::new(VirtualAddress(0));
            mixed.restore(&machine.snapshot());
            let end = VirtualAddress(ENTRY + 4 * words.len() as u64);
            let result = mixed.run_integer_ir(RunRequest {
                stop_at: Some(end),
                instruction_budget: 2,
                event_at: None,
            });
            assert_eq!(result.run, run(&mut machine, Some(end), 2));
            assert_eq!(
                result.run,
                RunReport {
                    exit: ExecutionExit::ReachedPc,
                    retired: 2
                }
            );
            assert_eq!(mixed.state_digest(), machine.state_digest());
            let mut expected = 0x0100_0005;
            if truth & (1 << predicate) != 0 {
                expected |= CONDITION;
            }
            if invalid & (1 << predicate) != 0 {
                expected |= INVALID_CAUSE_AND_FLAG;
            }
            assert_eq!(
                mixed.observe_cpu().register(5),
                Some(u64::from(expected)),
                "word {word:08x}, operands {operands:016x?}"
            );
            assert_eq!(result.ir_retired, 2, "word {word:08x}");
        }
    }
}

#[test]
fn enabled_invalid_compare_preserves_condition_and_delivers_precise_fpe() {
    for (compare, operands) in [
        (0x4602_0031, [0x7fc0_0001, 1]),
        (0x4622_0031, [1, 0x7ff8_0000_0000_0001]),
    ] {
        for (condition, slot) in [(0, false), (CONDITION, false), (0, true), (CONDITION, true)] {
            let mut words = compare_program(compare, condition | 0x0100_4805);
            let before = words.len() - 2;
            if slot {
                words[before - 1] = 0x1000_0001; // beq zero, zero, +1
            }
            let mut machine = load(&words, operands);
            assert_eq!(
                run(&mut machine, None, before as u64).retired,
                before as u64
            );
            let cpu_before = machine.observe_cpu();
            assert_eq!(cpu_before.delay_slot.is_some(), slot);
            let mut mixed = Machine::new(VirtualAddress(0));
            mixed.restore(&machine.snapshot());
            let report = mixed.run_integer_ir(RunRequest {
                stop_at: None,
                instruction_budget: 1,
                event_at: None,
            });
            assert_eq!(report.run, run(&mut machine, None, 1));
            assert_eq!(
                report.run,
                RunReport {
                    exit: ExecutionExit::FloatingPointExceptionDelivered,
                    retired: 0,
                }
            );
            assert_eq!(report.ir_retired, 0);
            assert_eq!(mixed.state_digest(), machine.state_digest());
            let cpu = mixed.observe_cpu();
            assert_eq!(cpu.pc, VECTOR);
            assert_eq!(cpu.time, cpu_before.time);
            assert_eq!(cpu.delay_slot, None);
            assert_eq!(cpu.registers(), cpu_before.registers());
            let inspected = mixed.run_integer_ir(RunRequest {
                stop_at: None,
                instruction_budget: 3,
                event_at: None,
            });
            assert_eq!(inspected.run, run(&mut machine, None, 3));
            assert_eq!(inspected.run.retired, 3);
            assert_eq!(mixed.state_digest(), machine.state_digest());
            let cpu = mixed.observe_cpu();
            assert_eq!(cpu.register(5), Some(u64::from(condition | 0x0101_0805)));
            assert_eq!(
                cpu.register(6),
                Some(if slot { 0xffff_ffff_8000_003c } else { 0x3c })
            );
            assert_eq!(cpu.register(7), Some(cpu_before.pc.0 - 4 * u64::from(slot)));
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
    assert_eq!(run(&mut machine, None, 12).retired, 12);
    let mut mixed = Machine::new(VirtualAddress(0));
    mixed.restore(&machine.snapshot());
    let stop = VirtualAddress(ENTRY + 4 * words.len() as u64);
    let result = mixed.run_integer_ir(RunRequest {
        stop_at: Some(stop),
        instruction_budget: 6,
        event_at: None,
    });
    assert_eq!(result.run, run(&mut machine, Some(stop), 6));
    assert_eq!(
        result.run,
        RunReport {
            exit: ExecutionExit::ReachedPc,
            retired: 5,
        }
    );
    let cpu = mixed.observe_cpu();
    assert_eq!(cpu.register(5), Some(u64::from(CONDITION)));
    assert_eq!(cpu.register(6), Some(0));
    assert_eq!(cpu.register(7), Some(1));
    assert_eq!(mixed.state_digest(), machine.state_digest());
    assert_eq!(result.ir_retired, result.run.retired);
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
        let mut mixed = Machine::new(VirtualAddress(0));
        mixed.restore(&machine.snapshot());
        let result = mixed.run_integer_ir(RunRequest {
            stop_at: None,
            instruction_budget: 1,
            event_at: None,
        });
        assert_eq!(result.run, run(&mut machine, None, 1));
        assert_eq!(
            result.run,
            RunReport {
                exit: ExecutionExit::UnsupportedInstruction { word },
                retired: 0
            }
        );
        assert_eq!(result.ir_retired, 0);
        assert_eq!(machine.state_digest(), digest);
        assert_eq!(mixed.state_digest(), digest);
    }
}

fn result_program(instruction: u32, fcsr: u32) -> Vec<u32> {
    let mut program = compare_program(instruction, fcsr);
    program.push(0x4429_1000); // dmfc1 t1, f2
    program
}

#[test]
fn mixed_unary_cop1_operations_preserve_raw_results_and_fcsr_after_restore() {
    // NEC per-instruction descriptions, pinned nemu64-test COP1 results,
    // and the accepted SoftFloat square-root neighbor expectations.
    const UNCHANGED: u64 = 0x0080_4040;
    const EXACT: u64 = 0x0080_0040;
    const INEXACT: u64 = 0x0080_1044;
    for (word, input, output, fcsr) in [
        (
            0x4600_0086,
            0xdead_beef_7fc0_0001,
            0xdead_beef_7fc0_0001,
            UNCHANGED,
        ), // mov.s
        (
            0x4620_0086,
            0x7ff8_1234_c567_89ab,
            0x7ff8_1234_c567_89ab,
            UNCHANGED,
        ), // mov.d
        (0x4600_0085, 0xdead_beef_8000_0000, 0, EXACT), // abs.s -0
        (
            0x4620_0087,
            0x7ff0_0000_0000_0000,
            0xfff0_0000_0000_0000,
            EXACT,
        ), // neg.d +inf
        (0x4600_0084, 0x4000_0000, 0x3fb5_04f3, INEXACT), // sqrt.s 2
        (
            0x4620_0084,
            0x4010_0000_0000_0000,
            0x4000_0000_0000_0000,
            EXACT,
        ), // sqrt.d 4
        // Nonzero ft names the old destination, which differs from fs.
        (0x4602_0084, 0x4080_0000, 0x4000_0000, EXACT), // sqrt.s 4
        (
            0x4622_0085,
            0xc000_0000_0000_0000,
            0x4000_0000_0000_0000,
            EXACT,
        ), // abs.d -2
        (0x4602_0087, 0x4000_0000, 0xc000_0000, EXACT), // neg.s 2
        (
            0x4622_0086,
            0x8800_0000_0000_00ff,
            0x8800_0000_0000_00ff,
            UNCHANGED,
        ), // mov.d
        (0x4602_00a4, 0x4080_0000, 4, EXACT),           // cvt.w.s 4
        (0x4622_00a5, 0xc000_0000_0000_0000, u64::MAX - 1, EXACT), // cvt.l.d -2
        (0x4602_00a1, 0x4000_0000, 0x4000_0000_0000_0000, EXACT), // cvt.d.s 2
        (0x4622_00a0, 0x4000_0000_0000_0000, 0x4000_0000, EXACT), // cvt.s.d 2
        (0x4600_008d, 0xc060_0000, 0x0000_0000_ffff_fffd, INEXACT), // trunc.w.s -3.5
        (
            0x4620_008a,
            0xc008_0000_0000_0000,
            0xffff_ffff_ffff_fffd,
            EXACT,
        ), // ceil.l.d -3
        (
            0x4680_0080 | 0x20,
            0x8811_ffee_ffff_fff7,
            0xc110_0000,
            EXACT,
        ), // cvt.s.w -9
        (
            0x46a0_0080 | 0x21,
            0xffff_ffff_ffff_fff7,
            0xc022_0000_0000_0000,
            EXACT,
        ), // cvt.d.l -9
        (
            0x4600_0080 | 0x21,
            0x3fc0_0000,
            0x3ff8_0000_0000_0000,
            EXACT,
        ), // cvt.d.s 1.5
        (
            0x4620_0080 | 0x20,
            0x3ff8_0000_0000_0000,
            0x3fc0_0000,
            EXACT,
        ), // cvt.s.d 1.5
    ] {
        let words = result_program(word, UNCHANGED as u32);
        let mut reference = load(&words, [input, 0x1122_3344_5566_7788]);
        let before = words.len() as u64 - 3;
        assert_eq!(run(&mut reference, None, before).retired, before);
        let mut mixed = Machine::new(VirtualAddress(0));
        mixed.restore(&reference.snapshot());
        let stop = VirtualAddress(ENTRY + 4 * words.len() as u64);
        let result = mixed.run_integer_ir(RunRequest {
            stop_at: Some(stop),
            instruction_budget: 3,
            event_at: None,
        });
        assert_eq!(result.run, run(&mut reference, Some(stop), 3));
        assert_eq!(
            result.run,
            RunReport {
                exit: ExecutionExit::ReachedPc,
                retired: 3
            }
        );
        assert_eq!(mixed.state_digest(), reference.state_digest());
        let cpu = mixed.observe_cpu();
        assert_eq!(cpu.register(5), Some(fcsr), "word {word:08x}");
        assert_eq!(cpu.register(9), Some(output), "word {word:08x}");
        assert_eq!(result.ir_retired, 3, "word {word:08x}");
    }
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
        let words = result_program(word, 0x0180_4005);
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
        let words = result_program(word, 0x0180_4005 | enable);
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

#[test]
fn fixed_to_float_conversions_extract_signed_operands_and_obey_fcsr_rounding() {
    // NEC CVT.S/CVT.D and pinned nemu64-test CvtS/CvtD.
    // The larger binary64 case is halfway between the last value below
    // 2^55 and 2^55. Single precision has the same tie at 2^24 + 1.
    for (instruction, source, outputs, inexact) in [
        (0x4680_00a0, 0x8811_ffee_ffff_fff7, [0xc110_0000; 4], false), // cvt.s.w -9
        (
            0x4680_00a1,
            0x8811_ffee_ffff_fff7,
            [0xc022_0000_0000_0000; 4],
            false,
        ),
        (
            0x4680_00a0,
            0xdead_beef_0100_0001,
            [0x4b80_0000, 0x4b80_0000, 0x4b80_0001, 0x4b80_0000],
            true,
        ),
        (
            0x4680_00a0,
            0xffff_ffff_feff_ffff,
            [0xcb80_0000, 0xcb80_0000, 0xcb80_0000, 0xcb80_0001],
            true,
        ),
        (0x46a0_00a0, 0xff80_0000_0000_0000, [0xdb00_0000; 4], false), // cvt.s.l -2^55
        (
            0x46a0_00a0,
            0x007f_ffff_ffff_fffe,
            [0x5b00_0000, 0x5aff_ffff, 0x5b00_0000, 0x5aff_ffff],
            true,
        ),
        (
            0x46a0_00a1,
            0x007f_ffff_ffff_fffe,
            [
                0x4360_0000_0000_0000,
                0x435f_ffff_ffff_ffff,
                0x4360_0000_0000_0000,
                0x435f_ffff_ffff_ffff,
            ],
            true,
        ),
        (
            0x46a0_00a1,
            0xff80_0000_0000_0000,
            [0xc360_0000_0000_0000; 4],
            false,
        ),
    ] {
        for (mode, bits) in outputs.into_iter().enumerate() {
            let fcsr = 0x0080_4040 | mode as u32;
            let words = result_program(instruction, fcsr);
            let mut machine = load(&words, [source, 0x1122_3344_5566_7788]);
            let end = VirtualAddress(ENTRY + 4 * words.len() as u64);
            assert_eq!(
                run(&mut machine, Some(end), words.len() as u64),
                RunReport {
                    exit: ExecutionExit::ReachedPc,
                    retired: words.len() as u64
                },
                "word {instruction:08x}, source {source:016x}, mode {mode}"
            );
            assert_eq!(machine.observe_cpu().register(9), Some(bits));
            assert_eq!(
                machine.observe_cpu().register(5),
                Some(0x0080_0040 | mode as u64 | if inexact { 0x1004 } else { 0 })
            );
        }
    }
}

#[test]
fn fixed_to_float_conversion_faults_before_destination_write() {
    for (instruction, source, enable, cause) in [
        (0x46a0_00a0, 0x0080_0000_0000_0000, 0x80, 0x2_0000), // +2^55
        (0x46a0_00a1, 0xff7f_ffff_ffff_ffff, 0, 0x2_0000),    // -2^55 - 1
        (0x4680_00a0, 0x0100_0001, 0x80, 0x1000),             // +2^24 + 1
        (0x46a0_00a1, 0x007f_ffff_ffff_fffe, 0x80, 0x1000),
    ] {
        let initial = 0x1122_3344_5566_7788;
        let words = result_program(instruction, 0x0080_4040 | enable);
        let mut machine = load(&words, [source, initial]);
        let before = words.len() as u64 - 3;
        assert_eq!(run(&mut machine, None, before).retired, before);
        let old = machine.observe_cpu();
        assert_eq!(
            run(&mut machine, None, 1),
            RunReport {
                exit: ExecutionExit::FloatingPointExceptionDelivered,
                retired: 0
            },
        );
        assert_eq!(machine.observe_cpu().pc, VECTOR);
        assert_eq!(machine.observe_cpu().time, old.time);
        assert_eq!(run(&mut machine, None, 4).retired, 4);
        let cpu = machine.observe_cpu();
        assert_eq!(
            cpu.register(5),
            Some(u64::from(0x0080_0040 | enable | cause))
        );
        assert_eq!(cpu.register(6), Some(0x3c));
        assert_eq!(cpu.register(7), Some(old.pc.0));
        assert_eq!(cpu.register(9), Some(initial));
    }
}

#[test]
fn fr_clear_fixed_to_float_conversion_reads_even_source_and_writes_raw_odd_destination() {
    // Pinned Nemu FR-clear conversions ignore the low bit of fs and
    // load fd's raw bits after switching back to FR set.
    let words = [
        PREPARE.as_slice(),
        &[
            0x44a2_0800, // dmtc1 v0, f1
            0x44a2_1000, // dmtc1 v0, f2
            0x44a2_1800, // dmtc1 v0, f3
            0x3c04_2000, // lui a0, $2000 (CU1, FR clear)
            0x4084_6000, // mtc0 a0, Status
            0,
            0,
            0x46a0_08e0, // cvt.s.l f3, f1 (aliases f0)
            0x3c04_2400, // lui a0, $2400 (CU1 and FR)
            0x4084_6000, // mtc0 a0, Status
            0,
            0,
            0x4429_1000, // dmfc1 t1, f2
            0x442a_1800, // dmfc1 t2, f3
        ],
    ]
    .concat();
    let untouched = 0x0000_0011_4170_0000;
    let mut machine = load(&words, [(-9i64) as u64, untouched]);
    let result = run(&mut machine, None, words.len() as u64);
    assert_eq!(result.exit, ExecutionExit::BudgetExhausted);
    assert_eq!(machine.observe_cpu().register(9), Some(untouched));
    assert_eq!(machine.observe_cpu().register(10), Some(0xc110_0000));
}

#[test]
fn add_and_sub_round_under_each_guest_mode() {
    // Exactly halfway cases from 1 + 2^-p and -1 - 2^-p for p=24 or 53.
    // Each result row lists nearest-even, toward zero, +infinity, -infinity.
    let cases = [
        (
            0x4602_0080,
            [0x3f80_0000, 0x3380_0000],
            [0x3f80_0000, 0x3f80_0000, 0x3f80_0001, 0x3f80_0000],
        ),
        (
            0x4602_0081,
            [0xbf80_0000, 0x3380_0000],
            [0xbf80_0000, 0xbf80_0000, 0xbf80_0000, 0xbf80_0001],
        ),
        (
            0x4622_0080,
            [0x3ff0_0000_0000_0000, 0x3ca0_0000_0000_0000],
            [
                0x3ff0_0000_0000_0000,
                0x3ff0_0000_0000_0000,
                0x3ff0_0000_0000_0001,
                0x3ff0_0000_0000_0000,
            ],
        ),
        (
            0x4622_0081,
            [0xbff0_0000_0000_0000, 0x3ca0_0000_0000_0000],
            [
                0xbff0_0000_0000_0000,
                0xbff0_0000_0000_0000,
                0xbff0_0000_0000_0000,
                0xbff0_0000_0000_0001,
            ],
        ),
    ];
    for (instruction, operands, answers) in cases {
        for (rm, answer) in answers.into_iter().enumerate() {
            let initial_fcsr = 0x0080_4040 | rm as u32; // C, sticky Invalid, stale Overflow cause
            let machine = run_binary_result(instruction, operands, initial_fcsr);
            let cpu = machine.observe_cpu();
            assert_eq!(
                cpu.register(9),
                Some(answer),
                "word {instruction:08x}, RM {rm}"
            );
            assert_eq!(
                cpu.register(5),
                Some(0x0080_1044 | rm as u64), // Inexact cause/flag, previous Invalid flag
                "word {instruction:08x}, RM {rm}"
            );
        }
    }
}

fn run_result(instruction: u32, operands: [u64; 2], fcsr: u32) -> Machine {
    let words = result_program(instruction, fcsr);
    let mut machine = load(&words, operands);
    let stop = VirtualAddress(ENTRY + 4 * words.len() as u64);
    assert_eq!(
        run(&mut machine, Some(stop), words.len() as u64),
        RunReport {
            exit: ExecutionExit::ReachedPc,
            retired: words.len() as u64
        },
        "word {instruction:08x}, operands {operands:016x?}, fcsr {fcsr:08x}"
    );
    machine
}

fn run_binary_result(instruction: u32, operands: [u64; 2], fcsr: u32) -> Machine {
    let words = result_program(instruction, fcsr);
    let mut reference = load(&words, operands);
    let before = words.len() as u64 - 3;
    assert_eq!(run(&mut reference, None, before).retired, before);
    let mut mixed = Machine::new(VirtualAddress(0));
    mixed.restore(&reference.snapshot());
    let report = mixed.run_integer_ir(RunRequest {
        stop_at: None,
        instruction_budget: 1,
        event_at: None,
    });
    assert_eq!(report.run, run(&mut reference, None, 1));
    assert_eq!(report.run.exit, ExecutionExit::BudgetExhausted);
    assert_eq!(mixed.state_digest(), reference.state_digest());

    // Read FCSR and the destination using the guest's transfer instructions.
    let stop = VirtualAddress(ENTRY + 4 * words.len() as u64);
    let continued = run(&mut mixed, Some(stop), 2);
    assert_eq!(continued, run(&mut reference, Some(stop), 2));
    assert_eq!(continued.exit, ExecutionExit::ReachedPc);
    assert_eq!(mixed.state_digest(), reference.state_digest());
    assert_eq!(report.ir_retired, 1, "word {instruction:08x}");
    mixed
}

#[test]
fn directed_finite_saturation_distinguishes_inexact_and_overflow() {
    // Both positive results round to the largest finite input with RM=1.
    // The full-ULP sum reaches the first out-of-range power of two.
    let cases = [
        (0x4602_0080, [0x7f7f_ffff, 0x7300_0000], 0x7f7f_ffff, 0x1004),
        (0x4602_0080, [0x7f7f_ffff, 0x7380_0000], 0x7f7f_ffff, 0x5014),
        (0x4602_0081, [0xff7f_ffff, 0x7380_0000], 0xff7f_ffff, 0x5014),
        (
            0x4622_0080,
            [0x7fef_ffff_ffff_ffff, 0x7c90_0000_0000_0000],
            0x7fef_ffff_ffff_ffff,
            0x1004,
        ),
        (
            0x4622_0080,
            [0x7fef_ffff_ffff_ffff, 0x7ca0_0000_0000_0000],
            0x7fef_ffff_ffff_ffff,
            0x5014,
        ),
        (
            0x4622_0081,
            [0xffef_ffff_ffff_ffff, 0x7ca0_0000_0000_0000],
            0xffef_ffff_ffff_ffff,
            0x5014,
        ),
    ];
    for (instruction, operands, expected, status) in cases {
        let machine = run_result(instruction, operands, 1);
        let cpu = machine.observe_cpu();
        assert_eq!(cpu.register(9), Some(expected), "operands {operands:016x?}");
        assert_eq!(
            cpu.register(5),
            Some(status | 1),
            "operands {operands:016x?}"
        );
    }
}

#[test]
fn tiny_sums_follow_guest_flush_rules_and_invalid_uses_guest_nan() {
    // Adjacent normal inputs differ by the minimum subnormal. With FS
    // set, rounding toward the sign produces minimum normal and the
    // other rounding modes produce signed zero.
    for (instruction, operands, outcomes) in [
        (
            0x4602_0081,
            [0x0080_0001, 0x0080_0000],
            [0, 0, 0x0080_0000, 0],
        ),
        (
            0x4622_0081,
            [0x0010_0000_0000_0000, 0x0010_0000_0000_0001],
            [
                0x8000_0000_0000_0000,
                0x8000_0000_0000_0000,
                0x8000_0000_0000_0000,
                0x8010_0000_0000_0000,
            ],
        ),
    ] {
        for (rm, expected) in outcomes.into_iter().enumerate() {
            let machine = run_result(instruction, operands, 0x0100_0000 | rm as u32);
            let cpu = machine.observe_cpu();
            assert_eq!(cpu.register(9), Some(expected));
            assert_eq!(cpu.register(5), Some(0x0100_300c | rm as u64));
        }
    }
    for (instruction, operands, nan) in [
        (0x4602_0080, [0x7f80_0000, 0xff80_0000], 0x7fbf_ffff),
        (0x4602_0081, [0x7fc0_0001, 0x3f80_0000], 0x7fbf_ffff),
        (
            0x4622_0081,
            [0x7ff0_0000_0000_0000, 0x7ff0_0000_0000_0000],
            0x7ff7_ffff_ffff_ffff,
        ),
    ] {
        let machine = run_result(instruction, operands, 0);
        assert_eq!(machine.observe_cpu().register(9), Some(nan));
        assert_eq!(machine.observe_cpu().register(5), Some(0x0001_0040));
    }
}

#[test]
fn arithmetic_fpe_replaces_cause_and_keeps_the_aliased_destination() {
    for (instruction, operands, control, cause, masked_flags) in [
        (0x4602_0080, [0x3f80_0000, 0x3380_0000], 0x80, 0x1000, 0), // enabled Inexact
        (0x4602_0080, [0x7f7f_ffff, 0x7380_0000], 0x201, 0x5000, 0x04), // only Overflow enabled
        (0x4602_0080, [0x7f7f_ffff, 0x7380_0000], 0x081, 0x5000, 0x10), // only Inexact enabled
        (0x4602_0080, [0x7f7f_ffff, 0x7380_0000], 0x281, 0x5000, 0), // both enabled
        (0x4602_0081, [0x0080_0001, 0x0080_0000], 0, 0x2_0000, 0),  // FS clear
        (
            0x4602_0081,
            [0x0080_0001, 0x0080_0000],
            0x0100_0100,
            0x2_0000,
            0,
        ), // Underflow enabled
        (
            0x4622_0081,
            [0x0010_0000_0000_0001, 0x0010_0000_0000_0000],
            0x0100_0080,
            0x2_0000,
            0, // Inexact enabled, even with FS set
        ),
        (
            0x4622_0080,
            [0x7ff8_0000_0000_0001, 0x7ff0_0000_0000_0001],
            0x800,
            0x2_0000,
            0, // low-leading NaN takes E before Invalid
        ),
        (0x4602_0080, [0x7fc0_0001, 1], 0x0100_0800, 0x2_0000, 0), // subnormal also takes E
    ] {
        let words = result_program(instruction, 0x0080_0040 | control);
        let mut machine = load(&words, operands);
        let before = words.len() as u64 - 3;
        assert_eq!(run(&mut machine, None, before).retired, before);
        let cpu = machine.observe_cpu();
        let mut mixed = Machine::new(VirtualAddress(0));
        mixed.restore(&machine.snapshot());
        let report = mixed.run_integer_ir(RunRequest {
            stop_at: None,
            instruction_budget: 1,
            event_at: None,
        });
        assert_eq!(report.run, run(&mut machine, None, 1));
        assert_eq!(
            report.run,
            RunReport {
                exit: ExecutionExit::FloatingPointExceptionDelivered,
                retired: 0
            },
            "word {instruction:08x}, operands {operands:016x?}"
        );
        assert_eq!(report.ir_retired, 0);
        assert_eq!(mixed.observe_cpu().pc, VECTOR);
        assert_eq!(mixed.observe_cpu().time, cpu.time);
        assert_eq!(mixed.state_digest(), machine.state_digest());
        assert_eq!(run(&mut mixed, None, 4), run(&mut machine, None, 4));
        let handled = mixed.observe_cpu();
        assert_eq!(
            handled.register(5),
            Some(u64::from(0x0080_0040 | control | cause | masked_flags))
        );
        assert_eq!(handled.register(6), Some(0x3c));
        assert_eq!(handled.register(7), Some(cpu.pc.0));
        assert_eq!(handled.register(9), Some(operands[1]));
    }
}

#[test]
fn binary_arithmetic_checks_cu1_before_effects_in_a_live_delay_slot() {
    let mut words = result_program(0x4602_0080, 0x0000_0080); // ADD.S with Inexact enabled.
    let branch_index = words.len() - 3;
    words.insert(branch_index, 0x1000_0001);
    for usable in [true, false] {
        if !usable {
            words[10] = 0x4080_6000; // mtc0 zero, Status (clear CU1)
        }
        let mut reference = load_with_handler(
            &words,
            [0x3f80_0000, 0x3380_0000], // 1 plus half an ULP
            &[
                0x4006_6800, // mfc0 a2, Cause
                0x4007_7000, // mfc0 a3, EPC
            ],
        );
        let prefix = branch_index as u64 + 1;
        assert_eq!(run(&mut reference, None, prefix).retired, prefix);
        let mut mixed = Machine::new(VirtualAddress(0));
        mixed.restore(&reference.snapshot());
        let actual = mixed.run_integer_ir(RunRequest {
            stop_at: None,
            instruction_budget: 1,
            event_at: None,
        });
        let (exit, cause) = if usable {
            (
                ExecutionExit::FloatingPointExceptionDelivered,
                0xffff_ffff_8000_003c,
            )
        } else {
            (ExecutionExit::Cop1UnusableDelivered, 0xffff_ffff_9000_002c)
        };
        assert_eq!(actual.run, run(&mut reference, None, 1));
        assert_eq!(actual.run, RunReport { exit, retired: 0 });
        assert_eq!(actual.ir_retired, 0);
        assert_eq!(mixed.observe_cpu().pc, VECTOR);
        assert_eq!(run(&mut mixed, None, 2), run(&mut reference, None, 2));
        assert_eq!(mixed.observe_cpu().register(6), Some(cause));
        assert_eq!(
            mixed.observe_cpu().register(7),
            Some(ENTRY + 4 * branch_index as u64)
        );
        assert_eq!(mixed.state_digest(), reference.state_digest());
    }
}

#[test]
fn fr_clear_add_reads_even_fs_and_exact_ft_and_fd_at_both_widths() {
    // The pinned UpperBitsOf32BitOperationHalf and 64-bit cases distinguish
    // odd fs from odd ft. Results are stored in the named raw destination.
    for (instruction, operands, expected) in [
        (
            0x4601_08c0,
            [0x1234_5678_3f80_0000, 0x8765_4321_4000_0000],
            0x4040_0000,
        ),
        (
            0x4621_08c0,
            [0x3ff0_0000_0000_0000, 0x4000_0000_0000_0000],
            0x4008_0000_0000_0000,
        ),
    ] {
        let words = [
            PREPARE.as_slice(),
            &[
                0x44a2_0800, // dmtc1 v0, f1 (full mode)
                0x3c04_2000, // lui a0, $2000 (CU1, FR clear)
                0x4084_6000, // mtc0 a0, Status
                0,
                0,
                instruction, // add.{s,d} f3, f1, f1 (reads f0 and f1)
                0x3c04_2400, // lui a0, $2400 (CU1 and FR)
                0x4084_6000, // mtc0 a0, Status
                0,
                0,
                0x4429_1800, // dmfc1 t1, f3
            ],
        ]
        .concat();
        let mut reference = load(&words, operands);
        let before = (PREPARE.len() + 5) as u64;
        assert_eq!(run(&mut reference, None, before).retired, before);
        let mut machine = Machine::new(VirtualAddress(0));
        machine.restore(&reference.snapshot());
        let report = machine.run_integer_ir(RunRequest {
            stop_at: None,
            instruction_budget: 1,
            event_at: None,
        });
        assert_eq!(report.run, run(&mut reference, None, 1));
        assert_eq!(report.ir_retired, 1);
        let remaining = words.len() as u64 - before - 1;
        assert_eq!(
            run(&mut machine, None, remaining),
            run(&mut reference, None, remaining)
        );
        assert_eq!(machine.observe_cpu().register(9), Some(expected));
        assert_eq!(machine.state_digest(), reference.state_digest());
    }
}

#[test]
fn mul_div_set_the_guest_flags_for_signed_zero_and_all_range_boundaries() {
    // Adjacent-normal and power-of-two inputs make these products and
    // divisions independently reproducible against pinned SoftFloat.
    let cases = [
        (
            0x4602_0082,
            [0x0080_0000, 0x3f00_0000],
            0x0100_0000,
            0,
            0x0100_300c,
        ), // exact tiny
        (
            0x4602_0082,
            [0x0080_0000, 0x3f7f_ffff],
            0x0100_0000,
            0,
            0x0100_300c,
        ), // packs normal
        (
            0x4602_0082,
            [0x0080_0000, 0x0080_0000],
            0x0100_0002,
            0x0080_0000,
            0x0100_300e,
        ), // rounds tiny
        (
            0x4602_0082,
            [0x7f7f_ffff, 0x3f80_0001],
            1,
            0x7f7f_ffff,
            0x5015,
        ),
        (
            0x4602_0083,
            [0x3f80_0000, 0x4040_0000],
            0,
            0x3eaa_aaab,
            0x1004,
        ), // 1/3
        (
            0x4602_0083,
            [0x3f80_0000, 0x8000_0000],
            0,
            0xff80_0000,
            0x8020,
        ), // 1/-0
        (0x4602_0082, [0x7f80_0000, 0], 0, 0x7fbf_ffff, 0x0001_0040), // infinity * 0
        (
            0x4622_0082,
            [0x0010_0000_0000_0000, 0x3fef_ffff_ffff_ffff],
            0x0100_0000,
            0,
            0x0100_300c,
        ),
        (
            0x4622_0083,
            [0x0010_0000_0000_0000, 0x3ff0_0000_0000_0001],
            0x0100_0002,
            0x0010_0000_0000_0000,
            0x0100_300e,
        ),
        (
            0x4622_0082,
            [0x7fef_ffff_ffff_ffff, 0x3ff0_0000_0000_0001],
            1,
            0x7fef_ffff_ffff_ffff,
            0x5015,
        ),
        (
            0x4622_0083,
            [0x3ff0_0000_0000_0000, 0x4008_0000_0000_0000],
            2,
            0x3fd5_5555_5555_5556,
            0x1006,
        ),
        (
            0x4622_0083,
            [0, 0x8000_0000_0000_0000],
            0,
            0x7ff7_ffff_ffff_ffff,
            0x0001_0040,
        ),
        (
            0x4622_0083,
            [0xbff0_0000_0000_0000, 0x8000_0000_0000_0000],
            0,
            0x7ff0_0000_0000_0000,
            0x8020,
        ),
    ];
    for (instruction, operands, control, result, fcsr) in cases {
        let machine = run_binary_result(instruction, operands, control);
        let cpu = machine.observe_cpu();
        assert_eq!(
            cpu.register(9),
            Some(result),
            "{instruction:08x} {operands:016x?}"
        );
        assert_eq!(
            cpu.register(5),
            Some(fcsr),
            "{instruction:08x} {operands:016x?}"
        );
    }
}

#[test]
fn mul_div_exceptions_preserve_the_operand_aliased_as_destination() {
    for (instruction, operands, control, cause) in [
        (0x4602_0083, [0x3f80_0000, 0x8000_0000], 0x400, 0x8000), // divide-by-zero enabled
        (0x4602_0082, [0x7f80_0000, 0], 0x800, 0x1_0000),         // Invalid enabled
        (0x4602_0082, [0x0080_0000, 0x3f7f_ffff], 0, 0x2_0000),   // tiny, FS clear
        (
            0x4622_0082,
            [0x0010_0000_0000_0000, 0x0010_0000_0000_0000],
            0x0100_0080,
            0x2_0000, // tiny rounds to zero, Inexact enabled
        ),
        (
            0x4622_0083,
            [0x3ff0_0000_0000_0000, 1],
            0x0100_0000,
            0x2_0000, // subnormal divisor even with FS
        ),
    ] {
        let words = result_program(instruction, 0x0080_0040 | control);
        let mut machine = load(&words, operands);
        let before = words.len() as u64 - 3;
        assert_eq!(run(&mut machine, None, before).retired, before);
        let cpu = machine.observe_cpu();
        assert_eq!(
            run(&mut machine, None, 1),
            RunReport {
                exit: ExecutionExit::FloatingPointExceptionDelivered,
                retired: 0
            },
            "word {instruction:08x}, operands {operands:016x?}"
        );
        assert_eq!(machine.observe_cpu().pc, VECTOR);
        assert_eq!(machine.observe_cpu().time, cpu.time);
        assert_eq!(run(&mut machine, None, 4).retired, 4);
        let handled = machine.observe_cpu();
        assert_eq!(
            handled.register(5),
            Some(u64::from(0x0080_0040 | control | cause))
        );
        assert_eq!(handled.register(6), Some(0x3c));
        assert_eq!(handled.register(7), Some(cpu.pc.0));
        assert_eq!(handled.register(9), Some(operands[1]));
    }
}

#[test]
fn fixed_point_conversions_obey_current_and_opcode_selected_rounding() {
    // NEC CVT/ROUND/TRUNC/CEIL/FLOOR and pinned nemu64-test ConvertToW/L.
    // Four expected signed values are ordered by the FCSR rounding-mode bits.
    for (single, double, rounded) in [
        (2.5f32, 2.5f64, [2, 2, 3, 2]),
        (-3.5f32, -3.5f64, [-4, -3, -3, -4]),
    ] {
        for (format, bits) in [
            (0x4600_0080, u64::from(single.to_bits())),
            (0x4620_0080, double.to_bits()),
        ] {
            for (cvt, fixed, word) in [(0x24, 0x0c, true), (0x25, 0x08, false)] {
                let expected_bits = |value: i64| {
                    if word {
                        u64::from(value as u32)
                    } else {
                        value as u64
                    }
                };
                for (mode, value) in rounded.into_iter().enumerate() {
                    // Condition, stale Overflow cause, and sticky Invalid.
                    let control = 0x0080_4040 | mode as u32;
                    let converted =
                        run_result(format | cvt, [bits, 0x1122_3344_5566_7788], control);
                    let fixed_mode = (mode as u32 + 1) & 3;
                    let rounded_explicitly = run_result(
                        format | fixed | mode as u32,
                        [bits, 0x1122_3344_5566_7788],
                        0x0080_4040 | fixed_mode,
                    );
                    for (machine, rm) in
                        [(converted, mode as u32), (rounded_explicitly, fixed_mode)]
                    {
                        let cpu = machine.observe_cpu();
                        assert_eq!(cpu.register(9), Some(expected_bits(value)));
                        assert_eq!(cpu.register(5), Some(u64::from(0x0080_1044 | rm)));
                    }
                }
            }
        }
    }
}

#[test]
fn fixed_point_conversion_range_checks_distinguish_word_and_long() {
    for (instruction, input, rm, result, inexact) in [
        (0x4620_00a4, 2147483647.4f64.to_bits(), 0, 0x7fff_ffff, true),
        (
            0x4620_00a4,
            (-2147483648f64).to_bits(),
            0,
            0x8000_0000,
            false,
        ),
        (0x4620_00a4, (-0.0f64).to_bits(), 3, 0, false),
        (
            0x4620_00a5,
            9007199254740991f64.to_bits(),
            0,
            0x001f_ffff_ffff_ffff,
            false,
        ),
        (
            0x4620_00a5,
            (-9007199254740991f64).to_bits(),
            0,
            0xffe0_0000_0000_0001,
            false,
        ),
        (0x4600_00a5, 0x59ff_ffff, 0, 9007198717870080, false),
    ] {
        let machine = run_result(instruction, [input, u64::MAX], rm);
        let cpu = machine.observe_cpu();
        assert_eq!(
            cpu.register(9),
            Some(result),
            "word {instruction:08x}, input {input:016x}"
        );
        assert_eq!(
            cpu.register(5),
            Some(u64::from(rm | (u32::from(inexact) * 0x1004)))
        );
    }
}

#[test]
fn fixed_point_conversion_exceptions_preserve_raw_destination_in_delay_slot() {
    let prior_destination = 0x1122_3344_5566_7788;
    const E: u32 = 0x2_0000;
    for (instruction, input, control, cause) in [
        (0x4600_00a4, 0x4020_0000, 0x80, 0x1000), // CVT.W.S +2.5, enabled Inexact
        (0x4600_0088, 0xc060_0000, 0x80, 0x1000), // ROUND.L.S -3.5, enabled Inexact
        (0x4620_00a4, 2147483647.4f64.to_bits(), 2, E), // Rounds to +2^31
        (0x4620_00a4, (-2147483649f64).to_bits(), 1, E),
        (0x4620_00a5, 9007199254740992f64.to_bits(), 0, E), // +2^53
        (0x4620_00a5, (-9007199254740992f64).to_bits(), 0, E), // -2^53
        (0x4600_008f, 0x7f80_0000, 0, E),                   // FLOOR.W.S infinity
        (0x4600_00a5, 0x7fc0_0001, 0x800, E),               // signaling NaN, Invalid enabled
        (0x4620_00a4, 0x7ff0_0000_0000_0001, 0, E),         // quiet NaN
        (0x4600_0089, 1, 0x0100_0000, E),                   // subnormal, FS set
    ] {
        let fcsr = 0x0080_4040 | control;
        let mut words = result_program(instruction, fcsr);
        let slot = words.len() - 3;
        words.insert(slot, 0x1000_0001); // beq zero, zero, +1
        let branch_pc = ENTRY + 4 * slot as u64;
        let mut machine = load(&words, [input, prior_destination]);
        assert_eq!(
            run(&mut machine, None, slot as u64 + 1).retired,
            slot as u64 + 1
        );
        let before = machine.observe_cpu();
        assert_eq!(
            run(&mut machine, None, 1),
            RunReport {
                exit: ExecutionExit::FloatingPointExceptionDelivered,
                retired: 0
            },
            "word {instruction:08x}, input {input:016x}",
        );
        let delivered = machine.observe_cpu();
        assert_eq!(delivered.pc, VECTOR);
        assert_eq!(delivered.time, before.time);
        assert_eq!(delivered.registers(), before.registers());
        assert_eq!(run(&mut machine, None, 4).retired, 4);
        let handler = machine.observe_cpu();
        assert_eq!(
            handler.register(5),
            Some(u64::from(0x0080_0040 | control | cause))
        );
        assert_eq!(handler.register(6), Some(0xffff_ffff_8000_003c));
        assert_eq!(handler.register(7), Some(branch_pc));
        assert_eq!(handler.register(9), Some(prior_destination));
    }
}

#[test]
fn fr_clear_fixed_point_conversion_reads_even_source_and_writes_exact_destination() {
    // Pinned nemu64-test HalfModeWithOddRegisters seeds different raw source
    // registers, converts in FR-clear mode, then observes the exact destination.
    let words = [
        PREPARE.as_slice(),
        &[
            0x44a2_0800, // dmtc1 v0, f1
            0x44a2_1000, // dmtc1 v0, f2
            0x44a2_1800, // dmtc1 v0, f3
            0x3c04_2000, // lui a0, $2000 (CU1, FR clear)
            0x4084_6000, // mtc0 a0, Status
            0,
            0,
            0x4600_08e4, // cvt.w.s f3, f1 (reads low word of f0)
            0x3c04_2400, // lui a0, $2400 (CU1 and FR)
            0x4084_6000, // mtc0 a0, Status
            0,
            0,
            0x4429_1000, // dmfc1 t1, f2
            0x442a_1800, // dmfc1 t2, f3
        ],
    ]
    .concat();
    let untouched = 0x1122_3344_4170_0000;
    let mut machine = load(&words, [0x8765_4321_bf80_0000, untouched]);
    let result = run(&mut machine, None, words.len() as u64);
    assert_eq!(result.exit, ExecutionExit::BudgetExhausted);
    assert_eq!(machine.observe_cpu().register(9), Some(untouched));
    assert_eq!(machine.observe_cpu().register(10), Some(0xffff_ffff));
}

#[test]
fn precision_conversions_preserve_special_values_and_guest_nan_rules() {
    // Pinned Nemu CvtS/CvtD have ordinary zero, infinity and legacy NaN
    // cases, as well as the exact widened minimum normal.
    for (word, input, result, flags) in [
        (0x4600_00a1, 0x8000_0000, 0x8000_0000_0000_0000, 0), // CVT.D.S negative zero
        (0x4600_00a1, 0x0080_0000, 0x3810_0000_0000_0000, 0),
        (0x4600_00a1, 0x7f80_0000, 0x7ff0_0000_0000_0000, 0),
        (0x4600_00a1, 0x7fc0_0001, 0x7ff7_ffff_ffff_ffff, 0x1_0040),
        (0x4620_00a0, 0x8000_0000_0000_0000, 0x8000_0000, 0), // CVT.S.D negative zero
        (0x4620_00a0, 0xfff0_0000_0000_0000, 0xff80_0000, 0),
        (0x4620_00a0, 0xfff8_0000_0000_0001, 0x7fbf_ffff, 0x1_0040),
    ] {
        let machine = run_result(word, [input, u64::MAX], 0x0080_4003);
        let cpu = machine.observe_cpu();
        assert_eq!(
            cpu.register(9),
            Some(result),
            "word {word:08x}, input {input:016x}"
        );
        assert_eq!(cpu.register(5), Some(0x0080_0003 | flags));
    }
}

#[test]
fn narrowed_precision_respects_after_rounding_overflow_and_tininess() {
    // Numeric values and status use the independent pinned SoftFloat
    // comparison and NEC §8.2.6. Guest FS then replaces tiny results.
    for (source, control, result, flags) in [
        (0x3ff0_0000_1000_0000, 0, 0x3f80_0000, 0x1004), // halfway above 1
        (0x3ff0_0000_1000_0000, 2, 0x3f80_0001, 0x1004),
        (0x47ef_ffff_e800_0000, 1, 0x7f7f_ffff, 0x1004), // below overflow threshold
        (0x47f0_0000_0000_0000, 1, 0x7f7f_ffff, 0x5014), // finite saturation
        (0x47f0_0000_0000_0000, 0, 0x7f80_0000, 0x5014),
        (0x380f_ffff_e000_0000, 0x0100_0000, 0, 0x300c), // tiny packs to minimum normal
        (0xb80f_ffff_e000_0000, 0x0100_0003, 0x8080_0000, 0x300c),
        (0x380f_ffff_f000_0000, 0, 0x0080_0000, 0x1004), // rounds to in-range normal
        (0x0010_0000_0000_0000, 0x0100_0002, 0x0080_0000, 0x300c), // tiny packs near zero
    ] {
        let machine = run_result(0x4620_00a0, [source, u64::MAX], control);
        let cpu = machine.observe_cpu();
        assert_eq!(
            cpu.register(9),
            Some(result),
            "source {source:016x}, FCSR {control:08x}"
        );
        assert_eq!(cpu.register(5), Some(u64::from(control | flags)));
    }
}

#[test]
fn floating_point_exception_clears_coprocessor_error_from_an_earlier_fault() {
    // The pinned Nemu FPE cases first seed Cause.CE with a COP2 unusable
    // exception, then expect CE to be zero for arithmetic and CTC1 FPE.
    let resume_from_cop2 = [
        0x401a_6800, // mfc0 k0, Cause
        0x335b_007c, // andi k1, k0, ExcCode mask
        0x2404_002c, // addiu a0, zero, CpU code
        0x1764_0006, // bne k1, a0, read floating-point exception
        0,
        0x401b_7000, // mfc0 k1, EPC
        0x677b_0004, // daddiu k1, k1, 4
        0x409b_7000, // mtc0 k1, EPC
        0x4200_0018, // eret
        0,
    ];
    let handler = [resume_from_cop2.as_slice(), &READ_EXCEPTION].concat();
    for word in [0x4680_00a4, 0x44c4_f800] {
        let mut words = result_program(word, 0x0180_4827);
        words[10] = 0x4800_0000; // mfc2 zero, f0 (CU2 is clear).
        let mut setup = 1; // The nop after the COP2 instruction.
        if word == 0x44c4_f800 {
            words.splice(12..12, [0x3c04_0182, 0x3484_0827]); // New FCSR with E.
            setup += 2;
        }
        let mut machine = load_with_handler(&words, [7, 13], &handler);
        assert_eq!(run(&mut machine, None, 10).retired, 10);
        assert_eq!(
            run(&mut machine, None, 1),
            RunReport {
                exit: ExecutionExit::Cop2UnusableDelivered,
                retired: 0,
            }
        );
        assert_eq!(run(&mut machine, None, 9).retired, 9);
        assert_eq!(machine.observe_cpu().register(26), Some(0x2000_002c));

        assert_eq!(run(&mut machine, None, setup).retired, setup);
        let before = machine.observe_cpu();
        assert_eq!(
            run(&mut machine, None, 1),
            RunReport {
                exit: ExecutionExit::FloatingPointExceptionDelivered,
                retired: 0,
            },
            "word {word:08x}"
        );
        assert_eq!(machine.observe_cpu().pc, VECTOR);
        assert_eq!(run(&mut machine, None, 10).retired, 10);
        let handled = machine.observe_cpu();
        assert_eq!(handled.register(5), Some(0x0182_0827));
        assert_eq!(handled.register(6), Some(0x3c));
        assert_eq!(handled.register(7), Some(before.pc.0));
    }
}

#[test]
fn reserved_cop1_decode_matrix_takes_unimplemented_operation_only_when_usable() {
    // Pinned Nemu COP1ReservedEncodingsAreUnimplemented and
    // COP1UnusableTakesPrecedence specify this matrix independently.
    const COP1: u32 = 0x4400_0000;
    let mut words = Vec::new();
    words.extend(
        [
            3, 7, 9, 10, 11, 12, 13, 14, 15, 18, 19, 22, 23, 24, 25, 26, 27, 28, 29, 30, 31,
        ]
        .map(|rs| COP1 | rs << 21),
    );
    words.extend((4..32).map(|rt| 0x4500_0000 | rt << 16));
    for (format, identity) in [(0x4600_0000, 0x20), (0x4620_0000, 0x21)] {
        words.extend(
            (0x10..=0x1f)
                .chain(0x22..=0x23)
                .chain(0x26..=0x2f)
                .chain([identity])
                .map(|funct| format | funct),
        );
    }
    for format in [0x4680_0000, 0x46a0_0000] {
        words.extend((0..=0x1f).chain(0x22..=0x3f).map(|funct| format | funct));
    }
    assert_eq!(words.len(), 231);

    for word in words {
        let mut program = result_program(word, 0x0180_4827);
        for usable in [true, false] {
            if !usable {
                program[10] = 0x4080_6000; // mtc0 zero, Status (clear CU1).
            }
            let mut machine = load(&program, [7, 13]);
            assert_eq!(run(&mut machine, None, 12).retired, 12);
            let before = machine.observe_cpu();
            let exit = if usable {
                ExecutionExit::FloatingPointExceptionDelivered
            } else {
                ExecutionExit::Cop1UnusableDelivered
            };
            assert_eq!(
                run(&mut machine, None, 1),
                RunReport { exit, retired: 0 },
                "word {word:08x}, CU1={usable}"
            );
            assert_eq!(machine.observe_cpu().pc, VECTOR);
            assert_eq!(machine.observe_cpu().time, before.time);
            if usable {
                assert_eq!(run(&mut machine, None, 5).retired, 5);
                let handler = machine.observe_cpu();
                assert_eq!(handler.register(5), Some(0x0182_0827));
                assert_eq!(handler.register(6), Some(0x3c));
                assert_eq!(handler.register(7), Some(before.pc.0));
                assert_eq!(handler.register(9), Some(13));
                assert_eq!(handler.register(10), Some(7));
            }
        }
    }
}

#[test]
fn fixed_source_fixed_result_conversions_raise_precise_unimplemented_operation() {
    // NEC §8.2.7 and the pinned VR4300-directed CvtW/CvtL cases:
    // CVT, ROUND, TRUNC, CEIL and FLOOR cannot take fixed-point inputs.
    let source = 0xdead_beef_8000_0001;
    let destination = 0x1122_3344_5566_7788;
    let initial_fcsr = 0x0180_4827; // FS, C, stale O Cause, enables, flags and RM.
    for format in [0x4680_0000, 0x46a0_0000] {
        for opcode in (8..=15).chain([0x24, 0x25]) {
            let word = format | 0x80 | opcode; // fd=f2, fs=f0, ft=0.
            for in_delay_slot in [false, true] {
                let mut program = result_program(word, initial_fcsr);
                let instruction = program.len() - 3;
                if in_delay_slot {
                    program.insert(instruction, 0x1000_0001); // beq zero, zero, +1
                }
                let mut machine = load(&program, [source, destination]);
                let retired = instruction as u64 + u64::from(in_delay_slot);
                assert_eq!(run(&mut machine, None, retired).retired, retired);
                let before = machine.observe_cpu();
                assert_eq!(
                    run(&mut machine, None, 1),
                    RunReport {
                        exit: ExecutionExit::FloatingPointExceptionDelivered,
                        retired: 0
                    },
                    "word {word:08x}, delay slot {in_delay_slot}"
                );
                let entered = machine.observe_cpu();
                assert_eq!(entered.pc, VECTOR);
                assert_eq!(entered.time, before.time);
                assert_eq!(entered.delay_slot, None);
                assert_eq!(run(&mut machine, None, 5).retired, 5);
                let handler = machine.observe_cpu();
                assert_eq!(handler.register(5), Some(0x0182_0827));
                let cause = if in_delay_slot {
                    0xffff_ffff_8000_003c
                } else {
                    0x3c
                };
                assert_eq!(handler.register(6), Some(cause));
                assert_eq!(handler.register(7), Some(ENTRY + 4 * instruction as u64));
                assert_eq!(handler.register(9), Some(destination));
                assert_eq!(handler.register(10), Some(source));
            }
        }
    }
}

#[test]
fn fixed_source_conversion_keeps_cu1_precedence_and_standard_operand_encoding() {
    let word = 0x4680_00a4; // CVT.W.W f2, f0
    let mut disabled = result_program(word, 0x0180_4827);
    disabled[10] = 0x4080_6000; // mtc0 zero, Status (clear CU1).
    let mut machine = load(&disabled, [7, 13]);
    assert_eq!(run(&mut machine, None, 12).retired, 12);
    let before = machine.observe_cpu();
    assert_eq!(
        run(&mut machine, None, 1),
        RunReport {
            exit: ExecutionExit::Cop1UnusableDelivered,
            retired: 0
        }
    );
    assert_eq!(machine.observe_cpu().pc, VECTOR);
    assert_eq!(machine.observe_cpu().time, before.time);

    let malformed = 0x4681_00a0; // CVT.S.W f2, f0 with a nonzero ft field.
    let mut machine = load(&result_program(malformed, 0x0180_4827), [7, 13]);
    assert_eq!(run(&mut machine, None, 12).retired, 12);
    let before = machine.state_digest();
    assert_eq!(
        run(&mut machine, None, 1),
        RunReport {
            exit: ExecutionExit::UnsupportedInstruction { word: malformed },
            retired: 0
        }
    );
    assert_eq!(machine.state_digest(), before);
}

#[test]
fn precision_conversion_exceptions_keep_the_destination_and_precise_epc() {
    let initial = 0x1122_3344_5566_7788;
    for (word, input, control, cause) in [
        (0x4600_00a0, 0x3f80_0000, 0, 0x2_0000), // CVT.S.S unsupported format
        (0x4620_00a1, 0x3ff0_0000_0000_0000, 0, 0x2_0000), // CVT.D.D
        (0x4600_00a1, 1, 0x0100_0000, 0x2_0000), // subnormal input despite FS
        (0x4620_00a0, 0x7ff0_0000_0000_0001, 0, 0x2_0000), // quiet guest NaN
        (0x4600_00a1, 0x7fc0_0001, 0x800, 0x1_0000), // enabled Invalid
        (0x4620_00a0, 0x380f_ffff_e000_0000, 0, 0x2_0000), // FS disabled
        (0x4620_00a0, 0x380f_ffff_e000_0000, 0x0100_0080, 0x2_0000), // FS set, Inexact enabled
        (0x4620_00a0, 0x47f0_0000_0000_0000, 0x0201, 0x5004), // enabled Overflow, masked Inexact
    ] {
        let mut words = result_program(word, 0x0080_0040 | control);
        let slot = words.len() - 3;
        words.insert(slot, 0x1000_0001); // beq zero, zero, +1
        let mut machine = load(&words, [input, initial]);
        assert_eq!(
            run(&mut machine, None, slot as u64 + 1).retired,
            slot as u64 + 1
        );
        let before = machine.observe_cpu();
        assert_eq!(
            run(&mut machine, None, 1),
            RunReport {
                exit: ExecutionExit::FloatingPointExceptionDelivered,
                retired: 0
            },
            "word {word:08x}, input {input:016x}",
        );
        assert_eq!(machine.observe_cpu().pc, VECTOR);
        assert_eq!(machine.observe_cpu().time, before.time);
        assert_eq!(run(&mut machine, None, 4).retired, 4);
        let cpu = machine.observe_cpu();
        assert_eq!(
            cpu.register(5),
            Some(u64::from(0x0080_0040 | control | cause))
        );
        assert_eq!(cpu.register(6), Some(0xffff_ffff_8000_003c));
        assert_eq!(cpu.register(7), Some(ENTRY + 4 * slot as u64));
        assert_eq!(cpu.register(9), Some(initial));
    }
}

#[test]
fn sqrt_rounds_at_both_precisions_and_preserves_exact_special_values() {
    // Pinned Nemu SqrtS/SqrtD and pinned SoftFloat neighbor comparisons.
    for (instruction, input, output, inexact) in [
        (
            0x4600_0084,
            0x4000_0000,
            [0x3fb5_04f3, 0x3fb5_04f3, 0x3fb5_04f4, 0x3fb5_04f3],
            true,
        ),
        (
            0x4620_0084,
            0x4000_0000_0000_0000,
            [
                0x3ff6_a09e_667f_3bcd,
                0x3ff6_a09e_667f_3bcc,
                0x3ff6_a09e_667f_3bcd,
                0x3ff6_a09e_667f_3bcc,
            ],
            true,
        ),
        (
            0x4600_0084,
            0x7f7f_ffff,
            [0x5f7f_ffff, 0x5f7f_ffff, 0x5f80_0000, 0x5f7f_ffff],
            true,
        ),
        (
            0x4620_0084,
            0x7fef_ffff_ffff_ffff,
            [
                0x5fef_ffff_ffff_ffff,
                0x5fef_ffff_ffff_ffff,
                0x5ff0_0000_0000_0000,
                0x5fef_ffff_ffff_ffff,
            ],
            true,
        ),
        // Pinned Nemu case where a rounded square equals the source even
        // though the exact square root is inexact.
        (
            0x4620_0084,
            0x56b0_90d8_7381_1c9b,
            [
                0x4b50_47cb_2738_c883,
                0x4b50_47cb_2738_c883,
                0x4b50_47cb_2738_c884,
                0x4b50_47cb_2738_c883,
            ],
            true,
        ),
        (0x4600_0084, 0x0080_0000, [0x2000_0000; 4], false),
        (
            0x4620_0084,
            0x0010_0000_0000_0000,
            [0x2000_0000_0000_0000; 4],
            false,
        ),
        (0x4600_0084, 0x8000_0000, [0x8000_0000; 4], false),
        (
            0x4620_0084,
            0x7ff0_0000_0000_0000,
            [0x7ff0_0000_0000_0000; 4],
            false,
        ),
    ] {
        for (round, output) in output.into_iter().enumerate() {
            let machine = run_result(instruction, [input, u64::MAX], 0x0080_4040 | round as u32);
            let cpu = machine.observe_cpu();
            assert_eq!(
                cpu.register(9),
                Some(output),
                "word {instruction:08x}, input {input:016x}, mode {round}"
            );
            assert_eq!(
                cpu.register(5),
                Some(0x0080_0040 | round as u64 | if inexact { 0x1004 } else { 0 })
            );
        }
    }
}

#[test]
fn sqrt_invalid_result_and_precise_fpe_depend_on_the_guest_input_class() {
    // Nemu distinguishes historical guest signaling NaNs from quiet
    // NaNs. Negative radicands (including negative infinity) raise Invalid.
    for (instruction, input, nan) in [
        (0x4600_0084, 0xc080_0000, 0x7fbf_ffff),
        (0x4620_0084, 0xfff0_0000_0000_0000, 0x7ff7_ffff_ffff_ffff),
        (0x4600_0084, 0x7fc0_0001, 0x7fbf_ffff),
        (0x4620_0084, 0x7ff8_0000_0000_0001, 0x7ff7_ffff_ffff_ffff),
    ] {
        let machine = run_result(instruction, [input, u64::MAX], 0);
        assert_eq!(machine.observe_cpu().register(9), Some(nan));
        assert_eq!(machine.observe_cpu().register(5), Some(0x1_0040));
    }
    let old_destination = 0x1122_3344_5566_7788;
    for (word, input, control, cause) in [
        (0x4600_0084, 0xc080_0000, 0x800, 0x1_0000), // negative, Invalid enabled
        (0x4620_0084, 0x4000_0000_0000_0000, 0x80, 0x1000), // sqrt(2), Inexact enabled
        (0x4600_0084, 1, 0x0100_0000, 0x2_0000),     // subnormal, FS set
        (0x4620_0084, 0x7ff0_0000_0000_0001, 0, 0x2_0000), // quiet guest NaN
    ] {
        let mut words = result_program(word, 0x0080_4040 | control);
        let slot = words.len() - 3;
        words.insert(slot, 0x1000_0001); // beq zero, zero, +1
        let mut machine = load(&words, [input, old_destination]);
        assert_eq!(
            run(&mut machine, None, slot as u64 + 1).retired,
            slot as u64 + 1
        );
        let before = machine.observe_cpu();
        assert_eq!(
            run(&mut machine, None, 1),
            RunReport {
                exit: ExecutionExit::FloatingPointExceptionDelivered,
                retired: 0
            }
        );
        assert_eq!(machine.observe_cpu().pc, VECTOR);
        assert_eq!(machine.observe_cpu().time, before.time);
        assert_eq!(run(&mut machine, None, 4).retired, 4);
        let cpu = machine.observe_cpu();
        assert_eq!(
            cpu.register(5),
            Some(u64::from(0x0080_0040 | control | cause))
        );
        assert_eq!(cpu.register(6), Some(0xffff_ffff_8000_003c));
        assert_eq!(cpu.register(7), Some(ENTRY + 4 * slot as u64));
        assert_eq!(cpu.register(9), Some(old_destination));
    }
}

#[test]
fn trunc_w_s_matches_console_conversion_exceptions() {
    // Accu64 IDs 16-18 (19fdb25 docs/qualification/cpu.md L559-577 and
    // docs/cpu.md "COP1 conversion exceptions"), measured on an NTSC N64.
    // Out-of-range and nonfinite inputs trap with Unimplemented Operation
    // whatever the enables and keep the destination; in-range inputs
    // convert, and Inexact traps only when enabled. Clearing the high
    // word of f2 is Pinch64's raw-register rule; the console read MFC1.
    const TRUNC_W_S: u32 = 0x4600_008d; // trunc.w.s f2, f0
    const FS_INVALID: u32 = 0x0100_0800;
    const PRIOR: u64 = 0x1122_3344_5566_7788;
    for (input, control, result) in [
        (0x4eff_ffff, FS_INVALID, Ok((0x7fff_ff80, 0))), // below +2^31
        (0x4f00_0000, FS_INVALID, Err(0x0002_0000)),     // +2^31
        (0x4f80_0000, FS_INVALID, Err(0x0002_0000)),     // +2^32
        (0xcf00_0000, FS_INVALID, Ok((0x8000_0000, 0))), // -2^31
        (0xcf00_0001, FS_INVALID, Err(0x0002_0000)),     // below -2^31
        (0x4f00_0000, 0, Err(0x0002_0000)),              // +2^31, both cleared
        (0x7f80_0000, 0, Err(0x0002_0000)),              // +infinity
        (0xff80_0000, 0, Err(0x0002_0000)),              // -infinity
        (0x7fbf_ffff, 0, Err(0x0002_0000)),              // legacy quiet NaN
        (0x7fc0_0000, 0, Err(0x0002_0000)),              // legacy signaling NaN
        (0x7f80_0000, 0x800, Err(0x0002_0000)),          // +infinity, Invalid enabled
        (0x4214_0000, 0x80, Ok((37, 0))),                // 37, Inexact enabled
        (0x4216_8000, 0, Ok((37, 0x1004))),              // 37.625, Inexact masked
        (0x4216_8000, 0x80, Err(0x1000)),                // 37.625, Inexact enabled
    ] {
        let words = result_program(TRUNC_W_S, control);
        let mut machine = load(&words, [input, PRIOR]);
        let issue = words.len() as u64 - 3;
        assert_eq!(run(&mut machine, None, issue).retired, issue);
        let report = run(&mut machine, None, 1);
        let case = format!("input {input:08x}, control {control:08x}");
        match result {
            Ok((value, flags)) => {
                assert_eq!(report.retired, 1, "{case}");
                assert_eq!(run(&mut machine, None, 2).retired, 2, "{case}");
                let cpu = machine.observe_cpu();
                assert_eq!(cpu.register(9), Some(value), "{case}");
                assert_eq!(cpu.register(5), Some(u64::from(control | flags)), "{case}");
            }
            Err(cause) => {
                assert_eq!(
                    report,
                    RunReport {
                        exit: ExecutionExit::FloatingPointExceptionDelivered,
                        retired: 0
                    },
                    "{case}"
                );
                assert_eq!(run(&mut machine, None, 5).retired, 5, "{case}");
                let handler = machine.observe_cpu();
                assert_eq!(
                    handler.register(5),
                    Some(u64::from(control | cause)),
                    "{case}"
                );
                assert_eq!(
                    handler.register(6).map(|c| c & 0x7c),
                    Some(15 << 2),
                    "{case}"
                );
                assert_eq!(handler.register(7), Some(ENTRY + 4 * issue), "{case}");
                assert_eq!(handler.register(9), Some(PRIOR), "{case}");
                assert_eq!(handler.register(10), Some(input), "{case}");
            }
        }
    }
}
