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
