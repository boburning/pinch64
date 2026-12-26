// SPDX-License-Identifier: GPL-3.0-or-later

//! Each kind of input that the CPU can receive under the coarse runtime, from
//! small guests. A replay must compute what the guest did, and must refuse a
//! log whose guest does something else.

use pinch64_core::flat::Mismatch;
use pinch64_core::{
    ExecutionExit, Machine, RdpCompletion, RdpOutput, RdpWrite, RunRequest, Snapshot,
    VirtualAddress,
};

mod image;
use image::LOAD as ENTRY;
#[path = "image/replaying.rs"]
mod replaying;
use replaying::{
    BOOT, CHECKPOINT, Item, Shared, check, items, record_from, refused, register, run, sign, start,
};

const ZERO: u32 = 0;
const T0: u32 = 8;
const T1: u32 = 9;
const T2: u32 = 10;
const T3: u32 = 11;
const T4: u32 = 12;
const T9: u32 = 25;
const S0: u32 = 16;
const S1: u32 = 17;
const S2: u32 = 18;
const S3: u32 = 19;
const S4: u32 = 20;
const S5: u32 = 21;
const S6: u32 = 22;
const S7: u32 = 23;
const K0: u32 = 26;
const K1: u32 = 27;

const BEQ: u32 = 4;
const BNE: u32 = 5;
const ADDIU: u32 = 9;
const ANDI: u32 = 12;
const ORI: u32 = 13;
const LUI: u32 = 15;
const LDL: u32 = 26;
const LDR: u32 = 27;
const LB: u32 = 32;
const LH: u32 = 33;
const LWL: u32 = 34;
const LW: u32 = 35;
const LBU: u32 = 36;
const LWR: u32 = 38;
const SB: u32 = 40;
const SH: u32 = 41;
const SWL: u32 = 42;
const SW: u32 = 43;
const SDL: u32 = 44;
const SDR: u32 = 45;
const SWR: u32 = 46;
const LL: u32 = 48;
const LWC1: u32 = 49;
const LDC1: u32 = 53;
const LD: u32 = 55;
const SWC1: u32 = 57;
const SDC1: u32 = 61;
const SD: u32 = 63;

const INDEX: u32 = 0;
const RANDOM: u32 = 1;
const ENTRY_LO0: u32 = 2;
const ENTRY_LO1: u32 = 3;
const WIRED: u32 = 6;
const COUNT: u32 = 9;
const ENTRY_HI: u32 = 10;
const COMPARE: u32 = 11;
const STATUS: u32 = 12;
const CAUSE: u32 = 13;
const EPC: u32 = 14;
const WATCH_LO: u32 = 18;

const TLBR: u32 = 0x4200_0001;
const TLBWI: u32 = 0x4200_0002;
const TLBWR: u32 = 0x4200_0006;
const TLBP: u32 = 0x4200_0008;
const ERET: u32 = 0x4200_0018;
const SYSCALL: u32 = 0x0000_000c;

fn i(op: u32, rs: u32, rt: u32, value: u32) -> u32 {
    op << 26 | rs << 21 | rt << 16 | (value & 0xffff)
}

fn mfc0(rt: u32, rd: u32) -> u32 {
    0x4000_0000 | rt << 16 | rd << 11
}

fn mtc0(rt: u32, rd: u32) -> u32 {
    0x4080_0000 | rt << 16 | rd << 11
}

fn mfc1(rt: u32, fs: u32) -> u32 {
    0x4400_0000 | rt << 16 | fs << 11
}

fn dmfc1(rt: u32, fs: u32) -> u32 {
    0x4420_0000 | rt << 16 | fs << 11
}

fn mtc1(rt: u32, fs: u32) -> u32 {
    0x4480_0000 | rt << 16 | fs << 11
}

fn cfc1(rt: u32) -> u32 {
    0x4440_f800 | rt << 16
}

fn ctc1(rt: u32) -> u32 {
    0x44c0_f800 | rt << 16
}

/// Both halves of a register, sign-extended as LUI does.
fn li(rt: u32, value: u32) -> [u32; 2] {
    [i(LUI, 0, rt, value >> 16), i(ORI, rt, rt, value)]
}

