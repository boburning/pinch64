// SPDX-License-Identifier: GPL-3.0-or-later

use pinch64_core::{
    Access, ExecutionExit, Machine, PhysicalAddress, RunReport, RunRequest, VirtualAddress,
};

const ENTRY: u64 = 0xffff_ffff_a000_1000;
const VECTOR: u64 = 0xffff_ffff_8000_0180;

// NEC U10504EJ7V0UM00, §6.4.15 and the individual instruction definitions.
const ADD: u32 = 0x012a_1020; // add v0, t1, t2
const ADDI: u32 = 0x2122_0001; // addi v0, t1, 1
const SUB: u32 = 0x012a_1022; // sub v0, t1, t2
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
        (DADD, DOUBLE_MAX, 1),
        (DADDI, DOUBLE_MIN, 0),
        (DSUB, DOUBLE_MIN, 1),
    ] {
        let program = [SET_UP.as_slice(), &[word]].concat();
        let mut machine = load(&program, &READ_COP0, left, right);
        assert_eq!(run(&mut machine, 4).retired, 4);
        let before = machine.observe_cpu();
        assert_eq!(
            run(&mut machine, 16),
            RunReport {
                exit: ExecutionExit::ArithmeticOverflowDelivered,
                retired: 0,
            },
            "word {word:08x}"
        );
        let vector = machine.observe_cpu();
        assert_eq!(vector.pc, VirtualAddress(VECTOR), "word {word:08x}");
        assert_eq!(vector.time, before.time);
        assert_eq!(vector.registers(), before.registers());
        assert_eq!(run(&mut machine, 4).retired, 4);
        assert_registers(&machine, [42, 12 << 2, ENTRY + 16, 2, 0]);
    }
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
        assert_eq!(
            run(&mut machine, 5),
            RunReport {
                exit: ExecutionExit::BudgetExhausted,
                retired: 5
            },
            "word {word:08x}"
        );
        assert_eq!(machine.observe_cpu().register(2), Some(expected));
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
    let program = [
        SET_UP.as_slice(),
        &[
            0x1000_0002, // beq zero, zero, +2
            0x012a_0020, // add zero, t1, t2 still traps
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
    let mut machine = load(&program, &handler, WORD_MAX, 1);
    assert_eq!(run(&mut machine, 5).retired, 5);
    let slot = machine.snapshot();
    for _ in 0..2 {
        assert_eq!(
            run(&mut machine, 16),
            RunReport {
                exit: ExecutionExit::ArithmeticOverflowDelivered,
                retired: 0
            }
        );
        assert_eq!(machine.observe_cpu().delay_slot, None);
        assert_eq!(run(&mut machine, 9).retired, 9);
        assert_registers(&machine, [42, 0xffff_ffff_8000_0030, ENTRY + 16, 2, 0]);
        assert_eq!(machine.observe_cpu().pc, VirtualAddress(ENTRY + 24));
        assert_eq!(machine.observe_cpu().register(7), Some(0));
        assert_eq!(run(&mut machine, 1).retired, 1);
        assert_eq!(machine.observe_cpu().register(7), Some(42));
        machine.restore(&slot);
    }
}

#[test]
fn noncanonical_word_operands_and_legacy_profiles_keep_the_before_effect_exit() {
    let program = [SET_UP.as_slice(), &[ADD]].concat();
    let bytes = image(&program, &READ_COP0, WORD_MAX, 1);
    let entry = VirtualAddress(ENTRY);
    for mut machine in [
        load(&program, &READ_COP0, 0x0000_0000_8000_0000, 1),
        Machine::load_test_program(PhysicalAddress(0), entry, &bytes).unwrap(),
        Machine::load_m1_program(PhysicalAddress(0), entry, &bytes).unwrap(),
    ] {
        assert_eq!(run(&mut machine, 4).retired, 4);
        let digest = machine.state_digest();
        assert_eq!(
            run(&mut machine, 1),
            RunReport {
                exit: ExecutionExit::UnsupportedInstruction { word: ADD },
                retired: 0,
            }
        );
        assert_eq!(machine.state_digest(), digest);
    }
}
