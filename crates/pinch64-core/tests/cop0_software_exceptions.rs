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
        let report = run(&mut machine, 1);
        let cpu = machine.observe_cpu();
        assert_eq!(before.registers(), cpu.registers());
        if taken {
            assert_eq!(
                report,
                delivered(SoftwareException::Trap),
                "word {word:08x}"
            );
            assert_eq!(cpu.pc, VECTOR, "word {word:08x}");
            assert_eq!(cpu.time, before.time);
            assert_eq!(observe_cop0(&mut machine), [13 << 2, ENTRY + 12, 2]);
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
            machine.restore(&delay);
        }
    }
}

#[test]
fn uncovered_encodings_and_legacy_software_exceptions_remain_before_effect() {
    let assert_unsupported = |mut machine: Machine, word| {
        assert_eq!(run(&mut machine, 3).retired, 3);
        let digest = machine.state_digest();
        assert_eq!(
            run(&mut machine, 1),
            RunReport {
                exit: ExecutionExit::UnsupportedInstruction { word },
                retired: 0
            }
        );
        assert_eq!(machine.state_digest(), digest);
    };
    for word in [0x0022_0035, 0x042d_0000] {
        assert_unsupported(load(&[word], &READ_COP0, [0, 0]), word);
    }
    for word in [SYSCALL, BREAK, 0x0022_0034, 0x042c_0000] {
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
