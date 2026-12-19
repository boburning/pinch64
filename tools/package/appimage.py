#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Build the AppImage runtime from pinned source and pack the Linux Qt player.

`fetch` downloads the pinned Alpine root and runtime sources into a new
directory and checks them. It also writes the runtime source archive from
the pinned commit. `runtime` builds the AppImage type 2 runtime twice in
that Alpine root under Docker and requires identical bytes. `pack` turns the
Linux player archive from qt.py into an AppImage: the same files plus the
desktop entry, the icon and the runtime's notices, behind that runtime.
See README.md.

Usage:
  appimage.py fetch DIR
  appimage.py runtime SOURCES OUT
  appimage.py pack PLAYER.tar.gz RUNTIME SOURCES OUT [--verify]
  appimage.py published      names of the source archives a release must offer
"""

import argparse
import gzip
import hashlib
import json
import os
import shutil
import struct
import subprocess
import sys
import tarfile
import tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
RUNTIME_REPOSITORY = "https://github.com/AppImage/type2-runtime"
RUNTIME_COMMIT = "fedfad51acc2860b2916a1eef32ba4a500ff31ef"
RUNTIME_SOURCE = f"type2-runtime-{RUNTIME_COMMIT[:12]}.tar.gz"
# The build root, imported into Docker; not part of the runtime.
ALPINE = (
    "alpine-minirootfs-3.21.10-x86_64.tar.gz",
    "https://dl-cdn.alpinelinux.org/alpine/v3.21/releases/x86_64/alpine-minirootfs-3.21.10-x86_64.tar.gz",
    "d225c786541b5ae5ba006ef541701d9ecc7e732bd16317c08adfb93212345efa",
)
# Upstream source of everything linked into the runtime besides runtime.c.
# Name: (URL, SHA-256, version, license, license text in the archive).
SOURCES = {
    "fuse-3.15.0.tar.xz": (
        "https://github.com/libfuse/libfuse/releases/download/fuse-3.15.0/fuse-3.15.0.tar.xz",
        "70589cfd5e1cff7ccd6ac91c86c01be340b227285c5e200baa284e401eea2ca0",
        "libfuse", "3.15.0", "LGPL-2.1-only", "LGPL2.txt",
    ),
    "squashfuse-0.5.2.tar.gz": (
        "https://github.com/vasi/squashfuse/releases/download/0.5.2/squashfuse-0.5.2.tar.gz",
        "54e4baaa20796e86a214a1f62bab07c7c361fb7a598375576d585712691178f5",
        "squashfuse", "0.5.2", "BSD-2-Clause", "LICENSE",
    ),
    "zstd-1.5.7.tar.gz": (
        "https://github.com/facebook/zstd/releases/download/v1.5.7/zstd-1.5.7.tar.gz",
        "eb33e51f49a15e023950cd7825ca74a4a2b43db8354825ac24fc1b7ee09e6fa3",
        "zstd", "1.5.7", "BSD-3-Clause", "LICENSE",
    ),
    "musl-1.2.5.tar.gz": (
        # musl's own site, then Alpine's copy of the same archive.
        "https://musl.libc.org/releases/musl-1.2.5.tar.gz"
        " https://distfiles.alpinelinux.org/distfiles/v3.21/musl-1.2.5.tar.gz",
        "a9a118bbe84d8764da0ea0d28b3ab3fae8477fc7e4085d90102b8596fc7c75e4",
        "musl", "1.2.5", "MIT", "COPYRIGHT",
    ),
}
# What a release must offer beside the AppImage: the runtime's own source
# and everything above (libfuse's LGPL needs it; the rest is for convenience).
PUBLISHED = (RUNTIME_SOURCE, *SOURCES)
IMAGE = "pinch64-appimage-build:3.21.10"
SQUASHFS = ("-comp", "zstd", "-b", "1M", "-all-root", "-no-xattrs", "-noappend", "-quiet", "-no-progress")


class Failure(Exception):
    pass


def sha256(path):
    digest = hashlib.sha256()
    with open(path, "rb") as f:
        for block in iter(lambda: f.read(1 << 20), b""):
            digest.update(block)
    return digest.hexdigest()


def download(url, digest, path):
    """Fetch the first URL that answers; the digest decides what is accepted."""
    for each in url.split():
        if subprocess.run(
            ["curl", "--fail", "--silent", "--show-error", "--location", "--retry", "2",
             "--retry-all-errors", "--connect-timeout", "30", "-o", path, each],
        ).returncode == 0:
            break
    else:
        raise Failure(f"could not download {path.name}")
    if sha256(path) != digest:
        raise Failure(f"{path.name}: unexpected SHA-256 {sha256(path)}")


def runtime_source(out):
    """The pinned commit as a reproducible tar.gz: git archive, gzip without a name or time."""
    with tempfile.TemporaryDirectory() as git:
        run = lambda *args: subprocess.run(["git", "-C", git, *args], check=True, capture_output=True)
        run("init", "-q")
        run("fetch", "-q", "--depth", "1", RUNTIME_REPOSITORY, RUNTIME_COMMIT)
        tar = run("archive", "--format=tar", f"--prefix=type2-runtime-{RUNTIME_COMMIT[:12]}/", RUNTIME_COMMIT).stdout
    with out.open("xb") as raw, gzip.GzipFile(filename="", mode="wb", fileobj=raw, mtime=0) as f:
        f.write(tar)


def fetch(directory):
    directory.mkdir()
    for name, (url, digest, *_) in [(ALPINE[0], ALPINE[1:]), *SOURCES.items()]:
        download(url, digest, directory / name)
    runtime_source(directory / RUNTIME_SOURCE)
    (directory / "type2-runtime.commit").write_text(RUNTIME_COMMIT + "\n")
    for name in (ALPINE[0], *PUBLISHED):
        print(f"{sha256(directory / name)}  {name}")


def build_runtime(sources, out):
    if sha256(sources / ALPINE[0]) != ALPINE[2]:
        raise Failure(f"{ALPINE[0]}: unexpected SHA-256")
    for name, (_, digest, *_) in SOURCES.items():
        if sha256(sources / name) != digest:
            raise Failure(f"{name}: unexpected SHA-256")
    subprocess.run(["docker", "import", sources / ALPINE[0], IMAGE], check=True, stdout=subprocess.DEVNULL)
    out.mkdir()
    builds = []
    for n in (1, 2):
        dest = out / f"build{n}"
        dest.mkdir()
        subprocess.run(
            ["docker", "run", "--rm", "-v", f"{sources}:/in:ro", "-v", f"{dest}:/out",
             "-v", f"{HERE / 'appimage/build-runtime.sh'}:/build-runtime.sh:ro",
             IMAGE, "/bin/sh", "/build-runtime.sh"],
            check=True,
        )
        builds.append(dest)
    first, second = (b / "runtime-x86_64" for b in builds)
    if sha256(first) != sha256(second):
        raise Failure("two runtime builds differ")
    if (builds[0] / "packages.txt").read_bytes() != (builds[1] / "packages.txt").read_bytes():
        raise Failure("the two builds used different Alpine packages")
    shutil.copy2(first, out / "runtime-x86_64")
    record = {
        "commit": RUNTIME_COMMIT,
        "alpine": ALPINE[0],
        "sha256": sha256(first),
        "packages": (builds[0] / "packages.txt").read_text().split(),
        "sources": {name: sha256(sources / name) for name in PUBLISHED},
    }
    (out / "runtime.json").write_text(json.dumps(record, indent=2) + "\n")
    print(f"{record['sha256']}  runtime-x86_64 (two builds identical)")


def elf_size(data):
    """The end of the section header table: where the runtime looks for the image."""
    if data[:4] != b"\x7fELF" or data[4] != 2 or data[5] != 1 or data[8:11] != b"AI\x02":
        raise Failure("the runtime is not a little-endian 64-bit ELF with AppImage magic")
    shoff, = struct.unpack_from("<Q", data, 0x28)
    shentsize, shnum = struct.unpack_from("<HH", data, 0x3A)
    return shoff + shentsize * shnum


def member(archive, inner):
    """One file from an upstream source archive, by its path below the top folder."""
    with tarfile.open(archive) as tar:
        for item in tar:
            if item.isfile() and item.name.partition("/")[2] == inner:
                return tar.extractfile(item).read()
    raise Failure(f"{archive.name} lacks {inner}")


def notices(appdir, runtime, sources):
    """The runtime is outside the image, so its notices go inside."""
    licenses = appdir / "licenses/AppImage-runtime"
    licenses.mkdir(parents=True)
    (licenses / "type2-runtime.LICENSE").write_bytes(member(sources / RUNTIME_SOURCE, "LICENSE"))
    rows = [
        "# AppImage runtime",
        "",
        "The executable part at the start of this AppImage is the AppImage type 2",
        "runtime, built by tools/package/appimage.py from these upstream sources",
        "and statically linked with them. RUNTIME.cdx.json lists the same parts.",
        f"Runtime source: {RUNTIME_REPOSITORY}/tree/{RUNTIME_COMMIT}",
        "",
        "| Component | Version | License | Text | Source archive (SHA-256) |",
        "| --- | --- | --- | --- | --- |",
        f"| type2-runtime | {RUNTIME_COMMIT[:12]} | MIT | type2-runtime.LICENSE"
        f" | {RUNTIME_SOURCE} ({sha256(sources / RUNTIME_SOURCE)}) |",
    ]
    for name, (_, digest, component, version, license_, text) in SOURCES.items():
        (licenses / f"{component}.{text}").write_bytes(member(sources / name, text))
        rows.append(f"| {component} | {version} | {license_} | {component}.{text} | {name} ({digest}) |")
    rows += [
        "",
        "libfuse is built with the patch in the runtime source",
        "(patches/libfuse/mount.c.diff); zstd is used under its BSD license.",
        f"The runtime's SHA-256 is {sha256(runtime)}.",
        "A release that distributes",
        "this AppImage also offers every archive above. To use a modified libfuse,",
        "build the runtime with appimage.py and put it in front of this AppImage's",
        "image, which `./Pinch64-*.AppImage --appimage-offset` locates; or run the",
        "player from `--appimage-extract` or the tar.gz package, which need no runtime.",
    ]
    (licenses / "README.md").write_text("\n".join(rows) + "\n")
    (licenses / "RUNTIME.cdx.json").write_text(json.dumps(sbom(runtime, sources), indent=2) + "\n")


def sbom(runtime, sources):
    """A CycloneDX 1.5 SBOM of the runtime; the player has its own SBOM.cdx.json."""
    components = [{
        "type": "library",
        "bom-ref": component,
        "name": component,
        "version": version,
        "licenses": [{"expression": license_}],
        "hashes": [{"alg": "SHA-256", "content": digest}],
        "externalReferences": [{"type": "distribution", "url": url.split()[0]}],
    } for name, (url, digest, component, version, license_, _) in SOURCES.items()]
    return {
        "bomFormat": "CycloneDX",
        "specVersion": "1.5",
        "version": 1,
        "metadata": {"component": {
            "type": "application",
            "bom-ref": "type2-runtime",
            "name": "AppImage type 2 runtime",
            "version": RUNTIME_COMMIT,
            "licenses": [{"expression": "MIT"}],
            "hashes": [{"alg": "SHA-256", "content": sha256(runtime)}],
            "externalReferences": [{"type": "vcs", "url": f"{RUNTIME_REPOSITORY}/tree/{RUNTIME_COMMIT}"}],
        }},
        "components": components,
        "dependencies": [{"ref": "type2-runtime", "dependsOn": [c["bom-ref"] for c in components]}],
    }


def build_image(player, runtime, sources, work):
    """Write work/Pinch64.AppImage and return its path."""
    work.mkdir()
    appdir = work / "AppDir"
    appdir.mkdir()
    with tarfile.open(player) as tar:
        tar.extractall(appdir, filter="tar")
    manifest = json.loads((appdir / "MANIFEST.json").read_text())
    epoch = str(manifest["source_date_epoch"])
    if not os.access(appdir / "bin/pinch64", os.X_OK):
        raise Failure("the archive is not the Linux player")
    (appdir / "AppRun").symlink_to("bin/pinch64")
    shutil.copyfile(HERE / "appimage/pinch64.desktop", appdir / "pinch64.desktop")
    shutil.copyfile(HERE / "appimage/pinch64.svg", appdir / "pinch64.svg")
    (appdir / ".DirIcon").symlink_to("pinch64.svg")
    notices(appdir, runtime, sources)
    image = work / "image.squashfs"
    subprocess.run(
        ["mksquashfs", appdir, image, *SQUASHFS, "-mkfs-time", epoch, "-all-time", epoch],
        # mksquashfs refuses SOURCE_DATE_EPOCH beside the explicit times.
        check=True, env={k: v for k, v in os.environ.items() if k != "SOURCE_DATE_EPOCH"},
    )
    head = runtime.read_bytes()
    if elf_size(head) != len(head):
        raise Failure("the runtime has data after its section headers")
    out = work / "Pinch64.AppImage"
    with out.open("xb") as f:
        f.write(head)
        with image.open("rb") as body:
            shutil.copyfileobj(body, f)
    out.chmod(0o755)
    # Read the image back from the AppImage and compare it with the tree.
    check = work / "unpacked"
    subprocess.run(
        ["unsquashfs", "-q", "-no-progress", "-n", "-o", str(len(head)), "-d", check, out],
        check=True, stdout=subprocess.DEVNULL,
    )
    subprocess.run(["diff", "-r", "--no-dereference", appdir, check], check=True)
    return out


def pack(player, runtime_dir, sources, out, verify):
    runtime = runtime_dir / "runtime-x86_64"
    with tempfile.TemporaryDirectory(dir=out.parent) as temp:
        first = build_image(player, runtime, sources, Path(temp) / "a")
        if verify:
            second = build_image(player, runtime, sources, Path(temp) / "other-path")
            if sha256(first) != sha256(second):
                raise Failure("a second AppImage from the same inputs differs")
        first.rename(out)
    print(f"{sha256(out)}  {out.name}" + (" (packed twice, identical)" if verify else ""))


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    commands = parser.add_subparsers(dest="command", required=True)
    commands.add_parser("fetch").add_argument("dir", type=Path)
    commands.add_parser("published")
    runtime = commands.add_parser("runtime")
    runtime.add_argument("sources", type=Path)
    runtime.add_argument("out", type=Path)
    packer = commands.add_parser("pack")
    packer.add_argument("player", type=Path)
    packer.add_argument("runtime", type=Path)
    packer.add_argument("sources", type=Path)
    packer.add_argument("out", type=Path)
    packer.add_argument("--verify", action="store_true", help="pack twice and require identical bytes")
    args = parser.parse_args()
    try:
        if args.command == "published":
            print("\n".join(PUBLISHED))
        elif args.command == "fetch":
            fetch(args.dir.resolve())
        elif args.command == "runtime":
            build_runtime(args.sources.resolve(), args.out.resolve())
        else:
            pack(args.player.resolve(), args.runtime.resolve(), args.sources.resolve(),
                 args.out.resolve(), args.verify)
    except (Failure, OSError, subprocess.CalledProcessError, KeyError, ValueError) as e:
        print(f"appimage.py: {e}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
