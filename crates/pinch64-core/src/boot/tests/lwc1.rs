// SPDX-License-Identifier: GPL-3.0-or-later

use super::{CACHED_CODE, pending_stall, run_probe, stall_probe};
use crate::{Machine, VirtualAddress};

const LWC1: u32 = 0xc480_0000; // lwc1 f0,0(a0)
const SWC1: u32 = 0xe488_0000; // swc1 f8,0(a0)
const DATA: usize = 0x1800;

// Warm all four data lines and the Count bracket. Hold the body
// length fixed as a load moves across one NOP.
fn measure(body: &[u32], phase: u64, iterations: u64, right: f32) -> (i64, Machine) {
    let mut program = vec![
        0xbe74_0020,
        0xbe74_0040,
        0xbe74_0060,
        0xbe74_0080, // Fill I
        0x8c80_0000,
        0x8c80_0010,
        0x8c80_0020,
        0x8c80_0030,
    ];
    program.resize(16, 0);
    program.extend([0x4002_4800, 0]); // mfc0 v0,Count
    program.extend_from_slice(body);
    program.extend([
        0x24a5_ffff, // addiu a1,a1,-1
        0x14a0_0000 | (0x10000 - body.len() as u32 - 2),
        0,
        0x4003_4800, // mfc0 v1,Count
    ]);
    let mut m = stall_probe(CACHED_CODE, &program);
    m.cop0.as_mut().unwrap().status |= (1 << 29) | (1 << 26);
    assert!(!m.cop1.write_fcsr(0));
    m.cpu.gpr[4] = CACHED_CODE + DATA as u64;
    m.cpu.gpr[5] = iterations;
    m.cpu.gpr[6] = 0;
    m.cpu.gpr[19] = CACHED_CODE;
    m.cop1.write_word(8, true, right.to_bits());
    m.cop1.write_word(10, true, 1.5_f32.to_bits());
    for (i, value) in [1.5_f32, 1.25, -1.25, 1.75].into_iter().enumerate() {
        let start = DATA + 16 * i;
        m.ram[start..start + 4].copy_from_slice(&value.to_be_bytes());
    }
    assert_eq!(run_probe(&mut m, 12).retired, 12);
    assert_eq!(pending_stall(&m), 0);
    if m.cpu.time.ticks() % 2 != phase {
        assert_eq!(run_probe(&mut m, 1).retired, 1);
    }
    m.cpu.pc = VirtualAddress(CACHED_CODE + 64);
    let start = m.cpu.time.ticks();
    let n = 2 + (body.len() as u64 + 3) * iterations;
    assert_eq!(run_probe(&mut m, n).retired, n);
    assert_eq!(m.cpu.pc.0, CACHED_CODE + 4 * (program.len() as u64 - 1));
    let clocks = m.cpu.time.ticks() - start;
    assert_eq!(run_probe(&mut m, 1).retired, 1);
    let count = m.cpu.gpr[3].wrapping_sub(m.cpu.gpr[2]);
    assert!(clocks.abs_diff(2 * count) <= 1);
    (count as i64, m)
}

#[test]
fn cached_lwc1_spacing_depends_on_the_destination() {
    // Accu64 CLS1. Same line or one line per load, two or four
    // loads in eight slots. The store uses an independent FPR.
    for phase in 0..=1 {
        for step in [4, 16] {
            for (words, extra) in [
                (vec![LWC1; 2], 16),
                (vec![LWC1; 4], 48),
                (vec![LWC1, LWC1 + (2 << 16)], 0),
                ((0..4).map(|i| LWC1 + (i << 17)).collect(), 0),
                (vec![LWC1, SWC1], 0),
                (vec![SWC1, LWC1], 16),
            ] {
                let [adjacent, spaced] = [1, 2].map(|gap| {
                    let mut body = [0; 8];
                    for (i, w) in words.iter().enumerate() {
                        body[i * gap] = w + i as u32 * step;
                    }
                    let (timing, _) = measure(&body, phase, 32, 5.0);
                    timing
                });
                assert_eq!(
                    adjacent - spaced,
                    extra,
                    "{words:x?} step {step} phase {phase}"
                );
            }
        }
    }
}

#[test]
fn cached_lwc1_only_delays_arithmetic_using_the_last_value() {
    // Accu64 CLA1. Keep a preloaded source, the first loaded
    // operand, and the operand from the last load distinct.
    for phase in 0..=1 {
        let mut empty = [0; 7];
        for (i, word) in empty.iter_mut().take(4).enumerate() {
            *word = LWC1 + ((i as u32) << 17) + 16 * i as u32;
        }
        assert_eq!(measure(&empty, phase, 64, 2.5).0, 321);
        for (n, source) in [(1, 10), (1, 0), (4, 10), (4, 0), (4, 6)] {
            let last = 2 * (n - 1);
            for (op, right, base) in [
                (0, 65536.0_f32, 385),
                (0, 2.5, 385),
                (2, 65536.0, 353),
                (2, 2.5, 449),
            ] {
                let [adjacent, spaced] = [0, 1].map(|gap| {
                    let mut body = [0; 7];
                    for i in 0..n {
                        body[5 - gap - n + i] = LWC1 + ((i as u32) << 17) + 16 * i as u32;
                    }
                    body[5] = 0x4608_0300 | ((source as u32) << 11) | op;
                    body[6] = 0x24c6_0001; // addiu a2,a2,1
                    let (count, m) = measure(&body, phase, 64, right);
                    assert_eq!(m.cpu.gpr[6], 64);
                    let left = if source == 6 { 1.75_f32 } else { 1.5 };
                    let result = if op == 2 { left * right } else { left + right };
                    assert_eq!(m.cop1.read_word(12, true), result.to_bits());
                    count
                });
                assert_eq!(spaced, base);
                assert_eq!(adjacent - spaced, if source == last { 32 } else { 0 });
            }
        }
    }
}

