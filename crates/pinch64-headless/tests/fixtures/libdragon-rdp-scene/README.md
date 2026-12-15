# libdragon RDP scene

`rdpscene.z64` is a small homebrew cartridge for the integrated-scene check
in [#30](https://github.com/boburning/pinch64/issues/30). It draws
through libdragon's `rdpq`, which builds triangles in its RSP microcode and
sends them to the RDP over DPC. After `rdpq_detach_wait`, the CPU reads
rows of pixels and Z values through uncached addresses and prints them on
IS-Viewer. The test is `homebrew_scene` in
[`cartridge_run`](../../cartridge_run/homebrew_scene.rs).

- Size 163,840 bytes, SHA-256
  `9cb25d09176af5b34256cc6ffc3c535cebea62193452bf8abc8350d5146732ba`.
- Source: [`src/rdpscene.c`](src/rdpscene.c) and the [`Makefile`](Makefile)
  are original Pinch64 work under GPL-3.0-or-later.

## Scene

The framebuffer is 320x240 RGBA32, so the coverage bits stay visible to the
CPU in the alpha byte. The Z buffer is 16-bit. Dithering is off in every
mode.

1. **Depth.** Two quads cover x 20..140 and y 20..100 with Z test and update.
   The red quad's depth rises linearly from 0.1 to 0.9 across x. The green
   quad, drawn second, falls from 0.9 to 0.1.
2. **Coverage.** One antialiased triangle (`AA_STANDARD`) has corners
   (180, 20.5), (300, 20.5) and (240, 100.5). It is drawn over a background
   whose alpha, and so whose stored coverage, is 0.
3. **Filtering.** An 8x8 RGBA16 texture has columns that step 4 in 5-bit
   value, and every row is the same. It is drawn with `FILTER_BILINEAR` over
   x 20..140, with S running from 0.5 to 6.5 and T held constant.

## Build

The ROM was built and rebuilt byte for byte with:

- libdragon [`e356bf3f56f7afbf7e5246329562f145965cfdfc`](https://github.com/DragonMinded/libdragon/tree/e356bf3f56f7afbf7e5246329562f145965cfdfc) (trunk), installed
  with `make install tools-install`. This is the same revision as the core's
  [IPL3 fixtures](../../../../pinch64-core/tests/fixtures/README.md).
- The libdragon toolchain package `gcc-toolchain-mips64`
  `16.2.0.34909605681`: GCC 16.2.0, binutils 2.45 and newlib
  4.4.0.20231231, the versions named in libdragon's
  `tools/build-toolchain.sh`. That script builds newlib unpatched from
  [`newlib-4.4.0.20231231.tar.gz`](https://sourceware.org/pub/newlib/newlib-4.4.0.20231231.tar.gz).
- `N64_INST=/opt/libdragon`. The ROM's symbol table records header paths
  under `N64_INST`, so another install prefix changes the bytes.

To rebuild, run this from a copy of this directory:

```sh
N64_INST=/opt/libdragon PATH=/opt/libdragon/bin:$PATH make
```

Test runs need only the checked-in ROM.

## Licenses and notices

The ROM links code from three sources besides the Pinch64 source:

- **libdragon** (Unlicense; [license text](../../../../pinch64-core/tests/fixtures/libdragon-ipl3-LICENSE.txt)).
  This covers its IPL3, runtime (including libcart and `libdragonsys.a`),
  `rdpq` and the RSP microcode. The linked library objects also include
  ChaN's FatFs (`ff`, `ffunicode`). Its license asks only that source
  redistributions keep its notice. They also include UNFLoader's `usb.c`
  ([WTFPL](https://github.com/buu342/N64-UNFLoader/blob/master/LICENSE)).
- **newlib 4.4.0.20231231**: 121 objects of `libc.a` (stdio, `malloc`,
  string, time and locale functions) and `floor` and `floorf` from `libm.a`.
  Most carry permissive notices collected in newlib's
  [`COPYING.NEWLIB`](COPYING.NEWLIB). That file is copied here unchanged from
  the release tarball (tarball SHA-256
  `0c166a39e1bf0951dfafcd68949fe0e4b6d3658081d6282f39aeefc6310f2f13`).
  The MIPS `memcpy`, `memset` and `strcmp` (BSD-3-Clause, MIPS Technologies
  and Imagination Technologies) and `funopen` (Eric Blake) carry notices
  that file lacks, and `strlcpy` and `locale` carry holder lines or years
  that differ from it. [`NOTICE-newlib-extra.txt`](NOTICE-newlib-extra.txt)
  copies them verbatim from their sources.
- **GCC 16.2.0**: `crti.o`, `crtbegin.o` and the matching end files, under
  the GCC Runtime Library Exception. That exception allows the combined
  binary under any license. No `libgcc.a` member is linked.

The member list comes from the linker map (`build/rdpscene.map`) of the
build above. The combination is GPL-3.0-or-later.

## Expectations

The test derives every expected value from the scene's geometry and the
Programming Manual's rules, except the scanout placement described below.
None comes from a renderer's output. The RDP evaluates Z and S at a pixel's
integer x, not at its center, and the formulas below use that.

- **Depth.** The planes cross at x = 80, about 29 pixels from where each
  quad's diagonal seam crosses row 40, the row the guest reads. Pixels 20..=79 are red and 81..=139 are green.
  At x = 80 the planes tie, so either color may win there. Pixels 19 and 140
  keep the clear values, because the left edge is inclusive and the right
  edge is exclusive. Each stored Z decodes, through the manual's 14-bit
  float, to between 10 below and 1 above `min(zA, zB) * 0x7fff`. Decoding
  floors by up to one float step, which is 8 at exponent 0. libdragon
  truncates each vertex Z to an integer, which costs up to 1 more. The RDP's
  fixed-point setup and stepping can move it by about 1 either way.
- **Coverage.** The top edge lies on a half pixel, so it covers 2 of the 4
  subscanlines in row 20. That is 4 of 8 samples, wherever the sample x
  positions fall. Clamp over memory coverage 0 stores 4, and a fully covered
  pixel stores 7. Clamp adds the memory coverage only when the pixel is
  blended, which antialiasing does for a partly covered pixel. An unblended
  pixel would store `cvg - 1`, which is 3. RGBA32 stores coverage in alpha
  bits 7:5. The test reads
  row 20 at x 182..=297 and row 21 at x 182..=297, away from the slanted
  edges, which cross the left and right ends of those rows.
- **Filtering.** T is constant, so both halves of the RDP's 3-texel filter
  reduce to linear interpolation in S. The output is `33 * S(x)` on the
  8-bit scale, because a 5-bit value `4i` widens to `33i`. The 5-bit S
  fraction floors by up to 33/32 and the filter rounds by up to 1/2. The
  setup and edge walk can also be one fraction step, 33/32, off either way,
  so the test allows 2.6 below and 1.6 above on rows 149 and 150. S steps 1.6 fraction steps
  per pixel, so the output must also rise at every pixel. Point sampling
  would instead give runs of 20 equal pixels.

The scanout probes compare the VI output with the pixels the guest read
back. They use the placement measured on this mode in Pinch64, twice as wide
and one line lower, so they check consistency rather than an independent
placement.

The antialiased edge color is checked only as lying between the triangle
and background colors. Its exact value follows the blender's normalization
by `a + b`, as angrylion-rdp-plus writes it, and that source is related to
paraLLEl-RDP.
