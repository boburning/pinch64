// SPDX-License-Identifier: GPL-3.0-or-later

//! Cross-check the private observer against the guest and an unobserved
//! run of the same generated functions.

use super::super::{CODE, CartridgeCpu, GUEST, boot, prepare, until};
use super::{
    B, C, LOAD, STOP, VECTOR, advance, at, budget, build, bus, guest, interrupt, payload, share,
    stopped,
};
use pinch64_hybrid_machine::{
    ExecutionExit, FallbackCounts, MAX_FALLBACK_PAIRS, SoftwareException,
};
use std::collections::BTreeMap;

const C_WORD: FallbackCounts = FallbackCounts {
    interpreted: 1,
    stepped_inside: 0,
    stepped_outside: 0,
};
const INSIDE: FallbackCounts = FallbackCounts {
    interpreted: 0,
    stepped_inside: 1,
    stepped_outside: 0,
};
const OUTSIDE: FallbackCounts = FallbackCounts {
    interpreted: 0,
    stepped_inside: 0,
    stepped_outside: 1,
};

#[test]
fn capture_preserves_generated_calls_and_the_ordered_bus() {
    for (replace, include_b) in [(false, false), (true, false), (false, true)] {
        let words = guest(25, replace);
        let code = if include_b {
            prepare(LOAD, &words)
        } else {
            build(&words)
        };
        let mut control = payload(&words);
        let mut c = payload(&words);
        control.set_cpu_functions(Some(code.clone()));
        assert!(c.start_fallback_record(code.clone(), 64));
        let logs = [bus::record(&mut control), bus::record(&mut c)];
        for machine in [&mut control, &mut c] {
            assert_eq!(machine.run(budget(100)), interrupt(36));
            assert_eq!(machine.run(budget(100)), stopped(18));
            assert_eq!(machine.position(), at(54, 0));
        }
        let paths = if replace {
            [31, 15, 4, 4]
        } else if include_b {
            [45, 1, 5, 3]
        } else {
            [35, 11, 4, 4]
        };
        share(&c, paths);
        assert_eq!(c.cpu_share(), control.cpu_share());
        assert_eq!(c.stats(), control.stats());
        assert_eq!(c.state_digest(), control.state_digest());
        assert!(c.snapshot_bytes().unwrap() == control.snapshot_bytes().unwrap());
        let [plain, recorded] = logs;
        let (id, bytes, _) = bus::finish(&mut c, recorded);
        let (other, unobserved, _) = bus::finish(&mut control, plain);
        assert_eq!(other, id);
        assert!(bytes == unobserved);
        id.replay_with_functions(&bytes[..], code).unwrap();

        let got = c.finish_fallback_record().unwrap();
        // The handler is installed in RAM. A's delay-slot MMIO store and
        // its MTC0s, but for the one that enables interrupts, are the only
        // slow words in the caller.
        let mut expected = BTreeMap::from([
            ((VECTOR as u32, 0x4080_5800), OUTSIDE),
            ((VECTOR as u32 + 4, 0xad09_000c), OUTSIDE),
            ((VECTOR as u32 + 8, 0x2694_0001), C_WORD),
            ((VECTOR as u32 + 12, 0x4200_0018), OUTSIDE),
        ]);
        let key = |i: usize| (LOAD + 4 * i as u32, words[i]);
        for i in [0, 21, 25, 26] {
            expected.insert(key(i), INSIDE);
        }
        if include_b {
            // Only the MI read still needs a reference step.
            expected.insert(key(B + 3), INSIDE);
        } else {
            for i in B..B + 11 {
                expected.insert(key(i), if i == B + 3 { OUTSIDE } else { C_WORD });
            }
        }
        if replace {
            expected.insert((LOAD + 4 * C as u32, 0x2631_0003), C_WORD);
            for i in C + 1..C + 4 {
                expected.insert(key(i), C_WORD);
            }
        }
        assert_eq!(got.words, expected);
        assert_eq!(got.dropped, FallbackCounts::default());
        assert_eq!(got.unrepresentable, FallbackCounts::default());
        assert_eq!(got.unknown, FallbackCounts::default());
        assert_eq!((got.idle_ticks, got.idle_budget), (0, 0));
        assert!(c.finish_fallback_record().is_none());
    }
}

