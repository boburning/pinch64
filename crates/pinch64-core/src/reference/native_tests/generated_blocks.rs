// SPDX-License-Identifier: GPL-3.0-or-later

//! Fixed-seed generated hot loops for the native block engine.
//!
//! Each case draws a loop body from the families that the block decoder
//! accepts, plus a few words it refuses so that blocks also end early.
//! After the head passes the compilation threshold, many short requests
//! and event cuts compare the native engine with stepped integer IR.
//! Agreement shows that generated code keeps the shared semantics and
//! precise exits. It is not evidence about hardware.
//!
//! A second family runs the same loops from TLB-mapped pages, with data
//! reached through generated mappings. It compares the resident path's
//! translation, permission and cache choices, and the faults it leaves to
//! stepping. Native blocks also run mapped code, with every word checked
//! through the live translation at each entry, and serve its mapped loads
//! and stores.
//!
//! A third family runs the KSEG0 loops with the Count/Compare timer
//! interrupt enabled. Timer ticks then fall within spans that block,
//! region and resident runs would otherwise cover, so their deadlines
//! must stop before each tick.
//!
//! A fourth family flips FR, CU1 or both with MTC0 Status inside the
//! KSEG0 loops. Blocks compiled under one setting then run under the
//! other, and COP1 words fault with CU1 clear.
//!
//! A fifth family draws bodies that the loop region decoder accepts:
//! integer work, word products and word loads and stores through s0
//! within one span, which may cross a cached line.
//!
//! A sixth family splits the hot block at an early conditional branch on
//! a loop counter. Its taken side runs less often than half the time, so
//! the block guards the branch and compiles the taken side as an
//! alternate span. Both sides leave through a shared tail rather than
//! repeating the block.
//!
//! A seventh family calls small generated functions: straight work,
//! diamonds on a counter that merge again, counted inner loops, nesting
//! of both, ordinary and likely branches, and a final `jr ra`. Native
//! blocks cover such functions with alternates that rejoin planned words.

use proptest::prelude::*;
use proptest::test_runner::{Config, RngAlgorithm, RngSeed, TestCaseError, TestRunner};

use super::{LOOP_PC, Machine, NativeCpu, RunRequest, boot_payload_at, budget, copy};
use sha2::{Digest, Sha256};
use std::cell::Cell;

use crate::{
    ExecutionExit, GuestTime, PhysicalAddress, VirtualAddress,
    dcache::{self, DataCache},
    hidden_rdram::Rdram,
    reference::{
        native::{
            ALTERNATE_EXITS, COUNTED_REJOINS, LINE_ITERATIONS, REGION_ITERATIONS, REJOIN_ENTRIES,
        },
        resident::{MAPPED_DATA, MAPPED_RETIRED},
    },
    tlb::{Tlb, TlbOperation},
};

const CASES: u32 = 48;
const MAX_BODY: usize = 20;
// s0 and s1 view overlapping RAM, cached and uncached, at offsets
// below 0x88.
const CACHED_BASE: u64 = 0xffff_ffff_8000_2400;
const UNCACHED_BASE: u64 = 0xffff_ffff_a000_2440;
const WINDOW: std::ops::Range<usize> = 0x2400..0x24c8;
const HANDLER: [u32; 5] = [
    0x401a_7000, // mfc0 k0, EPC
    0x275a_0004, // addiu k0, k0, 4
    0x409a_7000, // mtc0 k0, EPC
    0,
    0x4200_0018, // eret
];
const WORK: [u32; 8] = [8, 9, 10, 11, 12, 13, 14, 15];
// The split family's longest layout: a head of at most 2 + 4 words, a
// fallthrough of at most 14 + 2, an alternate of at most 12 + 2 and the
// shared tail. Either side can be the longer one.
const SPLIT_WORDS: usize = 6 + 16 + 14 + 2;
// The timer family's handler: set Compare `delta` increments past the
// Count it reads on an interrupt, and skip the faulting word on any
// other exception.
fn timer_handler(delta: u16) -> [u32; 13] {
    let rearm = [
        0x401a_6800, // mfc0 k0, Cause
        0x335a_007c, // andi k0, k0, 0x7c
        0x1740_0005, // bnez k0, HANDLER
        0,
        0x401a_4800,                    // mfc0 k0, Count
        0x275a_0000 | u32::from(delta), // addiu k0, k0, delta
        0x409a_5800,                    // mtc0 k0, Compare
        0x4200_0018,                    // eret
    ];
    let mut words = [0; 13];
    words[..8].copy_from_slice(&rearm);
    words[8..].copy_from_slice(&HANDLER);
    words
}
// IE and IM7, the timer line.
const TIMER_ENABLE: u32 = 0x8001;
// The mapped family enters its code through k1 from LOOP_PC.
const TRAMPOLINE: [u32; 2] = [
    0x0360_0008, // jr k1
    0,
];
// Mapped code spans an even and an odd page at unrelated frames.
const CODE_VA: u64 = 0x0040_0000;
const CODE_FRAMES: [u32; 2] = [0x0010_0000, 0x0010_5000];
// s0 and s1 reach the window through these two pairs. The three tags use
// different slots of the remembered TLB lookups.
const DATA_VA: [u64; 2] = [0x0060_2000, 0x0080_4000];
const WINDOW_FRAME: u32 = 0x2000;
const SPARE_FRAME: u32 = 0x7000;
const ASID: u64 = 0x2a;
const FR: u32 = 1 << 26;
const CU1: u32 = 1 << 29;
// The status family keeps Status in k1 and the bits it flips in gp.
const TOGGLE: [u32; 2] = [
    0x037c_d826, // xor k1, k1, gp
    0x409b_6000, // mtc0 k1, Status
];

fn special(rs: u32, rt: u32, rd: u32, sa: u32, funct: u32) -> u32 {
    rs << 21 | rt << 16 | rd << 11 | sa << 6 | funct
}

fn immediate(op: u32, rs: u32, rt: u32, value: u16) -> u32 {
    op << 26 | rs << 21 | rt << 16 | u32::from(value)
}

/// One instruction of a loop body. Branches carry their forward distance
/// so that the body can keep every target and slot inside the loop.
#[derive(Clone, Debug)]
enum Op {
    Word(u32),
    Branch { word: u32, skip: u16 },
}

fn source() -> impl Strategy<Value = u32> {
    prop_oneof![8 => prop::sample::select(WORK.to_vec()), 1 => Just(0), 1 => Just(16)]
}

fn output() -> impl Strategy<Value = u32> {
    prop_oneof![12 => prop::sample::select(WORK.to_vec()), 1 => Just(0)]
}

