// SPDX-License-Identifier: GPL-3.0-or-later

use super::rsp::load_rsp;
use super::*;

pub(super) fn calls(body: &[u32]) -> Vec<u32> {
    let mut code = program_vi(None);
    code.extend([
        lui(T7, 0xA030),
        lui(T2, 16),
        addiu(T3, 0, 0),
        addiu(T4, 0, 0),
    ]);
    let loop_start = code.len() as i32;
    code.extend([
        addiu(T2, T2, -1),
        addiu(T3, T3, 1),
        addu(T4, T4, T3),
        xor(T5, T4, T2),
    ]);
    // IPL3 loads the payload at 0x80000400. The callee follows the
    // call pair, loop branch pair, two result stores and final idle pair.
    let callee = code.len() as i32 + 8;
    code.extend([0x0C000000 | (0x100 + callee as u32), addu(T6, 31, 0)]);
    code.extend([
        bne(T2, 0, loop_start - code.len() as i32 - 1),
        NOP,
        sw(T3, 0, T7),
        sw(T6, 4, T7),
        beq(0, 0, -1),
        NOP,
    ]);
    assert!((code.len() as i32) == callee);
    code.extend(body);
    code.extend([jr(31), NOP]);
    code.extend([NOP; 16]);
    code
}

pub(super) fn two_calls() -> Vec<u32> {
    // Two short callers share a backward target. Each slot captures
    // its own link and each return slot counts one visit.
    let mut code = program_vi(None);
    code.extend([lui(T7, 0xA030), lui(T0, 16), ori(T0, T0, 7)]);
    for reg in [T1, T2, T3, T4] {
        code.push(addiu(reg, 0, 0));
    }
    code.extend([beq(0, 0, 5), NOP]);
    let call = 0x0C000000 | (0x100 + code.len() as u32);
    code.extend([addu(T3, T3, T1), addu(T4, T4, T6), jr(31), addiu(T2, T2, 1)]);
    let loop_start = code.len() as i32;
    // Pass i and i - 1, then restore i in the loop branch slot.
    code.extend([
        addiu(T0, T0, -1),
        addiu(T1, T1, 1),
        call,
        addu(T6, 31, 0),
        addiu(T1, T1, -1),
        call,
        addu(T6, 31, 0),
    ]);
    code.extend([
        bne(T0, 0, loop_start - code.len() as i32 - 1),
        addiu(T1, T1, 1),
    ]);
    code.extend([
        sw(T1, 0, T7),
        sw(T2, 4, T7),
        sw(T3, 8, T7),
        sw(T4, 12, T7),
        sw(T6, 16, T7),
    ]);
    code.extend([beq(0, 0, -1), NOP]);
    code.extend([NOP; 16]);
    code
}

pub(super) fn likely() -> Vec<u32> {
    let mut code = program_vi(None);
    code.extend([
        lui(T7, 0xA030),
        lui(T2, 16),
        addiu(T3, 0, 0),
        addiu(T4, 0, 0),
    ]);
    let loop_start = code.len() as i32;
    code.extend([
        addiu(T2, T2, -1),
        addiu(T3, T3, 1),
        addu(T5, T3, T2),
        andi(T6, T2, 1),
    ]);
    // BEQL rejoins at PC+8 on both paths. Only even iterations count the slot.
    code.extend([i_type(0x14, T6, 0, 1), addiu(T4, T4, 1)]);
    code.extend([
        bne(T2, 0, loop_start - code.len() as i32 - 1),
        NOP,
        sw(T3, 0, T7),
        sw(T4, 4, T7),
        beq(0, 0, -1),
        NOP,
    ]);
    code.extend([NOP; 16]);
    code
}

pub(super) fn leaves() -> Vec<u32> {
    calls(&[
        addu(T4, T4, T5),
        xor(T5, T4, T2),
        sll(T5, T5, 1),
        addu(T4, T4, T5),
    ])
}

pub(super) fn compute_at(work_area: &[u32]) -> Vec<u32> {
    let mut code = program_vi(None);
    code.extend(work_area);
    code.push(addiu(T3, 0, 0));
    let loop_start = code.len() as i32;
    code.extend([
        lw(T4, 0, T2),
        addu(T4, T4, T3),
        sll(T5, T4, 1),
        xor(T6, T5, T4),
        sw(T6, 4, T2),
        lw(T7, 4, T2),
        addu(T7, T7, T3),
        sw(T7, 0, T2),
        addiu(T3, T3, 1),
    ]);
    code.extend(branch_back(&code, loop_start));
    code.extend([NOP; 16]);
    code
}

pub(super) fn product() -> Vec<u32> {
    // Each iteration mixes both halves into the next input. Use the last
    // word in the line, with a dependent load immediately after the slot.
    let mut code = program_vi(None);
    code.extend([lui(T2, 0x8020), lui(T3, 0x9E37), ori(T3, T3, 0x79B9)]);
    code.extend(store(T2, 12, 0x12345678));
    let loop_start = code.len() as i32;
    code.extend([
        lw(T4, 12, T2),
        r_type(T4, T3, 0, 0, 0x19), // multu
        r_type(0, 0, T5, 0, 0x10),
        r_type(0, 0, T6, 0, 0x12), // mfhi, mflo
        xor(T7, T5, T6),
        addiu(T7, T7, 17),
    ]);
    code.extend([
        beq(0, 0, loop_start - (code.len() as i32 + 1)),
        sw(T7, 12, T2),
    ]);
    code.extend([NOP; 16]);
    code
}

pub(super) fn weighted() -> Vec<u32> {
    // Each node packs a four-bit weight and the next address divided by
    // sixteen. MULTU reconstructs the address in LO and the weight in HI.
    let mut code = program_vi(None);
    code.extend([lui(T0, 0x8020), lui(T7, 0xA030)]);
    code.extend([
        lui(T1, 0x0802),
        addu(T2, T0, 0),
        addiu(T3, 0, 64),
        addiu(T4, 0, 0),
        lui(T5, 0x1000),
    ]);
    code.extend([
        addiu(T4, T4, 23),
        andi(T4, T4, 63),
        addu(T6, T4, T1),
        sw(T6, 0, T2),
        addu(T1, T1, T5),
        addiu(T3, T3, -1),
        bne(T3, 0, -7),
        addiu(T2, T2, 16),
    ]);
    let outer = code.len() as i32;
    code.extend([
        addiu(T1, 0, 16),
        addu(T2, T0, 0),
        addiu(T3, 0, 16384),
        addiu(T5, 0, 0),
        addiu(T6, 0, 0),
    ]);
    code.extend([
        lw(T4, 0, T2),
        r_type(T4, T1, 0, 0, 0x19), // multu
        r_type(0, 0, T2, 0, 0x12),
        r_type(0, 0, T4, 0, 0x10), // mflo, mfhi
        addu(T5, T5, T4),
        addiu(T3, T3, -1),
        bne(T3, 0, -7),
        addu(T6, T6, T2),
    ]);
    code.extend([sw(T5, 0, T7), sw(T6, 4, T7)]);
    code.extend(branch_back(&code, outer));
    code.extend([NOP; 16]);
    code
}

