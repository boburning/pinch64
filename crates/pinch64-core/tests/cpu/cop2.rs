// SPDX-License-Identifier: GPL-3.0-or-later

use pinch64_core::{
    ExecutionExit, Machine, PhysicalAddress, RunReport, RunRequest, VirtualAddress,
};

const ENTRY: VirtualAddress = VirtualAddress(0xffff_ffff_a000_1000);
const VECTOR: VirtualAddress = VirtualAddress(0xffff_ffff_8000_0180);
const READ_COP0: [u32; 3] = [
    0x4005_6800, // mfc0 a1, Cause
    0x4026_7000, // dmfc0 a2, EPC
    0x4007_4000, // mfc0 a3, BadVAddr
];
const ENABLE: [u32; 2] = [
    0x3c08_4000, // lui t0, $4000, CU2
    0x4088_6000, // mtc0 t0, Status
];
const VALUE: u64 = 0x0123_4567_89ab_cdef;

fn load(program: &[u32]) -> Machine {
    let mut image = vec![0; 0x1000 + program.len() * 4];
    image[0x200..0x208].copy_from_slice(&VALUE.to_be_bytes());
    for (offset, words) in [(0x180, READ_COP0.as_slice()), (0x1000, program)] {
        for (bytes, word) in image[offset..].as_chunks_mut::<4>().0.iter_mut().zip(words) {
            *bytes = word.to_be_bytes();
        }
    }
    Machine::load_kernel_test_program(PhysicalAddress(0), ENTRY, &image).unwrap()
}

fn request(budget: u64) -> RunRequest {
    RunRequest {
        instruction_budget: budget,
        stop_at: None,
        event_at: None,
    }
}

fn run(machine: &mut Machine, budget: u64) -> RunReport {
    machine.run(request(budget))
}

#[test]
fn disabled_cop2_checks_usability_before_memory_and_preserves_branch_restart() {
    // NEC §6.4.12: CU2 disabled selects CpU and CE=2. Effective address
    // errors and store effects must wait until the coprocessor is usable.
    for word in [
        0x4802_3000, // mfc2 v0, $6
        0x4842_3000, // cfc2 v0, $6
        0x48c2_3000, // ctc2 v0, $6
        0x4862_3000, // dcfc2 v0, $6
        0xc909_0201, // lwc2 $9, $201(t0), unaligned
        0xd909_0201, // ldc2 $9, $201(t0), unaligned
        0xe909_0200, // swc2 $9, $200(t0)
        0xf909_0200, // sdc2 $9, $200(t0)
    ] {
        let mut machine = load(&[0x3c08_a000, 0x1000_0001, word]);
        assert_eq!(run(&mut machine, 2).retired, 2);
        let prior = machine.observe_cpu();
        let snap = machine.snapshot();
        for _ in 0..2 {
            assert_eq!(
                run(&mut machine, 1),
                RunReport {
                    exit: ExecutionExit::Cop2UnusableDelivered,
                    retired: 0,
                }
            );
            let fault = machine.observe_cpu();
            assert_eq!(fault.pc, VECTOR, "word {word:08x}");
            assert_eq!(fault.time, prior.time);
            assert_eq!(fault.registers(), prior.registers());
            assert_eq!(fault.delay_slot, None);
            assert_eq!(
                machine.observe_bytes(PhysicalAddress(0x200), 8),
                Some(VALUE.to_be_bytes().as_slice())
            );
            assert_eq!(run(&mut machine, 3).retired, 3);
            let handler = machine.observe_cpu();
            assert_eq!(handler.register(5), Some(0xffff_ffff_a000_002c));
            assert_eq!(handler.register(6), Some(ENTRY.0 + 4));
            assert_eq!(handler.register(7), Some(0));
            machine.restore(&snap);
        }
    }
}

#[test]
fn word_and_doubleword_moves_share_the_full_latch_across_register_numbers() {
    // Pinned nemu64-test COP2MFCBehavior uses this same value to
    // distinguish full-width MTC2 from an accidental sign extension.
    let mut machine = load(&[
        ENABLE[0],
        ENABLE[1],
        0x3c08_a000, // lui t0, $a000
        0xdd09_0200, // ld t1, $200(t0)
        0x4889_f800, // mtc2 t1, $31
        0x4802_3000, // mfc2 v0, $6
        0x4823_2800, // dmfc2 v1, $5
        0x48a0_0800, // dmtc2 zero, $1
        0x4824_f000, // dmfc2 a0, $30
        0x48a9_1800, // dmtc2 t1, $3
        0x4825_0000, // dmfc2 a1, $0
    ]);
    let mut mixed = Machine::new(VirtualAddress(0));
    mixed.restore(&machine.snapshot());
    let prefix = run(&mut machine, 5);
    assert_eq!(prefix.retired, 5);
    let mixed_prefix = mixed.run_integer_ir(request(5));
    assert_eq!(mixed_prefix.run, prefix);
    assert_eq!(mixed.state_digest(), machine.state_digest());
    let snapshot = machine.snapshot();
    let expected = run(&mut machine, 6);
    assert_eq!(expected.retired, 6);
    let cpu = machine.observe_cpu();
    assert_eq!(cpu.register(2), Some(0xffff_ffff_89ab_cdef));
    assert_eq!(cpu.register(3), Some(VALUE));
    assert_eq!(cpu.register(4), Some(0));
    assert_eq!(cpu.register(5), Some(VALUE));

    let mut restored = Machine::new(VirtualAddress(0));
    restored.restore(&snapshot);
    let execution = restored.run_integer_ir(request(6));
    assert_eq!(execution.run, expected);
    assert_eq!(restored.state_digest(), machine.state_digest());
    assert_eq!(execution.ir_retired, execution.run.retired);
    assert_eq!(mixed_prefix.ir_retired, mixed_prefix.run.retired);
}

