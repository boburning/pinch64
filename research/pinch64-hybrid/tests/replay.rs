// SPDX-License-Identifier: GPL-3.0-or-later

//! What a guest's CPU received from outside is logged, and replayed on a
//! machine without devices.

use pinch64_core::flat::{BusLog, Contract, Mismatch};
use pinch64_core::{ExecutionExit, Machine, RunRequest, Snapshot, VirtualAddress};
use pinch64_hybrid::{Hybrid, Options, bus};
use sha2::{Digest, Sha256};

mod image;
use image::image;
#[path = "image/switching.rs"]
mod switching;
use switching::{switching_answer, switching_guest};
#[path = "image/replaying.rs"]
mod replaying;
use replaying::*;

fn uneven(request: u64) -> u64 {
    2001 + 137 * (request % 29)
}

#[test]
fn a_replay_without_devices_computes_what_the_guest_did() {
    let (log, checkpoints, machine) = record(&switching_guest(), uneven);
    assert!(checkpoints > 200, "{checkpoints} checkpoints");
    let (matched, replay) = check(&log).unwrap_or_else(|why| panic!("{why}"));
    assert_eq!(matched, checkpoints);
    assert_eq!(replay.position(), machine.flat_position());
    // The answer is worked out apart from any machine. S5 comes from the RSP
    // and S7 through SP DMA, and the replay has neither.
    let cpu = replay.observe_cpu();
    let found = [16, 23, 21].map(|index| cpu.register(index).unwrap() as u32);
    assert_eq!(found, switching_answer());
    assert_eq!(cpu.register(27), machine.observe_cpu().register(27));
}

/// Counts in S1 with a timer interrupt every 0x100 counts, whose handler counts
/// them in K1. Each turn reads SP_STATUS in the slot of its branch, where the
/// interpreter leaves the branch behind and an interrupt can come between.
fn slot_guest() -> Vec<u32> {
    let handler = [
        0x401a_5800, // mfc0 k0, Compare
        0x275a_0100, // addiu k0, k0, 0x100
        0x409a_5800, // mtc0 k0, Compare
        0x277b_0001, // addiu k1, k1, 1
        0x4200_0018, // eret
        0,
    ];
    let mut words = vec![
        0x4080_6000, // mtc0 zero, Status
        0x3c08_a000, // lui t0, 0xa000
    ];
    for (index, word) in handler.iter().enumerate() {
        words.push(0x3c09_0000 | word >> 16); // lui t1, high
        words.push(0x3529_0000 | word & 0xffff); // ori t1, t1, low
        words.push(0xad09_0180 + 4 * index as u32); // sw t1, 0x180+n(t0)
    }
    words.extend([
        0x3c18_a404, // lui t8, 0xa404
        0x2411_0000, // addiu s1, zero, 0
        0x2412_0018, // addiu s2, zero, 24
        0x4009_4800, // mfc0 t1, Count
        0x2529_0100, // addiu t1, t1, 0x100
        0x4089_5800, // mtc0 t1, Compare
        0x3409_8001, // ori t1, zero, 0x8001
        0x4089_6000, // mtc0 t1, Status
        0x2631_0001, // turn: addiu s1, s1, 1
        0x1000_fffe, // b turn
        0x8f0b_0010, // lw t3, 0x10(t8)
    ]);
    words
}

/// Checkpoints after every few instructions stand at the first instruction of
/// a handler, between an exception and its cause and, in the second guest, in
/// delay slots.
#[test]
fn a_replay_stops_at_any_instruction() {
    stops_anywhere(&switching_guest(), false);
    stops_anywhere(&slot_guest(), true);
}