pub(super) fn palette() -> Vec<u32> {
    // Dirty indices and palette stay in distinct D-cache lines. Each group
    // of four bytes selects entries 3, 1, 0, 2 in big-endian order.
    let mut code = program_vi(None);
    code.extend([lui(T0, 0x8020), addiu(T2, T0, 0x800)]);
    for (i, color) in (0..).zip([0xA11A, 0xB22B, 0xC33C, 0xD44D]) {
        code.extend(store(T2, i * 4, 0xFFFF0000 | color));
    }
    code.extend([
        lui(T1, 0x0301),
        ori(T1, T1, 2),
        addu(T3, T0, 0),
        addiu(T4, T0, 1024),
    ]);
    code.extend([addiu(T3, T3, 4), bne(T3, T4, -2), sw(T1, -4, T3)]);
    let outer = code.len() as i32;
    code.extend([addu(T3, T0, 0), lui(T5, 0xA030)]);
    code.extend([
        lbu(T6, 0, T3),
        addiu(T5, T5, 2),
        sll(T6, T6, 2),
        addu(T6, T2, T6),
        lw(T6, 0, T6),
        addiu(T3, T3, 1),
        bne(T3, T4, -7),
        i_type(0x29, T5, T6, -2),
    ]); // SH in the slot, including the final pixel
    code.extend(branch_back(&code, outer));
    code.extend([NOP; 16]);
    code
}

pub(super) fn posted() -> Vec<u32> {
    // Each record contains a countdown, a running XOR and a sum. Write
    // the leading count last. This is not a fill of one invariant value.
    let mut code = program_vi(None);
    code.extend([lui(T0, 0xA020), lui(T7, 0xA030)]);
    let outer = code.len() as i32;
    code.extend([
        addu(T2, T0, 0),
        addiu(T3, 0, 8192),
        addu(T6, 0, 0),
        lui(T4, 0x0203),
        ori(T4, T4, 0x0405),
    ]);
    let loop_start = code.len() as i32;
    code.extend([
        addu(T6, T6, T3),
        xor(T4, T4, T3),
        sw(T3, 4, T2),
        sw(T4, 8, T2),
        sw(T6, 12, T2),
        sw(T3, 16, T2),
        sw(T4, 20, T2),
        sw(T6, 24, T2),
        sw(T3, 0, T2),
    ]);
    code.extend([
        addiu(T3, T3, -1),
        bne(T3, 0, loop_start - code.len() as i32 - 2),
        addiu(T2, T2, 28),
    ]);
    code.extend([sw(T6, 0, T7), sw(T4, 4, T7)]);
    code.extend(branch_back(&code, outer));
    code.extend([NOP; 16]);
    code
}

pub(super) fn dma_rows(idle: bool) -> Vec<u32> {
    // While DMA wraps through DMEM 0, sum 64..1 and wait for DMA_BUSY to clear.
    let task = vec![
        addiu(T0, 0, 64),
        addiu(T1, 0, 0),
        addu(T1, T1, T0),
        addiu(T0, T0, -1),
        bne(T0, 0, -3),
        NOP,
        mfc0(T2, 6),
        bne(T2, 0, -2),
        NOP,
        sw(T1, 0x800, 0),
        0x0000000D,
    ]; // break
    let mut code = program_vi(None);
    code.extend(load_rsp(&task));
    let (src, dst, port, pc, dmem, read, write) = (8, 9, 10, 11, 12, 13, 14);
    let (start, run, cache, value, left, sentinel, output) = (15, 16, 17, 18, 19, 20, 21);
    if idle {
        // The SP interrupt handler publishes SP_STATUS to a cached flag
        // before acknowledging the interrupt. Only SP is unmasked.
        let handler = [
            lw(K1, 16, port),
            andi(K1, K1, 0x7F),
            sw(K1, 0, cache),
            ori(K1, 0, 8),
            sw(K1, 16, port),
            ERET,
        ];
        code.push(lui(K0, 0xA000));
        for (i, word) in (0..).zip(handler) {
            code.extend(store(K0, 0x180 + 4 * i, word));
        }
        code.push(lui(K0, 0xA430));
        code.extend(store(K0, 12, 2));
        code.extend([ori(K1, 0, 0x401), mtc0(K1, 12)]); // IE and IM2
    }
    // Number the source words. Mark the gaps so a packed copy cannot pass.
    code.extend([
        lui(src, 0xA020),
        lui(dst, 0xA030),
        lui(value, 0x1234),
        lui(sentinel, 0x7654),
        ori(sentinel, sentinel, 0x3210),
        addiu(left, 0, 256),
        sw(value, 0, src),
        sw(sentinel, 0, dst),
        addiu(value, value, 1),
        addiu(src, src, 4),
        addiu(dst, dst, 4),
        addiu(left, left, -1),
        bne(left, 0, -7),
        NOP,
    ]);
    // 16 rows of 32 bytes. Skip 16 bytes on input and 32 on output.
    code.extend([
        lui(src, 0x0020),
        lui(dst, 0x0030),
        lui(port, 0xA404),
        lui(pc, 0xA408),
        lui(dmem, 0xA400),
        lui(cache, 0x8020),
        lui(output, 0xA030),
        ori(start, 0, 0xF80),
        ori(run, 0, 5),
        lui(read, 0x0100),
        ori(read, read, 0xF01F),
        lui(write, 0x0200),
        ori(write, write, 0xF01F),
    ]);
    if idle {
        code.extend([ori(run, run, 0x100), lui(cache, 0x8031), sw(0, 0, cache)]);
    }
    // Queue the write before leaving this I-cache line. Clear halt and broke.
    while !code.len().is_multiple_of(8) {
        code.push(NOP);
    }
    let loop_start = code.len() as i32;
    code.extend([
        sw(start, 0, port),
        sw(src, 4, port),
        sw(read, 8, port),
        sw(start, 0, port),
        sw(dst, 4, port),
        sw(write, 12, port),
        sw(0, 0, pc),
        sw(run, 16, port),
    ]);
    if idle {
        // The slot samples the flag for the next branch. Copy the wake
        // value out before clearing it for the following interrupt.
        code.extend([
            lw(value, 0, cache),
            beq(value, 0, -1),
            lw(value, 0, cache),
            sw(value, 0x404, output),
            sw(0, 0, cache),
        ]);
    } else {
        // Alternate conflicting D-cache fills. Wait for HALT with DMA idle
        // and nothing queued.
        for _ in 0..3 {
            code.extend([lw(value, 0, cache), lw(value, 8192, cache)]);
        }
        code.extend([
            lw(value, 16, port),
            andi(value, value, 13),
            addiu(value, value, -1),
            bne(value, 0, -4),
            NOP,
        ]);
    }
    code.extend([lw(value, 0x800, dmem), sw(value, 0x400, output)]);
    code.extend(branch_back(&code, loop_start));
    code.extend([NOP; 16]);
    code
}

