// SPDX-License-Identifier: GPL-3.0-or-later

//! One live machine crosses the handoff. An ordinary core built in the
//! workspace separately runs the same authored words as a control.

use pinch64_core as exact;
use pinch64_hybrid::{Exit, timing::CpuRun};
use pinch64_hybrid_machine::{
    ExecutionExit, Kernel, Machine, PhysicalAddress, RunRequest, Turn, VirtualAddress,
};

mod mapped;

const ENTRY: u64 = 0xffff_ffff_8000_0400;
const CACHED_STORE: &[u32] = &[
    0x4008_8000,
    0x3908_0001,
    0x4088_8000,
    0,
    0, // Config.K0 = 3
    0x3c09_8000,
    0x240a_2468,
    0xad2a_2000, // cached store at 0x2000
];

fn load(words: &[u32], prefix: u64) -> (Machine, exact::Machine) {
    let bytes = words
        .iter()
        .copied()
        .flat_map(u32::to_be_bytes)
        .collect::<Vec<_>>();
    let mut m =
        Machine::load_kernel_test_program(PhysicalAddress(0x400), VirtualAddress(ENTRY), &bytes)
            .unwrap();
    let mut control = exact::Machine::load_kernel_test_program(
        exact::PhysicalAddress(0x400),
        exact::VirtualAddress(ENTRY),
        &bytes,
    )
    .unwrap();
    let run = m.run(RunRequest {
        stop_at: None,
        event_at: None,
        instruction_budget: prefix,
    });
    assert_eq!(
        (run.retired, run.exit),
        (prefix, ExecutionExit::BudgetExhausted)
    );
    advance(&mut control, prefix);
    assert_eq!(m.state_digest(), control.state_digest());
    (m, control)
}

fn advance(machine: &mut exact::Machine, count: u64) {
    let r = machine.run(exact::RunRequest {
        stop_at: None,
        event_at: None,
        instruction_budget: count,
    });
    assert_eq!(
        (r.retired, r.exit),
        (count, exact::ExecutionExit::BudgetExhausted)
    );
}

fn registers(kernel: &Kernel, control: &exact::Machine) {
    let a = kernel.observe_cpu();
    let b = control.observe_cpu();
    assert_eq!(a.registers(), b.registers());
    assert_eq!(a.pc.0, b.pc.0);
    assert_eq!(
        a.delay_slot.map(|s| (s.branch_pc.0, s.resume_pc.0)),
        b.delay_slot.map(|s| (s.branch_pc.0, s.resume_pc.0))
    );
    let a = kernel.debug_registers();
    let b = control.debug_registers();
    assert_eq!(
        (a.hi, a.lo, a.cause, a.status),
        (b.hi, b.lo, b.cause, b.status)
    );
}

fn burst(kernel: &mut Kernel, request: u32) -> CpuRun {
    let result = kernel.turn(request);
    let Some(Turn::Burst(run)) = result else {
        panic!("{result:?}")
    };
    run
}

fn stepped(kernel: &mut Kernel) {
    let result = kernel.turn(16);
    let Some(Turn::Reference(run)) = result else {
        panic!("{result:?}")
    };
    assert_eq!((run.exit, run.retired), (ExecutionExit::BudgetExhausted, 1));
}

