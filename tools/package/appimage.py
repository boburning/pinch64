#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Build the AppImage runtime from pinned source and pack the Linux Slint player.

`fetch` downloads the pinned Alpine root and runtime sources into a new
directory and checks them. It also writes source archives of the pinned
runtime commit and of Alpine's musl packaging, which supplies the linked C
library. `runtime` builds the AppImage type 2 runtime twice in that Alpine
root under Docker and requires identical bytes. `pack` turns the
Linux player archive from player.py into an AppImage. It adds the
desktop entry, the icon and the runtime's notices, behind that runtime.
See README.md.

Usage:
  appimage.py fetch DIR
  appimage.py runtime SOURCES OUT
  appimage.py pack PLAYER.tar.gz RUNTIME SOURCES OUT [--verify]
  appimage.py published      names of the source archives a release must offer
"""

import argparse
import datetime
import gzip
import hashlib
import json
import os
import shutil
import stat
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
# Alpine's musl-dev links into the runtime: musl 1.2.5 with the patches in
# aports at this commit. The build fails if Alpine has moved on; then update
# both together.
MUSL_DEV = "musl-dev-1.2.5-r12"
APORTS_REPOSITORY = "https://github.com/alpinelinux/aports"
APORTS_COMMIT = "5245849e14d213abe18d589b4b80d65793327940"
MUSL_PACKAGING = "alpine-musl-1.2.5-r12.tar.gz"
# Upstream source of the libraries linked into the runtime besides runtime.c.
# Name: (URLs, SHA-256, component, version, license, license text in the archive).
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
        # Alpine's copy of musl's release, then musl's own site.
        "https://distfiles.alpinelinux.org/distfiles/v3.21/musl-1.2.5.tar.gz"
        " https://musl.libc.org/releases/musl-1.2.5.tar.gz",
        "a9a118bbe84d8764da0ea0d28b3ab3fae8477fc7e4085d90102b8596fc7c75e4",
        "musl", "1.2.5", "MIT", "COPYRIGHT",
    ),
}
# What a release must offer beside the AppImage: the runtime's own source,
# everything above and Alpine's musl patches. libfuse's LGPL needs the
# runtime, libfuse and the C library it is linked with; the rest is for
# convenience.
PUBLISHED = (RUNTIME_SOURCE, *SOURCES, MUSL_PACKAGING)
IMAGE = "pinch64-appimage-build:3.21.10"
SQUASHFS = (
    "-comp", "zstd", "-b", "1M", "-all-root", "-no-xattrs", "-noappend", "-reproducible",
    "-quiet", "-no-progress",
)
# Build records the runtime step writes and the AppImage carries.
RECORDS = ("runtime.json", "packages.txt", "link-inputs.txt")
# Enough of an AppImage to hold its runtime's section headers.
RUNTIME_LIMIT = 8 << 20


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


def git_archive(repository, commit, prefix, out, *paths):
    """A tree of a pinned commit as a reproducible tar.gz, free of the host's Git settings."""
    env = {k: v for k, v in os.environ.items() if not k.startswith("GIT_CONFIG")}
    env.update(GIT_CONFIG_GLOBAL=os.devnull, GIT_CONFIG_NOSYSTEM="1")
    with tempfile.TemporaryDirectory() as git:
        def run(*args, **kwargs):
            return subprocess.run(["git", "-C", git, *args], check=True, env=env, **kwargs)
        run("init", "-q")
        run("remote", "add", "origin", repository)
        # Only the needed files' contents are fetched, on demand.
        run("fetch", "-q", "--depth", "1", "--filter=blob:none", "origin", commit)
        tar = run(
            "-c", "tar.umask=0022", "archive", "--format=tar", f"--prefix={prefix}/", commit, *paths,
            stdout=subprocess.PIPE,
        ).stdout
    with out.open("xb") as raw, gzip.GzipFile(filename="", mode="wb", fileobj=raw, mtime=0) as f:
        f.write(tar)


def runtime_source(out):
    git_archive(RUNTIME_REPOSITORY, RUNTIME_COMMIT, f"type2-runtime-{RUNTIME_COMMIT[:12]}", out)


def check_sources(sources):
    """The pinned archives, and the runtime source of the pinned commit."""
    for name, (_, digest, *_) in SOURCES.items():
        if sha256(sources / name) != digest:
            raise Failure(f"{name}: unexpected SHA-256")
    if (sources / "type2-runtime.commit").read_text().strip() != RUNTIME_COMMIT:
        raise Failure("the sources are for another runtime commit")
    if (sources / "aports.commit").read_text().strip() != APORTS_COMMIT:
        raise Failure("the sources are for another aports commit")
    for name in PUBLISHED:
        if not (sources / name).is_file():
            raise Failure(f"missing {name}")


