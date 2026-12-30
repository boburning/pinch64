#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Plan and assemble a Pinch64 preview release.

`plan` chooses the tag for a release workflow run. A pushed tag must be a
preview of the workspace version, such as `v0.1.0-preview.4`, and names itself.
A scheduled or manual run must be on `main` and takes the next preview number,
such as `v0.1.0-preview.3` after `v0.1.0-preview.2`, for the commit the
workflow chose. `latest=` names the latest preview's commit. Ordinary runs reuse a complete publication covering the request.

`assemble` checks the packages for one commit, writes the public assets,
SHA256SUMS and notes in `OUT/release` and prints the asset paths relative
to OUT. Give the Linux core folder first for the shared source archive.
See README.md.

Usage:
  release.py plan --event EVENT --ref REF --commit SHA [--tags FILE] [--cargo-toml FILE]
  release.py changes --commit SHA --tag TAG > changes.json
  release.py assemble --commit SHA --tag TAG --changes changes.json --out DIR INPUT...
  release.py inventory --tag TAG
Exit status: 0 on success, 1 when a step fails, 2 for a usage error.
"""

import argparse
import ast
import hashlib
import html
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
# Workflow commands and source handoff must agree with the chosen commit's tools.
# Advance this identifier when those interfaces become incompatible.
# v4: the core jobs pass --pgo too and assembly requires every training record.
RELEASE_CONTRACT = "pinch64-release/v4"
PREVIEW = r"v[0-9]+\.[0-9]+\.[0-9]+-preview\.[1-9][0-9]*"
REVISION = r"[0-9a-f]{40}"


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


def published_tags():
    return remote_tags(subprocess.run(
        ["git", "ls-remote", "--tags", REPOSITORY, "v*"],
        check=True, capture_output=True, text=True, timeout=30,
    ).stdout)


def previews(version, tags):
    """The preview numbers of `version` among `tags`, with their commits."""
    pattern = re.compile(rf"v{re.escape(version)}-preview\.([1-9]\d*)")
    found = {}
    for name, sha in tags.items():
        match = pattern.fullmatch(name)
        if match:
            found[int(match.group(1))] = sha
    return found


def plan(event, ref, commit, version, tags, releases=(), minimum="", rebuild=False):
    """Return `(tag, build)` for a workflow run.

    A tag push releases that tag, which must be a preview of `version`. Any
    other run must be on main. Reserve every tag, reuse only complete releases.
    """
    if event == "push":
        tag = ref.removeprefix("refs/tags/")
        if ref == tag or not previews(version, {tag: commit}):
            raise Failure(f"a pushed release tag must be v{version}-preview.<n>, not {ref}")
        return tag, True
    if ref != "refs/heads/main":
        raise Failure(f"previews are released from main, not {ref}")
    if minimum:
        validate_minimum(minimum)
    if not rebuild:
        for shipped in releases:
            if covers(shipped["source"], minimum or commit):
                return shipped["tag"], False
    if minimum and not contains(commit, minimum):
        raise Failure(f"no qualified candidate includes {minimum}; newest Required success is {commit}")
    if any(not contains(commit, item["source"]) for item in releases):
        raise Failure("selected commit would regress the published preview")
    latest = max(previews(version, tags), default=0)
    return f"v{version}-preview.{latest + 1}", True


def covers(source, minimum):
    return contains(source, minimum) and contains("main", source)


def inventory_for(tag, source, body):
    """Match only publisher records, never a change-list link or target_commitish."""
    records = re.findall(
        rf"^(Preview build of Pinch64 at |- Commit: |- Preview `{re.escape(tag)}` passed .* at commit |"
        rf"- Built from )\[([0-9a-f]{{12}})\]\({re.escape(REPOSITORY)}/commit/({REVISION})\)(.*)$",
        body, re.M,
    )
    if len(records) != 1:
        return None
    kind, short, full, suffix = records[0]
    if full != source or short != source[:12]:
        return None
    if kind.startswith("Preview build"):
        # The first Qt packages used commit names and carried their own Qt and ICU sources.
        return [
            f"pinch64-qt-{short}-x86_64-unknown-linux-gnu.tar.gz",
            f"pinch64-qt-{short}-x86_64-pc-windows-msvc.zip",
            f"pinch64_libretro-{short}-linux-x86_64.zip",
            f"pinch64_libretro-{short}-windows-x86_64.zip",
            f"pinch64-{short}-source.tar.gz",
            f"pinch64_libretro-{short}-linux-x86_64-symbols.zip",
            f"pinch64_libretro-{short}-windows-x86_64-symbols.zip",
            "qtbase-everywhere-src-6.12.1.tar.xz", "qtdeclarative-everywhere-src-6.12.1.tar.xz",
            "qtsvg-everywhere-src-6.12.1.tar.xz", "qttranslations-everywhere-src-6.12.1.tar.xz",
            "icu4c-73_2-src.tgz",
        ]
    if not suffix.startswith("."):
        return None
    names = public_names(tag)
    runtime = RUNTIME_SOURCE_NAME.format(v=tag[1:])
    if kind == "- Commit: ":
        if not suffix.startswith(f". Release tag: `{tag}`."):
            return None
        names.remove(IMAGE_NAME.format(v=tag[1:]))
        names.remove(runtime)
    elif kind.startswith("- Preview"):
        index = names.index(runtime)
        names[index:index + 1] = appimage.PUBLISHED
    return names


def published(pages, tags):
    """Newest numbered complete application previews, including earlier inventories."""
    releases = {}
    for page in pages:
        for item in page:
            tag = item["tag_name"]
            if (re.fullmatch(PREVIEW, tag) and tag in tags and item["draft"] is False
                    and item["prerelease"] is True and item["published_at"]):
                releases[tag] = item
    for tag in sorted(releases, key=lambda t: tuple(map(int, re.findall(r"\d+", t))), reverse=True):
        item = releases[tag]
        source = tags[tag]
        body = item["body"] or ""
        expected = inventory_for(tag, source, body)
        if not expected:
            continue
        assets = {a["name"]: a["digest"] for a in item["assets"]
                  if a["state"] == "uploaded" and a["size"] > 0
                  and re.fullmatch(r"sha256:[0-9a-f]{64}", a.get("digest") or "")}
        if not set(expected + ["SHA256SUMS"]) <= assets.keys():
            continue
        # Reconstruct exactly the ordered file written by sha256sums. Checking
        # its REST digest binds every package without downloading old archives.
        sums = {name: assets[name] for name in expected}
        data = "".join(f"{digest[7:]}  {name}\n" for name, digest in sums.items())
        if assets["SHA256SUMS"] != "sha256:" + hashlib.sha256(data.encode()).hexdigest():
            continue
        receipt = re.search(rf"^Publisher: ({re.escape(REPOSITORY)}/actions/runs/\d+/attempts/\d+)\s*$",
                            body, re.M)
        yield {"tag": tag, "source": source, "url": item["html_url"], "assets": sums,
               "publisher": receipt[1] if receipt else None}


def contains(source, minimum):
    if source == minimum:
        return True
    # A positive proof in either direction works even in a shallow clone.
    if source != "main":
        for older, newer in ((minimum, source), (source, minimum)):
            if subprocess.run(["git", "--no-replace-objects", "merge-base", "--is-ancestor", older, newer],
                              capture_output=True, timeout=10).returncode == 0:
                return older == minimum
    result = json.loads(subprocess.run(
        ["gh", "api", f"repos/boburning/pinch64/compare/{minimum}...{source}?per_page=1"],
        check=True, capture_output=True, timeout=25,
    ).stdout)
    if result["status"] in ("behind", "diverged"):
        return False
    if result["status"] not in ("ahead", "identical") or result["merge_base_commit"]["sha"] != minimum:
        raise Failure("cannot establish preview ancestry")
    return True


def validate_minimum(minimum):
    if not re.fullmatch(REVISION, minimum) or not contains("main", minimum):
        raise Failure("minimum must be a full commit SHA on main")


def compatible_tools(source):
    """Inspect the selected revision's declaration without executing its code."""
    try:
        module = ast.parse(source)
    except SyntaxError:
        return False
    declarations = [node.value.value if isinstance(node.value, ast.Constant) else None
                    for node in module.body if isinstance(node, ast.Assign)
                    and any(isinstance(target, ast.Name) and target.id == "RELEASE_CONTRACT"
                            for target in node.targets)]
    return declarations == [RELEASE_CONTRACT]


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
RUNTIME_SOURCE_NAME = appimage.SOURCE_BUNDLE
# The core symbols archives, merged into one archive under these folders.
SYMBOLS = (
    ("pinch64_libretro-{c12}-linux-x86_64-symbols.zip", "linux-x64", LINUX),
    ("pinch64_libretro-{c12}-windows-x86_64-symbols.zip", "windows-x64", WINDOWS),
)
SYMBOLS_NAME = "Pinch64-{v}-debug-symbols.zip"