#[test]
fn cached_store_reaches_the_burst_and_random_sees_the_branch_once() {
    let words = &[
        CACHED_STORE,
        &[
            0x8d22_2000,
            0x2442_0001,
            0xad22_2000, // load, increment and store
            0x0c00_0110, // JAL 0x80000440
            0x4003_0800, // MFC0 v1,Random in the slot
            0x0000_000d,
            0,
            0,
            0x27e4_0000,
            0x8d25_2000, // copy link to a0 and load a1
        ],
    ]
    .concat();
    let (m, mut control) = load(words, 8);
    let data = PhysicalAddress(0x2000);
    assert_eq!(m.observe_word(data), Some(0));
    let mut k = Kernel::take_over(m).unwrap();
    assert_eq!(k.observe_word(data), Some(0x2468));
    let (second, _) = load(words, 8);
    let mut split = Kernel::take_over(second).unwrap();
    let short = burst(&mut split, 12);
    assert_eq!(
        (short.report.exit, short.report.retired, short.ticks),
        (Exit::Quantum, 1, 90)
    );
    assert_eq!(split.observe_cpu().register(2), Some(0x2468));
    let first = burst(&mut k, 128);
    assert_eq!(
        (first.report.exit, first.report.retired, first.ticks),
        (Exit::Step, 4, 93)
    );
    assert_eq!(k.observe_cpu().time.ticks(), 101);
    assert_eq!(k.observe_word(data), Some(0x2469));
    assert_eq!(split.observe_word(data), Some(0x2468));
    let tail = burst(&mut split, 12);
    assert_eq!(
        (tail.report.exit, tail.report.retired, tail.ticks),
        (Exit::Step, 3, 3)
    );
    assert_eq!(k.observe_cpu(), split.observe_cpu());
    assert_eq!(k.observe_word(data), split.observe_word(data));
    let slot = k.observe_cpu().delay_slot.unwrap();
    assert_eq!(
        (slot.branch_pc.0, slot.resume_pc.0),
        (ENTRY + 44, ENTRY + 64)
    );
    advance(&mut control, 4);
    registers(&k, &control);
    let before = k.observe_cpu();
    assert_eq!(k.turn(0), None);
    assert_eq!(k.observe_cpu(), before);

    stepped(&mut k);
    assert_eq!(k.observe_cpu().register(3), Some(31 - 12));
    assert_eq!(k.observe_cpu().time.ticks(), 102);
    assert_eq!(k.observe_cpu().pc.0, ENTRY + 64);
    advance(&mut control, 1);
    registers(&k, &control);

    let after = burst(&mut k, 46);
    assert_eq!((after.report.retired, after.ticks), (2, 46));
    assert_eq!(k.observe_cpu().register(4), Some(ENTRY + 52));
    assert_eq!(k.observe_cpu().register(5), Some(0x2469));
    assert_eq!(k.observe_word(data), Some(0x2469));
    advance(&mut control, 2);
    registers(&k, &control);
}

#[test]
fn refused_syscall_in_a_slot_delivers_the_branch_epc() {
    let (m, mut control) = load(&[0x0c00_0110, 0x0000_000c], 0);
    let mut k = Kernel::take_over(m).unwrap();
    let b = burst(&mut k, 1);
    assert_eq!(
        (b.report.exit, b.report.retired, b.ticks),
        (Exit::Step, 1, 45)
    );
    let Some(Turn::Reference(r)) = k.turn(1) else {
        panic!()
    };
    assert!(matches!(
        r.exit,
        ExecutionExit::SoftwareExceptionDelivered { .. }
    ));
    assert_eq!(r.retired, 0);
    let regs = k.exception_registers();
    assert_eq!(regs.epc.0, ENTRY);
    assert_eq!(regs.cause & 0x8000_007c, 0x8000_0020);
    assert_eq!(k.observe_cpu().register(31), Some(ENTRY + 8));
    assert_eq!(k.observe_cpu().pc.0, 0xffff_ffff_8000_0180);
    let ordinary = control.run(exact::RunRequest {
        instruction_budget: 2,
        stop_at: None,
        event_at: None,
    });
    assert_eq!(ordinary.retired, 1);
    assert!(matches!(
        ordinary.exit,
        exact::ExecutionExit::SoftwareExceptionDelivered { .. }
    ));
    registers(&k, &control);
}