#[test]
fn a_pending_reference_slot_before_takeover_is_outside_the_record() {
    let mut m = boot(GUEST);
    assert_eq!(m.run(until(CODE + 24)).exit, ExecutionExit::ReachedPc);
    let mut c = CartridgeCpu::request(m).unwrap();
    // The pending MFC0 retires on the exact CPU in the same request.
    assert!(c.start_fallback_record(prepare(LOAD, &GUEST[..7]), 8));
    assert_eq!(c.run(budget(20)), stopped(3));
    assert_eq!(c.observe_cpu().register(18), Some(0x0b22));
    share(&c, [0, 2, 0, 0]);
    let got = c.finish_fallback_record().unwrap();
    assert_eq!(
        got.words,
        BTreeMap::from([
            ((LOAD + 32, GUEST[8]), C_WORD),
            ((LOAD + 36, GUEST[9]), C_WORD),
        ])
    );
}

#[test]
fn a_store_counts_its_own_old_word_then_the_replacement() {
    for watch in [false, true] {
        let words = [
            0x3c08_a001, // t0 = uncached alias
            0x3c09_2410,
            0x3529_002a, // t1 = ADDIU s0, zero, 42
            0x3c0a_0490,
            0x354a_0001,
            // An unrelated WatchLo forces reference steps.
            if watch { 0x408a_9000 } else { 0x4080_9000 },
            0x2411_0000,
            0xad09_001c, // SW t1, 28(t0) replaces this instruction
            0x1220_fffe, // BEQ s1, zero, store
            0x2631_0001,
            STOP,
        ];
        let mut c = payload(&words);
        let code = prepare(LOAD, if watch { &words } else { &words[..7] });
        assert!(c.start_fallback_record(code, 32));
        assert_eq!(c.run(budget(100)), stopped(13));
        assert_eq!(&c.observe_cpu().registers()[16..=17], &[42, 2]);
        let got = c.finish_fallback_record().unwrap();
        let counts = |word| got.words[&(LOAD + 28, word)];
        assert_eq!(counts(0xad09_001c), if watch { INSIDE } else { C_WORD });
        assert_eq!(counts(0x2410_002a), if watch { OUTSIDE } else { C_WORD });
    }
}

#[test]
fn a_full_table_keeps_counting_known_words_and_reports_each_drop() {
    let words = [
        0x2410_0000,
        0x2411_0003, // s0 = 0, s1 = 3
        0x2610_0001,
        0x1611_fffe,
        0, // increment, BNE and slot, three times
        0x4012_7800,
        STOP, // PRId, refusal
    ];
    let mut c = payload(&words);
    let code = prepare(LOAD, &words[..2]);
    assert!(!c.start_fallback_record(code.clone(), 0));
    assert!(!c.start_fallback_record(code.clone(), MAX_FALLBACK_PAIRS + 1));
    assert!(c.start_fallback_record(code.clone(), 1));
    assert!(!c.start_fallback_record(code.clone(), 8));
    assert!(c.finish_fallback_record().is_none()); // before takeover
    assert_eq!(c.run(budget(100)), stopped(12));
    assert_eq!(c.position(), at(12, 0));
    share(&c, [2, 9, 0, 1]);
    assert!(!c.start_fallback_record(code, 8));
    assert_eq!(c.run(budget(1)), stopped(0));
    let record = c.finish_fallback_record().unwrap();
    assert_eq!(
        record.words,
        BTreeMap::from([(
            (LOAD + 8, words[2]),
            FallbackCounts {
                interpreted: 3,
                ..Default::default()
            }
        )])
    );
    assert_eq!(
        record.dropped,
        FallbackCounts {
            interpreted: 6,
            stepped_outside: 1,
            ..Default::default()
        }
    );
}

