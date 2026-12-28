// SPDX-License-Identifier: GPL-3.0-or-later

use pinch64_core::{
    ExecutionExit, GuestTime, Machine, PhysicalAddress, RunReport, RunRequest, VirtualAddress,
};

const ENTRY: u64 = 0xffff_ffff_a000_1000;
const VECTOR: VirtualAddress = VirtualAddress(0xffff_ffff_8000_0180);

// NEC VR4300 U10504EJ7V0UM00 §6.3.5–6 and §6.4.18. The
// direct profile samples pending conditions at instruction boundaries.
const READ_COP0: [u32; 3] = [
    0x400a_6800, // mfc0 t2, Cause
    0x400b_7000, // mfc0 t3, EPC
    0x400c_6000, // mfc0 t4, Status
];

fn load(program: &[u32], handler: &[u32]) -> Machine {
    let mut bytes = vec![0; 0x1000 + program.len() * 4];
    for (address, words) in [(0x180, handler), (0x1000, program)] {
        for (dst, word) in bytes[address..]
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(words)
        {
            *dst = word.to_be_bytes();
        }
    }
    Machine::load_kernel_test_program(PhysicalAddress(0), VirtualAddress(ENTRY), &bytes).unwrap()
}

fn run(machine: &mut Machine, pc: Option<u64>, budget: u64) -> RunReport {
    machine.run(RunRequest {
        stop_at: pc.map(VirtualAddress),
        instruction_budget: budget,
        event_at: None,
    })
}

fn handler_state(machine: &mut Machine) -> [u64; 3] {
    assert_eq!(
        run(machine, None, 3),
        RunReport {
            exit: ExecutionExit::BudgetExhausted,
            retired: 3
        }
    );
    [10, 11, 12].map(|reg| machine.observe_cpu().register(reg).unwrap())
}

#[test]
fn software_interrupt_stays_pending_while_masked_and_respects_caller_stops() {
    let handler = [
        READ_COP0.as_slice(),
        &[
            0x240d_0200, // addiu t5, zero, $0200
            0x408d_6800, // mtc0 t5, Cause (clear IP0, retain masked IP1)
            0,
            0,
            0x400e_6800, // mfc0 t6, Cause
            0x4200_0018, // eret
        ],
    ]
    .concat();
    let mut machine = load(
        &[
            0x3408_0300, // ori t0, zero, $0300 (IP0 and IP1)
            0x4088_6800, // mtc0 t0, Cause
            0x2409_0001, // addiu t1, zero, 1 (IE=1, masked lines)
            0x4089_6000, // mtc0 t1, Status
            0x2402_002a, // addiu v0, zero, 42 (retired while masked)
            0x3409_0101, // ori t1, zero, $0101 (enable IP0)
            0x4089_6000, // mtc0 t1, Status
            0x2403_0063, // addiu v1, zero, 99 (runs after return)
        ],
        &handler,
    );
    let resume = ENTRY + 28;
    assert_eq!(
        run(&mut machine, Some(resume), 7),
        RunReport {
            exit: ExecutionExit::ReachedPc,
            retired: 7
        }
    );
    assert_eq!(machine.observe_cpu().register(2), Some(42));
    let before = machine.state_digest();
    let at = GuestTime::from_ticks(7);
    assert_eq!(
        machine.run(RunRequest {
            stop_at: Some(VirtualAddress(resume)),
            instruction_budget: 0,
            event_at: Some(at),
        }),
        RunReport {
            exit: ExecutionExit::EventDue { at },
            retired: 0
        }
    );
    assert_eq!(machine.state_digest(), before);
    assert_eq!(
        run(&mut machine, None, 8),
        RunReport {
            exit: ExecutionExit::InterruptDelivered,
            retired: 0
        }
    );
    assert_eq!(machine.observe_cpu().pc, VECTOR);
    assert_eq!(machine.observe_cpu().register(3), Some(0));
    assert_eq!(handler_state(&mut machine), [0x300, resume, 0x103]);
    assert_eq!(
        run(&mut machine, Some(resume + 4), 8),
        RunReport {
            exit: ExecutionExit::ReachedPc,
            retired: 7
        }
    );
    assert_eq!(machine.observe_cpu().register(14), Some(0x200));
    assert_eq!(machine.observe_cpu().register(3), Some(99));
}

