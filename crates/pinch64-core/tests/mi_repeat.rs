// SPDX-License-Identifier: GPL-3.0-or-later

use pinch64_core::{
    Access, CartridgeImage, ExecutionExit, Machine, PhysicalAddress, RunReport, RunRequest,
    VirtualAddress,
};

const ENTRY: VirtualAddress = VirtualAddress(0xffff_ffff_b000_1000);
const SETUP: [u32; 4] = [
    0x3c08_a430, // lui t0, $a430, MI
    0x3c09_a000, // lui t1, $a000, RAM
    0x3c0a_a460, // lui t2, $a460, PI
    0xdd2b_0080, // ld t3, $80(t1), write pattern
];
const PATTERN: [u8; 8] = [0x01, 0x23, 0x45, 0x67, 0x89, 0xab, 0xcd, 0xef];

fn load(program: &[u32]) -> Machine {
    let mut image = vec![0; 0x1000 + 4 * (SETUP.len() + program.len())];
    image[..4].copy_from_slice(&[0x80, 0x37, 0x12, 0x40]);
    for (bytes, word) in image[0x1000..]
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .zip(SETUP.iter().chain(program))
    {
        *bytes = word.to_be_bytes();
    }
    let mut machine =
        Machine::load_cartridge_test_program(CartridgeImage::from_bytes(image).unwrap(), ENTRY)
            .unwrap();
    for (i, byte) in PATTERN.into_iter().enumerate() {
        machine
            .record_test_write(PhysicalAddress(0x80 + i as u32), byte)
            .unwrap();
    }
    assert_eq!(run(&mut machine, SETUP.len() as u64).retired, 4);
    machine
}

fn run(machine: &mut Machine, budget: u64) -> RunReport {
    machine.run(RunRequest {
        instruction_budget: budget,
        stop_at: None,
        event_at: None,
    })
}

#[test]
fn repeat_mode_publishes_guest_width_patterns_and_preserves_the_count() {
    // MI rev. 5753. The lower word is duplicated for an uncached word
    // store, and copied at the head of a 32-bit transfer for byte/halfword.
    for (store, expected) in [
        (
            0xad2b_0100, // sw t3, $100(t1)
            [
                0x89, 0xab, 0xcd, 0xef, 0x89, 0xab, 0xcd, 0xef, 0x89, 0xab, 0xcd,
            ],
        ),
        (
            0xfd2b_0100, // sd t3, $100(t1)
            [
                0x01, 0x23, 0x45, 0x67, 0x89, 0xab, 0xcd, 0xef, 0x01, 0x23, 0x45,
            ],
        ),
        (
            0xa12b_0100, // sb t3, $100(t1)
            [0xef, 0, 0, 0, 0xef, 0, 0, 0, 0xef, 0, 0],
        ),
        (
            0xa52b_0100, // sh t3, $100(t1)
            [0xcd, 0xef, 0, 0, 0xcd, 0xef, 0, 0, 0xcd, 0xef, 0],
        ),
    ] {
        let mut machine = load(&[
            0x340c_010a, // set Repeat and request 11 bytes
            0xad0c_0010, // mirrored MI_MODE
            0xad4c_0014, // PI domain store leaves Repeat pending
            0x8d02_0020, // read mirrored MI_MODE
            store,
            0x8d03_0000, // read MI_MODE after the RDRAM write
            0xad2b_0110, // ordinary SW after the latch has cleared
        ]);
        machine
            .record_test_write(PhysicalAddress(0xff), 0xaa)
            .unwrap();
        machine
            .record_test_write(PhysicalAddress(0x10b), 0xaa)
            .unwrap();
        assert_eq!(run(&mut machine, 4).retired, 4);
        assert_eq!(machine.observe_cpu().register(2), Some(0x8a));
        let pending = machine.snapshot();
        let mut completed = None;
        for _ in 0..2 {
            assert_eq!(run(&mut machine, 3).retired, 3);
            assert_eq!(machine.observe_cpu().register(3), Some(0x0a));
            assert_eq!(
                machine.observe_bytes(PhysicalAddress(0x100), 11),
                Some(expected.as_slice())
            );
            assert_eq!(
                machine.observe_bytes(PhysicalAddress(0xff), 1),
                Some([0xaa].as_slice())
            );
            assert_eq!(
                machine.observe_bytes(PhysicalAddress(0x10b), 1),
                Some([0xaa].as_slice())
            );
            assert_eq!(
                machine.observe_word(PhysicalAddress(0x110)),
                Some(0x89ab_cdef)
            );
            assert_eq!(machine.observe_word(PhysicalAddress(0x114)), Some(0));
            let digest = machine.state_digest();
            assert_eq!(*completed.get_or_insert(digest), digest);
            machine.restore(&pending);
        }
    }
}

