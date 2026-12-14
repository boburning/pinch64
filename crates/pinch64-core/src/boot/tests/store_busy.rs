// SPDX-License-Identifier: GPL-3.0-or-later

use super::{CACHED_CODE, pending_stall, run_probe, stall_probe};
use crate::{ExecutionExit, GuestTime, RunRequest, Snapshot, VirtualAddress};

#[test]
fn warm_store_pairs_match_the_adjacent_and_spaced_console_windows() {
    // Accu64 46be29eb #1488, #1490. Warm 64 four-op groups in the
    // instruction cache, including the opening and closing Count reads.
    let measure = |first, second, spaced| {
        let mut p: Vec<_> = (0..33).map(|n| 0xbe74_0100 + 32 * n).collect(); // Fill I via s3
        p.resize(64, 0);
        p.extend([0x8d00_0000, 0x8d00_0020, 0, 0, 0x4002_4800]); // warm both data lines
        let group = if spaced {
            [first, 0, second, 0]
        } else {
            [first, second, 0, 0]
        };
        for _ in 0..64 {
            p.extend(group);
        }
        p.push(0x4003_4800);
        let mut m = stall_probe(CACHED_CODE, &p);
        m.cpu.gpr[19] = CACHED_CODE;
        m.cpu.gpr[8] = CACHED_CODE + 0x27480;
        m.cpu.gpr[9] = 23;
        m.ram[0x274a3] = 42;
        assert_eq!(run_probe(&mut m, p.len() as u64).retired, p.len() as u64);
        m.cpu.gpr[3].wrapping_sub(m.cpu.gpr[2])
    };
    let sw = 0xad09_0000;
    let load = 0x8d0a_0020;
    for (first, second, extra) in [
        (sw, 0x8d0a_0000, true),          // same word
        (sw, 0x8d0a_0004, true),          // same line
        (sw, load, true),                 // distinct lines
        (sw, 0xad09_0020, true),          // two stores
        (0xa109_0003, 0x8d0a_0000, true), // SB to LW
        (load, sw, false),                // independent LW to SW
        (load, 0xad0a_0000, true),        // existing load-use delay
        (load, 0x8d0b_0000, false),       // independent loads
    ] {
        let adjacent = measure(first, second, false);
        let spaced = measure(first, second, true);
        assert!((128..=129).contains(&spaced));
        let expected = if extra { 160..=161 } else { 128..=129 };
        assert!(
            expected.contains(&adjacent),
            "{first:x} {second:x} {adjacent} vs {spaced}"
        );
    }
}

#[test]
fn store_looks_only_at_a_resident_successor_with_a_cached_data_access() {
    let data = CACHED_CODE + 0x1000;
    for (word, base, watch, busy) in [
        (0x8d60_0004, data, 0, 1),               // LW zero
        (0x8d60_0004, data + 0x2000_0000, 0, 0), // KSEG1
        (0x8d60_0004, data, 0x1002, 0),          // watched read
        (0x8d60_0001, data, 0, 0),               // unaligned LW
        (0x896a_0001, data, 0, 1),               // LWL
        (0xe16a_0000, data, 0, 0),               // SC without a link
        (0x8d60_0000, 0x0040_0000, 0, 0),        // unmapped
    ] {
        // Warm the other doubleword, outside the read watch.
        let mut m = stall_probe(CACHED_CODE, &[0x8d00_0008, 0, 0xad09_0000, word]);
        m.cpu.gpr[8] = data;
        m.cpu.gpr[11] = base;
        m.cop0.as_mut().unwrap().watch_lo = watch;
        assert_eq!(run_probe(&mut m, 3).retired, 3);
        assert_eq!(pending_stall(&m), busy, "{word:x} {base:x} {watch:x}");
        assert_eq!(m.cpu.pc, VirtualAddress(CACHED_CODE + 12));
    }

    // A look at the successor cannot bring in its instruction line.
    let mut m = stall_probe(
        CACHED_CODE,
        &[0x8d00_0000, 0, 0, 0, 0, 0, 0, 0xad09_0000, 0x8d0a_0000],
    );
    m.cpu.gpr[8] = data;
    assert_eq!(run_probe(&mut m, 8).retired, 8);
    assert_eq!(pending_stall(&m), 0);
    assert_eq!(run_probe(&mut m, 1).retired, 1);
    assert_eq!(pending_stall(&m), 48); // fetch miss
}

#[test]
fn conditional_store_uses_its_result_for_the_successor_address() {
    for (producer, load, result, busy) in [
        (0xc109_0000, 0x8d0a_0000, 1, 1), // LL, SC, then LW using t0
        (0xc109_0000, 0x8d2a_0000, 1, 0), // success makes t1 unaligned
        (0x8d09_0000, 0x8d0a_0000, 0, 0), // failed SC writes no bytes
    ] {
        let mut m = stall_probe(CACHED_CODE, &[producer, 0, 0xe109_0000, load]);
        m.cpu.gpr[8] = CACHED_CODE + 0x1000;
        m.ram[0x1000..0x1004].copy_from_slice(&0x8000_2000u32.to_be_bytes());
        assert_eq!(run_probe(&mut m, 3).retired, 3);
        assert_eq!(m.cpu.gpr[9], result);
        assert_eq!(pending_stall(&m), busy);
    }
}

#[test]
fn store_slot_waits_after_allocation_before_the_branch_target_can_load() {
    let mut m = stall_probe(
        CACHED_CODE,
        &[
            0,
            0x1000_0002, // beq zero, zero, target
            0xa109_0003, // sb t1, 3(t0)
            0,
            0x8d0a_0000, // target: lw t2, 0(t0)
        ],
    );
    m.cpu.gpr[8] = CACHED_CODE + 0x1000;
    m.cpu.gpr[9] = 23;
    assert_eq!(run_probe(&mut m, 3).retired, 3);
    assert_eq!(m.cpu.pc, VirtualAddress(CACHED_CODE + 16));
    let at = GuestTime::from_ticks(m.cpu.time.ticks() + 45); // isolated store allocation
    let request = RunRequest {
        instruction_budget: 1,
        event_at: Some(at),
        stop_at: None,
    };
    let stop = m.run(request);
    assert_eq!(stop.exit, ExecutionExit::EventDue { at });
    assert_eq!(stop.retired, 0);
    assert_eq!(pending_stall(&m), 1);
    assert_eq!(m.cpu.gpr[10], 0);
    let saved = Snapshot::from_bytes(&m.snapshot_bytes(), &m).unwrap();
    assert_eq!(run_probe(&mut m, 1).retired, 1);
    assert_eq!(m.cpu.time.ticks(), at.ticks() + 2);
    assert_eq!(m.cpu.gpr[10], 23);
    let expected = m.state_digest();
    m.restore_owned(saved);
    assert_eq!(
        m.run_integer_ir(RunRequest {
            event_at: None,
            ..request
        })
        .ir_retired,
        1
    );
    assert_eq!(m.state_digest(), expected);
}
