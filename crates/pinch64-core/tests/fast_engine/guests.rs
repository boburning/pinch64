// SPDX-License-Identifier: GPL-3.0-or-later

//! Small guests that boot through libdragon's IPL3.

use pinch64_core::{
    CartridgeImage, Engine, ExecutionExit, Machine, RunRequest, Snapshot, VirtualAddress,
};
use std::collections::BTreeMap;
use std::sync::Mutex;

pub const LOAD: u32 = 0x8001_0000;

pub const ZERO: u32 = 0;
pub const T0: u32 = 8;
pub const T1: u32 = 9;
pub const T2: u32 = 10;
pub const T3: u32 = 11;
pub const T4: u32 = 12;
pub const T5: u32 = 13;
pub const T6: u32 = 14;
pub const S0: u32 = 16;
pub const S1: u32 = 17;
pub const S2: u32 = 18;
pub const S3: u32 = 19;
pub const S4: u32 = 20;
pub const K0: u32 = 26;
pub const K1: u32 = 27;

pub const BEQ: u32 = 4;
pub const BNE: u32 = 5;
pub const ADDIU: u32 = 9;
pub const ANDI: u32 = 12;
pub const ORI: u32 = 13;
pub const LUI: u32 = 15;
pub const LW: u32 = 35;
pub const SH: u32 = 41;
pub const SW: u32 = 43;
pub const ERET: u32 = 0x4200_0018;
pub const JR_RA: u32 = 0x03e0_0008;

pub fn immediate(op: u32, rs: u32, rt: u32, value: u32) -> u32 {
    op << 26 | rs << 21 | rt << 16 | (value & 0xffff)
}

pub fn addu(rd: u32, rs: u32, rt: u32) -> u32 {
    rs << 21 | rt << 16 | rd << 11 | 0x21
}

pub fn mfc0(rt: u32, rd: u32) -> u32 {
    0x4000_0000 | rt << 16 | rd << 11
}

pub fn mtc0(rt: u32, rd: u32) -> u32 {
    0x4080_0000 | rt << 16 | rd << 11
}

pub const COUNT: u32 = 9;
pub const COMPARE: u32 = 11;
pub const STATUS: u32 = 12;
pub const EPC: u32 = 14;
pub const CACHE: u32 = 47;

