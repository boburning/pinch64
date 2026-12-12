// SPDX-License-Identifier: GPL-3.0-or-later

use pinch64_core::{
    Access, ExecutionExit, IntegerIrReport, Machine, PhysicalAddress, RunReport, RunRequest,
    VirtualAddress,
};
use proptest::prelude::*;
use proptest::test_runner::{Config, RngAlgorithm, RngSeed, TestRunner};

const ENTRY: u64 = 0xffff_ffff_a000_1000;
const VECTOR: u64 = 0xffff_ffff_8000_0180;

// NEC U10504EJ7V0UM00, §6.4.15 and the individual instruction definitions.
const ADD: u32 = 0x012a_1020; // add v0, t1, t2
const ADDI: u32 = 0x2122_0001; // addi v0, t1, 1
const SUB: u32 = 0x012a_1022; // sub v0, t1, t2
const ADDU: u32 = 0x012a_1021; // addu v0, t1, t2
const ADDIU: u32 = 0x2522_0001; // addiu v0, t1, 1
const SUBU: u32 = 0x012a_1023; // subu v0, t1, t2
const DADD: u32 = 0x012a_102c; // dadd v0, t1, t2
const DADDI: u32 = 0x6122_ffff; // daddi v0, t1, -1
const DSUB: u32 = 0x012a_102e; // dsub v0, t1, t2
const WORD_MIN: u64 = 0xffff_ffff_8000_0000;
const WORD_MAX: u64 = 0x7fff_ffff;
const DOUBLE_MIN: u64 = 0x8000_0000_0000_0000;
const DOUBLE_MAX: u64 = 0x7fff_ffff_ffff_ffff;

const SET_UP: [u32; 4] = [
    0x3c08_a000, // lui t0, $a000
    0xdd09_0200, // ld t1, $200(t0)
    0xdd0a_0208, // ld t2, $208(t0)
    0x2402_002a, // addiu v0, zero, 42
];
const READ_COP0: [u32; 4] = [
    0x4003_6800, // mfc0 v1, Cause
    0x4004_7000, // mfc0 a0, EPC
    0x4005_6000, // mfc0 a1, Status
    0x4006_4000, // mfc0 a2, BadVAddr
];

fn image(program: &[u32], handler: &[u32], left: u64, right: u64) -> Vec<u8> {
    let mut image = vec![0; 0x1000 + program.len() * 4];
    for (offset, words) in [(0x180, handler), (0x1000, program)] {
        for (bytes, word) in image[offset..].as_chunks_mut::<4>().0.iter_mut().zip(words) {
            *bytes = word.to_be_bytes();
        }
    }
    image[0x200..0x208].copy_from_slice(&left.to_be_bytes());
    image[0x208..0x210].copy_from_slice(&right.to_be_bytes());
    image
}

fn load(program: &[u32], handler: &[u32], left: u64, right: u64) -> Machine {
    let image = image(program, handler, left, right);
    Machine::load_kernel_test_program(PhysicalAddress(0), VirtualAddress(ENTRY), &image).unwrap()
}

fn run(machine: &mut Machine, instruction_budget: u64) -> RunReport {
    machine.run(RunRequest {
        instruction_budget,
        stop_at: None,
        event_at: None,
    })
}

fn run_ir(machine: &mut Machine, instruction_budget: u64) -> IntegerIrReport {
    machine.run_integer_ir(RunRequest {
        instruction_budget,
        stop_at: None,
        event_at: None,
    })
}

fn assert_registers(machine: &Machine, expected: [u64; 5]) {
    assert_eq!(
        std::array::from_fn(|i| machine.observe_cpu().register(i as u8 + 2).unwrap()),
        expected
    );
}

