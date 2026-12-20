#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Plan and assemble a Pinch64 preview release.

`plan` chooses the tag for a release workflow run. A pushed tag must be a
preview of the workspace version, such as `v0.1.0-preview.4`, and names itself.
A scheduled or manual run must be on `main` and takes the next preview number,
such as `v0.1.0-preview.3` after `v0.1.0-preview.2`, for the commit the
workflow chose. `latest=` names the latest preview's commit. A scheduled run is skipped
when the latest preview of that version already points at the commit.

`assemble` checks the packages for one commit, writes the public assets,
SHA256SUMS and notes in `OUT/release` and prints the asset paths relative
to OUT. Give the Linux core folder first for the shared source archive.
See README.md.

Usage:
  release.py plan --event EVENT --ref REF --commit SHA [--tags FILE] [--cargo-toml FILE]
  release.py assemble --commit SHA --tag TAG --out DIR INPUT...
Exit status: 0 on success, 1 when a step fails, 2 for a usage error.
"""

import argparse
import hashlib
import json
import re
import shutil
import subprocess
import sys
import tarfile
import tomllib
import zipfile
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import appimage
import libretro
from package_inputs import Failure

ROOT = Path(__file__).resolve().parents[2]
REPOSITORY = "https://github.com/boburning/pinch64"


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


# Built name, public name, target and manifest format, in publication order.
WINDOWS = "x86_64-pc-windows-msvc"
LINUX = "x86_64-unknown-linux-gnu"
PLAYER = "pinch64-player-candidate/v1"
CORE = "pinch64-libretro-package/v1"
LINUX_CORE = "pinch64_libretro-{c12}-linux-x86_64.zip"
LINUX_PLAYER = "pinch64-player-{c12}-x86_64-unknown-linux-gnu.tar.gz"
IMAGE = "pinch64-player-{c12}-x86_64-unknown-linux-gnu.AppImage"
IMAGE_NAME = "Pinch64-{v}-Linux-x64.AppImage"
PACKAGES = (
    ("pinch64-player-{c12}-x86_64-pc-windows-msvc.zip", "Pinch64-{v}-Windows-x64.zip", WINDOWS, PLAYER),
    (LINUX_PLAYER, "Pinch64-{v}-Linux-x64.tar.gz", LINUX, PLAYER),
    ("pinch64_libretro-{c12}-windows-x86_64.zip", "Pinch64-RetroArch-core-{v}-Windows-x64.zip", WINDOWS, CORE),
    (LINUX_CORE, "Pinch64-RetroArch-core-{v}-Linux-x64.zip", LINUX, CORE),
)
SOURCE = "pinch64-{c12}-source.tar.gz"
SOURCE_NAME = "Pinch64-{v}-source.tar.gz"
# The core symbols archives, merged into one archive under these folders.
SYMBOLS = (
    ("pinch64_libretro-{c12}-linux-x86_64-symbols.zip", "linux-x64", LINUX),
    ("pinch64_libretro-{c12}-windows-x86_64-symbols.zip", "windows-x64", WINDOWS),
)
SYMBOLS_NAME = "Pinch64-{v}-debug-symbols.zip"


def asset_names(c12):
    """Files copied unchanged, in publication order. Core symbols merge separately."""
    built = [name for name, *_ in PACKAGES] + [SOURCE, IMAGE, *appimage.PUBLISHED]
    return [name.format(c12=c12) for name in built]


def public_names(tag):
    """The published release asset names for `tag`, without SHA256SUMS."""
    names = [name for _, name, *_ in PACKAGES] + [SOURCE_NAME, IMAGE_NAME, *appimage.PUBLISHED, SYMBOLS_NAME]
    return [name.format(v=tag.removeprefix("v")) for name in names]


def find_assets(c12, inputs):
    """Require the shared source from the Linux core job, even if another
    platform built a source archive with the same name."""
    names = [name.format(c12=c12) for name, *_ in PACKAGES + SYMBOLS] + [SOURCE.format(c12=c12)]
    linux_inputs = {name.format(c12=c12) for name in (LINUX_CORE, SOURCE)}
    chosen = {}
    for name in names:
        folders = inputs[:1] if name in linux_inputs else inputs
        for folder in folders:
            path = Path(folder) / name
            if path.is_file():
                chosen[name] = path
                break
    missing = [name for name in names if name not in chosen]
    if missing:
        raise Failure("missing release assets: " + ", ".join(missing))
    player_dir = chosen[LINUX_PLAYER.format(c12=c12)].parent
    for name in (IMAGE.format(c12=c12), *appimage.PUBLISHED):
        path = player_dir / name
        if not path.is_file():
            raise Failure(f"missing AppImage input from the Linux player job: {name}")
        chosen[name] = path
    return chosen


def record(path, name, schema, commit, target):
    """Read exactly one top-level package record, without extracting the archive."""
    if path.suffix == ".zip":
        with zipfile.ZipFile(path) as archive:
            records = [archive.read(entry) for entry in archive.infolist() if entry.filename == name]
    else:
        with tarfile.open(path, "r|gz") as archive:
            records = [
                archive.extractfile(entry).read()
                for entry in archive if entry.name == name and entry.isfile()
            ]
    if len(records) != 1:
        raise Failure(f"{path.name} must contain exactly one {name}")
    try:
        data = json.loads(records[0])
    except ValueError as error:
        raise Failure(f"{path.name} has invalid {name}: {error}") from error
    if not isinstance(data, dict) or data.get("format") != schema:
        raise Failure(f"{path.name} has an unexpected {name} format")
    if data.get("commit") != commit or data.get("target") != target:
        raise Failure(f"{path.name} does not match commit {commit} and target {target}")
    return data


def check_inputs(commit, chosen):
    """The build jobs check contents and launch. Bind their results to one
    full release commit and renderer before assigning the public names."""
    c12 = commit[:12]
    slint = renderer = None
    cores = {}
    for built, _, target, schema in PACKAGES:
        path = chosen[built.format(c12=c12)]
        manifest = record(path, "MANIFEST.json", schema, commit, target)
        if manifest.get("missing_license_texts") != []:
            raise Failure(f"{path.name} has missing license texts or no license result")
        export = manifest.get("parallel_rdp_export")
        if not isinstance(export, str) or not re.fullmatch(r"[0-9a-f]{40}", export):
            raise Failure(f"{path.name} has no renderer commit")
        if renderer is not None and renderer != export:
            raise Failure(f"{path.name} has a different renderer commit")
        renderer = export
        if schema == CORE:
            cores[target] = manifest
            continue
        version = manifest.get("slint")
        if not isinstance(version, str) or not re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+", version):
            raise Failure(f"{path.name} has no valid Slint version")
        if slint is not None and slint != version:
            raise Failure("the player packages use different Slint versions")
        if manifest.get("license") != "GPL-3.0-only":
            raise Failure(f"{path.name} has an unexpected player license")
        slint = version
    for built, _, target in SYMBOLS:
        path = chosen[built.format(c12=c12)]
        symbols = record(path, "SYMBOLS.json", "pinch64-libretro-symbols/v1", commit, target)
        if not symbols.get("build_id") or symbols["build_id"] != cores[target].get("build_id"):
            raise Failure(f"{path.name} does not match its core")
    inputs = libretro.source_digest(chosen[SOURCE.format(c12=c12)], commit, renderer)
    for built, _, _, schema in PACKAGES:
        if schema == CORE:
            continue
        path = chosen[built.format(c12=c12)]
        receipt = path.with_name(path.name + ".source-sha256")
        expected = f"{hashlib.sha256(path.read_bytes()).hexdigest()} {inputs}\n".encode()
        if not receipt.is_file() or receipt.read_bytes() != expected:
            raise Failure(f"{path.name} does not match the offline rebuild and source")
    image = chosen[IMAGE.format(c12=c12)]
    receipt = image.with_name(image.name + ".inputs.json")
    digests = {name: appimage.sha256(chosen[name]) for name in appimage.PUBLISHED}
    expected = appimage.pack_receipt(chosen[LINUX_PLAYER.format(c12=c12)], image, digests)
    if not receipt.is_file() or receipt.read_bytes() != expected:
        raise Failure("AppImage does not match the verified player and runtime sources")
    return slint


def merge_symbols(parts, out):
    """Write the symbols archives `(path, folder)` into one zip at `out`.

    Entries keep their bytes and time stamps under `<folder>/`, so the same
    inputs give the same archive.
    """
    with zipfile.ZipFile(out, "w") as merged:
        for path, folder in parts:
            with zipfile.ZipFile(path) as part:
                for entry in part.infolist():
                    if entry.is_dir():
                        continue
                    info = zipfile.ZipInfo(f"{folder}/{entry.filename}", entry.date_time)
                    info.compress_type = zipfile.ZIP_DEFLATED
                    info.create_system = 3
                    info.external_attr = entry.external_attr
                    merged.writestr(info, part.read(entry), compresslevel=9)


def sha256sums(paths):
    lines = []
    for path in paths:
        with Path(path).open("rb") as file:
            digest = hashlib.file_digest(file, "sha256").hexdigest()
        lines.append(f"{digest}  {Path(path).name}\n")
    return "".join(lines)


def notes(tag, commit, slint):
    c12 = commit[:12]
    v = tag.removeprefix("v")

    def get(name):
        return f"[`{name}`]({REPOSITORY}/releases/download/{tag}/{name})"

    runtime_sources = ", ".join(get(name) for name in appimage.PUBLISHED)
    return f"""Preview build of Pinch64 from `main`. Previews pass automated checks. Expect bugs and missing features, and back up your saves.

