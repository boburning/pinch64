# libdragon RDP coverage restore (CVR1)

`rdpcoverage.z64` checks how a framebuffer restore changes RGBA16 coverage
that the RDP later reads back. It is the console control
[CVR1](https://github.com/rcombs/Accu64/blob/8dd51ed714a91d6433e3308465411640b1952449/docs/qualification/rdp-texture.md#L1636-L1675)
from Accu64, which [TESTING](../../../../../docs/TESTING.md#timing-model-qualification)
pairs with readback changes. The test is `coverage_restore` in
[`cartridge_run`](../../cartridge_run/coverage_restore.rs).

- Size 131,072 bytes, SHA-256
  `d26f51aa3695c75191a74afb63bc2f0074ec42f5d069581eab502cfa125e3c4c`.
- Source: [`src/rdpcoverage.c`](src/rdpcoverage.c) and the [`Makefile`](Makefile).

## What the guest does

Each arm runs these steps:

1. Fill a 32x8 RGBA16 image with `0805`.
2. Draw a seed triangle over pixel (11, 3). Its left edge is either a
   quarter pixel inside the pixel (the partial seed) or on the pixel edge
   (the full seed). Both leave the visible halfword `0805`, but the hidden
   coverage bits differ.
3. Rewrite the existing bytes of that pixel's 8-byte pair. The rewrite
   uses no write, an uncached SD, SW or SH, an SB to either byte, a cached
   SW with an explicit line writeback, or an eight-byte SP DMEM-to-RDRAM
   DMA.
4. Draw the consumer: a 1-cycle textured triangle with antialiasing and
   image reads. It covers the pixel through a three-quarter-pixel inset,
   so its visible result depends on the coverage in memory.

The guest writes the DPC registers directly, waits for the raw DP bit in
`MI_INTR` and clears it. It checks the cursors, the unchanged neighboring
pixels and the guards on both sides of the image. It runs all 16 arms in
order, then again in reverse order. For each arm it prints the final
halfword and an error mask on IS-Viewer.

## Expectations

The test compares each arm with the console matrix Accu64 recorded on two
cold boots of an original console (both visit orders agree). These are
hardware-measured results, not values from a renderer:

| Rewrite | Partial seed | Full seed |
| --- | --- | --- |
| None | `b003` | `f800` |
| Uncached SD | `f800` | `f800` |
| Uncached SW | `f800` | `f800` |
| Uncached SH | `f800` | `f800` |
| Uncached SB, high byte | `b003` | `b003` |
| Uncached SB, low byte | `b003` | `f800` |
| Cached SW and line writeback | `f800` | `f800` |
| Eight-byte SP DMA | `f800` | `f800` |

`b003` is the consumer blended with memory, and `f800` replaces it. The
matrix describes the visible halfword only; it does not name hidden-bit
values.

## Port

The command lists, coordinates, modes, store treatments and the matrix
come from Accu64's `src/rdp_cpu_coverage_restore.inc` at `8dd51ed`, under
the MIT license ([license text](LICENSE-Accu64.txt)). The port keeps the
guest-visible sequence: the lists, the memory layout relative to the pixel
pair, and each store, including the SP DMA's HALT/BUSY/FULL check.
It differs from Accu64's run in these ways:
- It leaves out Accu64's harness, packet format, VI checks, command hash
  and the DPC_STATUS and MI SP interrupt checks after each step.
- The image and texture sit in static, 16-byte aligned buffers in base
  RDRAM, not at Accu64's physical `0x5800f0`, and the guards are `5a5a`.
- Accu64 runs only on an 8 MiB NTSC console with the VI stopped. The test
  installs the Expansion Pak to match; the guest neither checks the TV type
  nor starts the VI. Pinch64 gives the same 32 results with and without the
  Expansion Pak.

## Build and notices

The ROM is built exactly like the
[scene fixture](../libdragon-rdp-scene/README.md#build): libdragon `e356bf3`,
the toolchain package `gcc-toolchain-mips64` `16.2.0.34909605681` and
`N64_INST=/opt/libdragon`. It rebuilds byte for byte. Run this from a copy
of this directory:

```sh
N64_INST=/opt/libdragon PATH=/opt/libdragon/bin:$PATH make
```

The ROM's linker map lists 168 linked archive members, a subset of the scene
ROM's. The same notices apply: libdragon's Unlicense, newlib's
[`COPYING.NEWLIB`](../libdragon-rdp-scene/COPYING.NEWLIB) and
[`NOTICE-newlib-extra.txt`](../libdragon-rdp-scene/NOTICE-newlib-extra.txt),
and the GCC Runtime Library Exception. The ported Accu64 code adds the MIT
notice above. The Pinch64 parts are GPL-3.0-or-later.
