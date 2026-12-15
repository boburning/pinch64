# Generated paraLLEl-RDP shader bank

`slangmosh.hpp` is generated SPIR-V, not hand-written source. Do not edit it.

It was produced by Granite's `slangmosh` at
`cf71dee71fb00110749a9a3fcbd87b0297e49b6a` from paraLLEl-RDP
`1cecd042b2619bc505c12bfdc713808386f2b54d` with
[`binning-start-x.patch`](binning-start-x.patch),
[`cycle1-texel1.patch`](cycle1-texel1.patch),
[`vi-deinterlace-rounding.patch`](vi-deinterlace-rounding.patch) and the
[`SPIRV-Tools optimizer fix`](spirv-tools-storage-only-constants.patch) applied
(`parallel-rdp/shaders/slangmosh.json`, `--strip -O --namespace RDP`). Its
SHA-256 is `dc45ce0c1f5a998a03f989837c0ae0baa4fe48d59ba7f5050d7426b69ee6da5c`.
It was generated with CMake 3.28.3 and GCC 13.3.0, after the same build
reproduced the previous bank (`fd7ea752…`, without
`vi-deinterlace-rounding.patch`) byte for byte. Only the `vi_deinterlace`
fragment module differs from that bank.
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

## Validate the bank

With Python 3 and Khronos `spirv-val` from SPIRV-Tools or the Vulkan SDK on
`PATH`, run the check from the repository root.

```sh
python3 tools/graphics/validate_shader_bank.py
```

Pass a generated header as an argument to check a candidate before replacing
the committed bank. The command validates every module referenced by the
generated header under Vulkan 1.1 rules. It prints each failed shader and its
word offset, then exits with failure if any module fails or the references do
not cover the bank. SPIRV-Tools 2025.1 validates all 37 modules under the
Vulkan 1.1 target. Follow the
[Vulkan validation workflow](../../../docs/DEVELOPMENT.md#vulkan-validation-and-capture)
to compare errors on the actual renderer path.
