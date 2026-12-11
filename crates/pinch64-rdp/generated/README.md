# Generated paraLLEl-RDP shader bank

`slangmosh.hpp` is generated SPIR-V, not hand-written source. Do not edit it.

It was produced by Granite's `slangmosh` at
`cf71dee71fb00110749a9a3fcbd87b0297e49b6a` from paraLLEl-RDP
`1cecd042b2619bc505c12bfdc713808386f2b54d` with
[`binning-start-x.patch`](binning-start-x.patch) applied
(`parallel-rdp/shaders/slangmosh.json`, `--strip -O --namespace RDP`). Its
SHA-256 is `a3c07b12de84698eddc616da6378d69787af681397b56231f8b98743abf0e606`.
With CMake 3.28.3 and GCC 13.3.0, the unpatched source reproduced the previous
bank byte for byte. Two generations with the patch reproduced the current
bank, changing the eight `tile_binning_combined` modules and preserving the
other modules and reflection data.

The inputs are paraLLEl-RDP's GLSL shaders (MIT, Copyright (c) 2020 Themaister)
and Granite's shader include files (MIT, Copyright (c) 2017-2023 Hans-Kristian
Arntzen). Their notices accompany the bank in
[LICENSE-parallel-rdp](LICENSE-parallel-rdp) and
[LICENSE-Granite](LICENSE-Granite), copied from the export's `LICENSE` and
Granite's `LICENSE` at the revisions above.
The reproduction steps and the reason this file replaces the export's own bank
are in [docs/DEPENDENCIES.md](../../../docs/DEPENDENCIES.md#parallel-rdp-integration).
Regenerate it whenever the paraLLEl-RDP pin changes.
