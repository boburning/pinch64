// SPDX-License-Identifier: GPL-3.0-or-later

use super::{Access, Exit, M0, START, direct, machine, ordinary, word};
use crate::rsp_tests::{imem, machine as rsp};
use pinch64_hybrid::rsp::Error;
use pinch64_hybrid::timing::{Clock, RspRun, Timing};
use std::cell::Cell;

#[test]
fn m0_charges_the_same_time_across_request_cuts() {
    // cases/m0-integer-seed ends after 69 instructions. It touches five
    // instruction lines and one data line, with one store/load wait.
    // 69 + 6 * 44 + 1 = 334 units. Only whole ticks reach the RSP.
    let entry = 0xffff_ffff_a000_1000;
    for (rate, ticks, quarters, words, due) in [(4, 334, 0, 222, 2), (5, 417, 2, 278, 0)] {
        for limit in [1, 2, 7, 32, u64::MAX] {
            let mut clock = Clock::new(Timing {
                cpu_quarter_ticks: rate,
                ..Timing::default()
            })
            .unwrap();
            assert!(clock.begin_slice(ticks));
            ordinary(|cpu, b| {
                b.pc = entry;
                b.ram[0x1000..0x1000 + M0.len()].copy_from_slice(M0);
                let (mut elapsed, mut retired) = (0, 0);
                while let Some(part) = clock.run_cpu(cpu, b, limit) {
                    assert_eq!(part.report.exit, Exit::Quantum);
                    assert!(part.report.retired > 0);
                    retired += part.report.retired;
                    elapsed += part.ticks;
                    assert!(retired <= 69);
                }
                assert_eq!(
                    (retired, elapsed, clock.cpu_quarters()),
                    (69, ticks, quarters)
                );
                assert_eq!(
                    (b.pc, b.gpr[10], b.gpr[11], b.slot),
                    (entry + 0x84, 55, 10, None)
                );
                assert_eq!(&b.ram[0x200c..0x2010], &0x600d_u32.to_be_bytes());
            });
            assert!(!clock.begin_slice(1));
            rsp(|b| {
                imem(b, 0, &[0x2421_0001; 278]); // ADDIU r1,r1,1
                let run = clock.run_rsp(b).unwrap();
                assert_eq!(
                    (run.offered, run.retired, b.registers[1]),
                    (words, words, words)
                );
                assert_eq!(clock.rsp_due(), due);
            });
        }
    }
}

#[test]
fn a_short_request_preserves_the_edge_and_fraction() {
    let mut clock = Clock::new(Timing {
        cpu_quarter_ticks: 5,
        fill_instructions: 0,
        ..Timing::default()
    })
    .unwrap();
    assert!(!clock.begin_slice(0));
    assert!(clock.begin_slice(5));
    ordinary(|cpu, b| {
        let before = clock.clone();
        assert!(clock.run_cpu(cpu, b, 0).is_none());
        assert_eq!(clock, before);
        assert_eq!((b.pc, b.budget, b.fill_cost), (START, 1, 44));
        let first = clock.run_cpu(cpu, b, 3).unwrap();
        assert_eq!(
            (first.ticks, clock.cpu_quarters(), clock.remaining_ticks()),
            (3, 3, 2)
        );
        assert!(!clock.begin_slice(u64::MAX));
        // There are five quarters left. Ignoring the carry grants two words.
        let last = clock.run_cpu(cpu, b, u64::MAX).unwrap();
        assert_eq!(
            (b.budget, last.report.retired, last.ticks, b.pc),
            (1, 1, 2, START + 16)
        );
        assert_eq!((clock.remaining_ticks(), clock.cpu_quarters()), (0, 0));
        assert!(clock.run_cpu(cpu, b, 1).is_none());
    });
    clock.halt_rsp();
    assert!(clock.begin_slice(u64::MAX));
    assert_eq!((clock.remaining_ticks(), clock.rsp_due()), (3072, 0));
}

