#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Build a reproducible Linux or Windows libretro core package from a committed revision.

The build runs in a temporary worktree of the revision with the pinned
toolchain. Path prefixes are mapped so the bytes do not depend on where the
checkout or target directory live. `--verify` builds a second time in other
directories and requires byte-identical archives. `--source` also writes the
corresponding source archive, and `--verify` then builds the second time from
that archive without the network. See README.md.

Usage: libretro.py --out DIR [--revision REV] [--source] [--verify] [--pgo]
Exit status: 0 on success, 1 when a step fails or `--verify` finds different
bytes, 2 for a usage error.
"""

import argparse
import datetime
import gzip
import hashlib
import io
import json
import os
import re
import shlex
import subprocess
import sys
import tarfile
import tempfile
import zipfile
import zlib
from pathlib import Path

# -I omits the sibling module's directory.
sys.path.insert(0, str(Path(__file__).resolve().parent))
import training
from package_inputs import (
    Failure,
    PATCHED_SOURCES,
    build_variables,
    collect,
    crates,
    cyclonedx,
    lock_checksums,
    metadata,
    native_components,
    run,
    tool_version,
)

WINDOWS = sys.platform == "win32"
TARGET = "x86_64-pc-windows-msvc" if WINDOWS else "x86_64-unknown-linux-gnu"
PLATFORM = "windows-x86_64" if WINDOWS else "linux-x86_64"
CORE = "pinch64_libretro"
CORE_FILE = CORE + (".dll" if WINDOWS else ".so")
SUBMODULE = "third_party/parallel-rdp-standalone"
REPOSITORY = "https://github.com/boburning/pinch64"
EXPORT_REPOSITORY = "https://github.com/Themaister/parallel-rdp-standalone"
PACKAGE_ARGS = ["-p", "pinch64-libretro", "--features", "rdp"]
# On Linux, build line tables for the separate symbols archive
# (debug_symbols). With debug information the core depends on the proc-macro
# crates' paths, so the build names no --target: RUSTFLAGS, and with them the
# path maps, then reach proc macros and build scripts too. build() checks
# that the host is the target. On Windows lld would derive the DLL's PDB
# signature from a hash of the PDB, which holds build paths, so the DLL keeps
# /DEBUG:NONE and its symbols are the linker map. Windows also builds without
# --target, so both hosts use one layout and the linker flags reach every
# artifact the same way.
LINUX_SYMBOL_ARGS = [
    "--config", 'profile.release.debug="line-tables-only"',
    "--config", 'profile.release.strip="none"',
]
BASE_ARGS = ["--locked", "--release", *PACKAGE_ARGS]
CARGO_ARGS = BASE_ARGS if WINDOWS else [*BASE_ARGS, *LINUX_SYMBOL_ARGS]
MAP_FILE = CORE + ".map"


def checkout(repo, commit, dest):
    """A detached worktree of `commit` with its pinned submodule, offline and
    without changing the repository's configuration."""
    run(
        ["git", "-c", "core.hooksPath=/dev/null", "worktree", "add"]
        + ["--detach", "--quiet", str(dest), commit],
        cwd=repo,
    )
    pinned = run(["git", "rev-parse", f"{commit}:{SUBMODULE}"], cwd=repo).strip()
    module = repo / SUBMODULE
    try:
        exported = subprocess.run(
            ["git", "-c", "core.autocrlf=false", "archive", "--format=tar", pinned],
            cwd=module,
            check=True,
            stdout=subprocess.PIPE,
        ).stdout
    except (OSError, subprocess.CalledProcessError):
        raise Failure(
            f"{module}: initialize the submodule with commit {pinned} first"
        ) from None
    target = dest / SUBMODULE
    target.mkdir(parents=True, exist_ok=True)
    try:
        subprocess.run(["tar", "-xf", "-", "-C", str(target)], input=exported, check=True)
    except (OSError, subprocess.CalledProcessError):
        raise Failure(f"could not unpack the submodule into {target}") from None
    return pinned


def remove_checkout(repo, dest):
    if not dest.exists():
        return
    removed = subprocess.run(
        ["git", "worktree", "remove", "--force", str(dest)],
        cwd=repo,
        check=False,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
    )
    if removed.returncode != 0:
        print(f"warning: could not remove the worktree {dest}", file=sys.stderr)
        subprocess.run(["git", "worktree", "prune"], cwd=repo, check=False)