#[test]
fn repeat_counts_from_doubleword_base_but_starts_at_the_store_lane() {
    // Pinned Nemu SB/SH/SW tests keep raw SysAD bytes from the full low word
    // and leave bytes before the store lane and after the count unchanged.
    for (count, store, expected) in [
        (
            11,
            0xa12b_0102,
            [
                0xff, 0xff, 0xef, 0, 0xab, 0xcd, 0xef, 0, 0xab, 0xcd, 0xef, 0xff,
            ],
        ),
        (
            11,
            0xa52b_0106,
            [
                0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xcd, 0xef, 0x89, 0xab, 0xcd, 0xff,
            ],
        ),
        (
            11,
            0xad2b_0104,
            [
                0xff, 0xff, 0xff, 0xff, 0x89, 0xab, 0xcd, 0xef, 0x89, 0xab, 0xcd, 0xff,
            ],
        ),
        (3, 0xa12b_0104, [0xff; 12]), // no enabled lanes, still consumes Repeat
    ] {
        let mut reference = load(&[
            0x340c_0100 | (count - 1),
            0xad0c_0000, // sw t4, MI_MODE
            store,
            0x8d02_0000, // lw v0, MI_MODE
        ]);
        for address in 0x100..0x10c {
            reference
                .record_test_write(PhysicalAddress(address), 0xff)
                .unwrap();
        }
        assert_eq!(run(&mut reference, 2).retired, 2);
        let mut mixed = Machine::new(VirtualAddress(0));
        mixed.restore(&reference.snapshot());
        let expected_run = RunReport {
            exit: ExecutionExit::BudgetExhausted,
            retired: 2,
        };
        assert_eq!(run(&mut reference, 2), expected_run);
        let result = mixed.run_integer_ir(RunRequest {
            instruction_budget: 2,
            stop_at: None,
            event_at: None,
        });
        assert_eq!(result.run, expected_run);
        assert_eq!(result.ir_retired, 2);
        assert_eq!(mixed.state_digest(), reference.state_digest());
        assert_eq!(mixed.observe_cpu().register(2), Some(u64::from(count - 1)));
        assert_eq!(
            mixed.observe_bytes(PhysicalAddress(0x100), 12),
            Some(expected.as_slice())
        );
    }
}

#[test]
fn repeat_wraps_within_the_original_rdram_row() {
    // Pinned Nemu Wrap2KiB writes one doubleword at the end of the row and
    // fifteen more at its start. The next physical row is untouched.
    let mut machine = load(&[0x340c_017f, 0xad0c_0000, 0xfd2b_07f8]);
    for address in (0..121).chain(0x7f7..=0x800) {
        machine
            .record_test_write(PhysicalAddress(address), 0xff)
            .unwrap();
    }
    assert_eq!(run(&mut machine, 2).retired, 2);
    let pending = machine.snapshot();
    assert_eq!(
        run(&mut machine, 1),
        RunReport {
            exit: ExecutionExit::BudgetExhausted,
            retired: 1
        }
    );
    assert_eq!(
        machine.observe_bytes(PhysicalAddress(0x7f8), 8),
        Some(PATTERN.as_slice())
    );
    let repeated = PATTERN.repeat(15);
    assert_eq!(
        machine.observe_bytes(PhysicalAddress(0), 120),
        Some(repeated.as_slice())
    );
    for address in [120, 0x7f7, 0x800] {
        assert_eq!(
            machine.observe_bytes(PhysicalAddress(address), 1),
            Some([0xff].as_slice())
        );
    }
    let mut mixed = Machine::new(VirtualAddress(0));
    mixed.restore(&pending);
    let result = mixed.run_integer_ir(RunRequest {
        instruction_budget: 1,
        stop_at: None,
        event_at: None,
    });
    assert_eq!(
        result.run,
        RunReport {
            exit: ExecutionExit::BudgetExhausted,
            retired: 1
        }
    );
    assert_eq!(result.ir_retired, 1);
    assert_eq!(mixed.state_digest(), machine.state_digest());
}

