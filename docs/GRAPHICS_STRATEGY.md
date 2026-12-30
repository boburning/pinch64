# Long-term graphics architecture and portability

Use paraLLEl-RDP and its pinned Vulkan shader pipeline for the initial PC beta.
The [Slint player](../crates/pinch64-slint/README.md) and libretro use
different presentation paths. Keep earlier Qt results with their measured
builds. Qualify more devices with the same guest renderer first. Use CPU RDP
initially for focused comparison and test Apple translation before pricing
a native Metal implementation.

The [decision record](DECISIONS.md#graphics-portability) distinguishes accepted
direction, optional experiments and changes requiring owner approval. The
[implementation plan](IMPLEMENTATION_PLAN.md) owns sequencing and release
gates. [Issues](https://github.com/boburning/pinch64/issues) and [Project #3](https://github.com/users/boburning/projects/3)
own live work and acceptance.

## Current path and evidence

The [cartridge host session](ARCHITECTURE.md#cartridge-host-session) describes
the path from guest DPC commands and submitting-store memory versions through
readback, TMEM, VI and renderer reconstruction. The Rust player hands the
Slint window a completed CPU frame. The UI renderer is independent of the
guest Vulkan device. Libretro renders on
the frontend's negotiated Vulkan device and passes scanout images; without
negotiation it falls back to a core-owned device with software video delivery. Android's
direct-load diagnostic uses CPU frames. See the [player report](../crates/pinch64-player/README.md#reading-a-desktop-report),
[libretro guide](../crates/pinch64-libretro/README.md) and
[Android guide](../android/README.md) for the actual adapter paths.

| Evidence | Remaining work |
| --- | --- |
| [#544](https://github.com/boburning/pinch64/pull/544) preserves RDP/VI dither positions and the previous-blank flag. [#562](https://github.com/boburning/pinch64/issues/562) covers preserving the current session and media when rebuilding fails. The [tile-load fixture](../crates/pinch64-rdp/tests/texture.rs) checks coordinates and TMEM for empty transfers. | Cross-renderer continuation remains separate. |
| [#545](https://github.com/boburning/pinch64/pull/545) qualifies a guarded RSP draw pair with source-version checks on the tested path. [#561](https://github.com/boburning/pinch64/pull/561) extends guarded publication to texture loads. | Additional overlap depends on first-observer, read-version and old-write isolation checks. |
| [#554](https://github.com/boburning/pinch64/pull/554) fixes signed X binning and regenerates the pinned shader bank. [#30's dependency audit](https://github.com/boburning/pinch64/issues/30#issuecomment-7606126285) found no proven move to another paraLLEl-RDP lineage. | Qualify the actual runtime capabilities and preserve pin, patch and fixture provenance. The bank contains 37 SPIR-V 1.3 modules. There are 24 declarations each for 8-bit and 16-bit storage-buffer access across those modules and zero Int64 capability declarations. [Bank provenance](DEPENDENCIES.md#parallel-rdp-integration) |
| [#549](https://github.com/boburning/pinch64/pull/549) improved Qt frame wake. [#555](https://github.com/boburning/pinch64/pull/555) verified the public Qt 6.12.1 SDK in scoped workflows. [#559](https://github.com/boburning/pinch64/pull/559) removed the worker's full CPU frame copy. | Readback, Qt image copy and texture upload remain. Use the [frontend evidence](TESTING.md#frontend-integration-qualification) for measured Qt/SDL comparisons, including the WSLg compositor-input latency gap and limits of each result. |
| [#557](https://github.com/boburning/pinch64/pull/557) adds verification for locked Android Maven artifacts. | Android cartridge Vulkan, lifecycle, sustained performance and packaged deployment remain separate device evidence. |

## Architecture and safeguards

The [graphics contract](ARCHITECTURE.md#graphics-restore-and-persistence)
owns the substitution boundary. Share framed guest commands, source versions,
native effects and VI requests. Preserve canonical guest time, RDRAM, hidden
bits, TMEM, device state and unfinished effects across reference, optimized
and native-service paths. Keep backend-specific hazards, endian layouts,
subgroups, queues, staging and shader caches in the renderer integration.
Use a conservative serial publication comparison for new overlap. Retain
the bounded CPU-frame path and introduce new interfaces when a concrete
consumer needs them.

- **Restore.** Qualify same-backend continuation first. Restore failure needs
  a visible failure result at the SDL F7 caller and preservation of the
  pre-attempt confirmed session and its owned progress. A safe halt must
  prevent output and save commits from the rejected generation and allow
  recovery of confirmed progress, including bytes that were still live.
  Qualify Vulkan instance isolation wherever old and replacement renderers
  coexist. Treat cheaper same-backend
  restore, cross-renderer continuation and a persisted schema as different
  contracts. Live switching is deferred. [Rebuild failure #562](https://github.com/boburning/pinch64/issues/562) · [RDP ordering #9](https://github.com/boburning/pinch64/issues/9) · [Persistence #36](https://github.com/boburning/pinch64/issues/36)
- **Overlap and delivery.** Keep GPU completion separate from guest completion.
  Preserve the first CPU/RSP/DMA observer, including color/depth aliases,
  hidden bits and texture feedback. Bound in-flight allocations during
  blank, headless or recovery paths. Measure RDRAM import separately from
  scanout transfer. Direct image delivery needs ownership, device/queue
  compatibility and acquire/release evidence at the actual presenter.
- **Presentation and enhancements.** Keep post-processing and display geometry
  outside guest state. Supersampled reads and enhanced feedback need separate
  evidence before a live scale change. Treat speculative output and committed
  save/rumble effects through the existing restore consumers.
  [Enhancements](ENHANCEMENTS.md) · [Rewind and runahead #37](https://github.com/boburning/pinch64/issues/37) · [Rollback #411](https://github.com/boburning/pinch64/issues/411)

## Capability and automatic selection

The pinned [Granite context](https://github.com/Themaister/parallel-rdp-standalone/blob/388d70f5835b352d841d9d9e5a08c5de01470f41/vulkan/context.cpp)
selects a device supporting at least Vulkan 1.1 and can target newer instance
versions. The [renderer initializer](https://github.com/Themaister/parallel-rdp/blob/1cecd042b2619bc505c12bfdc713808386f2b54d/parallel-rdp/rdp_renderer.cpp)
requires `storageBuffer8BitAccess` and `storageBuffer16BitAccess` (core or
appropriate extensions for the negotiated API). Its optional small arithmetic
uses `shaderInt8`/`shaderInt16` and driver workarounds. Eligible subgroup
kernels depend on exact operations, stages and sizes. Host import is optional.
The [native adapter](../crates/pinch64-rdp/native/capabilities.hpp) reads
physical support and the negotiated feature chain independently. It owns
the Vulkan format and external-buffer queries. The
[Rust policy](../crates/pinch64-rdp/src/policy.rs) ranks candidates, checks
the bank's required features and limits and selects qualified driver defaults.
The [profile](../crates/pinch64-rdp/src/profile.rs) reports those same
requirements and the actual processor paths. The Android storage32 bank
omits the narrow storage requirements.

A private callback table passes only observations and decisions for the
duration of creation or rebuild. The C++ shim retains control of Vulkan
handles, forced indices, fresh attempts, queue locks and processor lifetime.
A frontend keeps its negotiated device even when attachment later fails.
Rebuilding starts from the original profile, reads the import override once
and evaluates the two memory paths again. An ineligible
or disabled import can use a qualified mirror. An eligible import can run
without a usable mirror. Import must fit the allocation and use a host-visible
type accepted by both the [host pointer](https://docs.vulkan.org/refpages/latest/refpages/source/VkMemoryAllocateInfo.html#VUID-VkMemoryAllocateInfo-memoryTypeIndex-01744)
and the [buffer](https://docs.vulkan.org/refpages/latest/refpages/source/vkBindBufferMemory.html).
If that import fails without a usable mirror, the processor refuses the
fallback before allocating the mirror or building its pipeline layouts. A
controlled low-alignment allocation exercises that decision and native
readback on a device that normally imports RDRAM. Unusual physical-device
alignment remains a separate qualification.
The small-arithmetic fallback also needs driver-specific evidence. The
pinned renderer records a historical ANV conformance failure with small
arithmetic disabled. The 2020 README requirements and driver list are
research history. [Pinned README](https://github.com/Themaister/parallel-rdp/blob/1cecd042b2619bc505c12bfdc713808386f2b54d/README.md#vulkan-driver-requirements)

Ground the [device capability record](#device-capability-record) in the
code, shader bank and enabled device,
including API/features, used SSBO/descriptor and dispatch limits, format
usage/sampling and memory/coherence properties. Check required queue
capabilities and concrete presentation/surface constraints at the adapter.
Distinguish **required for native correctness**, **optional acceleration**
with tested equivalents, and **specific integration/feature constraints**.
Record unsupported and unavailable reasons through initialization, shader
creation, representative rendering and presentation. A Vulkan Profile can
capture a stable reproducible intersection and aid measurement. The shipping
decision depends on runtime capabilities, device/driver evidence and the
frontend contract. Cartridge cold boot, including the interim
libretro reset, retires the old standalone Vulkan instance. Snapshot restore
retains a healthy renderer's Granite device and its pipelines, standalone or
negotiated, across command
processor replacement as described in [Architecture](ARCHITECTURE.md).
The replacement also takes over the retired processor's per-pass
[scratch buffers](../crates/pinch64-rdp/native/scratch-reuse.patch)
(binning, work lists, shaded tiles, TMEM instances and span setups) and
[primitive buffers](../crates/pinch64-rdp/native/instance-reuse.patch) of the
same size instead of creating new ones. A running processor already
reuses them between passes without clearing them; see
[Dependencies](DEPENDENCIES.md#parallel-rdp-integration) for the rules this
relies on.
Standalone renderers use per-instance Vulkan dispatch. The scoped loader in
#8 reproduced cross-instance format lookup and teardown on the old path and
checks the new path while both renderers are live. Shared-device paths still
need qualification of the frontend's loader, device and queue ownership.
[Dispatch evidence](https://github.com/boburning/pinch64/issues/8#issuecomment-7605487404)
Khronos CTS qualifies API behavior at a submitted scope.
RDP/VI fixtures qualify emulation. [Vulkan Profiles](https://github.com/KhronosGroup/Vulkan-Profiles) · [Vulkan CTS 1.4.7.2](https://github.com/KhronosGroup/VK-GL-CTS/releases/tag/vulkan-cts-1.4.7.2)

Standalone selection follows Granite's preference order. Try discrete,
integrated, CPU, then other types and devices below Vulkan 1.1, keeping
enumeration order within a type. Each attempt gets a fresh instance.
Creation or capability refusal records the candidate and advances to the
next. The first eight refusals are retained. With no successful candidate,
`NoDevice` means no device could be created. A created device that failed
the profile check returns `RdpError::Capability` with the stage, property
and compared values. Other support refusals return `DeviceUnsupported`.
Other errors end the search with their own status.
`GRANITE_VULKAN_DEVICE_INDEX` makes the device it names the only candidate.
As in Granite, an index outside the enumeration is ignored.

[Selection tests](../crates/pinch64-rdp/tests/device_selection.rs) use
two lavapipe manifests, controlled creation and processor refusals and the
reported enumeration index to check order, fallback and explicit choice.
A controlled storage buffer limit of 13 exercises the actual profile
refusal before processor construction. The boundary of 14 must succeed.
These tests leave mixed hardware and physical device failures untested.
Libretro retains the negotiated device and checks its profile at attachment,
without trying another GPU.

The renderer's controls and where they apply ([#8](https://github.com/boburning/pinch64/issues/8)).
The device row applies to standalone renderers; on a libretro frontend's
device the frontend chooses the device, and the other rows apply as written.

| Control | Values | Applies |
| --- | --- | --- |
| Device | Granite preference order, or `GRANITE_VULKAN_DEVICE_INDEX` | At creation. Restoring a healthy renderer keeps the device; a cold boot, or recovery after a failed rebuild, selects again. |
| RDRAM memory path | Imported when the device supports host import within the caller's alignment and the import maps the caller's pages, otherwise mirrored when eligible. A `PARALLEL_RDP_ALLOW_EXTERNAL_HOST` value that is not a positive number, such as `0`, requires a usable mirror. | Each time a processor is built, at creation and rebuild. `DeviceInfo::rdram_imported` reports the result, which the [desktop control protocol](../crates/pinch64-desktop/README.md#agent-control) and the standalone player's diagnostics (`backend.guest_vulkan.rdram`) include. |
| Host texture uploads | `PINCH64_RDP_HOST_BLOCK` and `PINCH64_RDP_HOST_TILE`: unset is the device default (host on the qualified Windows configuration, Vulkan otherwise; see [DEPENDENCIES](DEPENDENCIES.md#parallel-rdp-integration)), `1` host, `2` counted host, other values Vulkan. Above native scale both always use Vulkan. | Each time a processor is built. |
| Upstream shader and dispatch variables | `PARALLEL_RDP_UBERSHADER`, `PARALLEL_RDP_FORCE_SYNC_SHADER`, `PARALLEL_RDP_SUBGROUP`, `PARALLEL_RDP_SMALL_TYPES`, `PARALLEL_RDP_SINGLE_THREADED_COMMAND` (diagnostics; see [DEPENDENCIES](DEPENDENCIES.md#parallel-rdp-integration)) | Each time a processor is built. |
| Draw publication | `PINCH64_RDP_DEFER=0` publishes each submission; otherwise deferred | Each time a host renderer is built: creation, cold boot and restore rebuild. |
| Rendering scale | Native 1× by default in every player. For the [first higher resolution trial](#first-higher-resolution-trial), `Rdp::scaled`, the headless `cartridge run --render-scale 2` diagnostic and the standalone player's **Game resolution** choice offer 2×. If 2× cannot start, the standalone player retries at 1×. At 2× only scanouts change size; every pass still renders at native scale for RDRAM. Repeat scanouts use the 1× check with the origin held fixed and a wider native footprint. Host writes to hidden memory are copied into the scaled copy. | Launch-only: read when a renderer is created; restore and reattachment rebuild at the same scale. Scaled samples are not saved: a rebuild starts them from replicated native pixels, so a framebuffer shown again without a redraw loses its 2× detail after a restore. |
| VI output | Upstream default scanout options: all VI filters, no crop, upscale deinterlacing | Fixed; the guest's VI registers select the filters. One headless diagnostic, `cartridge run --no-vi-gamma-dither`, scans out as if `VI_CTRL` bit 2 were clear; no player offers it. |

Every control is fixed or launch-only: the environment rows come from the
process environment, and the renderer samples them at the boundary shown, so
none changes live. Observed memory modes: `Required` runs lavapipe both
imported and with forced mirroring and logs the mode; the RX 9070 XT standalone path imports by
default and passed the VI fixtures in both modes
([#30](https://github.com/boburning/pinch64/issues/30#issuecomment-7778533852)).
On that host the libretro core in RetroArch 1.22.2 also imports RDRAM
([#8](https://github.com/boburning/pinch64/issues/8#issuecomment-7787031736)).

#### Device capability record

This record derives from the pinned paraLLEl-RDP renderer
([`init_caps`](https://github.com/Themaister/parallel-rdp/blob/1cecd042b2619bc505c12bfdc713808386f2b54d/parallel-rdp/rdp_renderer.cpp)),
the shim's frontend context and the reflection of all 37 modules in the
default [shader bank](../crates/pinch64-rdp/generated/README.md) (SHA-256
`d3e99b8c…`). The observed paths come from two hosts. Lavapipe is Mesa
25.2.8 (LLVM 20.1.2), the Ubuntu 24.04 package version that `Required`
installed when this was measured.
The Windows measurements below used an RX 9070 XT with AMD's proprietary
driver 26.11.2 (LLPC) and Vulkan 1.4.359. Each path follows from the
pinned selection code and that device's reported properties. paraLLEl-RDP
logged its arithmetic choice on lavapipe. The Radeon choice was derived
from the device properties because its startup log was unavailable.

| Requirement | Class | Source of the need | Lavapipe | RX 9070 XT |
| --- | --- | --- | --- | --- |
| Vulkan 1.1 device | Required | Granite context | 1.4.318 | 1.4.359 |
| `storageBuffer8BitAccess`, `storageBuffer16BitAccess`, render pass 2 | Required on the enabled device. With negotiated Vulkan 1.1 the 8-bit access and render pass 2 need their KHR extensions | Compute storage and Granite render passes | Yes | Yes |
| 14 storage buffer descriptors per stage and across all sets of a pipeline layout | Required. Vulkan core guarantees only 4 per stage | `rasterizer` 13 + 1, `depth_blend` 7 + 5, diagnostic `ubershader` 3 + 11 | 1,000,000 per stage | 2³²−1 per stage |
| 3 descriptor sets, 16 resources in a stage and 36 bytes of push constants | Required | Eager compute layouts and VI scale | Met | Met |
| 64 KiB uniform and 32 MiB storage buffer ranges | Required at native scale. Vulkan core guarantees 16 KiB uniform range | Granite's padded uniform bindings and the tile work list | Met | Met |
| 64 invocations for native RDP passes, 128 (16×8) for VI extraction | Required | `DefaultWorkgroupSize`, 8×8 tiles, `extract_vram` | Met (1,024) | Met (1,024) |
| 256 invocations and X size 256 (`IncoherentPageSize / 4`) | Required only for mirroring. Both exceed Vulkan core’s minimum of 128 | `masked_rdram_resolve` and `clear_write_mask` | Met (1,024), forced mirror passes | Met (1,024 × 1,024 × 1,024) |
| Uniform texel buffers of `R8_UINT`, `R16G16B16A16_UINT` and `R32G32B32A32_SINT`, up to 32,768 elements. Storage, sampled and attachment images of `R8G8B8A8_UINT`. Sampled, filtered, transfer source and attachment images of `R8G8B8A8_UNORM`, with an sRGB view | Required at native scale | Blender divider and gamma lookup tables, span setup, VI passes | Met | Met |
| One queue family with graphics and compute | Required for VI drawing. With a frontend's surface, Granite skips graphics families that cannot present to it. The libretro shim returns this queue to the frontend as both render and presentation queue | Shim and Granite context | One family, one queue | Family 0 (8 queues, present) |
| A compute queue outside the graphics family, and a transfer queue | Optional. RDP compute and VI's VRAM fetch record on Granite's async-compute queue: a compute-only family when one exists, otherwise another or the same queue of the graphics family. Transfer falls back to a spare compute-only queue, then to that compute queue | Granite queue selection | Shares the single queue | Compute family 1, transfer family 2 |
| `shaderInt8` and `shaderInt16` small arithmetic | Optional. The tested equivalent is the 32-bit path. paraLLEl-RDP turns it off on the AMD proprietary and open-source drivers, RADV, NVIDIA, Intel Windows and Qualcomm drivers unless `PARALLEL_RDP_SMALL_TYPES` forces it | `SMALL_TYPES` variants | **On** (logged) | **Off**: the AMD proprietary driver is listed, although it reports both features |
| Subgroup tile binning | Optional. The tested equivalent is the 32-lane binning variant. It needs basic, vote, ballot and arithmetic operations in compute, `computeFullSubgroups`, `subgroupSizeControl`, a subgroup size of 32 or 64, and a size range that Granite can pin to between 32 and that size (or a required size for compute) | `SUBGROUP` variants of `tile_binning_combined` | **Off**: fixed subgroup size 8 | **On** (derived): sizes 32–64, full subgroups |
| Subgroup depth blend | Optional, and only with super-sampled readback | `SUBGROUP` variants of `depth_blend` and `ubershader` | Off at native scale | Off at native scale |
| Host import of RDRAM | Optional. The tested equivalent is the upstream mirror | `VK_EXT_external_memory_host` within the caller's alignment | 4 KiB alignment, imported; forced-mirror run also passes | 4 KiB alignment, imported (standalone and RetroArch) |

Count [descriptors across layouts](https://docs.vulkan.org/spec/latest/chapters/descriptorsets.html#VUID-VkPipelineLayoutCreateInfo-descriptorType-03018).
Several SPIR-V variables [share bindings](https://docs.vulkan.org/spec/latest/chapters/interfaces.html#interfaces-resources).
The 16, 15 and 17 storage variables in the three programs correspond to
14, 12 and 14 distinct storage bindings, each of length one. The bank builds
all three layouts before first use. The diagnostic layout also contains
a uniform buffer and a uniform texel buffer. The profile covers the largest
layout even when ordinary rasterization is selected. Dispatch requirements
depend on the memory path. [Vulkan limits](https://docs.vulkan.org/spec/latest/chapters/limits.html#limits-minmax)

The shim records the physical query separately from the feature structures
and extensions in the accepted logical device request. A v2 frontend can
add requirements and must honor the request it accepts. Vulkan has no
query for arbitrary additions after creation. `DeviceInfo.profile` records
the negotiated API, required and observed limits, storage and optional
features, queue families and sharing, shader variants, scale, upload
eligibility and memory fallback. The two hashes identify the native source
inputs and shader bank. Record the executable digest, build, driver,
CPU/RSP modes and timing contract separately. At 2× the profile adjusts
some resource sizes, including tile storage. Its dispatch bounds cover
native 1×. Wider direct and indirect dispatches at 2× still need separate
qualification under [#1520](https://github.com/boburning/pinch64/issues/1520).

The profile describes selection. A fixture must still execute and check the
intended effects. Keep untested, unsupported, failed and executed results
distinct. Capture Slint graphics identity separately from ordinary timing
measurements because installing the graphics observer adds a flush.

Lavapipe in `Required` and the Radeon in
[#30](https://github.com/boburning/pinch64/issues/30#issuecomment-7778533852)
together cover small arithmetic on and off, subgroup and 32-lane binning,
one shared queue and separate compute and transfer families, and import and
mirror. Those runs do not cover small arithmetic with subgroup binning,
the diagnostic ubershader, super-sampled depth blend (unreachable at 1×),
hardware below the thresholds or other drivers.

##### Android storage32 checks

For [#12](https://github.com/boburning/pinch64/issues/12) the opt-in
[storage32 bank](../crates/pinch64-rdp/generated/README.md#android-storage32)
removes the two narrow storage requirements and `VK_KHR_8bit_storage`.
All other requirements above still apply. Confirm `required`, `supported`
and `enabled` separately. The native 1× path must report `fixed_32`
binning, `int32` arithmetic, the actual memory path and the expected bank
hash. A request for 2× must fail. A normal build on the Mi 9T Pro system
driver still refuses missing `storageBuffer8BitAccess`.

From the repository root with the pinned submodule, Android NDK and
`cargo-ndk`, build the ARM64 tests. Keep the executable hashes with the
results. Use the [shared device lease](../android/README.md#optional-usb-smoke-check)
for the entire transfer, run and cleanup. Copy each selected binary to a
fresh private directory under `/data/local/tmp`, check its digest, run in
that directory, then remove the staged files. No game files are needed.

```sh
cargo ndk -t arm64-v8a -P 26 test --locked --release -p pinch64-rdp \
  --features android-storage32 --tests --no-run
```

On the device, set `PINCH64_FIXTURE_REPORT=1` and run each
[driver fixture](../crates/pinch64-rdp/examples/driver-check/fixtures.json)
as `./BINARY --exact TEST --nocapture --test-threads=1`. Require a single
pass and the listed number of renderer observations. Also exercise
`fill` (byte lanes and alternating halves), `host_access` (hidden ranges),
`stored_z`, `binning`, `lod_tiles`, `two_cycle_texture`, `rebuild_scratch`,
`device_selection` (descriptor limits and scale refusal) and `vi_scanout`
(fill, missing RDRAM and deinterlacing). Keep these optional physical
checks separate from desktop gates and player qualification.

For [post-beta Auto](DECISIONS.md#d32-delivery-boundaries), start with
a qualified device and native guest behavior. Evaluate
the required profile per candidate, then choose tested optional fast paths
and a compatible presenter. Keep the frontend's device choice authoritative
where it owns the context. Record the actual outcome rather than extrapolating
from enumeration. A software-presented frame can recover from a missing
direct image path when the RDP device is healthy. A software Vulkan or CPU
renderer can be a gameplay fallback only after separate product qualification.
For unrecoverable errors, stop producing guest effects, preserve owned
progress, and explain retry/recovery without requiring per-game technical
settings. Avoid repeated device retries within gameplay deadlines.

### First higher resolution trial

The [first PC beta](DECISIONS.md#d32-delivery-boundaries) defaults to fixed
native 1×. The standalone player offers a fixed 2× launch as a choice, off by
default. [#1520](https://github.com/boburning/pinch64/issues/1520)
tracks its qualification and the later controller. Compare a fixed 2× launch
with 1× using the same game filters and the capability and state-preservation
contracts below. This tests one candidate scale and sets no floor or ceiling.
The [native presentation comparison](TESTING.md#image-clarity-comparisons)
can run independently.

- Exercise CPU writes and cases where only [hidden memory](ARCHITECTURE.md#cartridge-host-session)
  changes. The shim copies host writes to hidden memory into the scaled
  copy. Keep scaled data coherent. Verify native readbacks, pending work, framebuffer
  feedback and visible continuation after restore in each claimed imported
  or mirrored memory mode.
- The [repeat check](../crates/pinch64-host/src/render/readback.rs) holds
  at 2× too: without coverage AA the scaled samples change only through
  draws or differing native bytes. Each origin keeps its own samples, and
  the scaled fetch reaches further rows, so 2× also requires the same
  origin and compares a wider footprint. Account for loss of
  [native-only texture upload paths](../crates/pinch64-rdp/native/host-texture-block.patch)
  when comparing cost.
- Size transfers for actual output dimensions, field handling and pixel format.
  The [synchronous readback limit](../crates/pinch64-rdp/src/lib.rs) is 4 MiB
  at native scale and grows with the square of the scale. At 2× with the
  Expansion Pak the [three buffer requests](https://github.com/Themaister/parallel-rdp-standalone/blob/388d70f5835b352d841d9d9e5a08c5de01470f41/parallel-rdp/rdp_renderer.cpp#L571-L588)
  total 56 MiB (8 MiB reference, 32 MiB multisampled RDRAM and 16 MiB
  multisampled hidden memory). Measure peak memory separately. If any
  allocation returns an empty handle, the [renderer refuses that device
  at 2×](../crates/pinch64-rdp/native/upscaled-allocation.patch).
  If no 2× renderer starts, the [player service](../crates/pinch64-player/src/player.rs)
  tries 1× and reports a launch failure if native creation also fails.
  [Injected refusals](https://github.com/boburning/pinch64/issues/1520#issuecomment-7850961744)
  exercised the guards and retry on software Vulkan. Actual driver behavior
  under memory pressure remains unverified.
- Measure GPU readback, frontend conversion/upload, memory peaks and slow frames
  through the [Slint player](#frontend-entry-points) with
  [#10](https://github.com/boburning/pinch64/issues/10). The recorded Qt
  measurements remain baseline evidence.

Keep 1× available. A passing fixed trial leaves live transitions and rollback
to [E16](IMPLEMENTATION_PLAN.md#state-preserving-renderer-transitions).

### Frontend entry points

- **Standalone Slint player.** The [frame adapter](../crates/pinch64-slint/src/video.rs)
  validates the latest RGBA frame and makes it opaque. The
  [window](../crates/pinch64-slint/ui/app-window.slint) uses smooth filtering
  and a 4:3 aperture regardless of raw field dimensions. Preserve the bounded
  exchange and single event owner under
  [M4-09 / #370](https://github.com/boburning/pinch64/issues/370). Measure
  readback, conversion, upload and UI contention separately.
  Keep the host's native-image delivery/retention contract available. If the
  measured cost requires direct sharing, qualify a concrete adapter's device,
  queue, format, synchronization, thread and lifetime requirements. Slint's
  WGPU API does not automatically import arbitrary Granite Vulkan images.
  Follow the [presentation contract](SLINT_MIGRATION.md#35-frame-presentation-and-audio)
  and [acceptance matrix](SLINT_MIGRATION.md#6-final-acceptance-matrix).
  Do not extend the superseded Qt native-texture experiment or claim the
  existing Qt results qualify Slint.
- **Libretro.** M3-04/M3-06 qualify the actual frontend's hardware-render
  handshake. At research time the upstream Vulkan header declares render
  interface v5 and context negotiation v2. Verify the actual target's
  available versions. Honor creation wrappers, enabled features, frontend
  ownership, queue locks, image layout, signaling and sync-index reuse,
  context reset/destroy and geometry changes. Exercise frontend video
  suppression, frame retention/duping and the software callback path
  with their actual buffer lifetime. The software video fallback still
  requires a Vulkan device. Announce missing negotiation or
  serialization accurately. Do not make a second frontend persistence
  owner. [Pinned libretro Vulkan header](https://github.com/libretro/RetroArch/blob/b22371b109c2782de608b04b9fead00892b08973/libretro-common/include/libretro_vulkan.h) · [Libretro video API](https://docs.libretro.com/development/cores/developing-cores/#video)

## API and renderer dispositions

The evidence here records upstream documentation and inspected code as of
December 10, 2026. Host support requires Pinch64 integration and measurements
on the named path.

| Option | Disposition and decision trigger |
| --- | --- |
| Native Vulkan and paraLLEl-RDP | **Keep as primary.** It supplies a native compute RDP, VI and comparative suites, and there is already real integration. Vulkan's negotiation, specialization, barriers and memory control fit this workload. Per-driver behavior, cold pipeline creation and integration maintenance remain real costs. Reconsider if corrected sync/presentation or upstream maintenance cannot meet a declared product or fidelity need. [Pinned RDP source and suites](https://github.com/Themaister/parallel-rdp/tree/1cecd042b2619bc505c12bfdc713808386f2b54d) |
| Angrylion / Angrylion RDP Plus and MAME | **Evaluate externally as CPU comparators.** Angrylion Plus has a split core and scanline-interleaved workers. Global config, command buffers and worker state prevent treating it as a reentrant session component. paraLLEl-RDP's own comparator is a separate fork with deterministic changes and shared research lineage. Match exact revisions and settings and use hardware or authored expectations to adjudicate. The inspected Angrylion Plus tree contains a restrictive legacy MAME license notice. Resolve actual per-file provenance and rights before copying, linking or distributing. MAME's N64 RDP source has a BSD-3-Clause header and explicit gaps, plus surrounding MAME dependencies and overlapping ancestry. Isolate experiments and inspect all consumed files. [Angrylion Plus source](https://github.com/ata4/angrylion-rdp-plus/tree/9c8b9ed3e7d7f00dff8bc872ccdd3fba1a3673fc) · [MAME N64 RDP](https://github.com/mamedev/mame/blob/47237132b3f4d958e54fa459aaaf525639f86909/src/mame/nintendo/n64_v.cpp) |
| Maintained full CPU low-level renderer | **Defer production.** It could serve a host without usable Vulkan, independent replay or a low-power UMA case with expensive GPU synchronization. CPU contention with CPU/RSP/audio, full VI fidelity, deterministic worker state and duplicated product coverage make this a separate adoption decision. Prototype a licensed slice or existing isolated executable first. Full low-level RDP must include native side effects, feedback and VI. High-level plugins can provide comparative product context but cannot substitute for arbitrary microcode/RDP behavior. |
| Selective CPU/GPU | **Conditional under D16.** First remove unnecessary wait/copy cost within existing M3-05/07. If profiling localizes stable readback or synchronization cost, compare one bounded operation or data path (for example a native fill with color/depth/coverage effects). Exercise exact same-tick readers and pending GPU writes in both orders. Compare all-mirrored/imported GPU, qualified CPU slice and hybrid with transfer/duplicate work counted. Avoid running two authoritative renderers just to obtain fast reads. |
| Mesa lavapipe (llvmpipe execution), SwiftShader | **Diagnostic use.** CI's Mesa path executes real Vulkan compute on a CPU and is useful for headless replay and feature toggles. It shares the same graphics algorithm and is an API/driver cross-check. SwiftShader merits a targeted diagnostic comparison only for a missing case. CPU throughput and contention, package size, loader isolation, license and update ownership preclude assuming a default software ICD. A CPU RDP implementation and software Vulkan solve different problems. [Mesa llvmpipe](https://docs.mesa3d.org/drivers/llvmpipe.html) · [SwiftShader](https://github.com/google/swiftshader) |
| MoltenVK | **First Apple feasibility path.** Inspect v1.4.2 and its actual pinned SDK/OS profile. It translates SPIR-V to MSL and implements a Vulkan portability subset. The current Granite context needs portability-enumeration setup. Validate instance opt-in and enable the subset extension when advertised. MoltenVK v1.4.2 source advertises 8-bit and 16-bit buffer storage support. Verify enabled features and actual shader, synchronization, limit, and import behavior on the target OS/GPU. Its build guide lists macOS 12 and iOS 15 deployment targets. The Pinch64 package and capability floor need separate evidence. Profile compilation, sync and memory, and test packaging and context recreation. [v1.4.2](https://github.com/KhronosGroup/MoltenVK/releases/tag/v1.4.2) · [Runtime guide at inspected revision](https://github.com/KhronosGroup/MoltenVK/blob/db66022459ffb663aa2b50f6b018bc2e124f5edf/Docs/MoltenVK_Runtime_UserGuide.md) · [MoltenVK storage feature source](https://github.com/KhronosGroup/MoltenVK/blob/db66022459ffb663aa2b50f6b018bc2e124f5edf/MoltenVK/MoltenVK/GPUObjects/MVKDevice.mm) · [Vulkan portability enumeration](https://github.com/KhronosGroup/Vulkan-Docs/blob/5adf3d5f0c06dabf6c532aa263d2dcade334341a/appendices/VK_KHR_portability_enumeration.adoc) |
| Mesa KosmicKrisp | **Compare when its floor fits.** Mesa 26.3.0 documents a conformant macOS Apple Silicon implementation over Metal 4 with macOS 26+, and no iOS support. Test the same renderer fixtures and thermal/packaging workload on comparable hardware. API conformance helps prioritize a probe. Establish shader-bank execution, memory behavior, frontend resource sharing and release readiness separately. [Mesa 26.3.0 driver record](https://gitlab.freedesktop.org/mesa/mesa/-/blob/mesa-26.3.0/docs/drivers/kosmickrisp.rst) |
| Native Metal | **Defer.** Direct control over memory/storage modes, MSL compilation and presentation could win on Apple. Price a native kernel only after translation and CPU-frame baselines identify a reproducible, consequential blocker. Shader ports alone omit resource scheduling and RDP/VI behavior. A production implementation needs its own maintenance owner and native conformance, lifecycle and package evidence. [Apple Metal feature tables](https://developer.apple.com/metal/Metal-Feature-Set-Tables.pdf) |
| Desktop OpenGL, OpenGL ES, ANGLE | **Qualify as a presenter where useful. An RDP rewrite has no current delivery case.** Broad display reach is useful. Compute and SSBO features (desktop GL 4.3 or ES 3.1 as initial compute baselines), subword access, barriers, portability and older driver reliability differ from the pinned renderer's needs. ANGLE translates GLES and can help presentation. Its GLES interface would require different RDP kernels and memory integration. [OpenGL 4.3 specification](https://registry.khronos.org/OpenGL/specs/gl/glspec43.core.pdf) · [OpenGL ES 3.1 specification](https://registry.khronos.org/OpenGL/specs/es/3.1/es_spec_3.1.pdf) · [Pinned ANGLE README](https://github.com/google/angle/blob/2b0036437783bef08a0f44a93f088ff6d2fb7a54/README.md) |
| Direct3D 12 | **Defer RDP backend.** Compute, wave operations and explicit resource management are plausible on qualified Windows devices. Feature levels, shader models and optional width/format options require device checks. Retain guest Vulkan through the Slint frontend migration; changing the UI does not require another RDP backend. Revisit for a reproducible Windows support or performance gap that native Vulkan cannot close. [Direct3D feature levels](https://learn.microsoft.com/en-us/windows/win32/direct3d12/hardware-feature-levels) |
| WebGPU / wgpu | **Defer an RDP backend and consider a concrete browser or presentation use.** The web feature set and WGSL storage/types, synchronization, safety, device limits and surface model do not expose the current Vulkan contract. Native wgpu has additional capabilities which are not the browser baseline. A WebGPU redesign would need packing/atomics and aliasing, readback latency and variance experiments. CPU Wasm and host-frame display is also a distinct feasibility path. [WebGPU specification](https://www.w3.org/TR/webgpu/) · [wgpu revision](https://github.com/gfx-rs/wgpu/blob/866211c609bb0c2021de2e0d6cbe76889eded92f/README.md) |
| Existing SPIR-V / Slang and related tools | **Retain the reproducible bank and defer a source migration.** The current `slangmosh` name refers to Granite's GLSL/glslang tooling, with SPIRV-Tools in the pinned workflow. A Slang spike under E04 needs one consequential kernel and a real second target or maintenance gap. Compare IR/layout and integer/atomic/barrier semantics, specialization, validation, resulting RDP/VI effects, compilation/cold cost and toolchain/patch maintenance. Moving shader text or using SPIRV-Cross does not supply new host synchronization, memory or frontend lifetime rules. [Pinch64 generator inputs](DEPENDENCIES.md#parallel-rdp-integration) · [Slang target caveats](https://github.com/shader-slang/slang/blob/40a3ade1217c5e34c31d1c7139089ffa67b74d17/docs/target-compatibility.md) |

### Relevant implementation history

- Gopher64 specializes in paraLLEl-RDP and ships Windows, Linux, Apple
  Silicon and Android artifacts. Its separate native interface, RDRAM tracker
  and standalone pin are concrete portability leads. Its pinned Granite fork opts in to portability enumeration
  while explicitly omitting subset device enablement. Use both Vulkan
  mechanisms where applicable in Pinch64. Gopher64's tracker records
  read/write ranges and checks conflict stamps against GPU progress. This
  supports investigating the same optimization class, with Pinch64 retaining
  its own first-observer and same-tick rules. Parallel Launcher
  advertises MoltenVK support in its ParaLLEl fork and several distinct
  renderer choices. Compare the actual fork changes and tradeoffs before
  borrowing a technique. Their product support, state formats and results
  cannot be assigned to Pinch64. [Gopher64 source at reviewed revision](https://github.com/gopher64/gopher64/tree/c1175d49034bfdf2f8380a18a736dd3b5bc06d19/parallel-rdp) · [Pinned Gopher64 context](https://github.com/gopher64/parallel-rdp-standalone/blob/c2d02a6c140775f34eca86b4c7c9af83598eac46/vulkan/context.cpp) · [Parallel Launcher fork](https://github.com/libretro/parallel-n64/tree/df52ac47ba39cc9708ce493cd046950d8a51c886)
- Dolphin sustains distinct OpenGL, Vulkan, Metal, Windows D3D/D3D12 and
  software implementations with shared VideoCommon and per-platform build
  wiring. That shows how a large project can justify native backend
  maintenance. Its generic host drawing interface reflects its own
  workload. Pinch64's substitution point is RDP effects and VI output.
  [Backend build inventory](https://github.com/dolphin-emu/dolphin/blob/24911ee730d1a0426783bb587fdf762b7eab285f/Source/Core/VideoBackends/CMakeLists.txt) · [AbstractGfx](https://github.com/dolphin-emu/dolphin/blob/24911ee730d1a0426783bb587fdf762b7eab285f/Source/Core/VideoCommon/AbstractGfx.h)
- Upstream paraLLEl-RDP's RDP and VI suites, dump replay and documented
  intentional differences offer focused coverage. Its historic GPU VI/s
  figures are upstream isolated results. A passed comparator with related
  noise or undefined-behavior assumptions is evidence of agreement.
  Establish hardware truth with independent authored probes and trace the
  first relevant difference when sources disagree. [Upstream conformance notes](https://github.com/Themaister/parallel-rdp/blob/1cecd042b2619bc505c12bfdc713808386f2b54d/README.md#rdp-conformance) · [Fixed-point upscaling and RDRAM feedback](https://www.libretro.com/index.php/parallel-rdp-how-the-upscaled-rendering-works/)

## Platform strategy

Capability evidence is tied to a specific OS, CPU/GPU, driver, adapter,
build and workload. An identifiable capability gap warrants a smaller
support claim or an experiment. Product support requires a deliberate
decision and qualified distributable artifacts.

| Platform | Intent and practical qualification |
| --- | --- |
| Windows and Linux PC | **Desktop targets with PC beta claims scoped to qualified paths.** Windows is the primary integration target. Qualify Linux independently, with its unverified paths outside the released envelope. Execute the Slint standalone migration while libretro and shared services continue; SDL/headless remain diagnostics and comparison paths. Establish required native Vulkan behavior and one intended path per claimed package. Verify driver/runtime discovery, audio and frame delivery, resize/fullscreen, recovery and ordinary saves in the actual package. Track AMD proprietary/RADV, NVIDIA and Intel ANV/Windows by driver generation, integrated versus discrete memory, and actual window systems. One AMD Windows pass and WSLg renderer execution leave native Linux and other vendors to separately scoped evidence. |
| SteamOS, Steam Deck and PC handhelds | **Optional qualification, compatible with the PC architecture.** Begin with a named Deck SteamOS build and Mesa/RADV. Exercise native 800p display scaling/geometry, Gamescope and controller/audio, suspend/resume, battery and dock, driver updates and sustained heat/power under device defaults. Test Windows handhelds as separate OS/driver/power cohorts. A usable sustained native preset may differ from desktop. Do not turn the Deck into a beta gate or infer support across all handhelds. [Valve Deck specifications](https://www.steamdeck.com/en/tech/deck) |
| Android | **Planned expansion through M4-05.** Prefer the system Vulkan driver initially. Sample representative Adreno and Mali devices and a third stack such as Xclipse or PowerVR when justified by the intended scope. Record API/features, ABI, OS build, exact driver, memory domains and thermal throttling, staged vs imported behavior, and explain unsupported cases. Mesa Turnip targets supported Adreno, while PanVK targets supported Mali generations. Their Linux/project capabilities supply leads. Android deployment, native loader route, feature coverage and update/provenance remain separate questions. Validate arm64, JNI/NDK and 16 KiB package/runtime, background/resume, activity/surface rebuild, held input, audio focus and durable save on actual devices. Color-frame AVD/JNI success is preparatory evidence. [Android Vulkan guidance](https://developer.android.com/games/develop/vulkan/native-engine-support) · [16 KiB pages](https://developer.android.com/guide/practices/page-sizes) · [Mesa Freedreno/Turnip](https://docs.mesa3d.org/drivers/freedreno.html) · [Panfrost/PanVK](https://docs.mesa3d.org/drivers/panfrost.html) |
| macOS on Apple Silicon | **Feasibility for future platform scope.** Qualify MoltenVK and, where the OS floor allows, KosmicKrisp on the same real machine available at no cost. Begin with shader creation and headless RDP/VI using mirrored memory, then the selected Slint CPU-frame presenter and lifecycle. Evaluate a shared native image only if needed. Verify deployment target, loader/ICD and framework packaging, generated-code/JIT behavior, the translated device's enabled features, and sustained CPU/GPU contention on unified memory. Qualify actual no-fee signing, first-launch approvals, updates and recovery under the [package plan](IMPLEMENTATION_PLAN.md#package-and-updater-qualification); paid Developer ID/notarization is not required. Native Metal becomes an engineering candidate only if that measured barrier remains and the additional backend fits the cost and maintenance limits. Intel macOS requires separate justification. |
| Older/lower-power hosts | **Avoid accidental exclusion.** Test the correct fixed native-resolution path with optional shader features disabled where the driver supports it. Measure cold cost, headroom and memory on a real requested device. A display API can widen presenter support without changing guest rendering. If no valid Vk device is available, record the exact gap. Trial software RDP only against a representative sufficiently capable CPU with the same guest behavior, ordinary save path and audio deadline. Avoid vendor-based age rules or assumed ARM/SBC product floors. |
| Headless, VMs and cloud | **Supported development workflows in the tested scope.** Keep reference CPU/RSP tests independent of graphics. Use real headless Vulkan where provided, Mesa software Vulkan for ordinary deterministic fixtures, and private approved host hardware for native/device-budget claims. Virtual GPU provisioning, CPU ICD and native passthrough results describe different paths. Preserve actionable skips or failures for missing features. |
| Libretro | **Initial beta integration with scoped frontend claims.** Follow the frontend's negotiated PC hardware context, queue and save/video/audio lifecycle. Cover concrete RetroArch driver/interface versions and any other frontend actually claimed. Exercise software callback and hardware negotiation failure independently. A frontend using an OpenGL or software video driver may display the CPU-frame path when the emulation Vulkan device is available. Context restoration and cartridge serialization earn separate acceptance. |
| iOS, iPadOS and browser | **Preserve design options.** iOS/iPadOS feasibility needs a supported Metal/translation route, interpreter performance or permitted executable-memory path, lifecycle/thermal/input/storage and distribution-policy checks. Browser feasibility starts with the canonical CPU/reference core, then checks Wasm execution, storage and audio constraints, isolation requirements for threads, and WebGPU capabilities or CPU presentation. Neither inherits desktop JIT or Android support. Keep platform prerequisites in adapters and defer product claims. [Apple distribution rules](https://developer.apple.com/app-store/review/guidelines/) · [WebGPU](https://www.w3.org/TR/webgpu/) |

## Delivery and work-package owners

| Sequence | Owners and entry points |
| --- | --- |
| Correctness and qualification baseline | [M2-05 #30](https://github.com/boburning/pinch64/issues/30) covers independent command/VI comparisons and pin provenance. [M3-04 #8](https://github.com/boburning/pinch64/issues/8) covers device capability, selection, import and instance dispatch. [M3-05 #9](https://github.com/boburning/pinch64/issues/9) covers source versions, native effects and stale work. [#573](https://github.com/boburning/pinch64/pull/573) delivered [#562](https://github.com/boburning/pinch64/issues/562) rebuild recovery with [M4-03 #36](https://github.com/boburning/pinch64/issues/36). |
| Existing PC beta path | [M3-07 #10](https://github.com/boburning/pinch64/issues/10) owns measured waits/transfers. [M3-06 #33](https://github.com/boburning/pinch64/issues/33) and [M4-06 #13](https://github.com/boburning/pinch64/issues/13) own negotiated libretro. [M4-09 #370](https://github.com/boburning/pinch64/issues/370) and [M5-05 #41](https://github.com/boburning/pinch64/issues/41) own the player journey and package. |
| Device expansion | [M5-03 #40](https://github.com/boburning/pinch64/issues/40) and [M5-04 #15](https://github.com/boburning/pinch64/issues/15) compare and qualify named hardware scopes. [M4-05 #12](https://github.com/boburning/pinch64/issues/12) owns Android device and lifecycle evidence. |
| Conditional experiments | #30 can run a bounded external CPU comparison when an independent result would resolve an RDP/VI gap. #10 owns the D16 wait-cost trigger for a selective CPU/GPU slice. #8 owns a bounded Apple translation comparison when a scoped Apple Silicon test host is available. M6 retains its [enhancement](ENHANCEMENTS.md) and [replay/rollback](MULTIPLAYER.md) owners. |

## Evidence and remaining decisions

Use the [graphics qualification protocol](TESTING.md#graphics-portability-qualification)
and [measurement and control evidence](TESTING.md#measurement-and-control-evidence).
An independent comparator needs a pinned revision, input provenance, named
observations and a declared treatment of undefined behavior and random noise.
Compare the first native difference, including state or event ordering that
an equal image could hide. Use matched fixed-native workloads and record
tail latency, audio, memory, transfer, warm/cold costs and applicable device
conditions before deciding an alternative offers product value.

Open decisions are the actual PC device envelope, the supported same-backend
checkpoint and recovery cost, performance of the next frontend handoff, and
whether an identified CPU or Apple gap earns a scoped prototype. Product
support, a second shipping backend and changes to default fidelity need
separate evidence and owner approval.
