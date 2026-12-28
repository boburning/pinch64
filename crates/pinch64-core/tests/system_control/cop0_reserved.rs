// SPDX-License-Identifier: GPL-3.0-or-later

use pinch64_core::{
    ExecutionExit, Machine, PhysicalAddress, RunReport, RunRequest, VirtualAddress,
};

const ENTRY: u64 = 0xffff_ffff_a000_1000;
const VECTOR: VirtualAddress = VirtualAddress(0xffff_ffff_8000_0180);
const READ_COP0: [u32; 3] = [
    0x4003_6800, // mfc0 v1, Cause
    0x4024_7000, // dmfc0 a0, EPC
    0x4005_6000, // mfc0 a1, Status
];

fn image(program: &[u32], handler: &[u32]) -> Vec<u8> {
    let mut image = vec![0; 0x1000 + program.len() * 4];
    for (offset, words) in [(0x180, handler), (0x1000, program)] {
        for (bytes, word) in image[offset..].as_chunks_mut::<4>().0.iter_mut().zip(words) {
            *bytes = word.to_be_bytes();
        }
    }
    image
}

fn load(program: &[u32], handler: &[u32]) -> Machine {
    Machine::load_kernel_test_program(
        PhysicalAddress(0),
        VirtualAddress(ENTRY),
        &image(program, handler),
    )
    .unwrap()
}

fn run(machine: &mut Machine, instruction_budget: u64) -> RunReport {
    machine.run(RunRequest {
        instruction_budget,
        stop_at: None,
        event_at: None,
    })
}

#[test]
fn reserved_encodings_deliver_ri_before_retirement() {
    // NEC §6.4.13 and Tables 6-2/6-3. The pinned nemu64-test reserved
    // encoding probes distinguish RFE from the inert COP0 CO cases.
    for word in [
        0x7000_0000, // unallocated primary opcode
        0x012a_100a, // MIPS IV MOVZ, reserved on VR4300
        0x0022_0035, // unallocated SPECIAL slot among register traps
        0x0504_0000, // unallocated REGIMM selector
        0x042d_0000, // unallocated REGIMM slot among immediate traps
        0x4062_1800, // unallocated COP0 rs selector
        0x4200_0010, // obsolete RFE
        0x43ff_ffd0, // RFE with all ignored COP0 CO operands set
    ] {
        let mut machine = load(&[0x2402_002a, word], &READ_COP0);
        assert_eq!(run(&mut machine, 1).retired, 1);
        let before = machine.observe_cpu();
        let mut replay = Machine::new(VirtualAddress(0));
        replay.restore(&machine.snapshot());
        let expected = RunReport {
            exit: ExecutionExit::ReservedInstructionDelivered { word },
            retired: 0,
        };
        assert_eq!(run(&mut machine, 16), expected);
        let mixed = replay.run_integer_ir(RunRequest {
            stop_at: None,
            instruction_budget: 16,
            event_at: None,
        });
        assert_eq!(mixed.run, expected);
        assert_eq!(mixed.ir_retired, 0);
        assert_eq!(replay.state_digest(), machine.state_digest());
        let dispatched = machine.observe_cpu();
        assert_eq!(dispatched.pc, VECTOR, "word {word:08x}");
        assert_eq!(dispatched.time, before.time);
        assert_eq!(dispatched.registers(), before.registers());
        assert_eq!(run(&mut machine, 3).retired, 3);
        let handler = machine.observe_cpu();
        assert_eq!(handler.register(3), Some(10 << 2));
        assert_eq!(handler.register(4), Some(ENTRY + 4));
        assert_eq!(handler.register(5), Some(2));
    }
}

#[test]
fn ri_in_a_delay_slot_and_nested_entry_preserve_the_branch_restart_point() {
    let mut machine = load(
        &[0x1000_0002, 0x4200_0010], // beq zero, zero, +2; RFE
        &[0x0000_000a, READ_COP0[0], READ_COP0[1], READ_COP0[2]],
    );
    assert_eq!(run(&mut machine, 1).retired, 1);
    let slot = machine.snapshot();
    for _ in 0..2 {
        assert_eq!(run(&mut machine, 8).retired, 0);
        let entry = machine.observe_cpu();
        assert_eq!(entry.pc, VECTOR);
        assert_eq!(entry.delay_slot, None);
        assert_eq!(run(&mut machine, 8).retired, 0);
        assert_eq!(machine.observe_cpu(), entry);

        // Replace the handler's nested RI with NOP and read the saved frame.
        machine
            .record_test_write(PhysicalAddress(0x183), 0)
            .unwrap();
        assert_eq!(run(&mut machine, 4).retired, 4);
        let handler = machine.observe_cpu();
        assert_eq!(handler.register(3), Some(0xffff_ffff_8000_0028));
        assert_eq!(handler.register(4), Some(ENTRY));
        assert_eq!(handler.register(5), Some(2));
        machine.restore(&slot);
    }
}