def asset_names(c12):
    """Files copied unchanged. Runtime sources and core symbols merge separately."""
    built = [name for name, *_ in PACKAGES] + [SOURCE, IMAGE]
    return [name.format(c12=c12) for name in built]


def public_names(tag):
    """The published release asset names for `tag`, without SHA256SUMS."""
    names = [name for _, name, *_ in PACKAGES] + [SOURCE_NAME, IMAGE_NAME, RUNTIME_SOURCE_NAME, SYMBOLS_NAME]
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
        training = manifest.get("profile_guided")
        if not isinstance(training, dict) or not training.get("inputs") or not re.fullmatch(
                r"[0-9a-f]{64}", str(training.get("profile_text_sha256"))):
            raise Failure(f"{path.name} is not a profile-guided build")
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


def gh_pages(endpoint):
    """Read all pages with the release job's existing GitHub CLI credentials."""
    output = subprocess.run(
        ["gh", "api", "--paginate", "--jq", "@json", f"repos/boburning/pinch64/{endpoint}"],
        check=True, capture_output=True, text=True, timeout=120,
    ).stdout
    return [json.loads(line) for line in output.split("\n") if line]


def collect_changes(tag, commit):
    """Compare with the newest published application preview ancestral to commit.

    Tags without releases, drafts, stable releases and source-only releases are
    not prior previews. A newer preview can exist when an older tag is rebuilt.
    Read every comparison page; never silently summarize an incomplete interval.
    """
    candidates = published(gh_pages("releases?per_page=100"), published_tags())
    result = {"format": "pinch64-release-changes/v1", "tag": tag, "commit": commit,
              "previous": None, "previous_commit": None, "commits": []}
    for item in candidates:
        previous = item["tag"]
        if previous == tag:
            continue
        pages = gh_pages(f"compare/{item['source']}...{commit}?per_page=100")
        if not pages:
            raise Failure("empty release comparison")
        first = pages[0]
        if first.get("status") in ("behind", "diverged"):
            continue
        if first.get("status") not in ("ahead", "identical"):
            raise Failure("unexpected release comparison status")
        base = first.get("base_commit", {}).get("sha")
        if base != item["source"]:
            raise Failure("release comparison has the wrong source")
        rows = []
        for page in pages:
            if (page.get("status") != first["status"]
                    or page.get("base_commit", {}).get("sha") != base
                    or page.get("total_commits") != first.get("total_commits")):
                raise Failure("release comparison changed between pages")
            rows.extend(page.get("commits", []))
        if len(rows) != first.get("total_commits"):
            raise Failure("incomplete release comparison")
        result.update(previous=previous, previous_commit=base)
        break
    else:
        # A first preview has no interval to summarize. Identify its exact build
        # without describing all repository history as newly delivered changes.
        rows = gh_pages(f"commits/{commit}")
        if len(rows) != 1 or rows[0].get("sha") != commit:
            raise Failure("missing first-preview commit")
    result["commits"] = [{"sha": row.get("sha"), "message": row.get("commit", {}).get("message")}
                         for row in rows]
    check_changes(result, tag, commit)
    return result