#[test]
fn only_a_set_repeat_command_takes_the_count() {
    // nemu64-test 2084333b, ModeRegisterAndAutoClear and SetClearRepeatDisarmed.
    let commands = [0x10f, 0x087, 0x005, 0x185, 0x103, 0x185, 0x085];
    let modes = [0x8f, 0x0f, 0x0f, 0x0f, 0x83, 0x83, 0x03];
    for (step, mode) in modes.into_iter().enumerate() {
        let mut program: Vec<u32> = commands[..=step]
            .iter()
            .flat_map(|command| [0x340c_0000 | command, 0xad0c_0000]) // sw t4, MI_MODE
            .collect();
        program.push(0x8d02_0000); // lw v0, MI_MODE
        let mut machine = load(&program);
        run(&mut machine, program.len() as u64);
        assert_eq!(machine.observe_cpu().register(2), Some(mode), "step {step}");
    }

    let mut machine = load(&[0x340c_010f, 0xad0c_0000, 0xad0b_0000]);
    assert_eq!(run(&mut machine, 2).retired, 2);
    let before = machine.state_digest();
    assert_eq!(
        run(&mut machine, 1).exit,
        ExecutionExit::UnsupportedAddress {
            address: VirtualAddress(0xffff_ffff_a430_0000), // uncovered command bits
            access: Access::Store,
        }
    );
    assert_eq!(machine.state_digest(), before);
}

/// Run one instruction on the reference path and through integer IR.
fn step_both(machine: &mut Machine) {
    let mut mixed = Machine::new(VirtualAddress(0));
    mixed.restore(&machine.snapshot());
    assert_eq!(run(machine, 1).retired, 1);
    let report = mixed.run_integer_ir(RunRequest {
        instruction_budget: 1,
        stop_at: None,
        event_at: None,
    });
    assert_eq!(report.run.retired, 1);
    assert_eq!(mixed.state_digest(), machine.state_digest());
}

#[test]
fn unaligned_stores_repeat_the_first_shifted_word() {
    // The bytes from nemu64-test's swl, swr, sdl and sdr patterns for t3
    // and a length of 11. SDL and SDR write their second word normally.
    for (store, expected) in [
        (
            0xa92b_0101_u32,
            *b"\x00\x89\xab\xcd\x67\x89\xab\xcd\x67\x89\xab\x00",
        ), // swl
        (
            0xa92b_0106,
            *b"\x00\x00\x00\x00\x00\x00\x89\xab\x45\x67\x89\x00",
        ),
        (
            0xb92b_0101,
            *b"\xcd\xef\x00\x00\xcd\xef\x00\x00\xcd\xef\x00\x00",
        ), // swr
        (
            0xb92b_0106,
            *b"\x00\x00\x00\x00\xab\xcd\xef\x00\xab\xcd\xef\x00",
        ),
        (
            0xb12b_0100,
            *b"\x01\x23\x45\x67\x89\xab\xcd\xef\x01\x23\x45\x00",
        ), // sdl
        (
            0xb12b_0102,
            *b"\x00\x00\x01\x23\x45\x67\x89\xab\x00\x00\x01\x00",
        ),
        (
            0xb12b_0105,
            *b"\x00\x00\x00\x00\x00\x01\x23\x45\x00\x01\x23\x00",
        ),
        (
            0xb52b_0102,
            *b"\xab\xcd\xef\x00\xab\xcd\xef\x00\xab\xcd\xef\x00",
        ), // sdr
        (
            0xb52b_0105,
            *b"\x45\x67\x89\xab\xcd\xef\x89\xab\x45\x67\x89\x00",
        ),
        (
            0xb52b_0107,
            *b"\x01\x23\x45\x67\x89\xab\xcd\xef\x01\x23\x45\x00",
        ),
    ] {
        let mut machine = load(&[0x340c_010a, 0xad0c_0000, store, 0x8d02_0000]);
        assert_eq!(run(&mut machine, 2).retired, 2);
        step_both(&mut machine);
        assert_eq!(
            machine.observe_bytes(PhysicalAddress(0x100), 12),
            Some(expected.as_slice()),
            "{store:08x}"
        );
        assert_eq!(run(&mut machine, 1).retired, 1);
        assert_eq!(machine.observe_cpu().register(2), Some(0x0a), "{store:08x}");
    }
}

