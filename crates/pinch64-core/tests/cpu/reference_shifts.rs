// SPDX-License-Identifier: GPL-3.0-or-later

use pinch64_core::{
    ExecutionExit, Machine, PhysicalAddress, RunReport, RunRequest, VirtualAddress,
};

const ENTRY: u64 = 0xffff_ffff_a000_1000;
const VARIABLE: u32 = 0x0041_1800; // rd=r3, rt=r1, rs=r2
const IMMEDIATE: u32 = 0x0001_1800; // rd=r3, rt=r1

fn load_shift(instruction: u32, value: u64, count: u64, kernel: bool) -> Machine {
    let words = [
        0x3c08_a000, // lui r8, $a000
        0xdd01_1010, // ld r1, $1010(r8)
        0xdd02_1018, // ld r2, $1018(r8)
        instruction,
        (value >> 32) as u32,
        value as u32,
        (count >> 32) as u32,
        count as u32,
    ];
    let bytes: Vec<_> = words.iter().flat_map(|word| word.to_be_bytes()).collect();
    let load = if kernel {
        Machine::load_kernel_test_program
    } else {
        Machine::load_test_program
    };
    load(PhysicalAddress(0x1000), VirtualAddress(ENTRY), &bytes).unwrap()
}

fn run(instruction: u32, value: u64, count: u64, kernel: bool) -> (Machine, RunReport) {
    let mut machine = load_shift(instruction, value, count, kernel);
    let result = machine.run(RunRequest {
        stop_at: Some(VirtualAddress(ENTRY + 16)),
        instruction_budget: 4,
        event_at: None,
    });
    (machine, result)
}

fn gives(instruction: u32, input: u64, count: u64, value: u64) {
    let (machine, result) = run(instruction, input, count, false);
    assert_result(machine, result, instruction, value);
}

fn assert_result(machine: Machine, result: RunReport, instruction: u32, value: u64) {
    assert_eq!(
        result,
        RunReport {
            exit: ExecutionExit::ReachedPc,
            retired: 4
        },
        "encoding {instruction:#010x}"
    );
    assert_eq!(
        machine.observe_cpu().register(3),
        Some(value),
        "encoding {instruction:#010x}"
    );
}

#[test]
fn kernel_immediate_right_shifts_use_the_vr4300_operand_width() {
    // The pinned Nemu hardware probes distinguish a full-register SRA
    // from a low-word SRL. Both sign-extend their final 32-bit result.
    for (input, shift, sra, srl) in [
        (
            0x0000_0000_8234_5678,
            0,
            0xffff_ffff_8234_5678,
            0xffff_ffff_8234_5678,
        ),
        (0x0123_4567_89ab_cdef, 4, 0x789a_bcde, 0x089a_bcde),
        (0x0000_0008_789a_bcde, 4, 0xffff_ffff_8789_abcd, 0x0789_abcd),
    ] {
        for (opcode, expected) in [(3, sra), (2, srl)] {
            let instruction = IMMEDIATE | (shift << 6) | opcode;
            let (machine, result) = run(instruction, input, 0, true);
            assert_result(machine, result, instruction, expected);
        }
    }
}

#[test]
fn kernel_variable_right_shifts_mask_counts_before_using_the_operand() {
    // The pinned ares SRAV/SRLV semantics use the same register views
    // with the low five bits of RS. Exercise a masked zero as well.
    let input = 0x0000_0008_89ab_cdef;
    for (opcode, count, expected) in [
        (7, 0x1234_5678_0000_0024, 0xffff_ffff_889a_bcde), // SRAV by four
        (6, 0x1234_5678_0000_0024, 0x089a_bcde),           // SRLV by four
        (7, 0xffff_ffff_ffff_ffc0, 0xffff_ffff_89ab_cdef),
        (6, 0xffff_ffff_ffff_ffc0, 0xffff_ffff_89ab_cdef),
    ] {
        let instruction = VARIABLE | opcode;
        let (machine, result) = run(instruction, input, count, true);
        assert_result(machine, result, instruction, expected);
    }
}

