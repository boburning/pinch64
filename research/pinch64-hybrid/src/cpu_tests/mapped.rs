// SPDX-License-Identifier: GPL-3.0-or-later

//! Functions at addresses that go through the TLB. The base interpreter
//! runs the same authored words as the control.

use super::dispatch::prepared;
use super::*;
use std::cell::Cell;

const FIRST: u64 = 0x0040_0000;

fn install(b: &mut Burst<'_>, physical: usize, words: &[u32]) {
    for (i, &bits) in words.iter().enumerate() {
        word(b, physical + i * 4, bits);
    }
}

fn page(physical: u32) -> Option<Page> {
    Some(Page {
        physical,
        read: Access::Ready,
        write: Access::Ready,
    })
}

// Virtual neighbors, but the second page comes first in RAM.
fn apart(va: u32) -> Option<Page> {
    match va >> 12 {
        0x400 => page(0x5000),
        0x401 => page(0x3000),
        _ => direct(va),
    }
}

#[test]
fn a_loop_over_two_pages_matches_the_interpreter_at_every_budget_cut() {
    // Sum 1000 down to 1 through RAM. The branch that ends the first page
    // has its slot on the second. The compiler must read the low half of
    // the last ADDIU from RAM.
    let mut cpu = prepared(
        "00400ff0 240103e8,24020000,ac810000,10000001,8c830000,00431021,2421ffff,1420fffa,24a50000h,0000000d",
    );
    let (mut one, mut two) = (apart, apart);
    machine(&mut one, &|_, _| true, |base, reference| {
        machine(&mut two, &|_, _| true, |_, b| {
            fn initialize(guest: &mut Burst<'_>) {
                install(guest, 0x5ff0, &[0x2401_03e8, 0x2402_0000, 0xac81_0000]);
                install(guest, 0x5ffc, &[0x1000_0001]); // B to the second page
                let rest = [
                    0x8c83_0000,
                    0x0043_1021,
                    0x2421_ffff,
                    0x1420_fffa,
                    0x24a5_0002,
                    13,
                ];
                install(guest, 0x3000, &rest);
                guest.gpr[4] = START + 0x4000;
                guest.pc = FIRST + 0xff0;
            }
            initialize(reference);
            initialize(b);
            let (mut retired, mut compiled) = (0, 0);
            for i in 0..7003 {
                let budget = 1 + (i * 37 % 73);
                b.budget = budget;
                reference.budget = budget;
                let mut mixed = cpu.run(b);
                let native = std::mem::take(&mut mixed.native);
                assert_eq!(mixed, base.run(reference), "cut {i}");
                assert_eq!((b.pc, b.slot), (reference.pc, reference.slot));
                assert_eq!(b.gpr, reference.gpr);
                assert_eq!(b.fetched, reference.fetched);
                assert_eq!(b.data, reference.data);
                assert!(b.ram == reference.ram && b.hidden == reference.hidden);
                retired += mixed.retired;
                compiled += native.retired;
                if mixed.exit == Exit::Step {
                    assert!(native.step_inside);
                    break;
                }
            }
            // Only the pair across the pages is interpreted.
            assert_eq!((retired, compiled), (7002, 5002));
            assert_eq!((b.pc, b.gpr[2]), (FIRST + 0x1014, 500_500));
            assert_eq!(b.gpr[5], 2000);
        });
    });
}

#[test]
fn a_store_through_another_address_leaves_the_block_before_the_next_word() {
    let mut cpu = prepared("00400000 ac225004,8c230000,0000000d");
    let mut fill = apart;
    machine(&mut fill, &|_, _| true, |_, b| {
        install(b, 0x5000, &[0xac22_5004, 0x8c23_0000, 13]);
        b.gpr[1] = START;
        b.gpr[2] = 0x2403_0007; // ADDIU r3, zero, 7 replaces the LW.
        b.pc = FIRST;
        b.budget = 256;
        let run = cpu.run(b);
        assert_eq!((run.exit, run.retired), (Exit::Step, 2));
        assert_eq!((run.native.retired, b.gpr[3]), (1, 7));
    });
}

