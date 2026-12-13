// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;
use crate::{CartridgeImage, GuestTime, Snapshot};

const LOAD_AT: PhysicalAddress = PhysicalAddress(0x041c);
const BRANCH: VirtualAddress = VirtualAddress(0xffff_ffff_8000_041c);
const SLOT: VirtualAddress = VirtualAddress(BRANCH.0 + 4);
const FALLTHROUGH: VirtualAddress = VirtualAddress(BRANCH.0 + 8);
const TARGET: VirtualAddress = VirtualAddress(BRANCH.0 + 12);
const WORDS: [u32; 4] = [
    0x5020_0002, // beql at, zero, TARGET
    0x2402_002a, // addiu v0, zero, 42 (slot)
    0x2403_0063, // addiu v1, zero, 99 (fallthrough)
    0x2404_007b, // addiu a0, zero, 123 (target)
];

fn warm_cartridge(taken: bool) -> Machine {
    // Boot seven NOPs so the branch ends a warm line, with the next
    // line still cold. IPL3 configures the RDRAM backing the fetch miss.
    let mut rom = include_bytes!("../../tests/fixtures/libdragon-ipl3-compat.z64").to_vec();
    rom[0x10..0x14].copy_from_slice(&64u32.to_be_bytes());
    let payload = rom.len();
    rom.resize(payload + 28, 0);
    rom.extend(WORDS.into_iter().flat_map(u32::to_be_bytes));
    rom.resize(payload + 64, 0);
    let mut machine =
        Machine::start_cartridge_ipl3(CartridgeImage::from_bytes(rom).unwrap()).unwrap();
    assert_eq!(
        machine
            .run(RunRequest {
                stop_at: Some(BRANCH),
                event_at: None,
                instruction_budget: 2_000_000,
            })
            .exit,
        ExecutionExit::ReachedPc
    );
    machine.cpu.gpr[1] = u64::from(!taken);
    machine.cpu.gpr[2..=4].fill(0);
    if taken {
        let slot = LOAD_AT.0 as usize + 4;
        machine.icache.as_mut().unwrap().fill(
            SLOT,
            PhysicalAddress(slot as u32),
            machine.ram[slot..slot + LINE_BYTES].try_into().unwrap(),
        );
    }
    machine
}

fn run_tick(machine: &mut Machine, retired: u64) {
    let at = GuestTime::from_ticks(machine.cpu.time.ticks() + 1);
    assert_eq!(
        machine.run(RunRequest {
            stop_at: None,
            instruction_budget: 1,
            event_at: Some(at),
        }),
        RunReport {
            exit: ExecutionExit::EventDue { at },
            retired,
        }
    );
    assert_eq!(machine.cpu.time, at);
}

fn check_annul_pending(machine: &Machine, pending: u32) {
    assert_eq!(machine.cpu_stall.unwrap().pending, pending);
    assert_eq!(machine.cpu.pc, FALLTHROUGH);
    assert_eq!(machine.cpu.delay_slot, None);
    assert_eq!(machine.cpu.register(2), Some(0));
    assert_eq!(machine.cpu.register(3), Some(0));
    let icache = machine.icache.as_ref().unwrap();
    assert!(icache.read(SLOT, PhysicalAddress(LOAD_AT.0 + 4)).is_none());
}

fn finish_annul(machine: &mut Machine) {
    check_annul_pending(machine, 1);
    run_tick(machine, 0);
    check_annul_pending(machine, 0);

    // The first fetch from the next line is the fallthrough. Its miss owes
    // fill clocks after retirement, beyond this observation boundary.
    run_tick(machine, 1);
    assert_eq!(machine.cpu.pc, TARGET);
    assert_eq!(machine.cpu.register(2), Some(0));
    assert_eq!(machine.cpu.register(3), Some(99));
}

#[test]
fn cartridge_untaken_beql_snapshots_one_tick_before_the_annul() {
    let mut machine = warm_cartridge(false);
    run_tick(&mut machine, 1);
    let checkpoint = Snapshot::from_bytes(&machine.snapshot_bytes(), &machine).unwrap();

    finish_annul(&mut machine);
    let uninterrupted = machine.state_digest();
    machine.restore_owned(checkpoint);
    finish_annul(&mut machine);
    assert_eq!(machine.state_digest(), uninterrupted);
}

#[test]
fn cartridge_taken_beql_retires_the_warm_slot_on_the_next_tick() {
    let mut machine = warm_cartridge(true);
    run_tick(&mut machine, 1);
    assert_eq!(machine.cpu_stall.unwrap().pending, 0);
    assert_eq!(machine.cpu.pc, SLOT);
    assert_eq!(
        machine.cpu.delay_slot,
        Some(DelaySlot {
            branch_pc: BRANCH,
            resume_pc: TARGET,
        })
    );

    run_tick(&mut machine, 1);
    assert_eq!(machine.cpu.pc, TARGET);
    assert_eq!(machine.cpu.delay_slot, None);
    assert_eq!(machine.cpu.register(2), Some(42));
    assert_eq!(machine.cpu.register(3), Some(0));
    run_tick(&mut machine, 1);
    assert_eq!(machine.cpu.register(4), Some(123));
}

#[test]
fn direct_untaken_beql_keeps_the_one_tick_retirement_coordinate() {
    let program: Vec<_> = WORDS.into_iter().flat_map(u32::to_be_bytes).collect();
    let mut machine = Machine::load_kernel_test_program(LOAD_AT, BRANCH, &program).unwrap();
    machine.cpu.gpr[1] = 1;

    run_tick(&mut machine, 1);
    assert_eq!(machine.cpu.pc, FALLTHROUGH);
    assert_eq!(machine.cpu.delay_slot, None);
    run_tick(&mut machine, 1);
    assert_eq!(machine.cpu.pc, TARGET);
    assert_eq!(machine.cpu.register(2), Some(0));
    assert_eq!(machine.cpu.register(3), Some(99));
}