pub(super) fn clock() -> Vec<u32> {
    // Set IM0 with interrupts disabled. Align the eight hot words to a
    // single I-cache line. Each immediate consumer incurs one interlock.
    let mut code = program_vi(None);
    code.extend([ori(T1, 0, 0x100), mtc0(T1, 12), lui(T7, 0xA030)]);
    while !(code.len() + 1).is_multiple_of(8) {
        code.push(NOP);
    }
    let outer = code.len() as i32;
    code.push(addiu(T4, 0, 16384));
    code.extend([
        mfc0(T0, 9),
        addu(T0, T0, 0),
        mfc0(T1, 12),
        andi(T1, T1, 0x100),
        r_type(T0, T2, T3, 0, 0x23), // SUBU: current Count minus previous
        addiu(T4, T4, -1),
        bne(T4, 0, -7),
        addu(T2, T0, 0),
    ]);
    code.extend([sw(T3, 0, T7), sw(T1, 4, T7)]);
    code.extend(branch_back(&code, outer));
    code.extend([NOP; 16]);
    code
}

pub(super) fn enable() -> Vec<u32> {
    // Mask all sources and toggle IE an odd number of times. Accumulate
    // the actual Status reads on each side of the write independently.
    let mut code = program_vi(None);
    code.push(lui(T7, 0xA030));
    while !(code.len() + 4).is_multiple_of(8) {
        code.push(NOP);
    }
    let outer = code.len() as i32;
    code.extend([
        mtc0(0, 12),
        addiu(T3, 0, 0),
        addiu(T5, 0, 0),
        addiu(T4, 0, 16383),
    ]);
    code.extend([
        mfc0(T0, 12),
        i_type(0x0E, T0, T1, 1), // XORI
        mtc0(T1, 12),
        mfc0(T2, 12),
        addu(T3, T3, T2),
        addiu(T4, T4, -1),
        bne(T4, 0, -7),
        addu(T5, T5, T0),
    ]);
    code.extend([sw(T5, 0, T7), sw(T3, 4, T7)]);
    code.extend(branch_back(&code, outer));
    code.extend([NOP; 16]);
    code
}

pub(super) fn deadline() -> Vec<u32> {
    // Read four idle SP ports until a Count deadline. Keep the last
    // successful sample and a separate result in one dirty cache line.
    let (status, pc, word, mix, stamp, result) = (16, 17, 18, 19, 20, 21);
    let mut code = program_vi(None);
    code.extend([
        lui(T7, 0xA030),
        lui(T2, 0x8020),
        sw(0, 0, T2),
        lui(T4, 0xA400),
        lui(T5, 0xA404),
        lui(T6, 0xA408),
    ]);
    code.extend(store(T5, 16, 2));
    code.extend(store(T6, 0, 4)); // halt and set SP_PC
    code.extend(store(T4, 0, 0x56));
    code.extend(store(T4, 0x1000, 0x4B));
    let outer = code.len() as i32;
    code.extend([mfc0(T1, 9), NOP, addiu(T1, T1, 0x7000)]);
    let loop_start = code.len() as i32;
    code.extend([
        addiu(T0, 0, 3),
        lw(status, 16, T5),
        andi(status, status, 1),
        lw(pc, 0, T6),
        lw(word, 0, T4),
        xor(mix, word, pc),
        lw(word, 0x1000, T4),
        xor(mix, mix, word),
        mfc0(T3, 9),
        r_type(T1, T3, T3, 0, 0x23), // SUBU
        i_type(6, T3, 0, 5),
        addiu(T3, 0, 0),
    ]); // BLEZ to expiry
    let helper = code.len() as i32 + 11;
    code.extend([
        0x0C000000 | (0x100 + helper as u32),
        NOP,
        beq(T0, 0, -15),
        NOP,
    ]);
    assert!((code.len() as i32) == loop_start + 16);
    // The last sample is 141 CPU clocks old here (70 or 71 Count).
    code.extend([
        mfc0(T3, 9),
        lw(stamp, 0, T2),
        r_type(T3, stamp, T3, 0, 0x23),
        sw(T3, 0, T7),
        sw(result, 4, T7),
    ]);
    code.extend(branch_back(&code, outer));
    // The result word must read the same on both sides of the timestamp SW.
    assert!((code.len() as i32) == helper);
    code.extend([
        addu(T0, T0, status),
        xor(T0, T0, mix),
        sll(T0, T0, 2),
        sw(T0, 4, T2),
        mfc0(stamp, 9),
        lw(result, 4, T2),
        sw(stamp, 0, T2),
        lw(T0, 4, T2),
        xor(T0, T0, result),
        jr(31),
        addiu(stamp, 0, 0),
    ]);
    code.extend([NOP; 16]);
    code
}

pub(super) fn streams() -> Vec<u32> {
    // Two disjoint cached buffers. Count down from 255 to zero, flip
    // the low half of every word, then copy the result back bytewise.
    let mut code = program_vi(None);
    code.push(lui(T7, 0xA030));
    let outer = code.len() as i32;
    code.extend([lui(T2, 0x8020), addiu(T3, 0, 256)]);
    code.extend([
        addiu(T3, T3, -1),
        addiu(T2, T2, 1),
        bne(T3, 0, -3),
        sb(T3, -1, T2),
    ]);
    code.extend([lui(T2, 0x8020), addiu(T5, T2, 0x400), addiu(T3, 0, 64)]);
    code.extend([
        lw(T4, 0, T2),
        addiu(T3, T3, -1),
        addiu(T5, T5, 4),
        i_type(0x0E, T4, T4, 0xFFFF), // xori
        sw(T4, -4, T5),
        bne(T3, 0, -6),
        addiu(T2, T2, 4),
    ]);
    code.extend([lui(T2, 0x8020), addiu(T5, T2, 0x400), addiu(T3, 0, 256)]);
    code.extend([
        lbu(T4, 0, T5),
        addiu(T2, T2, 1),
        addiu(T3, T3, -1),
        addiu(T5, T5, 1),
        bne(T3, 0, -5),
        sb(T4, -1, T2),
    ]);
    // Publish the first and last result words through an uncached alias.
    code.extend([
        lw(T3, -256, T2),
        lw(T4, -4, T2),
        sw(T3, 0, T7),
        sw(T4, 4, T7),
    ]);
    code.extend(branch_back(&code, outer));
    code.extend([NOP; 16]);
    code
}

