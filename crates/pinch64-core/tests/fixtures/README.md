## libdragon IPL3 compatibility image

`libdragon-ipl3-compat.z64` is the unchanged 4,096-byte
`boot/bin/ipl3_compat.z64` from libdragon commit
`e356bf3f56f7afbf7e5246329562f145965cfdfc`. Its Git blob is
`622270face29a2898b882479ec19d66d1af98e0d` and SHA-256 is
`f522db2e31a701f82597f399e76d55c9487760d015aff9d90176b463ae39a068`.
The fixture exercises the CIC-6102 checksum and the first guest IPL3
instructions. It contains no application or game payload.
[Upstream binary and source](https://github.com/DragonMinded/libdragon/tree/e356bf3f56f7afbf7e5246329562f145965cfdfc/boot)

The fixture uses the published libdragon artifact as a test input. Test
runs need neither libdragon nor a MIPS toolchain. Libdragon builds the
compatibility image in its `boot` directory with `make COMPAT=1` and its
MIPS GCC, assembler and objcopy toolchain. Fetching the pinned blob
reproduces the signed fixture used by Pinch64, including its IPL2
checksum. Pinch64 core owns this test fixture.
[Build recipe](https://github.com/DragonMinded/libdragon/blob/e356bf3f56f7afbf7e5246329562f145965cfdfc/boot/Makefile)

Libdragon distributes this artifact under the Unlicense.
[License text](libdragon-ipl3-LICENSE.txt)

## libdragon IPL3 production image

`libdragon-ipl3-prod.z64` is the unchanged 6,344-byte
`boot/bin/ipl3_prod.z64` from the same pinned libdragon revision. Its
Git blob is `1702dfb90f9c8c624bc8f5a36c112817b85cde2c` and SHA-256 is
`7e4a1506edc288823d3cdbf5850a12e3a952b1d8ce0708cdda32e5a53c898c07`.
The guest test appends an authored MIPS ELF at a 256-byte boundary after
two empty aligned locations following the IPL3. The test builds that payload directly using the ELF32
header and program-header fields and requires only the Pinch64 Rust toolchain.
It runs the authenticated guest bootstrap through the production loader and
checks the resulting loaded and executed bytes in RDRAM.
[Upstream binary](https://github.com/DragonMinded/libdragon/blob/e356bf3f56f7afbf7e5246329562f145965cfdfc/boot/bin/ipl3_prod.z64) ·
[Loader format](https://github.com/DragonMinded/libdragon/tree/e356bf3f56f7afbf7e5246329562f145965cfdfc/boot#using-ipl3) ·
[Unlicense](libdragon-ipl3-LICENSE.txt)
