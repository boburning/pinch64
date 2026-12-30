// SPDX-License-Identifier: GPL-3.0-or-later

//! Exercise the CPU from the headless feature graph, with no cartridge,
//! ordinary-machine state or prepared code unless the test opts in.

use pinch64_hybrid::{Access, Burst, Exit, Interpreter, Page, Report};

#[path = "../../../crates/pinch64-core/src/reference/fast/cache_times.rs"]
mod cache_times;
mod dispatch;
mod mapped;
mod timing;

const START: u64 = 0xffff_ffff_8000_0000;
const BYTES: usize = 0x41000; // Full first bitmap word and one more page.
const M0: &[u8] = include_bytes!("../../../cases/m0-integer-seed/program.bin");

fn direct(va: u32) -> Option<Page> {
    (va >> 30 == 2).then_some(Page {
        physical: va & 0x1fff_f000,
        read: Access::Ready,
        write: Access::Ready,
    })
}

fn machine(
    fill: &mut dyn FnMut(u32) -> Option<Page>,
    clear: &dyn Fn(u32, bool) -> bool,
    check: impl FnOnce(&mut Interpreter, &mut Burst<'_>),
) {
    let mut cpu = Interpreter::new(BYTES);
    let mut b = Burst {
        gpr: &mut [0; 32],
        fpr: &mut [0; 32],
        hi: &mut 0,
        lo: &mut 0,
        fcsr: &mut 0,
        interrupts: None,
        cop1: false,
        full_fpr: true,
        inexact_missing: false,
        pc: START,
        slot: None,
        ram: &mut vec![0; BYTES],
        hidden: &mut vec![0; BYTES / 2],
        written: &mut [0; 2],
        fill,
        clear,
        fetched: &mut [0; 512],
        data: &mut [0; 512],
        unwritten: &mut [[0; 16]; 512],
        cached_segment: 4,
        posted: &mut [0; 128],
        posted_old: &mut [[0; 16]; 128],
        posts: &mut 0,
        rsp_runs: false,
        fill_cost: 44,
        data_fill_cost: 44,
        budget: 1,
        single: false,
    };
    check(&mut cpu, &mut b);
}

fn word(b: &mut Burst<'_>, offset: usize, value: u32) {
    b.ram[offset..offset + 4].copy_from_slice(&value.to_be_bytes());
}

fn blocked(report: Report, exit: Exit) {
    assert_eq!(
        report,
        Report {
            exit,
            left: 1,
            retired: 0,
            native: Default::default(),
            fills: 0,
            data_fills: 0,
            stalls: 0,
            inexact_reads: 0,
            stepped_banks: 0,
        }
    );
}

#[test]
fn single_link_does_not_probe_a_deferred_slot() {
    let mut fill = |va| {
        let mut page = direct(va)?;
        if page.physical == 0x1000 {
            page.read = Access::Deferred;
        }
        Some(page)
    };
    machine(&mut fill, &|_, _| false, |cpu, b| {
        // A self-linking JAL on the last word of a page can never be an idle loop.
        b.pc = START + 0xffc;
        b.gpr[31] = 99;
        b.single = true;
        word(b, 0xffc, 0x0c00_03ff);
        let first = cpu.run(b);
        assert_eq!(
            (first.exit, first.retired, b.gpr[31]),
            (Exit::Quantum, 1, START + 0x1004)
        );
        let slot = Some((START + 0xffc, START + 0xffc));
        assert_eq!((b.pc, b.slot), (START + 0x1000, slot));
        blocked(
            cpu.run(b),
            Exit::Publish {
                physical: 0x1000,
                store: false,
            },
        );
        assert_eq!((b.pc, b.slot), (START + 0x1000, slot));
    });
}

fn ordinary(check: impl FnOnce(&mut Interpreter, &mut Burst<'_>)) {
    machine(&mut direct, &|_, _| true, check);
}

#[test]
fn refused_slot_keeps_the_completed_link_until_retry() {
    ordinary(|cpu, b| {
        let branch = START + 0xffc;
        b.pc = branch;
        word(b, 0xffc, 0x0c00_0408); // JAL to 80001020
        word(b, 0x1000, 0x4002_4800); // MFC0 r2, Count needs the reference.
        let link = cpu.run(b);
        assert_eq!(
            (link.exit, link.retired, link.fills, link.left),
            (Exit::Step, 1, 1, -44)
        );
        let pending = Some((branch, START + 0x1020));
        assert_eq!((b.pc, b.slot, b.gpr[31]), (branch + 4, pending, branch + 8));

        b.gpr[31] = 9; // A retry cannot execute the link again.
        blocked(cpu.run(b), Exit::Step);
        assert_eq!((b.slot, b.gpr[2]), (pending, 0));
        word(b, 0x1000, 0x2463_0001); // ADDIU r3, r3, 1
        b.budget = 0;
        let empty = cpu.run(b);
        assert_eq!((empty.retired, empty.left, b.slot), (0, 0, pending));
        b.budget = 1;
        let slot = cpu.run(b);
        assert_eq!(
            (slot.exit, slot.retired, slot.fills, slot.left),
            (Exit::Quantum, 1, 1, -44)
        );
        assert_eq!(
            (b.pc, b.slot, b.gpr[3], b.gpr[31]),
            (START + 0x1020, None, 1, 9)
        );
    });
}

#[test]
fn live_words_can_overshoot_a_deadline_only_after_starting() {
    ordinary(|cpu, b| {
        word(b, 0, 0x1000_ffff); // BEQ zero, zero, self
        blocked(cpu.run(b), Exit::Idle);
        b.single = true;
        blocked(cpu.run(b), Exit::Idle);
        b.single = false;
        word(b, 4, 0x2442_0001); // ADDIU r2, r2, 1
        b.budget = 199_999;
        b.fill_cost = 0;
        let result = cpu.run(b);
        // Each branch has a slot. Finish the last pair even on an odd budget.
        assert_eq!(
            (result.exit, result.retired, result.left, result.fills),
            (Exit::Quantum, 200_000, -1, 1)
        );
        assert_eq!((b.gpr[2], b.pc, b.slot), (100_000, START, None));

        // BNEL zero, zero annuls its slot. The following word is not run.
        word(b, 0, 0x5400_ffff);
        b.budget = 1;
        assert_eq!(cpu.run(b).retired, 1);
        assert_eq!((b.gpr[2], b.pc, b.slot), (100_000, START + 8, None));
    });
}

#[test]
fn deferred_slot_fetch_precedes_a_burst_but_not_a_single_link() {
    use std::cell::Cell;
    let ready = Cell::new(false);
    let mut fill = |va| {
        let mut page = direct(va)?;
        if page.physical == 0x1000 {
            page.read = Access::Deferred;
        }
        Some(page)
    };
    machine(&mut fill, &|_, _| ready.get(), |cpu, b| {
        let branch = START + 0xffc;
        b.pc = branch;
        word(b, 0xffc, 0x0c00_0408);
        word(b, 0x1000, 0x27e2_0000); // ADDIU r2, ra, 0
        blocked(
            cpu.run(b),
            Exit::Publish {
                physical: 0x1000,
                store: false,
            },
        );
        assert_eq!((b.pc, b.slot, b.gpr[31]), (branch, None, 0));
        ready.set(true);
        let resumed = cpu.run(b);
        assert_eq!((resumed.retired, resumed.fills, resumed.left), (2, 2, -89));
        assert_eq!((b.pc, b.slot, b.gpr[2]), (START + 0x1020, None, branch + 8));
    });
}

#[test]
fn an_alias_store_replaces_the_very_next_word() {
    ordinary(|cpu, b| {
        b.gpr[1] = START + 0x2000_0000; // KSEG1 alias for the KSEG0 fetch
        b.gpr[2] = 0x2403_0007; // ADDIU r3, zero, 7
        word(b, 0, 0xac22_0004); // SW r2, 4(r1)
        word(b, 4, 0x8c23_0000); // LW r3, 0(r1), replaced before it runs
        // Two words, two cold lines and the store's wait for the old load.
        b.budget = 91;
        let result = cpu.run(b);
        assert_eq!(
            result,
            Report {
                exit: Exit::Quantum,
                retired: 2,
                native: Default::default(),
                left: 0,
                fills: 1,
                data_fills: 1,
                stalls: 1,
                inexact_reads: 0,
                stepped_banks: 0,
            }
        );
        assert_eq!((b.pc, b.gpr[3]), (START + 8, 7));
        assert_eq!(&b.ram[4..8], &[0x24, 3, 0, 7]);
        assert_eq!(&b.hidden[2..4], &[3, 3]);
        assert_eq!(
            (b.written[0], b.fetched[0], b.data[0]),
            (1, 1, (1 << 30) | 1)
        );
    });
}

#[test]
fn single_step_omits_the_load_wait_but_counts_every_fill() {
    ordinary(|cpu, b| {
        word(b, 0, 0x8c22_0010); // LW r2, 16(r1)
        word(b, 4, 0x2443_0001); // ADDIU r3, r2, 1
        word(b, 16, 0x8000_0000);
        b.gpr[1] = START;
        b.single = true;
        b.fill_cost = 5;
        b.data_fill_cost = 7;
        let step = cpu.run(b);
        assert_eq!(
            (
                step.retired,
                step.fills,
                step.data_fills,
                step.stalls,
                step.left
            ),
            (1, 1, 1, 0, -12)
        );
        assert_eq!(b.gpr[2], 0xffff_ffff_8000_0000);

        b.pc = START;
        b.single = false;
        let load = cpu.run(b);
        assert_eq!(
            (
                load.retired,
                load.fills,
                load.data_fills,
                load.stalls,
                load.left
            ),
            (1, 0, 0, 1, -1)
        );
        assert_eq!(cpu.run(b).retired, 1);
        assert_eq!(b.gpr[3], 0xffff_ffff_8000_0001);
    });
}

#[test]
fn unaligned_words_preserve_untouched_bytes_and_hidden_bits() {
    ordinary(|cpu, b| {
        // Last word of page 63. See reference.rs partial accesses and
        // hidden_rdram::transfer for the independent byte and halfword rules.
        b.gpr[1] = START + 0x3fffc;
        word(b, 0x3fffc, 0x8041_22fe);
        for (op, expected) in [
            (0x9822_0001, 0x1122_3344_5566_8041), // LWR +1
            (0x9822_0003, 0xffff_ffff_8041_22fe), // LWR +3, sign-extend
            (0x8822_0003, 0xffff_ffff_fe66_7788), // LWL +3
        ] {
            b.gpr[2] = 0x1122_3344_5566_7788;
            word(b, 0, op);
            b.pc = START;
            assert_eq!(cpu.run(b).retired, 1);
            assert_eq!(b.gpr[2], expected);
        }
        b.gpr[2] = 0xa1b2_c3d4;
        b.hidden[0x1fffe..0x20000].copy_from_slice(&[2, 1]);
        b.pc = START;
        word(b, 0, 0xb822_0002); // SWR +2
        assert_eq!(cpu.run(b).retired, 1);
        assert_eq!(&b.ram[0x3fffc..0x40000], &[0xb2, 0xc3, 0xd4, 0xfe]);
        assert_eq!(&b.hidden[0x1fffe..0x20000], &[3, 1]);
        assert_eq!(b.written, &[1 << 63, 0]);
    });
}

#[test]
fn the_last_ram_doubleword_is_valid_but_only_on_a_complete_mapping() {
    ordinary(|cpu, b| {
        b.gpr[1] = START + BYTES as u64 - 8;
        b.gpr[2] = 0x0001_0002_0003_0004;
        word(b, 0, 0xfc22_0000); // SD r2, 0(r1)
        b.fill_cost = u32::MAX;
        b.data_fill_cost = u32::MAX;
        let store = cpu.run(b);
        assert_eq!((store.left, store.retired), (-8_589_934_590, 1));
        assert_eq!(&b.ram[BYTES - 8..], &[0, 1, 0, 2, 0, 3, 0, 4]);
        assert_eq!(&b.hidden[BYTES / 2 - 4..], &[3, 0, 3, 0]);
        assert_eq!(b.written, &[0, 1]);

        b.gpr[2] = 0;
        for op in [0xac22_0001, 0xfc22_0008, 0xdc22_0008] {
            // Misaligned SW, SD and LD past RAM.
            word(b, 4, op);
            blocked(cpu.run(b), Exit::Step);
        }
        assert_eq!(b.pc, START + 4);
        assert_eq!(&b.ram[BYTES - 8..], &[0, 1, 0, 2, 0, 3, 0, 4]);
        for pc in [START + BYTES as u64, START + 1, 0x8000_0000, u64::MAX - 3] {
            b.pc = pc;
            blocked(cpu.run(b), Exit::Step);
        }
    });
}

#[test]
fn untrusted_page_bits_cannot_grant_an_access() {
    let mut fill = |va: u32| {
        let mut page = direct(va)?;
        match page.physical {
            0x1000 => page.physical = 4, // UNFILLED overlaps these low bits.
            0x2000 => page.physical = 0xffff_f000,
            0x3000 => page.write = Access::Refuse,
            _ => {}
        }
        Some(page)
    };
    machine(&mut fill, &|_, _| true, |cpu, b| {
        b.gpr[2] = 1;
        word(b, 0, 0xac22_0000); // SW
        for page in [0x1000, 0x2000, 0x3000] {
            b.gpr[1] = START + page;
            blocked(cpu.run(b), Exit::Step);
        }
        assert_eq!(b.written, &[0, 0]);
        word(b, 0, 0x8c22_0000); // LW on the read-only page
        assert_eq!(cpu.run(b).retired, 1);
        assert_eq!(b.gpr[2], 0);
    });
}

#[test]
fn a_deferred_store_in_a_slot_can_resume_without_repeating_the_branch() {
    use std::cell::Cell;
    let seen = Cell::new(None);
    let ready = Cell::new(false);
    let clear = |pa, store| {
        seen.set(Some((pa, store)));
        ready.get()
    };
    let mut fill = |va| {
        let mut page = direct(va)?;
        page.write = Access::Deferred;
        Some(page)
    };
    machine(&mut fill, &clear, |cpu, b| {
        word(b, 0, 0x0c00_0004); // JAL 80000010
        word(b, 4, 0xa03f_0007); // SB ra, 7(r1)
        b.gpr[1] = START + 0x1000;
        let pending = cpu.run(b);
        assert_eq!(
            pending.exit,
            Exit::Publish {
                physical: 0x1007,
                store: true
            }
        );
        assert_eq!(seen.get(), Some((0x1000, true)));
        assert_eq!(
            (pending.retired, pending.data_fills, pending.left),
            (1, 0, -44)
        );
        assert_eq!(b.slot, Some((START, START + 16)));
        assert_eq!((b.written[0], b.ram[0x1007]), (0, 0));

        b.gpr[31] = 3;
        ready.set(true);
        b.single = true;
        let store = cpu.run(b);
        assert_eq!((store.retired, store.data_fills, store.left), (1, 1, -44));
        assert_eq!((b.written[0], b.ram[0x1007], b.hidden[0x803]), (2, 3, 1));
        assert_eq!((b.pc, b.slot), (START + 16, None));
    });
}

#[test]
fn mappings_are_local_and_can_be_replaced_after_restore() {
    use std::cell::Cell;
    let physical = Cell::new(0);
    let fills = Cell::new(0);
    let mut fill = |_| {
        fills.set(fills.get() + 1);
        Some(Page {
            physical: physical.get(),
            read: Access::Ready,
            write: Access::Ready,
        })
    };
    machine(&mut fill, &|_, _| true, |a, b| {
        let mut other = Interpreter::new(BYTES);
        word(b, 0, 0x2402_0001); // ADDIU r2, zero, 1
        word(b, 0x1000, 0x2402_0002); // ADDIU r2, zero, 2
        let mut fetch = |cpu: &mut Interpreter| {
            b.pc = 0; // translated guest page
            assert_eq!(cpu.run(b).retired, 1);
            b.gpr[2]
        };
        assert_eq!(fetch(a), 1);
        physical.set(0x1000);
        assert_eq!(fetch(&mut other), 2);
        physical.set(0);
        assert_eq!(fetch(a), 1);
        assert_eq!(fills.get(), 2);
        physical.set(0x1000);
        a.invalidate();
        assert_eq!(fetch(a), 2);
        assert_eq!(fills.get(), 3);
    });
}

#[test]
fn register_jump_rechecks_the_page_and_alignment_before_fetching() {
    let mut fill = |va| {
        let mut page = direct(va)?;
        if page.physical == 0x1000 {
            page.physical = 0x3000;
        }
        Some(page)
    };
    machine(&mut fill, &|_, _| true, |cpu, b| {
        word(b, 0, 0x0020_0008); // JR r1, followed by a NOP
        word(b, 0x3008, 0x2402_0007); // ADDIU r2, zero, 7
        b.fill_cost = 0;
        b.budget = 3;
        b.gpr[1] = START + 0x1008;
        assert_eq!(cpu.run(b).retired, 3);
        assert_eq!((b.gpr[2], b.pc), (7, START + 0x100c));
        for target in [START + 2, 0x8000_0008, START + BYTES as u64] {
            b.pc = START;
            b.gpr[1] = target;
            let result = cpu.run(b);
            assert_eq!((result.retired, result.exit, b.pc), (2, Exit::Step, target));
        }
    });
}

#[test]
fn cache_accepts_only_the_reference_operations() {
    // CACHE has no wait for the next word. Keep that word deferred.
    let mut fill = |va| {
        let mut page = direct(va)?;
        page.read = Access::Deferred;
        Some(page)
    };
    machine(&mut fill, &|pa, _| pa == 0, |cpu, b| {
        b.gpr[1] = START;
        b.pc = START + 4;
        // A real LW or SW here needs the following word for its wait.
        for transfer in [0x8c22_0000, 0xac22_0000] {
            word(b, 4, transfer);
            blocked(
                cpu.run(b),
                Exit::Publish {
                    physical: 8,
                    store: false,
                },
            );
            assert_eq!(b.pc, START + 4);
        }
        for op in (0..32).rev() {
            word(b, 4, 0xbc20_0000 | op << 16); // CACHE op, 0(r1)
            b.pc = START + 4;
            b.fetched.fill(0);
            b.data.fill(0);
            let result = cpu.run(b);
            // integer_ir::supported_cache_op, but for Index Load Tag, whose
            // TagLo the exact step sets. A cold line contributes no
            // dirty writeback. Even operations with no line change retire.
            let stalls = match op {
                1 | 0x11 | 0x15 | 0x19 => 4,
                0 | 9 | 0x10 | 0x18 => 5,
                8 | 0x0d => 6,
                0x14 => 0,
                _ => {
                    assert_eq!(b.pc, START + 4, "CACHE {op:#x}");
                    blocked(result, Exit::Step);
                    assert_eq!(*b.fetched, [0; 512]);
                    assert_eq!(*b.data, [0; 512]);
                    continue;
                }
            };
            assert_eq!(
                (result.exit, result.retired, result.fills),
                (Exit::Quantum, 1, 1)
            );
            assert_eq!((result.stalls, result.left), (stalls, -44 - stalls as i64));
            assert_eq!(b.pc, START + 8);
        }
    });
}

/// Physical line 1 is at the operand's index, where 0x201 can be too. Each
/// operation takes what it takes in the core's burst and leaves these records.
/// Create Dirty Exclusive records a changed line, where the exact engine leaves
/// a new line clean until a store.
#[test]
fn cache_operations_take_the_time_of_the_line_they_find() {
    const CHANGED: u32 = 1 << 30;
    let lines = [0, 1, 0x201, 1 | CHANGED, 0x201 | CHANGED];
    let left = |op, held| match op {
        0x01 | 0x09 => 0,
        0x0d => 1 | CHANGED,
        0x11 | 0x15 if held & !CHANGED == 1 => 0,
        0x19 if held & !CHANGED == 1 => 1,
        _ => held,
    };
    machine(&mut direct, &|_, _| true, |cpu, b| {
        b.gpr[1] = START;
        b.single = true;
        let mut run = |op: u32, fetched, held| {
            let cache = 0xbc20_0000 | op << 16; // CACHE op, 0(r1)
            // Another code line than the one that the operand names.
            word(b, 0x44, cache);
            b.pc = START + 0x44;
            b.fetched[2] = 3;
            b.fetched[0] = fetched;
            b.data[0] = held;
            let result = cpu.run(b);
            assert_eq!(result.retired, 1, "{op:#x}");
            assert!(crate::compile::max_stalls(cache) >= result.stalls as usize);
            (result.stalls as u32, b.data[0])
        };
        for (op, clocks) in cache_times::DATA {
            for (held, stalls) in lines.into_iter().zip(clocks) {
                assert_eq!(
                    run(op, 1, held),
                    (stalls, left(op, held)),
                    "{op:#x} on {held:#x}"
                );
            }
        }
        for (op, clocks) in cache_times::CODE {
            for (fetched, stalls) in lines.into_iter().zip(clocks) {
                assert_eq!(
                    run(op, fetched, 1 | CHANGED),
                    (stalls, 1 | CHANGED),
                    "{op:#x} on {fetched:#x}"
                );
            }
        }
    });
}

/// The rule of the core's fast engine: a store through cached KSEG0 keeps what
/// RDRAM holds until its line is written back or replaced, or a store through
/// another segment shows it.
#[test]
fn a_cached_store_keeps_the_old_line_until_it_is_written_back() {
    const CHANGED: u32 = 1 << 30;
    const KEPT: u32 = CHANGED | 1 << 29;
    const STORE: u32 = 0xac22_0800; // SW r2, 0x800(r1)
    let line = 0x81; // Physical 0x800.
    machine(&mut direct, &|_, _| true, |cpu, b| {
        b.single = true;
        b.gpr[2] = 0x2222_2222;
        for (cached_segment, word_after, base, left) in [
            (4, None, START, line | KEPT),
            (8, None, START, line | CHANGED),
            (4, Some(STORE), START, line | KEPT),
            (4, Some(STORE), START + 0x2000_0000, line | CHANGED),
            (4, Some(0x8c23_0800), START + 0x2000, 0x281), // LW, 8 KiB away
            (4, Some(0xbc21_0800), START, 0),
            (4, Some(0xbc2d_0800), START, line | KEPT),
            (4, Some(0xbc31_0800), START, 0),
            (4, Some(0xbc35_0800), START, 0),
            (4, Some(0xbc39_0800), START, line),
        ] {
            b.cached_segment = cached_segment;
            b.data[0x80] = 0;
            b.unwritten[0x80] = [0; 16];
            word(b, 0x800, 0x1111_1111);
            word(b, 0, STORE);
            (b.pc, b.gpr[1]) = (START, START);
            assert_eq!(cpu.run(b).retired, 1);
            if let Some(after) = word_after {
                word(b, 4, after);
                b.gpr[1] = base;
                assert_eq!(cpu.run(b).retired, 1);
            }
            assert_eq!(b.data[0x80], left, "{word_after:x?}");
            assert_eq!(b.ram[0x800..0x804], [0x22; 4]);
            let old = if cached_segment == 4 {
                [0x11; 4]
            } else {
                [0; 4]
            };
            assert_eq!(b.unwritten[0x80][..4], old);
        }
    });
}

/// The rule of the core's fast engine while the RSP runs behind the CPU: what
/// a store through another segment, a write-back or a replaced line lets out
/// is noted with the old bytes, oldest first. A full list refuses the first
/// two and drops all at the third.
#[test]
fn what_a_running_rsp_has_not_reached_is_listed_in_order() {
    const STORE: u32 = 0xac22_0800; // SW r2, 0x800(r1)
    const WRITE_BACK: u32 = 0xbc39_0800;
    const LOAD: u32 = 0x8c23_0800;
    const OTHER: u64 = START + 0x2000_0000;
    machine(&mut direct, &|_, _| true, |cpu, b| {
        b.single = true;
        b.rsp_runs = true;
        // Each word, its base, whether it runs, and the entries after it.
        for (posts, steps) in [
            (
                0,
                [
                    (STORE, START, true, vec![]),
                    (WRITE_BACK, START, true, vec![(0x80, 0x11)]),
                    (STORE, OTHER, true, vec![(0x80, 0x11)]),
                    (STORE, START, true, vec![(0x80, 0x11)]),
                    (LOAD, START + 0x2000, true, vec![(0x80, 0x11), (0x80, 0x22)]),
                ],
            ),
            (
                128,
                [
                    (STORE, OTHER, false, vec![(0, 0); 128]),
                    (STORE, START, true, vec![(0, 0); 128]),
                    (WRITE_BACK, START, false, vec![(0, 0); 128]),
                    (STORE, OTHER, false, vec![(0, 0); 128]),
                    (LOAD, START + 0x2000, true, vec![]),
                ],
            ),
        ] {
            *b.posts = posts;
            b.posted.fill(0);
            b.posted_old.fill([0; 16]);
            b.data[0x80] = 0;
            b.gpr[2] = 0x2222_2222;
            word(b, 0x800, 0x1111_1111);
            for (code, base, runs, entries) in steps {
                word(b, 0, code);
                (b.pc, b.gpr[1]) = (START, base);
                assert_eq!(cpu.run(b).retired, u64::from(runs), "{code:x} from {posts}");
                let found: Vec<_> = b.posted[..*b.posts as usize]
                    .iter()
                    .zip(&*b.posted_old)
                    .map(|(&line, old)| (line, old[0]))
                    .collect();
                assert_eq!(found, entries, "{code:x} from {posts}");
            }
        }
        b.rsp_runs = false;
        *b.posts = 0;
        word(b, 0, STORE);
        (b.pc, b.gpr[1]) = (START, OTHER);
        assert_eq!((cpu.run(b).retired, *b.posts), (1, 0));
    });
}

#[test]
fn unknown_cache_in_a_slot_stops_before_operand_translation() {
    let translated = std::cell::Cell::new(false);
    let mut fill = |va| {
        if va == 0x4000 {
            translated.set(true);
            return direct(START as u32);
        }
        direct(va)
    };
    machine(&mut fill, &|_, _| true, |cpu, b| {
        word(b, 0, 0x0c00_0008); // JAL to 80000020
        word(b, 4, 0xbc3f_0000); // CACHE 0x1f, 0(r1)
        b.gpr[1] = 0x4000;
        let result = cpu.run(b);
        assert_eq!(
            (result.exit, result.retired, result.left),
            (Exit::Step, 1, -44)
        );
        let slot = Some((START, START + 0x20));
        assert_eq!((b.pc, b.slot, b.gpr[31]), (START + 4, slot, START + 8));
        b.single = true;
        blocked(cpu.run(b), Exit::Step);
        assert_eq!((b.pc, b.slot), (START + 4, slot));
        assert!(!translated.get());
    });
}

#[test]
fn cop1_refusal_and_the_coarse_inexact_contract() {
    ordinary(|cpu, b| {
        word(b, 0, 0x4604_1083); // DIV.S f2, f2, f4
        word(b, 4, 0x4442_f800); // CFC1 r2, FCSR
        b.fpr[2] = 0x1234_5678_3f80_0000;
        b.fpr[4] = 0x4040_0000;
        for (enabled, control) in [
            (false, 0x0080_8020), // COP1 unusable
            (true, 0x0080_80a0),  // Inexact exception enabled
            (true, 0x0080_8021),  // round toward zero
        ] {
            b.cop1 = enabled;
            *b.fcsr = control;
            blocked(cpu.run(b), Exit::Step);
            assert_eq!(
                (b.fpr[2], *b.fcsr, b.pc),
                (0x1234_5678_3f80_0000, control, START)
            );
        }
        // Nearest binary32 to 1/3. Clear old causes, preserve the sticky
        // flag and condition. This contract omits the new Inexact.
        *b.fcsr = 0x0080_8020;
        let div = cpu.run(b);
        assert_eq!((div.retired, div.stalls, div.left), (1, 28, -72));
        assert_eq!((b.fpr[2], *b.fcsr), (0x3eaa_aaab, 0x0080_0020));
        b.inexact_missing = true;
        let read = cpu.run(b);
        assert_eq!((read.inexact_reads, b.gpr[2]), (1, 0x0080_0020));
    });
}
#[test]
fn m0_matches_the_reference_after_every_word_and_as_one_burst() {
    use pinch64_core::{Machine, PhysicalAddress, RunRequest, VirtualAddress};

    // Authored words and independently documented expectations from
    // cases/m0-integer-seed. Compare architecture, not the two clocks.
    let entry = 0xffff_ffff_a000_1000;
    for single in [true, false] {
        let mut reference =
            Machine::load_test_program(PhysicalAddress(0x1000), VirtualAddress(entry), M0).unwrap();
        ordinary(|cpu, b| {
            b.pc = entry;
            b.ram[0x1000..0x1000 + M0.len()].copy_from_slice(M0);
            b.single = single;
            b.budget = 1000;
            let count = if single { 1 } else { 69 };
            for _ in 0..69 / count {
                let reference_run = reference.run(RunRequest {
                    stop_at: None,
                    instruction_budget: count,
                    event_at: None,
                });
                assert_eq!(reference_run.retired, count);
                let run = cpu.run(b);
                assert_eq!(run.retired, count);
                if single {
                    assert_eq!(run.exit, Exit::Quantum);
                } else {
                    // Five 32-byte instruction lines, one 16-byte data
                    // line, one store/load wait. The last BEQ idles.
                    assert_eq!(run.exit, Exit::Idle);
                    assert_eq!(
                        (run.fills, run.data_fills, run.stalls, run.left),
                        (5, 1, 1, 666)
                    );
                }
                let guest = reference.observe_cpu();
                assert_eq!(b.pc, guest.pc.0);
                assert_eq!(
                    b.slot,
                    guest.delay_slot.map(|s| (s.branch_pc.0, s.resume_pc.0))
                );
                assert_eq!(b.gpr, guest.registers());
                assert_eq!(
                    &b.ram[0x2000..0x2010],
                    reference
                        .observe_bytes(PhysicalAddress(0x2000), 16)
                        .unwrap()
                );
            }
            assert_eq!((b.pc, b.gpr[10], b.gpr[11]), (entry + 0x84, 55, 10));
        });
    }
}
