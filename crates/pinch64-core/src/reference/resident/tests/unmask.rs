// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;
use crate::rsp::Rsp;

const STATUS: u32 = 0x4089_6000; // mtc0 t1, Status
const CAUSE: u32 = 0x4089_6800; // mtc0 t1, Cause
const CLEAR: u32 = 0x4080_6800; // mtc0 zero, Cause
const FIRST: u32 = 0x3484_0001; // ori a0, a0, 1
const SECOND: u32 = 0x3484_0002; // ori a0, a0, 2
const WRITE: VirtualAddress = VirtualAddress(ENTRY.0 + 28);

fn pending_sp(write: u32, next: u32) -> Machine {
    let mut words = [0; 16];
    words[7..10].copy_from_slice(&[write, next, SECOND]);
    let mut m = warm(&words);
    m.cpu.pc = WRITE;
    m.cpu.gpr[9] = 0x401;
    let cop0 = m.cop0.as_mut().unwrap();
    cop0.status = 0x400;
    let mi = m.mi.get_or_insert_with(MipsInterface::default);
    assert!(mi.write_word(PhysicalAddress(0x0430_000c), 2)); // enable SP
    let rsp = m.rsp.get_or_insert_with(Rsp::default);
    assert!(rsp.write_reg(Rsp::SP_STATUS, 0x10)); // set interrupt
    assert!(m.rcp_interrupt_requested());
    m
}

#[test]
fn already_pending_sp_allows_one_marker_after_status_but_none_after_eret() {
    // Accu64 SYE1, pending IE control and long pre-ERET tails.
    for eret in [true, false] {
        let mut m = pending_sp(if eret { 0x4200_0018 } else { STATUS }, FIRST);
        if eret {
            let cop0 = m.cop0.as_mut().unwrap();
            cop0.status = 0x403; // IM2, EXL and IE
            cop0.epc = VirtualAddress(WRITE.0 + 4);
        }
        let report = m.run(budget(6));
        assert_eq!(report.exit, ExecutionExit::InterruptDelivered);
        assert_eq!(m.cpu.gpr[4], u64::from(!eret));
        assert_eq!(report.retired, if eret { 1 } else { 2 });
        let cop0 = m.cop0.as_ref().unwrap();
        assert_eq!(cop0.epc.0, WRITE.0 + if eret { 4 } else { 8 });
        assert_eq!(cop0.cause(true), 0x400); // BD clear
        assert_eq!(cop0.status, 0x403);
    }
}

#[test]
fn clearing_a_software_request_can_beat_delivery_only_without_an_intervening_nop() {
    // Pinned nemu64-test COP0Hazard cases for IP0.
    for gap in [0, 1] {
        let mut words = [CAUSE, 0, 0, FIRST];
        words[1 + gap] = CLEAR;
        let mut m = warm(&words);
        m.cop0.as_mut().unwrap().status = 0x101;
        m.cpu.gpr[9] = 0x100;
        let report = m.run(budget(4));
        let cop0 = m.cop0.as_ref().unwrap();
        if gap == 0 {
            assert_eq!(report.exit, ExecutionExit::BudgetExhausted);
            assert_eq!(m.cpu.gpr[4], 1);
            assert_eq!(cop0.cause(false), 0);
        } else {
            assert_eq!(report.exit, ExecutionExit::InterruptDelivered);
            assert_eq!(report.retired, 2);
            assert_eq!(cop0.epc.0, ENTRY.0 + 8);
            assert_eq!(cop0.cause(false), 0x100);
        }
    }
}

#[test]
fn the_successor_survives_stops_and_restore_in_either_engine() {
    let initial = pending_sp(STATUS, FIRST);
    let mut control = copy(&initial);
    let final_run = control.run_integer_ir(budget(6)).run;
    assert_eq!(
        final_run,
        RunReport {
            exit: ExecutionExit::InterruptDelivered,
            retired: 2
        }
    );
    for cut in 0..=3 {
        let at = GuestTime::from_ticks(cut);
        let req = RunRequest {
            event_at: Some(at),
            ..budget(6)
        };
        let mut m = copy(&initial);
        let mut ir = copy(&initial);
        let part = m.run(req);
        assert_eq!(part.exit, ExecutionExit::EventDue { at });
        assert_eq!(part, ir.run_integer_ir(req).run);
        assert_eq!(m.state_digest(), ir.state_digest());
        let saved = crate::Snapshot::from_bytes(&m.snapshot_bytes(), &m).unwrap();
        let mut restored = Machine::new(ENTRY);
        restored.restore(&saved);
        let left = restored.run(budget(6));
        assert_eq!(left.exit, ExecutionExit::InterruptDelivered);
        assert_eq!(part.retired + left.retired, 2);
        assert_eq!(restored.state_digest(), control.state_digest());
        #[cfg(feature = "native-cpu")]
        {
            let mut jit = crate::reference::native::NativeCpu::default();
            assert_eq!(m.run_native(budget(6), &mut jit), left);
            assert_eq!(m.state_digest(), control.state_digest());
        }
    }
}

