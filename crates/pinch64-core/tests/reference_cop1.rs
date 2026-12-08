// SPDX-License-Identifier: GPL-3.0-or-later

use pinch64_core::{
    Access, ExecutionExit, Machine, PhysicalAddress, RunReport, RunRequest, TlbFault,
    VirtualAddress,
};

const ENTRY: u64 = 0xffff_ffff_a000_1000;
const VECTOR: VirtualAddress = VirtualAddress(0xffff_ffff_8000_0180);
const FIRST: u64 = 0x89ab_cdef_0123_4567;
const SECOND: u64 = 0x1357_9bdf_8765_4321;
const PRELOAD: [u32; 3] = [0x3c08_a000, 0xdd01_2000, 0xdd02_2008];

fn load(program: &[u32], handler: &[u32]) -> Machine {
    let mut image = vec![0; 0x2010];
    let mut place = |address: usize, words: &[u32]| {
        for (bytes, word) in image[address..]
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(words)
        {
            *bytes = word.to_be_bytes();
        }
    };
    place(0, handler);
    place(0x180, handler);
    place(0x1000, &PRELOAD);
    place(0x100c, program);
    image[0x2000..0x2008].copy_from_slice(&FIRST.to_be_bytes());
    image[0x2008..0x2010].copy_from_slice(&SECOND.to_be_bytes());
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
fn cop1_moves_copy_raw_payload_and_keep_fcsr_in_both_fr_views() {
    // NEC MOV.fmt and pinned nemu64-test MOV and upper-bit tests.
    // MOV.S preserves the source's upper 32 bits even though fmt is S.
    const PAYLOAD: u64 = 0x7ff0_1234_7fc5_1234;
    let program = [
        0x3c04_2400, // lui a0, $2400 (CU1 and FR)
        0x4084_6000, // mtc0 a0, Status
        0x3c01_7ff0, // lui at, $7ff0
        0x3421_1234, // ori at, at, $1234
        0x0001_083c, // dsll32 at, at, 0
        0x3c08_7fc5, // lui t0, $7fc5
        0x3508_1234, // ori t0, t0, $1234
        0x0028_0825, // or at, at, t0 (raw NaN payload)
        0x3c04_0181, // lui a0, $0181
        0x3484_f07f, // ori a0, a0, $f07f
        0x44c4_f800, // ctc1 a0, FCSR (FS, condition, causes, flags, RM)
        0x44a1_0800, // dmtc1 at, f1
        0x44a2_1800, // dmtc1 v0, f3 (different hidden source)
        0x44a2_2000, // dmtc1 v0, f4 (different paired neighbor)
        0x4600_0886, // mov.s f2, f1 (full source view)
        0x3c04_2000, // lui a0, $2000 (CU1, FR clear)
        0x4084_6000, // mtc0 a0, Status
        0,
        0,
        0x4620_1946, // mov.d f5, f3 (even source f2, exact destination f5)
        0x4600_19c6, // mov.s f7, f3 (even source f2, exact destination f7)
        0x3c04_2400, // lui a0, $2400 (CU1 and FR)
        0x4084_6000, // mtc0 a0, Status
        0,
        0,
        0x4425_1000, // dmfc1 a1, f2
        0x4426_2800, // dmfc1 a2, f5
        0x4427_3800, // dmfc1 a3, f7
        0x4429_1800, // dmfc1 t1, f3
        0x442a_2000, // dmfc1 t2, f4
        0x444b_f800, // cfc1 t3, FCSR
    ];
    let mut machine = load(&program, &[]);
    let total = (PRELOAD.len() + program.len()) as u64;
    assert_eq!(
        run(&mut machine, Some(VirtualAddress(ENTRY + 4 * total)), total),
        RunReport {
            exit: ExecutionExit::ReachedPc,
            retired: total
        }
    );
    let cpu = machine.observe_cpu();
    for (register, value) in [
        (5, PAYLOAD),
        (6, PAYLOAD),
        (7, PAYLOAD),
        (9, SECOND),
        (10, SECOND),
        (11, 0x0181_f07f),
    ] {
        assert_eq!(cpu.register(register), Some(value), "GPR {register}");
    }
}

#[test]
fn cop1_condition_branches_only_annul_the_slot_on_false_likely_conditions() {
    // NEC BC1F/BC1T/BC1FL/BC1TL. Each branch reads the existing C bit.
    for (kind, condition, taken, slot) in [
        (0, false, true, true),
        (0, true, false, true),
        (1, false, false, true),
        (1, true, true, true),
        (2, false, true, true),
        (2, true, false, false),
        (3, false, false, false),
        (3, true, true, true),
    ] {
        let program = [
            0x3c04_2000,                               // lui a0, $2000 (CU1)
            0x4084_6000,                               // mtc0 a0, Status
            0x3c04_0000 | (u32::from(condition) << 7), // lui a0, C bit in FCSR
            0x44c4_f800,                               // ctc1 a0, FCSR
            0,
            0,
            0x4500_0002 | (kind << 16), // bc1* +2 words
            0x3406_0001,                // ori a2, zero, 1 (delay slot)
            0x3407_0001,                // ori a3, zero, 1 (fall-through only)
            0,
        ];
        let mut machine = load(&program, &[]);
        let before = PRELOAD.len() as u64 + 6;
        assert_eq!(run(&mut machine, None, before).retired, before);
        let mut mixed = Machine::new(VirtualAddress(0));
        mixed.restore(&machine.snapshot());
        let branch = mixed.run_integer_ir(RunRequest {
            stop_at: None,
            instruction_budget: 1,
            event_at: None,
        });
        assert_eq!(branch.run, run(&mut machine, None, 1));
        assert_eq!(
            branch.run,
            RunReport {
                exit: ExecutionExit::BudgetExhausted,
                retired: 1
            },
            "kind {kind}, condition {condition}"
        );
        assert_eq!(mixed.observe_cpu().delay_slot.is_some(), slot);
        assert_eq!(mixed.state_digest(), machine.state_digest());
        let snapshot = mixed.snapshot();
        let stop = VirtualAddress(ENTRY + 4 * (PRELOAD.len() + program.len()) as u64);
        let expected = run(&mut machine, Some(stop), 3);
        assert_eq!(
            expected,
            RunReport {
                exit: ExecutionExit::ReachedPc,
                retired: 1 + u64::from(slot) + u64::from(!taken)
            }
        );
        for _ in 0..2 {
            let mut restored = Machine::new(VirtualAddress(0));
            restored.restore(&snapshot);
            let result = restored.run_integer_ir(RunRequest {
                stop_at: Some(stop),
                instruction_budget: 3,
                event_at: None,
            });
            assert_eq!(result.run, expected);
            assert_eq!(restored.state_digest(), machine.state_digest());
            let cpu = restored.observe_cpu();
            assert_eq!(cpu.register(6), Some(u64::from(slot)));
            assert_eq!(cpu.register(7), Some(u64::from(!taken)));
        }
        assert_eq!(branch.ir_retired, 1, "kind {kind}, condition {condition}");
    }
    let mut machine = load(
        &[
            0x3c04_2000, // lui a0, $2000
            0x4084_6000, // mtc0 a0, Status
            0x3c04_0080, // lui a0, $0080 (FCSR.C)
            0x44c4_f800, // ctc1 a0, FCSR
            0,
            0,
            0x4501_fffe, // bc1t -2 words, target the second NOP
            0x3406_0001, // ori a2, zero, 1 (delay slot)
        ],
        &[],
    );
    let target = VirtualAddress(ENTRY + 32);
    assert_eq!(run(&mut machine, None, 9).retired, 9);
    assert_eq!(
        run(&mut machine, Some(target), 2),
        RunReport {
            exit: ExecutionExit::ReachedPc,
            retired: 2
        }
    );
    assert_eq!(machine.observe_cpu().register(6), Some(1));
}

#[test]
fn transfers_preserve_raw_halves_and_fr_changes_only_the_view() {
    // NEC VR4300 §7.2.2 and pinned nemu64-test full_vs_half_mode.
    let prepare = [
        0x3c04_2400, // lui a0, $2400 (CU1 and FR)
        0x4084_6000, // mtc0 a0, Status
        0x44a1_0000, // dmtc1 at, f0
        0x44a2_0800, // dmtc1 v0, f1
        0x44a2_1800, // dmtc1 v0, f3
        0x440a_0800, // mfc1 t2, f1
        0x4481_0800, // mtc1 at, f1 (only low half)
        0x442f_0800, // dmfc1 t7, f1
        0x3c04_2000, // lui a0, $2000 (CU1, FR clear)
        0x4084_6000, // mtc0 a0, Status
        0x442b_0800, // dmfc1 t3, f1 (f0)
        0x440c_0800, // mfc1 t4, f1 (high half of f0)
        0x4482_0800, // mtc1 v0, f1 (high half of f0)
        0x44a1_1800, // dmtc1 at, f3 (f2)
        0x4482_1000, // mtc1 v0, f2 (low half of f2)
    ];
    let verify = [
        0x442d_0000, // dmfc1 t5, f0
        0x442e_1800, // dmfc1 t6, f3 (f2)
        0x3c04_2400, // lui a0, $2400 (CU1 and FR)
        0x4084_6000, // mtc0 a0, Status
        0x4430_0800, // dmfc1 s0, f1
        0x4431_1800, // dmfc1 s1, f3
        0x4400_1800, // mfc1 zero, f3
    ];
    let mut machine = load(&[prepare.as_slice(), &verify].concat(), &[]);
    let before = (PRELOAD.len() + prepare.len()) as u64;
    assert_eq!(
        run(
            &mut machine,
            Some(VirtualAddress(ENTRY + 4 * before)),
            before
        ),
        RunReport {
            exit: ExecutionExit::ReachedPc,
            retired: before
        }
    );
    let snapshot = machine.snapshot();
    let digest = machine.state_digest();
    let last = VirtualAddress(ENTRY + 4 * (before + verify.len() as u64));
    let expected = run(&mut machine, Some(last), verify.len() as u64);
    for _ in 0..2 {
        let mut replay = Machine::new(VirtualAddress(0));
        replay.restore(&snapshot);
        assert_eq!(replay.state_digest(), digest);
        let result = replay.run_integer_ir(RunRequest {
            stop_at: Some(last),
            instruction_budget: verify.len() as u64,
            event_at: None,
        });
        assert_eq!(result.run, expected);
        assert_eq!(result.run.exit, ExecutionExit::ReachedPc);
        assert_eq!(replay.state_digest(), machine.state_digest());
        let cpu = replay.observe_cpu();
        for (register, value) in [
            (0, 0),
            (10, 0xffff_ffff_8765_4321),
            (11, FIRST),
            (12, 0xffff_ffff_89ab_cdef),
            (13, 0x8765_4321_0123_4567),
            (14, 0x89ab_cdef_8765_4321),
            (15, 0x1357_9bdf_0123_4567),
            (16, 0x1357_9bdf_0123_4567),
            (17, SECOND),
        ] {
            assert_eq!(cpu.register(register), Some(value), "GPR {register}");
        }
        assert_eq!(result.ir_retired, verify.len() as u64);
    }
}

#[test]
fn disabled_cop1_move_is_precise_in_a_delay_slot_and_retries_after_eret() {
    // NEC VR4300 §6.4.12. CU1 is checked before a move writes the FPR.
    let program = [
        0x3c04_2000, // lui a0, $2000
        0x4084_6000, // mtc0 a0, Status
        0x44a2_0000, // dmtc1 v0, f0
        0x4080_6000, // mtc0 zero, Status
        0x1000_0001, // beq zero, zero, +1
        0x44a1_0000, // dmtc1 at, f0 (delay slot)
        0x4426_0000, // dmfc1 a2, f0
    ];
    let handler = [
        0x4009_6800, // mfc0 t1, Cause
        0x400a_7000, // mfc0 t2, EPC
        0x400b_6000, // mfc0 t3, Status
        0x3c08_2000, // lui t0, $2000
        0x3508_0002, // ori t0, $0002
        0x4088_6000, // mtc0 t0, Status (enable CU1 under EXL)
        0x4427_0000, // dmfc1 a3, f0 (value before retry)
        0x4200_0018, // eret
    ];
    let mut machine = load(&program, &handler);
    assert_eq!(run(&mut machine, None, 8).retired, 8);
    let before = machine.observe_cpu();
    assert_eq!(before.pc.0, ENTRY + 32);
    assert!(before.delay_slot.is_some());
    let mut mixed = Machine::new(VirtualAddress(0));
    mixed.restore(&machine.snapshot());
    let mixed_fault = mixed.run_integer_ir(RunRequest {
        stop_at: None,
        instruction_budget: 1,
        event_at: None,
    });
    let result = run(&mut machine, None, 1);
    assert_eq!(mixed_fault.run, result);
    assert_eq!(mixed_fault.ir_retired, 0);
    assert_eq!(mixed.state_digest(), machine.state_digest());
    assert_eq!(
        result,
        RunReport {
            exit: ExecutionExit::Cop1UnusableDelivered,
            retired: 0
        }
    );
    let delivered = machine.observe_cpu();
    assert_eq!(delivered.pc, VECTOR);
    assert_eq!(delivered.time, before.time);
    assert_eq!(delivered.delay_slot, None);
    assert_eq!(delivered.registers(), before.registers());

    let stop = VirtualAddress(ENTRY + 4 * (PRELOAD.len() + program.len()) as u64);
    assert_eq!(
        run(&mut machine, Some(stop), 11),
        RunReport {
            exit: ExecutionExit::ReachedPc,
            retired: 11
        }
    );
    let resumed = mixed.run_integer_ir(RunRequest {
        stop_at: Some(stop),
        instruction_budget: 11,
        event_at: None,
    });
    assert_eq!(resumed.run.exit, ExecutionExit::ReachedPc);
    assert_eq!(resumed.run.retired, 11);
    assert_eq!(resumed.ir_retired, 10); // ERET remains reference.
    assert_eq!(mixed.state_digest(), machine.state_digest());
    let cpu = mixed.observe_cpu();
    assert_eq!(cpu.register(9), Some(0xffff_ffff_9000_002c)); // BD, CE=1, CpU=11
    assert_eq!(cpu.register(10), Some(ENTRY + 28)); // Branch, not slot address.
    assert_eq!(cpu.register(11), Some(2)); // EXL set, CU1 clear.
    assert_eq!(cpu.register(7), Some(SECOND));
    assert_eq!(cpu.register(6), Some(FIRST));
}

#[test]
fn unsupported_cop1_work_leaves_legacy_and_enabled_test_state_intact() {
    const RESERVED_SQRT_S: u32 = 0x4601_0804; // Nonzero reserved ft field.
    const MFC1: u32 = 0x4406_0800;
    let mut machine = Machine::load_test_program(
        PhysicalAddress(0x1000),
        VirtualAddress(ENTRY),
        &MFC1.to_be_bytes(),
    )
    .unwrap();
    let legacy_digest = machine.state_digest();
    assert_eq!(
        run(&mut machine, None, 1),
        RunReport {
            exit: ExecutionExit::UnsupportedInstruction { word: MFC1 },
            retired: 0
        }
    );
    assert_eq!(machine.state_digest(), legacy_digest);

    let mut machine = load(
        &[
            0x3c04_2400, // lui a0, $2400 (CU1 and FR)
            0x4084_6000, // mtc0 a0, Status
            0x44a1_0800, // dmtc1 at, f1
            RESERVED_SQRT_S,
        ],
        &[],
    );
    assert_eq!(run(&mut machine, None, 6).retired, 6);
    let digest = machine.state_digest();
    assert_eq!(
        run(&mut machine, None, 1),
        RunReport {
            exit: ExecutionExit::UnsupportedInstruction {
                word: RESERVED_SQRT_S
            },
            retired: 0
        }
    );
    assert_eq!(machine.state_digest(), digest);
}

#[test]
fn fcr0_is_read_only_and_fcsr_keeps_writable_bits_through_restore() {
    // NEC §7.2.3–4 and pinned nemu64-test CFC1CTC1_0/CFC1CTC1_31.
    // The first FCSR write sets flagged and masked causes, but no enables.
    // The second writes only flags/enables/rounding and must not trap.
    let program = [
        0x3c04_2000, // lui a0, $2000
        0x4084_6000, // mtc0 a0, Status
        0x4449_0000, // cfc1 t1, FCR0
        0x44c1_0000, // ctc1 at, FCR0 (ignored)
        0,
        0x444a_0000, // cfc1 t2, FCR0
        0x3c04_fffd, // lui a0, $fffd
        0x3484_f07f, // ori a0, $f07f
        0x44c4_f800, // ctc1 a0, FCSR
        0,
        0x444b_f800, // cfc1 t3, FCSR
        0x3404_0fff, // ori a0, zero, $0fff
        0x44c4_f800, // ctc1 a0, FCSR
        0,
        0x444c_f800, // cfc1 t4, FCSR
        0x444d_0800, // cfc1 t5, FCR1 (reserved)
    ];
    let mut machine = load(&program, &[]);
    let before = (PRELOAD.len() + program.len() - 2) as u64;
    assert_eq!(
        run(&mut machine, None, before),
        RunReport {
            exit: ExecutionExit::BudgetExhausted,
            retired: before
        }
    );
    let snapshot = machine.snapshot();
    let digest = machine.state_digest();
    for _ in 0..2 {
        let request = RunRequest {
            stop_at: None,
            instruction_budget: 1,
            event_at: None,
        };
        let result = machine.run_integer_ir(request);
        assert_eq!(
            result.run,
            RunReport {
                exit: ExecutionExit::BudgetExhausted,
                retired: 1
            }
        );
        let cpu = machine.observe_cpu();
        for (register, value) in [(9, 0x0a00), (10, 0x0a00), (11, 0x0181_f07f), (12, 0x0fff)] {
            assert_eq!(cpu.register(register), Some(value), "GPR {register}");
        }
        let after = machine.state_digest();
        assert_eq!(
            machine.run_integer_ir(request).run,
            RunReport {
                exit: ExecutionExit::UnsupportedInstruction { word: 0x444d_0800 },
                retired: 0
            }
        );
        assert_eq!(machine.state_digest(), after);
        assert_eq!(result.ir_retired, 1);
        machine = Machine::new(VirtualAddress(0));
        machine.restore(&snapshot);
        assert_eq!(machine.state_digest(), digest);
    }
}

#[test]
fn ctc1_delivers_fpe_and_commits_fcsr_even_in_a_delay_slot() {
    // Pinned nemu64-test Fire{,Unimplemented}ExceptionViaCTC1 records
    // the write's FCSR at exception entry. FCSR.E requires no enable bit.
    for written in [0x4200u32, 0x0002_0000] {
        let program = [
            0x3c04_2000,                      // lui a0, $2000
            0x4084_6000,                      // mtc0 a0, Status
            0x3c04_0000 | (written >> 16),    // lui a0, upper
            0x3484_0000 | (written & 0xffff), // ori a0, a0, lower
            0x1000_0001,                      // beq zero, zero, +1
            0x44c4_f800,                      // ctc1 a0, FCSR (delay slot)
        ];
        let handler = [
            0x4449_f800, // cfc1 t1, FCSR
            0x400a_6800, // mfc0 t2, Cause
            0x400b_7000, // mfc0 t3, EPC
            0x400c_6000, // mfc0 t4, Status
            0x44c0_f800, // ctc1 zero, FCSR
            0,
            0x444d_f800, // cfc1 t5, FCSR
        ];
        let mut machine = load(&program, &handler);
        assert_eq!(run(&mut machine, None, 8).retired, 8);
        let before = machine.observe_cpu();
        assert_eq!(before.pc.0, ENTRY + 32);
        assert!(before.delay_slot.is_some());
        let mut mixed = Machine::new(VirtualAddress(0));
        mixed.restore(&machine.snapshot());
        let result = mixed.run_integer_ir(RunRequest {
            stop_at: None,
            instruction_budget: 1,
            event_at: None,
        });
        assert_eq!(result.run, run(&mut machine, None, 1));
        assert_eq!(
            result.run,
            RunReport {
                exit: ExecutionExit::FloatingPointExceptionDelivered,
                retired: 0
            }
        );
        assert_eq!(result.ir_retired, 0);
        assert_eq!(mixed.state_digest(), machine.state_digest());
        let during = mixed.observe_cpu();
        assert_eq!(during.pc, VECTOR);
        assert_eq!(during.time, before.time);
        assert_eq!(during.delay_slot, None);
        assert_eq!(during.registers(), before.registers());
        assert_eq!(
            run(&mut machine, None, handler.len() as u64).retired,
            handler.len() as u64
        );
        let continued = mixed.run_integer_ir(RunRequest {
            stop_at: None,
            instruction_budget: handler.len() as u64,
            event_at: None,
        });
        assert_eq!(continued.run.retired, handler.len() as u64);
        assert_eq!(mixed.state_digest(), machine.state_digest());
        let cpu = mixed.observe_cpu();
        for (register, value) in [
            (9, u64::from(written)),
            (10, 0xffff_ffff_8000_003c),
            (11, ENTRY + 28),
            (12, 0x2000_0002),
            (13, 0),
        ] {
            assert_eq!(cpu.register(register), Some(value), "GPR {register}");
        }
    }
}

#[test]
fn cop1_memory_transfers_preserve_raw_halves_and_use_big_endian_addresses() {
    // NEC VR4300 chapter 16 and the pinned nemu64-test {LW,LD,SW,SD}C1InHalfMode cases.
    let setup = [
        0x3c04_2000, // lui a0, $2000 (CU1)
        0x4084_6000, // mtc0 a0, Status
        0x44a1_0000, // dmtc1 at, f0
        0x3c0a_8000, // lui t2, $8000 (second alias of RAM)
        0x354a_2020, // ori t2, $2020
    ];
    let transfers = [
        0xc501_2008, // lwc1 f1, $2008(t0), high half of f0
        0xe541_fff0, // swc1 f1, -16(t2)
        0xd503_2008, // ldc1 f3, $2008(t0), full f2
        0xf543_fff8, // sdc1 f3, -8(t2)
        0x4425_0000, // dmfc1 a1, f0
        0x3c04_2400, // lui a0, $2400 (CU1 and FR)
        0x4084_6000, // mtc0 a0, Status
        0x44a1_0800, // dmtc1 at, f1
        0xc501_200c, // lwc1 f1, $200c(t0), low half of f1
        0xe541_fff4, // swc1 f1, -12(t2)
        0xf541_0000, // sdc1 f1, 0(t2)
        0xd503_2018, // ldc1 f3, $2018(t0), full f3
        0x4426_1000, // dmfc1 a2, f2
        0x4427_1800, // dmfc1 a3, f3
    ];
    let mut machine = load(&[setup.as_slice(), &transfers].concat(), &[]);
    let before = (PRELOAD.len() + setup.len()) as u64;
    assert_eq!(run(&mut machine, None, before).retired, before);
    let snapshot = machine.snapshot();
    let count = transfers.len() as u64;
    let end = VirtualAddress(ENTRY + 4 * (before + count));
    let expected = run(&mut machine, Some(end), count);
    for _ in 0..2 {
        let mut mixed = Machine::new(VirtualAddress(0));
        mixed.restore(&snapshot);
        let report = mixed.run_integer_ir(RunRequest {
            stop_at: Some(end),
            instruction_budget: count,
            event_at: None,
        });
        assert_eq!(report.run, expected);
        assert_eq!(
            report.run,
            RunReport {
                exit: ExecutionExit::ReachedPc,
                retired: count
            }
        );
        assert_eq!(mixed.state_digest(), machine.state_digest());
        let cpu = mixed.observe_cpu();
        assert_eq!(cpu.register(5), Some(0x1357_9bdf_0123_4567));
        assert_eq!(cpu.register(6), Some(SECOND));
        assert_eq!(cpu.register(7), Some(SECOND));
        assert_eq!(
            mixed.observe_bytes(PhysicalAddress(0x2010), 24),
            Some(
                &[
                    0x13, 0x57, 0x9b, 0xdf, 0x87, 0x65, 0x43, 0x21, 0x13, 0x57, 0x9b, 0xdf, 0x87,
                    0x65, 0x43, 0x21, 0x89, 0xab, 0xcd, 0xef, 0x87, 0x65, 0x43, 0x21,
                ][..]
            )
        );
        assert_eq!(report.ir_retired, count);
    }
}

#[test]
fn cop1_memory_faults_leave_fprs_and_ram_untouched() {
    // Each program seeds f1 before a fault. The refill/common handler reads
    // f1 to confirm no destination mutation at fault delivery.
    let handler = [0x4425_0800]; // dmfc1 a1, f1
    for (word, fault, vector) in [
        (
            0xc501_2002, // lwc1 f1, $2002(t0)
            ExecutionExit::AddressErrorDelivered {
                address: VirtualAddress(0xffff_ffff_a000_2002),
                access: Access::Load,
            },
            VECTOR,
        ),
        (
            0xf501_2004, // sdc1 f1, $2004(t0)
            ExecutionExit::AddressErrorDelivered {
                address: VirtualAddress(0xffff_ffff_a000_2004),
                access: Access::Store,
            },
            VECTOR,
        ),
        (
            0xd401_2000, // ldc1 f1, $2000(zero), mapped-segment TLB miss
            ExecutionExit::TlbFaultDelivered {
                address: VirtualAddress(0x2000),
                access: Access::Load,
                fault: TlbFault::Miss,
            },
            VirtualAddress(0xffff_ffff_8000_0000),
        ),
    ] {
        let mut machine = load(
            &[
                0x3c04_2400, // lui a0, $2400 (CU1 and FR)
                0x4084_6000, // mtc0 a0, Status
                0x44a1_0800, // dmtc1 at, f1
                word,
            ],
            &handler,
        );
        assert_eq!(run(&mut machine, None, 6).retired, 6);
        let before = machine.observe_cpu();
        let bytes = machine
            .observe_bytes(PhysicalAddress(0x2000), 24)
            .unwrap()
            .to_vec();
        let mut mixed = Machine::new(VirtualAddress(0));
        mixed.restore(&machine.snapshot());
        let report = mixed.run_integer_ir(RunRequest {
            stop_at: None,
            instruction_budget: 1,
            event_at: None,
        });
        assert_eq!(report.run, run(&mut machine, None, 1));
        assert_eq!(
            report.run,
            RunReport {
                exit: fault,
                retired: 0
            }
        );
        assert_eq!(report.ir_retired, 0);
        assert_eq!(mixed.state_digest(), machine.state_digest());
        let after = mixed.observe_cpu();
        assert_eq!(after.pc, vector);
        assert_eq!(after.time, before.time);
        assert_eq!(after.registers(), before.registers());
        assert_eq!(
            mixed.observe_bytes(PhysicalAddress(0x2000), 24),
            Some(bytes.as_slice())
        );
        assert_eq!(run(&mut mixed, None, 1).retired, 1);
        assert_eq!(mixed.observe_cpu().register(5), Some(FIRST));
    }
}

#[test]
fn disabled_cop1_memory_access_reports_cpu_before_address_faults() {
    let mut machine = load(&[0xf401_0003], &[0x4005_4000]); // sdc1 f1, 3(zero), then mfc0 a1, BadVAddr
    let before = run(&mut machine, Some(VirtualAddress(ENTRY + 12)), 3);
    assert_eq!(before.exit, ExecutionExit::ReachedPc);
    let mut mixed = Machine::new(VirtualAddress(0));
    mixed.restore(&machine.snapshot());
    let result = mixed.run_integer_ir(RunRequest {
        stop_at: None,
        instruction_budget: 1,
        event_at: None,
    });
    assert_eq!(result.run, run(&mut machine, None, 1));
    assert_eq!(
        result.run,
        RunReport {
            exit: ExecutionExit::Cop1UnusableDelivered,
            retired: 0
        }
    );
    assert_eq!(result.ir_retired, 0);
    assert_eq!(mixed.state_digest(), machine.state_digest());
    assert_eq!(mixed.observe_cpu().pc, VECTOR);
    assert_eq!(run(&mut machine, None, 1).retired, 1);
    assert_eq!(machine.observe_cpu().register(5), Some(0));
}
