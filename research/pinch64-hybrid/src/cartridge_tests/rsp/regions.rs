// SPDX-License-Identifier: GPL-3.0-or-later

//! Compile live guest code between requests. The scheduler alone decides
//! when a word is due, including the fraction left from the previous turn.

use super::{
    BREAK, CODE, CartridgeCpu, ExecutionExit, STOP, boot, budget, pair, setup, start, stopped,
    until, wait_for_halt, write,
};
use crate::trial::RspTasks;
use pinch64_hybrid::rsp::Prepared;

pub(super) fn prepare(c: &CartridgeCpu, entries: &[u16]) -> Prepared {
    Prepared::compile(c.rsp_imem().unwrap(), entries).unwrap()
}

pub(super) fn counts(c: &CartridgeCpu, interpreted: u64, region: u64) {
    assert_eq!(c.rsp_retired(), Some(interpreted));
    assert_eq!(c.rsp_region_words(), Some(region));
}

// Repeat the interpreter guests with prepared code. In the DMA case the
// entries include both the overwritten word and a later, unchanged word.
// Only three instructions before the transfer may use this region.
pub(super) fn check(
    cpu: &[u32],
    launch: usize,
    entries: &[u16],
    generated: u64,
    control: &CartridgeCpu,
) {
    let mut m = boot(cpu);
    assert_eq!(m.run(until(CODE)).exit, ExecutionExit::ReachedPc);
    let mut c = CartridgeCpu::request_with_rsp(m).unwrap();
    assert_eq!(
        c.run(until(CODE + 4 * launch as u64)).exit,
        ExecutionExit::ReachedPc
    );
    assert!(c.set_rsp_region(Some(prepare(&c, entries))));
    let tail = c.run(budget(10_000));
    assert_eq!(tail, stopped(tail.retired));
    counts(&c, control.rsp_retired().unwrap() - generated, generated);
    assert_eq!(c.stats(), control.stats());
    assert_eq!(c.observe_cpu(), control.observe_cpu());
    assert_eq!(c.state_digest(), control.state_digest());
}

// Keep CLR_HALT and the next two probes in one instruction line. Two
// issues and one 38-tick uncached wait spend 40 ticks. At three half
// ticks per RSP word, 26 words retire with two half ticks left over.
fn launch_and_probe(cpu: &mut Vec<u32>) -> usize {
    while cpu.len() % 8 != 2 {
        cpu.push(0);
    }
    let launch = start(cpu, false);
    cpu.extend([
        0xad20_001c, // clear the semaphore and end the slice
        0,           // the spare credit and one tick buy a word
        0x8d50_0000, // LW s0, SP_PC
    ]);
    wait_for_halt(cpu);
    launch
}