/// Build `high:low` in `rt`. Uses K0.
fn dli(rt: u32, high: u32, low: u32) -> Vec<u32> {
    let mut words = li(rt, high).to_vec();
    words.push(rt << 16 | rt << 11 | 0x3c); // dsll32 rt, rt, 0
    words.extend(li(K0, low));
    words.push(K0 << 16 | K0 << 11 | 0x3c); // dsll32 k0, k0, 0
    words.push(K0 << 16 | K0 << 11 | 0x3e); // dsrl32 k0, k0, 0
    words.push(rt << 21 | K0 << 16 | rt << 11 | 0x25); // or rt, rt, k0
    words
}

/// Store `code` from `address`, which is uncached. Uses T0 and T1.
fn put(words: &mut Vec<u32>, address: u32, code: &[u32]) {
    words.extend(li(T0, address));
    for (index, word) in code.iter().enumerate() {
        words.extend(li(T1, *word));
        words.push(i(SW, T0, T1, 4 * index as u32));
    }
}

/// A guest that turns interrupts off, clears S0 to S7, installs `handler` at
/// the general vector, runs `body`, sets S6 and stays.
fn guest(handler: &[u32], body: &[u32]) -> Vec<u32> {
    let mut words = vec![mtc0(ZERO, STATUS)];
    words.extend((S0..=S7).map(|register| i(ADDIU, 0, register, 0)));
    put(&mut words, 0xa000_0180, handler);
    words.extend_from_slice(body);
    words.extend([i(ADDIU, 0, S6, 1), i(BEQ, 0, 0, 0xffff), 0]);
    words
}

/// The index in `words` of the only `word`.
#[track_caller]
fn only(words: &[u32], word: u32) -> usize {
    let found: Vec<_> = (0..words.len()).filter(|&at| words[at] == word).collect();
    assert_eq!(found.len(), 1, "{word:#010x} at {found:?}");
    found[0]
}

/// A machine that stands at the guest's first instruction, so that the log's
/// first state already holds its words.
fn entered(words: &[u32]) -> Machine {
    let mut machine = start(words);
    let report = machine.run(RunRequest {
        stop_at: Some(VirtualAddress(ENTRY as i32 as u64)),
        instruction_budget: BOOT,
        event_at: None,
    });
    assert_eq!(report.exit, ExecutionExit::ReachedPc);
    machine
}

fn small(request: u64) -> u64 {
    1 + 5 * request % 13
}

/// Record `words`, replay the log and compare at every checkpoint. `expected`
/// are registers that the guest must end with, in the recording and in the
/// replay. Returns the log.
#[track_caller]
fn replays(words: &[u32], expected: &[(u32, u64)]) -> Vec<u8> {
    let (log, checkpoints, machine) = record_from(entered(words), small, run);
    matches_log(&log, checkpoints, &machine, expected);
    log
}

/// A log with a checkpoint only where a request ends by itself, so that a
/// changed register is written again before one. Such a log is for changing.
fn coarse(words: &[u32]) -> Vec<u8> {
    record_from(entered(words), |_| 100_000, run).0
}

#[track_caller]
fn matches_log(log: &[u8], checkpoints: u64, machine: &Machine, expected: &[(u32, u64)]) {
    for &(index, value) in expected {
        let found = register(machine, index as u8);
        assert_eq!(found, value, "r{index} is {found:#x}, not {value:#x}");
    }
    let (matched, replay) = check(log).unwrap_or_else(|why| panic!("{why}"));
    assert_eq!(matched, checkpoints);
    assert_eq!(replay.position(), machine.flat_position());
    for &(index, value) in expected {
        let found = replay.observe_cpu().register(index as u8).unwrap();
        assert_eq!(found, value, "r{index} is {found:#x} in the replay");
    }
}

/// `log` with another word of the guest in its first state.
#[track_caller]
fn changed(log: &[u8], words: &[u32], at: usize, word: u32) -> Vec<u8> {
    let mut whole: Vec<Item> = items(log);
    let payload = &mut whole[0].payload;
    // RDRAM is the last part of a state, and larger than all the others.
    let ram = if payload.len() > 0x80_0000 {
        0x80_0000
    } else {
        0x40_0000
    };
    let place = payload.len() - ram + (ENTRY & 0x7f_ffff) as usize + 4 * at;
    let place = &mut payload[place..place + 4];
    assert_eq!(place, words[at].to_be_bytes(), "the guest's word is there");
    assert_ne!(words[at], word);
    place.copy_from_slice(&word.to_be_bytes());
    sign(log, &whole)
}

