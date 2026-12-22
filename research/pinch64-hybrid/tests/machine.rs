// SPDX-License-Identifier: GPL-3.0-or-later

//! The runtime inside a whole machine: a small guest boots through
//! libdragon's IPL3, handles its own exceptions and rewrites its own code.

use pinch64_core::{CartridgeImage, ExecutionExit, Machine, RunRequest, Snapshot};
use pinch64_hybrid::{Hybrid, Options};
use std::path::PathBuf;

const LOAD: u32 = 0x8001_0000;
/// `run` calls end at exceptions, so requests are repeated up to this total.
const BOOT: u64 = 8_000_000;

/// Counts passes in S1. Each pass calls a function that adds a constant to
/// S0, then makes a system call. The handler at the general vector skips the
/// call. When S1 reaches S2 the guest stores a new add over the old one.
fn guest() -> Vec<u32> {
    let handler = [
        0x401a_7000, // mfc0 k0, EPC
        0x275a_0004, // addiu k0, k0, 4
        0x409a_7000, // mtc0 k0, EPC
        0,
        0,
        0x4200_0018, // eret
        0,
    ];
    let mut words = vec![
        0x4080_6000, // mtc0 zero, Status
        0x3c08_8000, // lui t0, 0x8000
    ];
    for (index, word) in handler.iter().enumerate() {
        words.push(0x3c09_0000 | word >> 16); // lui t1, high
        words.push(0x3529_0000 | word & 0xffff); // ori t1, t1, low
        words.push(0xad09_0180 + 4 * index as u32); // sw t1, 0x180+n(t0)
    }
    words.extend([
        0x2410_0000, // addiu s0, zero, 0
        0x2411_0000, // addiu s1, zero, 0
        0x2412_0bb8, // addiu s2, zero, 3000
    ]);
    let pass = words.len() as u32;
    let function = pass + 14;
    let store = LOAD + 4 * function;
    words.extend([
        0x0c00_0000 | (store >> 2) & 0x03ff_ffff, // jal function
        0x2631_0001,                              // addiu s1, s1, 1
        0x0000_000c,                              // syscall
        0x1632_fffc,                              // bne s1, s2, pass
        0,
        0x3c08_0000 | store >> 16,    // lui t0, high
        0x3508_0000 | store & 0xffff, // ori t0, t0, low
        0x3c09_2610,                  // lui t1, high of the new add
        0x3529_0005,                  // ori t1, t1, 5
        0xad09_0000,                  // sw t1, 0(t0)
        0x1000_fff5,                  // b pass
        0,
        0,
        0,
        0x2610_0001, // function: addiu s0, s0, 1
        0x03e0_0008, // jr ra
        0,
    ]);
    words
}

fn cartridge() -> CartridgeImage {
    let words = guest();
    let half = |value: u16| value.to_be_bytes().to_vec();
    let word = |value: u32| value.to_be_bytes().to_vec();
    let bytes = 4 * words.len() as u32;
    let mut elf = b"\x7fELF\x01\x02\x01\0\0\0\0\0\0\0\0\0".to_vec();
    elf.extend([half(2), half(8), word(1), word(LOAD), word(52), word(0)].concat());
    elf.extend([word(0x2000_0000), half(52), half(32), half(1)].concat());
    elf.extend([half(40), half(0), half(0)].concat());
    elf.extend([word(1), word(128), word(LOAD), word(LOAD), word(bytes)].concat());
    elf.extend([word(bytes), word(7), word(16)].concat());
    elf.resize(128, 0);
    elf.extend(words.iter().flat_map(|word| word.to_be_bytes()));
    let mut rom =
        include_bytes!("../../../crates/pinch64-core/tests/fixtures/libdragon-ipl3-prod.z64")
            .to_vec();
    rom.resize(rom.len().next_multiple_of(256) + 2 * 256, 0);
    rom.extend(elf);
    rom.resize(rom.len().next_multiple_of(0x1000), 0);
    CartridgeImage::from_bytes(rom).unwrap()
}

fn machine(options: Options) -> Machine {
    let mut machine = Machine::start_cartridge_ipl3(cartridge()).unwrap();
    let contract = options.contract;
    machine.set_flat_engine(Box::new(Hybrid::new(options)), contract);
    machine
}