def check_changes(changes, tag, commit):
    """Bind the prepared change list to this tag and exact built revision."""
    if (not isinstance(changes, dict) or changes.get("format") != "pinch64-release-changes/v1"
            or changes.get("tag") != tag or changes.get("commit") != commit):
        raise Failure("release changes do not match the tag and commit")
    previous, base = changes.get("previous"), changes.get("previous_commit")
    if previous is None:
        if base is not None:
            raise Failure("first-preview changes have a comparison base")
    elif (not isinstance(previous, str) or not re.fullmatch(PREVIEW, previous) or previous == tag
          or not isinstance(base, str) or not re.fullmatch(REVISION, base)):
        raise Failure("invalid previous application preview")
    rows = changes.get("commits")
    if not isinstance(rows, list):
        raise Failure("missing release change list")
    seen = set()
    for row in rows:
        if (not isinstance(row, dict) or not isinstance(row.get("sha"), str)
                or not re.fullmatch(REVISION, row["sha"]) or row["sha"] in seen
                or not isinstance(row.get("message"), str) or not row["message"].strip()):
            raise Failure("invalid or duplicate release change")
        seen.add(row["sha"])
    if (rows and commit not in seen) or (not rows and base != commit):
        raise Failure("release change list does not reach the built commit")
    if previous is None and len(rows) != 1:
        raise Failure("first-preview changes must identify only the built commit")


