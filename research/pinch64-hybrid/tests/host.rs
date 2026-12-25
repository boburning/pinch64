// SPDX-License-Identifier: GPL-3.0-or-later

//! What the host does must not change guest state: when it draws, how much it
//! asks for at once, whether code is prepared, and restoring a snapshot.

use pinch64_core::flat::Contract;
use pinch64_core::{
    CartridgeImage, ExecutionExit, GuestTime, Machine, RdpCompletion, RdpOutput, RdpWrite,
    RunRequest, Snapshot,
};
use pinch64_hybrid::{Hybrid, Options};

const LOAD: u32 = 0x8001_0000;

const ZERO: u32 = 0;
const T0: u32 = 8;
const T1: u32 = 9;
const T2: u32 = 10;
const T3: u32 = 11;
const T4: u32 = 12;
const T5: u32 = 13;
const T6: u32 = 14;
const S0: u32 = 16;
const S1: u32 = 17;
const S2: u32 = 18;
const S3: u32 = 19;
const S4: u32 = 20;
const K0: u32 = 26;
const K1: u32 = 27;

const BEQ: u32 = 4;
const BNE: u32 = 5;
const ADDIU: u32 = 9;
const ANDI: u32 = 12;
const ORI: u32 = 13;
const LUI: u32 = 15;
const LW: u32 = 35;
const SH: u32 = 41;
const SW: u32 = 43;
const ERET: u32 = 0x4200_0018;
const JR_RA: u32 = 0x03e0_0008;

fn immediate(op: u32, rs: u32, rt: u32, value: u32) -> u32 {
    op << 26 | rs << 21 | rt << 16 | (value & 0xffff)
}

fn addu(rd: u32, rs: u32, rt: u32) -> u32 {
    rs << 21 | rt << 16 | rd << 11 | 0x21
}

fn mfc0(rt: u32, rd: u32) -> u32 {
    0x4000_0000 | rt << 16 | rd << 11
}

fn mtc0(rt: u32, rd: u32) -> u32 {
    0x4080_0000 | rt << 16 | rd << 11
}

const COUNT: u32 = 9;
const COMPARE: u32 = 11;
const STATUS: u32 = 12;
const EPC: u32 = 14;

/// Fill 64 by 24 pixels at 0x200000 with a color.
const FILL: [[u32; 2]; 8] = [
    [0x3f10_003f, 0x0020_0000],
    [0x3e00_0000, 0x0021_0000],
    [0x2d00_0000, 256 << 12 | 24 << 2],
    // One-cycle mode, in which each line and pixel takes the RDP time.
    [0x2f00_0000, 0],
    [0x3700_0000, 0x1234_5678],
    [0x3600_0000 | (63 * 4) << 12 | (23 * 4), 0],
    [0x2700_0000, 0],
    [0x2900_0000, 0],
];

/// Store `values` from `offset` in the 64 KiB at `high`.
fn put(words: &mut Vec<u32>, high: u32, offset: u32, values: &[u32]) {
    words.push(immediate(LUI, 0, T0, high));
    for (index, value) in values.iter().enumerate() {
        words.extend([
            immediate(LUI, 0, T1, value >> 16),
            immediate(ORI, T1, T1, *value),
            immediate(SW, T0, T1, offset + 4 * index as u32),
        ]);
    }
}

/// End the pass that starts at word `pass`.
fn again(words: &mut Vec<u32>, pass: usize) {
    let distance = (pass as u32).wrapping_sub(words.len() as u32 + 1);
    words.extend([immediate(BEQ, 0, 0, distance), 0]);
}

/// Count `register` down to zero.
fn delay(register: u32) -> [u32; 3] {
    [
        immediate(ADDIU, register, register, 0xffff),
        immediate(BNE, register, 0, 0xfffe),
        0,
    ]
}

/// Submit the commands at 0x100000. The last word starts them.
const SUBMIT_FILL: [u32; 5] = [
    LUI << 26 | T1 << 16 | 0xa410,
    LUI << 26 | T2 << 16 | 0x0010,
    SW << 26 | T1 << 21 | T2 << 16,
    ADDIU << 26 | T2 << 21 | T2 << 16 | 64,
    SW << 26 | T1 << 21 | T2 << 16 | 4,
];

/// The RSP ends a delay of varying length with an interrupt while the CPU
/// starts an SP DMA from memory that waits for a fill. S2 sums the addresses
/// at which interrupts arrive.
fn dma_guest() -> Vec<u32> {
    let mut words = vec![mtc0(ZERO, STATUS)];
    let handler = [
        mfc0(K0, 14),
        addu(S2, S2, K0),
        immediate(ADDIU, S4, S4, 1),
        immediate(LUI, 0, K1, 0xa404),
        immediate(ADDIU, 0, K0, 8),
        immediate(SW, K1, K0, 0x10),
        0,
        0,
        ERET,
        0,
    ];
    put(&mut words, 0x8000, 0x180, &handler);
    put(&mut words, 0x8010, 0, FILL.as_flattened());
    let rsp = [
        immediate(LW, 0, 1, 0),
        immediate(ADDIU, 1, 1, 0xffff),
        immediate(BNE, 1, 0, 0xfffe),
        0,
        0x0d,
        0,
    ];
    put(&mut words, 0xa400, 0x1000, &rsp);
    // Let SP interrupts through.
    put(&mut words, 0xa430, 0xc, &[2]);
    words.extend((S0..=S4).map(|register| immediate(ADDIU, 0, register, 0)));
    words.extend([immediate(ORI, 0, T0, 0x401), mtc0(T0, STATUS), 0, 0, 0]);
    let pass = words.len();
    words.extend([
        immediate(ADDIU, S1, S1, 1),
        immediate(LUI, 0, T4, 0xa404),
        immediate(ANDI, S1, T3, 0xff),
        immediate(ADDIU, T3, T3, 20),
        immediate(LUI, 0, T0, 0xa400),
        immediate(SW, T0, T3, 0),
        immediate(LUI, 0, T0, 0xa408),
        immediate(SW, T0, 0, 0),
        // Clear halt, broke and interrupt, and interrupt on BREAK.
        immediate(ADDIU, 0, T3, 0x10d),
        immediate(SW, T4, T3, 0x10),
    ]);
    words.extend(SUBMIT_FILL);
    words.extend([
        immediate(ADDIU, 0, T3, 0x100),
        immediate(SW, T4, T3, 0),
        immediate(LUI, 0, T3, 0x20),
        immediate(SW, T4, T3, 4),
        immediate(ADDIU, 0, T3, 7),
        immediate(ANDI, S1, T2, 0x7f),
        immediate(ADDIU, T2, T2, 1),
    ]);
    words.extend(delay(T2));
    words.extend([
        immediate(SW, T4, T3, 8),
        addu(S0, S0, S1),
        // Until the RSP has halted.
        immediate(LW, T4, T2, 0x10),
        immediate(ANDI, T2, T2, 1),
        immediate(BEQ, T2, 0, 0xfffd),
        0,
        immediate(ADDIU, 0, T2, 100),
    ]);
    words.extend(delay(T2));
    again(&mut words, pass);
    words
}

