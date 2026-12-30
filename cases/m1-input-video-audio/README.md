# M1 input, video and audio diagnostic

A small original MIPS III program for the M1 portable diagnostic. It supports
[M1-01](https://github.com/boburning/pinch64/issues/21) and
[M1-02](https://github.com/boburning/pinch64/issues/22), and the M1-03/M1-05
adapter and replay work ([#23](https://github.com/boburning/pinch64/issues/23),
[#25](https://github.com/boburning/pinch64/issues/25)).

The program does four things each frame:
- reads controller 1 through SI DMA and the PIF;
- draws a framebuffer whose colour depends on the buttons;
- shows it through the VI;
- queues an AI DMA of a fixed square wave.

The expected observations below were derived by hand from the program and the
documentation listed under [Basis](#basis-and-evidence-class), before any Pinch64
execution of this program existed. This README does not show that Pinch64 runs
the program. [`case.json`](case.json) carries exactly these expectations, and
the headless runner's result is the execution evidence.

## Provenance and redistribution

| Item | Record |
| --- | --- |
| Origin | Written for Pinch64 in December 2026. It contains no game, IPL/boot code, SDK, libdragon code or other third-party content. Register values come from public documentation (see [Basis](#basis-and-evidence-class)). |
| License | GPL-3.0-or-later, the project license ([COPYING](../../COPYING.md)). |
| Authoritative inputs | `program.s` (source) and `program.bin` (664 bytes, raw big-endian instruction words). |
| `program.bin` SHA-256 | `7666cb24626b25b80eff4ce7c6c172fe33a4c1d123d295f0fa9076ddb6f53040` |
| Runtime needs | The committed files only. Running it needs no network, private file or toolchain. |
| Optional rebuild tool | LLVM 18.1.3 (`llvm-mc`, `llvm-objcopy`, Ubuntu 24.04 `llvm-18` packages), as for [`m0-integer-seed`](../m0-integer-seed/README.md). Use it only to check that `program.bin` matches `program.s`. Do not regenerate it to suit an implementation. |

```bash
llvm-mc -triple=mips64-unknown-none -mcpu=mips3 -filetype=obj cases/m1-input-video-audio/program.s -o "${TMPDIR:-/tmp}/m1-input-video-audio.o"
```

```bash
llvm-objcopy -O binary --only-section=.text "${TMPDIR:-/tmp}/m1-input-video-audio.o" "${TMPDIR:-/tmp}/m1-input-video-audio.bin"
```

```bash
cmp "${TMPDIR:-/tmp}/m1-input-video-audio.bin" cases/m1-input-video-audio/program.bin
```

## Test-only environment

This is a direct test loader, not normal cartridge boot. No IPL, CIC, cartridge
header, RSP, RDP, PI or CPU interrupt is involved. The PIF is used only as the
controller interface: SI DMA copies the joybus command block into its RAM and
the response out of it. Boot ROM and CIC behaviour are not needed.

| Condition | Declared value |
| --- | --- |
| Memory | RDRAM physical `0x00000000`–`0x001257FF` must exist. The program is copied to `0x00001000`–`0x00001297`. It writes the result area `0x00002000`–`0x00002023`, the PIF command block `0x00003000`–`0x0000303F`, the audio buffer `0x00010000`–`0x000107FF` and the framebuffer `0x00100000`–`0x001257FF`. SI read DMA writes the response block `0x00003040`–`0x0000307F`. |
| Entry | PC = `0xFFFFFFFF_A0001000` (KSEG1 `0xA0001000`, sign-extended). |
| CPU mode | As in `m0-integer-seed`: big-endian, kernel mode, 32-bit addressing, no TLB entry, and Watch disabled. Interrupts must not be taken (`Status.IE = 0` or `EXL`/`ERL = 1`). VI, AI and SI may still raise MI interrupt *pending* state, and the program never reads it. |
| Caches | Every access uses KSEG1, so no cache state affects the declared observations. |
| Controller | One standard controller on port 1 (joybus channel 0). Channels 1–3 are not addressed: the command block ends with `0xFE` after channel 0. |
| Initial device state | No VI, AI or SI register value is assumed before the program writes it. Exceptions: `VI_V_CURRENT` must advance with guest time once `VI_V_SYNC` is written, and `SI_STATUS`/`AI_STATUS` must eventually report not busy. |
| Registers and memory | The program writes every register it reads, except r0. Other initial state does not affect the declared observations. The loader must still set it deterministically, because digests and snapshots depend on it. |

## Execution outline

`start` sets up the audio buffer, the AI rate and DMA enable, the VI and the
PIF command block in RDRAM. `frame` then repeats the steps below forever:

1. **Read controller 1.** Wait until `SI_STATUS` bits 0–1 (DMA busy, I/O busy)
   are clear. Write `SI_DRAM_ADDR = 0x00003000` and `SI_PIF_AD_WR64B =
   0x1FC007C0` (RDRAM → PIF RAM). Wait for SI idle again. Write `SI_DRAM_ADDR =
   0x00003040` and `SI_PIF_AD_RD64B = 0x1FC007C0` (PIF RAM → RDRAM). This read
   request is the controller sample. Wait for SI idle, then load the two
   response words from `0x3040` and `0x3044`.
2. **Record the sample.** Store both response words, and the top-left colour as
   a word. Frame 0 uses `0x2000`/`0x2004`/`0x2010`; frame 1 and later frames use
   `0x2008`/`0x200C`/`0x2018`.
3. **Fill the framebuffer** with four quadrants (below).
4. **Queue the audio.** Wait until `AI_STATUS` bits 31 and 30 (full, busy) are
   both clear, then write `AI_DRAM_ADDR = 0x00010000` and `AI_LENGTH = 2048`.
   `start` has already written `AI_CONTROL = 1` (DMA enable), once, before the
   first `AI_LENGTH` write. At most one AI transfer is ever pending.
5. **Count the frame.** The counter `s0` becomes 1 after frame 0 and 2 after
   frame 1. After `done` it is latched at 3 and no longer counts.
6. **Wait for a new field.** Poll `VI_V_CURRENT` until it is not `2`, then until
   it is `2`. This is the same half-line 2 that libdragon's
   `vi_wait_for_vblank` uses.
7. **After the second frame only** (counter 2, after its field wait): wait again
   until the AI is neither full nor busy. Store the sentinel `0x0000600D` at
   `0x2020`, then pass `done`. Latch the counter at 3 and continue with
   `frame` without a further field wait.

**Completion:** the CPU is about to execute `done` (a `NOP`), at PC
`0xFFFFFFFF_A0001288`. This happens exactly once, after the second frame's field
wait. The latched counter keeps it from being reached again, however long the
program runs. The program then continues with frame 2, 3, … for interactive
use. Frames after `done` overwrite `0x2008`/`0x200C`/`0x2018` and the
framebuffer, but never `0x2000`–`0x2004`, `0x2010` or `0x2020`.

Frame 0 starts without a field wait, so the first controller sample happens
after a fixed instruction path (see [Input sequence](#input-sequence)). The
total retired count at `done` is **not** declared: the SI, AI and VI polling
loops depend on the modeled device timing. Use an instruction budget, not a
retired count.

## Instruction subset

The program uses 14 opcodes: `LUI`, `ORI`, `ADDIU`, `ADDU`, `AND`, `ANDI`, `OR`,
`XOR`, `SLL` (also `NOP`), `SRL`, `LW`, `SW`, `BEQ`, `BNE`. Every load and store
is an aligned 32-bit word access. Every branch is a plain (not "likely") branch.
All delay slots execute.

## Device accesses

| Address (KSEG1) | Register | Access | Values |
| --- | --- | --- | --- |
| `0xA4400000` | `VI_CTRL` | W | `0x00000302`: 16-bit type (`0b10`), AA/resample off (`0b11 << 8`). Pixel advance (bits 12–15) is 0. Gamma, dither, divot and serrate are off. Written last. |
| `0xA4400004` | `VI_ORIGIN` | W | `0x00100000` |
| `0xA4400008` | `VI_WIDTH` | W | `320` |
| `0xA4400010` | `VI_V_CURRENT` | R | Polled for `2`. |
| `0xA4400014` | `VI_BURST` | W | `0x03E52239` |
| `0xA4400018` | `VI_V_SYNC` | W | `0x0000020D` (525 half-lines, non-interlaced NTSC) |
| `0xA440001C` | `VI_H_SYNC` | W | `0x00000C15` |
| `0xA4400020` | `VI_H_SYNC_LEAP` | W | `0x0C150C15` |
| `0xA4400024` | `VI_H_VIDEO` | W | `0x008001C0`: pixels 128–448, 320 wide |
| `0xA4400028` | `VI_V_VIDEO` | W | `0x00250205`: half-lines 37–517, 240 lines |
| `0xA440002C` | `VI_V_BURST` | W | `0x000E0204` |
| `0xA4400030` | `VI_X_SCALE` | W | `0x00000400`: one framebuffer pixel per output pixel |
| `0xA4400034` | `VI_Y_SCALE` | W | `0x00000400`: one framebuffer line per output line |
| `0xA4500000` | `AI_DRAM_ADDR` | W | `0x00010000` |
| `0xA4500004` | `AI_LENGTH` | W | `2048` (512 stereo frames) |
| `0xA4500008` | `AI_CONTROL` | W | `1` (DMA enable), once in `start`, before the first `AI_LENGTH` write |
| `0xA450000C` | `AI_STATUS` | R | Bit 31 full, bit 30 busy. Both must be clear before each queue and before `done`. |
| `0xA4500010` | `AI_DACRATE` | W | `1520` |
| `0xA4500014` | `AI_BITRATE` | W | `15` |
| `0xA4800000` | `SI_DRAM_ADDR` | W | `0x00003000` before the write DMA, `0x00003040` before the read DMA |
| `0xA4800004` | `SI_PIF_AD_RD64B` | W | `0x1FC007C0`: 64-byte PIF RAM → RDRAM DMA. This is the controller sample. |
| `0xA4800010` | `SI_PIF_AD_WR64B` | W | `0x1FC007C0`: 64-byte RDRAM → PIF RAM DMA |
| `0xA4800018` | `SI_STATUS` | R | Bits 0 (DMA busy) and 1 (I/O busy). Never written. |

The CPU never accesses PIF RAM directly. It never writes `VI_V_INTR`,
`VI_V_CURRENT` (writing it clears the VI interrupt) or `SI_STATUS` (writing it
clears the SI interrupt). The 4-byte SI PIF registers, AI DMA from any other
address, and CPU interrupt delivery are outside this case.

### PIF command block

64 bytes at RDRAM `0x00003000`, written once by `start` and copied to PIF RAM
by each write DMA:

| Word | Bytes | Meaning |
| --- | --- | --- |
| 0 | `01 04 01 00` | Channel 0: send 1 byte, receive 4. Command `0x01` (controller read). The first receive byte follows. |
| 1 | `00 00 00 FE` | The other three receive bytes, then `0xFE`: end of commands. |
| 2–14 | `00 00 00 00` | Unused. |
| 15 | `00 00 00 01` | PIF command byte `0x3F`: bit 0 set, run joybus. |

After the joybus exchange, the read DMA copies PIF RAM to `0x3040`. Word 0 is
`01 04 01 b0` and word 1 is `b1 x y FE`.
`b0`/`b1` are the button bytes, and `x`/`y` are the signed stick values. With
no device present, the PIF sets bit `0x80` in the receive-length byte. This case
always has one controller, so that path is not part of the declared observations.

| Byte | Bit 7 | 6 | 5 | 4 | 3 | 2 | 1 | 0 |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| `b0` | A | B | Z | Start | D-Up | D-Down | D-Left | D-Right |
| `b1` | Reset | unused | L | R | C-Up | C-Down | C-Left | C-Right |

## Input sequence

Logically the input is keyed to **controller samples**: the SI read requests
(`SI_PIF_AD_RD64B` writes), counted from 1. It is not keyed to host frames or
host time. In the agreed M1-02 model the sample is the controller state at the
read request's pre-instruction guest time.

| Sample | Buttons | Stick X | Stick Y | `b0` | `b1` | Response word 0 | Response word 1 |
| --- | --- | --- | --- | --- | --- | --- | --- |
| 1 | A, D-Up | +32 | −16 | `0x88` | `0x00` | `0x01040188` | `0x0020F0FE` |
| 2 and later | B, L, C-Right | 0 | +127 | `0x40` | `0x21` | `0x01040140` | `0x21007FFE` |

### Retirement boundaries for the manifest

The headless case applies inputs at retirement boundaries. So the change from
sample-1 to sample-2 state must happen after sample 1's read request and before
sample 2's. Those boundaries are derived here from the program text.

**Sample 1.** Its read request (the `SW` at `0xA0001158`) executes after
**2,238** retired instructions if each SI wait passes on its first check:

| Code | Retired |
| --- | --- |
| `start` to the audio loop (`0x000`–`0x034`) | 14 |
| Audio buffer: 16 × (1 + 32 × 4 + 3) | 2,112 |
| AI, VI and command-block straight line (`0x058`–`0x104`) | 44 |
| Zero words: 13 × 4 | 52 |
| Word 15 (`0x118`, `0x11C`) | 2 |
| `frame`: mask (`0x120`) | 1 |
| SI idle wait, one pass | 4 |
| `SI_DRAM_ADDR`, `SI_PIF_AD_WR64B` (`0x134`–`0x13C`) | 3 |
| SI idle wait after the write DMA, one pass | 4 |
| `SI_DRAM_ADDR` (`0x150`, `0x154`) | 2 |
| **Total** | **2,238** |

Each extra pass of either wait adds 4.

**Sample 2.** Its read request comes after at least the 155,522-instruction
fill of frame 0. That fill is 240 rows of 648 instructions, plus the two
bottom-half moves once.

**The change point.** The case applies sample-1 state at retirement **0** and
sample-2 state at retirement **100,000**. That separates the samples provided
the SI waits before sample 1 take fewer than 97,762 extra retirements. That is
about 1.04 ms at the nominal 93.75 MHz retirement clock M1-02 uses. If the
modeled SI is slower, sample 1 observes sample-2 state, and the case fails
visibly. Sample 2 then reads the sample-2 state regardless, because its read
request is after retirement 157,760.

## Expected observations at `done`

### Result area

| Physical address | Expected bytes | Derivation |
| --- | --- | --- |
| `0x2000` | `01 04 01 88` | Sample 1, response word 0 |
| `0x2004` | `00 20 F0 FE` | Sample 1, response word 1 |
| `0x2008` | `01 04 01 40` | Sample 2, response word 0 |
| `0x200C` | `21 00 7F FE` | Sample 2, response word 1 |
| `0x2010` | `00 00 88 01` | Frame 0 colour: `(0x88 << 8 \| 0x00) \| 1` |
| `0x2014` | not written | Loader-defined; not compared |
| `0x2018` | `00 00 40 21` | Frame 1 colour: `(0x40 << 8 \| 0x21) \| 1` |
| `0x201C` | not written | Not compared |
| `0x2020` | `00 00 60 0D` | Completion sentinel |

### Registers

| GPR | Expected | Why |
| --- | --- | --- |
| r2 (v0) | `0x0000000001040140` | Sample 2, word 0. `LW` sign-extends; bit 31 is clear. |
| r3 (v1) | `0x0000000021007FFE` | Sample 2, word 1 |
| r8 (t0) | `0x000000000000600D` | Sentinel value, last written before `done` |
| r9 (t1) | `0x0000000000000002` | Half-line and frame limit compared before `done` |
| r10 (t2) | `0xFFFFFFFFC0000000` | `LUI 0xC000` mask for full/busy |
| r11 (t3) | `0x0000000007C107C1` | Green pair |
| r12 (t4) | `0x00000000003F003F` | Blue pair |
| r13 (t5) | `0x0000000007C107C1` | Bottom-left pair after the fill |
| r14 (t6) | `0x00000000003F003F` | Bottom-right pair after the fill |
| r15 (t7) | `0x0000000000000000` | Rows remaining |
| r16 (s0) | `0x0000000000000002` | Frames completed |
| r17 (s1) | `0xFFFFFFFFA4400000` | VI base |
| r18 (s2) | `0xFFFFFFFFA4500000` | AI base |
| r19 (s3) | `0xFFFFFFFFA4800000` | SI base |
| r20 (s4) | `0x000000001FC007C0` | PIF RAM address written to the SI |
| r21 (s5) | `0xFFFFFFFFA0002000` | Result base |
| r24 (t8) | `0x0000000040214021` | Frame 1 colour pair: `SLL` of `0x4021` by 16 is positive |

### Framebuffer

320×240 pixels, RGBA5551 big-endian (bits 15–11 red, 10–6 green, 5–1 blue,
bit 0 alpha). Row stride is 640 bytes from physical `0x00100000`.

| Region | Pixel | 8-bit RGB after 5-to-8-bit expansion `(c << 3) \| (c >> 2)` |
| --- | --- | --- |
| Rows 0–119, columns 0–159 | Frame colour: `0x8801` after frame 0, `0x4021` after frame 1 | `0x8801` → (140, 0, 0). `0x4021` → (66, 0, 132) |
| Rows 0–119, columns 160–319 | `0xF801` | (255, 0, 0) |
| Rows 120–239, columns 0–159 | `0x07C1` | (0, 255, 0) |
| Rows 120–239, columns 160–319 | `0x003F` | (0, 0, 255) |

The 153,600-byte framebuffer at `done` (sample 2 colour) has SHA-256
`e96a077b5e7b7dedf2d371a5466f1ddba1f01f7c7283761756c75e2b70af0acd`. With
sample 1's colour it is
`9e326959ae9fa641ca16464729dab800717f12c58de7c4353a0207c2572a5df4`. Both
digests follow from the region table alone. For each 120-row band, repeat
each colour 160 times in big-endian order to form one scanline and hash the
120 identical scanlines in sequence. The
[original independent calculation](https://github.com/boburning/pinch64/blob/b9ee4dff1c5ad963d82145a48764ead99ed5f8c6/cases/m1-input-video-audio/README.md#L266-L276)
supplied these values. The [fixture test](../../crates/pinch64-headless/tests/m1_case.rs)
now checks both calculations without running the machine.

```sh
cargo test --locked -p pinch64-headless --test m1_case framebuffer_digests
```

The 8-bit expansion is the usual bit-replication convention for a host
conversion. It is declared for adapter host checks, not as a VI output model:
the VI's gamma, dither and filter stages are off in this mode, and their
analogue output is outside the subset.

**Video scanout.** `VI_H_VIDEO` selects 320 output pixels (128–448) and
`VI_V_VIDEO` 480 half-lines (37–517), that is 240 lines of a non-interlaced
field. Both scales are `0x400`, one framebuffer pixel or line per output pixel
or line, and AA/resample is off. So the visible image is exactly the 320×240
framebuffer above, starting at `VI_ORIGIN` with stride `VI_WIDTH`. This is an
unusual narrow-active-area timing, chosen so the picture is the framebuffer
without scaling. libdragon's standard 320×240 mode uses `VI_X_SCALE = 0x200`
across 640 output pixels instead.

A fill is about 155,500 instructions. An NTSC field is about 1.56 million cycles
of the 93.75 MHz CPU. Before the frame-0 fill, the framebuffer holds
loader-defined contents, which are not compared.

**Which scanout is compared.** Frame 1's fill completes before its field wait,
and `done` follows that wait. So the VI has reached half-line 2 of a field that
started after the sample-2 framebuffer was complete. The video observation at
`done` is that field's image: the sample-2 framebuffer above. The ordering is
made explicit by the wait, not left to how long the fill and the audio wait
take. Exactly which VI boundary is "the frame" is defined by M1-02, and M1-05
compares across adapters at that boundary.

### Audio

The buffer at `0x00010000` holds 512 stereo frames of signed 16-bit big-endian
PCM. Each frame is a word: first halfword, then second halfword.

| Frames | First halfword | Second halfword |
| --- | --- | --- |
| 0–31, 64–95, …, 448–479 | `0x1000` (+4096) | `0x0800` (+2048) |
| 32–63, 96–127, …, 480–511 | `0xF000` (−4096) | `0xF800` (−2048) |

So it is a 64-frame-period square wave. The second channel is half the
amplitude of the first, so a channel swap is detectable. Buffer SHA-256
(2,048 bytes):
`6f95cbd0bc7615a2dc4f8797b285f556fae326807b4e3eb334ea7efd0e168dab`.

By `done`, the AI has consumed exactly two DMAs of this buffer, one after the
other: 1,024 stereo frames, 4,096 bytes, SHA-256
`97382d587f8396eab61ddcb5929ba6bc4661f38960913d25d3c05f1c6356bf02`.
The PCM the guest produces in that interval is exactly this sequence. Each
transfer is queued only once the AI is idle, so any gaps between them are guest
timing, not samples.

The declared rate relation is `VI clock / (AI_DACRATE + 1)`: **1,521 VI clocks
per sample**, from the program. The NTSC VI clock itself is a model constant,
not program behaviour. The manifest declares `clock_hz = 48681818`, libdragon's
`AI_NTSC_DACRATE` (≈ 32,006.45 Hz output), which M1-02's core also uses. That
value is documentation-derived. Its accuracy to the hertz is not established
here (see below).

Two points about channel labels:
- **Which channel is left** (first or second halfword) is **not** declared from
  primary documentation here. Adapters must keep first/second order and report
  the mapping they use.
- **Amplitude** is compared as PCM values. DAC analogue output is out of scope.

## Basis and evidence class

`expectation_basis`: **documentation-derived**. Each expected value follows from
the program text and these public sources:

- **Register map, VI presets, `VI_CTRL` fields, scale formula, half-line 2 wait,
  AI register layout, status bits and DACRATE formula, and the NTSC clock
  constant:** [libdragon](https://github.com/n64brew/libdragon) at
  `98154dafd5ac50e74ee09a5de1035d24a53f54f0` (Unlicense, documentation used, no
  code copied):
  - `src/vi.h`: VI register indices, NTSC non-interlaced preset,
    `VI_CTRL_TYPE_16_BPP`, `VI_AA_MODE_NONE`, `VI_PIXEL_ADVANCE_DEFAULT`,
    `VI_X_SCALE_SET`/`VI_Y_SCALE_SET`, `vi_wait_for_vblank`.
  - `include/regsinternal.h`: SI register order (`DRAM_addr` `0x00`,
    `PIF_addr_read` `0x04`, `PIF_addr_write` `0x10`, `status` `0x18`) and AI
    register order; AI status bits 31 full and 30 busy.
  - `src/audio.c`: `AI_NTSC_DACRATE` 48681818, `dacrate`/`bitrate`
    computation, and the `address`/`length`/`control = 1` order. That order
    rewrites the persistent DMA-enable bit after each length. This program
    instead sets the bit once before the first length, the narrower order
    M1-02's model accepts. Enabling first is not shown by these sources to
    differ on hardware, and this case does not test the libdragon order.
  - `src/joybus/joybus.c`: SI status bits 0–1; PIF RAM at `0x1FC007C0`; the
    exchange as `DRAM_addr` then `PIF_addr_write` (64-byte write DMA),
    followed by `DRAM_addr` then `PIF_addr_read` (64-byte read DMA) whose
    result holds the response.
  - `include/joybus.h` (`joybus_exec_cmd`) and `src/joybus/joybus_commands.h`:
    block layout, `0xFE` terminator, command byte `0x01` at offset 63,
    controller read `0x01` with send 1/receive 4, button bit order.
  - `src/joybus/joypad.c`: the `0x80` no-device flag.
- **Instruction semantics:** NEC VR4300 User's Manual and MIPS R4000
  Microprocessor User's Manual, as for `m0-integer-seed`.

**Documentation gap and cross-check.** The [n64brew wiki](https://n64brew.dev/)
is the usual primary hardware reference for SI, PIF, VI and AI. It refused
automated fetches from the authoring environment (HTTP 403), so the facts above
were taken from libdragon's documented sources. #60's independent reviewer later
checked [n64brew's PIF reference](https://n64brew.dev/wiki/PIF-NUS): the SI
write DMA makes the PIF parse the command block and clear the command bit, and
the read DMA executes the joybus exchange. That agrees with this program and
with M1-02 sampling at the read request. The other facts were not cross-checked
against n64brew; a later check against n64brew or hardware should be recorded
here.

**Not stated by these sources, and therefore not part of the expectations:**
- **When the PIF runs the joybus exchange**, from libdragon alone. The program
  waits for SI idle between the DMAs, so either order gives the same response
  words. The n64brew cross-check above places it at the read DMA, which is the
  sample time M1-02 reports for replay.
- The command byte's value after the exchange. It is not compared.
- Exact SI, VI and AI busy/latency durations, and therefore the retired count
  at `done`. The input change point above states the one bound it relies on.
- The NTSC VI clock to the hertz (the documentation-derived `clock_hz` above).
- Whether bits outside the type and AA fields of `VI_CTRL` affect the digital
  image. The program writes pixel advance 0, not libdragon's default
  `0b0011 << 12`, because M1's VI subset does not model that field. Its effect
  is left to a later qualified VI mode.
- Left/right channel naming, as above.

This is not hardware-captured evidence. A run that matches these expectations
shows agreement with the documented behaviour of this subset only.