#[test]
fn variable_word_shifts_mask_counts_and_extend_results() {
    // MIPS IV A-135/A-141/A-143. A count of 33 is one for word shifts.
    let negative_word = 0xffff_ffff_8000_0001;
    gives(VARIABLE | 4, negative_word, 33, 2); // SLLV
    gives(VARIABLE | 6, negative_word, 33, 0x4000_0000); // SRLV
    gives(VARIABLE | 7, negative_word, 33, 0xffff_ffff_c000_0000); // SRAV
    // SLLV with zero count sign-extends a word even when the input upper bits differ.
    gives(
        VARIABLE | 4,
        0x1234_5678_8000_0001,
        0xffff_ffff_ffff_ffe0,
        negative_word,
    );
    gives(VARIABLE | 6, negative_word, 32, negative_word);
}

#[test]
fn doubleword_shifts_distinguish_the_extended_immediates() {
    // MIPS IV A-63–A-71. The +32 encodings use 36 here, not 4.
    let input = 0x8000_0001_8000_0001;
    let base = IMMEDIATE | (4 << 6);
    for (opcode, expected) in [
        (0x38, 0x0000_0018_0000_0010), // DSLL
        (0x3a, 0x0800_0000_1800_0000), // DSRL
        (0x3b, 0xf800_0000_1800_0000), // DSRA
        (0x3c, 0x0000_0010_0000_0000), // DSLL32
        (0x3e, 0x0000_0000_0800_0000), // DSRL32
        (0x3f, 0xffff_ffff_f800_0000), // DSRA32
    ] {
        gives(base | opcode, input, 0, expected);
    }
}

#[test]
fn variable_doubleword_shifts_use_six_count_bits() {
    let input = 0x8000_0001_8000_0001;
    gives(VARIABLE | 0x14, input, 65, 0x0000_0003_0000_0002); // DSLLV
    gives(VARIABLE | 0x16, input, 127, 1); // DSRLV by 63
    gives(VARIABLE | 0x17, input, 127, u64::MAX); // DSRAV by 63
    gives(VARIABLE | 0x17, input, 64, input); // DSRAV by zero
}

#[test]
fn unsupported_word_inputs_and_reserved_fields_preserve_destination() {
    let nonword = 0x1234_5678_8000_0001;
    for instruction in [
        IMMEDIATE | 2,                // SRL with nonword operand
        IMMEDIATE | 3,                // SRA with nonword operand
        VARIABLE | 6,                 // SRLV with nonword operand
        VARIABLE | 7,                 // SRAV with nonword operand
        VARIABLE | (1 << 6) | 0x14,   // DSLLV with reserved field
        IMMEDIATE | (2 << 21) | 0x3a, // DSRL with reserved field
    ] {
        let (machine, report) = run(instruction, nonword, 1, false);
        assert_eq!(
            report,
            RunReport {
                exit: ExecutionExit::UnsupportedInstruction { word: instruction },
                retired: 3
            }
        );
        assert_eq!(machine.observe_cpu().register(3), Some(0));
        assert_eq!(machine.observe_cpu().pc, VirtualAddress(ENTRY + 12));
    }
}