#[test]
fn a_cold_fetch_crosses_compare_but_only_one_word_retires() {
    let (m, _) = load(&[0x2401_000a, 0x4081_5800, 0, 0x4003_0800], 2);
    let mut k = Kernel::take_over(m).unwrap();
    assert_eq!(k.debug_registers().cause.unwrap() & 0x8000, 0);
    let first = burst(&mut k, 42);
    assert_eq!((first.report.retired, first.ticks), (1, 45));
    assert_eq!(k.debug_registers().cause.unwrap() & 0x8000, 0x8000);
    stepped(&mut k);
    assert_eq!(k.observe_cpu().register(3), Some(28));
}

#[test]
fn a_ready_timer_interrupt_precedes_the_next_burst() {
    let (m, _) = load(
        &[
            0x2401_000a,
            0x4081_5800, // Compare at tick 20
            0x3401_8001,
            0x4081_6000, // enable IP7 and IE
            0x2402_0001,
            0x2402_0002,
        ],
        4,
    );
    let mut k = Kernel::take_over(m).unwrap();
    assert_eq!(burst(&mut k, u32::MAX).report.retired, 1);
    assert_eq!(k.observe_cpu().time.ticks(), 49);
    let Some(Turn::Reference(step)) = k.turn(1) else {
        panic!()
    };
    assert_eq!(
        (step.exit, step.retired),
        (ExecutionExit::InterruptDelivered, 0)
    );
    assert_eq!(k.observe_cpu().register(2), Some(1));
    assert_eq!(k.exception_registers().epc.0, ENTRY + 20);
}

fn halfway_sum(mode: u32) -> (Machine, exact::Machine) {
    load(
        &[
            0x3c08_2400,
            0x4088_6000, // CU1 and FR
            0x3c09_3f80,
            0x4489_1000, // f2 = 1
            0x3c0a_3380,
            0x448a_2000, // f4 = 2^-24
            0x240b_0000 | mode,
            0x44cb_f800, // CTC1 t3,FCSR
            0x4604_1180, // ADD.S f6,f2,f4
            0x400c_7800, // MFC0 t4,PRId
            0x4404_3000,
            0x4445_f800, // MFC1 a0,f6 and CFC1 a1,FCSR
            0x44c0_f800, // CTC1 zero,FCSR
            0x4446_f800, // CFC1 a2,FCSR
        ],
        8,
    )
}

#[test]
fn enabled_inexact_is_delivered_by_the_reference() {
    let (m, mut control) = halfway_sum(0x80);
    let mut k = Kernel::take_over(m).unwrap();
    let Some(Turn::Reference(step)) = k.turn(1) else {
        panic!()
    };
    assert_eq!(
        (step.exit, step.retired),
        (ExecutionExit::FloatingPointExceptionDelivered, 0)
    );
    let other = control.run(exact::RunRequest {
        instruction_budget: 1,
        stop_at: None,
        event_at: None,
    });
    assert_eq!(
        other.exit,
        exact::ExecutionExit::FloatingPointExceptionDelivered
    );
    registers(&k, &control);
    assert_eq!(k.exception_registers().fcsr, 0x1080);
    assert_eq!(k.exception_registers().epc.0, ENTRY + 32);
}

#[test]
fn disabled_inexact_has_the_same_effect_on_either_side() {
    for rm in [0, 1] {
        // nearest even (burst) or toward zero (reference)
        for sticky in [0, 4] {
            // 1 + 2^-24 is halfway between 1 and the next binary32 number.
            // Both modes round to 1. Only the exact control records Inexact.
            let mode = rm | sticky;
            let (m, mut control) = halfway_sum(mode);
            let mut k = Kernel::take_over(m).unwrap();
            if rm == 0 {
                let add = burst(&mut k, 100);
                assert_eq!(
                    (add.report.exit, add.report.retired, add.report.stalls),
                    (Exit::Step, 1, 2)
                );
            } else {
                stepped(&mut k);
            }
            advance(&mut control, 1);
            assert_eq!(control.exception_registers().unwrap().fcsr, 0x1004 | rm);
            assert_eq!(k.exception_registers().fcsr, mode);
            registers(&k, &control);
            stepped(&mut k);
            // Only the interpreted ADD.S brought this line into the
            // interpreter's timing cache. The reference uses its own fetch.
            let cost = if rm == 0 { 2 } else { 2 + 44 };
            let moves = burst(&mut k, cost);
            assert_eq!((moves.report.retired, moves.ticks), (2, u64::from(cost)));
            // A drop is observable only when the reference calculated it.
            assert_eq!(moves.report.inexact_reads, u64::from(rm != 0));
            assert_eq!(k.observe_cpu().register(4), Some(0x3f80_0000));
            assert_eq!(k.observe_cpu().register(5), Some(u64::from(mode)));
            advance(&mut control, 3);
            assert_eq!(
                k.observe_cpu().register(4),
                control.observe_cpu().register(4)
            );
            assert_eq!(
                control.observe_cpu().register(5),
                Some(u64::from(0x1004 | rm))
            );
            stepped(&mut k);
            assert_eq!(burst(&mut k, 1).report.inexact_reads, 0);
            assert_eq!(k.observe_cpu().register(6), Some(0));
        }
    }
}