def fetch(directory):
    directory.mkdir()
    for name, (url, digest, *_) in [(ALPINE[0], ALPINE[1:]), *SOURCES.items()]:
        download(url, digest, directory / name)
    runtime_source(directory / RUNTIME_SOURCE)
    git_archive(
        APORTS_REPOSITORY, APORTS_COMMIT, MUSL_PACKAGING.removesuffix(".tar.gz"),
        directory / MUSL_PACKAGING, "main/musl",
    )
    (directory / "type2-runtime.commit").write_text(RUNTIME_COMMIT + "\n")
    (directory / "aports.commit").write_text(APORTS_COMMIT + "\n")
    for name in (ALPINE[0], *PUBLISHED):
        print(f"{sha256(directory / name)}  {name}")


def runtime_record(directory, sources):
    return {
        "commit": RUNTIME_COMMIT,
        "alpine": ALPINE[0],
        "musl_dev": MUSL_DEV,
        "aports": APORTS_COMMIT,
        "sha256": sha256(directory / "runtime-x86_64"),
        "sources": {name: sha256(sources / name) for name in PUBLISHED},
    }


def build_runtime(sources, out):
    if sha256(sources / ALPINE[0]) != ALPINE[2]:
        raise Failure(f"{ALPINE[0]}: unexpected SHA-256")
    check_sources(sources)
    subprocess.run(["docker", "import", sources / ALPINE[0], IMAGE], check=True, stdout=subprocess.DEVNULL)
    try:
        builds = docker_builds(sources, out)
    finally:
        subprocess.run(["docker", "image", "rm", IMAGE], stdout=subprocess.DEVNULL)
    first, second = (b / "runtime-x86_64" for b in builds)
    if sha256(first) != sha256(second):
        raise Failure("two runtime builds differ")
    for name in ("packages.txt", "link-inputs.txt"):
        if (builds[0] / name).read_bytes() != (builds[1] / name).read_bytes():
            raise Failure(f"the two builds differ in {name}")
        shutil.copyfile(builds[0] / name, out / name)
    shutil.copy2(first, out / "runtime-x86_64")
    record = runtime_record(out, sources)
    (out / "runtime.json").write_text(json.dumps(record, indent=2) + "\n")
    sys.stdout.write((out / "packages.txt").read_text())
    print(f"{record['sha256']}  runtime-x86_64 (two builds identical)")


def docker_builds(sources, out):
    out.mkdir()
    builds = []
    for n in (1, 2):
        dest = out / f"build{n}"
        dest.mkdir()
        subprocess.run(
            ["docker", "run", "--rm", "-e", f"MUSL_DEV={MUSL_DEV}",
             "-v", f"{sources}:/in:ro", "-v", f"{dest}:/out",
             "-v", f"{HERE / 'appimage/build-runtime.sh'}:/build-runtime.sh:ro",
             IMAGE, "/bin/sh", "/build-runtime.sh"],
            check=True,
        )
        builds.append(dest)
    return builds


def elf_size(data):
    """Where the runtime looks for the image: the end of its section header
    table or of its last section, whichever is later, as runtime.c computes
    it. `data` must reach past the section headers."""
    if len(data) < 64:
        raise Failure("the runtime header is missing or truncated")
    if data[:4] != b"\x7fELF" or data[4] != 2 or data[5] != 1 or data[8:11] != b"AI\x02":
        raise Failure("the runtime is not a little-endian 64-bit ELF with AppImage magic")
    shoff, = struct.unpack_from("<Q", data, 0x28)
    shentsize, shnum = struct.unpack_from("<HH", data, 0x3A)
    end = shoff + shentsize * shnum
    if shnum == 0 or shentsize < 0x28 or len(data) < end:
        raise Failure("the runtime's section headers are missing or truncated")
    offset, size = struct.unpack_from("<QQ", data, end - shentsize + 0x18)
    return max(end, offset + size)


def member(archive, inner):
    """One file from an upstream source archive, by its path below the top folder."""
    with tarfile.open(archive) as tar:
        for item in tar:
            if item.isfile() and item.name.partition("/")[2] == inner:
                return tar.extractfile(item).read()
    raise Failure(f"{archive.name} lacks {inner}")


def gcc_version(packages):
    """The Alpine gcc package whose startup objects and libgcc clang links."""
    found = [line for line in packages.split() if line.startswith("gcc-") and line[4:5].isdigit()]
    if len(found) != 1:
        raise Failure("expected one gcc package in the build record")
    return found[0].removeprefix("gcc-")


