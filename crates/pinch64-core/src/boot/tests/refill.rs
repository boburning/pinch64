// SPDX-License-Identifier: GPL-3.0-or-later

use super::{CACHED_CODE, UNCACHED_CODE, pending_stall, run_probe, stall_probe};
use crate::{ExecutionExit, PhysicalAddress, RunRequest, Snapshot, VirtualAddress};

#[test]
fn changing_the_order_or_the_first_consumer_changes_the_refill_cost() {
    // Accu64 46be29eb, docs/access-state-data.json #783–788. The same
    // 128 words occupy the last and first halves of two 2 KiB pages.
    // Three placements of the warm loop cover all CPU/RCP phases.
    for (rotate, dependent, cold, hot) in [
        (0, false, 6160..=6163, 1797),
        (1, false, 6917..=6920, 1797),
        (0, true, 6163..=6166, 1925),
    ] {
        for pad in 0..3 {
            let mut program = vec![
                0xbe74_0020, // Fill I via s3
                0xbe74_0040,
                0xbe74_0060,
                0,
                0,
                0,
                0,
                0,
            ];
            program.resize(8 + pad, 0);
            let start = CACHED_CODE + 4 * program.len() as u64;
            program.extend([
                0x4002_4800,
                0,
                0,
                0,                                                 // mfc0 v0, Count and three NOPs
                0x00c5_5006,                                       // srlv t2, a1, a2
                0x00e5_5804,                                       // sllv t3, a1, a3
                0x014b_5025,                                       // or t2, t2, t3
                0x314a_007f, // rotate the seven-bit line index right by a2
                0x000a_5100, // sll t2, t2, 4
                0x022a_5021, // addu t2, s1, t2
                0x8d4c_0000, // lw t4, 0(t2)
                if dependent { 0x010c_4021 } else { 0x0114_4021 }, // add t4 or s4 to t0
                0x0009_6940, // sll t5, t1, 5
                0x012d_4821, // addu t1, t1, t5
                0x012c_4826, // xor t1, t1, t4
                0x2484_ffff, // addiu a0, a0, -1
                0x1480_fff3, // bnez a0, loop
                0x24a5_0001, // increment index in the slot
                0x0000_000f, // sync
                0x4003_4800, // mfc0 v1, Count
            ]);
            let mut m = stall_probe(CACHED_CODE, &program);
            m.cpu.gpr[19] = CACHED_CODE;
            m.cpu.gpr[17] = CACHED_CODE + 0x18_0400;
            m.cpu.gpr[20] = 19;
            for i in 0..128 {
                m.ram[0x18_0403 + i * 16] = i as u8;
            }
            let warm = 8 + pad as u64;
            assert_eq!(run_probe(&mut m, warm).retired, warm);
            let mut visit = || {
                m.cpu.pc = VirtualAddress(start);
                m.cpu.gpr[4..10].copy_from_slice(&[128, 0, rotate, 7 - rotate, 0, 0]);
                let before = m.cpu.time.ticks();
                assert_eq!(run_probe(&mut m, 1797).retired, 1797);
                let elapsed = m.cpu.time.ticks() - before;
                assert_eq!(run_probe(&mut m, 1).retired, 1);
                assert_eq!(m.cpu.gpr[8], if dependent { 8128 } else { 128 * 19 });
                assert_eq!(m.cpu.gpr[12], 127);
                let count = m.cpu.gpr[3].wrapping_sub(m.cpu.gpr[2]);
                assert!((2 * count).abs_diff(elapsed) <= 1);
                elapsed
            };
            let ticks = visit();
            assert_eq!(visit(), hot);
            assert!(
                cold.contains(&ticks),
                "rotate={rotate} dependent={dependent} pad={pad} cold={ticks}"
            );
        }
    }
}

#[test]
fn a_second_cold_word_remembers_the_page_across_a_long_gap_and_restore() {
    // Accu64 #1505. Keep the final address fixed and reverse the direction
    // of the first access. A warm countdown separates the two demands.
    for (first, extra) in [(0x07f0, 40..=41), (0x0810, 33..=34)] {
        let mut m = stall_probe(
            CACHED_CODE,
            &[
                0x2409_0053,         // li t1, 83
                0x8d0a_0000 | first, // lw t2, first(t0)
                0x0140_5821,         // addu t3, t2, zero
                0x2529_ffff,         // addiu t1, t1, -1
                0x1520_fffe,         // bnez t1, -2
                0,
                0x8d0c_0800, // lw t4, 0x800(t0)
                0,
            ],
        );
        m.cpu.gpr[8] = CACHED_CODE + 0x10_0000;
        m.ram[0x10_0803] = 57;
        assert_eq!(run_probe(&mut m, 2).retired, 2);
        assert_eq!(pending_stall(&m), 42); // isolated fill and use interlock
        let saved = Snapshot::from_bytes(&m.snapshot_bytes(), &m).unwrap();
        let digest = m.state_digest();
        m.ri.as_mut().unwrap().forget_read_rows();
        assert_ne!(m.state_digest(), digest);
        m.restore(&saved);
        assert_eq!(m.state_digest(), digest);
        let request = RunRequest {
            stop_at: None,
            instruction_budget: 251,
            event_at: None,
        };
        let report = m.run(request);
        assert_eq!(report.exit, ExecutionExit::BudgetExhausted);
        assert_eq!(m.cpu.gpr[12], 57);
        assert!(
            extra.contains(&pending_stall(&m)),
            "first={first:x} owed={}",
            pending_stall(&m)
        );
        let expected = m.state_digest();
        m.restore(&saved);
        assert_eq!(m.run_integer_ir(request).run, report);
        assert_eq!(m.state_digest(), expected);
    }
}

