// SPDX-License-Identifier: GPL-3.0-or-later

//! Put a live-row probe and two code replacements ahead of the seeded loop.

use super::super::{CartridgeCpu, ExecutionExit, Prepared, at, boot, control_at, part, until};
use super::{CODE, LOAD, Numbers, STOP, budget, exact, random_guest_after};
use crate::cartridge_tests::{PhysicalAddress, rsp};
use std::sync::Arc;

const ENTRY: usize = 8;
const TARGET: usize = 256;

fn program(seed: u64) -> (Vec<u32>, String) {
    let mut q = Numbers::seeded(seed);
    let op = [0x6909_0000, 0x6d09_0000, 0xb109_0000, 0xb509_0000];
    let merge = op[(seed as usize - 1) % 4] | q.below(8);
    // Exact uncached reads open rows in the instruction bank, the merge
    // data bank and a third bank which must survive the handoff and step.
    // End the setup on the first line so an extra fetch cannot displace a row.
    let mut words = vec![
        0x3c08_a010,
        0x3c09_a020,
        0x3c0a_a000,
        0x8d20_0000,
        0x8d40_0000,
        0x8d00_0000,
        0x4002_6000,
        0x3842_0001, // toggle only IE in a copy of Status
    ];
    let first = match seed {
        5 => 0x4002_6000, // MFC0 v0, Status
        6 => 0x4082_6000, // MTC0 v0, Status
        _ => merge,
    };
    words.extend([first, 0x4080_6000, 0x3c08_a400]); // disable interrupts, SP memory
    let replacement = 0x2414_0000 | seed as u32; // ADDIU s4, zero, seed
    rsp::write(&mut words, 8, 0, &[replacement, 0]);
    // Give the CPU time to leave the launch store. The RSP then issues
    // SP_WR_LEN (eight bytes from DMEM) when Fast next catches it up.
    let mut task = vec![0; 48];
    task.extend([0x4080_1800, 0x0000_000d]); // MTC0 zero, WR_LEN; BREAK
    rsp::write(&mut words, 8, 0x1000, &task);
    let target = LOAD + 4 * TARGET as u32;
    words.extend([
        0x3c0a_a408,
        0xad40_0000, // SP_PC
        0x3c18_a404,
        0xaf00_0000, // SP_MEM_ADDR
        0x3c0a_0001,
        0x354a_0000 | (target & 0xffff),
        0xaf0a_0004, // SP_DRAM_ADDR
        0x3c08_8010,
        0x2414_0000,
        0x2409_0001,
        0xaf09_0010, // clear HALT
    ]);
    words.resize(TARGET, 0);
    words.extend([merge, 0]);
    // Replace another planned word by CPU store through the uncached alias.
    words.extend([
        0x3c0a_a001,
        0x3c09_2415,
        0x3529_0042, // ADDIU s5, zero, 66
        0xad49_0000 | ((target + 24) & 0xffff),
        0x2415_0001,
    ]);
    // Include the approach to each replacement in its part so the CPU
    // has already entered matching generated code when memory changes.
    let mut plan = String::new();
    for range in [
        ENTRY..ENTRY + 1,
        TARGET - 16..TARGET + 1,
        TARGET + 2..TARGET + 7,
    ] {
        plan.push_str(&part(LOAD + 4 * range.start as u32, &words[range]));
        plan.push('\n');
    }

    let to = 0x8003_0000 + 4 * q.below(8);
    let (mut words, start) = random_guest_after(seed, to, words, 32);
    // Keep the loop's branches, slots and Status moves. Mix merges into
    // its ordinary data operations, away from the saved Status values.
    for word in &mut words[start..] {
        if matches!(*word >> 26, 0x23 | 0x2b) && q.below(2) == 0 {
            *word = op[q.below(4) as usize] | 0x100 | q.below(256);
        }
    }
    plan.push_str(&part(to, &words[start..words.len() - 1]));
    (words, plan)
}