def build_env(source, target, epoch, environ=os.environ, registry=None):
    """The build environment. With `registry`, the crates come from the
    source archive's `vendor/` and are mapped to `/cargo/registry/src/` and
    that index directory name, where an ordinary build finds them."""
    cargo_home = environ.get("CARGO_HOME") or Path.home() / ".cargo"
    cargo_home = Path(cargo_home).resolve()
    for path in (source, target, cargo_home):
        if any(c.isspace() for c in str(path)):
            raise Failure(f"{path}: build paths must not contain whitespace")
    env = build_variables(environ)
    rust_maps = [
        f"--remap-path-prefix={source}=/pinch64",
        f"--remap-path-prefix={target}=/target",
        f"--remap-path-prefix={cargo_home}=/cargo",
    ]
    c_maps = [
        f"-ffile-prefix-map={source}=/pinch64",
        f"-ffile-prefix-map={target}=/target",
        f"-ffile-prefix-map={cargo_home}=/cargo",
    ]
    if registry:
        # The last matching prefix wins in rustc and GCC; clang prefers the
        # longer key. Either way this one overrides the checkout's. The
        # remainder keeps host separators, as under the Cargo home map.
        registry_src = os.sep.join(["/cargo", "registry", "src", registry])
        vendored = f"{source / 'vendor'}={registry_src}"
        rust_maps.append(f"--remap-path-prefix={vendored}")
        c_maps.append(f"-ffile-prefix-map={vendored}")
    if WINDOWS:
        # Build the native dependencies with the MSVC ABI. Select the
        # compiler explicitly so the prefix maps cannot be ignored by cl.
        for key in list(env):
            if re.fullmatch(
                r"CL|_CL_|LINK|_LINK_|(?:HOST_|TARGET_)?(?:CC|CXX|AR)(?:_[\w.-]+)?",
                key,
                re.I,
            ):
                del env[key]
        env.update(CC="clang-cl", CXX="clang-cl")
        c_maps = ["/clang:" + flag for flag in c_maps]
        # /MAP writes <output>.map beside each linked file. It names objects
        # by their file names only, and /Brepro keeps the time out of it.
        rust_maps[:0] = [
            "-Clinker=lld-link", "-Clink-arg=/Brepro", "-Clink-arg=/DEBUG:NONE",
            "-Clink-arg=/MAP",
        ]
    else:
        # Cargo passes DEBUG=true to build scripts, which cc turns into -g;
        # flags from the environment come later and keep line tables only.
        # The symbols archive is matched by the build ID, so request one.
        c_maps.insert(0, "-g1")
        rust_maps.insert(0, "-Clink-arg=-Wl,--build-id=sha1")
    env.update(
        LC_ALL="C",
        CARGO_HOME=str(cargo_home),
        CARGO_TARGET_DIR=str(target),
        CARGO_BUILD_BUILD_DIR=str(target),
        SOURCE_DATE_EPOCH=str(epoch),
        RUSTFLAGS=" ".join(rust_maps),
        CFLAGS=" ".join(c_maps),
        CXXFLAGS=" ".join([*c_maps, "/EHsc"] if WINDOWS else c_maps),
    )
    return env


def build(source, work, epoch, commit, environ=os.environ, registry=None, pgo=False):
    """Build the core under `work`. Returns its path, the build environment and,
    with `pgo`, the record of its training."""
    target = work / "target"
    env = build_env(source, target, epoch, environ, registry)
    # The core shows it as part of its version.
    env["PINCH64_COMMIT"] = commit
    if run(["rustc", "--print", "host-tuple"], cwd=source, env=env).strip() != TARGET:
        raise Failure(f"build on a {TARGET} host")
    offline = ["--offline"] if registry else []
    command = ["cargo", "build", *CARGO_ARGS]
    trained = None
    try:
        if pgo:
            env, trained = training.train(
                source, work, env, bool(registry), command, PACKAGE_ARGS
            )
        else:
            # Pull requests build without a profile. Still refuse a manifest
            # that would stop the next release from training.
            training.check_trainer_graph(source, env, PACKAGE_ARGS)
        subprocess.run(command + offline, cwd=source, env=env, check=True)
    except subprocess.CalledProcessError as error:
        raise Failure(f"cargo build exited with {error.returncode}") from None
    library = CORE_FILE if WINDOWS else f"lib{CORE}.so"
    return target / "release" / library, env, trained