#[test]
fn mixed_doubleword_shifts_use_the_full_source_and_exact_count_after_restore() {
    // Pinned nemu64-test arithmetic/shifts.rs has the extended-immediate
    // literals. NEC DSLLV/DSRLV/DSRAV select RS bits 5:0.
    for (instruction, source, count, expected) in [
        (
            IMMEDIATE | 0x38 | (31 << 6),
            0x0000_0001_0000_0001,
            0,
            0x8000_0000_8000_0000,
        ),
        (
            IMMEDIATE | 0x3a | (31 << 6),
            0x8000_0000_0000_0001,
            0,
            0x0000_0001_0000_0000,
        ),
        (
            IMMEDIATE | 0x3b | (31 << 6),
            0x8000_0000_0000_0001,
            0,
            0xffff_ffff_0000_0000,
        ),
        (
            IMMEDIATE | 0x3c | (31 << 6),
            0x8234_5678_8234_5679,
            0,
            0x8000_0000_0000_0000,
        ),
        (
            IMMEDIATE | 0x3e,
            0x8234_5678_1234_5678,
            0,
            0x0000_0000_8234_5678,
        ),
        (
            IMMEDIATE | 0x3f | (4 << 6),
            0x8234_5678_1234_5678,
            0,
            0xffff_ffff_f823_4567,
        ),
        (
            VARIABLE | 0x14,
            0x0000_0000_0000_0003,
            u64::MAX,
            0x8000_0000_0000_0000,
        ),
        (VARIABLE | 0x16, 0x8000_0000_0000_0007, u64::MAX, 1),
        (VARIABLE | 0x17, 0x8000_0000_0000_0007, u64::MAX, u64::MAX),
        (
            VARIABLE | 0x16,
            0x8000_0000_0000_0007,
            0x1234_5678_0000_0040,
            0x8000_0000_0000_0007,
        ),
    ] {
        for kernel in [false, true] {
            let mut reference = load_shift(instruction, source, count, kernel);
            assert_eq!(
                reference.run(RunRequest {
                    stop_at: Some(VirtualAddress(ENTRY + 12)),
                    instruction_budget: 3,
                    event_at: None,
                }),
                RunReport {
                    exit: ExecutionExit::ReachedPc,
                    retired: 3
                }
            );
            let mut mixed = Machine::new(VirtualAddress(0));
            mixed.restore(&reference.snapshot());
            let request = RunRequest {
                stop_at: Some(VirtualAddress(ENTRY + 16)),
                instruction_budget: 1,
                event_at: None,
            };
            let report = mixed.run_integer_ir(request);
            assert_eq!(report.run, reference.run(request));
            assert_eq!(
                report.run,
                RunReport {
                    exit: ExecutionExit::ReachedPc,
                    retired: 1
                }
            );
            assert_eq!(
                mixed.observe_cpu().register(3),
                Some(expected),
                "word {instruction:#010x}"
            );
            assert_eq!(mixed.state_digest(), reference.state_digest());
            assert_eq!(
                report.ir_retired,
                u64::from(kernel),
                "word {instruction:#010x}"
            );
        }
    }
}

#[test]
fn fixed_shifts_use_sa_even_when_rs_names_a_nonzero_register() {
    let source = 0x0123_4567_89ab_cdef;
    for (function, sa, expected) in [
        (0, 4, 0xffff_ffff_9abc_def0),
        (2, 4, 0x089a_bcde),
        (3, 16, 0x4567_89ab), // SRA shifts before truncating
        (0x38, 4, 0x1234_5678_9abc_def0),
        (0x3a, 4, 0x0012_3456_789a_bcde),
        (0x3b, 4, 0x0012_3456_789a_bcde),
        (0x3c, 4, 0x9abc_def0_0000_0000),
        (0x3e, 4, 0x0012_3456),
        (0x3f, 4, 0x0012_3456),
    ] {
        let instruction = VARIABLE | (sa << 6) | function;
        let mut reference = load_shift(instruction, source, 7, true);
        let mut ir = Machine::new(VirtualAddress(0));
        ir.restore(&reference.snapshot());
        let request = RunRequest {
            instruction_budget: 4,
            stop_at: Some(VirtualAddress(ENTRY + 16)),
            event_at: None,
        };
        let result = ir.run_integer_ir(request);
        assert_eq!(result.run, reference.run(request));
        assert_eq!(result.ir_retired, 4);
        assert_eq!(ir.state_digest(), reference.state_digest());
        assert_result(reference, result.run, instruction, expected);
    }
}

#[test]
fn mixed_doubleword_shifts_keep_the_portable_malformed_field_stops() {
    for instruction in [IMMEDIATE | (2 << 21) | 0x3a, VARIABLE | (1 << 6) | 0x14] {
        let mut machine = load_shift(instruction, u64::MAX, 63, false);
        assert_eq!(
            machine
                .run(RunRequest {
                    stop_at: None,
                    instruction_budget: 3,
                    event_at: None
                })
                .retired,
            3
        );
        let before = machine.state_digest();
        let result = machine.run_integer_ir(RunRequest {
            stop_at: None,
            instruction_budget: 1,
            event_at: None,
        });
        assert_eq!(
            result.run,
            RunReport {
                exit: ExecutionExit::UnsupportedInstruction { word: instruction },
                retired: 0
            }
        );
        assert_eq!(result.ir_retired, 0);
        assert_eq!(machine.state_digest(), before);
    }
}