fn alu() -> impl Strategy<Value = u32> {
    let register = (
        prop::sample::select(vec![
            0x21, 0x23, 0x24, 0x25, 0x26, 0x27, 0x2a, 0x2b, 0x2d, 0x2f, // addu .. dsubu
            0x04, 0x06, 0x07, 0x14, 0x16, 0x17, // variable shifts
            0x20, 0x22, 0x2c, 0x2e, // checked add, sub, dadd, dsub
        ]),
        source(),
        source(),
        output(),
    )
        .prop_map(|(funct, rs, rt, rd)| special(rs, rt, rd, 0, funct));
    let shift = (
        prop::sample::select(vec![0x00, 0x02, 0x03, 0x38, 0x3a, 0x3b, 0x3c, 0x3e, 0x3f]),
        source(),
        output(),
        0..32u32,
    )
        .prop_map(|(funct, rt, rd, sa)| special(0, rt, rd, sa, funct));
    let constant = (
        // addi, addiu, slti, sltiu, andi, ori, xori, lui, daddi, daddiu
        prop::sample::select(vec![
            0x08, 0x09, 0x0a, 0x0b, 0x0c, 0x0d, 0x0e, 0x0f, 0x18, 0x19,
        ]),
        source(),
        output(),
        any::<u16>(),
    )
        .prop_map(|(op, rs, rt, value)| immediate(op, rs, rt, value));
    prop_oneof![register, shift, constant]
}

// Trapping arithmetic often enough that some compiled passes overflow.
fn checked() -> impl Strategy<Value = u32> {
    prop_oneof![
        (
            prop::sample::select(vec![0x20, 0x22, 0x2c, 0x2e]),
            source(),
            source(),
            output()
        )
            .prop_map(|(funct, rs, rt, rd)| special(rs, rt, rd, 0, funct)),
        (
            prop::sample::select(vec![0x08, 0x18]),
            source(),
            output(),
            any::<u16>()
        )
            .prop_map(|(op, rs, rt, value)| immediate(op, rs, rt, value)),
    ]
}

fn memory() -> impl Strategy<Value = u32> {
    // (opcode, alignment). LWL/LWR and byte accesses take any offset.
    let widths = prop::sample::select(vec![
        (0x20, 1),
        (0x24, 1),
        (0x21, 2),
        (0x25, 2),
        (0x23, 4),
        (0x27, 4),
        (0x37, 8), // loads
        (0x22, 1),
        (0x26, 1), // lwl, lwr
        (0x28, 1),
        (0x29, 2),
        (0x2b, 4),
        (0x3f, 8), // stores
    ]);
    (
        widths,
        prop_oneof![5 => Just(16u32), 1 => Just(17)],
        prop::sample::select(WORK.to_vec()),
        0..0x80u16,
    )
        .prop_map(|((op, align), base, rt, offset)| immediate(op, base, rt, offset & !(align - 1)))
}

fn cop1(fmt: u32, ft: u32, fs: u32, fd: u32, funct: u32) -> u32 {
    0x4400_0000 | fmt << 21 | ft << 16 | fs << 11 | fd << 6 | funct
}

fn fpr() -> impl Strategy<Value = u32> {
    0..16u32
}

/// With FR clear, the reference stops on a doubleword compare with an
/// odd source register. No other form is refused.
fn even_compare_sources(word: u32) -> u32 {
    let double_compare = word >> 21 == 0x231 && word & 0x30 == 0x30;
    if double_compare {
        word & !(1 << 16 | 1 << 11)
    } else {
        word
    }
}

// Arithmetic, conversion and comparison in each format, moves to and
// from GPRs and the control register, and loads and stores.
fn floating() -> impl Strategy<Value = u32> {
    let arithmetic = (
        prop::sample::select(vec![16, 17]),
        prop::sample::select(vec![0, 1, 2, 3, 4, 5, 6, 7]),
        fpr(),
        fpr(),
        fpr(),
    )
        .prop_map(|(fmt, funct, ft, fs, fd)| cop1(fmt, ft, fs, fd, funct));
    // From S and D: round, trunc, ceil and floor to L and W, and cvt.s,
    // .d, .w and .l. From W and L: cvt.s and cvt.d.
    let convert = prop_oneof![
        (
            prop::sample::select(vec![16, 17]),
            prop::sample::select(vec![8, 9, 10, 11, 12, 13, 14, 15, 32, 33, 36, 37]),
        ),
        (
            prop::sample::select(vec![20, 21]),
            prop::sample::select(vec![32, 33])
        ),
    ];
    let convert =
        (convert, fpr(), fpr()).prop_map(|((fmt, funct), fs, fd)| cop1(fmt, 0, fs, fd, funct));
    let compare = (prop::sample::select(vec![16, 17]), 48..64u32, fpr(), fpr())
        .prop_map(|(fmt, funct, ft, fs)| cop1(fmt, ft, fs, 0, funct));
    let transfer = (
        // mfc1, dmfc1, mtc1, dmtc1
        prop::sample::select(vec![0, 1, 4, 5]),
        prop::sample::select(WORK.to_vec()),
        fpr(),
    )
        .prop_map(|(rs, rt, fs)| cop1(rs, rt, fs, 0, 0));
    // cfc1 and ctc1 of FCSR. A written enable can trap at once.
    let control = (
        prop::sample::select(vec![2, 6]),
        prop::sample::select(WORK.to_vec()),
    )
        .prop_map(|(rs, rt)| cop1(rs, rt, 31, 0, 0));
    let memory = (
        prop::sample::select(vec![(0x31, 4), (0x35, 8), (0x39, 4), (0x3d, 8)]),
        prop_oneof![5 => Just(16u32), 1 => Just(17)],
        fpr(),
        0..0x80u16,
    )
        .prop_map(|((op, align), base, ft, offset)| immediate(op, base, ft, offset & !(align - 1)));
    prop_oneof![
        6 => arithmetic,
        3 => convert,
        2 => compare,
        2 => transfer,
        1 => control,
        2 => memory,
    ]
}

fn product() -> impl Strategy<Value = u32> {
    prop_oneof![
        (prop::sample::select(vec![0x18, 0x19]), source(), source())
            .prop_map(|(funct, rs, rt)| special(rs, rt, 0, 0, funct)),
        (prop::sample::select(vec![0x10, 0x12]), output())
            .prop_map(|(funct, rd)| special(0, 0, rd, 0, funct)),
    ]
}

// Count and Status reads, accepted by the decoder in limited positions.
fn cop0_read() -> impl Strategy<Value = u32> {
    (
        prop::sample::select(vec![9, 12]),
        prop::sample::select(WORK.to_vec()),
    )
        .prop_map(|(rd, rt)| 0x4000_0000 | rt << 16 | rd << 11)
}

// Words the block decoder refuses: div, divu, dmult, mthi, swl and swr.
fn refused() -> impl Strategy<Value = u32> {
    prop_oneof![
        (
            prop::sample::select(vec![0x1a, 0x1b, 0x1c, 0x11]),
            source(),
            source()
        )
            .prop_map(|(funct, rs, rt)| special(rs, rt, 0, 0, funct)),
        (
            prop::sample::select(vec![0x2a, 0x2e]),
            prop::sample::select(WORK.to_vec()),
            0..0x80u16
        )
            .prop_map(|(op, rt, offset)| immediate(op, 16, rt, offset)),
    ]
}