def debug_symbols(library, dest):
    """The core to package, its debug file and its build ID. On Linux the
    core is stripped and the debug file split from it; on Windows the core is
    unchanged and the debug file is its linker map."""
    if not library.is_file():
        raise Failure(f"the build did not write {library}")
    if WINDOWS:
        # lld names the map after the DLL that rustc linked.
        maps = sorted(library.parent.rglob(MAP_FILE))
        if len(maps) != 1:
            found = [p.relative_to(library.parent).as_posix() for p in maps]
            raise Failure(f"expected one linker map of the core, found {found}")
        return library, maps[0], pe_key(library.read_bytes())
    return split_symbols(library, dest)


def pe_key(image):
    """The key Windows symbol servers file a PE image under: its header
    time stamp, which /Brepro derives from the contents, and its image size."""
    pe = int.from_bytes(image[0x3C:0x40], "little")
    if image[pe:pe + 4] != b"PE\0\0" or image[pe + 24:pe + 26] != b"\x0b\x02":
        raise Failure("the core is not a PE32+ image")
    stamp = int.from_bytes(image[pe + 8:pe + 12], "little")
    size = int.from_bytes(image[pe + 24 + 56:pe + 24 + 60], "little")
    return "%08X%x" % (stamp, size)


def symbols_path(build_id):
    """Where the debug file goes in the symbols archive: GDB looks under
    .build-id/; on Windows the map is filed under the DLL's symbol server key."""
    if WINDOWS:
        return f"{CORE_FILE}/{build_id}/{MAP_FILE}"
    return f".build-id/{build_id[:2]}/{build_id[2:]}.debug"


def split_symbols(library, dest):
    """On Linux, the stripped core and its separate debug file, which a
    debugger finds under `.build-id/` by the core's GNU build ID."""
    notes = run(["readelf", "-n", str(library)], env={**os.environ, "LC_ALL": "C"})
    found = re.findall(r"Build ID: ([0-9a-f]{40})\b", notes)
    if len(found) != 1:
        raise Failure("the core needs exactly one GNU build ID")
    build_id = found[0]
    dest.mkdir(parents=True)
    debug = dest / f"{build_id[2:]}.debug"
    stripped = dest / CORE_FILE
    run(["objcopy", "--only-keep-debug", str(library), str(debug)])
    run(["objcopy", "--strip-all", str(library), str(stripped)])
    return stripped, debug, build_id


def symbols_archive(debug, build_id, manifest, work, out):
    """A zip holding the debug file at symbols_path and SYMBOLS.json, which
    ties it to the package's core."""
    stage_dir = work / "symbols"
    path = stage_dir / symbols_path(build_id)
    path.parent.mkdir(parents=True)
    path.write_bytes(debug.read_bytes())
    record = {
        "format": "pinch64-libretro-symbols/v1",
        "commit": manifest["commit"],
        "target": TARGET,
        "core": CORE_FILE,
        "core_sha256": manifest["files"][CORE_FILE],
        "build_id": build_id,
        "debug_file": path.relative_to(stage_dir).as_posix(),
        "debug_sha256": hashlib.sha256(path.read_bytes()).hexdigest(),
    }
    (stage_dir / "SYMBOLS.json").write_bytes((json.dumps(record, indent=2) + "\n").encode())
    return archive(stage_dir, out, manifest["source_date_epoch"])


def parse_floor(dynamic, symbols):
    """The shared libraries named in `objdump -p` output and the newest symbol
    version of each versioned runtime in `objdump -T` output."""
    floor = {"needed": re.findall(r"NEEDED\s+(\S+)", dynamic)}
    for runtime in ("GLIBC", "GLIBCXX", "CXXABI", "GCC"):
        versions = {
            tuple(int(x) for x in v.split("."))
            for v in re.findall(rf"\b{runtime}_(\d+(?:\.\d+)+)", symbols)
        }
        if versions:
            floor[runtime] = ".".join(map(str, max(versions)))
    return floor


