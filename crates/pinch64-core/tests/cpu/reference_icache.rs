// SPDX-License-Identifier: GPL-3.0-or-later

use pinch64_core::{
    Access, ExecutionExit, Machine, PhysicalAddress, RunReport, RunRequest, VirtualAddress,
};

const ENTRY: u64 = 0xffff_ffff_a000_1000;
const CACHED_STUB: VirtualAddress = VirtualAddress(0xffff_ffff_8000_2000);
const SETUP: [u32; 9] = [
    0x4008_8000, // mfc0 t0, Config
    0x3908_0001, // xori t0, t0, 1 (K0=2 to K0=3)
    0x4088_8000, // mtc0 t0, Config
    0,
    0,
    0x3c08_8000, // lui t0, $8000
    0x3508_2000, // ori t0, t0, $2000 (cached stub)
    0x3c09_a000, // lui t1, $a000
    0x3529_2000, // ori t1, t1, $2000 (uncached stub)
];
const CALL: [u32; 2] = [0x0100_f809, 0]; // jalr t0 / nop

fn load(program: &[u32], stub: u32) -> Machine {
    let mut image = vec![0; 0x2010];
    let stub_code = [stub, 0x03e0_0008, 0]; // instruction, jr ra, nop
    for (address, words) in [(0x1000, program), (0x2000, stub_code.as_slice())] {
        for (dst, word) in image[address..]
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(words)
        {
            *dst = word.to_be_bytes();
        }
    }
    Machine::load_kernel_test_program(PhysicalAddress(0), VirtualAddress(ENTRY), &image).unwrap()
}

fn run(
    machine: &mut Machine,
    stop_at: Option<VirtualAddress>,
    instruction_budget: u64,
) -> RunReport {
    machine.run(RunRequest {
        stop_at,
        instruction_budget,
        event_at: None,
    })
}

#[test]
fn kseg0_instruction_fetch_bypasses_the_cache_only_for_k0_two() {
    // NEC §5.4.6 Figure 5-16. Patch backing RDRAM through KSEG1 and see
    // which K0 values still execute the previously fetched instruction.
    for k0 in 0..8 {
        let program = [
            SETUP.as_slice(),
            &[
                0x3c0a_7006,      // lui t2, $7006
                0x354a_e460 | k0, // ori t2, t2, Config with selected K0
                0x408a_8000,      // mtc0 t2, Config
                0,
                0,
            ],
            &CALL,
            &[
                0x0040_1825, // or v1, v0, zero (first result)
                0x3c0a_3402, // lui t2, $3402
                0x354a_2222, // ori t2, t2, $2222
                0xad2a_0000, // sw t2, 0(t1) (uncached patch)
            ],
            &CALL,
        ]
        .concat();
        let finish = VirtualAddress(ENTRY + 4 * program.len() as u64);
        let mut machine = load(&program, 0x3402_1111);
        assert_eq!(
            run(&mut machine, Some(finish), 64).exit,
            ExecutionExit::ReachedPc
        );
        let cpu = machine.observe_cpu();
        assert_eq!(cpu.register(3), Some(0x1111));
        assert_eq!(cpu.register(2), Some(if k0 == 2 { 0x2222 } else { 0x1111 }));
        assert_eq!(
            machine.observe_word(PhysicalAddress(0x2000)),
            Some(0x3402_2222)
        );
    }
}

#[test]
fn resident_kernel_instructions_still_require_privilege_and_alignment() {
    // The first stub fetch fills the line. Changing Status at its first
    // word must prevent execution of the now-resident JR at the next word.
    for status in [0x08, 0x10] {
        let program = [SETUP.as_slice(), &[0x340a_0000 | status], &CALL].concat();
        let mut machine = load(&program, 0x408a_6000); // mtc0 t2, Status
        assert_eq!(
            run(&mut machine, None, 32),
            RunReport {
                retired: program.len() as u64 + 1,
                exit: ExecutionExit::AddressErrorDelivered {
                    address: VirtualAddress(CACHED_STUB.0 + 4),
                    access: Access::Fetch,
                },
            }
        );
    }

    // Return from a normal call and jump into the same cached word.
    let program = [SETUP.as_slice(), &CALL, &[0x2508_0002], &CALL].concat();
    let mut machine = load(&program, 0);
    assert_eq!(
        run(&mut machine, None, 32),
        RunReport {
            retired: program.len() as u64 + 3,
            exit: ExecutionExit::AddressErrorDelivered {
                address: VirtualAddress(CACHED_STUB.0 + 2),
                access: Access::Fetch,
            },
        }
    );
}

