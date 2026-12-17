// SPDX-License-Identifier: GPL-3.0-or-later

//! CPU observations of SP_STATUS commands. The independent Count
//! brackets come from Accu64 RSB1, RSD1 and the release tests.

use super::*;

const STATUS: u32 = 0x0404_0010;
const SET: u32 = 0x400;
const CLEAR: u32 = 0x200;
const SW: u32 = 0xad09_0000; // sw t1,0(t0)
const LW: u32 = 0x8d0a_0000; // lw t2,0(t0)
const SYNC: u32 = 0xf;

fn issuer(words: &[u32], phase: usize) -> Machine {
    // Warm the issuer and the detour before the first Count stamp.
    let mut code = vec![0; 16 + phase];
    for (i, fill) in code[..8].iter_mut().enumerate() {
        *fill = 0xbdb4_0040 + 32 * i as u32; // Fill I using t5
    }
    let prefix = code.len() as u64;
    code.extend(words);
    assert!(code.len() <= 16 + 8 * 8);
    let mut m = stall_probe(CACHED_CODE, &code);
    m.cpu.gpr[8] = UNCACHED_CODE + u64::from(STATUS);
    m.cpu.gpr[9] = u64::from(SET);
    m.cpu.gpr[13] = CACHED_CODE;
    assert_eq!(run_probe(&mut m, prefix).retired, prefix);
    assert_eq!(pending_stall(&m), 0);
    m
}

fn delta(m: &Machine, from: usize, to: usize) -> u32 {
    (m.cpu.gpr[to] as u32).wrapping_sub(m.cpu.gpr[from] as u32)
}

#[test]
fn status_command_and_readback_use_separate_count_brackets() {
    for (sled, opening, response) in [
        (None, 2..=2, 13..=14),
        (Some(0), 3..=3, 12..=13),
        (Some(1), 3..=4, 11..=12),
        (Some(2), 4..=4, 11..=12),
        (Some(4), 5..=5, 11..=12),
        (Some(8), 7..=7, 11..=12),
        (Some(16), 11..=11, 11..=12),
        (Some(32), 19..=19, 11..=12),
    ] {
        for phase in 0..6 {
            // Include a repeated set, a clear and no-op commands with
            // both initial signal states. The command itself costs time
            // on readback even if it leaves the register unchanged.
            let (before, command, after) = [
                (0, SET, 0x80),
                (0x80, SET, 0x80),
                (0x80, CLEAR, 0),
                (0, 0, 0),
                (0x80, 0, 0x80),
                (0, SET, 0x80),
            ][phase];
            let running = phase & 1 != 0;
            for (write, read) in [(false, false), (true, false), (false, true), (true, true)] {
                let mut code = vec![
                    0x4010_4800, // mfc0 s0,Count
                    0,
                    if write { SW } else { 0x0120_0025 }, // or zero,t1,zero
                    if phase < 3 { SYNC } else { 0 },
                    0x4011_4800,                         // mfc0 s1,Count
                    if read { LW } else { 0x0180_5025 }, // or t2,t4,zero
                    0x4012_4800,                         // mfc0 s2,Count
                    0x314b_0081,                         // andi t3,t2,0x81
                ];
                if let Some(nops) = sled {
                    code[1] = 0x1000_0006; // b sled, SW in the slot
                    code.extend(std::iter::repeat_n(0, nops));
                    let back = 3 - (code.len() as i16 + 1);
                    code.extend([0x1000_0000 | u32::from(back as u16), 0]);
                }
                let mut m = issuer(&code, phase);
                let rsp = m.rsp.as_mut().unwrap();
                if before != 0 {
                    assert!(rsp.write_reg(PhysicalAddress(STATUS), SET));
                }
                if running {
                    assert!(rsp.write_local_word(PhysicalAddress(0x0400_1000), 0x1000_ffff));
                    assert!(rsp.write_local_word(PhysicalAddress(0x0400_1004), 0));
                    assert!(rsp.write_reg(PhysicalAddress(STATUS), 5));
                }
                m.cpu.gpr[9] = u64::from(command);
                m.cpu.gpr[12] = 0x81;
                let n = code.len() as u64;
                assert_eq!(run_probe(&mut m, n).retired, n);
                let status = (if write { after } else { before }) | u64::from(!running);
                let expected = if read { status } else { 0x81 };
                assert_eq!(m.cpu.gpr[10], expected);
                assert_eq!(m.cpu.gpr[11], expected);
                let offer = delta(&m, 16, 17);
                let result = delta(&m, 17, 18);
                assert!(
                    opening.contains(&offer),
                    "{sled:?} phase {phase} offer {offer}"
                );
                let range = match (write, read) {
                    (_, false) => 1..=1,
                    (false, true) => 11..=12,
                    (true, true) => response.clone(),
                };
                assert!(
                    range.contains(&result),
                    "{sled:?} phase {phase} return {result}"
                );
            }
        }
    }
}