#[test]
fn taking_over_an_unfinished_branch_leaves_the_machine_unchanged() {
    let (m, mut control) = load(&[0x0c00_0110, 0x27e2_0000], 1);
    let before = m.state_digest();
    let mut m = Kernel::take_over(m).err().expect("slot is live");
    assert_eq!(m.state_digest(), before);
    assert_eq!(
        m.run(RunRequest {
            instruction_budget: 1,
            stop_at: None,
            event_at: None
        })
        .retired,
        1
    );
    advance(&mut control, 1);
    assert_eq!(m.state_digest(), control.state_digest());
    assert_eq!(m.observe_cpu().register(2), Some(ENTRY + 8));
}

#[test]
fn a_cartridge_never_enters_the_direct_kernel_profile() {
    use pinch64_hybrid_machine::CartridgeImage;
    let image =
        include_bytes!("../../../crates/pinch64-core/tests/fixtures/libdragon-ipl3-compat.z64")
            .to_vec();
    let cart = CartridgeImage::from_bytes(image).unwrap();
    let m = Machine::start_cartridge_ipl3(cart).unwrap();
    let before = m.state_digest();
    let m = Kernel::take_over(m).err().expect("cartridge has devices");
    assert_eq!(before, m.state_digest());
    assert_eq!(m.observe_cpu().pc.0, 0xffff_ffff_a400_0040);
}

#[test]
fn a_late_uninstalled_tag_refuses_before_any_writeback() {
    let words = [
        CACHED_STORE,
        &[
            0x240b_04c0, // valid TagLo, page 4 just beyond installed RAM
            0x408b_e000, // MTC0 t3,TagLo
            0xbd29_2010, // CACHE Index Store Tag D at a later index
        ],
    ]
    .concat();
    let (m, _) = load(&words, 11);
    let before = m.state_digest();
    let m = Kernel::take_over(m).err().expect("invalid tag");
    assert_eq!(m.state_digest(), before);
    assert_eq!(m.observe_word(PhysicalAddress(0x2000)), Some(0));
}

#[test]
fn a_reference_store_is_published_before_the_next_observation() {
    let words = [
        CACHED_STORE,
        &[
            0xc122_2000, // LL v0,0x2000(t1)
            0x2442_0001, // ADDIU v0,v0,1
            0xe122_2000, // SC v0,0x2000(t1)
            0x8d23_2000, // LW v1,0x2000(t1)
        ],
    ]
    .concat();
    let (m, mut control) = load(&words, 8);
    let mut k = Kernel::take_over(m).unwrap();
    // The LL stays on the reference path. While LLBit is set, so do
    // subsequent words, including the linked store.
    for _ in 0..3 {
        stepped(&mut k);
        advance(&mut control, 1);
        registers(&k, &control);
    }
    assert_eq!(k.observe_cpu().register(2), Some(1));
    assert_eq!(k.observe_word(PhysicalAddress(0x2000)), Some(0x2469));
    stepped(&mut k);
    advance(&mut control, 1);
    registers(&k, &control);
    assert_eq!(k.observe_cpu().register(3), Some(0x2469));
}

