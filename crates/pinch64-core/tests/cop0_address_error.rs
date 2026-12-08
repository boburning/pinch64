// SPDX-License-Identifier: GPL-3.0-or-later

use pinch64_core::{
    Access, ExecutionExit, GuestTime, Machine, PhysicalAddress, RunReport, RunRequest,
    VirtualAddress,
};

const ENTRY: u64 = 0xffff_ffff_a000_1000;
const VECTOR: u64 = 0xffff_ffff_8000_0180;

// NEC VR4300 User's Manual U10504EJ7V0UM00, §§5.2, 6.3.6–7, 6.4.2, 6.4.7.
// The BEV=0 handler is at physical 0x180 and reads the architectural COP0 state.
const READ_COP0: [u32; 4] = [
    0x4008_4000, // mfc0 t0, BadVAddr
    0x4009_6800, // mfc0 t1, Cause
    0x400a_7000, // mfc0 t2, EPC
    0x400b_6000, // mfc0 t3, Status
];

fn load(entry: u64, program: &[u32], handler: &[u32]) -> Machine {
    let mut image = vec![0; 0x1000 + program.len() * 4];
    for (offset, words) in [(0x180, handler), (0x1000, program)] {
        for (index, word) in words.iter().enumerate() {
            let start = offset + index * 4;
            image[start..start + 4].copy_from_slice(&word.to_be_bytes());
        }
    }
    Machine::load_kernel_test_program(PhysicalAddress(0), VirtualAddress(entry), &image).unwrap()
}

fn reached(machine: &mut Machine, pc: u64, budget: u64, retired: u64) {
    assert_eq!(
        machine.run(RunRequest {
            stop_at: Some(VirtualAddress(pc)),
            instruction_budget: budget,
            event_at: None,
        }),
        RunReport {
            exit: ExecutionExit::ReachedPc,
            retired
        }
    );
}

fn delivered(machine: &mut Machine, address: u64, access: Access, retired: u64) {
    assert_eq!(
        machine.run(RunRequest {
            stop_at: None,
            instruction_budget: retired + 1,
            event_at: Some(GuestTime::from_retired(
                machine.observe_cpu().time.retired() + retired + 1
            )),
        }),
        RunReport {
            exit: ExecutionExit::AddressErrorDelivered {
                address: VirtualAddress(address),
                access
            },
            retired,
        }
    );
    assert_eq!(machine.observe_cpu().pc, VirtualAddress(VECTOR));
}

fn cop0_registers(machine: &Machine) -> [u64; 4] {
    [8, 9, 10, 11].map(|index| machine.observe_cpu().register(index).unwrap())
}

#[test]
fn delay_slot_store_traps_and_handler_returns_through_epc() {
    let handler = [
        READ_COP0.as_slice(),
        &[
            0x254c_0008, // addiu t4, t2, 8 (resume past the branch and slot)
            0x408c_7000, // mtc0 t4, EPC
            0,
            0,           // separate the EPC write from ERET
            0x4200_0018, // eret
            0x240d_0063, // addiu t5, zero, 99 (ERET has no delay slot)
        ],
    ]
    .concat();
    let mut machine = load(
        ENTRY,
        &[
            0x3c01_a000, // lui at, $a000
            0x2402_002a, // addiu v0, zero, 42
            0x1000_0002, // beq zero, zero, +2
            0xac22_2001, // sw v0, $2001(at), faulting slot
            0x400e_6000, // mfc0 t6, Status (handler redirected here)
            0,
        ],
        &handler,
    );

    reached(&mut machine, ENTRY + 12, 3, 3);
    let before_fault = machine.snapshot();
    delivered(&mut machine, 0xffff_ffff_a000_2001, Access::Store, 0);
    assert_eq!(machine.observe_cpu().delay_slot, None);
    assert_eq!(machine.observe_word(PhysicalAddress(0x2000)), Some(0));
    let entry_digest = machine.state_digest();
    machine.restore(&before_fault);
    delivered(&mut machine, 0xffff_ffff_a000_2001, Access::Store, 0);
    assert_eq!(machine.state_digest(), entry_digest);
    let in_handler = machine.snapshot();

    for _ in 0..2 {
        reached(&mut machine, VECTOR + 16, 4, 4);
        assert_eq!(
            cop0_registers(&machine),
            [0xffff_ffff_a000_2001, 0xffff_ffff_8000_0014, ENTRY + 8, 2]
        );
        reached(&mut machine, ENTRY + 20, 6, 6);
        assert_eq!(machine.observe_cpu().register(13), Some(0));
        assert_eq!(machine.observe_cpu().register(14), Some(0));
        machine.restore(&in_handler);
    }
}