#[test]
fn timer_match_before_a_delay_slot_preserves_branch_restart_across_restore() {
    let handler = [
        READ_COP0.as_slice(),
        &[
            0x4080_5800, // mtc0 zero, Compare (acknowledge IP7)
            0,
            0,
            0x4200_0018, // eret
        ],
    ]
    .concat();
    let mut machine = load(
        &[
            0x2401_0003, // addiu at, zero, 3
            0x4080_4800, // mtc0 zero, Count
            0x4081_5800, // mtc0 at, Compare
            0x3402_8001, // ori v0, zero, $8001
            0x4082_6000, // mtc0 v0, Status (IE + IM7)
            0x1000_0001, // beq zero, zero, +1 (retirement 6 matches Count)
            0x2403_002a, // addiu v1, zero, 42 (pending slot)
        ],
        &handler,
    );
    assert_eq!(
        run(&mut machine, None, 6),
        RunReport {
            exit: ExecutionExit::BudgetExhausted,
            retired: 6
        }
    );
    let branch = ENTRY + 20;
    let phase = machine.observe_cpu();
    assert_eq!(phase.delay_slot.unwrap().branch_pc, VirtualAddress(branch));
    let snapshot = machine.snapshot();
    let digest = machine.state_digest();
    for _ in 0..2 {
        assert_eq!(
            run(&mut machine, None, 8),
            RunReport {
                exit: ExecutionExit::InterruptDelivered,
                retired: 0
            }
        );
        let delivered = machine.observe_cpu();
        assert_eq!(delivered.pc, VECTOR);
        assert_eq!(delivered.time, phase.time);
        assert_eq!(delivered.delay_slot, None);
        assert_eq!(delivered.register(3), Some(0));
        assert_eq!(
            handler_state(&mut machine),
            [0xffff_ffff_8000_8000, branch, 0x8003]
        );
        assert_eq!(
            run(&mut machine, Some(ENTRY + 28), 8),
            RunReport {
                exit: ExecutionExit::ReachedPc,
                retired: 6
            }
        );
        assert_eq!(machine.observe_cpu().register(3), Some(42));
        machine = Machine::new(VirtualAddress(0));
        machine.restore(&snapshot);
        assert_eq!(machine.state_digest(), digest);
    }
}

#[test]
fn disabled_or_exl_masked_lines_do_not_interrupt_guest_work() {
    for status in [0x0100, 0x0103] {
        let mut machine = load(
            &[
                0x3408_0100, // ori t0, zero, $100
                0x4088_6800, // mtc0 t0, Cause (IP0)
                0x3408_0000 | status,
                0x4088_6000, // mtc0 t0, Status (IE clear or EXL set)
                0x2402_002a, // addiu v0, zero, 42
            ],
            &READ_COP0,
        );
        assert_eq!(
            run(&mut machine, None, 5),
            RunReport {
                exit: ExecutionExit::BudgetExhausted,
                retired: 5
            }
        );
        assert_eq!(machine.observe_cpu().register(2), Some(42));
    }
}

#[test]
fn exception_and_error_levels_override_reserved_ksu_without_erasing_it() {
    for status in [0x18_u32 | 2, 0x18 | 4] {
        let program = [
            0x3408_0000 | status, // ori t0, zero, Status bits
            0x40a8_6000,          // dmtc0 t0, Status
            0x4002_6000,          // mfc0 v0, Status in KSEG1 with CU0 clear
        ];
        let mut machine = load(&program, &[]);
        assert_eq!(run(&mut machine, None, 3).retired, 3);
        assert_eq!(machine.observe_cpu().register(2), Some(u64::from(status)));
    }
}

#[test]
fn unsupported_status_mode_changes_stop_before_effects() {
    for value in [0x0800_0000, 0x0800_0018] {
        let word = 0x4088_6000; // mtc0 t0, Status
        let mut machine = load(
            &[
                0x3c08_0000 | (value >> 16),
                0x3508_0000 | (value & 0xffff),
                word,
            ],
            &[],
        );
        assert_eq!(run(&mut machine, None, 2).retired, 2);
        let before = machine.state_digest();
        assert_eq!(
            run(&mut machine, None, 1),
            RunReport {
                exit: ExecutionExit::UnsupportedInstruction { word },
                retired: 0
            }
        );
        assert_eq!(machine.state_digest(), before);
    }
}

