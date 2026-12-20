// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;

fn ready_for_resident_run(start: &Machine) -> Machine {
    let mut guest = copy(start);
    // Snapshots omit the scheduler's derived deadlines. A direct call
    // here bypasses the ordinary first tick that rebuilds them.
    guest.device_deadlines = guest.next_device_deadlines();
    guest
}

#[test]
fn register_loop_stays_resident_across_both_taken_slots() {
    let mut start = warm(&[
        0x2529_0001, // addiu t1, t1, 1
        0x254a_0002, // addiu t2, t2, 2
        0x256b_0003, // addiu t3, t3, 3
        0x152c_fffc, // bne t1, t4, start
        0x25ad_0005, // addiu t5, t5, 5 (no preceding store)
    ]);
    start.cpu.gpr[12] = 3;

    let mut oracle = copy(&start);
    for n in 1..=15 {
        assert_eq!(oracle.run_integer_ir(budget(1)).run.retired, 1);
        for event in [false, true] {
            if event && n == 1 {
                continue; // ordinary stepping owns a one-clock window
            }
            let request = RunRequest {
                event_at: event.then(|| GuestTime::from_ticks(n + 1)),
                ..budget(if event { 20 } else { n })
            };
            let mut guest = ready_for_resident_run(&start);
            let run = guest.run_resident::<false>(&request, 0).unwrap();
            assert_eq!(run.retired, n);
            assert_eq!(run.completed_slot, Ok(None));
            assert_eq!(guest.cpu.time.ticks(), n);
            assert_eq!(guest.cpu.gpr[9], n.div_ceil(5));
            assert_eq!(guest.cpu.gpr[13], n / 5 * 5);
            assert_eq!(guest.state_digest(), oracle.state_digest());
        }
    }
    assert_eq!(oracle.cpu.pc, VirtualAddress(ENTRY.0 + 20));

    let run = start.run_resident::<true>(&budget(15), 0).unwrap();
    assert_eq!(run.retired, 5);
    assert_eq!(run.completed_slot.unwrap().unwrap().resume_pc, ENTRY);
}

#[test]
fn load_slot_interlock_precedes_the_next_lap() {
    let mut start = warm(&[
        0x252a_0007, // addiu t2, t1, 7
        0x1000_fffe, // beq zero, zero, start
        0x8d09_0000, // lw t1, 0(t0)
    ]);
    start
        .cached_data_line(DATA, WORD, Access::Store)
        .unwrap()
        .write(WORD, &23u32.to_be_bytes());
    for (retired, ticks, pending, value) in [(3, 3, 1, 7), (4, 5, 0, 30)] {
        let mut guest = ready_for_resident_run(&start);
        let mut oracle = copy(&start);
        let run = guest.run_resident::<false>(&budget(retired), 0).unwrap();
        assert_eq!(run.retired, retired);
        assert_eq!(run.completed_slot, Ok(None));
        assert_eq!(guest.cpu.time.ticks(), ticks);
        assert_eq!(guest.cpu_stall.unwrap().pending, pending);
        assert_eq!(guest.cpu.gpr[10], value);
        assert_eq!(oracle.run_integer_ir(budget(retired)).run.retired, retired);
        assert_eq!(guest.state_digest(), oracle.state_digest());
    }
}

#[test]
fn idle_and_all_four_store_shapes_still_return_the_taken_edge() {
    // Only test dispatch here. The store-loop executor checks the data
    // address and validates every instruction before admitting a lap.
    for (body, last, slot) in [
        (3, 0, 0),                     // idle hint
        (3, 0xa109_0000, 0x2508_0001), // sb before branch, addiu in slot
        (5, 0xa509_0000, 0x2508_0002), // sh before branch
        (3, 0xfd09_0000, 0x2508_0008), // sd before branch
        (4, 0x2508_0002, 0xa509_fffe), // sh in slot
    ] {
        let mut words = vec![0; body - 1];
        let branch = 0x1000_0000 | (0xffff - body as u32);
        words.extend([last, branch, slot]);
        let mut guest = warm(&words);
        let run = guest.run_resident::<false>(&budget(20), 0).unwrap();
        let edge = run.completed_slot.unwrap().unwrap();
        assert_eq!(run.retired, words.len() as u64);
        assert_eq!(edge.branch_pc, VirtualAddress(ENTRY.0 + 4 * body as u64));
        assert_eq!(edge.resume_pc, ENTRY);
        assert_eq!(guest.idle_hint, slot == 0);
    }
}