#[test]
fn unequal_fills_and_a_load_wait_carry_across_slices() {
    let mut clock = Clock::new(Timing {
        slice: 1,
        cpu_quarter_ticks: 5,
        fill_instructions: 1,
        data_fill_instructions: 3,
        rsp_half_ticks: 3,
    })
    .unwrap();
    ordinary(|cpu, b| {
        b.gpr[1] = START;
        word(b, 0, 0x8c22_0010); // LW r2,16(r1)
        word(b, 4, 0x2443_0001); // ADDIU r3,r2,1
        word(b, 16, 41);
        // Load + both fills + one wait = six units, or 30 quarters.
        // The ADDIU and following NOP use the same instruction line.
        for (ticks, carry) in [(7, 2), (1, 3), (2, 0)] {
            assert!(clock.begin_slice(19));
            let run = clock.run_cpu(cpu, b, 1).unwrap();
            assert_eq!(
                (run.report.retired, run.ticks, clock.cpu_quarters()),
                (1, ticks, carry)
            );
            assert_eq!((clock.remaining_ticks(), clock.rsp_due()), (0, 2 * ticks));
            clock.halt_rsp();
        }
        assert_eq!((b.pc, b.gpr[3]), (START + 12, 42));
    });
}

#[test]
fn deferred_slot_finishes_before_the_next_slice() {
    let ready = Cell::new(false);
    let mut fill = |va| {
        let mut page = direct(va)?;
        page.write = Access::Deferred;
        Some(page)
    };
    let mut clock = Clock::new(Timing::default()).unwrap();
    assert!(clock.begin_slice(1));
    machine(&mut fill, &|_, _| ready.get(), |cpu, b| {
        word(b, 0, 0x0c00_0004); // JAL 80000010
        word(b, 4, 0xa03f_0007); // SB ra,7(r1)
        b.gpr[1] = START + 0x1000;
        let first = clock.run_cpu(cpu, b, 1).unwrap();
        assert_eq!((first.ticks, first.report.retired), (45, 1));
        assert_eq!(b.slot, Some((START, START + 16)));
        assert_eq!((clock.remaining_ticks(), clock.rsp_due()), (1, 90));
        let frozen = clock.clone();
        let pending = clock.run_cpu(cpu, b, 1).unwrap();
        assert_eq!(
            pending.report.exit,
            Exit::Publish {
                physical: 0x1007,
                store: true
            }
        );
        assert_eq!(
            (pending.ticks, pending.report.retired, b.ram[0x1007]),
            (0, 0, 0)
        );
        assert_eq!(clock, frozen);
        ready.set(true);
        let store = clock.run_cpu(cpu, b, u64::MAX).unwrap();
        assert_eq!(
            (store.ticks, store.report.retired, b.ram[0x1007]),
            (45, 1, 8)
        );
        assert_eq!(
            (b.pc, b.slot, clock.remaining_ticks(), clock.rsp_due()),
            (START + 16, None, 0, 180)
        );
    });
}

#[test]
fn a_one_unit_request_can_finish_a_branch_and_its_slot() {
    ordinary(|cpu, b| {
        let mut clock = Clock::new(Timing::default()).unwrap();
        assert!(clock.begin_slice(1));
        b.pc = START + 0xffc;
        word(b, 0xffc, 0x0c00_0408); // JAL across a page
        word(b, 0x1000, 0x27e2_0000); // ADDIU r2,ra,0
        b.single = true;
        let pair = clock.run_cpu(cpu, b, 1).unwrap();
        assert_eq!(
            (pair.ticks, pair.report.retired, pair.report.left),
            (90, 2, -89)
        );
        assert_eq!(
            (b.pc, b.gpr[2], b.slot),
            (START + 0x1020, START + 0x1004, None)
        );
        assert_eq!((clock.remaining_ticks(), clock.rsp_due()), (0, 180));
    });
}

#[test]
fn half_ticks_survive_a_cut_but_not_a_halt() {
    let mut clock = Clock::new(Timing {
        fill_instructions: 0,
        ..Timing::default()
    })
    .unwrap();
    ordinary(|cpu, b| {
        rsp(|sp| {
            imem(sp, 0, &[0x2421_0001; 3]);
            for (retired, due) in [(0, 2), (1, 1), (1, 0), (0, 2)] {
                assert!(clock.begin_slice(1));
                assert_eq!(clock.run_cpu(cpu, b, 1).unwrap().ticks, 1);
                assert_eq!(clock.run_rsp(sp).unwrap().retired, retired);
                assert_eq!(clock.rsp_due(), due);
            }
            clock.halt_rsp();
            assert!(clock.begin_slice(1));
            clock.run_cpu(cpu, b, 1).unwrap();
            assert_eq!(clock.run_rsp(sp).unwrap().retired, 0);
            assert_eq!(sp.registers[1], 2);
        })
    });
}