def runtime_floor(library):
    """Direct runtime imports, plus ELF symbol version requirements on Linux."""
    if WINDOWS:
        imports = run(["dumpbin", "/DEPENDENTS", str(library)])
        names = re.findall(r"^\s+(\S+\.dll)\s*$", imports, re.I | re.M)
        if not names:
            raise Failure("could not identify the DLL imports")
        return {"needed": sorted(set(names))}
    return parse_floor(
        run(["objdump", "-p", str(library)]), run(["objdump", "-T", str(library)])
    )


def stage(source, library, env, commit, module_commit, epoch, stage_dir, build_id=None, trained=None):
    files = {}

    def put(name, data):
        path = stage_dir / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(data)
        files[name] = hashlib.sha256(data).hexdigest()

    put(CORE_FILE, library.read_bytes())
    put(
        f"{CORE}.info",
        (source / "crates/pinch64-libretro" / f"{CORE}.info").read_bytes(),
    )
    put("COPYING", (source / "LICENSE").read_bytes())
    put("COPYING.md", (source / "COPYING.md").read_bytes())

    notices = [
        "# Third-party software in this package",
        "",
        "Pinch64 itself is GPL-3.0-or-later (see COPYING.md and COPYING). The",
        "core links the following software; its license texts are under",
        "`licenses/`.",
        "",
        "| Component | Version | License | Texts |",
        "| --- | --- | --- | --- |",
    ]
    packages = metadata(source, env, "--offline")
    linked = crates(source, env, TARGET, PACKAGE_ARGS, packages)
    missing, rustc = collect(source, env, module_commit, linked, notices, put)
    put(
        "SBOM.cdx.json",
        cyclonedx(
            CORE,
            commit,
            CORE_FILE,
            files[CORE_FILE],
            linked,
            lock_checksums((source / "Cargo.lock").read_text(encoding="utf-8")),
            native_components(source, module_commit),
            rustc,
            epoch,
        ),
    )
    if WINDOWS:
        notices += [
            "",
            "The core uses the Microsoft C and C++ runtimes and loads the system",
            "Vulkan loader at run time. These DLLs are not bundled. See the",
            "runtime_floor.needed list in MANIFEST.json for direct DLL imports.",
        ]
    else:
        notices += [
            "",
            "The core loads the system Vulkan loader at run time and links the",
            "system C and C++ runtimes (glibc, libstdc++, libgcc_s) dynamically.",
            "They are not part of this package; libstdc++ and libgcc_s are covered",
            "by the GCC Runtime Library Exception.",
        ]
    notices += [
        "",
        "## Source",
        "",
        f"- Pinch64: {REPOSITORY}, commit `{commit}`. The tree includes",
        "  `Cargo.lock`, the vendored Volk files, the committed shader bank and",
        "  the core's third-party patches: the renderer build's in",
        "  `crates/pinch64-rdp/native`, and the shader bank's, including the",
        "  SPIRV-Tools optimizer patch it was generated with, in",
        "  `crates/pinch64-rdp/generated`.",
        f"- paraLLEl-RDP standalone export: {EXPORT_REPOSITORY}, commit",
        f"  `{module_commit}`.",
        "- Rust crates: crates.io, at the versions above and in `Cargo.lock`.",
        "",
    ]
    put("THIRD_PARTY.md", "\n".join(notices).encode())

    def version(*cmd):
        return tool_version(list(cmd), source, env)

    manifest = {
        "format": "pinch64-libretro-package/v1",
        "commit": commit,
        "parallel_rdp_export": module_commit,
        "source_date_epoch": epoch,
        "target": TARGET,
        "cargo_command": training.command_line(["cargo", "build", *CARGO_ARGS]),
        "rustc": rustc,
        "cargo": version("cargo", "--version"),
        "cc": version(env.get("CC", "cc"), "--version"),
        "cxx": version(env.get("CXX", "c++"), "--version"),
        "ld": version("lld-link" if WINDOWS else "ld", "--version"),
        "python": sys.version.split()[0],
        "zlib": zlib.ZLIB_RUNTIME_VERSION,
        "rustflags": "path prefixes mapped to /pinch64, /target and /cargo",
        "c_flags": "path prefixes mapped to /pinch64 and /target",
        "runtime_floor": runtime_floor(library),
        "build_id": build_id,
        "missing_license_texts": missing,
        "files": dict(sorted(files.items())),
    }
    if not WINDOWS:
        manifest["rustflags"] += ", line tables moved to the symbols archive"
        manifest["c_flags"] += ", -g1 moved to the symbols archive"
        manifest["ldflags"] = "--build-id=sha1"
    if WINDOWS:
        manifest["rustflags"] += (
            ", lld-link /Brepro /DEBUG:NONE, /MAP moved to the symbols archive"
        )
        manifest["c_flags"] += ", /EHsc for C++"
        manifest["msvc_tools"] = env.get("VCTOOLSVERSION", "unavailable")
        manifest["windows_sdk"] = env.get("WINDOWSSDKVERSION", "unavailable")
    if trained:
        manifest["profile_guided"] = trained
    (stage_dir / "MANIFEST.json").write_bytes((json.dumps(manifest, indent=2) + "\n").encode())
    return manifest


