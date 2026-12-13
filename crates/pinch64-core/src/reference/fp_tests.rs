// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;
use crate::{CartridgeImage, GuestTime, Snapshot};

const START: u64 = 20;
const LOAD_AT: PhysicalAddress = PhysicalAddress(0x400);
const ENTRY: VirtualAddress = VirtualAddress(0xffff_ffff_8000_0400);
const READBACK: VirtualAddress = VirtualAddress(ENTRY.0 + 4);
const VECTOR: VirtualAddress = VirtualAddress(0xffff_ffff_8000_0180);

// The destination aliases fs in each word. Binary operations use f4 as ft.
const ADD_S: u32 = 0x4604_1080;
const SUB_D: u32 = 0x4624_1081;
const MUL_S: u32 = 0x4604_1082;
const MUL_D: u32 = 0x4624_1082;
const DIV_S: u32 = 0x4604_1083;
const DIV_D: u32 = 0x4624_1083;
const SQRT_D: u32 = 0x4620_1084;
const READ_F2: u32 = 0x4422_1000; // dmfc1 v0, f2

fn code(words: &[u32]) -> [u8; LINE_BYTES] {
    let mut code = [0; LINE_BYTES];
    for (bytes, word) in code[..size_of_val(words)]
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .zip(words)
    {
        *bytes = word.to_be_bytes();
    }
    code
}

fn seed_operands(machine: &mut Machine, operands: [u64; 2]) {
    machine.cop0.as_mut().unwrap().status = 0x2400_0000; // CU1 and FR.
    machine.cpu.time = GuestTime::from_ticks(START);
    machine.cop1.write_doubleword(2, true, operands[0]);
    machine.cop1.write_doubleword(4, true, operands[1]);
}

fn warm_cartridge(words: &[u32], operands: [u64; 2]) -> Machine {
    let rom = include_bytes!("../../tests/fixtures/libdragon-ipl3-compat.z64").to_vec();
    let mut machine = Machine::start_cartridge_ipl3(CartridgeImage::from_bytes(rom).unwrap())
        .expect("authenticated cartridge handoff");
    machine.cpu.pc = ENTRY;
    seed_operands(&mut machine, operands);

    let program = code(words);
    let load = LOAD_AT.0 as usize;
    machine.ram[load..load + program.len()].copy_from_slice(&program);
    machine
        .icache
        .get_or_insert_with(Box::default)
        .fill(ENTRY, LOAD_AT, program);
    machine
}

fn request(instruction_budget: u64) -> RunRequest {
    RunRequest {
        stop_at: None,
        instruction_budget,
        event_at: None,
    }
}

fn run_through_readback(machine: &mut Machine) {
    assert_eq!(
        machine.run(request(2)),
        RunReport {
            exit: ExecutionExit::BudgetExhausted,
            retired: 2,
        }
    );
}

fn single_bits(value: f32) -> u64 {
    u64::from(value.to_bits())
}

#[test]
fn cartridge_cop1_compute_clocks_use_the_original_operands() {
    // NEC Table 7-14 and the pinned nemu64-test single-instruction timings.
    // The transfer reads the arithmetic result on the first available tick.
    let s = single_bits;
    let d = f64::to_bits;
    let cases = [
        ("ADD.S cancellation", ADD_S, [s(1.0), s(-1.0)], s(0.0), 3),
        ("ADD.S negative zero", ADD_S, [s(-0.0), s(3.0)], s(3.0), 2),
        ("SUB.D normals", SUB_D, [d(3.0), d(2.0)], d(1.0), 3),
        (
            "MUL.S negative power in fs",
            MUL_S,
            [s(-2.0), s(3.0)],
            s(-6.0),
            2,
        ),
        ("MUL.S normals", MUL_S, [s(1.5), s(1.5)], s(2.25), 5),
        (
            "MUL.D negative power in ft",
            MUL_D,
            [d(3.0), d(-0.5)],
            d(-1.5),
            2,
        ),
        ("MUL.D normals", MUL_D, [d(1.5), d(1.5)], d(2.25), 8),
        ("DIV.S exact", DIV_S, [s(1.0), s(1.0)], s(1.0), 29),
        (
            "DIV.S masked divide by zero",
            DIV_S,
            [s(1.0), s(-0.0)],
            s(f32::NEG_INFINITY),
            2,
        ),
        ("SQRT.D exact", SQRT_D, [d(16.0), 0], d(4.0), 58),
        ("SQRT.D negative zero", SQRT_D, [d(-0.0), 0], d(-0.0), 2),
        ("CVT.S.D", 0x4620_10a0, [d(1.5), 0], s(1.5), 2),
        ("CVT.D.S", 0x4600_10a1, [s(1.5), 0], d(1.5), 1),
        ("TRUNC.W.S zero", 0x4600_108d, [s(0.0), 0], 0, 5),
        ("ROUND.L.D", 0x4620_1088, [d(-1.75), 0], (-2i64) as u64, 5),
        ("CVT.S.W low zero", 0x4680_10a0, [1 << 32, 0], s(0.0), 2),
        (
            "CVT.D.L nonzero",
            0x46a0_10a1,
            [1 << 32, 0],
            d(4294967296.0),
            5,
        ),
    ];
    for (name, instruction, operands, result, clocks) in cases {
        let mut machine = warm_cartridge(&[instruction, READ_F2], operands);
        run_through_readback(&mut machine);
        assert_eq!(machine.cpu.time.ticks(), START + clocks + 1, "{name}");
        let value = machine.cpu.register(2).unwrap();
        assert_eq!(value, result, "{name}");
    }
}

