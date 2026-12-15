// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;
use crate::GuestTime;

const MI: u64 = UNCACHED_CODE + 0x0430_0000;
const VI: u64 = UNCACHED_CODE + 0x0440_0000;
const AI: u64 = UNCACHED_CODE + 0x0450_0000;

/// Count from MFC0 through a dependent ADDU of two slots, at each of the
/// six CPU/Count phases, as in Accu64 #1400. A slot is an ALU copy or an
/// LW of `offset` from `base`.
fn bracket(base: u64, offset: u32, reads: [bool; 2]) -> Vec<(u32, [u64; 2])> {
    (0..6)
        .map(|skip| {
            let mut program = [0; 18];
            program[6] = 0xbe74_0020; // Fill I, 32(s3)
            program[7] = 0xbe74_0040; // Fill I, 64(s3)
            program[13] = 0x4009_4800; // mfc0 t1, Count
            program[14] = if reads[0] {
                0x8d0a_0000 | offset
            } else {
                0x0000_5025
            }; // t2
            program[15] = if reads[1] {
                0x8d0d_0000 | offset
            } else {
                0x0000_6825
            }; // t5
            program[16] = 0x014d_7021; // addu t6, t2, t5
            program[17] = 0x400c_4800; // mfc0 t4, Count
            let mut m = stall_probe(CACHED_CODE + 4 * skip, &program);
            m.cpu.gpr[19] = CACHED_CODE;
            m.cpu.gpr[8] = base;
            assert_eq!(run_probe(&mut m, 14 - skip).retired, 14 - skip);
            assert_eq!(run_probe(&mut m, 4).retired, 4);
            let count = (m.cpu.gpr[12] as u32).wrapping_sub(m.cpu.gpr[9] as u32);
            (count, [m.cpu.gpr[10], m.cpu.gpr[13]])
        })
        .collect()
}

/// Read-minus-ALU Count contrasts for one read in the second slot and
/// for two reads, paired by phase.
fn contrasts(base: u64, offset: u32) -> Vec<(u32, u32)> {
    let alu = bracket(base, offset, [false, false]);
    let one = bracket(base, offset, [false, true]);
    let two = bracket(base, offset, [true, true]);
    (0..6)
        .map(|phase| {
            assert_eq!(alu[phase].1, [0, 0]);
            assert_eq!(one[phase].1[1], two[phase].1[1], "both reads see one value");
            (one[phase].0 - alu[phase].0, two[phase].0 - alu[phase].0)
        })
        .collect()
}

#[test]
fn vi_and_ai_reads_match_the_console_read_minus_alu_contrasts() {
    // Accu64 #1400: one VI_CURRENT or VI_WIDTH read adds 10–12 Count
    // and two add 21–22 with scanout off. #1401: one AI_LEN or AI_STATUS
    // read adds 10–11 (one outlier 13) with the interface idle.
    for (base, offset) in [(VI, 0x10), (VI, 0x08), (VI, 0x48), (AI, 0x04), (AI, 0x0c)] {
        for (phase, (one, two)) in contrasts(base, offset).into_iter().enumerate() {
            assert!(
                (10..=12).contains(&one),
                "{base:x}+{offset:x} {phase}: {one}"
            );
            assert!(
                (21..=22).contains(&two),
                "{base:x}+{offset:x} {phase}: {two}"
            );
        }
    }
}

#[test]
fn mi_reads_match_the_console_read_minus_alu_contrasts() {
    // Accu64 #1400: one MI_VERSION read adds 5–6 Count and two add 11–12.
    // The other MI registers share that port by inference.
    for offset in [0x04, 0x00, 0x08, 0x0c, 0x24] {
        for (phase, (one, two)) in contrasts(MI, offset).into_iter().enumerate() {
            assert!((5..=6).contains(&one), "{offset:x} {phase}: {one}");
            assert!((11..=12).contains(&two), "{offset:x} {phase}: {two}");
        }
    }
    assert!(
        bracket(MI, 0x04, [true, true])
            .iter()
            .all(|(_, values)| *values == [0x0202_0102; 2])
    );
}

#[test]
fn a_vi_current_read_is_sampled_once_across_an_event_and_restore() {
    // Two back-to-back reads through a mirror, with an event during the
    // second read's service. The restored integer IR run must finish it.
    let mut m = stall_probe(CACHED_CODE, &[0, 0x8d09_0050, 0x8d0a_0050, 0]);
    m.cpu.gpr[8] = VI;
    assert_eq!(run_probe(&mut m, 2).retired, 2);
    let at = GuestTime::from_ticks(m.cpu.time.ticks() + 12);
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
    assert!((9..=10).contains(&pending_stall(&m)));
    let saved = crate::Snapshot::from_bytes(&m.snapshot_bytes(), &m).unwrap();
    assert_eq!(run_probe(&mut m, 1).retired, 1);
    let expected = m.state_digest();
    m.restore(&saved);
    request.event_at = None;
    request.instruction_budget = 1;
    assert_eq!(m.run_integer_ir(request).ir_retired, 1);
    assert_eq!(m.state_digest(), expected);
}
