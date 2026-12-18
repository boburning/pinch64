#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Plan and assemble a Pinch64 preview release.

`plan` chooses the tag for a release workflow run. A pushed tag must be a
preview of the workspace version, such as `v0.1.0-preview.4`, and names itself.
A scheduled or manual run must be on `main` and takes the next preview number,
such as `v0.1.0-preview.3` after `v0.1.0-preview.2`, for the commit the
workflow chose. `latest=` names the latest preview's commit. A scheduled run is skipped
when the latest preview of that version already points at the commit.

`assemble` collects the packages built for one commit under plain public
names into `OUT/release`, merges the core symbols into one archive, puts the
pinned Qt and ICU sources into `OUT/qt-sources`, writes SHA256SUMS and notes
in each, and prints the asset paths relative to OUT. `qt-sources-tag` prints
the tag of the release that holds the Qt and ICU sources, `qt-sources-title`
its title, and
`check-qt-sources` checks that a published one holds exactly them. See README.md.

Usage:
  release.py plan --event EVENT --ref REF --commit SHA [--tags FILE] [--cargo-toml FILE]
  release.py assemble --commit SHA --tag TAG --out DIR INPUT...
  release.py qt-sources-tag
  release.py qt-sources-title
  release.py check-qt-sources RELEASE_JSON FOLDER
Exit status: 0 on success, 1 when a step fails, 2 for a usage error.
"""

import argparse
import hashlib
import json
import re
import subprocess
import sys
import tomllib
import zipfile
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


# The packages each workflow builds for commit prefix `c12`, and the plain
# name each is published under, in publication order. `{v}` is the tag
# without its leading `v`, such as `0.1.0-preview.4`. The source archive is the
# Linux build's; the Windows one differs only in SOURCE.md.
PACKAGES = (
    ("pinch64-qt-{c12}-x86_64-pc-windows-msvc.zip", "Pinch64-{v}-Windows-x64.zip"),
    ("pinch64-qt-{c12}-x86_64-unknown-linux-gnu.tar.gz", "Pinch64-{v}-Linux-x64.tar.gz"),
    ("pinch64_libretro-{c12}-windows-x86_64.zip", "Pinch64-RetroArch-core-{v}-Windows-x64.zip"),
    ("pinch64_libretro-{c12}-linux-x86_64.zip", "Pinch64-RetroArch-core-{v}-Linux-x64.zip"),
    ("pinch64-{c12}-source.tar.gz", "Pinch64-{v}-source.tar.gz"),
)
# The core symbols archives, merged into one archive under these folders.
SYMBOLS = (
    ("pinch64_libretro-{c12}-linux-x86_64-symbols.zip", "linux-x64"),
    ("pinch64_libretro-{c12}-windows-x86_64-symbols.zip", "windows-x64"),
)
SYMBOLS_NAME = "Pinch64-{v}-debug-symbols.zip"


def qt_source_names():
    """The pinned upstream Qt and ICU source archives the player's notices cite."""
    from qt import ICU_SOURCES, QT_SOURCES

    (version, modules), = QT_SOURCES.items()
    # One pinned Qt version and one ICU release; a second pin must say which ships.
    (icu_name, icu_digest), = ICU_SOURCES.values()
    names = {f"{module}-everywhere-src-{version}.tar.xz": digest for module, digest in modules.items()}
    names[icu_name] = icu_digest
    return names


def qt_sources_tag():
    """The tag of the release that holds the pinned Qt and ICU sources.

    It names the Qt version and a digest of every pinned archive's name and
    SHA-256, so any change to the pins, ICU and the module list included,
    gets a new release and never changes one that earlier releases link to.
    """
    pins = "".join(f"{name} {digest}\n" for name, digest in sorted(qt_source_names().items()))
    return f"qt-sources-{qt_version()}-{hashlib.sha256(pins.encode()).hexdigest()[:8]}"


def qt_version():
    from qt import QT_SOURCES

    (version, _), = QT_SOURCES.items()
    return version


