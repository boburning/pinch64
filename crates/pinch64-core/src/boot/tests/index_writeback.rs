// SPDX-License-Identifier: GPL-3.0-or-later

use super::{CACHED_CODE, UNCACHED_CODE, pending_stall, run_probe, stall_probe};
use crate::{ExecutionExit, GuestTime, RunRequest, Snapshot};

fn burst(dirty: u32, gap: usize) -> [u64; 2] {
    // Warm the same 16 indices. Keep the final CACHE at the same PC
    // across spacings. Use a different tag for the indexed operand.
    let mut code = Vec::new();
    for i in 0..16 {
        let word = if i < 16 - dirty {
            0x8d00_0000 // LW zero, offset(t0)
        } else {
            0xad0a_0000 // SW t2, offset(t0)
        };
        code.push(word | (16 * i));
    }
    for offset in (0x200..0x620).step_by(32) {
        code.push(0xbd74_0000 | offset); // Fill I via t3
    }
    let start = 0x200 / 4 + (16 - gap) * 15;
    code.resize(start, 0);
    // Dirty setup can shift the half-Count. Pair identical phases
    // by skipping one NOP after all the timed lines are warm.
    code[start - 3] = 0x1580_0002; // BNEZ t4, opening Count
    code.extend([0x400e_4800, 0, 0]); // MFC0 t6, Count
    for i in 0..16 {
        if i != 0 {
            code.resize(code.len() + gap, 0);
        }
        code.push(0xbd21_0000 | (16 * i)); // Index Writeback Invalidate D
    }
    code.push(0x400f_4800); // MFC0 t7, Count
    let mut samples = [None; 2];
    for skip in [0, 1] {
        let mut m = stall_probe(CACHED_CODE, &code);
        m.cpu.gpr[8..13].copy_from_slice(&[
            CACHED_CODE + 0x4000,
            UNCACHED_CODE + 0x6000,
            0x1234_5678,
            CACHED_CODE,
            skip,
        ]);
        let setup = start as u64 - skip;
        assert_eq!(run_probe(&mut m, setup).retired, setup);
        let phase = (m.cpu.time.ticks() & 1) as usize;
        let timed = (code.len() - start) as u64;
        assert_eq!(run_probe(&mut m, timed).retired, timed);
        for i in 0..16 {
            let at = 0x4000 + 16 * i;
            let expected: u32 = if i < 16 - dirty as usize {
                0
            } else {
                0x1234_5678
            };
            assert_eq!(&m.ram[at..at + 4], &expected.to_be_bytes());
        }
        samples[phase] = Some(m.cpu.gpr[15].wrapping_sub(m.cpu.gpr[14]));
    }
    samples.map(Option::unwrap)
}

#[test]
fn trailing_dirty_indices_follow_blank_window_spacing() {
    // Accu64 #1361 v4. Dirty minus clean issue time in Count.
    for (gap, four, sixteen) in [
        (0, 9..=11, 93..=95),
        (4, 7..=9, 63..=65),
        (8, 7..=9, 34..=35),
        (16, 7..=9, 31..=33),
    ] {
        let clean = burst(0, gap);
        let three = if gap == 8 { 5..=6 } else { 5..=7 };
        for (lines, delta) in [(1, 1..=3), (3, three), (4, four), (16, sixteen)] {
            for (dirty, blank) in burst(lines, gap).into_iter().zip(clean) {
                let measured = dirty - blank;
                assert!(
                    delta.contains(&measured),
                    "{gap} NOPs, {lines} dirty, +{measured}"
                );
            }
        }
    }
}