fn stops_anywhere(guest: &[u32], in_slots: bool) {
    let (mut machine, written) = (start(guest), Shared::default());
    while register(&machine, 17) < 2 || register(&machine, 18) != 24 {
        run(&mut machine, 500);
    }
    // In the middle of a guest, not where the runtime took over.
    let before = machine.flat_position();
    machine.attach_bus_log(BusLog::new(Box::new(written.clone())));
    let (mut slots, mut handlers) = (0, 0);
    for request in 0..3000 {
        run(&mut machine, 1 + request % 7);
        let cpu = machine.observe_cpu();
        slots += u32::from(cpu.delay_slot.is_some());
        handlers += u32::from(cpu.pc.0 as u32 == 0x8000_0180);
        machine.checkpoint_bus_log();
    }
    assert!(handlers > 2, "{handlers} at the handler");
    assert_eq!(slots > 500, in_slots, "{slots} in delay slots");
    let summary = machine.detach_bus_log().unwrap().finish().unwrap();
    assert!(summary.at.retired > before.retired + 9000);
    let log = written.0.lock().unwrap();
    let (matched, _) = check(&log).unwrap_or_else(|why| panic!("{why}"));
    assert_eq!(matched, 3001);
}

#[test]
fn a_log_leaves_the_guest_alone() {
    let (_, _, logged) = record(&switching_guest(), uneven);
    let mut plain = start(&switching_guest());
    let mut requests = 0;
    while plain.flat_position() != logged.flat_position() {
        run(&mut plain, uneven(requests));
        requests += 1;
    }
    assert_eq!(plain.state_digest(), logged.state_digest());
}

/// The position counts what retired, which a counting loop knows.
#[test]
fn the_position_counts_retired_instructions_and_faults() {
    let mut words = vec![
        0x4080_6000, // mtc0 zero, Status
        0x3c08_a000, // lui t0, 0xa000
    ];
    // A handler that skips the faulting word.
    let handler = [
        0x401a_7000, // mfc0 k0, EPC
        0x275a_0004, // addiu k0, k0, 4
        0x409a_7000, // mtc0 k0, EPC
        0,
        0,
        0x4200_0018, // eret
    ];
    for (index, word) in handler.iter().enumerate() {
        words.push(0x3c09_0000 | word >> 16); // lui t1, high
        words.push(0x3529_0000 | word & 0xffff); // ori t1, t1, low
        words.push(0xad09_0180 + 4 * index as u32); // sw t1, 0x180+n(t0)
    }
    words.extend([
        0x2411_0000, // addiu s1, zero, 0
        0x2412_2345, // addiu s2, zero, 0x2345
        0x2631_0001, // pass: addiu s1, s1, 1
        0x0000_000c, // syscall
        0x5632_fffd, // bnel s1, s2, pass
        0,
        0x2416_0001, // addiu s6, zero, 1
        0x1000_ffff, // b .
        0,
    ]);
    let mut machine = start(&words);
    // The boot code before it runs from RDRAM too.
    let entry = machine.run(RunRequest {
        stop_at: Some(VirtualAddress(image::LOAD as i32 as u64)),
        instruction_budget: BOOT,
        event_at: None,
    });
    assert_eq!(entry.exit, ExecutionExit::ReachedPc);
    let before = machine.flat_position();
    let mut total = 0;
    while register(&machine, 22) != 1 || register(&machine, 17) != 0x2345 {
        total += run(&mut machine, 999);
        assert!(total < BOOT);
    }
    run(&mut machine, 999); // To the wait, whose laps do not retire.
    let at = machine.flat_position();
    let first = 2 + 3 * handler.len() as u64 + 2;
    let pass = 1 + handler.len() as u64 + 2;
    // The last branch does not run its slot. S6 is then set.
    let retired = first + 0x2345 * pass - 1 + 1;
    assert_eq!(at.retired - before.retired, retired);
    assert_eq!(at.faults - before.faults, 0x2345);
}