#[test]
fn early_late_withdrawn_and_absent_code_keep_the_same_clock() {
    let mut imem = vec![0x2401_0000];
    imem.extend([0x2421_0001; 64]); // ADDIU r1, r1, 1
    imem.extend([0xac01_0080, BREAK]);
    let mut cpu = setup(&imem);
    let launch = launch_and_probe(&mut cpu);
    cpu.extend([0x8d11_0080, STOP]);
    let (mut rust, mut c) = pair(&cpu);
    let whole = rust.run(budget(10_000));
    assert_eq!(whole, stopped(whole.retired));
    assert_eq!(&rust.observe_cpu().registers()[16..=17], &[108, 64]);
    let ready = c.run(until(CODE + launch as u64 * 4));
    assert_eq!(ready.exit, ExecutionExit::ReachedPc);
    let at = c.observe_cpu().time.ticks();
    let bytes = c.snapshot_bytes().unwrap();
    let entries: Vec<_> = (0..66).map(|i| i * 4).collect();
    for early in [false, true] {
        for late in [false, true] {
            c.restore(&bytes).unwrap();
            counts(&c, 0, 0);
            assert!(c.running_rsp().is_none());
            if early {
                assert!(c.set_rsp_region(Some(prepare(&c, &entries))));
            }
            assert_eq!(c.run(budget(2)).retired, 2);
            assert_eq!(c.observe_cpu().time.ticks() - at, 40);
            let (pc, image) = c.running_rsp().unwrap();
            assert_eq!(pc, 26 * 4);
            for (bytes, word) in image.as_chunks::<4>().0.iter().zip(&imem) {
                assert_eq!(*bytes, word.to_be_bytes());
            }
            let first = if early { 26 } else { 0 };
            counts(&c, 26 - first, first);
            if early != late {
                let code = late.then(|| prepare(&c, &entries));
                assert!(c.set_rsp_region(code));
            }
            assert_eq!(c.run(budget(1)).retired, 1);
            assert_eq!(c.observe_cpu().time.ticks() - at, 41);
            // The CPU budget cut does not end the slice. The SP is
            // still at word 26. The read synchronizes before sampling.
            counts(&c, 26 - first, first);
            assert_eq!(c.run(budget(1)).retired, 1);
            assert_eq!(c.observe_cpu().register(16), Some(4 * 27));
            let tail = c.run(budget(10_000));
            assert_eq!(tail, stopped(whole.retired - ready.retired - 4));
            let generated = first + if late { 40 } else { 0 };
            counts(&c, 66 - generated, generated);
            assert!(c.running_rsp().is_none());
            assert_eq!(c.observe_cpu(), rust.observe_cpu());
            assert_eq!(c.state_digest(), rust.state_digest());
        }
    }
}

#[test]
fn delayed_code_after_restore_needs_the_same_image_even_at_the_same_pc() {
    // A and B have exactly the same entry word. Only the immediate of
    // the second word differs. The CPU launches both at PC zero.
    let mut cpu = setup(&[0x2401_0007, 0x2421_0001, 0xac01_0080, BREAK]);
    let first = start(&mut cpu, false);
    wait_for_halt(&mut cpu);
    cpu.extend([
        0x8d10_0080, // s0 = result of A
        0xad40_0000, // restart at PC zero
    ]);
    write(&mut cpu, 8, 0x1004, &[0x2421_0002]);
    let second = start(&mut cpu, false);
    wait_for_halt(&mut cpu);
    cpu.extend([0x8d11_0080, STOP]);
    let (mut rust, mut c) = pair(&cpu);
    let a = until(CODE + 4 * first as u64);
    let b = until(CODE + 4 * second as u64);
    let to_a = c.run(a);
    assert_eq!(to_a.exit, ExecutionExit::ReachedPc);
    let before = c.snapshot_bytes().unwrap();
    assert!(c.set_rsp_region(Some(prepare(&c, &[0]))));
    assert!(c.snapshot_bytes().unwrap() == before);
    let from_a = c.run(b);
    assert_eq!(from_a.exit, ExecutionExit::ReachedPc);
    counts(&c, 0, 3);
    assert_eq!(c.observe_cpu().register(16), Some(8));

    let later = *c.rsp_imem().unwrap();
    let worker = std::thread::spawn(move || Prepared::compile(&later, &[0]).unwrap());
    c.restore(&before).unwrap();
    counts(&c, 0, 0);
    // Even the region for A must have been discarded by restore.
    assert_eq!(c.run(b), from_a);
    counts(&c, 3, 0);
    let after_a = c.state_digest();

    c.restore(&before).unwrap();
    // Replace a matching region with the delayed delivery. The later
    // delivery must win without executing B against the bytes of A.
    assert!(c.set_rsp_region(Some(prepare(&c, &[0]))));
    assert!(c.set_rsp_region(Some(worker.join().unwrap())));
    assert_eq!(c.run(b), from_a);
    counts(&c, 3, 0);
    assert_eq!(c.state_digest(), after_a);
    let tail = c.run(budget(10_000));
    assert_eq!(tail, stopped(tail.retired));
    counts(&c, 3, 3);
    assert_eq!(&c.observe_cpu().registers()[16..=17], &[8, 9]);
    assert_eq!(
        rust.run(budget(10_000)),
        stopped(to_a.retired + from_a.retired + tail.retired)
    );
    assert_eq!(c.state_digest(), rust.state_digest());
}

