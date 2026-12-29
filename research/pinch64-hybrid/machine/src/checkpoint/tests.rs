// SPDX-License-Identifier: GPL-3.0-or-later

//! Change one side of a comparison without changing the guest code or
//! relying on either CPU path to produce the expected differences.

use super::*;
use crate::{GuestTime, VirtualAddress, cop0::PendingWatch, tlb::TlbOperation};

fn machine() -> Machine {
    let mut m = Machine::new(VirtualAddress(0));
    m.cop0 = Some(Cop0::default());
    m
}

fn capture(m: &Machine) -> ReplayCheckpoint {
    ReplayCheckpoint::capture(m, Position::default())
}

fn difference(name: &str, expected: Option<u64>, observed: u64) -> RegisterDifference {
    RegisterDifference {
        name: name.to_owned(),
        expected,
        observed: Some(observed),
    }
}

#[test]
fn position_alone_can_diverge() {
    let m = machine();
    let before = capture(&m);
    for position in [
        Position {
            retired: 1,
            faults: 0,
        },
        Position {
            retired: 0,
            faults: 1,
        },
    ] {
        let later = ReplayCheckpoint::capture(&m, position);
        assert_eq!(
            before.compare(&later),
            Err(ReplayMismatch {
                expected_position: Position::default(),
                observed_position: position,
                registers: vec![],
                rdram_page_offsets: vec![],
            })
        );
    }
}

#[test]
fn sampled_lines_and_time_leave_software_interrupts_and_pending_watch_visible() {
    let mut m = machine();
    let before = capture(&m);
    m.cpu.time = GuestTime::from_ticks(99);
    m.cop0.as_mut().unwrap().cause = 0xfc00;
    before.compare(&capture(&m)).unwrap();

    let c = m.cop0.as_mut().unwrap();
    c.cause |= 0x300; // Both software inputs are CPU-writable.
    c.watch_pending = Some(PendingWatch {
        address: VirtualAddress(u64::MAX),
        store: false,
    });
    let read = capture(&m);
    assert_eq!(
        before.compare(&read).unwrap_err().registers,
        [
            difference("Cause", Some(0), 0x300),
            difference("watch address", None, u64::MAX),
            difference("watch store", None, 0),
        ]
    );
    m.cop0
        .as_mut()
        .unwrap()
        .watch_pending
        .as_mut()
        .unwrap()
        .store = true;
    assert_eq!(
        read.compare(&capture(&m)).unwrap_err().registers,
        [difference("watch store", Some(0), 1),]
    );
}

#[test]
fn raw_registers_survive_at_full_width() {
    let mut m = machine();
    let before = capture(&m);
    m.hi_lo.hi = 1 << 63;
    m.hi_lo.lo = 1 << 61;
    m.cop2_latch = 1 << 60;
    let (fpr, fcsr) = m.cop1.registers_and_fcsr();
    *fcsr = 4;
    let mut expected = vec![
        difference("hi", Some(0), 1 << 63),
        difference("lo", Some(0), 1 << 61),
        difference("cop2 latch", Some(0), 1 << 60),
        difference("fcsr", Some(0), 4),
    ];
    for (i, raw) in fpr.iter_mut().enumerate() {
        *raw = 0x7ff8_0000_0000_0000 + i as u64; // distinct NaN payloads
        expected.push(difference(&format!("f{i}"), Some(0), *raw));
        if i > 0 {
            m.cpu.gpr[i] = (i as u64) << 56;
            expected.push(difference(&format!("r{i}"), Some(0), m.cpu.gpr[i]));
        }
    }
    expected.sort_by(|a, b| a.name.cmp(&b.name));
    assert_eq!(
        before.compare(&capture(&m)).unwrap_err().registers,
        expected
    );
}

#[test]
fn absent_entries_and_both_wired_stages_are_distinct() {
    let mut m = machine();
    assert!(m.cop0.as_mut().unwrap().tlb.write_word(0, 31));
    let before = capture(&m);
    let t = &mut m.cop0.as_mut().unwrap().tlb;
    assert!(t.execute(TlbOperation::WriteIndexed));
    assert!(t.write_word(6, 7));
    let written = capture(&m);
    assert_eq!(
        before.compare(&written).unwrap_err().registers,
        [
            difference("Wired written", None, 7),
            difference("entry 31 hi", None, 0),
            difference("entry 31 lo0", None, 0),
            difference("entry 31 lo1", None, 0),
            difference("entry 31 mask", None, 0),
        ]
    );
    let t = &mut m.cop0.as_mut().unwrap().tlb;
    t.advance();
    assert!(t.write_word(6, 9));
    let pending = capture(&m);
    assert_eq!(
        written.compare(&pending).unwrap_err().registers,
        [
            difference("Random", Some(31), 30),
            difference("Wired pending", None, 7),
            difference("Wired written", Some(7), 9),
        ]
    );
    m.cop0.as_mut().unwrap().tlb.advance();
    let changes = pending.compare(&capture(&m)).unwrap_err();
    assert!(changes.registers.contains(&difference("Wired", Some(0), 7)));
    assert!(
        changes
            .registers
            .contains(&difference("Wired pending", Some(7), 9))
    );
}

#[test]
fn every_page_counts_in_both_directions() {
    let mut m = machine();
    m.ram = vec![0; 0x80_0000].into_boxed_slice();
    let before = capture(&m);
    for i in [0, 0xfff, 0x1000, 0x3f_ffff, 0x40_0000, 0x7f_ffff] {
        m.ram[i] = 1;
    }
    let changes = before.compare(&capture(&m)).unwrap_err();
    assert!(changes.registers.is_empty());
    assert_eq!(
        changes.rdram_page_offsets,
        [0, 0x1000, 0x3f_f000, 0x40_0000, 0x7f_f000]
    );
    m.ram = vec![0; 0x40_0000].into_boxed_slice();
    let small = capture(&m);
    let missing: Vec<_> = (0x40_0000..0x80_0000).step_by(4096).collect();
    assert_eq!(
        before.compare(&small).unwrap_err().rdram_page_offsets,
        missing
    );
    assert_eq!(
        small.compare(&before).unwrap_err().rdram_page_offsets,
        missing
    );
}
