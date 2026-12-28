// SPDX-License-Identifier: GPL-3.0-or-later

use pinch64_core::{
    DelaySlot, ExecutionExit, GuestTime, Machine, PhysicalAddress, RunReport, RunRequest,
    SoftwareException, VirtualAddress,
};

const ENTRY: VirtualAddress = VirtualAddress(0xffff_ffff_a000_1000);
const LOAD: PhysicalAddress = PhysicalAddress(0x1000);

fn encode(words: &[u32]) -> Vec<u8> {
    words.iter().flat_map(|word| word.to_be_bytes()).collect()
}

fn request(budget: u64) -> RunRequest {
    RunRequest {
        stop_at: None,
        instruction_budget: budget,
        event_at: None,
    }
}

#[test]
fn runs_integer_immediates_with_full_width_sources_and_zero_register() {
    // VR4300 U10504EJ7V0UM00 Chapter 16: the logical immediates are zero
    // extended, the SLTI and SLTIU immediates are signed before comparison,
    // and LUI sign-extends the 32-bit result.
    let words = [
        0x3c08_8000, // lui t0, $8000
        0x3508_a5a5, // ori t0, t0, $a5a5
        0x3909_ffff, // xori t1, t0, $ffff
        0x312a_ff00, // andi t2, t1, $ff00
        0x292b_ffff, // slti t3, t1, -1
        0x2d2c_ffff, // sltiu t4, t1, -1
        0x2c0d_0000, // sltiu t5, zero, 0
        0x312e_0000, // andi t6, t1, 0
        0x354f_0000, // ori t7, t2, 0
        0x3960_ffff, // xori zero, t3, $ffff
        0x3810_8000, // xori s0, zero, $8000
        0x3a31_0000, // xori s1, s1, 0
        0x2c12_ffff, // sltiu s2, zero, -1
        0x2813_ffff, // slti s3, zero, -1
    ];
    let bytes = encode(&words);
    let mut reference = Machine::load_test_program(LOAD, ENTRY, &bytes).unwrap();
    let mut ir = Machine::load_test_program(LOAD, ENTRY, &bytes).unwrap();
    let bounds = request(words.len() as u64);
    let result = ir.run_integer_ir(bounds);
    assert_eq!(result.run, reference.run(bounds));
    assert_eq!(result.run.exit, ExecutionExit::BudgetExhausted);
    assert_eq!(result.ir_retired, words.len() as u64);
    assert_eq!(ir.observe_cpu(), reference.observe_cpu());
    let cpu = ir.observe_cpu();
    assert_eq!(cpu.register(0), Some(0));
    assert_eq!(
        &cpu.registers()[8..20],
        &[
            0xffff_ffff_8000_a5a5,
            0xffff_ffff_8000_5a5a,
            0x5a00,
            1,
            1,
            0,
            0,
            0x5a00,
            0x8000,
            0,
            1,
            0,
        ]
    );
    assert_eq!(ir.state_digest(), reference.state_digest());
}

#[test]
fn runs_register_logic_and_comparisons_with_full_width_inputs_and_aliases() {
    // NEC U10504EJ7V0UM00 Chapter 16. Logical operators consume all
    // 64 bits. The same input pair compares differently under SLT and SLTU. The
    // low words reverse both comparisons, and both inputs share a high AND bit.
    let words = [
        0x3c08_a000, // lui t0, $a000
        0x3508_1200, // ori t0, t0, $1200
        0xdd09_0000, // ld t1, 0(t0)
        0xdd0a_0008, // ld t2, 8(t0)
        0x012a_8024, // and s0, t1, t2
        0x012a_8825, // or s1, t1, t2
        0x012a_9026, // xor s2, t1, t2
        0x012a_9827, // nor s3, t1, t2
        0x012a_a02a, // slt s4, t1, t2
        0x012a_a82b, // sltu s5, t1, t2
        0x0129_b024, // and s6, t1, t1
        0x0009_b825, // or s7, zero, t1
        0x0129_2026, // xor a0, t1, t1
        0x0000_2827, // nor a1, zero, zero
        0x0129_302a, // slt a2, t1, t1
        0x012a_4825, // or t1, t1, t2, destination also an input
        0x0120_5024, // and t2, t1, zero
        0x012a_0026, // xor zero, t1, t2, discard
    ];
    let mut bytes = encode(&words);
    bytes.resize(0x200, 0);
    bytes.extend(0x8000_0001_25a5_f0ffu64.to_be_bytes());
    bytes.extend(0x0f0f_55ff_8000_ffffu64.to_be_bytes());
    let mut reference = Machine::load_kernel_test_program(LOAD, ENTRY, &bytes).unwrap();
    let mut ir = Machine::new(VirtualAddress(0));
    ir.restore(&reference.snapshot());
    let bounds = request(words.len() as u64);
    let result = ir.run_integer_ir(bounds);
    assert_eq!(result.run, reference.run(bounds));
    assert_eq!(result.run.exit, ExecutionExit::BudgetExhausted);
    assert_eq!(result.ir_retired, words.len() as u64);
    let cpu = ir.observe_cpu();
    assert_eq!(cpu.register(0), Some(0));
    assert_eq!(cpu.register(4), Some(0));
    assert_eq!(cpu.register(5), Some(u64::MAX));
    assert_eq!(cpu.register(6), Some(0));
    assert_eq!(cpu.register(9), Some(0x8f0f_55ff_a5a5_ffff));
    assert_eq!(cpu.register(10), Some(0));
    assert_eq!(
        &cpu.registers()[16..24],
        &[
            0x0000_0001_0000_f0ff,
            0x8f0f_55ff_a5a5_ffff,
            0x8f0f_55fe_a5a5_0f00,
            0x70f0_aa00_5a5a_0000,
            1,
            0,
            0x8000_0001_25a5_f0ff,
            0x8000_0001_25a5_f0ff,
        ]
    );
    assert_eq!(ir.state_digest(), reference.state_digest());
}

#[test]
fn runs_word_shifts_with_full_width_sources_and_masked_counts() {
    // Pinned Nemu immediate SRA/SRL vectors use these noncanonical inputs.
    // The variable-count counterparts follow the pinned ares VR4300 behavior.
    let words = [
        0x3c08_a000, // lui t0, $a000
        0x3508_1200, // ori t0, t0, $1200
        0xdd09_0000, // ld t1, 0(t0)
        0xdd0a_0008, // ld t2, 8(t0)
        0xdd0b_0010, // ld t3, 16(t0)
        0xdd0c_0018, // ld t4, 24(t0)
        0x0009_8100, // sll s0, t1, 4
        0x0009_8902, // srl s1, t1, 4
        0x0009_9103, // sra s2, t1, 4
        0x0169_9804, // sllv s3, t1, t3 (low five bits = 4)
        0x0169_a006, // srlv s4, t1, t3
        0x016a_a807, // srav s5, t2, t3
        0x0189_b006, // srlv s6, t1, t4 (low five bits = 0)
        0x000a_bfc3, // sra s7, t2, 31
        0x016a_5004, // sllv t2, t2, t3 (aliased data input)
        0x0169_0007, // srav zero, t1, t3
        0x0009_4800, // sll t1, t1, 0 (sign-extension on zero shift)
    ];
    let mut bytes = encode(&words);
    bytes.resize(0x200, 0);
    for value in [
        0x0123_4567_89ab_cdefu64,
        0x0000_0008_789a_bcde,
        0xffff_fffe_0000_0024,
        0x8000_0000_0000_0020,
    ] {
        bytes.extend(value.to_be_bytes());
    }
    let mut reference = Machine::load_kernel_test_program(LOAD, ENTRY, &bytes).unwrap();
    let mut ir = Machine::new(VirtualAddress(0));
    ir.restore(&reference.snapshot());
    let bounds = request(words.len() as u64);
    let result = ir.run_integer_ir(bounds);
    assert_eq!(result.run, reference.run(bounds));
    assert_eq!(result.run.exit, ExecutionExit::BudgetExhausted);
    let cpu = ir.observe_cpu();
    assert_eq!(cpu.register(0), Some(0));
    assert_eq!(cpu.register(9), Some(0xffff_ffff_89ab_cdef));
    assert_eq!(cpu.register(10), Some(0xffff_ffff_89ab_cde0));
    assert_eq!(
        &cpu.registers()[16..24],
        &[
            0xffff_ffff_9abc_def0,
            0x089a_bcde,
            0x789a_bcde,
            0xffff_ffff_9abc_def0,
            0x089a_bcde,
            0xffff_ffff_8789_abcd,
            0xffff_ffff_89ab_cdef,
            0x10,
        ]
    );
    assert_eq!(ir.state_digest(), reference.state_digest());
    assert_eq!(result.ir_retired, words.len() as u64);
}

