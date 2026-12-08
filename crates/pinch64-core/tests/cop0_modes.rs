// SPDX-License-Identifier: GPL-3.0-or-later

use pinch64_core::{
    Access, ExecutionExit, Machine, PhysicalAddress, RunReport, RunRequest, VirtualAddress,
};

const KERNEL: VirtualAddress = VirtualAddress(0xffff_ffff_a000_1000);
const GENERAL: VirtualAddress = VirtualAddress(0xffff_ffff_8000_0180);
const USER: u32 = 0x10;
const SUPERVISOR: u32 = 8;

fn load(status: u32, target: u64, install: bool, program: &[u32]) -> Machine {
    let status = status | 2; // Keep EXL set through the kernel ERET instruction.
    let setup = [
        0x3c08_a000, // lui t0, $a000, a protected address for guest probes
        0xdd0a_0200, // ld t2, $200(t0), return/translation address
        0x40aa_5000, // dmtc0 t2, EntryHi
        0x3409_0097, // ori t1, zero, page PFN 2, C=2, D/V/G
        0x4089_1000, // mtc0 t1, EntryLo0
        0x3409_00d7, // ori t1, zero, page PFN 3, C=2, D/V/G
        0x4089_1800, // mtc0 t1, EntryLo1
        if install { 0x4200_0002 } else { 0 }, // TLBWI or NOP
        0x40aa_7000, // dmtc0 t2, EPC
        0x3c0b_0000 | (status >> 16), // lui t3, high Status
        0x356b_0000 | (status & 0xffff), // ori t3, t3, low Status
        0x408b_6000, // mtc0 t3, Status
        0x4200_0018, // eret
    ];
    let handler = [
        0x4003_6800, // mfc0 v1, Cause
        0x4024_7000, // dmfc0 a0, EPC
        0x4005_6000, // mfc0 a1, Status
        0x4026_4000, // dmfc0 a2, BadVAddr
    ];
    let mut image = vec![0; 0x2000 + program.len() * 4];
    image[0x200..0x208].copy_from_slice(&target.to_be_bytes());
    for (offset, words) in [(0x180, &handler[..]), (0x1000, &setup), (0x2000, program)] {
        for (bytes, word) in image[offset..].as_chunks_mut::<4>().0.iter_mut().zip(words) {
            *bytes = word.to_be_bytes();
        }
    }
    let mut machine =
        Machine::load_kernel_test_program(PhysicalAddress(0), KERNEL, &image).unwrap();
    assert_eq!(
        machine.run(RunRequest {
            instruction_budget: 13,
            stop_at: Some(VirtualAddress(target)),
            event_at: None,
        }),
        RunReport {
            exit: ExecutionExit::ReachedPc,
            retired: 13,
        }
    );
    machine
}

fn run(machine: &mut Machine, instruction_budget: u64) -> RunReport {
    machine.run(RunRequest {
        instruction_budget,
        stop_at: None,
        event_at: None,
    })
}

#[test]
fn user_and_supervisor_routes_use_their_selected_tlb_segments() {
    // NEC Tables 5-1 and 5-2. All accepted entries use the same even PFN.
    for (status, target) in [
        (USER, 0x4000),
        (SUPERVISOR, 0xffff_ffff_c000_4000),
        (USER | 0x20, 0x0000_0001_0000_4000),
        (SUPERVISOR | 0x40, 0x4000_0001_0000_4000),
    ] {
        let mut machine = load(status, target, true, &[0x2402_002a, 0xad02_0000]);
        assert_eq!(
            run(&mut machine, 2),
            RunReport {
                exit: ExecutionExit::AddressErrorDelivered {
                    address: VirtualAddress(0xffff_ffff_a000_0000),
                    access: Access::Store,
                },
                retired: 1,
            }
        );
        assert_eq!(machine.observe_cpu().pc, GENERAL);
        assert_eq!(machine.observe_word(PhysicalAddress(0)), Some(0));
        assert_eq!(run(&mut machine, 4).retired, 4);
        let cpu = machine.observe_cpu();
        assert_eq!(cpu.register(2), Some(42));
        assert_eq!(cpu.register(3), Some(0x14));
        assert_eq!(cpu.register(4), Some(target + 4));
        assert_eq!(cpu.register(5), Some(u64::from(status | 2)));
        assert_eq!(cpu.register(6), Some(0xffff_ffff_a000_0000));
    }
}

#[test]
fn protected_fetch_precedes_tlb_and_refill_uses_the_faulting_address_mode() {
    let blocked = 0xffff_ffff_c000_4000;
    let mut user = load(USER, blocked, true, &[0]);
    assert_eq!(
        run(&mut user, 1).exit,
        ExecutionExit::AddressErrorDelivered {
            address: VirtualAddress(blocked),
            access: Access::Fetch,
        }
    );
    assert_eq!(user.observe_cpu().pc, GENERAL);

    for (status, target, vector) in [
        (USER | 0x80, 0x4000, 0xffff_ffff_8000_0000), // KX does not select the user vector
        (USER | 0x20, 0x0000_0001_0000_4000, 0xffff_ffff_8000_0080),
        (
            SUPERVISOR | 0x40,
            0x4000_0001_0000_4000,
            0xffff_ffff_8000_0080,
        ),
    ] {
        let mut machine = load(status, target, false, &[0]);
        assert_eq!(
            run(&mut machine, 1),
            RunReport {
                exit: ExecutionExit::TlbFaultDelivered {
                    address: VirtualAddress(target),
                    access: Access::Fetch,
                    fault: pinch64_core::TlbFault::Miss,
                },
                retired: 0,
            }
        );
        assert_eq!(machine.observe_cpu().pc, VirtualAddress(vector));
    }
}

