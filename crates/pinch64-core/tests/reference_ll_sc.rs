// SPDX-License-Identifier: GPL-3.0-or-later

use pinch64_core::{
    Access, ExecutionExit, Machine, PhysicalAddress, RunReport, RunRequest, SoftwareException,
    VirtualAddress,
};

const ENTRY: u64 = 0xffff_ffff_a000_1000;
const SETUP: [u32; 7] = [
    0x4008_8000, // mfc0 t0, Config
    0x3908_0001, // xori t0, t0, 1 (K0=3)
    0x4088_8000, // mtc0 t0, Config
    0,
    0,
    0x3c08_8000, // lui t0, $8000
    0x3508_2010, // ori t0, t0, $2010 (cached)
];

fn load(program: &[u32]) -> Machine {
    let mut image = vec![0; 0x2060];
    let handler: [u32; 5] = [
        0x4004_7000, // mfc0 a0, EPC
        0x2484_0004, // addiu a0, a0, 4 (skip syscall)
        0x4084_7000, // mtc0 a0, EPC
        0,
        0x4200_0018, // eret
    ];
    let code = [SETUP.as_slice(), program].concat();
    for (address, words) in [(0x180, handler.as_slice()), (0x1000, &code)] {
        for (bytes, word) in image[address..]
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(words)
        {
            *bytes = word.to_be_bytes();
        }
    }
    image[0x2010..0x2018].copy_from_slice(&0x89ab_cdef_0123_4567u64.to_be_bytes());
    Machine::load_kernel_test_program(PhysicalAddress(0), VirtualAddress(ENTRY), &image).unwrap()
}

fn request(instructions: usize) -> RunRequest {
    RunRequest {
        stop_at: None,
        instruction_budget: instructions as u64,
        event_at: None,
    }
}

fn run(machine: &mut Machine, instructions: usize) -> RunReport {
    machine.run(request(instructions))
}

#[test]
fn linked_word_sign_extends_and_conditional_store_uses_its_own_line_after_restore() {
    // NEC LL/SC, and nemu64-test LL plus SCIgnoresLLAddr.
    let before = [
        0x8d00_0040, // lw zero, $40(t0) (prime the SC's different line)
        0xc102_0000, // ll v0, 0(t0)
        0x4003_8800, // mfc0 v1, LLAddr
        0x3405_2345, // ori a1, zero, $2345
    ];
    let after = [
        0xe105_0040, // sc a1, $40(t0)
        0x8d06_0040, // lw a2, $40(t0)
        0x4027_8800, // dmfc0 a3, LLAddr
        0xbd19_0040, // cache Hit_Write_Back_D, $40(t0)
    ];
    let mut machine = load(&[before, after].concat());
    let mut mixed = Machine::new(VirtualAddress(0));
    mixed.restore(&machine.snapshot());
    let prefix = request(SETUP.len() + before.len());
    let reference = machine.run(prefix);
    assert_eq!(reference.exit, ExecutionExit::BudgetExhausted);
    assert_eq!(
        machine.observe_cpu().register(2),
        Some(0xffff_ffff_89ab_cdef)
    );
    assert_eq!(machine.observe_cpu().register(3), Some(0x201));
    let snapshot = machine.snapshot();
    let mixed_prefix = mixed.run_integer_ir(prefix);
    assert_eq!(mixed_prefix.run, reference);
    assert_eq!(mixed.state_digest(), machine.state_digest());

    let reference = run(&mut machine, after.len());
    assert_eq!(reference.exit, ExecutionExit::BudgetExhausted);
    assert_eq!(machine.observe_cpu().register(5), Some(1));
    assert_eq!(machine.observe_cpu().register(6), Some(0x2345));
    assert_eq!(machine.observe_cpu().register(7), Some(0x201));
    assert_eq!(machine.observe_word(PhysicalAddress(0x2050)), Some(0x2345));
    assert_eq!(
        machine.observe_word(PhysicalAddress(0x2010)),
        Some(0x89ab_cdef)
    );
    let mut restored = Machine::new(VirtualAddress(0));
    restored.restore(&snapshot);
    let mixed_suffix = restored.run_integer_ir(request(after.len()));
    assert_eq!(mixed_suffix.run, reference);
    assert_eq!(restored.state_digest(), machine.state_digest());
    assert_eq!(mixed_prefix.ir_retired, mixed_prefix.run.retired);
    assert_eq!(mixed_suffix.ir_retired, mixed_suffix.run.retired);
}

