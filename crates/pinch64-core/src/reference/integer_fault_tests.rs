// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;
use crate::{CartridgeImage, GuestTime, Snapshot, TlbFault};

const START: u64 = 20;
const ENTRY: VirtualAddress = VirtualAddress(0xffff_ffff_8000_0400);
const GENERAL: VirtualAddress = VirtualAddress(0xffff_ffff_8000_0180);
const REFILL: VirtualAddress = VirtualAddress(0xffff_ffff_8000_0000);
const DATA: VirtualAddress = VirtualAddress(0xffff_ffff_8000_2000);
const UNALIGNED: VirtualAddress = VirtualAddress(DATA.0 + 1);
const ZERO: VirtualAddress = VirtualAddress(0);
const OLD_BAD_VADDR: VirtualAddress = VirtualAddress(0x1234);
const READ_COUNT: u32 = 0x4008_4800; // mfc0 t0, Count

const LOAD_ADEL: ExecutionExit = ExecutionExit::AddressErrorDelivered {
    address: UNALIGNED,
    access: Access::Load,
};
const LOAD_TLBL: ExecutionExit = ExecutionExit::TlbFaultDelivered {
    address: ZERO,
    access: Access::Load,
    fault: TlbFault::Miss,
};
const KSEG0_GAP: VirtualAddress = VirtualAddress(0x8000_1000);
const STORE_ADES: ExecutionExit = ExecutionExit::AddressErrorDelivered {
    address: UNALIGNED,
    access: Access::Store,
};
const STORE_TLBS: ExecutionExit = ExecutionExit::TlbFaultDelivered {
    address: ZERO,
    access: Access::Store,
    fault: TlbFault::Miss,
};
const TIMED: [(u32, ExecutionExit, u32, VirtualAddress, bool); 9] = [
    (
        0x0022_1820,
        ExecutionExit::ArithmeticOverflowDelivered,
        12,
        GENERAL,
        true,
    ), // add v1, at, v0
    (
        0x0042_0034, // teq v0, v0
        ExecutionExit::SoftwareExceptionDelivered {
            exception: SoftwareException::Trap,
        },
        13,
        GENERAL,
        false,
    ),
    (0x8c83_0001, LOAD_ADEL, 4, GENERAL, false), // lw v1, 1(a0)
    (0x8003_0000, LOAD_TLBL, 2, REFILL, true),   // lb v1, 0(zero)
    (0xac83_0001, STORE_ADES, 5, GENERAL, false), // sw v1, 1(a0)
    (0xf483_0001, STORE_ADES, 5, GENERAL, true), // sdc1 f3, 1(a0)
    (0xac03_0000, STORE_TLBS, 3, REFILL, false), // sw v1, 0(zero)
    (
        0x8ca3_0000, // lw v1, 0(a1), aligned but not a 32-bit address
        ExecutionExit::AddressErrorDelivered {
            address: KSEG0_GAP,
            access: Access::Load,
        },
        4,
        GENERAL,
        false,
    ),
    (
        0xaca3_0000, // sw v1, 0(a1)
        ExecutionExit::AddressErrorDelivered {
            address: KSEG0_GAP,
            access: Access::Store,
        },
        5,
        GENERAL,
        false,
    ),
];

fn warm_line(machine: &mut Machine, pc: VirtualAddress, words: &[u32]) {
    let physical = pc.direct_physical(true).unwrap();
    let start = physical.0 as usize;
    let mut data = [0; LINE_BYTES];
    for (bytes, word) in data.as_chunks_mut::<4>().0.iter_mut().zip(words) {
        *bytes = word.to_be_bytes();
    }
    machine.ram[start..start + LINE_BYTES].copy_from_slice(&data);
    machine
        .icache
        .get_or_insert_with(Box::default)
        .fill(pc, physical, data);
}

fn seed(machine: &mut Machine) {
    machine.cpu.time = GuestTime::from_ticks(START);
    machine.cpu.gpr[1..=5].copy_from_slice(&[0x7fff_ffff, 1, 42, DATA.0, KSEG0_GAP.0]);
    machine.cpu.gpr[8] = 0;
    let cop0 = machine.cop0.as_mut().unwrap();
    cop0.status = 0x2400_0000;
    cop0.bad_vaddr = OLD_BAD_VADDR;
}

