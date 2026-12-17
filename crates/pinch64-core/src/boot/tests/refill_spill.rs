// SPDX-License-Identifier: GPL-3.0-or-later

use super::{CACHED_CODE, pending_stall, run_probe, stall_probe};
use crate::{ExecutionExit, GuestTime, Machine, RunRequest, Snapshot, VirtualAddress};

// Accu64 IRB1. The first LW supplies the bases of the other two
// loads. Only that first line or only the last line is cold.
const N: usize = 32;
const DEMAND: usize = 0x1b_c1c0;
const SPILL: usize = 0x1a_ba00;
const LW: u32 = 0x8c88_0000; // lw t0,0(a0)
const SW: u32 = 0xafa4_0000; // sw a0,0(sp)

#[derive(Clone, Copy)]
enum CopyBase {
    Register,
    Spill,
    Spaced,
}

fn count(copy: CopyBase, phase: u64, gap: u32, offset: u32, cold: u32) -> i64 {
    // Warm the instruction lines containing both stamps and the loop.
    // For a cold demand, prime a clean alias 8 KiB away.
    let mut code: Vec<u32> = (0..8).map(|i| 0xbe74_01e0 + i * 32).collect();
    for n in 0..N as u32 {
        for line in 0..3 {
            let alias = if cold & (1 << line) == 0 { 0 } else { 0x2000 };
            code.push(0x8e20_0000 + n * 80 + line * 16 + alias);
        }
    }
    code.push(0xafa0_0000); // SW zero,0(sp), leave a dirty resident line
    code.resize(132, 0);
    code.push(0x4002_4800);
    code.resize(144, 0);
    let mut body = [0; 26];
    body[0] = LW + offset;
    let r = match copy {
        CopyBase::Register => {
            body[1] = 0x0080_5825; // or t3,a0,zero
            gap + 1 // match the SW to LW interlock on the taken laps
        }
        CopyBase::Spill | CopyBase::Spaced => {
            let i = if matches!(copy, CopyBase::Spaced) {
                2
            } else {
                1
            };
            body[i] = SW;
            body[i + 1] = 0x8fab_0000; // lw t3,0(sp)
            gap
        }
    };
    body[5] = 0x0112_4821; // ADDU t1,t0,s2
    body[6] = 0x0116_5021; // ADDU t2,t0,s6
    body[7] = 0x8d2d_0004; // LW t5,4(t1)
    body[10] = 0x2484_0050; // ADDIU a0,a0,80
    body[11] = 0x01ed_7821; // ADDU t7,t7,t5
    body[13] = 0x24a5_ffff; // ADDIU a1,a1,-1
    body[22] = 0x8d4e_0004; // LW t6,4(t2)
    body[24] = 0x14a0_0000 + (0x10000 - 25 - r);
    body[25] = 0x030e_c021; // ADDU t8,t8,t6
    code.extend(body);
    code.push(0x4003_4800);
    let mut m = stall_probe(CACHED_CODE, &code);
    m.cpu.gpr[4] = CACHED_CODE + DEMAND as u64;
    m.cpu.gpr[5] = N as u64;
    m.cpu.gpr[15] = 0;
    m.cpu.gpr[17] = m.cpu.gpr[4];
    m.cpu.gpr[18] = 16;
    m.cpu.gpr[19] = CACHED_CODE;
    m.cpu.gpr[22] = 32;
    m.cpu.gpr[24] = 0;
    m.cpu.gpr[29] = CACHED_CODE + SPILL as u64;
    for n in 0..N {
        let pos = DEMAND + n * 80;
        let addr = 0x8000_0000 + pos as u32;
        for ofs in [0, 4] {
            m.ram[pos + ofs..pos + ofs + 4].copy_from_slice(&addr.to_be_bytes());
        }
        m.ram[pos + 20..pos + 24].copy_from_slice(&(n as u32 + 1).to_be_bytes());
        m.ram[pos + 36..pos + 40].copy_from_slice(&(2 * n as u32 + 1).to_be_bytes());
    }
    assert_eq!(run_probe(&mut m, 124).retired, 124);
    assert_eq!(pending_stall(&m), 0);
    let pad = (phase + 6 - m.cpu.time.ticks() % 6) % 6;
    m.cpu.pc = VirtualAddress(CACHED_CODE + 4 * (132 - pad));
    if pad > 0 {
        assert_eq!(run_probe(&mut m, pad).retired, pad);
    }
    let start = m.cpu.time.ticks();
    assert_eq!(start % 6, phase);
    let n = 12 + 26 * N as u64 + u64::from(r) * (N as u64 - 1);
    assert_eq!(run_probe(&mut m, n).retired, n);
    let clocks = m.cpu.time.ticks() - start;
    assert_eq!(m.cpu.pc.0, CACHED_CODE + 4 * 170);
    assert_eq!(pending_stall(&m), 0);
    assert_eq!(run_probe(&mut m, 1).retired, 1);
    let count = m.cpu.gpr[3].wrapping_sub(m.cpu.gpr[2]);
    assert!(clocks.abs_diff(2 * count) <= 1);
    assert_eq!(m.cpu.gpr[4], CACHED_CODE + (DEMAND + 80 * N) as u64);
    assert_eq!(m.cpu.gpr[11], CACHED_CODE + (DEMAND + 80 * (N - 1)) as u64);
    assert_eq!(m.cpu.gpr[15], 528);
    assert_eq!(m.cpu.gpr[24], 1024);
    if cold == 0 {
        let waits = if matches!(copy, CopyBase::Register) {
            0
        } else {
            N as u64
        };
        assert_eq!(clocks, n + waits);
    }
    count as i64
}

