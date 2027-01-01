# Dependencies and provenance

This guide records dependency decisions, integration obligations, and provenance.
Manifests own requirements and lockfiles own resolved versions.
[Development](DEVELOPMENT.md#bootstrap-and-build-inputs)
owns setup commands.

| Task | Start here |
| --- | --- |
| Reuse or select a dependency | [Selection workflow](#agent-workflow), [integration ownership](#ownership-and-supported-integration) |
| Check a build or fixture input | [Cargo graph](#cargo-graph), [toolchain and native inputs](#toolchain-and-inputs-outside-cargo), [fixture provenance](#fixtures-and-diagnostic-inputs) |
| Change paraLLEl-RDP | [Pinned revision, build and boundary](#parallel-rdp-integration), [architecture contract](ARCHITECTURE.md#graphics-restore-and-persistence) |
| Review an earlier evaluation | [Candidates and experiment records](#candidates-at-their-first-use) |
| Review an update or alert | [Triage](#triage-and-ownership), [automation coverage](#automation-coverage), [verification](#research-improve-and-deliver) |

Choose dependencies to reduce the engineering Pinch64 must own while preserving
its machine, host, privacy, and distribution contracts. Evaluate maintenance,
correctness, portability, build/runtime cost, and integration effort. Package
count, release recency, popularity, and lines of custom code are signals, not
acceptance targets.

## Agent workflow

Use the steps relevant to a new dependency, a change to an integration or
a build-or-buy choice. A routine fix using an existing API needs no survey.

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

### Choose an engineering tool

Start with the [task index](README.md), the command's callers and its
tests. Extend the smallest existing owner or use a supported tool. Explain
the gap a new entry point fills in the usual PR rationale.

- Keep machine behavior, save and state formats, and shared emulator facts
  in the owning Rust crate. Expose what observers need through an existing
  command. Preserve [independent expectations](TESTING.md#evidence-and-independent-expectations)
  that can detect a faulty producer.
- Default to Rust for durable first-party logic. Put reusable behavior in
  focused libraries and expose ordinary developer operations through
  [Cargo tasks](DEVELOPMENT.md#developer-commands). Keep the diagnostic
  independent of developer tools. Use direct, separately trusted helpers
  for early selection and installed hooks. Keep framework adapters small.
  Document specialist libraries, upstream generators and any independent
  references that need another runtime with the command.
- Keep disposable work in owned scratch space. When another contributor,
  workflow or published result will rely on it, record the command, inputs,
  assumptions, supported hosts and a failure case in its guide or study.
  Reconsider the implementation when shared domain logic, repeated drift,
  missing host capabilities or measured cost justify the change.

When replacing or retiring a tool, check its callers, recovery steps,
historical evidence, independent controls and source obligations before
removing the old path.

## Ownership and supported integration

Add a dependency at its first actual use, in the package that owns the work. Keep
reference CPU/RSP diagnostics buildable without desktop, UI, compiler, and GPU
inputs. CLI parsing and logging configuration belong to executables; host handles
belong to adapters; compiler/GPU resources are not canonical guest state.

Adapters should enforce meaningful domain policy, lifetimes, errors, bounds, or
platform isolation. Direct use of a utility API is acceptable. Avoid wrappers
that merely rename upstream APIs and speculative universal plugin frameworks.
Guest timing, memory visibility, snapshot compatibility, execution exits, and
safe code retirement remain Pinch64 responsibilities. Use workspace dependency declarations for versions
and common features shared by multiple crates. Select dependencies in each owning
crate and keep its optional integrations explicit. Cargo features are additive,
so a shared feature declaration applies to every inheriting use.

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

For Cargo inputs use the requirements in the [workspace](../Cargo.toml)
and member manifests and exact resolutions and checksums in the
[lockfile](../Cargo.lock). The following notes explain integration, provenance
and decisions. Dated observations apply to the graph inspected at the time.

### Agent workflow inputs

The instruction-only [repository skills](SKILLS.md) record active
third-party adaptations in the [provenance file](../tools/skills/provenance.json).
The retired QML workflow keeps its [source fingerprints](../tools/skills/evals/retired-qml/provenance.json)
and [BSD-3-Clause notice](../tools/skills/evals/retired-qml/LICENSE.txt)
beside its evaluation. Neither discovery catalog loads it.
The [candidate assessment](audits/2026-12-11-agent-skills.md) records other
dispositions. Use normal reviewed updates; skill instructions are not trusted
merely because they come from an official or popular collection.

[Developer commands](DEVELOPMENT.md#developer-commands) use Cargo's lock
and workspace versions. The dispatcher uses just the standard library.
These members stay outside the default build. The [migration
inventory](audits/2026-12-30-rust-first.md#scope-and-cutovers) records
their callers and the measured setup alternatives.

| Owner | Direct inputs and purpose |
| --- | --- |
| [Repository](../crates/pinch64-repo/Cargo.toml) | TOML and Serde read toolchain, lock and auxiliary pins. SHA-256 checks downloads and generated skill mirrors. Rustup, Cargo, curl and tar perform the installations. |
| [CI](../crates/pinch64-ci/Cargo.toml) | Clap, Serde JSON and `time` handle command, event and timestamp formats. `glob` matches workflow paths, `dunce` normalizes Windows paths and `signal-hook` manages interruption. Git, GitHub CLI and Cargo remain the system interfaces. |
| [Android checks](../crates/pinch64-android-tools/Cargo.toml) | `zip` and `roxmltree` read APKs and reports. On Linux, `rustix` supports device coordination, `png` decodes captures and `moxcms` handles color profiles. The Gradle wrapper, SDK and NDK still own compilation and platform inspection. |
| [Artifact I/O](../crates/pinch64-artifacts/Cargo.toml) | Serde JSON with `float_roundtrip` preserves distinct floating observations. The reader rejects duplicate keys and integers outside the signed or unsigned 64-bit ranges. `sha2` fingerprints streams and `tempfile` publishes new artifacts without overwriting existing files. |
| [Program preparation](../crates/pinch64-program/Cargo.toml) | Clap and TOML read requests and maps. `rand_mt` reproduces exploration seeds, `which` finds tools, and `ctrlc` coordinates interruption with child cleanup. Unix `rustix` sets the private file creation mask. |
| [Benchmark and survey](../crates/pinch64-bench/Cargo.toml) | [shared_child](https://github.com/oconnor663/shared_child.rs) supports timed waits and concurrent cancellation. `time` validates dates, `regex` checks Unicode labels, [encoding_rs](https://github.com/hsivonen/encoding_rs) decodes Shift JIS titles, and `indexmap` with Serde JSON raw values preserves untouched inventory entries and ordering. |
| [Movie and catalog checks](../crates/pinch64-bench/src/catalog.rs) | RustCrypto [md-5 and sha1](https://github.com/RustCrypto/hashes) with defaults off match legacy DAT checksums. `crc32fast`, `zip` and `flate2` with Rust `zlib-rs` verify bounded ZIP members for movies and private inputs. |
| [Route evidence](../crates/pinch64-route/Cargo.toml) | Independent parsers for route clocks, guest input, frames, audio and saves share the strict artifact reader. Used by the benchmark CLI and headless integration tests. |
| [Catalog](../crates/pinch64-catalog/Cargo.toml) and [checks](../crates/pinch64-catalog-check/Cargo.toml) | `roxmltree` parses the pinned DAT for surveys, replay, publication and local validation. `syn` and `regex` inspect hardware and upstream table sources offline. |
| [Static site](../crates/pinch64-site/Cargo.toml) | `icu_normalizer` and `unicase` support Unicode search and sorting. `url`, `percent-encoding` and `time` validate public links, release data and timestamps. Node runs the browser search code independently. |
| [Guest and shader checks](../crates/pinch64-conformance/Cargo.toml) | `toml` and `regex` read walk receipts and diagnostic output. `signal-hook`, `rustix` and `windows-version` handle interruption and host identity. The guest toolchain, nm, objdump and SPIRV-Tools still supply independent evidence. |
| [Desktop control](../crates/pinch64-control/Cargo.toml) | Clap and Serde JSON drive loopback sessions. SHA-256 and `hex` identify probes, saves and scanouts. `pinch64-ci` reads Git metadata and `pinch64-artifacts` bounds child cleanup. `dunce`, `tempfile`, `shlex` and `signal-hook` support isolated runs and reproduction. On Unix, `libc` supplies nonblocking flags for bounded evidence reads. On Linux it also supplies uinput layouts and ioctl encodings. `rustix` polls descriptors, checks access, timestamps feedback and signals the owned desktop. |
| [Linux private inputs](../crates/pinch64-bench/src/library.rs) | `unicase` compares names, `percent-encoding` escapes URL components and `which` locates 7-Zip. curl handles HTTPS. 7-Zip handles 7z and ZIP compression methods outside the Rust reader. |
| [Timing and platform controls](../crates/pinch64-bench/Cargo.toml) | `num-rational` with big integers and `num-traits` support exact clock comparisons and rounding. WSL uses `rustix` to bound pipe I/O and pair Linux clocks with Windows Stopwatch. Windows uses `gethostname` and `windows-version` for sweep identity and [windows](https://github.com/microsoft/windows-rs) 0.101.0 for Win32 COM, UI Automation, performance counters, processes and named mutexes. |

The private survey decodes cartridge titles with `encoding_rs` 0.8.44.
The crate's [copyright notice](https://docs.rs/crate/encoding_rs/0.8.44/source/COPYRIGHT)
distinguishes the MIT or Apache-2.0 code from the
[WHATWG data](https://docs.rs/crate/encoding_rs/0.8.44/source/LICENSE-WHATWG)
under BSD-3-Clause. The [exception](../deny.toml) covers this version only.
Keep those notices in any source copy and reproduce the required notices
with any distribution of the tool. The player and core do not link it.

The [optional hook helper](../tools/hooks/README.md) is a non-default
workspace member for Linux and macOS. It uses
[shlex](https://github.com/comex/rust-shlex) for shell words and launcher
quoting, [rustix](https://github.com/bytecodealliance/rustix) for no-follow
file access and process groups, and [getrandom](https://github.com/rust-random/getrandom)
for per-invocation identities. [signal-hook](https://github.com/vorner/signal-hook)
uses its atomic flag API for runner interruption with default features disabled.
It reuses `signal-hook-registry` and `libc`. These crates offer MIT or Apache-2.0
terms. Hook dependencies do not enter the emulator through this helper.

The [early CI selector](../tools/ci/select_checks.rs) needs only the Rust
standard library to compile. Its Git parser also supplies the installed
helper. The [selection contract](DEVELOPMENT.md#check-selection)
describes when the runner additionally needs `jq` and Cargo.

The [Project workflow helper](../crates/pinch64-project/Cargo.toml) is a
non-default Cargo member. It reuses `pinch64-ci` for bounded command reads
and exact workflow checks. It uses [base64](https://github.com/marshallpierce/rust-base64)
to read the snapshot from GitHub and [percent-encoding](https://github.com/servo/rust-url)
for REST paths and search queries. Both already appear in the lockfile and
offer MIT or Apache-2.0 terms. The [workflow contract](DEVELOPMENT.md#task-context-and-updates)
describes GitHub CLI and curl access.

### Standalone ZIP loading

`pinch64-host` uses the MIT-licensed `zip` 9.10.1
[iterator](https://github.com/zip-rs/zip2/blob/v9.10.1/src/read/zip_iterable.rs)
to walk the central directory without materializing it or collapsing duplicate
names. Its unstable API requires the exact version pin. Pinch64 enables local
header checks against the directory. The reader accepts a
[full local timestamp field](https://github.com/zip-rs/zip2/pull/1404) even
when only the modification time is flagged. The resolved path uses `flate2`
and Rust `zlib-rs` for Deflate, with explicit stream-end and byte-count
checks. `crc32fast` verifies each eligible cartridge's decoded CRC.
Other compression methods and encryption
features are disabled. The player service enables `pinch64-host/archive-content`.
The headless diagnostic, libretro core and Android shell keep their
existing delivery contracts. No native compression library or process is needed.
See the [loading contract](ARCHITECTURE.md#local-cartridge-content-preparation).

### Standalone 7z loading

The same feature uses the Apache-2.0 licensed `lzma-rust2`
([source](https://github.com/hasenbanck/lzma-rust2)) for raw LZMA and LZMA2
decoding only. Without its `optimization`, `encoder` and `xz` features it is
safe Rust with no further dependencies. `pinch64-host` reads the 7z container
itself, from the format description in the public domain
[LZMA SDK](https://www.7-zip.org/sdk.html). The container crates that were
evaluated under [#590](https://github.com/boburning/pinch64/issues/590)
(`sevenz-rust2` through 0.30.0 and `sevenz-turbo` through 0.31.5) do not let
a caller require the exact end of an LZMA2 stream for data and headers.
Reconsider one of them if it adds that together with one total memory limit.

### Developer packaging

[`pinch64-package`](../crates/pinch64-package/Cargo.toml) uses the locked
`zip`, `tar`, `flate2` and `zlib-rs` crates for archive I/O. Only the package
tool enables `lzma-rust2/xz` to collect the pinned libfuse license. Native
probes use `libloading`, `x11rb` with XTEST and `windows-sys` for the core ABI,
X11 and Win32. Products have no dependency on the package tool. See
[package setup](../tools/package/README.md) for the host programs and
the scope of each build and check.

### Standalone player

`pinch64-player` owns the session, controller, progress and audio services.
Only [`pinch64-slint`](../crates/pinch64-slint/Cargo.toml) depends on the UI
toolkit in the desktop player. Select its [package and `player` feature](../crates/pinch64-slint/README.md#build-from-source)
explicitly because headless also builds a `pinch64` binary. See
[D34](DECISIONS.md#d34-delivery-boundaries) for runtime defaults.

The [Slint 1.19.1 release](https://github.com/slint-ui/slint/releases/tag/v1.19.1)
was rechecked on December 18, 2026. The [project](../crates/pinch64-slint/slint-project.json)
selects language edition 1.19. The build script selects Fluent and embeds
the resources as files. Keep runtime and build tooling in the same minor
series because of the [versioned Winit API](https://docs.rs/slint/1.19.1/slint/winit_030/).
Renovate groups the Slint release family. Update the exact backend selector, internal testing backend and build-time
parser with the toolkit. Check the release notes and refresh both target
graphs. Only the build script uses the internal compiler API. It reads the
same Slint syntax used by `slint-build` to generate the development
translations in Cargo's output directory. No translation utility or locale
file is required at installation. Keep the testing backend in tests.

The Home illustration uses [image](https://github.com/image-rs/image)
(MIT OR Apache-2.0) for filtering at the window's physical pixel size.
The UI needs no defaults. Slint already enables JPEG and PNG on both desktops.

For MSVC builds the player build script uses the already locked
`find-msvc-tools` to locate the Windows SDK resource compiler for the
[executable icon](FRONTEND.md#brand-permissions). It falls back to `rc.exe`
on the developer prompt's path. This adds no player runtime dependency.

Use this check with each of `x86_64-pc-windows-msvc` and
`x86_64-unknown-linux-gnu` as `TARGET`.

```sh
cargo tree --locked -p pinch64-slint --features player --target "$TARGET" -e normal,build -f '{p} {f} {l}'
cargo tree --locked -p pinch64-player -e normal,build,dev --prefix none
```

The two selected desktop graphs use Winit with FemtoVG/WGPU and software.
Automatic initialization leaves the software startup override available.
The Linux file chooser uses the desktop portal and requires a running
session bus and a file chooser backend such as GTK. The `rfd` Wayland feature
uses the compositor’s xdg-foreign-v2 exporter to associate a native parent.
The desktop shares one registry on its owned Wayland display and renews
the export for each picker. Without the exporter, it requests an unparented
portal dialog. X11 requires
`libxkbcommon-x11` at runtime. Fontconfig development files support the
Linux build. Use the native chooser on Windows. The player reads and follows
the portal's `org.freedesktop.appearance` contrast preference on Linux and
the system contrast setting and palette on Windows. These subscriptions
are optional. Without a settings service, the player keeps its ordinary
light or dark colors. Keep the renderer and SDL builds and their notices.
The desktop production graph excludes Qt, the Slint
interpreter, the testing backend, MCP, live preview and Skia. The lock and
all-target audit include additional platform code, including the Apple
Skia path. The small `tiny-skia` Rust rasterizer is a separate dependency.
The service, core, headless and libretro graphs exclude Slint.

The Apple and Android game builds compile Skia's host dependency
`bindgen` 0.73.2, even with the cached Android Skia binaries. It passes a
`syn::File` to `prettyplease` 0.3.0. Both need the same `syn` 3. Even a
targeted Cargo update can [move only bindgen to syn 2](https://github.com/rust-lang/rust-bindgen/issues/3448)
and break compilation. The [repository test](../crates/pinch64-repo/src/setup.rs)
compares their direct dependencies in the root lock. If they split, restore
the shared `syn` version for these two crates, leave unrelated `syn` 2 users
alone and run the [locked Android check](../android/README.md#check-a-revision-on-linux).

Choose [Slint's GPLv3 option](https://github.com/slint-ui/slint/blob/v1.19.1/LICENSE.md).
Preserve the GPL-3.0-only notices when distributing the combined GPLv3
player and its corresponding source. Pinch64's own sources remain under
GPL-3.0-or-later. Preserve copyright, attribution and license texts for the
chosen packages and their bundled resources. Review the [Slint resource
declarations](https://github.com/slint-ui/slint/blob/v1.19.1/REUSE.toml)
separately from the crate licenses. In particular, cover the [Fluent
icons](https://github.com/microsoft/fluentui-system-icons/blob/main/LICENSE),
the [Android spline](https://github.com/slint-ui/slint/blob/v1.19.1/internal/core/animations/simulations/android/spline.rs)
and the [Wayland title font](https://github.com/PolyMeilex/sctk-adwaita/blob/d5f343c45c04d4a026db57f76760819b7325db00/src/title/ab_glyph_renderer.rs)
(Cantarell, OFL 1.1). Check redistributable sources for additional assets
even when a renderer or style is absent from a binary. Include the
[clipboard-win license](https://github.com/DoumanAsh/clipboard-win/blob/a71229f8eab05000491982a0e6b4b3e66b3e0c6c/LICENSE)
and [MPL 2.0](https://www.mozilla.org/en-US/MPL/2.0/#distributing-executable-form)
terms and source location for `option-ext`. The optional private branding
directory stays external.

#### Published Qt packages

Keep the original source, notices and shared-library replacement
instructions for existing Qt/ICU releases available. This includes Qt
Base, Declarative and SVG libraries and plugins in the 6.12.1 packages.
Retain the license texts of the files actually distributed. The
[archived SDK inventory](https://github.com/boburning/pinch64/blob/99d88dce01208e87186348cb3e2c3f48485e5635/docs/DEPENDENCIES.md#L458-L459)
identifies the Linux and Windows archives and the original workflow pins.
See [Qt open-source obligations](https://www.qt.io/development/open-source-lgpl-obligations).

### Android cartridge player

The [optional debug launcher](../android/README.md#optional-cartridge-player)
uses the same Slint version and GPLv3 choice. Its
[Android activity backend](https://docs.rs/slint/1.19.1/slint/android/)
uses `android-activity` 0.6.2, a NativeActivity subclass, and Skia for
the Android window. It has no Winit or desktop UI requirement. The guest
still uses the shared Vulkan renderer. RSP blocks compile through the
[Cranelift graph](#cargo-graph). Android 8 and 9 kill an app that makes the
`membarrier` call Cranelift needs on ARM64
([Android 10 added it to the filter](https://android.googlesource.com/platform/bionic/+/refs/heads/android10-release/libc/SECCOMP_WHITELIST_COMMON.TXT)),
so the activity interprets the RSP there. Keep the diagnostic build
independent of this optional graph.

Android [can omit a touch release](https://developer.android.com/reference/android/view/MotionEvent#consistency-guarantees).
Slint 1.19.1's public pointer exit drops the grab but leaves the
[gesture recognizer](https://docs.rs/i-slint-core/1.19.1/src/i_slint_core/input.rs.html#2476-2518)
tracking the finger. A different ID on return can then revive the old
press. The optional player uses the already linked `i-slint-core` directly
to send the backend's internal touch cancellation for each
[Android pointer ID](https://android.googlesource.com/platform/frameworks/native/+/refs/heads/main/include/input/Input.h#201)
while the worker ignores input. Only the [window adapter](../crates/pinch64-android/src/game/lifecycle.rs)
and its tests need that event format. Keep the exact version aligned with
Slint. On update, recheck the ID range, treatment of absent IDs and
release ordering with the [window tests](../crates/pinch64-android/README.md#optional-cartridge-session).

For a renderer or toolkit update, check the resolved features separately
for both Android targets. Review the publisher's asset digests, the unpacked
key, license and native inputs for each ABI. Update the pinned binding and
[archive hashes](../android/skia.sha256) together. Rebuild both the default
and game APK, check their separate entry points, and exercise return from
DocumentsUI, focus and surface replacement on the device. The prebuilt
archives are outside Cargo and Gradle dependency verification. Preserve
their `LICENSE_SKIA`, binding, bundled dependency and NDK notices. Recheck
source availability and the complete set of notices before distribution.

### Cargo graph

For selected versions, unified features and license metadata use the
[desktop commands](#standalone-player) or substitute the package, target
and features under review. To see who pulls an input into one build, use
Cargo's inverse tree. For example, from the repository root run

```sh
cargo tree --locked -p pinch64-core -e normal,build -f '{p} {f} {l}'
cargo tree --locked -p pinch64-core -e normal,build -i proc-macro2
```

Include `dev` for tests. Check a package manifest for its own requests
before feature unification. For distribution, inspect the
[notice collector](../crates/pinch64-package/src/notices.rs) and the
actual linked graph, native libraries and incorporated files.

These are selected integrations, with upstream references and terms
at adoption. Keep the reasons and constraints here. Use the manifests
and lockfiles for routine version and feature changes.

| Input | Example consumers | Purpose and integration constraints | License | Upstream |
| --- | --- | --- | --- | --- |
| `sha2` | Core, host and adapters | State, image, program and fixture identities, reproducible cold RDRAM sampling, Android shortcuts, player reports and room checks. | MIT OR Apache-2.0 | [RustCrypto/hashes](https://github.com/RustCrypto/hashes) |
| `rustc_apfloat` | `pinch64-core` | Explicitly rounded COP1 arithmetic and fixed-point conversions with per-operation status. | Apache-2.0 WITH LLVM-exception | [rust-lang/rustc_apfloat](https://github.com/rust-lang/rustc_apfloat) |
| `cranelift-codegen`, `cranelift-frontend`, `cranelift-jit`, `cranelift-module`, `cranelift-native` | `pinch64-native`, optional `pinch64-hybrid` | RSP blocks, opt-in CPU functions (`compiled-cpu`) and opt-in research regions. Host ISA and standard library. JIT adds the required codegen unwind support without the optional Wasmtime unwinder. | Apache-2.0 WITH LLVM-exception | [Published Cranelift revision](https://github.com/bytecodealliance/wasmtime/tree/f2806c6e85233af950703a0b7df4a804458563ed/cranelift) |
| `slint` | `pinch64-android` | Optional game UI and host window tests. No defaults. `std`, `compat-1-18`. The `game` feature selects `backend-android-activity-06` on Android and `renderer-software` on other hosts. | GPL-3.0-only selected | [Android](https://docs.rs/slint/1.19.1/slint/android/), [software renderer](https://docs.rs/slint/1.19.1/slint/platform/software_renderer/) |
| `i-slint-core` | `pinch64-android` | [Touch cancellation](#android-cartridge-player) and host touch events. Optional with `game`, no extra runtime features. | GPL-3.0-only selected | [Slint core](https://github.com/slint-ui/slint/tree/v1.19.1/internal/core) |
| `ndk` | `pinch64-android` | App trace sections in the optional game worker. Add tracing within the API 26 minimum. | MIT OR Apache-2.0 | [NDK tracing](https://docs.rs/ndk/0.9.0/ndk/trace/) |
| `skia-bindings` | `pinch64-android` | Require Slint's Android Skia bindings from the verified local archives. No defaults. Unify `no-compile` with the renderer's features to prevent a fallback source build. | MIT | [rust-skia](https://github.com/rust-skia/rust-skia/tree/0.157.0/skia-bindings) |
| `slint` | `pinch64-slint` | Desktop window, accessibility and presentation. Winit, FemtoVG/WGPU and software. Versioned unstable APIs need coordinated updates. | GPL-3.0-only selected | [slint-ui/slint](https://github.com/slint-ui/slint/tree/v1.19.1/api/rs/slint) |
| `slint-build`, `i-slint-backend-testing` | `pinch64-slint` | Build-time UI compiler and test-only backend. Default build features and test-only `renderer-software`. | GPL-3.0-only selected | [Slint build](https://docs.rs/slint-build/1.19.1/slint_build/), [testing](https://github.com/slint-ui/slint/tree/v1.19.1/internal/backends/testing) |
| `rfd` with [local cleanup patch](../third_party/rfd-0.18.0/PINCH64.md) | `pinch64-slint` | Native file and folder choosers. Use the portal and Wayland parent on Linux. | MIT | [rfd](https://docs.rs/rfd/0.18.0/rfd/) |
| `accesskit`, `accesskit_unix` with [local registration patch](../third_party/accesskit_unix-0.24.2/PINCH64.md) | Slint on Linux, `pinch64-slint` tests | Answer screen readers from the moment the player registers. The direct entries are test-only. | Apache-2.0 selected | [AccessKit](https://github.com/AccessKit/accesskit) |
| `zbus` | `pinch64-slint` | Linux desktop contrast preference and change notifications, failure notifications and [idle inhibition](https://specifications.freedesktop.org/idle-inhibit/latest) during play. No defaults. `async-io`, and test-only `p2p`. | MIT | [zbus](https://docs.rs/zbus/5.19.3/zbus/) |
| `futures-lite` | `pinch64-slint` | Read Linux settings signals asynchronously. | Apache-2.0 OR MIT | [futures-lite](https://docs.rs/futures-lite/2.7.0/futures_lite/) |
| `async-io`, `x11rb`, `url` | `pinch64-slint` | Receive [XDND](https://www.freedesktop.org/specifications/xdnd/) offers on X11 and decode a single local file URI. `x11rb` also suspends the X server's screen saver during play and wakes the screen for a gamepad. Default, and `dl-libxcb`, `dpms` and `screensaver` for `x11rb`. | MIT OR Apache-2.0 | [async-io](https://docs.rs/async-io/2.7.0/async_io/), [x11rb](https://docs.rs/x11rb/0.14.0/x11rb/), [url](https://docs.rs/url/2.5.9/url/) |
| `windows` and `windows-core` | `pinch64-slint` | Windows contrast mode, system colors, change notifications, hidden files, Open With registration and writer lock, [copy-only drops](https://learn.microsoft.com/en-us/windows/win32/api/oleidl/nf-oleidl-idroptarget-drop) and [keeping the display on](https://learn.microsoft.com/en-us/windows/win32/api/winbase/nf-winbase-setthreadexecutionstate) during play and for a gamepad in a menu. Win32 and WinRT APIs selected by the Windows target. | MIT OR Apache-2.0 | [windows](https://docs.rs/windows/0.101.0/windows/), [windows-core](https://docs.rs/windows-core/0.101.0/windows_core/) |
| `fragile` | `pinch64-slint` | Keep the non-agile Windows drop target’s Slint state on the window thread even if another thread releases the last COM reference. | Apache-2.0 | [Sticky](https://docs.rs/fragile/3.0.0/fragile/struct.Sticky.html) |
| `dirs` | `pinch64-slint` | `data_local_dir` keeps the [profile](../crates/pinch64-slint/README.md#build-from-source) in Local AppData on Windows. Version 7 moves `preference_dir` to Roaming. Linux Open With uses `data_dir` and `config_dir`. | MIT OR Apache-2.0 | [dirs](https://docs.rs/dirs/7.0.0/dirs/) |
| `getrandom` | `pinch64-player`, `pinch64-android` with `game` | Nonzero Controller Pak serials from the OS. | MIT OR Apache-2.0 | [getrandom](https://docs.rs/getrandom/0.4.4/getrandom/) |
| `png` | `pinch64-player` | Encode player screenshots (`screenshot::save`). | MIT OR Apache-2.0 | [image-rs/image-png](https://github.com/image-rs/image-png) |
| `image` | `pinch64-player`, `pinch64-slint` | Read, resize and store game pictures within size and memory limits. Scale the Home illustration. Enable JPEG and PNG in the service. | MIT OR Apache-2.0 | [image-rs/image](https://github.com/image-rs/image) |
| `clap` | `pinch64-headless`, `pinch64-desktop`, `pinch64-slint` | Command and argument parsing. No colour, suggestions or terminal sizing. | MIT OR Apache-2.0 | [clap-rs/clap](https://github.com/clap-rs/clap) |
| `serde` | Core and adapters | Snapshot state types (D31), typed case manifests and results, desktop `--control` requests and bounded renderer profiles. `derive` (with `std`). | MIT OR Apache-2.0 | [serde-rs/serde](https://github.com/serde-rs/serde) |
| `postcard` | `pinch64-core` | Persistent snapshot payload (D31). `alloc` only (`default-features = false`: no `heapless`). | MIT OR Apache-2.0 | [jamesmunns/postcard](https://github.com/jamesmunns/postcard) |
| `syn`, `quote`, `proc-macro2` (build, and tests) | `pinch64-core` | Fingerprint of the snapshot's layout (D31). Source syntax and printing must match in the build and layout tests. | MIT OR Apache-2.0 | [syn](https://github.com/dtolnay/syn), [quote](https://github.com/dtolnay/quote), [proc-macro2](https://github.com/dtolnay/proc-macro2) |
| `crc32fast` | Core, host and adapter tests | Snapshot trailer (D31), decoded ZIP entry CRCs and BPS patch checksums. | MIT OR Apache-2.0 | [srijs/rust-crc32fast](https://github.com/srijs/rust-crc32fast) |
| `serde_json` | Headless, desktop, Slint and RDP | Case, result, cartridge and driver evidence, desktop control, player reports and release checks. | MIT OR Apache-2.0 | [serde-rs/json](https://github.com/serde-rs/json) |
| `sdl3` | `pinch64-sdl`, `pinch64-desktop`, `pinch64-player` | Diagnostic window and renderer, shared desktop gamepads, mapping and audio (D13). `build-from-source-static` only. | MIT; SDL itself (`sdl3-sys`, `sdl3-src`) Zlib | [vhspace/sdl3-rs](https://github.com/vhspace/sdl3-rs), [libsdl-org/SDL](https://github.com/libsdl-org/SDL) |
| `sdl3-sys` (aligned with `sdl3`) | `pinch64-sdl` | Select native build options. Trim unused SDL subsystems. Linux links the staged build separately. | Zlib | [maia/sdl3-sys-rs](https://codeberg.org/maia/sdl3-sys-rs) |
| `rand_mt` | `pinch64-program` | Reproduce the MT19937 stream of published exploration seeds. No defaults. Only the 32-bit integer-key generator, with pinned script and parent-choice tests. | MIT OR Apache-2.0 | [artichoke/rand_mt](https://github.com/artichoke/rand_mt) |
| `jiff` | `pinch64-host` | Local date, time and UTC offset that seed and correct a cartridge clock (`cartridge_clock::WallClock::now`). Local system zone, platform databases, no logging or serialization. | Unlicense OR MIT | [BurntSushi/jiff](https://github.com/BurntSushi/jiff) |
| `base64` | `pinch64-android` game and host JVM, `pinch64-project` | Padded v1 shortcut checksums and Project snapshot decoding. | MIT OR Apache-2.0 | [marshallpierce/rust-base64](https://github.com/marshallpierce/rust-base64) |
| `rustix` | `pinch64-android` game and Unix host JVM | Open private shortcut records with no-follow and nonblocking flags. In the game build also ask the kernel for `membarrier` before compiling RSP code. `fs`, `thread`. | MIT, Apache-2.0 or Apache-2.0 with the LLVM exception | [bytecodealliance/rustix](https://github.com/bytecodealliance/rustix) |
| `jni` | `pinch64-android` | Native-method exports, Java arrays, strings and exceptions for the Android adapter (D13). No `invocation`. Nothing starts or embeds a JVM. | MIT OR Apache-2.0 | [jni-rs/jni-rs](https://github.com/jni-rs/jni-rs) |
| `quinn`, `rustls`, `rcgen` | `pinch64-room` | Encrypted link between two players, the host's certificate check, and that certificate. Use Tokio and a single AWS-LC provider. | MIT OR Apache-2.0 (`rustls` also ISC) | [quinn](https://github.com/quinn-rs/quinn), [rustls](https://github.com/rustls/rustls), [rcgen](https://github.com/rustls/rcgen) |
| `if-addrs` | `pinch64-room` | List IP addresses for an invitation, including 169.254 addresses on Windows. `link-local`. | MIT OR BSD-3-Clause | [if-addrs](https://github.com/messense/if-addrs) |
| `mdns-sd` | `pinch64-room` | Announce and find rooms on the local network, by multicast DNS. No async API or logging. | MIT OR Apache-2.0 | [mdns-sd](https://github.com/keepsimple1/mdns-sd) |
| `ureq`, `rustls` | `pinch64-slint` | Ask GitHub for newer releases when the player chooses **Check for updates**. Use platform verification and proxy support with the same AWS-LC provider as rooms. | MIT OR Apache-2.0 (`rustls` also ISC) | [ureq](https://github.com/algesten/ureq), [rustls](https://github.com/rustls/rustls) |
| `tokio` | `pinch64-room` | Single-thread runtime, synchronization and timers for the room link. | MIT | [tokio](https://github.com/tokio-rs/tokio) |
| `sdl3-src` (build) | `pinch64-sdl` | Pinned SDL source for Linux. | Zlib | [SDL](https://github.com/libsdl-org/SDL/tree/release-3.4.22) |
| `cmake` (build) | `pinch64-sdl` | Build the staged SDL source on Linux. | MIT OR Apache-2.0 | [cmake-rs](https://github.com/rust-lang/cmake-rs) |
| `rpkg-config` (build) | `pinch64-sdl` | Read static link inputs from the installed SDL package file. | Zlib OR MIT OR Apache-2.0 | [rpkg-config-rs](https://codeberg.org/maia/rpkg-config-rs) |
| `cc` (build) | `pinch64-rdp`, optional `pinch64-hybrid` and SDL through `cmake` | Compiles the pinned paraLLEl-RDP export and C ABI shim, or the [research CPU and RSP interpreters](../research/pinch64-hybrid/build.rs). Parallel renderer build. Cargo unifies features in a combined graph. | MIT OR Apache-2.0 | [rust-lang/cc-rs](https://github.com/rust-lang/cc-rs) |

- **Research machine.** The Linux x86-64 headless `hybrid` feature adds
  [a separate workspace member](../research/pinch64-hybrid/machine/Cargo.toml)
  next to the interpreters. Keep its runtime and build dependencies in sync
  with the interpreter-only core. It also uses the local interpreter library.
  It copies the core's unit tests, which need only `proptest` as a dev-dependency.
  The integration tests stay in the core. Check both lockfiles
  and run Cargo Deny with `--workspace` for the research manifest. Its
  [build script](../research/pinch64-hybrid/machine/build.rs) reads the
  checked-out core sources and gives both snapshot fingerprints a separate
  domain. This keeps the research adapter out of the ordinary core graph.
- **Research CPU functions.** The [compiler](../research/pinch64-hybrid/src/compile.rs)
  shares `sha2` and `serde` with the research machine. It uses
  [tempfile](https://github.com/Stebalien/tempfile) (MIT or Apache-2.0,
  defaults off) for a private build. The [loader](../research/pinch64-hybrid/src/ffi/loader.rs)
  uses [rustix](https://github.com/bytecodealliance/rustix) with `fs`
  (MIT, Apache-2.0 or Apache-2.0 with the LLVM exception) to seal each
  image in memory and [libloading](https://github.com/nagisa/rust_libloading)
  (ISC) for local, eager resolution on Linux x86-64-v2. It uses
  [libc](https://github.com/rust-lang/libc) (MIT or Apache-2.0, defaults
  off) for the system loader's `RTLD_NOLOAD` flag. Keep the compiler,
  system libraries and temporary root trusted. The research workspace
  uses versions already in the main lockfile. The ordinary headless
  executable has no dependency on the research library.
- **Research RSP regions.** The [opt-in library](../research/pinch64-hybrid/Cargo.toml)
  uses the same five exact Cranelift pins and features as
  [`pinch64-native`](../crates/pinch64-native/Cargo.toml). Its
  [build step](../research/pinch64-hybrid/build/rsp.rs) uses `syn` and
  `quote` from the research workspace to reuse the core's word decoder
  and the ordinary compiler's lowering and allocation code. Keep the
  compiler inputs in the research machine's build fingerprint. The
  [generated entry](../research/pinch64-hybrid/src/rsp/ffi/region/emit.rs)
  borrows the RSP state synchronously and calls only a fixed C vector
  helper. The code allocation belongs to the prepared image and never
  enters a snapshot. No additional compiler runs in the ordinary build.
- **Core boundary.** `pinch64-core` depends on `sha2`, `rustc_apfloat`,
  `serde`, `postcard` and `crc32fast`, and on `sha2` at build time for the
  snapshot fingerprints. The [layout parser](../crates/pinch64-core/build/layout.rs)
  reads the core's source with `syn`, `quote` and `proc-macro2`, in the versions
  that `serde_derive` already builds. The build script and its
  [integration test](../crates/pinch64-core/tests/snapshot_layout.rs)
  inherit the same [workspace dependencies](../Cargo.toml), including `syn`'s
  `full` feature for Rust syntax. If an update changes the printed layout,
  older states fail the check. The snapshot trailer is a CRC-32 rather than a
  SHA-256 because it only detects damage and a state may be encoded every
  frame for rewind. `crc32fast` was already locked for ZIP loading and adds no
  crate to the core graph (`cfg-if` already comes with `sha2`); like `sha2`, it
  uses `unsafe` SIMD intrinsics behind runtime CPU feature detection. The core owns snapshot contents and so their bytes (D31);
  Postcard without default features builds only `cobs`, which brings `thiserror`;
  `Cargo.lock` also records its optional `embedded-io` 0.4 and 0.6, which no
  enabled feature builds.
  `rustc_apfloat` brings `smallvec` with `const_generics` and `union`
  and shares `bitflags`. The `sha2` transitives are
  `digest`, `block-buffer`, `crypto-common`, `hybrid-array`, `typenum`,
  `cfg-if` and, on AArch64, x86 and x86-64 only, `cpufeatures`. On AArch64
  Linux (GNU and musl), Android and Apple targets, `cpufeatures` adds `libc` for
  CPU feature detection. x86, x86-64 and other AArch64 targets select
  `cpufeatures` without `libc`. Architectures outside AArch64, x86 and x86-64,
  including LoongArch64 and RISC-V, select neither. `sha2` also contains
  architecture-specific Rust intrinsics and inline assembly (for example
  `src/sha256/loongarch64_asm.rs`), compiled by `rustc` for the matching target.
  Command, report-encoding and UI crates stay in the adapter.
- **Core test dependency.** [Proptest](https://github.com/proptest-rs/proptest)
  1.12 (MIT OR Apache-2.0) gives the cartridge normalization cases bounded
  generation and shrinking. Only `pinch64-core` tests depend on it. Enable
  `std` for the test runner and leave default process isolation, timeouts and
  bit sets disabled. Its test graph includes Rand, regex syntax, and number
  and array support. It is absent from normal and build dependency edges.
- **Host local time.** Rust's standard library has no local time zone, and
  the cartridge clock starts at the player's local time. jiff (by the author
  of same-file and regex) reads the system zone: `TZ`, `/etc/localtime` and
  the zoneinfo database on Unix, the concatenated database on Android, and on
  Windows the system zone name mapped through its bundled IANA database
  (`jiff-tzdb`, `jiff-tzdb-platform`, Unlicense OR MIT). It also brings
  `jiff-core`, and on targets without pointer-width atomics
  (`cfg(not(target_has_atomic = "ptr"))`, none of the adopted targets)
  `portable-atomic` and `portable-atomic-util` (Apache-2.0 OR MIT), which
  have build scripts. On Windows it uses the already locked `windows-link`;
  on Android it loads libc dynamically to read `persist.sys.timezone`.
  `Cargo.lock` also records `jiff-static`, a proc macro behind a never-true
  target condition, and jiff's optional `log` and `serde_core` edges, none
  of which a build compiles. Required builds Linux and Windows. The Android path
  requires an Android build.
  A zone that cannot be read
  counts as UTC. The core does not depend on it: wall time enters only as a
  host correction before the guest runs.
- **Host file identity.** `pinch64-host` uses the previously locked
  [same-file](https://github.com/BurntSushi/same-file) 1.0.6 crate (MIT or Apache-2.0)
  to compare existing diagnostic files by identity, including hard links.
  This adds a direct host edge and does not change the selected version.
- **Linux save publication.** `pinch64-host` uses the already locked
  [libc](https://github.com/rust-lang/libc) crate (MIT or Apache-2.0)
  without default features for the target's `O_NONBLOCK` value. The standard
  library opens and locks the file. This adds no package or native library.
- **New profile files.** When a hard link fails, `pinch64-host` uses
  [tempfile](https://github.com/Stebalien/tempfile) (MIT or Apache-2.0)
  to give a staged file its final name without overwriting another file.
  The host needs only `TempPath::persist_noclobber` and disables default
  features. The Slint player and player service tests keep the defaults.
  Linux host tests use [rustix](https://github.com/bytecodealliance/rustix)
  (MIT, Apache-2.0 or Apache-2.0 with the LLVM exception) to observe file
  creation with inotify. The `fs` feature is already enabled by tempfile.
- **Network rooms.** `pinch64-room` compiles the network graph for the
  player service, and so the Slint player, and for headless builds with the
  `room` feature. Other builds and libretro contain none of it. No room or
  connection opens unless the caller asks for one, and nothing is announced
  or searched for on the network either. Its cryptography is
  [aws-lc-rs](https://github.com/aws/aws-lc-rs) (ISC AND (Apache-2.0 OR ISC))
  over `aws-lc-sys`, which compiles AWS-LC's C and assembly with `cc` (it can
  use CMake) and also carries MIT and BSD-3-Clause code. `rustls-webpki` and
  `untrusted` are ISC and `subtle` is BSD-3-Clause. A distribution that
  includes the crate must keep these notices. `Cargo.lock` also records
  `ring`, which `quinn-proto` names for browser targets only, and optional
  `rcgen` crates that nothing builds.
- **X11 connections.** Winit 0.30.13 still uses `x11rb` 0.13.2. The player's
  direct 0.14 client uses the same system `libxcb.so.1` transport on separate
  connections. The pure Rust transport [dropped abstract sockets](https://github.com/psychon/x11rb/pull/962),
  so it can miss a display that opens the window. Check the dynamic load
  before connecting. File drops and screen control can fail independently
  without making X11 a startup requirement for Wayland.
- **Update check.** The Slint player sends one or two HTTPS requests to
  GitHub's public API when the player asks for updates, and none otherwise.
  `ureq` blocks one background thread. It follows the proxy variables and a
  single proxy address in the Windows settings, and without `socks-proxy` it
  would go past a SOCKS proxy without a word. It uses the `rustls` and
  `aws-lc-rs` that rooms already bring and turns on `tls12` and `logging` of
  `rustls`. Rooms still name TLS 1.3, and nothing collects a log. The
  operating system decides which certificates it trusts: its verifier on
  Windows, the certificate files of the distribution on Linux. New crates in
  the player are `ureq`, `ureq-proto`, `utf8-zero`, `http`, `httparse`,
  `rustls-platform-verifier`, on Linux `rustls-native-certs` and
  `openssl-probe`, and on Windows `winreg`, all MIT or Apache-2.0.
  `Cargo.lock` also records crates for Apple, Android and browser targets.
- **RSP compilation.** RSP blocks (`native-rsp`) are built by default
  into the desktop, libretro and standalone player and run by default on x86-64.
  The Android game build includes them too and turns them on for Android 10 and later
  where the kernel offers `membarrier`.
  [Cranelift](../crates/pinch64-native/src/lib.rs) owns allocation, linking,
  finalization and executable-memory release. The [RSP compiler](../crates/pinch64-native/src/rsp.rs)
  borrows registers and banks for a straight-line block. Calls back to the
  host stay in program order and must never unwind. The caller owns timing,
  control flow and IMEM validity. No guest value supplies a host pointer.
  The CPU transfer handler belonged to the
  [removed backend](EXECUTION_STRATEGY.md#native-cpu-speed-measured-and-removed).
  The direct Cranelift family uses published commit
  `f2806c6e85233af950703a0b7df4a804458563ed`. Native build and runtime inputs
  include the selected ISA code generator, `regalloc2`, `region`, `memmap2`,
  platform allocation APIs and the Wasmtime instruction-cache coherence helper.
  Keep the notices for linked crates in each player and libretro package and
  in any Android package that is distributed.
  Four linked crates from the Wasmtime repository ship no license file.
  The [shared collector](../crates/pinch64-package/src/notices.rs) uses
  `cranelift-codegen`'s license for them. The reference headless build uses
  neither the optional native crate nor the Cranelift graph. No Wasmtime runtime or persistent cache is included.
- **SDL3 native build (desktop diagnostic and standalone player).**
  Both desktop frontends link a static SDL from the pinned `sdl3-src` crate.
  On Linux the [shared SDL build script](../crates/pinch64-sdl/build.rs)
  stages the source under Cargo’s output directory and uses Git to apply
  the [PulseAudio](../crates/pinch64-sdl/pulse-default.patch) and
  [PipeWire](../crates/pinch64-sdl/pipewire-disconnect.patch) corrections.
  PulseAudio can report
  no default sink or source after unplugging the last device. SDL 3.4.22
  compares the absent name with a remembered path and can crash the process.
  Pinch64 clears that direction’s path and pending change on absence so
  reconnecting the same name is visible. The device lookup also skips
  disconnected defaults that SDL retains during replacement.
  On PipeWire, SDL removes its core listener after enumeration. A server
  disconnect then leaves stale devices without callbacks. Keep that
  listener and use the ordinary node removal path on a broken core
  connection. A temporarily suspended server must not trigger a new
  synchronous connection on the UI thread. Keep the Zlib notice with
  modified source. Retire each correction only after the selected unpatched
  upstream passes its exact failure cases. Remove staging, the Linux `no-link`
  override and the custom source-build takeover only when neither correction
  remains necessary; verify the ordinary build's features, link inputs and
  notices. Recheck live migration, last-device unplug, same-name return, server restart
  and suspended-service UI responsiveness on a version change.
  Linux uses the same CMake and static link metadata reader as `sdl3-sys`
  and omits the unused shared library. Other targets retain the original
  `sdl3-sys` build. Both builds turn off GPU, camera, haptic, power,
  sensor, dialog and tray subsystems, so their native code and build inputs
  stay out until a first real use; audio, video, render, joystick and HIDAPI
  remain. Joystick backs the desktop's gamepads. HIDAPI adds SDL's HID drivers
  for PlayStation, Switch and other pads, and SDL's virtual joystick, which
  the gamepad tests use, builds only with it. Without `libusb` headers, as in
  `Required`, SDL builds HIDAPI without libusb support and uses the platform
  HID interfaces (hidraw through udev on Linux). A build host with `libusb`
  headers also gets SDL's libusb backend, loaded at run time, not linked;
  `sdl3-sys` 0.7.4 offers no switch to pin it off.
  `sdl3`'s build script generates Rust metadata from `sdl3-sys` and, on Linux
  and the BSDs, adds `/usr/local/lib` to the link search path. The static
  `SDL3` from the build output is what links, but a host library there remains
  visible to the linker. The build reads the staged `sdl3.pc` with
  `rpkg-config` to link SDL and its private dependencies. SDL loads
  X11, Wayland, ALSA, PulseAudio, PipeWire, JACK, sndio, D-Bus and udev at run
  time. Building needs CMake, a C compiler and those development headers
  (SDL's `docs/README-linux.md`); `Required` installs the Ubuntu 24.04 list in
  its [native setup](../.github/actions/native-setup/action.yml) and prints SDL's effective
  configuration. Optional FriBidi, libthai and liburing support stays off
  because their headers are not installed. Ubuntu 24.04 has no SDL3 package,
  so building from source is the supported route there. `pinch64-sdl` owns
  the source build's feature selection and shared input and audio services.
  Both desktop frontends depend on it. The standalone player resolves its
  renderer via `pinch64-host` without a Cargo edge to the diagnostic. The core, headless, host and libretro crates do
  not link SDL.
- **SDL3 vendored licenses.** SDL is Zlib. With this feature selection, the
  desktop binary links vendored `src/video/yuv2rgb` (BSD-3-Clause). SDL's
  SunPro-derived `src/libm` is compiled into a separate archive but not linked,
  because SDL uses the C library's maths. The binary also links SDL's
  vendored HIDAPI (`src/hidapi`), which its authors offer under GPL-3.0, a
  BSD-style license or the original HIDAPI license; Pinch64 uses it under
  GPL-3.0. Check the symbols again when features change. A future binary
  distribution of the desktop adapter must carry SDL's Zlib, the yuv2rgb
  BSD-3-Clause and HIDAPI's notices. No such distribution exists yet.
- **JNI (Android adapter only).** Game shortcut storage uses `sha2` and
  `rustix` already present via the host. It uses the standard padded engine
  from `base64`, which has no normal dependencies. The game graph also gets
  that crate’s default features through `usvg`. Preserve its license with
  any distributed game APK. The diagnostic APK omits the shortcut methods
  and their direct dependencies.
  `jni` brings `jni-sys`, `simd_cesu8` (with
  `simdutf8`), `thiserror`, `log`, `cfg-if` and the proc-macros `jni-macros`,
  `jni-sys-macros` and `thiserror-impl`. The macros use `syn` 2 and 3,
  `quote` and `proc-macro2`. The `jni` build script selects the thread-attachment
  guard for the target OS. `jni-macros` queries the compiler version through
  `rustc_version` and `semver`. `thiserror` also probes the compiler.
  On Android, [JMap](https://github.com/jni-rs/jni-rs/blob/f396f5a9d21583e62df38d78bb66b705167bdde3/crates/jni/src/objects/jmap.rs#L13-L31)
  checks for API 24 default methods via
  [`android_system_properties`](https://github.com/nical/android_system_properties/tree/1b32e5e5e1e0449438ed4cbc3f8a1418ad17c07c)
  (MIT or Apache-2.0), which loads Android libc symbols dynamically to read
  `ro.build.version.sdk`. The adapter does not use `JMap`. Windows targets
  resolve a second version of `windows-link` for `jni`. The optional
  `invocation` dependencies stay disabled. Linux builds and host JVM tests
  can exercise the adapter without an Android device.
- **Proc-macro inputs (headless and desktop).** `clap_derive` and `serde_derive` run at
  build time through `syn`, `quote`, `proc-macro2` and `unicode-ident`.
- **Build scripts (core and headless graph).** `cpufeatures`, `libc`, `proc-macro2`, `quote`,
  `serde`, `serde_core`, `serde_json`, `zmij`, `rustix` and `rustc_apfloat` have build scripts. Each was inspected:
  - On AArch64, x86 and x86-64, `cpufeatures` queries the configured `rustc`
    with `--print target-features` for a built-in Linux triple of that
    architecture. It writes `feature_cfg.rs` in the build output directory
    so feature names unknown to the compiler use runtime detection. The
    query needs neither the Linux standard library nor a target linker.
  - `quote`, `zmij`, `serde` and `serde_core` query the compiler version.
    `serde`, `serde_core` and `serde_json` also generate a Rust `private.rs`,
    and `serde_json` a `private_test.rs`, in their build output directory.
  - `proc-macro2` compiles its shipped Rust probe files with the compiler to
    detect proc-macro features.
  - `libc` reads target configuration. It runs `freebsd-version` or `emcc` only
    for FreeBSD or Emscripten targets, which no adopted target selects.
  - `rustix` checks target settings and compiler support for its system call
    backends. It can compile small Rust probes.
  - `rustc_apfloat` validates the advertised LLVM source revision in its
    crate version against the source header. It runs no native build tools.
  - These scripts compile no C, link no native library and declare no
    `links`. These inputs ship no precompiled native library. The
    desktop adapter's SDL build is covered separately above.
  - `pinch64-rdp`'s own build script also compiles native code. It reads the
    source and include lists from the pinned export's `config.mk` and compiles
    them, plus `native/shim.cpp`, with the host C/C++ compiler through `cc`. It
    declares `links = "pinch64_parallel_rdp"`. See
    [paraLLEl-RDP integration](#parallel-rdp-integration).
- **Graphics boundary.** `pinch64-rdp` and `pinch64-player` are outside
  the workspace default members. The player service enables
  `pinch64-host/rdp`, including in service tests without Slint. The
  `pinch64-slint` binary requires the `player` feature, which selects that
  service. Desktop diagnostics, headless and libretro forward their
  optional `rdp` features to the host. Plain `cargo build` and
  `cargo test` at the workspace root omit the renderer. Building the
  whole workspace, the service, the player with its UI, or an adapter
  with `rdp` requires the renderer submodule and a C++ compiler.
- **Licenses.** Use the resolved Cargo graph for package licenses and
  [deny.toml](../deny.toml) for the Cargo license policy. The workspace uses
  `GPL-3.0-or-later`. APFloat and applicable Cranelift/Wasmtime packages use
  per-crate `Apache-2.0 WITH LLVM-exception` allowances that do not name a
  version.
  [Apache-2.0 is compatible with GPLv3](https://www.gnu.org/licenses/license-list.html#apache2).
  The [LLVM exception](https://spdx.org/licenses/LLVM-exception.html)
  grants additional permissions for embedded code and GPLv2 linking.
  Preserve its license and notices with redistribution.
  M5-05 verifies the notices and corresponding source for the actual package,
  including linked native code and runtime libraries. The temporary Cargo patches
  are [accesskit_unix](../third_party/accesskit_unix-0.24.2/PINCH64.md) and
  [rfd](../third_party/rfd-0.18.0/PINCH64.md).
  There are no Cargo git sources. For derived inputs check the corresponding
  source and license.
  `crates/pinch64-core/src/ipl2_checksum.rs` is described under
  [IPL2 bootcode checksum](#ipl2-bootcode-checksum).
  `crates/pinch64-libretro/src/sys.rs` and `sys_vulkan.rs` hold bindgen declarations
  generated from the MIT `libretro.h` and `libretro_vulkan.h`, with their pinned commit,
  hashes and commands in the
  [libretro crate README](../crates/pinch64-libretro/README.md#pinned-libretro-interface).
  `crates/pinch64-core/src/save_boards.rs` holds the retail save-board facts
  from [ares `mia/medium/nintendo-64.cpp`](https://github.com/ares-emulator/ares/blob/99a40a48677075c4b6b120ef69c656fe48fbed98/mia/medium/nintendo-64.cpp#L292-L749).
  The [catalog checker](../crates/pinch64-catalog-check/src/ares.rs)
  pins separate SHA-256 digests for save and rumble inputs.
  The save table keeps the ares ISC notice, save types and eight explicit MX29L1100
  assignments. It drops Pak, RTC and 64DD flags.
  `CartridgeImage::has_joybus_clock` cites the one RTC board, `NAF`, from the same file. Boards marked Unknown
  for FlashRAM use the Matsushita model. An `ED` declaration takes
  precedence and selects Matsushita for FlashRAM.
  `crates/pinch64-host/src/rumble_games.rs` holds the header IDs of games
  with a save chip and a Rumble Pak from
  [the same ares file at v134](https://github.com/ares-emulator/ares/blob/v134/mia/medium/nintendo-64.cpp)
  with its ISC notice.
  The paraLLEl-RDP submodule and its build-time patch are outside cargo-deny's
  scan. See [paraLLEl-RDP integration](#parallel-rdp-integration).

### Policy check

[`deny.toml`](../deny.toml) configures [cargo-deny](https://github.com/EmbarkStudios/cargo-deny)
as the single advisory, license, source and ban check. It covers:

- every target, not just the build host, with all workspace features enabled
  (including the optional renderer and standalone player integrations).
  This checks the resolved Cargo graph; it does not qualify native binaries,
  native system libraries, Android Gradle artifacts, or every feature combination;
- RustSec vulnerability, unsound and unmaintained notices across the whole
  graph (`unsound` and `unmaintained` set to `all`; cargo-deny's default checks
  only direct dependencies), plus yanked crates;
- a license allow-list limited to the licenses actually present, applied to
  workspace crates too. It admits `GPL-3.0-or-later` for any crate; keeping the
  workspace crates under it is contributor policy, not a scanner rule;
- crates.io as the only registry;
- no unconstrained `*` version requirement on registry crates (bounded forms
  such as `1.*` are permitted). cargo-deny allows
  unversioned path dependencies of unpublished crates wherever they point;
  keeping path dependencies inside the workspace is contributor policy.

Duplicate versions warn for investigation rather than being banned by count.
The APFloat and Cranelift graphs use per-crate exceptions for
`Apache-2.0 WITH LLVM-exception` without a global allowance. These exceptions
name the crate but no version. The license compatibility depends on the
expression, not the release. If a later version declares a license outside
the global allow list and its exception, cargo-deny still rejects it.
Version bumps of these crates therefore do not need a `deny.toml` change.
Add a new crate of the release family by name. Do not add a versioned entry
beside a version-free one: cargo-deny uses only the first matching exception.
Notices and corresponding source for the shipped versions are checked by the
package notice work (M5-05), not by this exception list.
Install cargo-deny (MIT OR Apache-2.0) with `cargo xtask setup deny`.
On Linux x86-64 it installs into `.local/bin`, as in
[repository setup](DEVELOPMENT.md#developer-commands). Other hosts use
`cargo install --locked`. Put the installation directory on PATH and run

```sh
cargo deny --locked check
cargo xtask package local-patches
cargo tree --locked -d --target all
RUSTFLAGS="-W unused-crate-dependencies" cargo check --locked --workspace --all-targets
```

The Linux player, Slint, AccessKit Unix and both AT-SPI callers share
zbus 5.19.3. Keep that floor for the D-Bus service deadlock fix in
[RUSTSEC-2026-0752](https://rustsec.org/advisories/RUSTSEC-2026-0752.html)
and the earlier message handling fixes in
[RUSTSEC-2026-0724](https://rustsec.org/advisories/RUSTSEC-2026-0724.html)
and [RUSTSEC-2026-0740](https://rustsec.org/advisories/RUSTSEC-2026-0740.html).
It also requires zvariant 5.15.2, which fixes
[RUSTSEC-2026-0741](https://rustsec.org/advisories/RUSTSEC-2026-0741.html)
and requires zvariant_utils 4.2.1 for the generated conversions.
Track the move to zbus 6 in [#2200](https://github.com/boburning/pinch64/pull/2200).
The desktop player also carries the [rfd 0.18.0 cleanup patch](../third_party/rfd-0.18.0/PINCH64.md)
for the native Wayland export lifetime defect (#2261) and registry reuse
([#2275](https://github.com/boburning/pinch64/issues/2275)). Only Linux enables
Wayland. The Windows backend is unchanged. Remove the patch on a compatible
upstream #2261 fix and recheck #2275 separately.
The [accesskit_unix 0.24.2 registration patch](../third_party/accesskit_unix-0.24.2/PINCH64.md)
lets the player answer a screen reader from its first question
([#2547](https://github.com/boburning/pinch64/issues/2547)). Its record states
when to remove it. Cargo Deny does not apply registry advisories to a local path.
[CI](../crates/pinch64-package/src/advisories.rs) verifies the single resolved source and tree
hash of each patch on every run. The advisory lookup below compares the upstream entries in
the same RustSec database, including the absence of any rfd or accesskit_unix
notice in the reviewed revisions. Reassess any changed or new notice
before updating those hashes. Track removal in
[#2261](https://github.com/boburning/pinch64/issues/2261) and #2547.

On the M0-04 graph, with RustSec advisory database revision `3fb8d8a`
(2026-12-07), cargo-deny reported `advisories ok, bans ok, licenses ok,
sources ok`. Cargo found no duplicate versions and the lint found no unused
crate dependencies. As a negative check, removing `MIT` from the allow-list made the
license check fail, and so did emptying `allow-registry` for the sources check.

For [#370](https://github.com/boburning/pinch64/issues/370), cargo-deny 0.22.3
against RustSec revision `5d94d31d658764648610f41b095c1408ac29fa34` passed
all four checks with 28 duplicate warnings on the initial desktop graph.
They include platform bindings, WGPU, windowing, text and font libraries,
and build-time macros. Keep their supported versions and review changes
with `cargo tree --locked --workspace --all-features -d --target all`.
The license check includes development dependencies. The additional GPLv3,
BSD, ISC, Boost and MPL exceptions are per crate and version. Removing the
Slint permission or omitting a required caller of the font parser from
the advisory exception caused the respective checks to fail.

Six transitive **unmaintained** notices have no fixed version at adoption.
The [advisory policy](../deny.toml) limits each exception to the listed
direct callers at their recorded versions through the review deadline of
March 1, 2027. This pins the callers, so review the affected packages too on
each lockfile change. The desktop integration owner should replace each
exception at the first compatible update or reassess it before expiry.
No vulnerability, unsoundness or yanked release is exempted.

| Notice | Dependency at adoption | Why present and what to recheck |
| --- | --- | --- |
| [0192](https://rustsec.org/advisories/RUSTSEC-2026-0192) | `ttf-parser` 0.25.1 | Wayland window titles through sctk-adwaita, ab_glyph and owned_ttf_parser. Follow the font stack's parser update. |
| [0370](https://rustsec.org/advisories/RUSTSEC-2026-0370), [0371](https://rustsec.org/advisories/RUSTSEC-2026-0371), [0372](https://rustsec.org/advisories/RUSTSEC-2026-0372) | `zvariant` and `zvariant_derive` 5.15.1, `zbus_names` 4.3.5 | Desktop settings and AT-SPI use the zbus 5 types and macros. Follow the coordinated zbus 6 migration and test both accessibility and desktop behavior. |
| [0441](https://rustsec.org/advisories/RUSTSEC-2026-0441) | `pin-utils` 0.1.1 | Slint tools depend on spin_on. Check for a move to standard pinning. |
| [0543](https://rustsec.org/advisories/RUSTSEC-2026-0543) | `chrono` 0.4.46 | Slint calendar controls use host dates. Follow the toolkit's time dependency separately from guest time. |

The advisory check, which includes yanked crates, downloads the database, so
its result depends on the date. It runs apart from the ban, license and source
checks, which `Required` runs on every PR and `main` push.
[`cargo xtask package advisories check --report FILE`](../crates/pinch64-package/src/advisories.rs) looks up both Cargo graphs in
three places.

- **Dependency changes.** `Required` runs it on a PR that changes a
  [dependency input](DEVELOPMENT.md#check-selection). Such a PR cannot
  pass with a known advisory, even one that `main` already has.
- **The unchanged lock.** The [Advisories workflow](../.github/workflows/advisories.yml)
  runs it daily, on manual dispatch and when `main` changes a dependency input.
- **Publication.** The [release gates](DEVELOPMENT.md#preview-releases) run it
  on the exact commit before building and again before publishing.

A finding in the Advisories workflow fails that run and opens one issue with
the `dependencies` and `release-blocker` labels. The issue names the advisory
IDs and affected packages. Later runs update that issue, comment when the
findings change and close it when the lookup passes. The workflow never sets
priority or urgency. A lookup that cannot finish fails the run without
changing the issue, so read the log of a failed run without an alert.

CI downloads the upstream Linux x86-64 cargo-deny release and checks its
pinned SHA-256 before execution.

### Toolchain and inputs outside Cargo

| Input | Pin | Obtained from | Used for |
| --- | --- | --- | --- |
| Rust, Cargo, rustfmt, Clippy | `rust-toolchain.toml` (1.101.0, minimal profile) | Rustup, `static.rust-lang.org` | All builds and checks |
| C linker driver, binutils, C library headers | Host packages (`build-essential` on Debian 13) | OS distribution | Native Linux GNU linking |
| Clang (`clang`), GNU binutils (`readelf`) | Host packages, checked with Clang 18 on Linux x86-64 | OS distribution | The opt-in [headless interpreter](../tools/bench/README.md#check-the-headless-cpu-interpreter) uses Clang at build time for guaranteed tail calls. [Whole-function compilation](../tools/bench/README.md#compile-a-native-function-plan) uses Clang to produce local x86-64-v2 libraries. CI inspects exports with `readelf`. Neither tool is bundled. |
| `aarch64-unknown-linux-musl` target with `rust-lld` | Same Rust release | Rustup | Optional ARM64 cross-link check |
| GitHub-hosted `ubuntu-24.04` and `ubuntu-24.04-arm` runners, `actions/checkout`, `actions/setup-node` and `Swatinem/rust-cache` | Runner label; actions pinned by full commit SHA (checkout v7.0.1, setup-node v7.2.0 with Node 24, rust-cache v2.9.3) | GitHub Actions | `Required` CI (the Arm64 runner is free for public repositories and takes Rust from Rustup like the others). The [native CI setup](../.github/actions/native-setup/action.yml), the Windows Slint checks and the [Linux player checks](../.github/workflows/player.yml) save dependency caches only on `main`. Linux player candidates skip this cache. |
| GitHub-hosted `windows-2025`, Visual Studio x64 tools and Windows SDK | Runner label and installed toolchain | [Windows runner image](https://github.com/actions/runner-images/blob/main/images/windows/Windows2025-VS2026-Readme.md) | The Windows Slint checks in `Required` and the path-selected Windows workflows, with the same pinned checkout action. The libretro package job uses the developer shell for the MSVC 14.44 libraries, headers and `dumpbin` with the image’s LLVM 20.1.8. The Windows player ships that toolset's Visual C++ runtime DLLs app-locally (the newest `Microsoft.VC143.CRT` redistributable beside the developer shell's `VCToolsRedistDir`, which on the VS 2026 image holds only v145): each release copies them from the runner image's current v143 redistributable, and Windows Update does not service app-local copies. |
| LLVM (`clang-cl`, `lld-link`) | Installed tools on Windows, compiler and linker versions recorded in the archive | Windows runner image or local LLVM installation | Map build paths in native code, link the MSVC-target DLL with a reproducible timestamp. No LLVM tools are shipped. |
| Git and ShellCheck | Runner packages | Runner image | Checkout and shell checks inside actionlint |
| actionlint | [Tag and CI SHA-256](../tools/ci/aux-tools.toml) | GitHub Releases | Workflow lint in the repository checks that `Required` gates; [`actionlint.yaml`](../.github/actionlint.yaml) declares hosted runner labels it does not know yet; when updating actionlint, drop the labels it now knows |
| Renovate config validator | npm `renovate` version in `ci.yml`, updated by Renovate's `customManagers:githubActionsVersions` monthly to a release at least three days old. Its transitive npm dependencies are not locked (the package has no shrinkwrap), so it runs with install scripts disabled and only in PR runs, which cannot save the cache | npm registry | `renovate-config-validator --strict --no-global` in the repository checks that `Required` gates, when a PR changes `renovate.json` or `ci.yml` |
| Linux player build and checks | Runner packages from Ubuntu, including Fontconfig, Xvfb, Xauth, XTEST, XKB, Mesa Vulkan drivers, SquashFS tools, FUSE 3, desktop-file-utils and GLib’s `gio` | [Linux player workflow](../.github/workflows/player.yml) | Build the UI and the native libraries, run the Slint controls and check guest pixels and progress under X11. Candidate builds produce the archive and AppImage. |
| Windows player build and checks | Pinned Rust toolchain, MSVC and Windows SDK on `windows-2025` | [Windows player workflow](../.github/workflows/windows-player.yml) | Test the controls, build the package and open and close the extracted player outside the source tree. A candidate is also profile-guided, rebuilds from offline source and supplies the player ZIP. |
| AppImage runtime and its build root | AppImage type2-runtime commit `fedfad5` (MIT), built in CI by [the AppImage packager](../crates/pinch64-package/src/appimage.rs) from libfuse 3.15.0 (LGPL-2.1, with the runtime's patch), squashfuse 0.5.2 and zstd 1.5.7 release archives, in the Alpine 3.21.10 minirootfs. It links Alpine's `musl-dev` 1.2.5-r12 (musl 1.2.5 with the patches of aports `5245849`) and the GCC startup objects and libgcc of Alpine's `gcc`. The commits, the minirootfs, every archive and the `musl-dev` revision are pinned in the packager. Meson in Alpine needs Python. The AppImage records the versions of the remaining Alpine packages | GitHub (runtime, libfuse, squashfuse, zstd, the aports mirror), `dl-cdn.alpinelinux.org`, `distfiles.alpinelinux.org` or `musl.libc.org`, Docker on the runner | The Linux AppImage in [Slint candidate and release runs](../.github/workflows/player.yml). Two runtime builds and two packs must match byte for byte. A release must offer every source archive. To update, change the pins together and rerun a candidate. A new `musl-dev` revision in Alpine stops the build until its pin and the aports commit move together. Other Alpine packages can change the runtime's bytes between runs, never within one. |
| CMake, C compiler, X11/Wayland/ALSA/PulseAudio/PipeWire/JACK/sndio/D-Bus/udev headers | Host packages, per SDL's `docs/README-linux.md`; Ubuntu 24.04 list in [the shared setup](../.github/actions/native-setup/ubuntu.sh), also installed by [the Linux player workflow](../.github/workflows/player.yml) | OS distribution | Building SDL for `pinch64-desktop` |
| `libretro.h` | libretro-common `ae22deb`, SHA-256 `469b0fbe…f9da`, MIT | GitHub (`libretro/libretro-common`) | Source of the committed binding in `pinch64-libretro` (see its README); not needed to build |
| Python for upstream tools | Follow the selected tool's requirements | Alpine in the AppImage build, host distribution for other tools | Meson and Skia source builds can require Python. Some Linux GDB packages depend on `libpython`. [Contributor checks](DEVELOPMENT.md#program-and-evidence-tools) run directly through Cargo. |
| Native symbol checks | GNU binutils and GDB on Linux, `dumpbin` and `llvm-readobj` on Windows | Host packages | [Libretro package build and load checks](../tools/package/README.md#libretro-core) |
| bindgen-cli with libclang | [Generator, version and header pins](../crates/pinch64-libretro/README.md#pinned-libretro-interface) | crates.io and OS distribution | Optional regeneration of both libretro bindings |
| C++17 compiler (`g++`/`c++`; NDK `clang++` for Android cross-builds) | Host packages (`build-essential`); the Android NDK below | OS distribution | `pinch64-rdp` native build only |
| paraLLEl-RDP standalone export | Git submodule `third_party/parallel-rdp-standalone` at `388d70f` | github.com | `pinch64-rdp` native build only |
| Volk Vulkan loader | `vulkan-sdk-1.4.350.0` (`3ca312a`), MIT | Upstream release files committed in `crates/pinch64-rdp/native/volk` | Instance and device dispatch in `pinch64-rdp` |
| Vulkan loader and driver | Runtime packages (`libvulkan1`, `mesa-vulkan-drivers` in CI) | OS distribution or GPU vendor | Running the `pinch64-rdp` fixtures and [driver package](../tools/package/README.md#vulkan-driver-check). The build needs neither a device nor the Vulkan SDK |
| JDK | [17 through 27](https://docs.gradle.org/9.9.4/userguide/compatibility.html#java_runtime) (OpenJDK 21.0.13 used) | OS distribution | Gradle and AGP for `android/` use Java 17 bytecode. Review the [doctor](../crates/pinch64-repo/src/doctor.rs) range on wrapper updates. |
| Gradle | [Wrapper distribution and SHA-256](../android/gradle/wrapper/gradle-wrapper.properties). Check the wrapper JAR separately. For 9.9.4 it matched the published `gradle-9.9.4-wrapper.jar.sha256` (`621008af…cdaf8`). | `services.gradle.org` | Building the Android app |
| Android Gradle plugin, AndroidX, coroutines, test libraries | [Plugin](../android/build.gradle.kts) and [app](../android/app/build.gradle.kts) declarations, [build-plugin](../android/buildscript-gradle.lockfile) and [app](../android/app/gradle.lockfile) locks. Match the coroutines runtime and tests. See [updates](../android/README.md#updating-gradle-dependencies). | Google Maven (`dl.google.com`), Maven Central (`repo.maven.apache.org`), Gradle Plugin Portal | Building and testing the Android app |
| Android SDK | Command-line tools 24.0. [Gradle's version catalog](../android/gradle/libs.versions.toml) selects the platform, build tools and NDK. Installation requires accepting the Android SDK License Agreement, which the owner accepted on 2026-12-08 ([#24](https://github.com/boburning/pinch64/issues/24)). | `dl.google.com` | Android app and native libraries, [libretro cross-build](../crates/pinch64-libretro/README.md#android-cross-build-check) |
| Android Skia binaries | [0.157.0](https://github.com/rust-skia/skia-binaries/releases/tag/0.157.0), [two SHA-256 pins](../android/skia.sha256), Skia BSD-3-Clause and binding MIT notices | GitHub Releases, rust-skia/skia-binaries | Optional debug game launcher only, checked from local files before `cargo ndk` |
| cargo-ndk | [Cargo install version](../tools/ci/aux-tools.toml) (Apache-2.0 OR MIT), `cargo xtask setup android` | crates.io | Building `libpinch64_android.so` for `arm64-v8a` and `x86_64` from the Gradle build |
| cargo-deny | [Version and CI SHA-256](../tools/ci/aux-tools.toml) | GitHub Releases on Linux x86-64, crates.io on other platforms | Dependency policy check |
| nemu64-test source, its nightly toolchain, nust64 | nemu64-test `2084333` (MIT), `nightly-2026-07-16` with `rust-src` from its `rust-toolchain.toml`, nust64 0.4.1 (`cargo +stable install --locked`) | github.com, Rustup, crates.io | Building the optional [nemu64-test baseline](../conformance/nemu64-test/README.md). Only [diagnostic walks past guest stops](../conformance/nemu64-test/README.md#diagnose-a-guest-stop) use `skip.patch`. |
| `llvm-profdata` | LLVM tool, exercised with 23.1.8 from Rust 1.101.0 (`llvm-tools`, Apache-2.0 WITH LLVM-exception) | Rustup | Required to merge the public training profile for [player candidates and preview releases](../tools/package/README.md) (`cargo xtask package player --pgo`, `cargo xtask package libretro --pgo`) |
| `llvm-readobj` | Optional LLVM tool, exercised with 23.1.8 from Rust 1.101.0 (`llvm-tools`, Apache-2.0 WITH LLVM-exception) | Rustup | Reading embedded ELF headers, sections and demangled symbols for the [nemu64-test stop annotation](../conformance/nemu64-test/README.md#explain-an-unsupported-instruction) |
| Renovate | Hosted GitHub app | Mend | Sole dependency-update PR provider. See [automation coverage](#automation-coverage) and the [Dependency Dashboard](https://github.com/boburning/pinch64/issues/43). |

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
- The compatibility and production IPL3 binaries are unchanged Unlicense
  artifacts from the pinned libdragon revision. The production LZ4, aPLib and
  Shrinkler ELFs include the matching MIPS decoders and a Pinch64-authored payload.
  Checked-in fixtures require only the repository's Rust toolchain at build
  and test time. [Provenance and regeneration](../crates/pinch64-core/tests/fixtures/README.md)
- [`conformance/nemu64-test`](../conformance/nemu64-test/README.md) commits
  no ROM. It holds an original runner, an optional MIT patch to the pinned
  nemu64-test source and the per-test results the ROM printed. The README
  records the patch's reason, owner and removal condition.
- [`libdragon-rdp-scene`](../crates/pinch64-headless/tests/fixtures/libdragon-rdp-scene/README.md)
  commits a 160 KiB homebrew ROM built from original GPL-3.0-or-later source
  with libdragon `e356bf3` (Unlicense) and its toolchain package (GCC 16.2.0,
  newlib 4.4.0.20231231). It links newlib `libc`/`libm` objects, so newlib's
  `COPYING.NEWLIB` is kept beside it unchanged, with the verbatim notices of
  four linked objects that file lacks. The README lists the linked
  components, the exact build and the expectations. Tests use the
  checked-in ROM, so the MIPS toolchain is needed only to rebuild it.
- [`libdragon-rdp-coverage`](../crates/pinch64-headless/tests/fixtures/libdragon-rdp-coverage/README.md)
  commits a 128 KiB ROM built the same way. Its guest sequence and console
  matrix are ported from Accu64 `8dd51ed` (MIT), whose license text is kept
  beside it. Its linked libraries are a subset of the scene ROM's and use
  the same notices.
- [`libdragon-training`](../crates/pinch64-headless/tests/fixtures/libdragon-training/README.md)
  commits a 176 KiB ROM built the same way, a 3D scene that trains the
  profile-guided builds of the players and the libretro cores. Its README lists what it links beyond the
  scene ROM.
- The repository contains no proprietary ROMs, Nintendo IPL/BIOS, SDK,
  or game-derived content.

### Network: setup versus diagnostics

- **Setup** needs the Rustup installer, `static.rust-lang.org`,
  `index.crates.io` and `static.crates.io`. `cargo deny check advisories` also
  fetches `github.com/rustsec/advisory-db`.
  The graphics crate also needs the submodule from `github.com`
  (`git submodule update --init third_party/parallel-rdp-standalone`).
  The Android app's build also needs `services.gradle.org` (the Gradle
  distribution), `dl.google.com` (the Android SDK, NDK and Google Maven),
  `repo.maven.apache.org` and `plugins.gradle.org`. Only `android/` needs
  them; the Cargo workspace, including `pinch64-android`, does not.
- **Diagnostics** need no network. After `cargo fetch --locked`,
  `cargo build --offline` and `cargo test --offline` work, and `pinch64 case run`
  reads only committed files.
- **Evidence.** A fresh clone of `c89b427` with an empty `CARGO_HOME` fetched
  the 26 locked crates from crates.io. It then built, passed the workspace
  tests offline, and passed the seed case. That run reused an installed
  toolchain. Cold toolchain setup is covered by the M0-01 clean-checkout
  evidence in #51.

### paraLLEl-RDP integration

M2-05 ([#30](https://github.com/boburning/pinch64/issues/30)) owns this record.
`crates/pinch64-rdp` builds the
[paraLLEl-RDP standalone export](https://github.com/Themaister/parallel-rdp-standalone/tree/388d70f5835b352d841d9d9e5a08c5de01470f41)
at `388d70f`, whose `COMMIT` file names upstream
[parallel-rdp](https://github.com/Themaister/parallel-rdp/tree/1cecd042b2619bc505c12bfdc713808386f2b54d)
`1cecd042b2619bc505c12bfdc713808386f2b54d` (2024-11-09, the latest upstream
commit when pinned). The submodule checkout stays at the export's pinned tree.

- **Incorporated files.** The build takes its source list from the export's
  `config.mk`: `parallel-rdp/*.cpp`, the listed Granite `vulkan/` and `util/`
  files, and `volk/volk.c`. It uses the selected Volk files described below
  with the export's Khronos Vulkan headers. It embeds
  the SPIR-V bank `crates/pinch64-rdp/generated/slangmosh.hpp`, regenerated
  from recorded inputs (see *Shader bank* below), not the export's own
  `parallel-rdp/shaders/slangmosh.hpp`. No `PARALLEL_RDP_SHADER_DIR` is
  defined, so no shader is compiled or loaded at run time.
- **Continuation patch.** The Pinch64 renderer owner applies
  [`continuation.patch`](../crates/pinch64-rdp/native/continuation.patch) with
  Git to the staged export at build time. The three patched headers are
  staged with LF line endings for Windows Git checkouts. The pinned API has
  no way to carry the RDP primitive index, VI frame index and previous blank
  flag across a rebuild. The patch exposes those values through the command
  processor after draining the ring and then taking the command-processing lock.
  It changes no shader or command semantics. Reassess it on each renderer
  pin update and remove it when the selected upstream export can restore
  equivalent continuation.
- **Repeated synchronous scanout.** The
  [scanout patch](../crates/pinch64-rdp/native/repeat-scanout.patch)
  shares native frame preparation, including dump records and mirror
  uploads, with the ordinary path. Command and frame dumps read the
  synchronized host bytes when the device holds a partial mirror. For
  identical progressive output the processor waits for any mirror
  upload to retire, advances the VI counters and keeps its preceding
  image. Check that the upload fence covers all reads of shared staging
  pages before they are reused.
  Recheck the [host guard](../crates/pinch64-host/src/render/readback.rs)
  against `VideoInterface::decode_vi_registers`, the VRAM extraction,
  fetch and scale shaders, and the default scanout options. The host
  relies on forced full coverage with AA disabled, no previous-image
  blending or invalid-input persistence, and one VI counter increment
  per visible field. The shim changes one of those options on request:
  with `vi.gamma_dither` off a field scans out as if `VI_CTRL` bit 2 were
  clear (headless `--no-vi-gamma-dither`). The guard never repeats a
  field whose control sets that bit, so its proof holds either way, and
  upstream clears the bit only after decoding the registers and before
  its blank-field test, which does not read it. Remove this patch when
  the export can itself repeat a field without another draw and readback.
- **Queued render-pass boundary.** The build applies
  [`queued-render-pass.patch`](../crates/pinch64-rdp/native/queued-render-pass.patch)
  to the staged export. It adds a host-only FIFO operation that ends the
  current render pass through the renderer's existing queue logic without
  requiring a GPU submission at that boundary. Deferred captures need this
  distinction because guest submission boundaries carry framebuffer
  dependencies while the host can wait for several passes together. Host
  mappings still wait for every queued pass. Review the patch on a pin
  update and remove it when the selected upstream API offers the same
  boundary.
- **Command ring idle wait.** The staged
  [command ring patch](../crates/pinch64-rdp/native/command-ring-wait.patch)
  waits for queued work, including the shutdown sentinel. The pinned
  worker otherwise injects a `MetaIdle` after 500 microseconds, which can
  end a pass mid-list. When color and depth alias, a later depth read can
  then see different RDRAM depending on host scheduling
  ([#835](https://github.com/boburning/pinch64/issues/835)). Open passes
  may stay buffered longer. Explicit synchronization, pass limits and
  submission of already completed passes remain in place. The
  [delayed alias test](../crates/pinch64-rdp/tests/pass_budget.rs)
  distinguishes waiting from an intentional pass boundary. Recheck on
  each pin update and remove when host idle time cannot end a pass.
- **Command batches.** The staged
  [command batch patch](../crates/pinch64-rdp/native/command-batch.patch)
  queues many commands under one lock and wakes the worker once. Upstream
  wakes it for every command. The worker still takes the commands one at a
  time and in order, so the result is the same. The
  [batch test](../crates/pinch64-rdp/tests/command_boundary.rs) compares
  both ways. Remove it when upstream accepts several commands at once.
- **ARM64 Android command trial.** With storage32 and
  `PINCH64_ANDROID_DIRECT_TRIAL=1`, the [command patch](../crates/pinch64-rdp/native/direct-commands.patch)
  runs commands in order on the thread that submits them. For a
  [deferred field](../crates/pinch64-rdp/src/field.rs), this is the
  field worker. The patch skips the command ring and its wakeups.
  Owned devices keep their timeline and compiler workers. Frontend
  devices already handle commands inline. The trial forces the inline
  path regardless of `PARALLEL_RDP_SINGLE_THREADED_COMMAND`. Leave
  that process variable unset when comparing APKs.
  Keep the [command-boundary tests](../crates/pinch64-rdp/tests/command_boundary.rs)
  and [phone checks](GRAPHICS_STRATEGY.md#android-storage32-checks) on pin
  changes. Remove this [#12](https://github.com/boburning/pinch64/issues/12)
  option if no verified result supports it at [D35](DECISIONS.md#d35-delivery-boundaries)
  review.
- **ARM64 Android rasterizer trial.** The
  [patch](../crates/pinch64-rdp/native/literal-rasterizer.patch) tags
  the rasterizer program with its static source in the pinned trial
  bank. It uses the [Android policy](../crates/pinch64-rdp/src/policy.rs)
  for the matching Adreno 640 driver on an owned 1× device. Set the
  tag before submitting work. A rebuild joins the old processor's
  workers first. Recheck this order and the bank offset and length
  on pin or policy changes.
  The [helper](../crates/pinch64-rdp/native/literal_rasterizer.hpp)
  gives Vulkan the eight values as constants to reduce compilation
  cost. Each creation has its own temporary module. Keep Granite's
  original keys, generic fallback and dispatch. Skip cache probes.
  If preparation or creation fails, use the original request unless
  the device was lost. Repeat the [module check](../crates/pinch64-rdp/generated/README.md#check-the-android-rasterizer-trial)
  and [phone checks](GRAPHICS_STRATEGY.md#android-storage32-checks)
  when updating the pin. Remove this
  [#12](https://github.com/boburning/pinch64/issues/12) option if no
  verified result supports it at [D35](DECISIONS.md#d35-delivery-boundaries)
  review or another solution supersedes it.
- **Render-pass budget.** The build applies
  [`render-pass-count.patch`](../crates/pinch64-rdp/native/render-pass-count.patch)
  to the staged export after the readback patches. Each render pass
  `flush_queues` submits allocates descriptor sets in the current Granite
  frame context, which only a rotation recycles. A guest can submit
  thousands of short passes between scanouts, and lavapipe crashed in
  descriptor-set allocation when one context collected them (#773). The
  patch counts those passes (a host TMEM upload, which allocates none, is
  not counted). After a budget of passes since the last rotation (the shim
  sets 512), `flush_queues` submits the open command buffer and calls
  `next_frame_context` itself, after the pass and before later work joins
  a pass. A rotation lands only on a pass boundary that exists anyway, so it
  never changes output. `begin_frame_context` restarts the count. The
  patch changes no shader or command semantics. Remove it when the selected
  upstream export bounds per-context allocation itself.
- **Texture-load tile state.** The build applies
  [`texture-load-tile-state.patch`](../crates/pinch64-rdp/native/texture-load-tile-state.patch)
  to the staged `rdp_renderer.cpp`. It records the tile bounds before texture
  upload checks and keeps a single final descriptor for loads split into
  multiple TMEM uploads. The canonical machine already records those bounds.
  An authored COPY fixture checks the independently derived sampling origin
  and unchanged TMEM after empty LoadTile, LoadBlock and LoadTLUT commands.
  Reassess the patch on a pin update.
  [Nintendo 64 Programming Manual §13.9](https://ultra64.ca/files/documentation/online-manuals/man/pro-man/pro13/13-09.html)
- **Frontend worker lifetime.** The staged
  [frontend workers patch](../crates/pinch64-rdp/native/frontend-workers.patch)
  processes commands inline and starts no timeline worker only on a
  frontend-owned Vulkan device. The [frontend fences
  patch](../crates/pinch64-rdp/native/frontend-fences.patch) keeps fence
  completions in a queue there. The calling thread takes finished ones at
  the next submission and waits for the rest only when it needs the
  timeline: before host access, retirement or a rebuild. Copies from a
  device mirror of RDRAM still finish at once, because later submissions
  reuse their ring. An abandoned renderer leaks its queue without waiting.
  The frontend can replace queue
  callbacks between calls or revoke the device without warning. No native
  renderer worker may keep using those callbacks or outlive an unloaded
  core. The shim checks the command ring and the timeline worker at
  creation. The compiler worker runs there as on a private device: it calls
  only device functions, which need no queue lock. It ends with the renderer
  at `context_destroy` or unload. A renderer that is leaked because the
  frontend replaced the device first joins its compiler worker. A frontend
  that destroys a device without `context_destroy` leaves an accepted risk:
  until the core learns of the new device, the worker can compile queued
  pipelines on the destroyed one. RetroArch calls `context_destroy` first.
  Recheck all worker sources on pin updates. Private devices retain upstream threading.
- **Optional host import.** The staged
  [host-import patch](../crates/pinch64-rdp/native/host-import.patch) lets
  the shim disable import for a single processor when the device's import
  alignment exceeds the caller's allocation guarantee. The upstream
  mirror path still uses that caller's RDRAM. Compatible allocations
  retain upstream import selection and its diagnostic environment option.
- **Device profile.** The staged
  [processor patch](../crates/pinch64-rdp/native/device-profile.patch)
  lets the [shim](../crates/pinch64-rdp/native/shim.cpp) require import
  when a device cannot dispatch the mirror shaders. It samples the import
  override once per processor, checks subgroup selection against Granite's
  dispatch rules, stops on renderer refusal and exposes the selected paths.
  It also removes Granite's relaxations of the two memory type masks and
  rejects imports smaller than the buffer requirements before allocation.
  The build checks the shader bank digest. Before changing the pin or bank,
  audit the [Rust policy](../crates/pinch64-rdp/src/policy.rs) against
  the layouts, dispatches, resource sizes and device requests again. The
  [native adapter](../crates/pinch64-rdp/native/capabilities.hpp) reads
  physical limits, linked feature requests and Vulkan format properties
  while the device and any borrowed extension strings are live.
  See the [capability record](GRAPHICS_STRATEGY.md#device-capability-record).
- **Guarded host texture uploads.** Load Block copies one aligned,
  nonwrapping 16-bit zero-stride upload into TMEM, including the DXT word
  swap. Load Tile copies aligned, nonwrapping RGBA16 uploads with at least
  two rows, overlapping source spans and packed, disjoint TMEM rows. An odd
  destination row exchanges the two 32-bit words in each group of four
  texels. Both paths use the pinned renderer's normalized upload descriptor
  and retain ordinary tile updates and FIFO publication. Each requires
  native scale, imported coherent RDRAM, a coherent TMEM mapping and a
  successful tracked GPU retirement since the last scanout, rebuild or
  unknown work. Other cases use Vulkan.
  The [device policy](../crates/pinch64-rdp/src/policy.rs) enables both paths
  by default on the qualified Windows Radeon RX 9070 XT configuration. Vulkan reports device `1002:7550` and AMD proprietary driver
  `26.11.2 (LLPC)` with version value `0x8001a0`. The existing eligibility
  checks apply to every copy. Other configurations default to Vulkan. The
  default also applies to a libretro frontend's device on that configuration.
  The shim reads the driver name and info through `VK_KHR_driver_properties`,
  because Granite keeps only the driver ID on a frontend instance. In RetroArch
  1.22.2 the frontend device reports the qualified identity. SM64, OoT and MK64
  matched the Vulkan path at frames 600 and 2400 with no measurable ms/frame
  difference. Copies were not counted in that run
  ([libretro evidence](https://github.com/boburning/pinch64/pull/964#issuecomment-7684358957)).
  `PINCH64_RDP_HOST_BLOCK` and
  `PINCH64_RDP_HOST_TILE` override their paths independently. Mode `0`
  selects Vulkan, `1` enables the guarded copy, and `2` also reports its
  count at renderer teardown. Review the normalized upload and retirement
  conditions on each renderer pin update.
  [Windows pacing evidence](https://github.com/boburning/pinch64/issues/11#issuecomment-7645789046) ·
  [Rebuild evidence](https://github.com/boburning/pinch64/issues/9#issuecomment-7645941036) ·
  [Block patch](../crates/pinch64-rdp/native/host-texture-block.patch) ·
  [Tile patch](../crates/pinch64-rdp/native/host-tile-overlap.patch) ·
  [Granite allocation patch](../crates/pinch64-rdp/native/host-texture-allocation.patch) ·
  [RDP word interleave](https://hcs64.com/files/RDP_COMMANDS.pdf#page=9) ·
  [Vulkan host-write ordering](https://docs.vulkan.org/spec/latest/chapters/synchronization.html#synchronization-submission-host-writes)
- **Texture-only passes.** The [renderer patch](../crates/pinch64-rdp/native/upload-only.patch)
  skips an indirect dispatch buffer clear when a pass only updates TMEM.
  Allocation initializes the counts, and each pass that bins tiles still
  clears them after drawing. The upload shader does not access this buffer.
  Keep the pass barriers and the separate upscaled clear. Recheck those
  writers on pin updates and remove the patch when upstream skips the
  [redundant dispatch](https://github.com/boburning/pinch64/issues/10#issuecomment-7648322786).
- **Linux CPU shader compilation.** The [renderer patch](../crates/pinch64-rdp/native/llvmpipe-shader.patch)
  selects upstream synchronous rasterizer specialization on Linux x86-64
  llvmpipe with Mesa 25.0.7-2+deb13u1, LLVM 19.1.7 and 256-bit vectors.
  The [first-output comparison](https://github.com/boburning/pinch64/issues/10#issuecomment-7647371607)
  found a large cold start cost when Mesa compiled the generic pipeline as
  well. A new raster state can still block on compilation. Other Linux
  devices retain upstream scheduling.
  `PARALLEL_RDP_FORCE_SYNC_SHADER=0` restores
  asynchronous specialization and `1` requests synchronous compilation.
  Recheck first-use stalls and mixed draws on renderer or driver updates.
  Remove the patch when upstream handles the cold fallback cost.
- **Windows rasterizer compilation.** The [renderer patch](../crates/pinch64-rdp/native/cold-rasterizer.patch)
  applies on the Windows RX 9070 XT with either
  the 26.11.2 driver listed above or AMD proprietary `26.12.1 (LLPC)`
  (`0x8001a8`). Match the driver string and build as a pair. On 26.12.1,
  texture uploads still default to Vulkan.
  On a specialization miss, try the generic pipeline without
  blocking. If both need compilation, queue the generic pipeline once on
  the existing worker. Draw with the requested specialization until the
  generic pipeline is available. If the specialization fails, select the
  generic pipeline again before dispatch. The [failure probe](https://github.com/boburning/pinch64/issues/11#issuecomment-7808990874)
  caught missing draws without that recovery.
  Once the generic pipeline is ready, specialization continues in the
  background. An explicit `PARALLEL_RDP_FORCE_SYNC_SHADER` overrides this
  policy as on Linux. Keep the shader bank, pipeline keys and frontend
  worker rules unchanged. Recheck both cold and warm playback on a driver
  or pin change. Remove the patch when upstream avoids the first-use stall.
- **Android rasterizer compilation.** Use the same cold rasterizer patch
  on ARM64 Android storage32 devices matching the Adreno 640
  and proprietary driver build `83a0eede45` (version `0x801f6000`, Vulkan
  1.1.128) in [the device policy](../crates/pinch64-rdp/src/policy.rs). Compiling
  the generic rasterizer on the first draw delayed End and suspension.
  Start it on demand. Preparing it at launch made even a quick End before
  the first draw wait for the worker, so the libretro core prepares no
  pipelines on Android either. The override above still applies.
  On a pin, bank or driver change recheck the profile, cold first pass,
  later draws and early shutdown against ordinary asynchronous compilation.
  Remove this selection when the driver or upstream avoids the stall.
- **Queued compute pipelines.** On any device using a compiler worker,
  the [Granite patch](../crates/pinch64-rdp/native/queued-compute-pipeline.patch)
  checks both cache maps under the existing reader lock before compilation.
  A foreground draw can create the same pipeline while the job waits, for
  example when the Windows policy above recovers from a failed specialization.
  Insertion resolves duplicates only in the writable map. If the first
  pipeline has already moved to the read-only map, the next promotion can
  discard the duplicate without destroying its Vulkan handle. Remove the
  patch when Granite handles a queued job across cache promotion.
- **Linux CPU indirect dispatch reset.** On the same Linux x86-64 llvmpipe
  build as the shader policy, the [reset patch](../crates/pinch64-rdp/native/indirect-update.patch)
  records a 1 KiB Vulkan buffer update in place of each remaining clear
  dispatch. This avoids scheduling a compute grid for constant data. It
  writes the clear shader’s 64 records of `(0, 1, 1, 0)`. Barriers order
  the transfer against compute storage access and indirect command reads.
  The shader compilation override does not select this path. Recheck
  Granite’s transfer destination usage, the record layout and both memory
  modes on pin changes. Remove the substitution if upstream changes the
  reset or a measured benefit no longer holds.
- **VI interlaced output.** The pinned scale stage treats native resolution
  as final even when a serrated field needs deinterlacing. The
  [staged patch](../crates/pinch64-rdp/native/vi-deinterlace.patch) chooses
  downscaling and deinterlacing independently so the deinterlace shader, with
  the rounding patch in the shader bank section below, reconstructs full
  height with the current field's sampling offset. It needs no previous
  field. Progressive output keeps its original pass order.
  A missing final render target after recording the scale pass reaches the
  shim's allocation error after command submission. Valid blank fields
  return earlier.
  Recheck both parities, rounding ties and progressive return in
  `vi_scanout` on pin changes. Remove the patch when upstream runs that pass
  at native scale.
- **VI staging allocation.** The pinned scanout helper can receive an empty
  Vulkan staging handle. The
  [staged patch](../crates/pinch64-rdp/native/vi-staging-allocation.patch)
  reports allocation failure before submitting the readback copy. The shim
  passes the failure through its existing allocation error. Blank scanout
  still returns an empty successful frame. Remove the patch when the
  selected export reports the same staging failure safely.
- **Mirrored RDRAM read range.** The pinned renderer wraps the start and
  end page numbers before walking a GPU read. This can skip a full lap
  of RDRAM, leaving a wide VI scanout with stale pixels (#1217). The
  [page patch](../crates/pinch64-rdp/native/mirror-read-pages.patch)
  counts touched pages including the first byte's page offset, caps the
  count at one full allocation and wraps each page index. Recheck the
  [wide VI fixture](../crates/pinch64-rdp/tests/vi_scanout.rs) in both
  memory modes on pin updates. Remove the patch when upstream covers
  full and longer GPU reads.
  Upstream also rounds the size of a whole texture load to a doubleword,
  while its shader rounds each line from the line's own start. The last
  doubleword can then lie in a page that is never copied, and an odd-address
  TLUT reads up to 6 bytes further. The
  [load patch](../crates/pinch64-rdp/native/mirror-load-tail.patch) counts
  both. The [texture fixture](../crates/pinch64-rdp/tests/texture.rs) fails
  without it when RDRAM is mirrored. Recheck both memory modes on pin
  updates. Remove the patch when upstream rounds each line and counts the
  odd TLUT bytes.
- **Android mirrored readback.** On ARM64 with the
  [storage32 bank](../crates/pinch64-rdp/generated/README.md#android-storage32),
  the [readback patch](../crates/pinch64-rdp/native/arm64-readback.patch)
  replaces the pinned four-byte loop in the fence worker. The
  [copy helper](../crates/pinch64-rdp/native/masked_copy.hpp) skips empty
  64-byte groups and copies fully marked groups together. A mixed group
  still writes only bytes with nonzero masks. The checked mappings, page
  counters, fences and upload order stay in the renderer. Recheck
  [device effects](GRAPHICS_STRATEGY.md#android-storage32-checks) and the
  [standalone test](../crates/pinch64-rdp/tests/support/masked-copy.cpp)
  on pin changes. Remove the patch when the upstream path preserves
  sparse writes at comparable CPU cost on this target.

  Run the byte and protected-page checks on Linux from the repository root
  with `work` set to a disposable build directory. The same test builds
  for the phone with the NDK's `aarch64-linux-android26-clang++ -static-libstdc++`.

  ```sh
  c++ -std=c++17 -O3 -Wall -Wextra -Werror -Icrates/pinch64-rdp/native \
    crates/pinch64-rdp/tests/support/masked-copy.cpp -o "$work/masked-copy"
  "$work/masked-copy"
  ```

- **Mirrored RDRAM host writes.** With mirrored RDRAM, the pinned renderer
  uploads every page that a pass may read or draw to, changed or not. The
  [host write patch](../crates/pinch64-rdp/native/mirror-host-writes.patch)
  uploads a page only after a host store. This needs every store into the
  renderer's RDRAM to be reported before the next command.
  After creation or rebuild, `RdramAccess::write` is the only host store
  there, and it reports. Upstream's interface hands out a raw pointer, so it
  cannot know. Host access waits for all drawing, so a stored page has no
  pending GPU writes when it is marked, and the masked copy path for such
  pages is no longer taken.
  The [upload test](../crates/pinch64-rdp/tests/mirror_uploads.rs) counts
  the copied pages and compares random stores, draws and texture loads with
  a plain array. On pin changes, recheck that a pass marks its images for
  upload before it locks them for writing. Remove the patch when upstream
  takes reported host writes.
- **Mirrored RDRAM upload order.** Where the host can map the renderer's
  RDRAM but not import its own, the pinned renderer copies a page without
  outstanding GPU writes on the CPU at once and clears its write mask. A
  masked copy of that page can still be queued, with host memory from before a
  readback that has ended since, and then writes that memory over the field
  (#2071). The [upload patch](../crates/pinch64-rdp/native/queued-mirror-upload.patch)
  uses the queued copies that the renderer already has for RDRAM the host
  can't map, at the cost of one more copy of each such page. Imported RDRAM
  never takes this path. The host write patch above also avoids the fault,
  because it queues no masked copy.
  `a_pending_scanout_shows_its_own_field_on_a_busy_host` fails in the mirrored
  memory mode only without both patches. Remove this patch when
  upstream keeps the CPU from clearing a mask that a queued copy still needs.
- **Prepared pipelines.** The pinned renderer compiles the pipelines of its
  first pass while that pass waits (#11). The
  [preparation patch](../crates/pinch64-rdp/native/prepared-pipelines.patch)
  queues those of a native 16-bit pass on the renderer's own compiler worker
  when a host asks. It drops the ones not yet started when the renderer ends
  or is rebuilt, and the session asks again for each new renderer. Passes at
  2x and other framebuffer formats still compile on first use.
  The patch repeats the programs and specialization constants of the native
  dispatches. A stale copy changes no picture and fails no test, but loses
  its head start. On pin updates, compare each copy with its dispatch. Then
  play one game at 1x in the headless runner, which prepares nothing, and in
  the player, each with an empty driver cache and the same memory size, on a
  device that imports RDRAM and compiles specialized rasterizers in the
  background. Compare the hashes of their `Stalled compile (compute, …)`
  lines (5 ms or more) up to the first picture. The slowest, the generic
  rasterizer, should be in the headless log only, and so should depth blend
  and tile binning if they are slow enough to be logged. The VI's own
  `extract_vram`, on the line before the first `graphics` one, stays in both.
  A game that draws before the worker is done also logs prepared pipelines.
  Remove the patch when upstream can prepare these pipelines itself.
- **Host readback invalidation.** The pinned Granite allocator ignores the
  result of `vkInvalidateMappedMemoryRanges`. The
  [checked readback patch](../crates/pinch64-rdp/native/checked-readback.patch)
  lets VI staging and the [snapshot mappings](../crates/pinch64-rdp/native/snapshot-readback.patch)
  return null on failure. The shim reports an internal renderer error before
  copying pixels, reading TMEM or transferring hidden RDRAM in either direction.
  The [visible RDRAM patch](../crates/pinch64-rdp/native/rdram-readback.patch)
  checks imported pages directly and checks both data and mask for each
  mirrored copy. A failed copy leaves a permanent error on that renderer.
  The worker still releases page counters and signals the timeline so the
  caller can retire the renderer. Optional upstream dump and debug reads
  remain unchecked. Remove the patches when the export propagates these
  failures to the host without blocking teardown.
- **Host write publication.** The [flush patch](../crates/pinch64-rdp/native/host-flush.patch)
  returns the result of `vkFlushMappedMemoryRanges` through Granite and the
  command processor for imported RDRAM and hidden RDRAM host access.
  The shim keeps guest commands blocked after a failed flush. Retire the
  renderer because host writes may already have changed the mapped bytes.
  Other internal upload paths still ignore the status. Remove the patch when
  the pinned export reports host publication errors to both callers.
- **Rebuild scratch reuse.** A snapshot restore rebuilds the command
  processor, and the pinned renderer then zero-fills about 56 MiB of new
  scratch buffers at 1x, about 23 ms of CPU time per restore on lavapipe.
  The [renderer patch](../crates/pinch64-rdp/native/scratch-reuse.patch)
  lets the rebuilt renderer take over the retired one's TMEM instances,
  span setups, binning and per-tile offset buffers, tile work list and
  shaded color, depth, coverage and alpha tiles when size, domain and usage
  match. The shim takes them only after the processor is idle. This is safe
  only while every pass writes each of these buffers before it reads it:
  TMEM instances before rasterization, each span line through
  `max_y = yhi + 1` (the lookahead line), binning bits for every dispatched
  group (coarse bits are read-modify-write but masked by `group_mask`),
  per-tile offsets wherever a coarse bit is set, and shaded tiles wherever
  depth blend reads them. One exception already exists upstream: a 1-cycle
  pipelined TEXEL1 lookahead on a primitive covering all 1,024 lines, last in
  its pass, reads one span slot past what the pass wrote. Fresh buffers give
  zero there, a running processor gives older data, and after a restore it is
  data from before the restore. The indirect dispatch counts, TMEM, hidden
  RDRAM and the upscaling buffers carry state between passes and stay
  excluded. The [rebuild fixture](../crates/pinch64-rdp/tests/rebuild_scratch.rs)
  checks that all ten buffers are reused at 1x and 2x and that a textured,
  depth-tested scene after a different one matches a fresh processor in
  RDRAM and in the scanout, which at 2x includes the upscaled pass.
  Recheck these shader rules on each renderer pin update. Remove the patch
  when upstream reuses or stops zero-filling these buffers.
- **Rebuild primitive buffer reuse.** The renderer also creates ten
  primitive buffers (triangle, attribute and state setup and span jobs) for
  each of its 32 sync states, with host staging copies when device memory is
  not host-visible, and a constant blender divider table. On an RX 9070 XT
  creating them took about 46 ms of each restore, and freeing the retired
  ones took most of the 65 ms that Granite's idle wait spent destroying
  objects. The [instance patch](../crates/pinch64-rdp/native/instance-reuse.patch)
  hands them to the rebuilt renderer with the scratch buffers when size,
  domain and usage match. There it cut the median rollback
  restore from about 160 ms to 89 ms ([#411](https://github.com/boburning/pinch64/issues/411)). Upstream never clears the primitive
  buffers: each pass uploads the ranges it reads, and a running renderer
  already cycles through the same 32 sets with older contents. Nothing
  writes the divider table after its creation. The rebuild fixture also
  checks that these buffers are reused. Remove the patch with the scratch
  patch, or when upstream keeps them across a processor replacement.
- **Rebuild device drain.** Granite's `Device::wait_idle` also frees its
  buffer and descriptor pools and returns unused device memory to the
  driver. After a rebuild the new processor allocated all of it again. In
  an instrumented build on the RX 9070 XT, with a median restore of about
  100 ms, the free took about 45 ms of each restore, the rebuilt
  renderer's first uniform allocation about 45 ms and the processor's
  construction 13 ms. The [drain patch](../crates/pinch64-rdp/native/drain-idle.patch)
  adds `Device::drain_idle`. It ends the frame, waits for the device and
  begins every frame context, which destroys the deferred objects
  (the RDRAM import included). It keeps those pools, that memory, command
  pool capacity and the framebuffer cache, which normal execution also
  keeps across rotations. The shim uses it when it retires a processor
  for a rebuild, and keeps `wait_idle` for destruction. Over four main and
  three candidate runs of one uninstrumented A/B on that GPU, the median
  rollback restore went from 31–51 ms to 4.2 ms
  ([#411](https://github.com/boburning/pinch64/issues/411)). Remove the patch
  when upstream offers an equivalent drain.
- **Empty render-pass attachments.** The build stages Granite's Vulkan sources
  and applies the
  [empty attachment patch](../crates/pinch64-rdp/native/empty-render-pass-attachments.patch).
  It skips array copies at zero count, where Vulkan permits null color and
  input attachment pointers. A native UBSan build reported the null input
  pointer in the authored VI scanout fixture. Reassess the guards on a
  Granite update. [Vulkan subpass contract](https://docs.vulkan.org/refpages/latest/refpages/source/VkSubpassDescription2.html) ·
  [Finding](https://github.com/boburning/pinch64/issues/30#issuecomment-7607074509)
- **Instance dispatch.** The export's Volk has a device dispatch table but
  loads instance commands into process globals. A scoped Vulkan loader caught
  early destruction and format queries reaching the wrong instance when two
  standalone renderers were live. The selected Volk provides `VolkInstanceTable`.
  The unmodified `volk.c`, `volk.h`, and MIT notice are from the official
  `3ca312a4f38baa63d8006b6905abbeeb89c8087d` release commit. The build uses
  them from the source tree. The pinned Vulkan headers and shader inputs stay
  part of the standalone export and shader build respectively.
  [Volk release](https://github.com/zeux/volk/releases/tag/vulkan-sdk-1.4.350.0)
  · [License](../crates/pinch64-rdp/native/volk/LICENSE.md)
  · [Vulkan dispatch contract](https://docs.vulkan.org/refpages/latest/refpages/source/vkGetInstanceProcAddr.html)
- **Granite instance table patch.** The
  [staged patch](../crates/pinch64-rdp/native/instance-table.patch) moves
  instance-dispatched Granite calls to the owning `Context`. The build stages
  Granite's Vulkan sources and headers together so their class layouts agree
  through quoted includes. The shim serializes loader initialization and
  table construction because this Volk version uses a global
  `vkGetDeviceProcAddr` while constructing a device table. Each context owns
  its steady execution and teardown dispatch. The dispatch fixture resolves
  distinct instance functions through actual lavapipe, checks scanout from
  separate rendering threads, and exercises early retirement. Reassess the
  native input and migration patch together on an export update. The libretro core
  negotiates a frontend's device by creating it with Granite's
  `init_device_from_instance` on the frontend's instance and loader, then
  releasing it to the frontend; renderers on it share the frontend's queue
  through `Device::set_queue_lock`. The pinned Granite cannot adopt a device
  the frontend created itself.
- **Legacy host query reset.** Granite treats an instance it did not create
  as Vulkan 1.1. On that path it enables `hostQueryReset` but not
  `VK_EXT_host_query_reset`, so `vkResetQueryPool` is not loaded and the
  first query pool crashes. The build applies
  [`legacy-host-query-reset.patch`](../crates/pinch64-rdp/native/legacy-host-query-reset.patch)
  to enable the extension there. Instances Granite creates use up to
  Vulkan 1.3 and the core 1.2 feature, and are unaffected. Remove the patch when the selected Granite enables
  the extension itself.
- **Shader bank.** The export's bank (SHA-256
  `105b29237da8510e1ac41760111030733ca679575e295b65d4bbb799fe811493`) came from
  an unrecorded `slangmosh`: the export history alternates between two header
  formats, and the current generator emits the other one. Upstream `1cecd04`'s
  `generate_standalone_codebase.sh`, run with the `slangmosh` built from its
  pinned Granite `cf71dee71fb00110749a9a3fcbd87b0297e49b6a`, reproduces every
  exported source and header byte for byte. The only differences are the bank
  and a stale, unreferenced `vulkan-headers/include/vulkan/vk_sdk_platform.h`
  left in the export. The current bank applies the MIT
  [binning patch](../crates/pinch64-rdp/generated/binning-start-x.patch)
  from [upstream PR #79](https://github.com/Themaister/parallel-rdp/pull/79)
  at shader generation. The patch sign-extends the starting X before the
  64-bit edge addition, keeping triangles starting left of the scissor from
  exceeding the tile budget and losing framebuffer pixels. It also applies
  Pinch64's MIT [second-cycle TEXEL1 patch](../crates/pinch64-rdp/generated/cycle1-texel1.patch),
  whose renderer half is [`native/cycle1-texel1.patch`](../crates/pinch64-rdp/native/cycle1-texel1.patch)
  ([#840](https://github.com/boburning/pinch64/issues/840)). In the second
  cycle of 2-cycle mode, upstream deliberately reads the same pixel's TEXEL0
  for TEXEL1. ata4's angrylion-rdp-plus `9c8b9ed` reads the next pixel's
  TEXEL0, stepping along the same line even at a span's end. The
  angrylion-rdp-plus fork that paraLLEl-RDP pins for its own conformance
  tests reads the same pixel's, from an ad-hoc testing change
  (Themaister/angrylion-rdp-plus `31cb215`). Neither has hardware
  confirmation. Pinch64 follows ata4's version. A survey of owned retail
  images found the selector live in 8 of 108. The patch reuses the next-pixel
  coordinate paraLLEl-RDP computes in 1-cycle mode, without its next-line rule
  at a span's end, and samples the current pixel's LOD tile where angrylion
  uses the next pixel's, or at a span's end the next span's. The added sample grows the ubershader and rasterizer
  modules by about 30%; their compile and run time on unaffected draws is not
  measured. Remove both halves if upstream adopts the behavior. The MIT
  [deinterlace rounding patch](../crates/pinch64-rdp/generated/vi-deinterlace-rounding.patch)
  ([#30](https://github.com/boburning/pinch64/issues/30)) replaces the
  linear sample in `vi_deinterlace.frag` with two `texelFetch` reads, 8-bit
  integer weights and round-half-up, and stores each code with a quarter-code
  bias so a driver that truncates instead of rounding writes the same value.
  At native scale every interpolated row lies exactly halfway between two
  field rows. Vulkan leaves filter precision
  and the float-to-UNORM tie to the driver, so llvmpipe rounded the mean up
  and an RX 9070 XT rounded it down. The patch keeps llvmpipe's codes. Remove
  it if upstream defines the rounding. The MIT
  [1-cycle LOD patch](../crates/pinch64-rdp/generated/one-cycle-lod.patch)
  ([#1214](https://github.com/boburning/pinch64/issues/1214)) applies next.
  Upstream computes 1-cycle texture LOD as in 2-cycle mode, from the larger
  of the current pixel's X and Y coordinate steps. angrylion-rdp-plus takes
  it from the next two pixels on the span (`tclod_1cycle_current_simple` and
  `tclod_1cycle_next`). When a next line exists, near a span's end it
  compares the next pixel with the previous one, or uses the next line's first
  two pixels. The patch follows angrylion, without hardware confirmation. With
  a combiner that reads TEXEL1, the next pixel's texel keeps the current
  pixel's LOD tile, where angrylion uses the next pixel's. Upscaled rendering
  is untested. A survey of owned retail images found 1-cycle LOD in 10 of 108.
  The patch grows the shader bank by under 2%. The MIT
  [unanswered RDRAM patch](../crates/pinch64-rdp/generated/vi-unanswered-rdram.patch)
  ([#39](https://github.com/boburning/pinch64/issues/39)) applies last.
  Upstream's `extract_vram.comp` masks each VI fetch address with the
  installed RDRAM size, so a frame above the end shows a mirror of
  installed memory. The VI fetch address is 24 bits, and no chip answers
  above the installed RDRAM, which reads zero, as for an uncached CPU load
  ([RI revision 5302](https://n64brew.dev/wiki/RDRAM_Interface?oldid=5302)).
  angrylion-rdp-plus's `rdram_read_idx16` and `rdram_read_idx32` mask to 24
  bits and return zero above the installed size, with zero coverage. The
  patch does the same for color and hidden coverage. Filter neighbors past
  the end read zero too: the line below a frame that ends at the top of RDRAM
  changes with the dither or antialiasing filter. The shader assumes the
  installed chips start at zero, as after the standard IPL3 configuration,
  rather than following the RI's chip selection. Upscaled extraction applies
  the same test to the native address but is untested. MLB Featuring Ken
  Griffey Jr. points VI_ORIGIN up to 16 MiB for a few fields during a
  transition, where hardware is inferred to show black; no console capture
  confirms it. RDP accesses keep upstream's mask. Remove the patch if
  upstream reads zero there. The
  [generated bank record](../crates/pinch64-rdp/generated/README.md) gives
  the current hash. `build.rs` stages the export's `parallel-rdp/` files in
  `OUT_DIR` with the committed bank, because upstream includes it relative
  to each source file. Earlier replacement with `#error` verified that the
  export's bank is unused.

  Granite pins SPIRV-Tools at `199038f10cbe56bf7cbfeb5472eb0a25af2f09f5`.
  The generator applies the
  [storage-only constants patch](../crates/pinch64-rdp/generated/spirv-tools-storage-only-constants.patch)
  from [SPIRV-Tools #6990](https://github.com/KhronosGroup/SPIRV-Tools/pull/6990).
  It prevents the optimizer from replacing legal storage conversions with
  constants that need a shader arithmetic capability. The pinned API
  checks 16-bit float types by width, as its validator does. The
  [patch's license](../crates/pinch64-rdp/generated/LICENSE-SPIRV-Tools)
  accompanies the patch source.

  Set `Pinch64ShaderInputs` to the absolute path of
  `crates/pinch64-rdp/generated` in this checkout, then reproduce the bank
  from a disposable directory.

  ```sh
  git clone https://github.com/Themaister/parallel-rdp
  git -C parallel-rdp checkout 1cecd042b2619bc505c12bfdc713808386f2b54d
  git -C parallel-rdp submodule update --init --recursive
  git -C parallel-rdp apply --whitespace=error-all "$Pinch64ShaderInputs/binning-start-x.patch"
  git -C parallel-rdp apply --whitespace=error-all "$Pinch64ShaderInputs/cycle1-texel1.patch"
  git -C parallel-rdp apply --whitespace=error-all "$Pinch64ShaderInputs/vi-deinterlace-rounding.patch"
  git -C parallel-rdp apply --whitespace=error-all "$Pinch64ShaderInputs/one-cycle-lod.patch"
  git -C parallel-rdp apply --whitespace=error-all "$Pinch64ShaderInputs/vi-unanswered-rdram.patch"
  git -C parallel-rdp/Granite/third_party/spirv-tools apply --whitespace=error-all \
    "$Pinch64ShaderInputs/spirv-tools-storage-only-constants.patch"
  cmake -S parallel-rdp -B build -DCMAKE_BUILD_TYPE=Release \
    -DCMAKE_POLICY_VERSION_MINIMUM=3.5 '-DCMAKE_CXX_FLAGS=-include cstdint'
  cmake --build build --target slangmosh --parallel
  (cd parallel-rdp && ../build/Granite/slangmosh/slangmosh --strip -O \
    --namespace RDP parallel-rdp/shaders/slangmosh.json --output ../slangmosh.hpp)
  sha256sum slangmosh.hpp
  ```

  The SPIR-V comes from Granite's pinned glslang and SPIRV-Tools. The
  original regenerated bank (SHA-256
  `16d1f6c503980077dbbe5baadcaa18659a7cd6e60e56fffa6d490a467a47bf60`)
  was reproduced with CMake 4.2.3 and GCC 15.2.0.
  The opt-in Android [storage32 bank](../crates/pinch64-rdp/generated/README.md#android-storage32)
  adds one shader patch to the same pinned generator inputs. Its source
  record covers the Joey64 adaptations and notices. It uses a matching
  [native layout patch](../crates/pinch64-rdp/native/storage32.patch).
  The [developer comparison](../crates/pinch64-rdp/generated/README.md#android-developer-comparison)
  adds a shader patch on top of storage32 and uses the same notices.
  Rebuild and compare the headers when updating the generator or shaders.
- **Licenses.** paraLLEl-RDP and the Granite subset (`vulkan/`, `util/`) are MIT;
  Volk is MIT and the Khronos headers are Apache-2.0. Notices stay with their
  source in the submodule, beside the selected Volk files in
  `crates/pinch64-rdp/native/volk/`, and beside the committed shader bank in
  `crates/pinch64-rdp/generated/`. The
  [Linux libretro package](../tools/package/README.md) carries those notices
  with the redistributed core. On Android the statically linked libc++ and
  libc++abi (Apache-2.0 WITH LLVM-exception, with legacy MIT/UIUC portions)
  need their NDK `NOTICE.toolchain` entries in any Android package.
- **Build.** `cc` compiles C++17 (C for volk), with upstream warnings suppressed
  and `VK_USE_PLATFORM_WIN32_KHR` on Windows as `config.mk` specifies. Linux
  links `pthread` and `dl`. Android links the NDK's `c++_static` and `c++abi`
  and nothing else, because Bionic has no separate pthread library and the
  standard library links libdl and liblog. A module that already links
  `c++_shared` sets `CXXSTDLIB=c++_shared` instead
  ([Android cross-build check](../crates/pinch64-libretro/README.md#android-cross-build-check)). Built with GCC 15.2.0 and binutils 2.46 on Ubuntu
  26.04 x86-64 (about 30 s on 16 threads).
- **Pin updates.** A submodule bump (manual or Renovate) must regenerate
  `generated/slangmosh.hpp` with the procedure above at the new upstream and
  Granite revisions, removing the binning patch once the selected source covers
  its regression. Drop the optimizer patch when the selected generator
  incorporates SPIRV-Tools #6990. Compare regenerated modules and
  reflection, and validate the whole bank under the Vulkan 1.1 rules. Update
  the revisions, hashes and license inventory, rerun the
  fixtures in both RDRAM modes, and reassess the integration constraints and
  evidence gaps below. Re-derive `WriteTargets` in
  `pinch64-host/src/render.rs` from every upstream RDRAM/hidden-RDRAM writer,
  deduced height, address indexing and wrap. Release builds cannot detect a
  wrong readback bound. Run the rendered debug tests, which check that bound
  on every submission, both with imported RDRAM and with
  `PARALLEL_RDP_ALLOW_EXTERNAL_HOST=0`.
- **Runtime.** volk opens the system Vulkan loader. Upstream requires Vulkan 1.1,
  8/16-bit storage and, for zero-copy RDRAM, `VK_EXT_external_memory_host`;
  upstream mirrors RDRAM in device memory when import is unavailable,
  including when the allocation cannot meet the device's alignment.
  `DeviceInfo::rdram_imported` reports the mode upstream actually chose: imported
  only when its RDRAM mapping is the crate's own allocation.
  [Vulkan permits a different mapped address](https://docs.vulkan.org/spec/latest/appendices/extensions.html#VK_EXT_external_memory_host).
  The [import patch](../crates/pinch64-rdp/native/imported-address.patch)
  releases that mapping before binding and selects the existing mirror path.
  Granite's host import also allocates outside its heap accounting but
  subtracts the allocation on release. The patch charges the import once
  under the memory lock and uses the matching release on every failure
  path. Otherwise each processor replacement subtracts another RDRAM
  allocation from the retained device's tracked usage. Remove these changes
  when upstream guarantees the caller's mapping or an equivalent fallback
  and balances import accounting through retirement. See the
  [capability and selection strategy](GRAPHICS_STRATEGY.md#capability-and-automatic-selection)
  for the runtime profile and remaining qualification under #8.
- **Creation flags.** The shim sets `COMMAND_PROCESSOR_FLAG_HOST_VISIBLE_HIDDEN_RDRAM_BIT`
  and `COMMAND_PROCESSOR_FLAG_HOST_VISIBLE_TMEM_BIT` so hidden RDRAM and TMEM can
  be read, and hidden RDRAM written. Each moves its buffer from
  `BufferDomain::Device` to host-visible memory, preferring coherent memory. Rasterization and depth/blend read TMEM from that buffer, so on a
  discrete GPU this may cost performance; it is unmeasured, and lavapipe cannot
  show it (its device memory is host-mappable even without the flag, so the
  fixtures pass either way). Whether the product path keeps these flags, or
  enables them only for diagnostics and snapshot materialization, is an M3-04
  measurement and decision.
- **Boundary.** `native/shim.cpp` exposes a status-returning C ABI and catches
  every C++ exception. `Rdp` owns the Vulkan context, the processor and the
  RDRAM allocation. RDRAM host access requires `&mut Rdp` and first retires all
  submitted work through upstream's timeline, so no host borrow overlaps a GPU
  or coherency-thread write. Commands are length-checked from their opcode
  before crossing the boundary, because upstream reads the length the opcode
  implies. Upstream reuses opcodes 0x01–0x04, which N64brew lists as guest NOPs,
  for host meta-operations (timeline signal, flush, idle, quirks). Forwarding
  them let a guest word forge completion, so host access raced GPU writes, or stop
  the timeline worker, so access deadlocked. Documented NOPs are therefore
  accepted and dropped, and the shim rejects any opcode below 0x08. Destruction
  idles the device before RDRAM is freed. Each scanout ends a Granite frame
  context (`begin_frame_context`). A cartridge request that publishes RDP effects
  and returns without a field also rotates the context without scanning out,
  and so does the host after 256 publications without a scanout. The
  renderer also rotates after 512 render passes since the last rotation (see
  the render-pass budget above), even inside one capture. The budget is
  meant to stay above what ordinary fields submit, so that frame contexts do
  not start per pass. That is not yet measured on real games.
  In normal execution, rotation lets Granite recycle command pools and staging
  memory and destroy released objects. The shim calls `Device::wait_idle` during
  destruction to retire the remaining resources, and the drain above before
  a rebuild.
  Renderer creation is serialized while Volk fills the instance and device
  tables. Runtime dispatch and teardown use the tables owned by each context.

**Local evidence (2026-12-07).** The [initial renderer qualification record](https://github.com/boburning/pinch64/blob/709df5c37ed1aa3580ea7b4d06d31448795d6403/docs/DEPENDENCIES.md#parallel-rdp-integration)
preserves the exact fixture expectations, comparator results, negative controls
and their scope. The first local runs used WSL2, Ubuntu 26.04 and Mesa 26.0.8
lavapipe, with both imported RDRAM and forced mirroring. `Required` exercises
both selections on Ubuntu 24.04 and logs the actual device and memory mode.

**Reused upstream facilities.** Evaluated by building upstream `1cecd04` with its
own CMake and submodules (Granite `cf71dee71fb00110749a9a3fcbd87b0297e49b6a`,
angrylion-rdp-plus `31bdb1f0a79dd726017a38432540c6b5db0fa117`) in a
disposable tree:

```sh
cmake -S parallel-rdp -B build -DCMAKE_BUILD_TYPE=Release \
  -DCMAKE_POLICY_VERSION_MINIMUM=3.5 '-DCMAKE_CXX_FLAGS=-include cstdint'
cmake --build build --parallel 14
ctest --test-dir build -j12 --timeout 1800
```

CMake 4.2.3 rejects a pinned Granite third-party project's minimum version
without the policy override, and GCC 15 rejects Granite's
`util/compile_time_hash.hpp` without `<cstdint>`. Neither affects the
standalone subset Pinch64 compiles.

- `ctest` ran all 255 registered suites on the lavapipe device above and all
  passed in 774 s: 231 `rdp-conformance` suites and 24 `vi-conformance` suites.
  `rdp-conformance` generates command streams and requires bit-exact RDRAM and
  hidden RDRAM against angrylion-rdp-plus; `vi-conformance` compares scanout
  images. That build defines `PARALLEL_RDP_SHADER_DIR` and compiles the GLSL at
  run time through Granite's shader manager. It therefore did not execute the
  baked bank that Pinch64 compiles in. Both come from the same GLSL and Granite
  revision at the same optimization level (Granite's default
  `GRANITE_SHADER_COMPILER_OPTIMIZE`), but the runtime path keeps the debug
  information that the bank's `--strip` removes, so its SPIR-V still differs.
  The run qualifies upstream's sources on this device, not Pinch64's SPIR-V or
  behavior. The regenerated bank also differs from the export's previous bank
  in executed SPIR-V, not only in header layout: the export's modules kept debug
  names and their sizes differ. The change is qualified by the Pinch64 fixtures.

- `rdp-validate-dump` and `rdp-replayer` replay the upstream dump format, which
  records RDRAM and hidden-RDRAM updates, RDP commands, VI register writes, frame
  ends and full syncs. Setting `PARALLEL_RDP_DUMP_PATH` makes the compiled
  `CommandProcessor` write such a dump. This is the starting point for
  Pinch64 capture/replay fixtures. The repeated-readback test compares
  dumps from an authored three-field sequence. Game-derived dumps remain
  private.
- Upstream agreement with angrylion-rdp-plus is comparator evidence, not
  hardware evidence. Its README lists intentional deviations from that
  reference.

**Integration constraints.**

The [cartridge host session](ARCHITECTURE.md#cartridge-host-session) owns the
current mirroring, readback and renderer-restore description. The
[DPC and hidden-RDRAM contract](ARCHITECTURE.md#mi-and-dpc) owns guest state,
submission completion and visibility. Keep those descriptions current when
the integration changes. The [host-completion proposal](https://github.com/boburning/pinch64/issues/30#issuecomment-7522159511)
records the integration background.

- *State API.* Upstream keeps RDP state inside `CommandProcessor` without a
  serialization API. Reassess the linked state capture and reconstruction
  when updating upstream.
- *Timing.* Upstream completion is a host timeline. Guest-visible DP progress and
  interrupt timing must come from the machine's deterministic clock.
- *Environment.* The compiled code reads `PARALLEL_RDP_*` variables (dump path,
  external-memory import, single-threaded command processing, ubershaders,
  small types, subgroups, benchmarking), `RDP_DEBUG*` and `VI_DEBUG*`, and
  Granite's `GRANITE_VULKAN_DEVICE_INDEX`, `GRANITE_VULKAN_NO_VALIDATION` and
  `GRANITE_VULKAN_LIBRARY`, which names a library to `dlopen` as the loader.
  A session must control or record them.

**Remaining evidence gaps.**

- *Inherited, unverified VI behavior.* N64brew says the screen "remains blanked
  for several pixels" after H_START, even in REPLICATE mode, without a count.
  Upstream blanks the first 8 and last 7 pixels of an active window inside its
  canvas. It also still draws the first TYPE 0 frame after a visible one, which
  N64brew does not describe. The fixtures leave the counts and that frame
  unasserted; a steady TYPE 0 frame returned no image (0×0). N64brew also
  leaves the 5-to-8-bit expansion undocumented; lavapipe output showed a left
  shift with zero low bits (5-bit `[1,2,1]` → `[8,16,8]`), which is not
  asserted.
- *Documentation conflicts.* N64brew rev. 5947 says FILL ignores fractional bits
  and also that the lower-right corner rounds up. Upstream truncates
  (lower-right 22.25 and 8.5 filled through 22 and 8). The page also gives
  conflicting lower-edge rules for Set Scissor and Fill Rectangle in FILL/COPY.
  Neither case is asserted. Hidden-RDRAM writes in FILL mode are undocumented
  there and also unasserted.
- *Host-visible buffers.* See the creation-flag note above; readback on a
  device-local GPU buffer is unverified.

**Current fixture coverage.** The [renderer tests](../crates/pinch64-rdp/tests)
own their format, pixel, memory and command expectations. The
[cartridge integration tests](../crates/pinch64-host/tests/cartridge.rs)
exercise renderer continuation, including RDP/VI dithering ([#544](https://github.com/boburning/pinch64/pull/544)),
and ordered draw publication ([#545](https://github.com/boburning/pinch64/pull/545)).
The [negative-X binning fixture](../crates/pinch64-rdp/tests/binning.rs) checks
the current shader backport ([#554](https://github.com/boburning/pinch64/pull/554)).
Use the [renderer fixture commands](DEVELOPMENT.md#parallel-rdp-fixtures) and
[M3-04](https://github.com/boburning/pinch64/issues/8) for actual device scope.

## Planned adoption

Use [Decisions](DECISIONS.md#register) for approved technology choices and
the [implementation plan](IMPLEMENTATION_PLAN.md#7-milestone-roadmap-and-work-packages)
for staged qualification. The [adopted inputs](#adopted-inputs) and
[versions and patches](#versions-provenance-and-patches) describe what the
repository actually consumes. For a candidate, start with the requirement and
evidence below.

## Candidates at their first use

The [multiplayer candidate evaluation](MULTIPLAYER_RESEARCH.md#networking-and-rollback-candidates)
covers GGRS/GGPO, Quinn, Matchbox/WebRTC and relay components. M6-03/04/05
own bounded adoption decisions for their slices using this guide. Existing
libretro frontends own networking for the M4-06 input-sync route.

The December 7, 2026 audit identified these reuse opportunities. They are
candidates, not a mandatory package list or fixed-version inventory. Recheck
current releases, maintenance, features, and compatibility at adoption.

| Need | Candidate or existing facility | Boundary and limit |
| --- | --- | --- |
| Commands and structured evidence | Clap; Serde/serde_json (adopted in M0-04; see [adopted inputs](#adopted-inputs)) | Command package and typed result/manifests. Define stable consumed schemas; do not grow a custom parser or report encoder unnecessarily. |
| Errors, identity, observation | thiserror; BLAKE3; tracing | Add where useful. Preserve explicit guest outcomes, canonical bytes for digests, and bounded host logging separate from deterministic guest records. |
| Compact snapshots | Postcard 1.2.0, adopted for persistent snapshots (D31; see the [Cargo graph](#cargo-graph)) | Bincode is unmaintained; Postcard's defaults selected an older heapless, so only `alloc` is enabled. The codec does not define compatibility: the core's source fingerprint refuses states from other builds, a CRC-32 trailer refuses damaged bytes, and decoding is bounded by the input. Floats are encoded as their bits. |
| Standalone save replacement | The Rust player service uses `SaveHistory::write` and the SDL diagnostic uses `write_state`. Both call the host’s `publish_state_file`. We evaluated and deferred atomic-write-file. | M4-03 qualifies ownership, durability and recovery across both callers and their filesystems. The player service locks cartridge saves, cartridge clocks and Controller Paks separately. For ordinary save writes on local Linux and Windows storage, both [lock the destination](../crates/pinch64-desktop/README.md#cartridges) from comparison through publication. The [atomic-write-file 0.3.1](https://docs.rs/atomic-write-file/0.3.1/atomic_write_file/) trial (#36, Dec 2026) passed the desktop save, Pak and symlink tests. A failed commit left a temporary file behind, and the candidate added native/transitive inputs. Reassess a maintained facility when reproduced failure, temporary-file lifetime, or platform semantics justify changing the shared writer. |
| CPU floating-point reference | Berkeley SoftFloat/TestFloat; rustc_apfloat evaluation | Bounded M2 COP1 comparison/slow-path investigation. Check operation coverage, guest NaN/rounding/flag behavior, and instance state. These do not replace RSP vector semantics or require all runtime arithmetic in software. |
| Focused testing and measurement | cargo test first; Proptest, cargo-fuzz, Criterion, or another tool at an actual need | Reuse generation/shrinking/benchmarks instead of custom frameworks. Preserve minimized regression inputs and independent expectations. Keep specialist toolchains separate when appropriate. |
| Rollback session scheduler and peer protocol | [GGRS 0.13.0](../tools/ggrs-trial/README.md) (MIT OR Apache-2.0), trialled outside the workspace (Dec 2026). Adoption is deferred; see [the decision](MULTIPLAYER.md#ggrs-trial). | It schedules about as many saves, loads and advances as the in-repo rollback reference, and every trial layout matched the plain run. It brings `instant` 0.1 (RUSTSEC-2024-0384, BSD-3-Clause, not on the allow list) and `bincode` 1.3 (RUSTSEC-2025-0141), both unmaintained. Each save needs a checksum before GGRS knows which states it will check. Recheck when standalone rooms need a peer protocol. |
| Standalone session transport | [Quinn 0.11.12](../tools/quic-trial/README.md) (MIT OR Apache-2.0), adopted by `pinch64-room` (Dec 2026) after [the trial](MULTIPLAYER.md#quic-trial); see the [Cargo graph](#cargo-graph). | QUIC gives one encrypted link with an ordered stream for setup and datagrams for inputs, connection timeouts and close reasons. The trial matched plain runs under loss, reordering and malformed datagrams with two to four peers. TLS provider: `aws-lc-rs` rather than `ring`, which rustls 0.23.48 deprecated for lacking post-quantum key exchange and whose last release was March 2025. On Linux x86-64 the choice adds four crates and about 15 seconds to a clean release build. On Windows the `aws-lc-sys` build script names sources by their 8.3 paths, which [the player package](../crates/pinch64-package/src/runtime/desktop.rs) trims. Recheck when an Android build uses it: `aws-lc-sys` compiles C and assembly there. |
| Rooms on the local network | [mdns-sd 0.23.1](https://github.com/keepsimple1/mdns-sd) (MIT OR Apache-2.0), adopted by `pinch64-room` (Dec 2026); see the [Cargo graph](#cargo-graph). | Standard DNS-SD in safe Rust with a thread of its own, no system service, and a choice of interface. It adds five packages. Not chosen: `zeroconf` needs Avahi or Bonjour installed, `libmdns` only announces, `simple-mdns` and `searchlight` have little use, and a broadcast of our own would need its own handling of interfaces, repeats and expiry. |
| BPS patches | `pinch64_host::patch`, written from the public-domain BPS specification (Dec 2026) | Evaluated at first use: `flips` 0.2.1 (GPL-3.0 bindings to C++ Flips, unchanged since 2020), `xps-rs` 0.1.0 (one release inside another application), `formatkit-patch` 0.2.5 (25 releases in a month, little use) and `rom-weaver-patches` 0.28.0 (AGPL-3.0). None offered a maintained, bounded decoder worth a new input for a format of four actions. Reassess when UPS, VCDIFF or patch creation is needed. |
| Host audio queue | Existing host queue; rtrb only for a demonstrated SPSC gap | Preserve ownership and bounded full/empty/lifecycle behavior; avoid a second audio stack or a custom lock-free buffer. |
| Hardware-table consistency | [Catalog reader](../crates/pinch64-catalog-check/src/hardware.rs) and [save and rumble verifiers](../crates/pinch64-catalog-check/src/ares.rs) use `syn` to parse selected Rust constants and lookup patterns without executing input code. | M4-01 [#34](https://github.com/boburning/pinch64/issues/34) retains these constrained readers until repeated maintenance/drift or another real consumer justifies a shared structured source. Trial one table; require identical hardware choices, rejection of malformed/unsupported records and preserved source fingerprints/notices. Keep one editable authority and existing checks; stop if migration and generator upkeep outweigh demonstrated value. |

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

### COP1 reference-helper evaluation

Use Berkeley SoftFloat/TestFloat as an external IEEE arithmetic comparator.
Defer a runtime dependency until the first COP1 arithmetic slice exercises
FCR31 and checks the guest result and exception independently. Keep
`rustc_apfloat` under consideration for operations it covers. Its direct
rounding argument and returned status fit instance-owned state, and its
current `Float` API lacks square root. SoftFloat provides binary32 and
binary64 square root and signed conversions. Its rounding, tininess and
exception status are C globals in the evaluated build. `THREAD_LOCAL`
can make those fields thread-local, which still shares state between guest
machines on the same thread. A runtime integration would need to set the
controls and reset/capture status for every call with explicit ownership.
Neither helper entered Pinch64's dependency graph during this evaluation.

Evaluated inputs on Linux x86_64:

- Berkeley [SoftFloat 3e](https://github.com/ucb-bar/berkeley-softfloat-3/tree/7ba7965422693f5f45b41378481f25916673d3b1) and
  [TestFloat 3e](https://github.com/ucb-bar/berkeley-testfloat-3/tree/a9c849f1b0eb0264b626d9686ffae167d996e3be).
  Built the C static library using upstream `build/Linux-x86_64-GCC` with
  `SPECIALIZE_TYPE=8086-SSE` and TestFloat's `testsoftfloat` target with
  `SOFTFLOAT_DIR` pointing to that exact tree.
- [`rustc_apfloat`](https://crates.io/crates/rustc_apfloat/0.2.3+llvm-462a31f5a5ab)
  `0.2.3+llvm-462a31f5a5ab`, crate SHA-256
  `486c2179b4796f65bfe2ee33679acf0927ac83ecf583ad6c91c3b4570911b9ad`.
  The scratch Cargo lock selected `bitflags 2.13.2` and `smallvec 1.16.6`.
  It ran with the repository-pinned Rust 1.100.1 toolchain.

`testsoftfloat -seed 1 -level 1 -rnear_even -tininessafter -exact OP`
reported no errors under the default comparison rules for `f32_sqrt` (600 cases), `f64_sqrt` (768), `f32_add` (46,464),
`f64_div` (46,464), `f32_to_i32` (600) and `f64_to_i64` (768). These
rules tolerate differences in NaN encodings and allowed invalid integer
results. `-exact` requests Inexact reporting for integer conversion.

The directed probes used raw IEEE encodings and the corresponding
SoftFloat operations, setting `softfloat_detectTininess` to
`softfloat_tininess_afterRounding` and clearing `softfloat_exceptionFlags`
before each call. The Rust probes used `Single::from_bits`,
`add_r`/`mul_r`/`div_r` and `to_i128_r(32, round, ...)`. The table gives
each helper's resulting bits and translates its status bits to names.
Inputs are binary32 except for the marked binary64 case. Rounding is
nearest-even unless specified. Integer outputs are shown as 32-bit words.

| Operation and inputs (hex) | SoftFloat | rustc_apfloat |
| --- | --- | --- |
| Add `3f800000, 33800000` | `3f800000`, inexact | same |
| Same sum, toward positive | `3f800001`, inexact | same |
| Add `bf800000, b3800000`, toward negative | `bf800001`, inexact | same |
| Add `3f800000, 33800000`, toward zero | `3f800000`, inexact | same |
| Square root of `40000000` | `3fb504f3`, inexact | no API |
| Square root of `4000000000000000` (binary64) | `3ff6a09e667f3bcd`, inexact | no API |
| Divide `3f800000, 00000000` | `7f800000`, division by zero | same |
| Add `7f800001, 3f800000` | `7fc00001`, invalid | same |
| Add `7fc00001, 3f800000` | `7fc00001`, no status | same |
| Add `00000001, 00000000` | `00000001`, no status | same |
| Multiply `00800000, 3f000000` | `00400000`, no status | same |
| Convert `3fc00000` to signed word | `00000002`, inexact | same |
| Convert `4f000000` to signed word | `80000000`, invalid | `7fffffff`, invalid |

The halfway sum follows from `1 + 2^-24`, whose nearest-even neighbor
is 1. Signed rounding and the 1.5-to-2 conversion follow the same rules.
The guest exception expectations come from NEC VR4300 User's Manual
U10504EJ7V0UM00 §§7.2.4, 7.3, 8.2 and B.1.5, especially Tables 7-2,
7-3, 8-1 and 8-2. Guest FCR31 rounds nearest-even, toward zero, toward positive or
toward negative for RM bits 00 through 11, respectively. For both square-root results, the squared midpoints to the immediately
adjacent representable values bracket 2, and squaring the reported result
does not produce 2 exactly. These are documented and arithmetic expectations.
Hardware measurements remain outstanding.

- VR4300 treats the leading fraction bit as signaling when set, the
  reverse of the evaluated helpers. For the two ADD inputs above, the first
  NaN is quiet and takes Unimplemented Operation (E), and the second is
  signaling and raises Invalid (V). With V enabled the destination is
  preserved. With V disabled the guest supplies a legacy quiet NaN.
  Establish the exact default payload before qualifying a value comparison.
  Compare and transfer each need their own rules.
- A subnormal arithmetic input takes E. The exact tiny multiplication
  result above takes E with FS clear or when either Underflow or
  Inexact is enabled. With FS set and both enables clear it flushes to positive zero for nearest-even and to
  minimum positive normal for rounding toward positive. The flush records
  both Underflow and Inexact even though the helpers deliver an exact
  subnormal with no status.
- Integer overflow conversion takes E and preserves the destination.
  The helper return values for invalid conversions are discarded. Check the
  conversion's guest-specific range and instruction rounding mode before
  adopting helper status or writing the destination.
- Store rounding, FS, enables, current causes and sticky flags with the
  guest machine. Translate helper exceptions by meaning and apply guest
  operation rules. Computational and conversion operations that update
  Cause replace it with the current operation's exceptions. MOV, loads,
  stores and FPR data transfers preserve Cause. CTC1 can write Cause and
  Flags and can trigger an exception. Disabled exceptions accumulate in
  Flags. Enabled exceptions preserve the destination and take a guest
  exception. When an operation raises E, it clears the other Cause bits and
  takes a guest exception. E has no enable or sticky flag. Include the raw
  FPR and control bits in guest snapshots when their implementation arrives.


### First COP1 numerical runtime use

The binary32 and binary64 ADD/SUB paths adopt the evaluated
`rustc_apfloat` 0.2.3+llvm-462a31f5a5ab in `pinch64-core`. They use
`Single`, `Double`, `Quad`, the `Float`/conversion interfaces, and
per-call `Round` and `Status`. The Apache-2.0 with LLVM exception
crate uses no native compiler input. Its Rust build script validates
source revision metadata. SoftFloat remains an external comparator.

The guest supplies operand classification, NaN results, rounding mode,
exception mapping and denormal flush rules. APFloat matches SoftFloat
result bits in all 48 directed overflow-boundary probes, but reports
only Inexact for eight cases that saturate to the largest finite
result and require Overflow. The saturation path checks the same sum
after exact promotion to the upstream Quad type. Its wider exponent
range retains the target limit. Toward-zero rounding cannot carry a
result across the exactly representable limit. The corrected status
matches all 48 SoftFloat probes, including cases below the limit.
That initial range check ran when APFloat reported Inexact and
returned the largest finite magnitude. See the scoped evidence in
[M2-01](https://github.com/boburning/pinch64/issues/26#issuecomment-7501599587).

MUL/DIV extend the same APFloat use to multiplication and division.
Additional SoftFloat probes contain 72 result and flag combinations.
Ten raw status differences cover finite directed overflow and tiny
values packed to minimum normal. For an inexact result at either
finite boundary, the reference repeats the operation with APFloat's
public `IeeeFloat` configuration using the original significand
precision and a 15-bit exponent. All binary32/binary64 finite input
conversions are exact. That exponent range covers their finite
arithmetic results without clipping the target boundary. The extended
result supplies the missing status using the same rounding mode.
All 72 boundary probes match the pinned SoftFloat flags after the
range check. No runtime dependency changed.

COP1 precision conversion reuses APFloat's `FloatConvert::convert_r`. In 240
boundary comparisons with pinned Berkeley SoftFloat, raw numeric values
matched and 22 inexact finite-endpoint statuses differed. Twelve
directed overflows saturated at the largest finite value and ten tiny
results packed to minimum normal. Narrowing uses the same conditional
range check as arithmetic, converting again with binary32 significand
precision and the wider exponent range. It matches all 240 SoftFloat
values and flags after the check. Widening is exact for the covered
finite nonzero inputs.

Floating-point to fixed-point conversion reuses APFloat's
`Float::to_i128_r` with the requested signed width and rounding mode.
In 288 exact probes against the pinned Berkeley SoftFloat build, both
helpers agreed on Inexact, Invalid status and each valid integer result.
The probes include ties, signed zero, tiny values, NaN, infinities and
both signed endpoints in each width. The guest source policy runs before
this conversion and maps invalid rounded results to E. Guest-specific
NaN, subnormal and long-range restrictions come from the VR4300 sources
cited in the architecture guide.

Fixed-point to floating-point conversion reuses APFloat's `Float::from_i128_r`
with the selected single or double precision and FCSR rounding mode.
The helper matched raw result bits and Inexact status from the pinned
SoftFloat build on all 392 numeric cases. They cover signed word and
long inputs, ties at 2^24 and 2^53, and both sides of the 2^55 cutoff.
The VR4300 word extraction, signed long source range, and exception
behavior remain guest policy. The comparison includes full-width
integer inputs the guest rejects before calling APFloat.

For SQRT.S/D, evaluate [ieee-apsqrt](https://crates.io/crates/ieee-apsqrt/0.1.1) 0.1.1 alongside the standard-library
u128::isqrt and the pinned SoftFloat comparator. The exact crate
SHA-256 is `4328941c554aaeea28ca420cd1f10e932fa38874faf8c75e3ed184c64c5c6cec`. Its only dependency is rustc_apfloat. Its accurate
path uses widened Newton iteration with a hard iteration cap that
panics on exhaustion. Both that path and the integer approach matched
all 53,184 pinned SoftFloat normal-input results and Inexact statuses
across both widths and all four guest rounding modes. The cases cover
every normal operand exponent at the significand endpoints and
neighboring values, plus seeded interior inputs.

The core uses u128::isqrt with exact scaling and remainder. Binary64
needs at most 106 bits. For floor root q the squared midpoint is
q² + q + 1/4, so an integer radicand has no rounding tie. The remainder
determines nearest rounding and Inexact, while the guest class checks
handle NaNs, negative values and subnormal operands. This uses the
standard library without a new dependency or an iteration cap in the
core. SoftFloat and ieee-apsqrt stay outside the runtime graph.

### IPL2 bootcode checksum

The cartridge inspection path adapts the MIT-licensed
[jago85/PifChecksum](https://github.com/jago85/PifChecksum/tree/9cceba3b390191a3ffb2251f16aecbe456215409)
algorithm. Attribution and the license are in `ipl2_checksum.rs`.
The upstream C CLI matched the documented CIC 6102/7101 value on the
pinned libdragon compat, dev and prod IPL3 images. GCC's undefined
behavior sanitizer rejected a rotate encoded with a shift of 32.
The C implementation also reads one unused word past IPL3 on the final
iteration. The Rust adaptation uses explicit unsigned rotations, wrapping
arithmetic and a fixed IPL3 slice. It adds no external build input.
A scratch C comparison with these behaviors defined produced independent
fixtures for the normalized image, both IPL3 boundaries and distinct seeds.

[Decompollaborate/ipl3checksum](https://github.com/Decompollaborate/ipl3checksum/tree/b27adddf5f8d474be3aca4deb924ddd87dc2355e)
uses original bootcode fingerprints and computes cartridge header CRC1/CRC2.
The library could not identify the pinned libdragon bootcode, and the
header checksum requires the payload through offset `0x100fff`.
The six-byte IPL2 check serves a different boot step over the IPL3 area.
The ipl3checksum Python package 1.3.1 supplied the expected header
checksums in the core's tests. No code was taken from it: `cartridge.rs`
computes the 6102/7101 sum and was checked against the IPL3 loop in
[PeterLemon's disassembly](https://github.com/PeterLemon/N64/blob/master/BOOTCODE/BOOTCODE.asm).

### IPL2 IMEM residue (owner-approved firmware exception)

The cold IPL3 handoff writes eight 32-bit words to SP IMEM `0x04001000`
(32 bytes). They are the first eight instructions of the PIF ROM's IPL2,
which IPL1 copies to IMEM and which stay there when IPL2 enters IPL3. The
CIC-6105/7105 IPL3 XORs them into its RSP stage as a decryption key, so
without them all 19 owned 6105/7105 images run still-encrypted RSP code.
They are firmware bytes, an exception to the
[firmware rule](#research-data-and-generated-artifacts). The owner approved
embedding them on December 9, 2026 (#27), as the smallest functional key
other emulators also ship. `IPL2_IMEM_RESIDUE` takes the values from
[mupen64plus bootrom_hle.c](https://github.com/mupen64plus/mupen64plus-core/blob/eb403312affbf1e17ad3338367e9a998b2dc90a0/src/device/pif/bootrom_hle.c)
at `eb403312affbf1e17ad3338367e9a998b2dc90a0` ("required by CIC x105";
file copyright 2016 Bobby Smiles, GPL-2.0-or-later). The bytes themselves
are PIF ROM content included under the owner's approval, not under
mupen64plus's license. No other PIF ROM bytes are included, and
Pinch64 still needs no firmware file.

### RSP upstream reuse evaluation

Use the paraLLEl-RSP runner and selected vector helpers as external
comparators, with separately derived expected values. Defer integrating the
Lightning backend into Pinch64. Its current standalone entry points cannot
bound guest work at the machine's scheduled observation points. Continue
with a scalar reference slice over canonical SP local memory. Native
integration needs a return before a scheduled event, a preserved live slot,
delegated ordered DMA/status effects, and restore without retaining native
code or pointers in guest state. The [bounded integration spike](#bounded-integration-spike)
records which of these a local patch supplied and the M2-03 decision.

Evaluated [paraLLEl-RSP](https://github.com/libretro/parallel-rsp/tree/9ab776a2ce28899769c4f911403234cac62fc799)
commit `9ab776a2ce28899769c4f911403234cac62fc799` (codeload archive SHA-256
`e03ad7e3277a9f763aab0aff86da350cf93fecb66ef7f616298d84755fa6275d`).
Built on Linux x86_64 with CMake 3.31.6, GCC/G++ 14.2.0, GNU binutils 2.44
and glibc 2.41. Use the upstream CMake targets in a disposable tree:

```sh
cmake -S parallel-rsp -B build -DCMAKE_BUILD_TYPE=Release \
  -DPARALLEL_RSP_DEBUG_JIT=OFF -DPARALLEL_RSP_TESTS=OFF
cmake --build build --target rsp-runner rsp-vu-fuzzer --parallel 4
cmake -S parallel-rsp -B build-debug -DCMAKE_BUILD_TYPE=Release \
  -DPARALLEL_RSP_DEBUG_JIT=ON -DPARALLEL_RSP_TESTS=OFF
cmake --build build-debug --target rsp-runner --parallel 4
```

The runner consumes big-endian DMEM and IMEM words. On the debug build
it compares the returned PC, scalar and COP0 registers, DMEM and its
CP2 representation across the Lightning backend and debug C JIT.
The debug path generates C at runtime, invokes host GCC to compile temporary
shared objects, and loads them with `dlopen`/`dlsym`. This requires the host
compiler and temporary filesystem during execution. The paths share vector
helpers. One authored case used a zero DMEM word
and these IMEM words, starting at PC zero:

```text
24010005 10000002 24210007 24210063 ac010000 0000000d
```

The taken BEQ executes the increment by 7 in its slot, skips the increment
by 99, stores 12 to DMEM word zero and reaches BREAK. Both paths reported
r1 = 12 and PC `0x018` and the debug comparison passed. An external probe
of the same C++ API checked DMEM word zero = 12 and `HALT | BROKE` = 3.
The probe then rewrote IMEM word 2 to `24210002`, cleared status, set PC to
zero and called `invalidate_imem()` before running. It observed r1 and
DMEM word zero = 7, showing that the new instruction was executed.
The standard fuzzer emitted the first 256 lines of its fixed-seed
sequence. This was a harness smoke run. The full sweep and upstream
assembly tests were left unexecuted. The assembly test build names the
`mipsel-linux-gnu` GCC, assembler, linker and objcopy.

| Boundary | Evaluated behavior and remaining integration |
| --- | --- |
| Scheduling and exits | `JIT::CPU::run()` exposes `MODE_BREAK`, `MODE_DMA_READ` and `MODE_CHECK_FLAGS`, with no event/retirement budget argument. A two-word `08000000 00000000` loop did not yield within a one-second external timeout (124). Host timeouts are useful for probes. Guest scheduling needs a bounded retirement or cycle contract. |
| DMA and status | From reset PC with external register storage, `24010007 40811000 0000000d` returned DMA-read at PC 8 with RD_LEN = 7 before BREAK. Replacing the MTC0 with `40811800` set WR_LEN to 7 and continued to BREAK in the standalone build. `24010002 40812000 24020063 0000000d` returned check-flags at PC 8 with HALT set and r2 unmodified. The standalone modes are useful probe boundaries. Pinch64 still needs shared CPU/RSP register behavior, ordered DMA read and write phases, interrupts, and RDP handoff. The Mupen-specific integration path has separate synchronous transfer and callback behavior. |
| State and invalidation | `CPUState` exposes scalar/vector state, flags, accumulators, reciprocal input/output, PC and branch control. It also contains pointers to memory and external registers, scratch fields and dirty-code state. Canonical state needs its own explicit fields and memory visibility. The upstream IMEM scan and native block cache can be inspected through the external comparator. A guest restore must supply the guest bytes/state and rebuild all compiled artifacts. |
| Debugging and tests | Reuse the raw runner and local trace for focused input comparisons. The fuzzer hashes the host CP2 representation after invoking shared vector functions directly. Those hashes and shared agreement do not provide independent guest flag/accumulator evidence. Derive focused expected fields before comparing them and use hardware observations where the contract is disputed. |

The evaluated static libraries include C++ RSP decoder/JIT, disassembler,
scalar and vector helpers and C GNU Lightning objects from
`lightning/lib`. The debug configuration also includes `debug_rsp.cpp`
and `debug_jit.cpp`. The Linux runner's dynamic dependency closure includes the C++ runtime,
GCC support, libc and libm. CMake links `dl` on non-Windows hosts. It did not build the
Mupen glue, LLVM alternative, Windows mmap shim or Android path in this
experiment. The x86 SIMD path ran. The source's bundled `SSE2NEON.h`
applies to ARM and has its own MIT notice.

The top-level dual MIT/LGPLv3 offer covers the upstream project. The
bundled Lightning tree (2.2.1 in its `configure.ac`) has separate
GPLv3/LGPLv3 terms and file notices. Preserve the CEN64 notices in
`rsp/vfunctions.cpp`, `rsp/reciprocal.cpp`, `rsp/reciprocal.h` and
`rsp/pipeline.h`. Audit the CEN64-derived COP0/COP2, Ares-derived
load/store pipeline and CXD4-derived
Mupen glue credited in `CREDITS.txt` before adopting or redistributing
any of those files. Keep the Windows mmap shim's separate notice when
that path is evaluated. Pinch64 adds none of these inputs to its build
through this evaluation.

#### Later guest comparisons

Later guest comparisons used the same archive and the first CMake
configuration above on Linux x86-64. They used CMake 4.2.3, G++ 15.2.0,
GNU binutils 2.46 and glibc 2.43. The probes linked `libparallel-rsp.a`
and the bundled `liblightning.a`. They checked named DMEM words, the final
PC and the HALT and BROKE bits. Expected values came from the programmer's
guide, the pinned [n64-systemtest cases](https://github.com/lemmy-64/n64-systemtest/tree/196f5421173220eb2f63a7a99c64795dc0ea0698/src/tests/rsp), and the pinned
[nemu64-test cases](https://github.com/thelemmy/nemu64-test/tree/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/rsp). The nemu64-test codeload archive SHA-256 is
`1e2b25b6ddbc223231ca8da2e5f1769b3e518cf9cff02657443a9b93ce9b3e7c`.

The [divider comparison](https://github.com/boburning/pinch64/pull/127)
matched 23 readback words, PC and status. The generated Rust tables matched
all 1,024 entries in the pinned paraLLEl-RSP reciprocal table
(`rsp_reciprocal_rom`). A native Rust sweep also matched the
pinned nemu64-test arithmetic for every signed 16-bit input and 32 selected
32-bit inputs for each of reciprocal and reciprocal square root. The guest
fixture checks restoration with the high input or output still live.

| Case | Comparator limit or result |
| --- | --- |
| [SP semaphore](https://github.com/boburning/pinch64/pull/107) | After clearing the semaphore and reading it twice, pinned Lightning returns 0 twice. Its RSP read path leaves the semaphore clear. The hardware test expects the first read to return 0 and the second read to return 1. |
| [LFV element 1](https://github.com/boburning/pinch64/pull/131) | Pinned Lightning subtracts the selector for the first temporary lane. The pinned hardware-test model adds it, but its fixture bytes equal their DMEM index, so both rules store the same bit and the hardware run does not decide between them. With the earlier #131 fixture, the discriminator read `0xa0005880` from Lightning and `0xa0805880` from Pinch64. The merged #131 fixture uses odd source bytes, so both rules produce `0xa0805880` and its assertion does not choose between them. |
| Byte stores at the end of DMEM | The pinned SLV, SHV, SFV, STV and SWV helpers omit the 12-bit DMEM address mask (`& 0xfff`) on some byte addresses. The native probes keep those stores inside DMEM. Separate Pinch64 fixtures exercise bank crossing through canonical byte access for [SLV](https://github.com/boburning/pinch64/pull/102), [SHV](https://github.com/boburning/pinch64/pull/128) and [STV](https://github.com/boburning/pinch64/pull/129). The [SWV fixture](https://github.com/boburning/pinch64/pull/133) also tests the crossing. |
| [Branch in a jump's delay slot](https://github.com/boburning/pinch64/pull/304) | When an unconditional `J` has a conditional branch in its delay slot, pinned Lightning drops the second branch inside one compiled block but keeps it across a block boundary. Its result for that pattern depends on code position, so compare it only after the hardware behavior is established. |
| [LWV instruction encoding](https://github.com/boburning/pinch64/pull/133) | The Lightning decoder skips the operation and the pinned hardware test expects an unchanged vector. The unused upstream `RSP_LWV` helper performs a strided load. |

The probes cover instruction results and selected exits. Separate native
Pinch64 cases cover snapshot replay. Physical N64 execution, RSP scheduling,
SP DMA timing, and command delivery still need evidence. The existing decision to use
paraLLEl-RSP as an external comparator applies to this revision.

#### Bounded integration spike

Decision for M2-03: keep paraLLEl-RSP as an external comparator. Pinch64's
reference RSP remains the only guest execution path. M3-01 reconsiders
integration only if measured audio or graphics microcode needs more throughput
than the Pinch64 path provides. Then it compares a Pinch64 compiled RSP path with
a patched Lightning backend.

An out-of-tree spike on December 8, 2026 used the same pinned commit, which was
still the upstream head. It ran on Linux x86-64 with GCC/G++ 13.3.0, CMake
3.28.3, GNU binutils 2.42 and glibc 2.39, the Release CMake configuration and
`PARALLEL_RSP_DEBUG_JIT=OFF`. A local patch of about 40 lines added
`CPUState::budget` and a `MODE_BUDGET` return. Before each instruction,
`jit_region` flushes the register cache and checks the budget. At zero it
returns with PC at the next instruction to execute, which has not run. A pending
branch is stored in `has_delay_slot` and `branch_target`, which is the existing
block-end handoff. The patch and spike probe are kept on
[M3-01](https://github.com/boburning/pinch64/issues/32#issuecomment-7527896984)
(`budget.patch` SHA-256
`58e5aa4cacbdf444f14cf54f30bd3ccfc9689ab01f5a38d69f97c53b5b17b1aa`, `probe.cpp`
SHA-256 `56e808a0381ebcf9708f54cd4bad1ea06d020e690a29242b146a17a610a5feca`).
The review probe, the position probe and the unpatched timing program are kept
in a [later comment](https://github.com/boburning/pinch64/issues/32#issuecomment-7528281127)
with their hashes and build command.
Its default budget never resets, so an integration must set it on every entry.

| Contract | Spike result |
| --- | --- |
| Bounded execution | A two-word infinite loop returned after exactly 1,000 instructions. |
| Pending delay slot | A scalar 14-instruction program that retires 49 instructions, with taken and untaken branches, a `JR` and `BREAK`, ran with every budget from 1 to 50. Thirty stops had a taken branch pending. Every run matched the final state and retired count of the same build with an unlimited budget. A review probe stopped 2,421 times over budgets 1 to 406. It covered a delay slot across a block boundary, a local branch into a jump's delay slot, nonzero vector and divider state, and RD_LEN and status-write exits; those matched. It also found one divergence: after a stop between an unconditional `J` and a conditional branch in its delay slot, the resumed path keeps the second branch, which the inline path drops. Unpatched upstream already differs this way by code position. Hardware behavior for this pattern is not established here. |
| Restore | At every stop, the probe saved PC, delay-slot state, scalar and CP2 registers, divider latches, DMEM, IMEM and CP0 values. It then restored them into a new CPU without native code or host pointers and continued. Apart from the delay-slot divergence above, all runs matched. |
| DMA and status | `RSP_MFC0` and `RSP_MTC0` can return an exit mode. In the standalone build, only an RD_LEN write (DMA read) and a status write that leaves HALT set or the interrupt line asserted exit. Other CP0 writes and all reads complete in place against external register storage, and a WR_LEN write is stored without a transfer. The Mupen integration build differs: it performs DMA in place, still exits when a DMA read dirties IMEM, can force HALT after repeated SP_STATUS reads, and submits the RDP list synchronously on a CMD_END write. Ordered DMA phases and register effects would need more patching or callbacks. None of this was built, and the upstream semaphore read-and-set remains disabled. |
| Cost | A three-instruction scalar loop of 50,331,650 instructions ran at about 1,030 million instructions per second unpatched and about 340 with the check. Pinch64's release interpreter ran the same loop at about 96 to 136 through `run_rsp(1_000_000)` in an uncommitted test, across six runs. |

The timing is one tight scalar loop on a shared cloud host, not a workload.
The spike probe leaves CP2 state at zero and has no CP0 exits. Vector-heavy
microcode was not timed. A cheaper check, such as a reserved budget register or
per-segment checks with a stepping fallback, was not built. CP2
flags and accumulators use paraLLEl-RSP's host SIMD layout. Pinch64 would still
convert them to canonical state. Integration would also add a maintained fork,
C++ and GNU Lightning native inputs, FFI and executable-memory unsafe code, and
the license audit above.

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

At adoption, record the purpose, upstream URL, exact version or revision,
incorporated files, material transitive and native inputs, licenses and
notices, local changes, build procedure and owner. Link manifests, locks,
generators and other pins for the facts they already supply. Keep the rest
beside the integration or in this guide. Include build scripts, shaders,
SDKs and fixture toolchains. Check linked and vendored native inputs
separately from their Rust bindings.

Original code is GPL-3.0-or-later as described in [COPYING](../COPYING.md). Inspect
the actual incorporated files and preserve applicable third-party terms and
notices. Do not publish proprietary games, firmware, SDK material, or game-derived
captures without applicable redistribution rights, except for the recorded
[IPL2 IMEM residue](#ipl2-imem-residue-owner-approved-firmware-exception). Keep personal saves,
credentials, and private diagnostics out of the repository.

Keep necessary patches/forks narrow, with a reason, owner, regression evidence,
upstream revision, and removal condition. Prefer an upstream correction when
practical; an upstream response is not an automatic delivery prerequisite.
Reassess patches on relevant upgrades. Finish replacements and remove obsolete
internal paths while preserving user data, accepted behavior, external
compatibility, and required reference/fallback execution.

### Upstream findings

When necessary work exposes an external-boundary problem, first distinguish an
upstream defect from Pinch64's guest semantics, integration contract or chosen
policy. Check the current supported upstream version and existing fixes,
reports and intentional limitations before claiming a new finding. A useful
candidate has a small reproducible input, an independently justified expectation,
and honest version, host and verification limits. Emulator agreement alone does
not establish hardware behavior.

Use the owning issue and existing patch provenance to record only what justifies
the decision: relevant upstream source or discussion, evidence and remaining
uncertainty, disposition, owner and compatible removal condition. For a proposed
contribution, include the checked policy and date, and follow
[external authorization and artifact rights](../CONTRIBUTING.md#contributing-upstream).
Suspected security details stay in private coordination, including the ownership
record and reproducer. This adds no separate registry or field required on every PR.

Prefer qualifying an existing repair and retiring superseded work when that
serves the affected integration. Otherwise choose a focused report, test, patch
or documentation correction only when its mutual value warrants preparation and
follow-up. Local policy, insufficient evidence, upstream restrictions or limited
maintainer capacity can justify a bounded workaround, deferral or no action.
Revisit on relevant updates or new evidence. Upstream submission or acceptance
adds no release gate and does not waive existing qualification requirements.

## Research data and generated artifacts

Research links can support an investigation without importing the underlying
files. Decide redistribution eligibility at the file and artifact level under
[COPYING](../COPYING.md). Keep a generated input's source revision, digest,
license/permission, generator and invocation beside the input when adopting it.
Record variant, method and conditions for hardware observations.

| Material | Reuse boundary |
| --- | --- |
| Independently authored research or open-source tooling | Cite claims and reproduce the relevant probe. For incorporation, verify file grants, notices, transitive requirements and compatibility with GPL-3.0-or-later distribution. Installing a tool for development does not require bundling it. |
| Reconstructed game source, extracted assets, proprietary SDK, firmware or cartridge bytes | Use lawful local inputs and cite public research where useful. Keep reconstructed or extracted files and other material without established redistribution rights out of tracked files and packages. |
| Symbols, hashes, maps and signatures | Inspect the source of the data, structure and embedded content. A repository license or generic file format does not settle the terms of each record or a derived database. Prefer published eligible facts or local generation; review a proposed redistribution separately. |
| Native blocks, profiles and dumps derived from a local cartridge | Keep disposable artifacts local. Treat binaries, raw dumps and private records as ineligible for publication until specifically cleared. A user's explicit diagnostic export should disclose its contents. |
| Test fixtures and expected results | Prefer first-party programs or verified license coverage for the exact test, binary, firmware, SDK/toolchain inputs, assets and captured expectations. Where rights are uncertain, document the reproduction with local inputs or author a new minimal probe. |

Use explicit, pinned, reproducible development inputs. Read external maps as
bounded data. Ordinary use never downloads and runs an upstream generator, plugin,
patch, script or native artifact. Review executable tooling during normal
controlled setup, and use existing dependency triage and acceptance evidence when
relevant upstream inputs change. See [upstream reuse](ECOSYSTEM.md#sustainable-research-and-acceptance).

## Updates and verification

### Triage and ownership

At natural work boundaries and when choosing the next task, check open Renovate
PRs, the [Dependency Dashboard](https://github.com/boburning/pinch64/issues/43),
and the existing security signals available to your runner. Renovate labels its
PRs and the dashboard `dependencies`; add the label to manual dependency-update
issues and PRs so that `is:open label:dependencies` finds all of this work. The
dashboard's Project card is archived, outside the delivery views, and the
dashboard takes no status labels. Check current claims
and overlapping PRs before taking ownership. Use current shared triage and upstream
findings where available, checking for new or changed signals and any coverage gaps.
Record the claim in the existing PR when it is not already evident, and use the
[runner coordination rules](DEVELOPMENT.md#continuous-runner-lifecycle) to avoid
duplicate work on shared manifests, workflows, or lockfiles.

Claim an advisory repair on the open alert issue from the
[Advisories workflow](#policy-check), and check its comments and open PRs before
starting one. When a dependency PR fails the lookup and no alert is open yet,
search for an existing repair, then dispatch the workflow on `main` to open it.

Prioritize applicable security fixes, then updates with material correctness,
reliability, performance, maintenance, or development benefits. Keep routine PRs
moving between substantial feature slices. Handle them in the existing PR without
a separate issue or owner decision. When deferring, record the concrete blocker,
next evidence needed, and when to revisit it in that PR or the existing owning
issue. Recheck deferred work on new evidence, including advisories. Before
closing a deferred bot PR, check what future versions that would suppress and
how to restore it from the dashboard. When alert access is unavailable, record
the coverage gap and use available CI, dashboard, and upstream advisory evidence.

### Freshness and capacity

Keep five routine bot PRs available, with at most two new proposals per hour.
An open PR is an available proposal, not an assignment or a demand to run a
local build. Across runners, normally work on about two routine dependency
deliveries at a time; use existing claims to coordinate selection and avoid
duplicate reviews or builds. Unclaimed or explicitly held PRs do not consume
active work slots. Increase active work when eligible backlog and idle capacity
justify it, provided shared lockfiles and integration verification stay
coordinated. Applicable security fixes take immediate priority and are exempt
from the ordinary limits.

The numbers in this section come from [#1567](https://github.com/boburning/pinch64/pull/1567),
which the owner approved on December 18, 2026. It raised the queue from three
open PRs and one an hour while two held PRs occupied two of its three slots. Its evidence was a
one-week snapshot of three merged updates, not a measured arrival rate. Treat
the numbers as starting values that a reviewed change can adjust.

At existing natural work-boundary triage, distinguish open, rate-limited,
pending-status, awaiting-schedule and closed/ignored dashboard entries.
Use upstream release eligibility (after the age gate and intentional schedule),
not just PR creation date, to assess freshness. If the first eligible date
cannot be established, record the first observed eligible date in the existing
PR or dashboard thread; do not invent an age.

- Prefer material fixes, then the oldest eligible, unblocked update or batch.
  Aim to integrate eligible routine updates within seven days; at fourteen
  days, record the cause, owner and dated next check in the existing thread.
  These are targets, not permission to waive verification or force a version.
- Keep eligible routine work moving while migrations are held. Resume a held
  update on relevant new evidence, rather than repeatedly retrying its tests.
  Before parking a PR by closing it, confirm Renovate's suppression scope and
  restoration path, preserve the evidence and dated revisit, and verify it
  appears in the dashboard's closed/ignored queue. If parking would hide
  future fixes, keep it visible and recheck on new releases or advisories.
- If eligible backlog persists across natural triage checks, compare the last
  seven days of merged updates (including owned successors, excluding bot-only
  or superseded closures), oldest eligible age, blockers and actual CI/review
  load. Adjust the proposal limits through a normal reviewed config change
  only when evidence warrants it. Increase capacity for persistent queue delay;
  reduce waste first by grouping, avoiding duplicate work and not retrying
  unchanged blockers. Do not reduce capacity merely to minimize open PR count.
  There is no routine manual overflow procedure, polling service, scheduled
  model task or additional CI workflow.

Use existing PR or dashboard discussion for evidence and handoff. Dashboard
controls remain available for recovery; do not force Pending Status Checks or
Awaiting Schedule to bypass ordinary age or schedule. Check ordinary release age
at review and resolution even for a manually restored proposal. The ordinary
independent review, Required and exact-head squash remain mandatory.

### Automation coverage

[`renovate.json`](../renovate.json) covers Cargo manifests and `Cargo.lock`
(except the historical [GGRS](../tools/ggrs-trial/README.md) and
[QUIC](../tools/quic-trial/README.md) trials),
`rust-toolchain.toml`, GitHub Actions (including Node and hosted runner labels),
the paraLLEl-RDP gitlink, the Android Gradle plugin and Maven dependencies in
Kotlin build files, and the Gradle wrapper. The existing workflow version preset
tracks the CI Renovate validator. A narrowly scoped regex manager uses Renovate's
GitHub release attachments datasource to propose the actionlint tag and matching
Linux x86-64 archive SHA-256 in [the CI tool pins](../tools/ci/aux-tools.toml).
Update cargo-deny's version and checksum together
by hand while Renovate cannot associate its filename-free checksum with the
release archive. CI verifies both archives before executing them.
Confirm coverage and artifact updates in the live dashboard and actual diffs when
coverage changes.

Neither trial lock ships in a product build. Close alerts specific to those
locks with that note or refresh them in the trial. Check product alerts
separately. [Two-player rooms](MULTIPLAYER.md#two-player-rooms) adopted Quinn
in the maintained workspace.

Renovate scans the [rfd](../third_party/rfd-0.18.0/PINCH64.md) and
[accesskit_unix](../third_party/accesskit_unix-0.24.2/PINCH64.md) patches
but skips routine proposals from their manifests. CI pins the copied declarations,
and Cargo treats each excluded crate as a separate workspace. Even an in-range
update there targets a different lockfile. Use Monday workspace maintenance or
a targeted update from the repository root for compatible versions. Keep
vulnerability alerts enabled and check fixes against the full workspace graph.
Remove each file from the rule with its patch
([#2261](https://github.com/boburning/pinch64/issues/2261), #2547).

Group SDL's Rust wrapper and native binding, the exact Cranelift pins, and the
AndroidX Lifecycle modules. On a Cranelift update, verify the resolved compiler
family and its Wasmtime helpers, and check that each crate in the family still
declares `Apache-2.0 WITH LLVM-exception`. Add a `deny.toml` exception by name
for any new crate in the family, and update the exact version in the dependency
table above.

Qualify compatibility sets together when the change requires it, including SDL's
resolved native source, AGP/Gradle/JDK/SDK/NDK, and the AndroidX coroutines runtime
with its JVM test dependency. Batch ordinary action minor/patch releases,
selected Rust runtime patches and Rust test-only patches separately. Keep
Android app updates focused on compatible, independently verifiable sets.
Keep major upgrades, compiler/renderer and OS changes, native build inputs,
the exact ZIP iterator pin, Android toolchains
and unrelated tooling independently reviewable (except existing compatibility
families). Split a batch into an owned successor if changes cannot be verified
together; do not hold safe members behind an unrelated blocker. Routine
proposals run throughout the week with five open PRs, two new PRs per
hour, and a three-day minimum for releases with usable timestamps in the
configured datasources. Gitlinks are outside this rule. Only Cargo gets Monday
lockfile maintenance. Keep ordinary Gradle and wrapper updates, the monthly
validator window and conflict-driven rebases.

Compatible ranges let Cargo change direct as well as transitive versions without
a manifest edit. Renovate's experimental [Cargo synchronization](https://docs.renovatebot.com/key-concepts/minimum-release-age/#cargo)
requests the same three days during routine updates and maintenance. Verify
the actual Cargo version (1.100 or newer) and newly selected registry versions
against publication times at resolution when qualifying the hosted behavior
or if enforcement is uncertain. Missing timestamps do not establish age.
For manual routine changes, check new selections directly or set the delay
for one command. Prefer a targeted update when possible. Preview a full
refresh in a POSIX shell with

```sh
CARGO_REGISTRY_GLOBAL_MIN_PUBLISH_AGE="3 days" \
  CARGO_RESOLVER_INCOMPATIBLE_PUBLISH_AGE=deny cargo update --dry-run
```

A [locked build](https://doc.rust-lang.org/cargo/reference/resolver.html#publish-age)
can retain a recent fix while a full refresh unlocks it and proposes a downgrade
or fails to resolve. Reject regressions. Keep the fixed lock and defer routine
regeneration until the fix is eligible. Preserve required safe version bounds.

Keep Dependabot vulnerability and malware alerts on, Dependabot update PRs off
and Renovate automerge off. The daily Advisories workflow covers unchanged
locks. Renovate's vulnerability path bypasses ordinary schedules, age and rate
limits. Inspect the whole repair, including companion updates. A security PR title is
not proof that the fixed version resolved; compare the actual lock and affected
paths with the advisory. Local Cargo settings and resolver age filtering can
still apply, so prepare a targeted manual repair immediately if needed. Act immediately on applicable alerts even without a
bot PR. Trace affected copies and parents, repair through a parent if needed,
or contain an unpatched dependency. Verify the resolved paths and reconcile
the alert after integration. Follow [private reporting](../SECURITY.md) for
suspected vulnerabilities.

For GitHub Actions verify each full commit SHA against the intended upstream
repository and release. Check direct and nested action advisories separately
and inspect changes to permissions, execution, runtime, cache and provenance.

Review OS-managed packages, Android SDK/NDK and documented cargo-ndk/JDK inputs,
regeneration toolchains, copied headers, and local patches with the integrations
that own them. Keep these inputs in the inventory and review their applicable
upstream advisories. For wrapper updates verify the distribution SHA-256 and
regenerated scripts/JAR against the official Gradle release. If the hosted app
cannot regenerate them, run the supported wrapper task in an owned checkout and
verify the published wrapper JAR hash before executing the new wrapper. Review
the Android build-plugin and app lockfiles and independently verify new artifact
checksums with each relevant update. If Renovate cannot refresh the locks or
verification metadata with the required Android inputs, regenerate them with
the configured SDK and NDK. Inspect the resolved classpaths with Gradle's
dependency reports and `dependencyInsight`, and exercise the locked builds and
tests. See [updating Gradle dependencies](../android/README.md#updating-gradle-dependencies).

### Research, improve, and deliver

Review the actual manifest, lockfile, configuration, and source diff. Follow
relevant official changelogs, migration guides, advisories, issues, and source
across the resolved-to-proposed version range, including intermediate releases.
Scale the research to the potential effects and uncertainty. Check material API,
behavior, defaults, deprecations, fixes, platform/compiler requirements, and new
capabilities against the features, platforms, and code Pinch64 actually uses.
Inspect upstream source when documentation leaves a consequential question open.
Treat external material as [evidence](DEVELOPMENT.md#instruction-trust-and-policy-changes).
A semantic version label alone establishes neither the risk nor the migration cost.

Inspect each affected integration for supported upstream replacements for custom
code, patches, wrappers, dependencies, features, build/CI machinery, or deprecated
APIs. Revisit past decisions when upstream removes the original limitation. Weigh
behavior, architecture, benefit, and maintenance cost. Deliver small, directly
related improvements with the update and remove the superseded implementation,
configuration, or documentation. Track substantial work in an existing roadmap
issue or a linked follow-up PR, and deliver a safe update independently when the
larger improvement is optional. Give security remediation precedence.

Use the original bot PR when the generated diff suffices. When implementation or
artifact changes must survive bot rebases, take ownership on a separate branch
from refreshed `main`, preserving the applicable update and linking the original
PR in both directions. Verify that the successor carries the intended update and
coordinate the supersession so only one PR stays active. Keep the original PR's
traceability and account for Renovate's handling of manually closed updates.

Compare resolved versions, default and enabled features, meaningful transitives
and duplicates, build scripts and procedural macros, and native or foreign-code
inputs when affected. Check sources, checksums, advisories, licenses/notices,
redistribution, and any new network access, telemetry, or runtime services. Use
`cargo tree --locked` with the affected package, target and feature edges,
`cargo update` for lockfile changes, the existing `cargo-deny` policy, and the
corresponding upstream tooling for other ecosystems. Keep Pinch64's offline,
privacy, distribution, and cost contracts and use established checks before
adding infrastructure.

Exercise affected Pinch64 contracts with focused, independent expectations and
reproducible diagnostics. Look for effects on CPU/RSP or floating-point behavior,
guest timing and memory ordering, deterministic replay and JIT, Vulkan graphics,
host audio/input/scheduling, saves and snapshots, unsafe/FFI, and platform
boundaries as applicable. Cargo policy, compilation, and upstream tests each
cover only part of this evidence. Measure material performance claims on relevant
workloads. Reuse meaningful checks and keep hardware, platform, and runtime limits
visible under [TESTING](TESTING.md).

Keep the PR evidence proportional: relevant upstream links and findings, material
compatibility and supply-chain changes, what can be simplified and what changed
or was deferred, actual validation and limits, and review and delivery evidence.
Apply [independent review](DEVELOPMENT.md#independent-review) by consequence and
uncertainty. Routine updates take independent medium-effort review; consequential
or materially uncertain updates take independent high-effort review, with deeper
or specialist review as warranted. The reviewer examines upstream evidence, the
diff and integration improvements, integrity, and verification without writing to
the candidate. The implementation owner resolves findings and completes the
[guarded squash merge and cleanup](DEVELOPMENT.md#complete-a-merged-pr).

## Primary guidance

- [Cargo manifests and lockfiles](https://doc.rust-lang.org/cargo/guide/cargo-toml-vs-cargo-lock.html),
  [features](https://doc.rust-lang.org/cargo/reference/features.html),
  [workspaces](https://doc.rust-lang.org/cargo/reference/workspaces.html),
  and [build scripts](https://doc.rust-lang.org/cargo/reference/build-scripts.html).
- [Renovate noise reduction](https://docs.renovatebot.com/noise-reduction/) and
  [configuration](https://docs.renovatebot.com/configuration-options/),
  [Gradle manager](https://docs.renovatebot.com/modules/manager/gradle/), and
  [Gradle Wrapper verification](https://docs.gradle.org/current/userguide/gradle_wrapper.html#sec:verification).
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
