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
    for _ in 0..2 {
        let last = ENTRY + 4 * (before + verify.len() as u64);
        assert_eq!(
            run(
                &mut machine,
                Some(VirtualAddress(last)),
                verify.len() as u64
            ),
            RunReport {
                exit: ExecutionExit::ReachedPc,
                retired: verify.len() as u64
            }
        );
        let cpu = machine.observe_cpu();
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
        machine = Machine::new(VirtualAddress(0));
        machine.restore(&snapshot);
        assert_eq!(machine.state_digest(), digest);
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
    let result = run(&mut machine, None, 1);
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
    let cpu = machine.observe_cpu();
    assert_eq!(cpu.register(9), Some(0xffff_ffff_9000_002c)); // BD, CE=1, CpU=11
    assert_eq!(cpu.register(10), Some(ENTRY + 28)); // Branch, not slot address.
    assert_eq!(cpu.register(11), Some(2)); // EXL set, CU1 clear.
    assert_eq!(cpu.register(7), Some(SECOND));
    assert_eq!(cpu.register(6), Some(FIRST));
}

#[test]
fn unsupported_cop1_work_leaves_legacy_and_enabled_test_state_intact() {
    const ADD_S: u32 = 0x4602_0800;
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
            ADD_S,
        ],
        &[],
    );
    assert_eq!(run(&mut machine, None, 6).retired, 6);
    let digest = machine.state_digest();
    assert_eq!(
        run(&mut machine, None, 1),
        RunReport {
            exit: ExecutionExit::UnsupportedInstruction { word: ADD_S },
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
        assert_eq!(
            run(&mut machine, None, 1),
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
            run(&mut machine, None, 1),
            RunReport {
                exit: ExecutionExit::UnsupportedInstruction { word: 0x444d_0800 },
                retired: 0
            }
        );
        assert_eq!(machine.state_digest(), after);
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
        assert_eq!(
            run(&mut machine, None, 1),
            RunReport {
                exit: ExecutionExit::FloatingPointExceptionDelivered,
                retired: 0
            }
        );
        let during = machine.observe_cpu();
        assert_eq!(during.pc, VECTOR);
        assert_eq!(during.time, before.time);
        assert_eq!(during.delay_slot, None);
        assert_eq!(during.registers(), before.registers());
        assert_eq!(
            run(&mut machine, None, handler.len() as u64).retired,
            handler.len() as u64
        );
        let cpu = machine.observe_cpu();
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
    let digest = machine.state_digest();
    for _ in 0..2 {
        let count = transfers.len() as u64;
        assert_eq!(
            run(
                &mut machine,
                Some(VirtualAddress(ENTRY + 4 * (before + count))),
                count
            ),
            RunReport {
                exit: ExecutionExit::ReachedPc,
                retired: count
            }
        );
        let cpu = machine.observe_cpu();
        assert_eq!(cpu.register(5), Some(0x1357_9bdf_0123_4567));
        assert_eq!(cpu.register(6), Some(SECOND));
        assert_eq!(cpu.register(7), Some(SECOND));
        assert_eq!(
            machine.observe_bytes(PhysicalAddress(0x2010), 24),
            Some(
                &[
                    0x13, 0x57, 0x9b, 0xdf, 0x87, 0x65, 0x43, 0x21, 0x13, 0x57, 0x9b, 0xdf, 0x87,
                    0x65, 0x43, 0x21, 0x89, 0xab, 0xcd, 0xef, 0x87, 0x65, 0x43, 0x21,
                ][..]
            )
        );
        machine = Machine::new(VirtualAddress(0));
        machine.restore(&snapshot);
        assert_eq!(machine.state_digest(), digest);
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
        assert_eq!(
            run(&mut machine, None, 1),
            RunReport {
                exit: fault,
                retired: 0
            }
        );
        let after = machine.observe_cpu();
        assert_eq!(after.pc, vector);
        assert_eq!(after.time, before.time);
        assert_eq!(after.registers(), before.registers());
        assert_eq!(
            machine.observe_bytes(PhysicalAddress(0x2000), 24),
            Some(bytes.as_slice())
        );
        assert_eq!(run(&mut machine, None, 1).retired, 1);
        assert_eq!(machine.observe_cpu().register(5), Some(FIRST));
    }
}

#[test]
fn disabled_cop1_memory_access_reports_cpu_before_address_faults() {
    let mut machine = load(&[0xf401_0003], &[0x4005_4000]); // sdc1 f1, 3(zero), then mfc0 a1, BadVAddr
    let before = run(&mut machine, Some(VirtualAddress(ENTRY + 12)), 3);
    assert_eq!(before.exit, ExecutionExit::ReachedPc);
    assert_eq!(
        run(&mut machine, None, 1),
        RunReport {
            exit: ExecutionExit::Cop1UnusableDelivered,
            retired: 0
        }
    );
    assert_eq!(machine.observe_cpu().pc, VECTOR);
    assert_eq!(run(&mut machine, None, 1).retired, 1);
    assert_eq!(machine.observe_cpu().register(5), Some(0));
}
