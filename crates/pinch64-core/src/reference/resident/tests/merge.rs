// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;

const PRIOR: u64 = 0x0809_aabb_1234_5678;

fn left_right(words: &[u32]) -> Machine {
    let mut m = warm(words);
    m.cpu.gpr[9] = PRIOR;
    let line = m.cached_data_line(DATA, WORD, Access::Store).unwrap();
    for off in [0, 12] {
        line.write(PhysicalAddress(WORD.0 + off), &[0x81, 0x22, 0xc3, 0x44]);
    }
    m
}

#[test]
fn dirty_partial_loads_select_the_sign_lane_and_interlock() {
    // The old register has different upper bits from either sign extension.
    let expected = [
        (0x8909_0000, 0xffff_ffff_8122_c344),
        (0x8909_0001, 0x0000_0000_22c3_4478),
        (0x8909_0002, 0xffff_ffff_c344_5678),
        (0x8909_0003, 0x0000_0000_4434_5678),
        (0x9909_0000, 0x0809_aabb_1234_5681),
        (0x9909_0001, 0x0809_aabb_1234_8122),
        (0x9909_0002, 0x0809_aabb_1281_22c3),
        (0x9909_0003, 0xffff_ffff_8122_c344),
    ];
    for (word, value) in expected {
        let mut m = left_right(&[word, 0x0120_502d]); // daddu t2,t1,zero
        let mut control = copy(&m);
        for retired in 1..=2 {
            let mut guest = copy(&m);
            let mut oracle = copy(&m);
            let n = oracle.run_integer_ir(budget(retired)).run.retired;
            assert_eq!(n, retired);
            let actual = guest.run(budget(retired));
            assert_eq!(actual.retired, retired);
            assert_eq!(guest.cpu.gpr[9], value);
            assert_eq!(guest.cpu_stall.unwrap().pending, u32::from(retired == 1));
            assert_eq!(guest.cpu.time.ticks(), 2 * retired - 1);
            if retired == 2 {
                assert_eq!(guest.cpu.gpr[10], value);
            }
            assert_eq!(&guest.ram[0x2000..0x2004], &[0; 4]);
            assert_eq!(guest.state_digest(), oracle.state_digest());
        }
        // A successful run() alone could be ordinary fallback.
        let run = m.run_resident::<false>(&budget(2), 0).unwrap();
        assert_eq!(run.retired, 2);
        assert_eq!(run.completed_slot, Ok(None));
        assert_eq!(m.cpu.gpr[10], value);
        assert_eq!(m.cpu.time.ticks(), 3);
        assert_eq!(control.run_integer_ir(budget(2)).run.retired, 2);
        assert_eq!(m.state_digest(), control.state_digest());
    }
}

#[test]
fn paired_load_stops_between_lines_and_reads_the_live_second_line() {
    // The pair straddles a 16-byte data line. Either line can be dirty.
    let mut m = left_right(&[0x8909_000e, 0x9909_0011, 0x0120_502d]);
    m.ram[0x2010..0x2012].copy_from_slice(&[0x7f, 0xee]);
    for at in 1..=64 {
        let req = RunRequest {
            event_at: Some(GuestTime::from_ticks(at)),
            ..budget(3)
        };
        let mut guest = copy(&m);
        let mut oracle = copy(&m);
        assert_eq!(guest.run(req), oracle.run_integer_ir(req).run);
        assert_eq!(guest.state_digest(), oracle.state_digest(), "{at}");
        if at <= 2 {
            assert_eq!(guest.cpu.gpr[9], 0xffff_ffff_c344_5678);
            assert_eq!(guest.cpu.pc.0, ENTRY.0 + 4);
            assert_eq!(guest.cpu_stall.unwrap().pending, (2 - at) as u32);
        } else {
            assert_eq!(guest.cpu.gpr[9], 0xffff_ffff_c344_7fee);
        }
        let mut resumed = copy(&guest);
        assert_eq!(resumed.run(budget(3)), oracle.run_integer_ir(budget(3)).run);
        assert_eq!(resumed.cpu.gpr[10], 0xffff_ffff_c344_7fee);
        assert_eq!(
            resumed.state_digest(),
            oracle.state_digest(),
            "resumed at {at}"
        );
    }
    // Stop a real resident run after the first half, with the interlock
    // still owed. The second load must use the data visible on resume.
    assert_eq!(m.run_resident::<false>(&budget(1), 0).unwrap().retired, 1);
    assert_eq!(m.cpu.gpr[9], 0xffff_ffff_c344_5678);
    assert_eq!(m.cpu_stall.unwrap().pending, 1);
    let mut resumed = copy(&m);
    resumed.ram[0x2010..0x2012].copy_from_slice(&[0x88, 0x99]);
    let mut oracle = copy(&resumed);
    assert_eq!(resumed.run(budget(2)), oracle.run_integer_ir(budget(2)).run);
    assert_eq!(resumed.cpu.gpr[10], 0xffff_ffff_c344_8899);
    assert_eq!(resumed.state_digest(), oracle.state_digest());
}

