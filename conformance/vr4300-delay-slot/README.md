# VR4300 not-taken branches in jump delay slots

These original probes cover the two cases from [Pinch64 #391]. Each ROM
runs a defined ordinary control before running its nested branch. The VR4300
manual leaves the nested sequence undefined. Keep both raw results from
original hardware before using them to qualify a CPU change.

## Build

Use the installed libdragon SDK and Pinch64's Rust toolchain. The tested SDK uses
[libdragon 98154daf] and mips64-elf GCC 16.2.0. Build from the Pinch64 root with
`N64_INST` set to the SDK directory.

```sh
make -C conformance/vr4300-delay-slot
cargo xtask conformance verify-layout "$N64_INST"
```

The [verifier](../../crates/pinch64-conformance/src/layout.rs) checks the exact
`0x10800008` BEQ and `0x04910008` BGEZAL words,
their positions in the outer jump delay slots and the marked destinations.
It repacks each inspected ELF with libdragon's tools and checks the bytes at
the ELF address used by the ROM loader.
The build produces `slot-beq.z64` and `slot-bgezal.z64` in this directory.
The probe source is GPL-3.0-or-later. The SDK and boot support retain the libdragon project's terms.

## Capture on an original N64

Use freshly built ROMs. Check the SHA-256 of each flashed image against the
verifier's output and retain the flashed image hash with the result. Cold-boot
each ROM separately. Keep a photograph of the result screen or the same
`P64-SLOT` lines from IS-Viewer. If the nested test stalls, record the last
displayed status from the ordinary control.

The ordinary control expects the lexical slot and following instruction to run
once each. The inner, outer and displaced targets must remain clear. Ordinary
BEQ preserves the caller's link, while ordinary BGEZAL writes its branch address
plus eight.

The probe lets the VI present the READY screen before the nested test and masks
interrupts for the test itself. The nested row counts the lexical slot and
following instruction, the inner target, the first two words at the outer target
and the two words starting 32 bytes after the outer target.
It also reports the low 32 bits of the resulting and saved link values, the
branch address and the outer-target address. The nested result carries no
expected values. A complete result includes the ordinary and nested rows.

## Pinch64 reference scope

From this directory, run each probe with a built `pinch64` on `PATH`.

```sh
pinch64 cartridge run slot-beq.z64 --fields 12 --is-viewer --format json
pinch64 cartridge run slot-bgezal.z64 --fields 12 --is-viewer --format json
```

The [recorded runs at `d533e3d`][Recorded reference runs] stopped at the
nested branch after `P64-SLOT READY`. Since [#1400] both probes can return
from that branch. Check for a passing ordinary control, `P64-SLOT READY` and
`P64-SLOT DONE`. Use original hardware for evidence about the nested row.

[VR4300 manual, section 16.3]

[#1400]: https://github.com/boburning/pinch64/pull/1400

[Pinch64 #391]: https://github.com/boburning/pinch64/issues/391
[libdragon 98154daf]: https://github.com/n64brew/libdragon/tree/98154dafd5ac50e74ee09a5de1035d24a53f54f0
[Recorded reference runs]: https://github.com/boburning/pinch64/issues/391#issuecomment-7647722318
[VR4300 manual, section 16.3]: https://hack64.net/docs/VR43XX.pdf#page=369
