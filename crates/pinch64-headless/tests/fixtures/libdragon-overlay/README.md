# libdragon overlay

`overlay.z64` is a small homebrew cartridge for
[M6-22](https://github.com/boburning/pinch64/issues/422) that loads code
over a function it already ran, as an overlay loader does. It runs `slot`
(`jr $ra` with `li $v0, 1`), copies the two words of `replacement`
(`li $v0, 2`) over it, writes back the data cache and invalidates the
instruction cache, and runs `slot` again. It prints both results on
IS-Viewer. `overlay.elf` is the same build's ELF without DWARF, for
`--symbols`. The test is `homebrew_overlay` in
[`cartridge_run`](../../cartridge_run/homebrew_overlay.rs).

- `overlay.z64`: 131,072 bytes, SHA-256
  `bdb794689cbcd3bd1b7767745ddd1195167eab708e82260595f18dde954d87a7`.
- `overlay.elf`: 139,192 bytes, SHA-256
  `bed3465da1bb1b12d230665860044d8ba8262ba4f94a8757ed1253cd4320c278`.
- `patched.bps`: 54 bytes, SHA-256
  `2c63ffc506573db832cf72f83b1232d13c45aab2980ae01fed431b40e91f3ec2`. A BPS patch for
  `overlay.z64` that changes only the header: the title and an ED declaration
  of a 4 Kbit EEPROM. A short script wrote it from the format's description,
  with zlib's CRC-32 and none of Pinch64's code. Its result has SHA-256
  `a527865b0c2ef69f5c83890067ff77821ac9266354f570730bd915a753efd8fe`.
- `flips.bps`: 72 bytes, SHA-256
  `334a3277c1e4a305be9411b2263ac7a5e886a7b7e172437e118146a444be58b8`. A BPS
  patch for `overlay.z64` that an independent tool wrote, see
  [below](#the-flips-patch). Its result has SHA-256
  `7868ff025d736c0bcb321669238b3396ac19a75c68090d2bae7c56d1909c348b`.
- Source: [`src/overlay.c`](src/overlay.c) and the [`Makefile`](Makefile)
  are original Pinch64 work under GPL-3.0-or-later.
  Both patches hold only original Pinch64 bytes, under the same license. No
  Flips code is in them.

## Use

```sh
pinch64 cartridge run --fields 10 --is-viewer --symbols overlay.elf \
  --code-record record.jsonl overlay.z64
```

The guest prints `P64-OVERLAY slot 0x8000e9c0 returns 1` and then
`P64-OVERLAY loaded, slot returns 2`. The record holds two fills of the
line at `0x0000E9C0`: the ELF's code first, then the loaded code.
`symbols.fills.first_differs` names the second fill at `slot+0x4`, with the
guest ticks of that fill. `symbols.code` reports `slot` as the one function
whose bytes differ at the stop.

## Build

Both files were built and rebuilt byte for byte, in different directories,
with the same SDK as [libdragon RDP scene](../libdragon-rdp-scene/README.md):
libdragon `e356bf3f56f7afbf7e5246329562f145965cfdfc` installed with
`make install tools-install`, the toolchain package `gcc-toolchain-mips64`
`16.2.0.34909605681`, and `N64_INST=/opt/libdragon`. From a copy of this
directory:

```sh
N64_INST=/opt/libdragon PATH=/opt/libdragon/bin:$PATH make
```

Tests need only the checked-in files.

## Licenses and notices

The ROM and ELF link the same libdragon objects, newlib `libc.a` members
and GCC start and end files as the
[libdragon crash fixture](../libdragon-crash/README.md#licenses-and-notices):
the archive member lists in the two builds' linker maps are identical.
They link no `libm.a` object. The RDP scene's
[`COPYING.NEWLIB`](../libdragon-rdp-scene/COPYING.NEWLIB) and
[`NOTICE-newlib-extra.txt`](../libdragon-rdp-scene/NOTICE-newlib-extra.txt)
cover these newlib objects too. The combination is GPL-3.0-or-later.

## The Flips patch

[Flips](https://github.com/Alcaro/Flips) wrote `flips.bps` on 22 December 2026.
Its command-line program (`Floating IPS v1.40-pre`, GPL-3.0) was built with
`-DFLIPS_CLI` from the unmodified C++ sources in the
[`flips-sys` 0.2.1](https://crates.io/crates/flips-sys/0.2.1) package, whose
archive has SHA-256
`a94ef748d415468398ffd0f9f938f371c1a4df24dd2124435958cea9bff3f06e`. The tool
isn't part of this repository, a dependency or needed for any check.

The patch's target was `overlay.z64` with three changes:

1. The one `loaded` in the file, which the second line of output prints, is
   `edited`.
2. The 1,024 original bytes from `0x12700` are repeated at `0x1F000`, in the
   zeros that end the file.
3. `Pinch64 patch fixture. ` (with its final space) follows 40 times from
   `0x1F400`.

```sh
flips --create --bps-delta --exact overlay.z64 target.z64 flips.bps
```

The program doesn't read the second and third changes. They are there so that
Flips uses all four BPS actions: SourceRead, TargetRead, SourceCopy and
TargetCopy, the last also over bytes it is still writing. Flips applied its
patch to `overlay.z64` and gave the target back exactly.