#[test]
fn non_sign_extended_kernel_addresses_update_the_contexts_before_bus_access() {
    // Pinned nemu64-test LW/SWAddressNotSignExtended. The low word names
    // ordinary installed RAM, but the full register is not a 32-bit VA.
    let prefix = [
        0x3c0c_0180, // lui t4, $0180, Context PTE base
        0x40ac_2000, // dmtc0 t4, Context
        0x340d_0005, // ori t5, zero, 5
        0x000d_687c, // dsll32 t5, t5, 1, XContext PTE base = $a00000000
        0x40ad_a000, // dmtc0 t5, XContext
        0x3c01_a000, // lui at, $a000
        0x3421_2220, // ori at, at, $2220
        0x0001_083c, // dsll32 at, at, 0
        0x0001_083e, // dsrl32 at, at, 0, clears the sign extension
        0x2402_002a, // addiu v0, zero, 42
        0x1000_0001, // beq zero, zero, +1
    ];
    let handler = [
        0x4028_4000, // dmfc0 t0, BadVAddr
        READ_COP0[1],
        READ_COP0[2],
        READ_COP0[3],
        0x402c_2000, // dmfc0 t4, Context
        0x402d_a000, // dmfc0 t5, XContext
    ];
    for (word, access, cause) in [
        (0x8c22_0000, Access::Load, 0xffff_ffff_8000_0010),
        (0xac22_0000, Access::Store, 0xffff_ffff_8000_0014),
    ] {
        let mut machine = load(ENTRY, &[prefix.as_slice(), &[word]].concat(), &handler);
        machine
            .record_test_write(PhysicalAddress(0x2220), 0xab)
            .unwrap();
        reached(&mut machine, ENTRY + 44, 11, 11);
        let before = machine.snapshot();
        for _ in 0..2 {
            delivered(&mut machine, 0x0000_0000_a000_2220, access, 0);
            assert_eq!(
                machine.observe_word(PhysicalAddress(0x2220)),
                Some(0xab00_0000)
            );
            reached(&mut machine, VECTOR + 24, 6, 6);
            assert_eq!(
                cop0_registers(&machine),
                [0x0000_0000_a000_2220, cause, ENTRY + 40, 2]
            );
            let cpu = machine.observe_cpu();
            assert_eq!(cpu.register(2), Some(42));
            assert_eq!(cpu.register(12), Some(0x01d0_0010));
            assert_eq!(cpu.register(13), Some(0x0000_000a_0050_0010));
            machine = Machine::new(VirtualAddress(0));
            machine.restore(&before);
        }
    }
}

#[test]
fn non_sign_extended_jump_target_faults_after_the_committed_delay_slot() {
    let mut machine = load(
        ENTRY,
        &[
            0x3c01_a000, // lui at, $a000
            0x3421_2220, // ori at, at, $2220
            0x0001_083c, // dsll32 at, at, 0
            0x0001_083e, // dsrl32 at, at, 0
            0x0020_0008, // jr at
            0x2402_002a, // addiu v0, zero, 42, executes before the bad fetch
        ],
        &[
            0x4028_4000, // dmfc0 t0, BadVAddr
            READ_COP0[1],
            0x402a_7000, // dmfc0 t2, EPC
            READ_COP0[3],
        ],
    );
    delivered(&mut machine, 0x0000_0000_a000_2220, Access::Fetch, 6);
    reached(&mut machine, VECTOR + 16, 4, 4);
    assert_eq!(
        cop0_registers(&machine),
        [0x0000_0000_a000_2220, 0x10, 0x0000_0000_a000_2220, 2]
    );
    assert_eq!(machine.observe_cpu().register(2), Some(42));
}

