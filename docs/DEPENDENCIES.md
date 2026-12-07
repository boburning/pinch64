# Dependencies and provenance

The M0 Cargo workspace and lockfile record the core and headless packages.
The [development guide](DEVELOPMENT.md#bootstrap-and-build-inputs) documents
the pinned toolchain and linker inputs. The remaining choices below describe
planned integrations and candidates. M0-05 records adopted inputs and fixture
provenance.

Choose dependencies to reduce the engineering Pinch64 must own while preserving
its machine, host, privacy, and distribution contracts. Evaluate maintenance,
correctness, portability, build/runtime cost, and integration effort. Package
count, release recency, popularity, and lines of custom code are signals, not
acceptance targets.

## Agent workflow

Apply this workflow to the actual task, without an ecosystem survey for every
small function:

1. **Identify the requirement and owner.** Locate the core, host, integration, or
   tooling boundary responsible for the behavior.
2. **Inspect existing capabilities.** Check the standard library/normal tooling,
   then the dependencies already responsible for that area. Verify the selected
   version's API, features, supported examples, and relevant release notes.
   Documentation lookup tools help discovery; confirm version applicability in
   official documentation or source before relying on consequential behavior.
3. **Choose a focused approach.** Reuse the supported capability where it fits.
   Otherwise evaluate an established dependency or explain the concrete gap,
   platform constraint, or measured tradeoff requiring custom code. State what
   work the choice removes, avoids, or makes safer.
4. **Integrate a working slice.** Use supported configuration, generators,
   diagnostics, test/replay tools, and lifecycle facilities as appropriate.
   Exercise the real boundary before building substantial infrastructure around
   an assumed capability.
5. **Inspect the adopted inputs.** Review material features, transitives,
   native/build inputs, source provenance, licenses/notices, and ownership.
   A package's latest release does not establish a compatible integration.
6. **Verify and finish the change.** Test the affected Pinch64 behavior, record
   results and limits, reassess patches, and remove superseded code, dependencies,
   scripts, configuration, and documentation where compatibility permits. Use
   normal independent review and guarded delivery.

Keep ordinary rationale in the existing PR: **need, choice, work removed or made
safer, integration boundary, and evidence**. Use the owning issue and decision
record for consequential compiler/renderer, persistent-format, platform, or
ownership changes. A small utility does not need its own decision document or a
new owner-approval ceremony. Routine choices within accepted scope proceed
autonomously; existing architecture, spending, privacy, and authorization limits
still apply.

## Ownership and supported integration

Add a dependency at its first actual use, in the package that owns the work. Keep
reference CPU/RSP diagnostics buildable without desktop, UI, compiler, and GPU
inputs. CLI parsing and logging configuration belong to executables; host handles
belong to adapters; compiler/GPU resources are not canonical guest state.

Adapters should enforce meaningful domain policy, lifetimes, errors, bounds, or
platform isolation. Direct use of a utility API is acceptable. Avoid wrappers
that merely rename upstream APIs and speculative universal plugin frameworks.
Guest timing, memory visibility, snapshot compatibility, execution exits, and
safe code retirement remain Pinch64 responsibilities.

Apply [limits and change boundaries](ARCHITECTURE.md#limits-and-change-boundaries)
when upstream types, enums, identifiers or capacities meet a shared domain,
persisted format or consumer API. Keep their incidental representations private
to the integration; preserve supported external ABI contracts in the adapter.
Do not add wrappers around ordinary utility calls solely for hypothetical replacement.

Use documented defaults where they fit and inspect consequential departures.
Enable functionality deliberately rather than installing every optional backend.
Cargo can combine features requested through different dependency paths;
`default-features = false` in one declaration alone may not disable defaults
throughout the graph. Inspect the resolved features and duplicate versions with
normal Cargo tooling when relevant. Investigate conflicts or meaningful costs;
do not enforce a dependency-count ceiling or treat every duplicate as a defect.

## Planned adoption

These approved starting choices and evaluations come from
[Implementation Plan v1.5](IMPLEMENTATION_PLAN.md). Preserve their staged scope.
Apply the [current host verification scope](TESTING.md#current-host-verification-scope):
qualify integrations in capable authorized local/cloud environments and scope each
result to the host actually exercised. The owner's PC remains the current
hardware-specific product/performance reference; routine work needs no PC access.
Follow the [portable setup contract](DEVELOPMENT.md#portable-local-and-cloud-development)
and keep untested host claims pending without blocking unrelated work.

| Component | Role | Adoption/qualification requirement |
| --- | --- | --- |
| Rust/Cargo | D02; machine, tools, shared host logic | Pin the stable toolchain, commit applicable lockfiles, and use locked verification. Keep diagnostic dependencies small. |
| [paraLLEl-RDP](https://github.com/Themaister/parallel-rdp) | D07/D09; initial production renderer and existing shaders | Qualify the selected renderer, Granite subset, shader inputs, and native build together. Reuse export/conformance/replay tools. Preserve source-memory visibility, completion, auxiliary state, VI, lifetime, and snapshots. |
| Vulkan integration/tooling | D08; graphics host interface | Separate SDK version from runtime requirements. Inspect upstream profiles and fallback code, then exercise required/optional capabilities through the PC desktop/libretro paths. Qualify Android and other drivers separately when pursued. |
| [Cranelift](https://cranelift.dev/) | D10; first native CPU backend | Select a compatible patched crate family. Evaluate existing module/JIT allocation, symbols, and relocation facilities before custom machinery. Qualify native execution, guest exits, code lifetime, and deployment cost. |
| [paraLLEl-RSP](https://github.com/libretro/parallel-rsp) | D18; reuse evaluation | Inspect actual native inputs and reuse relevant instruction/fuzzer tools. Check exits, scheduling, DMA/status, state, invalidation, and debugging. A comparator remains a valid outcome. |
| SDL3 and egui | D13; desktop services and initial/developer UI | Reuse SDL services before another platform stack. A minimal SDL diagnostic can precede UI. When UI is needed, qualify the native SDL/binding/event-adapter/egui/renderer combination and GPU ownership together. |
| Kotlin and Android native tooling | D13; thin Android shell | Select a supported AGP/Kotlin/Gradle/JDK/NDK set at its first use. Reuse supported Kotlin/build integration and evaluate JNI/cargo-ndk before custom glue. Preserve suitable build/model checks; [Android Studio/AVD execution](TESTING.md#optional-android-development-on-the-pc) is an optional route for loading, storage, surfaces, lifecycle and page-size checks, with no current setup or success gate. Physical-device qualification remains separately scoped evidence. |
| [Libretro headers/interfaces](https://github.com/libretro/libretro-common/blob/master/include/libretro.h) | D14; frontend adapter | Pin canonical interfaces actually used and verify wrapper/generated-binding coverage. Qualify ABI, callback/resource ownership, and Vulkan negotiation against a real frontend. |
| [nemu64-test](https://github.com/thelemmy/nemu64-test), [libdragon](https://github.com/n64brew/libdragon) | Diagnostic/evidence candidates | Pin redistributable fixtures and their build inputs separately from the emulator toolchain. Reuse suitable diagnostic output and tests as behavior becomes implemented. |

## Candidates at their first use

The December 7, 2026 audit identified these reuse opportunities. They are
candidates, not a mandatory package list or fixed-version inventory. Recheck
current releases, maintenance, features, and compatibility at adoption.

| Need | Candidate or existing facility | Boundary and limit |
| --- | --- | --- |
| Commands and structured evidence | Clap; Serde/serde_json | Command package and typed result/manifests. Define stable consumed schemas; do not grow a custom parser or report encoder unnecessarily. |
| Errors, identity, observation | thiserror; BLAKE3; tracing | Add where useful. Preserve explicit guest outcomes, canonical bytes for digests, and bounded host logging separate from deterministic guest records. |
| Compact snapshots | Postcard evaluation if a binary codec is needed | Check maintenance/advisories and optional features. The audit found Bincode unmaintained and Postcard defaults selecting an older heapless; reassess the actual graph. A codec does not define schema compatibility, bounded decoding, complete state, or canonical floating-point bits. |
| Standalone save replacement | atomic-write-file evaluation; tempfile for fixtures | Qualify durability/recovery and platform semantics. Atomic rename alone does not establish durable storage; retain exactly one save owner per adapter. |
| CPU floating-point reference | Berkeley SoftFloat/TestFloat; rustc_apfloat evaluation | Bounded M2 COP1 comparison/slow-path investigation. Check operation coverage, guest NaN/rounding/flag behavior, and instance state. These do not replace RSP vector semantics or require all runtime arithmetic in software. |
| Focused testing and measurement | cargo test first; Proptest, cargo-fuzz, Criterion, or another tool at an actual need | Reuse generation/shrinking/benchmarks instead of custom frameworks. Preserve minimized regression inputs and independent expectations. Keep specialist toolchains separate when appropriate. |
| Host audio queue | Existing host queue; rtrb only for a demonstrated SPSC gap | Preserve ownership and bounded full/empty/lifecycle behavior; avoid a second audio stack or a custom lock-free buffer. |

MLIR/LLVM with ORC/JITLink, copy-and-patch, Slang migration, solver tools, and
parallel execution remain bounded experiments. Do not make them universal runtime
dependencies. Each experiment needs a concrete question, baseline, and recorded
adopt/narrow/defer/reject result.

For optional compiled-block reuse, evaluate
[Cranelift JIT/object facilities](https://github.com/bytecodealliance/wasmtime/blob/main/cranelift/docs/index.md)
and its [incremental-cache primitives](https://docs.wasmtime.dev/api/cranelift_codegen/incremental_cache/index.html)
against the selected release before custom artifact serialization. Versionless
development documentation may describe unreleased APIs. Existing facilities do
not supply guest validity, relocation/loading, publication, lifetime, or snapshot
rules. Validate those in M3-08/M3-09 before adoption.

N64Recomp, N64ModernRuntime, ctrnative, and ARMSX2 remain research inputs under
D21/D22, not incorporated runtime dependencies. The shared machine preserves its
own state, timing, RSP, rendering, and host-quality contracts.

## Versions, provenance, and patches

Choose supported, appropriately patched inputs that work together. Update coupled
API/native families together; a maintained older component can be appropriate
when a tested compatibility constraint requires it. Record that reason and a
condition for reconsideration. Avoid indefinite workaround pins or forks merely
to force individually newest components together.

Use conventional compatible requirements in Cargo manifests and let committed
lockfiles record the resolved graph. Exact manifest constraints need a concrete
reason; do not hand-edit lockfiles or keep a second handwritten transitive-version
list. Pin the toolchain, action commits, and native/tool/source inputs not covered
by the lockfile. Do not silently substitute a floating upstream branch.

At adoption, record purpose, upstream URL, exact version/revision, incorporated
files and material transitive/native inputs, licenses/notices, local changes,
build procedure, and integration owner beside the integration or in a concise
inventory. Include build scripts, generators, shader inputs, SDKs, and fixture
toolchains. A new Rust binding does not prove its bundled/linked native library
is current; a Cargo scan does not inventory all separately vendored source.

Original code is GPL-3.0-or-later as described in [COPYING](../COPYING.md). Inspect
the actual incorporated files and preserve applicable third-party terms and
notices. Do not publish proprietary games, firmware, SDK material, or game-derived
captures without applicable redistribution rights. Keep personal saves,
credentials, and private diagnostics out of the repository.

Keep necessary patches/forks narrow, with a reason, owner, regression evidence,
upstream revision, and removal condition. Prefer an upstream correction when
practical; an upstream response is not an automatic delivery prerequisite.
Reassess patches on relevant upgrades. Finish replacements and remove obsolete
internal paths while preserving user data, accepted behavior, external
compatibility, and required reference/fallback execution.

## Updates and verification

Renovate proposes updates; verify actual activation and manager coverage as
manifests/native declarations enter the repository. A configuration file alone
does not establish that the app operates. Use supported grouping/scheduling for
related updates, without large unrelated bundles or one custom updater per stack.
Do not add hypothetical managers or recurring services before their inputs exist.

Review relevant release notes for fixes, changed defaults/APIs, platform/toolchain
requirements, native inputs, and opportunities to remove local code or patches.
A patch/minor label does not prove behavioral compatibility. Use a regular flow of
updates; any routine release-age delay must have a purpose and a route for urgent
fixes. It must not silently leave a known applicable security fix pending.

Verify the affected Pinch64 contract with focused evidence:
command/result behavior for CLI changes; bounds, compatibility, continuation, and
recovery for codec/save changes; actual execution/lifetime and relevant host
behavior for compiler, renderer, or FFI changes. Reuse appropriate upstream
facilities. Do not reproduce whole upstream suites or run exhaustive host/game
matrices for ordinary updates. See [TESTING](TESTING.md).

After the first resolved graph exists, use one coherent advisory/license/source
check, such as cargo-deny, with reviewed configuration and justified exceptions.
Use existing alerts or a suitable recurring check so new advisories are assessed
even when the lockfile is unchanged. Do not assume Renovate's alert option enables
GitHub's separate alert setting. Additional scanners/runners must solve a
demonstrated gap; scans and compilation do not establish emulator correctness.

Use Cargo's own graph/unused-dependency capabilities where supported before
adding another analyzer. Preserve coverage limits, investigate meaningful
duplicates, and keep useful failure inputs. Manifest, lockfile, native-input, and
configuration changes receive the affected checks and the normal independent
review/guarded merge process in [DEVELOPMENT](DEVELOPMENT.md).

## Primary guidance

- [Cargo manifests and lockfiles](https://doc.rust-lang.org/cargo/guide/cargo-toml-vs-cargo-lock.html),
  [features](https://doc.rust-lang.org/cargo/reference/features.html),
  [workspaces](https://doc.rust-lang.org/cargo/reference/workspaces.html),
  and [build scripts](https://doc.rust-lang.org/cargo/reference/build-scripts.html).
- [Renovate noise reduction](https://docs.renovatebot.com/noise-reduction/) and
  [configuration](https://docs.renovatebot.com/configuration-options/).
- [cargo-deny checks](https://embarkstudios.github.io/cargo-deny/checks/index.html)
  and [GitHub Actions security guidance](https://docs.github.com/en/actions/reference/security/secure-use).
- Serialization audit evidence: [Bincode maintenance advisory](https://rustsec.org/advisories/RUSTSEC-2025-0141),
  [Postcard feature documentation](https://docs.rs/postcard/latest/postcard/),
  and [heapless advisory](https://rustsec.org/advisories/RUSTSEC-2026-0575).
  Advisory applicability depends on actual versions/features/use; these are not
  findings of vulnerabilities in this bootstrap.
- [SoftFloat](https://www.jhauser.us/arithmetic/SoftFloat.html),
  [TestFloat](https://www.jhauser.us/arithmetic/TestFloat-3/doc/TestFloat-general.html),
  and [rustc_apfloat](https://docs.rs/rustc_apfloat/latest/rustc_apfloat/).
- [Atomic writer](https://docs.rs/atomic-write-file/latest/atomic_write_file/) and
  [temporary-file persistence](https://docs.rs/tempfile/latest/tempfile/struct.NamedTempFile.html#method.persist).

The [research basis](IMPLEMENTATION_PLAN.md#15-research-basis-and-primary-references)
contains additional comparators. Appearance in a research list does not make a
component adopted or prove its correctness/performance for Pinch64.
