// SPDX-License-Identifier: GPL-3.0-or-later

use pinch64_core::{
    Access, ExecutionExit, Machine, PhysicalAddress, RunReport, RunRequest, VirtualAddress,
};

const ENTRY: u64 = 0xffff_ffff_a000_1000;
const DATA: PhysicalAddress = PhysicalAddress(0x2010);
const SETUP: [u32; 10] = [
    0x4008_8000, // mfc0 t0, Config
    0x3908_0001, // xori t0, t0, 1 (K0=2 to K0=3)
    0x4088_8000, // mtc0 t0, Config
    0,
    0,
    0x3c08_8000, // lui t0, $8000
    0x3508_2010, // ori t0, t0, $2010 (cached)
    0x3c09_a000, // lui t1, $a000
    0x3529_2010, // ori t1, t1, $2010 (uncached)
    0x250a_e000, // addiu t2, t0, -$2000 (cached conflict)
];

fn load(program: &[u32]) -> Machine {
    let mut image = vec![0; 0x2020];
    for (dst, word) in image[0x1000..]
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .zip(SETUP.iter().chain(program))
    {
        *dst = word.to_be_bytes();
    }
    image[0x10..0x18].copy_from_slice(&0x9999_8888_7777_6666u64.to_be_bytes());
    image[0x2010..0x2020].copy_from_slice(&[
        0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0x91, 0x92, 0x93, 0x94, 0x95, 0x96, 0x97,
        0x98,
    ]);
    Machine::load_kernel_test_program(PhysicalAddress(0), VirtualAddress(ENTRY), &image).unwrap()
}

fn run(machine: &mut Machine, count: u64) -> RunReport {
    machine.run(RunRequest {
        stop_at: None,
        instruction_budget: count,
        event_at: None,
    })
}

#[test]
fn kseg0_data_visibility_follows_each_config_k0_and_preserves_cu() {
    // NEC §5.4.6 and Table 5-6 define all eight K0 values. CU is stored
    // independently and has no cache effect.
    for config_low in 0..16 {
        let config = [
            0x3c0b_7006,              // lui t3, $7006
            0x356b_e460 | config_low, // ori t3, t3, Config fixed fields and low nibble
            0x408b_8000,              // mtc0 t3, Config
            0,
            0,
        ];
        let data = [
            0x4002_8000, // mfc0 v0, Config
            0x340c_2468, // ori t4, zero, $2468
            0xad0c_0000, // sw t4, 0(t0), KSEG0
            0x8d03_0000, // lw v1, 0(t0), KSEG0
            0x8d24_0000, // lw a0, 0(t1), KSEG1
        ];
        let mut machine = load(&[config, data].concat());
        let count = (SETUP.len() + config.len()) as u64;
        assert_eq!(
            run(&mut machine, count),
            RunReport {
                exit: ExecutionExit::BudgetExhausted,
                retired: count
            }
        );
        let snapshot = machine.snapshot();
        let mut replay = Machine::new(VirtualAddress(0));
        replay.restore(&snapshot);
        let ram_word = if config_low & 7 == 2 {
            0x2468
        } else {
            0x1122_3344
        };
        for candidate in [&mut machine, &mut replay] {
            assert_eq!(run(candidate, 5).retired, 5);
            let cpu = candidate.observe_cpu();
            assert_eq!(cpu.register(2), Some(0x7006_e460 | u64::from(config_low)));
            assert_eq!(cpu.register(3), Some(0x2468));
            assert_eq!(cpu.register(4), Some(u64::from(ram_word)));
            assert_eq!(candidate.observe_word(DATA), Some(ram_word));
        }
        assert_eq!(machine.state_digest(), replay.state_digest());
    }
}