/// Under this contract no operation sets Inexact, whichever path runs it. A
/// rounding mode other than to nearest takes every operation to the
/// reference step.
#[test]
fn a_reference_step_leaves_inexact_alone() {
    let machine = |mode: u32| {
        let mut machine = start(&[
            0x3c08_2000,        // lui t0, 0x2000
            0x4088_6000,        // mtc0 t0, Status: COP1 on
            0x3408_0000 | mode, // ori t0, zero, mode
            0x44c8_f800,        // ctc1 t0, FCSR
            0x3c08_3f80,        // lui t0, 0x3f80
            0x4488_0000,        // mtc1 t0, f0: 1.0
            0x3c08_4040,        // lui t0, 0x4040
            0x4488_1000,        // mtc1 t0, f2: 3.0
            0,
            0x4602_0103, // div.s f4, f0, f2
            0x4448_f800, // cfc1 t0, FCSR
            0x4409_2000, // mfc1 t1, f4
            0x2416_0001, // addiu s6, zero, 1
            0x1000_ffff, // b .
            0,
        ]);
        let mut total = 0;
        while register(&machine, 22) != 1 || register(&machine, 9) >> 24 != 0x3e {
            total += run(&mut machine, 999);
            assert!(total < BOOT);
        }
        let stats = machine.flat_engine().unwrap().1;
        // To nearest, the engine runs the division and never finds out.
        let missing = u64::from(mode != 0);
        assert_eq!(
            (stats.inexact_dropped, stats.inexact_reads),
            (missing, missing)
        );
        [8, 9].map(|index| register(&machine, index) as u32)
    };
    // 1/3 is 0x3eaaaaaa.aaaa..., so to nearest and up it ends in b.
    assert_eq!(machine(0), [0, 0x3eaa_aaab]);
    assert_eq!(machine(1), [1, 0x3eaa_aaaa]);
    assert_eq!(machine(2), [2, 0x3eaa_aaab]);
}

/// A snapshot does not say that an Inexact was kept out of FCSR before it. So
/// a read after a restore counts, whether the runtime was there before the
/// restore or came after it.
#[test]
fn a_read_after_a_restore_may_miss_an_inexact() {
    let words = [
        0x3c08_2000, // lui t0, 0x2000
        0x4088_6000, // mtc0 t0, Status: COP1 on
        0x3408_0001, // ori t0, zero, 1
        0x44c8_f800, // ctc1 t0, FCSR: toward zero
        0x3c08_3f80, // lui t0, 0x3f80
        0x4488_0000, // mtc1 t0, f0: 1.0
        0x3c08_4040, // lui t0, 0x4040
        0x4488_1000, // mtc1 t0, f2: 3.0
        0,
        0x4602_0103, // div.s f4, f0, f2
        0x2411_0000, // addiu s1, zero, 0
        0x2412_0bb8, // addiu s2, zero, 3000
        0x2631_0001, // pass: addiu s1, s1, 1
        0x1632_fffe, // bne s1, s2, pass
        0,
        0x4448_f800, // cfc1 t0, FCSR
        0x2416_0001, // addiu s6, zero, 1
        0x1000_ffff, // b .
        0,
    ];
    let reads = |machine: &mut Machine| machine.flat_engine().unwrap().1.inexact_reads;
    let mut machine = start(&words);
    while register(&machine, 18) != 3000 || register(&machine, 17) < 5 {
        run(&mut machine, 50);
    }
    assert_eq!(reads(&mut machine), 0);
    // The runtime is there before the restore, or comes after it.
    let restored = |bytes: &[u8]| {
        let mut before = start(&words);
        before.restore(&Snapshot::from_bytes(bytes, &before).unwrap());
        let mut after = Machine::start_cartridge_ipl3(image(&words)).unwrap();
        after.restore(&Snapshot::from_bytes(bytes, &after).unwrap());
        after.set_flat_engine(
            Box::new(Hybrid::new(Options::default())),
            Contract::default(),
        );
        [before, after]
    };
    let ends_with = |mut machine: Machine, expected: u64| {
        while register(&machine, 22) != 1 {
            run(&mut machine, 500);
        }
        assert_eq!(reads(&mut machine), expected);
    };
    let running = machine.snapshot_bytes();
    // The same once the reference machine has the guest back.
    machine.hold_flat(true);
    while machine.flat_engine().unwrap().1.released_at.is_none() {
        run(&mut machine, 50);
    }
    let released = machine.snapshot_bytes();
    machine.hold_flat(false);
    ends_with(machine, 1);
    for bytes in [running, released] {
        restored(&bytes).map(|machine| ends_with(machine, 1));
    }

    // The reference machine ran the division, so FCSR has its Inexact.
    let mut machine = Machine::start_cartridge_ipl3(image(&words)).unwrap();
    while register(&machine, 18) != 3000 || register(&machine, 17) < 5 {
        run(&mut machine, 50);
    }
    restored(&machine.snapshot_bytes()).map(|machine| ends_with(machine, 0));
}

