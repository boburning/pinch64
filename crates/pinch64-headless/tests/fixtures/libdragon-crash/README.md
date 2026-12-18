# libdragon crash

`crash.z64` is a small homebrew cartridge that fails on purpose for
[M6-22](https://github.com/boburning/pinch64/issues/422). After it prints
`P64-CRASH start` on IS-Viewer, `store_result` stores through a null
pointer. `crash.elf` is the same build's ELF without DWARF, for
`cartridge boot --symbols`. The test is `homebrew_crash` in
[`cartridge_run`](../../cartridge_run/homebrew_crash.rs).

- `crash.z64`: 131,072 bytes, SHA-256
  `86d25f352a166c2b3a1c2a194668be38888bd7cf48becdaa03399776fef0c8a8`.
- `crash.elf`: 138,964 bytes, SHA-256
  `d26513bfad35573a20e86913fa2411c205fc3d574570cb3e7da8bc04ed572403`.
- Source: [`src/crash.c`](src/crash.c) and the [`Makefile`](Makefile)
  are original Pinch64 work under GPL-3.0-or-later.

## Use

```sh
pinch64 cartridge run --fields 10 --is-viewer crash.z64
pinch64 cartridge boot --instruction-budget 4000000 --symbols crash.elf crash.z64
```

The run continues into libdragon's exception handler. It prints the
faulting PC `8000E9C0`, the registers and a backtrace that starts with
`store_result+0x0 (src/crash.c:10)`. libdragon builds that backtrace from
the symbol table it places in the ROM. The boot stops when the TLB miss is
delivered, with `tlb_fault_delivered` and `Miss, Store at 0x0000000000000000`. It names
the exception PC `store_result+0x0` from `crash.elf` and reports it as
verified, because the function's bytes in the ELF equal guest RDRAM.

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

The ROM and ELF link the same libdragon objects (including FatFs and
UNFLoader's `usb.c`), the same 121 newlib `libc.a` objects and the same
GCC start and end files as the
[RDP scene](../libdragon-rdp-scene/README.md#licenses-and-notices). They
link no `libm.a` object. That fixture's [`COPYING.NEWLIB`](../libdragon-rdp-scene/COPYING.NEWLIB)
and [`NOTICE-newlib-extra.txt`](../libdragon-rdp-scene/NOTICE-newlib-extra.txt)
cover these newlib objects too. The member list comes from the linker map
(`build/crash.map`). The combination is GPL-3.0-or-later.
