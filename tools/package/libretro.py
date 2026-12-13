#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Build a reproducible Linux libretro core package from a committed revision.

The build runs in a fresh worktree of the revision with the pinned toolchain.
Path prefixes are mapped so the bytes do not depend on where the checkout,
target directory or Cargo home live. `--verify` builds a second time in other
directories and requires byte-identical archives. See README.md.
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
from pathlib import Path

TARGET = "x86_64-unknown-linux-gnu"
CORE = "pinch64_libretro"
SUBMODULE = "third_party/parallel-rdp-standalone"
# Native sources compiled into the core, with the notices that cover them.
NATIVE = [
    # (component, version, license, notice in the checkout, name in the package)
    (
        "paraLLEl-RDP",
        "export",
        "MIT",
        "crates/pinch64-rdp/generated/LICENSE-parallel-rdp",
        "parallel-rdp.txt",
    ),
    (
        "Granite",
        "export",
        "MIT",
        "crates/pinch64-rdp/generated/LICENSE-Granite",
        "granite.txt",
    ),
    (
        "Vulkan-Headers",
        "export",
        "Apache-2.0",
        "crates/pinch64-rdp/generated/LICENSE-SPIRV-Tools",
        "apache-2.0.txt",
    ),
    (
        "SPIRV-Tools optimizer fix in the shader bank",
        "see crates/pinch64-rdp/generated",
        "Apache-2.0",
        "crates/pinch64-rdp/generated/LICENSE-SPIRV-Tools",
        "apache-2.0.txt",
    ),
    (
        "Volk",
        "vulkan-sdk-1.4.350.0",
        "MIT",
        "crates/pinch64-rdp/native/volk/LICENSE.md",
        "volk.txt",
    ),
]
LICENSE_FILE = re.compile(
    r"^(licen[cs]e|copying|notice|unlicense|copyright)", re.IGNORECASE
)


def run(cmd, cwd=None, env=None):
    result = subprocess.run(
        cmd, cwd=cwd, env=env, check=True, text=True, stdout=subprocess.PIPE
    )
    return result.stdout


def checkout(repo, commit, dest):
    """A detached worktree of `commit` with its pinned submodule, offline and
    without changing the repository's configuration."""
    run(["git", "worktree", "add", "--detach", "--quiet", str(dest), commit], cwd=repo)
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
        sys.exit(f"{module}: initialize the submodule with commit {pinned} first")
    target = dest / SUBMODULE
    target.mkdir(parents=True, exist_ok=True)
    subprocess.run(["tar", "-x", "-C", str(target)], input=exported, check=True)
    return pinned


def remove_checkout(repo, dest):
    subprocess.run(
        ["git", "worktree", "remove", "--force", str(dest)],
        cwd=repo,
        check=False,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
    )


def build_env(source, target, epoch):
    cargo_home = Path(os.environ.get("CARGO_HOME", Path.home() / ".cargo"))
    env = {
        k: v
        for k, v in os.environ.items()
        if k not in ("RUSTFLAGS", "CARGO_ENCODED_RUSTFLAGS", "CFLAGS", "CXXFLAGS")
    }
    rust_maps = [
        f"--remap-path-prefix={source}=/pinch64",
        f"--remap-path-prefix={target}=/target",
        f"--remap-path-prefix={cargo_home}=/cargo",
    ]
    c_maps = [
        f"-ffile-prefix-map={source}=/pinch64",
        f"-ffile-prefix-map={target}=/target",
    ]
    env.update(
        CARGO_TARGET_DIR=str(target),
        SOURCE_DATE_EPOCH=str(epoch),
        RUSTFLAGS=" ".join(rust_maps),
        CFLAGS=" ".join(c_maps),
        CXXFLAGS=" ".join(c_maps),
    )
    return env