#[test]
fn cp0_error_epc_word_and_doubleword_transfers_preserve_reference_widths() {
    // NEC §§6.3.12, 16; pinned Nemu ErrorEPCNoMasking and Gopher64
    // agree the register retains the full source for its 64-bit read.
    let mut program = vec![
        0x3c08_a000, // lui t0, $a000
        0xdd0a_1040, // ld t2, $1040(t0)
        0x40aa_f000, // dmtc0 t2, ErrorEPC
        0,
        0x4022_f000, // dmfc0 v0, ErrorEPC
        0x4003_f000, // mfc0 v1, ErrorEPC
        0x4080_f000, // mtc0 zero, ErrorEPC
        0,
        0x4024_f000, // dmfc0 a0, ErrorEPC
        0x408a_f000, // mtc0 t2, ErrorEPC
        0,
        0x4025_f000, // dmfc0 a1, ErrorEPC
    ];
    let retirements = program.len() as u64;
    program.resize(16, 0);
    program.extend([0xf765_4321, 0x89ab_cdef]);
    let mut machine = load(&program, &[]);
    assert_eq!(
        run(&mut machine, None, retirements).exit,
        ExecutionExit::BudgetExhausted
    );
    let cpu = machine.observe_cpu();
    assert_eq!(cpu.register(2), Some(0xf765_4321_89ab_cdef));
    assert_eq!(cpu.register(3), Some(0xffff_ffff_89ab_cdef));
    assert_eq!(cpu.register(4), Some(0));
    assert_eq!(cpu.register(5), Some(0xf765_4321_89ab_cdef));
}

#[test]
fn eret_uses_error_epc_first_preserving_exl_and_clearing_the_ll_reservation() {
    // NEC ERET: ERL takes precedence over EXL, has no slot, and clears LLBit.
    let mut program = vec![
        0x4008_8000, // mfc0 t0, Config
        0x3908_0001, // xori t0, t0, 1, cached KSEG0
        0x4088_8000, // mtc0 t0, Config
        0,
        0,
        0x3c0a_8000, // lui t2, $8000
        0x354a_0200, // ori t2, t2, $200
        0xc147_0000, // ll a3, 0(t2), arm LLBit and LLAddr
        0x3c08_a000, // lui t0, $a000
        0x3509_10c0, // ori t1, t0, $10c0
        0x4089_7000, // mtc0 t1, EPC
        0x3509_1080, // ori t1, t0, $1080
        0x4089_f000, // mtc0 t1, ErrorEPC
        0x3409_0006, // ori t1, zero, 6 (ERL | EXL)
        0x4089_6000, // mtc0 t1, Status
        0,
        0,
        0x4200_0018, // eret
        0x3402_dead, // ori v0, zero, $dead (must not execute)
    ];
    program.resize(0x80 / 4, 0);
    program.extend([
        0x4004_6000, // mfc0 a0, Status (EXL only)
        0x4005_f000, // mfc0 a1, ErrorEPC
        0x3407_bad0, // ori a3, zero, $bad0
        0xe147_0000, // sc a3, 0(t2) (must fail)
        0x4006_8800, // mfc0 a2, LLAddr
        0x4200_0018, // eret, now from EPC
        0x3403_dead, // ori v1, zero, $dead (must not execute)
    ]);
    program.resize(0xc0 / 4, 0);
    program.push(0x4002_6000); // mfc0 v0, Status (zero)
    let mut machine = load(&program, &[]);
    let before_eret = ENTRY + 17 * 4;
    assert_eq!(
        run(&mut machine, Some(before_eret), 17).exit,
        ExecutionExit::ReachedPc
    );
    let snapshot = machine.snapshot();
    let first = run(&mut machine, Some(ENTRY + 0x80), 1);
    assert_eq!(
        first,
        RunReport {
            exit: ExecutionExit::ReachedPc,
            retired: 1
        }
    );
    let after_error_return = machine.state_digest();
    let expected = run(&mut machine, Some(ENTRY + 0xc4), 12);
    assert_eq!(
        expected,
        RunReport {
            exit: ExecutionExit::ReachedPc,
            retired: 7
        }
    );
    for _ in 0..2 {
        let mut mixed = Machine::new(VirtualAddress(0));
        mixed.restore(&snapshot);
        let first_return = mixed.run_integer_ir(RunRequest {
            stop_at: Some(VirtualAddress(ENTRY + 0x80)),
            instruction_budget: 1,
            event_at: None,
        });
        assert_eq!(first_return.run, first);
        assert_eq!(mixed.observe_cpu().delay_slot, None);
        assert_eq!(mixed.state_digest(), after_error_return);
        let result = mixed.run_integer_ir(RunRequest {
            stop_at: Some(VirtualAddress(ENTRY + 0xc4)),
            instruction_budget: 12,
            event_at: None,
        });
        assert_eq!(result.run, expected);
        assert_eq!(mixed.state_digest(), machine.state_digest());
        let cpu = mixed.observe_cpu();
        assert_eq!(cpu.register(2), Some(0));
        assert_eq!(cpu.register(3), Some(0));
        assert_eq!(cpu.register(4), Some(2));
        assert_eq!(cpu.register(5), Some(ENTRY + 0x80));
        assert_eq!(cpu.register(6), Some(0x20));
        assert_eq!(cpu.register(7), Some(0));
        assert_eq!(mixed.observe_word(PhysicalAddress(0x200)), Some(0));
        assert_eq!(first_return.ir_retired, 1);
        assert_eq!(result.ir_retired, result.run.retired);
    }
}