#[test]
fn equality_branches_preserve_the_slot_or_its_annul_clock_at_a_cut() {
    // t1 and t2 differ only above bit 31 in the unequal cases. The
    // target skips the instruction immediately after the slot.
    for (word, equal, taken, annul) in [
        (0x112a_0002, true, true, false), // beq t1, t2, +2
        (0x112a_0002, false, false, false),
        (0x152a_0002, true, false, false), // bne
        (0x152a_0002, false, true, false),
        (0x512a_0002, true, true, false), // beql
        (0x512a_0002, false, false, true),
        (0x552a_0002, true, false, true), // bnel
        (0x552a_0002, false, true, false),
    ] {
        let mut start = warm(&[
            0x240c_0001, // addiu t4, zero, 1
            word,
            0x258c_0004, // addiu t4, t4, 4 (slot)
            0x258c_0008, // addiu t4, t4, 8
            0x258c_0010, // addiu t4, t4, 16
        ]);
        start.cpu.gpr[9] = 0x1_0000_0007;
        start.cpu.gpr[10] = if equal { start.cpu.gpr[9] } else { 7 };
        let resume = VirtualAddress(ENTRY.0 + if taken { 16 } else { 12 });
        for request in [
            budget(2),
            RunRequest {
                event_at: Some(GuestTime::from_ticks(3)),
                ..budget(10)
            },
        ] {
            let mut oracle = copy(&start);
            let mut guest = ready_for_resident_run(&start);
            let run = guest.run_resident::<false>(&request, 0).unwrap();
            assert_eq!(run.retired, 2);
            assert_eq!(guest.cpu.time.ticks(), 2);
            assert_eq!(guest.cpu.gpr[12], 1);
            assert_eq!(guest.cpu_stall.unwrap().pending, u32::from(annul));
            if annul {
                assert_eq!(guest.cpu.pc, resume);
                assert_eq!(guest.cpu.delay_slot, None);
            } else {
                assert_eq!(guest.cpu.pc.0, ENTRY.0 + 8);
                assert_eq!(guest.cpu.delay_slot.unwrap().resume_pc, resume);
            }
            assert_eq!(oracle.run_integer_ir(budget(2)).run.retired, 2);
            assert_eq!(guest.state_digest(), oracle.state_digest());

            let saved = crate::Snapshot::from_bytes(&guest.snapshot_bytes(), &guest).unwrap();
            let mut restored = Machine::new(ENTRY);
            restored.restore(&saved);
            assert_eq!(
                restored.run(budget(1)),
                oracle.run_integer_ir(budget(1)).run
            );
            assert_eq!(
                restored.cpu.pc.0,
                if annul { ENTRY.0 + 16 } else { resume.0 }
            );
            assert_eq!(restored.cpu.gpr[12], if annul { 9 } else { 5 });
            assert_eq!(restored.cpu.time.ticks(), if annul { 4 } else { 3 });
            assert_eq!(restored.state_digest(), oracle.state_digest());
        }
    }
}

