# M0 integer seed diagnostic

A tiny original MIPS III program for the first Pinch64 reference-execution case
([M0-03](https://github.com/boburning/pinch64/issues/18)) and result/comparison
path ([M0-04](https://github.com/boburning/pinch64/issues/19)). Its expected
observations were derived by hand from the instruction-set documentation before
any Pinch64 execution existed. The case does not show that Pinch64 runs it; that
evidence belongs to M0-03/M0-04 once execution exists.

## Provenance and redistribution

| Item | Record |
| --- | --- |
| Origin | Written for Pinch64 in December 2026. It contains no game, IPL/boot code, SDK, libdragon or other third-party content. |
| License | GPL-3.0-or-later, the project license ([COPYING](../../COPYING.md)). |
| Authoritative inputs | `program.s` (source) and `program.bin` (140 bytes, raw big-endian instruction words). |
| `program.bin` SHA-256 | `bced230f971319f35d2e1ba2a22b1481363cf31a76c929c65eb8942f67c3c06c` |
| Runtime needs | The committed files only. Running the case needs no network, private file or toolchain. |
| Optional rebuild tool | LLVM 18.1.3 (`llvm-mc`, `llvm-objcopy`, Ubuntu 24.04 `llvm-18` packages). Use it only to check that `program.bin` matches `program.s`. Do not regenerate it to accommodate an implementation. |

Regenerate and compare from the repository root. The Ubuntu `llvm-18` packages
install these tools as `llvm-mc-18` and `llvm-objcopy-18`, or under
`/usr/lib/llvm-18/bin/`. The unversioned names below come from the `llvm`
metapackage.

```bash
llvm-mc -triple=mips64-unknown-none -mcpu=mips3 -filetype=obj cases/m0-integer-seed/program.s -o "${TMPDIR:-/tmp}/m0-integer-seed.o"
```

```bash
llvm-objcopy -O binary --only-section=.text "${TMPDIR:-/tmp}/m0-integer-seed.o" "${TMPDIR:-/tmp}/m0-integer-seed.bin"
```

```bash
cmp "${TMPDIR:-/tmp}/m0-integer-seed.bin" cases/m0-integer-seed/program.bin
```

## Test-only environment

This is a direct test loader, not normal cartridge boot. No PIF, IPL, cartridge
header, RSP, RDP, VI, AI, PI, SI or interrupt behavior is involved.

| Condition | Declared value |
| --- | --- |
| Memory | RDRAM physical `0x00000000`–`0x00003FFF` must exist. The program is copied to physical `0x00001000`–`0x0000108B`. |
| Entry | PC = `0xFFFFFFFF_A0001000`: KSEG1 `0xA0001000` in 32-bit addressing, sign-extended to 64 bits. |
| Byte order | Big-endian: `Config.BE = 1`, the VR4300 cold-reset default. Instruction decoding and the byte observations depend on it. `Status.RE` only reverses user-mode order, so it does not apply in kernel mode. |
| CPU mode | Kernel mode with 32-bit addressing (`Status.KX = 0`). 64-bit operations are still valid, because the VR4300 always allows them in kernel mode (see [Basis](#basis-and-evidence-class)). No TLB entry is needed. |
| Interrupts | Must not be taken: the loader sets `Status.IE = 0` (or `EXL`/`ERL = 1`). An interrupt or any other exception before completion is a non-pass. |
| Watch | Must not trap: the loader sets `WatchLo.R = WatchLo.W = 0` (or `Status.EXL = 1`). VR4300 §6.4.17 (p. 198) says WatchLo/WatchHi are undefined after reset and may raise a Watch exception unless initialized. |
| Registers and memory | The program writes every register it reads, except r0. Other GPRs, HI/LO, other COP0 state (such as `Status.BEV`, apart from the interrupt and Watch rules above), initial cache contents and RDRAM outside the program do not affect a correct run's declared observations. The loader must still set all of them deterministically, because state digests and snapshot identity depend on them. That is an M0-03 loader decision, not a property of this case. |
| External input | None. |

KSEG1 is unmapped and uncached, so instruction fetches and data accesses go
directly to RDRAM. The result therefore does not depend on a cache model.

## Instruction subset

Executed before completion (16 instructions): `LUI`, `ORI`, `ADDIU`, `ADDU`,
`NOR`, `SLL`, `SRL`, `SRA`, `SLT`, `SLTU`, `SW`, `SB`, `LW`, `LB`, `LBU`, `BNE`.

The program also contains `BEQ` and the canonical `NOP` (word `0x00000000`).
They form the parking loop at `done`, which is never executed before the
completion boundary. This case therefore does **not** cover them.

All of these are MIPS I instructions. The case still requires MIPS III 64-bit
GPR behavior: 32-bit results are sign-extended into 64-bit registers. It also
covers one `BNE` delay-slot loop (taken nine times, then not taken),
big-endian byte addressing within a word, and one discarded write to r0. The
program takes no exceptions. It
contains no multiply/divide, 64-bit doubleword operation, COP0/COP1 access, cache
operation, unaligned access, self-modifying code or branch-likely instruction.

## Completion condition

The case completes at the **first** time the CPU is about to execute the
instruction at the full 64-bit virtual PC `0xFFFFFFFF_A0001084` (`done`). That
point is reached by sequential flow, not through a branch or a delay slot.
Exactly **69** instructions have retired by then. This count is a required
observation. A retired instruction is one that completed without raising an
exception. A branch and its delay-slot instruction each count once, so the 69
include the 10 executed delay-slot instructions.

- Any exception before that point is a non-pass.
- A run that reaches the same physical address through another segment, for
  example KSEG0 `0x80001084` after a spurious exception re-enters the program,
  does not satisfy the condition.
- The instruction at `done` loops forever, so execution that misses the
  completion boundary consumes its budget and must not count as a pass.

Guest cycles and the COP0 `Count` register are **not** expected observations.
Uncached RDRAM fetch timing and pipeline behavior are outside this case.

## Expected observations

Expected values at the completion boundary. Registers are full 64-bit values.

| Register | O32 name | Expected | Derivation |
| --- | --- | --- | --- |
| r0 | zero | `0x0000000000000000` | r0 is hard-wired to zero, so the `ORI` that targets r0 at offset `0x54` changes nothing. |
| r2 | v0 | `0x00000000000000AA` | `LBU` zero-extends byte `0xAA` from physical `0x2009`. |
| r3 | v1 | `0x0000000000000044` | `LBU` of physical `0x200B`. Byte offset 3 is the least significant byte of a big-endian word. |
| r4 | a0 | `0x0000000011223344` | `LUI 0x1122`, then `ORI 0x3344` with a zero-extended immediate. |
| r5 | a1 | `0xFFFFFFFFFFFFFFAA` | `ADDIU` from r0 with immediate `0xFFAA` (−86), sign-extended. |
| r6 | a2 | `0x0000000011AA3344` | `LW` of `0x11AA3344`. Bit 31 is clear, so sign extension leaves the upper half zero. |
| r7 | a3 | `0xFFFFFFFFFFFFFFAA` | `LB` sign-extends byte `0xAA`. |
| r8 | t0 | `0xFFFFFFFFA0002000` | `LUI 0xA000` sign-extends `0xA0000000`; `ORI 0x2000` sets the low bits. |
| r9 | t1 | `0x0000000000000000` | The counter goes from 10 to 0. The loop exits when it reaches 0. |
| r10 | t2 | `0x0000000000000037` | 10 + 9 + … + 1 = 55. |
| r11 | t3 | `0x000000000000000A` | The `BNE` delay slot executes on all 10 iterations, including the final not-taken branch. |
| r12 | t4 | `0x000000007FFFFFFF` | `LUI 0x7FFF`, then `ORI 0xFFFF`. |
| r13 | t5 | `0xFFFFFFFF80000000` | `ADDIU` computes the 32-bit sum `0x80000000` and sign-extends it. `ADDIU` never traps on overflow. |
| r14 | t6 | `0xFFFFFFFFFFFFFFFF` | `NOR` of r0 with r0 sets all 64 bits. |
| r15 | t7 | `0xFFFFFFFFFFFFFFFE` | `SLL` by 1 shifts the low 32 bits to `0xFFFFFFFE`, then sign-extends. |
| r16 | s0 | `0x0000000008000000` | `SRL` by 4 shifts the low 32 bits `0x80000000` with zero fill to `0x08000000`, then sign-extends. |
| r17 | s1 | `0xFFFFFFFFF8000000` | `SRA` by 4 shifts `0x80000000` arithmetically to `0xF8000000`, then sign-extends. |
| r18 | s2 | `0x0000000000000001` | `SLT`: r13 is negative, so r13 < 0 as a signed value. |
| r19 | s3 | `0x0000000000000000` | `SLTU`: r13 is not below 0 as an unsigned value. |
| r20 | s4 | `0x0000000000000001` | `SLTU`: 0 is below r13 as an unsigned value. |
| r23 | s7 | `0x000000000000600D` | `ADDIU` of the positive immediate `0x600D`. |

Other GPRs are not written and are not compared.

Memory is specified as bytes in ascending physical-address order, independent of
any host storage layout. The word column is the same four bytes read as a
big-endian word.

| Physical address | Bytes (ascending) | Big-endian word | Derivation |
| --- | --- | --- | --- |
| `0x00002000` | `00 00 00 37` | `0x00000037` | `SW` of the sum. |
| `0x00002004` | `80 00 00 00` | `0x80000000` | `SW` stores the low 32 bits of r13. |
| `0x00002008` | `11 AA 33 44` | `0x11AA3344` | `SW 0x11223344`, then `SB 0xAA` at byte offset 1, which is the second most significant byte. |
| `0x0000200C` | `00 00 60 0D` | `0x0000600D` | Completion sentinel. |

`0x00001000`–`0x0000108B` still holds `program.bin` unchanged. The program
takes no exception, so it reaches the completion boundary without an exception
exit.

### Basis and evidence class

The expectations are **documentation-derived**, not hardware-measured. Each
value follows from the per-instruction operation descriptions and the
virtual-address map for 32-bit kernel mode:

- *MIPS IV Instruction Set*, Revision 3.2, Charles Price, MIPS Technologies,
  September 1995, Appendix A "CPU Instruction Set". Its per-instruction
  operation entries cover every instruction above. Examples: ADDIU (A-30): "No
  Integer Overflow exception occurs under any circumstances" and
  `GPR[rt] ← sign_extend(temp31..0)`. SLL/SRL/SRA (A-134, A-142, A-140): the
  word result is sign-extended. LUI (A-93) sign-extends and ORI (A-115)
  zero-extends its immediate. BNE (A-48) branches "after the instruction in the
  delay slot is executed". The SRL/SRA/ADDIU/ADDU "word value" preconditions
  (bits 63..31 equal) hold for every operand this program uses. Read from the
  copy at <https://www.cs.cmu.edu/afs/cs/academic/class/15740-f97/public/doc/mips-isa.pdf>
  (file SHA-256 `f1e212bfeb9a4bd3e88f91c96a961c509078419eedd231664bbd3f657f58181c`).
- NEC *VR4300, VR4305, VR4310 64-Bit Microprocessor User's Manual*, 7th edition
  (2000). The cover reads Document No. U10504EJ7V0UMJ1; page footers read
  U10504EJ7V0UM00. The following sections apply:
  - §1.4.4 and Figure 1-4: big-endian byte 0 is the most significant byte (p. 41).
  - §3.2.3: every jump/branch has one delay slot.
  - §3.2.1, "Scheduling a Load Delay Slot" (p. 61): the VR4300 interlocks a load
    result used by the next instruction. This program never does that.
  - §5.4.6, Config register `BE` (p. 153): big-endian is the cold-reset default.
    The "Inverting Endian" text (p. 170) adds that `Status.RE` affects only user
    mode.
  - §6.3.5, Status register `KX` (p. 166, repeated on p. 169): "64-bit operation
    is always valid in Kernel mode." KX selects only 64-bit *addressing*.
  - Chapter 5, Table 5-3 (p. 136) and the kseg1 description (p. 137): kseg1
    `0xA0000000`–`0xBFFFFFFF` is unmapped, the physical address is the virtual
    address minus `0xA0000000`, and caches are disabled.
  - Chapter 16, "CPU Instruction Set Details". It gives separate "32" and "64"
    operation forms; for example, its 32-bit ADDIU form does not mention
    sign extension. In kernel mode the "64" forms apply, by §6.3.5 above, and
    they match the MIPS IV sign-extension rules used here. The apparent conflict
    is resolved by that reading; the hardware behavior is not independently
    measured.

  Read from the Bitsavers mirror
  <https://bitsavers.mirrorservice.org/components/nec/mips/Vr4300-um_200008.pdf>
  (file SHA-256 `5d27322a05f205e345f5a580fa7007101ec789e15dfae3b6be83097d702227ee`).

Neither document is copied into this repository.

Two independent comparisons were run on December 7, 2026 to catch derivation
mistakes. Neither was used to produce an expected value, and neither is
hardware evidence.

- **Encoding.** LLVM 18.1.3 `llvm-mc` (triple `mips64-unknown-none`, `-mcpu=mips3`)
  produced the same 35 words as the hand encoding from the instruction formats.
- **Behavior.** Unicorn 2.1.1, a QEMU-derived emulator in MIPS32 big-endian mode,
  ran the binary from KSEG1. Unwritten registers started with nonzero values, and
  the result area started as `0xEE` bytes. The script is recorded in the
  description of [PR #50](https://github.com/boburning/pinch64/pull/50) and is
  not retained in the repository. Unicorn agreed with the low 32 bits of
  every expected register, all four result words, the unchanged program bytes,
  and the 69 retired instructions before `done`. MIPS32 mode does not check the
  upper 32 bits of each register; those remain hand-derived from the MIPS III
  sign-extension rules cited above.

## Limits

- This case covers only the listed subset in the declared test environment. It
  says nothing about normal boot, caches, TLB, exceptions, interrupts, devices
  or timing.
- The expected values are documentation-derived. No real VR4300 run backs them.
  Hardware or a hardware-validated test ROM can strengthen them later.
- The machine-readable case manifest arrives with M0-04. Until then, these tables
  are the reviewed source for its expected observations. Do not replace them
  with Pinch64 output. When the manifest lands, keep one authoritative copy of
  the values and let the other refer to it.