#[test]
fn a_refused_rsp_word_is_still_due_in_its_slot() {
    let mut clock = Clock::new(Timing {
        fill_instructions: 0,
        ..Timing::default()
    })
    .unwrap();
    assert!(clock.begin_slice(3));
    ordinary(|cpu, b| {
        clock.run_cpu(cpu, b, 3).unwrap();
    });
    rsp(|sp| {
        imem(sp, 0, &[0x0c00_0004, 0x0000_000d]); // JAL 16, BREAK
        assert_eq!(
            clock.run_rsp(sp),
            Ok(RspRun {
                offered: 2,
                retired: 1
            })
        );
        assert_eq!((sp.pc, sp.registers[31], clock.rsp_due()), (4, 8, 3));
        assert_eq!(
            clock.run_rsp(sp),
            Ok(RspRun {
                offered: 1,
                retired: 0
            })
        );
        assert!(!clock.begin_slice(1));
        imem(sp, 4, &[0x27e2_ffff]); // ADDIU r2,ra,-1
        assert_eq!(
            clock.run_rsp(sp),
            Ok(RspRun {
                offered: 1,
                retired: 1
            })
        );
        assert_eq!(
            (sp.pc, sp.registers[2], sp.slot, clock.rsp_due()),
            (16, 7, None, 0)
        );
    });
}

#[test]
fn no_clock_charge_for_an_idle_or_refused_word() {
    let mut first = Clock::new(Timing::default()).unwrap();
    let mut second = first.clone();
    assert!(first.begin_slice(200));
    assert!(second.begin_slice(7));
    ordinary(|cpu, b| {
        word(b, 0, 0x2401_0001); // ADDIU r1,zero,1
        word(b, 4, 0x4002_4800); // MFC0 r2,Count needs a reference step
        let prefix = first.run_cpu(cpu, b, 200).unwrap();
        assert_eq!(
            (prefix.report.exit, prefix.report.retired, prefix.ticks),
            (Exit::Step, 1, 45)
        );
        let before = first.clone();
        let refused = first.run_cpu(cpu, b, 1).unwrap();
        assert_eq!(
            (refused.report.exit, refused.ticks, b.pc),
            (Exit::Step, 0, START + 4)
        );
        word(b, 4, 0x1000_ffff); // BEQ zero,zero,self with a NOP slot
        let parked = first.run_cpu(cpu, b, 1).unwrap();
        assert_eq!(
            (parked.report.exit, parked.ticks, b.pc),
            (Exit::Idle, 0, START + 4)
        );
        assert_eq!(first, before);
    });
    assert_eq!((second.remaining_ticks(), second.rsp_due()), (7, 0));
    assert_eq!((first.remaining_ticks(), first.rsp_due()), (155, 90));
}

#[test]
fn an_inner_jump_is_left_unpaid_for_the_reference() {
    use pinch64_core::{Machine, PhysicalAddress, RunRequest, VirtualAddress};

    // As in core's integer_ir test, an untaken BNE has a sequential
    // successor. The reference can then run the inner JAL and its slot.
    let entry = 0xffff_ffff_a000_1000;
    let words = [0x1400_0003_u32, 0x0c00_0408, 0x27e2_0000]; // BNE, JAL, ADDIU r2,ra,0
    let bytes = words
        .into_iter()
        .flat_map(u32::to_be_bytes)
        .collect::<Vec<_>>();
    let mut reference =
        Machine::load_kernel_test_program(PhysicalAddress(0x1000), VirtualAddress(entry), &bytes)
            .unwrap();
    let step = RunRequest {
        stop_at: None,
        instruction_budget: 1,
        event_at: None,
    };
    assert_eq!(reference.run(step).retired, 1);
    ordinary(|cpu, b| {
        b.pc = entry;
        b.ram[0x1000..0x100c].copy_from_slice(&bytes);
        let mut clock = Clock::new(Timing::default()).unwrap();
        assert!(clock.begin_slice(100));
        for (retired, ticks) in [(1, 45), (0, 0)] {
            let part = clock.run_cpu(cpu, b, 3).unwrap();
            assert_eq!(
                (part.report.exit, part.report.retired, part.ticks),
                (Exit::Step, retired, ticks)
            );
            let state = reference.observe_cpu();
            assert_eq!((b.pc, b.gpr[31]), (state.pc.0, 0));
            assert_eq!(
                b.slot,
                state.delay_slot.map(|s| (s.branch_pc.0, s.resume_pc.0))
            );
        }
        assert_eq!((clock.remaining_ticks(), clock.rsp_due()), (55, 90));
    });
    assert_eq!(
        reference
            .run(RunRequest {
                instruction_budget: 2,
                ..step
            })
            .retired,
        2
    );
    let end = reference.observe_cpu();
    assert_eq!((end.pc.0, end.register(2)), (entry + 32, Some(entry + 12)));
}