#[test]
fn cop0_co_no_ops_preserve_tlb_state_and_eret_ignores_operand_bits() {
    let program = [
        0x2408_001b, // addiu t0, zero, 27
        0x4088_0000, // mtc0 t0, Index
        0x4200_0003, // inert CO function with canonical operands
        0x43ff_ffff, // inert CO function with all ignored operands set
        0x4002_0000, // mfc0 v0, Index
        0x0000_000c, // syscall
        0x2406_002a, // addiu a2, zero, 42
    ];
    let handler = [
        0x4004_7000, // mfc0 a0, EPC
        0x2484_0004, // addiu a0, a0, 4
        0x4084_7000, // mtc0 a0, EPC
        0x43ff_ffd8, // ERET with all ignored operands set
        0x2406_0063, // must not execute
    ];
    let mut machine = load(&program, &handler);
    let mut mixed = Machine::new(VirtualAddress(0));
    mixed.restore(&machine.snapshot());
    let entry = mixed.run_integer_ir(RunRequest {
        stop_at: None,
        instruction_budget: 16,
        event_at: None,
    });
    assert_eq!(entry.run, run(&mut machine, 16));
    assert_eq!(entry.ir_retired, 5);
    assert_eq!(machine.state_digest(), mixed.state_digest());
    assert_eq!(machine.observe_cpu().pc, VECTOR);
    assert_eq!(machine.observe_cpu().register(2), Some(27));
    assert_eq!(run(&mut machine, 3).retired, 3);
    let mut mixed = Machine::new(VirtualAddress(0));
    mixed.restore(&machine.snapshot());
    let result = mixed.run_integer_ir(RunRequest {
        stop_at: Some(VirtualAddress(ENTRY + 24)),
        instruction_budget: 1,
        event_at: None,
    });
    assert_eq!(run(&mut machine, 1).retired, 1);
    assert_eq!(
        result.run,
        RunReport {
            exit: ExecutionExit::ReachedPc,
            retired: 1
        }
    );
    assert_eq!(mixed.state_digest(), machine.state_digest());
    assert_eq!(mixed.observe_cpu().pc, VirtualAddress(ENTRY + 24));
    assert_eq!(mixed.observe_cpu().register(6), Some(0));
    assert_eq!(run(&mut mixed, 1).retired, 1);
    assert_eq!(mixed.observe_cpu().register(6), Some(42));
    assert_eq!(result.ir_retired, 1);
}

#[test]
fn eret_with_ignored_operands_in_a_restored_slot_returns_to_epc() {
    // nemu64-test 2084333 measures the plain ERET in a BEQ's slot.
    for word in [0x4200_0018, 0x43ff_ffd8] {
        let target = ENTRY + 28;
        let program = [
            0x3c08_0000 | (target as u32) >> 16,  // lui t0
            0x3508_0000 | target as u32 & 0xffff, // ori t0
            0x4088_7000,                          // mtc0 t0, EPC
            0x1000_0002,                          // beq zero, zero, +2
            word,
            0,
            0, // the branch's target
            0, // EPC
        ];
        let mut reference = load(&program, &[]);
        assert_eq!(run(&mut reference, 4).retired, 4);
        assert!(reference.observe_cpu().delay_slot.is_some());
        let mut mixed = Machine::new(VirtualAddress(0));
        mixed.restore(&reference.snapshot());
        let result = mixed.run_integer_ir(RunRequest {
            stop_at: None,
            instruction_budget: 1,
            event_at: None,
        });
        assert_eq!(result.run, run(&mut reference, 1));
        assert_eq!(
            result.run,
            RunReport {
                exit: ExecutionExit::BudgetExhausted,
                retired: 1,
            }
        );
        assert_eq!(result.ir_retired, 1);
        assert_eq!(mixed.observe_cpu().pc, VirtualAddress(target));
        assert_eq!(mixed.observe_cpu().delay_slot, None);
        assert_eq!(mixed.state_digest(), reference.state_digest());
    }
}