#[test]
fn cp0_gate_checks_cu0_before_operands_and_wide_moves() {
    for word in [
        0x4002_6000, // mfc0 v0, Status
        0x4022_7000, // dmfc0 v0, EPC
        0x4042_6000, // cfc0 v0, Status
        0x40c2_6000, // ctc0 v0, Status
        0x4102_0002, // bc0fl +2
        0xbd00_0000, // cache Index_Invalidate_I, 0(t0), protected operand
    ] {
        let mut machine = load(USER, 0x4000, true, &[word]);
        assert_eq!(
            run(&mut machine, 1),
            RunReport {
                exit: ExecutionExit::Cop0UnusableDelivered,
                retired: 0,
            }
        );
        assert_eq!(machine.observe_cpu().pc, GENERAL);
        assert_eq!(run(&mut machine, 4).retired, 4);
        let cpu = machine.observe_cpu();
        assert_eq!(cpu.register(2), Some(0));
        assert_eq!(cpu.register(3), Some(0x2c)); // CpU, CE=0
        assert_eq!(cpu.register(4), Some(0x4000));
        assert_eq!(cpu.register(5), Some(0x12)); // EXL restores handler access to COP0
        assert_eq!(cpu.register(6), Some(0)); // no operand address fault
    }

    let mut enabled = load(
        SUPERVISOR | 0x1000_0000,
        0x4000,
        true,
        &[0x4002_6000, 0x4025_7000],
    );
    assert_eq!(
        run(&mut enabled, 2),
        RunReport {
            exit: ExecutionExit::ReservedInstructionDelivered { word: 0x4025_7000 },
            retired: 1,
        }
    );
    assert_eq!(enabled.observe_cpu().register(2), Some(0x1000_0008));
}

#[test]
fn exception_handler_can_update_epc_and_eret_restores_user_mode() {
    let mut machine = load(USER, 0x4000, true, &[0x0000_000c, 0x4002_6000]);
    for (offset, word) in [
        (0x190, 0x2484_0004_u32), // addiu a0, a0, 4
        (0x194, 0x40a4_7000),     // dmtc0 a0, EPC
        (0x198, 0x4200_0018),     // eret
    ] {
        for (index, byte) in word.to_be_bytes().into_iter().enumerate() {
            machine
                .record_test_write(PhysicalAddress(offset + index as u32), byte)
                .unwrap();
        }
    }
    assert_eq!(
        run(&mut machine, 1).exit,
        ExecutionExit::SoftwareExceptionDelivered {
            exception: pinch64_core::SoftwareException::Syscall,
        }
    );
    assert_eq!(machine.observe_cpu().pc, GENERAL);
    let handler = machine.snapshot();
    for _ in 0..2 {
        assert_eq!(run(&mut machine, 7).retired, 7);
        assert_eq!(machine.observe_cpu().pc, VirtualAddress(0x4004));
        assert_eq!(
            run(&mut machine, 1).exit,
            ExecutionExit::Cop0UnusableDelivered
        );
        assert_eq!(machine.observe_cpu().pc, GENERAL);
        machine.restore(&handler);
    }
}

#[test]
fn cop0_unusable_does_not_capture_the_rejected_transfer_source() {
    let mut machine = load(USER, 0x4000, true, &[0x4088_3800]); // mtc0 t0, COP0 7
    let read_latch = 0x4022_3800_u32; // dmfc0 v0, COP0 7
    for (offset, byte) in read_latch.to_be_bytes().into_iter().enumerate() {
        machine
            .record_test_write(PhysicalAddress(0x180 + offset as u32), byte)
            .unwrap();
    }
    assert_eq!(
        run(&mut machine, 1),
        RunReport {
            exit: ExecutionExit::Cop0UnusableDelivered,
            retired: 0,
        }
    );
    assert_eq!(run(&mut machine, 1).retired, 1);
    // The last accepted transfer wrote Status with user KSU and EXL.
    assert_eq!(machine.observe_cpu().register(2), Some(0x12));
}

#[test]
fn documented_doubleword_restrictions_depend_on_the_effective_address_mode() {
    for word in [
        0x6402_002a, // daddiu v0, zero, 42
        0x9d02_0000, // lwu v0, 0(t0)
        0xdd02_0000, // ld v0, 0(t0)
        0xfd02_0000, // sd v0, 0(t0)
        0x000a_103c, // dsll32 v0, t2, 0
        0x4422_0000, // dmfc1 v0, f0
    ] {
        let mut machine = load(USER | 0x2000_0000, 0x4000, true, &[word]);
        assert_eq!(
            run(&mut machine, 1),
            RunReport {
                exit: ExecutionExit::ReservedInstructionDelivered { word },
                retired: 0,
            }
        );
    }
    let mut wide = load(USER | 0x20, 0x0000_0001_0000_4000, true, &[0x6402_002a]);
    assert_eq!(run(&mut wide, 1).retired, 1);
    assert_eq!(wide.observe_cpu().register(2), Some(42));

    // LDC1 and SDC1 address a doubleword without moving it through a GPR.
    let program = [0xd540_0100, 0xf540_0108];
    let mut user = load(USER | 0x2000_0000, 0x4000, true, &program);
    let source = 0x1234_5678_9abc_def0_u64.to_be_bytes();
    for (offset, byte) in source.into_iter().enumerate() {
        user.record_test_write(PhysicalAddress(0x2100 + offset as u32), byte)
            .unwrap();
    }
    assert_eq!(run(&mut user, 2).retired, 2);
    assert_eq!(
        user.observe_word(PhysicalAddress(0x2108)),
        Some(0x1234_5678)
    );
    assert_eq!(
        user.observe_word(PhysicalAddress(0x210c)),
        Some(0x9abc_def0)
    );
}
