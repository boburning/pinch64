// SPDX-License-Identifier: GPL-3.0-or-later

//! One engine takes the guest from the other, also through snapshots. The
//! guests handle their own exceptions and rewrite their own code.

use crate::guests::{LOAD, exact_machine, fast_machine};
use pinch64_core::{Engine, ExecutionExit, Machine, RunRequest, Snapshot};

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
    while !(machine.engine() == Engine::Fast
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

#[test]
fn a_new_machine_continues_from_any_instruction() {
    let mut running = fast_machine(&guest());
    run_to_pass(&mut running, 100);
    let mut vector = 0;
    for index in 0..24 {
        // An uneven step, so that checkpoints fall all over the guest's pass.
        run(&mut running, 37 + index);
        let cpu = running.observe_cpu();
        vector += u32::from(cpu.pc.0 < 0xffff_ffff_8000_0400);

        let mut restored = fast_machine(&guest());
        let snapshot = Snapshot::from_bytes(&running.snapshot_bytes(), &restored).unwrap();
        restored.restore(&snapshot);
        run(&mut restored, 5000);
        run(&mut running, 5000);
        assert_eq!(restored.state_digest(), running.state_digest(), "{cpu:x?}");
    }
    assert!(vector > 1, "{vector} checkpoints in the exception vector");
}

/// The guest rewrites its own code between the checkpoint and the restore.
#[test]
fn restoring_in_place_does_not_run_code_from_after_the_checkpoint() {
    let mut running = fast_machine(&guest());
    run_to_pass(&mut running, 1000);
    let checkpoint = running.snapshot();
    let before = sum(&running);
    // The guest now adds 5 on each pass.
    run_to_pass(&mut running, 4000);
    let (later, passes) = (sum(&running), register(&running, 17));
    run(&mut running, 20_000);
    let passes = register(&running, 17) - passes;
    assert!((sum(&running) - later).abs_diff(5 * passes) <= 5);

    running.restore(&checkpoint);
    run(&mut running, 10_000);
    let passes = register(&running, 17) - 1000;
    assert!(
        (sum(&running) - before).abs_diff(passes) <= 20,
        "adds 1 again"
    );
    let mut fresh = fast_machine(&guest());
    fresh.restore(&checkpoint);
    run(&mut fresh, 10_000);
    assert_eq!(running.state_digest(), fresh.state_digest());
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

fn chosen(fast: bool) -> Engine {
    if fast { Engine::Fast } else { Engine::Exact }
}

#[test]
fn a_running_guest_can_change_engines_at_any_time() {
    for native_rsp in 0..=u8::from(cfg!(feature = "native-rsp")) {
        let mut machine = exact_machine(&switching_guest());
        #[cfg(feature = "native-rsp")]
        machine.set_native_rsp(native_rsp == 1);
        let (mut fast, mut changes, mut total) = (false, [0u32; 2], 0);
        while register(&machine, 22) != 1 {
            fast = !fast;
            let before = machine.engine();
            machine.set_engine(chosen(fast));
            let chunk = 301 + 29 * (total % 101);
            run(&mut machine, chunk);
            total += chunk;
            assert!(total < BOOT, "the guest ends");
            if machine.engine() != before {
                changes[usize::from(fast)] += 1;
                // Another machine goes on the same way from a snapshot, also
                // one whose host chose the other engine until now.
                if changes[usize::from(fast)] % 48 == 1 {
                    let mut other = exact_machine(&switching_guest());
                    other.set_engine(chosen(!fast));
                    let snapshot = Snapshot::from_bytes(&machine.snapshot_bytes(), &other).unwrap();
                    other.restore(&snapshot);
                    assert_eq!(other.engine(), chosen(fast));
                    other.set_engine(chosen(fast));
                    run(&mut other, 20_000);
                    run(&mut machine, 20_000);
                    assert_eq!(other.state_digest(), machine.state_digest());
                }
            }
        }
        assert!(changes[0] > 100, "{changes:?}");
        assert!(changes[0].abs_diff(changes[1]) <= 1, "{changes:?}");
        let found = [16, 23, 21].map(|index| register(&machine, index) as u32);
        assert_eq!(found, switching_answer(), "native RSP {native_rsp}");
        let (ticks, took) = (register(&machine, 27), register(&machine, 30));
        assert!(
            (took / u64::from(TIMER)).abs_diff(ticks) <= 1,
            "{ticks} timer interrupts in {took} counts"
        );
    }
}

/// A restore keeps the host's choice, so the machine moves on to that engine
/// by itself, with the guest's own answers intact.
#[test]
fn a_state_of_one_engine_goes_on_under_the_other() {
    for fast in [false, true] {
        let mut saved = exact_machine(&switching_guest());
        saved.set_engine(chosen(fast));
        while register(&saved, 17) != u64::from(PASSES / 2) || register(&saved, 18) != PASSES.into()
        {
            run(&mut saved, 1000);
        }
        assert_eq!(saved.engine(), chosen(fast));
        let mut other = exact_machine(&switching_guest());
        other.set_engine(chosen(!fast));
        other.restore(&Snapshot::from_bytes(&saved.snapshot_bytes(), &other).unwrap());
        assert_eq!(other.engine(), chosen(fast));
        run(&mut other, 10_000);
        assert_eq!(other.engine(), chosen(!fast));
        let mut total = 0;
        while register(&other, 22) != 1 {
            run(&mut other, 10_000);
            total += 10_000;
            assert!(total < BOOT, "the guest ends");
        }
        let found = [16, 23, 21].map(|index| register(&other, index) as u32);
        assert_eq!(found, switching_answer(), "from fast {fast}");
    }
}

#[test]
fn timing_starts_at_handover_and_rebases_at_restore() {
    // Reaching the RDRAM entry PC can leave stall ticks still to pay.
    // Locate the last exact boundary independently by stopping each tick.
    let mut probe = fast_machine(&guest());
    let requested = probe.observe_cpu().time;
    let handover = loop {
        let before = probe.observe_cpu().time;
        let next = before.checked_next().unwrap();
        assert!(next.ticks() - requested.ticks() < 1000);
        let report = probe.run(RunRequest {
            stop_at: None,
            instruction_budget: 100,
            event_at: Some(next),
        });
        if probe.engine() == Engine::Fast {
            break before;
        }
        assert_eq!(report.retired, 0);
        assert_eq!(probe.observe_cpu().time, next);
    };
    assert!(handover > requested);
    let mut machine = fast_machine(&guest());
    assert_eq!(machine.observe_cpu().time, requested);
    assert_eq!(machine.engine(), Engine::Exact);
    run(&mut machine, 500);
    assert_eq!(machine.engine(), Engine::Fast);
    assert_eq!(machine.engine_since(), handover);
    let checkpoint = machine.snapshot();
    let saved = machine.observe_cpu().time;
    assert!(saved > handover);
    let digest = machine.state_digest();
    machine.set_engine(Engine::Exact);
    assert_eq!(machine.engine_since(), handover);
    run(&mut machine, 10_000);
    assert_eq!(machine.engine(), Engine::Exact);
    assert!((saved..machine.observe_cpu().time).contains(&machine.engine_since()));
    machine.restore(&checkpoint);
    assert_eq!(machine.engine(), Engine::Fast);
    assert_eq!(machine.engine_since(), saved);
    assert_eq!(machine.state_digest(), digest);
}

/// A code record describes the exact engine, so it takes the guest back.
#[test]
fn a_code_record_keeps_the_exact_engine() {
    let mut machine = fast_machine(&guest());
    run_to_pass(&mut machine, 100);
    machine.enable_code_record();
    run(&mut machine, 10_000);
    assert_eq!(machine.engine(), Engine::Exact);
}

/// A guest that maps its own two pages at 0x1000_0000, cached, and goes on in
/// `code` there.
fn mapped_guest(code: &[u32]) -> Vec<u32> {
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
    let start = 4 * (words.len() as u32 + 3);
    words.extend([
        0x3508_0000 | start, // ori t0, t0, code
        0x0100_0008,         // jr t0
        0,
    ]);
    words.extend(code);
    words
}

/// Some games run everything from pages that the TLB maps. The guest jumps
/// into such a page and counts in S0 there, three instructions a turn.
#[test]
fn a_guest_in_mapped_memory_can_change_engines() {
    let words = mapped_guest(&[
        0x2610_0001, // count: addiu s0, s0, 1
        0x1000_fffe, // b count
        0,
    ]);
    let mut machine = exact_machine(&words);
    while register(&machine, 16) == 0 || machine.observe_cpu().pc.0 >= 0x8000_0000 {
        run(&mut machine, 10_000);
    }
    let (before, mut retired) = (sum(&machine), 0);
    for turn in 0..200u32 {
        let engine = chosen(turn % 2 == 0);
        machine.set_engine(engine);
        retired += run(&mut machine, 5000 + u64::from(turn));
        assert_eq!(machine.engine(), engine);
    }
    // Every instruction is counted, whichever engine ran it.
    assert!((3 * (sum(&machine) - before)).abs_diff(retired) <= 3);
}

/// Each pass maps the same address to the other of two pages and loads from it.
/// An engine that missed a change made by the other one adds the wrong word.
#[test]
fn a_page_mapped_by_one_engine_is_used_by_the_other() {
    let words = [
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
    ];
    let mut machine = exact_machine(&words);
    // The boot code uses s1 too, but never this EntryLo.
    while register(&machine, 18) | 0x40 != 0x8057 {
        run(&mut machine, 10_000);
    }
    let answer = |passes: u64| passes.div_ceil(2) + passes / 2 * 0x100;
    for turn in 0..200u32 {
        let (engine, before) = (chosen(turn % 2 == 0), register(&machine, 17));
        machine.set_engine(engine);
        run(&mut machine, 5000 + u64::from(turn));
        assert_eq!(machine.engine(), engine);
        let (sum, passes) = (register(&machine, 16), register(&machine, 17));
        assert!(passes > before + 100);
        // A run can end between the two additions.
        assert!(
            sum == answer(passes) || sum == answer(passes + 1),
            "turn {turn}: {sum:#x} after {passes} passes"
        );
    }
}

/// Upper mode of the MI changes uncached accesses alone, so a program in cached
/// mapped memory goes on under it.
#[test]
fn mapped_code_runs_beside_the_upper_mode() {
    let words = mapped_guest(&[
        0x3c08_a430, // lui t0, 0xa430
        0x2409_2000, // addiu t1, zero, 0x2000
        0x240a_1000, // addiu t2, zero, 0x1000
        0xad09_0000, // pass: sw t1, 0(t0), which sets it
        0x2610_0001, // addiu s0, s0, 1
        0xad0a_0000, // sw t2, 0(t0), which clears it
        0x1000_fffc, // b pass
        0,
    ]);
    for engine in [Engine::Exact, Engine::Fast] {
        let mut machine = exact_machine(&words);
        machine.set_engine(engine);
        run(&mut machine, 100_000);
        assert_eq!(machine.engine(), engine);
        assert!(register(&machine, 16) > 10_000, "{engine:?}");
    }
}