#[test]
fn cached_fetch_keeps_the_old_instruction_until_the_correct_line_is_invalidated() {
    // NEC §11.2 and the pinned nemu64-test IcacheUncachedPatchStallsUntilInvalidate.
    let before = [
        SETUP.as_slice(),
        &CALL,
        &[
            0x0040_1825, // or v1, v0, zero (first result)
            0x3c0a_3402, // lui t2, $3402
            0x354a_2222, // ori t2, t2, $2222
            0xad2a_0000, // sw t2, 0(t1) (uncached patch)
            0x3c0b_8000, // lui t3, $8000
            0x356b_6000, // ori t3, t3, $6000 (same index, different tag)
            0xbd70_0000, // cache Hit_Invalidate_I, 0(t3) (miss)
        ],
        &CALL,
        &[0x0040_2025], // or a0, v0, zero (stale result)
    ]
    .concat();
    let after = [
        CALL.as_slice(),
        &[0x0040_3825],     // or a3, v0, zero (check restored live cache contents)
        &[0xbd10_0000][..], // cache Hit_Invalidate_I, 0(t0)
        &CALL,
        &[
            0x0040_2825, // or a1, v0, zero (after hit invalidation)
            0x3c0a_3402, // lui t2, $3402
            0x354a_3333, // ori t2, t2, $3333
            0xad2a_0000, // sw t2, 0(t1)
            0xbd60_0000, // cache Index_Invalidate_I, 0(t3) (tag ignored)
        ],
        &CALL,
        &[0x0040_3025], // or a2, v0, zero (after index invalidation)
    ]
    .concat();
    let middle = VirtualAddress(ENTRY + 4 * before.len() as u64);
    let finish = VirtualAddress(middle.0 + 4 * after.len() as u64);
    let mut machine = load(&[before.as_slice(), &after].concat(), 0x3402_1111);
    assert_eq!(
        run(&mut machine, Some(middle), 64),
        RunReport {
            exit: ExecutionExit::ReachedPc,
            retired: before.len() as u64 + 6
        }
    );
    assert_eq!(machine.observe_cpu().register(3), Some(0x1111));
    assert_eq!(machine.observe_cpu().register(4), Some(0x1111));
    assert_eq!(
        machine.observe_word(PhysicalAddress(0x2000)),
        Some(0x3402_2222)
    );
    let snapshot = machine.snapshot();
    let saved = machine.state_digest();
    let expected = RunReport {
        exit: ExecutionExit::ReachedPc,
        retired: after.len() as u64 + 9,
    };
    assert_eq!(run(&mut machine, Some(finish), 64), expected);
    for _ in 0..2 {
        let mut mixed = Machine::new(VirtualAddress(0));
        mixed.restore(&snapshot);
        assert_eq!(mixed.state_digest(), saved);
        assert_eq!(
            mixed.observe_word(PhysicalAddress(0x2000)),
            Some(0x3402_2222)
        );
        let report = mixed.run_integer_ir(RunRequest {
            stop_at: Some(finish),
            instruction_budget: 64,
            event_at: None,
        });
        assert_eq!(report.run, expected);
        assert_eq!(mixed.observe_cpu().register(7), Some(0x1111));
        assert_eq!(mixed.observe_cpu().register(5), Some(0x2222));
        assert_eq!(mixed.observe_cpu().register(6), Some(0x3333));
        assert_eq!(mixed.state_digest(), machine.state_digest());
        assert_eq!(report.ir_retired, expected.retired);
    }
}

