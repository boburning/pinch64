// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;

const FORWARD: [u32; 6] = [
    0x1000_0002, // b product
    0x2409_0003, // addiu t1, zero, 3 (slot)
    0x2409_0063, // skipped
    0x0129_0019, // product: multu t1, t1
    0x0000_5012, // mflo t2
    0x254b_0001, // addiu t3, t2, 1
];

#[test]
fn two_cold_entries_stay_in_one_run() {
    let mut guest = warm(&FORWARD);
    let mut control = copy(&guest);
    let mut visits = Vec::new();
    let batch = guest
        .run_resident_until::<true>(&budget(5), 0, |pc| {
            visits.push(pc);
            true
        })
        .unwrap();
    assert_eq!(batch.retired, 5);
    assert_eq!(batch.completed_slot, Ok(None));
    assert_eq!(
        visits,
        [VirtualAddress(ENTRY.0 + 12), VirtualAddress(ENTRY.0 + 16)]
    );
    assert_eq!(guest.cpu.pc.0, ENTRY.0 + 24);
    assert_eq!(&guest.cpu.gpr[9..=11], &[3, 9, 10]);
    assert_eq!(guest.cpu.time.ticks(), 9);
    assert_eq!(guest.cpu_stall.unwrap().pending, 0);
    assert_eq!(control.run_integer_ir(budget(5)).run.retired, 5);
    assert_eq!(guest.state_digest(), control.state_digest());
}

#[test]
fn a_live_entry_or_a_cut_keeps_the_product_wait_pending() {
    // The first entry is cold. Refuse the second, or end before its
    // first instruction. A cut cannot spend the next visit early.
    for (limit, at, visits) in [(3, None, 1), (5, Some(6), 1), (5, None, 2)] {
        let mut guest = warm(&FORWARD);
        let mut oracle = copy(&guest);
        let request = RunRequest {
            event_at: at.map(GuestTime::from_ticks),
            ..budget(limit)
        };
        let mut calls = 0;
        let batch = guest
            .run_resident_until::<true>(&request, 0, |pc| {
                calls += 1;
                pc.0 == ENTRY.0 + 12
            })
            .unwrap();
        assert_eq!(batch.retired, 3);
        assert_eq!(batch.completed_slot, Ok(None));
        assert_eq!(calls, visits);
        assert_eq!(guest.cpu.pc.0, ENTRY.0 + 16);
        assert_eq!(guest.cpu.time.ticks(), 3);
        assert_eq!(guest.cpu_stall.unwrap().pending, 4);
        assert_eq!(oracle.run_integer_ir(budget(3)).run.retired, 3);
        assert_eq!(guest.state_digest(), oracle.state_digest());
    }
}

#[cfg(feature = "native-cpu")]
#[test]
fn a_timer_due_during_the_wait_precedes_the_next_block() {
    let mut guest = warm(&FORWARD);
    let cop0 = guest.cop0.as_mut().unwrap();
    cop0.compare = 3; // Tick six, with one multiply clock still owing.
    cop0.status = 0x8001;
    let mut expected = copy(&guest);
    let report = guest.run_native(budget(5), &mut crate::NativeCpu::default());
    assert_eq!(report, expected.run_integer_ir(budget(5)).run);
    assert_eq!(report.exit, ExecutionExit::InterruptDelivered);
    assert_eq!(report.retired, 3);
    assert_eq!(guest.cpu.time.ticks(), 7);
    assert_eq!(guest.cpu.gpr[10], 0);
    assert_eq!(guest.cop0.as_ref().unwrap().epc.0, ENTRY.0 + 16);
    assert_eq!(guest.state_digest(), expected.state_digest());
}

#[test]
fn a_backward_slot_is_left_to_the_loop_engine() {
    let mut guest = warm(&[0x2529_0001, 0x1000_fffe, 0x254a_0001]);
    let batch = guest
        .run_resident_until::<true>(&budget(8), 0, |_| panic!("loop before block"))
        .unwrap();
    assert_eq!(batch.retired, 3);
    assert_eq!(batch.completed_slot.unwrap().unwrap().resume_pc, ENTRY);
}

#[cfg(feature = "native-cpu")]
#[test]
fn native_misses_leave_exact_events_and_restorable_debt() {
    for tick in 1..=9 {
        let mut guest = warm(&FORWARD);
        let mut expected = copy(&guest);
        let mut engine = crate::NativeCpu::default();
        let request = RunRequest {
            event_at: Some(GuestTime::from_ticks(tick)),
            ..budget(5)
        };
        let before = guest.run_native(request, &mut engine);
        assert_eq!(before, expected.run_integer_ir(request).run);
        assert_eq!(
            before.retired,
            match tick {
                1 | 2 => tick,
                3..=7 => 3,
                8 => 4,
                _ => 5,
            }
        );
        assert_eq!(guest.cpu.time.ticks(), tick);
        let debt = if (3..7).contains(&tick) { 7 - tick } else { 0 };
        assert_eq!(u64::from(guest.cpu_stall.unwrap().pending), debt);
        assert_eq!(guest.state_digest(), expected.state_digest());
        let mut restored = copy(&guest);
        let remaining = budget(5 - before.retired);
        let end = expected.run_integer_ir(remaining).run;
        assert_eq!(guest.run_native(remaining, &mut engine), end);
        engine.restart();
        assert_eq!(restored.run_native(remaining, &mut engine), end);
        for m in [&guest, &restored] {
            assert_eq!(m.cpu.time.ticks(), 9);
            assert_eq!(&m.cpu.gpr[9..=11], &[3, 9, 10]);
            assert_eq!(m.state_digest(), expected.state_digest());
        }
    }
}
