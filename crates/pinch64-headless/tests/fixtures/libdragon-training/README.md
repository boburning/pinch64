# libdragon training scene

`training.z64` is a small homebrew cartridge that keeps the emulator busy
the way a 3D game does. The [player packager](../../../../../tools/package/README.md)
runs it to train profile-guided builds, because the generated benchmark
images draw nothing.

- Size 180,224 bytes, SHA-256
  `4feb7b4daf540c0c97aa00c8c156c9ed4a9e79d375d60515340cf4cc74166bb7`.
- Source: [`src/training.c`](src/training.c) and the [`Makefile`](Makefile)
  are original Pinch64 work under GPL-3.0-or-later.

## Scene

Every frame, the CPU moves six spheres and tests them for collisions,
transforms and lights their vertices in floating point and culls the
triangles that face away. libdragon's `rdpq` microcode turns the others into
RDP triangles: shaded or bilinear-filtered and perspective-correct, all with
the Z buffer and antialiasing, one of them translucent. Forty small textured
rectangles follow, as an overlay would. The RSP mixes four waveforms that
the CPU generates. The program never ends and never reads a pixel back.
Every 10 frames it prints `FRAME n` on IS-Viewer.

The test `homebrew_training` in
[`cartridge_run`](../../cartridge_run/homebrew_training.rs) checks that it
draws and that `--discard-draws` changes neither its timing nor its sound.
The picture itself is no reference for anything.

## Build

The ROM was built and rebuilt byte for byte, in different directories,
with the same SDK as [libdragon RDP scene](../libdragon-rdp-scene/README.md):
libdragon `e356bf3f56f7afbf7e5246329562f145965cfdfc` installed with
`make install tools-install`, the toolchain package `gcc-toolchain-mips64`
`16.2.0.34909605681`, and `N64_INST=/opt/libdragon`. From a copy of this
directory:

```sh
N64_INST=/opt/libdragon PATH=/opt/libdragon/bin:$PATH make
```

Tests and training need only the checked-in ROM.

## Licenses and notices

The ROM links what the
[RDP scene](../libdragon-rdp-scene/README.md#licenses-and-notices) links,
by the archive member lists in the two builds' linker maps, plus libdragon's
`audio`, `mixer`, `rsp_mixer` and `samplebuffer` (Unlicense) and newlib's
`ceilf` from `libm.a`. That fixture's
[`COPYING.NEWLIB`](../libdragon-rdp-scene/COPYING.NEWLIB) and
[`NOTICE-newlib-extra.txt`](../libdragon-rdp-scene/NOTICE-newlib-extra.txt)
cover these newlib objects too. The combination is GPL-3.0-or-later.