def archive(stage_dir, out, epoch):
    """A zip whose bytes depend only on the staged contents, the epoch and
    the zlib version. The staged MANIFEST.json records tool versions."""
    when = datetime.datetime.fromtimestamp(max(epoch, 315532800), datetime.timezone.utc)
    stamp = when.timetuple()[:6]
    with zipfile.ZipFile(out, "w") as zf:
        for path in sorted(p for p in stage_dir.rglob("*") if p.is_file()):
            info = zipfile.ZipInfo(path.relative_to(stage_dir).as_posix(), stamp)
            info.compress_type = zipfile.ZIP_DEFLATED
            mode = 0o755 if path.suffix == ".so" else 0o644
            info.external_attr = (0o100000 | mode) << 16
            info.create_system = 3
            zf.writestr(info, path.read_bytes(), compresslevel=9)
    return hashlib.sha256(out.read_bytes()).hexdigest()


VENDOR_CONFIG = """\
# Build from the crates in vendor/ without the network.
[source.crates-io]
replace-with = "vendored-sources"

[source.vendored-sources]
directory = "vendor"
"""


def source_note(commit, module_commit):
    patch_notes = ", ".join(f"`{path}/PINCH64.md`" for path in PATCHED_SOURCES.values())
    return f"""\
# Pinch64 source

This archive is the corresponding source of the Pinch64 libretro core and Slint
player built from commit `{commit}` of {REPOSITORY}. It contains:

- the files of that commit;
- `{SUBMODULE}/`: the paraLLEl-RDP standalone export at commit
  `{module_commit}` of {EXPORT_REPOSITORY};
- `vendor/`: every crates.io package in `Cargo.lock`, with
  `.cargo/config.toml` selecting them.

For commits with the desktop player's local patches, see
{patch_notes} for upstream revisions and local changes.

Build the core without the network, using the Rust toolchain that
`rust-toolchain.toml` names, a C and C++ compiler and Git, which the build
uses to apply the pinned paraLLEl-RDP patches:

```sh
# Linux
cargo build {shlex.join(["--offline", *BASE_ARGS, *LINUX_SYMBOL_ARGS])}

# Windows (x64 MSVC developer prompt)
cargo build {subprocess.list2cmdline(["--offline", *BASE_ARGS])}
```

Use the command for your host. The libretro package keeps the core's
symbols (Linux debug information, the Windows linker map) in a separate
symbols archive.

To build the standalone Slint player, use CMake and a C++ toolchain for
the renderer and the bundled SDL source. On Windows use an x64 MSVC
developer prompt with the Windows SDK and Ninja. On Linux install pkg-config,
Fontconfig development files and the SDL desktop build dependencies listed
in `tools/package/README.md`. Run from the extracted source root.

```sh
cargo build --frozen --release -p pinch64-slint --no-default-features --features player --bin pinch64
```

The player executable is `target/release/pinch64` on Linux or
`target/release/pinch64.exe` on Windows. This selects the reference CPU
and native RSP. Slint UI files compile into the executable. The combined
player uses Slint under GPL-3.0-only. The player's `THIRD_PARTY.md` and
`SBOM.cdx.json` record the components in the binary package.
`tools/package/README.md` describes the package builds and their host
requirements.
""".encode()


