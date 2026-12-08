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
    let at = GuestTime::from_retired(7);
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
fn status_mode_changes_stop_before_effects() {
    for value in [4, 0x20, 0x0040_0000] {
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
