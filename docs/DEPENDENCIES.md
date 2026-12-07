# Dependencies and provenance

[Adopted inputs](#adopted-inputs) records what the M0 workspace actually uses:
its Cargo graph and policy check, toolchain and native inputs, fixtures, and
network requirements. The [development guide](DEVELOPMENT.md#bootstrap-and-build-inputs)
owns the setup commands. The remaining sections describe the selection workflow,
planned integrations, and candidates.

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

## Adopted inputs

The manifests and `Cargo.lock` own resolved versions and crates.io checksums.
This section adds what they do not record. It was assessed on the M0-04 graph
(PR #56); update it with each adopted input.

### Cargo graph

| Direct dependency | Owner | Purpose | Enabled features | License | Upstream |
| --- | --- | --- | --- | --- | --- |
| `sha2` | `pinch64-core`; `pinch64-headless`; `pinch64-host` | Canonical state digest (`pinch64/m0-state/v1`); case program content identity; program identity in adapter state files | none (`default-features = false`) | MIT OR Apache-2.0 | [RustCrypto/hashes](https://github.com/RustCrypto/hashes) |
| `clap` | `pinch64-headless`; `pinch64-desktop` | Command and argument parsing | `std`, `help`, `usage`, `error-context`, `derive`; no colour, suggestions or terminal sizing | MIT OR Apache-2.0 | [clap-rs/clap](https://github.com/clap-rs/clap) |
| `serde` | `pinch64-headless` | Typed case manifests and results | `derive` (with `std`) | MIT OR Apache-2.0 | [serde-rs/serde](https://github.com/serde-rs/serde) |
| `serde_json` | `pinch64-headless` | `pinch64-case` and `pinch64-result` JSON | default (`std`) | MIT OR Apache-2.0 | [serde-rs/json](https://github.com/serde-rs/json) |
| `sdl3` 0.23.0 (exact) | `pinch64-desktop` | Window, renderer, keyboard and audio stream of the desktop adapter (D13) | `build-from-source-static` only | MIT; SDL itself (`sdl3-sys`, `sdl3-src`) Zlib | [vhspace/sdl3-rs](https://github.com/vhspace/sdl3-rs), [libsdl-org/SDL](https://github.com/libsdl-org/SDL) 3.4.22 |
| `sdl3-sys` 0.7.4 (exact, the version `sdl3` resolves) | `pinch64-desktop` | Feature selection only: leaves unused SDL subsystems out of the native build | `no-sdl-camera`, `-dialog`, `-gpu`, `-haptic`, `-hidapi`, `-joystick`, `-power`, `-sensor`, `-tray` | Zlib | [maia/sdl3-sys-rs](https://codeberg.org/maia/sdl3-sys-rs) |

- **Core boundary.** `pinch64-core` depends only on `sha2`. Its transitives are
  `digest`, `block-buffer`, `crypto-common`, `hybrid-array`, `typenum`,
  `cfg-if` and, on AArch64, x86 and x86-64 only, `cpufeatures`. On AArch64
  Linux (GNU and musl), Android and Apple targets, `cpufeatures` adds `libc` for
  CPU feature detection. x86, x86-64 and other AArch64 targets select
  `cpufeatures` without `libc`. Architectures outside AArch64, x86 and x86-64,
  including LoongArch64 and RISC-V, select neither. `sha2` also contains
  architecture-specific Rust intrinsics and inline assembly (for example
  `src/sha256/loongarch64_asm.rs`), compiled by `rustc` for the matching target.
  Command, encoding and UI crates stay in the adapter.
- **SDL3 native build (desktop only).** `sdl3-sys` (`links = "SDL3"`) builds
  the SDL 3.4.22 sources vendored in `sdl3-src` with CMake through the `cmake`
  and `cc` crates. The binary links SDL's static library; CMake also produces
  the shared library and the `SDL3_test` archive there, which nothing links.
  The `sdl3-sys` features above turn off the GPU, camera, joystick, haptic,
  HIDAPI, power, sensor, dialog and tray subsystems, so their native code and
  build inputs (such as `libusb`) stay out until a first real use; audio,
  video and render remain.
  `sdl3`'s build script generates Rust metadata from `sdl3-sys` and, on Linux
  and the BSDs, adds `/usr/local/lib` to the link search path. The static
  `SDL3` from the build output is what links, but a host library there remains
  visible to the linker. `pkg-config`, `rpkg-config` and `vcpkg` are compiled
  as build-script inputs and not used by this feature selection. SDL loads
  X11, Wayland, ALSA, PulseAudio, PipeWire, JACK, sndio, D-Bus and udev at run
  time. Building needs CMake, a C compiler and those development headers
  (SDL's `docs/README-linux.md`); `Required` installs the Ubuntu 24.04 list in
  [`ci.yml`](../.github/workflows/ci.yml) and prints SDL's effective
  configuration. Optional FriBidi, libthai and liburing support stays off
  because their headers are not installed. Ubuntu 24.04 has no SDL3 package,
  so building from source is the supported route there. Only the desktop
  adapter depends on this. The core, headless, host and libretro crates do not
  link SDL.
- **SDL3 vendored licenses.** SDL is Zlib. With this feature selection, the
  desktop binary links vendored `src/video/yuv2rgb` (BSD-3-Clause). SDL's
  SunPro-derived `src/libm` is compiled into a separate archive but not linked,
  because SDL uses the C library's maths, and vendored HIDAPI is not built.
  Check the symbols again when features change. A future binary distribution
  of the desktop adapter must carry SDL's Zlib and the yuv2rgb BSD-3-Clause
  notices. No such distribution exists yet.
- **Proc-macro inputs (headless and desktop).** `clap_derive` and `serde_derive` run at
  build time through `syn`, `quote`, `proc-macro2` and `unicode-ident`.
- **Build scripts (core and headless graph).** `libc`, `proc-macro2`, `quote`,
  `serde`, `serde_core`, `serde_json` and `zmij` have build scripts. Each was inspected:
  - `quote`, `zmij`, `serde` and `serde_core` query the compiler version.
    `serde`, `serde_core` and `serde_json` also generate a Rust `private.rs`,
    and `serde_json` a `private_test.rs`, in their build output directory.
  - `proc-macro2` compiles its shipped Rust probe files with the compiler to
    detect proc-macro features.
  - `libc` reads target configuration. It runs `freebsd-version` or `emcc` only
    for FreeBSD or Emscripten targets, which no adopted target selects.
  - All of them emit `cfg` flags. None compiles C, links a native library, or
    declares `links`, and no crate ships a precompiled native library. The
    desktop adapter's SDL build is the exception, described below.
- **Licenses.** Every package is `MIT OR Apache-2.0`, except `memchr`
  (`Unlicense OR MIT`), `zmij` (`MIT`), `unicode-ident` (adds `Unicode-3.0`),
  `sdl3` (`MIT`), `sdl3-sys` and `sdl3-src` (`Zlib`) and `rpkg-config` (adds
  `Zlib`).
  The workspace crates are GPL-3.0-or-later by contributor policy. No third-party source is vendored
  or patched, and no `[patch]` or git source exists.

### Policy check

[`deny.toml`](../deny.toml) configures [cargo-deny](https://github.com/EmbarkStudios/cargo-deny)
as the single advisory, license, source and ban check. It covers:

- every target, not just the build host;
- RustSec vulnerability, unsound and unmaintained notices across the whole
  graph (`unsound` and `unmaintained` set to `all`; cargo-deny's default checks
  only direct dependencies), plus yanked crates;
- a license allow-list limited to the licenses actually present, applied to
  workspace crates too. It admits `GPL-3.0-or-later` for any crate; keeping the
  workspace crates under it is contributor policy, not a scanner rule;
- crates.io as the only source;
- no unconstrained `*` version requirement on registry crates (bounded forms
  such as `1.*` are permitted). cargo-deny allows
  unversioned path dependencies of unpublished crates wherever they point;
  keeping path dependencies inside the workspace is contributor policy.

Duplicate versions warn for investigation rather than being banned by count.
The configuration has no exceptions. Install the tool with
`cargo install --locked cargo-deny@0.22.3` (MIT OR Apache-2.0) and run:

```sh
cargo deny --locked check
cargo tree --locked -d --target all
RUSTFLAGS="-W unused-crate-dependencies" cargo check --locked --workspace --all-targets
```

On the M0-04 graph, with RustSec advisory database revision `3fb8d8a`
(2026-12-07), cargo-deny reported `advisories ok, bans ok, licenses ok,
sources ok`. Cargo found no duplicate versions and the lint found no unused
crate dependencies. As a negative check, removing `MIT` from the allow-list made the
license check fail, and so did emptying `allow-registry` for the sources check.

The advisory check downloads the database, so its result depends on the date.
`Required` runs it on each PR and main integration. The same workflow runs
weekly to reassess advisories when `Cargo.lock` is unchanged. CI downloads the
upstream Linux x86-64 cargo-deny release and checks its pinned SHA-256 before
execution.

### Toolchain and inputs outside Cargo

| Input | Pin | Obtained from | Used for |
| --- | --- | --- | --- |
| Rust, Cargo, rustfmt, Clippy | `rust-toolchain.toml` (1.100.1, minimal profile) | Rustup, `static.rust-lang.org` | All builds and checks |
| C linker driver, binutils, C library headers | Host packages (`build-essential` on Debian 13) | OS distribution | Native Linux GNU linking |
| `aarch64-unknown-linux-musl` target with `rust-lld` | Same Rust release | Rustup | Optional ARM64 cross-link check |
| GitHub-hosted `ubuntu-24.04` runner, `actions/checkout` | Runner label; action pinned to commit `3d3c42e` (v7.0.1) | GitHub Actions | `Required` CI |
| Python 3, Git | Runner/host packages | OS distribution | Renovate JSON check; checkout |
| CMake, C compiler, X11/Wayland/ALSA/PulseAudio/PipeWire/JACK/sndio/D-Bus/udev headers | Host packages, per SDL's `docs/README-linux.md`; Ubuntu 24.04 list in `ci.yml` | OS distribution | Building SDL for `pinch64-desktop` |
| `libretro.h` | libretro-common `ae22deb`, SHA-256 `469b0fbe…f9da`, MIT | GitHub (`libretro/libretro-common`) | Source of the committed binding in `pinch64-libretro` (see its README); not needed to build |
| bindgen-cli with libclang | 0.73.2; libclang 18 | crates.io; OS distribution | Optional regeneration check of the libretro binding |
| cargo-deny | 0.22.3, CI archive SHA-256 in `ci.yml` | GitHub Releases in CI, crates.io for local installation | Dependency policy check |
| Renovate | Hosted GitHub app | Mend | Update PRs for the `cargo`, `rust-toolchain` and `github-actions` managers. The [dashboard](https://github.com/boburning/pinch64/issues/43) confirms it detects all three. |

### Fixtures and diagnostic inputs

- [`cases/m0-integer-seed`](../cases/m0-integer-seed/README.md) is original
  GPL-3.0-or-later work. Its program binary and its source are committed. Its
  README records the derivation of every expected value. The two reference
  manuals it cites are third-party documents. They are identified by URL and
  SHA-256 and not committed.
- [`cases/m1-input-video-audio`](../cases/m1-input-video-audio/README.md) is
  original GPL-3.0-or-later work, committed the same way. Its device register
  values and protocol layout were taken from the documentation in
  [libdragon](https://github.com/n64brew/libdragon) at commit `98154da`
  (Unlicense). No libdragon code is copied or built, and libdragon is not a
  dependency. Its README records the n64brew pages that could not be checked.
- Regenerating either binary uses LLVM's `llvm-mc` and `llvm-objcopy` (18.1.3 was
  used). That is optional, because the binary is committed and checked against
  its manifest's SHA-256. Unicorn was used once as a comparison and is not a
  dependency.
- The repository contains no ROMs, IPL/BIOS, SDK, game-derived content or
  vendored third-party diagnostics.

### Network: setup versus diagnostics

- **Setup** needs the Rustup installer, `static.rust-lang.org`,
  `index.crates.io` and `static.crates.io`. `cargo deny check advisories` also
  fetches `github.com/rustsec/advisory-db`.
- **Diagnostics** need no network. After `cargo fetch --locked`,
  `cargo build --offline` and `cargo test --offline` work, and `pinch64 case run`
  reads only committed files.
- **Evidence.** A fresh clone of `c89b427` with an empty `CARGO_HOME` fetched
  the 26 locked crates from crates.io. It then built, passed the workspace
  tests offline, and passed the seed case. That run reused an installed
  toolchain. Cold toolchain setup is covered by the M0-01 clean-checkout
  evidence in #51.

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
| Commands and structured evidence | Clap; Serde/serde_json (adopted in M0-04; see [adopted inputs](#adopted-inputs)) | Command package and typed result/manifests. Define stable consumed schemas; do not grow a custom parser or report encoder unnecessarily. |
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
