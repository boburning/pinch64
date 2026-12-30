// SPDX-License-Identifier: GPL-3.0-or-later

//! Live dispatcher tests. No native entry or interpreter hook is called
//! directly. All instructions, including replacements, are authored here.

use super::*;
use pinch64_hybrid::compile::Prepared;
use std::{cell::Cell, sync::Arc};

pub(super) fn prepared(plan: &str) -> Interpreter {
    Interpreter::with_functions(BYTES, Arc::new(Prepared::compile(plan).unwrap()))
}

fn install(b: &mut Burst<'_>, offset: usize, words: &[u32]) {
    for (i, &bits) in words.iter().enumerate() {
        word(b, offset + i * 4, bits);
    }
    b.pc = START + offset as u64;
    b.budget = 256;
}

#[test]
fn a_part_must_still_match_on_both_pages() {
    let mut cpu = prepared("80000ffc 24020003,24420004,0000000d");
    let second = Cell::new(Some((0x1000, Access::Ready)));
    let mut fill = |va| {
        let mut p = direct(va)?;
        if p.physical == 0x1000 {
            (p.physical, p.read) = second.get()?;
        }
        p.write = Access::Refuse;
        Some(p)
    };
    let reads = Cell::new(0);
    machine(
        &mut fill,
        &|_, _| {
            reads.set(reads.get() + 1);
            false
        },
        |_, b| {
            // ADDIU v0, zero, 3. ADDIU v0, v0, 4. BREAK.
            install(b, 0xffc, &[0x2402_0003, 0x2442_0004, 13]);
            let warm = cpu.run(b);
            assert_eq!((warm.retired, warm.native.retired, b.gpr[2]), (2, 2, 7));
            assert!(warm.native.step_inside);

            // A readable page, but it adds seven instead. The original physical
            // words still match, including the instruction on the first page.
            install(b, 0x2000, &[0x2442_0007, 13]);
            second.set(Some((0x2000, Access::Ready)));
            cpu.invalidate();
            b.pc = START + 0xffc;
            let moved = cpu.run(b);
            assert_eq!(
                (moved.retired, moved.native, b.gpr[2]),
                (2, Default::default(), 10)
            );

            second.set(Some((0x1000, Access::Deferred)));
            cpu.invalidate();
            b.pc = START + 0xffc;
            b.budget = 1;
            let short = cpu.run(b);
            assert_eq!(
                (short.exit, short.retired, short.native.calls, reads.get()),
                (Exit::Quantum, 1, 0, 0)
            );
            let held = cpu.run(b);
            assert_eq!(
                held.exit,
                Exit::Publish {
                    physical: 0x1000,
                    store: false
                }
            );
            assert_eq!((held.retired, held.native.calls, reads.get()), (0, 0, 1));

            second.set(None);
            cpu.invalidate();
            b.pc = START + 0xffc;
            b.budget = 256;
            let refused = cpu.run(b);
            assert_eq!(
                (refused.exit, refused.retired, refused.native.calls, b.pc),
                (Exit::Step, 1, 0, START + 0x1000)
            );
            second.set(Some((0x1000, Access::Ready)));
            cpu.invalidate();
            let back = cpu.run(b);
            assert_eq!((back.native.retired, b.gpr[2]), (1, 7));
        },
    );
}