def asset_names(c12):
    """The input file names one release needs, built ones first."""
    return [built.format(c12=c12) for built, _ in PACKAGES + SYMBOLS] + list(qt_source_names())


def public_names(tag):
    """The published release asset names for `tag`, without SHA256SUMS."""
    v = tag.removeprefix("v")
    return [public.format(v=v) for _, public in PACKAGES] + [SYMBOLS_NAME.format(v=v)]


def find_assets(c12, inputs):
    """Pick each expected input from the input folders, the first one found.

    The Linux folder must come before the Windows folder so its source
    archive is chosen. Qt and ICU source archives must have their pinned
    digests. Returns a map from input name to path.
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
    return chosen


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
        digest = hashlib.sha256(Path(path).read_bytes()).hexdigest()
        lines.append(f"{digest}  {Path(path).name}\n")
    return "".join(lines)


def notes(tag, commit):
    c12 = commit[:12]
    v = tag.removeprefix("v")
    qt_tag = qt_sources_tag()
    qt = f"{REPOSITORY}/releases/tag/{qt_tag}"

    def get(name):
        return f"[`{name}`]({REPOSITORY}/releases/download/{tag}/{name})"

    return f"""Preview build of Pinch64 from `main`. Previews pass automated checks but have no manual testing. Expect bugs and missing features, and back up your saves.

### Which download do I need?

| To play on | Download |
| --- | --- |
| Windows (64-bit) | {get(f"Pinch64-{v}-Windows-x64.zip")} |
| Linux (64-bit) | {get(f"Pinch64-{v}-Linux-x64.tar.gz")} |
| RetroArch or another libretro frontend, with its video driver set to Vulkan | {get(f"Pinch64-RetroArch-core-{v}-Windows-x64.zip")} or {get(f"Pinch64-RetroArch-core-{v}-Linux-x64.zip")} |

You need a graphics driver with Vulkan 1.1 and your own legally obtained games. Pinch64 needs no BIOS.

- **Player:** extract the whole archive into a new folder. On Windows, double-click `pinch64.exe`; on Linux, run `./bin/pinch64`. If you started an earlier preview with `--profile`, keep using that path to see its saves. The [player guide]({REPOSITORY}/blob/{commit}/tools/package/PLAYER.md) covers setup, controls and saves.
- **RetroArch core:** see the [libretro core guide]({REPOSITORY}/blob/{commit}/crates/pinch64-libretro/README.md) for setup, options and limits.

The other files are for developers. You don't need them to play.

### For developers