#[test]
fn current_poll_laps_charge_only_the_words_that_ran() {
    // Read DPC_CURRENT, jump back and either keep registers unchanged or
    // count the lap. Both reach the same slot, only the former can skip.
    for (slot, generated) in [(0, 2), (0x254a_0001, 16)] {
        let mut cpu = setup(&[0x4008_5000, 0x0800_0000, slot]);
        while cpu.len() % 8 != 2 {
            cpu.push(0);
        }
        let launch = start(&mut cpu, false);
        cpu.extend([0xad20_001c, 0, 0x8d50_0000, STOP]);
        let (mut rust, mut c) = pair(&cpu);
        let issue = until(CODE + 4 * launch as u64);
        assert_eq!(c.run(issue), rust.run(issue));
        let at = c.observe_cpu().time.ticks();
        assert!(c.set_rsp_region(Some(prepare(&c, &[0, 4]))));
        assert_eq!(c.run(budget(2)), rust.run(budget(2)));
        assert_eq!(c.observe_cpu().time.ticks() - at, 40);
        // 26 words. After the second read, seven complete laps can
        // pass if idle. The last jump has no credit for its slot, so
        // it runs in C. Neither DPC reads nor skipped laps count.
        counts(&c, 1, generated);
        assert_eq!(c.state_digest(), rust.state_digest());
        assert_eq!(c.run(budget(10)), stopped(2));
        assert_eq!(rust.run(budget(10)), stopped(2));
        assert_eq!(c.observe_cpu().register(16), Some(0)); // 27 words at the read
        assert_eq!(c.state_digest(), rust.state_digest());
    }
}

#[test]
fn a_compiled_call_resumes_at_the_device_slot_across_restore() {
    let mut imem = vec![0; 25];
    imem.extend([
        0x0c00_001d, // JAL 116, link 108
        0x4002_3800, // r2 = SP_SEMAPHORE, sets it
        0x2402_dead,
        BREAK,
        0x4003_3800, // r3 = SP_SEMAPHORE, now set
        0xac1f_0080,
        0xac02_0084,
        0xac03_0088,
        BREAK,
    ]);
    let mut cpu = setup(&imem);
    let launch = launch_and_probe(&mut cpu);
    cpu.extend([0x8d11_0080, 0x8d12_0084, 0x8d13_0088, STOP]);
    let (mut rust, mut c) = pair(&cpu);
    let at = until(CODE + 4 * launch as u64);
    assert_eq!(c.run(at), rust.run(at));
    let entries = [0, 104, 116, 120];
    assert!(c.set_rsp_region(Some(prepare(&c, &entries))));
    assert_eq!(c.run(budget(2)), rust.run(budget(2)));
    counts(&c, 0, 26);
    assert_eq!(c.state_digest(), rust.state_digest());
    let saved = c.snapshot_bytes().unwrap();
    let tail = rust.run(budget(10_000));
    assert_eq!(tail, stopped(tail.retired));
    assert_eq!(&rust.observe_cpu().registers()[16..=19], &[116, 108, 0, 1]);
    assert_eq!(c.run(budget(10_000)), tail);
    counts(&c, 0, 29);
    for prepared in [false, true] {
        c.restore(&saved).unwrap();
        if prepared {
            assert!(c.set_rsp_region(Some(prepare(&c, &entries))));
        }
        assert_eq!(c.run(budget(10_000)), tail);
        let generated = if prepared { 3 } else { 0 };
        counts(&c, 3 - generated, generated);
        assert_eq!(c.state_digest(), rust.state_digest());
    }
}