#[test]
fn cached_merge_load_beyond_rdram_stops_before_effect() {
    let program = [SETUP.as_slice(), &[0x8905_2000]].concat(); // lwl a1, $2000(t0)
    let mut machine = load(&program, 0x3402_1111);
    assert_eq!(
        run(&mut machine, None, SETUP.len() as u64).retired,
        SETUP.len() as u64
    );
    let digest = machine.state_digest();
    assert_eq!(
        run(&mut machine, None, 1),
        RunReport {
            exit: ExecutionExit::UnsupportedAddress {
                address: VirtualAddress(CACHED_STUB.0 + 0x2000),
                access: Access::Load
            },
            retired: 0
        }
    );
    assert_eq!(machine.state_digest(), digest);
}

#[test]
fn uncovered_cached_instruction_does_not_publish_an_instruction_cache_fill() {
    let program = [SETUP.as_slice(), &CALL].concat();
    let word = 0x4022_8000; // DMFC0 Config is uncovered.
    let mut machine = load(&program, word);
    assert_eq!(
        run(&mut machine, Some(CACHED_STUB), 16),
        RunReport {
            exit: ExecutionExit::ReachedPc,
            retired: program.len() as u64
        }
    );
    let digest = machine.state_digest();
    assert_eq!(
        run(&mut machine, None, 1),
        RunReport {
            exit: ExecutionExit::UnsupportedInstruction { word },
            retired: 0
        }
    );
    assert_eq!(machine.state_digest(), digest);
}

#[test]
fn cache_allocation_does_not_change_the_fingerprint_of_an_empty_cache() {
    let digests = [0, 1].map(|toggle| {
        let program = [
            0x4008_8000,          // mfc0 t0, Config
            0x3908_0000 | toggle, // xori t0, t0, toggle
            0x4088_8000,          // mtc0 t0, Config
            0,
            0,
            0x3c08_7006, // lui t0, $7006
            0x3508_e462, // ori t0, t0, $e462 (reset Config)
            0x4088_8000, // mtc0 t0, Config
            0,
            0,
            0x3c09_a000, // lui t1, $a000
            0xad20_1004, // sw zero, $1004(t1) (erase the only code difference)
        ];
        let mut machine = load(&program, 0);
        assert_eq!(
            run(&mut machine, None, program.len() as u64),
            RunReport {
                exit: ExecutionExit::BudgetExhausted,
                retired: program.len() as u64
            }
        );
        machine.state_digest()
    });
    assert_eq!(digests[0], digests[1]);
}

#[test]
fn explicit_fill_and_hit_writeback_use_the_selected_instruction_line() {
    // Pinned Nemu InstructionCacheFill / InstructionCacheHitWriteBack.
    // Pre-fill before first execution and update backing RAM through KSEG1.
    let program = [
        SETUP.as_slice(),
        &[
            0xbd14_0000, // cache Fill_I, 0(t0)
            0x3c0a_3402, // lui t2, $3402
            0x354a_2222, // ori t2, t2, $2222
            0xad2a_0000, // sw t2, 0(t1) (patch first instruction)
            0xad2a_001c, // sw t2, 28(t1) (patch last word in the line)
            0xad2a_0020, // sw t2, 32(t1) (next line)
        ],
        &CALL,
        &[
            0x0040_1825, // or v1, v0, zero (explicitly prefilled code)
            0x3c0b_8000, // lui t3, $8000
            0x356b_6000, // ori t3, t3, $6000 (same index, different tag)
            0xbd78_0000, // cache Hit_Write_Back_I, 0(t3) (miss)
            0x8d24_0000, // lw a0, 0(t1) (patch still in RAM)
            0xbd18_000c, // cache Hit_Write_Back_I, 12(t0) (hit writes entire line)
            0x8d25_0000, // lw a1, 0(t1) (old instruction)
            0x8d26_001c, // lw a2, 28(t1) (old last word)
            0x8d27_0020, // lw a3, 32(t1) (next line patch unchanged)
            0xad2a_0000, // sw t2, 0(t1) (patch again)
            0xbd10_0000, // cache Hit_Invalidate_I, 0(t0)
            0xbd18_0000, // cache Hit_Write_Back_I, 0(t0) (invalid line)
            0x8d2c_0000, // lw t4, 0(t1) (patch still in RAM)
        ],
    ]
    .concat();
    let mut machine = load(&program, 0x3402_1111);
    let budget = program.len() as u64 + 3;
    assert_eq!(
        run(&mut machine, None, budget),
        RunReport {
            exit: ExecutionExit::BudgetExhausted,
            retired: budget
        }
    );
    for (register, expected) in [
        (3, 0x1111),
        (4, 0x3402_2222),
        (5, 0x3402_1111),
        (6, 0),
        (7, 0x3402_2222),
        (12, 0x3402_2222),
    ] {
        assert_eq!(machine.observe_cpu().register(register), Some(expected));
    }
}