#[test]
fn refill_cost_follows_the_adjacent_spill_across_backedge_periods() {
    use CopyBase::{Register, Spaced, Spill};
    let sample = |phase, gap| {
        let results = [0, 4].map(|offset| {
            let measure =
                |mask| [Register, Spill, Spaced].map(|copy| count(copy, phase, gap, offset, mask));
            let warm = measure(0);
            assert!(warm[0].abs_diff(warm[1]) <= 1);
            assert_eq!(warm[1], warm[2]);
            let cost = |mask| {
                let stamps = measure(mask);
                [0, 1, 2].map(|i| stamps[i] - warm[i])
            };
            let [register, spill, spaced] = cost(1);
            // Console, both boots. The spaced arm is a placement
            // control with the exact same warm period as the spill.
            assert!((-49..=-46).contains(&(register - spill)));
            assert_eq!(spaced - spill, -48);
            let [copy, late, delayed] = cost(4);
            assert_eq!(late, delayed); // no spill price on a later miss
            (spill, copy - late)
        });
        let [(a, first), (b, second)] = results;
        assert!(a.abs_diff(b) <= 2);
        [first, second]
    };
    // A three-tick shift repeats the RCP phase but flips the Count
    // half-phase. Adding both observations removes rounding from the
    // four-stamp last-only contrast. Compare in CPU clocks (2 × Count).
    for gap in 0..3 {
        for phase in 0..3 {
            let half = sample(phase, gap);
            let other = sample(phase + 3, gap);
            for (a, b) in half.into_iter().zip(other) {
                assert!((-2..=4).contains(&(a + b)));
            }
        }
    }
}

fn slot(load: u32, fallthrough: u32, resume: u32, prime: u32) -> Machine {
    let mut m = stall_probe(
        CACHED_CODE,
        &[
            0x8fa0_0000, // lw zero,0(sp)
            prime,
            0,
            0x1000_0002, // beq zero,zero,resume
            load,
            fallthrough,
            resume,
            0x8fab_0000, // lw t3,0(sp)
        ],
    );
    m.cpu.gpr[4] = CACHED_CODE + 0x1000;
    m.cpu.gpr[29] = CACHED_CODE + 0x1480;
    m.ram[0x1003] = 41;
    m
}

fn wait(mut m: Machine) -> u32 {
    assert_eq!(run_probe(&mut m, 5).retired, 5);
    assert_eq!(m.cpu.pc, VirtualAddress(CACHED_CODE + 24));
    pending_stall(&m)
}

#[test]
fn refill_spill_requires_a_distinct_resident_independent_word_store() {
    let normal = wait(slot(LW, SW, 0, 0)); // skipped spill
    assert!(normal > 0);
    assert_eq!(wait(slot(LW, 0, SW, 0)), normal + 3);
    assert_eq!(wait(slot(LW, 0, SW + 1, 0)), normal); // misaligned
    assert_eq!(wait(slot(LW, 0, SW + 16, 0)), normal); // next line absent
    assert_eq!(wait(slot(LW, 0, 0xafa8_0000, 0)), normal + 1); // SW t0,0(sp)
    assert_eq!(wait(slot(LW, 0, 0xad04_0000, 0)), normal + 1); // SW a0,0(t0)
    assert_eq!(wait(slot(LW, 0, 0xa7a4_0000, 0)), normal); // SH
    assert_eq!(wait(slot(0x9088_0000, 0, SW, 0)), normal); // LBU
    assert_eq!(wait(slot(LW, 0, SW, 0x8c80_0000)), 0); // hot
    // The target is in the next, cold I-cache line. Lookahead
    // must not fetch its contents from backing RAM.
    let mut cold = slot(LW, 0, 0, 0);
    cold.ram[12..16].copy_from_slice(&0x1000_0004_u32.to_be_bytes());
    cold.ram[32..36].copy_from_slice(&SW.to_be_bytes());
    assert_eq!(run_probe(&mut cold, 5).retired, 5);
    assert_eq!(cold.cpu.pc, VirtualAddress(CACHED_CODE + 32));
    assert_eq!(pending_stall(&cold), normal);
    let mut watched = slot(LW, 0, SW, 0);
    watched.cop0.as_mut().unwrap().watch_lo = 0x1481;
    assert_eq!(wait(watched), normal);
    let alias = |next| {
        let mut m = slot(LW, 0, next, 0);
        m.cpu.gpr[29] = CACHED_CODE + 0x3000;
        wait(m)
    };
    assert_eq!(alias(SW), alias(0)); // the demand replaces this line
    let dirty = |next| wait(slot(LW, 0, next, 0xac80_2000));
    assert_eq!(dirty(SW), dirty(0));
}

