# libdragon SummerCart64 USB log

`usblog.z64` is a small homebrew cartridge for
[M6-13](https://github.com/boburning/pinch64/issues/404). It starts
libdragon's USB log with `debug_init_usblog()`, which looks for a flashcart,
finds the SummerCart64 board and sends an UNFLoader heartbeat. It then sends
five `debugf` lines as text packets and waits forever:

```text
P64-USB start
P64-USB line 0
P64-USB line 1
P64-USB line 2
P64-USB done
```

For each packet, libdragon's `usb_sc64_write` enables ROM write, copies the
bytes to SDRAM at `0x13800000` by PI DMA, restores ROM write, sends
USB_WRITE and polls USB_WRITE_STATUS. The test is `homebrew_usb` in
[`cartridge_run`](../../cartridge_run/homebrew_usb.rs). Without the board,
the driver finds no USB port and the program sends nothing.

- `usblog.z64`: 131,072 bytes, SHA-256
  `68c4662fcb9c833daa67acffcd548e1d827bf32c89582591e5a299bafcb08251`.
- Source: [`src/usb_log.c`](src/usb_log.c) and the [`Makefile`](Makefile)
  are original Pinch64 work under GPL-3.0-or-later.

## Use

Any raw SD card image attaches the board; the program does not read it.

```sh
truncate -s 512 card.img
pinch64 cartridge boot --instruction-budget 4000000 --sd-card card.img usblog.z64
```

The report lists six packets, one of them not text (the heartbeat), and
the five lines above as the USB text.

## Build

The ROM was built and rebuilt byte for byte, in different directories, with
the same SDK as [libdragon RDP scene](../libdragon-rdp-scene/README.md):
libdragon `e356bf3f56f7afbf7e5246329562f145965cfdfc` installed with
`make install tools-install`, the toolchain package `gcc-toolchain-mips64`
`16.2.0.34909605681`, and `N64_INST=/opt/libdragon`. From a copy of this
directory:

```sh
N64_INST=/opt/libdragon PATH=/opt/libdragon/bin:$PATH make
```

Tests need only the checked-in ROM.

## Licenses and notices

The ROM links libdragon objects (including UNFLoader's `usb.c`), the same
121 newlib `libc.a` objects as the [crash fixture](../libdragon-crash/README.md#licenses-and-notices)
and the same GCC start and end files as the
[RDP scene](../libdragon-rdp-scene/README.md#licenses-and-notices). It
links no `libm.a` object. That fixture's [`COPYING.NEWLIB`](../libdragon-rdp-scene/COPYING.NEWLIB)
and [`NOTICE-newlib-extra.txt`](../libdragon-rdp-scene/NOTICE-newlib-extra.txt)
cover these newlib objects too. The member list comes from the linker map
(`build/usblog.map`). The combination is GPL-3.0-or-later.
