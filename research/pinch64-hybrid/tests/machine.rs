// SPDX-License-Identifier: GPL-3.0-or-later

//! The runtime inside a whole machine: a small guest boots through
//! libdragon's IPL3, handles its own exceptions and rewrites its own code.

use pinch64_core::flat::Contract;
use pinch64_core::{CartridgeImage, ExecutionExit, Machine, RunRequest, Snapshot};
use pinch64_hybrid::{Compiler, Hybrid, Options};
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
    image(&guest())
}

/// `words` as the program that libdragon's IPL3 loads and enters.
fn image(words: &[u32]) -> CartridgeImage {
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
    machine_of(cartridge(), options)
}

fn machine_of(cartridge: CartridgeImage, options: Options) -> Machine {
    let mut machine = Machine::start_cartridge_ipl3(cartridge).unwrap();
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
        // A burst can end one instruction late, after a delay slot.
        instructions = instructions.saturating_sub(report.retired);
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
    let mut vector = 0;
    for index in 0..60 {
        // An uneven step, so that checkpoints fall all over the guest's pass.
        run(&mut running, 37 + index);
        let cpu = running.observe_cpu();
        vector += u32::from(cpu.pc.0 < 0xffff_ffff_8000_0400);

        let mut restored = machine(Options::default());
        let snapshot = Snapshot::from_bytes(&running.snapshot_bytes(), &restored).unwrap();
        restored.restore(&snapshot);
        run(&mut restored, 5000);
        run(&mut running, 5000);
        assert_eq!(restored.state_digest(), running.state_digest(), "{cpu:x?}");
    }
    assert!(vector > 5, "{vector} checkpoints in the exception vector");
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

/// An RSP wait that compares what it reads with the last value. A lap is
/// three words.
const COMPARING: [u32; 8] = [
    0x4009_5000, // mfc0 t1, DPC_CURRENT
    0x4008_5000, // wait: mfc0 t0, DPC_CURRENT
    0x1109_fffe, // beq t0, t1, wait
    0,
    0x254a_0001, // addiu t2, t2, 1
    0x0100_4825, // or t1, t0, zero
    0x0800_0001, // j wait
    0,
];

/// An RSP wait that subtracts the last value from what it reads and tests
/// the difference. A lap is four words, and the first lap of each wait sets
/// t3.
const SUBTRACTING: [u32; 9] = [
    0x4009_5000, // mfc0 t1, DPC_CURRENT
    0x4008_5000, // wait: mfc0 t0, DPC_CURRENT
    0x0109_5823, // subu t3, t0, t1
    0x1160_fffd, // beq t3, zero, wait
    0,
    0x254a_0001, // addiu t2, t2, 1
    0x0100_4825, // or t1, t0, zero
    0x0800_0001, // j wait
    0,
];

/// An RSP wait that reloads the last value from DMEM on every lap, as
/// shipped microcode does. A lap is four words.
const RELOADING: [u32; 10] = [
    0x4009_5000, // mfc0 t1, DPC_CURRENT
    0xac09_0040, // sw t1, 0x40(zero)
    0x4008_5000, // wait: mfc0 t0, DPC_CURRENT
    0x8c09_0040, // lw t1, 0x40(zero)
    0x1109_fffd, // beq t0, t1, wait
    0,
    0x254a_0001, // addiu t2, t2, 1
    0xac08_0040, // sw t0, 0x40(zero)
    0x0800_0002, // j wait
    0,
];

/// An RSP wait whose read is in the slot of a branch that is never taken. A
/// lap is four words, and none passes: the check takes no read in a slot.
const IN_A_SLOT: [u32; 9] = [
    0x4009_5000, // mfc0 t1, DPC_CURRENT
    0x1400_ffff, // wait: bne zero, zero, wait
    0x4008_5000, // mfc0 t0, DPC_CURRENT
    0x1109_fffd, // beq t0, t1, wait
    0,
    0x254a_0001, // addiu t2, t2, 1
    0x0100_4825, // or t1, t0, zero
    0x0800_0001, // j wait
    0,
];

/// Starts the RSP program `rsp`, which waits for DPC_CURRENT to change,
/// counts in S1 to 3,000, gives the RDP 64 commands from RDRAM, then counts
/// in S0. The commands are empty but for a Sync Full halfway, which raises
/// the RDP's interrupt. At 1,500 it gives the RDP one more command, after
/// which DPC_CURRENT holds at once. From then on it keeps MI_INTR in S4.
/// The RSP counts each change in its own t2 and waits again.
fn waiting_guest(rsp: &[u32]) -> Vec<u32> {
    let mut words = vec![
        0x4080_6000, // mtc0 zero, Status
        0x3c08_a400, // lui t0, 0xa400
    ];
    for (index, word) in rsp.iter().enumerate() {
        words.push(0x3c09_0000 | word >> 16); // lui t1, high
        words.push(0x3529_0000 | word & 0xffff); // ori t1, t1, low
        words.push(0xad09_1000 + 4 * index as u32); // sw t1, 0x1000+n(t0)
    }
    words.extend([
        0x3c0a_a408, // lui t2, 0xa408
        0xad40_0000, // sw zero, 0(t2): SP_PC
        0x3c0a_a404, // lui t2, 0xa404
        0x2409_0001, // addiu t1, zero, 1
        0xad49_0010, // sw t1, 0x10(t2): SP_STATUS, clear halt
        0x2410_0000, // addiu s0, zero, 0
        0x2411_0000, // addiu s1, zero, 0
        0x2412_0bb8, // addiu s2, zero, 3000
        0x2413_05dc, // addiu s3, zero, 1500
        0x2631_0001, // spin: addiu s1, s1, 1
        0x1632_fffe, // bne s1, s2, spin
        0,
        0x3c0b_a002, // lui t3, 0xa002
        0x3c09_e900, // lui t1, 0xe900: Sync Full
        0xad69_0100, // sw t1, 0x100(t3): the 33rd command
        0x3c0c_a430, // lui t4, 0xa430
        0x3c0a_a410, // lui t2, 0xa410
        0x3c09_0002, // lui t1, 2
        0xad49_0000, // sw t1, 0(t2): DPC_START
        0x2529_0200, // addiu t1, t1, 512
        0xad49_0004, // sw t1, 4(t2): DPC_END
        0x2610_0001, // count: addiu s0, s0, 1
        0x1613_fffe, // bne s0, s3, count
        0,
        0x2529_0008, // addiu t1, t1, 8
        0xad49_0004, // sw t1, 4(t2): DPC_END
        0x2610_0001, // on: addiu s0, s0, 1
        0x1000_fffe, // b on
        0x8d94_0008, // lw s4, 8(t4): MI_INTR
    ]);
    words
}

#[test]
fn a_wait_for_the_rdp_ends_the_same_whether_or_not_its_laps_run() {
    // At the usual 1.5 ticks a word, a lap is longer than the two ticks
    // between a transfer's doublewords, so laps pass only while nothing
    // arrives. At half a tick a word they also pass between arrivals, where
    // one lap too many would miss a change that the RSP counts.
    for rsp_half_ticks in [3, 1] {
        for compiled in [false, true] {
            wait_both_ways(&COMPARING, 3, true, rsp_half_ticks, compiled);
            wait_both_ways(&SUBTRACTING, 4, true, rsp_half_ticks, compiled);
            wait_both_ways(&RELOADING, 4, true, rsp_half_ticks, compiled);
            wait_both_ways(&IN_A_SLOT, 4, false, rsp_half_ticks, compiled);
        }
    }
}

/// `rsp` waits in laps of `lap` words, which pass at once if `passes`. With
/// `compiled`, the RSP's words other than the read run in compiled code once
/// that is ready.
fn wait_both_ways(rsp: &[u32], lap: u64, passes: bool, rsp_half_ticks: u32, compiled: bool) {
    let start = |every_lap| {
        machine_of(
            image(&waiting_guest(rsp)),
            Options {
                prepare: compiled,
                rsp_only: compiled,
                compiler: Compiler::Cranelift,
                every_lap,
                contract: Contract {
                    rsp_half_ticks,
                    ..Contract::default()
                },
                ..Options::default()
            },
        )
    };
    let (mut passing, mut each) = (start(false), start(true));
    let stats = |machine: &mut Machine| machine.flat_engine().unwrap().1;
    let mut compared = 0;
    let mut before = 0;
    // Compare through the boot, the wait and 3,000 counts after the commands.
    while register(&passing, 16) < 3000 {
        let waiting = register(&passing, 18) == 3000;
        let chunk = if waiting { 500 } else { 50_000 };
        run(&mut passing, chunk);
        run(&mut each, chunk);
        assert_eq!(passing.state_digest(), each.state_digest());
        // Compiled code is then in use from the same point in both.
        engine(&mut passing).finish();
        engine(&mut each).finish();
        compared += chunk;
        assert!(compared < BOOT, "the guest starts");
        if register(&passing, 16) == 0 {
            before = stats(&mut passing).rsp_poll_laps;
        }
    }
    // The Sync Full was reached: the RDP's interrupt is raised.
    assert_eq!(register(&passing, 20) & 0x20, 0x20);
    for machine in [&mut passing, &mut each] {
        let native = engine(machine).counters().rsp_native;
        assert_eq!(native != 0, compiled, "{native} compiled RSP words");
    }
    let (passed, stepped) = (stats(&mut passing), stats(&mut each));
    assert_eq!(stepped.rsp_poll_laps, 0);
    if !passes {
        assert_eq!(passed.rsp_poll_laps, 0);
        return;
    }
    // The RSP waits both before the commands and after they have arrived.
    assert!(before > 1000, "{before} laps before the commands");
    assert!(passed.rsp_poll_laps > before + 1000, "{passed:?}");
    // A passed lap is words that the other machine ran: the read through
    // the core's step and the rest of the lap in the engine.
    let laps = passed.rsp_poll_laps;
    assert_eq!(stepped.rsp_steps - passed.rsp_steps, laps);
    assert_eq!(stepped.rsp_words - passed.rsp_words, (lap - 1) * laps);
}

/// Below one tick an instruction, a delay slot resumed after a drawing pause
/// would not end the slice that its branch ended.
#[test]
#[should_panic(expected = "cpu_quarter_ticks: 3")]
fn an_instruction_costs_at_least_a_tick() {
    machine(Options {
        contract: Contract {
            cpu_quarter_ticks: 3,
            ..Contract::default()
        },
        ..Options::default()
    });
}