#[test]
fn bootstrap_is_refused_even_after_jump_into_installed_ram() {
    let mut rom = [0; 0x7c0];
    let words: [u32; 4] = [
        0x4080_6000, // clear Status, including ERL
        0x3c08_a000,
        0x0100_0008, // JR t0
        0,
    ];
    for (dst, word) in rom.as_chunks_mut::<4>().0.iter_mut().zip(words) {
        *dst = word.to_be_bytes();
    }
    let mut m = Machine::load_bootstrap_test_program(&rom).unwrap();
    let report = m.run(RunRequest {
        instruction_budget: 4,
        stop_at: None,
        event_at: None,
    });
    assert_eq!(report.retired, 4);
    assert_eq!(m.observe_cpu().pc.0, 0xffff_ffff_a000_0000);
    assert_eq!(m.debug_registers().status, Some(0));
    let before = m.state_digest();
    let m = Kernel::take_over(m).err().expect("supplied ROM");
    assert_eq!(before, m.state_digest());
}

#[test]
fn cross_build_restore_cannot_mix_the_two_machines() {
    use pinch64_hybrid_machine::{Snapshot, SnapshotError, snapshot_schema};
    let (m, control) = load(&[0], 0);
    assert_ne!(snapshot_schema(), exact::snapshot_schema());
    let research = m.snapshot_bytes();
    let ordinary = control.snapshot_bytes();
    assert!(Snapshot::from_bytes(&research, &m).is_ok());
    assert!(exact::Snapshot::from_bytes(&ordinary, &control).is_ok());
    assert_eq!(
        Snapshot::from_any_build(&ordinary, &m).err(),
        Some(SnapshotError::Incompatible)
    );
    assert_eq!(
        exact::Snapshot::from_any_build(&research, &control).err(),
        Some(exact::SnapshotError::Incompatible)
    );
}

#[test]
fn hi_lo_and_paired_fpr_words_survive_a_reference_step() {
    let (m, mut control) = load(
        &[
            0x3c08_2000,
            0x4088_6000, // CU1, FR clear
            0x2408_fff9,
            0x2409_0019, // t0 = -7, t1 = 25
            0x0100_0011,
            0x0120_0013, // MTHI t0, MTLO t1
            0x4488_1800,
            0x4489_1000, // MTC1 t0,f3 and t1,f2 share a pair
            0x400a_7800, // MFC0 t2,PRId
            0x0000_1010,
            0x0000_1812, // MFHI v0, MFLO v1
            0x4404_1800,
            0x4405_1000, // MFC1 a0,f3 and a1,f2
        ],
        2,
    );
    let mut k = Kernel::take_over(m).unwrap();
    let first = burst(&mut k, 100);
    assert_eq!((first.report.exit, first.report.retired), (Exit::Step, 6));
    advance(&mut control, 6);
    registers(&k, &control);
    stepped(&mut k);
    let last = burst(&mut k, 48);
    assert_eq!(last.report.retired, 4);
    advance(&mut control, 5);
    registers(&k, &control);
    for (r, value) in [(2, -7_i64), (3, 25), (4, -7), (5, 25)] {
        assert_eq!(k.observe_cpu().register(r), Some(value as u64));
    }
}