#[test]
fn signed_arithmetic_overflow_preserves_destination_and_does_not_retire() {
    for (word, left, right) in [
        (ADD, WORD_MAX, 1),
        (ADDI, WORD_MAX, 0),
        (SUB, WORD_MIN, 1),
        // Pinned ares checks overflow at bit 31, independent of the upper word.
        (ADD, 0xffff_ffff_7fff_ffff, 0x1234_4321_0000_0001),
        (ADDI, 0xffff_ffff_7fff_ffff, 0),
        (SUB, 0x0000_0000_8000_0000, 0x1234_4321_0000_0001),
        (DADD, DOUBLE_MAX, 1),
        (DADDI, DOUBLE_MIN, 0),
        (DSUB, DOUBLE_MIN, 1),
        // The generated missed-positive-trap control shrank to 0 - i64::MIN.
        (DSUB, 0, DOUBLE_MIN),
    ] {
        let program = [SET_UP.as_slice(), &[word]].concat();
        let mut machine = load(&program, &READ_COP0, left, right);
        assert_eq!(run(&mut machine, 4).retired, 4);
        let before = machine.observe_cpu();
        let mut ir = Machine::new(VirtualAddress(0));
        ir.restore(&machine.snapshot());
        let expected = RunReport {
            exit: ExecutionExit::ArithmeticOverflowDelivered,
            retired: 0,
        };
        assert_eq!(run(&mut machine, 16), expected, "word {word:08x}");
        assert_eq!(
            run_ir(&mut ir, 16),
            IntegerIrReport {
                run: expected,
                ir_retired: 0
            },
            "word {word:08x}"
        );
        assert_eq!(ir.state_digest(), machine.state_digest());
        let vector = machine.observe_cpu();
        assert_eq!(vector.pc, VirtualAddress(VECTOR), "word {word:08x}");
        assert_eq!(vector.time, before.time);
        assert_eq!(vector.registers(), before.registers());
        assert_eq!(run(&mut machine, 4).retired, 4);
        assert_registers(&machine, [42, 12 << 2, ENTRY + 16, 2, 0]);
    }
}

fn check_arithmetic(
    word: u32,
    left: u64,
    right: u64,
    expected: Option<i64>,
) -> proptest::test_runner::TestCaseResult {
    let (exit, retired, pc, destination) = match expected {
        Some(value) => (ExecutionExit::BudgetExhausted, 1, ENTRY + 20, value as u64),
        None => (ExecutionExit::ArithmeticOverflowDelivered, 0, VECTOR, 42),
    };
    let program = [SET_UP.as_slice(), &[word]].concat();
    for use_ir in [false, true] {
        let mut machine = load(&program, &READ_COP0, left, right);
        prop_assert_eq!(run(&mut machine, 4).retired, 4);
        let before = machine.observe_cpu();
        let expected_run = RunReport { exit, retired };
        if use_ir {
            let accelerated = run_ir(&mut machine, 1);
            prop_assert_eq!(accelerated.run, expected_run, "opcode {:08x}", word);
            prop_assert_eq!(accelerated.ir_retired, retired);
        } else {
            prop_assert_eq!(run(&mut machine, 1), expected_run, "opcode {:08x}", word);
        }
        let cpu = machine.observe_cpu();
        prop_assert_eq!(
            cpu.register(2),
            Some(destination),
            "opcode {:08x}, IR {}",
            word,
            use_ir
        );
        prop_assert_eq!(cpu.pc, VirtualAddress(pc));
        prop_assert_eq!(cpu.time.ticks(), before.time.ticks() + retired);
        if retired == 0 {
            prop_assert_eq!(run(&mut machine, 4).retired, 4);
            let handler = machine.observe_cpu();
            prop_assert_eq!(handler.register(3), Some(12 << 2)); // Cause.ExcCode
            prop_assert_eq!(handler.register(4), Some(ENTRY + 16)); // EPC
        }
    }
    Ok(())
}