/// Fill 64 by 24 pixels at 0x200000 with a color.
pub const FILL: [[u32; 2]; 8] = [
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
pub fn put(words: &mut Vec<u32>, high: u32, offset: u32, values: &[u32]) {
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
pub fn again(words: &mut Vec<u32>, pass: usize) {
    let distance = (pass as u32).wrapping_sub(words.len() as u32 + 1);
    words.extend([immediate(BEQ, 0, 0, distance), 0]);
}

/// Count `register` down to zero.
pub fn delay(register: u32) -> [u32; 3] {
    [
        immediate(ADDIU, register, register, 0xffff),
        immediate(BNE, register, 0, 0xfffe),
        0,
    ]
}

/// Submit the commands at 0x100000. The last word starts them.
pub const SUBMIT_FILL: [u32; 5] = [
    LUI << 26 | T1 << 16 | 0xa410,
    LUI << 26 | T2 << 16 | 0x0010,
    SW << 26 | T1 << 21 | T2 << 16,
    ADDIU << 26 | T2 << 21 | T2 << 16 | 64,
    SW << 26 | T1 << 21 | T2 << 16 | 4,
];

/// The RSP ends a delay of varying length with an interrupt while the CPU
/// starts an SP DMA from memory that waits for a fill. S2 sums the addresses
/// at which interrupts arrive.
pub fn dma_guest() -> Vec<u32> {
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
pub fn timer_guest() -> Vec<u32> {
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
pub fn slot_guest() -> Vec<u32> {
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
pub fn masking_guest() -> Vec<u32> {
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
pub fn busy_guest() -> Vec<u32> {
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
pub fn signal_guest() -> Vec<u32> {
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

/// Starts an RSP program that counts `turns` down and halts with an
/// interrupt. S1 counts these tasks and S0 sums the Count that each took: until
/// the interrupt, or until the CPU reads that the RSP has halted.
pub fn task_guest(turns: u32, waits_for_interrupt: bool) -> Vec<u32> {
    let mut words = vec![mtc0(ZERO, STATUS)];
    let since_start = [
        mfc0(K0, COUNT),
        K0 << 21 | S3 << 16 | K0 << 11 | 0x23, // subu k0, k0, s3
        addu(S0, S0, K0),
        immediate(ADDIU, S1, S1, 1),
    ];
    let clear = [immediate(ADDIU, 0, K0, 8), immediate(SW, T4, K0, 0x10)];
    let mut handler = [&since_start[..], &clear].concat();
    handler.extend([immediate(ADDIU, 0, S4, 1), 0, 0, ERET, 0]);
    put(&mut words, 0x8000, 0x180, &handler);
    let rsp = [
        immediate(LW, 0, 1, 0),
        immediate(ADDIU, 1, 1, 0xffff),
        immediate(BNE, 1, 0, 0xfffe),
        0,
        0x0d,
        0,
    ];
    put(&mut words, 0xa400, 0x1000, &rsp);
    put(&mut words, 0xa400, 0, &[turns]);
    put(&mut words, 0xa430, 0xc, &[2]);
    words.extend((S0..=S4).map(|register| immediate(ADDIU, 0, register, 0)));
    words.push(immediate(LUI, 0, T4, 0xa404));
    let status = if waits_for_interrupt { 0x401 } else { 0 };
    words.extend([immediate(ORI, 0, T0, status), mtc0(T0, STATUS), 0, 0, 0]);
    let pass = words.len();
    words.extend([
        immediate(ADDIU, 0, S4, 0),
        immediate(LUI, 0, T0, 0xa408),
        immediate(SW, T0, 0, 0),
        // Clear halt, broke and interrupt, and interrupt on BREAK.
        immediate(ADDIU, 0, T3, 0x10d),
        mfc0(S3, COUNT),
        immediate(SW, T4, T3, 0x10),
    ]);
    if waits_for_interrupt {
        words.extend([immediate(BEQ, S4, 0, 0xffff), immediate(ADDIU, S2, S2, 1)]);
    } else {
        words.extend([
            immediate(LW, T4, T2, 0x10),
            immediate(ANDI, T2, T2, 1),
            immediate(BEQ, T2, 0, 0xfffd),
            0,
        ]);
        words.extend(since_start);
        words.extend(clear);
    }
    again(&mut words, pass);
    words
}

/// Each pass runs `faulting`, whose handler steps over it.
pub fn fault_guest(faulting: u32) -> Vec<u32> {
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

/// Each pass has the RDP fill 40 rectangles, and until that is done makes 32
/// loads a lap, each `stride` bytes after the last. S0 sums the time that the
/// passes take in Count, S1 counts them and S3 counts the laps.
pub fn drawing_guest(stride: u32) -> Vec<u32> {
    let mut words = vec![mtc0(ZERO, STATUS)];
    put(&mut words, 0x8010, 0, FILL[..5].as_flattened());
    put(&mut words, 0x8010, 40, &[FILL[5]; 40].concat());
    put(&mut words, 0x8010, 360, FILL[7].as_slice());
    words.extend([S0, S1, S3].map(|register| immediate(ADDIU, 0, register, 0)));
    words.push(immediate(LUI, 0, T4, 0xa430));
    let pass = words.len();
    words.extend(SUBMIT_FILL);
    let list = words.len() - 2;
    words[list] = immediate(ADDIU, T2, T2, 368);
    words.push(mfc0(K0, COUNT));
    let lap = words.len();
    words.extend([
        immediate(LUI, 0, T0, 0x8030),
        immediate(ADDIU, 0, T3, 32),
        immediate(LW, T0, T5, 0),
        immediate(ADDIU, T3, T3, 0xffff),
        immediate(BNE, T3, 0, 0xfffd),
        immediate(ADDIU, T0, T0, stride),
        immediate(LW, T4, T5, 8),
        immediate(ANDI, T5, T5, 0x20),
        immediate(BEQ, T5, 0, 0xfff7),
        immediate(ADDIU, S3, S3, 1),
        mfc0(K1, COUNT),
        // Clear the RDP's interrupt.
        immediate(ADDIU, 0, T5, 0x800),
        immediate(SW, T4, T5, 0),
        K1 << 21 | K0 << 16 | K1 << 11 | 0x23, // subu k1, k1, k0
        addu(S0, S0, K1),
        immediate(ADDIU, S1, S1, 1),
    ]);
    assert_eq!(words.len() - lap, 16);
    again(&mut words, pass);
    words
}

/// The RSP submits long lists and sums DPC_CURRENT and DPC_STATUS. The CPU
/// only counts, so that it runs whole slices.
pub fn list_guest() -> Vec<u32> {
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

/// The CPU stores to two uncached lines in turn, which soon are more changes
/// than the fast engine notes for the RSP. The RSP submits fills over these
/// lines. S1 counts the passes. The mixed guest also finds the list full at a
/// CACHE that writes a line back and at a store in a delay slot, and takes
/// timer interrupts, which S4 counts. S2 sums where they arrive.
pub fn noting_guest(mixed: bool) -> Vec<u32> {
    const HIT_WRITEBACK_INVALIDATE_D: u32 = 0x15;
    let mut words = vec![mtc0(ZERO, STATUS)];
    let next_interrupt = [
        mfc0(K0, COUNT),
        immediate(ADDIU, K0, K0, 7919),
        mtc0(K0, COMPARE),
    ];
    if mixed {
        let mut handler = vec![mfc0(K0, EPC), addu(S2, S2, K0)];
        handler.extend(next_interrupt);
        handler.extend([immediate(ADDIU, S4, S4, 1), 0, 0, 0, ERET, 0]);
        put(&mut words, 0x8000, 0x180, &handler);
    }
    put(&mut words, 0x8010, 0, FILL.as_flattened());
    let rsp = [
        immediate(LUI, 0, 1, 0x10),
        immediate(ADDIU, 1, 2, 64),
        mtc0(1, 8),
        mtc0(2, 9),
        immediate(ADDIU, 0, 5, 3001),
        immediate(ADDIU, 5, 5, 0xffff),
        immediate(BNE, 5, 0, 0xfffe),
        0,
        2 << 26 | 2,
        0,
    ];
    put(&mut words, 0xa400, 0x1000, &rsp);
    put(&mut words, 0xa408, 0, &[0]);
    words.extend((S0..=S4).map(|register| immediate(ADDIU, 0, register, 0)));
    put(&mut words, 0xa404, 0x10, &[1]);
    if mixed {
        words.extend(next_interrupt);
        words.extend([immediate(ORI, 0, T0, 0x8001), mtc0(T0, STATUS), 0, 0]);
    }
    words.extend([immediate(LUI, 0, T0, 0xa020), immediate(LUI, 0, T1, 0x8020)]);
    let pass = words.len();
    words.extend([
        immediate(ADDIU, S1, S1, 1),
        immediate(SW, T0, S1, 0),
        immediate(SW, T0, S1, 0x10),
    ]);
    if mixed {
        words.extend([
            immediate(SW, T1, S1, 0x20),
            immediate(CACHE, T1, HIT_WRITEBACK_INVALIDATE_D, 0x20),
            immediate(BEQ, 0, 0, 1),
            immediate(SW, T0, S1, 0x30),
        ]);
    }
    again(&mut words, pass);
    words
}

/// The RSP counts in DMEM how often DPC_CURRENT changes. The CPU submits a
/// list after a delay of varying length, then sums the count in S0 after
/// another. `in_wait` is a word of the RSP's waiting loop.
pub fn polling_guest(in_wait: u32) -> Vec<u32> {
    let mut words = vec![mtc0(ZERO, STATUS)];
    put(&mut words, 0x8010, 0, &[0x2700_0000, 0].repeat(40));
    let rsp = [
        mfc0(2, 10),
        in_wait,
        immediate(BEQ, 2, 3, 0xfffd),
        0,
        addu(3, 2, ZERO),
        immediate(ADDIU, 4, 4, 1),
        2 << 26,
        immediate(SW, ZERO, 4, 4),
    ];
    put(&mut words, 0xa400, 0x1000, &rsp);
    put(&mut words, 0xa400, 0, &[0, 0]);
    put(&mut words, 0xa408, 0, &[0]);
    words.extend((S0..=S4).map(|register| immediate(ADDIU, 0, register, 0)));
    put(&mut words, 0xa404, 0x10, &[1]);
    let pass = words.len();
    words.extend([
        immediate(ADDIU, S1, S1, 1),
        immediate(ANDI, S1, T0, 0x7f),
        immediate(ADDIU, T0, T0, 40),
        addu(T3, T0, T0),
    ]);
    words.extend(delay(T3));
    words.extend([
        immediate(LUI, 0, T1, 0xa410),
        immediate(LUI, 0, T2, 0x0010),
        immediate(SW, T1, T2, 0),
        immediate(ADDIU, T2, T2, 320),
        immediate(SW, T1, T2, 4),
    ]);
    words.extend(delay(T0));
    words.extend([
        immediate(LUI, 0, T1, 0xa400),
        immediate(LW, T1, T2, 4),
        addu(S0, S0, T2),
    ]);
    again(&mut words, pass);
    words
}

/// The word at this offset goes to MI's mask in each round of
/// [`yielding_guest`]. Zero changes nothing.
pub const MASK: u32 = 0x204;
/// A function that takes an exact step, in another bank of RDRAM.
pub const FAR_STEP: u32 = 0x8028_0000;

/// Waits, as a thread that yields to itself, for a word that a timer interrupt
/// or a PI DMA changes. Each round turns interrupts off, saves a register in
/// memory, runs `in_round`, moves MI's mask, Status and EPC as a thread switch
/// does and returns by ERET. S0 sums COUNT after each wait. `before` runs
/// once, with the RSP stopped, and `in_pass` before each wait. The VI reads a
/// picture at `picture`.
pub fn yielding_guest(before: &[u32], in_pass: &[u32], in_round: &[u32], picture: u32) -> Vec<u32> {
    const TAKEN: u32 = 0x100;
    let mut words = vec![mtc0(ZERO, STATUS)];
    let handler = [
        mfc0(K0, COUNT),
        immediate(ADDIU, K0, K0, 9001),
        mtc0(K0, COMPARE),
        immediate(ADDIU, S4, S4, 1),
        immediate(SW, T4, S4, 0),
        0,
        0,
        ERET,
        0,
    ];
    put(&mut words, 0x8000, 0x180, &handler);
    let far_step = [mfc0(T0 + 7, STATUS), JR_RA, immediate(ADDIU, 0, T0 + 7, 0)];
    put(&mut words, FAR_STEP >> 16, 0, &far_step);
    // A 320 by 240 picture of 16-bit pixels.
    let video = [
        0x3202,
        picture,
        320,
        2,
        0,
        0x03e5_2239,
        525,
        0xc15,
        0x0c15_0c15,
        0x006c_02ec,
        0x0025_01ff,
        0x000e_0204,
        0x200,
        0x400,
    ];
    put(&mut words, 0xa440, 0, &video);
    // The RSP counts in DMEM and sends that to 0x100240 now and then.
    let rsp = [
        immediate(LW, 0, 1, 0),
        immediate(ADDIU, 1, 1, 1),
        immediate(ANDI, 1, 2, 0x3ff),
        immediate(BNE, 2, 0, 0xfffd),
        immediate(SW, 0, 1, 0),
        mtc0(ZERO, 0),
        immediate(LUI, 0, 2, 0x10),
        immediate(ORI, 2, 2, 0x240),
        mtc0(2, 1),
        immediate(ADDIU, 0, 2, 7),
        mtc0(2, 3),
        2 << 26,
        0,
    ];
    put(&mut words, 0xa400, 0x1000, &rsp);
    put(&mut words, 0xa408, 0, &[0]);
    words.extend(before);
    words.extend((S0..=S4).map(|register| immediate(ADDIU, 0, register, 0)));
    words.extend([
        immediate(LUI, 0, T4, 0x8010),
        immediate(LUI, 0, T5, 0xa430),
        mfc0(K0, COUNT),
        immediate(ADDIU, K0, K0, 9001),
        mtc0(K0, COMPARE),
    ]);
    words.extend([
        immediate(LUI, 0, T0, 0x2000),
        immediate(ORI, T0, T0, 0x8001),
        mtc0(T0, STATUS),
    ]);
    let pass = words.len();
    words.extend(in_pass);
    let entry = |word: usize| LOAD + 4 * word as u32;
    // Every other wait is for the DMA's last word.
    words.extend([
        immediate(ANDI, S1, T0, 1),
        immediate(SW, T4, 0, 0x7c),
        immediate(SW, T4, 0, 0x200),
        immediate(SW, T4, 0, 0x1300),
        immediate(BEQ, T0, 0, 9),
        immediate(ADDIU, 0, S3, 0),
        immediate(LUI, 0, T0, 0xa460),
        immediate(LUI, 0, T1, 0x0010),
        immediate(SW, T0, T1, 0),
        immediate(LUI, 0, T1, 0x1000),
        immediate(SW, T0, T1, 4),
        immediate(ADDIU, 0, T1, 0x7f),
        immediate(SW, T0, T1, 0xc),
        immediate(ADDIU, 0, S3, 0x7c),
        addu(S3, S3, T4),
        immediate(LW, S3, T6, 0),
    ]);
    let round = words.len();
    words.extend([
        mfc0(T0, STATUS),
        immediate(LUI, 0, T1, 0x2000),
        mtc0(T1, STATUS),
        immediate(SW, T4, S1, TAKEN),
    ]);
    words.extend(in_round);
    words.extend([immediate(LUI, 0, T3, 0), immediate(ORI, T3, T3, 0)]);
    let resume = words.len() - 2;
    words.extend([
        immediate(LW, T5, T1, 0xc),
        immediate(LW, T4, T1, MASK),
        immediate(SW, T5, T1, 0xc),
        immediate(SW, T4, 0, MASK),
    ]);
    words.extend([
        // Exception level, so that ERET leads to EPC.
        immediate(ORI, T0, T1, 3),
        immediate(ADDIU, 0, T0, 0),
        mtc0(T1, STATUS),
        mtc0(T3, EPC),
        immediate(LW, T4, T3, TAKEN),
        immediate(ADDIU, 0, T1, 0),
        ERET,
        0,
    ]);
    let at = entry(words.len());
    words[resume] = immediate(LUI, 0, T3, at >> 16);
    words[resume + 1] = immediate(ORI, T3, T3, at);
    words.extend([
        immediate(LW, S3, T1, 0),
        immediate(
            BEQ,
            T1,
            T6,
            (round as u32).wrapping_sub(words.len() as u32 + 2),
        ),
        0,
        mfc0(T2, COUNT),
        addu(S0, S0, T2),
        immediate(ADDIU, S1, S1, 1),
    ]);
    again(&mut words, pass);
    words
}

/// Calls a function `distance` bytes past the call, over and over.
pub fn calling_guest(distance: usize) -> Vec<u32> {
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
pub fn loading_guest(distance: u32, invalidates: bool) -> Vec<u32> {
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

/// Converts S1 quarters to an integer in each rounding mode in turn, as
/// compilers do for an unsigned one. S2 sums the integers and the FCSR. The
/// video output reads its picture from the code's own bank of RDRAM.
pub fn rounding_guest() -> Vec<u32> {
    rounding_passes(&[
        CTC1_T1,
        0x4600_2024, // cvt.w.s f0, f4
        0x4600_2207, // neg.s f8, f4, which waits for f0 as its unused ft
        CTC1_T1,
        0x4600_2024, // cvt.w.s f0, f4
        0x4600_22a4, // cvt.w.s f10, f4, which waits likewise
    ])
}

/// As [`rounding_guest`], but no word of a pass needs an exact step.
pub fn converting_guest() -> Vec<u32> {
    rounding_passes(&[CTC1_T1, 0x4600_22a4])
}

const CTC1_T1: u32 = 0x44c9_f800;

fn rounding_passes(conversions: &[u32]) -> Vec<u32> {
    let mut words = Vec::new();
    // 16-bit pixels at 0x20000, 320 a line, over a whole NTSC field.
    put(
        &mut words,
        0xa440,
        0,
        &[
            0x3202,
            0x2_0000,
            320,
            2,
            0,
            0x03e5_2239,
            525,
            3093,
            0x0c15_0c15,
            0x006c_02ec,
            0x0025_01ff,
            0x000e_0204,
            0x200,
            0x400,
        ],
    );
    words.extend([
        immediate(LUI, 0, T0, 0x2400), // CU1 and FR
        mtc0(T0, STATUS),
        immediate(LUI, 0, T0, 0x3e80),
        0x4480_3000 | T0 << 16, // mtc1 t0, f6
        immediate(ADDIU, 0, S1, 0),
        immediate(ADDIU, 0, S2, 0),
    ]);
    let pass = words.len();
    words.extend([
        immediate(ADDIU, S1, S1, 1),
        0x4480_1000 | S1 << 16, // mtc1 s1, f2
        0x4680_1120,            // cvt.s.w f4, f2
        0x4606_2102,            // mul.s f4, f4, f6
        immediate(ANDI, S1, T1, 3),
    ]);
    words.extend(conversions);
    words.extend([
        0x4440_f800 | T2 << 16, // cfc1 t2
        addu(S2, S2, T2),
        0x4400_5000 | T2 << 16, // mfc1 t2, f10
        addu(S2, S2, T2),
        0x44c0_f800, // ctc1 zero
    ]);
    again(&mut words, pass);
    words
}

/// Each pass submits a fill of 0x200000 to the RDP, waits a varying time, and
/// reads and writes the filled memory, once in a jump's delay slot. A timer
/// interrupt counts in S4. S2 sums Count, so any change of guest time shows.
pub fn guest() -> Vec<u32> {
    guest_after(|_| {})
}

/// As [`guest`], and the RSP waits throughout for DPC_CURRENT to change,
/// counting the changes in its own t2. A lap of the wait is three words.
pub fn waiting_guest() -> Vec<u32> {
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

/// Waits in turn for a word that a timer interrupt handler changes and for one
/// that a PI DMA brings, summing COUNT after each. `in_wait` fills the branch
/// delay slot of both waits.
pub fn flag_guest(in_wait: u32) -> Vec<u32> {
    let mut words = vec![mtc0(ZERO, STATUS)];
    let handler = [
        mfc0(K0, COUNT),
        immediate(ADDIU, K0, K0, 1009),
        mtc0(K0, COMPARE),
        immediate(ADDIU, S4, S4, 1),
        immediate(SW, T4, S4, 0),
        0,
        0,
        ERET,
        0,
    ];
    put(&mut words, 0x8000, 0x180, &handler);
    words.extend((S0..=S4).map(|register| immediate(ADDIU, 0, register, 0)));
    words.extend([
        immediate(LUI, 0, T4, 0x8010),
        immediate(LUI, 0, T5, 0xa460),
        immediate(SW, T4, 0, 0),
        immediate(LUI, 0, T6, 0x1000),
        mfc0(K0, COUNT),
        immediate(ADDIU, K0, K0, 1009),
        mtc0(K0, COMPARE),
        immediate(ORI, 0, T0, 0x8001),
        mtc0(T0, STATUS),
        0,
        0,
        0,
    ]);
    let pass = words.len();
    words.extend([
        immediate(LW, T4, T1, 0),
        // wait: lw t0, 0(t4); beq t0, t1, wait
        immediate(LW, T4, T0, 0),
        immediate(BEQ, T0, T1, 0xfffe),
        in_wait,
        mfc0(T2, COUNT),
        addu(S0, S0, T2),
        // The first word of the image, which is not zero, over a zero.
        immediate(SW, T4, 0, 0x40),
        immediate(LUI, 0, T0, 0x10),
        immediate(ORI, T0, T0, 0x40),
        immediate(SW, T5, T0, 0),
        immediate(SW, T5, T6, 4),
        immediate(ADDIU, 0, T0, 7),
        immediate(SW, T5, T0, 0xc),
        // wait: lui t3, 0x8010; lw t0, 0x40(t3); beq t0, zero, wait
        immediate(LUI, 0, T3, 0x8010),
        immediate(LW, T3, T0, 0x40),
        immediate(BEQ, T0, 0, 0xfffd),
        in_wait,
        mfc0(T2, COUNT),
        addu(S0, S0, T2),
        immediate(ADDIU, S1, S1, 1),
    ]);
    again(&mut words, pass);
    words
}

/// `first` adds words that run once before the passes.
pub fn guest_after(first: impl FnOnce(&mut Vec<u32>)) -> Vec<u32> {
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
    again(&mut words, pass);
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

/// Each pass submits a fill, misses 16 loads beside it and then only waits for
/// the fill's interrupt. S0 sums the Counts from submission to interrupt, which
/// show what the loads took from the fill.
pub fn idle_guest() -> Vec<u32> {
    let mut words = vec![mtc0(ZERO, STATUS)];
    let handler = [
        mfc0(K0, COUNT),
        K0 << 21 | K1 << 16 | K0 << 11 | 0x23, // subu k0, k0, k1
        addu(S0, S0, K0),
        // Clear the RDP's interrupt.
        immediate(LUI, 0, T0, 0xa430),
        immediate(ADDIU, 0, K0, 0x800),
        immediate(SW, T0, K0, 0),
        // Go on after the wait.
        mfc0(K0, EPC),
        immediate(ADDIU, K0, K0, 8),
        mtc0(K0, EPC),
        immediate(ADDIU, S4, S4, 1),
        0,
        0,
        ERET,
        0,
    ];
    put(&mut words, 0x8000, 0x180, &handler);
    // Fill all of it and then its first lines again, which takes a little
    // longer than a slice.
    put(&mut words, 0x8010, 0, FILL[..6].as_flattened());
    put(&mut words, 0x8010, 48, &[FILL[5][0] - 15 * 4, 0]);
    put(&mut words, 0x8010, 56, FILL[6..].as_flattened());
    words.extend((S0..=S4).map(|register| immediate(ADDIU, 0, register, 0)));
    // Let the RDP alone interrupt.
    put(&mut words, 0xa430, 12, &[0x800]);
    words.extend([
        immediate(ORI, 0, T0, 0x0401),
        mtc0(T0, STATUS),
        immediate(LUI, 0, T4, 0x8030),
    ]);
    let pass = words.len();
    // Fills start all over a video line.
    words.push(addu(T3, S1, S1));
    words.push(immediate(ANDI, T3, T3, 0x7ff));
    words.push(immediate(ADDIU, T3, T3, 1));
    words.extend(delay(T3));
    words.push(mfc0(K1, COUNT));
    words.extend(SUBMIT_FILL);
    let list = words.len() - 2;
    words[list] = immediate(ADDIU, T2, T2, 72);
    // Lines that the next pass's other half replaces.
    words.extend([
        immediate(ADDIU, S1, S1, 1),
        immediate(ANDI, S1, T3, 1),
        T3 << 16 | T3 << 11 | 13 << 6, // sll t3, t3, 13
        addu(T3, T3, T4),
    ]);
    words.extend((0..16).map(|line| immediate(LW, T3, T5, 16 * line)));
    words.extend([immediate(BEQ, 0, 0, 0xffff), 0]);
    again(&mut words, pass);
    words
}

/// The RSP submits a small fill, runs on past its end and then starts an SP DMA
/// from the filled memory, all within one slice. S2 sums what it copied.
pub fn overdue_guest() -> Vec<u32> {
    let mut words = vec![mtc0(ZERO, STATUS)];
    put(&mut words, 0x8010, 0, FILL.as_flattened());
    // 8 by 1 pixels.
    put(&mut words, 0x8010, 40, &[0x3600_0000 | (7 * 4) << 12, 0]);
    let mut rsp = vec![
        immediate(LUI, 0, 1, 0x10),
        immediate(ORI, 1, 2, 64),
        mtc0(1, 8),
        mtc0(2, 9),
        immediate(ADDIU, 0, 5, 260),
    ];
    rsp.extend(delay(5));
    rsp.extend([
        immediate(ADDIU, 0, 3, 0x100),
        immediate(LUI, 0, 4, 0x20),
        mtc0(3, 0),
        mtc0(4, 1),
        immediate(ADDIU, 0, 6, 7),
        mtc0(6, 2),
        0x0d,
        0,
    ]);
    put(&mut words, 0xa400, 0x1000, &rsp);
    words.extend((S0..=S4).map(|register| immediate(ADDIU, 0, register, 0)));
    words.push(immediate(LUI, 0, T4, 0xa404));
    let pass = words.len();
    words.extend([
        immediate(ADDIU, S1, S1, 1),
        // Clear halt and broke.
        immediate(LUI, 0, T0, 0xa408),
        immediate(SW, T0, 0, 0),
        immediate(ADDIU, 0, T3, 5),
        immediate(SW, T4, T3, 0x10),
        immediate(ADDIU, 0, T2, 3_000),
    ]);
    words.extend(delay(T2));
    words.extend([
        immediate(LUI, 0, T0, 0xa400),
        immediate(LW, T0, T1, 0x100),
        addu(S2, S2, T1),
    ]);
    again(&mut words, pass);
    words
}

/// Each pass stores its number in two pictures, has the RDP fill the one and
/// then the other, waiting after each, and reads both. S2 sums what it reads.
pub fn two_pictures_guest() -> Vec<u32> {
    const WAIT: u32 = 700;
    let mut words = vec![mtc0(ZERO, STATUS)];
    put(&mut words, 0xa010, 0, FILL.as_flattened());
    put(&mut words, 0xa010, 0x100, FILL.as_flattened());
    // The images of the second list.
    put(&mut words, 0xa010, 0x104, &[0x22_0000]);
    put(&mut words, 0xa010, 0x10c, &[0x23_0000]);
    words.extend([S1, S2].map(|register| immediate(ADDIU, 0, register, 0)));
    words.extend([(T3, 0xa020), (T4, 0xa022)].map(|(at, high)| immediate(LUI, 0, at, high)));
    let pass = words.len();
    words.extend([
        immediate(ADDIU, S1, S1, 1),
        immediate(SW, T3, S1, 0),
        immediate(SW, T4, S1, 0),
    ]);
    for list in [0x10_0000, 0x10_0100] {
        put(&mut words, 0xa410, 0, &[list, list + 64]);
        words.push(immediate(ADDIU, 0, T2, WAIT));
        words.extend(delay(T2));
    }
    for picture in [T4, T3] {
        words.extend([immediate(LW, picture, T2, 0), addu(S2, S2, T2)]);
    }
    again(&mut words, pass);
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
    let mut rom = include_bytes!("../fixtures/libdragon-ipl3-prod.z64").to_vec();
    rom.resize(rom.len().next_multiple_of(256) + 2 * 256, 0);
    rom.extend(elf);
    rom.resize(rom.len().next_multiple_of(0x1000), 0);
    CartridgeImage::from_bytes(rom).unwrap()
}

/// A machine on the exact engine where `words` are about to start. Each guest
/// boots once.
pub fn exact_machine(words: &[u32]) -> Machine {
    static BOOTED: Mutex<BTreeMap<Vec<u32>, Snapshot>> = Mutex::new(BTreeMap::new());
    let mut machine = Machine::start_cartridge_ipl3(cartridge(words)).unwrap();
    let mut booted = BOOTED.lock().unwrap();
    let snapshot = booted.entry(words.to_vec()).or_insert_with(|| {
        let entry = VirtualAddress(LOAD as i32 as u64);
        let report = machine.run(RunRequest {
            stop_at: Some(entry),
            instruction_budget: 10_000_000,
            event_at: None,
        });
        assert_eq!(report.exit, ExecutionExit::ReachedPc);
        machine.snapshot()
    });
    machine.restore(snapshot);
    #[cfg(feature = "native-rsp")]
    machine.set_native_rsp(true);
    machine
}

/// The same for the fast engine.
pub fn fast_machine(words: &[u32]) -> Machine {
    let mut machine = exact_machine(words);
    machine.set_engine(Engine::Fast);
    machine
}
