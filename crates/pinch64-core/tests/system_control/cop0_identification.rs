// SPDX-License-Identifier: GPL-3.0-or-later

use pinch64_core::{
    ExecutionExit, Machine, PhysicalAddress, RunReport, RunRequest, VirtualAddress,
};

const ENTRY: VirtualAddress = VirtualAddress(0xffff_ffff_a000_1000);

fn load(words: &[u32]) -> Machine {
    let bytes: Vec<_> = words.iter().copied().flat_map(u32::to_be_bytes).collect();
    Machine::load_kernel_test_program(PhysicalAddress(0x1000), ENTRY, &bytes).unwrap()
}

fn run(machine: &mut Machine, instruction_budget: u64) {
    assert_eq!(
        machine.run(RunRequest {
            instruction_budget,
            stop_at: None,
            event_at: None,
        }),
        RunReport {
            exit: ExecutionExit::BudgetExhausted,
            retired: instruction_budget,
        }
    );
}

#[test]
fn processor_revision_and_inactive_cache_error_are_read_only_at_both_widths() {
    // NEC §§5.4.5 and 6.3.11, and pinned ProcessorRevisionIdMasking
    // and CacheErrMasking hardware test expectations.
    let words = [
        0x2409_ffff, // addiu t1, zero, -1
        0x4002_7800, // mfc0 v0, PRId
        0x40a9_7800, // dmtc0 t1, PRId, ignored
        0x4023_7800, // dmfc0 v1, PRId
        0x4080_7800, // mtc0 zero, PRId, ignored
        0x4004_7800, // mfc0 a0, PRId
        0x40a9_d800, // dmtc0 t1, CacheErr, ignored
        0x4005_d800, // mfc0 a1, CacheErr
        0x4089_d800, // mtc0 t1, CacheErr, ignored
        0x4026_d800, // dmfc0 a2, CacheErr
    ];
    let mut machine = load(&words);
    run(&mut machine, words.len() as u64);
    let cpu = machine.observe_cpu();
    for register in [2, 3, 4] {
        assert_eq!(cpu.register(register), Some(0x0b22));
    }
    for register in [5, 6] {
        assert_eq!(cpu.register(register), Some(0));
    }
}

#[test]
fn parity_diagnostic_retains_only_one_byte_and_restores_separately_from_guest_memory() {
    let words = [
        0x3c08_a000, // lui t0, $a000
        0xdd09_0200, // ld t1, $200(t0)
        0x40a9_d000, // dmtc0 t1, PErr
        0x0000_4825, // or t1, zero, zero
        0x4002_d000, // mfc0 v0, PErr
        0x4023_d000, // dmfc0 v1, PErr
        0x3409_ffff, // ori t1, zero, $ffff
        0x4089_d000, // mtc0 t1, PErr
        0x4024_d000, // dmfc0 a0, PErr
    ];
    let states = [0x17, 0xe9].map(|low| {
        let mut machine = load(&words);
        let value = [0xf1, 0x23, 0x45, 0x67, 0x89, 0xab, 0xcd, low];
        for (offset, byte) in value.into_iter().enumerate() {
            machine
                .record_test_write(PhysicalAddress(0x200 + offset as u32), byte)
                .unwrap();
        }
        run(&mut machine, 4);
        for offset in 0x200..0x208 {
            machine
                .record_test_write(PhysicalAddress(offset), 0)
                .unwrap();
        }
        let snapshot = machine.snapshot();
        let saved = machine.state_digest();
        for _ in 0..2 {
            run(&mut machine, 5);
            let cpu = machine.observe_cpu();
            assert_eq!(cpu.register(2), Some(u64::from(low)));
            assert_eq!(cpu.register(3), Some(u64::from(low)));
            assert_eq!(cpu.register(4), Some(0xff));
            machine = Machine::new(VirtualAddress(0));
            machine.restore(&snapshot);
            assert_eq!(machine.state_digest(), saved);
        }
        saved
    });
    assert_ne!(states[0], states[1]);
}