- Commit: [{c12}]({REPOSITORY}/commit/{commit}). Release tag: `{tag}`. The automated [release gates]({REPOSITORY}/blob/main/docs/DEVELOPMENT.md#preview-releases) passed on this commit.
- `Pinch64-{v}-source.tar.gz`: the corresponding source, including vendored crates and the paraLLEl-RDP export. To rebuild a core, follow `SOURCE.md` inside it; for Windows see [the packaging guide]({REPOSITORY}/blob/{commit}/tools/package/README.md). Cores rebuild byte-identically on the same platform and toolchain, and players with the same Qt SDK, compiler and Visual C++ redistributable; the release checked this with a second build of each.
- `Pinch64-{v}-debug-symbols.zip`: debug symbols of both cores for crash reports, in `linux-x64/` and `windows-x64/`, matched to each core by build ID or link stamp.
- Every package includes its licenses, notices and an SBOM. The Windows player also includes the Microsoft Visual C++ runtime DLLs.
- The players use Qt {qt_version()}, and the Linux player also ICU. Their unmodified upstream sources are in the [{qt_tag} release]({qt}). To use your own Qt libraries, see "Replace the Qt libraries" in `PLAYER.md` inside the player package.
- To check a download against `SHA256SUMS`, run `sha256sum -c --ignore-missing SHA256SUMS` beside it on Linux, or compare `Get-FileHash FILE` in PowerShell.
"""


def qt_notes():
    return f"""**You don't need these files to play.** To download Pinch64, see the [releases]({REPOSITORY}/releases).

The Pinch64 players include Qt libraries under the GNU LGPL, which requires their source to be available. These are the corresponding source of those libraries: the unmodified upstream archives of the Qt modules in the player packages and, for convenience, of the ICU release in the Linux player, for every Pinch64 release that links here. `tools/package/qt.py` pins their SHA-256 digests, which `SHA256SUMS` repeats.
"""


def qt_title():
    return f"Qt {qt_version()} source code (license requirement)"


def check_qt_sources(release, folder):
    """Check that a published Qt sources release holds the files in `folder`.

    `release` is the GitHub API's release object. Its uploaded assets must be
    exactly the folder's files apart from NOTES.md, with the same sizes and,
    where GitHub reports one, the same SHA-256.
    """
    expected = {
        path.name: path for path in Path(folder).iterdir() if path.is_file() and path.name != "NOTES.md"
    }
    assets = {asset["name"]: asset for asset in release.get("assets", []) if asset.get("state") == "uploaded"}
    if sorted(assets) != sorted(expected):
        raise Failure(
            f"release {release.get('tag_name')} holds {sorted(assets)}, not the pinned {sorted(expected)}"
        )
    for name, path in expected.items():
        data = path.read_bytes()
        digest = assets[name].get("digest")
        if assets[name].get("size") != len(data) or (
            digest is not None and digest != "sha256:" + hashlib.sha256(data).hexdigest()
        ):
            raise Failure(f"{name} in release {release.get('tag_name')} differs from the pinned archive")


def assemble(commit, tag, out, inputs):
    """Write the release to `out/release` and the Qt sources to `out/qt-sources`.

    Each folder gets its assets, SHA256SUMS and NOTES.md. Returns the asset
    paths of each folder, SHA256SUMS last.
    """
    out = Path(out)
    c12 = commit[:12]
    chosen = find_assets(c12, inputs)
    release_dir, qt_dir = out / "release", out / "qt-sources"
    release_dir.mkdir(parents=True, exist_ok=True)
    qt_dir.mkdir(parents=True, exist_ok=True)
    names = public_names(tag)
    copied = []
    for (built, _), name in zip(PACKAGES, names):
        target = release_dir / name
        target.write_bytes(chosen[built.format(c12=c12)].read_bytes())
        copied.append(target)
    symbols = release_dir / names[-1]
    merge_symbols([(chosen[built.format(c12=c12)], folder) for built, folder in SYMBOLS], symbols)
    copied.append(symbols)
    sources = []
    for name in sorted(qt_source_names()):
        target = qt_dir / name
        target.write_bytes(chosen[name].read_bytes())
        sources.append(target)
    for folder, paths, text in ((release_dir, copied, notes(tag, commit)), (qt_dir, sources, qt_notes())):
        (folder / "SHA256SUMS").write_text(sha256sums(paths), encoding="utf-8", newline="\n")
        (folder / "NOTES.md").write_text(text, encoding="utf-8", newline="\n")
        paths.append(folder / "SHA256SUMS")
    return copied, sources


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
    commands.add_parser("qt-sources-tag")
    commands.add_parser("qt-sources-title")
    checking = commands.add_parser("check-qt-sources")
    checking.add_argument("release", help="the Qt sources release as the GitHub API returns it")
    checking.add_argument("folder", help="the assembled qt-sources folder")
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
        elif args.command == "qt-sources-tag":
            print(qt_sources_tag())
        elif args.command == "qt-sources-title":
            print(qt_title())
        elif args.command == "check-qt-sources":
            check_qt_sources(json.loads(Path(args.release).read_text(encoding="utf-8")), args.folder)
        else:
            for paths in assemble(args.commit, args.tag, args.out, args.inputs):
                for path in paths:
                    print(path.relative_to(Path(args.out)).as_posix())
    except (Failure, OSError, ValueError, subprocess.CalledProcessError) as error:
        print(f"release: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