#[test]
fn conditional_stores_repeat_only_on_success() {
    // nemu64-test ScRepeat and ScdRepeat. ERET clears LLBit.
    for (link, store, bytes) in [
        (0xc12d_0080_u32, 0xe12b_0100_u32, [0x89, 0xab, 0xcd, 0xef]), // ll, sc
        (0xd12d_0080, 0xf12b_0100, [0x01, 0x23, 0x45, 0x67]),         // lld, scd
    ] {
        for linked in [true, false] {
            let mut machine = load(&[
                if linked { link } else { 0 },
                0x340c_010b, // set Repeat and request 12 bytes
                0xad0c_0000,
                store,
                0x8d02_0000, // lw v0, MI_MODE
            ]);
            assert_eq!(run(&mut machine, 3).retired, 3);
            step_both(&mut machine);
            assert_eq!(run(&mut machine, 1).retired, 1);
            let cpu = machine.observe_cpu();
            assert_eq!(cpu.register(11), Some(u64::from(linked)));
            assert_eq!(cpu.register(2), Some(if linked { 0x0b } else { 0x8b }));
            let ram = machine.observe_bytes(PhysicalAddress(0x100), 16).unwrap();
            let expected = if linked { bytes } else { [0; 4] };
            assert_eq!((&ram[..4], &ram[8..12]), (&expected[..], &expected[..]));
            assert_eq!(ram[12..], [0; 4]);
        }
    }
}

/// Make the KSEG0 line at $100 dirty, then arm Repeat with `count`.
fn dirty_line(count: u32, words: &[u32]) -> Machine {
    let setup = [
        0x400c_8000, // mfc0 t4, Config
        0x358c_0003, // ori t4, t4, 3, cacheable KSEG0
        0x408c_8000, // mtc0 t4, Config
        0x3c0d_8000, // lui t5, $8000
        0xada8_0100, // sw t0, $100(t5)
        0xfdab_0108, // sd t3, $108(t5)
        0x340c_0100 | count,
        0xad0c_0000, // sw t4, MI_MODE
    ];
    let mut machine = load(&[setup.as_slice(), words].concat());
    assert_eq!(run(&mut machine, 8).retired, 8);
    machine
}

