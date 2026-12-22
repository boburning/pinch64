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
- Source: [`src/overlay.c`](src/overlay.c) and the [`Makefile`](Makefile)
  are original Pinch64 work under GPL-3.0-or-later.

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