#[test]
fn error_level_maps_low_addresses_uncached_and_defers_interrupt_delivery() {
    // NEC §§5.2.4, 6.2. In ERL the low 2 GiB bypass the TLB. Pending
    // hardware/software interrupts still appear in Cause but cannot deliver.
    let handler = [
        READ_COP0.as_slice(),
        &[0x4080_6800, 0, 0, 0x4200_0018], // clear Cause.IP0; eret
    ]
    .concat();
    let mut program = vec![
        0x3c08_a000, // lui t0, $a000
        0x350b_1040, // ori t3, t0, $1040
        0x408b_f000, // mtc0 t3, ErrorEPC
        0x3409_0200, // ori t1, zero, $200 (low address; no TLB entry)
        0x340b_0105, // ori t3, zero, $105 (ERL | IM0 | IE)
        0x408b_6000, // mtc0 t3, Status
        0x340b_0100, // ori t3, zero, $100 (IP0)
        0x408b_6800, // mtc0 t3, Cause
        0x340b_3579, // ori t3, zero, $3579
        0xad2b_0000, // sw t3, 0(t1), direct physical access
        0x8d22_0000, // lw v0, 0(t1)
        0x4004_6800, // mfc0 a0, Cause
        0x4200_0018, // eret
    ];
    program.resize(0x40 / 4, 0);
    program.push(0x8d23_0000); // lw v1, 0(t1); now this must use the TLB
    let mut machine = load(&program, &handler);
    assert_eq!(run(&mut machine, Some(ENTRY + 0x30), 12).retired, 12);
    let mut mixed = Machine::new(VirtualAddress(0));
    mixed.restore(&machine.snapshot());
    let result = mixed.run_integer_ir(RunRequest {
        stop_at: None,
        instruction_budget: 30,
        event_at: None,
    });
    assert_eq!(result.run, run(&mut machine, None, 30));
    assert_eq!(
        result.run,
        RunReport {
            exit: ExecutionExit::InterruptDelivered,
            retired: 1,
        }
    );
    assert_eq!(mixed.state_digest(), machine.state_digest());
    let cpu = mixed.observe_cpu();
    assert_eq!(cpu.pc, VECTOR);
    assert_eq!(cpu.register(2), Some(0x3579));
    assert_eq!(cpu.register(3), Some(0));
    assert_eq!(cpu.register(4), Some(0x100));
    assert_eq!(machine.observe_word(PhysicalAddress(0x200)), Some(0x3579));
    let frame = handler_state(&mut machine);
    assert_eq!(frame, [0x100, ENTRY + 0x40, 0x103]);
    assert_eq!(handler_state(&mut mixed), frame);
    assert_eq!(result.ir_retired, 1);
    assert_eq!(
        run(&mut machine, None, 10),
        RunReport {
            exit: ExecutionExit::TlbFaultDelivered {
                address: VirtualAddress(0x200),
                access: pinch64_core::Access::Load,
                fault: pinch64_core::TlbFault::Miss,
            },
            retired: 4,
        }
    );
    assert_eq!(
        machine.observe_cpu().pc,
        VirtualAddress(0xffff_ffff_8000_0000)
    );
}