#[test]
fn word_shift_lowering_preserves_reserved_fields_and_portable_restrictions() {
    const NONCANONICAL_SRA: u32 = 0x0009_9103;
    for (word, portable) in [
        (0x0029_8100, true),  // SLL with nonzero rs
        (0x0169_9844, false), // SLLV with nonzero shift field
        (NONCANONICAL_SRA, true),
    ] {
        let words = [
            0x3c08_a000, // lui t0, $a000
            0x3508_1200, // ori t0, t0, $1200
            0xdd09_0000, // ld t1, 0(t0)
            word,
        ];
        let mut bytes = encode(&words);
        bytes.resize(0x200, 0);
        bytes.extend(0x0123_4567_89ab_cdefu64.to_be_bytes());
        let mut reference = if portable {
            Machine::load_test_program(LOAD, ENTRY, &bytes).unwrap()
        } else {
            Machine::load_kernel_test_program(LOAD, ENTRY, &bytes).unwrap()
        };
        let mut ir = Machine::new(VirtualAddress(0));
        ir.restore(&reference.snapshot());
        let result = ir.run_integer_ir(request(4));
        assert_eq!(result.run, reference.run(request(4)));
        assert_eq!(
            result.run,
            RunReport {
                exit: ExecutionExit::UnsupportedInstruction { word },
                retired: 3,
            }
        );
        assert_eq!(result.ir_retired, 3);
        assert_eq!(ir.state_digest(), reference.state_digest());
    }
}

#[test]
fn runs_full_width_equality_branches_with_both_delay_slot_behaviors() {
    // MIPS IV, BEQ/BNE/BEQL/BNEL. The unequal source shares the entire low word.
    const LEFT: u64 = 0x8000_0123_89ab_cdef;
    const UNEQUAL: u64 = 0x0000_0123_89ab_cdef;
    for (opcode, rt, right, resume, retirements, expected) in [
        (0x04, 10, LEFT, Some(28), 1, [0x11, 0]),
        (0x04, 10, UNEQUAL, Some(24), 2, [0x11, 0x22]),
        (0x05, 10, LEFT, Some(24), 2, [0x11, 0x22]),
        (0x05, 10, UNEQUAL, Some(28), 1, [0x11, 0]),
        (0x14, 10, LEFT, Some(28), 1, [0x11, 0]),
        (0x14, 10, UNEQUAL, None, 1, [0, 0x22]),
        (0x15, 10, LEFT, None, 1, [0, 0x22]),
        (0x15, 10, UNEQUAL, Some(28), 1, [0x11, 0]),
        (0x14, 9, UNEQUAL, Some(28), 1, [0x11, 0]), // BEQL uses the same register twice
        (0x15, 9, UNEQUAL, None, 1, [0, 0x22]),     // BNEL uses the same register twice
    ] {
        let words = [
            0x3c08_a000,                               // lui t0, $a000
            0x3508_1200,                               // ori t0, t0, $1200
            0xdd09_0000,                               // ld t1, 0(t0)
            0xdd0a_0008,                               // ld t2, 8(t0)
            (opcode << 26) | (rt << 16) | 0x0120_0002, // branch t1, t2, +2
            0x3410_0011,                               // ori s0, zero, $11 in the slot
            0x3411_0022,                               // ori s1, zero, $22 on the untaken path
            0x0000_000d,                               // the requested endpoint, before BREAK
        ];
        let mut bytes = encode(&words);
        bytes.resize(0x200, 0);
        bytes.extend(LEFT.to_be_bytes());
        bytes.extend(right.to_be_bytes());
        let mut reference = Machine::load_test_program(LOAD, ENTRY, &bytes).unwrap();
        let mut ir = Machine::new(VirtualAddress(0));
        ir.restore(&reference.snapshot());
        assert_eq!(ir.run_integer_ir(request(4)).run, reference.run(request(4)));
        let branch = ir.run_integer_ir(request(1));
        assert_eq!(branch.run, reference.run(request(1)));
        assert_eq!(branch.run.retired, 1);
        let cpu = ir.observe_cpu();
        assert_eq!(
            cpu.delay_slot,
            resume.map(|offset| DelaySlot {
                branch_pc: VirtualAddress(ENTRY.0 + 16),
                resume_pc: VirtualAddress(ENTRY.0 + offset),
            })
        );
        assert_eq!(
            cpu.pc,
            VirtualAddress(ENTRY.0 + if resume.is_some() { 20 } else { 24 })
        );
        assert_eq!(ir.state_digest(), reference.state_digest());
        let mut restored = Machine::new(VirtualAddress(0));
        restored.restore(&ir.snapshot());
        let finish = RunRequest {
            stop_at: Some(VirtualAddress(ENTRY.0 + 28)),
            ..request(4)
        };
        let result = restored.run_integer_ir(finish);
        assert_eq!(result.run, reference.run(finish));
        assert_eq!(result.run.exit, ExecutionExit::ReachedPc);
        assert_eq!(result.run.retired, retirements);
        assert_eq!(&restored.observe_cpu().registers()[16..18], &expected);
        assert_eq!(restored.state_digest(), reference.state_digest());
        assert_eq!(branch.ir_retired, 1, "opcode {opcode:#x}");
    }
}