#[test]
fn seeded_programs_match_fast_across_live_rows_and_code_replacement() {
    for seed in 1..=6 {
        eprintln!("seed {seed}");
        let (words, plan) = program(seed);
        let pc = CODE + 4 * ENTRY as u64;
        let code = Arc::new(Prepared::compile(&plan).unwrap());
        let start = || {
            let mut machine = boot(&words);
            assert_eq!(machine.run(until(pc)).exit, ExecutionExit::ReachedPc);
            let mut c = CartridgeCpu::request(machine).unwrap();
            c.set_cpu_functions(Some(code.clone()));
            (control_at(&words, pc), c)
        };
        if seed == 1 {
            // Neither replacement gets a request boundary to force a fresh lookup.
            let (mut m, mut c) = start();
            let n = (TARGET + 7 - ENTRY) as u64;
            super::super::compare_fast(&mut m, &mut c, n, false);
            assert_eq!(c.observe_cpu().register(20), Some(seed));
            assert_eq!(c.observe_cpu().register(21), Some(66));
            assert_eq!(c.cpu_share().unwrap().compiled, 21);
        }
        let (mut m, mut c) = start();
        let mut retired = 0;
        let mut interrupts = 0;
        let mut q = Numbers(seed);
        let address = PhysicalAddress(0x10000 + 4 * TARGET as u32);
        for cut in 0..512 {
            let n = match cut {
                0 | 2 => 1,
                1 => (TARGET - ENTRY - 1) as u64,
                3 => 5, // through the code store, before its target
                _ => u64::from(1 + q.below(3000)),
            };
            let expected = m.run(exact::RunRequest {
                instruction_budget: n,
                stop_at: None,
                event_at: None,
            });
            let actual = c.run(budget(n));
            let exit = match expected.exit {
                exact::ExecutionExit::BudgetExhausted => ExecutionExit::BudgetExhausted,
                exact::ExecutionExit::InterruptDelivered => {
                    interrupts += 1;
                    ExecutionExit::InterruptDelivered
                }
                exact::ExecutionExit::UnsupportedInstruction { word: STOP } => {
                    ExecutionExit::UnsupportedInstruction { word: STOP }
                }
                other => panic!("seed {seed} cut {cut}: {other:?}"),
            };
            assert_eq!(
                (actual.exit, actual.retired),
                (exit, expected.retired),
                "seed {seed} cut {cut}"
            );
            retired += expected.retired;
            assert_eq!(c.position(), at(retired, 0));
            let cpu = c.observe_cpu();
            let fast = m.observe_cpu();
            assert_eq!(
                (cpu.pc.0, cpu.time.ticks(), cpu.registers()),
                (fast.pc.0, fast.time.ticks(), fast.registers()),
                "seed {seed} cut {cut}"
            );
            let done = matches!(exit, ExecutionExit::UnsupportedInstruction { .. });
            assert_eq!(c.state_digest(), m.state_digest(), "seed {seed} cut {cut}");
            let share = c.cpu_share().unwrap();
            match cut {
                0 => assert_eq!(share.compiled, 1),
                1 => {
                    assert_eq!(cpu.pc.0, CODE + 4 * TARGET as u64);
                    assert_eq!(c.observe_word(address), Some(words[TARGET]));
                    assert_eq!(share.compiled, 17);
                }
                2 => {
                    assert_eq!(c.observe_word(address), Some(0x2414_0000 | seed as u32));
                    assert_eq!(cpu.register(20), Some(seed));
                    assert_eq!(share.compiled, 17);
                }
                3 => {
                    assert_eq!(cpu.pc.0, CODE + 4 * TARGET as u64 + 24);
                    assert_eq!(
                        c.observe_word(PhysicalAddress(address.0 + 24)),
                        Some(0x2415_0042)
                    );
                    assert_eq!(share.compiled, 21);
                }
                _ if done => {
                    assert_eq!(cpu.register(21), Some(66));
                    assert!(interrupts > 0 && share.compiled > 500);
                    break;
                }
                _ => assert!(cut < 511, "seed {seed} did not stop"),
            }
        }
    }
}