/// The log replays, and with `other` for `held` the replay refuses the input of
/// the changed instruction.
#[track_caller]
fn wrong_input(log: &[u8], words: &[u32], held: u32, other: u32) {
    check(log).unwrap_or_else(|why| panic!("{why}"));
    let why = refused(&changed(log, words, only(words, held), other));
    assert!(matches!(why.why, Mismatch::Input { .. }), "{why}");
}

/// Skips the instruction that made a system call.
const SKIP: [u32; 4] = [
    0x401a_7000, // mfc0 k0, EPC
    0x275a_0004, // addiu k0, k0, 4
    0x409a_7000, // mtc0 k0, EPC
    ERET,
];

/// What goes to and comes from COP0: Random under three values of Wired, TLB
/// writes at it, Count, Compare, Cause, Status and a software interrupt.
fn cop0_guest() -> Vec<u32> {
    let handler = [
        mfc0(K0, CAUSE),
        i(ANDI, K0, S1, 0x300),
        i(ADDIU, S0, S0, 1),
        mtc0(ZERO, CAUSE),
        ERET,
    ];
    let mut body = vec![
        i(ADDIU, 0, T0, 0x1006),
        mtc0(T0, ENTRY_LO0),
        i(ADDIU, 0, T0, 0x1046),
        mtc0(T0, ENTRY_LO1),
        mtc0(ZERO, 5),
    ];
    // Each part writes Wired, then reads Random two instructions later, when
    // it is 31. From there it counts down to Wired and starts at 31 again.
    // `spare` instructions more pass before the TLB write.
    for (part, wired, spare, result) in [(1, 31, 1, S2), (2, 24, 10, S3), (3, 30, 4, S4)] {
        body.extend(li(T0, 0x0040_0000 * part));
        body.extend([
            mtc0(T0, ENTRY_HI),
            i(ADDIU, 0, T2, 31),
            mtc0(T2, INDEX),
            i(ADDIU, 0, T2, wired),
            mtc0(T2, WIRED),
            0,
            mfc0(T3, RANDOM),
        ]);
        body.extend(vec![0; spare as usize]);
        body.extend([
            TLBWR,
            mtc0(ZERO, INDEX),
            TLBP,
            0,
            mfc0(result, INDEX),
            // Random at the write, above what was read just after Wired.
            T3 << 21 | result << 16 | result << 11 | 0x25, // or result, t3, result
            result << 16 | result << 11 | 8 << 6,          // sll result, result, 8
            mfc0(T3, INDEX),
            result << 21 | T3 << 16 | result << 11 | 0x25, // or
        ]);
    }
    body.extend([
        TLBR,
        0,
        mfc0(S5, ENTRY_LO1),
        // Count from a value far from the boot's.
        i(LUI, 0, T0, 0x1000),
        mtc0(T0, COUNT),
        mfc0(S7, COUNT),
        S7 << 16 | S7 << 11 | 16 << 6 | 2, // srl s7, s7, 16
        // The timer, waited for with interrupts off.
        mfc0(T0, COUNT),
        i(ADDIU, T0, T0, 0x40),
        mtc0(T0, COMPARE),
        mfc0(T0, CAUSE),
        i(ANDI, T0, T0, 0x8000),
        i(BEQ, T0, 0, 0xfffd),
        0,
        i(ADDIU, T0, K1, 0),
        i(ADDIU, 0, T0, 0x1234),
        mtc0(T0, COMPARE),
        mfc0(T0, CAUSE),
        i(ANDI, T0, T0, 0x8000),
        K1 << 21 | T0 << 16 | K1 << 11 | 0x25, // or k1, k1, t0
        // A software interrupt.
        i(ADDIU, 0, T0, 0x101),
        mtc0(T0, STATUS),
        i(ADDIU, 0, T0, 0x100),
        mtc0(T0, CAUSE),
        0,
        0,
        mfc0(T4, STATUS),
        i(ADDIU, 0, T0, 0x2222),
        mtc0(T0, COMPARE),
        mtc0(ZERO, STATUS),
    ]);
    guest(&handler, &body)
}