/// Sets a timer in each pass so that some match on the very tick of the
/// store that submits a fill.
fn timer_guest() -> Vec<u32> {
    let mut words = vec![mtc0(ZERO, STATUS)];
    let handler = [
        mtc0(ZERO, COMPARE),
        immediate(ADDIU, S4, S4, 1),
        0,
        0,
        0,
        ERET,
        0,
    ];
    put(&mut words, 0x8000, 0x180, &handler);
    put(&mut words, 0x8010, 0, FILL.as_flattened());
    words.extend((S0..=S4).map(|register| immediate(ADDIU, 0, register, 0)));
    words.extend([immediate(ORI, 0, T0, 0x8001), mtc0(T0, STATUS), 0, 0, 0]);
    let pass = words.len();
    words.extend([
        immediate(ADDIU, S1, S1, 1),
        immediate(ANDI, S1, T3, 0x3f),
        immediate(ADDIU, T3, T3, 4),
    ]);
    words.extend(&SUBMIT_FILL[..4]);
    words.extend([
        mfc0(K1, COUNT),
        0,
        addu(K1, K1, T3),
        mtc0(K1, COMPARE),
        0,
        0,
        SUBMIT_FILL[4],
        // An odd number of ticks, so that both phases of Count occur.
        mfc0(K1, COUNT),
        immediate(ADDIU, 0, T2, 400),
    ]);
    words.extend(delay(T2));
    again(&mut words, pass);
    words
}

/// Sets a timer in each pass so that some slices end at a branch whose slot
/// stores to memory that waits for a fill. S2 sums the addresses at which
/// interrupts arrive.
fn slot_guest() -> Vec<u32> {
    let mut words = vec![mtc0(ZERO, STATUS)];
    let handler = [
        mfc0(K0, 14),
        addu(S2, S2, K0),
        mtc0(ZERO, COMPARE),
        immediate(ADDIU, S4, S4, 1),
        0,
        0,
        0,
        ERET,
        0,
    ];
    put(&mut words, 0x8000, 0x180, &handler);
    put(&mut words, 0x8010, 0, FILL.as_flattened());
    words.extend((S0..=S4).map(|register| immediate(ADDIU, 0, register, 0)));
    words.extend([immediate(ORI, 0, T0, 0x8001), mtc0(T0, STATUS), 0, 0, 0]);
    let pass = words.len();
    words.extend([
        immediate(ADDIU, S1, S1, 1),
        immediate(ANDI, S1, T3, 0xff),
        immediate(ADDIU, T3, T3, 190),
        T2 << 11 | S1 << 16 | 7 << 6 | 2, // srl t2, s1, 7
        immediate(ANDI, T2, T2, 7),
        immediate(ADDIU, T2, T2, 600),
        immediate(LUI, 0, T4, 0x8020),
        mfc0(K1, COUNT),
        0,
        addu(K1, K1, T2),
        mtc0(K1, COMPARE),
        0,
        0,
    ]);
    words.extend(SUBMIT_FILL);
    words.extend(delay(T3));
    words.extend([
        immediate(BEQ, 0, 0, 1),
        immediate(SW, T4, S1, 0),
        immediate(ADDIU, 0, T2, 250),
    ]);
    words.extend(delay(T2));
    again(&mut words, pass);
    words
}

/// Each pass turns interrupts off, reads Count, reads and writes
/// MI_INTR_MASK, and turns them on again, with odd instruction counts between. The timer often
/// matches while they are off, so that the write to Status lets it in. S2
/// sums the addresses at which interrupts arrive.
fn masking_guest() -> Vec<u32> {
    let mut words = vec![mtc0(ZERO, STATUS)];
    let handler = [
        mfc0(K0, 14),
        addu(S2, S2, K0),
        mfc0(K0, COUNT),
        immediate(ADDIU, K0, K0, 751),
        mtc0(K0, COMPARE),
        immediate(ADDIU, S4, S4, 1),
        0,
        0,
        0,
        ERET,
        0,
    ];
    put(&mut words, 0x8000, 0x180, &handler);
    put(&mut words, 0x8010, 0, FILL.as_flattened());
    words.extend((S0..=S4).map(|register| immediate(ADDIU, 0, register, 0)));
    words.extend([
        mfc0(K0, COUNT),
        immediate(ADDIU, K0, K0, 751),
        mtc0(K0, COMPARE),
        immediate(ORI, 0, T0, 0x8001),
        mtc0(T0, STATUS),
        immediate(LUI, 0, T4, 0xa430),
        immediate(LUI, 0, T6, 0x8020),
    ]);
    let pass = words.len();
    words.extend([
        immediate(ADDIU, S1, S1, 1),
        mfc0(T0, STATUS),
        immediate(ANDI, T0, T1, 0xfffe),
        mtc0(T1, STATUS),
        immediate(LW, T4, T5, 12),
        addu(S0, S0, T5),
        mfc0(T5, COUNT),
        addu(S0, S0, T5),
        immediate(SW, T4, S1, 12),
        immediate(ANDI, S1, T2, 7),
        immediate(ADDIU, T2, T2, 1),
    ]);
    words.extend(delay(T2));
    words.extend([
        mtc0(T0, STATUS),
        immediate(ANDI, S1, T3, 0xf),
        immediate(BNE, T3, 0, SUBMIT_FILL.len() as u32 + 2),
        immediate(LW, T6, T5, 0),
    ]);
    words.extend(SUBMIT_FILL);
    words.extend([immediate(ADDIU, 0, T2, 50), addu(S0, S0, T5)]);
    again(&mut words, pass);
    words
}