#[test]
fn cold_stores_allocate_and_dirty_lines_survive_snapshot_and_evict_to_their_tag() {
    // NEC §11.3.2 store miss, dirty replacement, and big-endian byte lanes.
    let before = [
        0x340b_00aa, // ori t3, zero, $aa
        0xa10b_0001, // sb t3, 1(t0) (cold store)
        0x340b_bbcc, // ori t3, zero, $bbcc
        0xa50b_0006, // sh t3, 6(t0)
        0x8122_0001, // lb v0, 1(t1) (uncached previous value)
    ];
    let after = [
        0xdd03_0000, // ld v1, 0(t0) (restored dirty line)
        0xdd44_0000, // ld a0, 0(t2) (same index, different tag)
        0xdd25_0000, // ld a1, 0(t1) (writeback visible in RAM)
    ];
    let mut machine = load(&[before.as_slice(), &after].concat());
    assert_eq!(
        run(&mut machine, (SETUP.len() + before.len()) as u64).exit,
        ExecutionExit::BudgetExhausted
    );
    assert_eq!(machine.observe_cpu().register(2), Some(0x22));
    assert_eq!(machine.observe_word(DATA), Some(0x1122_3344));
    let snapshot = machine.snapshot();
    let digest = machine.state_digest();
    for _ in 0..2 {
        assert_eq!(
            run(&mut machine, after.len() as u64).exit,
            ExecutionExit::BudgetExhausted
        );
        assert_eq!(
            machine.observe_cpu().register(3),
            Some(0x11aa_3344_5566_bbcc)
        );
        assert_eq!(
            machine.observe_cpu().register(4),
            Some(0x9999_8888_7777_6666)
        );
        assert_eq!(
            machine.observe_cpu().register(5),
            Some(0x11aa_3344_5566_bbcc)
        );
        assert_eq!(
            machine.observe_word(PhysicalAddress(0x2018)),
            Some(0x9192_9394)
        );
        machine = Machine::new(VirtualAddress(0));
        machine.restore(&snapshot);
        assert_eq!(machine.state_digest(), digest);
    }
}

#[test]
fn hit_writeback_and_invalidation_distinguish_dirty_clean_and_mismatched_lines() {
    // NEC CACHE table and pinned nemu64-test DcacheHitWritebackWritesDirtyToRam.
    let program = [
        0x340b_aabb, // ori t3, zero, $aabb
        0xad0b_0000, // sw t3, 0(t0)
        0xbd59_0000, // cache Hit_Write_Back_D, 0(t2) (miss)
        0x8d22_0000, // lw v0, 0(t1)
        0xbd19_0004, // cache Hit_Write_Back_D, 4(t0) (hit inside the line)
        0x8d23_0000, // lw v1, 0(t1)
        0x340b_ccdd, // ori t3, zero, $ccdd
        0xad2b_0000, // sw t3, 0(t1) (uncached patch)
        0xbd19_0000, // cache Hit_Write_Back_D, 0(t0) (clean, keeps line)
        0x8d04_0000, // lw a0, 0(t0) (stale)
        0x8d25_0000, // lw a1, 0(t1) (uncached patch remains)
        0x340b_eeff, // ori t3, zero, $eeff
        0xad0b_0000, // sw t3, 0(t0)
        0xbd11_0000, // cache Hit_Invalidate_D, 0(t0) (discard dirty)
        0x8d06_0000, // lw a2, 0(t0) (refill from patch)
        0xad0b_0000, // sw t3, 0(t0)
        0xbd15_0000, // cache Hit_Write_Back_Invalidate_D, 0(t0)
        0x8d27_0000, // lw a3, 0(t1)
        0xad20_0000, // sw zero, 0(t1) (uncached patch)
        0x8d0c_0000, // lw t4, 0(t0) (invalid line refills)
    ];
    let mut reference = load(&program);
    let before_invalidate = (SETUP.len() + 13) as u64;
    assert_eq!(
        run(&mut reference, before_invalidate).exit,
        ExecutionExit::BudgetExhausted
    );
    assert_eq!(reference.observe_word(DATA), Some(0xccdd));
    let saved = reference.snapshot();
    let mut mixed = Machine::new(VirtualAddress(0));
    mixed.restore(&saved);
    let bounds = RunRequest {
        stop_at: None,
        instruction_budget: (SETUP.len() + program.len()) as u64 - before_invalidate,
        event_at: None,
    };
    let report = mixed.run_integer_ir(bounds);
    assert_eq!(report.run, reference.run(bounds));
    assert_eq!(report.run.exit, ExecutionExit::BudgetExhausted);
    assert_eq!(mixed.state_digest(), reference.state_digest());
    for (register, value) in [
        (2, 0x1122_3344),
        (3, 0xaabb),
        (4, 0xaabb),
        (5, 0xccdd),
        (6, 0xccdd),
        (7, 0xeeff),
        (12, 0),
    ] {
        assert_eq!(mixed.observe_cpu().register(register), Some(value));
    }
    // The suffix includes both the discard and the writeback/invalidate.
    assert_eq!(report.ir_retired, bounds.instruction_budget);
}

