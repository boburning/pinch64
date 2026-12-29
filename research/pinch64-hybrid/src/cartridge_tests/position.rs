// SPDX-License-Identifier: GPL-3.0-or-later

//! Count the authored words on each path from the actual handover. In
//! particular neither a request budget nor the C count gives this number.

use super::{
    CODE, CartridgeCpu, ExecutionExit, GUEST, PhysicalAddress, STOP, VirtualAddress, boot, budget,
    payload, stopped, until,
};
use pinch64_hybrid_machine::{Access, Position, SoftwareException, TlbFault};

pub(super) fn at(retired: u64, faults: u64) -> Position {
    Position { retired, faults }
}

#[test]
fn a_slot_before_takeover_and_an_annulled_slot_count_nothing() {
    let mut m = boot(GUEST);
    assert_eq!(m.run(until(CODE + 24)).exit, ExecutionExit::ReachedPc);
    let mut c = CartridgeCpu::request(m).unwrap();
    assert_eq!(c.position(), at(0, 0));
    // The exact CPU finishes the pending MFC0. Only the last SW and LW
    // retire under the runtime, even within this one request.
    assert_eq!(c.run(budget(20)), stopped(3));
    assert_eq!(c.position(), at(2, 0));
    assert_eq!(c.run(budget(1)), stopped(0));
    assert_eq!(c.position(), at(2, 0));

    let mut c = payload(&[
        0x5400_0002, // BNEL zero, zero: annul the syscall
        0x0000_000c,
        0x0c00_4005, // JAL entry + 20
        0x2410_002a, // a C slot across the budget
        STOP,
        0x4011_7800, // MFC0 s1, PRId
        STOP,
    ]);
    assert_eq!(c.run(budget(2)).retired, 3);
    assert_eq!(c.observe_cpu().register(16), Some(42));
    assert_eq!(c.position(), at(3, 0));
    assert_eq!(c.run(budget(20)), stopped(1));
    assert_eq!(c.observe_cpu().register(17), Some(0x0b22));
    assert_eq!(c.position(), at(4, 0));
    assert_eq!(c.stats().retired, 3);
}

#[test]
fn a_slot_fault_and_nested_syscalls_share_one_retirement_count() {
    let words = [
        0x3c08_8000, // t0 = KSEG0
        0x2409_000c, // syscall
        0xad09_0180, // install it at the general vector
        0x1000_0002,
        0x8d10_0001, // unaligned LW in the slot
        STOP,
    ];
    let mut c = payload(&words);
    let exact = c.snapshot_bytes().unwrap();
    let log = super::bus::record(&mut c);
    assert_eq!(
        c.run(budget(20)).exit,
        ExecutionExit::AddressErrorDelivered {
            address: VirtualAddress(0xffff_ffff_8000_0001),
            access: Access::Load,
        }
    );
    assert_eq!(c.exception_registers().epc.0, CODE + 12);
    assert_ne!(c.exception_registers().cause & (1 << 31), 0);
    assert_eq!(c.position(), at(4, 1));
    let first = c.snapshot_bytes().unwrap();
    assert!(c.checkpoint_bus_log());
    for fault in 2..=3 {
        assert_eq!(c.observe_cpu().pc.0, 0xffff_ffff_8000_0180);
        assert_eq!(
            c.run(budget(1)).exit,
            ExecutionExit::SoftwareExceptionDelivered {
                exception: SoftwareException::Syscall
            }
        );
        assert_eq!(c.position(), at(4, fault));
    }
    let end = c.state_digest();
    assert!(c.restore(&first[..first.len() - 1]).is_err());
    assert!(c.reset(boot(GUEST)).is_err());
    assert_eq!(c.position(), at(4, 3));
    c.restore(&first).unwrap();
    assert_eq!(c.stats().retired, 0);
    assert_eq!(c.position(), at(4, 1));
    for fault in 2..=3 {
        assert_eq!(c.run(budget(50)).retired, 0);
        assert_eq!(c.position(), at(4, fault));
    }
    assert_eq!(c.state_digest(), end);
    let (id, bytes, _) = super::bus::finish(&mut c, log);
    let work = id.replay(&bytes[..]).unwrap();
    assert_eq!(
        (
            work.interpreted + work.stepped,
            work.faults,
            work.checkpoints
        ),
        (4, 5, 3)
    );
    let build = super::functions::prepare(super::LOAD, &words);
    let replay = id.replay_with_functions(&bytes[..], build).unwrap();
    assert!(replay.compiled > 0);
    assert_eq!(replay.compiled + replay.interpreted + replay.stepped, 4);
    assert_eq!((replay.faults, replay.checkpoints), (5, 3));
    c.restore(&exact).unwrap();
    assert_eq!(c.position(), at(0, 0));
    c.restore(&first).unwrap();
    c.reset(boot(&words)).unwrap();
    assert_eq!(c.position(), at(0, 0));
}