#[test]
fn costs_outside_the_contract_are_rejected() {
    let base = Timing::default();
    for invalid in [
        Timing { slice: 0, ..base },
        Timing {
            cpu_quarter_ticks: 3,
            ..base
        },
        Timing {
            cpu_quarter_ticks: 65537,
            ..base
        },
        Timing {
            fill_instructions: 65537,
            ..base
        },
        Timing {
            data_fill_instructions: 65537,
            ..base
        },
        Timing {
            rsp_half_ticks: 0,
            ..base
        },
    ] {
        assert_eq!(Clock::new(invalid), None);
    }
}

#[test]
fn a_full_slice_can_owe_more_than_one_rsp_request() {
    let timing = Timing {
        slice: u32::MAX,
        cpu_quarter_ticks: 65536,
        fill_instructions: 65536,
        data_fill_instructions: 65536,
        rsp_half_ticks: 1,
    };
    // Each unit takes 16,384 ticks. Just the load uses two fills. With
    // all 2^32-1 ticks available, the budget rounds up to 262,144 units.
    // NOPs at byte 32 and byte 64 each fill another instruction line.
    // The fourth fill ends the burst after 17 words, past the deadline.
    for (limit, budget, retired, ticks) in [
        (1, 1, 1, 2_147_500_032),
        (u64::MAX, 262_144, 17, 4_295_245_824),
    ] {
        let mut clock = Clock::new(timing).unwrap();
        assert!(clock.begin_slice(u64::MAX));
        ordinary(|cpu, b| {
            b.gpr[1] = START;
            word(b, 0, 0x8c22_0000); // LW r2,0(r1), independent NOP follows
            let run = clock.run_cpu(cpu, b, limit).unwrap();
            assert_eq!(
                (b.budget, run.report.retired, run.ticks),
                (budget, retired, ticks)
            );
        });
        rsp(|sp| {
            sp.pc = 3;
            assert_eq!(clock.run_rsp(sp), Err(Error::InvalidState));
            sp.pc = 0;
            imem(sp, 0, &[0x0000_000d]); // BREAK immediately
            assert_eq!(
                clock.run_rsp(sp),
                Ok(RspRun {
                    offered: u32::MAX,
                    retired: 0
                })
            );
            assert_eq!(clock.rsp_due(), 2 * ticks);
        });
    }
}

#[test]
fn ending_early_keeps_the_fraction_and_outstanding_rsp_work() {
    let mut clock = Clock::new(Timing {
        cpu_quarter_ticks: 5,
        fill_instructions: 0,
        ..Timing::default()
    })
    .unwrap();
    assert!(clock.begin_slice(13));
    ordinary(|cpu, b| {
        let first = clock.run_cpu(cpu, b, 3).unwrap();
        assert_eq!((first.ticks, clock.remaining_ticks()), (3, 10));
        clock.end_slice();
        assert_eq!(
            (
                clock.remaining_ticks(),
                clock.cpu_quarters(),
                clock.rsp_due()
            ),
            (0, 3, 6)
        );
        assert!(clock.run_cpu(cpu, b, 1).is_none());
        assert!(!clock.begin_slice(10));
        clock.halt_rsp();
        assert!(clock.begin_slice(10));
        let next = clock.run_cpu(cpu, b, 1).unwrap();
        assert_eq!(
            (next.ticks, clock.cpu_quarters(), clock.rsp_due()),
            (2, 0, 4)
        );
    });
}
