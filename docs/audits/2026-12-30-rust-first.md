# Development tools and Rust ownership

The [development guide](../DEVELOPMENT.md#bootstrap-and-build-inputs) owns
current commands. This is the evidence behind
[#2467](https://github.com/boburning/pinch64/issues/2467). The input checkout
was `8e12a113`. We inspected the fetched `b9ee4dff` and incorporated the
per-processor native work at `b2228052`. The [decisions](../DECISIONS.md#register)
and [roadmap](../PRODUCT_ROADMAP.md) keep useful native execution and
program understanding ahead of tooling work. No changes to default execution,
release authority, runner capacity or device qualification follow from the
language of a tool.

## Scope and cutovers

We followed the callers on the [reviewed main tree](https://github.com/boburning/pinch64/tree/3df1b85876044bde03a42cfb742a4f512d9bbd0c)
after reconciling the earlier checkouts above. It contained 148 first-party
Python files including tests. The Windows and Linux player and core builds
share the same export and training recipe. Moving them together keeps the
rebuild receipts, upload gates and local checks compatible. The program tooling
cutover reunites program preparation with its headless checks. It also
moves benchmarks and public compatibility evidence together because all
three use the same report and cartridge identities. We rechecked call sites
against [main after the Android confirmation change](https://github.com/boburning/pinch64/tree/908712346839968acab8b507db8ba39fe5043393),
[the SP DMA change](https://github.com/boburning/pinch64/pull/2480)
and [the CACHE change](https://github.com/boburning/pinch64/pull/2490).
Native trials and fallback records require Fast v4. Player and route readers
also recognize earlier versions and retain the distinction in comparisons.

Follow each command from [the dispatcher](../../crates/pinch64-xtask/src/main.rs).
It forwards OS arguments, streams and status to a selected Cargo package.
Ordinary commands reject invalid inputs or failed checks with a nonzero exit.
Each tool owns its own subcommands. Cargo's default member list and both
workspace boundaries are unchanged. The product and the reference
diagnostic have no dependency on the dispatcher or the maintenance crates.

| Reviewed inputs and actual callers | Owner, observable result and boundary |
| --- | --- |
| `tools/ci/select_checks` and the first job in [CI](../../.github/workflows/ci.yml) | Compile the [single source](../../tools/ci/select_checks.rs) from the verified base of the PR merge, in runner scratch with the existing compiler. A push uses the checked main SHA. No project Cargo build decides PR omissions. Missing source, compiler, parent evidence or malformed output runs the full applicable checks. Only an eligible main push can read the parent's exact `Required` job. |
| `tools/ci/{pr_workflows,preview_ci,ci_metrics,wait_for_ci,verify_cleanup}`, Linux and Windows checks, local delivery | [pinch64-ci](../../crates/pinch64-ci/src) shares workflow association, GitHub reads and libtest evidence. `ci wait` observes checks from an accepted checkout and can add and remove a temporary event subscription. It leaves PRs and results unchanged. `ci metrics` reports observed attempts. `ci cleanup` reads and verifies private receipts and never deletes anything. `ci verify` invokes Cargo with the required features, filters, actual test names, negative controls and renderer modes. Actions still owns scheduling, job results and authorization. |
| `tools/hooks`, Git and local Codex, `tools/skills/maintain` | `hooks install` takes a reviewed binary into versioned per-clone storage. The [installed adapters](../../tools/hooks/README.md) do not compile in or import from the current checkout. Advice does not block Git. Explicit verification preserves the child status. Preserve prior installed snapshots only for migration and rollback. Linux Git and [Codex client checks](https://github.com/boburning/pinch64/issues/1388) passed. macOS remains open and Windows activation is disabled. `skills` checks the canonical sources, provenance and mirrors. Only `--write` refreshes generated discovery files. |
| `tools/ci/project_*`, [local workflow](../WORK_SELECTION.md) and [hosted Project status](../../.github/workflows/project-status.yml) | [pinch64-project](../../crates/pinch64-project/src) reads issue, dependency, comment, CI and Project state. Only explicit operations post, edit, label, close, repair or publish the one-file snapshot. A partial observation cannot authorize a write. Preserve the v1 comment hashes, event identities, uncertain-operation receipts and guarded retries. Compile before entering the credentialed step. |
| `tools/ci/{advisories,local_patches}`, Required, scheduled monitoring and preview gates | [pinch64-package](../../crates/pinch64-package/src/advisories.rs) uses cargo-deny on both locks and checks the same local sources as the packaging inventory. A finding or failed read blocks qualification. Only the main monitor reconciles the alert issue. |
| `tools/package`, [candidate builds](../../tools/package/README.md#candidate-and-release-scope), release and manual verification | `package` owns native Linux and MSVC archives, PGO, symbols, notices, source, driver kits, player and core probes and preview planning. Build from an exact export. Verify the offline vendor rebuild when requested. CMake independently extracts each generated player. The [publisher](../../.github/workflows/release.yml) rechecks selected source, complete inventory, tag and current attempt. The Rust planner and a plain [contract marker](../../tools/package/release-contract) replace inspection of a Python implementation. No release was requested by this migration. |
| CPU/RSP benchmarks, research controls, PGO, [host archive fixtures](../../crates/pinch64-host/src/content/fixtures/README.md) | `roms` emits original public cartridges from [pinch64-fixtures](../../crates/pinch64-fixtures/src). `--seven-zip` stages the eight reader cases for independent 7-Zip. Use an empty directory to avoid modifying an old archive. The last Python research consumer and its `tools/bench/roms.py` producer retired together. |
| `android/check_build`, `device_smoke` and [local Android checks](../../android/README.md#checks) | `android check SHA` builds fresh offline variants on x86-64 Linux, checks names, reports, launchers, APK and ELF layout and prints JSON. SDK/NDK tools inspect alignment, exports and ABIs. `android smoke SHA` keeps the Linux lease and authorized USB serial local, records pending cleanup before staging, verifies APK identity and inspects loader and image evidence. Exit 0 passes, 1 reports contradiction, 2 means unavailable. No device is needed for the public tests. |

### Program, benchmark and compatibility callers

| Area | Contract and disposition |
| --- | --- |
| `tools/bench/{derived_image,code_origin,map_*,explore}`, `research/pinch64-hybrid/tools`, `pinch64-headless/tests/cartridge_run/retire.rs` | [pinch64-program](../../crates/pinch64-program/src) reads evidence, scores maps and emits plans. It depends on neither emulator nor compiler. Headless tests call its library. `cargo xtask program` drives exploration, trial and native controls on the same records. Invalid inputs fail with 2. Keep holdout evidence separate and check machine, source and options before reuse. Only Linux x86-64 runs the native experiment. |
| `tools/bench/{bench,cold_return,paired_ratio,sweep,wsl_clock,survey,private_library,m64,sm64_m64,poll_replay,route_*}` and `cartridge_run/route.rs` | [pinch64-artifacts](../../crates/pinch64-artifacts/src) owns bounded inputs, clocks, cartridge normalization and publication without overwrites. [pinch64-route](../../crates/pinch64-route/src) checks evidence independently in headless tests and `cargo xtask bench route`. [pinch64-bench](../../crates/pinch64-bench/src) orchestrates ordered runs, checkpoints, surveys and exact replays. Report mismatch and invalid input stay distinct. Private-library preparation is Linux-only. WSL samples the Windows Stopwatch through a small PowerShell call. |
| `tools/bench/player.py` and `windows-{lease,interval}.ps1`, [manual runs](../../tools/bench/README.md#coordinate-a-shared-windows-benchmark-host) | `bench player` compares completed reports. [Native Windows commands](../../crates/pinch64-bench/src/windows) hold `Global\Pinch64.Benchmark` until a synchronous child exits and propagate its status. They distinguish contention, bounded waits and abandoned ownership. Confirm idle conditions and check for surviving children. UI Automation and [window operations](../../crates/pinch64-windows/src/lib.rs) follow only the launched process. QPC wall intervals and process CPU readings remain separate. |
| `tools/catalog`, `tools/site`, [Pages](../../.github/workflows/pages.yml) and public compatibility records | [pinch64-catalog](../../crates/pinch64-catalog/src) shares pinned DAT identities between private checks and public edition joins. `cargo xtask catalog` compares hardware and upstream tables offline. `cargo xtask site` consumes reviewed records, full revision, UTC timestamp and release inventory, refusing invalid evidence before publication. Pages supplies the snapshot and runs the actual JavaScript search tests. |

### Conformance, controls and platform integration

| Area | Contract and disposition |
| --- | --- |
| `conformance/nemu64-test/walk` and `vr4300-delay-slot/verify-layout` | [pinch64-conformance](../../crates/pinch64-conformance/src) drives bounded headless runs, attributes failures and validates resumable skips and ordered results. A changed image or malformed summary cannot validate old evidence. `conformance verify-layout` compares authored branches and ROM contents using the cross SDK, nm and objdump. These external checks remain independent. |
| `tools/desktop-control` and `tools/virtual-gamepad/vpad` | [pinch64-control](../../crates/pinch64-control/src) owns deadline-bound loopback sessions, four-port captures, save checks and cleanup. `control wait` prints a private endpoint. `four-ports` distinguishes an unsupported run from a mismatch. Linux `vpad` checks input, recorded video and feedback through uinput and evdev. It bounds discovery and shutdown separately, and refuses stale captures. SDL and device access remain external. |
| `tools/graphics/validate_shader_bank` and `crates/pinch64-rdp/native` | `conformance shader-bank` reads the generated headers and runs SPIRV-Tools on each distinct module. Missing prerequisites return 2, failed checks return 1. [Rust](../../crates/pinch64-rdp/src/policy.rs) ranks adapters, checks feature and limit observations and chooses between import, mirroring and refusal. The C++ shim owns Vulkan and Granite objects, extension queries, forced indices, memory lifetime, fences and actual processor creation. Revisit that boundary if upstream changes the processor API. Keep the shader generator and independent C++ probes. |
| Android `DocumentChoice.kt` and `FileShortcut.kt` | [Rust](../../crates/pinch64-android/src/shortcut.rs) reads, checks and publishes the bounded v1 record. Kotlin keeps the activity's synchronized request number, cancellation signal, result, provider descriptors and persisted permissions. Moving these together across JNI would need activity references or a second lock and callbacks around every grant. The picker hashes the document where the bytes already reside. Revisit that boundary if the Rust worker starts consuming provider descriptors directly. |

All first-party Python entry points and test discovery steps have retired. The [M1 frame calculation](../../crates/pinch64-headless/tests/m1_case.rs)
checks both hand-derived frame hashes in Cargo. The map writer deliberately
retains the old generator comment for byte-stable, previously digested maps.
Old hook installations can be identified for rollback. Historical snapshots
and independently installed commands can still refer to Python.

### Boundaries retained independently of the cutover

- [Cargo scratch](../../tools/ci/cargo-scratch.sh) sets the calling shell's
  environment **before** Cargo. The [Ubuntu adapter](../../.github/actions/native-setup/ubuntu.sh)
  installs APT inputs before builds. [MSVC activation](../../tools/package/msvc.cmd)
  calls Microsoft's batch environment in the caller. Keep these until their
  upstream invocations can consume the settings directly. YAML also retains
  runner setup, event filters, guarded GitHub CLI steps and file handoff.
  The final `Required` job deliberately has no checkout. Its Bash and
  jq check the runner's job names and conclusions independently of project
  code. The release steps keep tag reservation and GitHub writes next to
  their job permissions. The Rust planner and publisher own the decisions.
  Revisit these boundaries if the runner API or first trusted revision
  changes.
- [Alpine's runtime recipe](../../tools/package/appimage/build-runtime.sh)
  runs Make, Meson and Ninja in a minimal root without Rust. The outer Rust tool
  verifies pinned inputs, builds twice and compares the output. Meson requires
  Python. `skia-bindings` 0.157.0 also locates Python in its source-build
  path (`build_support/skia/config.rs`). The supported Android flow uses
  `no-compile` and checked archives. The [Linux symbol check](../../crates/pinch64-package/src/verify/libretro.rs)
  uses GDB. On Debian 13, `readelf -d` on GDB 16.3-1 showed a required
  `libpython3.13.so.1.0`. Conversely, `sdl3-ttf-src` in the lock includes a
  HarfBuzz CMake probe for Python but the Linux and MSVC desktop graphs
  omit SDL_ttf. Recheck upstream tools and features on upgrades.
- The [Android diagnostic](../../android/app/src/main/kotlin/io/github/boburning/pinch64)
  handles Android controller codes, surfaces, provider streams and ViewModel
  cancellation. `Storage.kt` recovers the legacy Android `AtomicFile` backup
  under the application lock before calling the Rust private writer. Remove
  recovery only when old slots no longer need it. [GameAudio](../../android/app/src/game/kotlin/io/github/boburning/pinch64/GameAudio.kt)
  binds focus, lifecycle and `AudioTrack` callbacks to the active request.
  Keep these with Android unless the framework moves this ownership into
  native APIs.
- Keep the Gradle wrapper, Kotlin build DSL, Android resources and Slint UI
  in the frameworks that own them. `site/app.js` and `site/catalog.js` execute
  in the browser. Node runs the actual search consumer. Moving that test to
  another implementation would remove evidence. Revisit these boundaries if
  behavior is duplicated across native and framework consumers.
- Guest C and assembly under `conformance` and `crates/pinch64-headless/tests/fixtures`
  encode hardware probes or independent libdragon workloads. Keep the
  `research/pinch64-hybrid/csrc` interpreters, native ABI and generated C backend
  independent from the Rust implementation being checked. Revisit only with
  replacement reference evidence or a backend change under the native decisions.
- The renderer export is a pinned submodule. Volk, the local `rfd` repair,
  SDL and renderer patches, generated shader banks, libretro bindings,
  checked binary inputs and generated skill mirrors have distinct upstream
  sources or generators. Follow [provenance and refresh procedures](../DEPENDENCIES.md)
  and keep manual patches separate. Prefer dropping patches on upstream fixes.

### Checks and measurements

- In the combined rehearsal, Cargo metadata showed no normal or build
  dependency between the 12 product crates and the 18 development packages.
  Headless tests alone crossed the boundary for fixtures, program and route.
  We checked 21 dependency trees including Linux, MSVC, both Android ABIs
  and the separate hybrid path. The dispatcher had no dependencies.
- In a separate Linux source export, `cargo xtask --help` built only the
  launcher in 0.84 s with a fresh target, cached crates and one build job.
  Adding `doctor`, `program`, `ci` and `hooks` help built six workspace
  packages in total, including the launcher and shared artifact library.
  Their warm medians through Cargo were 1,049, 945, 547 and 1,107 ms. The
  four binaries directly took 5.59, 7.62, 3.73 and 6.96 ms respectively
  over 15 alternating samples each. Cargo checks the worktree on every
  launch. Installed hooks avoid that work.
- With all four cutovers combined locally, 275 documented Cargo invocations
  and 28 direct command examples yielded 135 distinct help probes. All
  parsed. On Linux we traced child processes for 27 `cargo xtask` launches
  covering the 17 command groups. These included help, CI prerequisites,
  patch validation, 66 public ROMs, a site build and both shader banks.
  They ran the selected Rust packages and launched no Python interpreter.
  The trace did not cover every workflow or upstream build.
- All 66 generated cartridge images matched the legacy writer byte for byte.
  For the eight host archives, 7-Zip 25.01 found identical paths, methods,
  block assignments and extracted contents. File times and password salts vary.
  A Linux diagnostic APK comparison on the same debug and unsigned release files
  matched both hashes, library hashes, launchers, 37 JVM passes, four JNI passes
  and seven lint warnings. Device tests used synthetic ADB, UI and image inputs.
- On the Linux host below, the new and previous checks agreed on all 155 named
  hybrid expectations. The three executed suites passed 11, 184 and 17 cases
  and rejected a deliberate SRL/SRA mismatch. The waiter agreed on completed
  main push `b58645b6`. The metrics comparison used 13 reads per implementation
  over December 25 02:30–02:35 UTC, matching apart from observation time.
- A Linux core package rebuilt offline from its 168,812,674-byte source
  archive with identical core and symbols ZIPs at the package milestone.
  Mesa llvmpipe, SRAM and GDB probes passed. Two isolated Alpine builds
  matched the published preview 23 runtime prefix. Two repacks of that
  player matched each other. Xvfb needed explicit focus on the launched
  window to pass the moved-save check. FUSE mounting was unavailable in this
  cloud. These observations do not qualify a release.
- During program migration the archived map-key suite drove 459 calls and
  the origin suite drove 65. The native controls built and ran 25 scenarios.
  A Linux SIGINT during a four-million-field exploration used to publish
  74,888,890 bytes and exit successfully in the initial Rust version.
  It now exits 2 without publishing. Tests cover cancellation during staging.
- Rechecking the original files is part of a sweep cache hit. On Linux a
  two-case local sweep with unoptimized SHA-256 took 12.394 s fresh and
  3.229 s cached. With `profile.dev.package.sha2.opt-level = 1` the same
  two cases took 3.973 and 1.195 s. Both matched fresh and reused both
  checkpoints on repeat. These are single runs on a shared host. Use that
  setting for the dev profile and its inheritors. It leaves release and
  emulator execution settings unchanged.
- Against archived inputs, 217 player comparisons agreed on result and
  diagnostics. All 1,168 route cases agreed on status and output. Some
  diagnostics changed wording. A paired-ratio regression distinguishes
  `1.0000000000000007` and `1.0000000000000009` at a decision boundary.
  Oversized integer observations fail instead of becoming rounded evidence.
  A simulated PowerShell helper exited with a valid sample but left a
  descendant holding stdout for 17 s. The first Rust version waited 17.101 s
  and started the workload despite the 15 s deadline. Bounded I/O rejected
  the sample after 15.025 s and skipped the workload. Simulated WSL and
  Linux tests do not establish Windows timing or UI behavior.
  The [Windows x64 MSVC run](https://github.com/boburning/pinch64/actions/runs/52715027786/job/163146388391)
  separately exercised real contention, abandoned ownership, child arguments
  and exit status, and both clocks through process exit. The interactive
  Resume and Pause sequence still needs desktop verification.
- At fixed revision and time, all eight site files matched their predecessors
  byte for byte with zero and 24 releases, 345 revision entries and 458
  observations. Both reported the same missing archive parent (1191 → 1122).
- Two unpatched nemu64-test runs took 625 and 620 requests. Both returned
  all 1,121 entries (4,742 checks) in the published order with no
  skips or drops. A separate five-request run exercised stopped attempts,
  interruption and identity-checked resume. The shader checks agreed with
  the previous reader on 37 default and 28 storage32 modules.
- Built [both delay-slot ROMs](../../conformance/vr4300-delay-slot) with
  libdragon `98154daf` and mips64-elf GCC 16.2.0 (package `37360615130`).
  Rust and the verifier at `6e9414b3` printed identical addresses, words
  and hashes. Both failed on a damaged branch, title and packed payload
  in separate trials. Both probes reached `P64-SLOT DONE` in Pinch64 over
  12 fields. Original hardware remains a separate source of evidence.
- The replacement control clients matched 139 requests across 19 synthetic
  scenarios. A stalled child now reports the host deadline consistently.
  Against the real offscreen SDL desktop, the two positive cases passed.
  Negative controls reported exactly the first port's button bytes and
  the second launch's final SRAM word. The ordinary save advanced from 0
  to 1. In the documented ten-reply control session, only port 3 requested
  vibration and only its own guest input stopped the request.
  The uinput setup and 23 batches of events were checked without devices.
  These checks establish neither OS routing nor actual motor operation.
- Against the prior C++ decisions at `90871234`, 8,976 feature, memory
  and ranking cases agreed. Each RDRAM path passed 132 tests on Mesa
  llvmpipe 25.0.7. Running the forced-index check separately used two
  driver manifests for the same software device. The scoped loader
  counted format queries on both instances. This leaves physical GPUs
  and driver-specific defaults for hardware checks.
- With the Android game sources, Gradle ran 55 JVM checks without JNI
  and reported seven explicit skips. Loading the Linux host library ran
  all 62. The original shortcut bytes for `ABC` survived cold open,
  Forget and Remember. Tests exercise corruption, a failed read, cancellation,
  stale confirmation and a source URI that cannot round trip through UTF-8.
  Persisted grants still need an [Android device](../../android/README.md#file-shortcut).
- Installed hook p95 in ms, nearest rank over 20 fresh launches, Linux
  Git 2.56.1, earlier Python 3.12.14 at `b9ee4dff` and Rust debug builds
  with symbols off. No compilation during event processing.

  | Event | Previous | Rust |
  | --- | ---: | ---: |
  | SessionStart | 209.38 | 78.71 |
  | PreToolUse on Git status | 34.34 | 15.66 |
  | PreCompact | 94.56 | 69.96 |
  | Stop after a patch | 171.22 | 95.05 |
  | Git pre-commit | 447.48 | 193.04 |
  | Git pre-push | 505.63 | 105.59 |

  Installation excluding compilation took 95.85 and 950.05 ms respectively.
  The measurements describe this shared Linux host. Timing was not a merge gate.
  In a separate disposable clone, Git 2.56.1 and Codex CLI 0.172.0-alpha.2
  with fixed loopback responses exercised ten installed events. Discovery
  worked from the clone, a linked worktree and their subdirectories. The
  client withheld trust after a binary change. Rollback and uninstall
  restored the original state.

## Provisioning decision

Keep rustup, Cargo, the Gradle wrapper and host packages. Put only the few
additional binaries used by these jobs in [one input](../../tools/ci/aux-tools.toml).
The [Cargo alias](../../.cargo/config.toml) dispatches to non-default packages
with `--locked`. It needs no new global command or shell activation. A build
of the reference diagnostic needs none of the task packages. See
[Cargo aliases](https://doc.rust-lang.org/cargo/reference/config.html#alias)
and [cargo-xtask](https://github.com/matklad/cargo-xtask).

### Trial, December 30

Observed in one Debian 13 x86-64 cloud environment, four CPUs shared with
ongoing builds. Wall times describe these runs only. Rustup 1.29.3 already
had Rust 1.101.0 and 1.100.1. Registry sources were warm. We used isolated
mise data, cache and configuration, and copied rustup state for the Rust
trial. The Linux x64 release of mise 2026.12.21 was 80,880,362 bytes,
2.17 s by curl, 236 MiB unpacked. We verified the GitHub release digest.

We trusted a scratch `mise.toml` with `actionlint = "1.7.12"` and
`cargo-deny = "0.22.3"` under `[tools]`. Both resolved to Aqua. We ran
`mise lock --platform linux-x64 --platform windows-x64`, then
`mise install --locked` twice. The other variant also opted Rust into
`idiomatic_version_file_enable_tools` under `[settings]` with an unchanged
copy of `rust-toolchain.toml`. No second Rust version was declared.

| Observed operation | Two binaries only | Also reading the Rust file |
| --- | ---: | ---: |
| Generate both platform entries, including provenance downloads | 1.52 s | 2.05 s |
| First locked Linux install | 0.77 s | 1.92 s |
| Repeat locked install | 0.044 s | 0.068 s |
| Additional local data / cache | 15 / 4.8 MiB | 15 / 4.8 MiB |

- Both versions of mise configuration and direct download selected the same
  Linux binaries byte for byte. Direct curl transfers were 2,353,908 and
  5,046,992 bytes (0.38 and 0.56 s) before extraction. The conventional
  workflow already requires ShellCheck. Mise warned that its registry
  deprecates the actionlint entry. That warning concerns the registry.
- Rustup read 1.101.0 from the file. `RUSTUP_TOOLCHAIN=1.100.1 cargo -V`
  selected 1.100.1 directly and through the two-binary variant. Adding
  mise Rust support selected 1.101.0 in the same environment and updated
  the **copied** rustup to 1.29.4. `cargo +1.100.1 -V` still selected
  1.100.1. The prerequisite check rejected the mismatched toolchain.
  See [Rust selection in mise](https://mise.jdx.dev/lang/rust.html) and
  [rustup precedence](https://rust-lang.github.io/rustup/overrides.html).
- Median process startup over 15 warm version probes, direct / `mise exec`
  with Rust enabled, was 4.15 / 62.86 ms for actionlint, 0.96 / 57.29 ms
  for cargo-deny and 38.3 / 69.0 ms for Cargo. Shell activation or one
  `exec` per job changes this cost. We ran the same workflow lint with
  ShellCheck, local patch audit and bans/licenses/sources on the workspace
  twice. Direct runs took 4.84 and 4.80 s. One thin `mise exec` per run took
  4.54 and 4.67 s. All passed. These samples do not establish a speedup.
- At `767641e4`, `cargo xtask setup ci` with an empty target directory,
  two build jobs, no debug symbols and cached crates took 75.56 s including
  downloads. Reinstallation took 3.25 s and an offline `doctor ci` took
  2.23 s under load. The build directory was 103 MiB. An earlier prototype
  with the same limits took 47.51, 2.78 and 1.66 s respectively. The
  downloads and installed files matched in both trials. These timings
  exclude hosted queue time. Local users can reuse installed binaries
  directly. No installer runs per commit, hook event or ordinary build.

[Actions on the first cutover](https://github.com/boburning/pinch64/pull/2478)
reported Rust 1.101.0 on [Windows x64 MSVC](https://github.com/boburning/pinch64/actions/runs/52693139626/job/163074453349)
and [Ubuntu x64](https://github.com/boburning/pinch64/actions/runs/52693139711/job/163074525607).
The pinned Rust step took 13 s and 9 s respectively. The Ubuntu repository
tools step took 1 s after the developer test step had spent 83 s building
and running the Rust tools. These are hosted step durations with existing
runner inputs. We did not run mise on Windows.

We also tried [mise's Java backend](https://mise.jdx.dev/lang/java.html).
A separate scratch configuration with `java = "temurin-21.0.13.1+2.0.LTS"`
locked Linux and Windows x64 archives in 1.29 s. The Linux digest and
extracted JDK files matched the direct download (207,869,899 bytes).
The first locked install took 26.95 s and the next took 0.062 s. The tool
used 347 MiB of data and 200 MiB of cache in addition to mise itself.

We ran `cargo xtask doctor android` and the offline Gradle wrapper's
`:app:help` with a project configuration assertion, first directly, then
under `mise exec` and again in reverse order. All four selected Rust 1.101.0,
cargo-ndk 4.1.2, JDK 21.0.13.1, Gradle 9.9.4 and the three Android inputs
below. Gradle reported 45 and 47 s directly, 45 and 46 s through mise,
with existing SDK and Gradle caches. The direct run used `JAVA_HOME`.
Mise set it for us and would require maintaining an exact JDK release pin.
Neither route needed a new `local.properties` file. A directory with only
`javac` previously passed the doctor but failed to launch Gradle. Check
both `java` and `javac` against the [Gradle runtime's supported range](https://docs.gradle.org/9.9.4/userguide/compatibility.html#java_runtime).

### Alternatives and limits

| Option | What it controls and what another owner still supplies |
| --- | --- |
| [Mise](https://mise.jdx.dev/dev-tools/backends/) | The strongest alternative here is the two-binary variant. It saves installer code, handles [native Windows](https://mise.jdx.dev/installing-mise.html#windows), and locks download metadata for several platforms. It adds a bootstrap binary, config trust, [platform lock refresh](https://mise.jdx.dev/dev-tools/mise-lock.html) and registry decisions. On [CI](https://mise.jdx.dev/continuous-integration.html) it would also require pinning the installer and restricting cache saves. Restored install trees are trusted. A locked download cache is different. |
| [Aqua](https://aquaproj.github.io/docs/) | Declarative binary registry with its own pin and checksums. [Windows support](https://aquaproj.github.io/docs/reference/windows-support/) depends on the individual tool. Useful across many release assets. These two Linux releases already have checked digests and a Renovate rule for actionlint. |
| [Proto](https://titon.dev/proto/docs) | Supports Windows and Linux. Its [tool list](https://titon.dev/proto/docs/tool) delegates Rust to rustup and marks Java unstable. [Opt-in locks](https://titon.dev/proto/docs/advanced/lockfile) exclude native installers such as rustup. Another plugin and shim environment buys little for these jobs. |
| [asdf](https://asdf-vm.com/guide/getting-started.html) | Version selection via plugins, suitable in Linux or WSL2. It lacks native Windows support. [WSL](https://learn.microsoft.com/en-us/windows/wsl/setup/environment) has a separate Linux toolchain and filesystem. |
| [Nix](https://nix.dev/install-nix.html), [development containers](https://containers.dev/overview) | Can capture more Linux userspace including libraries and OS packages. Nix on Windows uses WSL2. A container needs an engine, client and maintained image. Neither environment exercises Windows MSVC, Win32 synchronization, actual USB grants or the owner's GPU. |
| [Just](https://just.systems/man/en/), [Task](https://taskfile.dev/docs/guide), [cargo-make](https://sagiegurari.github.io/cargo-make/) | Cross-platform command shortcuts and task dependencies. All add another command definition and installation. Cargo already selects packages and profiles. Actions owns job dependencies, concurrency and permissions. |

The two-binary trial leaves Rust alone and has a clear cold installation
advantage on this host. Here those tools serve the same Linux jobs, one
pinned release asset already has bot updates, and the Rust checks also run
as part of the repository tests. Retain the existing download hosts and one
review path for updates. Reconsider a locked manager if several platforms
need a growing shared binary set or if setup becomes a measured bottleneck.
The language used to implement a third-party tool played no role.

Mise's registry offered core Rust and Java, Android SDK via vfox and Android
CLI via HTTP, with no `cargo-ndk` short name in the tested registry.
The [Gradle wrapper](https://docs.gradle.org/current/userguide/gradle_wrapper.html)
still owns Gradle and its distribution digest. Gradle owns the pinned
[SDK and side-by-side NDK](https://developer.android.com/studio/projects/install-ndk).
The [version catalog](../../android/gradle/libs.versions.toml) supplies the
compile SDK, build tools and NDK to both Gradle and the Rust checks.
With [project properties](https://docs.gradle.org/current/userguide/build_environment.html),
a command-line override selected 35, 35.0.0 and 29.0.14206865 even though
the checker still expected 37, 36.0.0 and 30.0.16248370. Using
[Gradle's catalog](https://docs.gradle.org/current/userguide/version_catalogs.html)
kept the checked-in selection under that same override.
Rustup owns Android targets and [cargo-ndk](https://github.com/bbqsrc/cargo-ndk)
links the libraries. Neither tool version pins nor a container establishes
matching host libraries, drivers, hardware or timings. Windows lock resolution
was metadata only. We did not measure clean Windows or WSL setup, a fresh Rust install,
a clean Android host or [GitHub runner](https://docs.github.com/en/actions/reference/runners/github-hosted-runners)
startup. No runner, service or cache was added.