#[test]
fn direct_jumps_select_the_delay_slot_region_before_a_fetch_fault() {
    // VR4300 Chapter 16: J and JAL supply bits 27:2. The region is
    // selected from PC+4, even when the slot itself cannot be fetched.
    let jump = VirtualAddress(0x0fff_fffc);
    let unfetched_slot = VirtualAddress(0x1000_0000);
    for (word, link) in [(0x0800_048d_u32, 0), (0x0c00_048d, 0x1000_0004)] {
        let setup = [
            0x3c08_0fff,
            0x3508_e000,
            0x4088_5000, // mtc0 t0, EntryHi, maps the last odd 4 KiB
            0x3409_0001,
            0x4089_1000, // mtc0 t1, EntryLo0, invalid global even half
            0x3409_0097,
            0x4089_1800, // mtc0 t1, EntryLo1, valid uncached global PA $2000
            0x4080_0000, // mtc0 zero, Index
            0x4200_0002, // tlbwi
            0x3c0a_0fff,
            0x354a_fffc,
            0x0140_0008, // jr t2, last word of the old jump region
            0,
        ];
        let mut reference =
            Machine::load_kernel_test_program(LOAD, ENTRY, &encode(&setup)).unwrap();
        for (i, byte) in word.to_be_bytes().into_iter().enumerate() {
            reference
                .record_test_write(PhysicalAddress(0x2ffc + i as u32), byte)
                .unwrap();
        }
        let handler = [0x401a_7000, 0x401b_6800]; // mfc0 k0, EPC; mfc0 k1, Cause
        for (i, byte) in encode(&handler).into_iter().enumerate() {
            reference
                .record_test_write(PhysicalAddress(i as u32), byte)
                .unwrap();
        }
        let setup_report = reference.run(RunRequest {
            stop_at: Some(jump),
            instruction_budget: setup.len() as u64,
            event_at: None,
        });
        assert_eq!(setup_report.exit, ExecutionExit::ReachedPc);
        let mut mixed = Machine::new(VirtualAddress(0));
        mixed.restore(&reference.snapshot());

        let report = mixed.run_integer_ir(request(1));
        assert_eq!(report.run, reference.run(request(1)));
        let cpu = mixed.observe_cpu();
        assert_eq!(cpu.pc, unfetched_slot);
        assert_eq!(
            cpu.delay_slot,
            Some(DelaySlot {
                branch_pc: jump,
                resume_pc: VirtualAddress(0x1000_1234)
            })
        );
        assert_eq!(cpu.register(31), Some(link));
        assert_eq!(mixed.state_digest(), reference.state_digest());
        assert_eq!(report.ir_retired, 1);

        let fault = mixed.run_integer_ir(request(1));
        assert_eq!(fault.run, reference.run(request(1)));
        assert_eq!(
            fault.run,
            RunReport {
                exit: ExecutionExit::TlbFaultDelivered {
                    address: unfetched_slot,
                    access: pinch64_core::Access::Fetch,
                    fault: pinch64_core::TlbFault::Miss,
                },
                retired: 0,
            }
        );
        assert_eq!(mixed.state_digest(), reference.state_digest());
        assert_eq!(fault.ir_retired, 0);
        assert_eq!(
            mixed.observe_cpu().pc,
            VirtualAddress(0xffff_ffff_8000_0000)
        );
        assert_eq!(
            mixed.run_integer_ir(request(2)).run,
            reference.run(request(2))
        );
        assert_eq!(mixed.observe_cpu().register(26), Some(jump.0));
        assert_eq!(
            mixed.observe_cpu().register(27),
            Some(0xffff_ffff_8000_0008)
        );
        assert_eq!(mixed.state_digest(), reference.state_digest());
    }
}

/// Accu64 165a09e row 2320 (`src/cpu_flow_semantics.c`), a silicon control
/// (docs/qualification/nemu-completion.md): J, JAL, JR and JALR outers each
/// with a J, JAL, JR, JALR, taken BEQ or untaken BNE inner in the slot.
/// A taken inner transfer runs the first outer-target word, then redirects;
/// a relative inner branch counts from the outer target; an inner link
/// names the outer target plus four. Pinch64's word offsets match Accu64's.
#[test]
fn nested_transfers_run_the_outer_target_as_the_inner_slot() {
    let base = ENTRY.0 + 32;
    let jump = |opcode: u32, target: u64| opcode << 26 | (target as u32 & 0x0fff_ffff) >> 2;
    for outer in 0..4 {
        for inner in 0..6 {
            let mut words = vec![0u32; 30];
            words[..6].copy_from_slice(&[
                0x3c08_a000,                               // lui t0, $a000
                0x3508_0000 | (base as u32 + 32) & 0xffff, // ori t0, outer target
                0x3c09_a000,                               // lui t1, $a000
                0x3529_0000 | (base as u32 + 64) & 0xffff, // ori t1, inner target
                0x3c0b_0031,                               // lui t3, $31
                0x356b_4159,                               // ori t3, t3, $4159
            ]);
            let code = &mut words[8..];
            code[0] = 0x0160_f825; // or ra, t3, zero
            code[1] = match outer {
                0 | 1 => jump(2 + outer, base + 32),
                2 => 0x0100_0008, // jr t0
                _ => 0x0100_f809, // jalr ra, t0
            };
            code[2] = match inner {
                0 | 1 => jump(2 + inner, base + 64),
                2 => 0x0120_0008, // jr t1
                3 => 0x0120_4809, // jalr t1, t1
                4 => 0x1000_0007, // beq zero, zero, +7
                _ => 0x1400_0007, // bne zero, zero, +7
            };
            code[3] = 0x0000_000d; // break on the lexical wrong path
            code[8] = 0x354a_0001; // ori t2, t2, 1 at the outer target
            code[9] = jump(2, base + 80);
            code[12] = 0x354a_0004; // wrong-base marker
            code[13] = jump(2, base + 80);
            code[16] = 0x354a_0002; // ori t2, t2, 2 at the inner target
            code[17] = jump(2, base + 80);
            code[20] = 0x03e0_5825; // or t3, ra, zero
            let image = encode(&words);
            let stop = RunRequest {
                stop_at: Some(VirtualAddress(base + 84)),
                instruction_budget: 40,
                event_at: None,
            };
            let mut reference = Machine::load_kernel_test_program(LOAD, ENTRY, &image).unwrap();
            let mut ir = Machine::load_kernel_test_program(LOAD, ENTRY, &image).unwrap();
            let report = reference.run(stop);
            assert_eq!(report.exit, ExecutionExit::ReachedPc, "{outer} {inner}");
            assert_eq!(ir.run_integer_ir(stop).run, report);
            assert_eq!(ir.state_digest(), reference.state_digest());
            let cpu = reference.observe_cpu();
            assert_eq!(cpu.register(10), Some(if inner == 5 { 1 } else { 3 }));
            let link = if inner == 1 {
                base + 36
            } else if outer % 2 == 1 {
                base + 12
            } else {
                0x0031_4159
            };
            assert_eq!(cpu.register(11), Some(link), "{outer} {inner}");
            let t1 = if inner == 3 { base + 36 } else { base + 64 };
            assert_eq!(cpu.register(9), Some(t1), "{outer} {inner}");
        }
    }
}

/// Pinned nemu64-test 9a8b9f7 `src/tests/jumps/conditionals.rs`: BEQ
/// untaken, BGEZAL untaken (#391) and BGEZAL taken in the slot of J, and
/// BGEZAL taken in the slot of a taken BEQ. The branch counts from the outer
/// target and links it plus four, as in Accu64's row 2320. The BEQL rows are
/// from 2084333: taken, it runs the first target word and jumps, and untaken
/// it annuls that word.
#[test]
fn conditional_branches_in_a_jump_slot_follow_the_nemu_probes() {
    let target = ENTRY.0 + 32;
    let j = 0x0800_0000 | (target as u32 & 0x0fff_ffff) >> 2; // j 1f
    for (outer, branch, result) in [
        (j, 0x1080_0008, 0x3ff),           // beq a0, zero, 2f with a0 nonzero
        (j, 0x0491_0008, 0x3ff),           // bgezal a0, 2f with a0 negative
        (j, 0x0411_0008, 0x301),           // bgezal zero, 2f
        (0x1060_0006, 0x0411_0008, 0x301), // BGEZAL: Within delay slot of BEQ
        (j, 0x5060_0008, 0x301),           // beql v1, zero, 2f
        (j, 0x5080_0008, 0x3fe),           // beql a0, zero, 2f with a0 nonzero
        (0x5084_0006, 0x1000_0008, 0x301), // BEQ in the slot of beql a0, a0
        (0x5084_0006, 0x5000_0008, 0x301), // beql zero, zero there
        (0x5084_0006, 0x5080_0008, 0x3fe), // beql a0, zero there
    ] {
        let mut words = vec![
            0x3c04_ffff, // lui a0, $ffff
            outer,
            branch,
            0,
            0,
            0,
            0,
            0,
        ];
        words.extend((0..10).map(|bit| 0x3463_0000 | 1 << bit)); // ori v1, v1, 1 << bit
        let image = encode(&words);
        let stop = RunRequest {
            stop_at: Some(VirtualAddress(ENTRY.0 + 72)),
            instruction_budget: 20,
            event_at: None,
        };
        let mut reference = Machine::load_kernel_test_program(LOAD, ENTRY, &image).unwrap();
        let mut ir = Machine::load_kernel_test_program(LOAD, ENTRY, &image).unwrap();
        let report = reference.run(stop);
        assert_eq!(report.exit, ExecutionExit::ReachedPc, "{branch:08x}");
        assert_eq!(ir.run_integer_ir(stop).run, report);
        assert_eq!(ir.state_digest(), reference.state_digest());
        let cpu = reference.observe_cpu();
        assert_eq!(cpu.register(3), Some(result), "{outer:08x} {branch:08x}");
        if branch >> 26 == 1 {
            // nemu's ra_offset 36 from the word before the J.
            assert_eq!(cpu.register(31), Some(target + 4));
        }
    }
}

