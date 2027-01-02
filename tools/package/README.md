# Packages

Build a [standalone player candidate](#standalone-player-candidate) or the
[libretro core](#libretro-core). Both use committed source and the renderer
revision recorded in that source. Both print archive and binary SHA-256
digests. You can also prepare a [driver check](#vulkan-driver-check) on
demand. These commands keep their outputs local.

Run `cargo xtask package --help` from the workspace root. The [Rust
packager](../../crates/pinch64-package/src/lib.rs) uses Cargo’s pinned
graph and has no dependency on emulator binaries. Its producers export
the requested commit into private temporary build directories. Use a
short temporary path with space for a full build and vendored source.
The output directory receives only completed artifacts. A failed attempt
may leave an empty output directory.

For repeated builds or large source archives, CI compiles the same command
once with `cargo build --locked --release -p pinch64-package`. Replace
`cargo xtask package` with `target/release/pinch64-package` (add `.exe`
on Windows) to use that optimized binary. Compile it in the trusted
checkout before providing GitHub credentials to a command that needs them.

Cargo owns the dependencies for archive I/O, checksums, X11 and native
API bindings. The Rust packager runs no Python scripts and needs no
Python Xlib module. Keep the dependencies of the external tools it calls.
Meson needs Python inside the Alpine AppImage build. On Linux, install
GDB with its distribution dependencies for the symbol check. Some GDB
builds link `libpython` even when running in batch mode.

## Vulkan driver check

To compare the same authored renderer fixtures on another machine, build
on native Linux x64 or Windows x64. Use the repository Rust toolchain,
Git and a C++17 compiler. Linux needs binutils. On
Windows use an x64 developer prompt with MSVC 14.44, dumpbin and its
Visual C++ redistributables. Use a short, new output
path and keep Linux build paths free of whitespace.

```sh
git submodule update --init third_party/parallel-rdp-standalone
cargo fetch --locked
cargo xtask package rdp --out NEW_DIRECTORY
```

The command exports HEAD and its pinned renderer, then builds offline.
It stages the integration executables Cargo reports and a native runner,
checks the selected test names, and prints the archive SHA-256. Keep
the digest with the Linux tar.gz or Windows ZIP. The archive contains
[run instructions](DRIVER.md), notices, direct runtime imports and
a manifest of the recipe, source, fixture expectations and file hashes.
No driver or Vulkan loader is bundled. Use the target's installation.

For qualification, extract a fresh copy on the target and follow the
included README. Check both default selection and forced mirroring in
the resulting local report. A device may need mirroring in both passes.
The runner requires the actual fallback reason to match each selection.
A missing observation, including a second renderer in a reconstruction
test, fails that case. The [fixture list](../../crates/pinch64-rdp/examples/driver-check/fixtures.json)
records expectation provenance and coverage limits. These checks are
optional diagnostics. Publication and release qualification remain separate.

## Standalone player candidate

Build a native x64 candidate on the host that will run it. The checked-in
[Linux](../../.github/workflows/player.yml) and
[Windows](../../.github/workflows/windows-player.yml) workflows select the
compiler and call the [Ubuntu setup](../../.github/actions/native-setup/ubuntu.sh)
and [MSVC setup](msvc.cmd). No external game, profile or artwork is an input. Keep those files outside the source tree and output directory.

### Build the desktop player

Use Git, the repository's Rust toolchain, a C and C++ compiler and CMake.
SDL builds from source and the renderer builds the pinned paraLLEl-RDP
export with the local patches. Initialize the renderer and run Cargo from
the repository root. Use a new writable test profile when you start the
result.

```sh
git submodule update --init third_party/parallel-rdp-standalone
cargo build --locked --release -p pinch64-slint --no-default-features --features player --bin pinch64
```

- On Windows use a Visual Studio x64 developer prompt with MSVC 14.44,
  the Windows SDK and Ninja. Start `target\release\pinch64.exe`.
- On Ubuntu 24.04 install the development headers for Fontconfig, audio,
  input and the desktop. Use a working Vulkan driver and loader. Start
  `target/release/pinch64`. The package boot check also needs Xvfb, xauth,
  the XTEST extension and a Vulkan device. CI uses Mesa's software Vulkan driver.

On Ubuntu 24.04 with the standard `ubuntu.sources` file, install
`build-essential` and use the same package list as the hosted job.

```sh
bash .github/actions/native-setup/ubuntu.sh player
```

The production player runs games on the fast engine, in rooms too, with
native RSP. In `MANIFEST.json`, `"cpu": "native"` says that the fast engine
[compiles busy CPU functions](../../docs/ARCHITECTURE.md#compiled-cpu-functions)
and interprets the rest. Its Slint
interface uses Winit with FemtoVG and WGPU by default. Software UI startup
is available separately. The guest still uses the Vulkan renderer.
[PLAYER.md](PLAYER.md) explains profile selection and how to start an
extracted player from any directory.

### Make a candidate

Use a fresh output path. The
Windows compiler tools must include the matching x64 Visual C++ release
redistributables. On Linux use paths without whitespace for Cargo and
build inputs. Run these commands on either host.

```sh
cargo fetch --locked
cargo xtask package player --revision HEAD --out NEW_DIRECTORY --tests --source --verify
```

- The packager exports the named commit and pinned renderer, builds a
  release binary, checks the selected target graph and stages the player.
  Use the command from the revision being packaged. Uncommitted changes
  stay outside the export.
- `--tests` runs the player service and generated UI tests with inspection
  enabled **after** staging the production binary. The expected controls
  and progress cases must appear and pass, including the decision to close a
  room with unsaved progress. The semantic UI test uses supplied room
  observations. A separate [two-player test](../../docs/TESTING.md#network-rooms)
  needs Vulkan and runs in Linux CI. Neither check establishes a native
  picker or live GPU presentation.
- `--source` writes the corresponding source with versioned crates from
  the Cargo cache. With `--verify` the packager rebuilds it offline under a
  second path with an empty Cargo home and compares the complete player
  archives. Without `--source`, verification repeats the Git export.
  Compare on the same host with the same toolchain. A successful offline
  comparison writes a `.source-sha256` file next to the player with the
  player archive digest and the digest of every source path and file body.
- <a id="profile-training"></a>`--pgo` optimizes the player with a host
  profile from the [shared trainer](../../crates/pinch64-package/src/training.rs).
  Install the toolchain's profile tools first with `rustup component add llvm-tools-preview`. The
  packager resolves both packages in one Cargo command and rejects a
  change to any linked crate's features. A profile only applies to identically
  built crates. Selecting only the `pinch64-trainer` binary skips building
  the desktop UI or the final core with instrumentation. The trainer runs
  on the benchmark images that [`pinch64-fixtures`](../../crates/pinch64-fixtures)
  generates, 45 fields each, and on the [training
  scene](../../crates/pinch64-headless/tests/fixtures/libdragon-training/README.md)
  for 300 fields, each once on the fast engine and once on the exact one.
  The scene has to report the engine. It draws, lights and mixes as a 3D game does; the
  other images draw nothing. Training on them alone made installed
  Windows players
  [3 to 4% faster](https://github.com/boburning/pinch64/issues/1264#issuecomment-7909717597)
  at `21cf47ce`, but games 2 to 10% slower than no profile at `2c85fed6`, with
  more of the work in drawing (headless, one Linux VM). `--discard-draws` runs the drawing
  commands and their timing without a Vulkan device, which hosted Windows
  runners lack. Images run by name from their directory so the build path
  cannot change the counts, with `PINCH64_*` overrides removed. It merges the
  raw profiles in that order on one thread. In a parallel merge, the number of
  available CPUs can change how LLVM groups calls to generated RSP code,
  changing the profile digest even for identical raw files. The merge excludes
  functions with `cranelift` or `RandomState` in their names because their
  counts vary between runs, and the SHA-2 crate's processor check, which counts
  differently on Intel and AMD. Functions that training never entered, such as the
  renderer's, are removed after the merge: a count of zero would have them
  built for size, and [one game's heaviest second took 14% more CPU time](https://github.com/boburning/pinch64/issues/1264#issuecomment-8194995879)
  than without a profile on a Steam Deck. The trainer compiles RSP blocks on
  the emulation thread. A player has a second thread for that, but then the
  counts depend on when each block is ready. For the same reason the
  training scene's fast run uses `--compile-cpu check`, which compiles each
  burst's CPU functions in place. Calls into generated code are removed too:
  the profile tells that code apart by address, and an allocator may or may not
  reuse a released one. `--verify` repeats the training and
  compares the resulting packages byte for byte. The indexed profile also
  holds the instrumented build's ID, which follows the build path, so the
  packager digests the profile's text form. No private game, recording or stored
  profile is an input. The package `MANIFEST.json` records the images, the
  engines, that digest and the `llvm-profdata` version under `profile_guided`. The
  instrumented build adds a release build of the emulation crates and training time. The
  packager deletes its build tree and raw profiles after merging. The candidate
  and release workflows build both players this way, and `cargo xtask package libretro --pgo`
  trains the libretro core with the same images. Pull requests
  [don't](#candidate-and-release-scope). Without `--pgo` either command still
  fails if training would change its package's crate features. Guest results must not
  change. A profile changes only host code generation. In headless runs on a
  Linux VM, link-time optimization on top made games slower and doubled the
  build time.
  [Measurements](https://github.com/boburning/pinch64/issues/1264#issuecomment-8147903060)
- The outputs are `pinch64-player-<commit12>-x86_64-pc-windows-msvc.zip`
  or `pinch64-player-<commit12>-x86_64-unknown-linux-gnu.tar.gz`, plus
  `pinch64-<commit12>-source.tar.gz` when requested. Keep build directories
  private. Preserve the candidate and evidence before retiring those
  directories under the [cleanup procedure](../../docs/DEVELOPMENT.md#build-output-cleanup).

### Verify the installed player

Verify a trusted package from this build with
`cargo xtask package check-player PACKAGE`. The checker compares
the manifest with every installed file, checks engine selection, executable
layout and license texts, and requires the Windows runtime DLLs. It does
not authenticate a download. Use the release checksums before opening one.

For a Linux candidate, check both the archive and the
[AppImage](#linux-appimage) on a private X11 display.

```sh
xvfb-run -a cargo xtask package check-player --boot PACKAGE.tar.gz
xvfb-run -a cargo xtask package check-player --boot PACKAGE.AppImage
```

The player starts from a different working directory, with its software
UI, dummy audio and a fresh profile. A public boot guest must paint red
in the player's own mapped window and write the expected 32 KiB SRAM.
The checker requests a normal window close, requires a successful exit
and checks the save again. Slint must report the software renderer in
its startup diagnostics on both runners. This covers the X11 path. For a local development
build the same guest check is available with `--binary target/debug/pinch64`.
Both then start the player as a launcher would, with `--exit-after-game`
and a guest in a folder with spaces and non-ASCII names: ending it from
the pause menu (with `--fullscreen`, which Xvfb without a window manager
does not apply) and closing the window during play must each exit with 0
and keep the save, and a missing game must keep its window until it is
closed, then exit with 3. Next, a copy with the
[portable marker](../../crates/pinch64-slint/README.md#try-a-profile-beside-the-application)
plays a guest from its own folder. After that folder is renamed and moved,
the recent game on Home must play and keep what is in its save, and no
ordinary profile may exist. Last, a wrong option and a missing display
must each end the player with its documented status and one connection to
the desktop's session bus, where it says why. Help, and a wrong option in
a terminal, must make none.

On native Windows, run
`cargo xtask package check-player PACKAGE.zip --windows-session`.
For a local build, use `--binary target/debug/pinch64.exe --windows-session`.
The candidate workflow extracts to a path containing a space,
starts Home from another folder, checks loaded CRT paths and closes the
window normally. Home must also open on Direct3D while `PATH` holds an
unusable `dxcompiler.dll`, as another program can leave there. The workflow
then starts the player with a wrong option, which must show a message window
and exit with 2 once that is closed. Record actual guest GPU, input, native picker, audio
device and profile upgrade coverage separately on supported machines.

### Candidate and release scope

An owner-selected `player-candidate-*` tag or manual dispatch of the two
workflows exercises both candidate paths. Check the tested SHA before
comparing evidence. Only the release workflow requests retained player
artifacts. It takes the matching source from the Linux libretro job. The
Linux and Windows player jobs each upload a player archive and its rebuild
receipt. The Linux job also supplies the AppImage and its runtime sources.
The receipts stay internal to assembly.

On pull requests, the Windows workflow runs `cargo xtask package player --tests` alone, then
the same installed checks. It proves that the package builds, passes its
tests, matches its manifest and opens, and that training would keep the
player's crate features. It does **not** prove that:

- the package rebuilds byte for byte, or offline from its source archive
- the instrumented build and training work and give a reproducible profile
- the profile-guided player builds and passes the tests

A manual run, a `player-candidate-*` tag and every
[preview](../../docs/DEVELOPMENT.md#preview-releases) build prove those. A
failure there stops the preview, and the run says what PRs skip. Before
merging a change to the profile steps, the trainer, the training scene,
[`pinch64-fixtures`](../../crates/pinch64-fixtures), the source archive or the toolchain, dispatch the
workflow. Other changes can also upset reproducibility, and then the next
preview fails.

```sh
gh workflow run windows-player.yml --ref BRANCH
```

The player manifest records the hashes of the running package tool's Rust
sources, build script and manifest as captured when Cargo built that tool.
The player guide hash comes from the selected commit.

Both player builds also unpack the private, newly written archive with
`cmake -E tar xf`. The extracted paths, hashes, sizes and (on Linux)
executable bits must match the stage before the package leaves the build.

The Windows core's workflow still rebuilds and compares the core on a pull
request, and checks its features, but builds it without `--pgo`. For a change
to the profile steps, dispatch `windows-libretro.yml` too.

The 31 successful profile-guided jobs of December 28 and 29, 2026 took 50 to 90
minutes of their 90. In a sample of 11, two instrumented builds and two training
runs took 21 to 40 minutes, two optimized builds 21 to 36 and the tests 5 to 7.
Without the profile work, the source archive and the rebuild, those 11 would
have taken 17 to 28 minutes.
[Measurements](https://github.com/boburning/pinch64/issues/41#issuecomment-8204781987)
Those jobs also built the whole desktop player with instrumentation. See the
[later measurements](https://github.com/boburning/pinch64/issues/41#issuecomment-8208307509)
for the trainer-only build. With it, the eight profile-guided Windows jobs of
December 30, 2026 took 40 to 53 minutes and the seven Linux ones 34 to 47.
The 90-minute limit therefore stays. Raise it only with a new measurement.

`MANIFEST.json` records the commit, renderer revision, toolchain, Slint
version, selected features and file hashes. See `THIRD_PARTY.md`, the
`licenses/` tree and `SBOM.cdx.json` for the components in the combined
GPL-3.0-only player. Original Pinch64 source remains GPL-3.0-or-later.
[Supplemental texts](licenses/NOTICES.txt) document their upstream inputs.

The desktop players link [patched rfd](../../third_party/rfd-0.18.0/PINCH64.md)
from the Pinch64 commit, and on Linux
[patched accesskit_unix](../../third_party/accesskit_unix-0.24.2/PINCH64.md).
Their SBOMs identify each linked patch and hash its directory,
including the provenance record and license. As in the source receipt, sort
the files by their slash-separated paths relative to that directory. For each
file, feed the UTF-8 path, one zero byte and the raw SHA-256 of the file into
the SHA-256 of the tree. Registry crates keep their `Cargo.lock` archive hashes.

Keep earlier releases' Qt and ICU sources available under the tags and
links in those releases. Use their own guides for library replacement.

### Linux AppImage

`cargo xtask package appimage` turns the Linux player archive into
`pinch64-player-<commit12>-x86_64-unknown-linux-gnu.AppImage`. It holds the same files,
plus `AppRun` (a link to `bin/pinch64`), a desktop entry, an icon and
`licenses/AppImage-runtime/`. That folder holds the notices, the CycloneDX SBOM
and the build records of the runtime in front of the image. The Linux candidate workflow
builds and boots this image. Local builds need Git and curl for the sources, Docker for the
runtime and `diff` and `squashfs-tools` 4.6 or later for the image.

```sh
cargo xtask package appimage fetch target/ai-src
cargo xtask package appimage runtime target/ai-src target/ai-runtime
player="target/pc/pinch64-player-$(git rev-parse HEAD | cut -c1-12)-x86_64-unknown-linux-gnu"
cargo xtask package appimage pack --verify "$player.tar.gz" \
  target/ai-runtime target/ai-src "$player.AppImage"
```

1. `fetch` downloads the pinned Alpine 3.21.10 minirootfs and the release
   archives of libfuse, squashfuse, zstd and musl, and checks each by SHA-256.
   It writes the runtime source of its pinned commit and Alpine's musl
   packaging (its patches) at a pinned aports commit with `git archive`, free
   of the host's Git settings. Nothing prebuilt from AppImage is used.
2. `runtime` checks those inputs, imports the minirootfs into Docker and
   builds the AppImage type 2 runtime twice in a disposable container.
   The [Alpine adapter](appimage/build-runtime.sh) invokes apk, Make, Meson
   and Ninja at fixed paths. Rust supplies archive names, validates package
   pins, normalizes the link trace, writes the AppImage marker after stripping
   the ELF and removes the temporary Docker tag. `CARGO_BUILD_JOBS` also
   sets native build and image compression parallelism. The C
   library is Alpine's pinned `musl-dev` revision, and clang links Alpine's
   GCC startup objects and libgcc. Both builds must give identical bytes, the
   same Alpine package list and the same link inputs. It prints the package
   list and keeps `runtime.json`, `packages.txt` and `link-inputs.txt`. Alpine
   keeps only its newest revisions, so a changed package can change the bytes
   between runs, and a new `musl-dev` revision stops the build until its pin
   and the aports commit are updated together.
3. `pack` checks the runtime digest, build pins and source archive hashes
   against the build record. It writes a zstd squashfs image with fixed modes
   (0755 for folders and executables, 0644 otherwise), root ownership and the
   archive's `SOURCE_DATE_EPOCH` for every time. The runtime goes in front of
   it. The command reads the image back and compares its contents, links,
   modes, owners and times with the tree. `--verify` packs again under
   another path and requires the same bytes. It records the SHA-256 of the
   player tarball, image and six runtime source archives in a private
   `.AppImage.inputs.json` receipt. The squashfs-tools version can change
   the bytes. CI uses Ubuntu 24.04's.

The runtime statically links libfuse (LGPL-2.1) and musl, so a release with
the AppImage must also offer every archive `cargo xtask package appimage published` names.
Release assembly preserves those six archives in
`Pinch64-<version>-AppImage-runtime-source.tar.gz`, with their original filenames
and bytes, the two revision markers, member checksums and reconstruction guide.
The separate `Pinch64-<version>-source.tar.gz` remains the application/core source.
Earlier releases retain their original individual runtime source downloads.
`cargo xtask package check-player` inspects a private copy without running it. It checks the
entry point and icon links, runtime notices, build records, runtime digest
and the same file inventory and hashes as the tarball. With `--boot`, it
starts that copy, confirms the player runs from the mount and checks the
guest, renderer and close as above. This requires FUSE (`fusermount3`).

#### Reconstruct a released AppImage runtime

Download both source archives from the same release and check them against its
`SHA256SUMS`. Extract each into a fresh directory. From the extracted application
source, use the matching tools and runtime-source directory.

```sh
# Replace this with the extracted directory for your exact release.
runtime_sources="/path/to/Pinch64-VERSION-AppImage-runtime-source"
cargo xtask package appimage prepare-sources "$runtime_sources"
cargo xtask package appimage runtime "$runtime_sources" /path/to/new-runtime-output
```

`prepare-sources` verifies the extracted inventory, component hashes and revision
markers, then downloads and verifies only the pinned Alpine minirootfs. It reuses
an existing verified minirootfs. It does not replace the six released source
archives. Do not run `fetch` over the extracted collection: that command creates
a new source directory and obtains all inputs. Follow the collection's `README.md`
to rebuild or modify the runtime and combine it with the player.

The Docker runtime build still obtains Alpine build packages from the network.
This is separate from the offline rebuild of the application and core from the
common source archive. A component source collection is for rebuilding; players
without working FUSE mounts can use the Linux player tar archive.

## Libretro core

`cargo xtask package libretro` builds the Linux or Windows x86-64 libretro cartridge core
(`pinch64-libretro --features rdp`) from a committed revision and writes a zip
archive, and a separate symbols archive. Pass `--verify` to check that the
same toolchain produces identical bytes under different checkout and Cargo
target paths. Pass `--source` to
also write the corresponding source archive. With both, the second build
comes from that source archive without the network. Pass `--pgo` to optimize
the core with the [player's training](#profile-training), as the releases do.
It needs `rustup component add llvm-tools-preview` and adds a second release
build. At `9a41fca6` it took 2 to 3% off the CPU time of `retro_run` in three
games on a Linux VM, with the same sound and pictures. There the core drew on
its own device with software Vulkan. The command publishes nothing. Part of [M5-05 #41](https://github.com/boburning/pinch64/issues/41).

```bash
cargo xtask package libretro --out /tmp/pinch64-package --source --verify --pgo
```

On Linux it needs the pinned toolchain from `rust-toolchain.toml`,
the host C and C++ compiler (`build-essential`), `git` and
binutils (`objdump`, `ld`, `readelf`, `objcopy`). Install GDB for symbol checks. The
paraLLEl-RDP submodule must be initialized in the main checkout. The build is
offline once the Cargo registry holds the locked crates.

### Windows x64

Use an x64 Visual Studio developer prompt with the Windows SDK, Git,
the pinned Rust MSVC toolchain and LLVM
(`clang-cl`, `lld-link` and `llvm-readobj` on PATH). Use a matching compiler and C++
library. The hosted job selects MSVC 14.44 with
`VsDevCmd.bat -arch=x64 -host_arch=x64 -vcvars_ver=14.44` for LLVM 20.
It uses `dumpbin /DEPENDENTS` to read imports. Initialize the same
submodule. Use short temporary and Cargo home paths without spaces.
From the checkout run

```bat
cargo fetch --locked
cargo xtask package libretro --out dist --source --verify --pgo
```

The [Windows package workflow](../../.github/workflows/windows-libretro.yml)
runs on demand and for changes to the Rust package tools or the workflow
itself. It rebuilds the DLL and zip, checks every packaged file against the
manifest, and loads the extracted DLL in a separate process to query the
libretro API and system information. It then checks the symbols archive
against the package and the DLL's own key, finds `retro_run` in the
linker map at the address the DLL exports, and boots the save check below.
It uploads the package only when the release workflow calls it.

On either host you can run this load check on a trusted local build with
`cargo xtask package check-libretro PATH_TO_ZIP`. It executes the
library. The archive's manifest cannot establish its origin. Without
options, the check does not run a game, initialize Vulkan or check the
frontend's save path.

The check also requires that the archive holds exactly the files its manifest
lists, with matching digests, including `SBOM.cdx.json` and `THIRD_PARTY.md`,
and that no license text is missing.

`--boot save` also boots a small public guest in a separate process, as a frontend
without a hardware renderer would. The guest is libdragon's compatibility IPL3
followed by code that saves a word to its 32 KiB SRAM through PI DMA, paints the
framebuffer red through the CPU and starts the VI. The check requires that word
in the save memory the core shares with the frontend. `--boot picture` also
requires the red picture in the delivered frames. That needs a Vulkan device on
the host, because without one the core delivers no VI picture.

`cargo xtask package release` plans and assembles the [preview releases](../../docs/DEVELOPMENT.md#preview-releases).
`cargo xtask package release plan` chooses the next `v<version>-preview.<n>` tag from the
remote tags and release names. For bounded requests and read-only inspection,
use `cargo xtask package preview` with the [runner instructions](../../docs/DEVELOPMENT.md#preview-releases).
Ordinary plans reuse a suitable published preview.
Discovery pages through prereleases and checks the publisher's source line
against the peeled tag. Historical Qt packages, Slint with separate runtime archives and Slint
with a bundled runtime each have their own ordered checksum list. When changing public names, order or the source line, keep the old
format readable in [the release history reader](../../crates/pinch64-package/src/release/history.rs) and test the transition. Only
the publication workflow appends the publisher attempt to the notes.

`cargo xtask package release assemble` checks the input identities for one
commit and writes nine public assets under a fresh `OUT/release`: the Windows
player ZIP, Linux AppImage and tar archive, both core ZIPs, unchanged common source,
one runtime-source collection, merged core symbols ZIP and `SHA256SUMS`.
GitHub also supplies its own two source-code links; these do not replace the
vendored corresponding source. `NOTES.md` becomes the release description and is
not an uploaded asset.
The workflow compiles its [release policy](../../crates/pinch64-package/src/release/workflow.rs)
without a GitHub token. The planner reads the selected commit’s
[plain compatibility marker](release-contract) alongside its manifest.
It does not execute the candidate’s packaging tools to make that decision.
An older passing commit may predate a required command or source handoff.
A scheduled run defers an incompatible build. Manual dispatch reports why
it must wait for a compatible commit to pass Required. Change the marker
whenever a workflow and producer cannot safely mix versions. Contract v5
introduces this Rust command surface and requires a training record in
both players and both cores.

Assembly uses the selected revision’s own package reader. Publication
checks the attempt, asset list, checksums, tag and blockers with a separate
build at the workflow revision. The workflow runs the advisory lookup
again before upload and verifies the peeled tag afterwards.

Pass the Linux core artifact folder first. Keep each player's
`.source-sha256` beside it. Assembly checks both players against the actual
source archive from the Linux core job, including the renderer and vendored
crates. This comparison covers file paths and bytes across hosts. Permissions
and archive compression can differ. In the Linux player folder include
the AppImage, its `.inputs.json` receipt and each archive named by
`cargo xtask package appimage published`. Assembly checks the receipt against the player
tarball, image and all six archives before aggregating the runtime sources.
It reads back the deterministic source collection and compares every member with
the verified input and generated metadata. The release-level `SHA256SUMS` covers
the other eight assets; the collection contains its own component hashes. The
receipts stay private. `cargo xtask package release inventory --tag TAG` prints the expected public
names, including `SHA256SUMS`; the workflow compares this exact list before publishing.

#### Release changes and notes

Use the existing authenticated GitHub CLI to read the changes before assembly.

```sh
cargo xtask package release changes --commit "$commit" --tag "$tag" > changes.json
cargo xtask package release assemble --commit "$commit" --tag "$tag" \
  --changes changes.json --out /path/to/new-output \
  /path/to/release-linux /path/to/release-player-linux \
  /path/to/release-windows /path/to/release-player-windows
```

The changes command reads published application previews and compares the newest
ancestor preview with the exact built commit. It skips drafts, stable versions,
source-only releases and previews newer than or divergent from that commit, and
checks every comparison page for completeness. The prepared JSON is bound to the
tag and commit; stale notes fail assembly. Rebuilding the same commit is described
as having no source changes.

For a short player-facing summary, include a plain-text line such as
`Release-note: Find the player and Linux fallback more easily.` in the normal
reviewed PR description and retain it in the squash message. The publisher uses
only lines from commits in this release's interval, and all of them. A line can
wrap; it ends at the next blank line, so keep one after it. A change with
nothing for players leaves the line out. The publisher ignores a line that
says only `none` or `n/a`, in any letter case and with or without a full stop,
because merged commits carry it. Without a highlight
it lists the last merged commit subjects, with a full comparison link. This optional
handoff requires no new owner approval during an authorized nightly run. Describe
observed effects; do not turn package checks into gameplay or performance claims.

Notes show the Windows ZIP and Linux AppImage first, keep the Linux tar fallback
visible, give RetroArch users their own section, and expose both source downloads
and checksums before the expandable build details. Instructions and download URLs
refer to this release's commit and tag. Debug symbols are for the libretro cores.
This organization does not attach website approval labels or qualify an announcement.

### What the libretro command does

1. Exports `--revision` (default `HEAD`) and its pinned renderer into a
   private temporary directory using `git archive` for each repository.
   Uncommitted changes are not packaged, hooks do not run, and the
   repository's configuration is not changed.
2. Builds with `cargo build --locked --release` on an x86-64 Linux or Windows
   host. On Linux it adds line tables
   (`profile.release.debug="line-tables-only"`) for the separate symbols.
   The build names no `--target`, so that the path maps below also reach the
   proc macros and build scripts: with debug information the core otherwise
   depends on where the proc-macro crates were built. Windows omits it too,
   for one layout on both hosts. The Windows build
   uses clang-cl with C++ exceptions and prefix maps and lld-link with
   `/Brepro`, `/DEBUG:NONE` and `/MAP`. `/call-graph-profile-sort:no` is
   needed because LLD 20 to 23 look that order up by symbol name, so private
   functions that share a name move from link to link. lld derives a DLL's PDB signature
   from a hash of the PDB, which holds absolute object and temporary paths,
   so a DLL with a PDB would differ between build directories. The linker
   map names objects by file name only.
   Rust panic locations and the native sources' `__FILE__` strings would embed
   the build's absolute paths, so `--remap-path-prefix` and
   `-ffile-prefix-map` map the checkout to `/pinch64`, the target directory
   to `/target` and Cargo home to `/cargo`. `SOURCE_DATE_EPOCH` is the commit
   time, `LC_ALL` is `C` and `PINCH64_COMMIT` is the commit, whose first 12
   digits the core adds to the version it reports. The packager drops environment variables that would
   change the build: `RUSTC`, `RUSTFLAGS`, compiler wrappers,
   `RUSTUP_TOOLCHAIN`, `RUSTC_BOOTSTRAP`, `CARGO_UNSTABLE_*`,
   `CARGO_PROFILE_*`, `CARGO_BUILD_*` (except `CARGO_BUILD_JOBS`),
   `CARGO_TARGET_*`, `CARGO_INCREMENTAL`,
   `CRATE_CC_NO_DEFAULTS` and every `CFLAGS`/`CXXFLAGS`/`CPPFLAGS`/`LDFLAGS`
   variant. It does not neutralize Cargo configuration files outside the
   checkout, such as `~/.cargo/config.toml`.
3. On Linux, moves the debug information and symbol table out of the core
   with `objcopy --only-keep-debug` and `objcopy --strip-all`. The stripped
   core keeps its GNU build ID.
4. Writes the archive `pinch64_libretro-<commit>-linux-x86_64.zip` or
   `pinch64_libretro-<commit>-windows-x86_64.zip`. Its entries
   are sorted, dated at the commit time and have fixed permissions. It
   contains:
   - `pinch64_libretro.so` or `pinch64_libretro.dll`, and `pinch64_libretro.info`;
   - `COPYING.md`, the copyright and later-version grant, and `COPYING`, the
     GPL-3.0 text;
   - `THIRD_PARTY.md` and `licenses/`: every crate linked into the core
     (`cargo tree -e normal,no-proc-macro` for the core and its features), the
     bundled native sources (paraLLEl-RDP, Granite, Vulkan-Headers, Volk and
     the paraLLEl-RDP shader bank, with the versions the SBOM records) and the
     Rust standard library, each with its license texts, and the source of
     each: the Pinch64 commit, the paraLLEl-RDP export commit and crates.io.
     Proc-macro crates run in the compiler and are not listed;
   - `SBOM.cdx.json`: a CycloneDX 1.5 software bill of materials. Its subject
     is the core with its SHA-256 and commit. Its components are:
     - the same linked crates, with package URLs, SPDX license expressions
       and the SHA-256 of each `.crate` archive from `Cargo.lock`;
     - parallel-rdp-standalone, Granite, Vulkan-Headers and Volk, at their
       exact versions, noting the patches applied to the first two;
     - the shader bank, with its SHA-256 and the paraLLEl-RDP and Granite
       commits it was generated from. Its generation tools, such as
       SPIRV-Tools, are not listed because they contribute no code;
     - the Rust standard library, whose license entry points to
       `licenses/rust-std/`.

     The packager fails if the shader bank's SHA-256 or upstream paraLLEl-RDP
     commit differs from its record in `crates/pinch64-rdp/generated/README.md`
     (the commit is checked against `third_party/parallel-rdp-standalone/COMMIT`),
     or if Volk's recorded version differs from its header.

     The dependency graph is flat, because everything is linked into one
     file. The timestamp is the commit time, and the serial number is
     a UUIDv8 derived from SHA-256 of the contents. The bill
     does not cover the system or compiler runtimes that are linked or
     loaded, or std's own internal crates;
   - `MANIFEST.json`: the commit, the paraLLEl-RDP export commit, the
     `rustc`, `cargo`, C, C++ and linker versions, packager version and
     compression backend (`flate2/zlib-rs`), the build
     command, every file's
     SHA-256, the training record of a `--pgo` build under `profile_guided`,
     any crate without a license text in its package, and the
     runtime dependencies. On Windows the manifest lists direct DLL imports.
     These do not establish a minimum Windows version. On Linux the runtime floor is the shared libraries the core needs
     and the newest `GLIBC`, `GLIBCXX`, `CXXABI` and `GCC` symbol versions it
     uses.
5. Also writes `pinch64_libretro-<commit>-<platform>-symbols.zip`, to keep
   beside the package and not install. On Linux it holds the debug file at
   `.build-id/<first two hex digits>/<rest>.debug`, where GDB and other
   debuggers look for it by the core's build ID, and `SYMBOLS.json`, which
   records the commit, the core's SHA-256, the build ID and the debug file's
   SHA-256. The package's `MANIFEST.json` also records the build ID. To read a
   crash in the packaged core, unpack the symbols archive to `DIR` (from a
   release's `Pinch64-<v>-debug-symbols.zip`, use its `linux-x64/` folder) and set the
   debugger's search path before it loads the core, for example
   `gdb -iex 'set debug-file-directory /usr/lib/debug:DIR'`. Source paths read
   `/pinch64/...`; `set substitute-path /pinch64 CHECKOUT` maps them to a
   checkout of the commit.
   On Windows it holds the linker map at
   `pinch64_libretro.dll/<key>/pinch64_libretro.map`, where the key is the
   DLL's symbol server key: its header time stamp, which `/Brepro` derives
   from the contents, as 8 uppercase hex digits, then its image size in
   lowercase hex. `SYMBOLS.json` and `MANIFEST.json`
   record the key as the build ID. The map gives each function's address, not
   source lines.
   `cargo xtask package check-libretro PACKAGE --symbols SYMBOLS` checks that a symbols archive
   (a per-platform one; repack a folder of the merged release archive first)
   belongs to the package, is filed under the key it reads from the core
   (`readelf` on Linux, `llvm-readobj` on Windows), and locates `retro_run`
   with it: with GDB on Linux, after checking that the core itself has no
   debug information, and on Windows at the address the DLL exports. On
   Windows every export must sit in the map at its address and the map's load
   address must be the DLL's image base; the map holds no key of its own.
6. With `--source`, also writes `pinch64-<commit>-source.tar.gz`, the
   corresponding source of the core. Its entries are sorted, dated at the
   commit time and owned by root, and the gzip header carries the same time.
   It contains:
   - every file of the commit as exported by `git archive`, including the
     patched crates under `third_party/`;
   - the paraLLEl-RDP export at the pinned commit;
   - `vendor/`, the output of `cargo vendor --locked --versioned-dirs`, which
     holds every registry crate in `Cargo.lock` for every target;
   - `.cargo/config.toml`, which preserves the checkout’s `xtask` alias and
     points Cargo at the included `vendor/` directory;
   - `SOURCE.md`, which names the commits and gives the offline build command.

   The packager refuses duplicate paths, symlinks, special files and unreviewed
   Cargo configuration alongside the alias. It rereads committed inputs when
   writing the archive so build outputs cannot enter it. `cargo vendor` runs
   offline. Run `cargo fetch --locked` first to cache the crates for every
   target. Executable bits in the vendor tree can differ on Windows.
7. With `--verify`, repeats the build under other checkout and target
   directory names and fails unless the second archive and the second symbols
   archive are byte-identical. On failure it prints where their entries
   differ.
   Without `--source`, Cargo home is mapped but stays the same in both builds.
   With `--source`, the second build unpacks the source archive and builds it
   with `CARGO_NET_OFFLINE=true` and an empty Cargo home. The vendored crates are mapped to
   the same `/cargo/registry/src/` path as the registry's, so a matching core
   shows that the archive alone reproduces it.

It prints the archive's SHA-256 and the core's, the symbols archive's and
the build ID, and with `--source` the source archive's. The core’s digest identifies that build. Archive bytes can change with
the locked compression backend, recipe or tool versions. Exit status is 0
on success, 1 when a step fails or the builds differ, and 2 for a usage error.

Run `cargo test --locked -p pinch64-package` for the package, release and
preview checks. On Linux with private Xvfb and squashfs-tools installed, use
`xvfb-run -a cargo test --locked -p pinch64-package -- --ignored squashfs_round_trip xvfb_pid_filter`.
With the renderer initialized and locked crates cached, run
`cargo test --locked -p pinch64-package -- --ignored committed_player_graph_and_license_inventory`
to check real player features and linked licenses without compiling the player.
The live platform workflows also exercise the binaries they produce.

### Libretro scope and limits

- A package built on Ubuntu 24.04 needs glibc 2.38 and `GLIBCXX_3.4.30`
  (GCC 13's libstdc++). An older distribution needs a package built on that
  distribution or in a matching container. `MANIFEST.json` records the floor
  of each build.
- The C and C++ compiler comes from the host and is recorded, not pinned.
  Byte-identical results across machines need the same compiler and the same
  toolchain.
- The core loads the system Vulkan loader at run time and links the system C
  and C++ runtimes dynamically. They are not part of the package.
- Before publishing a package, publish the source archive from `--source` for
  the same commit beside it. `THIRD_PARTY.md` only links to the sources.
  Keep the symbols archive of every published package with it, unpublished or
  published separately. The compressed source archive on Linux grew from about 62 MB
  on Dec 17, 2026 to 131 MB with the Slint workspace at `fff632f566cd`.
- On Dec 13, 2026, on Ubuntu 24.04 x86-64 (GCC 13.3.0, binutils 2.42,
  Rust 1.100.1), two builds in different directories were byte-identical
  (core SHA-256 `aaae61d5…87b76b` at `cf52cbc` and script revisions up to
  `5ffa5bf`, before the core was stripped). RetroArch 1.18 loaded that core and
  drew the same final frame as an ordinary release build. The stripped core
  needs its own frontend check.
  The Windows DLL needs separate frontend and device qualification.
  macOS and Android have no package here.
