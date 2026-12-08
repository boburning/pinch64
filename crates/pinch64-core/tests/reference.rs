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

#[test]
fn branch_likely_retirement_exposes_only_executed_slots() {
    // MIPS IV rev. 3.2, BEQL, BNEL, BGTZL and BLEZL entries. The taken
    // path executes the slot at PC+4 then jumps to PC+12. Otherwise PC+8
    // is the next instruction and the slot never retires.
    for (setup, branch, taken) in [
        (0x2401_0000, 0x5020_0002, true),  // beql r1, r0, +2 with r1=0
        (0x2401_0001, 0x5020_0002, false), // beql with r1=1
        (0x2401_0001, 0x5420_0002, true),  // bnel with r1=1
        (0x2401_0000, 0x5420_0002, false), // bnel with r1=0
        (0x2401_0000, 0x5820_0002, true),  // blezl r1, +2 with r1=0
        (0x2401_ffff, 0x5820_0002, true),  // blezl with r1=-1
        (0x2401_0001, 0x5820_0002, false), // blezl with r1=1
        (0x2401_0001, 0x5c20_0002, true),  // bgtzl r1, +2 with r1=1
        (0x2401_0000, 0x5c20_0002, false), // bgtzl with r1=0
        (0x2401_ffff, 0x5c20_0002, false), // bgtzl with r1=-1
    ] {
        let program = encode(&[
            setup,
            branch,
            0x2402_002a, // addiu r2, r0, 42 (slot)
            0x2403_0063, // addiu r3, r0, 99 (fall-through)
            0,
        ]);
        let mut machine = Machine::load_test_program(LOAD, ENTRY, &program).unwrap();
        let at = GuestTime::from_retired(2);
        assert_eq!(
            machine.run(RunRequest {
                event_at: Some(at),
                ..request(None, 2)
            }),
            RunReport {
                exit: ExecutionExit::EventDue { at },
                retired: 2
            },
            "branch {branch:#010x}, setup {setup:#010x}"
        );
        let cpu = machine.observe_cpu();
        assert_eq!(cpu.pc, VirtualAddress(ENTRY.0 + if taken { 8 } else { 12 }));
        assert_eq!(cpu.register(2), Some(0));
        let slot = DelaySlot {
            branch_pc: VirtualAddress(ENTRY.0 + 4),
            resume_pc: VirtualAddress(ENTRY.0 + 16),
        };
        assert_eq!(cpu.delay_slot, taken.then_some(slot));
        let snapshot = machine.snapshot();
        for _ in 0..2 {
            assert_eq!(
                machine.run(request(Some(slot.resume_pc), 1)),
                RunReport {
                    exit: ExecutionExit::ReachedPc,
                    retired: 1
                }
            );
            let cpu = machine.observe_cpu();
            assert_eq!(cpu.delay_slot, None);
            assert_eq!(cpu.register(2), Some(if taken { 42 } else { 0 }));
            assert_eq!(cpu.register(3), Some(if taken { 0 } else { 99 }));
            machine.restore(&snapshot);
        }
    }
}

#[test]
fn branch_likely_annuls_a_fault_only_on_the_untaken_path() {
    for (branch, exit, retired) in [
        (
            0x5000_0002,
            ExecutionExit::AddressError {
                address: VirtualAddress(1),
                access: Access::Store,
            },
            1,
        ), // beql r0, r0, +2 (taken)
        (0x5400_0002, ExecutionExit::ReachedPc, 2), // bnel r0, r0, +2 (untaken)
    ] {
        let program = encode(&[branch, 0xac00_0001, 0, 0]); // sw r0, 1(r0) in slot
        let mut machine = Machine::load_test_program(LOAD, ENTRY, &program).unwrap();
        assert_eq!(
            machine.run(request(Some(VirtualAddress(ENTRY.0 + 12)), 3)),
            RunReport { exit, retired }
        );
        let cpu = machine.observe_cpu();
        if retired == 1 {
            assert_eq!(cpu.pc, VirtualAddress(ENTRY.0 + 4));
            assert_eq!(
                cpu.delay_slot,
                Some(DelaySlot {
                    branch_pc: ENTRY,
                    resume_pc: VirtualAddress(ENTRY.0 + 12),
                })
            );
        } else {
            assert_eq!(cpu.delay_slot, None);
        }
    }
}

