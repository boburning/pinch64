# Generated paraLLEl-RDP shader bank

These headers contain generated SPIR-V. Rebuild them from the recorded inputs.
The default bank is `slangmosh.hpp`.

It was produced by Granite's `slangmosh` at
`cf71dee71fb00110749a9a3fcbd87b0297e49b6a` from paraLLEl-RDP
`1cecd042b2619bc505c12bfdc713808386f2b54d` with
[`binning-start-x.patch`](binning-start-x.patch),
[`cycle1-texel1.patch`](cycle1-texel1.patch),
[`vi-deinterlace-rounding.patch`](vi-deinterlace-rounding.patch),
[`one-cycle-lod.patch`](one-cycle-lod.patch),
[`vi-unanswered-rdram.patch`](vi-unanswered-rdram.patch) and the
[`SPIRV-Tools optimizer fix`](spirv-tools-storage-only-constants.patch) applied
(`parallel-rdp/shaders/slangmosh.json`, `--strip -O --namespace RDP`). Its
SHA-256 is `d3e99b8ca44405d260c031a91917fd5da077b4c520089d3f6546548f685dab01`.
It was generated twice with CMake 3.28.3 and GCC 13.3.0, byte for byte, after
the same build reproduced the previous bank (`feb73e0c…`, without
`vi-unanswered-rdram.patch`).
The optimizer fix preserves legal conversions in two ubershader variants,
two depth blend variants and the upscaled-domain resolve shader. It also
renumbers IDs in one rasterizer variant. The bank retains its previous
Vulkan capabilities and reflection data.