/// nemu64-test 2084333 `src/tests/jumps/delay_slot_exceptions.rs`: the outer
/// transfer at A, the inner jump at A+4 and the trap at A+32. BD is set,
/// EPC is A+4 and an inner JAL has linked the trap plus four.
#[test]
fn an_exception_in_a_displaced_slot_saves_the_inner_jump() {
    let jump =
        |opcode: u32, word: u32| opcode << 26 | ((ENTRY.0 as u32 + 4 * word) & 0x0fff_ffff) >> 2;
    for (outer, inner, trap, cause, link) in [
        (jump(2, 8), jump(2, 10), 0x03c4_8fcc, 0x8000_0020, 0), // j, j, syscall
        (jump(2, 8), jump(2, 10), 0x000c_640d, 0x8000_0024, 0), // j, j, break
        (0x1000_0007, jump(2, 10), 0x03c4_8fcc, 0x8000_0020, 0), // beq, j, syscall
        (
            jump(2, 8),
            jump(3, 10),
            0x03c4_8fcc,
            0x8000_0020,
            ENTRY.0 + 36,
        ), // j, jal
    ] {
        let mut image = vec![0; 0x1030];
        image[0x1000..0x1008].copy_from_slice(&encode(&[outer, inner]));
        image[0x1020..0x1024].copy_from_slice(&u32::to_be_bytes(trap));
        let handler = encode(&[
            0x4004_6800, // mfc0 a0, Cause
            0x4025_7000, // dmfc0 a1, EPC
        ]);
        image[0x180..0x188].copy_from_slice(&handler);
        let mut reference =
            Machine::load_kernel_test_program(PhysicalAddress(0), ENTRY, &image).unwrap();
        assert_eq!(reference.run(request(2)).retired, 2);
        assert_eq!(reference.observe_cpu().pc, VirtualAddress(ENTRY.0 + 32));
        let mut ir = Machine::new(VirtualAddress(0));
        ir.restore(&reference.snapshot());
        let report = reference.run(request(1));
        assert!(
            matches!(
                report.exit,
                ExecutionExit::SoftwareExceptionDelivered { .. }
            ),
            "{report:?}"
        );
        assert_eq!(report.retired, 0);
        assert_eq!(ir.run_integer_ir(request(1)).run, report);
        assert_eq!(reference.run(request(2)), ir.run_integer_ir(request(2)).run);
        let cpu = reference.observe_cpu();
        assert_eq!(
            cpu.register(4),
            Some(i64::from(u32::cast_signed(cause)) as u64),
            "{trap:08x}"
        );
        assert_eq!(cpu.register(5), Some(ENTRY.0 + 4), "{trap:08x}");
        assert_eq!(cpu.register(31), Some(link));
        assert_eq!(ir.state_digest(), reference.state_digest());
    }
}

/// nemu64-test 2084333 `src/tests/exception_instructions/mod.rs`: ERET in
/// the slot of an untaken BEQ, a taken BEQ and a J continues at EPC and
/// clears EXL. Neither the target nor the next word runs.
#[test]
fn eret_in_a_delay_slot_returns_to_epc() {
    let j = 0x0800_0000 | ((ENTRY.0 as u32 + 32) & 0x0fff_ffff) >> 2;
    for outer in [0x1500_0004, 0x1000_0004, j] {
        // bne t0, zero with t0 zero, beq zero, zero or j, all to word 8.
        let words = [
            0x3c09_a000, // lui t1, $a000
            0x3529_1028, // ori t1, t1, $1028: word 10
            0x40a9_7000, // dmtc0 t1, EPC
            outer,
            0x4200_0018, // eret
            0x3463_0004, // ori v1, v1, 4
            0x3463_0004, // ori v1, v1, 4
            0x3463_0004, // ori v1, v1, 4
            0x3463_0002, // ori v1, v1, 2
            0x3463_0002, // ori v1, v1, 2
            0x3463_0001, // ori v1, v1, 1
            0x4004_6000, // mfc0 a0, Status
        ];
        let mut exl = vec![
            0x340a_0002, // ori t2, zero, 2
            0x408a_6000, // mtc0 t2, Status: EXL
        ];
        exl.extend(words);
        // Keep the marked addresses: run the two setup words from below.
        let entry = VirtualAddress(ENTRY.0 - 8);
        let load = PhysicalAddress(LOAD.0 - 8);
        let mut reference = Machine::load_kernel_test_program(load, entry, &encode(&exl)).unwrap();
        assert_eq!(reference.run(request(6)).retired, 6);
        assert_eq!(reference.observe_cpu().pc, VirtualAddress(ENTRY.0 + 16));
        assert!(reference.observe_cpu().delay_slot.is_some());
        let mut ir = Machine::new(VirtualAddress(0));
        ir.restore(&reference.snapshot());
        let report = reference.run(request(3));
        assert_eq!(report.retired, 3, "{outer:08x} {report:?}");
        assert_eq!(ir.run_integer_ir(request(3)).run, report);
        assert_eq!(ir.state_digest(), reference.state_digest());
        let cpu = reference.observe_cpu();
        assert_eq!(cpu.register(3), Some(1), "{outer:08x}");
        assert_eq!(cpu.register(4), Some(0), "{outer:08x}");
        assert_eq!(cpu.delay_slot, None);
    }
}

#[test]
fn portable_jump_link_in_a_live_slot_stops_before_effects() {
    for word in [0x0c00_0408, 0x0000_f809] {
        let words = [
            0x341f_7000, // ori ra, zero, $7000
            0x1000_0003, // beq zero, zero, +12
            word,        // jal or jalr ra, zero
        ];
        let mut machine = Machine::load_test_program(LOAD, ENTRY, &encode(&words)).unwrap();
        assert_eq!(machine.run_integer_ir(request(2)).ir_retired, 2);
        let digest = machine.state_digest();
        let result = machine.run_integer_ir(request(1));
        assert_eq!(
            result.run,
            RunReport {
                exit: ExecutionExit::UnsupportedInstruction { word },
                retired: 0,
            }
        );
        assert_eq!(result.ir_retired, 0);
        assert_eq!(machine.observe_cpu().register(31), Some(0x7000));
        assert_eq!(machine.state_digest(), digest);
    }
}

