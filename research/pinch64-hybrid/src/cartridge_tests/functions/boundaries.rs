// SPDX-License-Identifier: GPL-3.0-or-later

//! Small plans with known native and fallback retirements on each side of a change.

use super::{CODE, LOAD, Prepared, STOP, compare_fast, control, part, payload, prepare};
use crate::cartridge_tests::{CartridgeImage, cartridge, rsp};
use std::sync::Arc;

#[test]
fn a_mapped_return_rechecks_the_next_page_after_an_uncached_call() {
    // One plan line straddles 0x201000. The helper rewrites EntryLo1
    // while ra points at the first word of the second part.
    let function = [
        0x6909_0003, // LDL t1,3(t0)
        0x6d09_000a, // LDR t1,10(t0)
        0x0320_f809, // JALR ra,t9
        0x2610_0001,
        0xb109_0013, // SDL t1,19(t0)
        0xb509_001a, // SDR t1,26(t0)
        0x02e0_0008, // JR s7
        0x2631_0003,
    ];
    let helper = [
        0x4085_1800, // MTC0 a1,EntryLo1
        0x4200_0002, // TLBWI
        0x03e0_0008, // JR ra
        0x2652_0001,
    ];
    let mut words = vec![
        0x4080_6000,
        0x4080_0000,
        0x4080_2800, // Status, Index, PageMask
        0x3c04_0020,
        0x4084_5000,
        0x3484_0ff0, // EntryHi, a0 = mapped entry
        0x2405_0452,
        0x4085_1000, // even page at 0x11000
        0x2405_04d2,
        0x4085_1800, // odd page at 0x13000
        0x4200_0002,
        0x3c19_a001,
        0x3739_0100, // t9 = uncached helper
        0x3c08_8001, // merge data from the setup words
        0x2410_0000,
        0x2411_0000,
        0x2412_0000,
    ];
    let start = words.len();
    for frame in [0x13, 0x14, 0x13] {
        words.extend([0x2405_0012 | frame << 6, 0x0080_b809, 0]); // JALR s7,a0
    }
    let caller = part(LOAD + 4 * start as u32, &words[start..]);
    words.push(STOP);
    words.resize(64, 0);
    words.extend(helper);
    words.resize(0x1ff0 / 4, 0);
    words.extend(&function[..4]);
    words.resize(0x3000 / 4, 0);
    words.extend(&function[4..]);
    words.resize(0x4000 / 4, 0);
    words.extend(&function[4..]);
    *words.last_mut().unwrap() = 0x2631_0009; // different return slot
    let plan = [
        caller,
        part(0x0020_0ff0, &function),
        part(0xa001_0100, &helper),
    ]
    .join("\n");
    let mut m = control(&words);
    let mut c = payload(&words);
    c.set_cpu_functions(Some(Arc::new(Prepared::compile(&plan).unwrap())));
    compare_fast(&mut m, &mut c, start as u64, false);
    let mut compiled = 0;
    for (lap, sum) in [(1, 3), (2, 12), (3, 15)] {
        compare_fast(&mut m, &mut c, 7, false);
        assert_eq!(c.observe_cpu().pc.0, 0xffff_ffff_a001_0100);
        // Bytes 3..11 of the setup, assembled across a doubleword.
        assert_eq!(c.observe_cpu().register(9), Some(0x0040_8000_0040_8028));
        compiled += 7;
        assert_eq!(c.cpu_share().unwrap().compiled, compiled);
        compare_fast(&mut m, &mut c, 4, false);
        assert_eq!(c.observe_cpu().pc.0, 0x0020_1000);
        compiled += 2;
        assert_eq!(c.cpu_share().unwrap().compiled, compiled);
        compare_fast(&mut m, &mut c, 4, false);
        if lap != 2 {
            compiled += 4;
        }
        assert_eq!(c.cpu_share().unwrap().compiled, compiled);
        let cpu = c.observe_cpu();
        assert_eq!(cpu.register(16), Some(lap));
        assert_eq!(cpu.register(17), Some(sum));
        assert_eq!(cpu.register(18), Some(lap));
    }
}