#[test]
fn annulled_slots_and_faults_add_no_fallback_words() {
    let words = [
        0x5400_0002, // BNEL zero, zero
        0x2410_0001, // annulled
        0x0c00_4005, // JAL entry + 20
        0x2410_002a, // slot over budget
        STOP,
        0x0000_000c, // syscall
    ];
    let mut c = payload(&words);
    assert!(c.start_fallback_record(prepare(LOAD + 16, &words[4..]), 8));
    assert_eq!(c.run(budget(2)).retired, 3);
    assert_eq!(
        c.run(budget(10)).exit,
        ExecutionExit::SoftwareExceptionDelivered {
            exception: SoftwareException::Syscall
        }
    );
    assert_eq!(c.position(), at(3, 1));
    assert_eq!(c.observe_cpu().register(16), Some(42));
    let record = c.finish_fallback_record().unwrap();
    assert_eq!(
        record.words,
        [0, 2, 3]
            .into_iter()
            .map(|i| ((LOAD + i as u32 * 4, words[i]), C_WORD))
            .collect()
    );
}

#[test]
fn recording_belongs_to_one_installation_and_is_never_restored() {
    let words = [0x2410_0001, 0x2610_0001, STOP];
    let code = prepare(LOAD, &words[..1]);
    let mut c = payload(&words);
    let initial = c.snapshot_bytes().unwrap();
    assert!(c.start_fallback_record(code.clone(), 10));
    advance(&mut c, 1);
    let saved = c.snapshot_bytes().unwrap();
    assert!(c.restore(b"bad").is_err());
    assert!(c.reset(boot(&[STOP])).is_err());
    assert_eq!(c.run(budget(20)), stopped(1));
    let kept = c.finish_fallback_record().unwrap();
    assert_eq!(kept.words, BTreeMap::from([((LOAD + 4, words[1]), C_WORD)]));
    c.restore(&initial).unwrap();
    assert!(c.start_fallback_record(code.clone(), 10));
    c.set_cpu_functions(Some(code.clone()));
    assert_eq!(c.run(budget(20)), stopped(2));
    assert!(c.finish_fallback_record().is_none());
    c.restore(&initial).unwrap();
    assert!(c.start_fallback_record(code.clone(), 10));
    assert_eq!(c.run(budget(20)), stopped(2));
    c.restore(&initial).unwrap();
    assert!(c.start_fallback_record(code.clone(), 10));
    advance(&mut c, 1);
    let empty = c.finish_fallback_record().unwrap();
    assert!(empty.words.is_empty());
    assert_eq!(empty.dropped, FallbackCounts::default());
    c.restore(&initial).unwrap();
    assert!(c.start_fallback_record(code.clone(), 10));
    c.restore(&saved).unwrap();
    assert!(!c.start_fallback_record(code.clone(), 10));
    assert_eq!(c.run(budget(20)), stopped(1));
    assert!(c.finish_fallback_record().is_none());
    c.restore(&initial).unwrap();
    assert!(c.start_fallback_record(code.clone(), 10));
    c.reset(boot(&words)).unwrap();
    assert!(c.start_fallback_record(code, 10));
    // From reset, takeover starts in the IPL3 loader before the ELF entry.
    const LOADER: u64 = 0xffff_ffff_803f_f880;
    assert_eq!(c.run(until(LOADER)).exit, ExecutionExit::ReachedPc);
    assert!(c.finish_fallback_record().is_none());
    let first = c
        .observe_word(pinch64_hybrid_machine::PhysicalAddress(0x3f_f880))
        .unwrap();
    advance(&mut c, 1);
    share(&c, [0, 1, 0, 0]);
    let fresh = c.finish_fallback_record().unwrap();
    assert_eq!(
        fresh.words,
        BTreeMap::from([((LOADER as u32, first), C_WORD)])
    );
}

/// A burst beside an idle RSP and RDP is longer than any other.
#[test]
fn an_idle_slice_of_interpreted_words_is_kept_whole() {
    let words = [
        0x2410_2000, // s0 = 8192
        0x2610_ffff,
        0x1600_fffe, // BNE s0, zero, back by one
        0x2631_0001, // s1 += 1
        STOP,
    ];
    let mut c = payload(&words);
    assert!(c.start_fallback_record(prepare(LOAD, &words[..1]), 8));
    assert_eq!(c.run(budget(100_000)), stopped(1 + 3 * 8192));
    let got = c.finish_fallback_record().unwrap();
    assert_eq!(got.dropped, FallbackCounts::default());
    for i in 1..4 {
        let counts = got.words[&(LOAD + 4 * i, words[i as usize])];
        assert_eq!(counts.interpreted + counts.stepped_inside, 8192);
    }
}
