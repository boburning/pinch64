#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Build a reproducible Linux or Windows libretro core package from a committed revision.

The build runs in a temporary worktree of the revision with the pinned
toolchain. Path prefixes are mapped so the bytes do not depend on where the
checkout or target directory live. `--verify` builds a second time in other
directories and requires byte-identical archives. See README.md.

Usage: libretro.py --out DIR [--revision REV] [--verify]
Exit status: 0 on success, 1 when a step fails or `--verify` finds different
bytes, 2 for a usage error.
"""

import argparse
import datetime
import hashlib
import json
import os
import re
import subprocess
import sys
import tempfile
import zipfile
import zlib
from pathlib import Path

# -I omits the sibling module's directory.
sys.path.insert(0, str(Path(__file__).resolve().parent))
from package_inputs import Failure, build_variables, collect, crates, metadata, run, tool_version

WINDOWS = sys.platform == "win32"
TARGET = "x86_64-pc-windows-msvc" if WINDOWS else "x86_64-unknown-linux-gnu"
PLATFORM = "windows-x86_64" if WINDOWS else "linux-x86_64"
CORE = "pinch64_libretro"
CORE_FILE = CORE + (".dll" if WINDOWS else ".so")
SUBMODULE = "third_party/parallel-rdp-standalone"
REPOSITORY = "https://github.com/boburning/pinch64"
EXPORT_REPOSITORY = "https://github.com/Themaister/parallel-rdp-standalone"
PACKAGE_ARGS = ["-p", "pinch64-libretro", "--features", "rdp"]
CARGO_ARGS = ["--locked", "--release", "--target", TARGET, *PACKAGE_ARGS]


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


def build_env(source, target, epoch, environ=os.environ):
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
    ]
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
        rust_maps.extend(
            ["-Clinker=lld-link", "-Clink-arg=/Brepro", "-Clink-arg=/DEBUG:NONE"]
        )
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


def build(source, target, epoch):
    env = build_env(source, target, epoch)
    try:
        subprocess.run(["cargo", "build", *CARGO_ARGS], cwd=source, env=env, check=True)
    except FileNotFoundError:
        raise Failure("cargo is not installed") from None
    except subprocess.CalledProcessError as error:
        raise Failure(f"cargo build exited with {error.returncode}") from None
    library = CORE_FILE if WINDOWS else f"lib{CORE}.so"
    return target / TARGET / "release" / library, env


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


def stage(source, library, env, commit, module_commit, epoch, stage_dir):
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
        "  every patch applied to third-party code.",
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
        "cargo_command": " ".join(["cargo", "build", *CARGO_ARGS]),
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
        "missing_license_texts": missing,
        "files": dict(sorted(files.items())),
    }
    if WINDOWS:
        manifest["rustflags"] += ", lld-link /Brepro /DEBUG:NONE"
        manifest["c_flags"] += ", /EHsc for C++"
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


def package(repo, commit, epoch, work, out_dir):
    source = work / "src"
    try:
        pinned = checkout(repo, commit, source)
        library, env = build(source, work / "target", epoch)
        stage_dir = work / "stage"
        manifest = stage(source, library, env, commit, pinned, epoch, stage_dir)
    finally:
        remove_checkout(repo, source)
    out = out_dir / f"{CORE}-{commit[:12]}-{PLATFORM}.zip"
    return out, archive(stage_dir, out, epoch), manifest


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
        "--verify",
        action="store_true",
        help="build again in other directories and compare the bytes",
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
        out, digest, manifest = package(repo, commit, epoch, work, out_dir)
        report(out, digest, manifest)
    if args.verify:
        with tempfile.TemporaryDirectory(prefix="pinch64-package-verify-") as tmp:
            other = Path(tmp).resolve()
            (other / "out").mkdir()
            _, second, _ = package(
                repo, commit, epoch, other / "elsewhere/b", other / "out"
            )
        if second != digest:
            raise Failure(f"not reproducible: second build sha256 {second}")
        print("verified: a second build in other directories is byte-identical")


if __name__ == "__main__":
    try:
        main()
    except (Failure, OSError) as error:
        sys.exit(f"error: {error}")