#[test]
fn cached_lwc1_to_mfc1_matches_the_resident_triple_spacing() {
    // Keep all three edges of DTI1 on resident lines. Move one
    // NOP across each pair without changing the loop period.
    for phase in 0..=1 {
        for (mask, delta) in [(0, 0), (1, 0), (2, -16), (4, -16), (7, -32)] {
            let mut body = [0u32; 16];
            body[0] = 0x8c88_0000; // lw t0,0(a0)
            body[1 + (mask & 1)] = 0xac84_0030;
            body[2 + (mask & 1) + ((mask >> 1) & 1)] = 0x8c8b_0030;
            body[7] = LWC1 + 16;
            body[11] = 0x440d_0000; // mfc1 t5,f0
            body[14 - (mask >> 2)] = LWC1 + (2 << 16) + 32;
            body[15] = 0x440e_1000; // mfc1 t6,f2
            let (count, m) = measure(&body, phase, 32, 2.5);
            assert_eq!(m.cpu.gpr[11], CACHED_CODE + DATA as u64);
            assert_eq!(m.cpu.gpr[13], 0x3fa0_0000);
            assert_eq!(m.cpu.gpr[14], 0xffff_ffff_bfa0_0000);
            // Our two-clock opening is one Count shorter than DTI1.
            assert_eq!(count, 338 - 1 + delta, "spacing mask {mask}");
        }
    }
}

#[test]
fn cached_lwc1_in_a_slot_delays_the_resumed_move_through_restore() {
    use crate::{ExecutionExit, GuestTime, RunRequest, Snapshot};
    let probe = |resume, base| {
        let mut m = stall_probe(CACHED_CODE, &[0, 0x1000_0002, LWC1, 0x4406_0000, resume]);
        m.cop0.as_mut().unwrap().status |= 1 << 29;
        m.cpu.gpr[4] = base + DATA as u64;
        m.ram[DATA..DATA + 4].copy_from_slice(&0x89ab_cdef_u32.to_be_bytes());
        assert_eq!(run_probe(&mut m, 3).retired, 3);
        assert_eq!(m.cpu.pc, VirtualAddress(CACHED_CODE + 16));
        assert_eq!(m.cop1.read_word(0, true), 0x89ab_cdef);
        m
    };
    // The skipped MFC1 f0 must not cause a wait. Ignore a match
    // on the GPR or fd, double precision and other operations.
    let miss = pending_stall(&probe(0, CACHED_CODE));
    assert!(miss > 0);
    for next in [
        0x4400_1000, // mfc1 zero,f2
        0x4406_0001, // malformed
        0x4604_1000, // add.s f0,f2,f4
        0x4624_0100, // add.d f4,f0,f4
        0x4604_0101, // sub.s f4,f0,f4
        0xd480_0000, // ldc1 f0,0(a0)
    ] {
        assert_eq!(pending_stall(&probe(next, CACHED_CODE)), miss, "{next:#x}");
    }
    for next in [0x4600_0000, 0x4600_1002, 0x4604_0002, LWC1] {
        assert_eq!(
            pending_stall(&probe(next, CACHED_CODE)),
            miss + 1,
            "{next:#x}"
        );
    }
    let read = 0x4406_0000;
    let uncached = super::UNCACHED_CODE;
    assert_eq!(
        pending_stall(&probe(read, uncached)),
        pending_stall(&probe(0, uncached))
    );
    let mut m = probe(read, CACHED_CODE);
    assert_eq!(pending_stall(&m), miss + 1);
    let at = GuestTime::from_ticks(m.cpu.time.ticks() + u64::from(miss));
    let mut request = RunRequest {
        instruction_budget: 1,
        event_at: Some(at),
        stop_at: None,
    };
    let report = m.run(request);
    assert_eq!(report.exit, ExecutionExit::EventDue { at });
    assert_eq!(report.retired, 0);
    assert_eq!(pending_stall(&m), 1);
    let saved = Snapshot::from_bytes(&m.snapshot_bytes(), &m).unwrap();
    request.event_at = None;
    assert_eq!(m.run(request).retired, 1);
    assert_eq!(m.cpu.time.ticks(), at.ticks() + 2);
    assert_eq!(m.cpu.gpr[6], 0xffff_ffff_89ab_cdef);
    let finished = m.state_digest();
    m.restore_owned(saved);
    assert_eq!(m.run_integer_ir(request).ir_retired, 1);
    assert_eq!(m.state_digest(), finished);
}