/// The RSP polls DPC_CURRENT and raises an interrupt after varying waits,
/// while each pass moves MI_INTR_MASK, Status, a TLB entry and FPU values. A
/// timer, a software interrupt and the RSP all interrupt. S2 sums the
/// addresses at which interrupts arrive.
fn busy_guest() -> Vec<u32> {
    const CAUSE: u32 = 13;
    const BGTZ: u32 = 7;
    let mut words = vec![mtc0(ZERO, STATUS)];
    let handler = [
        mfc0(K0, 14),
        addu(S2, S2, K0),
        mtc0(ZERO, CAUSE),
        mfc0(K0, COUNT),
        immediate(ADDIU, K0, K0, 1751),
        mtc0(K0, COMPARE),
        immediate(LUI, 0, K1, 0xa404),
        immediate(ADDIU, 0, K0, 8),
        immediate(SW, K1, K0, 0x10),
        immediate(ADDIU, S4, S4, 1),
        0,
        0,
        0,
        ERET,
        0,
    ];
    put(&mut words, 0x8000, 0x180, &handler);
    put(&mut words, 0x8010, 0, FILL.as_flattened());
    let rsp = [
        immediate(ADDIU, 1, 1, 7),
        immediate(ANDI, 1, 2, 0x1ff),
        mfc0(3, 10),
        addu(4, 4, 3),
        immediate(ADDIU, 2, 2, 0xffff),
        immediate(BGTZ, 2, 0, 0xfffc),
        0,
        immediate(ADDIU, 0, 5, 0x10),
        mtc0(5, 4),
        2 << 26,
        0,
    ];
    put(&mut words, 0xa400, 0x1000, &rsp);
    put(&mut words, 0xa408, 0, &[0]);
    put(&mut words, 0xa404, 0x10, &[1]);
    words.extend((S0..=S4).map(|register| immediate(ADDIU, 0, register, 0)));
    words.extend([
        mfc0(K0, COUNT),
        immediate(ADDIU, K0, K0, 1751),
        mtc0(K0, COMPARE),
        immediate(LUI, 0, T0, 0x2000),
        immediate(ORI, T0, T0, 0x8501),
        mtc0(T0, STATUS),
        0,
        0,
        // No FPU traps.
        17 << 26 | 6 << 21 | 31 << 11,
        // An entry that maps nothing.
        mtc0(ZERO, 0),
        mtc0(ZERO, 2),
        mtc0(ZERO, 3),
        mtc0(ZERO, 5),
        mtc0(ZERO, 10),
        immediate(LUI, 0, T4, 0xa430),
        immediate(LUI, 0, T6, 0x8020),
    ]);
    let pass = words.len();
    words.extend([
        immediate(ADDIU, S1, S1, 1),
        // Clear or set the RSP's bit of the mask.
        immediate(ANDI, S1, T2, 3),
        immediate(ADDIU, 0, T3, 1),
        immediate(BNE, T2, 0, 2),
        0,
        immediate(ADDIU, 0, T3, 2),
        immediate(SW, T4, T3, 12),
        mfc0(T1, 0),
        0x4200_0002, // tlbwi
        0,
        0x4200_0001, // tlbr
        // f2 = S1 / 0, which only raises a flag.
        17 << 26 | 4 << 21 | S1 << 16 | 2 << 11,
        17 << 26 | 4 << 21 | 4 << 11,
        17 << 26 | 20 << 21 | 2 << 11 | 2 << 6 | 0x20,
        17 << 26 | 16 << 21 | 4 << 16 | 2 << 11 | 2 << 6 | 3,
        17 << 26 | T5 << 16 | 2 << 11,
        addu(S0, S0, T5),
        immediate(ANDI, S1, T3, 0x1f),
        immediate(BNE, T3, 0, 2),
        immediate(ADDIU, 0, T2, 0x100),
        mtc0(T2, CAUSE),
        immediate(ANDI, S1, T3, 0xf),
        immediate(BNE, T3, 0, SUBMIT_FILL.len() as u32 + 1),
        immediate(LW, T6, T5, 0),
    ]);
    words.extend(SUBMIT_FILL);
    words.push(addu(S0, S0, T5));
    again(&mut words, pass);
    words
}

/// In one write the RSP sets a signal and raises its interrupt, at about the
/// time that the CPU clears that signal. The interrupt is then either not yet
/// raised or taken first, so the handler always finds the signal set. S3
/// counts the times it does not.
fn signal_guest() -> Vec<u32> {
    let mut words = vec![mtc0(ZERO, STATUS)];
    let handler = [
        immediate(LUI, 0, K1, 0xa404),
        immediate(LW, K1, K0, 0x10),
        immediate(ANDI, K0, K0, 0x200), // signal 2
        immediate(BNE, K0, 0, 2),
        0,
        immediate(ADDIU, S3, S3, 1),
        immediate(ADDIU, 0, K0, 0x2008), // clear signal 2 and the interrupt
        immediate(SW, K1, K0, 0x10),
        immediate(ADDIU, S4, S4, 1),
        0,
        0,
        ERET,
        0,
    ];
    put(&mut words, 0x8000, 0x180, &handler);
    let rsp = [
        immediate(LW, 0, 1, 0),
        immediate(ADDIU, 1, 1, 0xffff),
        immediate(BNE, 1, 0, 0xfffe),
        0,
        immediate(ADDIU, 0, 5, 0x4010), // set signal 2 and the interrupt
        mtc0(5, 4),
        0x0d,
        0,
    ];
    put(&mut words, 0xa400, 0x1000, &rsp);
    put(&mut words, 0xa430, 0xc, &[2]);
    words.extend((S0..=S4).map(|register| immediate(ADDIU, 0, register, 0)));
    words.extend([immediate(ORI, 0, T0, 0x401), mtc0(T0, STATUS), 0, 0, 0]);
    let pass = words.len();
    words.extend([
        immediate(ADDIU, S1, S1, 1),
        immediate(LUI, 0, T4, 0xa404),
        immediate(LUI, 0, T0, 0xa400),
        immediate(ADDIU, 0, T3, 300),
        immediate(SW, T0, T3, 0),
        immediate(LUI, 0, T0, 0xa408),
        immediate(SW, T0, 0, 0),
        immediate(ADDIU, 0, T3, 5), // clear halt and broke
        immediate(SW, T4, T3, 0x10),
        immediate(ANDI, S1, T2, 0x1ff),
        immediate(ADDIU, T2, T2, 200),
        immediate(ADDIU, 0, T3, 0x2000),
    ]);
    words.extend(delay(T2));
    words.extend([
        immediate(SW, T4, T3, 0x10),
        // Until the RSP has halted.
        immediate(LW, T4, T2, 0x10),
        immediate(ANDI, T2, T2, 1),
        immediate(BEQ, T2, 0, 0xfffd),
        0,
        immediate(ADDIU, 0, T2, 100),
    ]);
    words.extend(delay(T2));
    again(&mut words, pass);
    words
}

/// Each pass runs `faulting`, whose handler steps over it.
fn fault_guest(faulting: u32) -> Vec<u32> {
    let mut words = vec![mtc0(ZERO, STATUS)];
    let handler = [
        mfc0(K0, EPC),
        immediate(ADDIU, K0, K0, 4),
        mtc0(K0, EPC),
        0,
        0,
        0,
        ERET,
        0,
    ];
    put(&mut words, 0x8000, 0x180, &handler);
    words.extend([immediate(ADDIU, 0, S1, 0), immediate(LUI, 0, T0, 0x8020)]);
    let pass = words.len();
    words.extend([immediate(ADDIU, S1, S1, 1), faulting, 0]);
    again(&mut words, pass);
    words
}

