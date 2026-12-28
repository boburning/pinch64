// SPDX-License-Identifier: GPL-3.0-or-later

use pinch64_core::{
    ExecutionExit, Machine, PhysicalAddress, RunReport, RunRequest, SoftwareException,
    VirtualAddress,
};

const ENTRY: u64 = 0xffff_ffff_a000_1000;
const VECTOR: VirtualAddress = VirtualAddress(0xffff_ffff_8000_0180);
const SYSCALL: u32 = 0x0001_234c; // syscall with a software code
const BREAK: u32 = 0x0012_340d; // break with a software code

const READ_COP0: [u32; 3] = [
    0x4008_6800, // mfc0 t0, Cause
    0x4009_7000, // mfc0 t1, EPC
    0x400a_6000, // mfc0 t2, Status
];

fn image(words: &[u32], handler: &[u32], operands: [u64; 2]) -> Vec<u8> {
    let mut image = vec![0; 0x2010];
    let setup = [
        0x3c08_a000u32, // lui t0, $a000
        0xdd01_2000,    // ld at, $2000(t0)
        0xdd02_2008,    // ld v0, $2008(t0)
    ];
    for (dst, word) in image[0x1000..]
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .zip(setup.iter().chain(words))
    {
        *dst = word.to_be_bytes();
    }
    for (dst, word) in image[0x180..]
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .zip(handler)
    {
        *dst = word.to_be_bytes();
    }
    for (dst, value) in image[0x2000..]
        .as_chunks_mut::<8>()
        .0
        .iter_mut()
        .zip(operands)
    {
        *dst = value.to_be_bytes();
    }
    image
}

