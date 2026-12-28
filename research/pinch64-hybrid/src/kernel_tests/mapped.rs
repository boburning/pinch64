// SPDX-License-Identifier: GPL-3.0-or-later

//! Authored 4 KiB pairs. As in cop0_tlb_exceptions, NEC §6.3 and §6.4
//! and nemu64-test 9a8b9f7d (tlb/exceptions.rs) distinguish a first miss
//! from an invalid half and a modification in a branch delay slot.

use super::*;
use pinch64_hybrid_machine::{Access, RunReport, TlbFault};

const BASE: u64 = 0x0020_0000;
const GENERAL: u64 = 0xffff_ffff_8000_0180;
const REFILL: u64 = 0xffff_ffff_8000_0000;

// Stage 0x00200000, ASID 1. Uncached, valid, dirty, nonglobal.
// The even half maps 0x1000 and the odd half maps 0x2000.
const STAGE: &[u32] = &[
    0x3c04_0020, // lui a0, 0x20
    0x3488_0001, // ori t0, a0, 1
    0x4088_5000, // mtc0 t0, EntryHi
    0x2408_0056,
    0x4088_1000, // mtc0 t0, EntryLo0
    0x2408_0096,
    0x4088_1800, // mtc0 t0, EntryLo1
];
const TLBWI: u32 = 0x4200_0002;

fn put(program: &mut Vec<u32>, physical: usize, words: &[u32]) {
    let index = (physical - 0x400) / 4;
    assert!(index >= program.len());
    program.resize(index, 0);
    program.extend(words);
}

fn fault(
    k: &mut Kernel,
    control: &mut exact::Machine,
    address: u64,
    access: Access,
    fault: TlbFault,
) {
    assert_eq!(
        k.turn(1),
        Some(Turn::Reference(RunReport {
            exit: ExecutionExit::TlbFaultDelivered {
                address: VirtualAddress(address),
                access,
                fault,
            },
            retired: 0,
        }))
    );
    let step = control.run(exact::RunRequest {
        instruction_budget: 1,
        stop_at: None,
        event_at: None,
    });
    assert_eq!(step.retired, 0);
    assert!(matches!(
        step.exit,
        exact::ExecutionExit::TlbFaultDelivered { .. }
    ));
    registers(k, control);
    assert_eq!(
        k.exception_registers().epc.0,
        control.exception_registers().unwrap().epc.0
    );
    assert_eq!(k.debug_registers().bad_vaddr, Some(VirtualAddress(address)));
    assert!(k.observe_cpu().delay_slot.is_none());
}

#[test]
fn remapping_data_preserves_reads_and_protects_the_store_in_a_slot() {
    // Clear D, once on the same page and once while changing the PFN.
    for (lo, value, fills) in [(0x92, 42, 0), (0xd2, 71, 1)] {
        let mut words = STAGE.to_vec();
        words.push(TLBWI);
        let prefix = words.len() as u64;
        words.extend([0x0080_0008, 0x2409_0000 | lo]); // jr a0; set t1
        put(
            &mut words,
            0x1000,
            &[
                0x8c82_1024, // lw v0, 0x1024(a0)
                0x2443_0001, // addiu v1, v0, 1
                0xac83_1024, // sw v1, 0x1024(a0)
                0x4089_1800, // mtc0 t1, EntryLo1
                TLBWI,
                0x8c85_1024, // lw a1, 0x1024(a0)
                0x1000_0002, // b +2
                0xac82_1024, // sw v0, 0x1024(a0) must fault
            ],
        );
        put(&mut words, 0x2024, &[41]);
        put(&mut words, 0x3024, &[71]);
        let (m, mut control) = load(&words, prefix);
        let mut k = Kernel::take_over(m).unwrap();
        // A single burst crosses from direct to mapped code. Two code
        // fills, one data fill, a load-use wait and five retirements.
        let first = burst(&mut k, 256);
        assert_eq!(
            (first.report.exit, first.report.retired, first.ticks),
            (Exit::Step, 5, 138)
        );
        assert_eq!(k.observe_cpu().pc.0, BASE + 12);
        assert_eq!(k.observe_word(PhysicalAddress(0x2024)), Some(42));
        stepped(&mut k);
        stepped(&mut k);
        let second = burst(&mut k, 128);
        assert_eq!((second.report.exit, second.report.retired), (Exit::Step, 2));
        assert_eq!((second.report.fills, second.report.data_fills), (0, fills));
        assert_eq!(k.observe_cpu().register(5), Some(value));
        advance(&mut control, 9);
        registers(&k, &control);
        fault(
            &mut k,
            &mut control,
            BASE + 0x1024,
            Access::Store,
            TlbFault::Modification,
        );
        let regs = k.exception_registers();
        assert_eq!((regs.epc.0, regs.cause), (BASE + 24, 0x8000_0004));
        assert_eq!(k.observe_cpu().pc.0, GENERAL);
        for (address, expected) in [(0x2024, 42), (0x3024, 71)] {
            assert_eq!(k.observe_word(PhysicalAddress(address)), Some(expected));
            assert_eq!(
                control.observe_word(exact::PhysicalAddress(address)),
                Some(expected)
            );
        }
    }
}

