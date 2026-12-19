# Packages

Build a [standalone player candidate](#standalone-player-candidate) or the
[libretro core](#libretro-core). Both use committed source and the renderer
revision recorded in that source. Both print archive and binary SHA-256
digests. Neither command publishes anything.

## Standalone player candidate

The recipe below describes the frozen Qt baseline. New standalone packaging
and updater work follows [Slint W5 and #41](../../docs/SLINT_MIGRATION.md#future-roadmap-work).
Keep these commands for necessary reproduction and existing checks until
replacement; published Qt/ICU source and library-replacement obligations remain.

For [M5-05 #41](https://github.com/boburning/pinch64/issues/41) local testing.
Use Python 3.9+, Ninja, Git, tar, and the native [Qt player prerequisites](../../frontend/qt/README.md#build-and-stage).
Use a new short output path. On Linux use paths without spaces for the SDK,
Cargo home and build. Use the open source Qt 6.12.1 SDK for the target
compiler. The [Linux](../../.github/workflows/qt-player.yml) and
[Windows](../../.github/workflows/windows-qt.yml) jobs pin their SDK archives
by SHA-256. On Linux include ICU. Use an x64 Visual Studio Developer prompt
for Windows with MSVC 14.44, its C++ redistributable and the Windows SDK; the
player's Visual C++ runtime DLLs come from the newest redistributable folder
beside `%VCToolsRedistDir%` with the toolset's CRT, `Microsoft.VC143.CRT` for
14.44.

From the checkout with `QtSdk` set to the SDK prefix, run on x86-64 Linux

```sh
git submodule update --init third_party/parallel-rdp-standalone
python3 -I -B tools/package/qt.py --sdk "$QtSdk" --out target/pc --tests
QT_QPA_PLATFORM=offscreen ctest --test-dir target/pc/build --no-tests=error --output-on-failure
```

On Windows x64 use

```bat
git submodule update --init third_party/parallel-rdp-standalone
python -I -B tools/package/qt.py --sdk "%QtSdk%" --out target\pc --tests
```

1. `qt.py` exports `HEAD` (or `--revision REV`) and the pinned renderer
   from local Git objects. The checkout must have the renderer commit.
   Changes to game and player source in the working tree stay out. The
   package recipe and [player guide](PLAYER.md) come from the checkout
   running the command. Keep these at the same reviewed revision for a pinned run.
2. It builds a new CMake Release tree under `build/` with the reference CPU,
   native RSP support and the normal SDL and Vulkan paths. `--tests` also
   builds the native test and its fixtures outside the install. Cargo
   uses locked versions and needs registry access or cached sources.
3. It installs into `stage/`, checks the runtime layout and records the files,
   digests, links, tools and source identity in `MANIFEST.json`. The Linux
   tar.gz keeps relative library links and execute permissions. The Windows
   ZIP uses ordinary files. The command extracts its own archive into
   `unpacked/` and checks the full inventory before giving the archive its
   final name. Keep the archive digest separately.
4. `--verify` builds the same commit again under `verify/` with the same
   options and requires a byte-identical archive. Candidate and release runs
   of the Qt workflows use it. By hand, repeat with the same options and a
   different new directory and compare both printed digests and manifests.
   The same recipe, Qt SDK and compiler give the same bytes; differences in
   any of them can change bytes. Verify each delivered artifact
   independently. A successful extraction alone says nothing about
   reproducibility across toolchains.

The package also holds `SBOM.cdx.json`, a CycloneDX 1.5 bill of materials
for the player. It lists the linked crates, SDL, the bundled native sources
and the Rust standard library as for the [libretro core](#libretro-core).
It also lists the deployed Qt modules (Qt's translations too where
deployed), with their release tag and source archive and the commit the
SDK's SPDX document records, and
ICU on Linux or, on Windows, the Microsoft redistributables windeployqt adds
and the Visual C++ runtime DLLs CMake's `InstallRequiredSystemLibraries`
installs beside the player.
A Qt module's license expression covers Qt's own code; the SDK's SPDX
document, copied to `qt-sbom/`, lists the third-party code each module
bundles. `THIRD_PARTY.md` names the same Qt sources. The command fails if
the SDK lacks those SPDX documents, or if a shared library at the package's
top on Windows or in `lib/` on Linux is not a Qt, ICU (Linux) or known
Microsoft file. The Windows package keeps `pinch64.exe`, its DLLs and
`qt.conf` at the top, so it starts with a double-click; Linux keeps `bin/`.
`qt-sbom/` also holds the SDK's `config_<module>.opt` and `.summary` files,
where the SDK has them, which record how Qt configured its binaries.

`--qt-sources DIR` adds the Qt license texts, notices and source list that
a public Qt package needs. `DIR` holds the upstream source archives of the
deployed Qt modules and, on Linux, of ICU; `qt.py` pins them by SHA-256
(`QT_SOURCES`, `ICU_SOURCES`) and fails if an expected archive is missing or
differs from its pin. From them it puts the license texts named by the
deployed modules' SDK inventories into `licenses/Qt/` (Qt is used under the
LGPL, so the commercial license is left out) and writes
`licenses/Qt/NOTICES.md` with each inventoried component's license and
copyright (system libraries aside) and the acknowledgements the IJG,
FreeType and Imlib2 terms ask for. ICU, which the Linux package ships, gets
`licenses/ICU/LICENSE`. `THIRD_PARTY.md` and `MANIFEST.json` (`qt_sources`)
list the archives with their digests. The archives stay outside the
package: the Qt ones are the corresponding Qt source that a release of the
package must offer, and ICU's is its upstream release, offered for
convenience. Preview releases link to one `qt-sources-<Qt version>-<pin digest>`
release that holds them.
Without the option, `THIRD_PARTY.md` says the texts are missing. Fetch them
once with

```sh
for m in qtbase qtdeclarative qtsvg qttranslations; do
  curl -fLO https://download.qt.io/archive/qt/6.12/6.12.1/submodules/$m-everywhere-src-6.12.1.tar.xz
done
curl -fLO https://github.com/unicode-org/icu/releases/download/release-73-2/icu4c-73_2-src.tgz
```

`qttranslations` is used on Windows only and ICU on Linux only.

`--source` also writes `pinch64-<commit>-source.tar.gz` into the output
directory. It is the same archive that `libretro.py --source` writes for the
commit on the same host, and the corresponding source of Pinch64 for both packages. The Qt
player builds from the unpacked archive without the network
(`CARGO_NET_OFFLINE=true`). Writing it runs `cargo vendor` offline, so the
Cargo registry must hold every locked crate, as after `cargo fetch --locked`.
It does not hold the Qt sources, nor ICU's on
Linux; `--qt-sources` names the Qt archives a public release must offer
with the Qt package. Preview releases link to a separate Qt sources release
that holds them. See
[Qt obligations](../../docs/DEPENDENCIES.md#native-qt-player) and
[M5-05 #41](https://github.com/boburning/pinch64/issues/41).

On Windows the recipe asks the PE linker for a content-derived stamp
(`/Brepro`). The MSVC 14.44 compiler also needs `/d1trimfile` for the
build, Cargo and SDK roots. This keeps source locations in SDL and the
renderer relative while preserving the file names in diagnostics. The
[CL variable](https://learn.microsoft.com/en-us/cpp/build/reference/cl-environment-variables)
passes the options through nested builds and has a 1,024-character limit.
These switches are toolset-specific. Check them again on compiler upgrades.
The recipe checks the configured linker flags and rejects literal roots
found in the staged executable before archiving it. Check the whole package
for private data before distributing any files.

Keep the build through linking, packaging, CTest and any other checks that
use it. Save the archive, digests and verification evidence outside the output
tree before [cleanup](../../docs/DEVELOPMENT.md#build-output-cleanup).
Treat the fresh output directory as one temporary package build. It includes
source, staged files and CMake outputs. CMake can create `build/rust` before
Cargo runs, so it may lack a Cargo cache tag. Never add a tag to bypass a
cleanup refusal. Release the verified temporary directory through its owner.

### Verify the installed player

Extract the archive again to a new path outside the build. Move the build,
stage and SDK aside. Clear SDK additions to the search paths. Follow
[PLAYER.md](PLAYER.md) in the extracted tree using a fresh profile, then
repeat on an isolated copy of an earlier profile. Keep the previous player
and untouched profile together. Check loaded library paths and actual game
display, input and audio. Start with an ordinary save. Drop a ZIP containing
that game, cancel and retry a duplicate-name selection, and confirm progress
again after opening via the picker in another process. Check cartridge,
Controller Pak and settings bytes, the other game's progress and unchanged
sources. Record any manual fixes and keep the exact archive, platform,
driver, effective settings and results together locally.

Before claiming clean startup, repeat on a disposable system without a
development SDK. Check the archive digest, record the OS and installed
runtimes, and try Home before installing anything. If it fails, keep the
first error and follow [the startup steps](PLAYER.md#if-home-does-not-open).
Change one prerequisite at a time, then relaunch the same verified player
with a fresh profile. Record which change resolved the failure. A
software-rendered Home check covers startup only. Keep the installed-player
checks above separate.

### Tag build and handoff

An owner-selected `qt-candidate-*` tag starts both jobs. Select a reviewed
commit on main with green integrated checks. Rehearse without a tag with
`gh workflow run qt-player.yml --ref main` and
`gh workflow run windows-qt.yml --ref main`. Verify both runs used the same
commit. Linux runs the native test offscreen and loads the extracted command
line with XCB. Windows runs selected UI tests then opens and closes the
extracted Home window and checks loaded modules.

Candidate runs also run `check_qt.py`; Linux boots the public save guest in
the extracted player and in the [AppImage](#linux-appimage). Tag and dispatched runs log identities and upload
nothing. The [preview release workflow](../../docs/DEVELOPMENT.md#preview-releases)
calls both workflows for its commit and publishes their packages. Use the
commands above to retain the exact local package for qualification. A
different digest means the local artifact needs its own evidence. Labeling a
release for the site waits for the
[preview conditions](../../docs/IMPLEMENTATION_PLAN.md#december-15-audit-follow-through).

The package includes Pinch64's license, available Rust and renderer notices,
SDL, yuv2rgb and HIDAPI texts, and the SDK's Qt component inventories where
supplied. The component inventories cover more than the deployed files.
Preview releases refuse a package with missing license texts, publish the
corresponding Pinch64 source beside it, link to the release that holds the
Qt and ICU sources, and ship
[library replacement instructions](PLAYER.md#replace-the-qt-libraries).
The deployed Qt plugins, ICU and compiler runtime remain listed in the
manifest and SBOM for audit.
See [Qt obligations](../../docs/DEPENDENCIES.md) and
[the release owner](https://github.com/boburning/pinch64/issues/41).

## Libretro core

`libretro.py` builds the Linux or Windows x86-64 libretro cartridge core
(`pinch64-libretro --features rdp`) from a committed revision and writes a zip
archive, and a separate symbols archive. Pass `--verify` to check that the
same toolchain produces identical bytes under different checkout and Cargo
target paths. Pass `--source` to
also write the corresponding source archive. With both, the second build
comes from that source archive without the network. The script publishes
nothing. Part of [M5-05 #41](https://github.com/boburning/pinch64/issues/41).

```bash
python3 -I tools/package/libretro.py --out /tmp/pinch64-package --source --verify
```

On Linux it needs Python 3.9 or later, the pinned toolchain from `rust-toolchain.toml`,
the host C and C++ compiler (`build-essential`), `git`, GNU `tar` and
binutils (`objdump`, `ld`, `readelf`, `objcopy`). The
paraLLEl-RDP submodule must be initialized in the main checkout. The build is
offline once the Cargo registry holds the locked crates.

### Windows x64

Use an x64 Visual Studio developer prompt with the Windows SDK, Git,
Windows tar, Python 3.9+, the pinned Rust MSVC toolchain and LLVM
(`clang-cl` and `lld-link` on PATH). Use a matching compiler and C++
library. The hosted job selects MSVC 14.44 with
`VsDevCmd.bat -arch=x64 -host_arch=x64 -vcvars_ver=14.44` for LLVM 20.
It uses `dumpbin /DEPENDENTS` to read imports. Initialize the same
submodule. Use short temporary and Cargo home paths without spaces.
From the checkout run

```bat
cargo fetch --locked
python -I tools/package/libretro.py --out dist --source --verify
```

The [Windows package workflow](../../.github/workflows/windows-libretro.yml)
runs on demand and for changes to the Python package tools or the workflow
itself. It rebuilds the DLL and zip, checks every packaged file against the
manifest, and loads the extracted DLL in a separate process to query the
libretro API and system information. It then checks the symbols archive
against the package and the DLL's own key, finds `retro_run` in the
linker map at the address the DLL exports, and boots the save check below.
It uploads the package only when the release workflow calls it.

On either host you can run this load check on a trusted local build with
`python -I tools/package/check_libretro.py PATH_TO_ZIP`. It executes the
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

`check_qt.py PACKAGE` checks a player package for release: its manifest must
list the license notices and SBOM, with no license text missing, and a Windows
package must include `vcruntime140.dll`, `vcruntime140_1.dll` and
`msvcp140.dll` beside `pinch64.exe`. An AppImage must also hold its entry
point, desktop entry, icon and every runtime notice and build record. With
`--boot`, on Linux in an X session with `xwd` and a Vulkan device, it extracts
the package, or runs the AppImage itself, and opens the
`--boot` guest above in the packaged player with a fresh profile. The guest's
saved word must reach the player's save file, its red picture must cover part
of the screen, and the player must close cleanly when terminated. Candidate
and release runs of the Qt workflows run it.

`release.py` plans and assembles the [preview releases](../../docs/DEVELOPMENT.md#preview-releases).
`release.py plan` chooses the next `v<version>-preview.<n>` tag from the
remote tags. `release.py assemble` collects the release assets for one
commit under plain public names (both players, both cores, the source archive
and one archive merging both symbols archives) into `OUT/release`, and the
pinned Qt and ICU source archives, whose digests it checks, into
`OUT/qt-sources` for the separate `qt-sources-<Qt version>-<pin digest>`
release. It writes
`SHA256SUMS` and notes in each and prints the asset paths.
`release.py check-qt-sources` checks that an existing Qt sources release
holds exactly those files.

### Linux AppImage

`appimage.py` turns the Linux player archive into
`pinch64-qt-<commit>-x86_64-unknown-linux-gnu.AppImage`. It holds the same files,
plus `AppRun` (a link to `bin/pinch64`), a desktop entry, an icon and
`licenses/AppImage-runtime/`. That folder holds the notices, the CycloneDX SBOM
and the build records of the runtime in front of the image. Qt candidate and
release runs of the Linux workflow use it. It needs Git, Docker for the
runtime and `squashfs-tools` 4.6 or later for the image:

```sh
python3 -I -B tools/package/appimage.py fetch target/ai-src
python3 -I -B tools/package/appimage.py runtime target/ai-src target/ai-runtime
python3 -I -B tools/package/appimage.py pack --verify target/pc/pinch64-qt-*.tar.gz \
  target/ai-runtime target/ai-src target/pc/Pinch64.AppImage
```

1. `fetch` downloads the pinned Alpine 3.21.10 minirootfs and the release
   archives of libfuse, squashfuse, zstd and musl, and checks each by SHA-256.
   It writes the runtime source of its pinned commit and Alpine's musl
   packaging (its patches) at a pinned aports commit with `git archive`, free
   of the host's Git settings. Nothing prebuilt from AppImage is used.
2. `runtime` checks those inputs, imports the minirootfs into Docker and
   builds the AppImage type 2 runtime twice with
   [build-runtime.sh](appimage/build-runtime.sh), at the same paths. The C
   library is Alpine's pinned `musl-dev` revision, and clang links Alpine's
   GCC startup objects and libgcc. Both builds must give identical bytes, the
   same Alpine package list and the same link inputs. It prints the package
   list and keeps `runtime.json`, `packages.txt` and `link-inputs.txt`. Alpine
   keeps only its newest revisions, so a changed package can change the bytes
   between runs, and a new `musl-dev` revision stops the build until its pin
   and the aports commit are updated together.
3. `pack` writes a zstd squashfs image of the player tree with fixed modes
   (0755 for folders and executables, 0644 otherwise), root ownership and the
   archive's `SOURCE_DATE_EPOCH` for every time. The runtime goes in front of
   it. The command reads the image back and compares its contents, links,
   modes, owners and times with the tree. `--verify` packs again under
   another path and requires the same bytes. The squashfs-tools version can
   change the bytes; CI uses Ubuntu 24.04's.

The runtime statically links libfuse (LGPL-2.1) and musl, so a release with
the AppImage must also offer every archive `appimage.py published` names.
`check_qt.py` accepts the AppImage: it reads the image without running it,
and `--boot` runs the AppImage itself, which needs FUSE (`fusermount3`).

### What the libretro command does

1. Uses a temporary detached worktree of `--revision` (default `HEAD`) and
   fills in the submodule at its pinned commit with `git archive`.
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
   `/Brepro`, `/DEBUG:NONE` and `/MAP`. lld derives a DLL's PDB signature
   from a hash of the PDB, which holds absolute object and temporary paths,
   so a DLL with a PDB would differ between build directories. The linker
   map names objects by file name only.
   Rust panic locations and the native sources' `__FILE__` strings would embed
   the build's absolute paths, so `--remap-path-prefix` and
   `-ffile-prefix-map` map the checkout to `/pinch64`, the target directory
   to `/target` and Cargo home to `/cargo`. `SOURCE_DATE_EPOCH` is the commit
   time and `LC_ALL` is `C`. The script drops environment variables that would
   change the build: `RUSTC`, `RUSTFLAGS`, compiler wrappers,
   `RUSTUP_TOOLCHAIN`, `RUSTC_BOOTSTRAP`, `CARGO_UNSTABLE_*`,
   `CARGO_PROFILE_*`, `CARGO_BUILD_*`, `CARGO_TARGET_*`, `CARGO_INCREMENTAL`,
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

     The script fails if the shader bank's SHA-256 or upstream paraLLEl-RDP
     commit differs from its record in `crates/pinch64-rdp/generated/README.md`
     (the commit is checked against `third_party/parallel-rdp-standalone/COMMIT`),
     or if Volk's recorded version differs from its header.

     The dependency graph is flat, because everything is linked into one
     file. The timestamp is the commit time, and the serial number is
     derived from the contents, so the package stays reproducible. The bill
     does not cover the system or compiler runtimes that are linked or
     loaded, or std's own internal crates;
   - `MANIFEST.json`: the commit, the paraLLEl-RDP export commit, the
     `rustc`, `cargo`, C, C++, `ld`, Python and zlib versions, the build
     command, every file's
     SHA-256, any crate without a license text in its package, and the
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
   `check_libretro.py PACKAGE --symbols SYMBOLS` checks that a symbols archive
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
   - every file of the commit, as `git archive` exports it;
   - the paraLLEl-RDP export at the pinned commit;
   - `vendor/`, the output of `cargo vendor --locked --versioned-dirs`, which
     holds every crate in `Cargo.lock` for every target, not only those the
     core links;
   - `.cargo/config.toml`, which builds from `vendor/` instead of crates.io;
   - `SOURCE.md`, which names the commits and gives the offline build command.

   The script refuses any path that would appear twice, such as a commit
   that already has either of the last two files, and any symlink or special
   file. `cargo vendor` runs offline, so the Cargo registry must hold every
   locked crate for every target, as after `cargo fetch --locked`. The archive
   reflects the host that writes it: on Windows, Git's line-ending settings
   and the missing executable bits change some entries.
7. With `--verify`, repeats the build under other checkout and target
   directory names and fails unless the second archive and the second symbols
   archive are byte-identical. On failure it prints where their entries
   differ.
   Without `--source`, Cargo home is mapped but stays the same in both builds.
   With `--source`, the second build unpacks the source archive and builds it
   with `--offline` and an empty Cargo home. The vendored crates are mapped to
   the same `/cargo/registry/src/` path as the registry's, so a matching core
   shows that the archive alone reproduces it.

It prints the archive's SHA-256 and the core's, the symbols archive's and
the build ID, and with `--source` the source archive's. The core's digest is
the stable identity of a build. The
archive's also depends on the zlib version and on the tool versions that
`MANIFEST.json` records. The source archive's also depends on the Python
version that writes it.
Exit status is 0 on success, 1 when a step fails or the builds differ, and 2
for a usage error.

The parsing and archive steps have unit tests:
`python3 -I -B -m unittest discover -s tools/package`.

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
  published separately. On Dec 17, 2026 the
  compressed source archive written on Linux was about 62 MB.
- On Dec 13, 2026, on Ubuntu 24.04 x86-64 (GCC 13.3.0, binutils 2.42,
  Rust 1.100.1), two builds in different directories were byte-identical
  (core SHA-256 `aaae61d5…87b76b` at `cf52cbc` and script revisions up to
  `5ffa5bf`, before the core was stripped). RetroArch 1.18 loaded that core and
  drew the same final frame as an ordinary release build. The stripped core
  needs its own frontend check.
  The Windows DLL needs separate frontend and device qualification.
  macOS and Android have no package here.
