// SPDX-License-Identifier: GPL-3.0-or-later

use super::{CACHED_CODE, pending_stall, run_probe, stall_probe};
use crate::{ExecutionExit, GuestTime, PhysicalAddress, RunRequest, Snapshot, VirtualAddress};

#[test]
fn a_third_page_refill_waits_for_the_eviction_through_restore() {
    // Accu64 #1362. Cold independent LW in a third row of the same
    // bank. Both issue and return are bracketed by Count reads.
    for (gap, separation, service) in [(6, 26, 32), (22, 34, 24)] {
        let mut program = vec![
            0xbd74_0020, // Fill I via t3
            0xbd74_0040,
            0xbd74_0060,
            0xbd74_0080,
            0xad09_0180, // sw t1, 0x180(t0)
            0,
            0x4005_4800, // mfc0 a1, Count
            0x8d0a_2180, // lw t2, 0x2180(t0) evicts the dirty line
            0x0140_5025, // or t2, t2, zero
            0x4003_4800, // mfc0 v1, Count
        ];
        program.resize(program.len() + gap, 0);
        program.extend([
            0x4002_4800, // mfc0 v0, Count
            0x8d0a_4300, // lw t2, 0x4300(t0)
            0x0140_5025,
            0x4004_4800, // mfc0 a0, Count
            0,
        ]);
        let mut m = stall_probe(CACHED_CODE, &program);
        m.cpu.gpr[8] = CACHED_CODE + 0x13_0000;
        m.cpu.gpr[9] = 0x5e;
        m.cpu.gpr[11] = CACHED_CODE;
        m.ram[0x13_2183] = 0x26;
        m.ram[0x13_4303] = 0x7a;
        assert_eq!(run_probe(&mut m, 8).retired, 8);
        assert_eq!(m.cpu.gpr[10], 0x26);
        assert_eq!(m.ram[0x13_0183], 0x5e);
        let at = GuestTime::from_ticks(m.cpu.time.ticks() + 13);
        let request = RunRequest {
            instruction_budget: 1,
            event_at: Some(at),
            stop_at: None,
        };
        let stop = m.run(request);
        assert_eq!(stop.retired, 0);
        assert_eq!(stop.exit, ExecutionExit::EventDue { at });
        assert!(pending_stall(&m) > 0);
        // A later writer must survive payment of the remaining CPU debt.
        m.ram[0x13_0183] = 0x42;
        let snapshot = Snapshot::from_bytes(&m.snapshot_bytes(), &m).unwrap();
        let digest = m.state_digest();
        m.dirty_refill = Default::default();
        assert_ne!(m.state_digest(), digest);
        m.restore(&snapshot);
        assert_eq!(m.state_digest(), digest);
        let remaining = RunRequest {
            instruction_budget: (program.len() - 8) as u64,
            event_at: None,
            stop_at: None,
        };
        let report = m.run(remaining);
        assert_eq!(report.retired, remaining.instruction_budget);
        assert_eq!(m.cpu.gpr[2].wrapping_sub(m.cpu.gpr[5]), separation);
        assert_eq!(m.cpu.gpr[4].wrapping_sub(m.cpu.gpr[2]), service);
        assert_eq!(m.ram[0x13_0183], 0x42);
        assert_eq!(m.cpu.gpr[10], 0x7a);
        let expected = m.state_digest();
        m.restore_owned(snapshot);
        assert_eq!(m.run_integer_ir(remaining).run, report);
        assert_eq!(m.state_digest(), expected);
    }
}

#[test]
fn a_late_load_finds_the_victim_page_after_a_dirty_replacement() {
    // Accu64 fixed-admission cache history. Give the same marker to
    // both arms, with an early writeback in the clean control. Wait
    // 168 Count after the dependent return before probing either page.
    for (dirty, offset, band) in [
        (false, 0x2300, 18..=19),
        (false, 0x0300, 22..=23),
        (true, 0x2300, 24..=24),
        (true, 0x0300, 19..=19),
    ] {
        let mut m = stall_probe(
            CACHED_CODE,
            &[
                0xbd74_0020,                         // Fill I via t3
                0xad09_0180,                         // sw t1, 0x180(t0)
                if dirty { 0 } else { 0xbd19_0180 }, // Hit Writeback D
                0x4005_4800,                         // mfc0 a1, Count
                0x8d0a_2180,                         // lw t2, 0x2180(t0)
                0x0140_5025,                         // or t2, t2, zero
                0x4003_4800,                         // mfc0 v1, Count
                0x240c_00a6,                         // addiu t4, zero, 166
                0x1580_ffff,                         // bnez t4, loop
                0x258c_ffff,                         // addiu t4, t4, -1
                0x4002_4800,                         // mfc0 v0, Count
                0x8d0a_0000 | offset,
                0x0140_5025,
                0x4004_4800, // mfc0 a0, Count
                0,
            ],
        );
        m.cpu.gpr[8] = CACHED_CODE + 0x5_0000;
        m.cpu.gpr[9] = 0x7b;
        m.cpu.gpr[11] = CACHED_CODE;
        m.ram[0x5_0003 + offset as usize] = 0x45;
        assert_eq!(run_probe(&mut m, 3).retired, 3);
        assert_eq!(m.ram[0x5_0183], if dirty { 0 } else { 0x7b });
        assert_eq!(run_probe(&mut m, 344).retired, 344);
        assert!((22..=23).contains(&m.cpu.gpr[3].wrapping_sub(m.cpu.gpr[5])));
        assert_eq!(m.cpu.gpr[2].wrapping_sub(m.cpu.gpr[3]), 168);
        let duration = m.cpu.gpr[4].wrapping_sub(m.cpu.gpr[2]);
        assert!(
            band.contains(&duration),
            "dirty={dirty} offset={offset:x} duration={duration}"
        );
        assert_eq!(m.cpu.gpr[10], 0x45);
        assert_eq!(m.ram[0x5_0183], 0x7b);
    }
}