/// The RSP submits long lists and sums DPC_CURRENT and DPC_STATUS. The CPU
/// only counts, so that it runs whole slices.
fn list_guest() -> Vec<u32> {
    let mut words = vec![
        mtc0(ZERO, STATUS),
        // 200 pipe syncs at 0x100000.
        immediate(LUI, 0, T0, 0x8010),
        immediate(LUI, 0, T1, 0x2700),
        immediate(ADDIU, 0, T2, 200),
        immediate(SW, T0, T1, 0),
        immediate(SW, T0, 0, 4),
        immediate(ADDIU, T0, T0, 8),
        immediate(ADDIU, T2, T2, 0xffff),
        immediate(BNE, T2, 0, 0xfffb),
        0,
    ];
    let rsp = [
        immediate(LUI, 0, 1, 0x10),
        immediate(ORI, 1, 2, 1600),
        mtc0(1, 8),
        mtc0(2, 9),
        immediate(ADDIU, 0, 5, 300),
        mfc0(3, 10),
        addu(4, 4, 3),
        mfc0(6, 11),
        addu(7, 7, 6),
        immediate(ADDIU, 5, 5, 0xffff),
        immediate(BNE, 5, 0, 0xfffa),
        0,
        2 << 26 | 2,
        0,
    ];
    put(&mut words, 0xa400, 0x1000, &rsp);
    put(&mut words, 0xa408, 0, &[0]);
    words.extend((S0..=S4).map(|register| immediate(ADDIU, 0, register, 0)));
    put(&mut words, 0xa404, 0x10, &[1]);
    let pass = words.len();
    words.extend([
        immediate(ADDIU, S1, S1, 1),
        addu(S0, S0, S1),
        immediate(ANDI, S0, S3, 0xff),
        addu(S2, S2, S3),
    ]);
    again(&mut words, pass);
    words
}

/// Calls a function `distance` bytes past the call, over and over.
fn calling_guest(distance: usize) -> Vec<u32> {
    let mut words = vec![mtc0(ZERO, STATUS), immediate(ADDIU, 0, S1, 0)];
    // Each side then lies within one line.
    while !words.len().is_multiple_of(8) {
        words.push(0);
    }
    let pass = words.len();
    let function = LOAD + (4 * pass + distance) as u32;
    let jump = |target: u32, link: u32| (2 | link) << 26 | (target >> 2 & 0x03ff_ffff);
    words.extend([jump(function, 1), 0, jump(LOAD + 4 * pass as u32, 0), 0]);
    words.resize(pass + distance / 4, 0);
    words.extend([JR_RA, immediate(ADDIU, S1, S1, 1)]);
    words
}

/// Loads a word and stores another `distance` bytes past it, over and over. It
/// can also invalidate the line of the first each pass.
fn loading_guest(distance: u32, invalidates: bool) -> Vec<u32> {
    let mut words = vec![
        mtc0(ZERO, STATUS),
        immediate(ADDIU, 0, S1, 0),
        immediate(LUI, 0, T0, 0x8010),
    ];
    let pass = words.len();
    words.extend([
        immediate(LW, T0, T1, 0),
        immediate(SW, T0, 0, distance),
        // CACHE, Hit Invalidate D
        if invalidates {
            immediate(0x2f, T0, 0x11, 0)
        } else {
            0
        },
        immediate(ADDIU, S1, S1, 1),
    ]);
    again(&mut words, pass);
    words
}

/// Each pass submits a fill of 0x200000 to the RDP, waits a varying time, and
/// reads and writes the filled memory, once in a jump's delay slot. A timer
/// interrupt counts in S4. S2 sums Count, so any change of guest time shows.
fn guest() -> Vec<u32> {
    guest_after(|_| {})
}

/// As [`guest`], and the RSP waits throughout for DPC_CURRENT to change,
/// counting the changes in its own t2. A lap of the wait is three words.
fn waiting_guest() -> Vec<u32> {
    let rsp = [
        mfc0(9, 10),
        mfc0(8, 10), // wait: mfc0 t0, DPC_CURRENT
        immediate(BEQ, 8, 9, 0xfffe),
        0,
        immediate(ADDIU, 10, 10, 1),
        immediate(ORI, 8, 9, 0),
        2 << 26 | 1, // j wait
        0,
    ];
    guest_after(|words| {
        put(words, 0xa400, 0x1000, &rsp);
        put(words, 0xa408, 0, &[0]);
        put(words, 0xa404, 0x10, &[1]);
    })
}

/// `first` adds words that run once before the passes.
fn guest_after(first: impl FnOnce(&mut Vec<u32>)) -> Vec<u32> {
    let mut words = vec![mtc0(ZERO, STATUS)];
    first(&mut words);
    let handler = [
        mfc0(K0, COUNT),
        immediate(ADDIU, K0, K0, 5000),
        mtc0(K0, COMPARE),
        immediate(ADDIU, S4, S4, 1),
        0,
        0,
        0,
        ERET,
        0,
    ];
    put(&mut words, 0x8000, 0x180, &handler);
    // Each pass replaces the fill color.
    put(&mut words, 0x8010, 0, FILL.as_flattened());
    words.extend((S0..=S4).map(|register| immediate(ADDIU, 0, register, 0)));
    words.extend([
        mfc0(K0, COUNT),
        immediate(ADDIU, K0, K0, 5000),
        mtc0(K0, COMPARE),
        immediate(ORI, 0, T0, 0x8001),
        mtc0(T0, STATUS),
        0,
        0,
        0,
    ]);
    let pass = words.len();
    let wait = |mask: u32, least: u32| {
        [
            immediate(ANDI, S1, T3, mask),
            immediate(ADDIU, T3, T3, least),
            immediate(ADDIU, T3, T3, 0xffff),
            immediate(BNE, T3, 0, 0xfffe),
            addu(S0, S0, T3),
        ]
    };
    words.extend([
        immediate(ADDIU, S1, S1, 1),
        immediate(LUI, 0, T0, 0x8010),
        immediate(SW, T0, S1, 36),
        immediate(LUI, 0, T1, 0xa410),
        immediate(LUI, 0, T2, 0x0010),
        immediate(SW, T1, T2, 0),
        immediate(ADDIU, T2, T2, 64),
        immediate(SW, T1, T2, 4),
    ]);
    words.extend(wait(0xff, 3));
    let evict = words.len();
    words.extend([0, 0]);
    // The call ends a cache line and its slot starts the next one.
    while words.len() % 8 != 5 {
        words.push(0);
    }
    words.extend([immediate(LUI, 0, T4, 0x8020), immediate(SW, T4, S0, 3096)]);
    let call = words.len();
    words.extend([0, immediate(LW, T4, T5, 16), addu(S0, S0, T5)]);
    words.extend(wait(0x5ff, 1));
    words.extend([
        immediate(SH, T4, S1, 32),
        mfc0(S3, COUNT),
        0,
        addu(S2, S2, S3),
    ]);
    let branch = words.len() as u32;
    words.extend([immediate(BEQ, 0, 0, pass as u32 - branch - 1), 0]);
    let link = |word: usize| 3 << 26 | (LOAD / 4 + word as u32) & 0x03ff_ffff;
    // The function replaces the cache line that holds the call, and an empty
    // one, called earlier in the pass, the line that holds the call's slot.
    // So both take a fill in every pass, and drawing can pause between them.
    words.resize(call + 0x1000, 0);
    words[call] = link(words.len());
    words.extend([immediate(LW, T4, T6, 64), JR_RA, addu(S0, S0, T6)]);
    words.resize(call + 1 + 0x2000, 0);
    words[evict] = link(words.len());
    words.extend([JR_RA, 0]);
    words
}