#[test]
fn halt_release_and_the_dependent_readback_match_their_own_windows() {
    for phase in 0..6 {
        let mut m = issuer(&[0x4010_4800, SW, SYNC, 0x4011_4800], phase);
        m.cpu.gpr[9] = 5;
        assert_eq!(run_probe(&mut m, 4).retired, 4);
        assert!((1..=2).contains(&delta(&m, 16, 17)));
        assert!(m.rsp.as_ref().unwrap().cpu_clock_active());

        let mut m = issuer(
            &[SW, SYNC, 0x4010_4800, LW, 0x314b_0081, 0x4011_4800],
            phase,
        );
        assert_eq!(run_probe(&mut m, 6).retired, 6);
        assert_eq!(m.cpu.gpr[11], 0x81);
        assert!((14..=15).contains(&delta(&m, 16, 17)));
    }
}

#[test]
fn a_saved_command_delays_only_the_remainder_before_read_service() {
    use crate::{GuestTime, Snapshot};
    for age in 1..=6 {
        let mut words = vec![0; age];
        words[0] = SW;
        words.extend([LW, 0x314b_0081]);
        let mut m = issuer(&words, age - 1);
        let posted = m.cpu.time.ticks();
        let at = GuestTime::from_ticks(posted + age as u64);
        let cut = m.run(RunRequest {
            instruction_budget: 12,
            stop_at: None,
            event_at: Some(at),
        });
        assert_eq!(cut.exit, ExecutionExit::EventDue { at });
        assert_eq!(cut.retired, age as u64);
        assert_eq!(pending_stall(&m), 0);
        let saved = Snapshot::from_bytes(&m.snapshot_bytes(), &m).unwrap();
        let before = m.state_digest();
        m.sp_status_write = Default::default();
        assert_eq!(m.state_digest() == before, age == 6);
        m.restore(&saved);
        assert_eq!(m.state_digest(), before);

        // The next instruction starts service at post + 6. The longer
        // phase for an isolated read is CPU clock 1 modulo 3.
        let latency = 21 + u32::from(posted % 3 == 1);
        assert_eq!(run_probe(&mut m, 1).retired, 1);
        // The adjacent ANDI adds one load interlock at LW retirement.
        assert_eq!(pending_stall(&m), 6 - age as u32 + latency + 1);
        assert_eq!(m.cpu.gpr[10], 0x81);
        assert_eq!(run_probe(&mut m, 1).retired, 1);
        assert_eq!(m.cpu.gpr[11], 0x81);
        assert_eq!(m.cpu.time.ticks(), posted + 6 + u64::from(latency) + 3);
        let after = m.state_digest();
        m.restore_owned(saved);
        let replay = m.run_integer_ir(RunRequest {
            instruction_budget: 2,
            stop_at: None,
            event_at: None,
        });
        assert_eq!(replay.run.retired, 2);
        assert_eq!(m.state_digest(), after);
    }
}