fn branch() -> impl Strategy<Value = Op> {
    // beq, bne, blez, bgtz and their likely forms. REGIMM bltz, bgez,
    // bltzl, bgezl.
    let compare = (
        prop::sample::select(vec![0x04, 0x05, 0x06, 0x07, 0x14, 0x15, 0x16, 0x17]),
        source(),
        source(),
    )
        .prop_map(|(op, rs, rt)| match op {
            0x06 | 0x07 | 0x16 | 0x17 => immediate(op, rs, 0, 0),
            _ => immediate(op, rs, rt, 0),
        });
    let regimm = (prop::sample::select(vec![0, 1, 2, 3]), source())
        .prop_map(|(rt, rs)| immediate(0x01, rs, rt, 0));
    // bc1f, bc1t, bc1fl, bc1tl
    let cop1 = (0..4u32).prop_map(|kind| 0x4500_0000 | kind << 16);
    (prop_oneof![3 => compare, 1 => regimm, 1 => cop1], 1..4u16)
        .prop_map(|(word, skip)| Op::Branch { word, skip })
}

/// Regions refuse checked arithmetic. Use the unchecked form.
fn unchecked(word: u32) -> u32 {
    match (word >> 26, word & 0x3f) {
        (0, 0x20 | 0x22 | 0x2c | 0x2e) => word | 1,
        (0x08 | 0x18, _) => word | 1 << 26,
        _ => word,
    }
}

// Word loads and stores through s0 within one 16-byte span. It crosses
// into the next D-cache line when s0 starts inside a line.
fn line_access() -> impl Strategy<Value = u32> {
    (
        prop::sample::select(vec![0x23, 0x2b]),
        prop::sample::select(WORK.to_vec()),
        0..4u16,
    )
        .prop_map(|(op, rt, word)| immediate(op, 16, rt, 4 * word))
}

fn region_op() -> impl Strategy<Value = Op> {
    prop_oneof![
        8 => alu().prop_map(|word| Op::Word(unchecked(word))),
        4 => line_access().prop_map(Op::Word),
        1 => product().prop_map(Op::Word),
    ]
}

fn op() -> impl Strategy<Value = Op> {
    prop_oneof![
        12 => alu().prop_map(Op::Word),
        2 => checked().prop_map(Op::Word),
        6 => memory().prop_map(Op::Word),
        2 => product().prop_map(Op::Word),
        4 => floating().prop_map(Op::Word),
        1 => branch(),
    ]
}

// A refused word, or a Count read after a block's first word, ends the
// block early. A Status read is accepted anywhere. Insert at most one,
// after enough words that the prefix before it can still compile.
fn stopper() -> impl Strategy<Value = Option<(usize, u32)>> {
    prop::option::weighted(0.4, (6..MAX_BODY, prop_oneof![cop0_read(), refused()]))
}

/// Encode a loop body followed by its backedge and slot. A branch keeps
/// its target and slot inside the body, so a last-word branch becomes a
/// NOP, and a branch is never placed in another slot.
fn encode(ops: &[Op], slot: u32) -> Vec<u32> {
    let mut words = Vec::with_capacity(ops.len() + 2);
    let mut previous_branch = false;
    for (i, op) in ops.iter().enumerate() {
        let word = match *op {
            Op::Branch { word, skip } if !previous_branch => {
                // The target i + 1 + skip may be the backedge itself.
                let skip = skip.min((ops.len() - i - 1) as u16);
                previous_branch = skip != 0;
                if skip == 0 { 0 } else { word | u32::from(skip) }
            }
            Op::Branch { .. } => {
                previous_branch = false;
                0
            }
            Op::Word(word) => {
                previous_branch = false;
                word
            }
        };
        words.push(word);
    }
    let back = -(words.len() as i32 + 1);
    words.push(0x1000_0000 | (back as u32 & 0xffff));
    words.push(slot);
    // After a fault in the backedge slot the handler resumes in the slot
    // without the branch. Return to the loop from there too.
    let back = -(words.len() as i32 + 1);
    words.push(0x1000_0000 | (back as u32 & 0xffff));
    words.push(0);
    words
}

// Straight words for the split family: no branches or stoppers, so
// each side runs to its exit.
fn split_op() -> impl Strategy<Value = u32> {
    prop_oneof![
        12 => alu(),
        2 => checked(),
        6 => memory(),
        2 => product(),
        4 => floating(),
    ]
}

#[derive(Clone, Debug)]
struct Split {
    head: Vec<u32>,
    // The taken side runs on one pass in `mask + 1`.
    mask: u16,
    likely: bool,
    slot: u32,
    fallthrough: Vec<u32>,
    alternate: Vec<u32>,
}

fn split() -> impl Strategy<Value = Split> {
    (
        prop::collection::vec(alu().prop_map(unchecked), 0..=2),
        prop::sample::select(vec![3u16, 7, 15]),
        prop::bool::weighted(0.1),
        alu().prop_map(unchecked),
        prop::collection::vec(split_op(), 2..=14),
        prop::collection::vec(split_op(), 2..=12),
    )
        .prop_map(|(head, mask, likely, slot, fallthrough, alternate)| Split {
            head,
            mask,
            likely,
            slot,
            fallthrough,
            alternate,
        })
}

/// Lay out the split family's loop: the head counts passes in s2 and
/// branches on its low bits to the alternate side. Each side ends with a
/// branch to the tail, which returns to the head through s4. A direct
/// return would join the tail to the head as one repeating block, which
/// keeps no alternate span. Faults come only from body words, so the
/// handler resumes on the same side.
fn encode_split(split: &Split) -> Vec<u32> {
    const TO_TAIL: u32 = 0x1000_0000;
    let mut words = split.head.clone();
    words.push(0x2652_0001); // addiu s2, s2, 1
    words.push(0x3253_0000 | u32::from(split.mask)); // andi s3, s2, mask
    let branch = words.len();
    // beq s3, zero, alternate; or beql, which annuls a fallthrough slot.
    words.push(if split.likely {
        0x5260_0000
    } else {
        0x1260_0000
    });
    words.push(split.slot);
    let mut tails = Vec::new();
    let mut side = |words: &mut Vec<u32>, body: &[u32]| {
        words.extend_from_slice(body);
        tails.push(words.len());
        words.extend([TO_TAIL, 0]);
    };
    side(&mut words, &split.fallthrough);
    let alternate = words.len();
    side(&mut words, &split.alternate);
    let tail = words.len();
    words.extend([0x0280_0008, 0]); // jr s4
    words[branch] |= (alternate - branch - 1) as u32;
    for at in tails {
        words[at] |= (tail - at - 1) as u32;
    }
    debug_assert!(words.len() <= SPLIT_WORDS);
    words
}

// The function family's code limit, caller included.
const FUNCTION_WORDS: usize = 112;