#[test]
fn overlays_and_interior_entries_recheck_the_whole_part() {
    let mut cpu = prepared(
        "80000000 24020002,24420003,0000000d\n80000000 24020009,24420003,0000000d\n80040ffc 2402000b,0000000d",
    );
    ordinary(|_, b| {
        // Simulate external writes between requests without a TLB change.
        // No previous positive or negative word match may persist.
        for (first, compiled) in [(2, 2), (9, 2), (7, 0), (2, 2)] {
            install(b, 0, &[0x2402_0000 | first, 0x2442_0003, 13]);
            let result = cpu.run(b);
            assert_eq!(
                (result.exit, result.retired, b.gpr[2]),
                (Exit::Step, 2, u64::from(first + 3))
            );
            assert_eq!(
                (result.native.retired, result.native.step_inside),
                (compiled, compiled != 0)
            );
        }
        for (first, compiled) in [(7, 0), (9, 1)] {
            word(b, 0, 0x2402_0000 | first);
            b.pc = START + 4;
            b.gpr[2] = 10;
            let result = cpu.run(b);
            assert_eq!((result.native.retired, b.gpr[2]), (compiled, 13));
        }
        for pc in [0x8000_0000, 0x1_8000_0000, START + 1] {
            b.pc = pc;
            let result = cpu.run(b);
            assert_eq!(
                (result.exit, result.retired, result.native.calls, b.pc),
                (Exit::Step, 0, 0, pc)
            );
        }
        b.pc = START + 0x2000_0000; // KSEG1 alias
        let alias = cpu.run(b);
        assert_eq!(
            (alias.retired, alias.native, b.gpr[2]),
            (2, Default::default(), 12)
        );

        // The last part fits KSEG0, but only its first word fits installed RAM.
        install(b, BYTES - 4, &[0x2402_000b]);
        let end = cpu.run(b);
        assert_eq!(
            (end.exit, end.retired, end.native, b.gpr[2]),
            (Exit::Step, 1, Default::default(), 11)
        );
    });
}

#[test]
fn relocations_keep_fixed_bits_and_unknown_words_take_live_steps() {
    let mut cpu = prepared(
        "80000000 24021111h,0c000500j,24420005\n80000040 00000000x,24420001,24420020,24420002,0000000d",
    );
    ordinary(|_, b| {
        // BEQ always taken at the unknown word. Add one in the slot,
        // skip the addition of 32 and add two on the destination edge.
        install(
            b,
            0x40,
            &[0x1000_0002, 0x2442_0001, 0x2442_0020, 0x2442_0002, 13],
        );
        // ADDIU -2, relocated JAL to +64, add five in its slot.
        install(b, 0, &[0x2402_fffe, 0x0c00_0010, 0x2442_0005]);
        let linked = cpu.run(b);
        assert_eq!(
            (linked.exit, linked.retired, b.pc),
            (Exit::Step, 6, START + 0x50)
        );
        assert_eq!(
            (linked.native.retired, b.gpr[2], b.gpr[31]),
            (4, 6, START + 12)
        );
        assert!(linked.native.step_inside);

        // Change a register field, then the link opcode. Neither is free.
        for (imm, jump, expected, link) in [
            (0x2403_0001, 0x0c00_0010, 8, START + 12),
            (0x2402_0001, 0x0800_0010, 9, 0),
        ] {
            install(b, 0, &[imm, jump, 0x2442_0005]);
            b.gpr.fill(0);
            let result = cpu.run(b);
            assert_eq!(
                (result.retired, result.native.retired, b.gpr[2], b.gpr[31]),
                (6, 1, expected, link)
            );
        }

        b.pc = START + 0x40;
        b.budget = 1;
        let pair = cpu.run(b);
        assert_eq!(
            (pair.exit, pair.retired, pair.native.retired, pair.left),
            (Exit::Quantum, 2, 0, -1)
        );
        assert_eq!((b.pc, b.slot), (START + 0x4c, None));
    });
}

#[test]
fn uncached_code_checks_its_own_grant_and_stops_on_an_alias_store() {
    let mut cpu = prepared("a0000000 ac220004,8c230000,0000000d");
    let ready = Cell::new(false);
    let mut fill = |va| {
        let mut page = direct(va)?;
        if va >> 29 == 5 && !ready.get() {
            page.read = Access::Deferred;
        }
        Some(page)
    };
    machine(&mut fill, &|_, _| false, |_, b| {
        install(b, 0, &[0xac22_0004, 0x8c23_0000, 13]);
        b.pc = START + 0x2000_0000;
        b.gpr[1] = START;
        b.gpr[2] = 0x2403_0007;
        let held = cpu.run(b);
        assert_eq!(
            held.exit,
            Exit::Publish {
                physical: 0,
                store: false
            }
        );
        assert_eq!((held.retired, held.native.calls), (0, 0));

        ready.set(true);
        cpu.invalidate();
        // Fast 4 pays one instruction fill even through KSEG1, one data
        // fill, two retirements and the interlock against the original LW.
        b.budget = 91;
        let result = cpu.run(b);
        assert_eq!(
            (result.exit, result.left, result.retired),
            (Exit::Quantum, 0, 2)
        );
        assert_eq!(
            (result.native.retired, b.gpr[3], b.pc),
            (1, 7, START + 0x2000_0008)
        );
    });
}