#[test]
fn kseg1_hit_writeback_selects_the_cached_alias_without_invalidating_it() {
    let program = [
        0x340b_aabb, // ori t3, zero, $aabb
        0xad0b_0000, // sw t3, 0(t0), dirty cached word
        0xbd39_e000, // Hit Write Back D through KSEG1, same index, wrong tag
        0x8d22_0000, // lw v0, 0(t1), original RAM
        0xbd39_0004, // hit inside the dirty line through KSEG1
        0x8d23_0000, // lw v1, 0(t1), published RAM
        0xad20_0000, // sw zero, 0(t1), patch RAM behind the cache
        0xbd39_0000, // a clean hit must not overwrite the patch
        0x8d04_0000, // lw a0, 0(t0), still cached
        0x8d25_0000, // lw a1, 0(t1), patch intact
    ];
    let mut reference = load(&program);
    assert_eq!(
        run(&mut reference, SETUP.len() as u64 + 2).exit,
        ExecutionExit::BudgetExhausted
    );
    let mut mixed = Machine::new(VirtualAddress(0));
    mixed.restore(&reference.snapshot());
    let bounds = RunRequest {
        stop_at: None,
        instruction_budget: 8,
        event_at: None,
    };
    let report = mixed.run_integer_ir(bounds);
    assert_eq!(report.run, reference.run(bounds));
    assert_eq!(report.run.exit, ExecutionExit::BudgetExhausted);
    assert_eq!(report.ir_retired, 8);
    assert_eq!(mixed.state_digest(), reference.state_digest());
    for (register, value) in [(2, 0x1122_3344), (3, 0xaabb), (4, 0xaabb), (5, 0)] {
        assert_eq!(mixed.observe_cpu().register(register), Some(value));
    }
}

#[test]
fn kseg1_writeback_extension_excludes_mmio_and_other_hit_operations() {
    for (base, word) in [
        (0x3c09_a440, 0xbd39_0000), // VI register
        (0x3c09_a000, 0xbd35_0000), // Hit Write Back Invalidate D
    ] {
        let mut machine = load(&[base, word]);
        assert_eq!(
            run(&mut machine, SETUP.len() as u64 + 1).exit,
            ExecutionExit::BudgetExhausted
        );
        let before = machine.state_digest();
        assert_eq!(
            run(&mut machine, 1),
            RunReport {
                exit: ExecutionExit::UnsupportedInstruction { word },
                retired: 0
            }
        );
        assert_eq!(machine.state_digest(), before);
    }
}

#[test]
fn cache_alignment_checks_apply_only_to_covered_operations() {
    const ADDRESS: VirtualAddress = VirtualAddress(0xffff_ffff_8000_2011);
    for (word, exit) in [
        (
            0xbd11_0001, // cache Hit_Invalidate_D, 1(t0)
            ExecutionExit::AddressErrorDelivered {
                address: ADDRESS,
                access: Access::Load,
            },
        ),
        (
            0xbd12_0001, // unsupported secondary cache selector
            ExecutionExit::UnsupportedInstruction { word: 0xbd12_0001 },
        ),
    ] {
        let mut reference = load(&[
            0x1000_0001, // beq zero, zero, +1
            word,
        ]);
        assert_eq!(
            run(&mut reference, SETUP.len() as u64 + 1).exit,
            ExecutionExit::BudgetExhausted
        );
        let before = reference.state_digest();
        let mut mixed = Machine::new(VirtualAddress(0));
        mixed.restore(&reference.snapshot());
        let report = mixed.run_integer_ir(RunRequest {
            stop_at: None,
            instruction_budget: 1,
            event_at: None,
        });
        assert_eq!(report.run, run(&mut reference, 1));
        assert_eq!(report.run, RunReport { exit, retired: 0 });
        assert_eq!(report.ir_retired, 0);
        assert_eq!(mixed.observe_word(DATA), Some(0x1122_3344));
        assert_eq!(mixed.state_digest(), reference.state_digest());
        if matches!(exit, ExecutionExit::UnsupportedInstruction { .. }) {
            assert_eq!(mixed.state_digest(), before);
        } else {
            assert_eq!(
                mixed.observe_cpu().pc,
                VirtualAddress(0xffff_ffff_8000_0180)
            );
            assert_eq!(mixed.observe_cpu().delay_slot, None);
        }
    }
}

