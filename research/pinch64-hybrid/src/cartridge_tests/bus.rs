// SPDX-License-Identifier: GPL-3.0-or-later

//! Check the stream against what the guest and the devices actually drive.
//! Keep both the guest bytes and their independent identity in this process.

mod identity;

use super::{CODE, CartridgeCpu, STOP, budget, payload, position::at, stopped};
use pinch64_hybrid_machine::{BusEvent, BusIdentity, Position};
use std::io::{self, Write};
use std::sync::{Arc, Mutex};

#[derive(Clone, Default)]
pub(super) struct Sink(Arc<Mutex<Vec<u8>>>);

impl Write for Sink {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

type Trace = Vec<(u64, Position, BusEvent)>;

pub(super) fn record(c: &mut CartridgeCpu) -> Sink {
    let sink = Sink::default();
    c.start_bus_log(sink.clone()).unwrap();
    sink
}

pub(super) fn finish(c: &mut CartridgeCpu, sink: Sink) -> (BusIdentity, Vec<u8>, Trace) {
    let identity = c.finish_bus_log().unwrap();
    let bytes = Arc::try_unwrap(sink.0).unwrap().into_inner().unwrap();
    // The replay receives only this stream and the separately retained
    // identity. It has no reference to the cartridge or any device.
    identity.replay(&bytes[..]).unwrap();
    let mut trace = Vec::new();
    identity
        .verify(&bytes[..], |segment, at, event| {
            trace.push((segment, at, event.clone()));
        })
        .unwrap();
    (identity, bytes, trace)
}

#[test]
fn commands_and_replies_are_ordered_by_retirement() {
    // A write has six clear/set pairs, a read only six bits. Restore
    // after setting all of them. The RAM copy of the result isn't input.
    let words = [
        0x3c08_a430,
        0x2409_0aaa,
        0xad09_000c,
        0x8d10_000c,
        0x3c0a_8002,
        0xad50_0000,
        0x2409_0555,
        0xad09_000c,
        0x8d11_000c,
        // The reference path must not turn the successful SC into a
        // device write. Both CPU routes can reproduce ordinary stores.
        0xc153_0000,
        0x2673_ffff,
        0xe153_0000,
        0x8d54_0000,
        STOP,
    ];
    let mut c = payload(&words);
    let sink = record(&mut c);
    assert!(!c.checkpoint_bus_log());
    assert_eq!(c.run(budget(3)).retired, 3);
    let saved = c.snapshot_bytes().unwrap();
    assert!(c.checkpoint_bus_log());
    assert!(c.start_bus_log(io::sink()).is_err());
    assert_eq!(c.run(budget(100)), stopped(10));
    assert_eq!(&c.observe_cpu().registers()[19..=20], &[1, 62]);
    let end = c.state_digest();
    assert!(c.restore(b"bad").is_err());
    c.restore(&saved).unwrap();
    assert_eq!(c.run(budget(100)), stopped(10));
    assert_eq!(c.state_digest(), end);
    let (id, _, trace) = finish(&mut c, sink);
    assert_eq!((id.at, id.starts, id.checkpoints), (at(13, 0), 2, 3));
    let store = |n: u64, word: u32| BusEvent::Store {
        pc: CODE + 4 * n,
        physical: 0x0430_000c,
        width: 4,
        bytes: word.to_be_bytes().to_vec(),
    };
    let load = |n: u64, word: u32| BusEvent::Load {
        pc: CODE + 4 * n,
        physical: 0x0430_000c,
        bytes: word.to_be_bytes().to_vec(),
    };
    let mut expected = vec![(1, at(2, 0), store(2, 0xaaa))];
    for segment in [1, 2] {
        expected.extend([
            (segment, at(3, 0), load(3, 63)),
            (segment, at(7, 0), store(7, 0x555)),
            (segment, at(8, 0), load(8, 0)),
        ]);
    }
    assert_eq!(trace, expected);
    let mut other = payload(&words);
    assert_eq!(other.run(budget(100)), stopped(13));
    assert_eq!(other.state_digest(), end);
    assert_eq!(other.position(), id.at);
    assert!(c.finish_bus_log().is_err());
}

// Supply a full 64-bit GPR. Narrow stores use more than the low lane.
fn source(hi: u32, lo: u32) -> [u32; 6] {
    [
        0x3c0b_0000 | (hi >> 16),
        0x356b_0000 | (hi & 0xffff),
        0x000b_5c38, // DSLL t3, t3, 16
        0x356b_0000 | (lo >> 16),
        0x000b_5c38,
        0x356b_0000 | (lo & 0xffff),
    ]
}

#[test]
fn partial_and_linked_device_accesses_keep_the_original_lanes() {
    let mut cpu = source(0x1122_3344, 0x5566_77ab).to_vec();
    cpu.extend([
        0x3c08_a400, // SP DMEM
        0xa10b_0001, // SB drives 0x77ab0000
        0x8110_0001, // LB
        0x9511_0000, // LHU
        0xa50b_0006, // SH drives 0x556677ab
        0x8d12_0004,
        0xfd0b_0008, // SD presents the upper word to the RCP
        0x8d13_0008,
        0x3c08_bfd0,
        0xc114_1234, // LL, PI open bus
        STOP,
    ]);
    let mut c = payload(&cpu);
    let sink = record(&mut c);
    assert_eq!(c.run(budget(100)), stopped(16));
    assert_eq!(
        &c.observe_cpu().registers()[16..=20],
        &[
            0xffff_ffff_ffff_ffab,
            0x77ab,
            0x5566_77ab,
            0x1122_3344,
            0x1234_1234
        ]
    );
    let (_, _, actual) = finish(&mut c, sink);
    let store = |n: u64, offset: u32, width, bytes: &[u8]| {
        (
            1,
            at(n, 0),
            BusEvent::Store {
                pc: CODE + 4 * n,
                physical: 0x0400_0000 + offset,
                width,
                bytes: bytes.to_vec(),
            },
        )
    };
    let load = |n: u64, physical, bytes: &[u8]| {
        (
            1,
            at(n, 0),
            BusEvent::Load {
                pc: CODE + 4 * n,
                physical,
                bytes: bytes.to_vec(),
            },
        )
    };
    let low = [0x55, 0x66, 0x77, 0xab];
    assert_eq!(
        actual,
        [
            store(7, 1, 1, &low),
            load(8, 0x0400_0001, &[0xab]),
            load(9, 0x0400_0000, &[0x77, 0xab]),
            store(10, 6, 2, &low),
            load(11, 0x0400_0004, &low),
            store(12, 8, 8, &[0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0xab]),
            load(13, 0x0400_0008, &[0x11, 0x22, 0x33, 0x44]),
            load(15, 0x1fd0_1234, &[0x12, 0x34, 0x12, 0x34]),
        ]
    );
}

#[test]
fn word_merges_record_the_lanes_they_select() {
    let mut cpu = source(0x1122_3344, 0x5566_77ab).to_vec();
    cpu.extend([
        0x3c08_a400, // SP DMEM
        0xa90b_0000, // SWL, a complete word
        0xb90b_0007, // SWR, a complete word
        0xa90b_0009, // SWL drives 0x44556677
        0x8d10_0008,
        0x8911_0001, // LWL
        0x9912_0006, // LWR
        0x3c08_bfd0,
        0x8913_1236, // LWL, PI open bus from its own halfword
        STOP,
    ]);
    let mut c = payload(&cpu);
    let sink = record(&mut c);
    assert_eq!(c.run(budget(100)).exit, stopped(0).exit);
    assert_eq!(c.observe_cpu().registers()[16], 0x4455_6677);
    let (_, _, actual) = finish(&mut c, sink);
    let store = |n: u64, offset: u32, bytes: &[u8]| {
        (
            1,
            at(n, 0),
            BusEvent::Store {
                pc: CODE + 4 * n,
                physical: 0x0400_0000 + offset,
                width: bytes.len() as u8,
                bytes: bytes.to_vec(),
            },
        )
    };
    let load = |n: u64, physical, bytes: &[u8]| {
        (
            1,
            at(n, 0),
            BusEvent::Load {
                pc: CODE + 4 * n,
                physical,
                bytes: bytes.to_vec(),
            },
        )
    };
    assert_eq!(
        actual,
        [
            store(7, 0, &[0x55, 0x66, 0x77, 0xab]),
            store(8, 4, &[0x55, 0x66, 0x77, 0xab]),
            store(9, 9, &[0x55, 0x66, 0x77]),
            load(10, 0x0400_0008, &[0x44, 0x55, 0x66, 0x77]),
            load(11, 0x0400_0001, &[0x66, 0x77, 0xab]),
            load(12, 0x0400_0004, &[0x55, 0x66, 0x77]),
            load(14, 0x1fd0_1236, &[0x12, 0x36]),
        ]
    );
}

#[test]
fn an_overwritten_dma_is_visible_before_the_first_cpu_access() {
    let words = [
        0x3c08_a400,
        0x3c09_a404,
        0x3c0a_8002,
        0xad40_0000,
        0xad40_0004, // clear the destination
        0x240b_2468,
        0xad0b_0000,
        0xad00_0004, // DMEM data
        0xad20_0000,
        0x3c0b_0002,
        0xad2b_0004,
        0x240b_0007,
        0xad2b_000c, // WR_LEN, DMEM -> RAM
        0x8d50_0000, // see the result
        0xad40_0000, // erase the only changed bytes
        STOP,
    ];
    let mut baseline = None;
    for split in [false, true] {
        let mut c = payload(&words);
        let sink = record(&mut c);
        assert_eq!(c.run(budget(5)).retired, 5);
        let before = c.replay_checkpoint().unwrap();
        if split {
            assert_eq!(c.run(budget(8)).retired, 8);
            assert_eq!(
                c.observe_word(super::PhysicalAddress(0x20000)),
                Some(0x2468)
            );
        }
        assert_eq!(c.run(budget(100)), stopped(if split { 2 } else { 10 }));
        assert_eq!(c.observe_cpu().register(16), Some(0x2468));
        let later = c.replay_checkpoint().unwrap();
        assert!(
            before
                .compare(&later)
                .unwrap_err()
                .rdram_page_offsets
                .is_empty()
        );
        let (id, _, trace) = finish(&mut c, sink);
        assert_eq!(trace.len(), 6);
        assert_eq!(
            trace[4],
            (
                1,
                at(12, 0),
                BusEvent::Store {
                    pc: CODE + 48,
                    physical: 0x0404_000c,
                    width: 4,
                    bytes: vec![0, 0, 0, 7],
                }
            )
        );
        assert_eq!(
            trace[5],
            (
                1,
                at(13, 0),
                BusEvent::Write {
                    offset: 0x20000,
                    bytes: vec![0, 0, 0x24, 0x68, 0, 0, 0, 0],
                }
            )
        );
        assert_eq!(baseline.get_or_insert(id), &id);
    }
}

fn repeat_guest(link: u32, mode: u32, store: u32) -> (CartridgeCpu, Trace) {
    let mut words = source(0x0123_4567, 0x89ab_cdef).to_vec();
    words.extend([
        0x3c08_a430,
        0x3c09_a002, // uncached RDRAM, away from the code
        link,
        0x340c_0100 | mode, // arm Repeat for mode + 1 bytes
        0xad0c_0000,
        store,
        0x8d02_0000, // observe Repeat consumption
        STOP,
    ]);
    let mut c = payload(&words);
    let sink = record(&mut c);
    assert_eq!(c.run(budget(100)), stopped(13));
    let (_, _, trace) = finish(&mut c, sink);
    assert_eq!(
        trace[1],
        (
            1,
            at(11, 0),
            BusEvent::MiMode {
                repeat: true,
                upper: false
            }
        )
    );
    (c, trace)
}

#[test]
fn repeat_separates_the_store_operand_from_the_bytes_delivered() {
    let consumed = (
        1,
        at(12, 0),
        BusEvent::MiMode {
            repeat: false,
            upper: false,
        },
    );
    // The nemu64-test patterns from rcp/mi_repeat.rs. Only the first
    // shifted word repeats. SDL also writes a normal second word.
    let (c, trace) = repeat_guest(0, 10, 0xb12b_0102);
    assert_eq!(c.observe_cpu().register(2), Some(10));
    assert_eq!(trace.len(), 6);
    assert_eq!(trace[3], consumed);
    assert_eq!(
        trace[2],
        (
            1,
            at(11, 0),
            BusEvent::Store {
                pc: CODE + 44,
                physical: 0x20102,
                width: 8,
                bytes: 0x0123_4567_89ab_cdefu64.to_be_bytes().to_vec(),
            }
        )
    );
    assert_eq!(
        trace[4],
        (
            1,
            at(12, 0),
            BusEvent::Write {
                offset: 0x20102,
                bytes: vec![1, 0x23, 0x45, 0x67, 0x89, 0xab, 0, 0, 1],
            }
        )
    );

    for linked in [false, true] {
        let (c, trace) = repeat_guest(if linked { 0xc12d_0080 } else { 0 }, 11, 0xe12b_0100);
        assert_eq!(c.observe_cpu().register(11), Some(u64::from(linked)));
        assert_eq!(
            c.observe_cpu().register(2),
            Some(if linked { 11 } else { 0x8b })
        );
        if linked {
            assert_eq!(trace.len(), 6);
            assert_eq!(trace[3], consumed);
            let word = [0x89, 0xab, 0xcd, 0xef];
            assert_eq!(
                trace[2],
                (
                    1,
                    at(11, 0),
                    BusEvent::Store {
                        pc: CODE + 44,
                        physical: 0x20100,
                        width: 4,
                        bytes: word.to_vec(),
                    }
                )
            );
            assert_eq!(
                trace[4],
                (
                    1,
                    at(12, 0),
                    BusEvent::Write {
                        offset: 0x20100,
                        bytes: word.repeat(3),
                    }
                )
            );
        } else {
            assert_eq!(trace.len(), 3);
            assert_eq!(trace[0].1, at(10, 0));
            assert_eq!(trace[2].1, at(12, 0));
        }
    }
}

#[test]
fn remap_records_fetches_and_separates_bus_and_backing_addresses() {
    let words = [
        0x3c08_a3f0,
        0x3c09_1800,
        0xad09_0804, // move chip 1 to 0x600000
        0x3c08_a060,
        0xad09_0040,
        0x8d10_0040,
        STOP,
    ];
    let mut c = payload(&words);
    let sink = record(&mut c);
    assert_eq!(c.run(budget(50)), stopped(6));
    assert_eq!(c.observe_cpu().register(16), Some(0x1800_0000));
    let (_, _, trace) = finish(&mut c, sink);
    let fetch = |index: usize| {
        (
            1,
            at(index as u64, 0),
            BusEvent::Fetch {
                pc: CODE + 4 * index as u64,
                physical: 0x10000 + 4 * index as u32,
                word: words[index],
            },
        )
    };
    let bytes = 0x1800_0000u32.to_be_bytes().to_vec();
    assert_eq!(
        trace[1..],
        [
            fetch(3),
            fetch(4),
            (
                1,
                at(4, 0),
                BusEvent::Store {
                    pc: CODE + 16,
                    physical: 0x60_0040,
                    width: 4,
                    bytes: bytes.clone()
                }
            ),
            (
                1,
                at(5, 0),
                BusEvent::Write {
                    offset: 0x20_0040,
                    bytes: bytes.clone()
                }
            ),
            fetch(5),
            (
                1,
                at(5, 0),
                BusEvent::Load {
                    pc: CODE + 20,
                    physical: 0x60_0040,
                    bytes
                }
            ),
            // The refused STOP has not committed even its fetch.
        ]
    );
}

#[test]
fn random_and_handler_inputs_follow_retirements_and_faults() {
    use pinch64_hybrid_machine::{ExecutionExit, SoftwareException};
    let mut words = vec![0x3c08_8000];
    // MFC0 s2, Cause at the general vector, then stop.
    super::rsp::write(&mut words, 8, 0x180, &[0x4012_6800, STOP]);
    words.extend([
        0x4080_3000, // MTC0 zero, Wired
        0,
        0x4010_0800, // MFC0 s0, Random
        0x4200_0006, // TLBWR
        0x4011_0800, // MFC0 s1, Random
        0x0000_000c, // SYSCALL
    ]);
    let mut c = payload(&words);
    let sink = record(&mut c);
    assert_eq!(
        c.run(budget(50)).exit,
        ExecutionExit::SoftwareExceptionDelivered {
            exception: SoftwareException::Syscall
        }
    );
    assert_eq!(c.position(), at(12, 1));
    assert_eq!(c.run(budget(50)), stopped(1));
    assert_eq!(&c.observe_cpu().registers()[16..=17], &[31, 29]);
    assert_eq!(c.observe_cpu().register(18).unwrap() & 0x7c, 8 << 2);
    let (id, _, trace) = finish(&mut c, sink);
    assert_eq!(id.at, at(13, 1));
    assert_eq!(trace.len(), 4);
    for ((_, pos, event), n) in trace.iter().zip(9..=12) {
        let handler = n == 12;
        assert_eq!(*pos, at(n, u64::from(handler)));
        let BusEvent::Cop0 {
            pc, random, value, ..
        } = event
        else {
            panic!("{event:?}")
        };
        assert_eq!(
            *pc,
            if handler {
                0xffff_ffff_8000_0180
            } else {
                CODE + 4 * n
            }
        );
        assert_eq!(*random as u64, 31 - (n - 9));
        assert_eq!(*value, None);
    }
}

#[test]
fn cartridge_and_pif_transfers_precede_the_next_processor_read() {
    // Move the public ROM header to $5000. Put a PIF end marker ahead
    // of a sentinel in the next block and round-trip it to $5100. The
    // guest clears both destination words as soon as it reads them.
    let poll = |status: u32| [0x8d0c_0000 | status, 0x318c_0001, 0x1580_fffd, 0];
    let mut words = vec![
        0x3c0d_a000,
        0x3c08_a460, // PI
        0x340a_5000,
        0xad0a_0000,
        0x3c09_1000,
        0xad09_0004,
        0x340a_0007,
        0xad0a_000c, // PI_WR_LEN
    ];
    words.extend(poll(0x10));
    words.extend([
        0x8db0_5000,
        0xada0_5000,
        0x3c09_fe12,
        0x3529_3456,
        0xada9_5080,
    ]);
    words.extend((1..16).map(|n| 0xada0_5080 + n * 4));
    words.extend([
        0x3c08_a480, // SI
        0x340a_5080,
        0xad0a_0000,
        0x3c0b_1fc0,
        0x356b_07c0,
        0xad0b_0010, // WR64B
    ]);
    words.extend(poll(0x18));
    words.extend([
        0xad00_0018,
        0x340a_5100,
        0xad0a_0000,
        0xad0b_0004, // RD64B
    ]);
    words.extend(poll(0x18));
    words.extend([0x8db1_5100, 0xada0_5100, STOP]);
    let mut c = payload(&words);
    let sink = record(&mut c);
    let end = c.run(budget(50_000));
    assert_eq!(end, stopped(end.retired));
    assert_eq!(
        &c.observe_cpu().registers()[16..=17],
        &[0xffff_ffff_8037_1240, 0xffff_ffff_fe12_3456]
    );
    let (id, _, trace) = finish(&mut c, sink);
    let mut seen = Vec::new();
    for (_, pos, event) in trace {
        if let BusEvent::Write { offset, bytes } = event {
            assert!(pos.retired < id.at.retired - 1);
            seen.extend((offset..).zip(bytes));
        }
    }
    let pi = [0x80, 0x37, 0x12, 0x40, 0, 0, 0, 0];
    let mut si = [0; 64];
    si[..4].copy_from_slice(&[0xfe, 0x12, 0x34, 0x56]);
    assert_eq!(
        seen,
        (0x5000..)
            .zip(pi)
            .chain((0x5100..).zip(si))
            .collect::<Vec<_>>()
    );
}

#[test]
fn a_refused_transfer_can_latch_a_watch_before_restore() {
    use pinch64_hybrid_machine::{Access, ExecutionExit, VirtualAddress};
    let pc = 0xffff_ffff_a400_0000;
    let address = 0xffff_ffff_a490_0000;
    for store in [false, true] {
        let mut cpu = vec![0x3c08_a400];
        let word = if store { 0xadf0_0000 } else { 0x8df0_0000 };
        super::rsp::write(&mut cpu, 8, 0, &[word]);
        cpu.extend([
            0x3c0f_a490, // no device at 0x04900000
            0x3c0a_0490,
            0x354a_0000 | if store { 1 } else { 2 },
            0x408a_9000, // WatchLo
            0x240b_0002,
            0x408b_6000, // Status.EXL
            0x0100_0008,
            0,
        ]);
        let mut c = payload(&cpu);
        assert_eq!(c.run(super::until(pc)).exit, ExecutionExit::ReachedPc);
        let position = c.position();
        let saved = c.snapshot_bytes().unwrap();
        let sink = record(&mut c);
        for segment in 1..=2 {
            if segment == 2 {
                c.restore(&saved).unwrap();
            }
            let before = c.replay_checkpoint().unwrap();
            for _ in 0..2 {
                let r = c.run(budget(1));
                assert_eq!(
                    r.exit,
                    ExecutionExit::UnsupportedAddress {
                        address: VirtualAddress(address),
                        access: if store { Access::Store } else { Access::Load }
                    }
                );
                assert_eq!(r.retired, 0);
                assert_eq!(c.position(), position);
                let diff = before.compare(&c.replay_checkpoint().unwrap()).unwrap_err();
                assert_eq!(diff.registers.len(), 2);
                assert_eq!(diff.registers[0].name, "watch address");
                assert_eq!(diff.registers[0].observed, Some(address));
                assert_eq!(diff.registers[1].name, "watch store");
                assert_eq!(diff.registers[1].observed, Some(u64::from(store)));
            }
        }
        let (id, _, trace) = finish(&mut c, sink);
        assert_eq!((id.starts, id.checkpoints, id.at), (2, 2, position));
        let mut expected = Vec::new();
        for segment in 1..=2 {
            expected.push((
                segment,
                position,
                BusEvent::Fetch {
                    pc,
                    physical: 0x0400_0000,
                    word,
                },
            ));
            expected.push((
                segment,
                position,
                BusEvent::WatchLatched { pc, address, store },
            ));
        }
        // Never publish a provisional device store or a second attempt.
        assert_eq!(trace, expected);
    }
}

#[test]
fn the_first_tlb_shutdown_keeps_only_completed_fetches() {
    use pinch64_hybrid_machine::{ExecutionExit, VirtualAddress};
    enum Source {
        Ram,
        Dmem,
        FailedFetch,
    }
    for source in [Source::Ram, Source::Dmem, Source::FailedFetch] {
        // Install two entries for the same ASID and VPN.
        let mut cpu = super::mapping_program()[..14].to_vec();
        cpu.extend([0x2409_0001, 0x4089_0000, 0x4200_0002]);
        let word = 0x8c90_0000; // LW s0, 0(a0)
        let pc = match source {
            Source::Ram => {
                let pc = CODE + 4 * cpu.len() as u64;
                cpu.push(word);
                pc
            }
            Source::Dmem => {
                cpu.push(0x3c08_a400);
                super::rsp::write(&mut cpu, 8, 0, &[word]);
                cpu.extend([0x0100_0008, 0]);
                0xffff_ffff_a400_0000
            }
            Source::FailedFetch => {
                cpu.extend([0x0080_0008, 0]); // JR a0 and slot
                0x0020_0000
            }
        };
        let mut c = payload(&cpu);
        assert_eq!(c.run(super::until(pc)).exit, ExecutionExit::ReachedPc);
        let before = c.replay_checkpoint().unwrap();
        let position = c.position();
        let sink = record(&mut c);
        for _ in 0..2 {
            let r = c.run(budget(1));
            assert_eq!(r.exit, ExecutionExit::TlbShutdown);
            assert_eq!(r.retired, 0);
            assert_eq!(c.position(), position);
            assert_eq!(c.observe_cpu().pc, VirtualAddress(pc));
        }
        let diff = before.compare(&c.replay_checkpoint().unwrap()).unwrap_err();
        assert_eq!(diff.registers.len(), 1);
        let status = &diff.registers[0];
        assert_eq!(status.name, "Status");
        assert_eq!(status.observed, Some(status.expected.unwrap() | 0x20_0000));
        let (_, _, trace) = finish(&mut c, sink);
        let mut expected = Vec::new();
        if matches!(source, Source::Dmem) {
            expected.push((
                1,
                position,
                BusEvent::Fetch {
                    pc,
                    physical: 0x0400_0000,
                    word,
                },
            ));
        }
        expected.push((1, position, BusEvent::TlbShutdown { pc }));
        assert_eq!(trace, expected);
    }
}

#[test]
fn mi_modes_can_retire_an_apparent_idle_loop() {
    let code = super::functions::prepare(super::LOAD + 12, &[0x1000_ffff, 0]);
    for (mode, repeat, upper) in [
        (0x0103, true, false),
        (0x2000, false, true),
        (0x2103, true, true),
    ] {
        // Fast does not skip a self branch with a NOP slot while MI
        // owns the memory path. Keep the exact cuts inside and after the slot.
        let mut c = payload(&[0x3c08_a430, 0x3409_0000 | mode, 0xad09_0000, 0x1000_ffff, 0]);
        let log = record(&mut c);
        assert_eq!(c.run(budget(3)).retired, 3);
        let saved = c.snapshot_bytes().unwrap();
        for _ in 0..2 {
            assert_eq!(c.run(budget(1)).retired, 1);
            assert_eq!(c.position(), at(4, 0));
            assert!(c.observe_cpu().delay_slot.is_some());
            assert!(c.checkpoint_bus_log());
            assert_eq!(c.run(budget(5)).retired, 5);
            assert_eq!(c.position(), at(9, 0));
            assert_eq!(c.observe_cpu().pc.0, CODE + 12);
            c.restore(&saved).unwrap();
        }
        let (id, bytes, trace) = finish(&mut c, log);
        assert_eq!((id.starts, id.checkpoints), (3, 5));
        assert_eq!(trace.len(), 4);
        for (index, event) in trace.iter().enumerate().skip(1) {
            assert_eq!(
                *event,
                (index as u64, at(3, 0), BusEvent::MiMode { repeat, upper })
            );
        }
        let work = id.replay(&bytes[..]).unwrap();
        assert_eq!((work.interpreted, work.stepped), (2, 13));
        let built = id.replay_with_functions(&bytes[..], code.clone()).unwrap();
        assert_eq!(built.compiled, 0);
        assert_eq!(built, work);
    }
}

#[test]
fn a_remapped_unaligned_pair_checks_only_the_transferred_lanes() {
    let mut words = source(0x1122_3344, 0x5566_77ab).to_vec();
    words.extend([
        0x3c08_a3f0,
        0x3c09_1800,
        0xad09_0804, // chip 1 at 0x600000
        0x3c08_a060,
        0xb10b_0042, // SDL t3, 66(t0)
        0xb50b_0049, // SDR t3, 73(t0)
        0x6910_0042, // LDL s0, 66(t0)
        0x6d10_0049, // LDR s0, 73(t0)
        STOP,
    ]);
    let mut c = payload(&words);
    let sink = record(&mut c);
    assert_eq!(c.run(budget(50)), stopped(14));
    assert_eq!(c.observe_cpu().register(16), Some(0x1122_3344_5566_77ab));
    let (_, _, trace) = finish(&mut c, sink);
    for (n, offset, bytes) in [
        (10u64, 0x42, vec![0x11, 0x22, 0x33, 0x44, 0x55, 0x66]),
        (11, 0x48, vec![0x77, 0xab]),
    ] {
        let physical = 0x60_0000 + offset;
        let store = BusEvent::Store {
            pc: CODE + n * 4,
            physical,
            width: bytes.len() as u8,
            bytes: bytes.clone(),
        };
        let write = BusEvent::Write {
            offset: 0x20_0000 + offset,
            bytes: bytes.clone(),
        };
        let load = BusEvent::Load {
            pc: CODE + (n + 2) * 4,
            physical,
            bytes,
        };
        assert!(trace.contains(&(1, at(n, 0), store)));
        assert!(trace.contains(&(1, at(n + 1, 0), write)));
        assert!(trace.contains(&(1, at(n + 2, 0), load)));
    }
}

#[test]
fn sustained_reference_stores_keep_the_bytes_across_restore() {
    // WatchLo matches stores at 0x04900000. This forces reference steps
    // without trapping our KSEG1 stores to 0x20000. Nine SWs would queue
    // 9 * 33 - 8 * 2 = 281 half ticks if replay skipped the waits but
    // kept charging the timing buffer. Each six-byte SDL uses two posts.
    for (op, first, last) in [
        (0xad0b_0000, Some(0x5566_77ab), None),              // SW
        (0xfd0b_0000, Some(0x1122_3344), Some(0x5566_77ab)), // SD
        (0xb10b_0002, None, Some(0x3344_5566)),              // SDL
    ] {
        let mut words = source(0x1122_3344, 0x5566_77ab).to_vec();
        words.extend([0x3c08_a002, 0x3c0a_0490, 0x354a_0001, 0x408a_9000]);
        words.extend((0..18).map(|n| op + n * 8));
        words.push(STOP);
        let mut c = payload(&words);
        let log = record(&mut c);
        assert_eq!(c.run(budget(19)).retired, 19);
        assert!(c.checkpoint_bus_log());
        let saved = c.snapshot_bytes().unwrap();
        for restore in [false, true] {
            if restore {
                c.restore(&saved).unwrap();
            }
            assert_eq!(c.run(budget(20)), stopped(9));
            for n in 0..18 {
                let base = 0x20000 + n * 8;
                for (at, value) in [(base, first), (base + 4, last)] {
                    if let Some(value) = value {
                        assert_eq!(c.observe_word(super::PhysicalAddress(at)), Some(value));
                    }
                }
            }
        }
        let (id, bytes, trace) = finish(&mut c, log);
        assert!(trace.is_empty(), "ordinary stores must execute in replay");
        assert_eq!((id.starts, id.checkpoints, id.at), (2, 3, at(28, 0)));
        let work = id.replay(&bytes[..]).unwrap();
        assert_eq!(work.interpreted + work.stepped, 37);
        assert!(work.stepped >= 27);
    }
}