#[test]
fn a_physical_code_store_leaves_the_block_or_slot_before_the_next_word() {
    let mut cpu = prepared(
        "80000000 ac220004,8c230000,0000000d\n80000040 08000018,ac220060,00000000,00000000,00000000,00000000,00000000,00000000,24030009,0000000d",
    );
    ordinary(|_, b| {
        b.gpr[1] = START + 0x2000_0000; // KSEG1
        b.gpr[2] = 0x2403_0007; // ADDIU r3, zero, 7
        install(b, 0, &[0xac22_0004, 0x8c23_0000, 13]);
        b.budget = 91; // SW, wait for the old LW, replacement, two fills
        let block = cpu.run(b);
        assert_eq!(
            (block.exit, block.retired, block.left, block.stalls),
            (Exit::Quantum, 2, 0, 1)
        );
        assert_eq!((block.native.retired, b.gpr[3], b.pc), (1, 7, START + 8));
        assert_eq!((&b.hidden[2..4], b.written[0]), (&[3, 3][..], 1));

        // The slot of J replaces its own internal target on another line.
        b.gpr[3] = 0;
        install(
            b,
            0x40,
            &[0x0800_0018, 0xac22_0060, 0, 0, 0, 0, 0, 0, 0x2403_0009, 13],
        );
        let branch = cpu.run(b);
        assert_eq!(
            (branch.exit, branch.retired, branch.native.retired),
            (Exit::Step, 3, 2)
        );
        assert_eq!((b.gpr[3], b.pc, b.slot), (7, START + 0x64, None));
        assert!(!branch.native.step_inside);
    });
}

#[test]
fn pending_slots_and_publication_do_not_replay_the_link() {
    let mut cpu = prepared("80000000 0c000002,8c220000,24420001,0000000d");
    let mut fill = |va| {
        let mut page = direct(va)?;
        if page.physical == 0x2000 {
            page.read = Access::Deferred;
        }
        Some(page)
    };
    let ready = Cell::new(false);
    machine(&mut fill, &|_, _| ready.get(), |_, b| {
        // JAL with a load in its slot, followed by ADDIU and BREAK.
        install(b, 0, &[0x0c00_0002, 0x8c22_0000, 0x2442_0001, 13]);
        b.gpr[1] = START + 0x2000;
        word(b, 0x2000, 6);
        b.budget = 1;
        let link = cpu.run(b);
        assert_eq!(
            link.exit,
            Exit::Publish {
                physical: 0x2000,
                store: false
            }
        );
        assert_eq!(
            (
                link.retired,
                link.native.retired,
                link.native.by_word,
                link.left
            ),
            (1, 1, 1, -44)
        );
        let pending = Some((START, START + 8));
        assert_eq!((b.pc, b.slot, b.gpr[31]), (START + 4, pending, START + 8));

        b.gpr[31] = 99;
        let held = cpu.run(b);
        assert_eq!(
            (held.exit, held.retired, held.native.calls),
            (link.exit, 0, 0)
        );
        assert_eq!((b.slot, b.gpr[31]), (pending, 99));

        ready.set(true);
        b.budget = 256;
        let back = cpu.run(b);
        assert_eq!(
            (
                back.exit,
                back.retired,
                back.native.retired,
                back.data_fills
            ),
            (Exit::Step, 2, 1, 1)
        );
        assert_eq!(
            (b.pc, b.slot, b.gpr[2], b.gpr[31]),
            (START + 12, None, 7, 99)
        );
        assert!(back.native.step_inside);

        // The same slot with an absent data page needs the reference CPU.
        // It belongs to a matching part but has not retired.
        b.pc = START;
        b.gpr[1] = START + BYTES as u64;
        b.budget = 1;
        let refused = cpu.run(b);
        assert_eq!(
            (refused.exit, refused.retired, refused.native.retired),
            (Exit::Step, 1, 1)
        );
        assert!(refused.native.step_inside);
        assert_eq!((b.pc, b.slot, b.gpr[31]), (START + 4, pending, START + 8));
        b.gpr[31] = 77;
        b.gpr[1] = START + 0x2000;
        b.single = true;
        let slot = cpu.run(b);
        assert_eq!(
            (slot.exit, slot.retired, slot.native.calls),
            (Exit::Quantum, 1, 0)
        );
        assert_eq!(
            (b.pc, b.slot, b.gpr[2], b.gpr[31]),
            (START + 8, None, 6, 77)
        );
    });
}