#[test]
fn unavailable_fill_does_not_evict_a_dirty_line() {
    let program = [
        0xad00_0000, // sw zero, 0(t0) (dirty line)
        0x3c0a_8000, // lui t2, $8000
        0x354a_4010, // ori t2, t2, $4010 (matching index outside RDRAM)
        0x8d42_0000, // lw v0, 0(t2)
    ];
    let mut machine = load(&program);
    assert_eq!(
        run(&mut machine, (SETUP.len() + 3) as u64).exit,
        ExecutionExit::BudgetExhausted
    );
    let digest = machine.state_digest();
    assert_eq!(
        run(&mut machine, 1),
        RunReport {
            exit: ExecutionExit::UnsupportedAddress {
                address: VirtualAddress(0xffff_ffff_8000_4010),
                access: Access::Load
            },
            retired: 0
        }
    );
    assert_eq!(machine.state_digest(), digest);
    assert_eq!(machine.observe_word(DATA), Some(0x1122_3344));
}

#[test]
fn cached_code_patch_needs_data_writeback_and_instruction_invalidation() {
    // NEC §§11.2–11.3: dirty data remains in the D-cache, and an I-cache
    // hit keeps its instruction even when the backing RAM changes.
    let program = [
        0x3c0b_3402, // lui t3, $3402
        0x356b_1111, // ori t3, t3, $1111 (ori v0, zero, $1111)
        0xad2b_0000, // sw t3, 0(t1)
        0x3c0b_03e0, // lui t3, $03e0
        0x356b_0008, // ori t3, t3, 8 (jr ra)
        0xad2b_0004, // sw t3, 4(t1)
        0xad20_0008, // sw zero, 8(t1) (nop)
        0x0100_f809, // jalr t0
        0,
        0x0040_1825, // or v1, v0, zero
        0x3c0b_3402, // lui t3, $3402
        0x356b_2222, // ori t3, t3, $2222
        0xad0b_0000, // sw t3, 0(t0) (dirty D-cache)
        0xbd10_0000, // cache Hit_Invalidate_I, 0(t0)
        0x0100_f809, // jalr t0 (refill from old RAM)
        0,
        0x0040_2025, // or a0, v0, zero
        0xbd19_0000, // cache Hit_Write_Back_D, 0(t0)
        0x0100_f809, // jalr t0 (stale I-cache)
        0,
        0x0040_2825, // or a1, v0, zero
        0xbd10_0000, // cache Hit_Invalidate_I, 0(t0)
        0x0100_f809, // jalr t0 (refill from updated RAM)
        0,
    ];
    let mut machine = load(&program);
    assert_eq!(
        run(&mut machine, (SETUP.len() + program.len() + 12) as u64),
        RunReport {
            exit: ExecutionExit::BudgetExhausted,
            retired: (SETUP.len() + program.len() + 12) as u64,
        }
    );
    assert_eq!(machine.observe_cpu().register(3), Some(0x1111));
    assert_eq!(machine.observe_cpu().register(4), Some(0x1111));
    assert_eq!(machine.observe_cpu().register(5), Some(0x1111));
    assert_eq!(machine.observe_cpu().register(2), Some(0x2222));
    assert_eq!(machine.observe_word(DATA), Some(0x3402_2222));
}