pub(super) fn filtered_sum() -> Vec<u32> {
    // Number the values 1..16384 in rows of 16. Skip both endpoints
    // of every row. Count first, then undo that count on either exit.
    let mut code = program_vi(None);
    code.extend([lui(T7, 0xA030), addiu(T2, 0, 16384), addiu(T1, 0, 15)]);
    let outer = code.len() as i32;
    code.extend([addiu(T3, 0, 0), addiu(T5, 0, 0), addiu(T6, 0, 0)]);
    code.extend([
        andi(T4, T3, 15),
        beq(T4, 0, 6),
        addiu(T5, T5, 1),
        beq(T4, T1, 5),
        addiu(T3, T3, 1),
        addu(T6, T6, T3),
        bne(T3, T2, -7),
        NOP,
        addiu(T3, T3, 1),
        bne(T3, T2, -10),
        addiu(T5, T5, -1),
    ]);
    code.extend([sw(T5, 0, T7), sw(T6, 4, T7)]);
    code.extend(branch_back(&code, outer));
    code.extend([NOP; 16]);
    code
}

pub(super) fn odd_sum(sparse: bool) -> Vec<u32> {
    // Test the same six-word prefix with frequent and rare fallthroughs.
    // Its slot counts all inputs. Only the fallthrough updates the sum.
    let skip = if sparse { bne } else { beq };
    let mut code = program_vi(None);
    code.push(lui(T7, 0xA030));
    let outer = code.len() as i32;
    code.extend([
        addiu(T2, 0, 16384),
        addiu(T3, 0, 0),
        addiu(T4, 0, 0),
        addiu(T5, 0, 0),
    ]);
    code.extend([
        addiu(T2, T2, -1),
        andi(T0, T2, 15),
        addu(T1, T2, T2),
        addiu(T1, T1, 1),
        skip(T0, 0, 3),
        addiu(T3, T3, 1),
        addu(T4, T4, T1),
        addiu(T5, T5, 1),
        bne(T2, 0, -9),
        NOP,
    ]);
    code.extend([sw(T3, 0, T7), sw(T5, 4, T7), sw(T4, 8, T7)]);
    code.extend(branch_back(&code, outer));
    code.extend([NOP; 16]);
    code
}

pub(super) fn shared_tail(sparse: bool) -> Vec<u32> {
    // Start at the tail with T0 zero. Its BNE falls through on all
    // 8,192 passes of the first loop. The second loop uses the same
    // three words to sum the countdown and count completed iterations.
    let mut code = program_vi(None);
    code.extend([
        lui(T7, 0xA030),
        addiu(T0, 0, 0),
        addiu(T2, 0, 0),
        addiu(T4, 0, 0),
        addiu(T5, 0, 8192),
        beq(0, 0, 5),
        NOP,
    ]);
    let head = code.len() as i32;
    let skip = if sparse { bne } else { beq };
    code.extend([
        andi(T3, T0, 15),
        skip(T3, 0, 2),
        addiu(T0, T0, -1),
        addiu(T1, T1, 1),
    ]);
    code.extend([addu(T2, T2, T0), bne(T0, 0, -6), addiu(T4, T4, 1)]);
    // Only the first loop tests its own counter. After that, publish
    // each batch of 65,536 inputs and restart at the second loop.
    code.extend([
        beq(T5, 0, 6),
        NOP,
        addiu(T5, T5, -1),
        bne(T5, 0, -7),
        NOP,
        beq(0, 0, 4),
        NOP,
        sw(T1, 0, T7),
        sw(T2, 4, T7),
        sw(T4, 8, T7),
    ]);
    code.extend([
        lui(T0, 1),
        addiu(T1, 0, 0),
        addiu(T2, 0, 0),
        beq(0, 0, head - code.len() as i32 - 4),
        addiu(T4, 0, 0),
    ]);
    code.extend([NOP; 16]);
    code
}

pub(super) fn compare(branch: bool) -> Vec<u32> {
    // Convert each integer from 8192 down to 1 exactly, then test <= 4096.
    let mut code = program_vi(None);
    code.extend([
        lui(T1, 0x2400),
        mtc0(T1, 12), // CU1 and FR
        lui(T1, 0x4580),
        0x44892000, // mtc1 t1, f4
        lui(T7, 0xA030),
    ]);
    let outer = code.len() as i32;
    code.extend([addiu(T0, 0, 8192), addiu(T2, 0, 0)]);
    let read_condition = [0x4449F800, r_type(0, T1, T1, 23, 2), andi(T1, T1, 1)]; // CFC1, bit 23
    code.extend([0x44880000, 0x468000A0, 0x4604103E]); // mtc1, cvt.s.w, c.le.s f2, f4
    if branch {
        // Both successors are PC+8. Only a true comparison increments the count.
        code.extend([
            NOP,
            0x45030001,
            addiu(T2, T2, 1), // bc1tl +1 and its slot
            addiu(T0, T0, -1),
            bne(T0, 0, -8),
            NOP,
        ]);
        code.extend(read_condition);
    } else {
        code.extend(read_condition);
        code.extend([addu(T2, T2, T1), addiu(T0, T0, -1), bne(T0, 0, -9), NOP]);
    }
    code.extend([sw(T2, 0, T7), sw(T1, 4, T7)]);
    code.extend(branch_back(&code, outer));
    code.extend([NOP; 16]);
    code
}