#[test]
fn every_entry_follows_the_live_translation() {
    let mut cpu = prepared("00400000 24020000h,2442000a,0000000d");
    let now = Cell::new(page(0x5000));
    let mut fill = |va: u32| {
        if va >> 12 == 0x400 {
            now.get()
        } else {
            direct(va)
        }
    };
    machine(&mut fill, &|_, _| false, |_, b| {
        install(b, 0x5000, &[0x2402_0001, 0x2442_000a, 13]);
        install(b, 0x6000, &[0x2402_0002, 0x2442_000a, 13]);
        install(b, 0x7000, &[0x2402_0003, 0x2442_0014, 13]); // adds 20
        for (physical, sum, compiled) in [
            (0x5000, 11, 2),
            (0x6000, 12, 2), // The free half comes from the new page.
            (0x7000, 23, 0),
            (0x5000, 11, 2),
        ] {
            now.set(page(physical));
            cpu.invalidate();
            b.pc = FIRST;
            b.budget = 256;
            let run = cpu.run(b);
            assert_eq!((run.exit, run.retired), (Exit::Step, 2));
            assert_eq!((run.native.retired, b.gpr[2]), (compiled, sum));
            // The last word is on the same line as the others.
            assert_eq!(b.fetched[0], (physical >> 5) + 1);
            let translate = |_| Some(physical);
            let inside = cpu.covers_step(FIRST + 8, b.ram, translate, |_| true);
            assert_eq!(inside, compiled != 0);
        }
        assert!(!cpu.covers_step(FIRST, b.ram, |_| None, |_| true));
        // Never ask about a page that is not in RAM.
        let outside = |_| Some(BYTES as u32);
        assert!(!cpu.covers_step(FIRST, b.ram, outside, |_| panic!()));
        assert!(!cpu.covers_step(FIRST, b.ram, |_| Some(0x5000), |_| false));

        // Wait for output that the entry check itself never asks for.
        now.set(page(0x5000).map(|page| Page {
            read: Access::Deferred,
            ..page
        }));
        cpu.invalidate();
        b.pc = FIRST;
        let held = cpu.run(b);
        assert_eq!((held.retired, held.native.calls), (0, 0));
        let publish = Exit::Publish {
            physical: 0x5000,
            store: false,
        };
        assert_eq!(held.exit, publish);

        // No translation, a page outside RAM, and an address that is not
        // sign-extended.
        for (translation, pc) in [
            (None, FIRST),
            (page(BYTES as u32), FIRST),
            (page(0x5000), FIRST | 1 << 32),
        ] {
            now.set(translation);
            cpu.invalidate();
            b.pc = pc;
            let refused = cpu.run(b);
            assert_eq!((refused.exit, refused.retired), (Exit::Step, 0));
            assert_eq!((refused.native.calls, b.pc), (0, pc));
        }
    });
}

#[test]
fn the_ends_of_the_mapped_segments_keep_the_full_next_pc() {
    // The words after both ends are ready to run by mistake. 0x80000000 is
    // no valid PC in the low half of the address space, and the top wraps
    // to an unmapped page.
    for (start, words, end, compiled) in [
        (0x7fff_fff8, [0x2402_0001, 0x2403_0002], 0x8000_0000, 0),
        (START | 0x7fff_fff8, [0x2402_0001, 0x2403_0002], 0, 2),
        (START | 0x7fff_fff8, [0x1040_0002, 0x2403_0002], 4, 2), // BEQ
    ] {
        let plan = format!("{:08x} {:08x},{:08x}", start as u32, words[0], words[1]);
        // Only a plan with something to compile is accepted.
        let mut cpu = prepared(&format!("80010000 00000000\n{plan}"));
        let edge = |va: u32| match va >> 12 {
            0x7ffff | 0xfffff => page(0x5000),
            _ => direct(va),
        };
        let (mut one, mut two) = (edge, edge);
        machine(&mut one, &|_, _| true, |base, reference| {
            machine(&mut two, &|_, _| true, |_, b| {
                fn initialize(guest: &mut Burst<'_>, words: &[u32], pc: u64) {
                    install(guest, 0x5ff8, words);
                    install(guest, 0, &[0x2404_0003, 13]);
                    guest.pc = pc;
                    guest.budget = 256;
                }
                initialize(reference, &words, start);
                initialize(b, &words, start);
                let mut mixed = cpu.run(b);
                let native = std::mem::take(&mut mixed.native);
                assert_eq!(mixed, base.run(reference));
                assert_eq!((b.pc, b.slot, b.gpr[4]), (end, None, 0));
                assert_eq!(b.gpr, reference.gpr);
                assert_eq!((mixed.retired, native.retired), (2, compiled));
            });
        });
    }
}