def build(source, target, epoch):
    env = build_env(source, target, epoch)
    subprocess.run(
        [
            "cargo",
            "build",
            "--locked",
            "--release",
            "--target",
            TARGET,
            "-p",
            "pinch64-libretro",
            "--features",
            "rdp",
        ],
        cwd=source,
        env=env,
        check=True,
    )
    return target / TARGET / "release" / f"lib{CORE}.so", env


def crates(source, env):
    """Crates linked into the core: normal edges without proc macros."""
    tree = run(
        [
            "cargo",
            "tree",
            "--locked",
            "--offline",
            "-p",
            "pinch64-libretro",
            "--features",
            "rdp",
            "-e",
            "normal,no-proc-macro",
            "--target",
            TARGET,
            "--prefix",
            "none",
            "-f",
            "{p}|{l}",
        ],
        cwd=source,
        env=env,
    )
    meta = json.loads(
        run(
            ["cargo", "metadata", "--locked", "--offline", "--format-version", "1"],
            cwd=source,
            env=env,
        )
    )
    dirs = {
        (p["name"], p["version"]): Path(p["manifest_path"]).parent
        for p in meta["packages"]
    }
    found = {}
    for line in tree.splitlines():
        if "|" not in line:
            continue
        package, license_ = line.split("|", 1)
        name, version = package.split()[:2]
        version = version.removeprefix("v")
        license_ = license_.removesuffix(" (*)")
        found[(name, version)] = (license_, dirs[(name, version)], "(" in package)
    return sorted(found.items())


def license_texts(directory):
    return sorted(
        p for p in directory.iterdir() if p.is_file() and LICENSE_FILE.match(p.name)
    )


def tool_version(cmd):
    try:
        return run(cmd).splitlines()[0].strip()
    except (OSError, subprocess.CalledProcessError):
        return "unavailable"


def runtime_floor(library):
    """Shared libraries the core needs and the newest symbol version of each
    versioned runtime: the oldest system that can load it."""
    try:
        dynamic = run(["objdump", "-p", str(library)])
        symbols = run(["objdump", "-T", str(library)])
    except (OSError, subprocess.CalledProcessError):
        return {"unknown": "objdump unavailable"}
    floor = {"needed": re.findall(r"NEEDED\s+(\S+)", dynamic)}
    for runtime in ("GLIBC", "GLIBCXX", "CXXABI", "GCC"):
        versions = {
            tuple(int(x) for x in v.split("."))
            for v in re.findall(rf"\b{runtime}_(\d+(?:\.\d+)+)", symbols)
        }
        if versions:
            floor[runtime] = ".".join(map(str, max(versions)))
    return floor