pub(super) fn checked() -> Vec<u32> {
    // Revisit four signed bytes. Bias each by 129, then accumulate
    // their running word sum into a doubleword, less one per sample.
    let mut code = program_vi(None);
    code.extend([
        lui(T4, 0x8020),
        lui(T7, 0xA030),
        lui(T0, 0x8001),
        ori(T0, T0, 0x7FFF),
        sw(T0, 0, T4),
    ]);
    let outer = code.len() as i32;
    code.extend([
        addiu(T1, 0, 0),
        addiu(T3, 0, 16384),
        addiu(T5, 0, 0),
        addiu(T6, 0, 0),
    ]);
    code.extend([
        andi(T2, T1, 3),
        addu(T2, T2, T4),
        i_type(0x20, T2, T0, 0),
        i_type(0x08, T0, T0, 129),   // lb, addi
        r_type(T5, T0, T5, 0, 0x20), // add t5, t5, t0
        r_type(T6, T5, T6, 0, 0x2C), // dadd t6, t6, t5
        i_type(0x08, T1, T1, 1),
        bne(T1, T3, -8),
        i_type(0x18, T6, T6, -1),
    ]); // daddi in the slot
    code.push(i_type(0x3F, T7, T6, 0)); // sd t6, 0(t7)
    code.extend(branch_back(&code, outer));
    code.extend([NOP; 16]);
    code
}

pub(super) fn dot() -> Vec<u32> {
    // Accumulate 8,192 pairs of exact single-precision products. The first
    // factor alternates between 1.5 and 2, so the multiply latency changes.
    let mut code = program_vi(None);
    code.extend([
        lui(T1, 0x2400),
        mtc0(T1, 12), // CU1 and FR
        lui(T2, 0x8020),
        lui(T7, 0xA030),
    ]);
    code.extend(store(T2, 0, 0x3FC00000));
    code.extend(store(T2, 4, 0x40000000));
    code.extend(store(T2, 8, 0x40200000)); // 2.5
    let outer = code.len() as i32;
    code.extend([
        addu(T4, T2, 0),
        addiu(T3, 0, 16384),
        sw(0, 12, T2),
        i_type(0x31, T2, 6, 12),
    ]); // lwc1 f6, 12(t2)
    code.extend([
        i_type(0x31, T4, 2, 0),
        i_type(0x31, T2, 4, 8),
        0x46041202,
        0x46083180, // mul.s f8, f2, f4 / add.s f6, f6, f8
        i_type(0x39, T2, 6, 12),
        i_type(0x31, T2, 6, 12), // store and reload the sum
        addiu(T3, T3, -1),
        bne(T3, 0, -8),
        i_type(0x0E, T4, T4, 4),
    ]); // xori
    code.extend([i_type(0x39, T7, 6, 0), i_type(0x39, T7, 8, 4)]); // sum, last product
    code.extend(branch_back(&code, outer));
    code.extend([NOP; 16]);
    code
}

pub(super) fn ties(toward_zero: bool) -> Vec<u32> {
    // (1 + 2^-23) * 1.5 lands exactly halfway between adjacent singles.
    // Record the multiply's FCSR before accumulating its excess over 1.5.
    let mut code = program_vi(None);
    code.extend([
        lui(T1, 0x2400),
        mtc0(T1, 12), // CU1 and FR
        addiu(T1, 0, i32::from(toward_zero)),
        0x44C9F800, // ctc1 t1, FCSR
        lui(T1, 0x3F80),
        ori(T1, T1, 1),
        0x44891000, // mtc1 t1, f2
        lui(T1, 0x3FC0),
        0x44892000, // mtc1 t1, f4
        lui(T7, 0xA030),
    ]);
    let outer = code.len() as i32;
    code.extend([addiu(T0, 0, 16384), 0x44803000]); // mtc1 zero, f6
    code.extend([
        0x46041202,
        0x4449F800, // mul.s f8, f2, f4 / cfc1 t1, FCSR
        0x46044281,
        0x460A3180, // sub.s f10, f8, f4 / add.s f6, f6, f10
        addiu(T0, T0, -1),
        bne(T0, 0, -6),
        NOP,
    ]);
    code.extend([
        i_type(0x39, T7, 6, 0),
        i_type(0x39, T7, 8, 4),
        sw(T1, 8, T7),
    ]);
    code.extend(branch_back(&code, outer));
    code.extend([NOP; 16]);
    code
}

pub(super) fn scale() -> Vec<u32> {
    // Sum floor(1.5 * i), i = 1..8192. Both the inputs and products
    // are exact binary32 values. The odd products end in one half.
    let mut code = program_vi(None);
    code.extend([
        lui(T1, 0x2400),
        mtc0(T1, 12), // CU1 and FR
        lui(T1, 0x3FC0),
        0x44892000, // mtc1 t1, f4
        lui(T7, 0xA030),
    ]);
    let outer = code.len() as i32;
    code.extend([addiu(T0, 0, 1), addiu(T2, 0, 0), addiu(T3, 0, 8192)]);
    code.extend([
        0x44880000,
        0x468000A0, // mtc1 t0, f0 / cvt.s.w f2, f0
        0x46041082,
        0x4600118D, // mul.s f2, f2, f4 / trunc.w.s f6, f2
        0x44093000,
        addu(T2, T2, T1), // mfc1 t1, f6 / add into the sum
        addiu(T3, T3, -1),
        bne(T3, 0, -8),
        addiu(T0, T0, 1),
    ]);
    code.extend([sw(T2, 0, T7), sw(T1, 4, T7)]); // sum, last integer
    code.extend(branch_back(&code, outer));
    code.extend([NOP; 16]);
    code
}

pub(super) fn folded() -> Vec<u32> {
    // The unconditional branch commits the next term in its slot. The
    // skipped path poisons the sum so a wrong successor stays visible.
    let mut code = program_vi(None);
    code.extend([lui(T2, 0x8020), lui(T7, 0xA030)]);
    let outer = code.len() as i32;
    code.extend([sw(0, 0, T2), addiu(T4, 0, 8192), addiu(T5, 0, 0)]);
    code.extend([
        lw(T0, 0, T2),
        addiu(T0, T0, 1),
        addu(T5, T5, T0),
        addiu(T4, T4, -1),
        beq(0, 0, 3),
        sw(T0, 0, T2),
        addiu(T5, 0, -1),
        NOP,
        bne(T4, 0, -9),
        NOP,
    ]);
    code.extend([lw(T0, 0, T2), sw(T0, 0, T7), sw(T5, 4, T7)]);
    code.extend(branch_back(&code, outer));
    code.extend([NOP; 16]);
    code
}

fn append_slot_loop(code: &mut Vec<u32>, pc: i32, step: i32, data: u32, total: u32, count: u32) {
    // A separate branch returns to the entry. Keep the changing slot
    // in a CPU block with its own instruction checks.
    let entry = (pc - 0x400) / 4;
    assert!((code.len() as i32) <= entry - 2);
    code.resize((entry - 2) as usize, NOP);
    code.extend([beq(0, 0, 1), NOP]);
    code.extend([
        lw(T0, 0, data),
        addiu(T0, T0, 1),
        andi(T1, T0, 12),
        addu(T2, data, T1),
        sw(T0, 0, T2),
        lw(T3, 4, data),
        xor(T4, T0, T3),
        addiu(count, count, -1),
        bne(count, 0, -11),
        addiu(total, total, step),
        jr(31),
        NOP,
    ]);
}