def git_tar(cwd, commit):
    try:
        return subprocess.run(
            ["git", "-c", "core.autocrlf=false", "archive", "--format=tar", commit],
            cwd=cwd,
            check=True,
            stdout=subprocess.PIPE,
        ).stdout
    except (OSError, subprocess.CalledProcessError):
        raise Failure(f"git archive {commit} failed in {cwd}") from None


def vendor(source, env, dest):
    """`cargo vendor` of every locked registry crate from the local cache."""
    try:
        subprocess.run(
            ["cargo", "vendor", "--locked", "--offline", "--versioned-dirs", str(dest)],
            cwd=source,
            env=env,
            check=True,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.PIPE,
            text=True,
        )
    except subprocess.CalledProcessError as error:
        sys.stderr.write(error.stderr)
        raise Failure(f"cargo vendor exited with {error.returncode}") from None


def source_entries(repo, commit, module_commit, vendor_dir):
    """Every path of the source archive, with its mode and its contents as
    bytes or as the file to read them from."""
    entries = {}

    def add(path, executable, data):
        if path in entries:
            raise Failure(f"{path}: the source archive would contain it twice")
        entries[path] = (0o755 if executable else 0o644, data)

    def from_tar(data, prefix):
        with tarfile.open(fileobj=io.BytesIO(data)) as tar:
            for member in tar:
                if member.isfile():
                    add(prefix + member.name, member.mode & 0o111, tar.extractfile(member).read())
                elif not member.isdir():
                    raise Failure(f"{prefix}{member.name}: not a regular file")

    from_tar(git_tar(repo, commit), "")
    # The tree records the submodule as a gitlink; its files come from the export.
    from_tar(git_tar(repo / SUBMODULE, module_commit), SUBMODULE + "/")
    for path in sorted(vendor_dir.rglob("*")):
        name = "vendor/" + path.relative_to(vendor_dir).as_posix()
        if path.is_symlink() or not (path.is_file() or path.is_dir()):
            raise Failure(f"{name}: not a regular file")
        if path.is_file():
            add(name, path.stat().st_mode & 0o111, path)
    # Keep the checkout's command aliases in corresponding source. A second
    # registry/source declaration (or an unknown file) still needs review.
    config = ".cargo/config.toml"
    _, aliases = entries.pop(config, (0, b""))
    if aliases and not re.fullmatch(
        rb'\s*\[alias\]\s*xtask\s*=\s*"[^"\r\n]+"\s*', aliases
    ):
        raise Failure(f"{config}: review the source archive's Cargo configuration")
    add(config, False, aliases + (b"\n" if aliases else b"") + VENDOR_CONFIG.encode())
    add("SOURCE.md", False, source_note(commit, module_commit))
    return entries


def source_digest(archive, commit, renderer):
    """Bind a rebuild to the ordered paths and bytes of the published source.

    Vendor permissions, tar metadata and gzip streams can vary between hosts.
    The archive writer sorts the regular files and emits no directory entries.
    """
    prefix = f"pinch64-{commit[:12]}/"
    required = {
        "Cargo.toml", "Cargo.lock", ".cargo/config.toml", "SOURCE.md",
        "crates/pinch64-libretro/Cargo.toml", "crates/pinch64-player/Cargo.toml",
        "crates/pinch64-slint/Cargo.toml", "vendor/", SUBMODULE + "/",
    }
    previous = ""
    digest = hashlib.sha256()
    with tarfile.open(archive, "r|gz") as tar:
        for entry in tar:
            name = entry.name.removeprefix(prefix)
            if name == entry.name or not entry.isfile() or name <= previous:
                raise Failure(f"{archive.name} has an unexpected source entry {entry.name}")
            previous = name
            required.discard(name)
            if name.startswith("vendor/"):
                required.discard("vendor/")
            if name.startswith(SUBMODULE + "/"):
                required.discard(SUBMODULE + "/")
            data = tar.extractfile(entry).read()
            if name == "SOURCE.md" and data != source_note(commit, renderer):
                raise Failure(f"{archive.name} has a mismatched SOURCE.md")
            digest.update(name.encode() + b"\0" + hashlib.sha256(data).digest())
    if required:
        raise Failure(f"{archive.name} is missing source inputs {sorted(required)}")
    return digest.hexdigest()