#[test]
fn signed_immediates_reach_and_cross_each_overflow_boundary() {
    // NEC ADDI/DADDI sign-extend the 16-bit immediate. Solve for the
    // source that lands exactly on the limit, then move one step past it.
    // Exercise each magnitude bit in both directions and the two extremes.
    let immediates = (0..15)
        .flat_map(|bit| [1_i16 << bit, -(1_i16 << bit)])
        .chain([i16::MIN, i16::MAX, -0x1234]);
    for immediate in immediates {
        let step = i64::from(immediate.signum());
        for (opcode, min, max) in [
            (0x2122_0000, i64::from(i32::MIN), i64::from(i32::MAX)),
            (0x6122_0000, i64::MIN, i64::MAX),
        ] {
            let word = opcode | u32::from(immediate as u16);
            let limit = if step < 0 { min } else { max };
            let left = limit - i64::from(immediate);
            check_arithmetic(word, left as u64, 0, Some(limit)).unwrap();
            check_arithmetic(word, (left + step) as u64, 0, None).unwrap();
        }
    }
}

#[test]
fn generated_doubleword_arithmetic_traps_only_outside_the_signed_range() {
    fn operand() -> impl Strategy<Value = i64> {
        prop_oneof![4 => any::<i64>(), 1 => Just(i64::MIN), 1 => Just(i64::MAX), 1 => Just(0)]
    }

    let mut runner = TestRunner::new(Config {
        cases: 64,
        failure_persistence: None,
        rng_algorithm: RngAlgorithm::ChaCha,
        rng_seed: RngSeed::Fixed(0x012a_102c),
        ..Config::default()
    });
    runner
        .run(&(operand(), operand()), |(left, right)| {
            let wide_left = i128::from(left);
            let wide_right = i128::from(right);
            for (word, mathematical) in [
                (DADD, wide_left + wide_right),
                (DSUB, wide_left - wide_right),
            ] {
                // NEC DADD/DSUB trap if their mathematical result does not
                // fit in a signed doubleword. Widen first so host overflow
                // cannot decide what the guest should observe.
                check_arithmetic(
                    word,
                    left as u64,
                    right as u64,
                    i64::try_from(mathematical).ok(),
                )?;
            }
            Ok(())
        })
        .unwrap();
}

#[test]
fn word_and_doubleword_results_use_their_own_widths() {
    for (word, left, right, expected) in [
        (ADD, 0xffff_ffff_ffff_ffff, 0, 0xffff_ffff_ffff_ffff),
        (ADDI, WORD_MIN, 0, WORD_MIN + 1),
        (SUB, 1, 2, 0xffff_ffff_ffff_ffff),
        (DADD, WORD_MAX, 1, 0x8000_0000),
        (DADDI, 0, 0, 0xffff_ffff_ffff_ffff),
        (DSUB, DOUBLE_MIN + 1, 1, DOUBLE_MIN),
        (0x012a_1023, WORD_MIN, 1, WORD_MAX), // subu v0, t1, t2
        (0x012a_102d, DOUBLE_MAX, 1, DOUBLE_MIN), // daddu v0, t1, t2
        (0x6522_ffff, DOUBLE_MIN, 0, DOUBLE_MAX), // daddiu v0, t1, -1
        (0x012a_102f, 0, 1, 0xffff_ffff_ffff_ffff), // dsubu v0, t1, t2
    ] {
        let program = [SET_UP.as_slice(), &[word]].concat();
        let mut machine = load(&program, &READ_COP0, left, right);
        assert_eq!(run(&mut machine, 4).retired, 4);
        let mut mixed = Machine::new(VirtualAddress(0));
        mixed.restore(&machine.snapshot());
        let result = run_ir(&mut mixed, 1);
        assert_eq!(result.run, run(&mut machine, 1));
        assert_eq!(
            result.run,
            RunReport {
                exit: ExecutionExit::BudgetExhausted,
                retired: 1
            },
            "word {word:08x}"
        );
        assert_eq!(mixed.observe_cpu().register(2), Some(expected));
        assert_eq!(mixed.state_digest(), machine.state_digest());
        assert_eq!(result.ir_retired, 1, "word {word:08x}");
    }
}

