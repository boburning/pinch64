# Pinch64

A Rust N64 emulator being built around dependable defaults, deterministic guest
execution, and one shared core for desktop, Android, libretro, and headless tools.

The long-term goal is shared Pinch64-owned emulation, program analysis,
recompilation and native execution technology. Knowledge recovered from games
should improve the common compiler and diagnostics; native experiments should
contribute reusable behavior and evidence back to the machine.

| Interface | Implemented path |
| --- | --- |
| [Qt standalone](frontend/qt/README.md) | Load a local cartridge, play, pause/resume, end the session and save ordinary cartridge progress on the tested Linux and Windows configurations. |
| [SDL desktop diagnostic](crates/pinch64-desktop/README.md) | Exercise covered cartridge sessions, input, renderer, audio and diagnostic control. |
| [Libretro core](crates/pinch64-libretro/README.md) | Exercise covered cartridge sessions through the frontend's callbacks and save memory. |
| [Android diagnostic](android/README.md) | Run the M1 diagnostic through the Kotlin/JNI APK. |
| [Headless diagnostics](docs/TESTING.md#headless-cartridge-field-runs) | Run public cases, bounded authenticated boot and renderer-backed field checks. |

See [host verification scope](docs/TESTING.md#current-host-verification-scope)
and [Qt evidence](docs/TESTING.md#frontend-integration-qualification) for the
tested boundaries.

[Project board](https://github.com/users/boburning/projects/3) ·
[Implementation issues](https://github.com/boburning/pinch64/issues) ·
[Documentation](docs/README.md) · [Contributing](CONTRIBUTING.md)

## The intended experience

Open a supported N64 image and play with dependable graphics, audio, controls,
saves, and restoration. Pinch64 should choose the hardware configuration and
qualified execution paths without asking players to select CPU engines, RSP
implementations, graphics plugins, or timing workarounds.

Automatic decisions are a product principle alongside accuracy, performance,
preservation, privacy, portability and maintainability. Pinch64 should also
choose usable controls and presentation, protect progress, and explain
available options. Apply qualified defaults offline and let players inspect,
override or restore Auto where they own the choice.
[Automation roadmap](docs/PRODUCT_ROADMAP.md#automatic-player-experience)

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
- Reference CPU/RSP behavior and executable semantic IR underpin acceleration.
  Cranelift is the selected first CPU native backend.
- paraLLEl-RDP and its existing shaders as the initial renderer. Retain
  paraLLEl-RSP as a comparator under D18.
- Qt Quick/QML for the [standalone player](frontend/qt/README.md), shared Rust
  application/session services, and a narrow native presentation boundary. Retain useful SDL3 services
  and the existing desktop/Android diagnostics; qualify shared QML for Android.
- Optional compiled-code reuse and known-code preparation after native execution
  qualifies, using the same semantics and code-lifetime owner as demand JIT.
- Scoped decompilation-assisted analysis and native specialization, plus an
  early authored native-service experiment. Later native-game delivery must
  demonstrate shared implementation across games and qualify its runtime contract.
- Automatic performance and quality control using qualified host-side controls.
  It preserves guest timing and correctness, respects manual choices, and uses
  startup-only settings where live transitions are not qualified.

The machine, reference CPU/RSP, executable CPU IR, paraLLEl-RDP, Qt player and
diagnostic adapters exist in early form. Headless and SDL cartridge diagnostics can
[opt into guarded native CPU execution](docs/TESTING.md#opt-in-cranelift-cpu-diagnostic)
on supported hosts. Production native qualification, persistent code reuse,
native services and automatic quality control remain roadmap work.
See the [architecture](docs/ARCHITECTURE.md), [decision register](docs/DECISIONS.md),
[frontend delivery plan](docs/FRONTEND.md), and
[full implementation plan](docs/IMPLEMENTATION_PLAN.md) for their boundaries.

Pinch64 aims to support documented software-visible N64 hardware over time,
including regional and third-party peripherals and modern homebrew devices.
The [hardware inventory](docs/PERIPHERALS.md) records current capabilities,
research gaps and which devices can share a protocol or host mapping.

## Roadmap

The [approved plan](docs/IMPLEMENTATION_PLAN.md#7-milestone-roadmap-and-work-packages)
defines milestone scope and work packages. GitHub Issues and the linked Project
own assignment, dependencies, evidence, and current status.

| Milestone | Intended outcome |
| --- | --- |
| M0 | Contracts, small workspace, deterministic diagnostics, and measurement |
| M1 | PC desktop/libretro diagnostics and early portable host boundaries |
| M2 | Coherent machine and reproducible gameplay |
| M3 | Qualified accelerated execution and rendering |
| M4 | Complete desktop/libretro workflows, followed by Android |
| M5 | Compatibility evidence, performance qualification, and packages |
| M6 | Optional execution/native research, player tools, standalone netplay and hardware expansion |

M3 includes two optional cache/preparation evaluations. Optional rewind/runahead
and M6 work do not block beta. Four-port local play belongs to the beta path. [Multiplayer delivery](docs/MULTIPLAYER.md) also defines when frontend-owned online play can qualify. Full Android product qualification applies to
the Android release. Current milestones advance on their relevant PC-qualified
behavior; unverified hosts do not block that path. The [milestone exit criteria](docs/IMPLEMENTATION_PLAN.md#7-milestone-roadmap-and-work-packages)
define the evidence required. The [product roadmap](docs/PRODUCT_ROADMAP.md)
links the measured outcomes and phased expansion.

The [unified execution sequence](docs/IMPLEMENTATION_PLAN.md#unified-execution-delivery)
allows analysis and bounded native-service research to begin on usable slices.
M6 is an acceptance phase, not a requirement to wait for every M5 issue or the
first release. Optional cache, analysis and native-runtime experiments add no
beta gate.

### Current focus

See [Project #3](https://github.com/users/boburning/projects/3) for active slices
and ready work. The plan's [unified execution sequence](docs/IMPLEMENTATION_PLAN.md#unified-execution-delivery)
explains how gameplay and acceleration work build on the same machine contract.

## Development

Start with [CONTRIBUTING.md](CONTRIBUTING.md), the [task index](docs/README.md),
and the [shared agent instructions](AGENTS.md). Use the same documented setup
and checks on capable local and cloud runners.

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