#[test]
fn signed_branches_and_links_resolve_before_their_slots() {
    // MIPS IV rev. 3.2 Appendix A. Each branch tests r1, targets PC+12,
    // and writes r31=PC+8 on its link form even when the branch falls through.
    // The likely forms annul only an untaken slot.
    for (instruction, source, taken, likely, link) in [
        (0x1820_0002, 0, true, false, false), // blez r1, +2
        (0x1820_0002, 1, false, false, false),
        (0x1c20_0002, 1, true, false, false), // bgtz r1, +2
        (0x1c20_0002, 0xffff, false, false, false),
        (0x0420_0002, 0xffff, true, false, false), // bltz r1, +2
        (0x0421_0002, 0, true, false, false),      // bgez r1, +2
        (0x0422_0002, 0, false, true, false),      // bltzl r1, +2
        (0x0423_0002, 0, true, true, false),       // bgezl r1, +2
        (0x0430_0002, 0xffff, true, false, true),  // bltzal r1, +2
        (0x0430_0002, 1, false, false, true),
        (0x0431_0002, 0xffff, false, false, true), // bgezal r1, +2
        (0x0431_0002, 1, true, false, true),
        (0x0432_0002, 1, false, true, true), // bltzall r1, +2
        (0x0432_0002, 0xffff, true, true, true),
        (0x0433_0002, 0, true, true, true), // bgezall r1, +2
        (0x0433_0002, 0xffff, false, true, true),
    ] {
        let program = encode(&[
            0x2401_0000 | source, // addiu r1, zero, source
            instruction,
            0x03e0_1025, // or r2, ra, zero (observe the link in the slot)
            0,
            0,
        ]);
        let mut machine = Machine::load_test_program(LOAD, ENTRY, &program).unwrap();
        assert_eq!(
            machine.run(request(None, 2)),
            RunReport {
                exit: ExecutionExit::BudgetExhausted,
                retired: 2
            },
            "instruction {instruction:#010x}, source {source:#06x}"
        );
        let expected_link = if link { ENTRY.0 + 12 } else { 0 };
        assert_eq!(machine.observe_cpu().register(31), Some(expected_link));
        let resume = VirtualAddress(ENTRY.0 + if taken { 16 } else { 12 });
        let annulled = likely && !taken;
        let slot = (!annulled).then_some(DelaySlot {
            branch_pc: VirtualAddress(ENTRY.0 + 4),
            resume_pc: resume,
        });
        assert_eq!(machine.observe_cpu().delay_slot, slot);
        assert_eq!(
            machine.observe_cpu().pc,
            if annulled {
                resume
            } else {
                VirtualAddress(ENTRY.0 + 8)
            }
        );
        assert_eq!(
            machine.run(request(Some(resume), 1)),
            RunReport {
                exit: ExecutionExit::ReachedPc,
                retired: u64::from(!annulled)
            }
        );
        assert_eq!(
            machine.observe_cpu().register(2),
            Some(if annulled { 0 } else { expected_link })
        );
    }
}

#[test]
fn jalr_writes_its_selected_link_register_and_returns() {
    // JALR at PC+8 links into r5, exposes the value to its slot and runs
    // the call target. JR returns to the instruction following the slot.
    let program = encode(&[
        0x3c01_a000, // lui r1, $a000
        0x3421_1018, // ori r1, r1, $1018
        0x0020_2809, // jalr r5, r1
        0x00a0_1025, // or r2, r5, zero
        0,
        0,
        0x00a0_0008, // jr r5
        0x2403_002a, // addiu r3, zero, 42
    ]);
    let mut machine = Machine::load_test_program(LOAD, ENTRY, &program).unwrap();
    let return_pc = VirtualAddress(ENTRY.0 + 16);
    let mut mixed = Machine::new(VirtualAddress(0));
    mixed.restore(&machine.snapshot());
    assert_eq!(
        machine.run(request(Some(return_pc), 6)),
        RunReport {
            exit: ExecutionExit::ReachedPc,
            retired: 6
        }
    );
    let report = mixed.run_integer_ir(request(Some(return_pc), 6));
    assert_eq!(
        report.run,
        RunReport {
            exit: ExecutionExit::ReachedPc,
            retired: 6
        }
    );
    assert_eq!(mixed.state_digest(), machine.state_digest());
    assert_eq!(report.ir_retired, 5);
    let cpu = machine.observe_cpu();
    assert_eq!(cpu.register(2), Some(return_pc.0));
    assert_eq!(cpu.register(3), Some(42));
    assert_eq!(cpu.register(5), Some(return_pc.0));
    assert_eq!(cpu.register(31), Some(0));
}

