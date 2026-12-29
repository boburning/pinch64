// SPDX-License-Identifier: GPL-3.0-or-later

//! Deliberately inconsistent CPU stories with valid framing, hashes,
//! checkpoints and separate receipts. The reader alone accepts each.

use super::{
    Arc, BusEvent, Cop0, CpuStall, Machine, Mutex, Output, Position, Recorder, VirtualAddress,
};
use crate::{ReplayCounts, ReplayDivergence, ReplayFailure, tlb::TlbOperation};

const PC: u64 = 0xffff_ffff_8000_1000;
const START: Position = Position {
    retired: 13,
    faults: 2,
};
const NEXT: Position = Position {
    retired: 14,
    faults: 2,
};

fn guest(word: u32) -> Machine {
    let mut m = Machine::with_ram(VirtualAddress(PC), 4 << 20);
    m.cop0 = Some(Cop0::default());
    m.cpu_stall = Some(CpuStall::default());
    m.ram[0x1000..0x1004].copy_from_slice(&word.to_be_bytes());
    m.cpu.gpr[8] = 0xffff_ffff_a400_0000; // SP
    m.cpu.gpr[9] = 0x1234_5678_9abc_def0;
    m
}

fn recording(write: impl FnOnce(&mut Recorder)) -> (crate::BusIdentity, Vec<u8>) {
    let output = Arc::new(Mutex::new(Vec::new()));
    let mut log = Recorder::new(Box::new(Output(output.clone()))).unwrap();
    write(&mut log);
    let id = log.finish().unwrap();
    let bytes = Arc::try_unwrap(output).unwrap().into_inner().unwrap();
    id.verify(&bytes[..], |_, _, _| {}).unwrap();
    (id, bytes)
}

fn run(write: impl FnOnce(&mut Recorder)) -> Result<ReplayCounts, ReplayDivergence> {
    let (id, bytes) = recording(write);
    id.replay(&bytes[..])
}

fn reject(word: u32, event: Option<BusEvent>) -> ReplayFailure {
    let m = guest(word);
    let failure = run(|log| {
        log.start(START, &m);
        log.checkpoint(START, &m);
        if let Some(event) = event {
            log.event(START, event);
        }
        log.checkpoint(NEXT, &m);
    })
    .unwrap_err();
    assert_eq!((failure.segment, failure.matched_checkpoints), (1, 1));
    assert_eq!((failure.pc, failure.at), (Some(VirtualAddress(PC)), START));
    failure.failure
}

#[test]
fn a_wrong_device_command_fails_at_the_access() {
    // SH drives the low word. Even changes outside the low half matter.
    let sh = 0xa509_0006;
    let source = 0x9abc_def0u32;
    let address = 0x0400_0006;
    for (pc, physical, width, value) in [
        (PC ^ (1 << 40), address, 2, source),
        (PC, address ^ 4, 2, source),
        (PC, address, 1, source),
        (PC, address, 2, source ^ 0x10000),
    ] {
        let store = BusEvent::Store {
            pc,
            physical,
            width,
            bytes: value.to_be_bytes().to_vec(),
        };
        let ReplayFailure::Input { recorded, .. } = reject(sh, Some(store.clone())) else {
            panic!()
        };
        assert_eq!(recorded.as_deref(), Some(&store));
    }
    // Missing read, wrong number of lanes, and a read the CPU never asks for.
    let read = || BusEvent::Load {
        pc: PC,
        physical: address,
        bytes: vec![0x12],
    };
    for (word, event) in [
        (0x9509_0006, None),
        (0x9509_0006, Some(read())),
        (0, Some(read())),
    ] {
        assert!(matches!(reject(word, event), ReplayFailure::Input { .. }));
    }
    let fetch = BusEvent::Fetch {
        pc: PC,
        physical: 0x1004,
        word: 0,
    };
    assert!(matches!(
        reject(0, Some(fetch)),
        ReplayFailure::Input { .. }
    ));
}

