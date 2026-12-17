#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Build the throughput benchmark cartridges.

Each image is the repository's libdragon compatibility IPL3 fixture
(Unlicense) followed by a small original guest:

- calls.z64: repeats one direct call and captures the link in its slot.
- two-calls.z64: calls the same earlier leaf twice with different arguments.
- likely.z64: counts the live slots of an alternating branch-likely.
- leaves.z64: adds a short integer body before each return.
- compute.z64: a register and cached-RAM loop that touches no device.
- product.z64: a cached feedback loop using both halves of a word product.
- weighted.z64: follows packed node links, summing weights and addresses.
- palette.z64: expands cached byte indices through a word palette into uncached halfwords.
- posted.z64: emits seven uncached words per record through a four-entry store buffer.
- dma-rows.z64: queues a strided DMEM round trip during conflicting CPU fills.
- dma-idle.z64: the same transfers while the CPU waits for an SP interrupt.
- clock.z64: measures consecutive Count samples and masks the live Status word.
- enable.z64: counts enabled iterations before and after toggling Status.IE.
- deadline.z64: records the age of a cached timestamp while polling an idle SP.
- filter.z64: sums and counts interior values in rows of sixteen.
- checked.z64: accumulates signed bytes with overflow-checking arithmetic.
- odds.z64 and odds-sparse.z64: sum complementary subsets of the first 16,384 odd numbers.
- shared-tail.z64 and shared-tail-sparse.z64: count complementary subsets in a second loop.
- compare.z64: counts exact single-precision comparisons through FCSR.
- bc1.z64: counts the same comparisons through live BC1TL slots.
- dot.z64: accumulates pairs of single-precision products through the data cache.
- ties.z64 and ties-zero.z64: accumulate a rounding tie under two FCSR modes.
- scale.z64: moves integers through scaled floating-point conversions.
- folded.z64: sums a recurrence stored in an unconditional branch slot.
- replacement.z64: alternates two instructions before a stable loop.
- replacement-alias.z64: moves to a competing block at the same table index.
- overlay.z64 and overlay-same.z64: copy the next slot by PI DMA before invalidation.
- indirect.z64 and indirect-same.z64: vary destinations behind one JALR.
- phases.z64: fills four bins from many sites, then repeatedly sums them.
- lanes.z64: checks 768 forward branches per row and counts their slots.
- mixchain.z64: chains 640 word products per row through LO.
- masked-dot.z64: selects products by row bits and sums the low words.
- ring.z64: follows a ring of cached nodes, updating their visit counts.
- ring-unrolled.z64: visits the same sequence of nodes four at a time.
- ring-next.z64: loads the next offset in the branch slot for immediate use.
- ring8.z64 and ring16.z64: use halfword offsets and narrow visit counts.
- ring64.z64: follows word offsets and stores doubleword visit counts.
- ring-cop1.z64: moves those counts through paired floating-point registers.
- streams.z64: fills bytes, transforms words and copies bytes across warm lines.
- mapped.z64: the compute loop, fetching and accessing data at KUSEG
  addresses through one cached TLB entry, as games such as GoldenEye do.
- tone.z64: keeps the AI fed with a square wave by polling AI_STATUS.
- idle.z64: enables VI and COP0 timer interrupts and idles in `b .`;
  the handler counts both kinds at 0x300000 (timer) and 0x300004 (VI).
- rsp.z64: the tone guest with the RSP running an endless loop of scalar,
  DMEM and vector instructions, so it runs through every CPU stall.
- rsp-compute.z64: the same RSP work alongside the cached compute loop.
- rsp-products.z64: four 16.16 products per lane with integer and fractional output.
- rsp-vector-entry.z64: the same products with a vector word at the loop target.
- rsp-sums.z64: signed sums with carry, saturation and raw accumulator slices.
- rsp-select.z64: signed comparisons, flag ties and merge after comparison.
- rsp-clip.z64: read both halves of clipping conditions between VCH and VCL.
- rsp-logic.z64: bitwise logic, accumulator slices and a single-lane move.
- rsp-fractional.z64: signed fractional rounding, accumulation and saturation.
- rsp-transfers.z64: cross the end of DMEM and update selected bytes of a vector.
- rsp-quad.z64: vary LQV alignment, clip the load and wrap SQV in a branch slot.
- rsp-bytes.z64: combine LRV with scalar moves at odd and wrapping byte elements.
- rsp-packed.z64: rotate LPV and LUV across a load window and the end of DMEM.
- rsp-status.z64: polls SP_STATUS for BREAK and restarts a counted RSP task.
- rsp-signal.z64: the RSP polls SP_STATUS until the CPU changes signals.
- rsp-call.z64: waits for BREAK through a function returning SP_STATUS.
- rsp-call-live.z64: also counts every call in the loop branch slot.
- rsp-flag.z64: the same RSP work while the CPU waits for a cached flag
  set by each VI interrupt. Counts observed wakes at 0x300008.

All program the VI (libdragon vi_ntsc_p, 640-wide 16-bit) before
their main loop, so `pinch64 cartridge run --fields N` counts fields.