#[test]
fn a_burst_resumes_between_admissions_without_republishing_the_victim() {
    let mut m = stall_probe(
        CACHED_CODE,
        &[
            0xbd74_0020, // Fill I via t3
            0xad09_0000, // SW t1, offset(t0)
            0xad09_0010,
            0xad09_0020,
            0xad09_0030,
            0xad09_0040,
            0,
            0,
            0xbd01_0000, // Index Writeback Invalidate D
            0xbd01_0010,
            0xbd01_0020,
            0xbd01_0030,
            0xbd01_0040,
            0,
        ],
    );
    m.cpu.gpr[8] = CACHED_CODE + 0x4000;
    m.cpu.gpr[9] = 0x49;
    m.cpu.gpr[11] = CACHED_CODE;
    assert_eq!(run_probe(&mut m, 8).retired, 8);
    let start = m.cpu.time.ticks();
    assert_eq!(run_probe(&mut m, 4).retired, 4);
    assert_eq!(m.ram[0x4033], 0x49);
    m.ram[0x4033] = 0x7c;
    // Four clean instructions plus the middle of the blank 9–11
    // Count contrast put the next issue at start + 48 clocks.
    let cut = |offset| RunRequest {
        instruction_budget: 2,
        stop_at: None,
        event_at: Some(GuestTime::from_ticks(start + offset)),
    };
    let after = cut(49);
    assert_eq!(m.run(cut(37)).retired, 0);
    assert_eq!(pending_stall(&m), 11);
    let saved = Snapshot::from_bytes(&m.snapshot_bytes(), &m).unwrap();
    let before = m.state_digest();
    m.index_writeback = Default::default();
    assert_ne!(m.state_digest(), before);
    m.restore(&saved);
    assert_eq!(m.state_digest(), before);
    for offset in [47, 48] {
        let stop = m.run(cut(offset));
        assert_eq!(stop.retired, 0);
        assert_eq!(
            stop.exit,
            ExecutionExit::EventDue {
                at: cut(offset).event_at.unwrap()
            }
        );
        assert_eq!(m.ram[0x4043], 0);
    }
    let report = m.run(after);
    assert_eq!(report.retired, 1);
    assert_eq!((m.ram[0x4033], m.ram[0x4043]), (0x7c, 0x49));
    // The uninterrupted fifth-to-sixth interval is 21 clocks.
    assert_eq!(pending_stall(&m), 20);
    let expected = m.state_digest();
    let peak = Snapshot::from_bytes(&m.snapshot_bytes(), &m).unwrap();
    m.restore_owned(saved);
    assert_eq!(m.run_integer_ir(after).run, report);
    assert_eq!(m.state_digest(), expected);
    m.restore_owned(peak);
    assert_eq!(run_probe(&mut m, 1).retired, 1);
    assert_eq!(m.cpu.time.ticks(), start + 70);
}

#[test]
fn an_unanswered_or_untimed_writeback_leaves_no_service() {
    for (backing, timed) in [(0x50_0000, true), (0x10_0000, false)] {
        let mut m = stall_probe(CACHED_CODE, &[0xad09_0000, 0, 0xbd01_0000]);
        m.cpu.gpr[8] = CACHED_CODE + backing;
        m.cpu.gpr[9] = 0x61;
        if !timed {
            super::without_memory_stalls(&mut m);
        }
        assert_eq!(run_probe(&mut m, 3).retired, 3);
        assert_eq!(m.index_writeback.remaining(m.cpu.time.ticks()), 0);
        if timed {
            assert_eq!(pending_stall(&m), 10);
            assert_eq!(m.ram[0x10_0003], 0);
        } else {
            assert_eq!(m.cpu.time.ticks(), 3);
            assert_eq!(m.ram[0x10_0003], 0x61);
        }
    }
}

#[test]
fn snapshots_reject_impossible_index_service() {
    let mut m = stall_probe(CACHED_CODE, &[0]);
    let at = m.cpu.time.ticks();
    // Above the issue bound with no stalls, above the retirement
    // bound even with stalls, and service on an untimed machine.
    for (clocks, pending) in [(37, Some(0)), (57, Some(50)), (1, None)] {
        if let Some(pending) = pending {
            m.cpu_stall.as_mut().unwrap().pending = pending;
        } else {
            super::without_memory_stalls(&mut m);
        }
        m.index_writeback = crate::cpu_stall::IndexWriteback::restore(at, clocks);
        assert_eq!(
            Snapshot::from_bytes(&m.snapshot_bytes(), &m).err(),
            Some(crate::SnapshotError::InvalidState)
        );
    }
}