#[test]
fn random_and_the_full_cop0_source_come_from_the_cpu() {
    let source = 0x1234_5678_9abc_def0;
    let input = |random, value| BusEvent::Cop0 {
        pc: PC,
        time: 665,
        lines: 0x400,
        random,
        value,
    };
    for (word, event) in [
        (0x4009_0800, input(30, None)), // Random starts at 31
        (0x4089_4800, input(31, Some(source ^ (1 << 63)))), // Count
        (0x4089_5800, input(31, None)), // Compare
        (0x4009_6800, input(31, Some(source))), // Cause read
    ] {
        assert!(matches!(
            reject(word, Some(event)),
            ReplayFailure::Input { .. }
        ));
    }
    // A masked interrupt or an invented deferred watch cannot vector.
    for event in [
        BusEvent::Interrupt { lines: 0x400 },
        BusEvent::Interrupt { lines: 0x100 },
        BusEvent::Watch,
    ] {
        assert!(matches!(reject(0, Some(event)), ReplayFailure::Invalid(_)));
    }
}

#[test]
fn first_bad_checkpoint_names_cpu_tlb_and_backing_pages() {
    let mut m = guest(0);
    let failure = run(|log| {
        log.start(START, &m);
        log.checkpoint(START, &m);
        log.start(START, &m);
        // Include an actual input to a page omitted from the next
        // checkpoint, and a recorded page change without any CPU write.
        log.event(
            START,
            BusEvent::Write {
                offset: 0x3f_ffff,
                bytes: vec![9],
            },
        );
        m.ram[0x2389] = 8;
        m.cpu.gpr[26] = 7;
        m.hi_lo.lo = 6;
        let cop0 = m.cop0.as_mut().unwrap();
        cop0.cause = 0x200;
        assert!(cop0.tlb.write_word(0, 31));
        assert!(cop0.tlb.execute(TlbOperation::WriteIndexed));
        log.checkpoint(START, &m);
        // A second bad boundary must not replace the first diagnosis.
        m.ram[0] = 1;
        log.checkpoint(START, &m);
    })
    .unwrap_err();
    assert_eq!(
        (failure.segment, failure.at, failure.matched_checkpoints),
        (2, START, 1)
    );
    let ReplayFailure::State(diff) = failure.failure else {
        panic!()
    };
    assert_eq!(diff.rdram_page_offsets, [0x2000, 0x3f_f000]);
    let values: Vec<_> = diff
        .registers
        .iter()
        .map(|r| (r.name.as_str(), r.expected, r.observed))
        .collect();
    assert_eq!(
        values,
        [
            ("Cause", Some(0x200), Some(0)),
            ("Index", Some(31), Some(0)),
            ("entry 31 hi", Some(0), None),
            ("entry 31 lo0", Some(0), None),
            ("entry 31 lo1", Some(0), None),
            ("entry 31 mask", Some(0), None),
            ("lo", Some(6), Some(0)),
            ("r26", Some(7), Some(0)),
        ]
    );
}

#[test]
fn check_every_boundary_even_when_a_page_returns_to_its_start() {
    let mut m = guest(0);
    let work = run(|log| {
        log.start(START, &m);
        for byte in [4, 4, 0] {
            log.event(
                START,
                BusEvent::Write {
                    offset: 0x3f_ffff,
                    bytes: vec![byte],
                },
            );
            m.ram[0x3f_ffff] = byte;
            log.checkpoint(START, &m);
        }
    })
    .unwrap();
    assert_eq!(
        work,
        ReplayCounts {
            checkpoints: 3,
            ..Default::default()
        }
    );
}

#[test]
fn fault_and_retirement_are_not_interchangeable() {
    let fault = Position { faults: 3, ..START };
    for (word, wanted, actual) in [(0, fault, NEXT), (0x0000_000c, NEXT, fault)] {
        let m = guest(word);
        let failure = run(|log| {
            log.start(START, &m);
            log.checkpoint(wanted, &m);
        })
        .unwrap_err();
        assert_eq!((failure.at, failure.pc), (START, Some(VirtualAddress(PC))));
        let ReplayFailure::Passed { target, observed } = failure.failure else {
            panic!("{failure:?}")
        };
        assert_eq!((target, observed), (wanted, actual));
    }
}

#[test]
fn idle_without_an_external_reason_cannot_pay_retirements() {
    assert!(matches!(
        reject(0x1000_ffff, None),
        ReplayFailure::Invalid("idle before recorded position")
    ));
}