#[test]
fn what_cop0_gives_and_takes_is_replayed() {
    // Read just after Wired: 31. Written at: 31 for Wired 31. For 24, the
    // write is 11 instructions after that read, in a cycle of 8: 31 - 3 = 28.
    // For 30, 5 instructions after it, in a cycle of 2: 30.
    // Each result is (31 | index) << 8 | index.
    replays(
        &cop0_guest(),
        &[
            (S2, 0x1f1f),
            (S3, 0x1f1c),
            (S4, 0x1f1e),
            (S5, 0x1046),
            (S7, 0x1000),
            (K1, 0x8000),
            (S0, 1),
            (S1, 0x100),
            (T4, 0x101),
        ],
    );
    let words = cop0_guest();
    let log = coarse(&words);
    // With Wired at 31, a TLB write at Index 31 and a constant do the same as
    // TLBWR and MFC0 Random. Only the log's entries tell them apart.
    let first = |word| words.iter().position(|&held| held == word).unwrap();
    for (at, word) in [
        (first(TLBWR), TLBWI),
        (first(mfc0(T3, RANDOM)), i(ADDIU, 0, T3, 31)),
    ] {
        let why = refused(&changed(&log, &words, at, word));
        assert!(matches!(why.why, Mismatch::Passed(_)), "{why}");
    }
    // Another value for Compare, which the guest then writes again.
    let held = i(ADDIU, 0, T0, 0x1234);
    wrong_input(&log, &words, held, i(ADDIU, 0, T0, 0x1235));
    // Status with interrupts off where one was taken, and rewritten later.
    let held = i(ADDIU, 0, T0, 0x101);
    wrong_input(&log, &words, held, i(ADDIU, 0, T0, 0x100));
}

/// A watch on a word of RDRAM. It is met once with EXL clear, and once in a
/// system call's handler, where it must wait.
fn watch_guest() -> Vec<u32> {
    let handler = [
        mfc0(K0, CAUSE),
        i(ANDI, K0, K0, 0x7c),
        i(ADDIU, 0, K1, 8 << 2),
        i(BEQ, K0, K1, 5),
        0,
        // The watch.
        i(ADDIU, K0, S3, 0),
        i(ADDIU, S1, S1, 1),
        mtc0(ZERO, WATCH_LO),
        ERET,
        // The system call.
        i(SW, T9, T2, 0),
        i(ADDIU, S1, S2, 0),
        i(ADDIU, S2, S2, 0x10),
        mfc0(K0, EPC),
        i(ADDIU, K0, K0, 4),
        mtc0(K0, EPC),
        ERET,
    ];
    let body = [
        i(LUI, 0, T9, 0xa020),
        i(ADDIU, 0, T0, 0x55),
        i(SW, T9, T0, 0),
        i(ADDIU, 0, T2, 0x66),
        // Physical 0x200000, on loads.
        i(LUI, 0, T0, 0x0020),
        i(ORI, T0, T0, 2),
        mtc0(T0, WATCH_LO),
        i(LW, T9, S4, 0),
        // The same word, on stores.
        i(LUI, 0, T0, 0x0020),
        i(ORI, T0, T0, 1),
        mtc0(T0, WATCH_LO),
        SYSCALL,
        // Wait for the watch.
        i(ADDIU, 0, T0, 2),
        i(BNE, S1, T0, 0xffff),
        0,
        i(LW, T9, S5, 0),
    ];
    guest(&handler, &body)
}

#[test]
fn watch_exceptions_are_replayed() {
    // The load runs after the handler cleared the watch. The handler of the
    // system call ran with one watch taken, so S2 is 1 + 0x10. Code 23.
    replays(
        &watch_guest(),
        &[(S1, 2), (S2, 0x11), (S3, 23 << 2), (S4, 0x55), (S5, 0x66)],
    );
}