#[test]
fn a_fetch_miss_follows_the_retired_jump_and_its_slot() {
    let mut c = payload(&[
        0x3c08_0020, // unmapped user page
        0x0100_0008, // JR t0
        0x2410_002a,
        STOP,
    ]);
    let log = super::bus::record(&mut c);
    assert_eq!(
        c.run(budget(20)).exit,
        ExecutionExit::TlbFaultDelivered {
            address: VirtualAddress(0x0020_0000),
            access: Access::Fetch,
            fault: TlbFault::Miss,
        }
    );
    assert_eq!(c.observe_cpu().register(16), Some(42));
    assert_eq!(c.exception_registers().epc.0, 0x0020_0000);
    assert_eq!(c.position(), at(3, 1));
    let (id, _, _) = super::bus::finish(&mut c, log);
    assert_eq!(id.at, at(3, 1));
}

#[test]
fn execution_exceptions_leave_the_faulting_word_out() {
    use ExecutionExit::{
        ArithmeticOverflowDelivered, Cop0UnusableDelivered, Cop1UnusableDelivered,
        Cop2UnusableDelivered, FloatingPointExceptionDelivered, ReservedInstructionDelivered,
    };
    // Map the payload at 0x00200000, then select user mode in the JR
    // slot. MFC0 is the first user word, 12 words into the same page.
    let user = [
        0x4080_0000,
        0x4080_2800,
        0x4080_1800, // Index, PageMask, EntryLo1
        0x3c04_0020,
        0x4084_5000, // EntryHi
        0x2408_0412,
        0x4088_1000,
        0x4200_0002, // EntryLo0, TLBWI
        0x2484_0030,
        0x2408_0010,
        0x0080_0008,
        0x4088_6000,
        0x4002_6000,
    ];
    let addi = [0x3c08_7fff, 0x3508_ffff, 0x2108_0001]; // INT_MAX + 1
    let reserved = 0x7000_0000;
    for (words, count, exception) in [
        (user.as_slice(), 12, Cop0UnusableDelivered),
        (&[0x4080_6000, 0x4402_0000], 1, Cop1UnusableDelivered),
        (&[0x4080_6000, 0x4802_0000], 1, Cop2UnusableDelivered),
        (&addi, 2, ArithmeticOverflowDelivered),
        (
            &[reserved],
            0,
            ReservedInstructionDelivered { word: reserved },
        ),
        (
            &crate::kernel_tests::halfway_program(0x80),
            8,
            FloatingPointExceptionDelivered,
        ),
    ] {
        let mut c = payload(words);
        assert_eq!(c.run(budget(20)).exit, exception);
        assert_eq!(c.position(), at(count, 1));
    }
}

#[test]
fn only_an_immediate_watch_faults_the_store() {
    // As in system_control/cop0_watch.rs, at EXL the store takes effect
    // and Watch arrives between instructions once Status clears EXL.
    for exl in [0, 2] {
        let mut c = payload(&[
            0x3c08_8002, // t0 = KSEG0 + 0x20000
            0xad00_0000, // clear the watched word
            0x2409_002a,
            0x3c0a_0002,
            0x354a_0001,
            0x408a_9000, // WatchLo, physical 0x20000, stores
            0x240b_0000 | exl,
            0x408b_6000, // Status
            0xad09_0000, // watched SW
            0x4080_6000, // clear EXL
            STOP,
        ]);
        let sink = super::bus::record(&mut c);
        assert_eq!(
            c.run(budget(20)).exit,
            ExecutionExit::WatchpointDelivered {
                address: VirtualAddress(0xffff_ffff_8002_0000),
                access: Access::Store,
            }
        );
        let (position, value) = if exl == 0 {
            (at(8, 1), 0)
        } else {
            (at(10, 0), 42)
        };
        assert_eq!(c.observe_word(PhysicalAddress(0x20000)), Some(value));
        assert_eq!(c.exception_registers().epc.0, CODE + 4 * position.retired);
        assert_eq!(c.position(), position);
        let (id, _, trace) = super::bus::finish(&mut c, sink);
        assert_eq!(id.at, position);
        let watches: Vec<_> = trace
            .iter()
            .filter_map(|(_, pos, event)| {
                matches!(event, pinch64_hybrid_machine::BusEvent::Watch).then_some(*pos)
            })
            .collect();
        if exl == 0 {
            assert!(watches.is_empty());
        } else {
            assert_eq!(watches, [at(10, 0)]);
        }
    }
}