#[test]
fn nested_alignment_errors_record_the_latest_page_and_keep_the_outer_restart_point() {
    let handler = [
        0x8c20_6001, // lw zero, $6001(at), nested alignment fault
        READ_COP0[0],
        READ_COP0[1],
        READ_COP0[2],
        READ_COP0[3],
        0x402c_2000, // dmfc0 t4, Context
        0x402d_a000, // dmfc0 t5, XContext
    ];
    let mut machine = load(ENTRY, &[0x3c01_a000, 0x1000_0001, 0xac20_2001], &handler);
    delivered(&mut machine, 0xffff_ffff_a000_2001, Access::Store, 2);
    delivered(&mut machine, 0xffff_ffff_a000_6001, Access::Load, 0);
    // A NOP at the handler entry lets the handler report the nested frame.
    for offset in 0x180..0x184 {
        machine
            .record_test_write(PhysicalAddress(offset), 0)
            .unwrap();
    }
    reached(&mut machine, VECTOR + 28, 7, 7);
    assert_eq!(
        cop0_registers(&machine),
        [0xffff_ffff_a000_6001, 0xffff_ffff_8000_0010, ENTRY + 4, 2]
    );
    let cpu = machine.observe_cpu();
    assert_eq!(cpu.register(12), Some(0x0050_0030));
    assert_eq!(cpu.register(13), Some(0x0000_0001_ffd0_0030));
}

#[test]
fn a_second_address_error_preserves_restart_pc_and_branch_bit() {
    let handler = [
        READ_COP0.as_slice(),
        &[0x8c02_0003], // lw v0, 3(zero), misaligned load while EXL is set
    ]
    .concat();
    let mut machine = load(
        ENTRY,
        &[
            0x2402_002a, // addiu v0, zero, 42
            0x1000_0001, // beq zero, zero, +1
            0xac02_0001, // sw v0, 1(zero), misaligned store in slot
        ],
        &handler,
    );
    delivered(&mut machine, 1, Access::Store, 2);
    reached(&mut machine, VECTOR + 16, 4, 4);
    assert_eq!(
        cop0_registers(&machine),
        [1, 0xffff_ffff_8000_0014, ENTRY + 4, 2]
    );
    delivered(&mut machine, 3, Access::Load, 0);
    reached(&mut machine, VECTOR + 16, 4, 4);
    assert_eq!(
        cop0_registers(&machine),
        [3, 0xffff_ffff_8000_0010, ENTRY + 4, 2]
    );
    assert_eq!(machine.observe_cpu().register(2), Some(42));
}

#[test]
fn misaligned_fetch_after_jump_slot_records_the_target_without_bd() {
    let kernel_entry = 0xffff_ffff_8000_1000;
    let mut machine = load(
        kernel_entry,
        &[
            0x3c01_a000, // lui at, $a000 (jump to the KSEG1 alias)
            0x3421_1003, // ori at, at, $1003
            0x0020_0008, // jr at
            0x2402_002a, // addiu v0, zero, 42 (retired slot)
        ],
        &READ_COP0,
    );
    delivered(&mut machine, ENTRY + 3, Access::Fetch, 4);
    reached(&mut machine, VECTOR + 16, 4, 4);
    assert_eq!(cop0_registers(&machine), [ENTRY + 3, 0x10, ENTRY + 3, 2]);
    assert_eq!(machine.observe_cpu().register(2), Some(42));
}

#[test]
fn kernel_alias_executes_handler_written_through_uncached_bus() {
    let mut machine = load(
        ENTRY,
        &[
            0x3c01_a000, // lui at, $a000
            0x3c02_2403, // lui v0, $2403
            0x3442_002a, // ori v0, v0, 42 (instruction: addiu v1, zero, 42)
            0xac22_0180, // sw v0, $180(at), install handler via KSEG1
            0xac20_0001, // sw zero, 1(at), trap into KSEG0
        ],
        &[0x0000_000c], // replace the initial SYSCALL
    );
    delivered(&mut machine, 0xffff_ffff_a000_0001, Access::Store, 4);
    reached(&mut machine, VECTOR + 4, 1, 1);
    assert_eq!(
        machine.observe_word(PhysicalAddress(0x180)),
        Some(0x2403_002a)
    );
    assert_eq!(machine.observe_cpu().register(3), Some(42));
}