#[test]
fn a_restored_guest_begins_the_log_again() {
    let (mut machine, written) = (start(&switching_guest()), Shared::default());
    machine.attach_bus_log(BusLog::new(Box::new(written.clone())));
    while register(&machine, 17) < 3 || register(&machine, 18) != 24 {
        run(&mut machine, 500);
    }
    let snapshot = Snapshot::from_bytes(&machine.snapshot_bytes(), &machine).unwrap();
    let kept = machine.flat_position();
    for _ in 0..50 {
        run(&mut machine, 777);
        machine.checkpoint_bus_log();
    }
    machine.restore(&snapshot);
    assert_eq!(machine.flat_position(), kept);
    for _ in 0..50 {
        run(&mut machine, 555);
        machine.checkpoint_bus_log();
    }
    let summary = machine.detach_bus_log().unwrap().finish().unwrap();
    // One more before the restore, and one at the end.
    assert_eq!((summary.starts, summary.checkpoints), (2, 102));
    let log = written.0.lock().unwrap();
    let (matched, _) = check(&log).unwrap_or_else(|why| panic!("{why}"));
    assert_eq!(matched, 102);
}

/// Every input is changed in a log whose digests are correct. The replay must
/// stop no later than the next checkpoint, and no earlier than the change.
#[test]
fn a_changed_input_is_found_where_it_matters() {
    let (log, _, _) = record(&switching_guest(), uneven);
    let whole = items(&log);
    let unchanged = sign(&log, &whole);
    assert!(unchanged == log, "the parts make the same log again");
    let find = |kind, skip| {
        (0..whole.len())
            .filter(|&at| whole[at].kind() == kind)
            .nth(skip)
            .unwrap()
    };
    // Between the checkpoints around an entry, or at its own position.
    let place = |at: usize| {
        let before = whole[..at]
            .iter()
            .filter(|item| item.kind() == CHECKPOINT)
            .count() as u64;
        let next = whole[at..]
            .iter()
            .find(|item| item.kind() == CHECKPOINT)
            .unwrap();
        (before, whole[at].retired()..=next.retired())
    };
    let flip_last = |item: &mut Item| *item.payload.last_mut().unwrap() ^= 1;

    // The RSP's number, which S5 holds from then on.
    let loads = whole.iter().filter(|item| item.kind() == LOAD).count();
    let at = find(LOAD, loads - 1);
    let mut changed = whole.clone();
    flip_last(&mut changed[at]);
    let why = refused(&sign(&log, &changed));
    let (before, range) = place(at);
    assert_eq!(why.checkpoints, before);
    assert!(range.contains(&why.at.retired), "{why} not in {range:?}");
    let right = switching_answer()[2] as i32 as u64;
    let Mismatch::State { values, pages } = why.why else {
        panic!("{why}");
    };
    assert_eq!(values, [("r21".to_owned(), right, right ^ 1)]);
    assert!(pages.is_empty());

    // What SP DMA brought back. The same transfer runs again and again, so
    // take one that is the last before a checkpoint. The guest reads only the
    // first and last words, and this byte is in the fourth from the end.
    let at = (0..whole.len())
        .filter(|&at| {
            let next = whole[at + 1..]
                .iter()
                .find(|item| matches!(item.kind(), WRITE | CHECKPOINT));
            whole[at].kind() == WRITE && next.is_some_and(|item| item.kind() == CHECKPOINT)
        })
        .nth(3)
        .unwrap();
    let mut changed = whole.clone();
    let end = changed[at].payload.len();
    changed[at].payload[end - 16] ^= 1;
    let why = refused(&sign(&log, &changed));
    assert_eq!(why.checkpoints, place(at).0);
    let pages = vec![0x3_1000];
    let values = Vec::new();
    assert_eq!(why.why, Mismatch::State { values, pages });

    // A store that the guest did not make.
    let at = find(STORE, 500);
    let mut changed = whole.clone();
    flip_last(&mut changed[at]);
    let why = refused(&sign(&log, &changed));
    assert_eq!(why.at.retired, whole[at].retired());
    assert!(matches!(why.why, Mismatch::Input { .. }), "{why}");

    // An interrupt that is lost, and one that came an instruction early.
    let at = find(INTERRUPT, 3);
    let mut changed = whole.clone();
    changed.remove(at);
    let why = refused(&sign(&log, &changed));
    let (before, range) = place(at);
    assert_eq!(why.checkpoints, before);
    assert!(range.contains(&why.at.retired), "{why} not in {range:?}");
    let mut changed = whole.clone();
    assert_ne!(changed[at].payload[0] & 0x7f, 0);
    changed[at].payload[0] -= 1;
    let why = refused(&sign(&log, &changed));
    assert_eq!(why.checkpoints, before);
    assert!((range.start() - 1..=*range.end()).contains(&why.at.retired));

    // An interrupt that no line asks for. The guest reads Cause by an input
    // of its own, so only the lines here say that this one was taken.
    let mut changed = whole.clone();
    let kind_at = changed[at].kind_at;
    changed[at].payload.truncate(kind_at + 1);
    changed[at].payload.push(0);
    let why = refused(&sign(&log, &changed));
    assert_eq!(why.at.retired, whole[at].retired());
    assert!(matches!(why.why, Mismatch::Refused(_)), "{why}");

    // An input that no instruction asks for there.
    let at = find(COP0, 5);
    let mut changed = whole.clone();
    changed.remove(at);
    let why = refused(&sign(&log, &changed));
    assert_eq!(why.at.retired, whole[at].retired());
    let mut changed = whole.clone();
    changed.insert(at, whole[at].clone());
    let why = refused(&sign(&log, &changed));
    assert_eq!(why.at.retired, whole[at].retired() + 1);
}