#[test]
fn a_rejected_reset_or_restore_keeps_code_but_a_new_boot_drops_it() {
    let mut cpu = setup(&[0x2401_1234, 0xac01_0080, BREAK]);
    let launch = start(&mut cpu, false);
    wait_for_halt(&mut cpu);
    cpu.extend([0x8d10_0080, STOP]);
    let mut c = CartridgeCpu::request_with_rsp(boot(&cpu)).unwrap();
    let at = until(CODE + 4 * launch as u64);
    let ready = c.run(at);
    assert_eq!(ready.exit, ExecutionExit::ReachedPc);
    counts(&c, 0, 0);
    let before = c.state_digest();
    let image = *c.rsp_imem().unwrap();
    assert!(c.set_rsp_region(Some(prepare(&c, &[0]))));
    assert!(c.reset(boot(&[STOP])).is_err());
    assert!(c.restore(&[]).is_err());
    assert_eq!(c.state_digest(), before);
    let tail = c.run(budget(10_000));
    assert_eq!(tail, stopped(tail.retired));
    assert_eq!(c.observe_cpu().register(16), Some(0x1234));
    counts(&c, 0, 2);
    let end = c.state_digest();

    c.reset(boot(&cpu)).unwrap();
    counts(&c, 0, 0);
    assert_eq!(c.takeover(), None);
    assert_eq!(c.run(at), ready);
    assert_eq!(c.rsp_imem(), Some(&image));
    assert_eq!(c.run(budget(10_000)), tail);
    counts(&c, 2, 0);
    assert_eq!(c.state_digest(), end);

    let mut rust = CartridgeCpu::request(boot(&cpu)).unwrap();
    assert!(rust.rsp_imem().is_none());
    assert!(!rust.set_rsp_region(Some(prepare(&c, &[0]))));
    assert_eq!(rust.run(at), ready);
    assert_eq!(rust.run(budget(10_000)), tail);
    assert_eq!((rust.rsp_retired(), rust.rsp_region_words()), (None, None));
    assert_eq!(rust.state_digest(), end);
}

#[test]
fn programs_that_take_turns_are_compiled_once_each() {
    // Two programs that differ in one immediate, started in turns.
    let program = |step: u32| {
        [
            0x2401_0000,        // r1 = 0
            0x2402_0040,        // r2 = 64
            0x2421_0000 | step, // loop: r1 += step
            0x2442_ffff,        // r2 -= 1
            0x1440_fffd,        // BNE r2, zero, loop
            0,
            0xac01_0080, // SW r1, 0x80(zero)
            BREAK,
        ]
    };
    let mut cpu = setup(&program(1));
    for turn in 0..4 {
        write(&mut cpu, 8, 0x1000, &program(1 + turn % 2));
        cpu.push(0xad40_0000); // PC = 0
        start(&mut cpu, false);
        wait_for_halt(&mut cpu);
    }
    cpu.extend([0x8d11_0080, STOP]);
    let (mut rust, mut fresh) = pair(&cpu);
    assert_eq!(rust.run(budget(100_000)).exit, stopped(0).exit);
    assert_eq!(rust.observe_cpu().register(17), Some(128));

    // Compile again at each change of the program.
    let (_, mut kept) = pair(&cpu);
    let mut last = None;
    let mut compiled = 0;
    let mut tasks = RspTasks::default();
    loop {
        if let Some((pc, image)) = fresh.running_rsp()
            && last.as_ref() != Some(image)
        {
            last = Some(*image);
            compiled += 1;
            let code = prepare(&fresh, &[0, pc]);
            assert!(fresh.set_rsp_region(Some(code)));
        }
        tasks.prepare(&mut kept).unwrap();
        let run = fresh.run(budget(4));
        assert_eq!(kept.run(budget(4)), run);
        if run.exit != ExecutionExit::BudgetExhausted {
            assert_eq!(run.exit, stopped(0).exit);
            break;
        }
    }
    assert!(fresh.rsp_region_words() > Some(0));
    assert_eq!(kept.rsp_region_words(), fresh.rsp_region_words());
    assert_eq!(kept.rsp_retired(), fresh.rsp_retired());
    assert_eq!(kept.state_digest(), rust.state_digest());
    assert_eq!(fresh.state_digest(), rust.state_digest());
    // One is installed and the other waits.
    assert_eq!((compiled, tasks.others.len()), (4, 1));
}