#[test]
fn vr4300_jalr_samples_the_aliased_target_before_publishing_the_link() {
    // Pinned nemu64-test JALRWithSameRegister requires the original target,
    // the ordinary return address and one delay-slot instruction.
    for target in [0x1018, 0x101a] {
        let program = encode(&[
            0x3c02_a000, // lui r2, $a000
            0x3442_0000 | target,
            0x0040_1009, // jalr r2, r2
            0x0040_2025, // or r4, r2, zero; observes the new link
            0x2403_0002, // return address, must be skipped
            0,
            0x2403_0004, // aligned target
        ]);
        let mut machine = Machine::load_kernel_test_program(LOAD, ENTRY, &program).unwrap();
        for (i, byte) in encode(&[0x401a_7000, 0x401b_6800]).into_iter().enumerate() {
            machine
                .record_test_write(PhysicalAddress(0x180 + i as u32), byte)
                .unwrap();
        }
        let destination = VirtualAddress(0xffff_ffff_a000_0000 | u64::from(target));
        let link = ENTRY.0 + 16;
        let mut mixed = Machine::new(VirtualAddress(0));
        mixed.restore(&machine.snapshot());
        let mixed_jump = mixed.run_integer_ir(request(None, 3));
        assert_eq!(
            machine.run(request(None, 3)).exit,
            ExecutionExit::BudgetExhausted
        );
        assert_eq!(
            mixed_jump.run,
            RunReport {
                exit: ExecutionExit::BudgetExhausted,
                retired: 3
            }
        );
        assert_eq!(mixed.state_digest(), machine.state_digest());
        assert_eq!(mixed_jump.ir_retired, 3);
        let slot = machine.observe_cpu();
        assert_eq!(slot.pc, VirtualAddress(ENTRY.0 + 12));
        assert_eq!(slot.register(2), Some(link));
        assert_eq!(
            slot.delay_slot,
            Some(DelaySlot {
                branch_pc: VirtualAddress(ENTRY.0 + 8),
                resume_pc: destination
            })
        );
        let snapshot = machine.snapshot();
        for _ in 0..2 {
            assert_eq!(machine.run(request(None, 1)).retired, 1);
            assert_eq!(mixed.run_integer_ir(request(None, 1)).run.retired, 1);
            assert_eq!(mixed.state_digest(), machine.state_digest());
            assert_eq!(machine.observe_cpu().pc, destination);
            assert_eq!(machine.observe_cpu().register(4), Some(link));
            let next = machine.run(request(None, 1));
            assert_eq!(mixed.run_integer_ir(request(None, 1)).run, next);
            assert_eq!(mixed.state_digest(), machine.state_digest());
            if target == 0x1018 {
                assert_eq!(
                    next,
                    RunReport {
                        exit: ExecutionExit::BudgetExhausted,
                        retired: 1
                    }
                );
                assert_eq!(machine.observe_cpu().register(3), Some(4));
            } else {
                assert_eq!(
                    next,
                    RunReport {
                        exit: ExecutionExit::AddressErrorDelivered {
                            address: destination,
                            access: Access::Fetch
                        },
                        retired: 0
                    }
                );
                assert_eq!(
                    machine.observe_cpu().pc,
                    VirtualAddress(0xffff_ffff_8000_0180)
                );
                assert_eq!(machine.run(request(None, 2)).retired, 2);
                let handler = machine.observe_cpu();
                assert_eq!(handler.register(26), Some(destination.0));
                assert_eq!(handler.register(27), Some(4 << 2)); // AdEL, BD clear
            }
            machine = Machine::new(VirtualAddress(0));
            machine.restore(&snapshot);
            mixed.restore(&snapshot);
        }
    }
}

#[test]
fn vr4300_bgezal_uses_the_old_ra_sign_before_linking() {
    // Pinned nemu64-test BGEZALThatChangesItsOwnCondition starts with a
    // positive RA and writes a negative KSEG return address as the link.
    let program = encode(&[
        0x341f_0001, // ori ra, zero, 1
        0x07f1_0002, // bgezal ra, target
        0x03e0_3825, // or r7, ra, zero; new link visible in the slot
        0x2403_0002, // return address, skipped on the taken branch
        0x2403_0004, // target
    ]);
    let mut machine = Machine::load_kernel_test_program(LOAD, ENTRY, &program).unwrap();
    assert_eq!(
        machine.run(request(None, 4)),
        RunReport {
            exit: ExecutionExit::BudgetExhausted,
            retired: 4
        }
    );
    let cpu = machine.observe_cpu();
    assert_eq!(cpu.register(31), Some(ENTRY.0 + 12));
    assert_eq!(cpu.register(7), Some(ENTRY.0 + 12));
    assert_eq!(cpu.register(3), Some(4));
}