pub(super) fn replacement(alias: bool) -> Vec<u32> {
    // Change only the last instruction of a hot block. The second guest
    // moves to a PC with the same folded word index as the first block.
    let (hot, steady) = (0x1000, if alias { 0x9004 } else { 0x9044 });
    let phases = if alias { 256 } else { 258 };
    let (uncached, cached, left, patch, errors, total, count, done) =
        (16, 17, 18, 19, 20, 21, 22, 23);
    let data = 2;
    let call = |target: i32, visits| [0x0C000000 | (target as u32 >> 2), addiu(count, 0, visits)];
    let slot = hot + 9 * 4;
    let other = addiu(total, total, 2);
    let mut code = program_vi(None);
    code.extend([lui(T7, 0xA030), lui(data, 0x8020)]);
    for off in (0..16).step_by(4) {
        code.push(sw(0, off, data));
    }
    code.extend([
        lui(uncached, 0xA000),
        lui(cached, 0x8000),
        addiu(left, 0, phases),
        lui(patch, (other >> 16) as i32),
        ori(patch, patch, other as i32),
        addiu(errors, 0, 0),
        addiu(total, 0, 0),
        addiu(done, 0, 0),
    ]);
    let cycle = code.len() as i32;
    code.extend(call(hot, 8192));
    code.extend([sw(patch, slot, uncached), addu(T6, total, 0)]);
    code.extend(call(hot, 1));
    // The old increment and the newly written immediate must sum to three.
    code.extend([
        r_type(total, T6, T6, 0, 0x23),
        andi(T5, patch, 0xFFFF),
        addu(T6, T6, T5),
        i_type(0x0E, T6, T6, 3),
        r_type(errors, T6, errors, 0, 0x25),
        i_type(0x2F, cached, 0x10, slot), // hit invalidate I
        i_type(0x0E, patch, patch, 3),
        addiu(left, left, -1),
    ]);
    code.extend([
        bne(left, 0, cycle - code.len() as i32 - 1),
        addiu(done, done, 1),
    ]);
    code.extend(call(hot, 1));
    code.extend([
        lw(T6, slot, uncached),
        sw(total, 0, T7),
        sw(errors, 4, T7),
        sw(done, 8, T7),
        sw(T6, 12, T7),
    ]);
    // Leave room to start an interval on a field boundary before the new PC.
    code.extend([
        mfc0(T6, 9),
        lui(T5, 0x30),
        mfc0(T4, 9),
        r_type(T4, T6, T4, 0, 0x23),
        r_type(T4, T5, T4, 0, 0x2B),
        bne(T4, 0, -4),
        NOP,
    ]);
    code.push(addiu(total, 0, 0));
    let start = code.len() as i32;
    code.extend(call(steady, 16384));
    code.push(sw(total, 16, T7));
    code.extend(branch_back(&code, start));
    for (pc, step) in [(hot, 1), (steady, 4)] {
        append_slot_loop(&mut code, pc, step, data, total, count);
    }
    code.resize(((0x9100 - 0x400) / 4) as usize, NOP);
    code
}

pub(super) fn overlay(same: bool) -> Vec<u32> {
    // The branch ends one page. Its slot and the following JR form a
    // single aligned PI transfer at the start of the next page.
    let (slot, source) = (0x2000, 0x800);
    let hot = slot - 9 * 4;
    let (uncached, cached, pi, dest, cart, total, count, status) = (16, 17, 18, 19, 20, 21, 22, 23);
    let data = 2;
    let visits = 0x60123;
    let call = |n: i32| {
        [
            lui(count, n >> 16),
            0x0C000000 | (hot >> 2) as u32,
            ori(count, count, n),
        ]
    };
    let replace = |address: i32| {
        // The IPL3 loads ROM offset 0x1000 at physical 0x400. Read
        // directly from the original cartridge even on the return to A.
        let offset = 0x1000 + address - 0x400;
        [
            ori(T0, 0, 2),
            sw(T0, 16, pi), // acknowledge earlier completion
            sw(dest, 0, pi),
            ori(T0, cart, offset),
            sw(T0, 4, pi),
            ori(T0, 0, 7),
            sw(T0, 12, pi), // eight bytes
            lw(status, 16, pi),
            andi(status, status, 8),
            beq(status, 0, -3),
            NOP,
            ori(T0, 0, 2),
            sw(T0, 16, pi),
            lw(T0, slot, uncached),
        ]
    };
    let mut code = program_vi(None);
    code.extend([
        lui(T7, 0xA030),
        lui(data, 0x8020),
        lui(uncached, 0xA000),
        lui(cached, 0x8000),
        lui(pi, 0xA460),
        ori(dest, 0, slot),
        lui(cart, 0x1000),
        addiu(total, 0, 0),
    ]);
    for off in (0..16).step_by(4) {
        code.push(sw(0, off, data));
    }
    for (off, value) in [(20, 64), (24, 18), (28, 7), (32, 3)] {
        code.extend([ori(T0, 0, value), sw(T0, off, pi)]);
    }
    code.extend(call(visits));
    code.push(sw(total, 0, T7));
    for (address, off) in [(source, 4), (slot, 16)] {
        code.extend(replace(address));
        code.push(sw(T0, off, T7));
        code.extend(call(1));
        code.push(sw(total, off + 4, T7)); // still the old slot
        code.push(i_type(0x2F, cached, 0x10, slot)); // Hit Invalidate I
        code.extend(call(visits));
        code.push(sw(total, off + 8, T7));
    }
    code.extend([beq(0, 0, -1), NOP]);
    let start = (source - 0x400) / 4;
    assert!((code.len() as i32) <= start);
    code.resize((start) as usize, NOP);
    code.extend([addiu(total, total, if same { 1 } else { 2 }), jr(31)]);
    append_slot_loop(&mut code, hot, 1, data, total, count);
    code.extend([NOP; 16]);
    code
}

