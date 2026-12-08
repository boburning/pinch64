// SPDX-License-Identifier: GPL-3.0-or-later

use pinch64_core::{
    ExecutionExit, Machine, PhysicalAddress, RunReport, RunRequest, VirtualAddress,
};

const ENTRY: VirtualAddress = VirtualAddress(0xffff_ffff_a000_1000);
const INPUT: PhysicalAddress = PhysicalAddress(0x200);

fn load(words: &[u32], input: u64) -> Machine {
    let bytes: Vec<_> = words.iter().copied().flat_map(u32::to_be_bytes).collect();
    let mut machine =
        Machine::load_kernel_test_program(PhysicalAddress(0x1000), ENTRY, &bytes).unwrap();
    for (offset, byte) in input.to_be_bytes().into_iter().enumerate() {
        machine
            .record_test_write(PhysicalAddress(INPUT.0 + offset as u32), byte)
            .unwrap();
    }
    machine
}

fn run(machine: &mut Machine, instruction_budget: u64) -> RunReport {
    machine.run(RunRequest {
        instruction_budget,
        stop_at: None,
        event_at: None,
    })
}

fn retire(machine: &mut Machine, instruction_budget: u64) {
    assert_eq!(
        run(machine, instruction_budget),
        RunReport {
            exit: ExecutionExit::BudgetExhausted,
            retired: instruction_budget,
        }
    );
}

#[test]
fn unused_cop0_selectors_read_one_latch_across_register_numbers_and_widths() {
    const SOURCE: u64 = 0x1234_5678_89ab_cdef;
    let mut words = vec![
        0x3c08_a000, // lui t0, $a000
        0xdd09_0200, // ld t1, $200(t0)
        0x40a9_a800, // dmtc0 t1, COP0 21
        0x0000_0012, // mflo zero, unrelated operation
        0x4003_3800, // mfc0 v1, COP0 7
        0x4004_7800, // mfc0 a0, PRId, reading preserves latch
    ];
    for (i, register) in [7, 21, 22, 23, 24, 25, 31].into_iter().enumerate() {
        words.push(0x402a_0000 + ((i as u32) << 16) + (register << 11));
    }
    let mut machine = load(&words, SOURCE);
    retire(&mut machine, words.len() as u64);
    let cpu = machine.observe_cpu();
    assert_eq!(cpu.register(3), Some(0xffff_ffff_89ab_cdef));
    assert_eq!(cpu.register(4), Some(0x0b22));
    for register in 10..=16 {
        assert_eq!(cpu.register(register), Some(SOURCE));
    }
}

#[test]
fn masked_and_read_only_register_writes_keep_the_full_source_in_the_latch() {
    const SOURCE: u64 = 0x1234_5678_89ab_cdef;
    let words = [
        0x3c08_a000, // lui t0, $a000
        0xdd09_0200, // ld t1, $200(t0)
        0x4089_d000, // mtc0 t1, PErr
        0x4022_d000, // dmfc0 v0, PErr (low byte)
        0x4023_f800, // dmfc0 v1, COP0 31 (full)
        0x3409_6821, // ori t1, zero, $6821
        0x40a9_4000, // dmtc0 t1, BadVAddr (ignored)
        0x4024_4000, // dmfc0 a0, BadVAddr
        0x4025_c800, // dmfc0 a1, COP0 25
        0x4080_4000, // mtc0 zero, BadVAddr (ignored)
        0x4006_c000, // mfc0 a2, COP0 24
    ];
    let mut machine = load(&words, SOURCE);
    retire(&mut machine, words.len() as u64);
    let cpu = machine.observe_cpu();
    assert_eq!(cpu.register(2), Some(0xef));
    assert_eq!(cpu.register(3), Some(SOURCE));
    assert_eq!(cpu.register(4), Some(0));
    assert_eq!(cpu.register(5), Some(0x6821));
    assert_eq!(cpu.register(6), Some(0));
}

#[test]
fn latch_is_snapshot_state_and_unsupported_writes_are_transactional() {
    let program = [
        0x3c08_a000, // lui t0, $a000
        0xdd09_0200, // ld t1, $200(t0)
        0x4089_d000, // mtc0 t1, PErr
        0x0000_4825, // or t1, zero, zero
        0x4022_3800, // dmfc0 v0, COP0 7
        0x3409_0001, // ori t1, zero, $1
        0x4089_9800, // mtc0 t1, WatchHi
        0x4089_9000, // mtc0 t1, WatchLo, active with nonzero WatchHi is unsupported
    ];
    let states = [0x8123_4567_89ab_cd91, 0x7654_3210_0123_4591].map(|source| {
        let mut machine = load(&program, source);
        retire(&mut machine, 4);
        for offset in 0..8 {
            machine
                .record_test_write(PhysicalAddress(INPUT.0 + offset), 0)
                .unwrap();
        }
        let saved = machine.state_digest();
        let snapshot = machine.snapshot();
        for _ in 0..2 {
            retire(&mut machine, 3);
            assert_eq!(machine.observe_cpu().register(2), Some(source));
            let before = machine.state_digest();
            assert_eq!(
                run(&mut machine, 1),
                RunReport {
                    exit: ExecutionExit::UnsupportedInstruction { word: 0x4089_9000 },
                    retired: 0,
                },
            );
            assert_eq!(machine.state_digest(), before);
            machine = Machine::new(VirtualAddress(0));
            machine.restore(&snapshot);
            assert_eq!(machine.state_digest(), saved);
        }
        saved
    });
    assert_ne!(states[0], states[1]);
}