/// nemu64-test 2084333: J, JAL, JR and JALR in the slot of an untaken BEQ
/// run the next word as their slot and jump, and link the word after it.
/// A J to the next word leaves the same pending successor.
#[test]
fn a_jump_in_a_slot_with_a_sequential_successor_jumps() {
    let target = ENTRY.0 + 32;
    let field = (target as u32 & 0x0fff_ffff) >> 2;
    for outer in [0x1400_0003, 0x0800_0404] {
        // bne zero, zero or j to word 4
        for (inner, link) in [
            (0x0800_0000 | field, 0),            // j
            (0x0c00_0000 | field, ENTRY.0 + 20), // jal
            (0x0120_0008, 0),                    // jr t1
            (0x0120_f809, ENTRY.0 + 20),         // jalr ra, t1
        ] {
            let words = [
                0x3c09_a000, // lui t1, $a000
                0x3529_1020, // ori t1, t1, $1020: word 8
                outer,
                inner,
                0x3463_0001, // ori v1, v1, 1
                0x3463_0002, // ori v1, v1, 2
                0x3463_0002, // ori v1, v1, 2
                0x3463_0002, // ori v1, v1, 2
                0x3463_0004, // ori v1, v1, 4
            ];
            let image = encode(&words);
            let mut reference = Machine::load_kernel_test_program(LOAD, ENTRY, &image).unwrap();
            assert_eq!(reference.run(request(3)).retired, 3);
            let mut ir = Machine::new(VirtualAddress(0));
            ir.restore(&reference.snapshot());
            let report = reference.run(request(3));
            assert_eq!(report.retired, 3, "{outer:08x} {inner:08x} {report:?}");
            assert_eq!(ir.run_integer_ir(request(3)).run, report);
            assert_eq!(ir.state_digest(), reference.state_digest());
            let cpu = reference.observe_cpu();
            assert_eq!(cpu.register(3), Some(5), "{outer:08x} {inner:08x}");
            assert_eq!(cpu.register(31), Some(link), "{outer:08x} {inner:08x}");
        }
    }
}

#[test]
fn relative_branch_in_a_slot_with_a_sequential_successor_schedules_its_own_slot() {
    // Nemu's inner-in-outer split-page case takes a BEQ in the outer slot.
    // Both this BEQ and an untaken BNE schedule the same sequential successor.
    for outer in [0x1000_0001, 0x1400_0001] {
        for (inner, target, marker, value) in [
            (0x1000_0002, ENTRY.0 + 16, 4, 33), // taken BEQ
            (0x1400_0002, ENTRY.0 + 12, 3, 22), // untaken BNE
        ] {
            let image = encode(&[outer, inner, 0x3402_000b, 0x3403_0016, 0x3404_0021]);
            let mut reference = Machine::load_kernel_test_program(LOAD, ENTRY, &image).unwrap();
            assert_eq!(reference.run(request(1)).retired, 1);
            let mut mixed = Machine::new(VirtualAddress(0));
            mixed.restore(&reference.snapshot());
            let expected = RunReport {
                exit: ExecutionExit::BudgetExhausted,
                retired: 1,
            };
            assert_eq!(reference.run(request(1)), expected);
            let result = mixed.run_integer_ir(request(1));
            assert_eq!(result.run, expected);
            assert_eq!(result.ir_retired, 1);
            let after_branch = mixed.observe_cpu();
            assert_eq!(after_branch.pc, VirtualAddress(ENTRY.0 + 8));
            assert_eq!(
                after_branch.delay_slot,
                Some(DelaySlot {
                    branch_pc: VirtualAddress(ENTRY.0 + 4),
                    resume_pc: VirtualAddress(target),
                })
            );
            assert_eq!(mixed.state_digest(), reference.state_digest());
            let mut restored = Machine::new(VirtualAddress(0));
            restored.restore(&mixed.snapshot());
            let outcome = restored.run_integer_ir(request(2));
            assert_eq!(outcome.run, reference.run(request(2)));
            assert_eq!(outcome.ir_retired, 2);
            let cpu = restored.observe_cpu();
            assert_eq!(cpu.register(2), Some(11));
            assert_eq!(cpu.register(marker), Some(value));
            assert_eq!(cpu.register(if marker == 3 { 4 } else { 3 }), Some(0));
            assert_eq!(restored.state_digest(), reference.state_digest());
        }
    }

    let image = encode(&[0x1000_0001, 0x1000_0002, 0]);
    let mut portable = Machine::load_test_program(LOAD, ENTRY, &image).unwrap();
    assert_eq!(portable.run(request(1)).retired, 1);
    let digest = portable.state_digest();
    assert_eq!(
        portable.run(request(1)),
        RunReport {
            exit: ExecutionExit::UnsupportedInstruction { word: 0x1000_0002 },
            retired: 0,
        }
    );
    assert_eq!(portable.state_digest(), digest);
}

#[test]
fn exception_in_nested_sequential_slot_restarts_at_the_inner_branch() {
    let mut image = vec![0; 0x1010];
    let words = encode(&[0x1000_0001, 0x1000_0001, 0x0000_000c]);
    image[0x1000..0x1000 + words.len()].copy_from_slice(&words);
    let handler = encode(&[
        0x4004_6800, // mfc0 a0, Cause
        0x4025_7000, // dmfc0 a1, EPC
    ]);
    image[0x180..0x180 + handler.len()].copy_from_slice(&handler);
    let mut reference =
        Machine::load_kernel_test_program(PhysicalAddress(0), ENTRY, &image).unwrap();
    assert_eq!(
        reference.run(request(2)),
        RunReport {
            exit: ExecutionExit::BudgetExhausted,
            retired: 2
        }
    );
    let mut mixed = Machine::new(VirtualAddress(0));
    mixed.restore(&reference.snapshot());
    let exception = RunReport {
        exit: ExecutionExit::SoftwareExceptionDelivered {
            exception: SoftwareException::Syscall,
        },
        retired: 0,
    };
    assert_eq!(reference.run(request(1)), exception);
    assert_eq!(mixed.run_integer_ir(request(1)).run, exception);
    assert_eq!(
        mixed.observe_cpu().pc,
        VirtualAddress(0xffff_ffff_8000_0180)
    );
    assert_eq!(
        mixed.run_integer_ir(request(2)).run,
        reference.run(request(2))
    );
    let cpu = mixed.observe_cpu();
    assert_eq!(cpu.register(4), Some(0xffff_ffff_8000_0020));
    assert_eq!(cpu.register(5), Some(ENTRY.0 + 4));
    assert_eq!(mixed.state_digest(), reference.state_digest());
}