fn cartridge(words: &[u32]) -> Machine {
    let rom = include_bytes!("../../tests/fixtures/libdragon-ipl3-compat.z64").to_vec();
    let image = CartridgeImage::from_bytes(rom).unwrap();
    let mut machine = Machine::start_cartridge_ipl3(image).unwrap();
    machine.cpu.pc = ENTRY;
    seed(&mut machine);
    warm_line(&mut machine, ENTRY, words);
    warm_line(&mut machine, GENERAL, &[READ_COUNT]);
    warm_line(&mut machine, REFILL, &[READ_COUNT]);
    machine
}

fn request(event_at: Option<GuestTime>) -> RunRequest {
    RunRequest {
        stop_at: None,
        instruction_budget: 1,
        event_at,
    }
}

fn check_delivery(
    machine: &mut Machine,
    exit: ExecutionExit,
    code: u32,
    vector: VirtualAddress,
    epc: VirtualAddress,
    delayed: bool,
) {
    let before = machine.cpu.time;
    assert_eq!(machine.run(request(None)), RunReport { exit, retired: 0 });
    assert_eq!(machine.cpu.time, before);
    assert_eq!(machine.cpu.pc, vector);
    assert_eq!(machine.cpu.delay_slot, None);
    let cop0 = machine.cop0.as_ref().unwrap();
    assert_eq!(cop0.epc, epc);
    assert_eq!(cop0.status, 0x2400_0002); // EXL set.
    assert_eq!(cop0.cause, (u32::from(delayed) << 31) | (code << 2));
    let bad_vaddr = match exit {
        ExecutionExit::AddressErrorDelivered { address, .. }
        | ExecutionExit::TlbFaultDelivered { address, .. } => address,
        _ => OLD_BAD_VADDR,
    };
    assert_eq!(cop0.bad_vaddr, bad_vaddr);
    assert_eq!(machine.cpu.register(3), Some(42));
}

fn run_to(
    machine: &mut Machine,
    run: fn(&mut Machine, RunRequest) -> RunReport,
    tick: u64,
    retired: u64,
) {
    let at = GuestTime::from_ticks(tick);
    assert_eq!(
        run(machine, request(Some(at))),
        RunReport {
            exit: ExecutionExit::EventDue { at },
            retired
        }
    );
    assert_eq!(machine.cpu.time, at);
}

#[test]
fn cartridge_integer_faults_delay_handler_issue_for_five_clocks() {
    // The pinned JustFire cases report six clocks including the harness's
    // leading Count sample. The faulting instruction does not retire here.
    for (word, exit, code, vector, delayed) in TIMED {
        let words = if delayed {
            [0x1000_0002, word]
        } else {
            [word, 0]
        }; // beq zero, zero, ENTRY+12
        let mut machine = cartridge(&words);
        let fault_tick = START + u64::from(delayed);
        if delayed {
            run_to(&mut machine, Machine::run, fault_tick, 1);
            assert_eq!(machine.cpu.pc, VirtualAddress(ENTRY.0 + 4));
            assert_eq!(
                machine.cpu.delay_slot,
                Some(DelaySlot {
                    branch_pc: ENTRY,
                    resume_pc: VirtualAddress(ENTRY.0 + 12)
                })
            );
        }
        check_delivery(&mut machine, exit, code, vector, ENTRY, delayed);
        assert_eq!(machine.cpu_stall.unwrap().pending, 5);
        run_to(&mut machine, Machine::run, fault_tick + 2, 0);
        assert_eq!(machine.cpu_stall.unwrap().pending, 3);
        let checkpoint = Snapshot::from_bytes(&machine.snapshot_bytes(), &machine).unwrap();

        let finish = |machine: &mut Machine, run| {
            run_to(machine, run, fault_tick + 5, 0);
            assert_eq!(machine.cpu.pc, vector);
            assert_eq!(machine.cpu.register(8), Some(0));
            run_to(machine, run, fault_tick + 6, 1);
            assert_eq!(machine.cpu.register(8), Some((fault_tick + 5) / 2));
            machine.state_digest()
        };
        let uninterrupted = finish(&mut machine, Machine::run);
        machine.restore_owned(checkpoint);
        assert_eq!(
            finish(&mut machine, |m, r| m.run_integer_ir(r).run),
            uninterrupted
        );
    }
}

