// SPDX-License-Identifier: GPL-3.0-or-later

//! Plans that another thread compiles, whenever they arrive.

use super::*;
use crate::rsp::blocks::background::RspProgram;
use std::collections::BTreeSet;
use std::time::{Duration, Instant};

const ADDIU: u32 = 0x2421_0001; // addiu r1, r1, 1

fn in_background() -> Blocks {
    let mut blocks = enabled();
    blocks.compile_in_background().unwrap();
    blocks
}

/// Take what the thread sends until `answers` have arrived in all.
fn receive(blocks: &mut Blocks, answers: usize) {
    let received = |blocks: &Blocks| blocks.compilation.background.as_ref().unwrap().received();
    let asked = Instant::now();
    while received(blocks) < answers {
        assert!(asked.elapsed() < Duration::from_secs(60), "no answer");
        blocks.receive();
        std::thread::yield_now();
    }
    assert_eq!(received(blocks), answers);
}

fn program_of(words: &[u32], starts: &[u16]) -> RspProgram {
    RspProgram {
        words: (0..).step_by(4).zip(words.iter().copied()).collect(),
        starts: starts.iter().copied().collect(),
    }
}

#[test]
fn blocks_match_the_interpreter_whenever_their_plans_arrive() {
    let mut blocks = in_background();
    // At first most plans arrive too late, or between two windows.
    for _ in 0..2 {
        for seed in 0..100 {
            compare_cold_and_hot(seed, &mut blocks);
        }
        while blocks.compilation.background.as_ref().unwrap().waits() {
            blocks.receive();
            std::thread::yield_now();
        }
    }
    let stats = blocks.stats();
    assert!(stats.runs > 1000, "{stats:?}");
    assert!(stats.promotions > 10, "{stats:?}");
    // The thread that runs the guest compiled nothing.
    assert_eq!(stats.compilation_ns, 0);
}

#[test]
fn a_block_waits_for_its_plan_and_then_runs() {
    let mut rsp = loaded(&[ADDIU, ADDIU, BREAK], 0);
    let mut blocks = in_background();
    assert_eq!(rsp.try_block(&mut blocks, 9), None);
    receive(&mut blocks, 1);
    assert_eq!(rsp.registers[1], 0);
    assert!(rsp.try_block(&mut blocks, 9).is_some());
    assert_eq!(rsp.registers[1], 2);
    assert_eq!(blocks.stats().compiled, 1);
}

#[test]
fn a_program_seen_elsewhere_needs_no_wait() {
    // The branch at 4 goes to 16. Its slot is at 8, BREAK stops at 24.
    let words = [ADDIU, 0x1400_0002, ADDIU, BREAK, ADDIU, ADDIU, BREAK, BREAK];
    let mut blocks = in_background();
    blocks.expect_program(program_of(&words, &[0]));
    // From 0 and from 16, then from 4, where a clock window can end. One
    // word alone is no block.
    receive(&mut blocks, 3);
    for pc in [0, 16, 4] {
        let mut rsp = loaded(&words, pc);
        assert!(rsp.try_block(&mut blocks, 9).is_some(), "from {pc}");
    }
    assert_eq!(blocks.stats().compiled, 3);
}

#[test]
fn a_plan_made_ahead_is_the_larger_one() {
    // vmudh $v1, $v2, $v3, which the first plan leaves to the core. The last
    // one pairs with BREAK, so the block holds the first two.
    let words = [0x4a03_1047, 0x4a03_1047, 0x4a03_1047, BREAK];
    let calls = |ahead: bool| {
        let mut blocks = in_background();
        let mut rsp = loaded(&words, 0);
        if ahead {
            blocks.expect_program(program_of(&words, &[0]));
            receive(&mut blocks, 2);
        } else {
            assert_eq!(rsp.try_block(&mut blocks, 9), None);
            receive(&mut blocks, 1);
        }
        assert!(rsp.try_block(&mut blocks, 9).is_some());
        assert_eq!(blocks.stats().promotions, 0);
        blocks.stats().interpreted
    };
    assert_eq!(calls(false), 2);
    assert_eq!(
        calls(true),
        if pinch64_native::rsp::Vector::SUPPORTED {
            0
        } else {
            2
        }
    );
}

#[test]
fn a_linking_plan_made_ahead_returns_to_its_own_address() {
    let mut words = vec![0; 0x40];
    words.extend([0x0c00_0010, ADDIU]); // 0x100: jal 0x40
    let mut blocks = in_background();
    let mut program = program_of(&words, &[0x100]);
    program.words.retain(|&pc, _| pc >= 0x100);
    blocks.expect_program(program);
    receive(&mut blocks, 1);
    let mut rsp = loaded(&words, 0x100);
    assert!(rsp.try_block(&mut blocks, 9).is_some());
    assert_eq!(rsp.registers[31], 0x108);
}

#[test]
fn a_program_is_searched_past_what_stops_its_blocks() {
    let program = program_of(
        &[
            ADDIU,
            ADDIU,
            ADDIU,
            MTC0_SEMAPHORE,
            0x0c00_0008, // jal 0x20
            ADDIU,
            ADDIU, // 0x18, where the call returns to
            ADDIU,
            0x03e0_0008, // jr r31
            ADDIU,
        ],
        &[0],
    );
    let found = program.spans().map(|spans| {
        let lengths = spans.into_iter().map(|(start, words)| (start, words.len()));
        lengths.collect::<BTreeSet<_>>()
    });
    // From 0 up to MTC0, with and without its last word, which may pair with
    // it, the call after it, where that returns to and what it calls.
    let reached = [(0, 2), (0, 3), (0x10, 2), (0x18, 4), (0x20, 2)];
    // From every other word that two words follow before the block ends.
    let inside = [(4, 2), (0x14, 5), (0x1c, 3)];
    assert_eq!(found, [BTreeSet::from(reached), BTreeSet::from(inside)]);
}

#[test]
fn a_linking_plan_is_kept_apart_by_its_address() {
    let call = [0x0c00_0010, ADDIU]; // jal 0x40
    let mut blocks = in_background();
    let starts = [0u16, 0x100].map(|pc| {
        let mut words = vec![0; usize::from(pc) / 4];
        words.extend(call);
        (pc, loaded(&words, pc))
    });
    // Both plans are made before either is taken.
    for (_, start) in &starts {
        assert_eq!(start.clone().try_block(&mut blocks, 9), None);
    }
    receive(&mut blocks, 2);
    for (pc, start) in starts {
        let mut rsp = start.clone();
        assert!(rsp.try_block(&mut blocks, 9).is_some());
        assert_eq!(rsp.registers[31], u32::from(pc) + 8);
        same_window(&start, &mut blocks, 0, 9);
    }
}

#[test]
fn a_discarded_cache_forgets_plans_that_nothing_took() {
    let mut rsp = loaded(&[ADDIU, ADDIU, BREAK], 0);
    let mut blocks = in_background();
    assert_eq!(rsp.try_block(&mut blocks, 9), None);
    // The plan is made, but not taken yet.
    let answered = |blocks: &Blocks| {
        blocks
            .compilation
            .background
            .as_ref()
            .unwrap()
            .has_answers()
    };
    while !answered(&blocks) {
        std::thread::yield_now();
    }
    blocks.set_enabled(false);
    blocks.set_enabled(true);
    receive(&mut blocks, 1);
    // It is asked for again, and arrives.
    assert_eq!(rsp.try_block(&mut blocks, 9), None);
    receive(&mut blocks, 2);
    assert!(rsp.try_block(&mut blocks, 9).is_some());
}
