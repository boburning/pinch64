#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Build the original throughput benchmark cartridges.

Each image is the repository's libdragon compatibility IPL3 fixture
followed by a small original guest:

- compute.z64: a register and cached-RAM loop that touches no device.
- tone.z64: keeps the AI fed with a square wave by polling AI_STATUS.
- idle.z64: enables VI and COP0 timer interrupts and idles in `b .`;
  the handler counts both kinds at 0x300000 (timer) and 0x300004 (VI).

All three program the VI first (libdragon vi_ntsc_p, 640-wide 16-bit), so
`pinch64 cartridge run --fields N` counts fields.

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
def lw(rt, off, rs): return i_type(0x23, rs, rt, off)
def sw(rt, off, rs): return i_type(0x2B, rs, rt, off)
def beq(rs, rt, off): return i_type(0x04, rs, rt, off)
def bltz(rs, off): return i_type(0x01, rs, 0, off)
def addu(rd, rs, rt): return r_type(rs, rt, rd, 0, 0x21)
def xor(rd, rs, rt): return r_type(rs, rt, rd, 0, 0x26)
def sll(rd, rt, sa): return r_type(0, rt, rd, sa, 0x00)
def mfc0(rt, rd): return 0x40000000 | rt << 16 | rd << 11
def mtc0(rt, rd): return 0x40800000 | rt << 16 | rd << 11


def store(base, off, value):
    """Store a 32-bit constant through T1."""
    return [lui(T1, value >> 16), ori(T1, T1, value & 0xFFFF), sw(T1, off, base)]


def branch_back(code, target):
    """`b target; nop` appended at the end of `code`."""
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


def compute():
    code = program_vi() + [lui(T2, 0x8020), addiu(T3, 0, 0)]  # cached KSEG0 work area
    loop = len(code)
    code += [lw(T4, 0, T2), addu(T4, T4, T3), sll(T5, T4, 1), xor(T6, T5, T4),
             sw(T6, 4, T2), lw(T7, 4, T2), addu(T7, T7, T3), sw(T7, 0, T2),
             addiu(T3, T3, 1)]
    code += branch_back(code, loop)
    return code + [0] * 16


def tone():
    code = program_vi() + [lui(T0, 0xA450)]
    for off, value in [(0x10, 1520), (0x14, 15), (0x08, 1)]:  # DACRATE, BITRATE, CONTROL
        code += store(T0, off, value)
    loop = len(code)
    code += [lw(T1, 0x0C, T0), bltz(T1, -2), NOP]  # wait while the AI FIFO is full
    code += store(T0, 0x00, 0x2000)  # AI_DRAM_ADDR: the samples below
    code += store(T0, 0x04, 4096)  # AI_LEN queues 1,024 stereo frames
    code += branch_back(code, loop)
    payload = code + [0] * ((0x2000 - 0x400) // 4 - len(code))
    for n in range(1024):
        v = 8000 if (n // 32) % 2 == 0 else -8000
        payload.append(((v & 0xFFFF) << 16) | ((v // 2) & 0xFFFF))
    return payload


def idle():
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
    code += [lui(T0, 0xA000)]
    for i, word in enumerate(handler):
        code += store(T0, 0x180 + 4 * i, word)
    code += [lui(T0, 0xA430)] + store(T0, 0x0C, 0x0080)  # MI_MASK: set VI
    code += [mfc0(T1, 9), addiu(T1, T1, 0x4000), mtc0(T1, 11)]  # Compare = Count + 0x4000
    code += [lui(T1, 0), ori(T1, T1, 0x8401), mtc0(T1, 12)]  # Status: IE, IM2, IM7
    code += [beq(0, 0, -1), NOP]
    return code + [0] * 16


def image(payload, pad=True):
    ipl3 = IPL3.read_bytes()
    assert len(ipl3) == 4096
    rom = bytearray(ipl3)
    rom[0x10:0x14] = (4 * len(payload)).to_bytes(4, "big")  # bytes IPL3 loads
    rom += b"".join(word.to_bytes(4, "big") for word in payload)
    if pad:
        rom += bytes(-len(rom) % 0x1000)
    return bytes(rom)


def main():
    if len(sys.argv) != 2:
        sys.exit(__doc__)
    out = pathlib.Path(sys.argv[1])
    out.mkdir(parents=True, exist_ok=True)
    # The tone image keeps its original unpadded size so its guest audio
    # digest stays comparable with earlier measurements.
    for name, build, pad in [("compute", compute, True), ("tone", tone, False),
                             ("idle", idle, True)]:
        path = out / f"{name}.z64"
        path.write_bytes(image(build(), pad))
        print(f"wrote {path}")


if __name__ == "__main__":
    main()