#[test]
fn signed_zero_branches_observe_the_full_sign_and_the_correct_slot() {
    // NEC Chapter 16. In the kernel profile, the sign is bit 63. Link is
    // unconditional even when an untaken likely branch annuls its slot.
    let cases = [
        (0x0500_0003, [true, false, false], false, false), // bltz t0
        (0x0501_0003, [false, true, true], false, false),  // bgez t0
        (0x0502_0003, [true, false, false], true, false),  // bltzl t0
        (0x0503_0003, [false, true, true], true, false),   // bgezl t0
        (0x0510_0003, [true, false, false], false, true),  // bltzal t0
        (0x0511_0003, [false, true, true], false, true),   // bgezal t0
        (0x0512_0003, [true, false, false], true, true),   // bltzall t0
        (0x0513_0003, [false, true, true], true, true),    // bgezall t0
        (0x1900_0003, [true, true, false], false, false),  // blez t0
        (0x1d00_0003, [false, false, true], false, false), // bgtz t0
        (0x5900_0003, [true, true, false], true, false),   // blezl t0
        (0x5d00_0003, [false, false, true], true, false),  // bgtzl t0
        // Extra rt names the negative base register. Keep the signed comparison
        // against zero, including the untaken likely branch's annul.
        (0x1909_0003, [true, true, false], false, false),
        (0x1d09_0003, [false, false, true], false, false),
        (0x5909_0003, [true, true, false], true, false),
        (0x5d09_0003, [false, false, true], true, false),
    ];
    let inputs = [0xffff_ffff_0000_0000u64, 0, 0x8000_0000];
    let branch_pc = VirtualAddress(ENTRY.0 + 12);
    for (branch, directions, likely, link) in cases {
        for (input, taken) in inputs.into_iter().zip(directions) {
            let words = [
                0x3c09_a000, // lui t1, $a000
                0xdd28_1200, // ld t0, $1200(t1)
                0x341f_6abc, // ori ra, zero, $6abc
                branch,
                0x3410_0001, // ori s0, zero, 1 in the slot
            ];
            let mut bytes = encode(&words);
            bytes.resize(0x200, 0);
            bytes.extend(input.to_be_bytes());
            let mut reference = Machine::load_kernel_test_program(LOAD, ENTRY, &bytes).unwrap();
            assert_eq!(reference.run(request(3)).retired, 3);
            let mut ir = Machine::new(VirtualAddress(0));
            ir.restore(&reference.snapshot());

            let report = ir.run_integer_ir(request(1));
            assert_eq!(report.run, reference.run(request(1)));
            assert_eq!(report.run.exit, ExecutionExit::BudgetExhausted);
            let target = VirtualAddress(branch_pc.0 + if taken { 16 } else { 8 });
            let cpu = ir.observe_cpu();
            assert_eq!(
                cpu.register(31),
                Some(if link { branch_pc.0 + 8 } else { 0x6abc })
            );
            if likely && !taken {
                assert_eq!(cpu.delay_slot, None);
                assert_eq!(cpu.pc, target);
                assert_eq!(cpu.register(16), Some(0));
            } else {
                assert_eq!(cpu.pc, VirtualAddress(branch_pc.0 + 4));
                assert_eq!(
                    cpu.delay_slot,
                    Some(DelaySlot {
                        branch_pc,
                        resume_pc: target,
                    })
                );
                assert_eq!(ir.run_integer_ir(request(1)).run, reference.run(request(1)));
                assert_eq!(ir.observe_cpu().pc, target);
                assert_eq!(ir.observe_cpu().register(16), Some(1));
            }
            assert_eq!(ir.state_digest(), reference.state_digest());
            assert_eq!(
                report.ir_retired, 1,
                "branch {branch:08x}, input {input:016x}"
            );
        }
    }
}

#[test]
fn bgezal_with_ra_as_source_samples_before_linking() {
    // The pinned VR4300 probe observes the old sign and the new slot-visible RA.
    let words = [
        0x341f_7000, // ori ra, zero, $7000, positive before linking
        0x07f1_0003, // bgezal ra, +12
        0x03e0_8025, // or s0, ra, zero
    ];
    let mut reference = Machine::load_kernel_test_program(LOAD, ENTRY, &encode(&words)).unwrap();
    let mut ir = Machine::new(VirtualAddress(0));
    ir.restore(&reference.snapshot());
    let report = ir.run_integer_ir(request(3));
    assert_eq!(report.run, reference.run(request(3)));
    assert_eq!(report.run.exit, ExecutionExit::BudgetExhausted);
    assert_eq!(ir.observe_cpu().pc, VirtualAddress(ENTRY.0 + 20));
    assert_eq!(ir.observe_cpu().register(16), Some(ENTRY.0 + 12));
    assert_eq!(ir.observe_cpu().register(31), Some(ENTRY.0 + 12));
    assert_eq!(ir.state_digest(), reference.state_digest());
    assert_eq!(report.ir_retired, 3);

    let mut portable = Machine::load_test_program(LOAD, ENTRY, &encode(&words)).unwrap();
    let report = portable.run_integer_ir(request(3));
    assert_eq!(
        report.run,
        RunReport {
            exit: ExecutionExit::UnsupportedInstruction { word: words[1] },
            retired: 1,
        }
    );
    assert_eq!(portable.observe_cpu().register(31), Some(0x7000));
    assert_eq!(portable.observe_cpu().delay_slot, None);
}

#[test]
fn backward_branch_preserves_its_pending_slot_on_nested_likely_rejection() {
    let words = [
        0x3408_0001, // ori t0, zero, 1
        0x1000_fffe, // beq zero, zero, -2 back to ENTRY
        0x5100_0002, // beql t0, zero, +2 (untaken but still a nested branch)
    ];
    let mut reference = Machine::load_test_program(LOAD, ENTRY, &encode(&words)).unwrap();
    let mut ir = Machine::new(VirtualAddress(0));
    ir.restore(&reference.snapshot());
    let setup = ir.run_integer_ir(request(2));
    assert_eq!(setup.run, reference.run(request(2)));
    assert_eq!(
        ir.observe_cpu().delay_slot,
        Some(DelaySlot {
            branch_pc: VirtualAddress(ENTRY.0 + 4),
            resume_pc: ENTRY,
        })
    );
    let before = ir.state_digest();
    let result = ir.run_integer_ir(request(2));
    assert_eq!(result.run, reference.run(request(2)));
    assert_eq!(
        result.run,
        RunReport {
            exit: ExecutionExit::UnsupportedInstruction { word: words[2] },
            retired: 0,
        }
    );
    assert_eq!(result.ir_retired, 0);
    assert_eq!(ir.state_digest(), before);
    assert_eq!(setup.ir_retired, 2);
}

#[test]
fn compares_execution_across_a_pending_branch_and_an_aligned_store() {
    let words = [
        0x3c08_a000, // lui t0, $a000
        0x1000_0002, // beq zero, zero, +2
        0x3809_007f, // xori t1, zero, $7f, in the slot
        0x3409_0001, // ori t1, zero, 1, skipped
        0xad09_2000, // sw t1, $2000(t0)
    ];
    let mut machine = Machine::load_test_program(LOAD, ENTRY, &encode(&words)).unwrap();
    let at = GuestTime::from_ticks(2);
    let slot = VirtualAddress(ENTRY.0 + 8);
    let middle = machine.run_integer_ir(RunRequest {
        stop_at: Some(slot),
        event_at: Some(at),
        instruction_budget: 2,
    });
    assert_eq!(
        middle.run,
        RunReport {
            exit: ExecutionExit::EventDue { at },
            retired: 2,
        }
    );
    assert_eq!(middle.ir_retired, 2);
    assert_eq!(machine.observe_cpu().pc, slot);
    assert_eq!(
        machine.observe_cpu().delay_slot,
        Some(DelaySlot {
            branch_pc: VirtualAddress(ENTRY.0 + 4),
            resume_pc: VirtualAddress(ENTRY.0 + 16),
        })
    );
    assert_eq!(machine.observe_word(PhysicalAddress(0x2000)), Some(0));
    let mut reference = Machine::new(VirtualAddress(0));
    reference.restore(&machine.snapshot());
    let bounds = RunRequest {
        stop_at: Some(VirtualAddress(ENTRY.0 + 20)),
        ..request(2)
    };
    let resumed = machine.run_integer_ir(bounds);
    assert_eq!(resumed.run, reference.run(bounds));
    assert_eq!(resumed.run.exit, ExecutionExit::ReachedPc);
    assert_eq!(resumed.run.retired, 2);
    assert_eq!(resumed.ir_retired, 2);
    assert_eq!(machine.observe_word(PhysicalAddress(0x2000)), Some(0x7f));
    assert_eq!(machine.state_digest(), reference.state_digest());
}

#[test]
fn uncovered_encodings_and_precise_exception_fallback_keep_reference_effects() {
    for word in [
        0x3c28_8000, // LUI with nonzero rs
        0x012a_9867, // NOR with nonzero shift field
    ] {
        let mut machine = Machine::load_test_program(LOAD, ENTRY, &encode(&[word])).unwrap();
        let before = machine.state_digest();
        let exit = machine.run_integer_ir(request(1));
        assert_eq!(
            exit.run,
            RunReport {
                exit: ExecutionExit::UnsupportedInstruction { word },
                retired: 0,
            }
        );
        assert_eq!(exit.ir_retired, 0);
        assert_eq!(machine.state_digest(), before);
    }

    let words = [
        0x3408_0001, // ori t0, zero, 1
        0x1000_0001, // beq zero, zero, +1
        0x0000_000d, // break in the slot
    ];
    let mut reference = Machine::load_kernel_test_program(LOAD, ENTRY, &encode(&words)).unwrap();
    let mut ir = Machine::new(VirtualAddress(0));
    ir.restore(&reference.snapshot());
    let result = ir.run_integer_ir(request(8));
    assert_eq!(result.run, reference.run(request(8)));
    assert_eq!(
        result.run,
        RunReport {
            exit: ExecutionExit::SoftwareExceptionDelivered {
                exception: SoftwareException::Breakpoint,
            },
            retired: 2,
        }
    );
    assert_eq!(result.ir_retired, 2);
    assert_eq!(ir.observe_cpu().pc, VirtualAddress(0xffff_ffff_8000_0180));
    assert_eq!(ir.state_digest(), reference.state_digest());
}

