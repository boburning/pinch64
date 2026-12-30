// SPDX-License-Identifier: GPL-3.0-or-later

use super::super::mapping_program;
use super::{LOAD, Prepared, STOP, budget, control, exact, payload};
use std::sync::Arc;

// Boot all three on Exact. From CODE, compare ordinary Fast with the
// research interpreter (which steps merges) and with installed functions.
fn compare(
    words: &[u32],
    plan: &str,
    cuts: &[usize],
    compiled: u64,
) -> (super::CartridgeCpu, exact::Machine) {
    let mut m = control(words);
    let mut interpreted = payload(words);
    let mut c = payload(words);
    c.set_cpu_functions(Some(Arc::new(Prepared::compile(plan).unwrap())));
    let mut last = 0;
    for &end in cuts {
        let n = (end - last) as u64;
        let a = m.run(exact::RunRequest {
            instruction_budget: n,
            stop_at: None,
            event_at: None,
        });
        assert_eq!(
            (a.exit, a.retired),
            (exact::ExecutionExit::BudgetExhausted, n)
        );
        let digest = m.state_digest();
        for cpu in [&mut interpreted, &mut c] {
            let b = cpu.run(budget(n));
            assert_eq!(
                (b.exit, b.retired),
                (super::ExecutionExit::BudgetExhausted, n)
            );
            assert_eq!(cpu.position(), super::at(end as u64, 0));
            assert_eq!(cpu.observe_cpu().time.ticks(), m.observe_cpu().time.ticks());
            assert_eq!(cpu.state_digest(), digest, "after {end}");
        }
        last = end;
    }
    let share = c.cpu_share().unwrap();
    assert_eq!((share.compiled, share.by_word), (compiled, compiled));
    // Without functions, the same merges must be reference steps.
    let steps = compiled + share.stepped_inside + share.stepped_outside;
    super::share(&interpreted, [0, share.interpreted, 0, steps]);
    (c, m)
}

#[test]
fn doubleword_merges_match_fast_at_random_addresses() {
    let mut seed = 0x714b_1d23u32;
    let mut random = || {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        seed
    };
    let mut words = vec![0x4080_6000]; // kernel, interrupts off
    let mut plan = String::new();
    let mut cuts = Vec::new();
    // Keep the random cache preparations, then repeat every offset with
    // D invalidated and the merge first on a fresh instruction line.
    for cold in [false, true] {
        for op in [0x1au32, 0x1b, 0x2c, 0x2d] {
            let start = random() & 7;
            for i in 0..8 {
                let k = (i + start) & 7;
                let pa = 0x10_0000 + (random() & 0x1f_fff8);
                let imm = random() & 0xffff;
                let alias: u32 = if random() & 1 == 0 {
                    0x8000_0000
                } else {
                    0xa000_0000
                };
                let base = (alias | pa | k).wrapping_sub(imm as i16 as u32);
                let value = random();
                words.extend([
                    0x3c08_0000 | base >> 16,
                    0x3508_0000 | (base & 0xffff),
                    0x3c0a_8000 | pa >> 16,
                    0x354a_0000 | (pa & 0xffff),
                    0x3c09_0000 | value >> 16,
                    0x3529_0000 | (value & 0xffff),
                    0xfd49_0000, // SD t1,0(t2)
                    0x0120_4827, // NOR t1,t1,zero
                ]);
                let state = if cold { 0 } else { random() & 3 };
                match state {
                    0 => words.push(0xbd41_0000),                  // invalidate D
                    1 => words.extend([0xbd41_0000, 0xdd4b_0000]), // clean hit
                    2 => words.push(0xfd49_2000),                  // dirty conflict
                    _ => {}                                        // dirty hit
                }
                if cold || random() & 1 != 0 {
                    words.resize(words.len().next_multiple_of(8), 0);
                }
                let pc = LOAD + 4 * words.len() as u32;
                let fixed = op << 26 | 0x0109_0000;
                plan.push_str(&format!("{pc:08x} {fixed:08x}h\n"));
                words.push(fixed | imm);
                cuts.push(words.len());
            }
        }
    }
    // Consecutive two-request stores, then a load to zero behind them.
    words.push(0x3c08_8002);
    let pc = LOAD + 4 * words.len() as u32;
    let tail = [
        0xb109_0002,
        0xb509_0005,
        0xb109_0001,
        0xb509_0004,
        0xb109_0003,
        0xb509_0006,
        0x6900_0000,
        0x6d08_0007,
    ];
    plan.push_str(&super::part(pc, &tail));
    for word in tail {
        words.push(word);
        cuts.push(words.len());
    }
    words.push(STOP);
    compare(&words, &plan, &cuts, 2 * 4 * 8 + 8);
}