#[test]
fn cartridge_software_and_primary_opcode_faults_wait_four_clocks() {
    let cases = [
        (
            0x0000_000c,
            ExecutionExit::SoftwareExceptionDelivered {
                exception: SoftwareException::Syscall,
            },
            8,
        ),
        (
            0x0000_000d,
            ExecutionExit::SoftwareExceptionDelivered {
                exception: SoftwareException::Breakpoint,
            },
            9,
        ),
        (
            0x7000_0000,
            ExecutionExit::ReservedInstructionDelivered { word: 0x7000_0000 },
            10,
        ),
    ];
    for (word, exit, code) in cases {
        let mut machine = cartridge(&[word]);
        check_delivery(&mut machine, exit, code, GENERAL, ENTRY, false);
        assert_eq!(machine.cpu_stall.unwrap().pending, 4);
        run_to(&mut machine, Machine::run, START + 4, 0);
        assert_eq!(machine.cpu.pc, GENERAL);
        run_to(&mut machine, Machine::run, START + 5, 1);
        assert_eq!(machine.cpu.register(8), Some((START + 4) / 2));
    }
}

#[test]
fn cartridge_instruction_fetch_faults_leave_entry_untimed() {
    let controls = [
        (
            0,
            VirtualAddress(ENTRY.0 + 2),
            ExecutionExit::AddressErrorDelivered {
                address: VirtualAddress(ENTRY.0 + 2),
                access: Access::Fetch,
            },
            4,
            GENERAL,
        ),
        (
            0,
            ZERO,
            ExecutionExit::TlbFaultDelivered {
                address: ZERO,
                access: Access::Fetch,
                fault: TlbFault::Miss,
            },
            2,
            REFILL,
        ),
    ];
    for (word, pc, exit, code, vector) in controls {
        let mut machine = cartridge(&[word]);
        machine.cpu.pc = pc;
        check_delivery(&mut machine, exit, code, vector, pc, false);
        assert_eq!(machine.cpu_stall.unwrap().pending, 0);
        run_to(&mut machine, Machine::run, START + 1, 1);
        assert_eq!(machine.cpu.register(8), Some(START / 2));
    }
}

#[test]
fn cartridge_modification_and_invalid_faults_leave_entry_untimed() {
    // No probe times these.
    for (even, fault, code) in [
        ((2 << 6) | 0x1a, TlbFault::Modification, 1), // valid, not writable
        ((2 << 6) | 0x1c, TlbFault::Invalid, 3),
    ] {
        let mut machine = cartridge(&[0xac03_0000]); // sw v1, 0(zero)
        let tlb = &mut machine.cop0.as_mut().unwrap().tlb;
        for (register, value) in [(0, 0), (10, 0), (2, even), (3, 0x1e)] {
            assert!(tlb.write_word(register, value));
        }
        assert!(tlb.execute(crate::tlb::TlbOperation::WriteIndexed));
        let exit = ExecutionExit::TlbFaultDelivered {
            address: ZERO,
            access: Access::Store,
            fault,
        };
        check_delivery(&mut machine, exit, code, GENERAL, ENTRY, false);
        assert_eq!(machine.cpu_stall.unwrap().pending, 0);
    }
}

#[test]
fn cartridge_ctc1_fault_reports_the_resident_move_without_executing_it() {
    const CTC1: u32 = 0x44c2_f800; // ctc1 v0, FCSR
    const OVERFLOW: u32 = 0x4200; // cause and enable
    for (next, status, cause) in [
        (0x4403_0000, 0x2400_0000, 0x1000_003c), // mfc1 v1, f0
        (0x4803_0000, 0x6400_0000, 0x2000_003c), // mfc2 v1, $0
        (0x4803_0000, 0x2400_0000, 0x3c),        // CU2 disabled
        (0, 0x2400_0000, 0x3c),                  // nop
    ] {
        let mut machine = cartridge(&[CTC1, next]);
        machine.cpu.gpr[2] = u64::from(OVERFLOW);
        let cop0 = machine.cop0.as_mut().unwrap();
        cop0.status = status;
        cop0.set_coprocessor_error(3);
        let checkpoint = Snapshot::from_bytes(&machine.snapshot_bytes(), &machine).unwrap();
        let check = |machine: &Machine, report| {
            assert_eq!(
                report,
                RunReport {
                    exit: ExecutionExit::FloatingPointExceptionDelivered,
                    retired: 0
                }
            );
            assert_eq!(machine.cpu.pc, GENERAL);
            assert_eq!(machine.cpu.register(3), Some(42));
            assert_eq!(machine.cop1.fcsr(), OVERFLOW);
            let cop0 = machine.cop0.as_ref().unwrap();
            assert_eq!(cop0.epc, ENTRY);
            assert_eq!(cop0.status, status | 2);
            assert_eq!(cop0.cause, cause);
            machine.state_digest()
        };
        let report = machine.run(request(None));
        let reference = check(&machine, report);
        machine.restore_owned(checkpoint);
        let report = machine.run_integer_ir(request(None));
        assert_eq!(check(&machine, report.run), reference);
    }
}