#[test]
fn word_cop0_control_transfers_retire_without_register_or_latch_effects() {
    let program = [
        0x2408_001b, // addiu t0, zero, 27
        0x4088_0000, // mtc0 t0, Index, seeds the write latch
        0x2402_0040, // addiu v0, zero, 64
        0x4042_6000, // cfc0 v0, Status
        0x40c2_6000, // ctc0 v0, Status
        0x4006_6000, // mfc0 a2, Status
        0x4027_3800, // dmfc0 a3, unused register 7 (write latch)
    ];
    let mut machine = load(&program, &[]);
    assert_eq!(
        run(&mut machine, program.len() as u64),
        RunReport {
            exit: ExecutionExit::BudgetExhausted,
            retired: program.len() as u64
        },
    );
    let mut mixed = load(&program, &[]);
    let mixed_run = mixed.run_integer_ir(RunRequest {
        stop_at: None,
        instruction_budget: program.len() as u64,
        event_at: None,
    });
    assert_eq!(mixed_run.run.retired, program.len() as u64);
    assert_eq!(mixed_run.ir_retired, program.len() as u64);
    assert_eq!(mixed.state_digest(), machine.state_digest());
    let cpu = machine.observe_cpu();
    assert_eq!(cpu.register(2), Some(64));
    assert_eq!(cpu.register(6), Some(0));
    assert_eq!(cpu.register(7), Some(27));
}

#[test]
fn cop0_branch_selectors_retire_without_creating_a_delay_slot() {
    // A normal branch would create a delay slot or annul the syscall.
    for selector in 0..4 {
        let word = 0x4100_0003 | (selector << 16);
        let mut machine = load(&[word, 0x0000_000c], &READ_COP0);
        assert_eq!(
            run(&mut machine, 1),
            RunReport {
                exit: ExecutionExit::BudgetExhausted,
                retired: 1
            }
        );
        let next = machine.observe_cpu();
        assert_eq!(next.pc, VirtualAddress(ENTRY + 4));
        assert_eq!(next.delay_slot, None);

        let mut replay = load(&[word, 0x0000_000c], &READ_COP0);
        let branch = replay.run_integer_ir(RunRequest {
            stop_at: None,
            instruction_budget: 1,
            event_at: None,
        });
        assert_eq!(
            branch.run,
            RunReport {
                exit: ExecutionExit::BudgetExhausted,
                retired: 1
            }
        );
        assert_eq!(branch.ir_retired, 1);
        assert_eq!(replay.state_digest(), machine.state_digest());
        let mut restored = Machine::new(VirtualAddress(0));
        restored.restore(&replay.snapshot());
        for candidate in [&mut machine, &mut restored] {
            assert_eq!(run(candidate, 1).retired, 0);
            assert_eq!(candidate.observe_cpu().pc, VECTOR);
            assert_eq!(run(candidate, 3).retired, 3);
            let handler = candidate.observe_cpu();
            assert_eq!(handler.register(3), Some(8 << 2));
            assert_eq!(handler.register(4), Some(ENTRY + 4));
        }
        assert_eq!(machine.state_digest(), restored.state_digest());
    }
}

#[test]
fn legacy_diagnostics_and_unmodeled_valid_instructions_keep_their_existing_exits() {
    let word = 0x7000_0000_u32;
    let mut legacy = Machine::load_test_program(
        PhysicalAddress(0x1000),
        VirtualAddress(ENTRY),
        &word.to_be_bytes(),
    )
    .unwrap();
    assert_eq!(
        run(&mut legacy, 1).exit,
        ExecutionExit::UnsupportedInstruction { word }
    );
    for word in [0x4022_8000, 0x40a2_8000] {
        // Doubleword transfers of Config are still outside this profile.
        let mut machine = load(&[word], &[]);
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
fn malformed_cop0_control_instructions_keep_their_precise_stop() {
    for word in [0x4042_6001, 0x40c2_6001, 0x4104_0003] {
        let mut machine = load(&[word], &[]);
        let before = machine.state_digest();
        let report = machine.run_integer_ir(RunRequest {
            stop_at: None,
            instruction_budget: 1,
            event_at: None,
        });
        assert_eq!(
            report.run,
            RunReport {
                exit: ExecutionExit::UnsupportedInstruction { word },
                retired: 0,
            }
        );
        assert_eq!(report.ir_retired, 0);
        assert_eq!(machine.state_digest(), before);
    }
}