#[test]
fn a_new_command_restarts_readback_even_through_a_register_mirror() {
    let mut m = issuer(&[SW, 0, 0, 0xad6c_0000, LW, 0], 0);
    m.cpu.gpr[11] = m.cpu.gpr[8] + 0x3_ffe0;
    m.cpu.gpr[12] = u64::from(CLEAR);
    let start = m.cpu.time.ticks();
    assert_eq!(run_probe(&mut m, 5).retired, 5);
    assert_eq!(m.cpu.time.ticks(), start + 5);
    assert_eq!(m.cpu.gpr[10], 1);
    assert_eq!(pending_stall(&m), 5 + 21 + u32::from(start % 3 == 1));

    let mut m = issuer(&[SW, LW | 8], 0); // Read SP_DMA_BUSY
    let load = m.cpu.time.ticks() + 1;
    assert_eq!(run_probe(&mut m, 2).retired, 2);
    assert_eq!(m.cpu.gpr[10], 0);
    assert_eq!(pending_stall(&m), 21 + u32::from(load % 3 == 1));
}

#[test]
fn a_watched_or_untimed_store_cannot_schedule_status_readback() {
    let mut m = issuer(&[SW, LW], 0);
    let addr = VirtualAddress(m.cpu.gpr[8]);
    m.cop0.as_mut().unwrap().watch_lo = STATUS | 1;
    assert_eq!(
        run_probe(&mut m, 1).exit,
        ExecutionExit::WatchpointDelivered {
            address: addr,
            access: Access::Store
        }
    );
    assert_eq!(m.sp_status_write.remaining(m.cpu.time.ticks()), 0);
    assert_eq!(
        m.rsp.as_mut().unwrap().read_reg(PhysicalAddress(STATUS)),
        Some(1)
    );

    let mut m = issuer(&[SW, LW], 0);
    without_memory_stalls(&mut m);
    let start = m.cpu.time.ticks();
    assert_eq!(run_probe(&mut m, 2).retired, 2);
    assert_eq!(m.cpu.time.ticks(), start + 2);
    assert_eq!(m.cpu.gpr[10], 0x81);
    assert_eq!(m.sp_status_write.remaining(m.cpu.time.ticks()), 0);
}

#[test]
fn a_snapshot_cannot_owe_a_whole_command_or_untimed_service() {
    use crate::{Snapshot, SnapshotError, cpu_stall::SpStatusWrite};
    for (clocks, timed) in [(6, true), (255, true), (1, false)] {
        let mut m = issuer(&[SW, 0], 0);
        if !timed {
            without_memory_stalls(&mut m);
        }
        m.sp_status_write = SpStatusWrite::restore(m.cpu.time.ticks(), clocks);
        assert_eq!(
            Snapshot::from_bytes(&m.snapshot_bytes(), &m).err(),
            Some(SnapshotError::InvalidState)
        );
    }
}

// Accu64 RPE1. Keep the positions of the CPU stamps, branch and
// independent LW. Observe through the CPU, after the RSP had a chance
// to change DMEM or finish. Zero is the marker and 7 the sentinel.
fn tap(
    phase: usize,
    marker: Option<usize>,
    late: bool,
    nops: usize,
    address: u32,
    irq: bool,
) -> u32 {
    let mut cpu = vec![0x4010_4800, SW, SYNC, 0x4011_4800];
    cpu.extend(std::iter::repeat_n(0, nops));
    cpu.extend([
        0x0411_0001,
        0,           // bal tap, nop
        0x4012_4800, // mfc0 s2,Count
        0x8d8a_0000, // lw t2,0(t4)
        0x4013_4800, // mfc0 s3,Count
    ]);
    let mut m = issuer(&cpu, phase);
    m.cpu.gpr[9] = if irq { 0x10d } else { 0x8d };
    m.cpu.gpr[12] = UNCACHED_CODE + u64::from(address);
    let rsp = m.rsp.as_mut().unwrap();
    assert!(rsp.write_local_word(PhysicalAddress(0x0400_0170), 7));
    let stop = if late { 25 } else { 9 };
    for i in 0..=stop {
        let op = if i == stop {
            0xd
        } else if Some(i) == marker {
            0xac00_0170 // sw zero,0x170(zero)
        } else if (1..=6).contains(&i) || (i == 0 && marker == Some(3)) {
            0x2442_0001 // addiu v0,v0,1
        } else if i == 8 {
            0xac02_0178 // sw v0,0x178(zero)
        } else {
            0
        };
        assert!(rsp.write_local_word(PhysicalAddress(0x0400_1000 + 4 * i as u32), op));
    }
    let words = cpu.len() as u64;
    assert_eq!(run_probe(&mut m, words).retired, words);
    let rsp = m.rsp.as_ref().unwrap();
    assert_eq!(rsp.read_local_word(PhysicalAddress(0x0400_0178)), Some(6));
    assert!((1..=2).contains(&delta(&m, 16, 17)));
    if nops == 0 {
        assert!((1..=2).contains(&delta(&m, 17, 18)));
        assert!((16..=18).contains(&delta(&m, 17, 19)));
    } else {
        assert!((15..=16).contains(&delta(&m, 17, 18)));
    }
    m.cpu.gpr[10] as u32
}