#[test]
fn index_writeback_invalidates_without_matching_tag_and_writes_only_dirty_data() {
    // Pinned Nemu checks clean/dirty lines and a direct uncached CACHE
    // operand. Unlike Hit operations, the virtual index alone selects the line.
    let program = [
        0x340b_1234, // ori t3, zero, $1234
        0xad0b_0000, // sw t3, 0(t0) (dirty line at physical $2010)
        0x8d02_0010, // lw v0, 16(t0) (clean line at physical $2020)
        0x340b_5678, // ori t3, zero, $5678
        0xad2b_0010, // sw t3, 16(t1) (uncached patch under clean line)
        0x3c0a_a000, // lui t2, $a000
        0x354a_0010, // ori t2, t2, $10 (same index, different tag)
        0xbd41_0000, // cache Index_Write_Back_Invalidate_D, 0(t2)
        0x8d23_0000, // lw v1, 0(t1) (dirty result at the original physical address)
        0x8d44_0000, // lw a0, 0(t2) (tag-conflict operand untouched)
        0xbd01_0010, // cache Index_Write_Back_Invalidate_D, 16(t0)
        0x8d05_0010, // lw a1, 16(t0) (refills the patch)
        0xbd41_0020, // cache Index_Write_Back_Invalidate_D, $20(t2) (invalid line)
        0xad20_0000, // sw zero, 0(t1) (patch after invalidation)
        0x8d06_0000, // lw a2, 0(t0) (refills after the dirty writeback)
    ];
    let mut machine = load(&program);
    assert_eq!(
        run(&mut machine, (SETUP.len() + program.len()) as u64).exit,
        ExecutionExit::BudgetExhausted
    );
    let cpu = machine.observe_cpu();
    assert_eq!(cpu.register(2), Some(0));
    assert_eq!(cpu.register(3), Some(0x1234));
    assert_eq!(cpu.register(4), Some(0xffff_ffff_9999_8888));
    assert_eq!(cpu.register(5), Some(0x5678));
    assert_eq!(cpu.register(6), Some(0));
    assert_eq!(machine.observe_word(PhysicalAddress(0x2020)), Some(0x5678));
}

#[test]
fn dcache_index_tags_report_validity_and_initialize_without_a_writeback() {
    // NEC §5.4.8 and the pinned DcacheStoreTagThenLoadTag probe report
    // PState 11 for any valid D-cache line. The aliases differ by 8 KiB
    // and select the same index even though their physical tags differ.
    let before = [
        0x8d02_0000, // lw v0, 0(t0), install a clean line
        0xbd45_0004, // cache Index_Load_Tag_D, 4(t2), same virtual index
        0,
        0x4004_e000, // mfc0 a0, TagLo, valid PFN 2
        0x340b_7788, // ori t3, zero, $7788
        0xad0b_0000, // sw t3, 0(t0), dirty line
        0xbd45_0000, // cache Index_Load_Tag_D, 0(t2)
        0,
        0x4005_e000, // mfc0 a1, TagLo, same valid state
        0x3c0b_f000, // lui t3, $f000
        0x356b_033f, // ori t3, t3, $33f, invalid PFN 3 and reserved bits
        0x408b_e000, // mtc0 t3, TagLo
        0,
        0xbd49_0000, // cache Index_Store_Tag_D, 0(t2), invalid without writeback
    ];
    let after = [
        0xbd05_0000, // cache Index_Load_Tag_D, 0(t0), inspect invalid PFN 3
        0,
        0x4006_e000, // mfc0 a2, TagLo
        0x8d23_0000, // lw v1, 0(t1), uncached RAM
        0x8d07_0000, // lw a3, 0(t0), refill from RAM
    ];
    let mut machine = load(&[before.as_slice(), &after].concat());
    assert_eq!(
        run(&mut machine, (SETUP.len() + before.len()) as u64).exit,
        ExecutionExit::BudgetExhausted
    );
    assert_eq!(machine.observe_cpu().register(4), Some(0x2c0));
    assert_eq!(machine.observe_cpu().register(5), Some(0x2c0));
    assert_eq!(machine.observe_word(DATA), Some(0x1122_3344));
    let snapshot = machine.snapshot();
    let digest = machine.state_digest();
    for _ in 0..2 {
        assert_eq!(
            run(&mut machine, after.len() as u64).exit,
            ExecutionExit::BudgetExhausted
        );
        let cpu = machine.observe_cpu();
        assert_eq!(cpu.register(6), Some(0x300));
        assert_eq!(cpu.register(3), Some(0x1122_3344));
        assert_eq!(cpu.register(7), Some(0x1122_3344));
        machine = Machine::new(VirtualAddress(0));
        machine.restore(&snapshot);
        assert_eq!(machine.state_digest(), digest);
    }
}

