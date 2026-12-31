# Pinch64

Pinch64 is an open-source **Nintendo 64 emulator** written in Rust. It runs your
own games offline without an account or a BIOS. Our long-term goal is to
turn the same cartridge image into a native build that runs game code
directly on your computer.

**Early preview.** The standalone player and RetroArch core are available
for Windows and Linux (x64). Expect bugs, slowdowns and audio gaps.

[Download previews on GitHub](https://github.com/boburning/pinch64/releases) ·
[Check game compatibility](https://boburning.github.io/pinch64/#compatibility) ·
[Follow development](https://github.com/users/boburning/projects/3)

## Try the standalone player

You need a Vulkan 1.1 graphics driver and a legally obtained game image.
**Updating?** Save in the game, close Pinch64 and back up your profile first.
Save states can stop working between versions.

1. In the release notes, choose the **player** for your system. Check the
   guide linked there for your version's requirements and known issues.
2. On **Windows**, extract the whole ZIP and run `pinch64.exe`.
   On **Linux**, make the AppImage executable and open it. Without FUSE,
   extract the tar archive and run `./bin/pinch64` instead.
3. Select **Open game** and choose a `.z64`, `.n64` or `.v64` file.
   Press **Enter** for Start or **Esc** to pause. See **Controls…** for
   keyboard and gamepad mappings.

Using RetroArch? Choose the separate core ZIP and follow the release's
libretro guide. The [player guide](tools/package/PLAYER.md) and
[RetroArch setup](crates/pinch64-libretro/README.md#install-the-cartridge-core-in-retroarch)
track development and can differ from your download.

## What has been tested?

Check the results for your edition and platform. **Early test only** can
mean a game booted or a tester played one section. For example, in a
[Windows test of Super Mario 64](https://boburning.github.io/pinch64/#observation-sm64-us-first-star-windows-preview14),
the first star survived a restart, but the player ran short of audio samples.
The test stopped in the first course.

Each [test record](docs/compatibility.json) identifies its build and scenario.
[Playable](docs/TESTING.md#compatibility-evidence-levels) requires a representative
session at full speed with working video, sound and controls. If the game
saves progress, it must survive a restart.

## From emulation to native builds

The emulator runs your game without a separate port or decompilation.
Pinch64 is committed to scalable, correct, performant native execution of games'
own code and to program understanding that can be reused across games.
Its [current main route](docs/DECISIONS.md#december-31-automatic-compilation-is-the-current-main-route)
is the emulator compiling a game's busy functions while it plays, with nothing
prepared for each game. That is experimental, no released build includes it, and
it is not meant as the final design.
[Per-game native builds](docs/DECISIONS.md#december-26-committed-direction) were
the earlier main route and continue as research on a small selection of games.
Outside the player, research tools analyze recorded runs, map game functions and
[compile them ahead of time](tools/bench/README.md#compile-a-native-function-plan).
An interpreter handles the remaining code. To check the result, researchers
replay the same inputs and compare memory and registers with the interpreter
at each checkpoint.

[Early trials](docs/DECISIONS.md#december-27-catalogue-scope) matched the
interpreter on specific routes but showed no reliable speedup.
[Automated recompilation](docs/EXECUTION_STRATEGY.md) across the
catalog and game-specific enhancements for native builds remain research
goals. The [faster runtime for the first PC beta (D34)](docs/DECISIONS.md#d34-delivery-boundaries)
works without per-game builds.

## Questions and help

[Ask a setup question](https://github.com/boburning/pinch64/issues/new) in plain
language or [report a bug](https://github.com/boburning/pinch64/issues/new?template=bug_report.yml).
Include the build, operating system, player or core, and what you tried.
For bugs, give steps, relevant settings and hardware, and expected and actual
results. Support is best effort.

Identify games by revision or hash. Keep game images, BIOS files, personal
saves, credentials and private diagnostics out of public reports.
[Report security concerns privately](SECURITY.md).

## Contribute

[Build the desktop player](crates/pinch64-slint/README.md#build-from-source)
or [run a small diagnostic without a game](docs/DEVELOPMENT.md#bootstrap-and-build-inputs).
The [engineering guides](docs/README.md) cover architecture, verification,
Android diagnostics and other tools. See the [product roadmap](docs/PRODUCT_ROADMAP.md)
for the intended experience.

Testing a guide on your system or sharing a reproducible problem helps.
[Learn how to claim work and submit changes](CONTRIBUTING.md).
AI agents do most of the development. Substantive changes require
[independent review](docs/DEVELOPMENT.md#independent-review).
[AGENTS.md](AGENTS.md) is the shared starting point for agents.

You can also [support Pinch64 on Ko-fi](https://ko-fi.com/boburning).
Donations are optional. Pinch64 will remain free and open source.

## License and credits

Original Pinch64 code is [GPL-3.0-or-later](LICENSE). The combined Slint
player is GPL-3.0-only. [Artwork and third-party terms](COPYING.md) apply
separately. See the [dependency credits](docs/DEPENDENCIES.md) for
paraLLEl-RDP, Cranelift, SDL, Slint and other upstream work.