#[test]
fn unavailable_explicit_fill_does_not_replace_a_valid_instruction_line() {
    let program = [
        SETUP.as_slice(),
        &[
            0xbd14_0000, // cache Fill_I, 0(t0)
            0x3c0b_8000, // lui t3, $8000
            0x356b_6000, // ori t3, t3, $6000 (out of RDRAM)
            0xbd74_0000, // cache Fill_I, 0(t3)
        ],
    ]
    .concat();
    let mut machine = load(&program, 0x3402_1111);
    assert_eq!(
        run(&mut machine, None, (program.len() - 1) as u64).exit,
        ExecutionExit::BudgetExhausted
    );
    let saved = machine.state_digest();
    assert_eq!(
        run(&mut machine, None, 1),
        RunReport {
            exit: ExecutionExit::UnsupportedAddress {
                address: VirtualAddress(0xffff_ffff_8000_6000),
                access: Access::Load
            },
            retired: 0
        }
    );
    assert_eq!(machine.state_digest(), saved);
}

#[test]
fn cop0_cache_tag_registers_preserve_the_vr4300_transfer_widths() {
    // NEC §5.4.8 defines TagHi as zero. The pinned Nemu TagLoMasking
    // probe reads back every low-word bit through DMFC0 after DMTC0.
    let program = [
        0x3c0a_89ab, // lui t2, $89ab
        0x354a_cdef, // ori t2, t2, $cdef
        0x40aa_e000, // dmtc0 t2, TagLo
        0,
        0x4002_e000, // mfc0 v0, TagLo
        0x4023_e000, // dmfc0 v1, TagLo
        0x408a_e800, // mtc0 t2, TagHi
        0x40aa_e800, // dmtc0 t2, TagHi
        0,
        0x4004_e800, // mfc0 a0, TagHi
        0x4025_e800, // dmfc0 a1, TagHi
        0x4026_e000, // dmfc0 a2, TagLo
        0x4080_e000, // mtc0 zero, TagLo
        0,
        0x4027_e000, // dmfc0 a3, TagLo
    ];
    let mut machine = load(&program, 0);
    assert_eq!(
        run(&mut machine, None, program.len() as u64).exit,
        ExecutionExit::BudgetExhausted
    );
    let cpu = machine.observe_cpu();
    for (register, expected) in [
        (2, 0xffff_ffff_89ab_cdef),
        (3, 0x89ab_cdef),
        (4, 0),
        (5, 0),
        (6, 0x89ab_cdef),
        (7, 0),
    ] {
        assert_eq!(cpu.register(register), Some(expected), "r{register}");
    }
}