fn cartridge(words: &[u32]) -> CartridgeImage {
    let half = |value: u16| value.to_be_bytes().to_vec();
    let word = |value: u32| value.to_be_bytes().to_vec();
    let bytes = 4 * words.len() as u32;
    let mut elf = b"\x7fELF\x01\x02\x01\0\0\0\0\0\0\0\0\0".to_vec();
    elf.extend([half(2), half(8), word(1), word(LOAD), word(52), word(0)].concat());
    elf.extend([word(0x2000_0000), half(52), half(32), half(1)].concat());
    elf.extend([half(40), half(0), half(0)].concat());
    elf.extend([word(1), word(128), word(LOAD), word(LOAD), word(bytes)].concat());
    elf.extend([word(bytes), word(7), word(16)].concat());
    elf.resize(128, 0);
    elf.extend(words.iter().flat_map(|word| word.to_be_bytes()));
    let mut rom =
        include_bytes!("../../../crates/pinch64-core/tests/fixtures/libdragon-ipl3-prod.z64")
            .to_vec();
    rom.resize(rom.len().next_multiple_of(256) + 2 * 256, 0);
    rom.extend(elf);
    rom.resize(rom.len().next_multiple_of(0x1000), 0);
    CartridgeImage::from_bytes(rom).unwrap()
}

#[derive(Clone)]
struct Host {
    guest: fn() -> Vec<u32>,
    defer: bool,
    /// Move to a new machine by snapshot at every Nth drawing pause.
    restore_every: Option<u64>,
    /// Most instructions per request.
    request: Option<u64>,
    options: Options,
}

impl Default for Host {
    fn default() -> Self {
        Self {
            guest,
            defer: false,
            restore_every: None,
            request: None,
            options: Options::default(),
        }
    }
}

struct Run {
    machine: Machine,
    host: Host,
    color: u32,
    pauses: u64,
}

impl Host {
    fn machine(&self) -> Machine {
        let mut machine = Machine::start_cartridge_ipl3(cartridge(&(self.guest)())).unwrap();
        machine.set_flat_engine(
            Box::new(Hybrid::new(self.options.clone())),
            self.options.contract,
        );
        assert!(machine.set_rdp_output(RdpOutput::Host));
        machine.set_rdp_deferral(self.defer);
        machine
    }
}

impl Run {
    /// Draw as the renderer would: the guest submits only fills of one area.
    fn draw(&mut self) {
        // The window would clock the RSP beside the slices.
        assert!(!self.machine.can_extend_pending_draw());
        let list = self.machine.take_rdp_commands().unwrap();
        assert!(!list.incomplete);
        let mut fills = Vec::new();
        for command in &list.commands {
            match command[0] >> 24 & 0x3f {
                0x37 => self.color = command[1],
                0x36 => fills.push(self.color.to_be_bytes().repeat(768)),
                _ => {}
            }
        }
        self.pauses += 1;
        if self
            .host
            .restore_every
            .is_some_and(|every| self.pauses.is_multiple_of(every))
        {
            let mut machine = self.host.machine();
            let snapshot = Snapshot::from_bytes(&self.machine.snapshot_bytes(), &machine).unwrap();
            machine.restore(&snapshot);
            self.machine = machine;
        }
        let writes: Vec<_> = fills
            .iter()
            .map(|bytes| RdpWrite {
                address: 0x20_0000,
                bytes,
            })
            .collect();
        self.machine
            .finish_rdp_submission(RdpCompletion {
                writes: &writes,
                hidden: &[],
                tmem: None,
            })
            .unwrap();
    }

    fn run_until(&mut self, at: GuestTime) {
        loop {
            let report = self.machine.run(RunRequest {
                stop_at: None,
                instruction_budget: self.host.request.unwrap_or(u64::MAX),
                event_at: Some(at),
            });
            match report.exit {
                ExecutionExit::EventDue { .. } => break,
                ExecutionExit::RdpOutputPending => self.draw(),
                ExecutionExit::BudgetExhausted
                | ExecutionExit::InterruptDelivered
                | ExecutionExit::AddressErrorDelivered { .. }
                | ExecutionExit::SoftwareExceptionDelivered { .. } => {}
                exit => panic!("{exit:?} at {:x?}", self.machine.observe_cpu().pc),
            }
        }
        if self.machine.publish_rdp_output() {
            self.draw();
        }
    }
}

impl Run {
    fn new(host: Host) -> Self {
        Self {
            machine: host.machine(),
            host,
            color: 0x1234_5678,
            pauses: 0,
        }
    }

    fn register(&self, index: u32) -> u64 {
        self.machine.observe_cpu().register(index as u8).unwrap()
    }

    /// State digests at fixed guest times.
    fn digests(&mut self) -> Vec<[u8; 32]> {
        let mut at = 4_000_000;
        (0..120)
            .map(|index| {
                at += 17_001 + index * 131;
                self.run_until(GuestTime::from_ticks(at));
                self.machine.state_digest()
            })
            .collect()
    }
}

fn digests(host: Host) -> Vec<[u8; 32]> {
    let mut run = Run::new(host);
    let digests = run.digests();
    assert!(run.register(S1) > 200, "{} passes", run.register(S1));
    assert!(run.register(S4) > 200, "{} timers", run.register(S4));
    assert!(run.pauses > 200, "{} drawing pauses", run.pauses);
    digests
}

#[test]
fn host_choices_do_not_change_guest_state() {
    let expected = digests(Host::default());
    let check = |name: &str, host: Host| {
        let actual = digests(host);
        let first = expected.iter().zip(&actual).position(|(a, b)| a != b);
        assert_eq!(first, None, "{name}");
    };
    let deferred = Host {
        defer: true,
        ..Host::default()
    };
    check("drawing late", deferred.clone());
    check(
        "restoring at drawing pauses",
        Host {
            restore_every: Some(3),
            ..deferred.clone()
        },
    );
    check(
        "restoring without deferral",
        Host {
            restore_every: Some(5),
            ..Host::default()
        },
    );
    for request in [1, 97] {
        check(
            &format!("{request} instructions at a time"),
            Host {
                request: Some(request),
                ..deferred.clone()
            },
        );
    }
    check(
        "prepared code",
        Host {
            options: Options {
                prepare: true,
                ..Options::default()
            },
            ..deferred
        },
    );
}

#[test]
fn events_keep_their_order_around_drawing_pauses() {
    for (name, guest) in [
        ("DMA", dma_guest as fn() -> Vec<u32>),
        ("timer", timer_guest),
        ("delay slot", slot_guest),
    ] {
        let mut expected = None;
        for (defer, request) in [
            (false, None),
            (true, None),
            (true, Some(1)),
            (false, Some(97)),
        ] {
            let mut run = Run::new(Host {
                guest,
                defer,
                request,
                ..Host::default()
            });
            let digests = run.digests();
            // Every pass has one interrupt.
            let (passes, interrupts) = (run.register(S1), run.register(S4));
            assert!(passes > 200, "{name}: {passes} passes");
            assert!(
                passes - interrupts <= 1,
                "{name}: {interrupts} interrupts in {passes} passes, deferral {defer}"
            );
            let first = digests
                .iter()
                .zip(expected.get_or_insert_with(|| digests.clone()))
                .position(|(a, b)| a != b);
            assert_eq!(first, None, "{name}: deferral {defer}, request {request:?}");
        }
    }
}

