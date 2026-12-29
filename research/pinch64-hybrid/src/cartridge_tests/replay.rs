// SPDX-License-Identifier: GPL-3.0-or-later

//! All recordings here come from cartridges without any CPU build.
//! Run their CPU-only replay again with newly compiled functions.

use super::{GUEST, LOAD, STOP, budget, bus, functions::prepare, payload, position::at, stopped};
use pinch64_hybrid_machine::{BusEvent, ReplayCounts, ReplayFailure};

const SUM: &[u32] = &[
    0x2410_0000, // clear s0
    0x2610_0001,
    0x2610_0002,
    0x2610_0003,
    0x2610_0004,
    0x2610_0005,
    0x2610_0006,
    0x2610_0007,
    STOP,
];

#[test]
fn single_cuts_can_force_every_prepared_word_through_the_interpreter() {
    let build = prepare(LOAD, SUM);
    for single in [false, true] {
        let mut c = payload(SUM);
        let sink = bus::record(&mut c);
        if single {
            for n in 1..=7 {
                assert_eq!(c.run(budget(1)).retired, 1);
                assert_eq!(c.observe_cpu().register(16), Some(n * (n - 1) / 2));
                assert!(c.checkpoint_bus_log());
            }
        }
        assert_eq!(c.run(budget(100)), stopped(if single { 1 } else { 8 }));
        assert_eq!(c.observe_cpu().register(16), Some(28));
        let (id, bytes, _) = bus::finish(&mut c, sink);
        assert_eq!(id.at, at(8, 0));
        let plain = id.replay(&bytes[..]).unwrap();
        assert_eq!((plain.compiled, plain.interpreted), (0, 8));
        let work = id.replay_with_functions(&bytes[..], build.clone()).unwrap();
        // All eight words are on the same line. With only the final stop,
        // the initial fill ends one compiled burst and the next leaves one
        // instruction for the single-word cut. One cut per word leaves none
        // for the build, even though every word matches.
        let compiled = if single { 0 } else { 7 };
        assert_eq!(
            work,
            ReplayCounts {
                compiled,
                interpreted: 8 - compiled,
                checkpoints: if single { 8 } else { 1 },
                ..Default::default()
            }
        );
    }
}

#[test]
fn rewind_counts_both_executions_and_ignores_the_unrecorded_prefix() {
    let mut c = payload(SUM);
    assert_eq!(c.run(budget(1)).retired, 1);
    let saved = c.snapshot_bytes().unwrap();
    let sink = bus::record(&mut c);
    for pass in 0..2 {
        if pass == 1 {
            c.restore(&saved).unwrap();
        }
        assert_eq!(c.position(), at(1, 0));
        assert_eq!(c.run(budget(100)), stopped(7));
        assert_eq!(c.observe_cpu().register(16), Some(28));
    }
    let (id, bytes, _) = bus::finish(&mut c, sink);
    assert_eq!((id.starts, id.checkpoints, id.at), (2, 2, at(8, 0)));
    let work = id
        .replay_with_functions(&bytes[..], prepare(LOAD, SUM))
        .unwrap();
    assert_eq!(
        work,
        ReplayCounts {
            compiled: 12,
            interpreted: 2,
            checkpoints: 2,
            ..Default::default()
        }
    );

    // Change a fixed bit in the word *before* both starts. Interior
    // entries must still check the part in full on the second segment.
    let mut stale = SUM.to_vec();
    stale[0] ^= 1;
    let miss = id
        .replay_with_functions(&bytes[..], prepare(LOAD, &stale))
        .unwrap();
    assert_eq!(miss, id.replay(&bytes[..]).unwrap());
    assert_eq!((miss.compiled, miss.interpreted), (0, 14));
}

#[test]
fn a_compiled_replay_checks_the_receipt_and_the_exact_end() {
    let build = prepare(LOAD, GUEST);
    let record = |cut| {
        let mut c = payload(GUEST);
        let sink = bus::record(&mut c);
        assert_eq!(c.run(budget(cut)).retired, cut);
        assert!(c.checkpoint_bus_log());
        assert_eq!(c.run(budget(50)), stopped(9 - cut));
        let (id, bytes, _) = bus::finish(&mut c, sink);
        let work = id.replay_with_functions(&bytes[..], build.clone()).unwrap();
        assert_eq!((work.checkpoints, work.stepped, work.faults), (2, 1, 0));
        assert!(work.compiled > 0);
        assert_eq!(work.compiled + work.interpreted, 8);
        (id, bytes)
    };
    // One checkpoint stops on the MFC0 delay slot, the other after it.
    // Both are genuine complete runs with the same final counts.
    let (id, mut bytes) = record(6);
    let (other, log) = record(7);
    assert_ne!(id.sha256, other.sha256);
    assert_eq!(
        id,
        pinch64_hybrid_machine::BusIdentity {
            sha256: id.sha256,
            ..other
        }
    );
    let reject = |input: &[u8]| {
        let e = id.replay_with_functions(input, build.clone()).unwrap_err();
        assert_eq!(e.matched_checkpoints, id.checkpoints);
        assert!(matches!(e.failure, ReplayFailure::Recording(_)));
    };
    reject(&log);
    reject(&bytes[..bytes.len() - 1]);
    bytes.push(0);
    reject(&bytes);
}

#[test]
fn a_recorded_dma_replaces_the_live_function_before_its_next_word() {
    // Copy two instructions from DMEM over the next pair in this very
    // function. WR_LEN writes eight bytes, starting at word twelve.
    let words = [
        0x3c08_a400,
        0x3c09_a404,
        0x3c0a_2410,
        0x354a_002a, // ADDIU s0, zero, 42
        0xad0a_0000,
        0xad00_0004, // NOP
        0xad20_0000, // SP_MEM_ADDR
        0x3c0a_0001,
        0x354a_0030, // DRAM address of word twelve
        0xad2a_0004,
        0x240a_0007,
        0xad2a_000c, // SP_WR_LEN
        0x2410_dead,
        0x2410_beef,
        0x2610_0001,
        0x2610_0002,
        0x2610_0004,
        0x2610_0008,
        STOP,
    ];
    let mut c = payload(&words);
    let sink = bus::record(&mut c);
    assert_eq!(c.run(budget(100)), stopped(18));
    assert_eq!(c.observe_cpu().register(16), Some(57));
    let (id, bytes, trace) = bus::finish(&mut c, sink);
    assert!(trace.contains(&(
        1,
        at(12, 0),
        BusEvent::Write {
            offset: 0x1_0030,
            bytes: vec![0x24, 0x10, 0, 42, 0, 0, 0, 0],
        }
    )));
    // Supply either the original part or the replacement. Only the
    // matching side of the transfer can give retirement credit. Only
    // the initial four words and the final six are long enough for a
    // compiled burst. Each leaves one word for the single-step path.
    let mut changed = words;
    changed[12..14].copy_from_slice(&[0x2410_002a, 0]);
    for (plan, compiled) in [(&words, 3), (&changed, 5)] {
        let work = id
            .replay_with_functions(&bytes[..], prepare(LOAD, plan))
            .unwrap();
        assert_eq!(work.compiled, compiled, "{work:?}");
        assert_eq!(work.stepped, 5);
        assert_eq!(work.interpreted, 13 - compiled);
    }
}
