// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;
use crate::{CartridgeImage, GuestTime, Snapshot};

const ENTRY: VirtualAddress = VirtualAddress(0xffff_ffff_8000_0400);
const LOAD_AT: usize = 0x400;

fn warm_cartridge(count_write: u32, start: u64) -> Machine {
    let words = [
        0x4080_5800, // mtc0 zero, Compare
        count_write,
        0x4004_4800, // mfc0 a0, Count
        0x4005_4800, // mfc0 a1, Count
        0x4006_4800, // mfc0 a2, Count
        0x4007_4800, // mfc0 a3, Count
        0x4008_4800, // mfc0 t0, Count
        0x4009_4800, // mfc0 t1, Count
        0x4083_4800, // mtc0 v1, Count
        0x4080_5800, // mtc0 zero, Compare
        0,
        0,
        0,
        0,
        0,
        0,
    ];
    let mut machine = warm_program(&words, start);
    machine.cpu.gpr[2] = 0x1234_5678_ffff_ffff;
    machine.cpu.gpr[3] = 123;
    machine
}

fn warm_program(words: &[u32], start: u64) -> Machine {
    let program: Vec<_> = words.iter().copied().flat_map(u32::to_be_bytes).collect();
    let rom = include_bytes!("../../tests/fixtures/libdragon-ipl3-compat.z64").to_vec();
    let image = CartridgeImage::from_bytes(rom).unwrap();
    let mut machine = Machine::start_cartridge_ipl3(image).unwrap();
    machine.cpu.pc = ENTRY;
    machine.cpu.time = GuestTime::from_ticks(start);
    machine.ram[LOAD_AT..LOAD_AT + program.len()].copy_from_slice(&program);

    // Seed the warm fetch state before the first instruction so both write
    // phases have the same spacing and every read is one PClock apart.
    let cache = machine.icache.get_or_insert_with(Box::default);
    let (lines, tail) = program.as_chunks::<LINE_BYTES>();
    assert!(tail.is_empty());
    for (index, line) in lines.iter().enumerate() {
        let offset = (index * LINE_BYTES) as u32;
        cache.fill(
            VirtualAddress(ENTRY.0 + u64::from(offset)),
            PhysicalAddress(LOAD_AT as u32 + offset),
            *line,
        );
    }
    machine
}

fn run_warm(machine: &mut Machine, retired: u64, ticks: u64) {
    let before = machine.cpu.time.ticks();
    assert_eq!(
        machine.run(RunRequest {
            stop_at: None,
            instruction_budget: retired,
            event_at: None,
        }),
        RunReport {
            exit: ExecutionExit::BudgetExhausted,
            retired,
        }
    );
    assert_eq!(machine.cpu.time.ticks(), before + ticks);
}

fn timer_pending(machine: &Machine) -> bool {
    machine.cop0.as_ref().unwrap().cause & 0x8000 != 0
}

fn check_reads_and_timer(machine: &mut Machine, write_at: u64) {
    assert!(!timer_pending(machine));
    // MFC0 samples Count at the start of its tick. The third read still
    // sees FFFFFFFF, then the timer fires at the end of that same tick.
    let reads = [
        (u64::MAX, false),
        (u64::MAX, false),
        (u64::MAX, true),
        (0, true),
        (0, true),
        (1, true),
    ];
    for (index, (value, pending)) in reads.into_iter().enumerate() {
        run_warm(machine, 1, 1);
        let read = index + 1;
        assert_eq!(
            machine.cpu.register(index as u8 + 4),
            Some(value),
            "read {read} after write at {write_at}"
        );
        assert_eq!(
            timer_pending(machine),
            pending,
            "timer after read {read} and write at {write_at}"
        );
    }

    run_warm(machine, 1, 1); // Change Count, leaving IP7 pending.
    assert!(timer_pending(machine));
    run_warm(machine, 1, 1); // Compare clears IP7 before its stall.
    assert!(!timer_pending(machine));
}

#[test]
fn compare_polling_keeps_the_count_read_pair_in_phase() {
    // nemu64-test 9a8b9f7d Compare (signalling 2). A branch equalizes
    // the phase before setting Compare. Each five-instruction poll
    // takes six clocks, including the MFC0 Cause to SRL delay.
    let mut program = [0; 24];
    program[..17].copy_from_slice(&[
        0x4006_4800, // mfc0 a2, Count
        0x4008_4800, // mfc0 t0, Count
        0x10c8_0002, // beq a2, t0, aligned
        0,
        0,
        0x4006_4800, // aligned: mfc0 a2, Count
        0x24c6_0032, // addiu a2, a2, 50
        0,
        0x4086_5800, // mtc0 a2, Compare
        0,
        0,
        0x2403_0000, // addiu v1, zero, 0
        0x4004_6800, // poll: mfc0 a0, Cause
        0x0004_23c2, // srl a0, a0, 15
        0x3084_0001, // andi a0, a0, 1
        0x5080_fffc, // beqzl a0, poll
        0x2463_0001, // addiu v1, v1, 1
    ]);
    for start in [20, 21] {
        let mut machine = warm_program(&program, start);
        let report = machine.run(RunRequest {
            stop_at: Some(VirtualAddress(ENTRY.0 + 17 * 4)),
            instruction_budget: 200,
            event_at: None,
        });
        assert_eq!(report.exit, ExecutionExit::ReachedPc);
        assert!(timer_pending(&machine));
        assert_eq!(machine.cpu.gpr[3], 16); // (50 - 2) / 3
    }
}

#[test]
fn cartridge_count_writes_hold_reads_and_rebase_the_timer_at_both_phases() {
    for count_write in [0x4082_4800, 0x40a2_4800] {
        // mtc0 / dmtc0 v0, Count
        for start in [20, 21] {
            let mut machine = warm_cartridge(count_write, start);
            run_warm(&mut machine, 2, 3); // Compare, stall, then Count.
            let write_at = start + 3;
            assert_eq!(machine.cpu.time.ticks(), write_at);

            let checkpoint = Snapshot::from_bytes(&machine.snapshot_bytes(), &machine).unwrap();
            check_reads_and_timer(&mut machine, write_at);
            let uninterrupted = machine.state_digest();

            machine.restore_owned(checkpoint);
            check_reads_and_timer(&mut machine, write_at);
            assert_eq!(machine.state_digest(), uninterrupted);
        }
    }
}

#[test]
fn snapshot_cannot_extend_the_count_hold() {
    let mut machine = warm_cartridge(0x4082_4800, 20);
    run_warm(&mut machine, 2, 3);
    let digest = machine.state_digest();
    machine.cop0.as_mut().unwrap().count_origin += 1;
    assert_ne!(machine.state_digest(), digest);
    assert!(matches!(
        Snapshot::from_bytes(&machine.snapshot_bytes(), &machine),
        Err(crate::SnapshotError::InvalidState)
    ));
}