def notices(appdir, runtime_dir, sources):
    """The runtime is outside the image, so its notices go inside."""
    runtime = runtime_dir / "runtime-x86_64"
    licenses = appdir / "licenses/AppImage-runtime"
    licenses.mkdir(parents=True)
    for name in RECORDS:
        shutil.copyfile(runtime_dir / name, licenses / name)
    gcc = gcc_version((runtime_dir / "packages.txt").read_text())
    (licenses / "type2-runtime.LICENSE").write_bytes(member(sources / RUNTIME_SOURCE, "LICENSE"))
    rows = [
        "# AppImage runtime",
        "",
        "The executable part at the start of this AppImage is the AppImage type 2",
        "runtime, built by tools/package/appimage.py in the Alpine 3.21.10",
        "minirootfs and statically linked with the parts below. RUNTIME.cdx.json",
        "lists them; runtime.json, packages.txt and link-inputs.txt record the",
        "build, the Alpine packages it used and every file the final link read.",
        "",
        "| Component | Version | License | Text | Source archive (SHA-256) |",
        "| --- | --- | --- | --- | --- |",
        f"| type2-runtime | {RUNTIME_COMMIT[:12]} | MIT | type2-runtime.LICENSE"
        f" | {RUNTIME_SOURCE} ({sha256(sources / RUNTIME_SOURCE)}) |",
    ]
    for name, (_, digest, component, version, license_, text) in SOURCES.items():
        (licenses / f"{component}.{text}").write_bytes(member(sources / name, text))
        if component == "musl":
            version = MUSL_DEV.removeprefix("musl-dev-") + " (Alpine)"
            digest = f"{digest}) with {MUSL_PACKAGING} ({sha256(sources / MUSL_PACKAGING)}"
        rows.append(f"| {component} | {version} | {license_} | {component}.{text} | {name} ({digest}) |")
    rows += [
        f"| GCC startup objects and libgcc | {gcc} (Alpine) | GPL-3.0-or-later WITH"
        " GCC-exception-3.1 | not required | not offered |",
        "",
        f"Runtime source: {RUNTIME_REPOSITORY}/tree/{RUNTIME_COMMIT}. libfuse is built",
        "with the runtime's patches/libfuse/mount.c.diff; zstd is used under its BSD",
        f"license; musl is Alpine's {MUSL_DEV}, musl's release with the patches in",
        f"{MUSL_PACKAGING} (main/musl of {APORTS_REPOSITORY} at {APORTS_COMMIT}).",
        f"The runtime's SHA-256 is {sha256(runtime)}.",
        "",
        "A release that distributes this AppImage also offers every source archive",
        "above. To use a modified libfuse, change it in the runtime sources and",
        "rebuild with build-runtime.sh, whose archive names and appimage.py's",
        "digests you edit to match (and its musl-dev pin and aports commit, together,",
        "once Alpine has a newer musl-dev), then run `appimage.py pack` on the release's",
        "Linux tar.gz with your runtime. `--appimage-extract` or the tar.gz package",
        "also run the player without this runtime.",
    ]
    (licenses / "README.md").write_text("\n".join(rows) + "\n")
    (licenses / "RUNTIME.cdx.json").write_text(json.dumps(sbom(runtime, sources, gcc), indent=2) + "\n")


def sbom(runtime, sources, gcc):
    """A CycloneDX 1.5 SBOM of the runtime; the player has its own SBOM.cdx.json."""
    components = []
    for name, (urls, digest, component, version, license_, _) in SOURCES.items():
        references = [{
            "type": "source-distribution",
            "url": urls.split()[0],
            "hashes": [{"alg": "SHA-256", "content": digest}],
        }]
        if component == "musl":
            version = MUSL_DEV.removeprefix("musl-dev-")
            references.append({
                "type": "source-distribution",
                "url": f"{APORTS_REPOSITORY}/tree/{APORTS_COMMIT}/main/musl",
                "comment": f"Alpine's patches, offered as {MUSL_PACKAGING}",
                "hashes": [{"alg": "SHA-256", "content": sha256(sources / MUSL_PACKAGING)}],
            })
        components.append({
            "type": "library",
            "bom-ref": component,
            "name": component,
            "version": version,
            "licenses": [{"expression": license_}],
            "externalReferences": references,
        })
    components.append({
        "type": "library",
        "bom-ref": "libgcc",
        "name": "GCC startup objects and libgcc",
        "version": gcc,
        "licenses": [{"expression": "GPL-3.0-or-later WITH GCC-exception-3.1"}],
    })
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
            "externalReferences": [
                {"type": "vcs", "url": f"{RUNTIME_REPOSITORY}/tree/{RUNTIME_COMMIT}"},
                {
                    "type": "source-distribution",
                    "url": f"{RUNTIME_REPOSITORY}/tree/{RUNTIME_COMMIT}",
                    "comment": f"offered as {RUNTIME_SOURCE}",
                    "hashes": [{"alg": "SHA-256", "content": sha256(sources / RUNTIME_SOURCE)}],
                },
            ],
        }},
        "components": components,
        "dependencies": [{"ref": "type2-runtime", "dependsOn": [c["bom-ref"] for c in components]}],
    }