def markdown_text(text):
    """Commit messages are plain text, not trusted release-page markup."""
    return re.sub(r"([\\`*_{}\[\]()#!|])", r"\\\1", html.escape(text, quote=False))


def change_notes(changes):
    rows = changes["commits"]
    previous = changes["previous"]
    if previous is None:
        introduction = "First application preview; the build revision is listed below."
        comparison = f"[Build source]({REPOSITORY}/tree/{changes['commit']})"
    else:
        introduction = f"Changes since [{previous}]({REPOSITORY}/releases/tag/{previous})."
        comparison = (f"[Full change comparison]({REPOSITORY}/compare/"
                      f"{changes['previous_commit']}...{changes['commit']})")
    if not rows:
        return f"{introduction}\n\nNo source changes; this preview rebuilds the same commit.\n\n{comparison}", ""
    highlights = []
    all_changes = []
    for row in rows:
        link = f"[{row['sha'][:12]}]({REPOSITORY}/commit/{row['sha']})"
        all_changes.append(f"- {markdown_text(row['message'].splitlines()[0])} ({link})")
        # A short plain-text Release-note line can be reviewed in the normal PR
        # description and retained in its squash commit; no nightly approval.
        # It can wrap: the note goes on until the next blank line or note.
        for note in re.findall(r"^Release-note: (.*(?:\n(?!Release-note: )[^\n]*\S[^\n]*)*)",
                               "\n".join(row["message"].splitlines()), re.M):
            if note.strip():
                highlights.append(f"- {markdown_text(' '.join(note.split()))} ({link})")
    # Every reviewed line counts: one can warn about an upgrade.
    selected = highlights if highlights else all_changes[-6:]
    summary = "\n".join(selected)
    if not highlights and len(all_changes) > 6:
        summary += f"\n\n{len(all_changes) - 6} more entries are available in the full comparison."
    expanded = "\n".join(all_changes[-30:])
    if len(all_changes) > 30:
        expanded = f"Showing the last 30 of {len(all_changes)} commits; see the full comparison.\n\n" + expanded
    return f"{introduction}\n\n{summary}\n\n{comparison}", expanded