#[test]
fn entryhi_and_tlbr_switch_the_live_instruction_page() {
    let mut words = STAGE.to_vec();
    words[0] = 0x3c04_c020; // sign-extended KSSEG
    words.extend([
        TLBWI,
        0x2408_0001,
        0x4088_0000, // Index = 1
        0x3488_0002,
        0x4088_5000, // EntryHi with ASID 2
        0x2408_00d6,
        0x4088_1000, // EntryLo0 maps 0x3000 instead of 0x1000
        TLBWI,
        0x0080_0008, // jr a0
        0x3489_0001, // prepare EntryHi with ASID 1
    ]);
    let prefix = words.len() as u64;
    put(
        &mut words,
        0x1008,
        &[
            0x2403_0016, // v1 = 22
            0x4201_0001, // tlbr with an ignored operand bit restores ASID 2
            0x2405_0063, // stale page would set a1 = 99
        ],
    );
    put(
        &mut words,
        0x3000,
        &[
            0x2402_000b, // v0 = 11
            0x4089_5000, // mtc0 t1, EntryHi
            0x2403_0063, // stale page would set v1 = 99
            0,
            0x2405_0021, // a1 = 33
        ],
    );
    let (m, mut control) = load(&words, prefix);
    let mut k = Kernel::take_over(m).unwrap();
    for (reg, value) in [(2, 11), (3, 22), (5, 33)] {
        if reg != 2 {
            stepped(&mut k);
            advance(&mut control, 1);
        }
        let run = burst(&mut k, 1);
        assert_eq!(
            (run.report.retired, run.report.fills, run.ticks),
            (1, 1, 45)
        );
        assert_eq!(k.observe_cpu().register(reg), Some(value));
        advance(&mut control, 1);
        registers(&k, &control);
    }
}

#[test]
fn a_refill_handler_can_replace_a_cached_refusal() {
    let mut words = STAGE.to_vec();
    words.extend([
        0x3c08_8000, // t0 = refill vector
        0x3c09_4200,
        0x3529_0006,
        0xad09_0000, // TLBWR
        0x2529_0012,
        0xad09_0004, // ERET
    ]);
    let prefix = words.len() as u64;
    words.push(0x8c82_000c); // lw v0, 12(a0)
    put(&mut words, 0x100c, &[0x1234_5678]);
    let (m, mut control) = load(&words, prefix);
    let mut k = Kernel::take_over(m).unwrap();
    fault(
        &mut k,
        &mut control,
        BASE + 12,
        Access::Load,
        TlbFault::Miss,
    );
    assert_eq!(k.observe_cpu().pc.0, REFILL);
    let regs = k.exception_registers();
    assert_eq!((regs.epc.0, regs.cause), (ENTRY + 4 * prefix, 8));
    stepped(&mut k);
    stepped(&mut k);
    assert_eq!(k.observe_cpu().pc, regs.epc);
    let retry = burst(&mut k, 1);
    assert_eq!((retry.report.retired, retry.report.data_fills), (1, 1));
    assert_eq!(k.observe_cpu().register(2), Some(0x1234_5678));
    advance(&mut control, 3);
    registers(&k, &control);
}

#[test]
fn an_invalid_or_uninstalled_page_cannot_start_a_handoff() {
    for entry_lo in [0x54, 0x116] {
        // invalid, then physical 0x4000
        let mut words = STAGE.to_vec();
        words.extend([0x2408_0000 | entry_lo, 0x4088_1000, TLBWI, 0x0080_0008, 0]);
        let (m, _) = load(&words, words.len() as u64);
        assert_eq!(m.observe_cpu().pc.0, BASE);
        let before = m.state_digest();
        let m = Kernel::take_over(m)
            .err()
            .expect("no installed instruction");
        assert_eq!(m.state_digest(), before);
    }
}

fn uninstalled_target() -> Vec<u32> {
    let mut words = STAGE.to_vec();
    words[3] = 0x2408_0116; // even half valid but at physical 0x4000
    words.push(TLBWI);
    words
}