#[test]
fn a_dirty_line_repeats_its_last_doubleword() {
    // nemu64-test CachedWriteback, its counts, evictions and invalidations.
    for trigger in [
        0xbdb9_0100_u32, // cache Hit_Writeback_D, $100(t5)
        0xbdb5_0100,     // cache Hit_Writeback_Invalidate_D
        0xbda1_0100,     // cache Index_Writeback_Invalidate_D
        0xbdad_2100,     // cache Create_Dirty_Exclusive_D, $2100(t5)
        0x8da3_2100,     // lw v1, $2100(t5)
        0xada3_2100,     // sw v1, $2100(t5)
    ] {
        for count in [0x04, 0x0f, 0x1b] {
            let mut machine = dirty_line(count, &[trigger, 0x8d02_0000]);
            step_both(&mut machine);
            assert_eq!(run(&mut machine, 1).retired, 1);
            assert_eq!(
                machine.observe_cpu().register(2),
                Some(u64::from(count)),
                "{trigger:08x}"
            );
            let length = count as usize + 1;
            let ram = machine.observe_bytes(PhysicalAddress(0x100), 40).unwrap();
            for (at, &byte) in ram.iter().enumerate() {
                let expected = if at < length { PATTERN[at % 8] } else { 0 };
                assert_eq!(byte, expected, "{trigger:08x} count {count} byte {at}");
            }
        }
    }
}

#[test]
fn a_repeated_writeback_wraps_within_its_rdram_row() {
    // nemu64-test CachedWritebackWrap: line $7f0 with a length of 64.
    let mut machine = load(&[
        0x400c_8000, // mfc0 t4, Config
        0x358c_0003,
        0x408c_8000, // mtc0 t4, Config
        0x3c0d_8000, // lui t5, $8000
        0xfdab_07f8, // sd t3, $7f8(t5)
        0x340c_013f,
        0xad0c_0000,
        0xbdb9_07f0, // cache Hit_Writeback_D, $7f0(t5)
    ]);
    assert_eq!(run(&mut machine, 7).retired, 7);
    step_both(&mut machine);
    let doubleword =
        |machine: &Machine, at| machine.observe_bytes(PhysicalAddress(at), 8).unwrap() == PATTERN;
    for at in [0x7f0, 0x7f8, 0, 8, 0x28] {
        assert!(doubleword(&machine, at), "{at:#x}");
    }
    for at in [0x7e8, 0x800, 0x30] {
        assert!(!doubleword(&machine, at), "{at:#x}");
    }
}

#[test]
fn instruction_cache_transfers_stop_while_repeat_is_armed() {
    // The hardware tests leave these unresolved.
    for word in [0xbdb4_0100, 0xbdb8_0100] {
        let mut machine = dirty_line(0x0f, &[word]);
        let before = machine.state_digest();
        assert_eq!(
            run(&mut machine, 1),
            RunReport {
                exit: ExecutionExit::UnsupportedInstruction { word },
                retired: 0,
            }
        );
        assert_eq!(machine.state_digest(), before);
    }
}

#[test]
fn loads_and_cache_hits_leave_repeat_armed() {
    // nemu64-test UncachedLoadUnaffected and DcacheFillUnaffected measure
    // LW. The other widths follow it.
    for (access, value) in [
        (0x8d23_0080_u32, 0x0123_4567_u64),   // lw v1, $80(t1)
        (0xdd23_0080, 0x0123_4567_89ab_cdef), // ld
        (0x9123_0081, 0x23),                  // lbu
        (0x8923_0080, 0x0123_4567),           // lwl
        (0x8da3_0080, 0x0123_4567),           // lw v1, $80(t5), a clean fill
        (0xddb3_0108, 0),                     // ld s3, $108(t5), a hit
        (0xada0_0100, 0),                     // sw zero, $100(t5), a hit
    ] {
        let mut machine = dirty_line(0x07, &[access, 0x8d02_0000, 0xad2b_0200]);
        step_both(&mut machine);
        assert_eq!(run(&mut machine, 2).retired, 2);
        let cpu = machine.observe_cpu();
        assert_eq!(cpu.register(3), Some(value), "{access:08x}");
        assert_eq!(cpu.register(2), Some(0x87), "{access:08x}");
        assert_eq!(
            machine.observe_bytes(PhysicalAddress(0x200), 12),
            Some(b"\x89\xab\xcd\xef\x89\xab\xcd\xef\x00\x00\x00\x00".as_slice()),
        );
        assert_eq!(machine.observe_word(PhysicalAddress(0x100)), Some(0));
    }
}