fn run_to(machine: &mut Machine, elapsed: u64, retired: u64) {
    let at = GuestTime::from_ticks(START + elapsed);
    assert_eq!(
        machine.run(RunRequest {
            event_at: Some(at),
            ..request(1)
        }),
        RunReport {
            exit: ExecutionExit::EventDue { at },
            retired
        }
    );
    assert_eq!(machine.cpu.time, at);
}

fn finish_divide(machine: &mut Machine) {
    run_to(machine, 58, 0);
    assert_eq!(machine.cpu.pc, READBACK);
    assert_eq!(machine.cpu.register(2), Some(0));
    run_to(machine, 59, 1);
    assert_eq!(machine.cpu.register(2), Some(4.0f64.to_bits()));
}

#[test]
fn cartridge_cop1_divide_stall_replays_from_a_saved_event_boundary() {
    let mut machine = warm_cartridge(&[DIV_D, READ_F2], [12.0f64.to_bits(), 3.0f64.to_bits()]);
    run_to(&mut machine, 1, 1);
    run_to(&mut machine, 17, 0);
    assert_eq!(machine.cpu.pc, READBACK);
    let checkpoint = Snapshot::from_bytes(&machine.snapshot_bytes(), &machine).unwrap();

    finish_divide(&mut machine);
    let uninterrupted = machine.state_digest();
    machine.restore_owned(checkpoint);
    finish_divide(&mut machine);
    assert_eq!(machine.state_digest(), uninterrupted);
}

#[test]
fn cartridge_enabled_cop1_exception_keeps_the_existing_precise_exit() {
    let source = single_bits(1.0);
    let mut machine = warm_cartridge(&[DIV_S, READ_F2], [source, single_bits(-0.0)]);
    assert!(!machine.cop1.write_fcsr(1 << 10)); // Enable Divide by Zero.

    assert_eq!(
        machine.run(request(1)),
        RunReport {
            exit: ExecutionExit::FloatingPointExceptionDelivered,
            retired: 0
        }
    );
    assert_eq!(machine.cpu.time.ticks(), START);
    assert_eq!(machine.cpu.pc, VECTOR);
    assert_eq!(machine.cop0.as_ref().unwrap().epc, ENTRY);
    assert_eq!(machine.cop1.fcsr(), (1 << 15) | (1 << 10));
    assert_eq!(machine.cop1.read_doubleword(2, true), source);
}

fn install_count_handler(machine: &mut Machine) {
    let cop0 = machine.cop0.as_mut().unwrap();
    cop0.count_offset = 0;
    cop0.count_origin = 0;
    let mut handler = [0; LINE_BYTES];
    handler[..4].copy_from_slice(&0x4002_4800u32.to_be_bytes()); // mfc0 v0, Count
    machine
        .icache
        .as_mut()
        .unwrap()
        .fill(VECTOR, PhysicalAddress(0x180), handler);
}