#[test]
fn mapped_merges_and_a_refused_slot_match_fast() {
    let mut words = mapping_program()[..14].to_vec();
    let mut plan = String::new();
    for lo in [0x0896u32, 0x081e] {
        // uncached, then cached
        words.extend([0x2408_0000 | lo, 0x4088_1000, 0x4200_0002]);
        let pc = LOAD + 4 * words.len() as u32;
        let ops = [0xb089_0002, 0xb489_0009, 0x6890_0002, 0x6c90_0009];
        plan.push_str(&super::part(pc, &ops));
        plan.push('\n');
        words.extend(ops);
    }
    let pc = LOAD + 4 * words.len() as u32;
    let pair = [0x1000_0001, 0x6890_0003];
    words.extend(pair);
    plan.push_str(&super::part(pc + 4, &pair[1..]));
    words.push(STOP);
    // Only the slot is installed at the last pair. It must still step.
    compare(&words, &plan, &[21, 28, 29, 30], 8);
}

#[test]
fn a_merge_store_replaces_its_own_part_between_ll_and_sc() {
    let words = [
        0x4080_6000,
        0x3c08_a001,
        0x3c09_2410,
        0x3529_002a,
        0xc10b_0018, // LL t3,24(t0)
        0,
        0xb509_001f, // SDR replaces itself and the ADDIU
        0x2410_0001,
        0xe10b_0018, // SC must still see the link
        STOP,
    ];
    let plan = super::part(LOAD + 24, &words[6..8]);
    let (c, _) = compare(&words, &plan, &[7, 8, 9], 1);
    assert_eq!(c.observe_cpu().register(16), Some(42));
    assert_eq!(c.observe_cpu().register(11), Some(1));
}

#[test]
fn a_read_only_mapping_faults_on_the_original_byte() {
    let mut words = mapping_program()[..14].to_vec();
    words.extend([0xb489_0005, STOP]); // SDR t1,5(a0)
    let plan = super::part(LOAD + 56, &words[14..15]);
    let (mut c, mut m) = compare(&words, &plan, &[14], 0);
    let a = m.run(exact::RunRequest {
        instruction_budget: 1,
        stop_at: None,
        event_at: None,
    });
    let b = c.run(budget(1));
    assert!(matches!(
        a.exit,
        exact::ExecutionExit::TlbFaultDelivered { .. }
    ));
    assert_eq!(
        b.exit,
        super::ExecutionExit::TlbFaultDelivered {
            address: pinch64_hybrid_machine::VirtualAddress(0x0020_0005),
            access: pinch64_hybrid_machine::Access::Store,
            fault: pinch64_hybrid_machine::TlbFault::Modification,
        }
    );
    assert_eq!((a.retired, b.retired), (0, 0));
    assert_eq!(c.position(), super::at(14, 1));
    assert_eq!(c.state_digest(), m.state_digest());
}

#[test]
fn a_timer_match_during_ldl_precedes_the_next_word() {
    let words = [
        0x3408_8001, // enable the timer and IE
        0x4088_6000,
        0x2409_0008, // Compare
        0x3c0a_8002, // t2 = data
        0x4080_4800, // clear Count
        0x4089_5800, // set Compare
        0x6950_0003, // LDL s0,3(t2)
        0x2610_0001, // must wait for the interrupt
        STOP,
    ];
    let mut m = control(&words);
    let mut c = payload(&words);
    let code = super::prepare(LOAD + 24, &words[6..8]);
    assert!(c.start_fallback_record(code, 32));
    let run = |n| exact::RunRequest {
        instruction_budget: n,
        stop_at: None,
        event_at: None,
    };
    assert_eq!(m.run(run(6)).retired, 6);
    assert_eq!(c.run(budget(6)).retired, 6);
    let before = c.observe_cpu().time.ticks();
    let a = m.run(run(2));
    assert_eq!(
        (a.exit, a.retired),
        (exact::ExecutionExit::InterruptDelivered, 1)
    );
    assert_eq!(c.run(budget(2)), super::super::events::interrupt(1));
    assert_eq!(c.observe_cpu().time.ticks() - before, 39);
    assert_eq!(c.state_digest(), m.state_digest());
    assert_eq!(c.cpu_share().unwrap().compiled, 1);
    let record = c.finish_fallback_record().unwrap();
    assert!(!record.words.contains_key(&(LOAD + 24, words[6])));
}