### Which download do I need?

| To play on | Download |
| --- | --- |
| Windows (64-bit) | {get(f"Pinch64-{v}-Windows-x64.zip")} |
| Linux (64-bit) with FUSE | {get(IMAGE_NAME.format(v=v))} |
| Linux (64-bit) archive | {get(f"Pinch64-{v}-Linux-x64.tar.gz")} |
| RetroArch or another libretro frontend, with its video driver set to Vulkan | {get(f"Pinch64-RetroArch-core-{v}-Windows-x64.zip")} or {get(f"Pinch64-RetroArch-core-{v}-Linux-x64.zip")} |

You need a graphics driver with Vulkan 1.1 and your own legally obtained games. Pinch64 needs no BIOS.

- **AppImage** — Run `chmod +x Pinch64-{v}-Linux-x64.AppImage` and then `./Pinch64-{v}-Linux-x64.AppImage --profile "$HOME/Pinch64 test"`. If FUSE is unavailable, use the Linux archive.
- **Player archives** — Extract the whole archive into a new folder. Run `pinch64.exe` on Windows or `./bin/pinch64` on Linux. Use `--profile` with a new writable folder to try the preview separately. Keep using that path to see the same progress. The [player guide]({REPOSITORY}/blob/{commit}/tools/package/PLAYER.md) covers setup, controls, saves and display troubleshooting.
- **RetroArch core** — See the [libretro core guide]({REPOSITORY}/blob/{commit}/crates/pinch64-libretro/README.md) for setup, options and limits.

