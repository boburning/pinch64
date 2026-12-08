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

## libdragon production IPL3 LZ4 ELF

`libdragon-ipl3-lz4.elf` is the 632-byte output of the pinned libdragon
`n64elfcompress -c 1` tool. SHA-256 is
`81e46e8087bff6b47bf9810adc0cecb00b99582e3e5928729d4e0c68c5c17a99`.
It contains the 448-byte upstream MIPS LZ4 decoder and a 64-byte compressed
segment. The uncompressed 1,536-byte segment is Pinch64-authored. The
production IPL3 test builds its expected bytes from the guest words,
repeated pattern, and trailer. It appends the ELF to the existing
production image and verifies the complete decoded segment and the guest
store at the ELF entry.

For regeneration, use the ELF32 headers in `production_ipl3_rom` with
the 384 words in `production_ipl3_compressed_payload`.
The uncompressed ELF SHA-256 is
`e7e005e367b94cc2f353ab36fa9c41b04d814c87625935d42cc2d7fca9f96b8f`.
Build `n64elfcompress` with libdragon's `tools/Makefile`. This fixture used
GNU binutils 2.44. Preprocess the unchanged `src/compress/*_dec_fast.S`
files for LZ4, aPLib and Shrinkler with
`cc -E -P -x assembler-with-cpp`, assemble with
`mips-linux-gnu-as -EB -mips3 -32`, and extract only the corresponding
`.text.decompress_*_full_fast` section with
`mips-linux-gnu-objcopy -O binary --only-section` for each level's
`tools/common/mips_decomp_l*.bin` target before building the host tool.
The LZ4 decoder SHA-256 is
`eb0dad405a6491154b4d91829c319fd39dc8a9a41034d4e3e06879403beabe83`.
Run `n64elfcompress -c 1 -o <output-directory> <uncompressed-elf>`.
The toolchain and compressor are fixture-generation inputs. Test runs
use the checked-in ELF.
[Pinned decoder](https://github.com/DragonMinded/libdragon/blob/e356bf3f56f7afbf7e5246329562f145965cfdfc/src/compress/lz4_dec_fast.S) ·
[Pinned tools Makefile](https://github.com/DragonMinded/libdragon/blob/e356bf3f56f7afbf7e5246329562f145965cfdfc/tools/Makefile) ·
[Decoder Unlicense](libdragon-ipl3-LICENSE.txt)

## libdragon production IPL3 aPLib ELF

`libdragon-ipl3-aplib.elf` is the 848-byte output of the same pinned
`n64elfcompress` build with `-c 2` and the same uncompressed ELF.
SHA-256 is `0021ca71f5c5686942fbc3b1232d38f318d71a50aadd9db5d6d272bc70a23723`.
It contains the 672-byte MIPS aPLib decoder at offset `0x74` and the
54-byte compressed segment at `0x318`. The decoder SHA-256 is
`20e46b1f7cc3e3a58934142aaaccbba3021f787990e48cdc62697ed90a8d40a1`.
The pinned C decoder independently decoded the segment to all 1,536
authored bytes. The cartridge test restores while the guest assembly
decoder is polling PI_STATUS and the staging region is still empty.
Both continuations must decode the full payload and execute its store.
The generation and comparison tools remain outside the test build.
[Pinned assembly decoder](https://github.com/DragonMinded/libdragon/blob/e356bf3f56f7afbf7e5246329562f145965cfdfc/src/compress/aplib_dec_fast.S) ·
[Pinned C decoder](https://github.com/DragonMinded/libdragon/blob/e356bf3f56f7afbf7e5246329562f145965cfdfc/src/compress/aplib_dec.c) ·
[Decoder Unlicense](libdragon-ipl3-LICENSE.txt)

## libdragon production IPL3 Shrinkler ELF

`libdragon-ipl3-shrinkler.elf` is the 784-byte output of the pinned
`n64elfcompress` build with `-c 3` and the same uncompressed ELF as above.
SHA-256 is `18cc0ee9fee0eb39a3e9eae6dcc4f0d248f8556a50161997932ce03c0127f9b2`.
It contains the 608-byte MIPS decoder at offset `0x74` and the 51-byte
compressed segment at `0x2d8`. The decoder SHA-256 is
`28b97eaf172aa6bd7eb7e66ad991c14c30b2d866f415c85b223ea68cb5b063a1`.
The pinned C decoder produced all 1,536 authored bytes. The cartridge
test checkpoints the assembly decoder after a match copy while its stack
contexts and partially decoded bytes remain in the guest cache. Both
continuations must decode the full payload and run its entry store.
[Assembly decoder](https://github.com/DragonMinded/libdragon/blob/e356bf3f56f7afbf7e5246329562f145965cfdfc/src/compress/shrinkler_dec_fast.S) ·
[C decoder](https://github.com/DragonMinded/libdragon/blob/e356bf3f56f7afbf7e5246329562f145965cfdfc/src/compress/shrinkler_dec.c) ·
[Decoder Unlicense](libdragon-ipl3-LICENSE.txt)