#[test]
fn a_four_instruction_walk_preserves_clean_and_invalid_refill_timing() {
    // Accu64 #700–702. Each index starts invalid, resident, or holding
    // a clean line 8 KiB away. One crossing, 128 cold lines, no load use.
    let mut m = stall_probe(
        CACHED_CODE,
        &[
            0xbd74_0020, // Fill I via t3
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0x8d0a_0000, // lw t2, 0(t0)
            0x2508_0010, // addiu t0, t0, 16
            0x1509_fffd, // bne t0, t1, loop
            0,
            0x0000_000f, // sync
            0,
        ],
    );
    m.cpu.gpr[11] = CACHED_CODE;
    m.ram[0x18_0bf3] = 123;
    m.ram[0x18_2bf3] = 234;
    assert_eq!(run_probe(&mut m, 2).retired, 2);
    for (offset, value, clocks) in [
        (0x18_0400, 123, 4819..=4821),
        (0x18_0400, 123, 517..=517),
        (0x18_2400, 234, 4819..=4821),
    ] {
        m.cpu.pc = VirtualAddress(CACHED_CODE + 16);
        m.cpu.gpr[8] = CACHED_CODE + offset;
        m.cpu.gpr[9] = m.cpu.gpr[8] + 2048;
        let start = m.cpu.time.ticks();
        assert_eq!(run_probe(&mut m, 517).retired, 517);
        assert_eq!(m.cpu.gpr[10], value);
        assert_eq!(m.cpu.gpr[8], m.cpu.gpr[9]);
        let elapsed = m.cpu.time.ticks() - start;
        assert!(clocks.contains(&elapsed), "{offset:x} elapsed={elapsed}");
    }
}

#[test]
fn only_a_competing_transfer_in_the_same_bank_displaces_a_read_row() {
    // Fix the final address, vary the intervening access. A D-cache
    // hit in another row leaves the primary page open (Accu64 #1362).
    for (access, local) in [
        (0x8d00_1200, true),  // resident LW, other row
        (0x8d00_1240, false), // cold LW, other row
        (0x8d20_1240, true),  // cold LW, other bank
        (0x8d40_1240, false), // uncached LW
        (0x9140_1240, false), // uncached LBU
        (0xad40_1240, false), // uncached SW
        (0xad00_1240, false), // store allocation
        (0xad00_1200, true),  // resident SW
        (0xbd11_1200, true),  // Hit Invalidate D (no writeback)
        (0xbd14_1240, false), // Fill I
    ] {
        let mut m = stall_probe(
            CACHED_CODE,
            &[
                0,
                0x8d00_1200, // warm a different row
                0x8d00_0300, // primary demand
                access,
                0x8d0c_0700, // second demand in the primary page
                0,
            ],
        );
        m.cpu.gpr[8] = CACHED_CODE + 0x10_0000;
        m.cpu.gpr[9] = CACHED_CODE + 0x20_0000;
        m.cpu.gpr[10] = UNCACHED_CODE + 0x10_0000;
        m.ram[0x10_0703] = 87;
        assert_eq!(run_probe(&mut m, 5).retired, 5);
        assert_eq!(m.cpu.gpr[12], 87);
        let expected = if local { 33..=34 } else { 40..=41 };
        let delay = pending_stall(&m);
        assert!(
            expected.contains(&delay),
            "access={access:08x} delay={delay}"
        );
    }
}

#[test]
fn sp_dma_between_demands_ends_the_quiet_sequence() {
    let mut m = stall_probe(CACHED_CODE, &[0, 0x8d00_0000, 0x8d00_0010, 0]);
    m.cpu.gpr[8] = CACHED_CODE + 0x10_0000;
    assert_eq!(run_probe(&mut m, 2).retired, 2);
    let sp = m.rsp.as_mut().unwrap();
    assert!(sp.write_reg(PhysicalAddress(0x0404_0000), 0x800));
    assert!(sp.write_reg(PhysicalAddress(0x0404_0004), 0x10_1000));
    assert!(sp.write_reg(PhysicalAddress(0x0404_0008), 7));
    assert_eq!(run_probe(&mut m, 1).retired, 1);
    assert!(!m.rsp.as_ref().unwrap().dma_active());
    assert_eq!(pending_stall(&m), 41);
}

#[test]
fn a_refused_instruction_does_not_displace_the_current_row() {
    let word = 0xbd05_0000; // unsupported Index Load Tag D via KSEG1
    for code in [CACHED_CODE, UNCACHED_CODE] {
        let mut m = stall_probe(CACHED_CODE, &[0x8d20_0000, 0, 0, 0, 0, 0, 0, 0, word]);
        m.cpu.gpr[8] = UNCACHED_CODE;
        m.cpu.gpr[9] = CACHED_CODE + 0x1800;
        assert_eq!(run_probe(&mut m, 8).retired, 8);
        m.cpu.pc = VirtualAddress(code + 32);
        let digest = m.state_digest();
        let report = run_probe(&mut m, 1);
        assert_eq!(report.exit, ExecutionExit::UnsupportedInstruction { word });
        assert_eq!(report.retired, 0);
        assert_eq!(m.state_digest(), digest);
    }
}