#[test]
fn instruction_index_invalidate_retags_cold_and_previously_invalid_lines() {
    // Pinned Nemu InstructionCacheIndexInvalidate distinguishes a
    // mismatched physical tag from the Hit Invalidate operation.
    let before = [
        SETUP.as_slice(),
        &[
            0x250b_4000, // addiu t3, t0, $4000, same index and different PFN
            0xbd60_0000, // cache Index_Invalidate_I, 0(t3), cold
            0xbd04_0000, // cache Index_Load_Tag_I, 0(t0)
            0x4004_e000, // mfc0 a0, TagLo, PFN 6 invalid
            0xbd14_0000, // cache Fill_I, 0(t0), PFN 2 valid
            0xbd70_0000, // cache Hit_Invalidate_I, 0(t3), mismatch
            0xbd64_0000, // cache Index_Load_Tag_I, 0(t3)
            0x4005_e000, // mfc0 a1, TagLo, PFN 2 still valid
            0xbd60_0000, // cache Index_Invalidate_I, 0(t3), mismatch
            0xbd04_0000, // cache Index_Load_Tag_I, 0(t0)
            0x4006_e000, // mfc0 a2, TagLo, PFN 6 invalid
        ],
    ]
    .concat();
    let after = [
        0xbd00_0000, // cache Index_Invalidate_I, 0(t0), line already invalid
        0xbd64_0000, // cache Index_Load_Tag_I, 0(t3)
        0x4007_e000, // mfc0 a3, TagLo, PFN 2 invalid
    ];
    let mut machine = load(&[before.as_slice(), &after].concat(), 0x3402_1111);
    assert_eq!(
        run(&mut machine, None, before.len() as u64).exit,
        ExecutionExit::BudgetExhausted
    );
    let cpu = machine.observe_cpu();
    for (register, expected) in [(4, 0x600), (5, 0x280), (6, 0x600)] {
        assert_eq!(cpu.register(register), Some(expected), "r{register}");
    }
    let mut replay = Machine::new(VirtualAddress(0));
    replay.restore(&machine.snapshot());
    for candidate in [&mut machine, &mut replay] {
        assert_eq!(
            run(candidate, None, after.len() as u64).exit,
            ExecutionExit::BudgetExhausted
        );
        assert_eq!(candidate.observe_cpu().register(7), Some(0x200));
    }
    assert_eq!(machine.state_digest(), replay.state_digest());
}

#[test]
fn icache_tag_operations_keep_the_index_payload_and_restore_invalid_lines() {
    // NEC CACHE Index operations use the virtual index, and move the
    // tag with neither fill nor writeback. Nemu's pinned probe expects
    // Index Invalidate to latch the operand's PFN and clear PState.
    let before = [
        SETUP.as_slice(),
        &[
            0xbd14_0000, // cache Fill_I, 0(t0)
            0x3c0a_3402, // lui t2, $3402
            0x354a_2222, // ori t2, t2, $2222
            0xad2a_0000, // sw t2, 0(t1), patch physical RAM
            0x250b_4000, // addiu t3, t0, $4000, same index with different operand PFN
            0xbd64_0004, // cache Index_Load_Tag_I, 4(t3)
            0,
            0x4004_e000, // mfc0 a0, TagLo
            0xbd60_0000, // cache Index_Invalidate_I, 0(t3)
            0xbd64_0000, // cache Index_Load_Tag_I, 0(t3)
            0,
            0x4005_e000, // mfc0 a1, TagLo
        ],
    ]
    .concat();
    let after = [
        &[
            0x3c0a_f000, // lui t2, $f000
            0x354a_03bf, // ori t2, t2, $3bf (valid for PFN 3, reserved bits set)
            0x408a_e000, // mtc0 t2, TagLo
            0,
            0xbd68_0000, // cache Index_Store_Tag_I, 0(t3)
            0xbd04_0000, // cache Index_Load_Tag_I, 0(t0)
            0,
            0x4006_e000, // mfc0 a2, TagLo
            0x340a_0280, // ori t2, zero, $280, valid for PFN 2
            0x408a_e000, // mtc0 t2, TagLo
            0,
            0xbd68_0000, // cache Index_Store_Tag_I, 0(t3)
        ],
        CALL.as_slice(),
    ]
    .concat();
    let mut machine = load(&[before.as_slice(), &after].concat(), 0x3402_1111);
    assert_eq!(
        run(&mut machine, None, before.len() as u64).exit,
        ExecutionExit::BudgetExhausted
    );
    assert_eq!(machine.observe_cpu().register(4), Some(0x280));
    assert_eq!(machine.observe_cpu().register(5), Some(0x600));
    assert_eq!(
        machine.observe_word(PhysicalAddress(0x2000)),
        Some(0x3402_2222)
    );
    let snapshot = machine.snapshot();
    let saved = machine.state_digest();
    for _ in 0..2 {
        let end = VirtualAddress(ENTRY + 4 * (before.len() + after.len()) as u64);
        assert_eq!(
            run(&mut machine, Some(end), after.len() as u64 + 3).exit,
            ExecutionExit::ReachedPc
        );
        assert_eq!(machine.observe_cpu().register(6), Some(0x380));
        assert_eq!(machine.observe_cpu().register(2), Some(0x1111));
        assert_eq!(
            machine.observe_word(PhysicalAddress(0x2000)),
            Some(0x3402_2222)
        );
        machine = Machine::new(VirtualAddress(0));
        machine.restore(&snapshot);
        assert_eq!(machine.state_digest(), saved);
    }
}