#[test]
fn runs_wrapping_word_arithmetic_with_full_width_sources() {
    // NEC U10504EJ7V0UM00 pp. 373–374 and 514 describe wrap and
    // sign-extension. Pinned Nemu arithmetic cases establish the result on
    // VR4300 inputs whose high words are not sign-extensions.
    let words = [
        0x3c08_a000, // lui t0, $a000
        0x3508_1200, // ori t0, t0, $1200
        0xdd09_0000, // ld t1, 0(t0)
        0xdd0a_0008, // ld t2, 8(t0)
        0xdd0b_0010, // ld t3, 16(t0)
        0xdd0c_0018, // ld t4, 24(t0)
        0x2530_0001, // addiu s0, t1, 1
        0x2551_ffff, // addiu s1, t2, -1
        0x012b_9021, // addu s2, t1, t3
        0x018b_9821, // addu s3, t4, t3
        0x014b_a023, // subu s4, t2, t3
        0x000b_a823, // subu s5, zero, t3
        0x0140_b021, // addu s6, t2, zero (still sign-extends)
        0x2577_8000, // addiu s7, t3, -32768
        0x254a_ffff, // addiu t2, t2, -1
        0x012b_5823, // subu t3, t1, t3
        0x012b_0021, // addu zero, t1, t3
        0x012a_0023, // subu zero, t1, t2
    ];
    let mut bytes = encode(&words);
    bytes.resize(0x200, 0);
    for operand in [
        0x1122_3344_7fff_ffffu64,
        0xfedc_ba98_8000_0000,
        0xaabb_ccdd_0000_0001,
        0x0102_0304_ffff_ffff,
    ] {
        bytes.extend(operand.to_be_bytes());
    }
    let mut reference = Machine::load_kernel_test_program(LOAD, ENTRY, &bytes).unwrap();
    let mut ir = Machine::new(VirtualAddress(0));
    ir.restore(&reference.snapshot());
    let bounds = request(words.len() as u64);
    let result = ir.run_integer_ir(bounds);
    assert_eq!(result.run, reference.run(bounds));
    assert_eq!(result.run.exit, ExecutionExit::BudgetExhausted);
    let cpu = ir.observe_cpu();
    assert_eq!(cpu.register(0), Some(0));
    assert_eq!(cpu.register(10), Some(0x7fff_ffff));
    assert_eq!(cpu.register(11), Some(0x7fff_fffe));
    assert_eq!(
        &cpu.registers()[16..24],
        &[
            0xffff_ffff_8000_0000,
            0x7fff_ffff,
            0xffff_ffff_8000_0000,
            0,
            0x7fff_ffff,
            u64::MAX,
            0xffff_ffff_8000_0000,
            0xffff_ffff_ffff_8001,
        ]
    );
    assert_eq!(ir.state_digest(), reference.state_digest());
    assert_eq!(result.ir_retired, words.len() as u64);
}

#[test]
fn wrapping_word_arithmetic_preserves_portable_and_exception_fallback() {
    for (word, expected) in [
        (
            0x2530_0001,
            ExecutionExit::UnsupportedInstruction { word: 0x2530_0001 },
        ), // ADDIU
        (
            0x012a_8021,
            ExecutionExit::UnsupportedInstruction { word: 0x012a_8021 },
        ), // ADDU
        (
            0x012a_8023,
            ExecutionExit::UnsupportedInstruction { word: 0x012a_8023 },
        ), // SUBU
        (
            0x012a_8061,
            ExecutionExit::UnsupportedInstruction { word: 0x012a_8061 },
        ), // ADDU with nonzero shift field
        (0x2130_0001, ExecutionExit::ArithmeticOverflowDelivered), // ADDI
        (0x012a_8020, ExecutionExit::ArithmeticOverflowDelivered), // ADD
    ] {
        let words = [
            0x3c08_a000, // lui t0, $a000
            0x3508_1200, // ori t0, t0, $1200
            0xdd09_0000, // ld t1, 0(t0)
            0x340a_0001, // ori t2, zero, 1
            word,
        ];
        let mut bytes = encode(&words);
        bytes.resize(0x200, 0);
        bytes.extend(0x1122_3344_7fff_ffffu64.to_be_bytes());
        let mut reference = match expected {
            ExecutionExit::ArithmeticOverflowDelivered => {
                Machine::load_kernel_test_program(LOAD, ENTRY, &bytes).unwrap()
            }
            _ => Machine::load_test_program(LOAD, ENTRY, &bytes).unwrap(),
        };
        let mut ir = Machine::new(VirtualAddress(0));
        ir.restore(&reference.snapshot());
        let result = ir.run_integer_ir(request(6));
        assert_eq!(result.run, reference.run(request(6)));
        assert_eq!(
            result.run,
            RunReport {
                exit: expected,
                retired: 4
            }
        );
        assert_eq!(result.ir_retired, 4);
        assert_eq!(ir.observe_cpu().register(16), Some(0));
        assert_eq!(ir.state_digest(), reference.state_digest());
    }
}

#[test]
fn word_loads_extend_the_bus_word_and_sample_aliased_base_before_the_write() {
    let words = [
        0x3c08_a000, // lui t0, $a000
        0x3508_1204, // ori t0, t0, $1204
        0x8d10_fffc, // lw s0, -4(t0)
        0x9d11_fffc, // lwu s1, -4(t0)
        0x8d08_0000, // lw t0, 0(t0)
    ];
    let mut bytes = encode(&words);
    bytes.resize(0x200, 0);
    bytes.extend(0x8102_0304u32.to_be_bytes());
    bytes.extend(0xf102_0300u32.to_be_bytes());
    let mut reference = Machine::load_test_program(LOAD, ENTRY, &bytes).unwrap();
    let mut ir = Machine::new(VirtualAddress(0));
    ir.restore(&reference.snapshot());
    let bounds = request(words.len() as u64);
    let report = ir.run_integer_ir(bounds);
    assert_eq!(report.run, reference.run(bounds));
    assert_eq!(report.run.exit, ExecutionExit::BudgetExhausted);
    let cpu = ir.observe_cpu();
    assert_eq!(cpu.register(16), Some(0xffff_ffff_8102_0304));
    assert_eq!(cpu.register(17), Some(0x8102_0304));
    assert_eq!(cpu.register(8), Some(0xffff_ffff_f102_0300));
    assert_eq!(ir.state_digest(), reference.state_digest());
    assert_eq!(report.ir_retired, 5);
}

