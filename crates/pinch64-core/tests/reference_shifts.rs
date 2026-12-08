// SPDX-License-Identifier: GPL-3.0-or-later

use pinch64_core::{
    ExecutionExit, Machine, PhysicalAddress, RunReport, RunRequest, VirtualAddress,
};

const ENTRY: u64 = 0xffff_ffff_a000_1000;
const VARIABLE: u32 = 0x0041_1800; // rd=r3, rt=r1, rs=r2
const IMMEDIATE: u32 = 0x0001_1800; // rd=r3, rt=r1

fn run(instruction: u32, value: u64, count: u64, kernel: bool) -> (Machine, RunReport) {
    let words = [
        0x3c08_a000, // lui r8, $a000
        0xdd01_1010, // ld r1, $1010(r8)
        0xdd02_1018, // ld r2, $1018(r8)
        instruction,
        (value >> 32) as u32,
        value as u32,
        (count >> 32) as u32,
        count as u32,
    ];
    let bytes: Vec<_> = words.iter().flat_map(|word| word.to_be_bytes()).collect();
    let load = if kernel {
        Machine::load_kernel_test_program
    } else {
        Machine::load_test_program
    };
    let mut machine = load(PhysicalAddress(0x1000), VirtualAddress(ENTRY), &bytes).unwrap();
    let result = machine.run(RunRequest {
        stop_at: Some(VirtualAddress(ENTRY + 16)),
        instruction_budget: 4,
        event_at: None,
    });
    (machine, result)
}

fn gives(instruction: u32, input: u64, count: u64, value: u64) {
    let (machine, result) = run(instruction, input, count, false);
    assert_result(machine, result, instruction, value);
}

fn assert_result(machine: Machine, result: RunReport, instruction: u32, value: u64) {
    assert_eq!(
        result,
        RunReport {
            exit: ExecutionExit::ReachedPc,
            retired: 4
        },
        "encoding {instruction:#010x}"
    );
    assert_eq!(
        machine.observe_cpu().register(3),
        Some(value),
        "encoding {instruction:#010x}"
    );
}

#[test]
fn kernel_immediate_right_shifts_use_the_vr4300_operand_width() {
    // The pinned Nemu hardware probes distinguish a full-register SRA
    // from a low-word SRL. Both sign-extend their final 32-bit result.
    for (input, shift, sra, srl) in [
        (
            0x0000_0000_8234_5678,
            0,
            0xffff_ffff_8234_5678,
            0xffff_ffff_8234_5678,
        ),
        (0x0123_4567_89ab_cdef, 4, 0x789a_bcde, 0x089a_bcde),
        (0x0000_0008_789a_bcde, 4, 0xffff_ffff_8789_abcd, 0x0789_abcd),
    ] {
        for (opcode, expected) in [(3, sra), (2, srl)] {
            let instruction = IMMEDIATE | (shift << 6) | opcode;
            let (machine, result) = run(instruction, input, 0, true);
            assert_result(machine, result, instruction, expected);
        }
    }
}

#[test]
fn kernel_variable_right_shifts_mask_counts_before_using_the_operand() {
    // The pinned ares SRAV/SRLV semantics use the same register views
    // with the low five bits of RS. Exercise a masked zero as well.
    let input = 0x0000_0008_89ab_cdef;
    for (opcode, count, expected) in [
        (7, 0x1234_5678_0000_0024, 0xffff_ffff_889a_bcde), // SRAV by four
        (6, 0x1234_5678_0000_0024, 0x089a_bcde),           // SRLV by four
        (7, 0xffff_ffff_ffff_ffc0, 0xffff_ffff_89ab_cdef),
        (6, 0xffff_ffff_ffff_ffc0, 0xffff_ffff_89ab_cdef),
    ] {
        let instruction = VARIABLE | opcode;
        let (machine, result) = run(instruction, input, count, true);
        assert_result(machine, result, instruction, expected);
    }
}

#[test]
fn variable_word_shifts_mask_counts_and_extend_results() {
    // MIPS IV A-135/A-141/A-143. A count of 33 is one for word shifts.
    let negative_word = 0xffff_ffff_8000_0001;
    gives(VARIABLE | 4, negative_word, 33, 2); // SLLV
    gives(VARIABLE | 6, negative_word, 33, 0x4000_0000); // SRLV
    gives(VARIABLE | 7, negative_word, 33, 0xffff_ffff_c000_0000); // SRAV
    // SLLV with zero count sign-extends a word even when the input upper bits differ.
    gives(
        VARIABLE | 4,
        0x1234_5678_8000_0001,
        0xffff_ffff_ffff_ffe0,
        negative_word,
    );
    gives(VARIABLE | 6, negative_word, 32, negative_word);
}

#[test]
fn doubleword_shifts_distinguish_the_extended_immediates() {
    // MIPS IV A-63–A-71. The +32 encodings use 36 here, not 4.
    let input = 0x8000_0001_8000_0001;
    let base = IMMEDIATE | (4 << 6);
    for (opcode, expected) in [
        (0x38, 0x0000_0018_0000_0010), // DSLL
        (0x3a, 0x0800_0000_1800_0000), // DSRL
        (0x3b, 0xf800_0000_1800_0000), // DSRA
        (0x3c, 0x0000_0010_0000_0000), // DSLL32
        (0x3e, 0x0000_0000_0800_0000), // DSRL32
        (0x3f, 0xffff_ffff_f800_0000), // DSRA32
    ] {
        gives(base | opcode, input, 0, expected);
    }
}

#[test]
fn variable_doubleword_shifts_use_six_count_bits() {
    let input = 0x8000_0001_8000_0001;
    gives(VARIABLE | 0x14, input, 65, 0x0000_0003_0000_0002); // DSLLV
    gives(VARIABLE | 0x16, input, 127, 1); // DSRLV by 63
    gives(VARIABLE | 0x17, input, 127, u64::MAX); // DSRAV by 63
    gives(VARIABLE | 0x17, input, 64, input); // DSRAV by zero
}

#[test]
fn unsupported_word_inputs_and_reserved_fields_preserve_destination() {
    let nonword = 0x1234_5678_8000_0001;
    for instruction in [
        IMMEDIATE | 2,                // SRL with nonword operand
        IMMEDIATE | 3,                // SRA with nonword operand
        VARIABLE | 6,                 // SRLV with nonword operand
        VARIABLE | 7,                 // SRAV with nonword operand
        VARIABLE | (1 << 6) | 0x14,   // DSLLV with reserved field
        IMMEDIATE | (2 << 21) | 0x3a, // DSRL with reserved field
    ] {
        let (machine, report) = run(instruction, nonword, 1, false);
        assert_eq!(
            report,
            RunReport {
                exit: ExecutionExit::UnsupportedInstruction { word: instruction },
                retired: 3
            }
        );
        assert_eq!(machine.observe_cpu().register(3), Some(0));
        assert_eq!(machine.observe_cpu().pc, VirtualAddress(ENTRY + 12));
    }
}