#[test]
fn a_release_distinguishes_early_markers_and_delayed_breaks() {
    for phase in 0..6 {
        // One shot, six CPU clocks to the DMEM access. The middle
        // store follows three ADDIUs. The later store follows a NOP
        // and six ADDIUs. Include the delayed BREAK and no-store sham.
        for (slot, late, seen) in [
            (Some(0), false, 0),
            (Some(3), false, 0),
            (Some(7), false, 7),
            (None, false, 7),
            (Some(0), true, 0),
        ] {
            assert_eq!(tap(phase, slot, late, 0, 0x0400_0170, true), seen);
        }
        // Separate STATUS and raw MI_INTR visits at the 28-NOP cut.
        // Delaying BREAK by 16 RSP NOPs keeps it beyond this tap.
        for irq in [false, true] {
            for late in [false, true] {
                let status = tap(phase, Some(0), late, 28, STATUS, irq);
                let intr = tap(phase, Some(0), late, 28, 0x0430_0008, irq);
                assert_eq!(status & 3, if late { 0 } else { 3 });
                assert_eq!(intr & 1, u32::from(irq && !late));
            }
        }
    }
}

#[test]
fn status_before_rd_len_can_precede_a_dmem_read_on_the_first_beat() {
    // Warm SW and a status poll at +4. The subsequent LW reaches
    // DMEM before or exactly at the first beat depending on phase.
    let code = [
        SW,
        0,
        0,
        0,
        LW,
        0x314a_000c, // andi t2,t2,BUSY|FULL
        0,
        0,
        0,
        0,
        0,
        0,
        0x4010_4800, // mfc0 s0,Count
        0x8d8b_0400, // lw t3,0x400(t4)
    ];
    for phase in 0..6 {
        let mut m = issuer(&code, phase);
        m.cpu.gpr[9] = 5;
        m.cpu.gpr[12] = UNCACHED_CODE + 0x0400_0000;
        m.ram[0x20_0000..0x20_0004].copy_from_slice(&12u32.to_be_bytes());
        let rsp = m.rsp.as_mut().unwrap();
        assert!(rsp.write_local_word(PhysicalAddress(0x0400_0400), 7));
        // Four ALU issues. MTC0s to SP_MEM_ADDR and SP_DRAM_ADDR
        // interlock SP_RD_LEN for two more RSP clocks. Launch on the
        // ninth RSP tick, 14/13/13 CPU clocks from release.
        let worker = [
            0x3401_0400,
            0x3c02_0020,
            0x3403_07ff,
            0x3c04_0021,
            0x4081_0000,
            0x4082_0800,
            0x4083_1000,
            0xd,
        ];
        for (i, word) in worker.into_iter().enumerate() {
            assert!(rsp.write_local_word(PhysicalAddress(0x0400_1000 + 4 * i as u32), word));
        }
        let start = m.cpu.time.ticks();
        let residue = (start % 3) as usize;
        assert_eq!(run_probe(&mut m, 13).retired, 13);
        assert_eq!(m.cpu.gpr[10], 0);
        assert_eq!(m.cpu.time.ticks(), start + [37, 38, 37][residue]);
        // The first beat is 25 clocks after launch at +39/+38/+38.
        // A hit waits 255 more intervals, 51 of them single-clock.
        let hits = residue == 1;
        assert_eq!(run_probe(&mut m, 1).retired, 1);
        assert_eq!(m.cpu.gpr[11], if hits { 12 } else { 7 });
        assert_eq!(
            m.cpu.time.ticks(),
            start + if hits { 38 + 459 + 1 } else { 38 }
        );
    }
}