#[test]
fn timer_wrap_allows_lazy_cop1_retry_and_returns_to_the_interrupted_pc() {
    // The timer handler clears IE/EXL/CU1 after saving EPC, like the pinned
    // libdragon inthandler.S. The nested handler enables CU1 and retries.
    // NEC §§6.3.3–6, 6.4.12 and 6.4.18 specify the two entries and returns.
    let handler = [
        0x400a_6800, // mfc0  t2, Cause
        0x314b_007c, // andi  t3, t2, $007c
        0x1560_000f, // bnez  t3, nested
        0,
        0x0140_8025, // move  s0, t2 (outer Cause)
        0x4031_7000, // dmfc0 s1, EPC
        0x4012_6000, // mfc0  s2, Status
        0x4080_5800, // mtc0  zero, Compare (acknowledge IP7)
        0x3c08_0400, // lui   t0, $0400 (FR only)
        0x4088_6000, // mtc0  t0, Status
        0,
        0x4413_0000, // retry: mfc1 s3, f0 (first attempt raises CpU)
        0x4483_0000, // mtc1  v1, f0
        0x4414_0000, // mfc1  s4, f0
        0x4493_0000, // mtc1  s3, f0 (restore the original low word)
        0x40b1_7000, // dmtc0 s1, EPC
        0x4092_6000, // mtc0  s2, Status
        0x4200_0018, // eret
        0x0140_a825, // nested: move s5, t2
        0x4036_7000, // dmfc0 s6, EPC
        0x4017_6000, // mfc0  s7, Status
        0x3c08_2400, // lui   t0, $2400 (CU1 and FR)
        0x3508_0002, // ori   t0, t0, 2 (EXL)
        0x4088_6000, // mtc0  t0, Status
        0,
        0x4200_0018, // eret
    ];
    let program = [
        0x3c08_2400, // lui   t0, $2400 (CU1 and FR)
        0x3508_8001, // ori   t0, t0, $8001 (IP7 mask and IE)
        0x4088_6000, // mtc0  t0, Status
        0x2402_fffe, // addiu v0, zero, -2
        0x44a2_0000, // dmtc1 v0, f0
        0x2403_002a, // addiu v1, zero, 42
        0x2409_fffc, // addiu t1, zero, -4
        0x4089_4800, // mtc0  t1, Count at t7
        0x2409_0001, // addiu t1, zero, 1
        0x4089_5800, // mtc0  t1, Compare at t9
        0,
        0,
        0,
        0,
        0,
        0,           // Count wraps at t14 and matches Compare at t16.
        0x4424_0000, // dmfc1 a0, f0 (first instruction after the outer return)
        0x4005_6800, // mfc0  a1, Cause
        0x4006_6000, // mfc0  a2, Status
    ];
    let mut reference = load(&program, &handler);
    let mut ir = Machine::new(VirtualAddress(0));
    ir.restore(&reference.snapshot());
    let request = RunRequest {
        stop_at: Some(VirtualAddress(ENTRY + 0x4c)),
        instruction_budget: 64,
        event_at: None,
    };

    for (exit, retired, tick) in [
        (ExecutionExit::InterruptDelivered, 16, 16),
        (ExecutionExit::Cop1UnusableDelivered, 11, 27),
    ] {
        let expected = RunReport { exit, retired };
        assert_eq!(reference.run(request), expected);
        let mixed = ir.run_integer_ir(request);
        assert_eq!(mixed.run, expected);
        assert_eq!(mixed.ir_retired, retired);
        assert_eq!(ir.observe_cpu().time, GuestTime::from_ticks(tick));
        assert_eq!(ir.observe_cpu().pc, VECTOR);
        assert_eq!(ir.state_digest(), reference.state_digest());
    }

    let mut restored = Machine::new(VirtualAddress(0));
    restored.restore(&ir.snapshot());
    let expected = RunReport {
        exit: ExecutionExit::ReachedPc,
        retired: 22,
    };
    assert_eq!(reference.run(request), expected);
    let mixed = restored.run_integer_ir(request);
    assert_eq!(mixed.run, expected);
    assert_eq!(mixed.ir_retired, 22);
    assert_eq!(restored.state_digest(), reference.state_digest());

    let cpu = restored.observe_cpu();
    assert_eq!(cpu.time, GuestTime::from_ticks(49));
    assert_eq!(
        &cpu.registers()[16..24],
        &[
            0x8000,          // Outer Cause.IP7 and code zero
            ENTRY + 0x40,    // Interrupted instruction
            0x2400_8003,     // Original Status with EXL set
            u64::MAX - 1,    // Retried read of the original FPR word
            42,              // Callback's temporary FPR word
            0x1000_002c,     // Nested Cause.CE=1, CpU, IP7 cleared
            VECTOR.0 + 0x2c, // Nested EPC points to the retry
            0x0400_0002,     // Nested handler with CU1 clear
        ]
    );
    assert_eq!(
        &cpu.registers()[4..7],
        &[u64::MAX - 1, 0x1000_002c, 0x2400_8001]
    );
}
