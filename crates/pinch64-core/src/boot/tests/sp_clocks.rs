// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;
use crate::{GuestTime, RdpOutput};

const DMEM: u32 = 0x0400_0000;
const IMEM: u32 = 0x0400_1000;

fn install(machine: &mut Machine, base: u32, words: &[u32]) {
    let sp = machine.rsp.as_mut().unwrap();
    for (i, &word) in words.iter().enumerate() {
        assert!(sp.write_local_word(PhysicalAddress(base + 4 * i as u32), word));
    }
}

#[test]
fn an_extra_128_opcodes_in_either_bank_match_the_console_fetch_window() {
    // Accu64 #1491. Two instructions per pair. Retire a trailing
    // instruction so every measured fetch has paid its stall.
    fn sample(bank: u32, pairs: u64) -> u64 {
        let pc = bank + 0x200;
        let mut machine = stall_probe(UNCACHED_CODE + u64::from(pc), &[]);
        let mut words = [0x2442_0049, 0x3842_16ef].repeat(pairs as usize);
        words.push(0);
        install(&mut machine, pc, &words);
        machine.cpu.gpr[2] = 0x5972;
        let count = 2 * pairs + 1;
        assert_eq!(run_probe(&mut machine, count).retired, count);
        let expected = (0..pairs).fold(0x5972, |v, _| (v + 73) ^ 0x16ef);
        assert_eq!(machine.cpu.gpr[2], expected);
        machine.cpu.time.ticks()
    }

    for (bank, min) in [(DMEM, 1917), (IMEM, 1918)] {
        let clocks = sample(bank, 96) - sample(bank, 32);
        assert!((2 * min..=2 * 1922).contains(&clocks), "{clocks} clocks");
    }
}

// Compare a chain of dependent LW against ADDIU walking the same
// offsets. The optional NOP separates LW from its next use (#1492).
fn load_sample(bank: u32, count: u32, load: bool, spaced: bool) -> u64 {
    let mut step = vec![0x00a2_5021]; // addu t2, a1, v0
    step.push(if load { 0x8d42_0000 } else { 0x2442_0004 });
    if spaced {
        step.push(0);
    }
    let mut body = step.repeat(count as usize);
    body.push(0);
    let mut program = vec![0; 48];
    // Warm the same 37 lines even for the shorter arms. A different
    // number of Fills could move the first LW to a different RCP phase,
    // confounding the one-clock use contrast.
    assert!(body.len() <= 37 * 8);
    for (line, op) in program[..37].iter_mut().enumerate() {
        *op = 0xbdb4_00c0 + 32 * line as u32;
    }
    program.extend(&body);
    let mut machine = stall_probe(CACHED_CODE, &program);
    let data = bank + 0xa00;
    let offsets: Vec<_> = (1..=count).map(|i| i * 4).collect();
    install(&mut machine, data, &offsets);
    machine.cpu.gpr[2] = 0;
    machine.cpu.gpr[5] = UNCACHED_CODE + u64::from(data);
    machine.cpu.gpr[13] = CACHED_CODE;
    assert_eq!(run_probe(&mut machine, 48).retired, 48);
    let start = machine.cpu.time.ticks();
    let budget = body.len() as u64;
    assert_eq!(run_probe(&mut machine, budget).retired, budget);
    assert_eq!(machine.cpu.gpr[2], u64::from(count * 4));
    machine.cpu.time.ticks() - start
}

#[test]
fn immediate_use_costs_more_than_spaced_loads_from_either_bank() {
    for (bank, min, max) in [(DMEM, 895, 898), (IMEM, 894, 897)] {
        let extra = |count, spaced| {
            load_sample(bank, count, true, spaced) - load_sample(bank, count, false, spaced)
        };
        let immediate = extra(96, false) - extra(32, false);
        let short = extra(32, true);
        let long = extra(96, true);
        // Accu64 #1491 dependent chain and #1492 cached issuer.
        assert!((2 * min..=2 * max).contains(&immediate), "{immediate}");
        assert!((864..=866).contains(&short), "{short}");
        assert!((2592..=2598).contains(&long), "{long}");
        assert_eq!(immediate - (long - short), 64);
    }
}