#[test]
fn a_misaligned_direct_target_faults_after_the_link_and_slot() {
    for (segment, offset) in [(0x8000, 1), (0xa000, 3)] {
        let target = 0xffff_ffff_0000_0400 | (u64::from(segment) << 16) | u64::from(offset);
        let words = [
            0x3c08_0000 | segment,
            0x3508_0400 | offset,
            0x0100_f809, // JALR ra,t0
            0x2402_0007, // set v0 in its slot
        ];
        // An unaligned entry is still outside the handoff contract.
        let (late, _) = load(&words, 4);
        let before = late.state_digest();
        let late = Kernel::take_over(late).err().expect("unaligned entry");
        assert_eq!(late.state_digest(), before);
        for request in [47, 100] {
            let (m, mut control) = load(&words, 0);
            let mut k = Kernel::take_over(m).unwrap();
            let first = burst(&mut k, request);
            assert_eq!((first.report.retired, first.ticks), (4, 48));
            assert_eq!(k.observe_cpu().pc.0, target);
            assert!(k.observe_cpu().delay_slot.is_none());
            assert_eq!(k.observe_cpu().register(31), Some(ENTRY + 16));
            assert_eq!(k.observe_cpu().register(2), Some(7));
            advance(&mut control, 4);
            registers(&k, &control);
            let fault = control.run(exact::RunRequest {
                instruction_budget: 1,
                stop_at: None,
                event_at: None,
            });
            assert_eq!(
                fault.exit,
                exact::ExecutionExit::AddressErrorDelivered {
                    address: exact::VirtualAddress(target),
                    access: exact::Access::Fetch,
                }
            );
            assert_eq!(fault.retired, 0);
            assert_eq!(
                k.turn(1),
                Some(Turn::Reference(pinch64_hybrid_machine::RunReport {
                    exit: ExecutionExit::AddressErrorDelivered {
                        address: VirtualAddress(target),
                        access: pinch64_hybrid_machine::Access::Fetch,
                    },
                    retired: 0,
                }))
            );
            let regs = k.exception_registers();
            assert_eq!((regs.epc.0, regs.cause), (target, 0x10));
            assert_eq!(k.debug_registers().bad_vaddr, Some(VirtualAddress(target)));
            assert_eq!(k.observe_cpu().time.ticks(), 48);
            registers(&k, &control);
            assert_eq!(burst(&mut k, 1).report.retired, 1);
            advance(&mut control, 1);
            registers(&k, &control);
        }
    }
}

#[test]
fn a_timer_ready_at_the_bad_target_precedes_fetch() {
    // Compare at tick 52. The four-word prelude takes four ticks, then
    // the first line fill plus four words take 48 through the jump slot.
    let (m, _) = load(
        &[
            0x2401_001a,
            0x4081_5800,
            0x3401_8001,
            0x4081_6000,
            0x3c08_8000,
            0x3508_0401,
            0x0100_f809,
            0x2402_0007,
        ],
        4,
    );
    let mut k = Kernel::take_over(m).unwrap();
    let first = burst(&mut k, 100);
    assert_eq!(first.report.retired, 4);
    assert_eq!(k.observe_cpu().time.ticks(), 52);
    assert_eq!(k.observe_cpu().pc.0, ENTRY + 1);
    assert_eq!(k.observe_cpu().register(2), Some(7));
    let Some(Turn::Reference(step)) = k.turn(1) else {
        panic!()
    };
    assert_eq!(
        (step.exit, step.retired),
        (ExecutionExit::InterruptDelivered, 0)
    );
    assert_eq!(k.exception_registers().epc.0, ENTRY + 1);
    assert_eq!(k.exception_registers().cause, 0x8000);
    assert_eq!(k.debug_registers().bad_vaddr, Some(VirtualAddress(0)));
}