pub(super) fn indirect(same: bool) -> Vec<u32> {
    // All calls issue the same JALR. Keep code and the visit counts
    // identical in the control, changing only the destination table.
    let (output, left, target, stage, visits, weight, cell, data) = (8, 9, 10, 11, 12, 13, 14, 15);
    let (value, total, slots, calls, returns, entry) = (16, 17, 18, 19, 20, 21);
    let table = 0x800;
    let mut code = program_vi(None);
    code.extend([lui(data, 0x8020), lui(output, 0xA030), lui(entry, 0x8000)]);
    for reg in [stage, total, slots, calls, returns] {
        code.push(addiu(reg, 0, 0));
    }
    for off in (0..16).step_by(4) {
        code.push(sw(0, off, data));
    }
    code.extend([ori(entry, entry, table), addiu(left, 0, 4)]);
    let again = code.len() as i32;
    code.extend([
        lw(target, 0, entry),
        lw(visits, 4, entry),
        addiu(entry, entry, 8),
        addiu(stage, stage, 1),
        r_type(target, 0, 31, 0, 9),
        addiu(calls, calls, 1),
        sw(total, 0, output),
        addiu(left, left, -1),
    ]);
    code.extend([
        bne(left, 0, again - code.len() as i32 - 1),
        addiu(output, output, 4),
    ]);
    code.extend([
        sw(slots, 0, output),
        sw(calls, 4, output),
        sw(returns, 8, output),
    ]);
    for off in (0..16).step_by(4) {
        code.extend([lw(value, off, data), sw(value, off + 12, output)]);
    }
    code.extend([beq(0, 0, -1), NOP]);
    let start = (table - 0x400) / 4;
    assert!((code.len() as i32) <= start);
    code.resize((start) as usize, NOP);
    let (a, b, c) = (0x1FD0, 0x2FD0, 0x3FD0);
    for (address, size) in [(a, 20), (b, 19), (a, 18), (c, 18)] {
        code.extend([
            0x80000000 | (if same { a } else { address }) as u32,
            1 << size,
        ]);
    }
    for (address, delta) in [(a, 5), (b, 9), (c, -13)] {
        let start = (address - 0x400) / 4;
        assert!((code.len() as i32) <= start);
        code.resize((start) as usize, NOP);
        // The loop's backedge and its slot are on different pages.
        code.extend([
            addiu(weight, 0, delta),
            NOP,
            beq(0, 0, 1),
            NOP,
            andi(cell, visits, 12),
            addu(cell, cell, data),
            lw(value, 0, cell),
            addu(value, value, weight),
            sw(value, 0, cell),
            addu(total, total, weight),
            addiu(visits, visits, -1),
            bne(visits, 0, -8),
            addu(slots, slots, stage),
            jr(31),
            addu(returns, returns, stage),
        ]);
    }
    code.extend([NOP; 16]);
    code
}

pub(super) fn phases() -> Vec<u32> {
    // Each loop adds its own weight to all four bins.
    let mut code = program_vi(None);
    code.extend([lui(T7, 0xA030), lui(T2, 0x8020), addiu(T3, 0, 0)]);
    for off in (0..16).step_by(4) {
        code.push(sw(0, off, T2));
    }
    for weight in 1..265 {
        code.extend([
            addiu(T0, 0, 8192),
            andi(T4, T0, 12),
            addu(T4, T4, T2),
            lw(T5, 0, T4),
            addiu(T5, T5, weight),
            sw(T5, 0, T4),
            addiu(T0, T0, -1),
            bne(T0, 0, -7),
            addiu(T3, T3, 1),
        ]);
    }
    code.push(sw(T3, 0, T7));
    // Switch to a stable working set. Sum one term short of a power
    // of two to keep the low bits of the bin total after wrapping.
    let outer = code.len() as i32;
    code.extend([lui(T0, 4), addiu(T0, T0, -1), addiu(T6, 0, 0)]);
    code.extend([
        andi(T4, T0, 12),
        addu(T4, T4, T2),
        lw(T5, 0, T4),
        addu(T6, T6, T5),
        addiu(T0, T0, -1),
        bne(T0, 0, -6),
        NOP,
    ]);
    code.push(sw(T6, 4, T7));
    code.extend(branch_back(&code, outer));
    code.extend([NOP; 16]);
    code
}

pub(super) fn lanes() -> Vec<u32> {
    // Count every delay slot. For each set bit add a position-dependent weight.
    let mut code = program_vi(None);
    code.extend([
        lui(T7, 0xA030),
        ori(T0, 0, 8192),
        ori(T1, 0, 0),
        ori(T2, 0, 0),
    ]);
    let top = code.len() as i32;
    code.push(addiu(T0, T0, -1));
    for i in 0..768 {
        code.extend([
            andi(T3, T0, 1 << (i % 13)),
            beq(T3, 0, 2),
            addiu(T1, T1, 1),
            addiu(T2, T2, i + 1),
        ]);
    }
    code.extend([
        bne(T0, 0, top - code.len() as i32 - 1),
        NOP,
        sw(T1, 0, T7),
        sw(T2, 4, T7),
    ]);
    code.extend([beq(0, 0, -1), NOP]);
    code.extend([NOP; 16]);
    code
}

pub(super) fn mixchain() -> Vec<u32> {
    // Each MULTU supplies the next MFLO. Keep the low half for the next product.
    let mut code = program_vi(None);
    code.extend([
        lui(T7, 0xA030),
        ori(T0, 0, 8192),
        ori(T1, 0, 0),
        ori(T2, 0, 3),
        ori(T3, 0, 257),
    ]);
    let top = code.len() as i32;
    code.push(addiu(T0, T0, -1));
    for i in 0..640 {
        code.extend([
            r_type(T2, T3, 0, 0, 0x19),
            r_type(0, 0, T2, 0, 0x12),
            addiu(T2, T2, i + 1),
            addiu(T1, T1, 1),
        ]);
    }
    code.extend([
        bne(T0, 0, top - code.len() as i32 - 1),
        NOP,
        sw(T1, 0, T7),
        sw(T2, 4, T7),
    ]);
    code.extend([beq(0, 0, -1), NOP]);
    code.extend([NOP; 16]);
    code
}

pub(super) fn masked_dot() -> Vec<u32> {
    // Fill a row with odd weights. Count even the products the mask discards.
    let mut code = program_vi(None);
    code.extend([
        lui(T7, 0xA030),
        lui(T6, 0x8020),
        ori(T0, 0, 320),
        ori(T4, 0, 1),
        addu(T5, T6, 0),
    ]);
    code.extend([
        sw(T4, 0, T5),
        addiu(T0, T0, -1),
        addiu(T4, T4, 2),
        bne(T0, 0, -4),
        addiu(T5, T5, 4),
    ]);
    code.extend([ori(T0, 0, 8192), ori(T1, 0, 0), ori(T3, 0, 0)]);
    let top = code.len() as i32;
    code.push(addiu(T0, T0, -1));
    for i in 0..320 {
        code.extend([
            lw(T4, 4 * i, T6),
            andi(T5, T0, 1 << (i % 13)),
            r_type(T4, T0, 0, 0, 0x19),
            r_type(0, 0, T2, 0, 0x12),
            beq(T5, 0, 2),
            addiu(T3, T3, 1),
            addu(T1, T1, T2),
        ]);
    }
    code.extend([
        bne(T0, 0, top - code.len() as i32 - 1),
        NOP,
        sw(T3, 0, T7),
        sw(T1, 4, T7),
    ]);
    code.extend([beq(0, 0, -1), NOP]);
    code.extend([NOP; 16]);
    code
}

