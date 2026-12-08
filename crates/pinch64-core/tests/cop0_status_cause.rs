// SPDX-License-Identifier: GPL-3.0-or-later

use pinch64_core::{
    ExecutionExit, Machine, PhysicalAddress, RunReport, RunRequest, SoftwareException,
    VirtualAddress,
};

const ENTRY: VirtualAddress = VirtualAddress(0xffff_ffff_a000_1000);
const GENERAL: VirtualAddress = VirtualAddress(0xffff_ffff_8000_0180);

fn load(program: &[u32], handler: &[u32], source: u64) -> Machine {
    let mut image = vec![0; 0x1000 + 4 * program.len()];
    image[0x200..0x208].copy_from_slice(&source.to_be_bytes());
    for (offset, words) in [(0x180, handler), (0x1000, program)] {
        for (bytes, word) in image[offset..].as_chunks_mut::<4>().0.iter_mut().zip(words) {
            *bytes = word.to_be_bytes();
        }
    }
    Machine::load_kernel_test_program(PhysicalAddress(0), ENTRY, &image).unwrap()
}

fn run(machine: &mut Machine, instruction_budget: u64) -> RunReport {
    machine.run(RunRequest {
        instruction_budget,
        stop_at: None,
        event_at: None,
    })
}

fn retire(machine: &mut Machine, count: u64) {
    assert_eq!(
        run(machine, count),
        RunReport {
            exit: ExecutionExit::BudgetExhausted,
            retired: count,
        }
    );
}

#[test]
fn status_ignores_upper_word_and_nonwritable_bit_19_at_both_widths() {
    // The pinned VR4300 tests independently vary Status bit 19 and
    // the source's upper half. Preserve usable IE and IM through each.
    const SOURCE: u64 = 0xd234_5678_0008_2501;
    for transfer in [0x4089_6000, 0x40a9_6000] {
        let program = [
            0x3c08_a000, // lui t0, $a000
            0xdd09_0200, // ld t1, $200(t0)
            transfer,    // mtc0/dmtc0 t1, Status
            0x4002_6000, // mfc0 v0, Status
            0x4023_6000, // dmfc0 v1, Status
            0x4024_3800, // dmfc0 a0, unused COP0 selector
        ];
        let mut reference = load(&program, &[], SOURCE);
        let mut mixed = Machine::new(VirtualAddress(0));
        mixed.restore(&reference.snapshot());
        let report = mixed.run_integer_ir(RunRequest {
            stop_at: None,
            instruction_budget: program.len() as u64,
            event_at: None,
        });
        assert_eq!(report.run, run(&mut reference, program.len() as u64));
        assert_eq!(report.run.exit, ExecutionExit::BudgetExhausted);
        assert_eq!(mixed.state_digest(), reference.state_digest());
        let cpu = mixed.observe_cpu();
        assert_eq!(cpu.register(2), Some(0x2501));
        assert_eq!(cpu.register(3), Some(0x2501));
        assert_eq!(cpu.register(4), Some(SOURCE)); // source still drives transfer latch
        assert_eq!(report.ir_retired, program.len() as u64);
    }

    for word in [0x4088_6000, 0x40a8_6000, 0x4088_6001] {
        let mut rejected = load(
            &[0x3c08_0800, word], // Status.RP and malformed transfers are unsupported.
            &[],
            0,
        );
        retire(&mut rejected, 1);
        let before = rejected.state_digest();
        let report = rejected.run_integer_ir(RunRequest {
            stop_at: None,
            instruction_budget: 1,
            event_at: None,
        });
        assert_eq!(
            report.run,
            RunReport {
                exit: ExecutionExit::UnsupportedInstruction { word },
                retired: 0,
            }
        );
        assert_eq!(report.ir_retired, 0);
        assert_eq!(rejected.state_digest(), before);
    }
}

#[test]
fn status_keeps_software_diagnostic_bits_without_allowing_software_shutdown() {
    // NEC Figure 6-6. CH/CE/DE are writable, bit 19 is reserved and
    // TS is read-only. The pinned CU3 probe also expects writable bit 31.
    const SOURCE: u64 = 0xdeaf_cafe_802f_0001;
    for transfer in [0x4089_6000, 0x40a9_6000] {
        let program = [
            0x3c08_a000, // lui t0, $a000
            0xdd09_0200, // ld t1, $200(t0)
            transfer,    // mtc0/dmtc0 t1, Status
            0x4002_6000, // mfc0 v0, Status
            0x4023_6000, // dmfc0 v1, Status
            0x4024_3800, // dmfc0 a0, unused COP0 selector
            0x4080_6000, // mtc0 zero, Status
            0x4025_6000, // dmfc0 a1, Status
        ];
        let mut machine = load(&program, &[], SOURCE);
        retire(&mut machine, 3);
        let mut restored = Machine::new(VirtualAddress(0));
        restored.restore(&machine.snapshot());
        for candidate in [&mut machine, &mut restored] {
            retire(candidate, 5);
            let cpu = candidate.observe_cpu();
            assert_eq!(cpu.register(2), Some(0xffff_ffff_8007_0001));
            assert_eq!(cpu.register(3), Some(0x8007_0001));
            assert_eq!(cpu.register(4), Some(SOURCE));
            assert_eq!(cpu.register(5), Some(0));
        }
        assert_eq!(machine.state_digest(), restored.state_digest());
    }
}

