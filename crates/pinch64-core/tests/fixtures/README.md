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
