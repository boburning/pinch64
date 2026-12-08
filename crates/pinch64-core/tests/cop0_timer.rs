// SPDX-License-Identifier: GPL-3.0-or-later

use pinch64_core::{
    ExecutionExit, GuestTime, Machine, PhysicalAddress, RunReport, RunRequest, VirtualAddress,
};

const ENTRY: u64 = 0xffff_ffff_a000_1000;

#[test]
fn count_wraps_and_compare_pending_follows_the_test_clock() {
    // NEC VR4300 §6.3.3–4. The test runs one modeled PClock per CPU
    // retirement. Count starts at zero and advances every second retirement.
    let words: [u32; 19] = [
        0x2408_fffc, // addiu t0, zero, -4
        0x4088_4800, // mtc0 t0, Count. Count is fffffffd after retirement 2.
        0x3409_0001, // ori t1, zero, 1
        0x4089_5800, // mtc0 t1, Compare. Count is fffffffe at retirement 4.
        0,
        0x400a_4800, // mfc0 t2, Count at retirement 5 (fffffffe)
        0x400b_6800, // mfc0 t3, Cause at retirement 6 (pending clear)
        0,
        0x400c_4800, // mfc0 t4, Count at retirement 8 (0 after wrap)
        0,           // Retires at 10, Count reaches Compare.
        0x400d_6800, // mfc0 t5, Cause at 10 (IP7 set)
        0,
        0x400e_4800, // mfc0 t6, Count at 12 (2)
        0x400f_6800, // mfc0 t7, Cause at 13 (IP7 remains set)
        0x3409_0000, // ori t1, zero, 0 (past value)
        0x4089_5800, // mtc0 t1, Compare (acknowledges timer interrupt)
        0,
        0x4010_6800, // mfc0 s0, Cause (IP7 clear)
        0x4011_5800, // mfc0 s1, Compare (readback 0)
    ];
    let program: Vec<_> = words.into_iter().flat_map(u32::to_be_bytes).collect();
    let mut machine =
        Machine::load_kernel_test_program(PhysicalAddress(0x1000), VirtualAddress(ENTRY), &program)
            .unwrap();

    let at = GuestTime::from_retired(9);
    assert_eq!(
        machine.run(RunRequest {
            instruction_budget: 9,
            stop_at: Some(VirtualAddress(ENTRY + 36)),
            event_at: Some(at),
        }),
        RunReport {
            exit: ExecutionExit::EventDue { at },
            retired: 9
        }
    );
    let cpu = machine.observe_cpu();
    assert_eq!(cpu.register(10), Some(0xffff_ffff_ffff_fffe));
    assert_eq!(cpu.register(11), Some(0));
    assert_eq!(cpu.register(12), Some(0));
    let snapshot = machine.snapshot();

    for _ in 0..2 {
        assert_eq!(
            machine.run(RunRequest {
                instruction_budget: 10,
                stop_at: Some(VirtualAddress(ENTRY + 76)),
                event_at: None,
            }),
            RunReport {
                exit: ExecutionExit::ReachedPc,
                retired: 10
            }
        );
        let cpu = machine.observe_cpu();
        assert_eq!(cpu.register(13), Some(0x8000));
        assert_eq!(cpu.register(14), Some(2));
        assert_eq!(cpu.register(15), Some(0x8000));
        assert_eq!(cpu.register(16), Some(0));
        assert_eq!(cpu.register(17), Some(0));
        machine = Machine::new(VirtualAddress(0));
        machine.restore(&snapshot);
    }
}

#[test]
fn address_error_keeps_a_pending_timer_without_counting_the_fault() {
    let mut image = vec![0; 0x101c];
    for (offset, words) in [
        (0x180, &[0x4002_6800_u32, 0x4003_4800][..]), // mfc0 v0, Cause; mfc0 v1, Count
        (
            0x1000,
            &[0x2409_0003, 0x4089_5800, 0, 0, 0, 0, 0x8c04_0001][..],
        ),
    ] {
        for (index, word) in words.iter().enumerate() {
            let at = offset + index * 4;
            image[at..at + 4].copy_from_slice(&word.to_be_bytes());
        }
    }
    let mut machine =
        Machine::load_kernel_test_program(PhysicalAddress(0), VirtualAddress(ENTRY), &image)
            .unwrap();
    assert_eq!(
        machine.run(RunRequest {
            instruction_budget: 7,
            stop_at: None,
            event_at: None
        }),
        RunReport {
            exit: ExecutionExit::AddressErrorDelivered {
                address: VirtualAddress(1),
                access: pinch64_core::Access::Load,
            },
            retired: 6,
        }
    );
    assert_eq!(
        machine.run(RunRequest {
            instruction_budget: 2,
            stop_at: None,
            event_at: None
        }),
        RunReport {
            exit: ExecutionExit::BudgetExhausted,
            retired: 2
        }
    );
    let cpu = machine.observe_cpu();
    assert_eq!(cpu.register(2), Some(0x8010)); // IP7 and AdEL
    assert_eq!(cpu.register(3), Some(3));
}

