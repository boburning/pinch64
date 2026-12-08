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
fn clear_repeat_and_undefined_transactions_preserve_the_expected_boundary() {
    let set = [0x340c_010f, 0xad0c_0000];
    for (operation, address, access) in [
        (0xa92b_0103, 0xa000_0103_u32, Access::Store), // uncovered SWL
        (0x8d22_0100, 0xa000_0100, Access::Load),      // unknown repeat-mode RAM read
        (0xad0b_0000, 0xa430_0000, Access::Store),     // requests uncovered MI_MODE bits
    ] {
        let mut machine = load(&[set.as_slice(), &[operation]].concat());
        assert_eq!(run(&mut machine, 2).retired, 2);
        let before = machine.state_digest();
        assert_eq!(
            run(&mut machine, 1),
            RunReport {
                exit: ExecutionExit::UnsupportedAddress {
                    address: VirtualAddress(address as i32 as i64 as u64),
                    access,
                },
                retired: 0,
            }
        );
        assert_eq!(machine.state_digest(), before);
    }

    let mut machine = load(&[
        set[0],
        set[1],
        0x340c_0087, // clear Repeat and update the count
        0xad0c_0000,
        0xad2b_0100, // ordinary SW
        0x8d02_0000, // read MI_MODE
    ]);
    assert_eq!(run(&mut machine, 6).retired, 6);
    assert_eq!(machine.observe_cpu().register(2), Some(7));
    assert_eq!(
        machine.observe_word(PhysicalAddress(0x100)),
        Some(0x89ab_cdef)
    );
    assert_eq!(machine.observe_word(PhysicalAddress(0x104)), Some(0));
}

#[test]
fn armed_repeat_stops_before_an_uncovered_cache_writeback() {
    for word in [
        0xbdb9_0100, // cache Hit_Writeback_D, $100(t5)
        0xbdad_2100, // cache Create_Dirty_Exclusive_D, $2100(t5), dirty victim
    ] {
        let mut machine = load(&[
            0x400c_8000, // mfc0 t4, Config
            0x358c_0001, // ori t4, t4, 1, cacheable KSEG0
            0x408c_8000, // mtc0 t4, Config
            0x3c0d_8000, // lui t5, $8000
            0xadab_0100, // sw t3, $100(t5), dirty cache line
            0x340c_010f, // set Repeat with a length of 16
            0xad0c_0000, // sw t4, MI_MODE
            word,
        ]);
        assert_eq!(run(&mut machine, 7).retired, 7);
        let before = machine.state_digest();
        assert_eq!(
            run(&mut machine, 1),
            RunReport {
                exit: ExecutionExit::UnsupportedInstruction { word },
                retired: 0,
            }
        );
        assert_eq!(machine.state_digest(), before);
        assert_eq!(machine.observe_word(PhysicalAddress(0x100)), Some(0));
    }
}
