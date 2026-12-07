# Dependencies and provenance

Pinch64 is at repository bootstrap. The choices below are approved starting points, evaluations or research inputs from [Implementation Plan v1.4](IMPLEMENTATION_PLAN.md); they are not claims that packages or native components are installed, pinned or integrated. M0-05 records the initial adopted dependencies and reproducible build inputs.

## Ownership before new infrastructure

Before writing reusable infrastructure or adding a dependency, inspect the existing capability owner's installed-version API, official documentation and relevant release notes. Reuse supported behavior when it fits the machine and host contracts. Explain a concrete missing capability, platform constraint or measured tradeoff when custom code is needed.

Keep adapters for meaningful domain policy, platform isolation, ownership and error boundaries. Avoid wrappers that merely rename an upstream API, duplicate tooling and a general plugin framework before the N64 requirements justify one. A dependency does not supply Pinch64-specific integration guarantees merely because it solves a related problem.

## Planned adoption

| Component | Decision and intended role | Adoption/qualification requirement |
| --- | --- | --- |
| Rust toolchain and Cargo | D02; machine, tools and shared host logic | Pin the selected stable toolchain, commit applicable lockfiles and use locked verification. Keep GPU-free diagnostic dependencies small. |
| [paraLLEl-RDP](https://github.com/Themaister/parallel-rdp) | D07/D09; initial production renderer and existing shaders | Pin source/build inputs and inspect actual incorporated files/transitives. Qualify source-memory visibility, completion, auxiliary state, VI, resource lifetime and snapshots. |
| Vulkan integration/tooling | D08; graphics host interface | Separate SDK version from runtime requirements. Establish features/limits through actual desktop/Android integration and libretro negotiation. Optional extensions retain a supported path. |
| [Cranelift](https://cranelift.dev/) | D10; first native CPU backend | Pin the adopted crates/source and qualify actual native execution, guest-state exits, code lifetime, host executable memory and deployment costs. |
| [paraLLEl-RSP](https://github.com/libretro/parallel-rsp) | D18; approved reuse evaluation | Check exits, scheduling, DMA/status, state access, invalidation and debugging. Reuse only with a sound adaptation; a comparator remains a valid outcome. |
| SDL3 and egui | D13; desktop services and initial/developer UI | Select supported current versions during adoption; keep dependencies outside reference diagnostic execution. |
| Kotlin and Android native tooling | D13; thin Android shell | Pin build inputs when the adapter is introduced; exercise real native loading, storage, surfaces and lifecycle early. |
| [Libretro headers/interfaces](https://github.com/libretro/libretro-common/blob/master/include/libretro.h) | D14; first-class frontend adapter | Pin the headers actually used; qualify C ABI, callback/resource ownership and Vulkan negotiation against a real frontend. |
| [nemu64-test](https://github.com/thelemmy/nemu64-test) and [libdragon](https://github.com/n64brew/libdragon) | Diagnostic/evidence candidates | Resolve current upstream and pin the chosen revision; verify redistribution terms for every included diagnostic and build input. |

The [full research basis](IMPLEMENTATION_PLAN.md#15-research-basis-and-primary-references) identifies additional comparators and source material. A source appearing there does not make it an adopted dependency or establish its correctness/performance for Pinch64.

## Conditional tools and reuse

MLIR/LLVM with ORC/JITLink, copy-and-patch, Slang migration, solver tools and parallel execution remain bounded experiments. Do not make all of them universal runtime dependencies. An experiment needs an explicit question, a meaningful baseline and a recorded adopt/narrow/defer/reject result.

For optional compiled-block reuse, evaluate [Cranelift JIT/object facilities](https://github.com/bytecodealliance/wasmtime/blob/main/cranelift/docs/index.md), [incremental-cache primitives](https://docs.wasmtime.dev/api/cranelift_codegen/incremental_cache/index.html) and [JITModule lifetime requirements](https://docs.wasmtime.dev/api/cranelift_jit/struct.JITModule.html) before custom artifact serialization. They do not supply guest instruction visibility, publication, relocation/loading, lifetime or snapshot rules. Validate those in M3-08/M3-09 before adoption.

[N64Recomp](https://github.com/N64Recomp/N64Recomp), [N64ModernRuntime](https://github.com/N64Recomp/N64ModernRuntime), ctrnative and ARMSX2 are research inputs. Their runtime and tuning mechanisms are not incorporated by D21/D22. The shared machine must preserve its own state, timing, RSP and rendering contracts.

## Record each adopted component

At adoption, record the component and purpose, upstream URL, exact version/revision, incorporated files and transitive/native inputs, license/notices, local modifications, build procedure and integration owner/boundary. Keep the record beside the actual integration or in an appropriate concise dependency inventory; avoid a competing hand-maintained copy of the lockfile.

Original Pinch64 code uses GPL-3.0-or-later as described in [COPYING](../COPYING.md). Preserve applicable third-party terms and notices. An upstream top-level license is a starting point, not a substitute for checking the files/revisions actually incorporated. Do not include proprietary games, firmware, SDK material or game-derived captures in public fixtures without redistribution rights; private comparison runs identify exact content and retain evidence locally.

Pin actions to immutable commits and build tools/source to reproducible versions or revisions. Do not silently substitute a floating upstream branch for an unavailable release. Keep unavoidable patches or forks narrow, with a reason, owner, relevant regression evidence and removal condition.

## Updates and automation

Renovate proposes dependency updates under the repository configuration; it does not waive independent review or applicable checks. A config file alone is not evidence that the app has access or is operating. Verify activation separately from configuration.

For an update, examine relevant upstream changes, API/behavior compatibility, license/provenance changes, security fixes and the affected host/build boundary. Run meaningful conformance and integration checks for the risk. Compiler, renderer and native-interface changes need evidence at their actual execution boundary; exhaustive host/game matrices are not an ordinary dependency-PR requirement.

Use [DEVELOPMENT](DEVELOPMENT.md) for review, merge and cost controls and [TESTING](TESTING.md) for proportionate verification. Update the source and lockfiles deliberately; avoid workaround pins, permanent forks or duplicated tooling solely to improve an analysis score.