fn run(machine: &mut Machine, mut instructions: u64) {
    while instructions > 0 {
        let report = machine.run(RunRequest {
            stop_at: None,
            instruction_budget: instructions,
            event_at: None,
        });
        instructions -= report.retired;
        assert!(
            matches!(
                report.exit,
                ExecutionExit::BudgetExhausted | ExecutionExit::SoftwareExceptionDelivered { .. }
            ),
            "{report:?} at {:x?}",
            machine.observe_cpu().pc
        );
    }
}

/// Run until the guest has made `passes` calls.
fn run_to_pass(machine: &mut Machine, passes: u64) {
    let mut total = 0;
    while !(machine.flat_engine().unwrap().1.engaged_at.is_some()
        && register(machine, 18) == 3000
        && register(machine, 17) >= passes)
    {
        run(machine, 200);
        total += 200;
        assert!(total < BOOT, "the guest starts");
    }
}

fn register(machine: &Machine, index: u8) -> u64 {
    machine.observe_cpu().register(index).unwrap()
}

fn sum(machine: &Machine) -> u64 {
    register(machine, 16)
}

fn engine(machine: &mut Machine) -> &mut Hybrid {
    let (engine, _) = machine.flat_engine().unwrap();
    engine.as_any().downcast_mut().unwrap()
}

#[test]
fn a_new_machine_continues_from_any_instruction() {
    let mut running = machine(Options::default());
    run_to_pass(&mut running, 100);
    let (mut vector, mut slot) = (0, 0);
    for _ in 0..60 {
        run(&mut running, 37);
        let cpu = running.observe_cpu();
        vector += u32::from(cpu.pc.0 < 0xffff_ffff_8000_0400);
        slot += u32::from(cpu.delay_slot.is_some());

        let mut restored = machine(Options::default());
        let snapshot = Snapshot::from_bytes(&running.snapshot_bytes(), &restored).unwrap();
        restored.restore(&snapshot);
        run(&mut restored, 5000);
        run(&mut running, 5000);
        assert_eq!(restored.state_digest(), running.state_digest(), "{cpu:x?}");
    }
    assert!(vector > 5, "{vector} checkpoints in the exception vector");
    assert!(slot > 0, "{slot} checkpoints in a delay slot");
}

#[test]
fn restoring_in_place_does_not_run_code_from_after_the_checkpoint() {
    let directory =
        PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("machine-{}", std::process::id()));
    let mut prepared = machine(Options {
        prepare: true,
        cache: Some(directory.clone()),
        ..Options::default()
    });
    run_to_pass(&mut prepared, 1000);
    let checkpoint = prepared.snapshot();
    let before = sum(&prepared);

    // Prepare the first version too, so that its replacement is noticed.
    engine(&mut prepared).finish();
    run_to_pass(&mut prepared, 2900);
    engine(&mut prepared).finish();

    // The guest now adds 5 on each pass, all in prepared code.
    run_to_pass(&mut prepared, 4000);
    for _ in 0..3 {
        engine(&mut prepared).finish();
        run(&mut prepared, 100_000);
    }
    let before_replaced = engine(&mut prepared).counters();
    let (sum_before, passes) = (sum(&prepared), register(&prepared, 17));
    run(&mut prepared, 20_000);
    let after = engine(&mut prepared).counters();
    let native = after.native - before_replaced.native;
    assert!(native > 9 * (after.interpreted - before_replaced.interpreted));
    let added = sum(&prepared) - sum_before;
    let passes = register(&prepared, 17) - passes;
    assert!(
        added.abs_diff(5 * passes) <= 5,
        "{added} in {passes} passes"
    );

    prepared.restore(&checkpoint);
    run(&mut prepared, 10_000);
    let mut fresh = machine(Options::default());
    fresh.restore(&checkpoint);
    run(&mut fresh, 10_000);
    let passes = register(&prepared, 17) - 1000;
    assert!(
        (sum(&prepared) - before).abs_diff(passes) <= 20,
        "adds 1 again"
    );
    assert_eq!(prepared.state_digest(), fresh.state_digest());
    let _ = std::fs::remove_dir_all(directory);
}