#[test]
fn equality_branch_sees_the_completed_count_writeback() {
    let mut guest = warm(&[
        0,
        0x4009_4800, // mfc0 t1, Count
        0x0120_5021, // addu t2, t1, zero (issue sample)
        0x152a_0002, // bne t1, t2, +2 (later sample versus issue sample)
        0x252b_0002, // addiu t3, t1, 2 (slot)
        0x240b_0063, // skipped
        0,
    ]);
    let mut oracle = copy(&guest);
    assert_eq!(
        guest.run_resident::<false>(&budget(5), 0).unwrap().retired,
        5
    );
    assert_eq!(guest.cpu.pc.0, ENTRY.0 + 24);
    assert_eq!(&guest.cpu.gpr[9..=11], &[1, 0, 3]);
    assert_eq!(oracle.run_integer_ir(budget(5)).run.retired, 5);
    assert_eq!(guest.state_digest(), oracle.state_digest());
}

#[test]
fn same_line_equality_slots_retire_only_at_their_own_clock() {
    // The warm branch compares t1 and t2. The ordinary slot clobbers
    // t2, so comparing the updated operand would also change the target.
    for (word, dest, result) in [
        (0x112a_0002, 16, 8), // beq
        (0x152a_0002, 12, 8), // bne
        (0x512a_0002, 16, 8), // beql
        (0x552a_0002, 16, 7), // bnel (annul and retire the fallthrough)
    ] {
        let mut start = warm(&[
            0x2409_0007, // addiu t1, zero, 7
            word,
            0x254a_0001, // addiu t2, t2, 1 (slot)
            0x240b_0010, // addiu t3, zero, 16
            0,
        ]);
        start.cpu.gpr[10] = 7;
        // RAM now says add nine. The warm instruction still adds one.
        start.ram[0x1008..0x100c].copy_from_slice(&0x254a_0009u32.to_be_bytes());
        for cut in [
            budget(3),
            RunRequest {
                event_at: Some(GuestTime::from_ticks(4)),
                ..budget(10)
            },
        ] {
            let mut guest = ready_for_resident_run(&start);
            let mut oracle = copy(&start);
            let run = guest.run_resident::<false>(&cut, 0).unwrap();
            let annul = word >> 26 == 0x15;
            let n = if cut.event_at.is_some() && annul {
                2
            } else {
                3
            };
            assert_eq!(run.retired, n);
            assert_eq!(guest.cpu.gpr[10], result);
            if n == 2 {
                assert_eq!(guest.cpu.pc.0, ENTRY.0 + 12);
                assert_eq!(guest.cpu_stall.unwrap().pending, 1);
                assert_eq!(guest.cpu.time.ticks(), 2);
            } else {
                assert_eq!(guest.cpu.pc.0, ENTRY.0 + dest);
                assert_eq!(guest.cpu.time.ticks(), if annul { 4 } else { 3 });
            }
            assert_eq!(oracle.run_integer_ir(budget(n)).run.retired, n);
            assert_eq!(guest.state_digest(), oracle.state_digest());
        }
    }
}

#[test]
fn a_branch_at_the_end_of_a_page_fetches_its_cold_slot() {
    let mut guest = warm(&[0]);
    guest.cpu.pc = VirtualAddress(DATA.0 - 4);
    // Wrapping within the branch line would set t1 to one instead.
    guest.ram[0x1fe0..0x1fe4].copy_from_slice(&0x2409_0001u32.to_be_bytes());
    guest.ram[0x1ffc..0x2000].copy_from_slice(&0x1000_0002u32.to_be_bytes()); // beq zero, zero, +2
    guest.ram[0x2000..0x2004].copy_from_slice(&0x2409_0007u32.to_be_bytes()); // addiu t1, zero, 7
    guest.fetch_instruction(guest.cpu.pc).unwrap();

    let mut oracle = copy(&guest);
    let run = guest.run_resident::<false>(&budget(2), 0).unwrap();
    assert_eq!(run.retired, 2);
    assert_eq!(guest.cpu.gpr[9], 7);
    assert_eq!(guest.cpu.pc, VirtualAddress(DATA.0 + 8));
    assert_eq!(guest.cpu.time.ticks(), 2);
    assert_eq!(guest.cpu_stall.unwrap().pending, 44);
    assert_eq!(oracle.run_integer_ir(budget(2)).run.retired, 2);
    assert_eq!(guest.state_digest(), oracle.state_digest());
}