/// The cost of an instruction, when the host draws, how much it asks for and
/// restoring a snapshot do not change where interrupts arrive.
#[test]
fn steps_within_a_slice_do_not_depend_on_the_host() {
    std::thread::scope(|scope| {
        for (name, guest) in [
            ("masking", masking_guest as fn() -> Vec<u32>),
            ("busy", busy_guest),
            ("waiting", waiting_guest),
            ("delay slot", slot_guest),
        ] {
            scope.spawn(move || compare_hosts(name, guest));
        }
    });
}

fn compare_hosts(name: &str, guest: fn() -> Vec<u32>) {
    for cpu_quarter_ticks in [4, 5, 7] {
        let digests = |defer, request, restore_every| {
            let mut run = Run::new(Host {
                guest,
                defer,
                request,
                restore_every,
                options: Options {
                    contract: Contract {
                        cpu_quarter_ticks,
                        ..Contract::default()
                    },
                    ..Options::default()
                },
            });
            let digests = run.digests();
            let (interrupts, pauses) = (run.register(S4), run.pauses);
            assert!(interrupts > 200, "{name}: {interrupts} interrupts");
            assert!(pauses > 200, "{name}: {pauses} drawing pauses");
            (digests, run.machine.flat_engine().unwrap().1)
        };
        let (expected, stats) = digests(false, None, None);
        if name == "masking" {
            // Only interrupts, submissions and arrivals end slices.
            assert!(stats.slices < stats.steps / 4, "{stats:?}");
        }
        for (defer, request, restore_every) in [
            (true, None, None),
            (false, Some(97), None),
            (true, Some(13), Some(3)),
        ] {
            let (actual, _) = digests(defer, request, restore_every);
            let first = actual.iter().zip(&expected).position(|(a, b)| a != b);
            let differ = actual.iter().zip(&expected).filter(|(a, b)| a != b).count();
            assert_eq!(
                first, None,
                "{name}: {differ} differ at cost {cpu_quarter_ticks}, deferral {defer}, \
                     request {request:?}, restore {restore_every:?}"
            );
        }
    }
}

#[test]
fn an_interrupt_comes_before_the_device_access_that_finds_it() {
    let mut run = Run::new(Host {
        guest: signal_guest,
        ..Host::default()
    });
    run.run_until(GuestTime::from_ticks(12_000_000));
    let (missed, interrupts) = (run.register(S3), run.register(S4));
    assert!(interrupts > 500, "{interrupts} interrupts");
    assert_eq!(missed, 0, "of {interrupts}");
}

/// Parts of a tick are carried, so that code costs the same however slices,
/// requests and snapshots divide it.
#[test]
fn instructions_cost_what_the_contract_says() {
    for (quarters, request) in [(4, None), (5, None), (5, Some(1)), (7, Some(7))] {
        let mut run = Run::new(Host {
            guest: list_guest,
            request,
            options: Options {
                contract: Contract {
                    cpu_quarter_ticks: quarters,
                    ..Contract::default()
                },
                ..Options::default()
            },
            ..Host::default()
        });
        run.run_until(GuestTime::from_ticks(4_000_000));
        let start = (run.machine.observe_cpu().time, run.register(S1));
        run.run_until(GuestTime::from_ticks(5_000_000));
        let ticks = run.machine.observe_cpu().time.ticks() - start.0.ticks();
        // A pass is six instructions that do not wait for one another, and
        // each end can be within a pass.
        let passes = run.register(S1) - start.1;
        assert!(
            (4 * ticks).abs_diff(u64::from(6 * quarters) * passes) <= 44,
            "{ticks} in {passes} passes"
        );
    }
}

/// The VR4300's instruction cache is direct mapped, with 16 KiB in lines of 32
/// bytes. A call between two places 16 KiB apart fills both lines each pass,
/// at 44 ticks each. One line further on, it fills none.
#[test]
fn a_call_that_shares_a_cache_line_index_pays_for_two_fills() {
    let pass_quarters = |distance: usize, request| {
        let mut run = Run::new(Host {
            guest: if distance == 0x4000 {
                || calling_guest(0x4000)
            } else {
                || calling_guest(0x4020)
            },
            request,
            ..Host::default()
        });
        run.run_until(GuestTime::from_ticks(8_000_000));
        let start = (run.machine.observe_cpu().time, run.register(S1));
        run.run_until(GuestTime::from_ticks(9_000_000));
        let ticks = run.machine.observe_cpu().time.ticks() - start.0.ticks();
        4.0 * ticks as f64 / (run.register(S1) - start.1) as f64
    };
    for request in [None, Some(1), Some(7)] {
        // Six instructions: a call, a return and a jump, each with its slot.
        let (shared, apart) = (
            pass_quarters(0x4000, request),
            pass_quarters(0x4020, request),
        );
        assert!((apart - 24.0).abs() < 0.1, "{apart} at request {request:?}");
        assert!(
            (shared - 24.0 - 2.0 * 44.0 * 4.0).abs() < 0.5,
            "{shared} at request {request:?}"
        );
    }
}

/// The data cache is direct mapped, with 8 KiB in lines of 16 bytes.
#[test]
fn data_that_shares_a_cache_line_index_pays_for_its_fills() {
    let pass_quarters = |distance, invalidates| {
        let mut run = Run::new(Host {
            guest: match (distance, invalidates) {
                (0x2000, _) => || loading_guest(0x2000, false),
                (_, false) => || loading_guest(0x2010, false),
                (_, true) => || loading_guest(0x2010, true),
            },
            request: Some(7),
            ..Host::default()
        });
        run.run_until(GuestTime::from_ticks(8_000_000));
        let start = (run.machine.observe_cpu().time, run.register(S1));
        run.run_until(GuestTime::from_ticks(9_000_000));
        let ticks = run.machine.observe_cpu().time.ticks() - start.0.ticks();
        4.0 * ticks as f64 / (run.register(S1) - start.1) as f64
    };
    // Six instructions a pass.
    let contract = Contract::default();
    let pass = 6.0 * f64::from(contract.cpu_quarter_ticks);
    let fill = f64::from(contract.data_fill_instructions * contract.cpu_quarter_ticks);
    for (distance, invalidates, fills) in [
        (0x2010, false, 0.0),
        (0x2000, false, 2.0),
        (0x2010, true, 1.0),
    ] {
        let quarters = pass_quarters(distance, invalidates);
        assert!(
            (quarters - pass - fills * fill).abs() < 0.5,
            "{quarters} at {distance:#x}, {invalidates}"
        );
    }
}