#[test]
fn an_idle_load_keeps_the_sample_across_an_event_and_restore() {
    let mut machine = stall_probe(
        CACHED_CODE,
        &[
            0,
            0x8d09_0000, // lw t1, 0(t0)
            0x0129_5021, // addu t2, t1, t1
            0x8d0b_0000, // lw t3, 0(t0)
        ],
    );
    machine.cpu.gpr[8] = 0xffff_ffff_a403_fa00; // IMEM mirror
    install(&mut machine, IMEM + 0xa00, &[0x1234]);
    assert_eq!(run_probe(&mut machine, 2).retired, 2);
    assert_eq!(machine.cpu.gpr[9], 0x1234);

    // Stop at the end of the load itself. The dependent ADDU still
    // needs its one interlock clock, even with both sources matching.
    let at = GuestTime::from_ticks(machine.cpu.time.ticks() + 27);
    let mut request = RunRequest {
        stop_at: None,
        instruction_budget: 2,
        event_at: Some(at),
    };
    assert_eq!(
        machine.run(request),
        RunReport {
            exit: ExecutionExit::EventDue { at },
            retired: 0,
        }
    );
    assert_eq!(pending_stall(&machine), 1);
    install(&mut machine, IMEM + 0xa00, &[0x5678]);
    let saved = crate::Snapshot::from_bytes(&machine.snapshot_bytes(), &machine).unwrap();
    request.event_at = None;
    assert_eq!(machine.run(request).retired, 2);
    assert_eq!(machine.cpu.time.ticks(), at.ticks() + 3);
    assert_eq!(machine.cpu.gpr[10], 0x2468);
    assert_eq!(machine.cpu.gpr[11], 0x5678);
    let complete = machine.state_digest();

    machine.restore(&saved);
    assert_eq!(machine.run_integer_ir(request).run.retired, 2);
    assert_eq!(machine.state_digest(), complete);
}

#[test]
fn only_a_load_in_the_turnaround_of_a_single_beat_waits() {
    // Accu64 ISD1 (DSV5 subset), signed DMEM LW minus a register sham at
    // programmed taps around an RSP-issued eight-byte read: +196 returns
    // the old word for +13..14 Count, +198 the new word for +27..28 and
    // +216 the new word for +13..14. The beat lands within the two Count
    // between the first two taps. Here the transfer comes from the CPU
    // with the RSP halted (inferred). Issue at `delay` after RD_LEN;
    // the single beat lands at +25.
    fn tap(delay: u32, transfer: bool) -> (u64, u32) {
        let mut machine = stall_probe(CACHED_CODE, &[0, 0, 0x8d09_0000, 0]);
        machine.cpu.gpr[8] = 0xffff_ffff_a400_0800;
        install(&mut machine, DMEM + 0x800, &[0x1020_3040]);
        assert_eq!(run_probe(&mut machine, 2).retired, 2);
        machine.ram[0x1200..0x1204].copy_from_slice(&0x1122_3344_u32.to_be_bytes());
        if transfer {
            let sp = machine.rsp.as_mut().unwrap();
            assert!(sp.write_reg(PhysicalAddress(0x0404_0000), 0x800));
            assert!(sp.write_reg(PhysicalAddress(0x0404_0004), 0x1200));
            assert!(sp.write_reg(PhysicalAddress(0x0404_0008), 7)); // one beat
        }
        machine.cpu_stall.as_mut().unwrap().pending = delay;
        assert_eq!(run_probe(&mut machine, 1).retired, 1);
        (machine.cpu.gpr[9], pending_stall(&machine))
    }
    let excess = |delay| {
        let (word, stall) = tap(delay, true);
        let (_, idle) = tap(delay, false);
        (word, stall - idle)
    };
    // Two Count before the beat: the old word at the idle cost.
    for delay in 21..25 {
        assert_eq!(excess(delay), (0x1020_3040, 0), "{delay}");
    }
    // Within two Count after it: the new word, 13..15 Count later.
    for delay in 25..29 {
        let (word, extra) = excess(delay);
        assert_eq!(word, 0x1122_3344, "{delay}");
        assert!((26..=30).contains(&extra), "{delay}: {extra}");
    }
    // Eighteen Count after that tap: the new word at the idle cost.
    for delay in 61..65 {
        assert_eq!(excess(delay), (0x1122_3344, 0), "{delay}");
    }
}