def stage(source, library, env, commit, module_commit, epoch, stage_dir):
    files = {}

    def put(name, data):
        path = stage_dir / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(data)
        files[name] = hashlib.sha256(data).hexdigest()

    put(f"{CORE}.so", library.read_bytes())
    put(
        f"{CORE}.info",
        (source / "crates/pinch64-libretro" / f"{CORE}.info").read_bytes(),
    )
    put("COPYING", (source / "LICENSE").read_bytes())

    notices = [
        "# Third-party software in this package",
        "",
        "Pinch64 itself is GPL-3.0-or-later (see COPYING). The core links the",
        "following software; its license texts are under `licenses/`.",
        "",
        "| Component | Version | License | Texts |",
        "| --- | --- | --- | --- |",
    ]
    missing = []
    for (name, version), (license_, directory, local) in crates(source, env):
        if local:
            continue
        texts = license_texts(directory)
        for text in texts:
            put(f"licenses/{name}-{version}/{text.name}", text.read_bytes())
        if not texts:
            missing.append(f"{name} {version}")
        listed = (
            ", ".join(f"`licenses/{name}-{version}/{t.name}`" for t in texts)
            or "none in crate"
        )
        notices.append(f"| {name} (Rust crate) | {version} | {license_} | {listed} |")
    for component, version, license_, path, name in NATIVE:
        put(f"licenses/native/{name}", (source / path).read_bytes())
        if version == "export":
            version = f"paraLLEl-RDP export {module_commit[:12]}"
        notices.append(
            f"| {component} | {version} | {license_} | `licenses/native/{name}` |"
        )
    sysroot = Path(run(["rustc", "--print", "sysroot"], cwd=source).strip())
    rust_doc = sysroot / "share/doc/rust"
    if (rust_doc / "COPYRIGHT-library.html").exists():
        put(
            "licenses/rust-std/COPYRIGHT-library.html",
            (rust_doc / "COPYRIGHT-library.html").read_bytes(),
        )
        for text in sorted((rust_doc / "licenses").glob("*.txt")):
            put(f"licenses/rust-std/{text.name}", text.read_bytes())
        rust_texts = "`licenses/rust-std/`"
    else:
        missing.append("Rust standard library")
        rust_texts = "not found in the toolchain"
    notices.append(
        f"| Rust standard library | {tool_version(['rustc', '--version'])} | "
        f"MIT OR Apache-2.0, see COPYRIGHT-library.html | {rust_texts} |"
    )
    notices += [
        "",
        (
            "The core loads the system Vulkan loader at run time and links the "
            "system C and C++ runtimes dynamically; they are not part of this package."
        ),
        "",
    ]
    put("THIRD_PARTY.md", "\n".join(notices).encode())

    manifest = {
        "format": "pinch64-libretro-package/v1",
        "commit": commit,
        "parallel_rdp_export": module_commit,
        "source_date_epoch": epoch,
        "target": TARGET,
        "cargo_command": f"cargo build --locked --release --target {TARGET} "
        "-p pinch64-libretro --features rdp",
        "rustc": tool_version(["rustc", "--version"]),
        "cc": tool_version([os.environ.get("CC", "cc"), "--version"]),
        "cxx": tool_version([os.environ.get("CXX", "c++"), "--version"]),
        "rustflags": "path prefixes mapped to /pinch64, /target and /cargo",
        "c_flags": "path prefixes mapped to /pinch64 and /target",
        "runtime_floor": runtime_floor(library),
        "missing_license_texts": missing,
        "files": dict(sorted(files.items())),
    }
    (stage_dir / "MANIFEST.json").write_text(json.dumps(manifest, indent=2) + "\n")
    return manifest


def archive(stage_dir, out, epoch):
    """A zip whose bytes depend only on the staged contents and the epoch."""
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
    out = out_dir / f"{CORE}-{commit[:12]}-linux-x86_64.zip"
    return out, archive(stage_dir, out, epoch), manifest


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

    repo = Path(run(["git", "rev-parse", "--show-toplevel"]).strip())
    commit = run(
        ["git", "rev-parse", "--verify", f"{args.revision}^{{commit}}"], cwd=repo
    ).strip()
    epoch = int(run(["git", "show", "-s", "--format=%ct", commit], cwd=repo))
    args.out.mkdir(parents=True, exist_ok=True)
    out_dir = args.out.resolve()

    with tempfile.TemporaryDirectory(prefix="pinch64-package-") as tmp:
        out, digest, manifest = package(repo, commit, epoch, Path(tmp) / "a", out_dir)
        print(f"{out}  sha256 {digest}")
        floor = manifest["runtime_floor"]
        print(
            "needs " + ", ".join(f"{k} {v}" for k, v in floor.items() if k != "needed")
        )
        if manifest["missing_license_texts"]:
            print(
                "no license text found for: "
                + ", ".join(manifest["missing_license_texts"])
            )
        if args.verify:
            with tempfile.TemporaryDirectory(prefix="pinch64-package-verify-") as other:
                again = Path(other) / "out"
                again.mkdir()
                _, second, _ = package(
                    repo, commit, epoch, Path(other) / "elsewhere/b", again
                )
            if second != digest:
                sys.exit(f"not reproducible: second build sha256 {second}")
            print("verified: a second build in other directories is byte-identical")


if __name__ == "__main__":
    main()