#[test]
fn a_vr4300_ignores_the_fields_that_a_special_operation_does_not_use() {
    // NEC U10504EJ7V0UM00 6.4.13 reserves a SPECIAL instruction by its
    // sub-opcode (bits 5:0) alone. That a set fixed field changes no result
    // is inferred. The interlock table in boot.rs covers the timing.
    const SHIFT: u32 = 31 << 6;
    const RD: u32 = 9 << 11;
    const RT: u32 = 9 << 16;
    let [left, right] = [0x1234_5678_0000_0011u64, 0x4000_0005];
    for (functions, unused) in [
        (&[4, 6, 7, 0x10, 0x12, 0x14, 0x16, 0x17][..], SHIFT),
        (&[0x20, 0x21, 0x22, 0x23, 0x24, 0x25, 0x26, 0x27], SHIFT),
        (&[0x2a, 0x2b, 0x2c, 0x2d, 0x2e, 0x2f], SHIFT),
        (&[0x11, 0x13], SHIFT),
        // rd is unused, so the plain word names r0 there.
        (
            &[0x18, 0x19, 0x1a, 0x1b, 0x1c, 0x1d, 0x1e, 0x1f],
            RD | SHIFT,
        ),
        (&[0x08], RT | RD | SHIFT),
        (&[0x09], RT | SHIFT),
        (&[0x0f], RT | RD | SHIFT),
    ] {
        for &function in functions {
            let fields = match function {
                0x08 => 8 << 21,                  // rs=r8
                0x11 | 0x13 => 1 << 21,           // rs=r1
                0x09 => 8 << 21 | 3 << 11,        // rs=r8, rd=r3
                0x0f => 0,                        // SYNC
                0x10 | 0x12 => 3 << 11,           // rd=r3
                0x18..=0x1f => 2 << 21 | 1 << 16, // rs=r2, rt=r1
                _ => VARIABLE,
            };
            let finish = |word: u32, ir: bool| {
                // r8 holds the code's base, where the jumps go. The operation
                // follows known values in r3, HI and LO. Then come a delay slot
                // and moves that show HI and LO.
                let words = [
                    0x3c08_a000, // lui r8, $a000
                    0xdd01_1030, // ld r1, $1030(r8)
                    0xdd02_1038, // ld r2, $1038(r8)
                    0x3403_0009, // ori r3, zero, 9
                    0x0100_0011, // mthi r8
                    0x0040_0013, // mtlo r2
                    word,
                    0x2405_0007, // addiu r5, zero, 7
                    0x0000_3010, // mfhi r6
                    0x0000_3812, // mflo r7
                    0,
                    0,
                    (right >> 32) as u32,
                    right as u32,
                    (left >> 32) as u32,
                    left as u32,
                ];
                let bytes: Vec<_> = words.iter().flat_map(|word| word.to_be_bytes()).collect();
                let mut machine = Machine::load_kernel_test_program(
                    PhysicalAddress(0x1000),
                    VirtualAddress(ENTRY),
                    &bytes,
                )
                .unwrap();
                // A jump goes to r8, where there is nothing to run.
                let budget = if matches!(function, 8 | 9) { 8 } else { 10 };
                let request = RunRequest {
                    stop_at: None,
                    instruction_budget: budget,
                    event_at: None,
                };
                let report = if ir {
                    let report = machine.run_integer_ir(request);
                    let refused = u64::from(word != (fields | function));
                    assert!(report.ir_retired <= budget - refused, "{word:#010x}");
                    report.run
                } else {
                    machine.run(request)
                };
                assert_eq!(
                    report,
                    RunReport {
                        exit: ExecutionExit::BudgetExhausted,
                        retired: budget
                    },
                    "{word:#010x} ir {ir}"
                );
                (*machine.observe_cpu().registers(), machine.observe_cpu().pc)
            };
            let plain = fields | function;
            for ir in [false, true] {
                assert_eq!(
                    finish(plain | unused, ir),
                    finish(plain, ir),
                    "function {function:#x} ir {ir}"
                );
            }
        }
    }
}