#[test]
fn cu3_readback_does_not_change_the_reserved_instruction_exception() {
    // Pinned Nemu COP3UsableMFC3 expects RI and CE=0 for either CU3 setting.
    let word = 0x4c02_3000;
    for (upper, expected_status) in [(0, 0), (0x8000, 0x8000_0000)] {
        let program = [
            0x3c08_0000 | upper, // lui t0, CU3 or zero
            0x4088_6000,         // mtc0 t0, Status
            0x3402_002a,         // ori v0, zero, 42
            word,                // mfc3 v0, $6
        ];
        let handler = [
            0x4023_6000, // dmfc0 v1, Status
            0x4024_6800, // dmfc0 a0, Cause
            0x4025_7000, // dmfc0 a1, EPC
        ];
        let mut machine = load(&program, &handler, 0);
        assert_eq!(
            run(&mut machine, 4),
            RunReport {
                exit: ExecutionExit::ReservedInstructionDelivered { word },
                retired: 3
            },
        );
        assert_eq!(machine.observe_cpu().pc, GENERAL);
        retire(&mut machine, 3);
        let cpu = machine.observe_cpu();
        assert_eq!(cpu.register(2), Some(42));
        assert_eq!(cpu.register(3), Some(expected_status | 2));
        assert_eq!(cpu.register(4), Some(10 << 2));
        assert_eq!(cpu.register(5), Some(ENTRY.0 + 12));
    }
}

#[test]
fn wide_cause_writes_keep_timer_and_delay_slot_exception_fields() {
    let program = [
        0x3c08_a000, // lui t0, $a000
        0xdd09_0200, // ld t1, $200(t0)
        0x340a_0002, // ori t2, zero, Compare=2
        0x408a_5800, // mtc0 t2, Compare (Count reaches 2 after retirement)
        0x1000_0001, // beq zero, zero, +1
        0x0000_000d, // break in its delay slot
    ];
    let handler = [
        0x4022_6800, // dmfc0 v0, Cause
        0x40a9_6800, // dmtc0 t1, Cause (can only affect software IP)
        0x4003_6800, // mfc0 v1, Cause
        0x4024_6800, // dmfc0 a0, Cause
        0x40a0_6800, // dmtc0 zero, Cause
        0x4025_6800, // dmfc0 a1, Cause
        0x40a0_5800, // dmtc0 zero, Compare (acknowledges timer)
        0x4026_6800, // dmfc0 a2, Cause
        0x4027_7000, // dmfc0 a3, EPC
    ];
    let mut machine = load(&program, &handler, 0xebcd_1234_ffff_ffff);
    assert_eq!(
        run(&mut machine, 6),
        RunReport {
            exit: ExecutionExit::SoftwareExceptionDelivered {
                exception: SoftwareException::Breakpoint,
            },
            retired: 5,
        }
    );
    assert_eq!(machine.observe_cpu().pc, GENERAL);
    retire(&mut machine, handler.len() as u64);
    let cpu = machine.observe_cpu();
    assert_eq!(cpu.register(2), Some(0x8000_8024)); // BD, IP7 and Breakpoint
    assert_eq!(cpu.register(3), Some(0xffff_ffff_8000_8324));
    assert_eq!(cpu.register(4), Some(0x8000_8324));
    assert_eq!(cpu.register(5), Some(0x8000_8024));
    assert_eq!(cpu.register(6), Some(0x8000_0024));
    assert_eq!(cpu.register(7), Some(ENTRY.0 + 16));
}

#[test]
fn wide_status_and_cause_route_a_software_interrupt_before_the_next_instruction() {
    let program = [
        0x3408_0100, // ori t0, zero, IP0
        0x40a8_6800, // dmtc0 t0, Cause
        0x3409_0101, // ori t1, zero, IE + IM0
        0x40a9_6000, // dmtc0 t1, Status
        0x3402_002a, // ori v0, zero, 42
    ];
    let handler = [
        0x4023_6800, // dmfc0 v1, Cause
        0x40a0_6800, // dmtc0 zero, Cause (acknowledge)
        0x4200_0018, // eret
    ];
    let mut reference = load(&program, &handler, 0);
    let mut machine = Machine::new(VirtualAddress(0));
    machine.restore(&reference.snapshot());
    let bounds = RunRequest {
        stop_at: None,
        instruction_budget: 5,
        event_at: None,
    };
    let result = machine.run_integer_ir(bounds);
    assert_eq!(result.run, reference.run(bounds));
    assert_eq!(
        result.run,
        RunReport {
            exit: ExecutionExit::InterruptDelivered,
            retired: 4,
        }
    );
    assert_eq!(machine.observe_cpu().pc, GENERAL);
    assert_eq!(machine.observe_cpu().register(2), Some(0));
    assert_eq!(machine.state_digest(), reference.state_digest());
    let mut replay = Machine::new(VirtualAddress(0));
    replay.restore(&machine.snapshot());
    let resumed = replay.run_integer_ir(RunRequest {
        instruction_budget: 4,
        ..bounds
    });
    assert_eq!(resumed.run, run(&mut reference, 4));
    assert_eq!(resumed.run.exit, ExecutionExit::BudgetExhausted);
    assert_eq!(replay.state_digest(), reference.state_digest());
    let machine = replay;
    assert_eq!(machine.observe_cpu().register(3), Some(0x100));
    assert_eq!(machine.observe_cpu().register(2), Some(42));
    assert_eq!(result.ir_retired, 4);
    assert_eq!(resumed.ir_retired, 3); // ERET still uses reference.
}
