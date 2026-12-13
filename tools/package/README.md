# Packages

`libretro.py` builds the Linux x86-64 libretro cartridge core
(`pinch64-libretro --features rdp`) from a committed revision and writes a zip
archive. Two builds of the same revision produce identical bytes, whatever
directories the checkout, the Cargo target and Cargo home are in. The script
publishes nothing. Part of [M5-05 #41](https://github.com/boburning/pinch64/issues/41).

```bash
python3 tools/package/libretro.py --out /tmp/pinch64-package --verify
```

It needs the pinned toolchain from `rust-toolchain.toml`, the host C and C++
compiler (`build-essential`), `git`, `tar` and binutils' `objdump`. The
paraLLEl-RDP submodule must be initialized in the main checkout. The build is
offline once the Cargo registry holds the locked crates.

## What it does

1. Adds a detached worktree of `--revision` (default `HEAD`) and fills in the
   submodule at its pinned commit with `git archive`. Uncommitted changes are
   not packaged, and the repository's configuration is not changed.
2. Builds with `cargo build --locked --release --target x86_64-unknown-linux-gnu`.
   Rust panic locations and the native sources' `__FILE__` strings would embed
   the build's absolute paths, so `--remap-path-prefix` and
   `-ffile-prefix-map` map the checkout to `/pinch64`, the target directory
   to `/target` and Cargo home to `/cargo`. `SOURCE_DATE_EPOCH` is the commit
   time. The script replaces any `RUSTFLAGS`, `CFLAGS` and `CXXFLAGS` from the
   environment.
3. Writes the archive `pinch64_libretro-<commit>-linux-x86_64.zip`. Its entries
   are sorted, dated at the commit time and have fixed permissions. It
   contains:
   - `pinch64_libretro.so` and `pinch64_libretro.info`;
   - `COPYING`, the GPL-3.0 text;
   - `THIRD_PARTY.md` and `licenses/`: every crate linked into the core
     (`cargo tree -e normal,no-proc-macro` for the core and its features), the
     bundled native sources (paraLLEl-RDP, Granite, Vulkan-Headers, the shader
     bank's SPIRV-Tools fix, Volk) and the Rust standard library, each with its
     license texts;
   - `MANIFEST.json`: the commit, the paraLLEl-RDP export commit, the
     toolchain and compiler versions, the build command, every file's
     SHA-256, any crate without a license text in its package, and the
     runtime floor. The runtime floor is the shared libraries the core needs
     and the newest `GLIBC`, `GLIBCXX`, `CXXABI` and `GCC` symbol versions it
     uses.
4. With `--verify`, repeats the build under other directory names and fails
   unless the second archive is byte-identical.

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
- On Dec 13, 2026, on Ubuntu 24.04 x86-64 (GCC 13.3.0, Rust 1.100.1), two builds in
  different directories were byte-identical. RetroArch 1.18 loaded the
  packaged core and drew the same final frame as an ordinary release build.
  Windows, macOS, Android and the Qt player have no package yet. No package
  has been installed and played through the release workflow that #41
  requires.