### For developers

- Preview `{tag}` passed the [release gates]({REPOSITORY}/blob/{commit}/docs/DEVELOPMENT.md#preview-releases) at commit [{c12}]({REPOSITORY}/commit/{commit}). The release checks built each player and core twice with the same host toolchain and compared the archives byte for byte.
- {get(f"Pinch64-{v}-source.tar.gz")} contains the corresponding source for both players and cores, including vendored crates and the paraLLEl-RDP export. Follow `SOURCE.md` inside it for offline builds and see the [packaging guide]({REPOSITORY}/blob/{commit}/tools/package/README.md) for host requirements.
- The AppImage contains the same Linux player. The runtime and its linked libraries use these additional sources and patches, also listed in `licenses/AppImage-runtime/` inside the image. Download {runtime_sources}.
- Pinch64 source uses GPL-3.0-or-later. The combined player with Slint {slint} uses GPL-3.0-only. Each binary package includes licenses, notices and an SBOM. The Windows player includes the Microsoft Visual C++ runtime DLLs.
- {get(f"Pinch64-{v}-debug-symbols.zip")} holds both cores' symbols under `linux-x64/` and `windows-x64/` for crash reports, matched by build ID or link stamp.
- To check a download against {get("SHA256SUMS")}, run `sha256sum -c --ignore-missing SHA256SUMS` beside it on Linux, or compare `Get-FileHash FILE` in PowerShell.
"""


def assemble(commit, tag, out, inputs):
    """Write the release and return its asset paths, SHA256SUMS last."""
    if not re.fullmatch(r"[0-9a-f]{40}", commit):
        raise Failure(f"not a full commit id: {commit}")
    if not re.fullmatch(r"v[0-9]+\.[0-9]+\.[0-9]+-preview\.[1-9][0-9]*", tag):
        raise Failure(f"not a preview tag: {tag}")
    c12 = commit[:12]
    chosen = find_assets(c12, inputs)
    slint = check_inputs(commit, chosen)
    release_dir = Path(out) / "release"
    release_dir.mkdir(parents=True, exist_ok=True)
    paths = [release_dir / name for name in public_names(tag)]
    for built, target in zip(asset_names(c12), paths[:-1], strict=True):
        shutil.copyfile(chosen[built], target)
    parts = [(chosen[built.format(c12=c12)], folder) for built, folder, _ in SYMBOLS]
    merge_symbols(parts, paths[-1])
    sums = release_dir / "SHA256SUMS"
    sums.write_text(sha256sums(paths), encoding="utf-8", newline="\n")
    (release_dir / "NOTES.md").write_text(notes(tag, commit, slint), encoding="utf-8", newline="\n")
    return [*paths, sums]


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
    assembling.add_argument("inputs", nargs="+", help="artifact folders, Linux core first")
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
                print(path.relative_to(Path(args.out)).as_posix())
    except (Failure, OSError, ValueError, EOFError, tarfile.TarError, zipfile.BadZipFile,
            subprocess.CalledProcessError) as error:
        print(f"release: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