#[test]
fn a_branch_as_the_successor_leaves_its_slot_pending_for_interrupt_entry() {
    let mut m = pending_sp(STATUS, 0x1000_0002); // beq zero, zero, +2
    let run = m.run(budget(4));
    assert_eq!(run.exit, ExecutionExit::InterruptDelivered);
    assert_eq!(run.retired, 2);
    assert_eq!(m.cpu.gpr[4], 0);
    let cop0 = m.cop0.as_ref().unwrap();
    assert_eq!(cop0.epc.0, WRITE.0 + 4);
    assert_eq!(cop0.cause(true), 0x8000_0400); // BD
}

#[test]
fn count_refill_and_pc_stops_do_not_consume_the_successor() {
    let mut m = pending_sp(STATUS, 0x400a_4800); // mfc0 t2, Count
    let next = VirtualAddress(WRITE.0 + 4);
    m.icache
        .as_mut()
        .unwrap()
        .hit_invalidate(next, PhysicalAddress(0x1020));
    let stop = RunRequest {
        stop_at: Some(next),
        ..budget(2)
    };
    assert_eq!(m.run(stop).exit, ExecutionExit::ReachedPc);
    assert_eq!(m.cpu.time.ticks(), 1);
    let at = GuestTime::from_ticks(20);
    assert_eq!(
        m.run(RunRequest {
            event_at: Some(at),
            ..budget(2)
        }),
        RunReport {
            exit: ExecutionExit::EventDue { at },
            retired: 0
        }
    );
    assert_eq!(m.cpu.gpr[10], 0);
    let bytes = m.snapshot_bytes();
    let mut restored = Machine::new(ENTRY);
    restored.restore(&crate::Snapshot::from_bytes(&bytes, &m).unwrap());
    assert_eq!(
        restored.run(budget(3)),
        RunReport {
            exit: ExecutionExit::InterruptDelivered,
            retired: 1
        }
    );
    // The Status write takes two clocks. Fill for 44, then sample.
    assert_eq!(restored.cpu.gpr[10], 23);
    assert_eq!(restored.cop0.as_ref().unwrap().epc.0, WRITE.0 + 8);
}

#[test]
fn reasserting_the_pending_request_does_not_defer_it_twice() {
    let mut m = pending_sp(STATUS, STATUS);
    assert_eq!(
        m.run(budget(6)),
        RunReport {
            exit: ExecutionExit::InterruptDelivered,
            retired: 2
        }
    );
    assert_eq!(m.cop0.as_ref().unwrap().epc.0, WRITE.0 + 8);
    assert_eq!(m.cpu.gpr[4], 0);
}

#[test]
fn a_pending_line_can_be_masked_by_the_successor() {
    let mut m = pending_sp(STATUS, 0x4080_6000); // mtc0 zero, Status
    assert_eq!(m.run(budget(3)).exit, ExecutionExit::BudgetExhausted);
    assert_eq!(m.cpu.gpr[4], 2);
    assert!(m.rcp_interrupt_requested());
    assert_eq!(m.cop0.as_ref().unwrap().status, 0);
}

#[test]
fn a_new_timer_assertion_in_the_write_stall_keeps_ordinary_delivery() {
    let mut m = warm(&[STATUS, FIRST, SECOND]);
    m.cop0.as_mut().unwrap().compare = 1; // first increment at tick two
    m.cpu.gpr[9] = 0x8001;
    assert_eq!(
        m.run(budget(3)),
        RunReport {
            exit: ExecutionExit::InterruptDelivered,
            retired: 1
        }
    );
    assert_eq!(m.cpu.gpr[4], 0);
    assert_eq!(m.cop0.as_ref().unwrap().epc.0, ENTRY.0 + 4);
}

#[test]
fn a_synchronous_exception_in_the_successor_clears_the_delay() {
    let mut m = pending_sp(STATUS, 0x0000_000c); // syscall
    assert_eq!(
        m.run(budget(4)),
        RunReport {
            exit: ExecutionExit::SoftwareExceptionDelivered {
                exception: SoftwareException::Syscall
            },
            retired: 1
        }
    );
    let cop0 = m.cop0.as_ref().unwrap();
    assert_eq!(cop0.epc.0, WRITE.0 + 4);
    assert_eq!(cop0.cause(true), 0x420);
    assert!(!m.cpu_stall.unwrap().interrupt_delay);
}

#[test]
fn a_delayed_interrupt_is_distinct_from_an_ordinary_pending_line() {
    let mut m = pending_sp(STATUS, FIRST);
    assert_eq!(m.run(budget(1)).retired, 1);
    assert!(m.cpu_stall.unwrap().interrupt_delay);
    let mut ordinary = copy(&m);
    ordinary.cpu_stall.as_mut().unwrap().interrupt_delay = false;
    assert_ne!(ordinary.state_digest(), m.state_digest());
    assert_eq!(ordinary.run(budget(2)).retired, 0);
    m.cop0.as_mut().unwrap().status = 0;
    assert!(matches!(
        crate::Snapshot::from_bytes(&m.snapshot_bytes(), &m),
        Err(crate::SnapshotError::InvalidState)
    ));
}
