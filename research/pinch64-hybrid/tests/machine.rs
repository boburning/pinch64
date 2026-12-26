// SPDX-License-Identifier: GPL-3.0-or-later

//! The runtime inside a whole machine: a small guest boots through
//! libdragon's IPL3, handles its own exceptions and rewrites its own code.

use pinch64_core::flat::Contract;
use pinch64_core::{CartridgeImage, ExecutionExit, Machine, RunRequest, Snapshot};
use pinch64_hybrid::{Compiler, Hybrid, Options};
use std::path::PathBuf;

mod image;
use image::{LOAD, image};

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

fn machine(options: Options) -> Machine {
    machine_of(cartridge(), options)
}

fn machine_of(cartridge: CartridgeImage, options: Options) -> Machine {
    let mut machine = Machine::start_cartridge_ipl3(cartridge).unwrap();
    let contract = options.contract;
    machine.set_flat_engine(Box::new(Hybrid::new(options)), contract);
    machine
}

/// Returns how many instructions the reports count.
fn run(machine: &mut Machine, mut instructions: u64) -> u64 {
    let mut retired = 0;
    while instructions > 0 {
        let report = machine.run(RunRequest {
            stop_at: None,
            instruction_budget: instructions,
            event_at: None,
        });
        // A burst can end one instruction late, after a delay slot.
        instructions = instructions.saturating_sub(report.retired);
        retired += report.retired;
        assert!(
            matches!(
                report.exit,
                ExecutionExit::BudgetExhausted
                    | ExecutionExit::SoftwareExceptionDelivered { .. }
                    | ExecutionExit::InterruptDelivered
            ),
            "{report:?} at {:x?}",
            machine.observe_cpu().pc
        );
    }
    retired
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

/// Passes over the buffer that [`switching_guest`] makes.
const PASSES: u32 = 24;
/// Turns of the loop that its RSP program takes.
const TURNS: u32 = 0x2_0000;
const BUFFER: u32 = 0x8002_0000;
const BUFFER_WORDS: u32 = 0x1000;
/// Counts between its timer interrupts.
const TIMER: u32 = 0x1000;

/// Adds a branch, of which `opcode` is the upper half, back to the word at
/// `target`, and an empty slot.
fn back(words: &mut Vec<u32>, opcode: u32, target: usize) {
    let offset = target as i64 - words.len() as i64 - 1;
    words.extend([opcode << 16 | offset as u32 & 0xffff, 0]);
}

/// Starts an RSP program that mixes a number for [`TURNS`] turns and leaves
/// it in DMEM. Meanwhile it goes over 16 KiB of cached memory [`PASSES`]
/// times, twice the data cache, so that changed lines are always around. It
/// reads each word that the last pass left, changes it and adds it to S0,
/// and makes a system call after each pass. Before each pass it moves the
/// pass number and S0 to DMEM and back by SP DMA, and adds what came back to
/// S7. A timer interrupt comes every [`TIMER`] counts and is counted in K1.
/// In the end the guest waits for the RSP, reads its number into S5 and how
/// long it all took into FP, and sets S6.
fn switching_guest() -> Vec<u32> {
    let rsp = [
        0x3c0b_0000 | TURNS >> 16, // lui t3, turns
        0x2508_0001,               // turn: addiu t0, t0, 1
        0x0128_4826,               // xor t1, t1, t0
        0x0009_50c0,               // sll t2, t1, 3
        0x150b_fffc,               // bne t0, t3, turn
        0x012a_4821,               // addu t1, t1, t2
        0xac09_0040,               // sw t1, 0x40(zero)
        0x0000_000d,               // break
    ];
    let handler = [
        0x401a_6800, // mfc0 k0, Cause
        0x335a_007c, // andi k0, k0, 0x7c
        0x1340_0007, // beq k0, zero, timer
        0,
        0x401a_7000, // mfc0 k0, EPC
        0x275a_0004, // addiu k0, k0, 4
        0x409a_7000, // mtc0 k0, EPC
        0,
        0,
        0x4200_0018,         // eret
        0x401a_5800,         // timer: mfc0 k0, Compare
        0x275a_0000 | TIMER, // addiu k0, k0, TIMER
        0x409a_5800,         // mtc0 k0, Compare
        0x277b_0001,         // addiu k1, k1, 1
        0x4200_0018,         // eret
        0,
    ];
    let mut words = vec![0x4080_6000]; // mtc0 zero, Status
    let mut place = |base: u32, offset: u32, code: &[u32]| {
        words.push(0x3c08_0000 | base); // lui t0, base
        for (index, word) in code.iter().enumerate() {
            words.push(0x3c09_0000 | word >> 16); // lui t1, high
            words.push(0x3529_0000 | word & 0xffff); // ori t1, t1, low
            words.push(0xad09_0000 | (offset + 4 * index as u32)); // sw t1, offset+n(t0)
        }
    };
    place(0xa000, 0x180, &handler);
    place(0xa400, 0x1000, &rsp);
    words.extend([
        0x3c0a_a408, // lui t2, 0xa408
        0xad40_0000, // sw zero, 0(t2): SP_PC
        0x3c18_a404, // lui t8, 0xa404
        0x3c19_a003, // lui t9, 0xa003
        0x2409_0001, // addiu t1, zero, 1
        0xaf09_0010, // sw t1, 0x10(t8): SP_STATUS, clear halt
        0x2410_0000, // addiu s0, zero, 0
        0x2411_0000, // addiu s1, zero, 0
        0x2412_0000 | PASSES,
        0x2416_0000,                      // addiu s6, zero, 0
        0x2417_0000,                      // addiu s7, zero, 0
        0x241b_0000,                      // addiu k1, zero, 0
        0x3c09_0000 | BUFFER >> 16,       // lui t1, buffer
        0x352a_0000 | (4 * BUFFER_WORDS), // ori t2, t1, its size
        0xad20_0000,                      // clear: sw zero, 0(t1)
        0x2529_0004,                      // addiu t1, t1, 4
        0x152a_fffd,                      // bne t1, t2, clear
        0,
        0x401e_4800,         // mfc0 fp, Count
        0x27c9_0000 | TIMER, // addiu t1, fp, TIMER
        0x4089_5800,         // mtc0 t1, Compare
        0x3409_8001,         // ori t1, zero, 0x8001
        0x4089_6000,         // mtc0 t1, Status: the timer's interrupt on
    ]);
    let pass = words.len();
    words.extend([
        0x2631_0001, // addiu s1, s1, 1
        0xaf31_0000, // sw s1, 0(t9)
        0xaf30_03fc, // sw s0, 0x3fc(t9)
    ]);
    // Uncached RDRAM at 0x30000 to DMEM, then from there to 0x31000. Several
    // times, so that some transfer is often under way.
    for (dram, length) in [(0u32, 8u32), (0x1000, 0xc)].repeat(32) {
        words.extend([
            0x3409_0800,          // ori t1, zero, 0x800
            0xaf09_0000,          // sw t1, 0(t8): SP_MEM_ADDR
            0x3c09_0003,          // lui t1, 3
            0x3529_0000 | dram,   // ori t1, t1, dram
            0xaf09_0004,          // sw t1, 4(t8): SP_DRAM_ADDR
            0x3409_03ff,          // ori t1, zero, 0x3ff
            0xaf09_0000 | length, // sw t1, length(t8)
        ]);
        let busy = words.len();
        words.push(0x8f09_0018); // lw t1, 0x18(t8): SP_DMA_BUSY
        back(&mut words, 0x1520, busy); // bne t1, zero, busy
    }
    words.extend([
        0x8f29_1000,                      // lw t1, 0x1000(t9)
        0x8f2a_13fc,                      // lw t2, 0x13fc(t9)
        0x02e9_b821,                      // addu s7, s7, t1
        0x02ea_b821,                      // addu s7, s7, t2
        0x3c09_0000 | BUFFER >> 16,       // lui t1, buffer
        0x352a_0000 | (4 * BUFFER_WORDS), // ori t2, t1, its size
        0x8d2b_0000,                      // word: lw t3, 0(t1)
        0x0171_5821,                      // addu t3, t3, s1
        0x0169_5826,                      // xor t3, t3, t1
        0xad2b_0000,                      // sw t3, 0(t1)
        0x2529_0004,                      // addiu t1, t1, 4
        0x152a_fffa,                      // bne t1, t2, word
        0x020b_8021,                      // addu s0, s0, t3
        0x0000_000c,                      // syscall
    ]);
    back(&mut words, 0x1632, pass); // bne s1, s2, pass
    words.extend([
        0x8f09_0010, // wait: lw t1, 0x10(t8): SP_STATUS
        0x3129_0001, // andi t1, t1, 1: halted
        0x1120_fffd, // beq t1, zero, wait
        0,
        0x4080_6000, // mtc0 zero, Status
        0x4009_4800, // mfc0 t1, Count
        0x013e_f023, // subu fp, t1, fp
        0x3c0a_a400, // lui t2, 0xa400
        0x8d55_0040, // lw s5, 0x40(t2)
        0x2416_0001, // addiu s6, zero, 1
        0x1000_ffff, // done: b done
        0,
    ]);
    words
}

/// What [`switching_guest`] leaves in S0, S7 and S5, worked out here.
fn switching_answer() -> [u32; 3] {
    let mut buffer = vec![0u32; BUFFER_WORDS as usize];
    let (mut sum, mut moved) = (0u32, 0u32);
    for pass in 1..=PASSES {
        moved = moved.wrapping_add(pass).wrapping_add(sum);
        for (index, word) in buffer.iter_mut().enumerate() {
            *word = word.wrapping_add(pass) ^ (BUFFER + 4 * index as u32);
            sum = sum.wrapping_add(*word);
        }
    }
    let mut mixed = 0u32;
    for turn in 1..=TURNS {
        mixed ^= turn;
        mixed = mixed.wrapping_add(mixed << 3);
    }
    [sum, moved, mixed]
}

#[test]
fn a_running_guest_can_change_machines_at_any_time() {
    for compiled in [false, true] {
        let mut machine = machine_of(
            image(&switching_guest()),
            Options {
                prepare: compiled,
                rsp_only: compiled,
                compiler: Compiler::Cranelift,
                ..Options::default()
            },
        );
        if compiled {
            machine.set_native_rsp(true);
            machine.compile_rsp_in_background().unwrap();
        }
        let (mut held, mut switches, mut total) = (false, [0u32; 2], 0);
        let mut seen = (None, None);
        while register(&machine, 22) != 1 {
            held = !held;
            machine.hold_flat(held);
            let chunk = 301 + 29 * (total % 101);
            run(&mut machine, chunk);
            total += chunk;
            assert!(total < BOOT, "the guest ends");
            let stats = machine.flat_engine().unwrap().1;
            let now = (stats.engaged_at, stats.released_at);
            if now != seen {
                seen = now;
                switches[usize::from(held)] += 1;
                if held && switches[1] % 16 == 1 {
                    // It is now an ordinary machine: one that never had an
                    // engine takes its snapshot and goes on the same way.
                    let mut plain =
                        Machine::start_cartridge_ipl3(image(&switching_guest())).unwrap();
                    let snapshot = Snapshot::from_bytes(&machine.snapshot_bytes(), &plain).unwrap();
                    plain.restore(&snapshot);
                    run(&mut plain, 20_000);
                    run(&mut machine, 20_000);
                    assert_eq!(plain.state_digest(), machine.state_digest());
                }
            }
        }
        let [changes, in_task, in_transfer] = machine.flat_engine().unwrap().1.changes;
        assert_eq!(changes, u64::from(switches[0] + switches[1]));
        assert!(in_task > 100, "{in_task} changes in an RSP task");
        assert!(in_transfer > 3, "{in_transfer} changes in a transfer");
        assert!(switches[0].abs_diff(switches[1]) <= 1, "{switches:?}");
        let found = [16, 23, 21].map(|index| register(&machine, index) as u32);
        assert_eq!(found, switching_answer());
        let (ticks, took) = (register(&machine, 27), register(&machine, 30));
        assert!(
            (took / u64::from(TIMER)).abs_diff(ticks) <= 1,
            "{ticks} timer interrupts in {took} counts"
        );
        let native = engine(&mut machine).counters().rsp_native;
        assert_eq!(native != 0, compiled, "{native} compiled RSP words");
        let blocks = machine.rsp_compilation_stats();
        assert_eq!(blocks.compiled != 0, compiled, "{blocks:?}");
        assert_eq!(blocks.compilation_ns, 0);
    }
}

/// Some games run everything from pages that the TLB maps. The guest jumps
/// into such a page and counts in S0 there, three instructions a turn.
#[test]
fn a_guest_in_mapped_memory_can_change_machines() {
    let mut words = vec![
        0x4080_6000, // mtc0 zero, Status
        0x4080_0000, // mtc0 zero, Index
        0x4080_2800, // mtc0 zero, PageMask
        0x3c08_1000, // lui t0, 0x1000
        0x4088_5000, // mtc0 t0, EntryHi
        0x2410_0000, // addiu s0, zero, 0
    ];
    let page = (LOAD & 0x1fff_ffff) >> 12;
    for (register, page) in [(2, page), (3, page + 1)] {
        let entry = page << 6 | 0x1f;
        words.push(0x3c09_0000 | entry >> 16); // lui t1, high
        words.push(0x3529_0000 | entry & 0xffff); // ori t1, t1, low
        words.push(0x4089_0000 | register << 11); // mtc0 t1, EntryLo
    }
    words.extend([0, 0, 0x4200_0002, 0, 0]); // tlbwi
    let count = 4 * (words.len() as u32 + 3);
    words.extend([
        0x3508_0000 | count, // ori t0, t0, count
        0x0100_0008,         // jr t0
        0,
        0x2610_0001, // count: addiu s0, s0, 1
        0x1000_fffe, // b count
        0,
    ]);
    let mut machine = machine_of(image(&words), Options::default());
    machine.hold_flat(true);
    while register(&machine, 16) == 0 || machine.observe_cpu().pc.0 >= 0x8000_0000 {
        run(&mut machine, 10_000);
    }
    let (before, mut retired) = (sum(&machine), 0);
    for turn in 0..200u32 {
        let held = turn % 2 == 1;
        machine.hold_flat(held);
        let earlier = machine.flat_engine().unwrap().1;
        retired += run(&mut machine, 5000 + u64::from(turn));
        let now = machine.flat_engine().unwrap().1;
        assert_ne!(earlier.engaged_at == now.engaged_at, !held);
        assert_ne!(earlier.released_at == now.released_at, held);
    }
    // Every instruction is counted, whichever machine ran it.
    assert!((3 * (sum(&machine) - before)).abs_diff(retired) <= 3);
}

/// Each pass maps the same address to the other of two pages and loads from it.
/// A machine that missed a change made by the other one adds the wrong word.
#[test]
fn a_page_mapped_by_one_machine_is_used_by_the_other() {
    let cartridge = image(&[
        0x4080_6000, // mtc0 zero, Status
        0x4080_0000, // mtc0 zero, Index
        0x4080_2800, // mtc0 zero, PageMask
        0x3c08_1000, // lui t0, 0x1000
        0x4088_5000, // mtc0 t0, EntryHi
        0x3409_0001, // ori t1, zero, 1
        0x4089_1800, // mtc0 t1, EntryLo1: global, not valid
        0x340a_0100, // ori t2, zero, 0x100
        0x3c0b_a020, // lui t3, 0xa020
        0xad69_0000, // sw t1, 0(t3)
        0xad6a_1000, // sw t2, 0x1000(t3)
        0x2410_0000, // addiu s0, zero, 0
        0x2411_0000, // addiu s1, zero, 0
        0x3412_8017, // ori s2, zero, 0x8017: page 0x200, uncached
        0x4092_1000, // pass: mtc0 s2, EntryLo0
        0,
        0,
        0x4200_0002, // tlbwi
        0,
        0,
        0,
        0,
        0x8d0a_0000, // lw t2, 0(t0)
        0,
        0x020a_8021, // addu s0, s0, t2
        0x2631_0001, // addiu s1, s1, 1
        0x1000_fff3, // b pass
        0x3a52_0040, // xori s2, s2, 0x40: page 0x201 and back
    ]);
    let mut machine = machine_of(cartridge, Options::default());
    machine.hold_flat(true);
    // The boot code uses s1 too, but never this EntryLo.
    while register(&machine, 18) | 0x40 != 0x8057 {
        run(&mut machine, 10_000);
    }
    let answer = |passes: u64| passes.div_ceil(2) + passes / 2 * 0x100;
    for turn in 0..200u32 {
        let (held, before) = (turn % 2 == 1, register(&machine, 17));
        let earlier = machine.flat_engine().unwrap().1;
        machine.hold_flat(held);
        run(&mut machine, 5000 + u64::from(turn));
        let now = machine.flat_engine().unwrap().1;
        assert_ne!(earlier.engaged_at == now.engaged_at, !held);
        assert_ne!(earlier.released_at == now.released_at, held);
        let (sum, passes) = (register(&machine, 16), register(&machine, 17));
        assert!(passes > before + 100);
        // A run can end between the two additions.
        assert!(
            sum == answer(passes) || sum == answer(passes + 1),
            "turn {turn}: {sum:#x} after {passes} passes"
        );
    }
}