#[test]
fn word_control_moves_share_the_data_latch_and_keep_the_full_source() {
    // The pinned ares CFC2/CTC2 cases share one latch with the data moves.
    // Use a negative low word with a different upper half so truncation,
    // zero extension, and sign extension produce distinguishable values.
    let mut machine = load(&[
        ENABLE[0],
        ENABLE[1],
        0x3c08_a000, // lui t0, $a000
        0xdd09_0200, // ld t1, $200(t0)
        0x48c9_f800, // ctc2 t1, $31
        0x4823_2800, // dmfc2 v1, $5
        0x4842_3000, // cfc2 v0, $6
        0x4880_0800, // mtc2 zero, $1
        0x4844_f000, // cfc2 a0, $30
    ]);
    let mut mixed = Machine::new(VirtualAddress(0));
    mixed.restore(&machine.snapshot());
    let reference = run(&mut machine, 5);
    assert_eq!(reference.exit, ExecutionExit::BudgetExhausted);
    let prefix = mixed.run_integer_ir(request(5));
    assert_eq!(prefix.run, reference);
    assert_eq!(mixed.state_digest(), machine.state_digest());
    let snapshot = machine.snapshot();
    let expected = run(&mut machine, 4);
    assert_eq!(expected.exit, ExecutionExit::BudgetExhausted);
    let cpu = machine.observe_cpu();
    assert_eq!(cpu.register(2), Some(0xffff_ffff_89ab_cdef));
    assert_eq!(cpu.register(3), Some(VALUE));
    assert_eq!(cpu.register(4), Some(0));

    let mut restored = Machine::new(VirtualAddress(0));
    restored.restore(&snapshot);
    let execution = restored.run_integer_ir(request(4));
    assert_eq!(execution.run, expected);
    assert_eq!(restored.state_digest(), machine.state_digest());
    assert_eq!(execution.ir_retired, execution.run.retired);
    assert_eq!(prefix.ir_retired, prefix.run.retired);
}

#[test]
fn unsupported_doubleword_control_moves_raise_ri_with_ce2_when_usable() {
    for word in [0x4862_3000, 0x48e2_3000] {
        // DCFC2 and DCTC2
        let mut machine = load(&[ENABLE[0], ENABLE[1], word]);
        assert_eq!(run(&mut machine, 2).retired, 2);
        let snapshot = machine.snapshot();
        let expected = run(&mut machine, 1);
        assert_eq!(
            expected,
            RunReport {
                exit: ExecutionExit::ReservedInstructionDelivered { word },
                retired: 0,
            }
        );
        assert_eq!(machine.observe_cpu().pc, VECTOR);
        assert_eq!(run(&mut machine, 3).retired, 3);
        let handler = machine.observe_cpu();
        assert_eq!(handler.register(5), Some(0x2000_0028));
        assert_eq!(handler.register(6), Some(ENTRY.0 + 8));
        let mut restored = Machine::new(VirtualAddress(0));
        restored.restore(&snapshot);
        assert_eq!(restored.run_integer_ir(request(1)).run, expected);
        assert_eq!(restored.run_integer_ir(request(3)).run.retired, 3);
        assert_eq!(restored.state_digest(), machine.state_digest());
    }
}

#[test]
fn uncovered_enabled_encodings_remain_unsupported_before_effects() {
    for word in [
        0xc809_0200, // lwc2 $9, $200(zero)
        0xf809_0200, // sdc2 $9, $200(zero)
        0x4802_3001, // mfc2 lookalike with an unsupported low field
        0x48c2_3008, // ctc2 lookalike with an unsupported low field
    ] {
        let mut machine = load(&[ENABLE[0], ENABLE[1], word]);
        assert_eq!(run(&mut machine, 2).retired, 2);
        let before = machine.state_digest();
        let expected = RunReport {
            exit: ExecutionExit::UnsupportedInstruction { word },
            retired: 0,
        };
        let mut mixed = Machine::new(VirtualAddress(0));
        mixed.restore(&machine.snapshot());
        assert_eq!(run(&mut machine, 1), expected);
        assert_eq!(mixed.run_integer_ir(request(1)).run, expected);
        assert_eq!(machine.state_digest(), before);
        assert_eq!(mixed.state_digest(), before);
    }
}