#[derive(Clone, Debug)]
enum Piece {
    Straight(Vec<u32>),
    // Branch on `andi s3, counter, mask`; `other` runs when s3 is zero
    // for BEQ(L), nonzero for BNE(L). A likely branch annuls its slot on
    // the `then` side.
    Diamond {
        mask: u16,
        not_equal: bool,
        likely: bool,
        slot: u32,
        then: Vec<Piece>,
        other: Vec<Piece>,
    },
    // `count` passes, closed by BNE(L) on its own counter.
    Loop {
        count: u16,
        likely: bool,
        slot: u32,
        body: Vec<Piece>,
    },
}

// Rejoining blocks hold no COP1 words, so functions draw none.
fn function_op() -> impl Strategy<Value = u32> {
    prop_oneof![
        12 => alu(),
        2 => checked(),
        6 => memory(),
        2 => product(),
    ]
}

fn function() -> impl Strategy<Value = Vec<Piece>> {
    let straight = prop::collection::vec(function_op(), 1..=6).prop_map(Piece::Straight);
    let piece = straight.prop_recursive(2, 16, 3, |inner| {
        let pieces = prop::collection::vec(inner, 1..=3);
        prop_oneof![
            (
                prop::sample::select(vec![1u16, 3, 7]),
                any::<bool>(),
                prop::bool::weighted(0.2),
                alu().prop_map(unchecked),
                pieces.clone(),
                prop::collection::vec(
                    prop::collection::vec(function_op(), 1..=6).prop_map(Piece::Straight),
                    0..=2
                ),
            )
                .prop_map(|(mask, not_equal, likely, slot, then, other)| {
                    Piece::Diamond {
                        mask,
                        not_equal,
                        likely,
                        slot,
                        then,
                        other,
                    }
                }),
            (
                1..=4u16,
                prop::bool::weighted(0.2),
                alu().prop_map(unchecked),
                pieces,
            )
                .prop_map(|(count, likely, slot, body)| Piece::Loop {
                    count,
                    likely,
                    slot,
                    body,
                }),
        ]
    });
    prop::collection::vec(piece, 1..=4)
}

/// Instructions in the longest path through `pieces`, every loop pass
/// included, so that a call loop warms its head as often as a flat loop.
fn longest_pass(pieces: &[Piece]) -> u64 {
    pieces
        .iter()
        .map(|piece| match piece {
            Piece::Straight(body) => body.len() as u64,
            Piece::Diamond { then, other, .. } => {
                3 + (longest_pass(then) + 2).max(longest_pass(other))
            }
            Piece::Loop { count, body, .. } => 1 + u64::from(*count) * (longest_pass(body) + 3),
        })
        .sum()
}

/// Lay out a caller at the loop head and the function after it. The
/// caller returns through s4, as in the split family. Diamonds test the
/// innermost loop counter, or s2, which counts calls. Loops nest at most
/// two deep and count in s5 and s6. Faults come only from straight
/// words, so the handler resumes inside the same piece.
fn encode_function(pieces: &[Piece]) -> Vec<u32> {
    fn lay(words: &mut Vec<u32>, pieces: &[Piece], counter: u32) {
        for piece in pieces {
            match piece {
                Piece::Straight(body) => words.extend_from_slice(body),
                Piece::Diamond {
                    mask,
                    not_equal,
                    likely,
                    slot,
                    then,
                    other,
                } => {
                    words.push(immediate(0x0c, counter, 19, *mask)); // andi s3, counter, mask
                    let branch = words.len();
                    let op = match (likely, not_equal) {
                        (false, false) => 0x04,
                        (false, true) => 0x05,
                        (true, false) => 0x14,
                        (true, true) => 0x15,
                    };
                    words.extend([op << 26 | 19 << 21, *slot]);
                    lay(words, then, counter);
                    let to_join = words.len();
                    // With no `other` words both branches target the word
                    // after this slot.
                    words.extend([0x1000_0000, 0]); // b join
                    words[branch] |= (words.len() - branch - 1) as u32;
                    lay(words, other, counter);
                    words[to_join] |= (words.len() - to_join - 1) as u32;
                }
                Piece::Loop {
                    count,
                    likely,
                    slot,
                    body,
                } => {
                    // Strategy depth 2 allows one loop inside another.
                    debug_assert_ne!(counter, 22, "loops nest at most two deep");
                    let inner = if counter == 21 { 22 } else { 21 };
                    words.push(immediate(0x09, 0, inner, *count)); // addiu counter, zero, count
                    let top = words.len();
                    lay(words, body, inner);
                    words.push(immediate(0x09, inner, inner, 0xffff)); // addiu counter, counter, -1
                    let back = (top as i64 - words.len() as i64 - 1) as u32 & 0xffff;
                    let op = if *likely { 0x15 } else { 0x05 }; // bne(l) counter, zero
                    words.extend([op << 26 | inner << 21 | back, *slot]);
                }
            }
        }
    }
    let function = (LOOP_PC.0 as u32 + 16) >> 2 & 0x03ff_ffff;
    // jal function; nop; jr s4; nop
    let mut words = vec![0x0c00_0000 | function, 0, 0x0280_0008, 0];
    words.push(0x2652_0001); // addiu s2, s2, 1
    lay(&mut words, pieces, 18);
    words.extend([0x03e0_0008, 0]); // jr ra
    words
}

/// How a TLB lookup for a data pair resolves.
#[derive(Clone, Copy, Debug)]
enum Tag {
    Global,
    Asid,
    // A different ASID, so every lookup misses and refills.
    OtherAsid,
}

#[derive(Clone, Copy, Debug)]
struct DataPage {
    tag: Tag,
    valid: bool,
    dirty: bool,
    cached: bool,
}

#[derive(Clone, Copy, Debug)]
struct Mapping {
    // Byte offset of the loop head in the even code page. Near the end,
    // the body continues in the odd page.
    code_offset: u64,
    code_global: bool,
    code_cached: bool,
    // The window is in the odd page of both data pairs. The two views
    // then share D-cache indexes, as the KSEG0 views do.
    odd: bool,
    // s1 starts 0x40 bytes after s0, as in KSEG0, or at the same byte.
    shifted: bool,
    data: [DataPage; 2],
}

fn mapping() -> impl Strategy<Value = Mapping> {
    let page = (
        prop_oneof![4 => Just(Tag::Global), 4 => Just(Tag::Asid), 1 => Just(Tag::OtherAsid)],
        prop::bool::weighted(0.9),
        prop::bool::weighted(0.8),
        prop::bool::weighted(0.8),
    )
        .prop_map(|(tag, valid, dirty, cached)| DataPage {
            tag,
            valid,
            dirty,
            cached,
        });
    (
        prop_oneof![Just(0x100u64), (1..=30u64).prop_map(|k| 0x1000 - 4 * k)],
        any::<bool>(),
        prop::bool::weighted(0.9),
        any::<bool>(),
        any::<bool>(),
        [page.clone(), page],
    )
        .prop_map(
            |(code_offset, code_global, code_cached, odd, shifted, data)| Mapping {
                code_offset,
                code_global,
                code_cached,
                odd,
                shifted,
                data,
            },
        )
}