Usage: roms.py OUT_DIR
"""
import pathlib
import sys

REPO = pathlib.Path(__file__).resolve().parents[2]
IPL3 = REPO / "crates/pinch64-core/tests/fixtures/libdragon-ipl3-compat.z64"

T0, T1, T2, T3, T4, T5, T6, T7, K0, K1 = 8, 9, 10, 11, 12, 13, 14, 15, 26, 27
NOP, ERET = 0, 0x42000018


def i_type(op, rs, rt, imm):
    return op << 26 | rs << 21 | rt << 16 | (imm & 0xFFFF)


def r_type(rs, rt, rd, shamt, funct):
    return rs << 21 | rt << 16 | rd << 11 | shamt << 6 | funct


def lui(rt, imm): return i_type(0x0F, 0, rt, imm)
def ori(rt, rs, imm): return i_type(0x0D, rs, rt, imm)
def andi(rt, rs, imm): return i_type(0x0C, rs, rt, imm)
def addiu(rt, rs, imm): return i_type(0x09, rs, rt, imm)
def lbu(rt, off, rs): return i_type(0x24, rs, rt, off)
def sb(rt, off, rs): return i_type(0x28, rs, rt, off)
def bne(rs, rt, off): return i_type(0x05, rs, rt, off)
def lw(rt, off, rs): return i_type(0x23, rs, rt, off)
def sw(rt, off, rs): return i_type(0x2B, rs, rt, off)
def beq(rs, rt, off): return i_type(0x04, rs, rt, off)
def bltz(rs, off): return i_type(0x01, rs, 0, off)
def addu(rd, rs, rt): return r_type(rs, rt, rd, 0, 0x21)
def xor(rd, rs, rt): return r_type(rs, rt, rd, 0, 0x26)
def sll(rd, rt, sa): return r_type(0, rt, rd, sa, 0x00)
def mfc0(rt, rd): return 0x40000000 | rt << 16 | rd << 11
def bgezal(rs, off): return i_type(0x01, rs, 0x11, off)
def and_(rd, rs, rt): return r_type(rs, rt, rd, 0, 0x24)
def jr(rs): return r_type(rs, 0, 0, 0, 0x08)
TLBWI = 0x42000002
def mtc0(rt, rd): return 0x40800000 | rt << 16 | rd << 11


def store(base, off, value):
    """Store a 32-bit constant through T1."""
    return [lui(T1, value >> 16), ori(T1, T1, value & 0xFFFF), sw(T1, off, base)]


def branch_back(code, target):
    """The words `b target; nop`, to place at the end of `code`."""
    return [beq(0, 0, target - (len(code) + 1)), NOP]


VI_NTSC = [(0x04, 0x100000), (0x08, 640), (0x14, 0x03E52239), (0x18, 0x20D),
           (0x1C, 0xC15), (0x20, 0x0C150C15), (0x24, 0x006C02EC), (0x28, 0x002501FF),
           (0x2C, 0x000E0204), (0x30, 0x400), (0x34, 0x400), (0x00, 0x3302)]


def program_vi(interrupt_line=None):
    registers = list(VI_NTSC)
    if interrupt_line is not None:
        registers.insert(2, (0x0C, interrupt_line))  # VI_INTR
    code = [lui(T0, 0xA440)]
    for off, value in registers:
        code += store(T0, off, value)
    return code


def calls(body=()):
    code = program_vi() + [lui(T7, 0xA030), lui(T2, 16), addiu(T3, 0, 0), addiu(T4, 0, 0)]
    loop = len(code)
    code += [addiu(T2, T2, -1), addiu(T3, T3, 1), addu(T4, T4, T3), xor(T5, T4, T2)]
    # IPL3 loads the payload at 0x80000400. The callee follows the
    # call pair, loop branch pair, two result stores and final idle pair.
    callee = len(code) + 8
    code += [0x0C000000 | (0x100 + callee), addu(T6, 31, 0)]
    code += [bne(T2, 0, loop - len(code) - 1), NOP, sw(T3, 0, T7), sw(T6, 4, T7),
             beq(0, 0, -1), NOP]
    assert len(code) == callee
    return code + [*body, jr(31), NOP] + [0] * 16


def two_calls():
    # Two short callers share a backward target. Each slot captures
    # its own link and each return slot counts one visit.
    code = program_vi() + [lui(T7, 0xA030), lui(T0, 16), ori(T0, T0, 7)]
    code += [addiu(reg, 0, 0) for reg in (T1, T2, T3, T4)]
    code += [beq(0, 0, 5), NOP]
    call = 0x0C000000 | (0x100 + len(code))
    code += [addu(T3, T3, T1), addu(T4, T4, T6), jr(31), addiu(T2, T2, 1)]
    loop = len(code)
    # Pass i and i - 1, then restore i in the loop branch slot.
    code += [addiu(T0, T0, -1), addiu(T1, T1, 1), call, addu(T6, 31, 0),
             addiu(T1, T1, -1), call, addu(T6, 31, 0)]
    code += [bne(T0, 0, loop - len(code) - 1), addiu(T1, T1, 1)]
    code += [sw(T1, 0, T7), sw(T2, 4, T7), sw(T3, 8, T7), sw(T4, 12, T7), sw(T6, 16, T7)]
    return code + [beq(0, 0, -1), NOP] + [0] * 16


def likely():
    code = program_vi() + [lui(T7, 0xA030), lui(T2, 16), addiu(T3, 0, 0), addiu(T4, 0, 0)]
    loop = len(code)
    code += [addiu(T2, T2, -1), addiu(T3, T3, 1), addu(T5, T3, T2), andi(T6, T2, 1)]
    # BEQL rejoins at PC+8 on both paths. Only even iterations count the slot.
    code += [i_type(0x14, T6, 0, 1), addiu(T4, T4, 1)]
    code += [bne(T2, 0, loop - len(code) - 1), NOP, sw(T3, 0, T7), sw(T4, 4, T7),
             beq(0, 0, -1), NOP]
    return code + [0] * 16


def leaves():
    return calls([addu(T4, T4, T5), xor(T5, T4, T2), sll(T5, T5, 1), addu(T4, T4, T5)])


def compute(work_area=(lui(T2, 0x8020),)):
    code = program_vi() + [*work_area, addiu(T3, 0, 0)]
    loop = len(code)
    code += [lw(T4, 0, T2), addu(T4, T4, T3), sll(T5, T4, 1), xor(T6, T5, T4),
             sw(T6, 4, T2), lw(T7, 4, T2), addu(T7, T7, T3), sw(T7, 0, T2),
             addiu(T3, T3, 1)]
    code += branch_back(code, loop)
    return code + [0] * 16


def product():
    # Each iteration mixes both halves into the next input. Use the last
    # word in the line, with a dependent load immediately after the slot.
    code = program_vi() + [lui(T2, 0x8020), lui(T3, 0x9E37), ori(T3, T3, 0x79B9)]
    code += store(T2, 12, 0x12345678)
    loop = len(code)
    code += [lw(T4, 12, T2), r_type(T4, T3, 0, 0, 0x19),  # multu
             r_type(0, 0, T5, 0, 0x10), r_type(0, 0, T6, 0, 0x12),  # mfhi, mflo
             xor(T7, T5, T6), addiu(T7, T7, 17)]
    code += [beq(0, 0, loop - (len(code) + 1)), sw(T7, 12, T2)]
    return code + [0] * 16


def weighted():
    # Each node packs a four-bit weight and the next address divided by
    # sixteen. MULTU reconstructs the address in LO and the weight in HI.
    code = program_vi() + [lui(T0, 0x8020), lui(T7, 0xA030)]
    code += [lui(T1, 0x0802), addu(T2, T0, 0), addiu(T3, 0, 64),
             addiu(T4, 0, 0), lui(T5, 0x1000)]
    code += [addiu(T4, T4, 23), andi(T4, T4, 63), addu(T6, T4, T1),
             sw(T6, 0, T2), addu(T1, T1, T5), addiu(T3, T3, -1),
             bne(T3, 0, -7), addiu(T2, T2, 16)]

    outer = len(code)
    code += [addiu(T1, 0, 16), addu(T2, T0, 0), addiu(T3, 0, 16384),
             addiu(T5, 0, 0), addiu(T6, 0, 0)]
    code += [lw(T4, 0, T2), r_type(T4, T1, 0, 0, 0x19),  # multu
             r_type(0, 0, T2, 0, 0x12), r_type(0, 0, T4, 0, 0x10),  # mflo, mfhi
             addu(T5, T5, T4), addiu(T3, T3, -1),
             bne(T3, 0, -7), addu(T6, T6, T2)]
    code += [sw(T5, 0, T7), sw(T6, 4, T7)]
    code += branch_back(code, outer)
    return code + [0] * 16


def palette():
    # Dirty indices and palette stay in distinct D-cache lines. Each group
    # of four bytes selects entries 3, 1, 0, 2 in big-endian order.
    code = program_vi() + [lui(T0, 0x8020), addiu(T2, T0, 0x800)]
    for i, color in enumerate([0xA11A, 0xB22B, 0xC33C, 0xD44D]):
        code += store(T2, i * 4, 0xFFFF0000 | color)
    code += [lui(T1, 0x0301), ori(T1, T1, 2), addu(T3, T0, 0), addiu(T4, T0, 1024)]
    code += [addiu(T3, T3, 4), bne(T3, T4, -2), sw(T1, -4, T3)]
    outer = len(code)
    code += [addu(T3, T0, 0), lui(T5, 0xA030)]
    code += [lbu(T6, 0, T3), addiu(T5, T5, 2), sll(T6, T6, 2), addu(T6, T2, T6),
             lw(T6, 0, T6), addiu(T3, T3, 1), bne(T3, T4, -7),
             i_type(0x29, T5, T6, -2)]  # SH in the slot, including the final pixel
    code += branch_back(code, outer)
    return code + [0] * 16


def posted():
    # Each record contains a countdown, a running XOR and a sum. Write
    # the leading count last. This is not a fill of one invariant value.
    code = program_vi() + [lui(T0, 0xA020), lui(T7, 0xA030)]
    outer = len(code)
    code += [addu(T2, T0, 0), addiu(T3, 0, 8192), addu(T6, 0, 0),
             lui(T4, 0x0203), ori(T4, T4, 0x0405)]
    loop = len(code)
    code += [addu(T6, T6, T3), xor(T4, T4, T3),
             sw(T3, 4, T2), sw(T4, 8, T2), sw(T6, 12, T2),
             sw(T3, 16, T2), sw(T4, 20, T2), sw(T6, 24, T2), sw(T3, 0, T2)]
    code += [addiu(T3, T3, -1), bne(T3, 0, loop - len(code) - 2), addiu(T2, T2, 28)]
    code += [sw(T6, 0, T7), sw(T4, 4, T7)]
    code += branch_back(code, outer)
    return code + [0] * 16


def dma_rows(*, idle=False):
    # While DMA wraps through DMEM 0, sum 64..1 and wait for DMA_BUSY to clear.
    task = [addiu(T0, 0, 64), addiu(T1, 0, 0),
            addu(T1, T1, T0), addiu(T0, T0, -1), bne(T0, 0, -3), NOP,
            mfc0(T2, 6), bne(T2, 0, -2), NOP,
            sw(T1, 0x800, 0), 0x0000000D]  # break
    code = program_vi() + load_rsp(task)
    src, dst, port, pc, dmem, read, write = range(8, 15)
    start, run, cache, value, left, sentinel, output = range(15, 22)
    if idle:
        # The SP interrupt handler publishes SP_STATUS to a cached flag
        # before acknowledging the interrupt. Only SP is unmasked.
        handler = [lw(K1, 16, port), andi(K1, K1, 0x7F), sw(K1, 0, cache),
                   ori(K1, 0, 8), sw(K1, 16, port), ERET]
        code += [lui(K0, 0xA000)]
        for i, word in enumerate(handler):
            code += store(K0, 0x180 + 4 * i, word)
        code += [lui(K0, 0xA430)] + store(K0, 12, 2)
        code += [ori(K1, 0, 0x401), mtc0(K1, 12)]  # IE and IM2
    # Number the source words. Mark the gaps so a packed copy cannot pass.
    code += [lui(src, 0xA020), lui(dst, 0xA030), lui(value, 0x1234),
             lui(sentinel, 0x7654), ori(sentinel, sentinel, 0x3210), addiu(left, 0, 256),
             sw(value, 0, src), sw(sentinel, 0, dst), addiu(value, value, 1),
             addiu(src, src, 4), addiu(dst, dst, 4), addiu(left, left, -1),
             bne(left, 0, -7), NOP]
    # 16 rows of 32 bytes. Skip 16 bytes on input and 32 on output.
    code += [lui(src, 0x0020), lui(dst, 0x0030), lui(port, 0xA404),
             lui(pc, 0xA408), lui(dmem, 0xA400), lui(cache, 0x8020),
             lui(output, 0xA030), ori(start, 0, 0xF80), ori(run, 0, 5),
             lui(read, 0x0100), ori(read, read, 0xF01F),
             lui(write, 0x0200), ori(write, write, 0xF01F)]
    if idle:
        code += [ori(run, run, 0x100), lui(cache, 0x8031), sw(0, 0, cache)]
    # Queue the write before leaving this I-cache line. Clear halt and broke.
    while len(code) % 8:
        code.append(NOP)
    loop = len(code)
    code += [sw(start, 0, port), sw(src, 4, port), sw(read, 8, port),
             sw(start, 0, port), sw(dst, 4, port), sw(write, 12, port),
             sw(0, 0, pc), sw(run, 16, port)]
    if idle:
        # The slot samples the flag for the next branch. Copy the wake
        # value out before clearing it for the following interrupt.
        code += [lw(value, 0, cache), beq(value, 0, -1), lw(value, 0, cache),
                 sw(value, 0x404, output), sw(0, 0, cache)]
    else:
        # Alternate conflicting D-cache fills. Wait for HALT with DMA idle
        # and nothing queued.
        code += [lw(value, 0, cache), lw(value, 8192, cache)] * 3
        code += [lw(value, 16, port), andi(value, value, 13), addiu(value, value, -1),
                 bne(value, 0, -4), NOP]
    code += [lw(value, 0x800, dmem), sw(value, 0x400, output)]
    return code + branch_back(code, loop) + [NOP] * 16


def clock():
    # Set IM0 with interrupts disabled. Align the eight hot words to a
    # single I-cache line. Each immediate consumer incurs one interlock.
    code = program_vi() + [ori(T1, 0, 0x100), mtc0(T1, 12), lui(T7, 0xA030)]
    code += [NOP] * ((-len(code) - 1) % 8)
    outer = len(code)
    code += [addiu(T4, 0, 16384)]
    code += [mfc0(T0, 9), addu(T0, T0, 0), mfc0(T1, 12), andi(T1, T1, 0x100),
             r_type(T0, T2, T3, 0, 0x23),  # SUBU: current Count minus previous
             addiu(T4, T4, -1), bne(T4, 0, -7), addu(T2, T0, 0)]
    code += [sw(T3, 0, T7), sw(T1, 4, T7)]
    code += branch_back(code, outer)
    return code + [0] * 16


def enable():
    # Mask all sources and toggle IE an odd number of times. Accumulate
    # the actual Status reads on each side of the write independently.
    code = program_vi() + [lui(T7, 0xA030)]
    code += [NOP] * ((-len(code) - 4) % 8)
    outer = len(code)
    code += [mtc0(0, 12), addiu(T3, 0, 0), addiu(T5, 0, 0), addiu(T4, 0, 16383)]
    code += [mfc0(T0, 12), i_type(0x0E, T0, T1, 1),  # XORI
             mtc0(T1, 12), mfc0(T2, 12), addu(T3, T3, T2),
             addiu(T4, T4, -1), bne(T4, 0, -7), addu(T5, T5, T0)]
    code += [sw(T5, 0, T7), sw(T3, 4, T7)]
    code += branch_back(code, outer)
    return code + [0] * 16


def deadline():
    # Read four idle SP ports until a Count deadline. Keep the last
    # successful sample and a separate result in one dirty cache line.
    status, pc, word, mix, stamp, result = range(16, 22)
    code = program_vi() + [lui(T7, 0xA030), lui(T2, 0x8020), sw(0, 0, T2),
                           lui(T4, 0xA400), lui(T5, 0xA404), lui(T6, 0xA408)]
    code += store(T5, 16, 2) + store(T6, 0, 4)  # halt and set SP_PC
    code += store(T4, 0, 0x56) + store(T4, 0x1000, 0x4B)
    outer = len(code)
    code += [mfc0(T1, 9), NOP, addiu(T1, T1, 0x7000)]
    loop = len(code)
    code += [addiu(T0, 0, 3), lw(status, 16, T5), andi(status, status, 1),
             lw(pc, 0, T6), lw(word, 0, T4), xor(mix, word, pc),
             lw(word, 0x1000, T4), xor(mix, mix, word),
             mfc0(T3, 9), r_type(T1, T3, T3, 0, 0x23),  # SUBU
             i_type(6, T3, 0, 5), addiu(T3, 0, 0)]  # BLEZ to expiry
    helper = len(code) + 11
    code += [0x0C000000 | (0x100 + helper), NOP, beq(T0, 0, -15), NOP]
    assert len(code) == loop + 16
    # The last sample is 141 CPU clocks old here (70 or 71 Count).
    code += [mfc0(T3, 9), lw(stamp, 0, T2), r_type(T3, stamp, T3, 0, 0x23),
             sw(T3, 0, T7), sw(result, 4, T7)]
    code += branch_back(code, outer)
    # The result word must read the same on both sides of the timestamp SW.
    assert len(code) == helper
    code += [addu(T0, T0, status), xor(T0, T0, mix), sll(T0, T0, 2), sw(T0, 4, T2),
             mfc0(stamp, 9), lw(result, 4, T2), sw(stamp, 0, T2),
             lw(T0, 4, T2), xor(T0, T0, result), jr(31), addiu(stamp, 0, 0)]
    return code + [0] * 16


def streams():
    # Two disjoint cached buffers. Count down from 255 to zero, flip
    # the low half of every word, then copy the result back bytewise.
    code = program_vi() + [lui(T7, 0xA030)]
    outer = len(code)
    code += [lui(T2, 0x8020), addiu(T3, 0, 256)]
    code += [addiu(T3, T3, -1), addiu(T2, T2, 1), bne(T3, 0, -3), sb(T3, -1, T2)]

    code += [lui(T2, 0x8020), addiu(T5, T2, 0x400), addiu(T3, 0, 64)]
    code += [lw(T4, 0, T2), addiu(T3, T3, -1), addiu(T5, T5, 4),
             i_type(0x0E, T4, T4, 0xFFFF),  # xori
             sw(T4, -4, T5), bne(T3, 0, -6), addiu(T2, T2, 4)]

    code += [lui(T2, 0x8020), addiu(T5, T2, 0x400), addiu(T3, 0, 256)]
    code += [lbu(T4, 0, T5), addiu(T2, T2, 1), addiu(T3, T3, -1),
             addiu(T5, T5, 1), bne(T3, 0, -5), sb(T4, -1, T2)]

    # Publish the first and last result words through an uncached alias.
    code += [lw(T3, -256, T2), lw(T4, -4, T2), sw(T3, 0, T7), sw(T4, 4, T7)]
    code += branch_back(code, outer)
    return code + [0] * 16


def filtered_sum():
    # Number the values 1..16384 in rows of 16. Skip both endpoints
    # of every row. Count first, then undo that count on either exit.
    code = program_vi() + [lui(T7, 0xA030), addiu(T2, 0, 16384), addiu(T1, 0, 15)]
    outer = len(code)
    code += [addiu(T3, 0, 0), addiu(T5, 0, 0), addiu(T6, 0, 0)]
    code += [andi(T4, T3, 15), beq(T4, 0, 6), addiu(T5, T5, 1),
             beq(T4, T1, 5), addiu(T3, T3, 1),
             addu(T6, T6, T3), bne(T3, T2, -7), NOP,
             addiu(T3, T3, 1), bne(T3, T2, -10), addiu(T5, T5, -1)]
    code += [sw(T5, 0, T7), sw(T6, 4, T7)]
    code += branch_back(code, outer)
    return code + [0] * 16


def odd_sum(sparse=False):
    # Test the same six-word prefix with frequent and rare fallthroughs.
    # Its slot counts all inputs. Only the fallthrough updates the sum.
    skip = bne if sparse else beq
    code = program_vi() + [lui(T7, 0xA030)]
    outer = len(code)
    code += [addiu(T2, 0, 16384), addiu(T3, 0, 0), addiu(T4, 0, 0), addiu(T5, 0, 0)]
    code += [addiu(T2, T2, -1), andi(T0, T2, 15), addu(T1, T2, T2), addiu(T1, T1, 1),
             skip(T0, 0, 3), addiu(T3, T3, 1),
             addu(T4, T4, T1), addiu(T5, T5, 1), bne(T2, 0, -9), NOP]
    code += [sw(T3, 0, T7), sw(T5, 4, T7), sw(T4, 8, T7)]
    code += branch_back(code, outer)
    return code + [0] * 16


def shared_tail(sparse=False):
    # Start at the tail with T0 zero. Its BNE falls through on all
    # 8,192 passes of the first loop. The second loop uses the same
    # three words to sum the countdown and count completed iterations.
    code = program_vi() + [lui(T7, 0xA030), addiu(T0, 0, 0), addiu(T2, 0, 0),
                           addiu(T4, 0, 0), addiu(T5, 0, 8192), beq(0, 0, 5), NOP]
    head = len(code)
    skip = bne if sparse else beq
    code += [andi(T3, T0, 15), skip(T3, 0, 2), addiu(T0, T0, -1), addiu(T1, T1, 1)]
    code += [addu(T2, T2, T0), bne(T0, 0, -6), addiu(T4, T4, 1)]
    # Only the first loop tests its own counter. After that, publish
    # each batch of 65,536 inputs and restart at the second loop.
    code += [beq(T5, 0, 6), NOP, addiu(T5, T5, -1), bne(T5, 0, -7), NOP,
             beq(0, 0, 4), NOP, sw(T1, 0, T7), sw(T2, 4, T7), sw(T4, 8, T7)]
    code += [lui(T0, 1), addiu(T1, 0, 0), addiu(T2, 0, 0),
             beq(0, 0, head - len(code) - 4), addiu(T4, 0, 0)]
    return code + [0] * 16


def compare(branch=False):
    # Convert each integer from 8192 down to 1 exactly, then test <= 4096.
    code = program_vi() + [lui(T1, 0x2400), mtc0(T1, 12),  # CU1 and FR
                           lui(T1, 0x4580), 0x44892000,  # mtc1 t1, f4
                           lui(T7, 0xA030)]
    outer = len(code)
    code += [addiu(T0, 0, 8192), addiu(T2, 0, 0)]
    read_condition = [0x4449F800, r_type(0, T1, T1, 23, 2), andi(T1, T1, 1)]  # CFC1, bit 23
    code += [0x44880000, 0x468000A0, 0x4604103E]  # mtc1, cvt.s.w, c.le.s f2, f4
    if branch:
        # Both successors are PC+8. Only a true comparison increments the count.
        code += [NOP, 0x45030001, addiu(T2, T2, 1),  # bc1tl +1 and its slot
                 addiu(T0, T0, -1), bne(T0, 0, -8), NOP]
        code += read_condition
    else:
        code += read_condition + [addu(T2, T2, T1), addiu(T0, T0, -1), bne(T0, 0, -9), NOP]
    code += [sw(T2, 0, T7), sw(T1, 4, T7)]
    code += branch_back(code, outer)
    return code + [0] * 16


def checked():
    # Revisit four signed bytes. Bias each by 129, then accumulate
    # their running word sum into a doubleword, less one per sample.
    code = program_vi() + [lui(T4, 0x8020), lui(T7, 0xA030),
                           lui(T0, 0x8001), ori(T0, T0, 0x7FFF), sw(T0, 0, T4)]
    outer = len(code)
    code += [addiu(T1, 0, 0), addiu(T3, 0, 16384), addiu(T5, 0, 0), addiu(T6, 0, 0)]
    code += [andi(T2, T1, 3), addu(T2, T2, T4),
             i_type(0x20, T2, T0, 0), i_type(0x08, T0, T0, 129),  # lb, addi
             r_type(T5, T0, T5, 0, 0x20),  # add t5, t5, t0
             r_type(T6, T5, T6, 0, 0x2C),  # dadd t6, t6, t5
             i_type(0x08, T1, T1, 1), bne(T1, T3, -8),
             i_type(0x18, T6, T6, -1)]  # daddi in the slot
    code += [i_type(0x3F, T7, T6, 0)]  # sd t6, 0(t7)
    code += branch_back(code, outer)
    return code + [0] * 16


def dot():
    # Accumulate 8,192 pairs of exact single-precision products. The first
    # factor alternates between 1.5 and 2, so the multiply latency changes.
    code = program_vi() + [lui(T1, 0x2400), mtc0(T1, 12),  # CU1 and FR
                           lui(T2, 0x8020), lui(T7, 0xA030)]
    code += store(T2, 0, 0x3FC00000) + store(T2, 4, 0x40000000)
    code += store(T2, 8, 0x40200000)  # 2.5
    outer = len(code)
    code += [addu(T4, T2, 0), addiu(T3, 0, 16384), sw(0, 12, T2),
             i_type(0x31, T2, 6, 12)]  # lwc1 f6, 12(t2)
    code += [i_type(0x31, T4, 2, 0), i_type(0x31, T2, 4, 8),
             0x46041202, 0x46083180,  # mul.s f8, f2, f4 / add.s f6, f6, f8
             i_type(0x39, T2, 6, 12), i_type(0x31, T2, 6, 12),  # store and reload the sum
             addiu(T3, T3, -1), bne(T3, 0, -8), i_type(0x0E, T4, T4, 4)]  # xori
    code += [i_type(0x39, T7, 6, 0), i_type(0x39, T7, 8, 4)]  # sum, last product
    code += branch_back(code, outer)
    return code + [0] * 16


def ties(toward_zero=False):
    # (1 + 2^-23) * 1.5 lands exactly halfway between adjacent singles.
    # Record the multiply's FCSR before accumulating its excess over 1.5.
    code = program_vi() + [lui(T1, 0x2400), mtc0(T1, 12),  # CU1 and FR
                           addiu(T1, 0, int(toward_zero)), 0x44C9F800,  # ctc1 t1, FCSR
                           lui(T1, 0x3F80), ori(T1, T1, 1), 0x44891000,  # mtc1 t1, f2
                           lui(T1, 0x3FC0), 0x44892000,  # mtc1 t1, f4
                           lui(T7, 0xA030)]
    outer = len(code)
    code += [addiu(T0, 0, 16384), 0x44803000]  # mtc1 zero, f6
    code += [0x46041202, 0x4449F800,  # mul.s f8, f2, f4 / cfc1 t1, FCSR
             0x46044281, 0x460A3180,  # sub.s f10, f8, f4 / add.s f6, f6, f10
             addiu(T0, T0, -1), bne(T0, 0, -6), NOP]
    code += [i_type(0x39, T7, 6, 0), i_type(0x39, T7, 8, 4), sw(T1, 8, T7)]
    code += branch_back(code, outer)
    return code + [0] * 16


def scale():
    # Sum floor(1.5 * i), i = 1..8192. Both the inputs and products
    # are exact binary32 values. The odd products end in one half.
    code = program_vi() + [lui(T1, 0x2400), mtc0(T1, 12),  # CU1 and FR
                           lui(T1, 0x3FC0), 0x44892000,  # mtc1 t1, f4
                           lui(T7, 0xA030)]
    outer = len(code)
    code += [addiu(T0, 0, 1), addiu(T2, 0, 0), addiu(T3, 0, 8192)]
    code += [0x44880000, 0x468000A0,  # mtc1 t0, f0 / cvt.s.w f2, f0
             0x46041082, 0x4600118D,  # mul.s f2, f2, f4 / trunc.w.s f6, f2
             0x44093000, addu(T2, T2, T1),  # mfc1 t1, f6 / add into the sum
             addiu(T3, T3, -1), bne(T3, 0, -8), addiu(T0, T0, 1)]
    code += [sw(T2, 0, T7), sw(T1, 4, T7)]  # sum, last integer
    code += branch_back(code, outer)
    return code + [0] * 16


def folded():
    # The unconditional branch commits the next term in its slot. The
    # skipped path poisons the sum so a wrong successor stays visible.
    code = program_vi() + [lui(T2, 0x8020), lui(T7, 0xA030)]
    outer = len(code)
    code += [sw(0, 0, T2), addiu(T4, 0, 8192), addiu(T5, 0, 0)]
    code += [lw(T0, 0, T2), addiu(T0, T0, 1), addu(T5, T5, T0),
             addiu(T4, T4, -1), beq(0, 0, 3), sw(T0, 0, T2),
             addiu(T5, 0, -1), NOP,
             bne(T4, 0, -9), NOP]
    code += [lw(T0, 0, T2), sw(T0, 0, T7), sw(T5, 4, T7)]
    code += branch_back(code, outer)
    return code + [0] * 16


def append_slot_loop(code, pc, step, data, total, count):
    # A separate branch returns to the entry. Keep the changing slot
    # in a CPU block with its own instruction checks.
    entry = (pc - 0x400) // 4
    assert len(code) <= entry - 2
    code += [NOP] * (entry - 2 - len(code)) + [beq(0, 0, 1), NOP]
    code += [lw(T0, 0, data), addiu(T0, T0, 1), andi(T1, T0, 12), addu(T2, data, T1),
             sw(T0, 0, T2), lw(T3, 4, data), xor(T4, T0, T3), addiu(count, count, -1),
             bne(count, 0, -11), addiu(total, total, step), jr(31), NOP]


def replacement(*, alias=False):
    # Change only the last instruction of a hot block. The second guest
    # moves to a PC with the same folded word index as the first block.
    hot, steady = 0x1000, 0x9004 if alias else 0x9044
    phases = 256 if alias else 258
    uncached, cached, left, patch, errors, total, count, done = range(16, 24)
    data = 2

    def call(target, visits):
        return [0x0C000000 | (target >> 2), addiu(count, 0, visits)]

    slot = hot + 9 * 4
    other = addiu(total, total, 2)
    code = program_vi() + [lui(T7, 0xA030), lui(data, 0x8020)]
    code += [sw(0, off, data) for off in range(0, 16, 4)]
    code += [lui(uncached, 0xA000), lui(cached, 0x8000), addiu(left, 0, phases),
             lui(patch, other >> 16), ori(patch, patch, other),
             addiu(errors, 0, 0), addiu(total, 0, 0), addiu(done, 0, 0)]
    cycle = len(code)
    code += call(hot, 8192)
    code += [sw(patch, slot, uncached), addu(T6, total, 0)]
    code += call(hot, 1)
    # The old increment and the newly written immediate must sum to three.
    code += [r_type(total, T6, T6, 0, 0x23), andi(T5, patch, 0xFFFF), addu(T6, T6, T5),
             i_type(0x0E, T6, T6, 3), r_type(errors, T6, errors, 0, 0x25),
             i_type(0x2F, cached, 0x10, slot),  # hit invalidate I
             i_type(0x0E, patch, patch, 3), addiu(left, left, -1)]
    code += [bne(left, 0, cycle - len(code) - 1), addiu(done, done, 1)]
    code += call(hot, 1)
    code += [lw(T6, slot, uncached), sw(total, 0, T7), sw(errors, 4, T7),
             sw(done, 8, T7), sw(T6, 12, T7)]
    # Leave room to start an interval on a field boundary before the new PC.
    code += [mfc0(T6, 9), lui(T5, 0x30), mfc0(T4, 9),
             r_type(T4, T6, T4, 0, 0x23), r_type(T4, T5, T4, 0, 0x2B), bne(T4, 0, -4), NOP]
    code += [addiu(total, 0, 0)]
    start = len(code)
    code += call(steady, 16384) + [sw(total, 16, T7)]
    code += branch_back(code, start)
    for pc, step in [(hot, 1), (steady, 4)]:
        append_slot_loop(code, pc, step, data, total, count)
    return code + [NOP] * ((0x9100 - 0x400) // 4 - len(code))


def overlay(*, same=False):
    # The branch ends one page. Its slot and the following JR form a
    # single aligned PI transfer at the start of the next page.
    slot, source = 0x2000, 0x800
    hot = slot - 9 * 4
    uncached, cached, pi, dest, cart, total, count, status = range(16, 24)
    data = 2
    visits = 0x60123

    def call(n):
        return [lui(count, n >> 16), 0x0C000000 | (hot >> 2), ori(count, count, n)]

    def replace(address):
        # The IPL3 loads ROM offset 0x1000 at physical 0x400. Read
        # directly from the original cartridge even on the return to A.
        offset = 0x1000 + address - 0x400
        return [ori(T0, 0, 2), sw(T0, 16, pi),  # acknowledge earlier completion
                sw(dest, 0, pi), ori(T0, cart, offset), sw(T0, 4, pi),
                ori(T0, 0, 7), sw(T0, 12, pi),  # eight bytes
                lw(status, 16, pi), andi(status, status, 8), beq(status, 0, -3), NOP,
                ori(T0, 0, 2), sw(T0, 16, pi), lw(T0, slot, uncached)]

    code = program_vi() + [lui(T7, 0xA030), lui(data, 0x8020),
                           lui(uncached, 0xA000), lui(cached, 0x8000),
                           lui(pi, 0xA460), ori(dest, 0, slot), lui(cart, 0x1000),
                           addiu(total, 0, 0)]
    code += [sw(0, off, data) for off in range(0, 16, 4)]
    for off, value in [(20, 64), (24, 18), (28, 7), (32, 3)]:  # PI domain 1
        code += [ori(T0, 0, value), sw(T0, off, pi)]
    code += call(visits) + [sw(total, 0, T7)]
    for address, off in [(source, 4), (slot, 16)]:
        code += replace(address) + [sw(T0, off, T7)]
        code += call(1) + [sw(total, off + 4, T7)]  # still the old slot
        code += [i_type(0x2F, cached, 0x10, slot)]  # Hit Invalidate I
        code += call(visits) + [sw(total, off + 8, T7)]
    code += [beq(0, 0, -1), NOP]
    start = (source - 0x400) // 4
    assert len(code) <= start
    code += [NOP] * (start - len(code)) + [addiu(total, total, 1 if same else 2), jr(31)]
    append_slot_loop(code, hot, 1, data, total, count)
    return code + [NOP] * 16


def indirect(*, same=False):
    # All calls issue the same JALR. Keep code and the visit counts
    # identical in the control, changing only the destination table.
    output, left, target, stage, visits, weight, cell, data = range(8, 16)
    value, total, slots, calls, returns, entry = range(16, 22)
    table = 0x800
    code = program_vi() + [lui(data, 0x8020), lui(output, 0xA030), lui(entry, 0x8000)]
    code += [addiu(reg, 0, 0) for reg in (stage, total, slots, calls, returns)]
    code += [sw(0, off, data) for off in range(0, 16, 4)]
    code += [ori(entry, entry, table), addiu(left, 0, 4)]
    again = len(code)
    code += [lw(target, 0, entry), lw(visits, 4, entry), addiu(entry, entry, 8),
             addiu(stage, stage, 1), r_type(target, 0, 31, 0, 9), addiu(calls, calls, 1),
             sw(total, 0, output), addiu(left, left, -1)]
    code += [bne(left, 0, again - len(code) - 1), addiu(output, output, 4)]
    code += [sw(slots, 0, output), sw(calls, 4, output), sw(returns, 8, output)]
    for off in range(0, 16, 4):
        code += [lw(value, off, data), sw(value, off + 12, output)]
    code += [beq(0, 0, -1), NOP]
    start = (table - 0x400) // 4
    assert len(code) <= start
    code += [NOP] * (start - len(code))
    a, b, c = 0x1FD0, 0x2FD0, 0x3FD0
    for address, size in [(a, 20), (b, 19), (a, 18), (c, 18)]:
        code += [0x80000000 | (a if same else address), 1 << size]
    for address, delta in [(a, 5), (b, 9), (c, -13)]:
        start = (address - 0x400) // 4
        assert len(code) <= start
        code += [NOP] * (start - len(code))
        # The loop's backedge and its slot are on different pages.
        code += [addiu(weight, 0, delta), NOP, beq(0, 0, 1), NOP,
                 andi(cell, visits, 12), addu(cell, cell, data), lw(value, 0, cell),
                 addu(value, value, weight), sw(value, 0, cell), addu(total, total, weight),
                 addiu(visits, visits, -1), bne(visits, 0, -8), addu(slots, slots, stage),
                 jr(31), addu(returns, returns, stage)]
    return code + [NOP] * 16


def phases():
    # Each loop adds its own weight to all four bins.
    code = program_vi() + [lui(T7, 0xA030), lui(T2, 0x8020), addiu(T3, 0, 0)]
    code += [sw(0, off, T2) for off in range(0, 16, 4)]
    for weight in range(1, 265):
        code += [addiu(T0, 0, 8192),
                 andi(T4, T0, 12), addu(T4, T4, T2), lw(T5, 0, T4),
                 addiu(T5, T5, weight), sw(T5, 0, T4), addiu(T0, T0, -1),
                 bne(T0, 0, -7), addiu(T3, T3, 1)]
    code += [sw(T3, 0, T7)]
    # Switch to a stable working set. Sum one term short of a power
    # of two to keep the low bits of the bin total after wrapping.
    outer = len(code)
    code += [lui(T0, 4), addiu(T0, T0, -1), addiu(T6, 0, 0)]
    code += [andi(T4, T0, 12), addu(T4, T4, T2), lw(T5, 0, T4),
             addu(T6, T6, T5), addiu(T0, T0, -1), bne(T0, 0, -6), NOP]
    code += [sw(T6, 4, T7)]
    code += branch_back(code, outer)
    return code + [0] * 16


def lanes():
    # Count every delay slot. For each set bit add a position-dependent weight.
    code = program_vi() + [lui(T7, 0xA030), ori(T0, 0, 8192), ori(T1, 0, 0), ori(T2, 0, 0)]
    top = len(code)
    code += [addiu(T0, T0, -1)]
    for i in range(768):
        code += [andi(T3, T0, 1 << (i % 13)), beq(T3, 0, 2),
                 addiu(T1, T1, 1), addiu(T2, T2, i + 1)]
    code += [bne(T0, 0, top - len(code) - 1), NOP, sw(T1, 0, T7), sw(T2, 4, T7)]
    return code + [beq(0, 0, -1), NOP] + [0] * 16


def mixchain():
    # Each MULTU supplies the next MFLO. Keep the low half for the next product.
    code = program_vi() + [lui(T7, 0xA030), ori(T0, 0, 8192), ori(T1, 0, 0),
                          ori(T2, 0, 3), ori(T3, 0, 257)]
    top = len(code)
    code += [addiu(T0, T0, -1)]
    for i in range(640):
        code += [r_type(T2, T3, 0, 0, 0x19), r_type(0, 0, T2, 0, 0x12),
                 addiu(T2, T2, i + 1), addiu(T1, T1, 1)]
    code += [bne(T0, 0, top - len(code) - 1), NOP, sw(T1, 0, T7), sw(T2, 4, T7)]
    return code + [beq(0, 0, -1), NOP] + [0] * 16


def masked_dot():
    # Fill a row with odd weights. Count even the products the mask discards.
    code = program_vi() + [lui(T7, 0xA030), lui(T6, 0x8020), ori(T0, 0, 320),
                          ori(T4, 0, 1), addu(T5, T6, 0)]
    code += [sw(T4, 0, T5), addiu(T0, T0, -1), addiu(T4, T4, 2),
             bne(T0, 0, -4), addiu(T5, T5, 4)]
    code += [ori(T0, 0, 8192), ori(T1, 0, 0), ori(T3, 0, 0)]
    top = len(code)
    code += [addiu(T0, T0, -1)]
    for i in range(320):
        code += [lw(T4, 4 * i, T6), andi(T5, T0, 1 << (i % 13)),
                 r_type(T4, T0, 0, 0, 0x19), r_type(0, 0, T2, 0, 0x12),
                 beq(T5, 0, 2), addiu(T3, T3, 1), addu(T1, T1, T2)]
    code += [bne(T0, 0, top - len(code) - 1), NOP, sw(T3, 0, T7), sw(T1, 4, T7)]
    return code + [beq(0, 0, -1), NOP] + [0] * 16


def ring(width=4, *, cop1=False, slot_load=False, unrolled=False):
    # 64 nodes spaced one cache line apart. Node i points to
    # 17(i+1) mod 64. Every four links advance 36 nodes modulo 64.
    code = program_vi() + [lui(T0, 0x8020), lui(T7, 0xA030)]
    if cop1:
        assert width == 8
        code += [lui(T1, 0x2000), mtc0(T1, 12)]  # CU1, paired registers
    outer = len(code)
    # The count occupies the second word or the second doubleword.
    clear = i_type(0x3F, T2, 0, 8) if width == 8 else sw(0, 4, T2)
    code += [addu(T2, T0, 0), addiu(T3, 0, 64), addiu(T4, 0, 0)]
    code += [addiu(T4, T4, 17 * 16), andi(T4, T4, 1023),
             sw(T4, 0, T2), clear,
             addiu(T3, T3, -1), bne(T3, 0, -6), addiu(T2, T2, 16)]

    code += [addu(T2, T0, 0), addiu(T3, 0, 16384), addiu(T6, 0, 0)]
    # Use the next node immediately. Reload its incremented count before
    # adding it to the total, so a write must be visible on the next hit.
    # Offsets fit in 16 bits. Narrow accesses use the low bytes of
    # each big-endian word, leaving the initial node layout unchanged.
    next_offset = lw(T4, 0, T2) if width >= 4 else i_type(0x25, T2, T4, 2)
    load, store_count = {1: (0x24, 0x28), 2: (0x25, 0x29), 4: (0x23, 0x2B),
                         8: (0x37, 0x3F)}[width]
    count_offset = 8 if width == 8 else 8 - width
    # With a slot load, use the initial LW only to prime the first
    # address. Each later pass consumes the preceding slot's result.
    visit = len(code) + int(slot_load)
    code += [next_offset, addu(T2, T0, T4)]
    if cop1:
        # Each odd doubleword transfer uses the entire even register.
        code += [i_type(0x35, T2, 3, 8), 0x44291800,  # ldc1 f3 / dmfc1 t1, f3
                 addiu(T1, T1, 1),
                 0x44A92800, i_type(0x3D, T2, 5, 8),  # dmtc1 t1, f5 / sdc1 f5
                 i_type(0x35, T2, 7, 8), 0x442D3800]  # ldc1 f7 / dmfc1 t5, f7
    else:
        code += [i_type(load, T2, T1, count_offset), addiu(T1, T1, 1),
                 i_type(store_count, T2, T1, count_offset), i_type(load, T2, T5, count_offset)]
    code += [addu(T6, T6, T5)]
    if unrolled:
        # Four dependent word visits and the loop control fit in 31 words.
        assert width == 4 and not cop1 and not slot_load
        code += code[visit:] * 3
    code += [addiu(T3, T3, -4 if unrolled else -1)]
    code += [bne(T3, 0, visit - len(code) - 1), next_offset if slot_load else NOP]
    code += [sw(T6, 0, T7), sw(T5, 4, T7)]
    code += branch_back(code, outer)
    return code + [0] * 16


def mapped():
    # One global, cached, dirty entry: 16 KiB pages map virtual 0..32 KiB
    # onto physical 0..32 KiB. The payload loads at physical 0x400.
    setup = [mtc0(0, 0), mtc0(0, 10),  # Index 0; EntryHi VPN2 0, ASID 0
             ori(T1, 0, 0x6000), mtc0(T1, 5),  # PageMask: 16 KiB
             ori(T1, 0, 0x1F), mtc0(T1, 2),  # EntryLo0: PFN 0, C=3, D, V, G
             ori(T1, 0, 0x11F), mtc0(T1, 3),  # EntryLo1: PFN 4
             TLBWI,
             bgezal(0, 1), NOP,  # ra = the next word
             lui(T2, 0x1FFF), ori(T2, T2, 0xFFFF), and_(31, 31, T2),  # its KUSEG alias
             addiu(31, 31, 24), jr(31), NOP]  # continue there
    # The work area at virtual 0x6000 is in the mapped odd page.
    return compute(work_area=(*setup, lui(T2, 0), ori(T2, T2, 0x6000)))


def tone(prefix=()):
    code = [*prefix] + program_vi() + [lui(T0, 0xA450)]
    for off, value in [(0x10, 1520), (0x14, 15), (0x08, 1)]:  # DACRATE, BITRATE, CONTROL
        code += store(T0, off, value)
    loop = len(code)
    code += [lw(T1, 0x0C, T0), bltz(T1, -2), NOP]  # wait while the AI FIFO is full
    code += store(T0, 0x00, 0x2000)  # AI_DRAM_ADDR: the samples below
    code += store(T0, 0x04, 4096)  # AI_LEN queues 1,024 stereo frames
    code += branch_back(code, loop)
    samples_word = (0x2000 - 0x400) // 4  # IPL3 loads the payload at RDRAM 0x400
    assert len(code) <= samples_word, "the code would overlap the samples"
    payload = code + [0] * (samples_word - len(code))
    for n in range(1024):
        v = 8000 if (n // 32) % 2 == 0 else -8000
        payload.append(((v & 0xFFFF) << 16) | ((v // 2) & 0xFFFF))
    return payload


# Never halts: scalar, DMEM and vector work at IMEM 0, as microcode runs.
RSP_LOOP = [
    addiu(T0, T0, 1), sw(T0, 0, 0), lw(T1, 4, 0),
    0x4A020850,  # vadd $v1, $v1, $v2
    0x4A0418D0,  # vadd $v3, $v3, $v4
    addu(T2, T1, T0), xor(T3, T2, T0),
    0x08000000,  # j 0
    NOP,
]


def load_rsp(words):
    code = [lui(T0, 0xA400)]  # SP DMEM; IMEM is at 0x1000
    for i, word in enumerate(words):
        code += store(T0, 0x1000 + 4 * i, word)
    return code


def start_rsp():
    code = load_rsp(RSP_LOOP)
    code += [lui(T0, 0xA408), sw(0, 0, T0)]  # SP_PC = 0
    code += [lui(T0, 0xA404)] + store(T0, 0x10, 0x5)  # SP_STATUS: clear halt and broke
    return code


def rsp():
    return tone(prefix=start_rsp())


def rsp_compute():
    return start_rsp() + compute()


def cpu_sum(offset):
    # Sum 1 through 4096 during the task and publish a CPU result beside
    # the RSP output so a combined run can exercise both compilers.
    return [
        addiu(T6, 0, 0), addiu(T7, 0, 4096),
        addu(T6, T6, T7), addiu(T7, T7, -1), bne(T7, 0, -3), NOP,
        sw(T6, offset, T4),
    ]


def rsp_signal():
    # SIG0 holds the RSP in the loop. The BNE tests the old r9 before
    # its slot samples SP_STATUS for the next AND.
    task = [
        ori(T0, 0, 0x80), mfc0(T1, 4), sw(T1, 0, 0),
        and_(T1, T1, T0), bne(T1, 0, -2), mfc0(T1, 4),
        sw(T1, 4, 0), 0x0000000D,  # BREAK
    ]
    prime = store(T3, 0x10, 0x0C00)  # set SIG0, clear SIG1
    code = program_vi() + load_rsp(task) + [lui(T3, 0xA404)] + prime
    # After the sum, clear SIG0 and set SIG1 without stopping the RSP.
    work = cpu_sum(12) + store(T3, 0x10, 0x1200)
    output = [lw(T6, 0, T0), sw(T6, 0, T4), lw(T7, 4, T0),
              sw(T7, 4, T4), sw(T1, 8, T4)]
    return repeat_rsp(code, output + prime, work=work)


def rsp_status():
    # Count to 1,024 in DMEM with vector work between the stores.
    task = [
        addiu(T0, 0, 1024), addiu(T1, 0, 0),
        addiu(T1, T1, 1), sw(T1, 0, 0),
        0x4A020850, 0x4A0418D0,  # vadd, vadd
        addiu(T0, T0, -1), bne(T0, 0, -6), NOP,
        0x0000000D,  # break
    ]
    # Publish the DMEM count and SP_STATUS.
    return repeat_rsp(program_vi() + load_rsp(task), [lw(T7, 0, T0), sw(T7, 0, T4), sw(T1, 4, T4)])


def rsp_call(*, live=False):
    # The task publishes 4,096 in DMEM before BREAK.
    task = [addiu(T0, 0, 4096), addiu(T1, 0, 0), addiu(T1, T1, 1),
            addiu(T0, T0, -1), bne(T0, 0, -3), sw(T1, 0, 0), 0x0000000D]
    code = program_vi() + load_rsp(task)
    code += [addiu(T7, 0, 0), beq(0, 0, 4), NOP]  # skip the helper
    call = 0x0C000000 | (0x100 + len(code))
    code += [lw(T1, 0x10, 5), jr(31), NOP]
    # Test HALT after returning. Only the live variant changes a register
    # on each trip around the backedge.
    poll = [addiu(4, 0, 1), call, addu(5, T3, 0), and_(T6, T1, 4),
            beq(T6, 0, -5), addu(T7, T7, 4) if live else NOP]
    return repeat_rsp(code, [lw(T6, 0, T0), sw(T6, 0, T4), sw(T1, 4, T4), sw(T7, 8, T4)], poll)


def rsp_sums():
    # Low VCO bits select lanes 0, 2, 3, 5 and 7. Set every high bit.
    task = [0xC8012004, 0xC8022005,  # LQV v1, v2 from DMEM 64 and 80
            addiu(T0, 0, 4096), ori(T1, 0, 0xFFAD)]
    loop = len(task)
    task += [
        addiu(T0, T0, -1),
        0x48C90000,  # CTC2 t1, VCO
        0x4A0208D0,  # VADD v3, v1, v2
        0x4B40011D,  # VSAR v4, ACC_LO
        0x484A0000,  # CFC2 t2, VCO
        0x48C90000,  # CTC2 t1, VCO
    ]
    task += [
        bne(T0, 0, loop - len(task) - 1),
        0x4A020951,  # VSUB v5, v1, v2 in the slot
        0x4B40019D,  # VSAR v6, ACC_LO
        0x484B0000,  # CFC2 t3, VCO
        0xE8032000, 0xE8042001, 0xE8052002, 0xE8062003,  # SQV at DMEM 0..63
        sw(T2, 96, 0), sw(T3, 100, 0),
        0x0000000D,  # BREAK
    ]
    code = program_vi() + load_rsp(task)
    for i, pair in enumerate([0x7FFF8000, 0x80007FFF, 0x80000000, 0xFFFF1234,
                              0x00000001, 0xFFFF8000, 0xFFFF7FFF, 0x80004321]):
        code += store(T0, 64 + 4 * i, pair)
    output = []
    for i, offset in enumerate([96, 100, *range(0, 64, 4)]):
        output += [lw(T7, offset, T0), sw(T7, 4 * i, T4)]
    return repeat_rsp(code, output)


def rsp_select():
    # The first four lanes tie with neither, low, high and both VCO bits.
    task = [0xC8012006, 0xC8022007,  # LQV v1, v2 from DMEM 96 and 112
            addiu(T0, 0, 4096), ori(T1, 0, 0xFCFA)]
    loop = len(task)
    task += [
        addiu(T0, T0, -1),
        0x48C90000,  # CTC2 t1, VCO
        0x4A0208E0,  # VLT v3, v1, v2
        0x4BC20927,  # VMRG v4, v1, v2[6]
        0x484A0800,  # CFC2 t2, VCC
        0x48C90000,  # CTC2 t1, VCO
        0x4A020961,  # VEQ v5, v1, v2
        0x484B0800,  # CFC2 t3, VCC
        0x4A0209A2,  # VNE v6, v1, v2 with cleared VCO
        0x484C0800,  # CFC2 t4, VCC
        0x48C90000,  # CTC2 t1, VCO
    ]
    task += [
        bne(T0, 0, loop - len(task) - 1),
        0x4A0209E3,  # VGE v7, v1, v2 in the slot
        0x484D0800,  # CFC2 t5, VCC
        sw(T2, 0, 0), sw(T3, 4, 0), sw(T4, 8, 0), sw(T5, 12, 0),
        0xE8032001, 0xE8042002, 0xE8052003, 0xE8062004, 0xE8072005,  # SQV v3..v7
        0x0000000D,  # BREAK
    ]
    code = program_vi() + load_rsp(task)
    for i, pair in enumerate([0x00050005, 0x00050005, 0x80007FFF, 0xFFFF0000,
                              0x00050005, 0x00050005, 0x7FFF8000, 0x0000FFFF]):
        code += store(T0, 96 + 4 * i, pair)
    output = []
    for offset in range(0, 96, 4):
        output += [lw(T7, offset, T0), sw(T7, offset, T4)]
    return repeat_rsp(code, output, work=cpu_sum(96))


def rsp_clip():
    # Same mixed-sign operands as the RSP reference restore case.
    task = [
        0xC8012006, 0xC8022007,  # LQV v1, v2 from DMEM 96 and 112
        0xC8032008, 0xC8042009,  # LQV v3, v4 from DMEM 128 and 144
        addiu(T0, 0, 4096),
    ]
    loop = len(task)
    task += [
        addiu(T0, T0, -1),
        0x4A020965,  # VCH v5, v1, v2
        0x48490000, 0x484A0800, 0x484BF880,  # CFC2 VCO, VCC, VCE alias 31
        0x4A0419A4,  # VCL v6, v3, v4 still sees the VCH flags
        0x484C0800, 0x484D1000, 0x484E0000,  # CFC2 VCC, VCE, VCO
    ]
    task += [
        bne(T0, 0, loop - len(task) - 1),
        0x4A0209E6,  # VCR v7, v1, v2 in the slot
        0x4B40021D,  # VSAR v8, ACC_LO
        0x484FE880,  # CFC2 VCC alias 29
        0xE8052000, 0xE8062001, 0xE8072002, 0xE8082003,  # SQV v5..v8
    ]
    for i, register in enumerate([T1, T2, T3, T4, T5, T6, T7]):
        task.append(sw(register, 64 + 4 * i, 0))
    task.append(0x0000000D)  # BREAK
    code = program_vi() + load_rsp(task)
    for i, pair in enumerate([
        0x00000001, 0x7FFF8000, 0xFFFF4000, 0x8000FFFE,
        0xFFFFFFFF, 0x80007FFF, 0x00027FFF, 0xFFFFFFFE,
        0xFFFF0001, 0x0001FFFF, 0x0000FFFF, 0xFFFF0001,
        0x0001FFFF, 0x00010002, 0x00000001, 0x0000FFFD,
    ]):
        code += store(T0, 96 + 4 * i, pair)
    output = []
    for offset in range(88, -1, -4):
        output += [lw(T7, offset, T0), sw(T7, offset, T4)]
    return repeat_rsp(code, output, work=cpu_sum(92))


def rsp_logic():
    # Lane 6 and the second operand match the vector logic reference case.
    task = [0xC801200A, 0xC802200B,  # LQV v1, v2 from DMEM 160 and 176
            addiu(T0, 0, 4096)]
    loop = len(task)
    task += [
        addiu(T0, T0, -1),
        0x4A0208C7,  # VMUDH v3, v1, v2
        0x4B0000DD, 0x4B20011D,  # VSAR v3, ACC_HI and v4, ACC_MD
        0x4B820968, 0x4B8209A9,  # VAND and VNAND v5, v6 with v2[4]
        0x4B8209EA, 0x4B820A2B,  # VOR and VNOR v7, v8
        0x4B820A6C, 0x4B820AAD,  # VXOR and VNXOR v9, v10
        0x4B4002DD,  # VSAR v11, ACC_LO saves the original VNXOR result
        0x4A42EAB3,  # VMOV v10[5], v2[4] with selector 2 and lane field 29
    ]
    task += [
        bne(T0, 0, loop - len(task) - 1),
        0x4B40031D,  # VSAR v12, ACC_LO in the slot
    ]
    for i in range(10):
        task.append(0xE8002000 | (3 + i) << 16 | i)  # SQV v3..v12
    task.append(0x0000000D)  # BREAK
    code = program_vi() + load_rsp(task)
    for i, pair in enumerate([0x8000FFFF, 0xF00F00FF, 0x5555CCCC, 0xCC331234,
                              0x00010102, 0x02030304, 0x04050506, 0x06070708]):
        code += store(T0, 160 + 4 * i, pair)
    output = []
    for offset in range(0, 160, 4):
        output += [lw(T7, offset, T0), sw(T7, offset, T4)]
    return repeat_rsp(code, output, work=cpu_sum(160))


def rsp_fractional():
    # Same signed halfwords as vector_products_restore_all_accumulator_slices.
    task = [
        0xC8012005, 0xC8022006,  # LQV v1, v2 from DMEM 80 and 96
        addiu(T0, 0, 4096),
        addiu(T0, T0, -1),
        0x4A0208C0,  # VMULF v3, v1, v2
        bne(T0, 0, -3),
        0x4A020908,  # VMACF v4, v1, v2 in the slot
        0x4B00015D, 0x4B20019D, 0x4B4001DD,  # VSAR v5..v7, HI, MD, LO
        0xE8032000, 0xE8042001, 0xE8052002, 0xE8062003, 0xE8072004,  # SQV
        0x0000000D,  # BREAK
    ]
    code = program_vi() + load_rsp(task)
    for i, pair in enumerate([0x80008000, 0x00010001, 0x00017FFF, 0xE0004000,
                              0x80007FFF, 0x4000C000, 0xBFFF7FFF, 0xFFFF4000]):
        code += store(T0, 80 + 4 * i, pair)
    output = []
    for offset in range(0, 80, 4):
        output += [lw(T7, offset, T0), sw(T7, offset, T4)]
    return repeat_rsp(code, output)


def rsp_transfers():
    # v1 sees a new count each trip. The first LDV crosses the DMEM end.
    # Offsets below count transfers, not bytes.
    def transfer(op, kind, element, offset, base=0):
        return op << 26 | base << 21 | 1 << 16 | kind << 11 | element << 7 | (offset & 127)

    task = [addiu(T0, 0, 0), addiu(T1, 0, 4096), addiu(T2, 0, 4)]
    loop = len(task)
    task += [
        addiu(T0, T0, 1), sw(T0, 0, 0),
        transfer(0x32, 3, 0, -1, T2),  # LDV from 4092
        transfer(0x32, 3, 8, 0),       # LDV from 0
        transfer(0x32, 2, 13, 0),      # LLV clips to three bytes
        transfer(0x32, 1, 1, 1),       # LSV from 2
        transfer(0x32, 0, 9, 4),       # LBV from 4
        transfer(0x3A, 3, 12, 2),      # SDV to 16, wrapping the source
        transfer(0x3A, 2, 4, 6),       # SLV to 24
        transfer(0x3A, 1, 15, 14),     # SSV to 28, wrapping the source
        transfer(0x3A, 0, 6, 30),      # SBV to 30
    ]
    task += [
        bne(T0, T1, loop - len(task) - 1),
        transfer(0x3A, 0, 9, 31),      # SBV to 31 in the slot
        0x0000000D,                     # BREAK
    ]
    code = program_vi() + load_rsp(task)
    code += store(T0, 4092, 0x11223344) + store(T0, 4, 0x55667788)
    output = []
    for offset in range(0, 16, 4):
        output += [lw(T7, 16 + offset, T0), sw(T7, offset, T4)]
    return repeat_rsp(code, output, work=cpu_sum(16))


def rsp_quad():
    # LQV and SQV scale their displacements by sixteen, even when unaligned.
    def quad(op, element, offset, base=0):
        return op << 26 | base << 21 | 1 << 16 | 4 << 11 | element << 7 | (offset & 127)

    task = [addiu(T0, 0, 0), addiu(T1, 0, 4096), addiu(T2, 0, 5)]
    loop = len(task)
    task += [
        addiu(T0, T0, 1), sw(T0, -16, 0),
        addiu(T3, T0, -3),           # cycle through all DMEM alignments
        quad(0x32, 0, -1),           # load bytes 4080..4095
        quad(0x32, 14, 0, T2),       # two bytes fit at the end of v1
        quad(0x32, 4, 0, T3),        # on the last trip, three bytes to the DMEM end
        quad(0x3A, 0, 1),            # full row at 16
    ]
    task += [
        bne(T0, T1, loop - len(task) - 1),
        quad(0x3A, 13, 2, T2),       # slot writes bytes 37..47, wrapping its source
        0x0000000D,                   # BREAK
    ]
    code = program_vi() + load_rsp(task)
    for address, value in [
        (4084, 0x11223344), (4088, 0x55667788), (4092, 0x99AABBCC),
        (4, 0xD0D1D2D3), (32, 0x80818283), (36, 0x84858687),
    ]:
        code += store(T0, address, value)
    output = []
    for offset in range(0, 32, 4):
        output += [lw(T7, 16 + offset, T0), sw(T7, offset, T4)]
    return repeat_rsp(code, output, work=cpu_sum(32))


def rsp_bytes():
    task = [
        0xC8012002, 0xC8022002,  # LQV v1 and v2 from DMEM 32
        addiu(T0, 0, -4096), ori(T2, 0, 0x81A5), ori(T4, 0, 0x7E12),
    ]
    loop = len(task)
    task += [
        andi(T1, T0, 7), addiu(T1, T1, 17), addiu(T0, T0, 1),
        0xC9212800,  # LRV v1, 0(r9) loads one through eight bytes
        0x480B0B80,  # MFC2 r11, v1[7] straddles the final merge
        0x488B1180,  # MTC2 r11, v2[3] consumes the load
        0x488C1000,  # MTC2 r12, v2[0]
        0x488A1780,  # MTC2 r10, v2[15] writes a single byte
        0x480D1780,  # MFC2 r13, v2[15] wraps to byte zero
        0x480E1000,  # MFC2 r14, v2[0]
    ]
    task += [
        bne(T0, 0, loop - len(task) - 1),
        0x480F0F00,  # MFC2 r15, v1[14] in the slot
        0xE8012004, 0xE8022005,  # SQV v1 and v2 into DMEM 64..95
        sw(T3, 96, 0), sw(T5, 100, 0), sw(T6, 104, 0), sw(T7, 108, 0),
        0x0000000D,  # BREAK
    ]
    code = program_vi() + load_rsp(task)
    for address, value in [
        (16, 0x10111213), (20, 0x14151617),
        (32, 0xA0A1A2A3), (36, 0xA4A5A6A7), (40, 0xA8A9AAAB), (44, 0xACADAEAF),
    ]:
        code += store(T0, address, value)
    output = []
    for offset in range(44, -1, -4):
        output += [lw(T7, 64 + offset, T0), sw(T7, offset, T4)]
    return repeat_rsp(code, output, work=cpu_sum(48))


def rsp_packed():
    task = [addiu(T0, 0, 4096)]
    loop = len(task)
    task += [
        addiu(T0, T0, -1),
        addiu(T1, T0, 0x1B),
        addiu(T2, T0, 3),
        addiu(T3, T0, -3),
        0xC9633000,  # LPV v3, 0(r11), starting at 0xffd on the last trip
        0xC9043804,  # LUV v4, 32(r8)
        0x4A04196C,  # VXOR v5, v3, v4
        0xC9213301,  # LPV v1[6], 8(r9)
    ]
    task += [
        bne(T0, 0, loop - len(task) - 1),
        0xC94238FF,  # LUV v2[1], -8(r10) in the slot
        0xE8012004,  # SQV v1..v5 into DMEM 64..143
        0xE8022005, 0xE8032006, 0xE8042007, 0xE8052008,
        0x0000000D,  # BREAK
    ]
    code = program_vi() + load_rsp(task)
    for address, value in [
        (32, 0x10203040), (36, 0x50607080), (40, 0x90A0B0C0), (44, 0xD0E0F0FF),
        (4088, 0x55667788), (4092, 0x99AABBCC), (0, 0x11223344), (4, 0x55667788),
    ]:
        code += store(T0, address, value)
    output = []
    for offset in range(0, 80, 4):
        output += [lw(T7, 64 + offset, T0), sw(T7, offset, T4)]
    return repeat_rsp(code, output, work=cpu_sum(80))


def rsp_products(*, vector_entry=False):
    # V1/V2 and V3/V4 hold the low/high halves of two sets of 16.16 numbers.
    task = [0xC8002000 | v << 16 | (v + 3) for v in range(1, 5)]  # LQV from DMEM 64..127
    task += [addiu(T0, 0, 4096)]
    loop = len(task)
    for i in range(4):
        # Broadcast B[i] to all lanes. Seed with VMUDL, then add the rest.
        def product(fn, vs, vt):
            return 0x4A000000 | (8 + i) << 21 | vt << 16 | vs << 11 | 5 << 6 | fn

        task += [
            product(0x0C if i else 0x04, 1, 3),  # VMADL or VMUDL
            product(0x0D, 2, 3),  # VMADM
            product(0x0E, 1, 4),  # VMADN
            product(0x0F, 2, 4),  # VMADH
        ]
    # Move only the independent loop counter past the products in the second image.
    task.insert(len(task) if vector_entry else loop, addiu(T0, T0, -1))
    task += [
        bne(T0, 0, loop - len(task) - 1), NOP,
        0x4B40019D,  # VSAW v6, ACC_LO
        0xE8052000, 0xE8062001,  # SQV v5 and v6 at DMEM 0 and 16
        0x0000000D,  # BREAK
    ]
    code = program_vi() + load_rsp(task)
    a = [1.5, -2.25, 3.125, -4.5, 256.75, -128.25, 8192, -8192.25]
    b = [-1.25, 0.5, 3.5, 1.75, 0, 0, 0, 0]
    offset = 64
    for vector in (a, b):
        for shift in (0, 16):
            lanes = [(int(x * 65536) >> shift) & 0xFFFF for x in vector]
            for hi, lo in zip(lanes[::2], lanes[1::2]):
                code += store(T0, offset, hi << 16 | lo)
                offset += 4
    output = []
    for offset in range(0, 32, 4):
        output += [lw(T7, offset, T0), sw(T7, offset, T4)]
    return repeat_rsp(code, output)


def repeat_rsp(code, output, poll=None, *, work=()):
    if poll is None:
        poll = [lw(T1, 0x10, T3), andi(T6, T1, 1), beq(T6, 0, -3), NOP]
    code += [lui(T2, 0xA408), lui(T3, 0xA404), lui(T4, 0xA030), ori(T5, 0, 5)]
    loop = len(code)
    code += [sw(0, 0, T2), sw(T5, 0x10, T3)]  # reset PC, clear HALT and BROKE
    code.extend(work)
    code += poll + output
    return code + branch_back(code, loop) + [0] * 16


def idle(*, signal_vi=False):
    handler = [
        mfc0(K1, 13), andi(K1, K1, 0x8000), beq(K1, 0, 11), NOP,  # Cause.IP7 (timer)?
        mfc0(K1, 11), lui(K0, 0), ori(K0, K0, 0x4000), addu(K1, K1, K0), mtc0(K1, 11),
        lui(K0, 0xA030), lw(K1, 0, K0), addiu(K1, K1, 1), sw(K1, 0, K0),  # timer count
        ERET,
        lui(K0, 0xA440), sw(0, 0x10, K0),  # writing VI_CURRENT acknowledges the VI
        lui(K0, 0xA030), lw(K1, 4, K0), addiu(K1, K1, 1), sw(K1, 4, K0),  # VI count
        ERET,
    ]
    assert handler[14] == lui(K0, 0xA440)  # the beq at 2 reaches the VI case
    code = program_vi(interrupt_line=2)
    if signal_vi:
        code += [lui(T2, 0x8020), sw(0, 0, T2), lui(T3, 0xA030), addiu(T4, 0, 0)]
        handler.insert(-1, sw(K1, 0, T2))  # publish the VI count before ERET
    code += [lui(T0, 0xA000)]
    for i, word in enumerate(handler):
        code += store(T0, 0x180 + 4 * i, word)
    code += [lui(T0, 0xA430)] + store(T0, 0x0C, 0x0080)  # MI_MASK: set VI
    code += [mfc0(T1, 9), addiu(T1, T1, 0x4000), mtc0(T1, 11)]  # Compare = Count + 0x4000
    code += [lui(T1, 0), ori(T1, T1, 0x8401), mtc0(T1, 12)]  # Status: IE, IM2, IM7
    if signal_vi:
        loop = len(code)
        code += [
            lw(T1, 0, T2),
            i_type(0x14, T1, 0, -1), lw(T1, 0, T2),  # beql t1, zero, . / lw
            addiu(T4, T4, 1), sw(T4, 8, T3), sw(0, 0, T2),
        ]
        code += branch_back(code, loop)
    else:
        code += [beq(0, 0, -1), NOP]
    return code + [0] * 16


def rsp_flag():
    return start_rsp() + idle(signal_vi=True)


def image(payload):
    ipl3 = IPL3.read_bytes()
    assert len(ipl3) == 4096
    rom = bytearray(ipl3)
    rom[0x10:0x14] = (4 * len(payload)).to_bytes(4, "big")  # bytes IPL3 loads
    rom += b"".join(word.to_bytes(4, "big") for word in payload)
    rom += bytes(-len(rom) % 0x1000)
    return bytes(rom)


def main():
    if len(sys.argv) != 2:
        sys.exit(__doc__)
    out = pathlib.Path(sys.argv[1])
    out.mkdir(parents=True, exist_ok=True)
    for name, build in [("compute", compute), ("product", product),
                        ("weighted", weighted), ("palette", palette), ("posted", posted),
                        ("dma-rows", dma_rows),
                        ("dma-idle", lambda: dma_rows(idle=True)),
                        ("clock", clock), ("deadline", deadline),
                        ("enable", enable),
                        ("streams", streams),
                        ("compare", compare), ("bc1", lambda: compare(branch=True)),
                        ("filter", filtered_sum), ("checked", checked),
                        ("odds", odd_sum), ("odds-sparse", lambda: odd_sum(sparse=True)),
                        ("shared-tail", shared_tail),
                        ("shared-tail-sparse", lambda: shared_tail(sparse=True)),
                        ("dot", dot), ("scale", scale),
                        ("ties", ties), ("ties-zero", lambda: ties(toward_zero=True)),
                        ("folded", folded), ("phases", phases), ("ring", ring),
                        ("lanes", lanes), ("mixchain", mixchain), ("masked-dot", masked_dot),
                        ("replacement", replacement),
                        ("replacement-alias", lambda: replacement(alias=True)),
                        ("overlay", overlay), ("overlay-same", lambda: overlay(same=True)),
                        ("indirect", indirect), ("indirect-same", lambda: indirect(same=True)),
                        ("ring-unrolled", lambda: ring(unrolled=True)),
                        ("ring-next", lambda: ring(slot_load=True)),
                        ("ring8", lambda: ring(1)), ("ring16", lambda: ring(2)),
                        ("ring64", lambda: ring(8)), ("ring-cop1", lambda: ring(8, cop1=True)),
                        ("mapped", mapped), ("tone", tone), ("idle", idle),
                        ("rsp", rsp), ("rsp-compute", rsp_compute),
                        ("rsp-products", rsp_products),
                        ("rsp-vector-entry", lambda: rsp_products(vector_entry=True)),
                        ("rsp-sums", rsp_sums),
                        ("rsp-select", rsp_select),
                        ("rsp-clip", rsp_clip),
                        ("rsp-logic", rsp_logic),
                        ("rsp-fractional", rsp_fractional),
                        ("rsp-transfers", rsp_transfers),
                        ("rsp-quad", rsp_quad),
                        ("rsp-bytes", rsp_bytes),
                        ("rsp-packed", rsp_packed),
                        ("rsp-status", rsp_status), ("rsp-signal", rsp_signal),
                        ("rsp-flag", rsp_flag),
                        ("rsp-call", rsp_call), ("rsp-call-live", lambda: rsp_call(live=True)),
                        ("calls", calls), ("two-calls", two_calls),
                        ("leaves", leaves), ("likely", likely)]:
        path = out / f"{name}.z64"
        path.write_bytes(image(build()))
        print(f"wrote {path}")


if __name__ == "__main__":
    main()