#[test]
fn invalid_dcache_tags_remain_in_the_fingerprint_after_resetting_taglo() {
    let digests = [0x100, 0x300].map(|tag| {
        let program = [
            0x3403_0000 | tag, // ori v1, zero, tag
            0x4083_e000,       // mtc0 v1, TagLo
            0,
            0xbd09_0000, // cache Index_Store_Tag_D, 0(t0), invalid
            0x4080_e000, // mtc0 zero, TagLo
            0x3403_0000, // ori v1, zero, 0
            0x3c0b_a000, // lui t3, $a000
            0xad60_1028, // sw zero, $1028(t3), normalize the first test opcode
        ];
        let mut machine = load(&program);
        assert_eq!(
            run(&mut machine, (SETUP.len() + program.len()) as u64).exit,
            ExecutionExit::BudgetExhausted
        );
        assert_eq!(machine.observe_word(PhysicalAddress(0x1028)), Some(0));
        machine.state_digest()
    });
    assert_ne!(digests[0], digests[1]);
}

#[test]
fn dcache_index_tag_round_trips_unused_bits_without_backing_ram() {
    // Pinned Nemu UnusedBitsInCacheReadWrite writes all bits and observes
    // the physical tag and PState independently of any RAM transaction.
    let program = [
        0x8d02_0000, // lw v0, 0(t0), a clean cache line
        0x2403_ffff, // addiu v1, zero, -1
        0x4083_e000, // mtc0 v1, TagLo
        0xbd09_0000, // cache Index_Store_Tag_D, 0(t0)
        0xbd05_0000, // cache Index_Load_Tag_D, 0(t0)
        0x4003_e000, // mfc0 v1, TagLo
        0x4080_e000, // mtc0 zero, TagLo
        0xbd09_0000, // cache Index_Store_Tag_D, 0(t0), clear the test tag
        0xbd05_0000, // cache Index_Load_Tag_D, 0(t0)
        0x4004_e000, // mfc0 a0, TagLo
    ];
    let mut reference = load(&program);
    let before = (SETUP.len() + 3) as u64;
    assert_eq!(run(&mut reference, before).retired, before);
    let mut mixed = Machine::new(VirtualAddress(0));
    mixed.restore(&reference.snapshot());
    let after = program.len() as u64 - 3;
    let expected = RunReport {
        exit: ExecutionExit::BudgetExhausted,
        retired: after,
    };
    assert_eq!(run(&mut reference, after), expected);
    let result = mixed.run_integer_ir(RunRequest {
        instruction_budget: after,
        stop_at: None,
        event_at: None,
    });
    assert_eq!(result.run, expected);
    assert_eq!(result.ir_retired, after);
    assert_eq!(mixed.state_digest(), reference.state_digest());
    assert_eq!(mixed.observe_cpu().register(3), Some(0x0fff_ffc0));
    assert_eq!(mixed.observe_cpu().register(4), Some(0));
    assert_eq!(mixed.observe_word(DATA), Some(0x1122_3344));
}

