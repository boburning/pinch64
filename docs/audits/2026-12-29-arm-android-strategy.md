# ARM and Android research assessment

December 29, 2026. Source baseline: `62c757cf5b3c1ca04f7347857be45459cbbe2fce`.
This record compares source and published evidence. It adds no runtime,
renderer, dependency, support claim or release gate. Issues own the live work.

## Conclusion and current authority

Keep the shared Rust machine and application services, the Slint Android
proof, and Vulkan/paraLLEl-RDP. The next execution question is how to qualify
the adopted base runtime on ARM, before proposing a dedicated ARM64 CPU JIT.
The [D33](../DECISIONS.md#d33-delivery-boundaries) native-build direction and
[D34](../DECISIONS.md#d34-delivery-boundaries) platform boundaries still govern.

D34's faster base runtime is the x86-64 standalone preview default. Its CPU
is interpreted and its RSP is compiled with the existing Cranelift backend.
Other hosts stay on the exact machine until a runtime port is approved and
qualified. New speed work that helps only the exact machine has stopped;
shared improvements and correctness repairs retain their existing scope.
The removed short-block CPU compiler is not a port starting point.

**Later December 29 policy update:** the exact-only performance pause above is superseded by
[D34's performance amendment](../DECISIONS.md#d34-delivery-boundaries). The base runtime and shared
work remain the priority; bounded improvements for a measured need on an accurate-machine path
may proceed under that policy. ARM runtime port approval and qualification remain separate.

D33's whole-function native builds remain research. The catalogue starts
small and hand-picked; deeper routes and an actual native speed gain precede
corpus-wide bring-up or automatic preparation. The Steam Deck speed gate is
specific to an x86-64 device. It cannot establish ARM performance. The
[stopped investigation](https://github.com/boburning/pinch64/issues/2299)
does not become a successful speed result through this comparison.

## Evidence already available

| Boundary | Established evidence | Remaining distinction |
| --- | --- | --- |
| Native ARM execution | The [existing ARM CI job](../../.github/workflows/ci.yml) executes selected CPU, generated RSP, native-backend and generated-function comparisons and long sweeps | Server CPU evidence is not Android ABI, driver, audio or thermal qualification |
| Mi 9T Pro | [M1 and optional cartridge evidence](https://github.com/boburning/pinch64/issues/12#issuecomment-8176256278) covers ARM64 loading, real picker, rendered progression, touch, surface recreation, ordinary saves and cold reopen on named debug builds | Process-death continuation, assessed real audio output, sustained full speed and Android release qualification remain open |
| Android packaging | [Scoped build verification](../../android/README.md#check-a-revision-on-linux) includes both ABIs, actual host JNI execution, lint and packaged-library ELF/ZIP alignment | A 16 KiB-page runtime, release signing and real upgrades require their own evidence |
| Mobile graphics | The [storage32 bank](../GRAPHICS_STRATEGY.md#android-storage32-checks) runs the tested native-scale stock-Adreno path without narrow storage | It is a separate build profile, native 1× only; it does not qualify every Vulkan device or runtime retry |

The recorded Mi 9T Pro environment is LineageOS 24, Android 17/API 37,
ARM64, 4 KiB pages and stock Adreno 640 Vulkan 1.1.128. The game proof used
the exact machine, mirrored 1× RDRAM and storage32/fixed32 shaders. Later
reported room and forest runs were approximately **0.268× and 0.163×** with
repeated playback underruns. These are scoped observations, not minimum
hardware specifications or D33/D34 measurements on ARM. The record separately
identifies VI fields, image submissions, presentation samples and audio counts.
None substitutes for intended guest speed or assessment of real audio output.

The [foreground-command repair](https://github.com/boburning/pinch64/pull/2357)
isolated diagnostic queue starvation and yields between overdue fields.
It does not establish a bound on a single long native call. The subsequent
[stale-load/save repair](https://github.com/boburning/pinch64/pull/2382)
and [document-range repair](https://github.com/boburning/pinch64/pull/2386)
must remain part of the current baseline, rather than be proposed again.

## ARMSX2: transferable evidence and limits

The source comparison used ARMSX2
[`8eb38b7168cc6704c63cd407e450f3fa48420a79`](https://github.com/ARMSX2/ARMSX2/tree/8eb38b7168cc6704c63cd407e450f3fa48420a79)
and its PCSX2/PCSX2_ARM64 lineage. The current native ARM64 backend contains
dedicated EE, IOP and VU code generation, register caching, block linking,
fast-memory handling and code invalidation. Its
[helper ABI](https://github.com/ARMSX2/ARMSX2/blob/8eb38b7168cc6704c63cd407e450f3fa48420a79/pcsx2/arm64/AsmHelpers.h),
[block/page index](https://github.com/ARMSX2/ARMSX2/blob/8eb38b7168cc6704c63cd407e450f3fa48420a79/pcsx2/arm64/BlockPageIndex-arm64.h)
and [differential harness](https://github.com/ARMSX2/ARMSX2/blob/8eb38b7168cc6704c63cd407e450f3fa48420a79/tests/ctest/core/recompilers/harness/EeRecTestHarness.cpp)
are useful implementation studies.

The older port adapted x86-shaped emitter and allocator abstractions into
ARM64 emission. That is different from proving that an emitted x86 binary
was executed by a separate translator. The current native design is evidence
that direct ARM code generation is feasible, not that every emulator must
own a bespoke JIT or that Pinch64 would obtain the same benefit.

The most valuable transfer is **explicit expectations at code-generation
boundaries**: actual executable buffers, helper preservation, invalidation
and linking, first-divergence snapshots and console-derived literals.
Pinch64 already has [comparison and replay tools](../../tools/bench/README.md)
and independent expectation rules. Extend their owning cases when a changed
ARM mechanism needs coverage; do not duplicate the framework.

ARMSX2's
[top-binade tests](https://github.com/ARMSX2/ARMSX2/blob/8eb38b7168cc6704c63cd407e450f3fa48420a79/tests/ctest/core/recompilers/ee_fpu_top_binade_console_tests.cpp)
explicitly distinguish the shipping fast FP path from fuller console-matching
behavior. Its README's hardware-accuracy language is therefore not a blanket
property of every path. PS2 floating-point, VU pipelines and EE/IOP timing
are not VR4300/RSP semantics. Likewise, its config-gated VU AOT tier is a
microprogram optimization, not evidence of whole-game static conversion.

## Execution and ARM follow-through

Under [#4](https://github.com/boburning/pinch64/issues/4), first propose a
bounded portability and attribution experiment for the existing base runtime
on an available ARM64 host. Separate build exclusions from actual ABI,
compiler, loader, memory, timing-profile and continuation gaps. Preserve
D34's approval boundary. [#2337](https://github.com/boburning/pinch64/issues/2337)
keeps the distinct, optional RK3566 question and its no-purchase scope.

If an approved ARM experiment adds native compilation, compare interpreted
and compiled paths within one declared runtime profile at their supported
observation boundaries. A runtime port need not add another compiler.
Across exact and coarser profiles,
use [declared routes](../TESTING.md#routes) and observable outcomes. An
interpreter fallback cannot supply missing service/device semantics or
authorize an unqualified cross-profile state restore.

A supplemental JIT merits a proposal only if recurring hot interpreted work
can close a material measured sustained gap after preparation, compilation,
memory, invalidation and fallback costs. For a measured non-overlapped cost
fraction `f`, even eliminating it completely gives at most `1/(1-f)` overall
speedup. GPU overlap and waits must be attributed before using that bound.
Try existing compiler infrastructure and whole-function generation before
assuming that a new ARM-only backend removes more work than it adds.

Keep portable Rust and compiler output preferred. Introduce intrinsics or
assembly for a demonstrated hotspot with an independent scalar expectation.
Use an ordinary AArch64 baseline, with optional CPU features explicitly
detected or included in artifact identity. Follow the
[Arm ABI](https://github.com/ARM-software/abi-aa),
[ACLE](https://arm-software.github.io/acle/main/acle.html) and the adopted
compiler's rules for helper calls, register preservation and stack alignment.
Do not rely on x86 memory ordering or treat `volatile` as synchronization.

Keep guest byte order, guest page/dirty-tracking units, host page size, GPU
import alignment and non-coherent atom size separate. A literal 4096 can
correctly describe N64 memory or a file format. Package alignment cannot
prove runtime mapping behavior. Generated code needs safe publication,
instruction-cache synchronization and retirement through its existing owner.
Guest FP behavior needs its own rounding, NaN, denormal, flag and exception
expectations; PS2 policy and global fast-math are not substitutes.

## Android and graphics follow-through

The current shared Rust worker and narrow Android services are an appropriate
division. Slint's [Android backend](https://docs.slint.dev/latest/docs/rust/slint/android/)
uses `android-activity` and NativeActivity; desktop backend assumptions do not
qualify Android. Keep Kotlin diagnostics useful while the product adapter
is qualified. No toolkit migration or duplicate emulator layer follows.

Sharpen [#12](https://github.com/boburning/pinch64/issues/12)'s existing
responsiveness check: measure request-queue wait, native work until a safe
point, and time waiting for audio/control locks under slow execution and
route/focus changes. The current source has synchronous fields and
synchronized audio start/stop. That identifies an unmeasured risk, not a
reproduced ANR. Check pending input/control work and retirement under repeated
input and lifecycle messages as well as the already bounded image queue.
Derive an interaction budget before scoring.
Repair a failed boundary through its owner rather than add speculative threads.

Use [Android JNI guidance](https://developer.android.com/training/articles/perf-jni),
[lifecycle architecture](https://developer.android.com/topic/architecture/recommendations)
and [page-size guidance](https://developer.android.com/guide/practices/page-sizes)
for the adopted package. Process death, ordinary saves, snapshot continuation,
release-signed upgrade and uninstall/export are separate claims already owned
by #12 and [#41](https://github.com/boburning/pinch64/issues/41).

The current storage32/fixed32 route solved an observed stock-Adreno feature
and shader-path gap within paraLLEl-RDP. It costs additional renderer memory
and is restricted to native 1×. This supports measuring the existing path
before proposing a second renderer or bundled driver. Required, supported,
enabled and actually executed features remain distinct.

Other GPU cohorts need actual device/driver capabilities and fixture effects.
Current [PanVK documentation](https://docs.mesa3d.org/drivers/panfrost.html)
includes Bifrost support with experimental limitations; neither blanket
"Mali has no Vulkan" nor "Mesa supports it, so Android works" is justified.
[Turnip](https://docs.mesa3d.org/drivers/freedreno.html) and custom-driver
loaders remain conditional on a reproduced gap, compatible kernel/loader,
redistribution and updates, equal native effects and reliable stock-driver
recovery. Existing [#1921](https://github.com/boburning/pinch64/issues/1921)
and [#1922](https://github.com/boburning/pinch64/issues/1922) already own the
delivered capability-report and fixture infrastructure.

## Sustained evidence and selective adoption

Use [#15](https://github.com/boburning/pinch64/issues/15)'s existing measurement
owners and [performance workflow](../../.agents/skills/pinch64-performance/SKILL.md).
Identify CPU, RSP, GPU, readback/copy/wait, presentation and audio costs on a
named route. Separate cold compilation and shader caches from warm play;
record guest speed, frame-time tails, real audio, response time, memory and
thermal evolution. Retain a same-binary control and report unavailable energy
counters. USB-powered short runs do not establish battery life.

Use [ADPF](https://developer.android.com/games/optimize/adpf) as supported OS
advice when measurements justify it. Do not force clocks, disable thermal
controls or pin every thread to performance cores. Later automatic-quality
work stays in [#1520](https://github.com/boburning/pinch64/issues/1520), with
only qualified optional work adjusted. No mobile or low-end minimum is
established by this assessment.

Other valuable comparators are PPSSPP's IR/backends and Android audio control,
Dolphin's native ARM verification, Lightrec's bounded fallback and compilation
cost, Gopher64's Rust/paraLLEl integration, and Cranelift's local validators.
Handheld operating systems help identify firmware, input and suspend behavior;
their defaults and clock changes are not product policy. Revisit upstream
when an affected problem warrants it, without a recurring survey service.

Pinch64's [license and provenance policy](../../COPYING.md) applies before
any source reuse. Inspect actual files and linked inputs, not only an API
license label. Current DuckStation is a restricted-source study candidate.
GPLv2-only and GPLv2-or-later are different reuse cases. Closed-source
emulators provide only public documentation and authorized observable behavior.
No upstream implementation is copied by this assessment.

Retain the existing repository-owned workflows, task claims, independent
review and targeted verification. AI-generated assembly still needs ABI and
instruction-semantic evidence. Tests sharing a faulty helper can agree.
Source study is not permission to submit AI-authored changes to upstreams
whose contribution policy forbids them.

## Roadmap disposition

Refine existing #12, #4 and #15 acceptance and evidence; retain #2337 as the
optional low-end investigation. Correct obsolete host and diagnostic-state
descriptions. Keep [#41](https://github.com/boburning/pinch64/issues/41)'s
current Android package scope. No new package IDs or duplicate tracking
issues are needed. A dedicated CPU JIT, second renderer, bundled drivers,
ARM32 delivery, SVE baseline and wide device matrix remain evidence-dependent
proposals rather than work started by this research.