#[test]
fn byte_and_halfword_loads_extend_values_and_preserve_aliased_addresses() {
    // VR4300 user manual, chapter 16: the low address bits choose the
    // big-endian lane, and the signed forms extend the selected byte/halfword.
    let words = [
        0x3c08_a000, // lui t0, $a000
        0x3508_1202, // ori t0, t0, $1202
        0x8110_ffff, // lb s0, -1(t0)
        0x9111_ffff, // lbu s1, -1(t0)
        0x8512_0000, // lh s2, 0(t0)
        0x9508_0000, // lhu t0, 0(t0), replacing the base
    ];
    let mut bytes = encode(&words);
    bytes.resize(0x200, 0);
    bytes.extend([0x11, 0x91, 0xe2, 0x35]);
    let mut reference = Machine::load_test_program(LOAD, ENTRY, &bytes).unwrap();
    let mut ir = Machine::new(VirtualAddress(0));
    ir.restore(&reference.snapshot());

    let bounds = request(words.len() as u64);
    let report = ir.run_integer_ir(bounds);
    assert_eq!(report.run, reference.run(bounds));
    assert_eq!(report.run.exit, ExecutionExit::BudgetExhausted);
    let cpu = ir.observe_cpu();
    assert_eq!(cpu.register(16), Some(0xffff_ffff_ffff_ff91));
    assert_eq!(cpu.register(17), Some(0x91));
    assert_eq!(cpu.register(18), Some(0xffff_ffff_ffff_e235));
    assert_eq!(cpu.register(8), Some(0xe235));
    assert_eq!(ir.state_digest(), reference.state_digest());
    assert_eq!(report.ir_retired, words.len() as u64);
}

#[test]
fn unaligned_integer_loads_in_a_live_slot_deliver_precise_exceptions() {
    for load in [0x8d10_0001, 0x8510_0001, 0x9510_0001] {
        check_unaligned_integer_load(load);
    }
}

fn check_unaligned_integer_load(load: u32) {
    let words = [
        0x3c08_a000, // lui t0, $a000
        0x0800_0404, // j $a0001010
        load,        // lw, lh or lhu s0, 1(t0) in the slot
    ];
    let handler = [
        0x4002_6800, // mfc0 v0, Cause
        0x4023_7000, // dmfc0 v1, EPC
    ];
    let mut image = vec![0; LOAD.0 as usize + size_of_val(&words)];
    image[LOAD.0 as usize..].copy_from_slice(&encode(&words));
    image[0x180..0x188].copy_from_slice(&encode(&handler));
    let mut reference =
        Machine::load_kernel_test_program(PhysicalAddress(0), ENTRY, &image).unwrap();
    let mut ir = Machine::new(VirtualAddress(0));
    ir.restore(&reference.snapshot());
    assert_eq!(ir.run_integer_ir(request(2)).run, reference.run(request(2)));
    assert_eq!(
        ir.observe_cpu().delay_slot,
        Some(DelaySlot {
            branch_pc: VirtualAddress(ENTRY.0 + 4),
            resume_pc: VirtualAddress(ENTRY.0 + 16),
        })
    );
    let snapshot = ir.snapshot();
    let fault = RunReport {
        exit: ExecutionExit::AddressErrorDelivered {
            address: VirtualAddress(0xffff_ffff_a000_0001),
            access: pinch64_core::Access::Load,
        },
        retired: 0,
    };
    assert_eq!(reference.run(request(1)), fault);
    for _ in 0..2 {
        ir = Machine::new(VirtualAddress(0));
        ir.restore(&snapshot);
        let report = ir.run_integer_ir(request(1));
        assert_eq!(report.run, fault);
        assert_eq!(report.ir_retired, 0);
        assert_eq!(ir.observe_cpu().register(16), Some(0));
        assert_eq!(ir.observe_cpu().pc, VirtualAddress(0xffff_ffff_8000_0180));
        assert_eq!(ir.state_digest(), reference.state_digest());
        assert_eq!(ir.run_integer_ir(request(2)).run.retired, 2);
        assert_eq!(ir.observe_cpu().register(2), Some(0xffff_ffff_8000_0010));
        assert_eq!(ir.observe_cpu().register(3), Some(ENTRY.0 + 4));
    }
}

#[test]
fn sync_with_extra_fields_does_not_shift_into_rd() {
    let words = [
        0x3401_0003, // ori r1, zero, 3
        0x3402_0005, // ori r2, zero, 5
        0x3403_0007, // ori r3, zero, 7
        0x0022_184f, // sync with rs=1, rt=2, rd=3, sa=1
    ];
    let mut reference = Machine::load_kernel_test_program(LOAD, ENTRY, &encode(&words)).unwrap();
    let mut ir = Machine::new(VirtualAddress(0));
    ir.restore(&reference.snapshot());
    let report = ir.run_integer_ir(request(4));
    assert_eq!(report.run, reference.run(request(4)));
    assert_eq!(report.ir_retired, 4);
    assert_eq!(&ir.observe_cpu().registers()[1..4], &[3, 5, 7]);
    assert_eq!(ir.state_digest(), reference.state_digest());
}

#[test]
fn sync_preserves_portable_and_noncanonical_decode_boundaries() {
    for (word, has_cop0) in [
        (0x0000_000f, false),
        (0x0000_004f, false),
        (0x0000_008f, true),
    ] {
        let bytes = encode(&[word]);
        let mut reference = if has_cop0 {
            Machine::load_kernel_test_program(LOAD, ENTRY, &bytes).unwrap()
        } else {
            Machine::load_test_program(LOAD, ENTRY, &bytes).unwrap()
        };
        let mut mixed = Machine::new(VirtualAddress(0));
        mixed.restore(&reference.snapshot());
        let before = reference.state_digest();
        let report = mixed.run_integer_ir(request(1));
        assert_eq!(report.run, reference.run(request(1)));
        assert_eq!(report.run.retired, 0);
        assert_eq!(report.ir_retired, 0);
        assert_eq!(mixed.state_digest(), before);
        assert_eq!(reference.state_digest(), before);
    }
}

#[test]
fn nested_forms_without_evidence_stop_before_effects() {
    let jump = |target: u64| 0x0800_0000 | (target as u32 & 0x0fff_ffff) >> 2;
    let (t, u) = (ENTRY.0 + 16, ENTRY.0 + 24);
    // lui t0, $8000; ori t0, $1018: the KSEG0 alias of ENTRY + 24.
    let setup = [0x3c08_8000, 0x3508_1018];
    for (words, before) in [
        // An ERET in a displaced slot.
        (vec![jump(t), jump(u), 0, 0, 0x4200_0018, 0, 0], 2),
        // A third transfer in a displaced slot.
        (vec![jump(t), jump(u), 0, 0, jump(u), 0, 0], 2),
        // A J in the slot of a JR from KSEG1 to KSEG0.
        (
            [&setup[..], &[0x0100_0008, jump(t), 0, 0, 0, 0, 0]].concat(),
            3,
        ),
    ] {
        let image = encode(&words);
        let mut reference = Machine::load_kernel_test_program(LOAD, ENTRY, &image).unwrap();
        assert_eq!(reference.run(request(before)).retired, before);
        let digest = reference.state_digest();
        let mut ir = Machine::new(VirtualAddress(0));
        ir.restore(&reference.snapshot());
        let pc = reference.observe_cpu().pc.0;
        let word = words[(pc & 0xfff) as usize / 4];
        let expected = RunReport {
            exit: ExecutionExit::UnsupportedInstruction { word },
            retired: 0,
        };
        assert_eq!(reference.run(request(1)), expected);
        assert_eq!(ir.run_integer_ir(request(1)).run, expected);
        assert_eq!(reference.state_digest(), digest);
        assert_eq!(ir.state_digest(), digest);
    }
    // A JR there runs: only J and JAL take region bits from an address.
    let words = [&setup[..], &[0x0100_0008, 0x0100_0008, 0, 0, 0, 0, 0]].concat();
    let mut machine = Machine::load_kernel_test_program(LOAD, ENTRY, &encode(&words)).unwrap();
    assert_eq!(
        machine.run(request(6)),
        RunReport {
            exit: ExecutionExit::BudgetExhausted,
            retired: 6,
        }
    );
}