#[test]
fn a_faulting_first_handler_instruction_returns_without_retirement() {
    let mut machine = load(ENTRY, &[0xac00_0001], &[0x8c02_0003]);
    delivered(&mut machine, 1, Access::Store, 0);
    let start = machine.observe_cpu().time;
    for _ in 0..2 {
        delivered(&mut machine, 3, Access::Load, 0);
        assert_eq!(machine.observe_cpu().time, start);
    }
}

#[test]
fn cause_writes_only_change_the_software_interrupt_bits() {
    // NEC §6.3.6: only IP0 and IP1 are writable through Cause. This
    // handler starts with a timer interrupt and a delay-slot store fault.
    let mut machine = load(
        ENTRY,
        &[
            0x2408_0003, // addiu t0, zero, 3
            0x4088_5800, // mtc0 t0, Compare
            0x3c09_8000, // lui t1, $8000 (BD, a read-only field)
            0x3529_037c, // ori t1, t1, $037c (IP0/IP1 and read-only ExcCode)
            0,
            0,           // timer match at retirement 6
            0x1000_0001, // beq zero, zero, +1
            0xac00_0001, // sw zero, 1(zero), faulting slot
        ],
        &[
            0x4002_6800, // mfc0 v0, Cause
            0x4089_6800, // mtc0 t1, Cause
            0,
            0,
            0x4003_6800, // mfc0 v1, Cause
            0x4080_6800, // mtc0 zero, Cause
            0,
            0,
            0x4004_6800, // mfc0 a0, Cause
        ],
    );
    delivered(&mut machine, 1, Access::Store, 7);
    reached(&mut machine, VECTOR + 16, 4, 4);
    let before = machine.observe_cpu();
    assert_eq!(before.register(2), Some(0xffff_ffff_8000_8014));
    let snapshot = machine.snapshot();

    for _ in 0..2 {
        reached(&mut machine, VECTOR + 36, 5, 5);
        let cpu = machine.observe_cpu();
        assert_eq!(cpu.register(3), Some(0xffff_ffff_8000_8314));
        assert_eq!(cpu.register(4), Some(0xffff_ffff_8000_8014));
        machine = Machine::new(VirtualAddress(0));
        machine.restore(&snapshot);
    }
}

#[test]
fn inactive_watch_registers_read_back_and_reject_a_watch_above_32_bits() {
    // NEC §6.3.8 gives the physical address fields and §6.4.17 makes
    // clear that reads/writes with both enables clear cannot match.
    let mut machine = load(
        ENTRY,
        &[
            0x3408_2000, // ori t0, zero, $2000
            0x4088_9000, // mtc0 t0, WatchLo, both enables clear
            0x3409_000a, // ori t1, zero, $a
            0x4089_9800, // mtc0 t1, WatchHi
            0,
            0,
            0x4002_9000, // mfc0 v0, WatchLo
            0x4003_9800, // mfc0 v1, WatchHi
            0x3508_0003, // ori t0, t0, 3 (R/W enables)
            0x4088_9000, // mtc0 t0, WatchLo, enabling with nonzero WatchHi is unsupported
        ],
        &[],
    );
    reached(&mut machine, ENTRY + 24, 6, 6);
    let snapshot = machine.snapshot();
    for _ in 0..2 {
        reached(&mut machine, ENTRY + 36, 3, 3);
        let cpu = machine.observe_cpu();
        assert_eq!(cpu.register(2), Some(0x2000));
        assert_eq!(cpu.register(3), Some(0xa));
        let before = machine.state_digest();
        assert_eq!(
            machine.run(RunRequest {
                stop_at: None,
                instruction_budget: 1,
                event_at: None,
            }),
            RunReport {
                exit: ExecutionExit::UnsupportedInstruction { word: 0x4088_9000 },
                retired: 0,
            }
        );
        assert_eq!(machine.state_digest(), before);
        machine = Machine::new(VirtualAddress(0));
        machine.restore(&snapshot);
    }
}
