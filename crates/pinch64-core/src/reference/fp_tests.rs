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

fn code(instruction: u32) -> [u8; LINE_BYTES] {
    let mut code = [0; LINE_BYTES];
    code[..4].copy_from_slice(&instruction.to_be_bytes());
    code[4..8].copy_from_slice(&0x4422_1000u32.to_be_bytes()); // dmfc1 v0, f2
    code
}

fn seed_operands(machine: &mut Machine, operands: [u64; 2]) {
    machine.cop0.as_mut().unwrap().status = 0x2400_0000; // CU1 and FR.
    machine.cpu.time = GuestTime::from_ticks(START);
    machine.cop1.write_doubleword(2, true, operands[0]);
    machine.cop1.write_doubleword(4, true, operands[1]);
}

fn warm_cartridge(instruction: u32, operands: [u64; 2]) -> Machine {
    let rom = include_bytes!("../../tests/fixtures/libdragon-ipl3-compat.z64").to_vec();
    let mut machine = Machine::start_cartridge_ipl3(CartridgeImage::from_bytes(rom).unwrap())
        .expect("authenticated cartridge handoff");
    machine.cpu.pc = ENTRY;
    seed_operands(&mut machine, operands);

    let program = code(instruction);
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
        let mut machine = warm_cartridge(instruction, operands);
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
    let mut machine = warm_cartridge(DIV_D, [12.0f64.to_bits(), 3.0f64.to_bits()]);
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
    let mut machine = warm_cartridge(DIV_S, [source, single_bits(-0.0)]);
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

#[test]
fn direct_cop1_divide_keeps_the_one_tick_retirement_coordinate() {
    let mut machine = Machine::load_kernel_test_program(LOAD_AT, ENTRY, &code(DIV_D)).unwrap();
    seed_operands(&mut machine, [12.0f64.to_bits(), 3.0f64.to_bits()]);

    run_through_readback(&mut machine);
    assert_eq!(machine.cpu.time.ticks(), START + 2);
    assert_eq!(machine.cpu.register(2), Some(4.0f64.to_bits()));
}