#[test]
fn invalid_icache_payloads_are_distinct_when_tag_store_can_expose_them() {
    let program = [
        SETUP.as_slice(),
        &[
            0xbd14_0000, // cache Fill_I, 0(t0)
            0xbd00_0000, // cache Index_Invalidate_I, 0(t0)
            0xad20_0000, // sw zero, 0(t1), make physical RAM equal
        ],
    ]
    .concat();
    let digests = [0x3402_1111, 0x3402_2222].map(|stub| {
        let mut machine = load(&program, stub);
        assert_eq!(
            run(&mut machine, None, program.len() as u64).exit,
            ExecutionExit::BudgetExhausted
        );
        assert_eq!(machine.observe_word(PhysicalAddress(0x2000)), Some(0));
        machine.state_digest()
    });
    assert_ne!(digests[0], digests[1]);
}

fn check_icache_tag_state(raw_state: u32, readback: u64, instruction_result: u64) {
    // Pinned Nemu InstructionCacheIndexStoreTag writes all four PState
    // encodings and reads the tag back. Keep the original payload in cache
    // while patching RAM so the two validity outcomes also affect execution.
    let program = [
        SETUP.as_slice(),
        &[
            0xbd14_0000,                    // cache Fill_I, 0(t0)
            0x3c0a_3402,                    // lui t2, $3402
            0x354a_2222,                    // ori t2, t2, $2222
            0xad2a_0000,                    // sw t2, 0(t1), patch uncached backing
            0x340a_0300 | (raw_state << 6), // ori t2, zero, PFN 3 and supplied state
            0x408a_e000,                    // mtc0 t2, TagLo
            0xbd08_0000,                    // cache Index_Store_Tag_I, 0(t0)
            0xbd04_0000,                    // cache Index_Load_Tag_I, 0(t0)
            0x4004_e000,                    // mfc0 a0, TagLo
            0x340a_0200 | (raw_state << 6), // ori t2, zero, matching PFN and supplied state
            0x408a_e000,                    // mtc0 t2, TagLo
            0xbd08_0000,                    // cache Index_Store_Tag_I, 0(t0)
        ],
        &CALL,
    ]
    .concat();
    let mut machine = load(&program, 0x3402_1111);
    let before_call = (program.len() - CALL.len()) as u64;
    assert_eq!(
        run(&mut machine, None, before_call),
        RunReport {
            exit: ExecutionExit::BudgetExhausted,
            retired: before_call
        },
    );
    assert_eq!(machine.observe_cpu().register(4), Some(0x300 | readback));
    let mut replay = Machine::new(VirtualAddress(0));
    replay.restore(&machine.snapshot());
    let finish = VirtualAddress(ENTRY + 4 * program.len() as u64);
    for candidate in [&mut machine, &mut replay] {
        assert_eq!(
            run(candidate, Some(finish), 16).exit,
            ExecutionExit::ReachedPc
        );
        assert_eq!(
            candidate.observe_cpu().register(2),
            Some(instruction_result)
        );
        assert_eq!(
            candidate.observe_word(PhysicalAddress(0x2000)),
            Some(0x3402_2222)
        );
    }
    assert_eq!(machine.state_digest(), replay.state_digest());
}