def source_archive(entries, root, out, epoch):
    """A gzip tar whose bytes depend only on the entries, `root`, the epoch
    and the Python tarfile, gzip and zlib versions."""
    with open(out, "wb") as f:
        with gzip.GzipFile(filename="", mode="wb", fileobj=f, mtime=epoch) as gz:
            with tarfile.open(fileobj=gz, mode="w", format=tarfile.PAX_FORMAT) as tar:
                for path in sorted(entries):
                    mode, data = entries[path]
                    if isinstance(data, Path):
                        data = data.read_bytes()
                    info = tarfile.TarInfo(f"{root}/{path}")
                    info.mtime = epoch
                    info.mode = mode
                    info.size = len(data)
                    tar.addfile(info, io.BytesIO(data))
    return hashlib.sha256(out.read_bytes()).hexdigest()


def registry_dir(packages):
    """The index directory under Cargo home's `registry/src` that holds the
    crates.io packages in `cargo metadata`'s package list."""
    names = {
        Path(p["manifest_path"]).parent.parent.name
        for p in packages
        if (p["source"] or "").startswith("registry+")
    }
    if len(names) != 1:
        raise Failure(f"expected one crates.io registry directory, found {sorted(names)}")
    return names.pop()


def unpack(archive_path, dest):
    with tarfile.open(archive_path) as tar:
        # The archive was just written here; the filter guards newer Pythons' defaults.
        if hasattr(tarfile, "tar_filter"):
            tar.extractall(dest, filter="tar")
        else:
            tar.extractall(dest)
    (root,) = dest.iterdir()
    return root


def package(repo, commit, epoch, work, out_dir, with_source=False, pgo=False):
    """Build and archive the core. With `with_source`, also write the source
    archive and return its path, digest and the registry directory name."""
    source = work / "src"
    try:
        pinned = checkout(repo, commit, source)
        library, env, trained = build(source, work, epoch, commit, pgo=pgo)
        result = finish(source, library, env, commit, pinned, epoch, work, out_dir, trained)
        if with_source:
            written = write_source(repo, source, env, commit, pinned, epoch, work, out_dir)
    finally:
        remove_checkout(repo, source)
    if not with_source:
        return result, None
    return result, (*written, pinned)


def write_source(repo, source, env, commit, module_commit, epoch, work, out_dir):
    """Write the source archive of `commit`, which is the corresponding source
    of both the libretro core and the standalone player, from the checkout at `source`.
    Returns its path, its digest and the registry directory name."""
    vendor(source, env, work / "vendor")
    registry = registry_dir(metadata(source, env, "--offline"))
    root = f"pinch64-{commit[:12]}"
    entries = source_entries(repo, commit, module_commit, work / "vendor")
    out = out_dir / f"{root}-source.tar.gz"
    return out, source_archive(entries, root, out, epoch), registry


def package_from_source(
    source_out, registry, module_commit, commit, epoch, work, out_dir, pgo=False
):
    """Rebuild the package from the unpacked source archive, offline and with
    an empty Cargo home."""
    work.mkdir(parents=True)
    source = unpack(source_out, work / "unpacked")
    home = work / "cargo-home"
    home.mkdir()
    environ = {**os.environ, "CARGO_HOME": str(home), "CARGO_NET_OFFLINE": "true"}
    library, env, trained = build(source, work, epoch, commit, environ, registry, pgo)
    return finish(source, library, env, commit, module_commit, epoch, work, out_dir, trained)


def finish(source, library, env, commit, module_commit, epoch, work, out_dir, trained=None):
    """Stage and archive the core, and write its symbols to a separate
    archive. Returns the package's path, digest and manifest, and the symbols
    archive's path and digest."""
    name = f"{CORE}-{commit[:12]}-{PLATFORM}"
    library, debug, build_id = debug_symbols(library, work / "split")
    manifest = stage(
        source, library, env, commit, module_commit, epoch, work / "stage", build_id,
        trained,
    )
    out = out_dir / f"{name}.zip"
    digest = archive(work / "stage", out, epoch)
    symbols_out = out_dir / f"{name}-symbols.zip"
    symbols = (symbols_out, symbols_archive(debug, build_id, manifest, work, symbols_out))
    return out, digest, manifest, symbols