#[test]
fn conditional_doubleword_store_fails_after_eret_without_erasing_lladdr() {
    // NEC ERET clears LLBit. Pinned nemu64-test SCDAfterERET retains LLAddr.
    let program = [
        0xd102_0000, // lld v0, 0(t0)
        0x0000_000c, // syscall
        0x3403_2345, // ori v1, zero, $2345
        0xf103_0000, // scd v1, 0(t0)
        0xdd05_0000, // ld a1, 0(t0)
        0x4026_8800, // dmfc0 a2, LLAddr
        0xd107_0000, // lld a3, 0(t0)
        0x340a_1234, // ori t2, zero, $1234
        0xf10a_0000, // scd t2, 0(t0)
        0xbd19_0000, // cache Hit_Write_Back_D, 0(t0)
    ];
    let mut machine = load(&program);
    let first = run(&mut machine, SETUP.len() + program.len());
    assert_eq!(
        first.exit,
        ExecutionExit::SoftwareExceptionDelivered {
            exception: SoftwareException::Syscall
        }
    );
    assert_eq!(first.retired, (SETUP.len() + 1) as u64);
    let checkpoint = machine.snapshot();
    let suffix = request(5 + program.len() - 2);
    let reference = machine.run(suffix);
    assert_eq!(reference.exit, ExecutionExit::BudgetExhausted);
    let cpu = machine.observe_cpu();
    assert_eq!(cpu.register(2), Some(0x89ab_cdef_0123_4567));
    assert_eq!(cpu.register(3), Some(0));
    assert_eq!(cpu.register(5), Some(0x89ab_cdef_0123_4567));
    assert_eq!(cpu.register(6), Some(0x201));
    assert_eq!(cpu.register(7), Some(0x89ab_cdef_0123_4567));
    assert_eq!(cpu.register(10), Some(1));
    assert_eq!(machine.observe_word(PhysicalAddress(0x2014)), Some(0x1234));
    let mut restored = Machine::new(VirtualAddress(0));
    restored.restore(&checkpoint);
    let mixed = restored.run_integer_ir(suffix);
    assert_eq!(mixed.run, reference);
    assert_eq!(restored.state_digest(), machine.state_digest());
    assert_eq!(mixed.ir_retired, mixed.run.retired);
}

#[test]
fn failed_conditional_stores_still_prioritize_alignment_faults() {
    // NEC SC/SCD prioritize an exception over a failed conditional result.
    for (word, offset) in [(0xe102_0002, 2), (0xf102_0004, 4)] {
        let mut machine = load(&[
            0x3402_1111, // ori v0, zero, $1111
            word,
        ]);
        assert_eq!(
            run(&mut machine, SETUP.len() + 1).exit,
            ExecutionExit::BudgetExhausted
        );
        let before = machine.observe_cpu();
        let snapshot = machine.snapshot();
        let reference = run(&mut machine, 1);
        assert_eq!(
            reference,
            RunReport {
                exit: ExecutionExit::AddressErrorDelivered {
                    address: VirtualAddress(0xffff_ffff_8000_2010 + offset),
                    access: Access::Store,
                },
                retired: 0,
            }
        );
        assert_eq!(machine.observe_cpu().registers(), before.registers());
        assert_eq!(
            machine.observe_word(PhysicalAddress(0x2010)),
            Some(0x89ab_cdef)
        );
        let mut restored = Machine::new(VirtualAddress(0));
        restored.restore(&snapshot);
        assert_eq!(restored.run_integer_ir(request(1)).run, reference);
        assert_eq!(restored.state_digest(), machine.state_digest());
    }
}

#[test]
fn lladdr_is_a_writable_word_and_its_write_does_not_arm_a_store() {
    // Pinned nemu64-test LLAddrIs32Bit uses the full COP0 transfers.
    let program = [
        0x3c02_89ab, // lui v0, $89ab
        0x3442_cdef, // ori v0, v0, $cdef (sign-extended 64-bit value)
        0x40a2_8800, // dmtc0 v0, LLAddr
        0x4023_8800, // dmfc0 v1, LLAddr
        0x4004_8800, // mfc0 a0, LLAddr
        0x3405_2222, // ori a1, zero, $2222
        0xe105_0000, // sc a1, 0(t0), no preceding LL
        0x8d06_0000, // lw a2, 0(t0)
    ];
    let mut machine = load(&program);
    assert_eq!(
        run(&mut machine, SETUP.len() + program.len()).exit,
        ExecutionExit::BudgetExhausted
    );
    let cpu = machine.observe_cpu();
    assert_eq!(cpu.register(3), Some(0x89ab_cdef));
    assert_eq!(cpu.register(4), Some(0xffff_ffff_89ab_cdef));
    assert_eq!(cpu.register(5), Some(0));
    assert_eq!(cpu.register(6), Some(0xffff_ffff_89ab_cdef));
}