#[test]
fn a_running_rsp_leaves_the_load_cost_and_its_interlock_unchanged() {
    // Accu64 ISD1 (DSV5 subset) runs the RSP throughout its CPU taps. The load-use
    // clock follows #1491's idle measurement (inferred while running).
    fn sample(release: bool) -> (u32, u64) {
        let mut machine = stall_probe(CACHED_CODE, &[0, 0, 0x8d09_0000, 0x252a_0001, 0]);
        machine.cpu.gpr[8] = 0xffff_ffff_a400_0800;
        install(&mut machine, DMEM + 0x800, &[0x1020_3040]);
        install(&mut machine, IMEM, &[0x1000_ffff, 0]); // b .
        assert_eq!(run_probe(&mut machine, 2).retired, 2);
        if release {
            let sp = machine.rsp.as_mut().unwrap();
            assert!(sp.write_reg(PhysicalAddress(0x0404_0010), 1)); // clear HALT
        }
        assert_eq!(run_probe(&mut machine, 1).retired, 1);
        assert_eq!(machine.rsp.as_ref().unwrap().cpu_clock_active(), release);
        let pending = pending_stall(&machine);
        let sampled = machine.cpu.time.ticks();
        assert_eq!(run_probe(&mut machine, 1).retired, 1);
        assert_eq!(machine.cpu.gpr[10], 0x1020_3041);
        (pending, machine.cpu.time.ticks() - sampled)
    }
    assert_eq!(sample(false), (28 + 1, 28 + 1 + 1));
    assert_eq!(sample(true), sample(false));
}

#[test]
fn an_active_rsp_keeps_the_base_fetch_cost_until_halt() {
    let mut machine = stall_probe(UNCACHED_CODE + u64::from(DMEM), &[]);
    install(&mut machine, DMEM, &[0, 0]);
    install(&mut machine, IMEM, &[0, 0, 0x0000_000d]); // BREAK after two NOPs
    let sp = machine.rsp.as_mut().unwrap();
    assert!(sp.write_reg(PhysicalAddress(0x0404_0010), 1)); // clear HALT
    assert!(sp.cpu_clock_active());
    assert_eq!(run_probe(&mut machine, 1).retired, 1);
    assert_eq!(pending_stall(&machine), 38);
    assert_eq!(run_probe(&mut machine, 1).retired, 1);
    assert!(machine.rsp.as_ref().unwrap().cpu_clock_idle());
    assert_eq!(pending_stall(&machine), 29);
}

#[test]
fn the_rsp_can_submit_again_in_the_tail_of_a_cpu_submission() {
    let mut machine = cpu_rsp_probe(
        &[
            0xac85_0000, // sw a1, DPC_START(a0)
            0xad07_0010, // sw a3, SP_STATUS(t0): release the RSP at tick 2
            0,
            0,
            0,
            0xac86_0004, // sw a2, DPC_END(a0): submit LoadTile at tick 6
        ],
        &[
            0x3401_2010, // ori r1, zero, $2010 at tick 2
            0,           // tick 3
            0,           // tick 5
            0x4081_4800, // mtc0 r1, DPC_END: append LoadBlock at tick 6
        ],
    );
    machine.cpu.gpr[4..9].copy_from_slice(&[
        0xffff_ffff_a410_0000,
        0x2000,
        0x2008,
        1,
        0xffff_ffff_a404_0000,
    ]);
    let load_tile = [0x3400_0000_u32, 0];
    let load_block = [0x3300_0000_u32, 0];
    for (bytes, word) in machine.ram[0x2000..0x2010]
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .zip(load_tile.into_iter().chain(load_block))
    {
        *bytes = word.to_be_bytes();
    }
    assert!(machine.set_rdp_output(RdpOutput::Host));
    machine.cop0.as_mut().unwrap().compare = 3;
    let timer_and_random = |machine: &Machine| {
        let cop0 = machine.cop0.as_ref().unwrap();
        (cop0.cause & (1 << 15), cop0.tlb.read_word(1))
    };
    let drain = |machine: &mut Machine, command: [u32; 2]| {
        let capture = machine.take_rdp_commands().unwrap();
        assert!(!capture.incomplete);
        assert_eq!(capture.commands.len(), 1);
        assert_eq!(capture.commands[0].as_ref(), &command);
    };
    let at = GuestTime::from_ticks(6);
    let mut request = RunRequest {
        stop_at: Some(VirtualAddress(UNCACHED_CODE + 24)),
        instruction_budget: 6,
        event_at: Some(at),
    };
    assert_eq!(
        machine.run(request),
        RunReport {
            exit: ExecutionExit::RdpOutputPending,
            retired: 6,
        }
    );
    let held = machine.observe_cpu();
    assert_eq!(held.time, at);
    assert_eq!(held.pc, request.stop_at.unwrap());
    assert_eq!(timer_and_random(&machine), (0, Some(26)));
    drain(&mut machine, load_tile);
    machine.complete_rdp(&[]).unwrap();

    // The outstanding part of tick 6 matches Compare and clocks the RSP.
    // That submission also takes precedence over the already-due event.
    request.instruction_budget = 0;
    assert_eq!(
        machine.run(request),
        RunReport {
            exit: ExecutionExit::RdpOutputPending,
            retired: 0,
        }
    );
    assert_eq!(machine.observe_cpu(), held);
    assert_eq!(timer_and_random(&machine), (1 << 15, Some(25)));
    drain(&mut machine, load_block);
    machine.complete_rdp(&[]).unwrap();

    assert_eq!(
        machine.run(request),
        RunReport {
            exit: ExecutionExit::EventDue { at },
            retired: 0,
        }
    );
    assert_eq!(machine.observe_cpu(), held);
    assert_eq!(timer_and_random(&machine), (1 << 15, Some(25)));
}

