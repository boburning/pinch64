// SPDX-License-Identifier: GPL-3.0-or-later

use pinch64_core::{
    Access, DelaySlot, ExecutionExit, GuestTime, Machine, PhysicalAddress, RunReport, RunRequest,
    TestLoadError, TestWriteError, VirtualAddress,
};

const ENTRY: VirtualAddress = VirtualAddress(0xffff_ffff_a000_1000);
const LOAD: PhysicalAddress = PhysicalAddress(0x1000);
const INPUT: PhysicalAddress = PhysicalAddress(0x2000);
const RESULT: PhysicalAddress = PhysicalAddress(0x2004);
const DONE: VirtualAddress = VirtualAddress(0xffff_ffff_a000_101c);

// First-party directed case. Instruction words are encoded from MIPS IV rev. 3.2,
// Appendix A, using the named operands below. Only the taken branch's delay slot
// reads the input. The skipped instruction would overwrite that value with 7.
const INPUT_PROGRAM: [u32; 9] = [
    0x3c08_a000, // lui r8, 0xa000
    0x3508_2000, // ori r8, r8, 0x2000
    0x2401_0001, // addiu r1, r0, 1
    0x1420_0002, // bne r1, r0, +2 words
    0x9102_0000, // lbu r2, 0(r8), delay slot
    0x2402_0007, // addiu r2, r0, 7, skipped
    0xad02_0004, // sw r2, 4(r8)
    0x1000_ffff, // beq r0, r0, -1 word (completion PC)
    0x0000_0000, // nop, parking-loop delay slot
];

fn encode(words: &[u32]) -> Vec<u8> {
    words.iter().flat_map(|word| word.to_be_bytes()).collect()
}

fn request(stop_at: Option<VirtualAddress>, instruction_budget: u64) -> RunRequest {
    RunRequest {
        stop_at,
        instruction_budget,
        event_at: None,
    }
}

#[test]
fn executes_repeats_and_restores_a_live_delay_slot_with_ordered_input() {
    let program = encode(&INPUT_PROGRAM);
    let mut machine = Machine::load_test_program(LOAD, ENTRY, &program).unwrap();
    let initial = machine.snapshot();
    let at = GuestTime::from_retired(4);
    let request_event = RunRequest {
        event_at: Some(at),
        ..request(Some(DONE), 4)
    };
    let event = RunReport {
        exit: ExecutionExit::EventDue { at },
        retired: 4,
    };
    assert_eq!(machine.run(request_event), event);
    let middle = machine.observe_cpu();
    let before_input = machine.snapshot();
    let middle_digest = machine.state_digest();
    assert_eq!(middle.pc, VirtualAddress(0xffff_ffff_a000_1010));
    assert_eq!(
        middle.delay_slot,
        Some(DelaySlot {
            branch_pc: VirtualAddress(0xffff_ffff_a000_100c),
            resume_pc: VirtualAddress(0xffff_ffff_a000_1018),
        })
    );
    assert_eq!(machine.observe_word(INPUT), Some(0));
    assert_eq!(
        machine.observe_bytes(LOAD, program.len()),
        Some(program.as_slice())
    );
    assert_eq!(machine.observe_cpu(), middle);
    assert_eq!(machine.state_digest(), middle_digest);
    assert_eq!(
        machine.record_test_write(PhysicalAddress(0x4000), 5),
        Err(TestWriteError::OutsideRam)
    );
    assert_eq!(machine.state_digest(), middle_digest);

    let first = machine.record_test_write(INPUT, 0x7f).unwrap();
    let second = machine.record_test_write(INPUT, 0x80).unwrap();
    assert_eq!((first.at, second.at), (at, at));
    let completed = RunReport {
        exit: ExecutionExit::ReachedPc,
        retired: 2,
    };
    assert_eq!(machine.run(request(Some(DONE), 2)), completed);
    let final_cpu = machine.observe_cpu();
    let final_digest = machine.state_digest();
    let final_ram = machine
        .observe_bytes(PhysicalAddress(0), 0x4000)
        .unwrap()
        .to_vec();
    assert_eq!(final_cpu.pc, DONE);
    assert_eq!(final_cpu.time.retired(), 6);
    assert_eq!(final_cpu.delay_slot, None);
    assert_eq!(final_cpu.register(1), Some(1));
    assert_eq!(final_cpu.register(2), Some(0x80));
    assert_eq!(final_cpu.register(8), Some(0xffff_ffff_a000_2000));
    assert_eq!(
        machine.observe_bytes(RESULT, 4),
        Some([0, 0, 0, 0x80].as_slice())
    );
    assert_eq!(
        machine.observe_bytes(LOAD, program.len()),
        Some(program.as_slice())
    );
    // Independent Python hashlib of the hand-derived state in the documented encoding.
    assert_eq!(
        final_digest,
        [
            0x9b, 0x8b, 0x25, 0x37, 0x9a, 0x08, 0xba, 0x68, 0xec, 0xba, 0x7b, 0x78, 0x10, 0x44,
            0x5a, 0x40, 0xbe, 0x61, 0xad, 0xa2, 0x56, 0xde, 0x5c, 0xc6, 0x92, 0x08, 0xbb, 0x1d,
            0x82, 0xf5, 0x05, 0x28,
        ]
    );

    for from_start in [false, true] {
        if from_start {
            machine.restore(&initial);
            assert_eq!(
                machine.replay_test_write(first),
                Err(TestWriteError::WrongTime)
            );
            assert_eq!(machine.run(request_event), event);
        } else {
            machine.restore(&before_input);
        }
        assert_eq!(machine.observe_cpu(), middle);
        assert_eq!(machine.observe_word(INPUT), Some(0));
        assert_eq!(machine.observe_word(RESULT), Some(0));
        assert_eq!(machine.state_digest(), middle_digest);
        machine.replay_test_write(first).unwrap();
        machine.replay_test_write(second).unwrap();
        assert_eq!(machine.run(request(Some(DONE), 2)), completed);
        assert_eq!(machine.observe_cpu(), final_cpu);
        assert_eq!(machine.observe_word(RESULT), Some(0x80));
        assert_eq!(
            machine.observe_bytes(PhysicalAddress(0), 0x4000),
            Some(final_ram.as_slice())
        );
        assert_eq!(machine.state_digest(), final_digest);
    }

    assert_eq!(
        machine.run(request(None, 2)),
        RunReport {
            exit: ExecutionExit::BudgetExhausted,
            retired: 2,
        }
    );
    assert_eq!(machine.observe_cpu().pc, DONE);
    assert_eq!(machine.observe_cpu().delay_slot, None);
}