fn entry_lo(frame: u32, cached: bool, dirty: bool, valid: bool, global: bool) -> u32 {
    (frame >> 12) << 6
        | (if cached { 3 } else { 2 }) << 3
        | u32::from(dirty) << 2
        | u32::from(valid) << 1
        | u32::from(global)
}

fn install(tlb: &mut Tlb, index: u64, hi: u64, lo: [u32; 2]) {
    assert!(
        tlb.write_word(0, index)
            && tlb.write_word(10, hi)
            && tlb.write_word(2, lo[0].into())
            && tlb.write_word(3, lo[1].into())
            && tlb.write_word(5, 0)
            && tlb.execute(TlbOperation::WriteIndexed)
    );
}

#[derive(Debug)]
struct Case {
    words: Vec<u32>,
    registers: [u64; 8],
    fprs: [u64; 16],
    // Rounding mode, flush to zero and rarely an enabled exception.
    fcsr: u32,
    full: bool,
    data: Vec<u8>,
    cuts: Vec<(u64, Option<u64>)>,
    mapping: Option<Mapping>,
    // Count increments between timer interrupts.
    timer: Option<u16>,
    // The Status bits that the loop flips.
    toggle: Option<u32>,
    // Words that s0 starts past the window's first line.
    shift: u64,
    // The split and function families return to the head through s4.
    returns: bool,
    // Instructions in the longest pass from the head back to it.
    pass: u64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Family {
    Kseg0,
    Mapped,
    Timer,
    Status,
    Region,
    Split,
    Function,
}

fn case(family: Family) -> impl Strategy<Value = Case> {
    // Doubles, singles in the low word, raw bits, and special values.
    let ordinary =
        (any::<i16>(), any::<u32>()).prop_map(|(e, m)| f64::from(e) / 64.0 + f64::from(m) / 1e6);
    let fpr_value = prop_oneof![
        4 => ordinary.clone().prop_map(f64::to_bits),
        2 => ordinary.prop_map(|v| u64::from((v as f32).to_bits())),
        1 => any::<u64>(),
        1 => prop::sample::select(vec![
            0,
            1 << 63,
            f64::INFINITY.to_bits(),
            f64::NAN.to_bits(),
            u64::from(f32::INFINITY.to_bits()),
            u64::from(f32::NAN.to_bits()),
            u64::from(1.5f32.to_bits()),
        ]),
    ];
    let fcsr = (
        0..4u32,
        any::<bool>(),
        prop::option::weighted(0.1, 0..32u32),
    )
        .prop_map(|(mode, flush, enables)| {
            mode | u32::from(flush) << 24 | enables.unwrap_or(0) << 7
        });
    let register = prop_oneof![
        any::<i32>().prop_map(|v| i64::from(v) as u64),
        any::<u64>(),
        prop::sample::select(vec![0, 1, u64::MAX, 0x7fff_ffff, 0xffff_ffff_8000_0000]),
    ];
    // Region bodies may start s0 inside a line, so that some spans cross
    // into the next one.
    let body = if family == Family::Region {
        (
            prop::collection::vec(region_op(), 2..=MAX_BODY),
            prop_oneof![3 => Just(0u64), 1 => 1..4u64],
        )
            .boxed()
    } else {
        (prop::collection::vec(op(), 6..=MAX_BODY), Just(0)).boxed()
    };
    (
        body,
        stopper(),
        alu(),
        prop::array::uniform8(register),
        (
            prop::array::uniform16(fpr_value),
            fcsr,
            prop::bool::weighted(0.5),
        ),
        prop::collection::vec(any::<u8>(), WINDOW.len()),
        // An alternate span runs only in a request long enough for the
        // whole block, so the split and function families draw longer cuts.
        if matches!(family, Family::Split | Family::Function) {
            prop::collection::vec((1..240u64, prop::option::weighted(0.2, 1..400u64)), 40).boxed()
        } else {
            prop::collection::vec((1..48u64, prop::option::weighted(0.3, 1..160u64)), 40).boxed()
        },
        // Last, so that the KSEG0 family draws the same cases as before.
        if family == Family::Mapped {
            mapping().prop_map(Some).boxed()
        } else {
            Just(None).boxed()
        },
        if family == Family::Timer {
            (50..800u16).prop_map(Some).boxed()
        } else {
            Just(None).boxed()
        },
        if family == Family::Status {
            (prop::sample::select(vec![FR, CU1, FR | CU1]), 0..MAX_BODY)
                .prop_map(Some)
                .boxed()
        } else {
            Just(None).boxed()
        },
        if family == Family::Split {
            split().prop_map(Some).boxed()
        } else {
            Just(None).boxed()
        },
        if family == Family::Function {
            function()
                .prop_map(|pieces| (encode_function(&pieces), 7 + longest_pass(&pieces)))
                .prop_filter("function too long", |(words, _)| {
                    words.len() <= FUNCTION_WORDS
                })
                .prop_map(Some)
                .boxed()
        } else {
            Just(None).boxed()
        },
    )
        .prop_map(
            move |(
                (mut ops, shift),
                stopper,
                slot,
                registers,
                (fprs, fcsr, full),
                data,
                cuts,
                mapping,
                timer,
                toggle,
                split,
                function,
            )| {
                let returns = split.is_some() || function.is_some();
                let pass = function.as_ref().map_or(0, |&(_, pass)| pass);
                let mut words = if let Some(split) = &split {
                    encode_split(split)
                } else if let Some((words, _)) = &function {
                    words.clone()
                } else {
                    if let Some((at, word)) = stopper.filter(|_| family != Family::Region) {
                        ops.insert(at.min(ops.len()), Op::Word(word));
                    }
                    if let Some((_, at)) = toggle {
                        let at = at.min(ops.len());
                        ops.splice(at..at, TOGGLE.map(Op::Word));
                    }
                    let slot = if family == Family::Region {
                        unchecked(slot)
                    } else {
                        slot
                    };
                    encode(&ops, slot)
                };
                // FR may be clear at any compare once the loop flips it.
                if !full || toggle.is_some_and(|(bits, _)| bits & FR != 0) {
                    words.iter_mut().for_each(|w| *w = even_compare_sources(*w));
                }
                Case {
                    words,
                    registers,
                    fprs,
                    fcsr,
                    full,
                    data,
                    cuts,
                    mapping,
                    timer,
                    toggle: toggle.map(|(bits, _)| bits),
                    shift,
                    returns,
                    pass,
                }
            },
        )
}

fn start(template: &Machine, case: &Case) -> Machine {
    let mut machine = copy(template);
    let write = |ram: &mut [u8], words: &[u32]| {
        for (bytes, word) in ram.as_chunks_mut::<4>().0.iter_mut().zip(words) {
            *bytes = word.to_be_bytes();
        }
    };
    let at = (LOOP_PC.0 as u32 & 0x1fff_ffff) as usize;
    // Resume after a checked overflow or a TLB fault at the next word. A
    // fault in a branch slot resumes in the slot, without the branch.
    // Refills of 32-bit user addresses use the vector at 0.
    write(&mut machine.ram[0x180..], &HANDLER);
    machine.ram[WINDOW].copy_from_slice(&case.data);
    machine.cpu.gpr[8..16].copy_from_slice(&case.registers);
    if let Some(mapping) = case.mapping {
        write(&mut machine.ram[0..], &HANDLER);
        write(&mut machine.ram[at..], &TRAMPOLINE);
        for (i, &word) in case.words.iter().enumerate() {
            let offset = mapping.code_offset as usize + 4 * i;
            let at = CODE_FRAMES[offset >> 12] as usize + (offset & 0xfff);
            machine.ram[at..at + 4].copy_from_slice(&word.to_be_bytes());
        }
        let tlb = &mut machine.cop0.as_mut().unwrap().tlb;
        let lo = |frame| entry_lo(frame, mapping.code_cached, true, true, mapping.code_global);
        let hi = if mapping.code_global { 0 } else { ASID };
        install(tlb, 0, CODE_VA | hi, CODE_FRAMES.map(lo));
        for (i, page) in mapping.data.iter().enumerate() {
            let global = matches!(page.tag, Tag::Global);
            let hi = match page.tag {
                Tag::Global => 0,
                Tag::Asid => ASID,
                Tag::OtherAsid => ASID ^ 0x15,
            };
            let window = entry_lo(WINDOW_FRAME, page.cached, page.dirty, page.valid, global);
            let spare = entry_lo(SPARE_FRAME, true, true, true, global);
            let lo = if mapping.odd {
                [spare, window]
            } else {
                [window, spare]
            };
            install(tlb, 1 + i as u64, DATA_VA[i] | hi, lo);
            let base = DATA_VA[i] + u64::from(mapping.odd) * 0x1000 + 0x400;
            machine.cpu.gpr[16 + i] = base + u64::from(i == 1 && mapping.shifted) * 0x40;
        }
        // The current ASID.
        assert!(tlb.write_word(10, ASID));
        machine.cpu.gpr[27] = CODE_VA + mapping.code_offset;
    } else {
        write(&mut machine.ram[at..], &case.words);
        machine.cpu.gpr[16] = CACHED_BASE + 4 * case.shift;
        machine.cpu.gpr[17] = UNCACHED_BASE;
        if case.returns {
            machine.cpu.gpr[20] = LOOP_PC.0;
        }
    }
    // CU1 and CU0 as at the boot handoff, with FR for full-width registers.
    let cop0 = machine.cop0.as_mut().unwrap();
    cop0.status = 0x3000_0000 | u32::from(case.full) << 26;
    if let Some(delta) = case.timer {
        write(&mut machine.ram[0x180..], &timer_handler(delta));
        cop0.status |= TIMER_ENABLE;
        let count = cop0.read_word(9, machine.cpu.time, false).unwrap();
        cop0.compare = count.wrapping_add(u32::from(delta));
    }
    if let Some(bits) = case.toggle {
        // The mapped family enters its code through k1.
        debug_assert!(case.mapping.is_none());
        machine.cpu.gpr[27] = cop0.status.into();
        machine.cpu.gpr[28] = bits.into();
    }
    for (i, &value) in case.fprs.iter().enumerate() {
        machine.cop1.write_doubleword(2 * i, true, value);
        machine
            .cop1
            .write_doubleword(2 * i + 1, true, value.rotate_left(17));
    }
    // A clear cause field cannot trap here.
    assert!(!machine.cop1.write_fcsr(case.fcsr));
    machine
}

fn cache(machine: &Machine) -> [u8; 32] {
    let mut hash = Sha256::new();
    DataCache::hash_state(machine.dcache.as_deref(), &mut hash);
    hash.finalize().into()
}

#[derive(Default)]
struct Reach {
    compiled: u32,
    // Cases where the resident path retired mapped code, or served a
    // mapped load or store, after warmup. Its mapped retirements and data
    // accesses over whole cases.
    resident_code: u32,
    resident_data: u32,
    resident_retired: u64,
    data_served: u64,
    native_after_warmup: u32,
    // Cases where generated code served a load or store after warmup,
    // and cases where it filled a line after warmup.
    native_data: u32,
    native_fills: u32,
    // Cases that took a timer interrupt after warmup, and cases where a
    // request that retired generated code ended at one.
    interrupted: u32,
    timer_bounded: u32,
    // Cases that ended cuts after warmup with both settings of a flipped
    // Status bit, and cases where generated code ran in cuts that started
    // and ended under each setting.
    toggled: u32,
    native_both: u32,
    // Cases with a compiled loop region after warmup, cases whose regions
    // completed iterations after warmup, and cases whose one-line regions
    // did.
    regions: u32,
    region_iterations: u32,
    line_iterations: u32,
    // Cases that left a block from its alternate span after warmup.
    alternates: u32,
    // Cases that entered blocks with rejoining spans after warmup, and
    // cases where such a run retired more than its static count.
    rejoined: u32,
    counted_rejoins: u32,
    retired: u64,
    native_retired: u64,
}

fn check(template: &Machine, case: &Case, reach: &mut Reach) -> Result<(), TestCaseError> {
    let mut native = start(template, case);
    let mut stepped = copy(&native);
    let mut engine = NativeCpu::default();
    // Enough passes for the head and any interior branch target to
    // reach the block threshold, even on the longest body. A delivered
    // exception ends a request without retiring the faulting word, so
    // continue until the budget is spent.
    let mut remaining = case.pass.max(case.words.len() as u64) * 6000;
    let mapped = || (MAPPED_RETIRED.with(Cell::get), MAPPED_DATA.with(Cell::get));
    let before = mapped();
    // A request that ends at delivery starts the next one in the handler,
    // which retires at least four words.
    let mut requests = remaining / 2;
    let mut last = None;
    // Whether a request that ran generated code ended at the timer.
    let mut bounded = false;
    while remaining != 0 {
        prop_assert!(
            requests != 0,
            "no progress at {:x}: {:?}",
            native.cpu.pc.0,
            last
        );
        requests -= 1;
        let request = budget(remaining);
        let native_before = engine.stats().retired;
        let run = native.run_native(request, &mut engine);
        prop_assert_eq!(run, stepped.run_integer_ir(request).run);
        bounded |=
            run.exit == ExecutionExit::InterruptDelivered && engine.stats().retired > native_before;
        prop_assert_eq!(native.observe_cpu(), stepped.observe_cpu());
        last = Some(run);
        remaining -= run.retired;
    }
    prop_assert_eq!(native.state_digest(), stepped.state_digest());
    let warm = engine.stats();
    // Backedges try loop regions first. Count a case only if some
    // successful compilation was not a loop region.
    let loops = engine
        .regions
        .iter()
        .chain(&engine.displaced)
        .flatten()
        .filter(|region| matches!(region.plan, crate::reference::native::Plan::Ready(_)))
        .count() as u64;
    reach.compiled += u32::from(engine.blocks.has_charges() && warm.compiled_regions > loops);
    reach.regions += u32::from(loops > 0);
    let resident = mapped();
    let regions = || {
        (
            REGION_ITERATIONS.with(Cell::get),
            LINE_ITERATIONS.with(Cell::get),
        )
    };
    let warm_regions = regions();
    let warm_alternates = ALTERNATE_EXITS.with(Cell::get);
    let warm_rejoins = (
        REJOIN_ENTRIES.with(Cell::get),
        COUNTED_REJOINS.with(Cell::get),
    );
    let mut interrupted = false;
    let mut settings = [false; 2];
    let mut native_settings = [false; 2];
    let setting = |machine: &Machine, bits| machine.cop0.as_ref().unwrap().status & bits != 0;
    for (i, &(count, ticks)) in case.cuts.iter().enumerate() {
        // Every fourth cut starts with a cold D-cache, so that accesses
        // in generated code also miss.
        if i % 4 == 2 {
            evict(&mut native);
            evict(&mut stepped);
        }
        let request = RunRequest {
            event_at: ticks.map(|t| GuestTime::from_ticks(native.cpu.time.ticks() + t)),
            ..budget(count)
        };
        let native_before = engine.stats().retired;
        let setting_before = case.toggle.map(|bits| setting(&native, bits));
        let run = native.run_native(request, &mut engine);
        prop_assert_eq!(run, stepped.run_integer_ir(request).run, "cut {}", i);
        interrupted |= run.exit == ExecutionExit::InterruptDelivered;
        if let (Some(bits), Some(before)) = (case.toggle, setting_before) {
            let after = setting(&native, bits);
            settings[usize::from(after)] = true;
            if after == before && engine.stats().retired > native_before {
                native_settings[usize::from(after)] = true;
            }
        }
        bounded |=
            run.exit == ExecutionExit::InterruptDelivered && engine.stats().retired > native_before;
        prop_assert_eq!(native.observe_cpu(), stepped.observe_cpu(), "cut {}", i);
        prop_assert_eq!(
            native.exception_registers(),
            stepped.exception_registers(),
            "cut {}",
            i
        );
        prop_assert_eq!(
            native.debug_registers(),
            stepped.debug_registers(),
            "cut {}",
            i
        );
        prop_assert_eq!(&native.ram[WINDOW], &stepped.ram[WINDOW], "cut {}", i);
        prop_assert_eq!(
            native.cop1.registers(),
            stepped.cop1.registers(),
            "cut {}",
            i
        );
        prop_assert_eq!(cache(&native), cache(&stepped), "cut {}", i);
        // Hashing all of RAM dominates an unoptimized build. The final
        // check below covers the last cut.
        if i % 8 == 3 {
            prop_assert_eq!(native.state_digest(), stepped.state_digest(), "cut {}", i);
        }
    }
    reach.interrupted += u32::from(interrupted);
    reach.timer_bounded += u32::from(bounded);
    reach.toggled += u32::from(settings == [true; 2]);
    reach.native_both += u32::from(native_settings == [true; 2]);
    let after = mapped();
    reach.resident_code += u32::from(after.0 > resident.0);
    reach.resident_data += u32::from(after.1 > resident.1);
    reach.resident_retired += after.0 - before.0;
    reach.alternates += u32::from(ALTERNATE_EXITS.with(Cell::get) > warm_alternates);
    reach.rejoined += u32::from(REJOIN_ENTRIES.with(Cell::get) > warm_rejoins.0);
    reach.counted_rejoins += u32::from(COUNTED_REJOINS.with(Cell::get) > warm_rejoins.1);
    reach.data_served += after.1 - before.1;
    prop_assert_eq!(native.state_digest(), stepped.state_digest());
    let end = engine.stats();
    let end_regions = regions();
    reach.region_iterations += u32::from(end_regions.0 > warm_regions.0);
    reach.line_iterations += u32::from(end_regions.1 > warm_regions.1);
    reach.native_after_warmup += u32::from(end.retired > warm.retired);
    reach.native_data += u32::from(data_accesses(&end) > data_accesses(&warm));
    reach.native_fills += u32::from(end.data_fills > warm.data_fills);
    reach.retired += end.retired + end.reference_retired;
    reach.native_retired += end.retired;
    Ok(())
}

/// Write back and invalidate every D-cache line, as an Index Writeback
/// Invalidate D sweep would, but without guest time.
fn evict(machine: &mut Machine) {
    let layout = machine.rdram_map();
    let Some(cache) = machine.dcache.as_mut() else {
        return;
    };
    let mut ram = Rdram {
        data: &mut machine.ram,
        hidden: machine.hidden_rdram.as_mut(),
        repeat: None,
    };
    for line in (0..8 * 1024).step_by(dcache::LINE_BYTES) {
        let address = VirtualAddress(0xffff_ffff_8000_0000 | line as u64);
        let (_, unanswered) = cache
            .index_write_back_invalidate(address, PhysicalAddress(line as u32), &mut ram, layout)
            .expect("lines in RAM");
        assert!(!unanswered);
    }
}

fn data_accesses(stats: &crate::NativeCpuStats) -> u64 {
    stats.byte_reads
        + stats.byte_writes
        + stats.halfword_reads
        + stats.halfword_writes
        + stats.reads
        + stats.writes
        + stats.doubleword_reads
        + stats.doubleword_writes
}

fn sweep(cases: u32, seed: u64, family: Family) -> Reach {
    // Eight NOPs warm the line before the loop. The body replaces the
    // zeros after them, which the stop leaves unfetched.
    let template = boot_payload_at(&[0; 8 + MAX_BODY + 5], LOOP_PC);
    let mut runner = TestRunner::new(Config {
        cases,
        failure_persistence: None,
        rng_algorithm: RngAlgorithm::ChaCha,
        rng_seed: RngSeed::Fixed(seed),
        ..Config::default()
    });
    let reach = std::cell::RefCell::new(Reach::default());
    runner
        .run(&case(family), |case| {
            check(&template, &case, &mut reach.borrow_mut())
        })
        .unwrap();
    let reach = reach.into_inner();
    eprintln!(
        "generated blocks ({family:?}): {} of {cases} compiled blocks, {} ran generated \
         code after warmup ({} with loads or stores, {} with fills), {} took a timer interrupt after warmup, {} ended generated \
         code at one, {} flipped Status bits after warmup, {} ran generated code under \
         both settings, {} had a loop region ({} iterated after warmup, {} through one line), \
         {} left a block from an alternate span after warmup, {} entered blocks that rejoin ({} changing the count), {} ran mapped \
         resident code ({} retired), {} served mapped data there ({} accesses), {} of {} \
         retired natively",
        reach.compiled,
        reach.native_after_warmup,
        reach.native_data,
        reach.native_fills,
        reach.interrupted,
        reach.timer_bounded,
        reach.toggled,
        reach.native_both,
        reach.regions,
        reach.region_iterations,
        reach.line_iterations,
        reach.alternates,
        reach.rejoined,
        reach.counted_rejoins,
        reach.resident_code,
        reach.resident_retired,
        reach.resident_data,
        reach.data_served,
        reach.native_retired,
        reach.retired
    );
    reach
}

#[test]
fn generated_hot_blocks_match_stepped_execution_at_short_requests_and_event_cuts() {
    let reach = sweep(CASES, 0x0b10_c4ed, Family::Kseg0);
    // Selecting the engine is not enough: most cases must run generated
    // code, also in the short requests after warmup.
    assert!(reach.compiled >= CASES * 3 / 4, "{}", reach.compiled);
    assert!(
        reach.native_after_warmup >= CASES * 3 / 4,
        "{}",
        reach.native_after_warmup
    );
    // After an evicted cut, blocks fill lines themselves.
    assert!(reach.native_fills >= CASES / 2, "{}", reach.native_fills);
}

/// A longer run of every family, e.g.
/// `PINCH64_CPU_BLOCK_CASES=500 PINCH64_CPU_BLOCK_SEED=7`.
#[test]
#[ignore = "long differential run"]
fn generated_hot_blocks_match_stepped_execution_on_many_cases() {
    let read = |name, default| {
        std::env::var(name)
            .ok()
            .and_then(|value| value.parse().ok())
            .unwrap_or(default)
    };
    let cases = read("PINCH64_CPU_BLOCK_CASES", 500) as u32;
    let seed = read("PINCH64_CPU_BLOCK_SEED", 1);
    for family in [
        Family::Kseg0,
        Family::Mapped,
        Family::Timer,
        Family::Status,
        Family::Region,
        Family::Split,
        Family::Function,
    ] {
        sweep(cases, seed, family);
    }
}

#[test]
fn generated_mapped_loops_match_stepped_execution_at_short_requests_and_event_cuts() {
    let reach = sweep(CASES, 0x7_1b00, Family::Mapped);
    // Most cases must keep resident execution of mapped code after
    // warmup. A tenth of the cases fetch uncached code, and data reaches
    // the resident path only through a cached, valid, matching s0 or s1,
    // on a line that stepping already filled.
    assert!(
        reach.resident_code >= CASES * 3 / 4,
        "{}",
        reach.resident_code
    );
    assert!(reach.resident_data >= CASES / 2, "{}", reach.resident_data);
    // Blocks compile mapped code too, and their words are checked
    // through the live translation at every entry.
    assert!(reach.compiled >= CASES / 2, "{}", reach.compiled);
    assert!(
        reach.native_after_warmup >= CASES / 2,
        "{}",
        reach.native_after_warmup
    );
    // Their loads and stores at mapped addresses run there too, through
    // a cached, valid translation for the current ASID.
    assert!(reach.native_data >= CASES / 3, "{}", reach.native_data);
    // Including fills through a mapped data page.
    assert!(reach.native_fills >= CASES / 3, "{}", reach.native_fills);
}

#[test]
fn generated_timer_interrupts_match_stepped_execution_at_short_requests_and_event_cuts() {
    let reach = sweep(CASES, 0x0c0_c0de, Family::Timer);
    // Interrupts must arrive after warmup while most cases still run
    // generated code. Frequent interrupts keep some heads below the
    // block threshold.
    assert!(reach.interrupted >= CASES * 3 / 4, "{}", reach.interrupted);
    // Half must take one where a request that ran generated code ends.
    assert!(reach.timer_bounded >= CASES / 2, "{}", reach.timer_bounded);
    assert!(reach.compiled >= CASES * 2 / 3, "{}", reach.compiled);
    assert!(
        reach.native_after_warmup >= CASES * 2 / 3,
        "{}",
        reach.native_after_warmup
    );
}

#[test]
fn generated_status_changes_match_stepped_execution_at_short_requests_and_event_cuts() {
    let reach = sweep(CASES, 0x0574_70f1, Family::Status);
    // Most cases must end cuts after warmup under both settings of a
    // flipped bit, and still compile and run generated code. A branch can
    // skip the flip. Some must run generated code in cuts that stay under
    // each setting.
    assert!(reach.toggled >= CASES * 2 / 3, "{}", reach.toggled);
    assert!(reach.native_both >= CASES / 8, "{}", reach.native_both);
    assert!(reach.compiled >= CASES * 3 / 4, "{}", reach.compiled);
    assert!(
        reach.native_after_warmup >= CASES * 3 / 4,
        "{}",
        reach.native_after_warmup
    );
}

#[test]
fn generated_loop_regions_match_stepped_execution_at_short_requests_and_event_cuts() {
    let reach = sweep(CASES, 0x07e6_10a5, Family::Region);
    // Most cases must compile a loop region by the end of warmup. A region
    // whose span crosses a line never runs, and a refused one leaves the
    // loop to repeating blocks. Many must still complete region iterations
    // after warmup, also through a cached line.
    assert!(reach.regions >= CASES * 3 / 4, "{}", reach.regions);
    assert!(
        reach.region_iterations >= CASES * 2 / 3,
        "{}",
        reach.region_iterations
    );
    assert!(
        reach.line_iterations >= CASES / 2,
        "{}",
        reach.line_iterations
    );
}

#[test]
fn generated_split_blocks_match_stepped_execution_at_short_requests_and_event_cuts() {
    let reach = sweep(CASES, 0x5b11_7000, Family::Split);
    assert!(reach.compiled >= CASES * 3 / 4, "{}", reach.compiled);
    assert!(
        reach.native_after_warmup >= CASES * 3 / 4,
        "{}",
        reach.native_after_warmup
    );
    // Two thirds must also leave blocks from the alternate span after
    // warmup. Only requests long enough for the whole block enter it, and
    // a likely branch ends the block instead of guarding.
    assert!(reach.alternates >= CASES * 2 / 3, "{}", reach.alternates);
}

#[test]
fn generated_functions_match_stepped_execution_at_short_requests_and_event_cuts() {
    let reach = sweep(CASES, 0x0f0c_7100, Family::Function);
    assert!(reach.compiled >= CASES * 3 / 4, "{}", reach.compiled);
    assert!(
        reach.native_after_warmup >= CASES * 3 / 4,
        "{}",
        reach.native_after_warmup
    );
    // Most cases must also enter blocks whose spans rejoin planned
    // words, and most of those must retire more than the static count,
    // through a rejoined loop pass or a merge from a diamond's longer side.
    assert!(reach.rejoined >= CASES * 3 / 4, "{}", reach.rejoined);
    assert!(
        reach.counted_rejoins >= CASES * 2 / 3,
        "{}",
        reach.counted_rejoins
    );
}
