#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Plan and assemble a Pinch64 preview release.

`plan` chooses the tag for a release workflow run. A pushed tag must be a
preview of the workspace version, such as `v0.1.0-preview.4`, and names itself.
A scheduled or manual run must be on `main` and takes the next preview number,
such as `v0.1.0-preview.3` after `v0.1.0-preview.2`, for the commit the
workflow chose. `latest=` names the latest preview's commit. A scheduled run is skipped
when the latest preview of that version already points at the commit.

`assemble` collects the packages built for one commit into a release folder,
writes SHA256SUMS and the release notes, and prints the asset names.
See README.md.

Usage:
  release.py plan --event EVENT --ref REF --commit SHA [--tags FILE] [--cargo-toml FILE]
  release.py assemble --commit SHA --tag TAG --out DIR INPUT...
Exit status: 0 on success, 1 when a step fails, 2 for a usage error.
"""

import argparse
import hashlib
import re
import subprocess
import sys
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(Path(__file__).resolve().parent))
REPOSITORY = "https://github.com/boburning/pinch64"


class Failure(Exception):
    pass


def workspace_version(cargo_toml):
    """The `[workspace.package]` version from a Cargo.toml text."""
    version = tomllib.loads(cargo_toml).get("workspace", {}).get("package", {}).get("version")
    if not isinstance(version, str) or not re.fullmatch(r"\d+\.\d+\.\d+", version):
        raise Failure(f"no plain workspace version in Cargo.toml: {version!r}")
    return version


def remote_tags(ls_remote):
    """Map tag name to commit from `git ls-remote --tags` output.

    An annotated tag's peeled line (`^{}`) gives its commit and wins.
    """
    tags = {}
    for line in ls_remote.splitlines():
        if not line.strip():
            continue
        sha, ref = line.split()
        if not ref.startswith("refs/tags/"):
            continue
        name = ref.removeprefix("refs/tags/")
        if name.endswith("^{}"):
            tags[name.removesuffix("^{}")] = sha
        else:
            tags.setdefault(name, sha)
    return tags


def previews(version, tags):
    """The preview numbers of `version` among `tags`, with their commits."""
    pattern = re.compile(rf"v{re.escape(version)}-preview\.([1-9]\d*)")
    found = {}
    for name, sha in tags.items():
        match = pattern.fullmatch(name)
        if match:
            found[int(match.group(1))] = sha
    return found


def plan(event, ref, commit, version, tags):
    """Return `(tag, build)` for a workflow run.

    A tag push releases that tag, which must be a preview of `version`. Any
    other run must be on main and takes the next preview number. A scheduled
    run builds only when the latest preview is on another commit.
    """
    if event == "push":
        tag = ref.removeprefix("refs/tags/")
        if ref == tag or not previews(version, {tag: commit}):
            raise Failure(f"a pushed release tag must be v{version}-preview.<n>, not {ref}")
        return tag, True
    if ref != "refs/heads/main":
        raise Failure(f"previews are released from main, not {ref}")
    found = previews(version, tags)
    latest = max(found, default=0)
    tag = f"v{version}-preview.{latest + 1}"
    if event == "schedule" and latest and found[latest] == commit:
        return tag, False
    return tag, True


# The release assets for commit prefix `c12`, in publication order. The source
# archive is the Linux build's; the Windows one differs only in SOURCE.md. The
# Qt and ICU source archives are the pinned upstream ones the player's notices
# cite.


def qt_source_names():
    from qt import ICU_SOURCES, QT_SOURCES

    (version, modules), = QT_SOURCES.items()
    # One pinned Qt version and one ICU release; a second pin must say which ships.
    (icu_name, icu_digest), = ICU_SOURCES.values()
    names = {f"{module}-everywhere-src-{version}.tar.xz": digest for module, digest in modules.items()}
    names[icu_name] = icu_digest
    return names


def asset_names(c12):
    return [
        f"pinch64-qt-{c12}-x86_64-unknown-linux-gnu.tar.gz",
        f"pinch64-qt-{c12}-x86_64-pc-windows-msvc.zip",
        f"pinch64_libretro-{c12}-linux-x86_64.zip",
        f"pinch64_libretro-{c12}-windows-x86_64.zip",
        f"pinch64-{c12}-source.tar.gz",
        f"pinch64_libretro-{c12}-linux-x86_64-symbols.zip",
        f"pinch64_libretro-{c12}-windows-x86_64-symbols.zip",
    ] + list(qt_source_names())


def find_assets(c12, inputs):
    """Pick each expected asset from the input folders, the first one found.

    The Linux folder must come before the Windows folder so its source
    archive is chosen. Qt and ICU source archives must have their pinned
    digests.
    """
    chosen = {}
    for folder in inputs:
        for name in asset_names(c12):
            path = Path(folder) / name
            if name not in chosen and path.is_file():
                chosen[name] = path
    missing = [name for name in asset_names(c12) if name not in chosen]
    if missing:
        raise Failure("missing release assets: " + ", ".join(missing))
    for name, digest in qt_source_names().items():
        if hashlib.sha256(chosen[name].read_bytes()).hexdigest() != digest:
            raise Failure(f"{name} is not the pinned upstream archive")
    return [chosen[name] for name in asset_names(c12)]


def sha256sums(paths):
    lines = []
    for path in paths:
        digest = hashlib.sha256(Path(path).read_bytes()).hexdigest()
        lines.append(f"{digest}  {Path(path).name}\n")
    return "".join(lines)


def notes(tag, commit):
    c12 = commit[:12]
    return f"""Preview build of Pinch64 at [{c12}]({REPOSITORY}/commit/{commit}) on `main`. Previews passed the automated [release gates]({REPOSITORY}/blob/main/docs/DEVELOPMENT.md#preview-releases), but have no manual testing. Expect missing features and bugs, and keep backups of your saves.

**Packages**
- `pinch64-qt-{c12}-x86_64-unknown-linux-gnu.tar.gz` and `pinch64-qt-{c12}-x86_64-pc-windows-msvc.zip`: the Pinch64 player for Linux and Windows x86-64. Each archive includes licenses, notices, an SBOM and its Qt libraries; the Windows player includes the Microsoft Visual C++ runtime installer.
- `pinch64_libretro-{c12}-linux-x86_64.zip` and `pinch64_libretro-{c12}-windows-x86_64.zip`: the libretro core for RetroArch and other frontends. Each archive includes licenses, notices and an SBOM.
- `pinch64-{c12}-source.tar.gz`: the corresponding source, including vendored crates and the paraLLEl-RDP export.
- `qt*-everywhere-src-*.tar.xz` and `icu4c-*-src.tgz`: the unmodified Qt and ICU sources of the libraries in the player packages.
- `*-symbols.zip`: debug symbols for crash reports, matched to each core by build ID or link stamp.

**Use**
- The player needs a Vulkan 1.1 GPU driver. See the [player guide]({REPOSITORY}/blob/{commit}/tools/package/PLAYER.md) for setup, controls and saves.
- The core needs a libretro frontend with Vulkan, such as RetroArch, and a Vulkan 1.1 GPU driver. See the [libretro core guide]({REPOSITORY}/blob/{commit}/crates/pinch64-libretro/README.md) for setup, options and limits.
- Bring your own legally obtained games. Pinch64 needs no BIOS.

**Verify**
- Download the files into one folder and run `sha256sum -c SHA256SUMS`.
- To rebuild a core from source, follow `SOURCE.md` inside the source archive. It gives the Linux command. For Windows, see [the packaging guide]({REPOSITORY}/blob/{commit}/tools/package/README.md). On the same platform and toolchain the core packages are byte-identical. The player packages are byte-identical when rebuilt with the same Qt SDK and compiler; the release checked this with a second build of each.
- To use your own Qt libraries with the player, see "Replace the Qt libraries" in `PLAYER.md` inside the player package.

Release tag: `{tag}`.
"""


def assemble(commit, tag, out, inputs):
    out = Path(out)
    out.mkdir(parents=True, exist_ok=True)
    assets = find_assets(commit[:12], inputs)
    copied = []
    for path in assets:
        target = out / path.name
        target.write_bytes(path.read_bytes())
        copied.append(target)
    (out / "SHA256SUMS").write_text(sha256sums(copied), encoding="utf-8", newline="\n")
    (out / "NOTES.md").write_text(notes(tag, commit), encoding="utf-8", newline="\n")
    return copied + [out / "SHA256SUMS"]


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    commands = parser.add_subparsers(dest="command", required=True)
    planning = commands.add_parser("plan")
    planning.add_argument("--event", required=True)
    planning.add_argument("--ref", required=True)
    planning.add_argument("--commit", required=True)
    planning.add_argument("--tags", help="`git ls-remote --tags` output; default: ask origin")
    planning.add_argument("--cargo-toml", help="the released commit's Cargo.toml; default: this checkout's")
    assembling = commands.add_parser("assemble")
    assembling.add_argument("--commit", required=True)
    assembling.add_argument("--tag", required=True)
    assembling.add_argument("--out", required=True)
    assembling.add_argument("inputs", nargs="+")
    args = parser.parse_args()
    try:
        if args.command == "plan":
            if not re.fullmatch(r"[0-9a-f]{40}", args.commit):
                raise Failure(f"not a full commit id: {args.commit}")
            cargo_toml = Path(args.cargo_toml) if args.cargo_toml else ROOT / "Cargo.toml"
            version = workspace_version(cargo_toml.read_text(encoding="utf-8"))
            if args.tags:
                listing = Path(args.tags).read_text(encoding="utf-8")
            else:
                listing = subprocess.run(
                    ["git", "ls-remote", "--tags", "origin", "v*"],
                    cwd=ROOT,
                    check=True,
                    capture_output=True,
                    text=True,
                ).stdout
            tags = remote_tags(listing)
            tag, build = plan(args.event, args.ref, args.commit, version, tags)
            found = previews(version, tags)
            print(f"tag={tag}")
            print(f"build={'true' if build else 'false'}")
            print(f"latest={found[max(found)] if found else ''}")
        else:
            for path in assemble(args.commit, args.tag, args.out, args.inputs):
                print(path.name)
    except (Failure, OSError, subprocess.CalledProcessError) as error:
        print(f"release: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