/// Loads and stores of odd sizes, at the RDRAM chips' registers, at memory
/// that no chip answers, at DMEM and in upper cartridge space.
fn device_guest() -> Vec<u32> {
    let mut body = vec![
        i(LUI, 0, T0, 0x2400), // COP1 with full registers
        mtc0(T0, STATUS),
        i(LUI, 0, T9, 0xa3f0), // the chips' registers
        i(LUI, 0, T2, 0xa300), // no chip
        i(LUI, 0, T3, 0xa400), // DMEM
        i(LUI, 0, T4, 0xbfd0), // upper cartridge space
        // DeviceType reads 0xb4190010, and the word after it 0.
        i(ADDIU, 0, S0, 0x44),
        i(LWL, T9, S0, 1),
        i(ADDIU, 0, S1, 0x3344),
        i(LWR, T9, S1, 1),
        i(ADDIU, 0, S2, 0xffff),
        i(LDL, T9, S2, 2),
        i(ADDIU, 0, S3, 0xffff),
        i(LDR, T9, S3, 2),
        i(LD, T9, S4, 0),
        i(LDC1, T9, 2, 0),
        dmfc1(S5, 2),
        i(LL, T4, S7, 0x1234),
    ];
    body.extend(dli(T1, 0x1122_3344, 0x5566_77ab));
    body.extend([
        i(SWL, T2, T1, 1),
        i(SWR, T2, T1, 2),
        i(SDL, T2, T1, 3),
        i(SDR, T2, T1, 4),
        i(SD, T2, T1, 8),
        i(SB, T3, T1, 1), // the word becomes 0x77ab0000
        i(LB, T3, T0, 1),
        i(LBU, T3, K1, 0),
        i(LH, T3, K0, 0),
        i(SH, T3, T1, 6),   // the word becomes 0x556677ab
        i(SD, T3, T1, 8),   // only 0x11223344 arrives
        i(SDC1, T3, 2, 16), // and here 0xb4190010
        i(LWC1, T3, 4, 4),
        i(SWC1, T3, 4, 20),
        mfc1(T2, 4),
        i(LW, T3, T4, 20),
        i(LW, T3, T9, 8),
        i(LW, T3, T1, 16),
    ]);
    guest(&SKIP, &body)
}

#[test]
fn loads_and_stores_at_devices_are_replayed() {
    replays(
        &device_guest(),
        &[
            (S0, 0x1900_1044),
            (S1, 0xb419),
            (S2, 0x0010_0000_0000_ffff),
            (S3, 0xffff_ffff_ffb4_1900),
            (S4, 0xb419_0010_0000_0000),
            (S5, 0xb419_0010_0000_0000),
            (S7, 0x1234_1234),
            (T0, 0xffff_ffff_ffff_ffab), // LB
            (K1, 0x77),                  // LBU
            (K0, 0x77ab),                // LH
            (T2, 0x5566_77ab),           // LWC1
            (T4, 0x5566_77ab),           // SWC1
            (T9, 0x1122_3344),           // SD
            (T1, 0xffff_ffff_b419_0010), // SDC1
        ],
    );
}

/// A narrow store to DMEM drives all of the register's low word.
#[test]
fn the_upper_half_of_a_halfword_store_is_checked() {
    let words = guest(
        &SKIP,
        &[
            i(LUI, 0, T9, 0xa400),
            i(LUI, 0, T0, 0xaaaa),
            i(ORI, T0, T0, 0x1234),
            i(SH, T9, T0, 2),
            i(ADDIU, 0, T0, 0),
            i(LW, T9, S0, 0),
        ],
    );
    replays(&words, &[(S0, 0xffff_ffff_aaaa_1234)]);
    let held = i(LUI, 0, T0, 0xaaaa);
    wrong_input(&coarse(&words), &words, held, i(LUI, 0, T0, 0xbbbb));
}

/// Stores in the MI's repeat mode go to RDRAM and are checked all the same.
#[test]
fn repeat_mode_stores_are_replayed() {
    let mut body = vec![
        i(LUI, 0, T9, 0xa020),
        i(LUI, 0, T3, 0xa430),
        i(ADDIU, 0, T4, 0x100 | 15), // repeat 16 bytes
    ];
    body.extend(dli(T1, 0x1111_2222, 0x3333_4444));
    body.extend([
        i(SW, T3, T4, 0),
        i(SD, T9, T1, 0),
        i(ADDIU, 0, T1, 0),
        i(ADDIU, 0, T4, 0x100 | 7), // repeat 8 bytes
        i(LUI, 0, T2, 0xdead),
        i(ORI, T2, T2, 0xbeef),
        i(SW, T3, T4, 0),
        i(SW, T9, T2, 0x40),
        i(ADDIU, 0, T2, 0),
        i(LW, T9, S0, 0),
        i(LW, T9, S1, 12),
        i(LW, T9, S2, 0x44),
        i(LW, T9, S3, 0x48),
    ]);
    let words = guest(&SKIP, &body);
    replays(
        &words,
        &[
            (S0, 0x1111_2222),
            (S1, 0x3333_4444),
            (S2, 0xffff_ffff_dead_beef),
            (S3, 0),
        ],
    );
    for (held, other) in [
        (i(ORI, T1, T1, 0x2222), i(ORI, T1, T1, 0x2223)),
        (i(ORI, T2, T2, 0xbeef), i(ORI, T2, T2, 0xbeee)),
    ] {
        wrong_input(&coarse(&words), &words, held, other);
    }
}