#[test]
fn unsupported_link_encodings_preserve_the_current_boundary() {
    for (prefix, word) in [
        ([0, 0], 0x07f1_0001),           // bgezal ra, +1 (undefined source)
        ([0, 0], 0x0020_0809),           // jalr r1, r1 (undefined overlap)
        ([0, 0], 0x0021_2809),           // malformed JALR (rt field)
        ([0, 0x1000_0001], 0x0411_0001), // bgezal zero in a live slot
        ([0, 0x1000_0001], 0x0020_2809), // jalr r5, r1 in a live slot
    ] {
        let program = encode(&[prefix[0], prefix[1], word]);
        let mut machine = Machine::load_test_program(LOAD, ENTRY, &program).unwrap();
        assert_eq!(
            machine.run(request(None, 2)).exit,
            ExecutionExit::BudgetExhausted
        );
        let before = machine.observe_cpu();
        assert_eq!(
            machine.run(request(None, 1)),
            RunReport {
                exit: ExecutionExit::UnsupportedInstruction { word },
                retired: 0
            }
        );
        assert_eq!(machine.observe_cpu(), before);
    }
}

#[test]
fn signed_branch_uses_the_full_register_width() {
    let program = encode(&[
        0x3c01_a000, // lui r1, $a000
        0xdc28_1018, // ld r8, $1018(r1)
        0x0500_0002, // bltz r8, +2 (positive in 64 bits, negative in 32)
        0x2402_002a, // addiu r2, zero, 42 (non-likely slot)
        0,
        0,
        0x0000_0001, // data: high word
        0x8000_0000, // data: low word
    ]);
    let mut machine = Machine::load_test_program(LOAD, ENTRY, &program).unwrap();
    assert_eq!(
        machine.run(request(Some(VirtualAddress(ENTRY.0 + 16)), 4)),
        RunReport {
            exit: ExecutionExit::ReachedPc,
            retired: 4
        }
    );
    assert_eq!(
        machine.observe_cpu().register(8),
        Some(0x0000_0001_8000_0000)
    );
    assert_eq!(machine.observe_cpu().register(2), Some(42));
}

fn check_immediate(instruction: u32, source: u64, destination: u8, expected: u64) {
    let program = encode(&[
        0x3c08_a000, // lui r8, $a000
        0xdd01_1010, // ld r1, $1010(r8)
        0x3403_ffff, // ori r3, zero, $ffff (sentinel for a false comparison)
        instruction,
        (source >> 32) as u32,
        source as u32,
    ]);
    let mut machine = Machine::load_test_program(LOAD, ENTRY, &program).unwrap();
    assert_eq!(
        machine.run(request(Some(VirtualAddress(ENTRY.0 + 16)), 4)),
        RunReport {
            exit: ExecutionExit::ReachedPc,
            retired: 4
        },
        "instruction {instruction:#010x}, source {source:#018x}"
    );
    let cpu = machine.observe_cpu();
    assert_eq!(
        cpu.register(destination),
        Some(expected),
        "instruction {instruction:#010x}, source {source:#018x}"
    );
    assert_eq!(cpu.register(0), Some(0));
    if destination != 1 {
        assert_eq!(cpu.register(1), Some(source));
    }
}

#[test]
fn signed_immediate_comparison_uses_the_full_source_and_signed_constant() {
    // NEC VR4300 User's Manual, p. 506. The signed minimum is below zero
    // even with zero low word. -32768 equals the sign-extended immediate.
    check_immediate(0x2823_0000, 0x8000_0000_0000_0000, 3, 1);
    check_immediate(0x2823_8000, 0xffff_ffff_ffff_8000, 3, 0);
    check_immediate(0x2823_ffff, 0x7fff_ffff_ffff_ffff, 3, 0);
}

#[test]
fn unsigned_immediate_comparison_sign_extends_before_comparing() {
    // NEC VR4300 User's Manual, p. 507. -1 denotes the unsigned maximum,
    // while 0x7fff remains small and a value with bit 63 set remains large.
    check_immediate(0x2c23_ffff, 0x8000_0000_0000_0000, 3, 1);
    check_immediate(0x2c23_ffff, u64::MAX, 3, 0);
    check_immediate(0x2c23_7fff, 0x0000_0001_0000_0000, 3, 0);
    check_immediate(0x2c20_ffff, 0, 0, 0); // Destination is zero.
}

#[test]
fn xor_immediate_zero_extends_and_allows_destination_to_alias_source() {
    // NEC VR4300 User's Manual, p. 543. Only the selected low bits toggle.
    check_immediate(0x3823_80ff, 0x89ab_cdef_1234_ffff, 3, 0x89ab_cdef_1234_7f00);
    check_immediate(0x3821_ffff, 0x8000_0000_0000_00ff, 1, 0x8000_0000_0000_ff00);
}
