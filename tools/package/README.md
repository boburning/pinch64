# Packages

`libretro.py` builds the Linux or Windows x86-64 libretro cartridge core
(`pinch64-libretro --features rdp`) from a committed revision and writes a zip
archive. Pass `--verify` to check that the same toolchain produces identical
bytes under different checkout and Cargo target paths. The script publishes nothing. Part of [M5-05 #41](https://github.com/boburning/pinch64/issues/41).

```bash
python3 -I tools/package/libretro.py --out /tmp/pinch64-package --verify
```

On Linux it needs Python 3.9 or later, the pinned toolchain from `rust-toolchain.toml`,
the host C and C++ compiler (`build-essential`), `git`, GNU `tar` and
binutils (`objdump`, `ld`). The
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
python -I tools/package/libretro.py --out dist --verify
```

The [Windows package workflow](../../.github/workflows/windows-libretro.yml)
runs on demand and for changes to the Python package tools or the workflow
itself. It rebuilds the DLL and zip, checks the hashes of the packaged core
and info file, and loads the extracted DLL in a separate process to query the
libretro API and system information. No package is uploaded.

On either host you can run this load check on a trusted local build with
`python -I tools/package/check_libretro.py PATH_TO_ZIP`. It executes the
library. The archive's manifest cannot establish its origin. The check
does not run a game, initialize Vulkan or check the frontend's save path.

## What it does

1. Uses a temporary detached worktree of `--revision` (default `HEAD`) and
   fills in the submodule at its pinned commit with `git archive`.
   Uncommitted changes are not packaged, hooks do not run, and the
   repository's configuration is not changed.
2. Builds with `cargo build --locked --release --target x86_64-unknown-linux-gnu`
   on Linux or target `x86_64-pc-windows-msvc` on Windows. The Windows build
   uses clang-cl with C++ exceptions and prefix maps and lld-link with `/Brepro`
   and `/DEBUG:NONE` to avoid embedding a per-build PDB path in the DLL.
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
3. Writes the archive `pinch64_libretro-<commit>-linux-x86_64.zip` or
   `pinch64_libretro-<commit>-windows-x86_64.zip`. Its entries
   are sorted, dated at the commit time and have fixed permissions. It
   contains:
   - `pinch64_libretro.so` or `pinch64_libretro.dll`, and `pinch64_libretro.info`;
   - `COPYING.md`, the copyright and later-version grant, and `COPYING`, the
     GPL-3.0 text;
   - `THIRD_PARTY.md` and `licenses/`: every crate linked into the core
     (`cargo tree -e normal,no-proc-macro` for the core and its features), the
     bundled native sources (paraLLEl-RDP, Granite, Vulkan-Headers, the shader
     bank's SPIRV-Tools build, Volk) and the Rust standard library, each with
     its license texts, and the source of each: the Pinch64 commit, the
     paraLLEl-RDP export commit and crates.io. Proc-macro crates run in the
     compiler and are not listed;
   - `MANIFEST.json`: the commit, the paraLLEl-RDP export commit, the
     `rustc`, `cargo`, C, C++, `ld`, Python and zlib versions, the build
     command, every file's
     SHA-256, any crate without a license text in its package, and the
     runtime dependencies. On Windows the manifest lists direct DLL imports.
     These do not establish a minimum Windows version. On Linux the runtime floor is the shared libraries the core needs
     and the newest `GLIBC`, `GLIBCXX`, `CXXABI` and `GCC` symbol versions it
     uses.
4. With `--verify`, repeats the build under other checkout and target
   directory names and fails unless the second archive is byte-identical.
   Cargo home is mapped but stays the same in both builds.

It prints the archive's SHA-256 and the core's. The core's digest is the
stable identity of a build. The archive's also depends on the zlib version
and on the tool versions that `MANIFEST.json` records.
Exit status is 0 on success, 1 when a step fails or the builds differ, and 2
for a usage error.

The parsing and archive steps have unit tests:
`python3 -I -B -m unittest discover -s tools/package`.

## Scope and limits

- A package built on Ubuntu 24.04 needs glibc 2.38 and `GLIBCXX_3.4.30`
  (GCC 13's libstdc++). An older distribution needs a package built on that
  distribution or in a matching container. `MANIFEST.json` records the floor
  of each build.
- The C and C++ compiler comes from the host and is recorded, not pinned.
  Byte-identical results across machines need the same compiler and the same
  toolchain.
- The core loads the system Vulkan loader at run time and links the system C
  and C++ runtimes dynamically. They are not part of the package.
- Before publishing a package: attach the corresponding source (a source
  archive of the commit with the paraLLEl-RDP export and `cargo vendor`
  output) instead of relying only on the links in `THIRD_PARTY.md`, decide
  whether to keep separate debug symbols, and add an SBOM if a distribution
  channel needs one.
- On Dec 13, 2026, on Ubuntu 24.04 x86-64 (GCC 13.3.0, binutils 2.42,
  Rust 1.100.1), two builds in different directories were byte-identical
  (core SHA-256 `aaae61d5…87b76b` at `cf52cbc` and later script revisions).
  RetroArch 1.18 loaded the packaged core and drew the same final frame as an
  ordinary release build.
  The Windows DLL needs separate frontend and device qualification.
  macOS, Android and the Qt player have no package here.