fn load(words: &[u32], handler: &[u32], operands: [u64; 2]) -> Machine {
    Machine::load_kernel_test_program(
        PhysicalAddress(0),
        VirtualAddress(ENTRY),
        &image(words, handler, operands),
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

fn observe_cop0(machine: &mut Machine) -> [u64; 3] {
    assert_eq!(run(machine, 3).retired, 3);
    [8, 9, 10].map(|register| machine.observe_cpu().register(register).unwrap())
}

fn delivered(exception: SoftwareException) -> RunReport {
    RunReport {
        exit: ExecutionExit::SoftwareExceptionDelivered { exception },
        retired: 0,
    }
}

// The first CpU primes Cause.CE. Its handler reads the old Cause and
// skips the instruction with ERET. Later exceptions can read the same vector.
const RESUME_COP2: [u32; 10] = [
    READ_COP0[0],
    READ_COP0[1],
    READ_COP0[2],
    0x310b_007c, // andi t3, t0, ExcCode mask
    0x340c_002c, // ori t4, zero, CpU code
    0x156c_0004, // bne t3, t4, end
    0,
    0x6529_0004, // daddiu t1, t1, 4
    0x40a9_7000, // dmtc0 t1, EPC
    0x4200_0018, // eret
];

fn prime_coprocessor_error(machine: &mut Machine, setup: u64, expected_cause: u64) {
    assert_eq!(run(machine, setup).retired, setup);
    assert_eq!(
        run(machine, 1),
        RunReport {
            exit: ExecutionExit::Cop2UnusableDelivered,
            retired: 0
        }
    );
    assert_eq!(run(machine, RESUME_COP2.len() as u64).retired, 10);
    assert_eq!(machine.observe_cpu().register(8), Some(expected_cause));
}

#[test]
fn synchronous_exception_replaces_stale_ce_and_preserves_ip_epc_and_bd() {
    // These pinned Nemu cases seed CE=2 before SYSCALL, BREAK, TLT,
    // ADD overflow and the ordinary reserved encoding 0x7c03e83b.
    let cases = [
        (
            SYSCALL,
            [0, 0],
            ExecutionExit::SoftwareExceptionDelivered {
                exception: SoftwareException::Syscall,
            },
            8,
        ),
        (
            BREAK,
            [0, 0],
            ExecutionExit::SoftwareExceptionDelivered {
                exception: SoftwareException::Breakpoint,
            },
            9,
        ),
        (
            0x0022_0032,
            [0, 1],
            ExecutionExit::SoftwareExceptionDelivered {
                exception: SoftwareException::Trap,
            },
            13,
        ),
        (
            0x0022_0020,
            [0x7fff_ffff, 1],
            ExecutionExit::ArithmeticOverflowDelivered,
            12,
        ),
        (
            0x7c03_e83b,
            [0, 0],
            ExecutionExit::ReservedInstructionDelivered { word: 0x7c03_e83b },
            10,
        ),
    ];
    for (word, operands, exit, code) in cases {
        for in_delay_slot in [false, true] {
            let mut program = vec![
                0x3404_0100, // ori a0, zero, IP0
                0x4084_6800, // mtc0 a0, Cause
                0x4800_0000, // mfc2 zero, f0 (CU2 clear)
            ];
            if in_delay_slot {
                program.push(0x1000_0001); // beq zero, zero, +1
            }
            program.push(word);
            let mut machine = load(&program, &RESUME_COP2, operands);
            prime_coprocessor_error(&mut machine, 5, 0x2000_012c);
            if in_delay_slot {
                assert_eq!(run(&mut machine, 1).retired, 1);
            }
            let before = machine.observe_cpu();
            let mut mixed = Machine::new(VirtualAddress(0));
            mixed.restore(&machine.snapshot());
            let report = mixed.run_integer_ir(RunRequest {
                instruction_budget: 1,
                stop_at: None,
                event_at: None,
            });
            assert_eq!(report.run, run(&mut machine, 1));
            assert_eq!(report.run, RunReport { exit, retired: 0 });
            assert_eq!(report.ir_retired, 0);
            assert_eq!(mixed.state_digest(), machine.state_digest());
            let entered = mixed.observe_cpu();
            assert_eq!(entered.pc, VECTOR);
            assert_eq!(entered.time, before.time);
            assert_eq!(entered.registers(), before.registers());
            assert_eq!(entered.delay_slot, None);

            let bd = if in_delay_slot {
                0xffff_ffff_8000_0000
            } else {
                0
            };
            assert_eq!(
                observe_cop0(&mut mixed),
                [bd | 0x100 | (code << 2), ENTRY + 24, 2],
                "word {word:08x}, delay slot {in_delay_slot}"
            );
        }
    }
}

#[test]
fn software_interrupt_clears_ce_on_delivery_but_a_pending_level_keeps_it() {
    // The pinned Nemu interrupt cases seed CE before delivery. Setting IP
    // before IE makes the distinction observable without pipeline timing.
    let mut machine = load(
        &[
            0x4800_0000, // mfc2 zero, f0 (CU2 clear)
            0x3404_0300, // ori a0, zero, IP0 and IP1
            0x4084_6800, // mtc0 a0, Cause
            0x4010_6800, // mfc0 s0, Cause: both IPs pending, CE=2
            0x3404_0101, // ori a0, zero, IM0 and IE
            0x4084_6000, // mtc0 a0, Status
            0,
        ],
        &RESUME_COP2,
        [0, 0],
    );
    prime_coprocessor_error(&mut machine, 3, 0x2000_002c);
    assert_eq!(run(&mut machine, 5).retired, 5);
    let before = machine.observe_cpu();
    assert_eq!(before.register(16), Some(0x2000_032c));
    assert_eq!(
        run(&mut machine, 1),
        RunReport {
            exit: ExecutionExit::InterruptDelivered,
            retired: 0
        }
    );
    assert_eq!(machine.observe_cpu().pc, VECTOR);
    assert_eq!(machine.observe_cpu().time, before.time);
    assert_eq!(observe_cop0(&mut machine), [0x300, ENTRY + 36, 0x103]);
}

#[test]
fn register_and_immediate_traps_compare_with_the_architectural_signedness() {
    // NEC VR4300 §6.4.14 and Chapter 16. The pinned nemu64-test's
    // arithmetic/trap cases qualify signed vs. unsigned and immediate extension.
    let register_cases = [
        (0x30, u64::MAX, 1, false),
        (0x30, 1, 1, true), // TGE
        (0x31, u64::MAX, 1, true),
        (0x31, 1, u64::MAX, false), // TGEU
        (0x32, u64::MAX, 1, true),
        (0x32, 1, 1, false), // TLT
        (0x33, u64::MAX, 1, false),
        (0x33, 1, u64::MAX, true), // TLTU
        (0x34, 3, 3, true),
        (0x34, 3, 4, false), // TEQ
        (0x36, 3, 3, false),
        (0x36, 3, 4, true), // TNE
    ];
    let immediate_cases = [
        (8, -1i16, 0, true),
        (8, 0, u64::MAX, false), // TGEI
        (9, -1, 0, false),
        (9, -1, u64::MAX, true), // TGEIU
        (10, 0, u64::MAX, true),
        (10, -1, u64::MAX, false), // TLTI
        (11, -1, 0, true),
        (11, -1, u64::MAX, false), // TLTIU
        (12, -1, u64::MAX, true),
        (12, 1, u64::MAX, false), // TEQI
        (14, -1, u64::MAX, false),
        (14, 1, u64::MAX, true), // TNEI
    ];
    let registers = register_cases.map(|(function, left, right, taken)| {
        (0x0022_03c0 | function, [left, right], taken) // nonzero software code
    });
    let immediates = immediate_cases.map(|(kind, immediate, left, taken)| {
        (
            0x0420_0000 | (kind << 16) | u32::from(immediate as u16),
            [left, 0],
            taken,
        )
    });
    for (word, operands, taken) in registers.into_iter().chain(immediates) {
        let mut machine = load(&[word], &READ_COP0, operands);
        assert_eq!(run(&mut machine, 3).retired, 3);
        let before = machine.observe_cpu();
        let mut mixed = Machine::new(VirtualAddress(0));
        mixed.restore(&machine.snapshot());
        let result = mixed.run_integer_ir(RunRequest {
            instruction_budget: 1,
            stop_at: None,
            event_at: None,
        });
        let report = result.run;
        assert_eq!(report, run(&mut machine, 1));
        assert_eq!(mixed.state_digest(), machine.state_digest());
        let cpu = mixed.observe_cpu();
        assert_eq!(before.registers(), cpu.registers());
        if taken {
            assert_eq!(
                report,
                delivered(SoftwareException::Trap),
                "word {word:08x}"
            );
            assert_eq!(cpu.pc, VECTOR, "word {word:08x}");
            assert_eq!(cpu.time, before.time);
            assert_eq!(observe_cop0(&mut mixed), [13 << 2, ENTRY + 12, 2]);
        } else {
            assert_eq!(
                report,
                RunReport {
                    exit: ExecutionExit::BudgetExhausted,
                    retired: 1
                },
                "word {word:08x}"
            );
            assert_eq!(cpu.pc, VirtualAddress(ENTRY + 16));
        }
        assert_eq!(result.ir_retired, u64::from(!taken), "word {word:08x}");
    }
}

#[test]
fn syscall_and_breakpoint_have_distinct_codes_and_keep_nested_delay_slot_restart() {
    // NEC VR4300 §6.4.10–11. Both kinds are precise even in the delay
    // slot of a not-taken branch. A retry from the same snapshot is bounded.
    let syscall = (SYSCALL, SoftwareException::Syscall, 8);
    let breakpoint = (BREAK, SoftwareException::Breakpoint, 9);
    for ((first, first_exception, first_code), (next, next_exception, next_code)) in
        [(syscall, breakpoint), (breakpoint, syscall)]
    {
        let handler = [READ_COP0.as_slice(), &[next]].concat();
        let mut machine = load(&[0x1400_0001, first], &handler, [0, 0]); // bne zero, zero
        assert_eq!(run(&mut machine, 4).retired, 4);
        let delay = machine.snapshot();
        let mut mixed = Machine::new(VirtualAddress(0));
        mixed.restore(&delay);
        let mut run_mixed = |instruction_budget| {
            let request = RunRequest {
                instruction_budget,
                stop_at: None,
                event_at: None,
            };
            mixed.run_integer_ir(request).run
        };
        assert_eq!(run_mixed(8), delivered(first_exception));
        assert_eq!(run_mixed(3).retired, 3);
        assert_eq!(run_mixed(8), delivered(next_exception));
        assert_eq!(run_mixed(3).retired, 3);

        for _ in 0..2 {
            assert_eq!(run(&mut machine, 8), delivered(first_exception));
            assert_eq!(machine.observe_cpu().pc, VECTOR);
            assert_eq!(machine.observe_cpu().delay_slot, None);
            assert_eq!(
                observe_cop0(&mut machine),
                [0xffff_ffff_8000_0000 | (first_code << 2), ENTRY + 12, 2]
            );
            assert_eq!(run(&mut machine, 8), delivered(next_exception));
            assert_eq!(machine.observe_cpu().pc, VECTOR);
            assert_eq!(
                observe_cop0(&mut machine),
                [0xffff_ffff_8000_0000 | (next_code << 2), ENTRY + 12, 2]
            );
            assert_eq!(mixed.state_digest(), machine.state_digest());
            machine.restore(&delay);
        }
    }
}

#[test]
fn legacy_software_exceptions_and_reserved_encodings_remain_before_effect() {
    let assert_unsupported = |mut machine: Machine, word| {
        assert_eq!(run(&mut machine, 3).retired, 3);
        let digest = machine.state_digest();
        let mut mixed = Machine::new(VirtualAddress(0));
        mixed.restore(&machine.snapshot());
        let result = mixed.run_integer_ir(RunRequest {
            instruction_budget: 1,
            stop_at: None,
            event_at: None,
        });
        assert_eq!(result.run, run(&mut machine, 1));
        assert_eq!(
            result.run,
            RunReport {
                exit: ExecutionExit::UnsupportedInstruction { word },
                retired: 0
            }
        );
        assert_eq!(result.ir_retired, 0);
        assert_eq!(machine.state_digest(), digest);
        assert_eq!(mixed.state_digest(), digest);
    };
    for word in [
        SYSCALL,
        BREAK,
        0x0022_0034,
        0x042c_0000,
        0x0022_0035,
        0x042d_0000,
    ] {
        let bytes = image(&[word], &[], [0, 0]);
        let entry = VirtualAddress(ENTRY);
        for machine in [
            Machine::load_test_program(PhysicalAddress(0), entry, &bytes).unwrap(),
            Machine::load_m1_program(PhysicalAddress(0), entry, &bytes).unwrap(),
        ] {
            assert_unsupported(machine, word);
        }
    }
}