#[test]
fn dirty_retag_to_unmodeled_backing_stops_only_when_writeback_is_needed() {
    let conflicting_address = VirtualAddress(0xffff_ffff_8000_0010);
    for (trigger, exit) in [
        (
            0xbd01_0000,
            ExecutionExit::UnsupportedInstruction { word: 0xbd01_0000 },
        ), // index writeback
        (
            0xbd4d_0000,
            ExecutionExit::UnsupportedInstruction { word: 0xbd4d_0000 },
        ), // CDE conflict
        (
            0x8d44_0000,
            ExecutionExit::UnsupportedAddress {
                address: conflicting_address,
                access: Access::Load,
            },
        ),
    ] {
        let program = [
            0x3404_1234, // ori a0, zero, $1234
            0xad04_0000, // sw a0, 0(t0), dirty cached line
            0x3403_04c0, // ori v1, zero, tag with PFN 4 outside kernel test RAM
            0x4083_e000, // mtc0 v1, TagLo
            0xbd09_0000, // cache Index_Store_Tag_D, 0(t0), keeps dirty latch
            trigger,
        ];
        let mut reference = load(&program);
        let before = (SETUP.len() + program.len() - 1) as u64;
        assert_eq!(
            run(&mut reference, before),
            RunReport {
                exit: ExecutionExit::BudgetExhausted,
                retired: before
            },
        );
        let digest = reference.state_digest();
        let mut mixed = Machine::new(VirtualAddress(0));
        mixed.restore(&reference.snapshot());
        let stop = RunReport { exit, retired: 0 };
        assert_eq!(run(&mut reference, 1), stop);
        let result = mixed.run_integer_ir(RunRequest {
            instruction_budget: 1,
            stop_at: None,
            event_at: None,
        });
        assert_eq!(result.run, stop);
        assert_eq!(result.ir_retired, 0);
        assert_eq!(reference.state_digest(), digest);
        assert_eq!(mixed.state_digest(), digest);
        assert_eq!(mixed.observe_word(DATA), Some(0x1122_3344));
        assert_eq!(mixed.observe_word(PhysicalAddress(0x10)), Some(0x9999_8888));
    }
}

#[test]
fn dcache_retag_preserves_hidden_dirty_state_across_all_invalidation_commands() {
    // Pinned Nemu MoveCacheLine and the three KeepsDirtyFlag cases.
    for (invalidate, writes_old_tag) in [
        (0xbd09_0000, false), // Index_Store_Tag with PState 01
        (0xbd11_0000, false), // Hit_Invalidate
        (0xbd15_0000, true),  // Hit_Write_Back_Invalidate
        (0xbd01_0000, true),  // Index_Write_Back_Invalidate
    ] {
        let before = [
            0x3403_1234, // ori v1, zero, $1234
            0xad03_0000, // sw v1, 0(t0)
            0x3403_0240, // ori v1, zero, PFN 2 and PState 01
            0x4083_e000, // mtc0 v1, TagLo
            invalidate,
        ];
        let after = [
            0x3403_0080, // ori v1, zero, PFN 0 and PState 10
            0x4083_e000, // mtc0 v1, TagLo
            0xbd09_0000, // cache Index_Store_Tag_D, 0(t0), keeps dirty
            0x8d42_0000, // lw v0, 0(t2), stale payload under the new tag
            0xbd59_0000, // cache Hit_Write_Back_D, 0(t2)
        ];
        let mut machine = load(&[before.as_slice(), &after].concat());
        assert_eq!(run(&mut machine, 15).retired, 15);
        let old = if writes_old_tag { 0x1234 } else { 0x1122_3344 };
        assert_eq!(machine.observe_word(DATA), Some(old));
        let invalidated = machine.snapshot();
        for _ in 0..2 {
            assert_eq!(run(&mut machine, 5).retired, 5);
            assert_eq!(machine.observe_cpu().register(2), Some(0x1234));
            assert_eq!(machine.observe_word(PhysicalAddress(0x10)), Some(0x1234));
            assert_eq!(machine.observe_word(DATA), Some(old));
            machine = Machine::new(VirtualAddress(0));
            machine.restore(&invalidated);
        }
    }
}

#[test]
fn valid_cache_tag_stores_leave_a_clean_line_clean_for_either_pstate() {
    for state in [0x80, 0xc0] {
        let mut machine = load(&[
            0x8d00_0000,         // lw zero, 0(t0), install a clean line
            0x3403_0000 | state, // ori v1, zero, PFN 0 and valid PState
            0x4083_e000,         // mtc0 v1, TagLo
            0xbd09_0000,         // cache Index_Store_Tag_D, 0(t0)
            0x8d42_0000,         // lw v0, 0(t2), old line contents
            0xbd59_0000,         // cache Hit_Write_Back_D, 0(t2)
        ]);
        assert_eq!(run(&mut machine, 16).retired, 16);
        assert_eq!(machine.observe_cpu().register(2), Some(0x1122_3344));
        assert_eq!(
            machine.observe_word(PhysicalAddress(0x10)),
            Some(0x9999_8888)
        );
    }
}