#[test]
fn checked_merge_exits_keep_the_original_byte_address() {
    for (base, watch) in [
        (DATA.0, 0x2002),
        (DATA.0 + 16, 0x2012),
        (0xffff_ffff_a000_2000, 0),
        (0xffff_ffff_a000_2000, 0x2002),
        (0xffff_ffff_8100_2000, 0),
        (0x40_2000, 0),
    ] {
        for word in [0x8909_0003, 0x9909_0003] {
            let mut guest = left_right(&[0x2529_0001, word]);
            guest.cpu.gpr[8] = base;
            guest.cop0.as_mut().unwrap().watch_lo = watch;
            let mut oracle = copy(&guest);
            let batched = guest.run_resident::<false>(&budget(2), 0).unwrap();
            assert_eq!(batched.retired, 1);
            assert_eq!(oracle.run_integer_ir(budget(1)).run.retired, 1);
            assert_eq!(guest.state_digest(), oracle.state_digest());
            assert!(guest.run_resident::<false>(&budget(1), 0).is_none());
            assert_eq!(guest.state_digest(), oracle.state_digest());
            let report = guest.run(budget(1));
            assert_eq!(report, oracle.run_integer_ir(budget(1)).run);
            if watch != 0 {
                assert_eq!(
                    report.exit,
                    ExecutionExit::WatchpointDelivered {
                        address: VirtualAddress(base + 3),
                        access: Access::Load
                    }
                );
            }
            assert_eq!(guest.state_digest(), oracle.state_digest());
        }
    }
}

#[test]
fn second_load_rechecks_the_mapping_before_choosing_lanes() {
    let mut m = left_right(&[0x8909_0002, 0, 0x9909_0001]);
    m.cpu.gpr[8] = 0x0040_2000;
    let cop0 = m.cop0.as_mut().unwrap();
    cop0.status = 0;
    let tlb = &mut cop0.tlb;
    assert!(tlb.write_word(0, 1));
    assert!(tlb.write_word(10, 0x0040_202a));
    assert!(tlb.write_word(2, (2 << 6) | 0x1a)); // cached, valid, read-only
    assert!(tlb.write_word(3, 0));
    assert!(tlb.execute(TlbOperation::WriteIndexed));
    let mut oracle = copy(&m);
    assert_eq!(m.run_resident::<false>(&budget(2), 0).unwrap().retired, 2);
    assert_eq!(m.cpu.gpr[9], 0xffff_ffff_c344_5678);
    assert_eq!(oracle.run_integer_ir(budget(2)).run.retired, 2);
    assert_eq!(m.state_digest(), oracle.state_digest());

    for guest in [&mut m, &mut oracle] {
        let tlb = &mut guest.cop0.as_mut().unwrap().tlb;
        assert!(tlb.write_word(2, (2 << 6) | 0x18)); // invalidate the mapping
        assert!(tlb.execute(TlbOperation::WriteIndexed));
    }
    assert!(m.run_resident::<true>(&budget(1), 0).is_none());
    assert_eq!(m.state_digest(), oracle.state_digest());
    let report = m.run(budget(1));
    assert_eq!(
        report.exit,
        ExecutionExit::TlbFaultDelivered {
            address: VirtualAddress(0x0040_2001),
            access: Access::Load,
            fault: TlbFault::Invalid,
        }
    );
    assert_eq!(report, oracle.run_integer_ir(budget(1)).run);
    assert_eq!(m.cpu.gpr[9], 0xffff_ffff_c344_5678);
    assert_eq!(m.state_digest(), oracle.state_digest());
}

#[test]
fn aliased_base_zero_and_branch_slot_see_the_right_value() {
    for op in [0x9908_0000, 0x8900_0001, 0x8909_0001] {
        for (branch, taken) in [(0x1000_0002, true), (0x5400_0002, false)] {
            let mut m = left_right(&[branch, op, 0x2403_1111, 0x2403_2222, 0]);
            let mut oracle = copy(&m);
            // Start both instructions in a single resident run. Separate
            // requests could step the branch and its slot ordinarily.
            let run = m.run_resident::<false>(&budget(2), 0).unwrap();
            assert_eq!(run.retired, 2);
            assert_eq!(oracle.run_integer_ir(budget(2)).run.retired, 2);
            assert_eq!(m.state_digest(), oracle.state_digest());
            assert_eq!(m.cpu.gpr[3], if taken { 0 } else { 0x1111 });
            assert_eq!(m.run(budget(1)), oracle.run_integer_ir(budget(1)).run);
            assert_eq!(m.state_digest(), oracle.state_digest());
            assert_eq!(m.cpu.gpr[3], 0x2222);
            assert_eq!(m.cpu.gpr[0], 0);
            assert_eq!(
                m.cpu.gpr[8],
                if taken && op == 0x9908_0000 {
                    0xffff_ffff_8000_2081
                } else {
                    DATA.0
                }
            );
            assert_eq!(
                m.cpu.gpr[9],
                if taken && op == 0x8909_0001 {
                    0x22c3_4478
                } else {
                    PRIOR
                }
            );
        }
    }
}