#[test]
fn narrow_loads_use_the_local_port_and_status_uses_the_register_port() {
    let mut machine = stall_probe(
        CACHED_CODE,
        &[
            0,
            0x9102_0002, // lbu v0, 2(t0)
            0x9503_0002, // lhu v1, 2(t0)
            0xad04_0000, // sw a0, 0(t0)
            0x8d25_0010, // lw a1, SP_STATUS
        ],
    );
    machine.cpu.gpr[8] = 0xffff_ffff_a400_0a00;
    machine.cpu.gpr[9] = 0xffff_ffff_a404_0000;
    install(&mut machine, DMEM + 0xa00, &[0x1234_fedc]);
    assert_eq!(run_probe(&mut machine, 1).retired, 1);
    // Issue at clocks 45, 73, 102 and 141. The local SW retains
    // its base cost. Only the halfword meets the slow read phase.
    for stall in [27, 28, 38, 21] {
        assert_eq!(run_probe(&mut machine, 1).retired, 1);
        assert_eq!(pending_stall(&machine), stall);
    }
    assert_eq!(machine.cpu.gpr[2], 0xfe);
    assert_eq!(machine.cpu.gpr[3], 0xfedc);
    assert_eq!(machine.cpu.gpr[5], 1);
}

// Accu64 6de3fc75, qualification/memory-map.md, SLL1. Shift the
// source right for SDL and left for SDR. SP takes whole words.
#[test]
fn sp_merge_stores_drive_whole_words_in_both_banks() {
    use crate::Engine;

    const KEEP: u64 = 0x1234;
    for (store, first, second) in [
        (0xb109_0000, 0x1122_3344, KEEP), // SDL 0
        (0xb109_0002, 0x0000_1122, 0x3344_5566),
        (0xb109_0005, KEEP, 0x0011_2233),
        (0xb509_0002, 0x6677_8800, KEEP), // SDR 2
        (0xb509_0005, 0x3344_5566, 0x7788_0000),
        (0xb509_0007, 0x1122_3344, KEEP),
    ] {
        for bank in [DMEM, IMEM] {
            for engine in [Engine::Fast, Engine::Exact] {
                let mut m = stall_probe(CACHED_CODE, &[]);
                // Run in cached RAM beyond the vectors so Fast can take over.
                m.cpu.pc = VirtualAddress(CACHED_CODE + 0x1000);
                m.cpu.gpr[8] = UNCACHED_CODE + u64::from(bank);
                m.cpu.gpr[9] = 0x1122_3344_5566_7788;
                install(&mut m, bank, &[KEEP as u32; 2]);
                // Store through t0, then LWU both words into v0 and v1.
                for (dst, word) in m.ram[0x1000..].as_chunks_mut::<4>().0.iter_mut().zip([
                    store,
                    0x9d02_0000u32,
                    0x9d03_0004,
                ]) {
                    dst.copy_from_slice(&word.to_be_bytes());
                }
                m.set_engine(engine);
                let report = run_probe(&mut m, 3);
                assert_eq!(m.engine(), engine);
                assert_eq!(
                    report.exit,
                    ExecutionExit::BudgetExhausted,
                    "{engine:?} {store:x}"
                );
                assert_eq!(m.cpu.gpr[2..4], [first, second], "{engine:?} {store:x}");
            }
        }
    }
}