#[test]
fn create_dirty_exclusive_displaces_a_dirty_victim_without_filling_or_dirtying_the_new_line() {
    // Pinned Nemu CDE hit/miss cases and ares's no-refill retagging path.
    let before = [
        0x3403_cafe, // ori v1, zero, $cafe
        0xad03_0000, // sw v1, 0(t0), dirty line
        0xbd0d_0000, // cache Create_Dirty_Exclusive_D, 0(t0), dirty hit
        0x8d24_0000, // lw a0, 0(t1), main RAM has not changed
    ];
    let after = [
        0xbd4d_0000, // cache Create_Dirty_Exclusive_D, 0(t2), conflict
        0x8d42_0000, // lw v0, 0(t2), same line payload, new tag
        0xbd59_0000, // cache Hit_Write_Back_D, 0(t2), clean
        0x3403_5678, // ori v1, zero, $5678
        0xad43_0000, // sw v1, 0(t2), now dirty
        0xbd59_0000, // cache Hit_Write_Back_D, 0(t2)
    ];
    let mut machine = load(&[before.as_slice(), &after].concat());
    assert_eq!(run(&mut machine, 14).retired, 14);
    assert_eq!(machine.observe_cpu().register(4), Some(0x1122_3344));
    assert_eq!(run(&mut machine, 3).retired, 3);
    assert_eq!(machine.observe_word(DATA), Some(0xcafe));
    assert_eq!(machine.observe_cpu().register(2), Some(0xcafe));
    assert_eq!(
        machine.observe_word(PhysicalAddress(0x10)),
        Some(0x9999_8888)
    );
    assert_eq!(run(&mut machine, 3).retired, 3);
    assert_eq!(machine.observe_word(PhysicalAddress(0x10)), Some(0x5678));
}

#[test]
fn create_dirty_exclusive_outside_rdram_does_not_publish_the_victim() {
    let mut machine = load(&[
        0x3403_cafe, // ori v1, zero, $cafe
        0xad03_0000, // sw v1, 0(t0), dirty line
        0xbd0d_2000, // cache Create_Dirty_Exclusive_D, $2000(t0), outside RAM
    ]);
    assert_eq!(run(&mut machine, 12).retired, 12);
    let before = machine.state_digest();
    assert_eq!(
        run(&mut machine, 1),
        RunReport {
            exit: ExecutionExit::UnsupportedAddress {
                address: VirtualAddress(0xffff_ffff_8000_4010),
                access: Access::Store,
            },
            retired: 0,
        }
    );
    assert_eq!(machine.state_digest(), before);
    assert_eq!(machine.observe_word(DATA), Some(0x1122_3344));
}

#[test]
fn invalid_cache_payload_is_part_of_the_fingerprint_once_retagging_can_expose_it() {
    let program = [
        0x8d00_0000, // lw zero, 0(t0) fills a line without changing a register
        0xbd11_0000, // cache Hit_Invalidate_D, 0(t0)
        0x3403_02c0, // ori v1, zero, PFN 2 and PState 11
        0x4083_e000, // mtc0 v1, TagLo
        0xbd09_0000, // cache Index_Store_Tag_D, 0(t0)
        0x8d02_0000, // lw v0, 0(t0), retained bytes become visible
    ];
    let digests = [0xab, 0xcd].map(|value| {
        let mut machine = load(&program);
        machine.record_test_write(DATA, value).unwrap();
        assert_eq!(run(&mut machine, 12).retired, 12);
        machine.record_test_write(DATA, 0x11).unwrap();
        let invalid = machine.state_digest();
        let snapshot = machine.snapshot();
        for _ in 0..2 {
            assert_eq!(run(&mut machine, 4).retired, 4);
            let word = u32::from_be_bytes([value, 0x22, 0x33, 0x44]);
            assert_eq!(
                machine.observe_cpu().register(2),
                Some(word as i32 as i64 as u64)
            );
            machine = Machine::new(VirtualAddress(0));
            machine.restore(&snapshot);
        }
        invalid
    });
    assert_ne!(digests[0], digests[1]);
}
