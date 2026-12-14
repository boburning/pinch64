// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;
use crate::GuestTime;

const DPC: u64 = UNCACHED_CODE + 0x0410_0000;

#[test]
fn dependent_current_read_matches_the_console_response_window() {
    // Accu64 #1531. Keep the LW at the last word of a line, with its
    // dependent XORI resident on the next. Vary both Count halves and
    // all three CPU/RCP phases without moving either instruction.
    for skip in 0..6 {
        for (op, value) in [
            (0x0000_5025, 0),    // or t2, zero, zero (dry)
            (0x8d0a_0008, 0),    // lw t2, CURRENT(t0)
            (0x8d0a_0000, 0),    // START
            (0x8d0a_0004, 0),    // END
            (0x8d0a_000c, 0x80), // STATUS
        ] {
            let mut program = [0; 18];
            program[6] = 0xbe74_0020; // Fill I, 32(s3)
            program[7] = 0xbe74_0040; // Fill I, 64(s3)
            program[13] = 0x4009_4800; // mfc0 t1, Count
            program[15] = op;
            program[16] = 0x394a_3927; // xori t2, t2, marker
            program[17] = 0x400b_4800; // mfc0 t3, Count
            let mut m = stall_probe(CACHED_CODE + 4 * skip, &program);
            m.cpu.gpr[19] = CACHED_CODE;
            m.cpu.gpr[8] = DPC;
            assert_eq!(run_probe(&mut m, 14 - skip).retired, 14 - skip);
            let start = m.cpu.time.ticks();
            assert_eq!(run_probe(&mut m, 4).retired, 4);
            let clocks = m.cpu.time.ticks() - start;
            let count = (m.cpu.gpr[11] as u32).wrapping_sub(m.cpu.gpr[9] as u32);
            assert_eq!(m.cpu.gpr[10], value ^ 0x3927);
            if op == 0x0000_5025 {
                assert_eq!((clocks, count), (4, 2));
            } else {
                assert!((13..=14).contains(&count), "{op:x} at {start}: {count}");
                if op == 0x8d0a_0008 {
                    assert!((26..=27).contains(&clocks), "{start}: {clocks}");
                }
            }
        }
    }
}

#[test]
fn short_read_window_charges_the_immediate_consumer_once() {
    // Accu64 RDO1 measured 12–13 Count for MFC0, LW, dependent OR,
    // MFC0. Contrast an OR with no dependency at the same issue phase.
    for skip in 0..6 {
        let measure = |consumer| {
            let mut program = [0; 12];
            program[6] = 0xbe74_0020; // Fill I, 32(s3)
            program[8] = 0x4008_4800; // mfc0 t0, Count
            program[9] = 0x8c89_000c; // lw t1, STATUS(a0)
            program[10] = consumer;
            program[11] = 0x400a_4800; // mfc0 t2, Count
            let mut m = stall_probe(CACHED_CODE + 4 * skip, &program);
            m.cpu.gpr[19] = CACHED_CODE;
            m.cpu.gpr[4] = DPC;
            assert_eq!(run_probe(&mut m, 12 - skip).retired, 12 - skip);
            assert_eq!(m.cpu.gpr[9], 0x80);
            let count = (m.cpu.gpr[10] as u32).wrapping_sub(m.cpu.gpr[8] as u32);
            (m.cpu.time.ticks(), count)
        };
        let (dependent, count) = measure(0x0120_4825); // or t1, t1, zero
        let (independent, _) = measure(0x0000_5825); // or t3, zero, zero
        assert!((12..=13).contains(&count), "skip {skip}: {count}");
        assert_eq!(dependent, independent + 1);
    }
}

#[test]
fn a_clock_read_is_sampled_once_across_an_event_and_restore() {
    // Back-to-back observations of a running register through a mirror.
    let mut m = stall_probe(CACHED_CODE, &[0, 0x8d09_0010, 0x8d0a_0010, 0]);
    m.cpu.gpr[8] = DPC + 0xfffe0;
    assert_eq!(run_probe(&mut m, 2).retired, 2);
    let first = m.cpu.time.ticks() - 1;
    assert_eq!(m.cpu.gpr[9], first * 2 / 3);
    let at = GuestTime::from_ticks(first + 15);
    let mut request = RunRequest {
        instruction_budget: 2,
        event_at: Some(at),
        stop_at: None,
    };
    assert_eq!(
        m.run(request),
        RunReport {
            exit: ExecutionExit::EventDue { at },
            retired: 0
        }
    );
    assert!((7..=8).contains(&pending_stall(&m)));
    let saved = crate::Snapshot::from_bytes(&m.snapshot_bytes(), &m).unwrap();
    assert_eq!(run_probe(&mut m, 1).retired, 1);
    let second = m.cpu.time.ticks() - 1;
    assert!((22..=23).contains(&(second - first)));
    assert_eq!(m.cpu.gpr[9], first * 2 / 3);
    assert_eq!(m.cpu.gpr[10], second * 2 / 3);
    let expected = m.state_digest();
    m.restore(&saved);
    request.event_at = None;
    request.instruction_budget = 1;
    assert_eq!(m.run_integer_ir(request).ir_retired, 1);
    assert_eq!(m.state_digest(), expected);
}
