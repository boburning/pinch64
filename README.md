# Pinch64

A Rust N64 emulator being built around dependable defaults, deterministic guest
execution, and one shared core for desktop, Android, libretro, and headless tools.

**Status: M0 complete; M1 in verification; M2 and M3 in progress.** Pinch64
does not run games yet. The M0 reference diagnostics and M1's PC desktop/libretro
diagnostic adapters are done. M1-04's ARM64/Android preparation evidence is in
Verification; native ARM64 and physical Android qualification remain pending.
M2 work is building the coherent machine: reference CPU and RSP behavior,
authenticated cold boot through production IPL3, cartridge save hardware, Joybus
controllers and accessories, device timing, and paraLLEl-RDP/VI integration. M3
has started on executable CPU IR; the first Cranelift backend is still being
evaluated and is not merged. The headless executable runs diagnostic case
manifests, a bounded authenticated IPL3 boot of a raw cartridge image, and
cartridge field runs that report scanout and memory digests. The
project board below shows current package status; no compatibility claim is made
yet.

[Project board](https://github.com/users/boburning/projects/3) ·
[Implementation issues](https://github.com/boburning/pinch64/issues) ·
[Documentation](docs/README.md) · [Contributing](CONTRIBUTING.md)

## The intended experience

Open a supported N64 image and play with dependable graphics, audio, controls,
saves, and restoration. Pinch64 should choose the hardware configuration and
qualified execution paths without asking players to select CPU engines, RSP
implementations, graphics plugins, or timing workarounds.

The machine will execute ordinary cartridge programs and arbitrary RSP microcode.
Running a game will not require a decompilation or a separately compiled port.
Offline operation, no account requirement, no automatic telemetry, and deliberate
diagnostic export are part of the approved scope.

Windows and Linux are the first complete desktop targets, with a first-class
libretro core. Routine development, review, and merge can use applicable execution
evidence from capable authorized local/cloud runners without access to the owner's
PC. That PC remains the current hardware-specific product/performance reference.
Preserve ARM64/Android portability early; unverified product-device qualification
remains pending without blocking the qualified PC path. Steam
Deck testing is optional, and H700/RK3566 are possible future targets, with no
device availability or support claim assumed. See [host verification scope](docs/TESTING.md#current-host-verification-scope).

[Android development on the PC](docs/TESTING.md#optional-android-development-on-the-pc)
is documented as an optional roadmap route. Android Studio/AVD setup and the
owner's available Xiaomi phones add optional testing opportunities without
creating new milestone or PC-release requirements.

## Engineering direction

- One instance-owned Rust machine with explicit guest state, guest time, memory
  visibility, and resumable operations.
- Reference CPU/RSP behavior and executable semantic IR before acceleration.
  Cranelift is the first CPU native backend candidate.
- paraLLEl-RDP and its existing shaders as the initial renderer; evaluate
  paraLLEl-RSP against the same timing, state, and inspection contracts.
- SDL3 desktop services, an initial egui interface, a Kotlin Android shell, and
  thin frontend adapters around the same core.
- Optional compiled-code reuse and known-code preparation after native execution
  qualifies. Broader AOT and native exports remain later experiments.
- Automatic performance and quality control using qualified host-side controls.
  It preserves guest timing and correctness, respects manual choices, and uses
  startup-only settings where live transitions are not qualified.

These are approved directions, partly implemented. The machine, reference CPU/RSP
behavior, executable CPU IR, paraLLEl-RDP, and the thin diagnostic adapters exist
in early form. Native backends, code reuse, egui, and automatic quality control
are not implemented yet.
See the [architecture](docs/ARCHITECTURE.md), [decision register](docs/DECISIONS.md),
and [full implementation plan](docs/IMPLEMENTATION_PLAN.md) for their boundaries.

## Roadmap

The approved plan contains 40 work packages. GitHub Issues and the linked Project
own assignment, dependencies, evidence, and current status.

| Milestone | Intended outcome | Packages |
| --- | --- | ---: |
| M0 | Contracts, small workspace, deterministic diagnostics, and measurement | 5 |
| M1 | PC desktop/libretro diagnostics and early portable host boundaries | 5 |
| M2 | Coherent machine and reproducible gameplay | 6 |
| M3 | Qualified accelerated execution and rendering | 9 |
| M4 | Complete desktop/libretro workflows, followed by Android | 8 |
| M5 | Compatibility evidence, performance qualification, and packages | 5 |
| M6 | Optional enhancement and hardware expansion | 2 |

M3 includes two optional cache/preparation evaluations. Optional rewind/runahead
and M6 research do not block beta. Full Android product qualification applies to
the Android release. Current milestones advance on their relevant PC-qualified
behavior; unverified hosts do not block that path. The [milestone exit criteria](docs/IMPLEMENTATION_PLAN.md#7-milestone-roadmap-and-work-packages)
define the evidence required; merging code alone does not satisfy them.

### Current focus

M2 aims at reproducible gameplay through normal boot, with M3-01/M3-02
lowering covered CPU work into IR, and later native code, under the same
machine contract. The [first implementation assignment](docs/IMPLEMENTATION_PLAN.md#14-first-implementation-assignment)
records how M0 was bounded. GPU qualification, automatic-quality control, and
complete frontend applications follow in their own milestones.

## Development

Read [AGENTS.md](AGENTS.md) for the shared agent policy and
[DEVELOPMENT.md](docs/DEVELOPMENT.md) for review, CI, integration, and cleanup.
The [portable development workflow](docs/DEVELOPMENT.md#portable-local-and-cloud-development)
keeps setup and commands in the repository so local and cloud runners use the
same checks. CLAUDE.md imports the same shared policy; no provider-specific
handbook or owner-PC connection is required for ordinary work.
Substantive changes require [independent technical review](docs/DEVELOPMENT.md#independent-review)
at a depth proportional to the consequences and uncertainty, applicable checks,
and a guarded PR merge.
Testing must establish behavior with independent expectations and reproducible
failures; arbitrary coverage targets and exhaustive per-PR matrices are excluded.

From a fresh checkout with Rustup and the platform linker available, run
`cargo build --locked -p pinch64-headless` and
`cargo run --locked -p pinch64-headless -- --version`. See the
[setup and checks](docs/DEVELOPMENT.md#bootstrap-and-build-inputs) for native
prerequisites, required CI commands, and the ARM64 cross-build.

## License and provenance

Original Pinch64 code is licensed under **GPL-3.0-or-later**. See
[COPYING.md](COPYING.md) and [LICENSE](LICENSE). Third-party material retains its
own notices and terms. Games, proprietary firmware, and private user data do not
belong in the public repository or test fixtures.