#[test]
fn rejects_invalid_loading_and_stops_at_the_faulting_delay_slot() {
    let program = encode(&[
        0x3c08_a000, // lui r8, 0xa000
        0x1000_0001, // beq r0, r0, +1 word
        0xad08_0001, // sw r8, 1(r8), an unaligned store in the delay slot
        0x0000_000c, // SYSCALL (exception delivery outside the reference subset)
    ]);
    assert!(matches!(
        Machine::load_test_program(LOAD, ENTRY, &program[..3]),
        Err(TestLoadError::InvalidProgram)
    ));
    assert!(matches!(
        Machine::load_test_program(PhysicalAddress(0x3ffc), ENTRY, &program),
        Err(TestLoadError::OutsideRam)
    ));
    assert!(matches!(
        Machine::load_test_program(LOAD, VirtualAddress(ENTRY.0 + 2), &program),
        Err(TestLoadError::InvalidEntry)
    ));

    let fault_pc = VirtualAddress(ENTRY.0 + 8);
    let mut machine = Machine::load_test_program(LOAD, ENTRY, &program).unwrap();
    assert_eq!(
        machine.run(request(Some(fault_pc), 2)).exit,
        ExecutionExit::ReachedPc
    );
    let before = machine.observe_cpu();
    assert_eq!(
        before.delay_slot,
        Some(DelaySlot {
            branch_pc: VirtualAddress(ENTRY.0 + 4),
            resume_pc: VirtualAddress(ENTRY.0 + 12),
        })
    );
    assert_eq!(
        machine.run(request(None, 1)),
        RunReport {
            exit: ExecutionExit::AddressError {
                address: VirtualAddress(0xffff_ffff_a000_0001),
                access: Access::Store,
            },
            retired: 0,
        }
    );
    assert_eq!(machine.observe_cpu(), before);
    assert_eq!(
        machine.observe_bytes(PhysicalAddress(0), 8),
        Some([0; 8].as_slice())
    );

    let mut unknown =
        Machine::load_test_program(LOAD, VirtualAddress(ENTRY.0 + 12), &program).unwrap();
    let cpu = unknown.observe_cpu();
    assert_eq!(
        unknown.run(request(None, 1)),
        RunReport {
            exit: ExecutionExit::UnsupportedInstruction { word: 0x0000_000c },
            retired: 0,
        }
    );
    assert_eq!(unknown.observe_cpu(), cpu);
}