#[test]
fn unusable_coprocessor_waits_before_the_first_handler_read() {
    for (word, exit, ce) in [
        (DIV_D, ExecutionExit::Cop1UnusableDelivered, 1),
        (0x4684_1080, ExecutionExit::Cop1UnusableDelivered, 1), // invalid ADD.W
        (0xd402_0001, ExecutionExit::Cop1UnusableDelivered, 1), // misaligned LDC1
        (0x4802_0000, ExecutionExit::Cop2UnusableDelivered, 2), // MFC2
    ] {
        let mut machine = warm_cartridge(&[word], PAIR_OPERANDS);
        machine.cop0.as_mut().unwrap().status = 0;
        install_count_handler(&mut machine);
        let initial = machine.snapshot();
        let expected = RunReport { exit, retired: 0 };
        assert_eq!(machine.run(request(1)), expected);
        assert_eq!(machine.cpu.time.ticks(), START);
        let registers = machine.exception_registers().unwrap();
        assert_eq!(registers.epc, ENTRY);
        assert_eq!(registers.cause & 0xb000_007c, (ce << 28) | (11 << 2));
        assert_eq!(machine.cop1.read_doubleword(2, true), PAIR_OPERANDS[0]);
        let delivered = machine.state_digest();
        machine.restore_owned(initial);
        assert_eq!(machine.run_integer_ir(request(1)).run, expected);
        assert_eq!(machine.state_digest(), delivered);

        run_to(&mut machine, 2, 0);
        let checkpoint = Snapshot::from_bytes(&machine.snapshot_bytes(), &machine).unwrap();
        let finish = |machine: &mut Machine| {
            run_to(machine, 4, 0);
            assert_eq!(machine.cpu.pc, VECTOR);
            run_to(machine, 5, 1);
            assert_eq!(machine.cpu.register(2), Some((START + 4) / 2));
            machine.state_digest()
        };
        let expected = finish(&mut machine);
        machine.restore_owned(checkpoint);
        assert_eq!(finish(&mut machine), expected);
    }
}

#[test]
fn cartridge_cop1_faults_delay_handler_issue_without_retiring() {
    // JustFire subtracts two clocks for JALR and its slot. Our starting
    // MFC0 also retires before the fault, so the pending interval is one
    // less than the published end-to-end measurement.
    for (word, source, measured) in [
        (0x4604_1090, 17, 6),                         // undefined function 16 in S
        (0x46a4_10af, 17, 6),                         // undefined function 47 in L
        (0x4684_1080, 17, 7),                         // ADD.W
        (0x46a0_10a4, 17, 7),                         // CVT.W.L
        (0x4620_10a1, 1.0f64.to_bits(), 6),           // invalid CVT.D.D
        (0x4620_108c, 2147483648.0f64.to_bits(), 10), // ROUND.W.D
        (0x4620_108c, 4294967296.0f64.to_bits(), 7),
        (DIV_D, 1.0f64.to_bits(), 63), // inexact 1/3
    ] {
        let mut machine = warm_cartridge(&[word, READ_F2], [source, 3.0f64.to_bits()]);
        assert!(!machine.cop1.write_fcsr(1 << 7)); // Enable Inexact.
        install_count_handler(&mut machine);
        let expected = RunReport {
            exit: ExecutionExit::FloatingPointExceptionDelivered,
            retired: 0,
        };
        assert_eq!(machine.run(request(1)), expected);
        assert_eq!(machine.cpu.time.ticks(), START);
        assert_eq!(machine.cpu.pc, VECTOR);
        assert_eq!(machine.cop1.read_doubleword(2, true), source);
        let wait = measured - 1;
        run_to(&mut machine, wait / 2, 0);
        let checkpoint = Snapshot::from_bytes(&machine.snapshot_bytes(), &machine).unwrap();
        let finish = |machine: &mut Machine| {
            run_to(machine, wait, 0);
            assert_eq!(machine.cpu.pc, VECTOR);
            assert_eq!(machine.cpu.register(2), Some(0));
            run_to(machine, wait + 1, 1);
            assert_eq!(machine.cpu.register(2), Some((START + wait) / 2));
            machine.state_digest()
        };
        let uninterrupted = finish(&mut machine);
        machine.restore_owned(checkpoint);
        assert_eq!(finish(&mut machine), uninterrupted);
    }
}

#[test]
fn direct_cop1_divide_keeps_the_one_tick_retirement_coordinate() {
    let mut machine =
        Machine::load_kernel_test_program(LOAD_AT, ENTRY, &code(&[DIV_D, READ_F2])).unwrap();
    seed_operands(&mut machine, [12.0f64.to_bits(), 3.0f64.to_bits()]);

    run_through_readback(&mut machine);
    assert_eq!(machine.cpu.time.ticks(), START + 2);
    assert_eq!(machine.cpu.register(2), Some(4.0f64.to_bits()));
}