def notes(tag, commit, slint, changes):
    check_changes(changes, tag, commit)
    c12 = commit[:12]
    v = tag.removeprefix("v")

    def get(name):
        return f"[`{name}`]({REPOSITORY}/releases/download/{tag}/{name})"

    summary, expanded = change_notes(changes)
    return f"""**Pinch64 {v} — Preview**

Preview build from `main`, qualified by the automated [release checks]({REPOSITORY}/blob/{commit}/docs/DEVELOPMENT.md#preview-releases). Expect bugs and missing features.

**Before upgrading:** Save in the game before updating. Save states from other previews, including the immediately preceding one, may not load. They are separate from ordinary in-game saves. With the emulator stopped, keep your old player or core, back up your entire profile (and RetroArch save and state folders if you use that frontend), and try the update on a copy.

### What changed

{summary}

### Get Pinch64

| To play on | Download |
| --- | --- |
| Windows (64-bit) | {get(f"Pinch64-{v}-Windows-x64.zip")} |
| Linux (64-bit) | {get(IMAGE_NAME.format(v=v))} |

- **Windows:** extract the whole ZIP into a new folder and double-click `pinch64.exe`.
- **Linux AppImage:** allow it to run as a program in its file properties and double-click it, or run `chmod +x Pinch64-{v}-Linux-x64.AppImage`, then `./Pinch64-{v}-Linux-x64.AppImage`. AppImages normally mount through FUSE; this runtime needs host FUSE support and `fusermount3`.
- **Linux without FUSE:** download {get(f"Pinch64-{v}-Linux-x64.tar.gz")}, extract it and run `./bin/pinch64`. It contains the same player. The runtime source download is for rebuilding, not a FUSE installation package.

You need a graphics driver with Vulkan 1.1 and your own legally obtained games. Pinch64 needs no BIOS. Earlier Linux instructions and guides started with `--profile "$HOME/Pinch64 test"`: keep that option to go on with the saves in that folder. To try this version separately, use `--profile` with a new folder. The version-matched [player guide]({REPOSITORY}/blob/{commit}/tools/package/PLAYER.md) has a quick start and covers host requirements, controls, saves, display troubleshooting and known limits. Windows may [warn you]({REPOSITORY}/blob/{commit}/tools/package/PLAYER.md#if-windows-warns-you) the first time you start a new preview.

### Using RetroArch or another libretro frontend?

- Windows core: {get(f"Pinch64-RetroArch-core-{v}-Windows-x64.zip")}
- Linux core: {get(f"Pinch64-RetroArch-core-{v}-Linux-x64.zip")}

Set the frontend's video driver to Vulkan and follow the [libretro core guide]({REPOSITORY}/blob/{commit}/crates/pinch64-libretro/README.md) for setup, options and limits.

### Source and download verification

- **Application and core source:** {get(SOURCE_NAME.format(v=v))}. Includes vendored crates and the paraLLEl-RDP export; follow its `SOURCE.md` for offline builds with the required host toolchain.
- **AppImage runtime source:** {get(RUNTIME_SOURCE_NAME.format(v=v))}. Includes the runtime and five linked-library/packaging source archives, original filenames, revision markers and reconstruction instructions. These are additional sources for the AppImage runtime.
- **Checksums:** {get("SHA256SUMS")}. On Linux run `sha256sum -c --ignore-missing SHA256SUMS` beside your download, or compare `Get-FileHash FILE` in PowerShell.

<details>
<summary>Build details, core debug symbols and change list</summary>

- Built from [{c12}]({REPOSITORY}/commit/{commit}). The release checks built each player and core twice with the same host toolchain and compared the archives byte for byte. See the matching [packaging guide]({REPOSITORY}/blob/{commit}/tools/package/README.md) for reconstruction and host requirements.
- Pinch64 source uses GPL-3.0-or-later. The combined player with Slint {slint} uses GPL-3.0-only. Each binary package includes licenses, notices and an SBOM. The Windows player includes the Microsoft Visual C++ runtime DLLs.
- {get(f"Pinch64-{v}-debug-symbols.zip")} holds both cores' symbols under `linux-x64/` and `windows-x64/` for crash reports, matched by build ID or link stamp.
- Runtime source details are also listed in `licenses/AppImage-runtime/` inside the image. Runtime reconstruction obtains Alpine build packages; the offline player/core rebuild claim does not apply to that step.

{expanded}

</details>
"""