#[test]
fn a_changed_state_is_found_at_the_next_checkpoint() {
    let (log, _, _) = record(&switching_guest(), uneven);
    let mut replay = replay(&log).unwrap();
    for _ in 0..100 {
        replay.next_checkpoint().unwrap().unwrap();
    }
    let at = replay.position();
    // No part of the guest uses this address.
    replay.flip_ram_bit(0x34_5678);
    let why = replay.next_checkpoint().unwrap_err();
    assert_eq!(why.checkpoints, 100);
    assert!(why.at > at);
    assert_eq!(
        why.why,
        Mismatch::State {
            values: Vec::new(),
            pages: vec![0x34_5000]
        }
    );
}

/// Damage that no instruction would notice, such as in bytes that a guest
/// masks away, is found by the digests.
#[test]
fn a_damaged_log_is_refused() {
    let (log, checkpoints, _) = record(&switching_guest(), uneven);
    let whole = items(&log);
    let starts: Vec<usize> = whole
        .iter()
        .scan(HEADER, |at, item| {
            let start = *at;
            *at += 4 + item.payload.len();
            Some(start)
        })
        .collect();
    // One bit in the middle of entries all over the log.
    for index in (0..whole.len()).step_by(whole.len() / 40) {
        let mut damaged = log.clone();
        damaged[starts[index] + 4 + whole[index].payload.len() / 2] ^= 4;
        let why = refused(&damaged);
        let before = whole[..index]
            .iter()
            .filter(|item| item.kind() == CHECKPOINT)
            .count() as u64;
        assert!(why.checkpoints <= before, "{why} after entry {index}");
        // It is noticed when the next digest is read, at the latest.
        assert!(why.checkpoints + 1 >= before, "{why} after entry {index}");
    }
    // Cut short, at an entry's end and inside one.
    for end in [starts[whole.len() - 1], log.len() - 1] {
        let why = refused(&log[..end]);
        assert!(matches!(why.why, Mismatch::Damaged(_)), "{why}");
        assert!(why.checkpoints + 1 >= checkpoints);
    }
    let mut foreign = log.clone();
    foreign[25] ^= 1;
    assert_eq!(refused(&foreign).why, Mismatch::Foreign);
}