#[test]
fn icache_tag_store_state_01_decodes_as_invalid() {
    check_icache_tag_state(1, 0, 0x2222);
}

#[test]
fn icache_tag_store_state_11_decodes_as_valid() {
    check_icache_tag_state(3, 0x80, 0x1111);
}

#[test]
fn kseg1_instruction_cache_commands_operate_on_the_same_cached_line() {
    // The pinned Nemu I-cache probes use a cached entry and issue Fill,
    // Index Load/Store Tag and both invalidate commands with a KSEG1 operand.
    let program = [
        SETUP.as_slice(),
        &[
            0xbd34_0000, // cache Fill_I, 0(t1) through KSEG1
            0xbd24_0000, // cache Index_Load_Tag_I, 0(t1)
            0x4004_e000, // mfc0 a0, TagLo
            0x3c0a_3402, // lui t2, $3402
            0x354a_2222, // ori t2, t2, $2222
            0xad2a_0000, // sw t2, 0(t1), patch uncached RAM
        ],
        CALL.as_slice(),
        &[
            0x0040_2825, // or a1, v0, zero (retained code)
            0xbd30_0000, // cache Hit_Invalidate_I, 0(t1) through KSEG1
        ],
        CALL.as_slice(),
        &[
            0x0040_3025, // or a2, v0, zero (refetched patched code)
            0x340a_0680, // ori t2, zero, $680 (valid PFN 6)
            0x408a_e000, // mtc0 t2, TagLo
            0xbd28_0000, // cache Index_Store_Tag_I, 0(t1)
            0xbd24_0000, // cache Index_Load_Tag_I, 0(t1)
            0x4007_e000, // mfc0 a3, TagLo
            0xbd20_0000, // cache Index_Invalidate_I, 0(t1)
            0xbd24_0000, // cache Index_Load_Tag_I, 0(t1)
            0x4010_e000, // mfc0 s0, TagLo
        ],
    ]
    .concat();
    let mut machine = load(&program, 0x3402_1111);
    assert_eq!(
        run(&mut machine, None, program.len() as u64 + 6),
        RunReport {
            exit: ExecutionExit::BudgetExhausted,
            retired: program.len() as u64 + 6,
        }
    );
    let cpu = machine.observe_cpu();
    for (register, expected) in [
        (4, 0x280),
        (5, 0x1111),
        (6, 0x2222),
        (7, 0x680),
        (16, 0x200),
    ] {
        assert_eq!(cpu.register(register), Some(expected), "r{register}");
    }
}

#[test]
fn uncovered_uncached_icache_operations_preserve_guest_state() {
    for instruction in [
        0xbd04_0000, // cache Index_Load_Tag_I, 0(t0), uncached KSEG0
        0xbd08_0000, // cache Index_Store_Tag_I, 0(t0), uncached KSEG0
        0xbd38_0000, // cache Hit_Write_Back_I, 0(t1), KSEG1
    ] {
        let program = [
            SETUP.as_slice(),
            &[
                0x400a_8000, // mfc0 t2, Config
                0x394a_0001, // xori t2, t2, 1 (K0=3 to K0=2)
                0x408a_8000, // mtc0 t2, Config
                0x340a_0240, // ori t2, zero, $240
                0x408a_e000, // mtc0 t2, TagLo
                0,
                instruction,
            ],
        ]
        .concat();
        let mut machine = load(&program, 0x3402_1111);
        assert_eq!(
            run(&mut machine, None, program.len() as u64 - 1).exit,
            ExecutionExit::BudgetExhausted
        );
        let saved = machine.state_digest();
        assert_eq!(
            run(&mut machine, None, 1),
            RunReport {
                exit: ExecutionExit::UnsupportedInstruction { word: instruction },
                retired: 0,
            }
        );
        assert_eq!(machine.state_digest(), saved);
    }
}