#[test]
fn nested_overflow_preserves_delay_slot_restart_and_prior_bad_address() {
    let handler = [READ_COP0.as_slice(), &[ADD]].concat();
    let program = [
        SET_UP.as_slice(),
        &[
            0x1000_0001, // beq zero, zero, +1
            0xac00_0005, // sw zero, 5(zero) (AdES in the slot)
        ],
    ]
    .concat();
    let mut machine = load(&program, &handler, WORD_MAX, 1);
    assert_eq!(
        run(&mut machine, 6),
        RunReport {
            exit: ExecutionExit::AddressErrorDelivered {
                address: VirtualAddress(5),
                access: Access::Store
            },
            retired: 5
        }
    );
    assert_eq!(run(&mut machine, 4).retired, 4);
    assert_registers(&machine, [42, 0xffff_ffff_8000_0014, ENTRY + 16, 2, 5]);
    let fault = machine.snapshot();
    for _ in 0..2 {
        assert_eq!(
            run(&mut machine, 32),
            RunReport {
                exit: ExecutionExit::ArithmeticOverflowDelivered,
                retired: 0,
            }
        );
        let cpu = machine.observe_cpu();
        assert_eq!(cpu.pc, VirtualAddress(VECTOR));
        assert_eq!(cpu.delay_slot, None);
        assert_eq!(run(&mut machine, 4).retired, 4);
        assert_registers(&machine, [42, 0xffff_ffff_8000_0030, ENTRY + 16, 2, 5]);
        machine.restore(&fault);
    }
}

#[test]
fn overflow_in_a_delay_slot_records_the_branch_and_eret_resumes_as_directed() {
    for (word, left) in [(0x012a_0020, WORD_MAX), (0x012a_002c, DOUBLE_MAX)] {
        let program = [
            SET_UP.as_slice(),
            &[
                0x1000_0002, // beq zero, zero, +2
                word,        // ADD or DADD to zero still traps
                0x2407_002a, // addiu a3, zero, 42 (handler resumes here)
                0,
            ],
        ]
        .concat();
        let handler = [
            READ_COP0.as_slice(),
            &[
                0x248b_0008, // addiu t3, a0, 8
                0x408b_7000, // mtc0 t3, EPC
                0,
                0,
                0x4200_0018, // eret
                0x2407_0063, // addiu a3, zero, 99 (must stay unexecuted)
            ],
        ]
        .concat();
        let mut machine = load(&program, &handler, left, 1);
        assert_eq!(run(&mut machine, 5).retired, 5);
        let slot = machine.snapshot();
        let mut mixed = Machine::new(VirtualAddress(0));
        for _ in 0..2 {
            mixed.restore(&slot);
            let fault = RunReport {
                exit: ExecutionExit::ArithmeticOverflowDelivered,
                retired: 0,
            };
            assert_eq!(run(&mut machine, 16), fault);
            assert_eq!(
                run_ir(&mut mixed, 16),
                IntegerIrReport {
                    run: fault,
                    ir_retired: 0
                }
            );
            assert_eq!(mixed.state_digest(), machine.state_digest());
            assert_eq!(machine.observe_cpu().delay_slot, None);

            assert_eq!(run(&mut machine, 9).retired, 9);
            assert_eq!(run_ir(&mut mixed, 9).run.retired, 9);
            assert_eq!(mixed.state_digest(), machine.state_digest());
            assert_registers(&mixed, [42, 0xffff_ffff_8000_0030, ENTRY + 16, 2, 0]);
            assert_eq!(mixed.observe_cpu().pc, VirtualAddress(ENTRY + 24));
            assert_eq!(mixed.observe_cpu().register(7), Some(0));
            assert_eq!(run(&mut machine, 1).retired, 1);
            assert_eq!(run_ir(&mut mixed, 1).run.retired, 1);
            assert_eq!(mixed.observe_cpu().register(7), Some(42));
            assert_eq!(mixed.state_digest(), machine.state_digest());
            machine.restore(&slot);
        }
    }
}