def assemble(commit, tag, out, inputs, changes):
    """Write the release and return its asset paths, SHA256SUMS last."""
    if not re.fullmatch(REVISION, commit):
        raise Failure(f"not a full commit id: {commit}")
    if not re.fullmatch(PREVIEW, tag):
        raise Failure(f"not a preview tag: {tag}")
    check_changes(changes, tag, commit)
    c12 = commit[:12]
    chosen = find_assets(c12, inputs)
    slint = check_inputs(commit, chosen)
    release_dir = Path(out) / "release"
    release_dir.mkdir(parents=True)
    paths = [release_dir / name for name in public_names(tag)]
    for built, target in zip(asset_names(c12), paths[:-2], strict=True):
        shutil.copyfile(chosen[built], target)
    appimage.bundle_sources({name: chosen[name] for name in appimage.PUBLISHED}, paths[-2], tag, commit)
    parts = [(chosen[built.format(c12=c12)], folder) for built, folder, _ in SYMBOLS]
    merge_symbols(parts, paths[-1])
    sums = release_dir / "SHA256SUMS"
    sums.write_text(sha256sums(paths), encoding="utf-8", newline="\n")
    (release_dir / "NOTES.md").write_text(notes(tag, commit, slint, changes), encoding="utf-8", newline="\n")
    return [*paths, sums]


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    commands = parser.add_subparsers(dest="command", required=True)
    planning = commands.add_parser("plan")
    planning.add_argument("--event", required=True)
    planning.add_argument("--ref", required=True)
    planning.add_argument("--commit", required=True)
    planning.add_argument("--tags", help="`git ls-remote --tags` output; default: ask GitHub")
    planning.add_argument("--cargo-toml", help="the released commit's Cargo.toml; default: this checkout's")
    planning.add_argument("--release-tools", help="the selected commit's release.py; default: this script")
    planning.add_argument("--releases", help="paginated gh api --slurp releases JSON")
    planning.add_argument("--minimum", default="")
    planning.add_argument("--rebuild", action="store_true")
    assembling = commands.add_parser("assemble")
    assembling.add_argument("--commit", required=True)
    assembling.add_argument("--tag", required=True)
    assembling.add_argument("--changes", required=True, help="JSON from the changes command")
    assembling.add_argument("--out", required=True)
    assembling.add_argument("inputs", nargs="+", help="artifact folders, Linux core first")
    changing = commands.add_parser("changes")
    changing.add_argument("--commit", required=True)
    changing.add_argument("--tag", required=True)
    inventory = commands.add_parser("inventory")
    inventory.add_argument("--tag", required=True)
    args = parser.parse_args()
    try:
        if args.command == "plan":
            if not re.fullmatch(r"[0-9a-f]{40}", args.commit):
                raise Failure(f"not a full commit id: {args.commit}")
            cargo_toml = Path(args.cargo_toml) if args.cargo_toml else ROOT / "Cargo.toml"
            version = workspace_version(cargo_toml.read_text(encoding="utf-8"))
            tags = remote_tags(Path(args.tags).read_text()) if args.tags else published_tags()
            releases = []
            if args.event != "push":
                pages = (json.loads(Path(args.releases).read_text()) if args.releases
                         else gh_pages("releases?per_page=100"))
                releases = list(published(pages, tags))
                for page in pages:
                    for item in page:
                        tags.setdefault(item["tag_name"], None)
            tag, build = plan(args.event, args.ref, args.commit, version, tags,
                              releases, args.minimum, args.rebuild)
            latest = releases[0]["source"] if releases else ""
            if not build:
                latest = tags[tag]
            selected_tools = Path(args.release_tools) if args.release_tools else Path(__file__)
            compatible = compatible_tools(selected_tools.read_text(encoding="utf-8"))
            if build and not compatible:
                if args.event != "schedule":
                    raise Failure(f"selected commit lacks release-tool contract {RELEASE_CONTRACT}; "
                                  "wait for Required on a compatible main commit")
                build = False

            print(f"tag={tag}")
            print(f"build={'true' if build else 'false'}")
            print(f"latest={latest}")
            if not build:
                print("reason=reuse" if tag in tags else "reason=release-tools")
        elif args.command == "assemble":
            changes = json.loads(Path(args.changes).read_text(encoding="utf-8"))
            for path in assemble(args.commit, args.tag, args.out, args.inputs, changes):
                print(path.relative_to(Path(args.out)).as_posix())
        else:
            if not re.fullmatch(PREVIEW, args.tag):
                raise Failure(f"not a preview tag: {args.tag}")
            if args.command == "inventory":
                print("\n".join([*public_names(args.tag), "SHA256SUMS"]))
            else:
                if not re.fullmatch(REVISION, args.commit):
                    raise Failure(f"not a full commit id: {args.commit}")
                print(json.dumps(collect_changes(args.tag, args.commit), sort_keys=True))
    except (Failure, appimage.Failure, OSError, ValueError, EOFError, tarfile.TarError, zipfile.BadZipFile,
            subprocess.SubprocessError) as error:
        print(f"release: {error}", file=sys.stderr)
        if args.command == "plan" and not isinstance(error, Failure):
            return 3
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