/// With the video output off no field ever starts, so only the budget ends a
/// request for one. A guest that waits for an interrupt must use it up too.
#[test]
fn a_field_request_ends_while_the_guest_waits_with_the_video_output_off() {
    let mut run = Run::new(Host {
        guest: || {
            vec![
                mtc0(ZERO, STATUS),
                // VI_CTRL: no picture.
                immediate(LUI, 0, T0, 0xa440),
                immediate(SW, T0, 0, 0),
                immediate(BEQ, 0, 0, 0xffff),
                0,
            ]
        },
        ..Host::default()
    });
    run.run_until(GuestTime::from_ticks(4_000_000));
    let before = run.machine.observe_cpu().time.ticks();
    let report = run.machine.run_to_field(2_000_000).unwrap();
    assert_eq!(report.exit, ExecutionExit::BudgetExhausted);
    assert_eq!(report.retired, 2_000_000);
    // The wait can go on to the end of a video line.
    let ticks = run.machine.observe_cpu().time.ticks() - before;
    assert!((2_000_000..2_010_000).contains(&ticks), "{ticks} ticks");
}

/// JustFire measures five cycles for a SYSCALL and six for a load fault, one
/// of them outside what is owed. A misaligned store owes nothing here.
#[test]
fn a_delivered_exception_pays_the_time_it_owes() {
    let pass_ticks = |guest: fn() -> Vec<u32>| {
        let mut run = Run::new(Host {
            guest,
            ..Host::default()
        });
        run.run_until(GuestTime::from_ticks(4_000_000));
        let start = (run.machine.observe_cpu().time, run.register(S1));
        run.run_until(GuestTime::from_ticks(5_000_000));
        let ticks = run.machine.observe_cpu().time.ticks() - start.0.ticks();
        ticks as f64 / (run.register(S1) - start.1) as f64
    };
    let store = pass_ticks(|| fault_guest(immediate(SW, T0, 0, 1)));
    let load = pass_ticks(|| fault_guest(immediate(LW, T0, T1, 1)));
    let syscall = pass_ticks(|| fault_guest(0x0c));
    assert!((load - store - 5.0).abs() < 0.1, "{load} against {store}");
    assert!(
        (syscall - store - 4.0).abs() < 0.1,
        "{syscall} against {store}"
    );
}

#[test]
fn a_snapshot_within_a_slice_continues_the_same() {
    let host = Host {
        guest: list_guest,
        ..Host::default()
    };
    let new = || {
        let mut machine = Machine::start_cartridge_ipl3(cartridge(&(host.guest)())).unwrap();
        machine.set_flat_engine(
            Box::new(Hybrid::new(host.options.clone())),
            host.options.contract,
        );
        machine
    };
    let step = |machine: &mut Machine, count: u64| {
        let report = machine.run(RunRequest {
            stop_at: None,
            instruction_budget: count,
            event_at: None,
        });
        assert_eq!(report.exit, ExecutionExit::BudgetExhausted);
    };
    let mut machine = new();
    step(&mut machine, 3_000_000);
    assert!(machine.observe_cpu().register(S1 as u8).unwrap() > 1000);
    for index in 0..60 {
        step(&mut machine, 437);
        let mut copy = new();
        copy.restore(&Snapshot::from_bytes(&machine.snapshot_bytes(), &copy).unwrap());
        assert_eq!(machine.state_digest(), copy.state_digest());
        step(&mut machine, 6000);
        step(&mut copy, 6000);
        assert_eq!(
            machine.state_digest(),
            copy.state_digest(),
            "snapshot {index}"
        );
    }
}

#[test]
fn the_takeover_point_does_not_depend_on_requests() {
    let engaged = |request| {
        let mut run = Run::new(Host {
            request,
            ..Host::default()
        });
        run.run_until(GuestTime::from_ticks(4_000_000));
        run.machine.flat_engine().unwrap().1.engaged_at
    };
    let expected = engaged(None);
    assert!(expected.is_some());
    for request in [1, 2, 7, 97, 997] {
        assert_eq!(engaged(Some(request)), expected, "{request} at a time");
    }
}

/// The machine's own field loop asks for the rest of a budget after each video
/// line. A burst can pass the budget by a delay slot just as a line is due.
#[test]
fn a_field_request_keeps_to_its_budget() {
    let mut run = Run::new(Host {
        guest: list_guest,
        ..Host::default()
    });
    run.run_until(GuestTime::from_ticks(4_000_000));
    for budget in 300..700 {
        for _ in 0..40 {
            let report = run.machine.run_to_field(budget).unwrap();
            match report.exit {
                ExecutionExit::RdpOutputPending => run.draw(),
                ExecutionExit::BudgetExhausted | ExecutionExit::EventDue { .. } => {}
                exit => panic!("{exit:?}"),
            }
            assert!(
                report.retired <= budget + 1,
                "{} of {budget}",
                report.retired
            );
        }
    }
}

#[test]
fn a_wait_for_the_rdp_ends_the_same_around_drawing_pauses() {
    // The RSP waits while the host draws each pass's fill, at once and
    // deferred. At half a tick a word, laps also pass between arrivals.
    for (rsp_half_ticks, defer) in [(3, false), (3, true), (1, false), (1, true)] {
        let run = |every_lap| {
            let mut run = Run::new(Host {
                guest: waiting_guest,
                defer,
                options: Options {
                    every_lap,
                    contract: Contract {
                        rsp_half_ticks,
                        ..Contract::default()
                    },
                    ..Options::default()
                },
                ..Host::default()
            });
            let digests = run.digests();
            assert!(run.pauses > 200, "{} drawing pauses", run.pauses);
            (digests, run.machine.flat_engine().unwrap().1.rsp_poll_laps)
        };
        let (passing, laps) = run(false);
        let (each, none) = run(true);
        assert_eq!(passing, each);
        assert!(laps > 100_000, "{laps} laps passed");
        assert_eq!(none, 0);
    }
}

/// Draws one thing a pass and waits for its Sync Full. S0 sums the Count
/// that the waits take. The RSP submits the commands with `by_rsp`.
fn timed_guest(modes: u32, corner: [u32; 2], by_rsp: bool) -> Vec<u32> {
    let mut words = vec![mtc0(ZERO, STATUS)];
    let list = [
        [0x3f10_003f, 0x0020_0000],
        [0x2d00_0000, ((256 * 4) << 12) | (240 * 4)],
        [modes, 0],
        corner,
        [0x2700_0000, 0],
        [0x2700_0000, 0],
        [0x2700_0000, 0],
        [0x2900_0000, 0],
    ];
    // Uncached, so that the reference machine's RDP reads it too.
    put(&mut words, 0xa010, 0, list.as_flattened());
    words.extend((S0..=S4).map(|register| immediate(ADDIU, 0, register, 0)));
    words.push(immediate(LUI, 0, T4, 0xa430));
    let rsp = [
        immediate(LUI, 0, 1, 0x10),
        immediate(ORI, 1, 2, 64),
        mtc0(1, 8),
        mtc0(2, 9),
        0x0d, // break
        0,
    ];
    put(&mut words, 0xa400, 0x1000, &rsp);
    let pass = words.len();
    let submit = if by_rsp {
        words.extend([
            immediate(LUI, 0, T1, 0xa408),
            immediate(SW, T1, 0, 0),
            immediate(LUI, 0, T1, 0xa404),
            immediate(ADDIU, 0, T2, 5),
        ]);
        immediate(SW, T1, T2, 0x10) // clear halt and broke
    } else {
        words.extend(&SUBMIT_FILL[..4]);
        SUBMIT_FILL[4]
    };
    words.extend([
        mfc0(S2, COUNT),
        submit,
        // Until MI_INTR has the RDP's bit.
        immediate(LW, T4, T3, 8),
        immediate(ANDI, T3, T3, 0x20),
        immediate(BEQ, T3, 0, 0xfffd),
        0,
        mfc0(S3, COUNT),
        immediate(ADDIU, 0, T3, 0x800),
        immediate(SW, T4, T3, 0),
        S3 << 21 | S2 << 16 | T3 << 11 | 0x23, // subu t3, s3, s2
        addu(S0, S0, T3),
        immediate(ADDIU, S1, S1, 1),
    ]);
    again(&mut words, pass);
    words
}