#[test]
fn pending_break_at_status_mask_and_eret_matches_fast() {
    const STATUS: u32 = 0x408e_6000;
    const MI_MASK: u32 = 0xadab_000c;
    const ERET: u32 = 0x4200_0018;
    for gate in [STATUS, MI_MASK, ERET] {
        eprintln!("gate {gate:08x}");
        let mut words = rsp::setup(&[0x0000_000d]); // BREAK
        words.extend([
            0x3c0d_a430, // t5 = MI
            0x240e_0401, // IE and IP2
            if gate == MI_MASK {
                0x240b_0001
            } else {
                0x240b_0002
            },
            0xadab_000c, // mask SP for the MI case only
            0x240b_0002,
            match gate {
                STATUS => 0x240f_0400, // IE off
                ERET => 0x240f_0403,   // EXL
                _ => 0x240f_0401,
            },
            0x408f_6000,
            0x2410_0000,
            0x3c0f_8001,
            0x35ef_0098,
            0x408f_7000, // EPC points just past ERET
        ]);
        words.resize(32, 0);
        words.extend([
            0x240c_012d,
            0xad2c_0010, // launch with interrupt-on-break
            0x2610_0001,
            0x2610_0001,
            0x2610_0001,
            gate,
            0x2610_0001, // only MTC0 Status permits one further instruction
            0x2610_0001,
            STOP,
        ]);
        let mut m = control(&words);
        let mut c = payload(&words);
        c.set_cpu_functions(Some(prepare(LOAD + 128, &words[32..40])));
        let delay = u64::from(gate == STATUS);
        compare_fast(&mut m, &mut c, 38 + delay, true);
        assert_eq!(c.exception_registers().epc.0, CODE + 4 * (38 + delay));
        assert_eq!(c.observe_cpu().register(16), Some(3 + delay));
        // Launch and the gate step inside the plan. The Status delay
        // instruction also steps with delivery pending.
        let share = c.cpu_share().unwrap();
        assert_eq!((share.compiled, share.stepped_inside), (4, 2 + delay));
    }
}

#[test]
fn a_resumed_lesson_waits_for_the_original_return_slot() {
    // Two samples of the original KSEG1 function. Change only the slot
    // before loading the lesson, then put it back for the second call.
    let entry = 0xa001_0100;
    let function: [u32; 3] = [0x2610_0001, 0x03e0_0008, 0x2631_0003];
    let mut learner = pinch64_hybrid::learn::Learner::default();
    for field in 1..=2 {
        learner.sample(field, [((entry, function[0]), 1)]);
    }
    let mut ram = vec![0; 0x10100];
    ram.extend(function.into_iter().flat_map(u32::to_be_bytes));
    let lesson = learner.choose(&ram, 1, 16).pop().unwrap();
    assert_eq!(lesson.words, 3);
    let mut words = vec![
        0x2410_0000,
        0x2411_0000,
        0x3c08_a001,
        0x3508_0100,
        0x3c09_2631,
        0x3529_0009,
        0xad09_0008, // change ADDIU s1,s1,3 to ADDIU s1,s1,9
        0x0100_f809,
        0,
        0x3929_000a, // XORI t1,t1,10 restores 3
        0xad09_0008,
        0x0100_f809,
        0,
        STOP,
    ];
    words.resize(64, 0);
    words.extend(function);
    let digest = CartridgeImage::from_bytes(cartridge(&words))
        .unwrap()
        .sha256();
    let mut m = control(&words);
    let mut c = payload(&words);
    compare_fast(&mut m, &mut c, 7, false);
    crate::trial::resume_test_plan(digest, lesson.plan, &mut c);
    compare_fast(&mut m, &mut c, 5, false);
    assert_eq!(c.cpu_share().unwrap().compiled, 0);
    assert_eq!(c.observe_cpu().register(17), Some(9));
    compare_fast(&mut m, &mut c, 7, false);
    assert_eq!(c.cpu_share().unwrap().compiled, 3);
    assert_eq!(c.observe_cpu().register(17), Some(12));
}