#[test]
fn word_and_hilo_boundaries_match_exact_or_explicitly_step() {
    // The VR4300 has measured, non-MIPS32 behavior for mixed-width shifts,
    // MULT's signed 35-bit RT and DIV's full-width divisor. Keep plain
    // architectural expectations alongside the exact-machine comparison.
    #[derive(Debug)]
    enum Expect {
        Register(u64),
        HiLo(u64, u64),
        StepHiLo(u64, u64),
        Overflow,
        Reserved,
        Unsupported,
    }
    use Expect::*;
    const fn special(rs: u32, rt: u32, rd: u32, sa: u32, fun: u32) -> u32 {
        rs << 21 | rt << 16 | rd << 11 | sa << 6 | fun
    }
    fn literal(reg: u32, value: u64) -> [u32; 6] {
        let lui = |half: u64| 0x3c00_0000 | reg << 16 | half as u16 as u32;
        let ori = |half: u64| 0x3400_0000 | reg << 21 | reg << 16 | half as u16 as u32;
        [
            lui(value >> 48),
            ori(value >> 32),
            special(0, reg, reg, 16, 0x38),
            ori(value >> 16),
            special(0, reg, reg, 16, 0x38),
            ori(value),
        ]
    }
    let neg = |x: i64| x as u64;
    // Cases are a table rather than individually repeated machine setups.
    #[rustfmt::skip]
    let cases = [
        ("SRA full source", 0, 0x1_0000_0000, special(0, 9, 2, 1, 3), Register(0xffff_ffff_8000_0000)),
        ("SRL low word", 0, 0x1_0000_0000, special(0, 9, 2, 1, 2), Register(0)),
        ("SRAV full source", 1, 0x1_0000_0000, special(8, 9, 2, 0, 7), Register(0xffff_ffff_8000_0000)),
        ("SRLV low word", 1, 0x1_0000_0000, special(8, 9, 2, 0, 6), Register(0)),
        ("ADDU low word", 0x1234_5678_7fff_ffff, 1, special(8, 9, 2, 0, 0x21), Register(0xffff_ffff_8000_0000)),
        ("SUBU low word", 0x8765_4321_0000_0000, 1, special(8, 9, 2, 0, 0x23), Register(u64::MAX)),
        ("DADDU wrap", u64::MAX, 1, special(8, 9, 2, 0, 0x2d), Register(0)),
        ("DSUBU wrap", 0, 1, special(8, 9, 2, 0, 0x2f), Register(u64::MAX)),
        ("MULT full RS", 0x1_0000_0001, 2, special(8, 9, 0, 0, 0x18), HiLo(2, 2)),
        ("MULT signed 35-bit RT", 2, 0x4_0000_0001, special(8, 9, 0, 0, 0x18), HiLo(neg(-8), 2)),
        ("MULTU low words", 0xdead_beef_ffff_ffff, 2, special(8, 9, 0, 0, 0x19), HiLo(1, neg(-2))),
        ("DIV full divisor", 25, 0x1_0000_0002, special(8, 9, 0, 0, 0x1a), HiLo(25, 0)),
        ("DIV signed", neg(-7), 2, special(8, 9, 0, 0, 0x1a), HiLo(neg(-1), neg(-3))),
        ("DIVU low words", u64::MAX, 2, special(8, 9, 0, 0, 0x1b), HiLo(1, 0x7fff_ffff)),
        ("DMULT signed", neg(-1), 2, special(8, 9, 0, 0, 0x1c), HiLo(neg(-1), neg(-2))),
        ("DMULTU wide", u64::MAX, 2, special(8, 9, 0, 0, 0x1d), HiLo(1, neg(-2))),
        ("DDIV signed", neg(-7), 2, special(8, 9, 0, 0, 0x1e), HiLo(neg(-1), neg(-3))),
        ("DDIVU wide", u64::MAX, 2, special(8, 9, 0, 0, 0x1f), HiLo(1, 0x7fff_ffff_ffff_ffff)),
        ("DIV zero fallback", neg(-7), 0, special(8, 9, 0, 0, 0x1a), StepHiLo(neg(-7), 1)),
        // Pinned Thar0/N64-IntegerMulDiv-Test ba98a31f, as in reference_hi_lo.
        ("DIV measured mismatched signs", 18, 0x0000_0000_ffff_fffe, special(8, 9, 0, 0, 0x1a), StepHiLo(0x5555_5568, 0xffff_ffff_aaaa_aaab)),
        // The exact interpreter intentionally refuses this unresolved boundary.
        ("DIV unresolved mismatched signs", 32, 0xffff_ffe8_0000_0030, special(8, 9, 0, 0, 0x1a), Unsupported),
        ("DIVU low zero fallback", 25, 0x1_0000_0000, special(8, 9, 0, 0, 0x1b), StepHiLo(25, u64::MAX)),
        ("DDIV overflow fallback", 0x8000_0000_0000_0000, u64::MAX, special(8, 9, 0, 0, 0x1e), StepHiLo(0, 0x8000_0000_0000_0000)),
        ("ADD overflow", 0x7fff_ffff, 1, special(8, 9, 2, 0, 0x20), Overflow),
        ("reserved SPECIAL2", 0, 0, 0x7000_0000, Reserved),
    ];
    for (name, a, b, instruction, expect) in cases {
        let mut words = literal(8, a).to_vec();
        words.extend(literal(9, b));
        words.extend([
            special(8, 0, 0, 0, 0x11),
            special(9, 0, 0, 0, 0x13),
            0x2402_55aa,
        ]);
        let prefix = words.len() as u64;
        words.extend([instruction, 0x0000_000d]); // Refuse the next word if reached.
        let (m, mut control) = load(&words, prefix);
        let mut kernel = Kernel::take_over(m).unwrap();
        let before = kernel.observe_cpu();
        let turn = kernel
            .turn(1)
            .unwrap_or_else(|| panic!("{name} did not execute"));
        match expect {
            Register(_) | HiLo(_, _) => {
                let Turn::Burst(run) = turn else {
                    panic!("{name} did not retire in the base interpreter: {turn:?}")
                };
                assert_eq!(run.report.retired, 1, "{name}");
                advance(&mut control, 1);
            }
            StepHiLo(_, _) => {
                let Turn::Reference(run) = turn else {
                    panic!("{name} must step: {turn:?}")
                };
                assert_eq!(
                    (run.retired, run.exit),
                    (1, ExecutionExit::BudgetExhausted),
                    "{name}"
                );
                advance(&mut control, 1);
            }
            Overflow | Reserved | Unsupported => {
                let Turn::Reference(run) = turn else {
                    panic!("{name} must refuse: {turn:?}")
                };
                let ordinary = control.run(exact::RunRequest {
                    stop_at: None,
                    event_at: None,
                    instruction_budget: 1,
                });
                let (left, right) = match expect {
                    Overflow => (
                        ExecutionExit::ArithmeticOverflowDelivered,
                        exact::ExecutionExit::ArithmeticOverflowDelivered,
                    ),
                    Reserved => (
                        ExecutionExit::ReservedInstructionDelivered { word: instruction },
                        exact::ExecutionExit::ReservedInstructionDelivered { word: instruction },
                    ),
                    Unsupported => (
                        ExecutionExit::UnsupportedInstruction { word: instruction },
                        exact::ExecutionExit::UnsupportedInstruction { word: instruction },
                    ),
                    _ => unreachable!(),
                };
                assert_eq!((run.retired, run.exit), (0, left), "{name}");
                assert_eq!((ordinary.retired, ordinary.exit), (0, right), "{name}");
                if matches!(expect, Unsupported) {
                    assert_eq!(kernel.observe_cpu(), before, "{name}");
                } else {
                    let regs = kernel.exception_registers();
                    assert_eq!(regs.epc.0, ENTRY + 4 * prefix, "{name}");
                    assert_eq!(
                        regs.epc.0,
                        control.exception_registers().unwrap().epc.0,
                        "{name}"
                    );
                }
            }
        }
        let got = kernel.observe_cpu();
        let debug = kernel.debug_registers();
        let (gpr, hi, lo) = match expect {
            Register(gpr) => (gpr, a, b),
            HiLo(hi, lo) | StepHiLo(hi, lo) => (0x55aa, hi, lo),
            Overflow | Reserved | Unsupported => (0x55aa, a, b),
        };
        assert_eq!(
            (got.register(2), debug.hi, debug.lo),
            (Some(gpr), hi, lo),
            "{name}"
        );
        registers(&kernel, &control);
    }
}