/// Instructions fetched from DMEM take the reference step, which must leave
/// Inexact as the engine does.
#[test]
fn code_in_dmem_is_replayed() {
    let mut body = vec![
        i(LUI, 0, T0, 0x2000),
        mtc0(T0, STATUS),
        ctc1(ZERO),
        i(LUI, 0, T0, 0x3f80),
        mtc1(T0, 0), // 1.0
        i(LUI, 0, T0, 0x4040),
        mtc1(T0, 2), // 3.0
    ];
    let code = [
        0x4602_0103, // div.s f4, f0, f2
        cfc1(S0),
        mfc1(S1, 4),
        i(ADDIU, 0, S2, 77),
        0x03e0_0008, // jr ra
        0,
    ];
    put(&mut body, 0xa400_0000, &code);
    body.extend([
        i(LUI, 0, T2, 0xa400),
        T2 << 21 | 31 << 11 | 9, // jalr t2
        0,
    ]);
    replays(
        &guest(&SKIP, &body),
        &[(S0, 0), (S1, 0x3eaa_aaab), (S2, 77)],
    );
}

/// An operation on a coprocessor that is off leaves FCSR alone, the causes
/// that CTC1 set among it.
#[test]
fn an_unusable_cop1_operation_leaves_fcsr() {
    let handler = [
        i(LUI, 0, K0, 0x2000),
        i(ORI, K0, K0, 2),
        mtc0(K0, STATUS),
        cfc1(S0),
        i(ADDIU, S1, S1, 1),
        mfc0(K0, EPC),
        i(ADDIU, K0, K0, 4),
        mtc0(K0, EPC),
        ERET,
    ];
    let body = [
        i(LUI, 0, T0, 0x2000),
        mtc0(T0, STATUS),
        i(ADDIU, 0, T0, 0x1000),
        ctc1(T0),
        mtc0(ZERO, STATUS),
        0x4600_0000, // add.s f0, f0, f0
        cfc1(S2),
    ];
    replays(
        &guest(&handler, &body),
        &[(S0, 0x1000), (S1, 1), (S2, 0x1000)],
    );
}

/// Fill 64 by 24 pixels at 0x200000 with a color.
const FILL: [u32; 16] = [
    0x3f10_003f,
    0x0020_0000,
    0x3e00_0000,
    0x0021_0000,
    0x2d00_0000,
    256 << 12 | 24 << 2,
    0x2f00_0000,
    0,
    0x3700_0000,
    0x1234_5678,
    0x3600_0000 | (63 * 4) << 12 | (23 * 4),
    0,
    0x2700_0000,
    0,
    0x2900_0000,
    0,
];

/// Code in DMEM loads a pixel that the RDP has yet to draw, so its step is
/// refused until the host has drawn, and then runs again.
#[test]
fn a_step_refused_for_drawing_is_logged_once() {
    let mut body = vec![];
    put(&mut body, 0xa010_0000, &FILL);
    let code = [
        i(LW, T9, S0, 0),
        0x03e0_0008, // jr ra
        0,
    ];
    put(&mut body, 0xa400_0000, &code);
    body.extend([
        i(LUI, 0, T9, 0xa020),
        i(LUI, 0, T1, 0xa410),
        i(LUI, 0, T2, 0x0010),
        i(SW, T1, T2, 0),
        i(ADDIU, T2, T2, FILL.len() as u32 * 4),
        i(SW, T1, T2, 4),
        i(LUI, 0, T3, 0xa400),
        T3 << 21 | 31 << 11 | 9, // jalr t3
        0,
    ]);
    replays_a_drawing(&body, true, &[(S0, 0x1234_5678)]);
}

