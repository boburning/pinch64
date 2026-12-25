// SPDX-License-Identifier: GPL-3.0-or-later

//! A guest with a running RSP task, SP DMA, timer interrupts and system calls,
//! and what it computes.

/// Passes over the buffer that [`switching_guest`] makes.
const PASSES: u32 = 24;
/// Turns of the loop that its RSP program takes.
const TURNS: u32 = 0x2_0000;
const BUFFER: u32 = 0x8002_0000;
const BUFFER_WORDS: u32 = 0x1000;
/// Counts between its timer interrupts.
pub const TIMER: u32 = 0x1000;

/// Adds a branch, of which `opcode` is the upper half, back to the word at
/// `target`, and an empty slot.
fn back(words: &mut Vec<u32>, opcode: u32, target: usize) {
    let offset = target as i64 - words.len() as i64 - 1;
    words.extend([opcode << 16 | offset as u32 & 0xffff, 0]);
}

/// Starts an RSP program that mixes a number for [`TURNS`] turns and leaves
/// it in DMEM. Meanwhile it goes over 16 KiB of cached memory [`PASSES`]
/// times, twice the data cache, so that changed lines are always around. It
/// reads each word that the last pass left, changes it and adds it to S0,
/// and makes a system call after each pass. Before each pass it moves the
/// pass number and S0 to DMEM and back by SP DMA, and adds what came back to
/// S7. A timer interrupt comes every [`TIMER`] counts and is counted in K1.
/// In the end the guest waits for the RSP, reads its number into S5 and how
/// long it all took into FP, and sets S6.
pub fn switching_guest() -> Vec<u32> {
    let rsp = [
        0x3c0b_0000 | TURNS >> 16, // lui t3, turns
        0x2508_0001,               // turn: addiu t0, t0, 1
        0x0128_4826,               // xor t1, t1, t0
        0x0009_50c0,               // sll t2, t1, 3
        0x150b_fffc,               // bne t0, t3, turn
        0x012a_4821,               // addu t1, t1, t2
        0xac09_0040,               // sw t1, 0x40(zero)
        0x0000_000d,               // break
    ];
    let handler = [
        0x401a_6800, // mfc0 k0, Cause
        0x335a_007c, // andi k0, k0, 0x7c
        0x1340_0007, // beq k0, zero, timer
        0,
        0x401a_7000, // mfc0 k0, EPC
        0x275a_0004, // addiu k0, k0, 4
        0x409a_7000, // mtc0 k0, EPC
        0,
        0,
        0x4200_0018,         // eret
        0x401a_5800,         // timer: mfc0 k0, Compare
        0x275a_0000 | TIMER, // addiu k0, k0, TIMER
        0x409a_5800,         // mtc0 k0, Compare
        0x277b_0001,         // addiu k1, k1, 1
        0x4200_0018,         // eret
        0,
    ];
    let mut words = vec![0x4080_6000]; // mtc0 zero, Status
    let mut place = |base: u32, offset: u32, code: &[u32]| {
        words.push(0x3c08_0000 | base); // lui t0, base
        for (index, word) in code.iter().enumerate() {
            words.push(0x3c09_0000 | word >> 16); // lui t1, high
            words.push(0x3529_0000 | word & 0xffff); // ori t1, t1, low
            words.push(0xad09_0000 | (offset + 4 * index as u32)); // sw t1, offset+n(t0)
        }
    };
    place(0xa000, 0x180, &handler);
    place(0xa400, 0x1000, &rsp);
    words.extend([
        0x3c0a_a408, // lui t2, 0xa408
        0xad40_0000, // sw zero, 0(t2): SP_PC
        0x3c18_a404, // lui t8, 0xa404
        0x3c19_a003, // lui t9, 0xa003
        0x2409_0001, // addiu t1, zero, 1
        0xaf09_0010, // sw t1, 0x10(t8): SP_STATUS, clear halt
        0x2410_0000, // addiu s0, zero, 0
        0x2411_0000, // addiu s1, zero, 0
        0x2412_0000 | PASSES,
        0x2416_0000,                      // addiu s6, zero, 0
        0x2417_0000,                      // addiu s7, zero, 0
        0x241b_0000,                      // addiu k1, zero, 0
        0x3c09_0000 | BUFFER >> 16,       // lui t1, buffer
        0x352a_0000 | (4 * BUFFER_WORDS), // ori t2, t1, its size
        0xad20_0000,                      // clear: sw zero, 0(t1)
        0x2529_0004,                      // addiu t1, t1, 4
        0x152a_fffd,                      // bne t1, t2, clear
        0,
        0x401e_4800,         // mfc0 fp, Count
        0x27c9_0000 | TIMER, // addiu t1, fp, TIMER
        0x4089_5800,         // mtc0 t1, Compare
        0x3409_8001,         // ori t1, zero, 0x8001
        0x4089_6000,         // mtc0 t1, Status: the timer's interrupt on
    ]);
    let pass = words.len();
    words.extend([
        0x2631_0001, // addiu s1, s1, 1
        0xaf31_0000, // sw s1, 0(t9)
        0xaf30_03fc, // sw s0, 0x3fc(t9)
    ]);
    // Uncached RDRAM at 0x30000 to DMEM, then from there to 0x31000. Several
    // times, so that some transfer is often under way.
    for (dram, length) in [(0u32, 8u32), (0x1000, 0xc)].repeat(32) {
        words.extend([
            0x3409_0800,          // ori t1, zero, 0x800
            0xaf09_0000,          // sw t1, 0(t8): SP_MEM_ADDR
            0x3c09_0003,          // lui t1, 3
            0x3529_0000 | dram,   // ori t1, t1, dram
            0xaf09_0004,          // sw t1, 4(t8): SP_DRAM_ADDR
            0x3409_03ff,          // ori t1, zero, 0x3ff
            0xaf09_0000 | length, // sw t1, length(t8)
        ]);
        let busy = words.len();
        words.push(0x8f09_0018); // lw t1, 0x18(t8): SP_DMA_BUSY
        back(&mut words, 0x1520, busy); // bne t1, zero, busy
    }
    words.extend([
        0x8f29_1000,                      // lw t1, 0x1000(t9)
        0x8f2a_13fc,                      // lw t2, 0x13fc(t9)
        0x02e9_b821,                      // addu s7, s7, t1
        0x02ea_b821,                      // addu s7, s7, t2
        0x3c09_0000 | BUFFER >> 16,       // lui t1, buffer
        0x352a_0000 | (4 * BUFFER_WORDS), // ori t2, t1, its size
        0x8d2b_0000,                      // word: lw t3, 0(t1)
        0x0171_5821,                      // addu t3, t3, s1
        0x0169_5826,                      // xor t3, t3, t1
        0xad2b_0000,                      // sw t3, 0(t1)
        0x2529_0004,                      // addiu t1, t1, 4
        0x152a_fffa,                      // bne t1, t2, word
        0x020b_8021,                      // addu s0, s0, t3
        0x0000_000c,                      // syscall
    ]);
    back(&mut words, 0x1632, pass); // bne s1, s2, pass
    words.extend([
        0x8f09_0010, // wait: lw t1, 0x10(t8): SP_STATUS
        0x3129_0001, // andi t1, t1, 1: halted
        0x1120_fffd, // beq t1, zero, wait
        0,
        0x4080_6000, // mtc0 zero, Status
        0x4009_4800, // mfc0 t1, Count
        0x013e_f023, // subu fp, t1, fp
        0x3c0a_a400, // lui t2, 0xa400
        0x8d55_0040, // lw s5, 0x40(t2)
        0x2416_0001, // addiu s6, zero, 1
        0x1000_ffff, // done: b done
        0,
    ]);
    words
}

/// What [`switching_guest`] leaves in S0, S7 and S5, worked out here.
pub fn switching_answer() -> [u32; 3] {
    let mut buffer = vec![0u32; BUFFER_WORDS as usize];
    let (mut sum, mut moved) = (0u32, 0u32);
    for pass in 1..=PASSES {
        moved = moved.wrapping_add(pass).wrapping_add(sum);
        for (index, word) in buffer.iter_mut().enumerate() {
            *word = word.wrapping_add(pass) ^ (BUFFER + 4 * index as u32);
            sum = sum.wrapping_add(*word);
        }
    }
    let mut mixed = 0u32;
    for turn in 1..=TURNS {
        mixed ^= turn;
        mixed = mixed.wrapping_add(mixed << 3);
    }
    [sum, moved, mixed]
}