#[test]
fn cartridge_ctc1_fault_does_not_fetch_a_cold_successor() {
    let mut words = [0; 8];
    words[7] = 0x44c2_f800; // ctc1 v0, FCSR
    let mut machine = cartridge(&words);
    machine.cpu.pc = VirtualAddress(ENTRY.0 + 28);
    machine.cpu.gpr[2] = 0x4200;
    let next = VirtualAddress(ENTRY.0 + 32);
    machine.ram[0x420..0x424].copy_from_slice(&0x4403_0000_u32.to_be_bytes()); // mfc1 v1, f0
    assert_eq!(machine.cached_kernel_instruction(next), None);
    check_delivery(
        &mut machine,
        ExecutionExit::FloatingPointExceptionDelivered,
        15,
        GENERAL,
        VirtualAddress(ENTRY.0 + 28),
        false,
    );
    assert_eq!(machine.cached_kernel_instruction(next), None);
}

#[test]
fn direct_integer_faults_keep_the_handler_on_the_next_tick() {
    for (word, exit, code, vector, _) in TIMED {
        let mut machine =
            Machine::load_kernel_test_program(PhysicalAddress(0x400), ENTRY, &word.to_be_bytes())
                .unwrap();
        seed(&mut machine);
        warm_line(&mut machine, vector, &[READ_COUNT]);
        check_delivery(&mut machine, exit, code, vector, ENTRY, false);
        run_to(&mut machine, Machine::run, START + 1, 1);
        assert_eq!(machine.cpu.register(8), Some(START / 2));
    }
}

#[test]
fn cartridge_exception_return_redirects_before_the_target_can_issue() {
    // Warm BREAK round trip, with the same instruction costs as the
    // nemu64-test fast vector. No call or return harness overhead here.
    let mut machine = cartridge(&[0x0000_000d, READ_COUNT]);
    warm_line(
        &mut machine,
        GENERAL,
        &[
            0x401b_4800, // mfc0 k1, Count
            0x1060_0006, // beq v1, zero, unused (not taken)
            0x401a_7000, // mfc0 k0, EPC
            0x235a_0004, // addi k0, k0, 4
            0x409a_7000, // mtc0 k0, EPC
            0,
            0,
            Cop0::ERET,
        ],
    );
    check_delivery(
        &mut machine,
        ExecutionExit::SoftwareExceptionDelivered {
            exception: SoftwareException::Breakpoint,
        },
        9,
        GENERAL,
        ENTRY,
        false,
    );
    let at = GuestTime::from_ticks(START + 14);
    assert_eq!(
        machine.run(RunRequest {
            instruction_budget: 9,
            ..request(Some(at))
        }),
        RunReport {
            exit: ExecutionExit::EventDue { at },
            retired: 8
        }
    );
    assert_eq!(machine.cpu.register(27), Some((START + 4) / 2));
    assert_eq!(machine.cpu.pc, VirtualAddress(ENTRY.0 + 4));
    assert_eq!(machine.cpu.delay_slot, None);
    assert_eq!(machine.cop0.as_ref().unwrap().status, 0x2400_0000);
    assert_eq!(machine.cpu_stall.unwrap().pending, 1);
    let checkpoint = Snapshot::from_bytes(&machine.snapshot_bytes(), &machine).unwrap();
    let finish = |machine: &mut Machine, run| {
        run_to(machine, run, START + 15, 0);
        assert_eq!(machine.cpu.register(8), Some(0));
        run_to(machine, run, START + 16, 1);
        assert_eq!(machine.cpu.register(8), Some((START + 15) / 2));
        machine.state_digest()
    };
    let uninterrupted = finish(&mut machine, Machine::run);
    machine.restore_owned(checkpoint);
    assert_eq!(
        finish(&mut machine, |m, r| m.run_integer_ir(r).run),
        uninterrupted
    );
}