pub(super) fn ring(width: i32, cop1: bool, slot_load: bool, unrolled: bool) -> Vec<u32> {
    // 64 nodes spaced one cache line apart. Node i points to
    // 17(i+1) mod 64. Every four links advance 36 nodes modulo 64.
    let mut code = program_vi(None);
    code.extend([lui(T0, 0x8020), lui(T7, 0xA030)]);
    if cop1 {
        assert!(width == 8);
        code.extend([lui(T1, 0x2000), mtc0(T1, 12)]); // CU1, paired registers
    }
    let outer = code.len() as i32;
    // The count occupies the second word or the second doubleword.
    let clear = if width == 8 {
        i_type(0x3F, T2, 0, 8)
    } else {
        sw(0, 4, T2)
    };
    code.extend([addu(T2, T0, 0), addiu(T3, 0, 64), addiu(T4, 0, 0)]);
    code.extend([
        addiu(T4, T4, 17 * 16),
        andi(T4, T4, 1023),
        sw(T4, 0, T2),
        clear,
        addiu(T3, T3, -1),
        bne(T3, 0, -6),
        addiu(T2, T2, 16),
    ]);
    code.extend([addu(T2, T0, 0), addiu(T3, 0, 16384), addiu(T6, 0, 0)]);
    // Use the next node immediately. Reload its incremented count before
    // adding it to the total, so a write must be visible on the next hit.
    // Offsets fit in 16 bits. Narrow accesses use the low bytes of
    // each big-endian word, leaving the initial node layout unchanged.
    let next_offset = if width >= 4 {
        lw(T4, 0, T2)
    } else {
        i_type(0x25, T2, T4, 2)
    };
    let (load, store_count) = match width {
        1 => (0x24, 0x28),
        2 => (0x25, 0x29),
        4 => (0x23, 0x2B),
        8 => (0x37, 0x3F),
        _ => unreachable!(),
    };
    let count_offset = if width == 8 { 8 } else { 8 - width };
    // With a slot load, use the initial LW only to prime the first
    // address. Each later pass consumes the preceding slot's result.
    let visit = code.len() as i32 + i32::from(slot_load);
    code.extend([next_offset, addu(T2, T0, T4)]);
    if cop1 {
        // Each odd doubleword transfer uses the entire even register.
        code.extend([
            i_type(0x35, T2, 3, 8),
            0x44291800, // ldc1 f3 / dmfc1 t1, f3
            addiu(T1, T1, 1),
            0x44A92800,
            i_type(0x3D, T2, 5, 8), // dmtc1 t1, f5 / sdc1 f5
            i_type(0x35, T2, 7, 8),
            0x442D3800,
        ]); // ldc1 f7 / dmfc1 t5, f7
    } else {
        code.extend([
            i_type(load, T2, T1, count_offset),
            addiu(T1, T1, 1),
            i_type(store_count, T2, T1, count_offset),
            i_type(load, T2, T5, count_offset),
        ]);
    }
    code.push(addu(T6, T6, T5));
    if unrolled {
        // Four dependent word visits and the loop control fit in 31 words.
        assert!(width == 4 && !cop1 && !slot_load);
        let body = code[visit as usize..].to_vec();
        for _ in 0..3 {
            code.extend(&body);
        }
    }
    code.push(addiu(T3, T3, if unrolled { -4 } else { -1 }));
    code.extend([
        bne(T3, 0, visit - code.len() as i32 - 1),
        if slot_load { next_offset } else { NOP },
    ]);
    code.extend([sw(T6, 0, T7), sw(T5, 4, T7)]);
    code.extend(branch_back(&code, outer));
    code.extend([NOP; 16]);
    code
}

pub(super) fn mapped() -> Vec<u32> {
    // One global, cached, dirty entry: 16 KiB pages map virtual 0..32 KiB
    // onto physical 0..32 KiB. The payload loads at physical 0x400.
    let mut setup = vec![
        mtc0(0, 0),
        mtc0(0, 10), // Index 0; EntryHi VPN2 0, ASID 0
        ori(T1, 0, 0x6000),
        mtc0(T1, 5), // PageMask: 16 KiB
        ori(T1, 0, 0x1F),
        mtc0(T1, 2), // EntryLo0: PFN 0, C=3, D, V, G
        ori(T1, 0, 0x11F),
        mtc0(T1, 3), // EntryLo1: PFN 4
        TLBWI,
        bgezal(0, 1),
        NOP, // ra = the next word
        lui(T2, 0x1FFF),
        ori(T2, T2, 0xFFFF),
        and(31, 31, T2), // its KUSEG alias
        addiu(31, 31, 24),
        jr(31),
        NOP,
    ]; // continue there
    // The work area at virtual 0x6000 is in the mapped odd page.
    setup.extend([lui(T2, 0), ori(T2, T2, 0x6000)]);
    compute_at(&setup)
}

pub(super) fn tone(prefix: Vec<u32>) -> Vec<u32> {
    let mut code = prefix;
    code.extend(program_vi(None));
    code.push(lui(T0, 0xA450));
    for (off, value) in [(0x10, 1520), (0x14, 15), (0x08, 1)] {
        code.extend(store(T0, off, value));
    }
    let loop_start = code.len() as i32;
    code.extend([lw(T1, 0x0C, T0), bltz(T1, -2), NOP]); // wait while the AI FIFO is full
    code.extend(store(T0, 0x00, 0x2000)); // AI_DRAM_ADDR: the samples below
    code.extend(store(T0, 0x04, 4096)); // AI_LEN queues 1,024 stereo frames
    code.extend(branch_back(&code, loop_start));
    let samples_word = (0x2000 - 0x400) / 4; // IPL3 loads the payload at RDRAM 0x400
    assert!((code.len() as i32) <= samples_word);
    code.resize(samples_word as usize, NOP);
    for n in 0..1024 {
        let v: i32 = if (n / 32) % 2 == 0 { 8000 } else { -8000 };
        code.push((((v & 0xffff) << 16) | ((v / 2) & 0xffff)) as u32);
    }
    code
}