const TIMED_RECTANGLE: [u32; 2] = [0x3600_0000 | (256 * 4) << 12 | (64 * 4), 0];

/// 256 by 64 pixels. In one-cycle mode the rows take (322 + 256 * 24) / 16
/// ticks each, 25,864 in all.
fn timed_rectangle() -> Vec<u32> {
    timed_guest(0x2f00_0000, TIMED_RECTANGLE, false)
}

fn timed_by_rsp() -> Vec<u32> {
    timed_guest(0x2f00_0000, TIMED_RECTANGLE, true)
}

fn timed_fill() -> Vec<u32> {
    timed_guest(
        0x2f30_0000,
        [0x3600_0000 | (255 * 4) << 12 | (63 * 4), 0],
        false,
    )
}

/// A run of `guest` that takes `percent` of the reference's drawing time.
fn timed(guest: fn() -> Vec<u32>, drawing_percent: u32) -> Run {
    Run::new(Host {
        guest,
        options: Options {
            contract: Contract {
                drawing_percent,
                ..Contract::default()
            },
            ..Options::default()
        },
        ..Host::default()
    })
}

/// The mean time of the next passes in CPU ticks, two for each Count.
fn pass_ticks(run: &mut Run) -> u64 {
    let at = |run: &mut Run, ticks| {
        let now = run.machine.observe_cpu().time.ticks();
        run.run_until(GuestTime::from_ticks(now + ticks));
        (run.register(S0), run.register(S1))
    };
    let start = at(run, 100_000);
    let end = at(run, 2_000_000);
    assert!(end.1 > start.1 + 20, "{} passes", end.1 - start.1);
    2 * (end.0 - start.0) / (end.1 - start.1)
}

fn started(mut run: Run) -> Run {
    run.run_until(GuestTime::from_ticks(4_000_000));
    assert!(run.machine.flat_engine().unwrap().1.engaged_at.is_some());
    run
}

/// Each read of MI_INTR ends a slice, so a wait is seen to within a few laps.
fn near(ticks: u64, expected: u64) {
    assert!(ticks.abs_diff(expected) < 60, "{ticks}, not {expected}");
}

#[test]
fn a_contract_scales_the_drawing_time_the_guest_sees() {
    for guest in [timed_rectangle, timed_by_rsp] {
        let mut whole = started(timed(guest, 100));
        let whole = pass_ticks(&mut whole);
        let mut half = started(timed(guest, 50));
        near(whole - pass_ticks(&mut half), 25_864 / 2);
        let mut none = started(timed(guest, 0));
        near(whole - pass_ticks(&mut none), 25_864);
    }

    let mut filled = started(timed(timed_fill, 100));
    let filled = pass_ticks(&mut filled);
    let mut unscaled = started(timed(timed_fill, 0));
    assert_eq!(pass_ticks(&mut unscaled), filled);
}

/// The reference machine charges the whole time, before the runtime takes
/// over and after it gives the guest back.
#[test]
fn the_reference_machine_never_takes_the_contracts_drawing_time() {
    let mut plain = timed(timed_rectangle, 100);
    let mut scaled = timed(timed_rectangle, 0);
    for run in [&mut plain, &mut scaled] {
        run.machine.hold_flat(true);
    }
    assert_eq!(plain.digests(), scaled.digests());
    assert!(scaled.register(S1) > 20, "{} passes", scaled.register(S1));
    assert!(scaled.machine.flat_engine().unwrap().1.engaged_at.is_none());
    let reference = pass_ticks(&mut scaled);

    scaled.machine.hold_flat(false);
    near(reference - pass_ticks(&mut scaled), 25_864);
    assert!(scaled.machine.flat_engine().unwrap().1.engaged_at.is_some());

    scaled.machine.hold_flat(true);
    near(pass_ticks(&mut scaled), reference);
    assert!(
        scaled
            .machine
            .flat_engine()
            .unwrap()
            .1
            .released_at
            .is_some()
    );
}

/// A snapshot keeps the drawing time it was taken under, also in a machine
/// whose own contract is another.
#[test]
fn a_snapshot_keeps_its_drawing_time() {
    for (taken, own) in [(50, 100), (100, 50), (50, 50)] {
        let mut run = started(timed(timed_rectangle, taken));
        let mut other = timed(timed_rectangle, own);
        let bytes = run.machine.snapshot_bytes();
        let snapshot = Snapshot::from_bytes(&bytes, &other.machine).unwrap();
        other.machine.restore(&snapshot);
        assert_eq!(other.machine.flat_contract().drawing_percent, taken);
        assert_eq!(other.digests(), run.digests());
    }
}

/// No command comes before the takeover, so just after it two
/// machines differ in their contracts alone.
#[test]
fn a_digest_tells_drawing_times_apart() {
    let mut before = None;
    for percent in [100, 50, 49] {
        let mut run = timed(timed_rectangle, percent);
        while run.machine.flat_engine().unwrap().1.engaged_at.is_none() {
            let now = run.machine.observe_cpu().time.ticks();
            run.run_until(GuestTime::from_ticks(now + 100));
        }
        assert_eq!(run.pauses, 0);
        let state = (run.machine.observe_cpu(), run.machine.state_digest());
        if let Some((cpu, digest)) = before.replace(state) {
            assert_eq!(cpu, state.0);
            assert_ne!(digest, state.1);
        }
    }
}

#[test]
fn host_choices_change_nothing_under_another_drawing_time() {
    let digests = |defer, request, restore_every, prepare| {
        let mut host = timed(timed_rectangle, 50).host;
        host.options.contract.rsp_half_ticks = 1;
        host.options.prepare = prepare;
        let mut run = Run::new(Host {
            defer,
            request,
            restore_every,
            ..host
        });
        let digests = run.digests();
        assert!(run.pauses > 20, "{} drawing pauses", run.pauses);
        digests
    };
    let expected = digests(false, None, None, false);
    assert_eq!(digests(true, None, None, false), expected);
    assert_eq!(digests(true, Some(13), Some(3), false), expected);
    assert_eq!(digests(true, None, None, true), expected);
}

#[test]
#[should_panic(expected = "drawing_percent: 101")]
fn drawing_takes_at_most_the_reference_time() {
    timed(timed_rectangle, 101);
}