def normalize(tree):
    """Modes that do not depend on the packer's umask: 0755 for folders and
    executables, 0644 for other files. Links keep their targets."""
    for root, folders, files in os.walk(tree):
        os.chmod(root, 0o755)
        for name in files:
            path = Path(root) / name
            if not path.is_symlink():
                path.chmod(0o755 if path.stat().st_mode & 0o111 else 0o644)


def build_image(player, runtime_dir, sources, work):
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
    notices(appdir, runtime_dir, sources)
    normalize(appdir)
    image = work / "image.squashfs"
    subprocess.run(
        ["mksquashfs", appdir, image, *SQUASHFS, "-mkfs-time", epoch, "-all-time", epoch],
        # mksquashfs refuses SOURCE_DATE_EPOCH beside the explicit times.
        check=True, env={k: v for k, v in os.environ.items() if k != "SOURCE_DATE_EPOCH"},
    )
    head = (runtime_dir / "runtime-x86_64").read_bytes()
    if elf_size(head) != len(head):
        raise Failure("the runtime has data after its section headers")
    out = work / "Pinch64.AppImage"
    with out.open("xb") as f:
        f.write(head)
        with image.open("rb") as body:
            shutil.copyfileobj(body, f)
    out.chmod(0o755)
    # Read the image back from the AppImage and compare it with the tree:
    # contents, link targets and modes, all owned by root at the epoch.
    check = work / "unpacked"
    subprocess.run(
        ["unsquashfs", "-q", "-no-progress", "-n", "-o", str(len(head)), "-d", check, out],
        check=True, stdout=subprocess.DEVNULL,
    )
    subprocess.run(["diff", "-r", "--no-dereference", appdir, check], check=True)
    when = datetime.datetime.fromtimestamp(int(epoch), datetime.timezone.utc).strftime("%Y-%m-%d %H:%M")
    expected = {
        path.relative_to(appdir).as_posix(): (stat.filemode(path.lstat().st_mode), "0/0", when)
        for path in appdir.rglob("*")
    }
    if image_listing(out) != expected:
        raise Failure("the image's modes, owners or times differ from the tree")
    return out


def image_listing(appimage):
    """Each path in an AppImage's image: (mode, uid/gid, mtime)."""
    with appimage.open("rb") as f:
        offset = elf_size(f.read(RUNTIME_LIMIT))
    # Times are listed to the minute, in UTC.
    lines = subprocess.run(
        ["unsquashfs", "-q", "-no-progress", "-o", str(offset), "-lln", "-UTC", "-d", "", appimage],
        check=True, capture_output=True, text=True,
    ).stdout.splitlines()
    listing = {}
    for line in lines:
        fields = line.split(maxsplit=5)
        if len(fields) < 6 or not fields[5].strip("/"):
            continue
        name = fields[5].split(" -> ")[0].strip("/")
        listing[name] = (fields[0], fields[1], " ".join(fields[3:5]))
    return listing


def pack_receipt(player, image, source_hashes):
    """Bind a verified image to the exact player and redistributable runtime inputs."""
    digests = {"player": sha256(player), "image": sha256(image), "sources": source_hashes}
    return (json.dumps(digests, sort_keys=True) + "\n").encode()


def pack(player, runtime_dir, sources, out, verify):
    check_sources(sources)
    built = json.loads((runtime_dir / "runtime.json").read_text())
    expected = runtime_record(runtime_dir, sources)
    if not isinstance(built, dict) or built.get("sources") != expected["sources"]:
        raise Failure("the runtime was built from other sources")
    if built != expected:
        raise Failure("the runtime or its pins do not match the build record")
    with tempfile.TemporaryDirectory(dir=out.parent) as temp:
        first = build_image(player, runtime_dir, sources, Path(temp) / "a")
        if verify:
            second = build_image(player, runtime_dir, sources, Path(temp) / "other-path")
            if sha256(first) != sha256(second):
                raise Failure("a second AppImage from the same inputs differs")
        first.rename(out)
    if verify:
        out.with_name(out.name + ".inputs.json").write_bytes(pack_receipt(player, out, expected["sources"]))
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