#[test]
fn a_budget_or_single_step_can_stop_between_forms_of_a_function() {
    let mut cpu =
        prepared("80000000 24020006,00000000x,24420001,0000000d\n80000040 1000ffff,00000000");
    ordinary(|_, b| {
        install(b, 0, &[0x2402_0006, 0x2442_0002, 0x2442_0001, 13]);
        b.budget = 0;
        let empty = cpu.run(b);
        assert_eq!((empty.retired, empty.native.calls, b.pc), (0, 0, START));
        b.budget = 45;
        let first = cpu.run(b);
        assert_eq!(
            (first.exit, first.retired, first.native.retired, first.left),
            (Exit::Quantum, 1, 1, 0)
        );
        assert_eq!((b.pc, b.gpr[2]), (START + 4, 6));

        b.budget = 2;
        let mixed = cpu.run(b);
        assert_eq!(
            (mixed.retired, mixed.native.retired, mixed.left, b.gpr[2]),
            (2, 1, 0, 9)
        );
        b.pc = START;
        b.single = true;
        let single = cpu.run(b);
        assert_eq!(
            (single.retired, single.native.calls, single.left, b.pc),
            (1, 0, 1, START + 4)
        );

        b.single = false;
        install(b, 0x40, &[0x1000_ffff, 0]);
        let idle = cpu.run(b);
        assert_eq!(
            (
                idle.exit,
                idle.retired,
                idle.native.calls,
                idle.native.retired
            ),
            (Exit::Idle, 0, 1, 0)
        );
        assert_eq!((idle.left, b.pc), (256, START + 0x40));
    });
}

#[test]
fn mixed_bursts_match_the_interpreter_at_every_budget_cut() {
    mixed_cuts(false);
}

#[test]
fn fallback_keeps_only_the_unknown_load_at_every_budget_cut() {
    mixed_cuts(true);
}

fn mixed_cuts(record: bool) {
    // Sum 1000 down to 1 through RAM. Each SW waits for the LW and
    // each LW waits for ADDU. Leave the LW unknown to the compiler.
    let mut cpu = prepared(
        "80000000 240103e8,24020000,ac810000,00000000x,00431021,2421ffff,1420fffb,24a50001,0000000d",
    );
    ordinary(|base, reference| {
        ordinary(|_, b| {
            fn initialize(guest: &mut Burst<'_>) {
                install(
                    guest,
                    0,
                    &[
                        0x2401_03e8,
                        0x2402_0000,
                        0xac81_0000,
                        0x8c83_0000,
                        0x0043_1021,
                        0x2421_ffff,
                        0x1420_fffb,
                        0x24a5_0001,
                        13,
                    ],
                );
                guest.gpr[4] = START + 0x4000;
            }
            initialize(reference);
            initialize(b);
            let (mut retired, mut compiled, mut waits) = (0, 0, 0);
            // The pair can run past the budget. Even an unknown word
            // must wait if the prefix ran out of time.
            for i in 0..6003 {
                let budget = 1 + (i * 37 % 73);
                b.budget = budget;
                reference.budget = budget;
                let mut mixed = if record {
                    let mut output = [[0; 2]; 74];
                    let report = cpu.run_with_fallback(b, &mut output);
                    let n = (report.retired - report.native.retired) as usize;
                    assert!(
                        output[..n]
                            .iter()
                            .all(|row| *row == [START + 12, 0x8c83_0000])
                    );
                    assert!(output[n..].iter().all(|row| *row == [0; 2]));
                    report
                } else {
                    cpu.run(b)
                };
                let native = std::mem::take(&mut mixed.native);
                assert!(native.by_word <= native.retired && native.retired <= mixed.retired);
                assert_eq!(mixed, base.run(reference), "cut {i}");
                assert_eq!((b.pc, b.slot), (reference.pc, reference.slot));
                assert_eq!(b.gpr, reference.gpr);
                assert_eq!(b.fetched, reference.fetched);
                assert_eq!(b.data, reference.data);
                assert_eq!(b.written, reference.written);
                assert!(b.ram == reference.ram && b.hidden == reference.hidden);
                retired += mixed.retired;
                compiled += native.retired;
                waits += mixed.stalls;
                if mixed.exit == Exit::Step {
                    assert!(native.step_inside);
                    break;
                }
                assert_eq!(mixed.exit, Exit::Quantum);
                assert_ne!(mixed.retired, 0);
            }
            assert_eq!((retired, compiled, waits), (6002, 5002, 2000));
            assert_eq!((b.pc, b.gpr[2], b.gpr[5]), (START + 32, 500_500, 1000));
            assert_eq!(&b.ram[0x4000..0x4004], &1u32.to_be_bytes());
        });
    });
}