const ADD_D_F0: u32 = 0x4624_1000; // add.d f0, f2, f4
const ADD_D_READ_FS: u32 = 0x4624_0180; // add.d f6, f0, f4
const ADD_D_READ_FT: u32 = 0x4620_1180; // add.d f6, f2, f0
const READ_F6: u32 = 0x4422_3000; // dmfc1 v0, f6
const DEPENDENT_PAIR: [u32; 3] = [ADD_D_F0, ADD_D_READ_FS, READ_F6];
const PAIR_OPERANDS: [u64; 2] = [5.0f64.to_bits(), 3.0f64.to_bits()];

#[test]
fn cartridge_cop1_dependency_matches_the_immediate_encoded_sources() {
    // NEC Table 7-14 and nemu64-test's adjacent COP1 pairs. These totals
    // include the one-clock integer readback at the end of each sequence.
    let cases: &[(&str, &[u32], f64, u64)] = &[
        ("fs match", &DEPENDENT_PAIR, 11.0, 8),
        ("ft match", &[ADD_D_F0, ADD_D_READ_FT, READ_F6], 13.0, 8),
        // ABS reads its value from f2 even though the encoded ft is f0.
        ("unary ft=0", &[ADD_D_F0, 0x4620_1185, READ_F6], 5.0, 6),
        ("unary ft=2", &[ADD_D_F0, 0x4622_1185, READ_F6], 5.0, 5),
        // sub.d f0, f2, f4; dmfc1 v0, f0
        (
            "destination alone",
            &[ADD_D_F0, 0x4624_1001, 0x4422_0000],
            2.0,
            7,
        ),
        (
            "intervening nop",
            &[ADD_D_F0, 0, ADD_D_READ_FS, READ_F6],
            11.0,
            8,
        ),
    ];
    for &(name, words, result, clocks) in cases {
        let mut machine = warm_cartridge(words, PAIR_OPERANDS);
        let retired = words.len() as u64;
        assert_eq!(
            machine.run(request(retired)),
            RunReport {
                exit: ExecutionExit::BudgetExhausted,
                retired
            },
            "{name}"
        );
        assert_eq!(machine.cpu.time.ticks(), START + clocks, "{name}");
        assert_eq!(machine.cpu.register(2), Some(result.to_bits()), "{name}");
    }
}

#[test]
fn cartridge_cop1_dependency_replays_with_the_producer_still_stalling() {
    let mut machine = warm_cartridge(&DEPENDENT_PAIR, PAIR_OPERANDS);
    run_to(&mut machine, 1, 1);
    assert_eq!(machine.cpu.pc, READBACK);
    assert_eq!(machine.cpu_stall.unwrap().pending, 2);
    let checkpoint = Snapshot::from_bytes(&machine.snapshot_bytes(), &machine).unwrap();

    let finish = |machine: &mut Machine, run: fn(&mut Machine, RunRequest) -> RunReport| {
        let expected = RunReport {
            exit: ExecutionExit::BudgetExhausted,
            retired: 1,
        };
        assert_eq!(run(machine, request(1)), expected);
        assert_eq!(machine.cpu.time.ticks(), START + 4);
        assert_eq!(machine.cpu_stall.unwrap().pending, 3);
        assert_eq!(run(machine, request(1)), expected);
        assert_eq!(machine.cpu.time.ticks(), START + 8);
        assert_eq!(machine.cpu.register(2), Some(11.0f64.to_bits()));
        machine.state_digest()
    };
    let uninterrupted = finish(&mut machine, Machine::run);
    for run in [
        Machine::run as fn(&mut Machine, RunRequest) -> RunReport,
        |machine, request| {
            let report = machine.run_integer_ir(request);
            assert_eq!(report.ir_retired, 1);
            report.run
        },
    ] {
        machine.restore(&checkpoint);
        assert_eq!(finish(&mut machine, run), uninterrupted);
    }
}

#[test]
fn direct_cop1_dependency_keeps_the_one_tick_retirement_coordinate() {
    let mut machine =
        Machine::load_kernel_test_program(LOAD_AT, ENTRY, &code(&DEPENDENT_PAIR)).unwrap();
    seed_operands(&mut machine, PAIR_OPERANDS);
    assert_eq!(
        machine.run(request(3)),
        RunReport {
            exit: ExecutionExit::BudgetExhausted,
            retired: 3
        }
    );
    assert_eq!(machine.cpu.time.ticks(), START + 3);
    assert_eq!(machine.cpu.register(2), Some(11.0f64.to_bits()));
}