#[test]
fn noncanonical_word_inputs_use_the_low_words_of_both_operands() {
    // Pinned Nemu hardware operands for ADD/ADDU, ADDI/ADDIU, SUB and SUBU.
    let negative = 0x1234_5678_9876_0110;
    let positive = 0x4321_4321_4321_4321;
    for (word, left, right, expected) in [
        (ADD, positive, negative, 0xffff_ffff_db97_4431),
        (ADDU, positive, negative, 0xffff_ffff_db97_4431),
        (0x2122_1234, negative, 0, 0xffff_ffff_9876_1344), // ADDI
        (0x2522_1234, negative, 0, 0xffff_ffff_9876_1344), // ADDIU
        (0x2122_f234, negative, 0, 0xffff_ffff_9875_f344), // ADDI, negative immediate
        (0x2522_f234, negative, 0, 0xffff_ffff_9875_f344), // ADDIU, negative immediate
        (SUB, positive, 0x1234_5678_1876_0110, 0x2aab_4211),
        (SUBU, positive, negative, 0xffff_ffff_aaab_4211),
        // The wrapping forms retire with the same low words that trap above.
        (ADDU, 0xffff_ffff_7fff_ffff, 0x1234_4321_0000_0001, WORD_MIN),
        (ADDIU, 0xffff_ffff_7fff_ffff, 0, WORD_MIN),
        (SUBU, 0x0000_0000_8000_0000, 0x1234_4321_0000_0001, WORD_MAX),
    ] {
        let program = [SET_UP.as_slice(), &[word]].concat();
        let mut machine = load(&program, &READ_COP0, left, right);
        assert_eq!(run(&mut machine, 4).retired, 4);
        let mut mixed = Machine::new(VirtualAddress(0));
        mixed.restore(&machine.snapshot());
        let expected_run = RunReport {
            exit: ExecutionExit::BudgetExhausted,
            retired: 1,
        };
        assert_eq!(run(&mut machine, 1), expected_run, "word {word:08x}");
        let accelerated = run_ir(&mut mixed, 1);
        assert_eq!(accelerated.run, expected_run, "word {word:08x}");
        assert_eq!(mixed.observe_cpu().register(2), Some(expected));
        assert_eq!(mixed.state_digest(), machine.state_digest());
        assert_eq!(accelerated.ir_retired, 1, "word {word:08x}");
    }
}

#[test]
fn legacy_arithmetic_keeps_the_before_effect_exit() {
    let entry = VirtualAddress(ENTRY);
    for (word, left) in [
        (ADD, WORD_MAX),
        (ADDI, WORD_MAX),
        (SUB, WORD_MIN),
        (ADDIU, 0x0000_0000_8000_0000),
        (ADDU, 0x0000_0000_8000_0000),
        (DADD, DOUBLE_MAX),
        (DADDI, DOUBLE_MIN),
        (DSUB, DOUBLE_MIN),
        (0x6522_ffff, DOUBLE_MIN), // DADDIU
        (0x012a_102d, DOUBLE_MAX), // DADDU
        (0x012a_102f, 0),          // DSUBU
        (0x012a_106d, 0),          // DADDU with a reserved shift bit
    ] {
        let program = [SET_UP.as_slice(), &[word]].concat();
        let bytes = image(&program, &READ_COP0, left, 1);
        for mut machine in [
            Machine::load_test_program(PhysicalAddress(0), entry, &bytes).unwrap(),
            Machine::load_m1_program(PhysicalAddress(0), entry, &bytes).unwrap(),
        ] {
            assert_eq!(run(&mut machine, 4).retired, 4);
            let digest = machine.state_digest();
            assert_eq!(
                run(&mut machine, 1),
                RunReport {
                    exit: ExecutionExit::UnsupportedInstruction { word },
                    retired: 0,
                }
            );
            assert_eq!(
                run_ir(&mut machine, 1),
                IntegerIrReport {
                    run: RunReport {
                        exit: ExecutionExit::UnsupportedInstruction { word },
                        retired: 0,
                    },
                    ir_retired: 0,
                }
            );
            assert_eq!(machine.state_digest(), digest);
        }
    }
}