def first_difference(first, second, regions=6):
    """Where two zips' entries differ, with the printable text around the
    first few differing regions, to find the input that leaked."""
    with zipfile.ZipFile(first) as a, zipfile.ZipFile(second) as b:
        if a.namelist() != b.namelist():
            return f"entries {a.namelist()} and {b.namelist()}"
        found = []
        for name in a.namelist():
            x, y = a.read(name), b.read(name)
            if x == y:
                continue
            found.append(f"{name} ({len(x)} and {len(y)} bytes)")
            at, shown = 0, 0
            while shown < regions:
                at = next((i for i in range(at, min(len(x), len(y))) if x[i] != y[i]), None)
                if at is None:
                    break

                def text(data):
                    window = data[max(0, at - 48):at + 48]
                    return "".join(chr(c) if 32 <= c < 127 else "." for c in window)

                found.append(f"  at {at}: {text(x)!r} / {text(y)!r}")
                shown += 1
                at += 128
        return "\n".join(found) or "no entry differs"


def report(out, digest, manifest):
    print(f"{out}  sha256 {digest}")
    print(f"core sha256 {manifest['files'][CORE_FILE]}")
    floor = manifest["runtime_floor"]
    if WINDOWS:
        print("imports " + ", ".join(floor["needed"]))
    else:
        print("needs " + ", ".join(f"{k} {v}" for k, v in floor.items() if k != "needed"))
    if manifest["missing_license_texts"]:
        print(
            "no license text found for: " + ", ".join(manifest["missing_license_texts"])
        )


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument(
        "--revision", default="HEAD", help="commit to package (default HEAD)"
    )
    parser.add_argument(
        "--out", type=Path, required=True, help="directory for the archive"
    )
    parser.add_argument(
        "--source",
        action="store_true",
        help="also write the corresponding source archive",
    )
    parser.add_argument(
        "--verify",
        action="store_true",
        help="build again in other directories, from the source archive with "
        "--source, and compare the bytes",
    )
    parser.add_argument(
        "--pgo",
        action="store_true",
        help="optimize with a profile trained on public benchmark images and a 3D scene",
    )
    args = parser.parse_args()

    here = Path(__file__).resolve().parent
    repo = Path(run(["git", "rev-parse", "--show-toplevel"], cwd=here).strip())
    commit = run(
        ["git", "rev-parse", "--verify", f"{args.revision}^{{commit}}"], cwd=repo
    ).strip()
    epoch = int(run(["git", "show", "-s", "--format=%ct", commit], cwd=repo))
    args.out.mkdir(parents=True, exist_ok=True)
    out_dir = args.out.resolve()

    with tempfile.TemporaryDirectory(prefix="pinch64-package-") as tmp:
        work = Path(tmp).resolve() / "a"
        (out, digest, manifest, symbols), source = package(
            repo, commit, epoch, work, out_dir, args.source, args.pgo
        )
        report(out, digest, manifest)
    print(f"{symbols[0]}  sha256 {symbols[1]}  build id {manifest['build_id']}")
    if source:
        print(f"{source[0]}  sha256 {source[1]}")
    if args.verify:
        with tempfile.TemporaryDirectory(prefix="pinch64-package-verify-") as tmp:
            other = Path(tmp).resolve()
            (other / "out").mkdir()
            if source:
                source_out, _, registry, module_commit = source
                second_out, second, _, second_symbols = package_from_source(
                    source_out, registry, module_commit, commit, epoch,
                    other / "elsewhere/b", other / "out", args.pgo,
                )
            else:
                (second_out, second, _, second_symbols), _ = package(
                    repo, commit, epoch, other / "elsewhere/b", other / "out",
                    pgo=args.pgo,
                )
            if second != digest:
                raise Failure(
                    f"not reproducible: second build sha256 {second}; "
                    + first_difference(out, second_out)
                    + "; symbols: "
                    + first_difference(symbols[0], second_symbols[0])
                )
            if second_symbols[1] != symbols[1]:
                raise Failure(
                    f"not reproducible: second symbols sha256 {second_symbols[1]}; "
                    + first_difference(symbols[0], second_symbols[0])
                )
        if source:
            print(
                "verified: an offline build from the source archive in other "
                "directories is byte-identical"
            )
        else:
            print("verified: a second build in other directories is byte-identical")


if __name__ == "__main__":
    try:
        main()
    except (Failure, OSError) as error:
        sys.exit(f"error: {error}")