#[test]
fn refill_in_a_slot_delays_the_resumed_store_across_a_byte_restore() {
    let normal = wait(slot(LW, 0, 0, 0));
    let mut m = slot(LW, 0, SW, 0);
    assert_eq!(run_probe(&mut m, 5).retired, 5);
    let at = GuestTime::from_ticks(m.cpu.time.ticks() + u64::from(normal) + 1);
    let mut req = RunRequest {
        instruction_budget: 2,
        stop_at: None,
        event_at: Some(at),
    };
    let cut = m.run(req);
    assert_eq!(cut.exit, ExecutionExit::EventDue { at });
    assert_eq!(cut.retired, 0);
    assert_eq!(pending_stall(&m), 2);
    assert_eq!(m.cpu.gpr[8], 41);
    let saved = Snapshot::from_bytes(&m.snapshot_bytes(), &m).unwrap();
    req.event_at = None;
    let report = m.run(req);
    assert_eq!(report.retired, 2);
    assert_eq!(m.cpu.time.ticks(), at.ticks() + 2 + 2 + 1); // remaining, SW/LW, busy
    assert_eq!(m.cpu.gpr[11], CACHED_CODE + 0x1000);
    let expected = m.state_digest();
    m.restore(&saved);
    assert_eq!(m.run_integer_ir(req).run, report);
    assert_eq!(m.state_digest(), expected);
    #[cfg(feature = "native-cpu")]
    {
        m.restore_owned(saved);
        assert_eq!(m.run_native(req, &mut crate::NativeCpu::default()), report);
        assert_eq!(m.state_digest(), expected);
    }
}

#[cfg(feature = "native-cpu")]
#[test]
fn native_refill_prefix_exits_before_the_load_and_pays_the_spill_once() {
    // Reach a steady generated block. Then point only the demand at
    // an absent line and force execution back through the miss path.
    let mut program = vec![0; 8];
    program.extend([
        0x254a_0001, // addiu t2,t2,1
        LW,
        SW,
        0x8fab_0000,
        0,
        0,
        0x0800_0008, // j loop
        0,
    ]);
    let mut m = stall_probe(CACHED_CODE, &program);
    m.cpu.gpr[4] = CACHED_CODE + 0x1000;
    m.cpu.gpr[29] = CACHED_CODE + 0x1480;
    let mut cpu = crate::NativeCpu::default();
    let request = |instruction_budget| RunRequest {
        instruction_budget,
        stop_at: None,
        event_at: None,
    };
    // A fresh run enters generated code after a taken backedge.
    // Stop immediately before the jump into the observed lap.
    let warm = 8 + 8 * 8192 + 6;
    assert_eq!(m.run_native(request(warm), &mut cpu).retired, warm);
    assert!(cpu.stats().retired > 0);
    assert_eq!(m.cpu.pc, VirtualAddress(CACHED_CODE + 56));
    m.cpu.gpr[4] += 16;
    m.ram[0x1013] = 42;
    let start = m.snapshot();
    let before = cpu.stats();
    let report = m.run_native(request(10), &mut cpu);
    assert_eq!(report.retired, 10);
    assert!(
        cpu.stats().retired > before.retired,
        "{:?} -> {:?}",
        before,
        cpu.stats()
    );
    assert!(cpu.stats().side_exits > before.side_exits);
    assert_eq!(m.cpu.gpr[8], 42);
    assert_eq!(m.cpu.gpr[11], m.cpu.gpr[4]);
    let expected = m.state_digest();
    m.restore_owned(start);
    for _ in 0..10 {
        assert_eq!(run_probe(&mut m, 1).retired, 1);
    }
    assert_eq!(m.state_digest(), expected);
}