#[test]
fn a_later_clock_and_an_external_line_preserve_the_software_request() {
    // The start is at tick zero. The log can have long gaps between
    // retirements. Count advances every second tick. Cause combines the
    // external IP2 with the CPU's IP0 even when delivery is masked.
    let mut m = guest(0x4009_4800); // MFC0 t1, Count
    m.ram[0x1004..0x1008].copy_from_slice(&0x400a_6800u32.to_be_bytes()); // MFC0 t2, Cause
    m.cop0.as_mut().unwrap().cause = 0x100;
    let work = run(|log| {
        log.start(START, &m);
        for (n, time, lines, value) in [(0, 666, 0, 333), (1, 704, 0x400, 0x500)] {
            let at = Position {
                retired: START.retired + n,
                ..START
            };
            log.event(
                at,
                BusEvent::Cop0 {
                    pc: PC + 4 * n,
                    time,
                    lines,
                    random: 31 - n as u8,
                    value: None,
                },
            );
            m.cpu.pc.0 += 4;
            m.cpu.gpr[9 + n as usize] = value;
            m.cop0.as_mut().unwrap().tlb.advance();
            log.checkpoint(
                Position {
                    retired: at.retired + 1,
                    ..at
                },
                &m,
            );
        }
    })
    .unwrap();
    assert_eq!((work.stepped, work.checkpoints), (2, 2));

    // Now allow IP0 delivery but leave it clear. The stream cannot
    // supply that software request, even alongside a matching vector.
    let mut m = guest(0);
    m.cop0.as_mut().unwrap().status = 0x101;
    let failure = run(|log| {
        log.start(START, &m);
        log.event(START, BusEvent::Interrupt { lines: 0x100 });
        let c = m.cop0.as_mut().unwrap();
        c.cause = 0x100;
        c.epc = VirtualAddress(PC);
        c.status = 0x103;
        m.cpu.pc = VirtualAddress(0xffff_ffff_8000_0180);
        log.checkpoint(START, &m);
    })
    .unwrap_err();
    assert_eq!((failure.at, failure.pc), (START, Some(VirtualAddress(PC))));
    assert!(matches!(failure.failure, ReplayFailure::Invalid(_)));
}

#[test]
fn both_engines_report_the_first_wrong_store_or_register_after_a_burst() {
    use pinch64_hybrid::compile::Prepared;
    // t1 = 36 + six increments. SW t1, 0(t0) must send 42 to SP.
    let plan = "80001000 24090024,25290001,25290001,25290001,25290001,25290001,25290001,ad090000";
    let code = Arc::new(Prepared::compile(plan).unwrap());
    let boundary = Position {
        retired: START.retired + 7,
        ..START
    };
    let pc = PC + 28;
    let wrong = BusEvent::Store {
        pc,
        physical: 0x0400_0000,
        width: 4,
        bytes: 43u32.to_be_bytes().to_vec(),
    };
    for command in [true, false] {
        let mut m = guest(0x2409_0024);
        for i in 1..=6 {
            m.ram[0x1000 + 4 * i..0x1004 + 4 * i].copy_from_slice(&0x2529_0001u32.to_be_bytes());
        }
        m.ram[0x101c..0x1020].copy_from_slice(&0xad09_0000u32.to_be_bytes());
        let (id, bytes) = recording(|log| {
            log.start(START, &m);
            log.checkpoint(START, &m);
            m.cpu.pc = VirtualAddress(pc);
            m.cop0.as_mut().unwrap().tlb.advance_by(7);
            if command {
                log.event(boundary, wrong.clone());
            }
            m.cpu.gpr[9] = 43;
            log.checkpoint(boundary, &m);
            // A later error must never replace the first.
            m.cpu.gpr[10] = 99;
            log.checkpoint(boundary, &m);
        });
        for run in [
            id.replay(&bytes[..]),
            id.replay_with_functions(&bytes[..], code.clone()),
        ] {
            let e = run.unwrap_err();
            assert_eq!((e.segment, e.matched_checkpoints), (1, 1));
            assert_eq!((e.at, e.pc), (boundary, Some(VirtualAddress(pc))));
            match e.failure {
                ReplayFailure::Input { recorded, .. } if command => {
                    assert_eq!(recorded.as_deref(), Some(&wrong));
                }
                ReplayFailure::State(diff) if !command => {
                    assert_eq!(diff.registers.len(), 1);
                    let r = &diff.registers[0];
                    assert_eq!(
                        (r.name.as_str(), r.expected, r.observed),
                        ("r9", Some(43), Some(42))
                    );
                }
                other => panic!("{other:?}"),
            }
        }
    }
}