#[test]
fn dirty_victim_bank_changes_the_rate_of_a_warm_code_store_stream() {
    // Accu64 46be29eb #1472. Keep each index, offset, instruction
    // and observation fixed, varying only the 1 MiB regions.
    let mut program = vec![
        0xbd74_0000, // Fill I, 0(t3)
        0x25ad_ffff, // addiu t5, t5, -1
        0x15a0_fffd, // bnez t5, Fill I
        0x256b_0020, // addiu t3, t3, 32
        0xad89_0008, // sw t1, 8(t4) dirties a victim
        0x25ce_ffff, // addiu t6, t6, -1
        0x15c0_fffd, // bnez t6, store
        0x258c_0010, // addiu t4, t4, 16
    ];
    program.resize(16, 0);
    program.push(0x4002_4800); // mfc0 v0, Count
    for i in 0..64 {
        match i {
            1 => program.push(0x4003_4800), // v1
            8 => program.push(0x400a_4800), // t2
            _ => (),
        }
        program.extend([
            0xad00_0000,
            0xad00_0004,
            0xad00_0008,
            0xad00_000c,
            0x2508_0010, // addiu t0, t0, 16
        ]);
    }
    program.extend([0x400b_4800, 0]); // t3
    let mut contrast = [0; 3];
    for (base, other) in [(0x20_0000, 0x30_0000), (0x30_0000, 0x20_0000)] {
        for (donor, eight, full) in [
            (base, 273..=274, 2247..=2248),
            (other, 210..=211, 1680..=1681),
        ] {
            let mut m = stall_probe(CACHED_CODE, &program);
            let target = base + 0x6000;
            let old = donor + 0x4000;
            m.cpu.gpr[8] = CACHED_CODE + target as u64;
            m.cpu.gpr[9] = 0x5a;
            m.cpu.gpr[11] = CACHED_CODE + 64;
            m.cpu.gpr[12] = CACHED_CODE + old as u64;
            m.cpu.gpr[13] = 41;
            m.cpu.gpr[14] = 64;
            m.ram[target..target + 1024].fill(0x73);
            m.ram[old..old + 1024].fill(0x24);
            let count = (41 + 64) * 4 + program.len() as u64 - 8;
            assert_eq!(run_probe(&mut m, count).retired, count);
            let elapsed = |i: usize| m.cpu.gpr[i].wrapping_sub(m.cpu.gpr[2]) as u32;
            assert!(
                eight.contains(&elapsed(10)),
                "eight={} full={}",
                elapsed(10),
                elapsed(11)
            );
            assert!(full.contains(&elapsed(11)), "full={}", elapsed(11));
            for (sum, register) in contrast.iter_mut().zip([3, 10, 11]) {
                let counts = elapsed(register) as i32;
                *sum += if donor == base { -counts } else { counts };
            }
            let mut written = [0x24; 16];
            written[8..12].copy_from_slice(&[0, 0, 0, 0x5a]);
            for i in 0..64 {
                let start = old + i * 16;
                assert_eq!(m.ram[start..start + 16], written);
                let address = target + i * 16;
                let at = PhysicalAddress(address as u32);
                let line = m
                    .dcache
                    .as_ref()
                    .unwrap()
                    .hit(VirtualAddress(CACHED_CODE + address as u64), at)
                    .unwrap();
                assert_eq!(line.read::<16>(at), [0; 16]);
            }
            assert!(m.ram[target..target + 1024].iter().all(|&b| b == 0x73));
        }
    }
    // Two separated placements less the two same-bank placements.
    for (delta, band) in contrast
        .into_iter()
        .zip([-5..=-1, -128..=-124, -1136..=-1132])
    {
        assert!(band.contains(&delta), "{contrast:?}");
    }
}

#[test]
fn a_missing_chip_keeps_the_fallback_for_either_side_of_a_replacement() {
    for (store, load) in [(8, 9), (9, 8)] {
        let mut m = stall_probe(
            CACHED_CODE,
            &[
                0xad40_0000, // sw zero, 0(t2)
                0,
                0x8d60_0000, // lw zero, 0(t3)
            ],
        );
        m.cpu.gpr[8] = CACHED_CODE + 0x10_0000;
        m.cpu.gpr[9] = CACHED_CODE + 0x50_0000;
        m.cpu.gpr[10] = m.cpu.gpr[store];
        m.cpu.gpr[11] = m.cpu.gpr[load];
        m.ram[0x10_0003] = 0x47;
        assert_eq!(run_probe(&mut m, 3).retired, 3);
        assert_eq!(pending_stall(&m), 88);
        assert_eq!(m.ram[0x10_0003], if store == 8 { 0 } else { 0x47 });
        assert_eq!(m.dirty_refill.remaining(m.cpu.time.ticks()), 0);
    }
}

#[test]
fn impossible_or_untimed_reservations_do_not_restore() {
    let mut m = stall_probe(CACHED_CODE, &[0]);
    let at = m.cpu.time.ticks();
    for halves in [255, 100, 1] {
        if halves == 1 {
            super::without_memory_stalls(&mut m);
        }
        m.dirty_refill = crate::cpu_stall::DirtyRefill::restore(at, halves);
        assert_eq!(
            Snapshot::from_bytes(&m.snapshot_bytes(), &m).err(),
            Some(crate::SnapshotError::InvalidState)
        );
    }
}
