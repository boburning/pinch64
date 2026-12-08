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
fn compares_execution_across_a_pending_branch_and_a_reference_store() {
    let words = [
        0x3c08_a000, // lui t0, $a000
        0x1000_0002, // beq zero, zero, +2
        0x3809_007f, // xori t1, zero, $7f, in the slot
        0x3409_0001, // ori t1, zero, 1, skipped
        0xad09_2000, // sw t1, $2000(t0)
    ];
    let mut machine = Machine::load_test_program(LOAD, ENTRY, &encode(&words)).unwrap();
    let at = GuestTime::from_retired(2);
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
    assert_eq!(middle.ir_retired, 1);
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
    assert_eq!(resumed.ir_retired, 1);
    assert_eq!(machine.observe_word(PhysicalAddress(0x2000)), Some(0x7f));
    assert_eq!(machine.state_digest(), reference.state_digest());
}

#[test]
fn uncovered_encodings_and_precise_exception_fallback_keep_reference_effects() {
    let malformed_lui = 0x3c28_8000; // LUI with a nonzero rs field
    let mut machine = Machine::load_test_program(LOAD, ENTRY, &encode(&[malformed_lui])).unwrap();
    let before = machine.state_digest();
    let exit = machine.run_integer_ir(request(1));
    assert_eq!(
        exit.run,
        RunReport {
            exit: ExecutionExit::UnsupportedInstruction {
                word: malformed_lui,
            },
            retired: 0,
        }
    );
    assert_eq!(exit.ir_retired, 0);
    assert_eq!(machine.state_digest(), before);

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
    assert_eq!(result.ir_retired, 1);
    assert_eq!(ir.observe_cpu().pc, VirtualAddress(0xffff_ffff_8000_0180));
    assert_eq!(ir.state_digest(), reference.state_digest());
}