/// A log that ends early, or begins again, can be whole and consistent by
/// itself. What the recording said about itself tells them apart.
#[test]
fn a_replay_says_which_recording_it_was() {
    let written = Shared::default();
    let mut machine = start(&switching_guest());
    machine.attach_bus_log(BusLog::new(Box::new(written.clone())));
    while register(&machine, 17) < 3 || register(&machine, 18) != 24 {
        run(&mut machine, 500);
    }
    for _ in 0..40 {
        run(&mut machine, 777);
        machine.checkpoint_bus_log();
    }
    let recorded = machine.detach_bus_log().unwrap().finish().unwrap();
    let log = written.0.lock().unwrap().clone();
    let found = check(&log).unwrap().1.replayed();
    assert_eq!(found.at, recorded.at);
    assert_eq!(found.starts, recorded.starts);
    assert_eq!(found.checkpoints, recorded.checkpoints);
    assert_eq!(found.sha256, Some(recorded.sha256));
    assert_eq!(recorded.sha256, <[u8; 32]>::from(Sha256::digest(&log)));

    // The same run, cut after 20 checkpoints and ended properly.
    let whole = items(&log);
    let ends: Vec<usize> = (0..whole.len())
        .filter(|&at| whole[at].kind() == CHECKPOINT)
        .collect();
    let mut short = whole[..=ends[19]].to_vec();
    let mut end = whole.last().unwrap().clone();
    // An end is its position, its kind, a count below 128 and a digest. The
    // position is that of the checkpoint before it.
    let last = &whole[ends[19]];
    end.payload = [
        &last.payload[..last.kind_at],
        &[END, 20],
        &end.payload[end.payload.len() - 32..],
    ]
    .concat();
    end.kind_at = last.kind_at;
    short.push(end);
    let found = check(&sign(&log, &short)).unwrap().1.replayed();
    assert_eq!(found.checkpoints, 20);
    assert_ne!(found.at, recorded.at);
    assert_ne!(found.sha256, Some(recorded.sha256));

    // The same run with a second beginning in the middle, which goes back to
    // the first. Everything in it matches, and it is one start too many.
    let mut again = whole[..=ends[19]].to_vec();
    again.extend_from_slice(&whole);
    let count = again.last().unwrap().payload.len() - 33;
    again.last_mut().unwrap().payload[count] += 20;
    let found = check(&sign(&log, &again)).unwrap().1.replayed();
    assert_eq!(found.starts, 2);
    assert_eq!(found.at, recorded.at);
    assert_ne!(found.sha256, Some(recorded.sha256));

    // As the command does it, from files.
    let path = std::path::Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("recording-{}", std::process::id()));
    let identity = bus::identity(&recorded) + "\n";
    for (log, whole) in [
        (&log, true),
        (&sign(&log, &short), false),
        (&sign(&log, &again), false),
    ] {
        std::fs::write(&path, log).unwrap();
        assert!(bus::replay(&path, None).is_ok());
        let found = bus::replay(&path, Some(&identity));
        assert_eq!(found.is_ok(), whole, "{found:?}");
    }
    std::fs::remove_file(&path).unwrap();

    let mut longer = log.clone();
    longer.push(0);
    let why = refused(&longer);
    assert!(matches!(why.why, Mismatch::Damaged(_)), "{why}");
}
