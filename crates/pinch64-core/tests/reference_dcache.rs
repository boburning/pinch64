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
        0xbd19_0001, // cache Hit_Write_Back_D, 1(t0) (hit, byte offset)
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
    let mut machine = load(&program);
    assert_eq!(
        run(&mut machine, (SETUP.len() + program.len()) as u64).exit,
        ExecutionExit::BudgetExhausted
    );
    for (register, value) in [
        (2, 0x1122_3344),
        (3, 0xaabb),
        (4, 0xaabb),
        (5, 0xccdd),
        (6, 0xccdd),
        (7, 0xeeff),
        (12, 0),
    ] {
        assert_eq!(machine.observe_cpu().register(register), Some(value));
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
        0xbd45_0003, // cache Index_Load_Tag_D, 3(t2), same virtual index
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
fn unsupported_dcache_tag_stores_restart_before_effects() {
    for state in [0x40, 0x80, 0xc0] {
        let instruction = 0xbd09_0000; // cache Index_Store_Tag_D, 0(t0)
        let program = [
            0x8d02_0000,         // lw v0, 0(t0), a valid line
            0x3403_0300 | state, // ori v1, zero, PFN 3 with uncovered PState
            0x4083_e000,         // mtc0 v1, TagLo
            0,
            instruction,
        ];
        let mut machine = load(&program);
        assert_eq!(
            run(&mut machine, (SETUP.len() + program.len() - 1) as u64).exit,
            ExecutionExit::BudgetExhausted
        );
        let digest = machine.state_digest();
        assert_eq!(
            run(&mut machine, 1),
            RunReport {
                exit: ExecutionExit::UnsupportedInstruction { word: instruction },
                retired: 0
            }
        );
        assert_eq!(machine.state_digest(), digest);
    }
}
