#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Build a reproducible Linux or Windows libretro core package from a committed revision.

The build runs in a temporary worktree of the revision with the pinned
toolchain. Path prefixes are mapped so the bytes do not depend on where the
checkout or target directory live. `--verify` builds a second time in other
directories and requires byte-identical archives. `--source` also writes the
corresponding source archive, and `--verify` then builds the second time from
that archive without the network. See README.md.

Usage: libretro.py --out DIR [--revision REV] [--source] [--verify]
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
from package_inputs import (
    Failure,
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
# Build line tables for the separate symbols archive (debug_symbols). With
# debug information the core depends on the proc-macro crates' paths, so the
# build names no --target: RUSTFLAGS, and with them the path maps, then reach
# proc macros and build scripts too. build() checks that the host is the
# target.
SYMBOL_ARGS = [
    "--config", 'profile.release.debug="line-tables-only"',
    "--config", 'profile.release.strip="none"',
]
CARGO_ARGS = ["--locked", "--release", *PACKAGE_ARGS, *SYMBOL_ARGS]
PDB_FILE = CORE + ".pdb"


def command_line(args):
    """A command line for the host's shell."""
    return subprocess.list2cmdline(args) if WINDOWS else shlex.join(args)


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
            ["git", "archive", "--format=tar", pinned],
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
        # cc passes -Z7; keep line tables, and leave the compiler's command
        # line, which holds build paths, out of the CodeView records.
        c_maps = ["/clang:" + flag for flag in [
            "-gline-tables-only", "-gno-codeview-command-line", *c_maps
        ]]
        # With debug information rustc passes /DEBUG and /PDBALTPATH:%_PDB%,
        # so the DLL names only the PDB's file name. /DEBUG would turn off
        # /OPT:REF,ICF; keep them on.
        rust_maps[:0] = [
            "-Clinker=lld-link", "-Clink-arg=/Brepro", "-Clink-arg=/OPT:REF,ICF"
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


def build(source, target, epoch, environ=os.environ, registry=None):
    env = build_env(source, target, epoch, environ, registry)
    if run(["rustc", "--print", "host-tuple"], cwd=source, env=env).strip() != TARGET:
        raise Failure(f"build on a {TARGET} host")
    offline = ["--offline"] if registry else []
    try:
        subprocess.run(
            ["cargo", "build", *offline, *CARGO_ARGS], cwd=source, env=env, check=True
        )
    except FileNotFoundError:
        raise Failure("cargo is not installed") from None
    except subprocess.CalledProcessError as error:
        raise Failure(f"cargo build exited with {error.returncode}") from None
    library = CORE_FILE if WINDOWS else f"lib{CORE}.so"
    return target / "release" / library, env


def debug_symbols(library, dest):
    """The core to package, its debug file and its build ID. On Linux the
    core is stripped and the debug file split from it; on Windows the core is
    unchanged and the debug file is its PDB."""
    if not library.is_file():
        raise Failure(f"the build did not write {library}")
    if WINDOWS:
        return (library, *pdb_symbols(library))
    return split_symbols(library, dest)


def codeview_id(image):
    """The symbol server ID (GUID and age) and PDB name in the CodeView
    record of a PE32+ image's debug directory."""
    def u16(at):
        return int.from_bytes(image[at:at + 2], "little")

    def u32(at):
        return int.from_bytes(image[at:at + 4], "little")

    pe = u32(0x3C)
    if image[pe:pe + 4] != b"PE\0\0" or u16(pe + 24) != 0x20B:
        raise Failure("the core is not a PE32+ image")
    sections, optional = u16(pe + 6), pe + 24
    debug_rva, debug_size = u32(optional + 112 + 6 * 8), u32(optional + 116 + 6 * 8)
    table = optional + u16(pe + 20)

    def offset(rva):
        for at in range(table, table + 40 * sections, 40):
            start, size, raw = u32(at + 12), max(u32(at + 8), u32(at + 16)), u32(at + 20)
            if start <= rva < start + size:
                return raw + rva - start
        raise Failure("the core's debug directory is outside its sections")

    found = []
    directory = offset(debug_rva) if debug_size else 0
    for at in range(directory, directory + debug_size, 28):
        if u32(at + 12) != 2:  # IMAGE_DEBUG_TYPE_CODEVIEW
            continue
        record = image[u32(at + 24):u32(at + 24) + u32(at + 16)]
        if record[:4] != b"RSDS":
            continue
        guid = record[4:20]
        build_id = "%08X%04X%04X%s%X" % (
            int.from_bytes(guid[:4], "little"),
            int.from_bytes(guid[4:6], "little"),
            int.from_bytes(guid[6:8], "little"),
            guid[8:].hex().upper(),
            int.from_bytes(record[20:24], "little"),
        )
        found.append((build_id, record[24:].split(b"\0")[0].decode("utf-8")))
    if len(found) != 1:
        raise Failure("the core needs exactly one CodeView record")
    return found[0]


def pdb_symbols(library):
    """On Windows, the PDB that the linker wrote beside the core, and the
    core's symbol server ID."""
    build_id, name = codeview_id(library.read_bytes())
    if name != PDB_FILE:
        raise Failure(f"the core names the PDB {name!r}, not {PDB_FILE!r}")
    pdb = library.with_name(PDB_FILE)
    if not pdb.is_file():
        raise Failure(f"the build did not write {pdb}")
    return pdb, build_id


def symbols_path(build_id):
    """Where a debugger finds the debug file: GDB under .build-id/, Windows
    debuggers in a symbol server layout."""
    if WINDOWS:
        return f"{PDB_FILE}/{build_id}/{PDB_FILE}"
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


def stage(source, library, env, commit, module_commit, epoch, stage_dir, build_id=None):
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
        "  every patch applied to third-party code: the renderer build's in",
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
        "cargo_command": command_line(["cargo", "build", *CARGO_ARGS]),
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
            ", lld-link /Brepro /OPT:REF,ICF, line tables in the PDB of the"
            " symbols archive"
        )
        manifest["c_flags"] += (
            ", /EHsc for C++, -gline-tables-only -gno-codeview-command-line"
        )
        manifest["msvc_tools"] = env.get("VCTOOLSVERSION", "unavailable")
        manifest["windows_sdk"] = env.get("WINDOWSSDKVERSION", "unavailable")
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
    return f"""\
# Pinch64 source for the libretro core

This archive is the corresponding source of the Pinch64 libretro core built
from commit `{commit}` of {REPOSITORY}. It contains:

- the files of that commit;
- `{SUBMODULE}/`: the paraLLEl-RDP standalone export at commit
  `{module_commit}` of {EXPORT_REPOSITORY};
- `vendor/`: every Rust crate in `Cargo.lock`, from crates.io, with
  `.cargo/config.toml` selecting them.

Build the core without the network, using the Rust toolchain that
`rust-toolchain.toml` names, a C and C++ compiler and Git, which the build
uses to apply the pinned paraLLEl-RDP patches:

```sh
cargo build {command_line(["--offline", *CARGO_ARGS])}
```

The command is quoted for the shell of the host that wrote this archive, and
builds for that host. The package moves the core's debug information into a
separate symbols archive.
`tools/package/README.md` describes the reproducible package build and its
host requirements.
""".encode()


def git_tar(cwd, commit):
    try:
        return subprocess.run(
            ["git", "archive", "--format=tar", commit],
            cwd=cwd,
            check=True,
            stdout=subprocess.PIPE,
        ).stdout
    except (OSError, subprocess.CalledProcessError):
        raise Failure(f"git archive {commit} failed in {cwd}") from None


def vendor(source, env, dest):
    """`cargo vendor` of every locked crate, from the local registry cache."""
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
    add(".cargo/config.toml", False, VENDOR_CONFIG.encode())
    add("SOURCE.md", False, source_note(commit, module_commit))
    return entries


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


def package(repo, commit, epoch, work, out_dir, with_source=False):
    """Build and archive the core. With `with_source`, also write the source
    archive and return its path, digest and the registry directory name."""
    source = work / "src"
    try:
        pinned = checkout(repo, commit, source)
        library, env = build(source, work / "target", epoch)
        result = finish(source, library, env, commit, pinned, epoch, work, out_dir)
        if with_source:
            vendor(source, env, work / "vendor")
            registry = registry_dir(metadata(source, env, "--offline"))
    finally:
        remove_checkout(repo, source)
    if not with_source:
        return result, None
    root = f"pinch64-{commit[:12]}"
    entries = source_entries(repo, commit, pinned, work / "vendor")
    source_out = out_dir / f"{root}-source.tar.gz"
    digest = source_archive(entries, root, source_out, epoch)
    return result, (source_out, digest, registry, pinned)


def package_from_source(source_out, registry, module_commit, commit, epoch, work, out_dir):
    """Rebuild the package from the unpacked source archive, offline and with
    an empty Cargo home."""
    work.mkdir(parents=True)
    source = unpack(source_out, work / "unpacked")
    home = work / "cargo-home"
    home.mkdir()
    environ = {**os.environ, "CARGO_HOME": str(home), "CARGO_NET_OFFLINE": "true"}
    library, env = build(source, work / "target", epoch, environ, registry)
    return finish(source, library, env, commit, module_commit, epoch, work, out_dir)


def finish(source, library, env, commit, module_commit, epoch, work, out_dir):
    """Stage and archive the core, and write its symbols to a separate
    archive. Returns the package's path, digest and manifest, and the symbols
    archive's path and digest."""
    name = f"{CORE}-{commit[:12]}-{PLATFORM}"
    library, debug, build_id = debug_symbols(library, work / "split")
    manifest = stage(
        source, library, env, commit, module_commit, epoch, work / "stage", build_id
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
            repo, commit, epoch, work, out_dir, args.source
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
                _, second, _, second_symbols = package_from_source(
                    source_out, registry, module_commit, commit, epoch,
                    other / "elsewhere/b", other / "out",
                )
            else:
                (_, second, _, second_symbols), _ = package(
                    repo, commit, epoch, other / "elsewhere/b", other / "out"
                )
            if second != digest:
                raise Failure(
                    f"not reproducible: second build sha256 {second}; "
                    + first_difference(out, other / "out" / out.name)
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
