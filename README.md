# Pinch64

A Nintendo 64 emulator built in Rust, working toward dependable play and a
shared foundation for emulation, recompilation and native execution.

**Early development.** Windows and Linux are the first complete desktop
targets. Follow the current build instructions and recorded evidence when
trying a development build; broader compatibility and release qualification
remain active work.

[Project website](https://boburning.github.io/pinch64/) ·
[Downloads](https://boburning.github.io/pinch64/#downloads) ·
[Tested compatibility](https://boburning.github.io/pinch64/#compatibility) ·
[Current work](https://github.com/users/boburning/projects/3) ·
[Contributing](CONTRIBUTING.md)

## Try or develop Pinch64

| What you want to do | Start here |
| --- | --- |
| Run a downloaded standalone player | Follow `PLAYER.md` in the extracted archive. The [player guide](tools/package/PLAYER.md) covers first launch, save backups and startup problems. |
| Build the current standalone baseline | [Frozen Qt player setup and controls](frontend/qt/README.md) |
| Develop the replacement standalone player | [Approved Slint migration](docs/SLINT_MIGRATION.md), tracked in [#370](https://github.com/boburning/pinch64/issues/370) |
| Install or build the RetroArch core | [Libretro guide](crates/pinch64-libretro/README.md) |
| Run a small public diagnostic | [Headless setup](docs/DEVELOPMENT.md#bootstrap-and-build-inputs) |
| Use desktop diagnostic tools | [SDL desktop guide](crates/pinch64-desktop/README.md) |
| Work on the Android diagnostic | [Android guide](android/README.md) |
| Understand what has been tested | [Compatibility evidence](https://boburning.github.io/pinch64/#compatibility) and [host verification scope](docs/TESTING.md#current-host-verification-scope) |

The [release list](https://github.com/boburning/pinch64/releases) owns published
versions and packages. Follow the instructions bundled with your package or the
guide linked from its release. Guides on `main` track development and can differ
from your downloaded version. The website derives download availability from those
releases and compatibility observations from the
[repository inventory](docs/compatibility.json). Each observation belongs to its
recorded build, host and scenario; a refreshed page does not retest a game.

## What we are building toward

**Dependable defaults.** Open a supported image and play with coherent graphics,
audio, controls and saves. Qualified automatic choices should make routine play
straightforward while keeping useful options inspectable and reversible.

**Progress worth protecting.** Saves, restoration and recovery should preserve
player progress and make failures understandable. Offline operation, no account
requirement, no automatic telemetry and deliberate diagnostic export are part
of the approved product scope.

**Shared execution technology.** One instance-owned machine underpins the
reference CPU/RSP, executable semantic IR and accelerated execution. Program
analysis, recompilation and native experiments should improve reusable
technology across games. Running a cartridge will not require a decompilation
or a separately compiled port. Generalized whole-game execution is a long-term
research objective; see the [execution strategy](docs/EXECUTION_STRATEGY.md)
for its capability levels and open questions.

The [product roadmap](docs/PRODUCT_ROADMAP.md) explains the intended experience
and expansion. The [implementation plan](docs/IMPLEMENTATION_PLAN.md) owns
milestone scope, and [Project #3](https://github.com/users/boburning/projects/3)
owns live priorities, dependencies and acceptance.

## Questions and help

[Ask a question](https://github.com/boburning/pinch64/issues/new) about setup,
configuration or unexpected behavior. Include your Pinch64 version, operating
system, whether you use the standalone player or RetroArch, and what you tried
when relevant. A plain question is enough; you do not need a work-package form.
Support is best effort, and questions or suggestions do not promise a change.

[Report a reproducible bug](https://github.com/boburning/pinch64/issues/new?template=bug_report.yml)
with the exact build, operating system, relevant hardware and settings, expected
behavior and steps to reproduce. Identify game content by revision or hash.
Keep game images, BIOS files, personal saves, credentials and private diagnostics
out of public reports. Use [private security reporting](SECURITY.md) for suspected
vulnerabilities.

## Help improve it

Start with [CONTRIBUTING.md](CONTRIBUTING.md). Check current claims before taking
work from the Project. Useful contributions include focused implementation,
reproducible bug reports, testing a documented workflow on a specified host,
and improvements to setup instructions.
Small, straightforward fixes can start with a pull request.

## Support Pinch64

If you enjoy Pinch64 and want to support its continued development, you can
[support Pinch64 on Ko-fi](https://ko-fi.com/boburning). Donations are
entirely optional. Pinch64 is and will remain free and open source.

## Engineering and credits

The [documentation index](docs/README.md) routes developers to the architecture,
accepted decisions, testing contracts and specialist tools.
[AGENTS.md](AGENTS.md) is the shared entry point for development agents.

Pinch64 uses paraLLEl-RDP as its initial renderer, Cranelift as its first CPU
native backend and SDL services where appropriate. The implemented standalone
player uses Qt Quick; new frontend work follows the approved
[Slint replacement](docs/SLINT_MIGRATION.md). Qt-specific development is frozen
while the migration preserves its working behavior and replaces its delivery
pipeline. The [dependency guide](docs/DEPENDENCIES.md) records the selected
versions, upstream work, provenance and distribution requirements.

Original Pinch64 code is **GPL-3.0-or-later**; third-party material keeps its own
notices and terms. See [COPYING.md](COPYING.md) and [LICENSE](LICENSE).