#[test]
fn fallback_output_preserves_dispatch_and_the_fetch_before_a_slot_store() {
    let mut cpu = prepared("80000000 24020006,00000000x,24420001,0000000d");
    const BLANK: [u64; 2] = [u64::MAX; 2];
    ordinary(|_, b| {
        // The unknown word between two generated words is a live ADDIU.
        let mut output = [BLANK; 3];
        install(b, 0, &[0x2402_0006, 0x2442_0002, 0x2442_0001, 13]);
        let mixed = cpu.run_with_fallback(b, &mut output);
        assert_eq!(
            (mixed.exit, mixed.retired, mixed.native.retired, b.gpr[2]),
            (Exit::Step, 3, 2, 9)
        );
        assert_eq!(output, [[START + 4, 0x2442_0002], BLANK, BLANK]);

        // JAL with a store that replaces itself. A tiny output must
        // neither clobber the canaries nor truncate the live pair.
        for capacity in 0..=2 {
            output.fill(BLANK);
            install(b, 0x40, &[0x0c00_0018, 0xac22_0044]);
            b.gpr[1] = START;
            b.gpr[2] = 0x2403_0007;
            b.budget = 1;
            let pair = cpu.run_with_fallback(b, &mut output[..capacity]);
            assert_eq!(
                (pair.exit, pair.retired, pair.native.retired),
                (Exit::Quantum, 2, 0)
            );
            assert_eq!((b.pc, b.gpr[31]), (START + 0x60, START + 0x48));
            assert_eq!(b.ram[0x44..0x48], 0x2403_0007_u32.to_be_bytes());
            let expected = [[START + 0x40, 0x0c00_0018], [START + 0x44, 0xac22_0044]];
            assert_eq!(output[..capacity], expected[..capacity]);
            assert!(output[capacity..].iter().all(|row| *row == BLANK));
        }
    });
}

#[test]
fn single_fallback_retirements_keep_a_pending_slot_separate() {
    let mut cpu = prepared("80000000 0c000008,24020003");
    ordinary(|_, b| {
        install(b, 0, &[0x0c00_0008, 0x2402_0003]);
        let mut output = [[0; 2]];
        b.single = true;
        b.budget = 0;
        assert_eq!(cpu.run_with_fallback(b, &mut output).retired, 0);
        assert_eq!(output, [[0; 2]]);
        b.budget = 1;
        let link = cpu.run_with_fallback(b, &mut output);
        assert_eq!((link.retired, link.native.retired), (1, 0));
        assert_eq!(output, [[START, 0x0c00_0008]]);
        assert_eq!(b.slot, Some((START, START + 32)));
        b.single = false;
        let slot = cpu.run_with_fallback(b, &mut output);
        assert_eq!((slot.retired, slot.native.retired), (1, 0));
        assert_eq!(output, [[START + 4, 0x2402_0003]]);
        assert_eq!((b.slot, b.pc, b.gpr[2]), (None, START + 32, 3));
    });
}