/// The store that starts a drawing has retired when the host is asked to
/// draw, but Random follows only with the next request. A checkpoint between
/// the two has it as the replay does.
#[test]
fn a_checkpoint_can_stand_beside_a_drawing() {
    let mut body = vec![];
    put(&mut body, 0xa010_0000, &FILL);
    body.extend([
        i(LUI, 0, T1, 0xa410),
        i(LUI, 0, T2, 0x0010),
        i(SW, T1, T2, 0),
        i(ADDIU, T2, T2, FILL.len() as u32 * 4),
        i(SW, T1, T2, 4),
        i(LUI, 0, T9, 0xa020),
        i(LW, T9, S0, 0),
    ]);
    replays_a_drawing(&body, false, &[(S0, 0x1234_5678)]);
}

/// Record a guest that draws [`FILL`] once, with the host drawing at once or
/// `deferred`, and replay it.
fn replays_a_drawing(body: &[u32], deferred: bool, expected: &[(u32, u64)]) {
    let mut machine = entered(&guest(&SKIP, body));
    assert!(machine.set_rdp_output(RdpOutput::Host));
    machine.set_rdp_deferral(deferred);
    let mut pauses = 0;
    let (log, checkpoints, machine) = record_from(machine, small, |machine, instructions| {
        let report = machine.run(RunRequest {
            stop_at: None,
            instruction_budget: instructions,
            event_at: None,
        });
        match report.exit {
            ExecutionExit::BudgetExhausted => {}
            ExecutionExit::RdpOutputPending => {
                pauses += 1;
                let list = machine.take_rdp_commands().unwrap();
                assert!(!list.incomplete);
                let pixels = 0x1234_5678_u32.to_be_bytes().repeat(768);
                machine
                    .finish_rdp_submission(RdpCompletion {
                        writes: &[RdpWrite {
                            address: 0x20_0000,
                            bytes: &pixels,
                        }],
                        hidden: &[],
                        tmem: None,
                    })
                    .unwrap();
            }
            exit => panic!("{exit:?}"),
        }
        report.retired
    });
    assert_eq!(pauses, 1);
    matches_log(&log, checkpoints, &machine, expected);
}

/// A store after the last checkpoint that the host asked for is still checked,
/// when the guest is restored or the log ends.
#[test]
fn a_store_after_the_last_checkpoint_is_checked() {
    let words = guest(
        &SKIP,
        &[
            i(LUI, 0, T9, 0xa020),
            i(ADDIU, 0, S0, 300),
            i(ADDIU, S0, S0, 0xffff),
            i(BNE, S0, 0, 0xfffe),
            0,
            i(ADDIU, 0, T0, 0x1111),
            i(SW, T9, T0, 0),
            i(ADDIU, 0, T0, 0),
        ],
    );
    let store = only(&words, i(SW, T9, T0, 0));
    let at = only(&words, i(ADDIU, 0, T0, 0x1111));
    for restores in [false, true] {
        let (mut machine, written) = (entered(&words), Shared::default());
        machine.attach_bus_log(pinch64_core::flat::BusLog::new(Box::new(written.clone())));
        for request in 0..40 {
            run(&mut machine, small(request));
            machine.checkpoint_bus_log();
        }
        let pc = |machine: &Machine| machine.observe_cpu().pc.0 as u32;
        assert!(pc(&machine) < ENTRY + 4 * store as u32);
        let snapshot = Snapshot::from_bytes(&machine.snapshot_bytes(), &machine).unwrap();
        while register(&machine, 22) != 1 {
            run(&mut machine, 100);
        }
        if restores {
            machine.restore(&snapshot);
            while register(&machine, 22) != 1 {
                run(&mut machine, 100);
                machine.checkpoint_bus_log();
            }
        }
        let summary = machine.detach_bus_log().unwrap().finish().unwrap();
        assert_eq!(summary.starts, 1 + u64::from(restores));
        let log = std::mem::take(&mut *written.0.lock().unwrap());
        let (matched, _) = check(&log).unwrap_or_else(|why| panic!("{why}"));
        assert_eq!(matched, summary.checkpoints);
        let why = refused(&changed(&log, &words, at, i(ADDIU, 0, T0, 0x2222)));
        // The checkpoint right after the host's forty.
        assert_eq!(why.checkpoints, 40, "{why}");
        let Mismatch::State { values, pages } = why.why else {
            panic!("{why}");
        };
        assert_eq!((values, pages), (vec![], vec![0x20_0000]));
        let checkpoints = items(&log);
        let checkpoints = checkpoints.iter().filter(|item| item.kind() == CHECKPOINT);
        assert!(restores || checkpoints.count() == 41);
    }
}