#[test]
fn doubleword_timer_moves_use_low_word_writes_and_zero_extended_reads() {
    // NEC §§6.3.3–4 and the pinned Count width probes. Compare
    // uses the same 32-bit register access convention.
    let words: [u32; 16] = [
        0x2408_fffc, // addiu t0, zero, -4
        0x40a8_4800, // dmtc0 t0, Count, fffffffd after retirement 2
        0x402a_4800, // dmfc0 t2, Count, zero-extended
        0x400b_4800, // mfc0 t3, Count, sign-extended
        0x3409_0001, // ori t1, zero, 1
        0x40a9_5800, // dmtc0 t1, Compare, ffffffff after retirement 6
        0x400c_6800, // mfc0 t4, Cause, IP7 clear
        0,           // wraps Count at retirement 8
        0x400d_4800, // mfc0 t5, Count, zero
        0,           // matches Compare at retirement 10
        0x400e_6800, // mfc0 t6, Cause, IP7 set
        0x3c09_8000, // lui t1, $8000, full GPR = ffffffff80000000
        0x40a9_5800, // dmtc0 t1, Compare, acknowledges IP7
        0x402f_5800, // dmfc0 t7, Compare, zero-extended
        0x4010_5800, // mfc0 s0, Compare, sign-extended
        0x4011_6800, // mfc0 s1, Cause, IP7 clear
    ];
    let program: Vec<_> = words.into_iter().flat_map(u32::to_be_bytes).collect();
    let mut machine =
        Machine::load_kernel_test_program(PhysicalAddress(0x1000), VirtualAddress(ENTRY), &program)
            .unwrap();
    let mut ir = Machine::new(VirtualAddress(0));
    ir.restore(&machine.snapshot());
    let at = GuestTime::from_retired(9);
    let prefix = RunRequest {
        instruction_budget: 9,
        stop_at: None,
        event_at: Some(at),
    };
    let mixed_prefix = ir.run_integer_ir(prefix);
    assert_eq!(mixed_prefix.run, machine.run(prefix));
    assert_eq!(
        mixed_prefix.run,
        RunReport {
            exit: ExecutionExit::EventDue { at },
            retired: 9,
        }
    );
    assert_eq!(ir.state_digest(), machine.state_digest());
    let cpu = ir.observe_cpu();
    assert_eq!(cpu.register(10), Some(0x0000_0000_ffff_fffd));
    assert_eq!(cpu.register(11), Some(0xffff_ffff_ffff_fffd));
    assert_eq!(cpu.register(12), Some(0));
    assert_eq!(cpu.register(13), Some(0));
    let snapshot = ir.snapshot();
    assert_eq!(mixed_prefix.ir_retired, 7); // The two DMTC0 writes remain reference.
    for _ in 0..2 {
        let bounds = RunRequest {
            instruction_budget: 7,
            stop_at: None,
            event_at: None,
        };
        let mut resumed = Machine::new(VirtualAddress(0));
        resumed.restore(&snapshot);
        let mixed = resumed.run_integer_ir(bounds);
        assert_eq!(mixed.run, machine.run(bounds));
        assert_eq!(
            mixed.run,
            RunReport {
                exit: ExecutionExit::BudgetExhausted,
                retired: 7,
            }
        );
        assert_eq!(resumed.state_digest(), machine.state_digest());
        let cpu = resumed.observe_cpu();
        assert_eq!(cpu.register(14), Some(0x8000));
        assert_eq!(cpu.register(15), Some(0x0000_0000_8000_0000));
        assert_eq!(cpu.register(16), Some(0xffff_ffff_8000_0000));
        assert_eq!(cpu.register(17), Some(0));
        assert_eq!(mixed.ir_retired, 6); // DMTC0 Compare remains reference.
        machine = Machine::new(VirtualAddress(0));
        machine.restore(&snapshot);
    }
}