The inputs are paraLLEl-RDP's GLSL shaders (MIT, Copyright (c) 2020 Themaister)
and Granite's shader include files (MIT, Copyright (c) 2017-2023 Hans-Kristian
Arntzen). Their notices accompany the bank in
[LICENSE-parallel-rdp](LICENSE-parallel-rdp) and
[LICENSE-Granite](LICENSE-Granite), copied from the export's `LICENSE` and
Granite's `LICENSE` at the revisions above.
The optimizer patch carries the
[SPIRV-Tools Apache-2.0 license](LICENSE-SPIRV-Tools).
The reproduction steps and the reason this file replaces the export's own bank
are in [docs/DEPENDENCIES.md](../../../docs/DEPENDENCIES.md#parallel-rdp-integration).
Regenerate it whenever the paraLLEl-RDP pin changes.

## Android storage32

An Android build of `pinch64-rdp` with the `android-storage32` feature
normally uses `storage32.hpp`. It targets the [early Android proof](https://github.com/boburning/pinch64/issues/12)
at native scale. The default bank still needs narrow storage. Each build
embeds one bank. There is no runtime retry or driver substitution.

[storage32.patch](storage32.patch) adapts Joey's paraLLEl-RDP changes for
[packed bytes](https://github.com/JoeysRetroHandhelds/joey64-core/commit/cc1ff25b09bde98d474713aba9b9db50ef4f5400),
[packed halfwords](https://github.com/JoeysRetroHandhelds/joey64-core/commit/2d6568d23c35b3a6b5ed552366a53c6c9872ab91)
and [atomic TMEM reads](https://github.com/JoeysRetroHandhelds/joey64-core/commit/116f35d2c223e225c3e73c18fd917238a537a2a9).
The [renderer](https://github.com/JoeysRetroHandhelds/joey64-core/blob/116f35d2c223e225c3e73c18fd917238a537a2a9/mupen64plus-video-paraLLEl/parallel-rdp/LICENSE)
retains the Themaister MIT notice above. The [containing project](https://github.com/JoeysRetroHandhelds/joey64-core/blob/116f35d2c223e225c3e73c18fd917238a537a2a9/README.md#L79)
declares GPL-2.0-or-later. Keep this attribution with the source. The
generated header comes from the Pinch64 inputs and fixes.

- Keep the little-endian setup, RDRAM and 4096-byte TMEM layouts. Extract
  fields from words, sign-extending the signed lanes. For shared writable
  words, use atomic reads and retry a failed compare/exchange against the
  returned word. A plain read racing a neighbor's store can lose a lane.
- The [matching native patch](../native/storage32.patch) gives coverage
  and shade alpha separate four-byte slots and keeps negative coverage
  sentinels. A hidden RDRAM slot widens to one word initialized to 3.
  Host transfers, dumps and the machine still use one byte per halfword.
  The extra allocation at 1× is 12 MiB for shaded tiles and 6 or 12 MiB
  for hidden memory on a 4 or 8 MiB machine.
- Both small-type resolver keys share 32-bit instructions. The 37 requests
  use 28 distinct modules with the same reflection per request as the default
  bank. Select the 32-lane tile binner and 32-bit arithmetic. On the system
  Adreno 640 driver, subgroup binning left both a fill and a copy untouched
  in the rasterizer path. Synchronous specialization alone did not fix the
  fill. The fixed variant passed both checks.

After reproducing the default bank with the
[shared generator](../../../docs/DEPENDENCIES.md#parallel-rdp-integration),
continue in that disposable directory. Keep the five Pinch64 shader patches
and the SPIRV-Tools fix in place.

```sh
git -C parallel-rdp apply --whitespace=error-all "$Pinch64ShaderInputs/storage32.patch"
(cd parallel-rdp && ../build/Granite/slangmosh/slangmosh --strip -O \
  --namespace RDP parallel-rdp/shaders/slangmosh.json --output ../storage32.hpp)
sha256sum storage32.hpp
cmp storage32.hpp "$Pinch64ShaderInputs/storage32.hpp"
```

Two generations with the same pinned tool and a fresh patch application
gave SHA-256 `924fee08483c3592f449b01c75e6969ccce57141c5c3b9c145136306d4401dac`.
The build checks the selected bank hash. On a generator or shader update
recheck the banks, native sizes, data layouts, capabilities and
[device effects](../../../docs/GRAPHICS_STRATEGY.md#android-storage32-checks).

### Android developer comparison

For the [#12](https://github.com/boburning/pinch64/issues/12)
[D35](../../../docs/DECISIONS.md#d35-delivery-boundaries) experiment,
prefix the Android storage32 build command with
`PINCH64_ANDROID_SHADER_TRIAL=1`. Unset it to build the control again.
Check the renderer profile for the selected digest in each run. The
switch has no effect on the default narrow-storage path.

[storage32-trial.patch](storage32-trial.patch) changes two shader sources
after applying `storage32.patch`. The same generator, licenses and native
layout apply. The endpoints of each segment use `2^20 / n` for `n` from
64 to 128, rounded to the nearest integer except at 70 where the pinned
table rounds down. Interpolating the positive values and shifting down
keeps the table's floor for a negative slope. The point samples in
[`triangle.rs`](../tests/triangle.rs) put one-unit changes on opposite
sides of texel boundaries.

For a texture upload, one invocation now updates both halfwords of a
32-bit TMEM word. It still applies the uploads in order, records the
initial word and each intermediate instance, and writes the final word
once. The other invocations never write that word.

Continue in the same generator checkout after comparing `storage32.hpp`.
Two runs with CMake 3.28.3 and GCC 13.3.0 reproduced
`03bf8ced80816c33764b9d7091434fb4ef848691861993755198cc031ddd6e90`.

```sh
git -C parallel-rdp apply --whitespace=error-all "$Pinch64ShaderInputs/storage32-trial.patch"
(cd parallel-rdp && ../build/Granite/slangmosh/slangmosh --strip -O \
  --namespace RDP parallel-rdp/shaders/slangmosh.json --output ../storage32-trial.hpp)
sha256sum storage32-trial.hpp
cmp storage32-trial.hpp "$Pinch64ShaderInputs/storage32-trial.hpp"
```

### Check the Android rasterizer trial

The [build switch](../../../android/README.md#reading-a-run) uses the same
storage32 trial bank. For a full 1× specialization with an 8×8 workgroup,
the driver gets a copy of the rasterizer with eight scalar constants.
The copy keeps the IDs and `WorkgroupSize` composite. The other shader
instructions stay unchanged.

On x86-64 Linux with GCC and `ANDROID_NDK_HOME` set to the pinned NDK,
run this from the repository root. The [test](../tests/support/literal-rasterizer.cpp)
simulates driver selection, cleanup, device loss and fallback.
Compare the bytes for the sample values, including high bits, with the
NDK optimizer's result. Repeat the [device cases](../../../docs/GRAPHICS_STRATEGY.md#android-storage32-checks)
to exercise actual pipelines.

```sh
set -eu
work=$(mktemp -d)
rdp=crates/pinch64-rdp
vendor=third_party/parallel-rdp-standalone
tools="$ANDROID_NDK_HOME/shader-tools/linux-x86_64"
c++ -std=c++17 -Wall -Wextra -Werror -O1 -g -no-pie \
  -fsanitize=address,undefined -fno-sanitize-recover=all \
  -I"$vendor/vulkan-headers/include" -I"$vendor/parallel-rdp" -I"$vendor/util" \
  -I"$rdp/native" -I"$rdp/generated" "$rdp/tests/support/literal-rasterizer.cpp" \
  -o "$work/literal"
"$work/literal" source >"$work/input.spv"
"$work/literal" >"$work/result.spv"
"$tools/spirv-opt" --target-env=vulkan1.1 --set-spec-const-default-value \
  "0:8 1:8 2:1073741824 3:-1 4:123 5:456 6:789 7:-2147483648" \
  --freeze-spec-const "$work/input.spv" -o "$work/reference.spv"
cmp "$work/reference.spv" "$work/result.spv"
"$tools/spirv-val" --target-env vulkan1.1 "$work/result.spv"
rm "$work"/literal "$work"/input.spv "$work"/reference.spv "$work"/result.spv
rmdir "$work"
```

## Validate the banks

With Khronos `spirv-val` from SPIRV-Tools or the Vulkan SDK on `PATH`, run
the [checks](../../pinch64-conformance/src/shader.rs) from the Pinch64
root. Each storage32 check also needs `spirv-dis`. It compares the resolver
and each reflection record
against the default bank, checks the capability set and rejects arithmetic
types of other widths.

```sh
cargo xtask conformance shader-bank
cargo xtask conformance shader-bank --storage32 crates/pinch64-rdp/generated/storage32.hpp
cargo xtask conformance shader-bank --storage32 crates/pinch64-rdp/generated/storage32-trial.hpp
```

Pass a generated header as an argument to check a candidate before replacing
the committed bank. The command validates every module referenced by the
generated header under Vulkan 1.1 rules. It prints each failed shader and its
word offset, then exits with failure if any module fails or the references do
not cover the bank. SPIRV-Tools 2025.1 validates all 37 modules under the
Vulkan 1.1 target. Follow the
[Vulkan validation workflow](../../../docs/DEVELOPMENT.md#vulkan-validation-and-capture)
to compare errors on the actual renderer path.