#[test]
fn alignment_precedes_the_physical_range_check_after_a_jump() {
    let mut words = uninstalled_target();
    words.extend([0x3488_0001, 0x0100_f809, 0x2402_0007]); // jalr to BASE + 1
    let (m, mut control) = load(&words, 8);
    let mut k = Kernel::take_over(m).unwrap();
    assert_eq!(burst(&mut k, 100).report.retired, 3);
    let target = BASE + 1;
    assert_eq!(k.observe_cpu().pc.0, target);
    assert_eq!(k.observe_cpu().register(31), Some(ENTRY + 44));
    assert_eq!(k.observe_cpu().register(2), Some(7));
    advance(&mut control, 3);
    registers(&k, &control);
    let ordinary = control.run(exact::RunRequest {
        instruction_budget: 1,
        stop_at: None,
        event_at: None,
    });
    assert_eq!(
        ordinary,
        exact::RunReport {
            exit: exact::ExecutionExit::AddressErrorDelivered {
                address: exact::VirtualAddress(target),
                access: exact::Access::Fetch,
            },
            retired: 0,
        }
    );
    assert_eq!(
        k.turn(1),
        Some(Turn::Reference(RunReport {
            exit: ExecutionExit::AddressErrorDelivered {
                address: VirtualAddress(target),
                access: Access::Fetch,
            },
            retired: 0,
        }))
    );
    registers(&k, &control);
    let regs = k.exception_registers();
    assert_eq!((regs.epc.0, regs.cause), (target, 0x10));
    assert_eq!(k.debug_registers().bad_vaddr, Some(VirtualAddress(target)));
}

#[test]
fn a_ready_interrupt_precedes_a_fetch_outside_installed_ram() {
    // Without a pending event an aligned out-of-range fetch still stops.
    let mut plain = uninstalled_target();
    plain.extend([0x0080_f809, 0x2402_0007]);
    let (m, _) = load(&plain, 8);
    let mut k = Kernel::take_over(m).unwrap();
    assert_eq!(burst(&mut k, 100).report.retired, 2);
    let stopped = k.observe_cpu();
    assert_eq!(stopped.pc.0, BASE);
    assert_eq!(k.turn(1), None);
    assert_eq!(k.observe_cpu(), stopped);

    let mut words = uninstalled_target();
    words.extend([
        0x2401_001d,
        0x4081_5800, // Compare 29 at tick 58
        0x3401_8001,
        0x4081_6000, // enable IP7 and IE
        0x0080_f809, // jalr ra, a0
        0x2402_0007,
    ]);
    let (m, _) = load(&words, 12);
    let mut k = Kernel::take_over(m).unwrap();
    let run = burst(&mut k, 100);
    assert_eq!((run.report.retired, run.ticks), (2, 46));
    assert_eq!(k.observe_cpu().time.ticks(), 58);
    assert_eq!(k.observe_cpu().pc.0, BASE);
    assert_eq!(k.observe_cpu().register(2), Some(7));
    assert_eq!(
        k.turn(1),
        Some(Turn::Reference(RunReport {
            exit: ExecutionExit::InterruptDelivered,
            retired: 0,
        }))
    );
    let regs = k.exception_registers();
    assert_eq!((regs.epc.0, regs.cause), (BASE, 0x8000));
    assert_eq!(k.debug_registers().bad_vaddr, Some(VirtualAddress(0)));
}

#[test]
fn an_invalid_slot_fetch_keeps_the_branch_link_and_faults_at_the_general_vector() {
    let mut words = STAGE.to_vec();
    words.extend([
        0x2408_0052,
        0x4088_1000, // read-only code in the even half
        0x4080_1800, // invalidate the odd half
        TLBWI,
        0x3488_0ffc,
        0x0100_0008, // jr t0
        0,
    ]);
    let prefix = words.len() as u64;
    put(&mut words, 0x1ffc, &[0x0c08_0000]); // jal 0x00200000 at the page end
    let (m, mut control) = load(&words, prefix);
    let mut k = Kernel::take_over(m).unwrap();
    let branch = burst(&mut k, 1);
    assert_eq!((branch.report.retired, branch.report.exit), (1, Exit::Step));
    assert_eq!(k.observe_cpu().register(31), Some(BASE + 0x1004));
    advance(&mut control, 1);
    registers(&k, &control);
    fault(
        &mut k,
        &mut control,
        BASE + 0x1000,
        Access::Fetch,
        TlbFault::Invalid,
    );
    assert_eq!(k.observe_cpu().pc.0, GENERAL);
    let regs = k.exception_registers();
    assert_eq!((regs.epc.0, regs.cause), (BASE + 0xffc, 0x8000_0008));
}
