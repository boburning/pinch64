# SPDX-License-Identifier: GPL-3.0-or-later
"""Build the public site from reviewed records and a fetched release snapshot.

No network calls or third-party Python packages are needed. Publication, including
the decision to retain the last deployment after failure, belongs to the workflow.
"""

import argparse
import hashlib
import html
import json
import os
import re
import sys
import tempfile
from datetime import date, datetime, timezone
from pathlib import Path
from urllib.parse import unquote, urlsplit


REPO = "https://github.com/boburning/pinch64"
ROOT = Path(__file__).resolve().parents[2]
PACKAGE_LABEL = "Pinch64 package:"
PRODUCER = "pinch64-public-site/v1"
GENERATED_FILES = {"index.html", "style.css", "app.js", "site.json", ".nojekyll"}
SHA = re.compile(r"[0-9a-f]{40}\Z")
HASH = re.compile(r"[0-9a-f]{64}\Z")
IDENTIFIER = re.compile(r"[A-Za-z0-9][A-Za-z0-9_.-]*\Z")


def fail(message):
    raise ValueError(message)


def text(value, where, nullable=False):
    if value is None and nullable:
        return value
    if not isinstance(value, str) or not value.strip():
        fail(f"{where} must be a nonempty string" + (" or null" if nullable else ""))
    return value


def record(value, where):
    if not isinstance(value, dict):
        fail(f"{where} must be an object")
    return value


def sequence(value, where):
    if not isinstance(value, list):
        fail(f"{where} must be an array")
    return value


def unique_keys(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            fail(f"duplicate JSON key: {key}")
        result[key] = value
    return result


def read_json(path):
    def invalid_constant(value):
        fail(f"invalid JSON constant: {value}")

    with path.open(encoding="utf-8") as stream:
        return json.load(stream, object_pairs_hook=unique_keys, parse_constant=invalid_constant)


def https_url(value, where):
    text(value, where)
    if any(char.isspace() or ord(char) < 32 for char in value) or "\\" in value:
        fail(f"{where} must be an HTTPS URL without whitespace or backslashes")
    parts = urlsplit(value)
    if parts.scheme != "https" or not parts.hostname or parts.username or parts.password:
        fail(f"{where} must be an HTTPS URL without credentials")
    return value


def release_url(value, tail, where):
    https_url(value, where)
    parts = urlsplit(value)
    decoded = unquote(parts.path)
    if (
        parts.netloc != "github.com"
        or parts.query
        or parts.fragment
        or decoded != f"/boburning/pinch64/releases/{tail}"
        or any(part in (".", "..") for part in decoded.split("/"))
        or "\\" in decoded
        or any(ord(char) < 32 for char in decoded)
    ):
        fail(f"{where} must identify this repository's release or asset")
    return value


def timestamp(value, where):
    text(value, where)
    try:
        parsed = datetime.fromisoformat(value.replace("Z", "+00:00"))
    except ValueError:
        fail(f"{where} must be an ISO timestamp with a timezone")
    if parsed.tzinfo is None:
        fail(f"{where} must include a timezone")
    return parsed.astimezone(timezone.utc)


def test_date(value, where):
    if value is None:
        return
    text(value, where)
    if re.fullmatch(r"\d{4}-\d{2}-\d{2}", value):
        date.fromisoformat(value)
    else:
        timestamp(value, where)


def validate_inventory(value):
    record(value, "compatibility inventory")
    if type(value.get("version")) is not int or value["version"] != 1:
        fail("compatibility inventory must use version 1")
    ids = set()
    comparisons = []
    revision_fields = ("revision", "region", "image", "save_board")
    observation_fields = ("origin", "host", "adapter", "cpu", "setup", "scenario", "result", "limits")
    for index, revision in enumerate(sequence(value.get("revisions"), "revisions")):
        where = f"revision {index + 1}"
        record(revision, where)
        text(revision.get("title"), f"{where}.title")
        for key in revision_fields:
            if key not in revision:
                fail(f"{where}.{key} is missing")
            text(revision[key], f"{where}.{key}", nullable=True)
        if "sha256" not in revision:
            fail(f"{where}.sha256 is missing")
        digest = revision["sha256"]
        if digest is not None and (not isinstance(digest, str) or not HASH.fullmatch(digest)):
            fail(f"{where}.sha256 must be a SHA-256 or null")
        if revision["image"] and revision["image"].startswith("https:"):
            https_url(revision["image"], f"{where}.image")
        for observation in sequence(revision.get("observations"), f"{where}.observations"):
            record(observation, f"{where} observation")
            identifier = text(observation.get("id"), f"{where} observation.id")
            if not IDENTIFIER.fullmatch(identifier) or identifier in ids:
                fail(f"invalid or duplicate observation ID: {identifier}")
            ids.add(identifier)
            for key in observation_fields:
                if key not in observation:
                    fail(f"{identifier}.{key} is missing")
                text(observation[key], f"{identifier}.{key}", nullable=True)
            for key in ("build", "level", "rdram_mib"):
                if key not in observation:
                    fail(f"{identifier}.{key} is missing")
            build = observation["build"]
            if build is not None and (not isinstance(build, str) or not SHA.fullmatch(build)):
                fail(f"{identifier}.build must be an exact commit SHA or null")
            text(observation["level"], f"{identifier}.level", nullable=True)
            text(observation.get("outcome"), f"{identifier}.outcome")
            memory = observation["rdram_mib"]
            if memory is not None and (type(memory) is not int or memory <= 0):
                fail(f"{identifier}.rdram_mib must be a positive integer or null")
            for url in sequence(observation.get("evidence"), f"{identifier}.evidence"):
                https_url(url, f"{identifier}.evidence")
            compared = observation.get("compared_with")
            if compared is not None:
                text(compared, f"{identifier}.compared_with")
                comparisons.append((identifier, compared))
            test_date(observation.get("tested_at"), f"{identifier}.tested_at")
    for identifier, compared in comparisons:
        if compared not in ids or compared == identifier:
            fail(f"{identifier}.compared_with must name a different existing observation")
    return value


def public_releases(value):
    """Return only public metadata needed for the page, never draft content."""
    releases = []
    seen = set()
    for index, release in enumerate(sequence(value, "release snapshot")):
        where = f"release {index + 1}"
        record(release, where)
        if type(release.get("draft")) is not bool:
            fail(f"{where}.draft must be a boolean")
        if release["draft"]:
            continue
        if type(release.get("prerelease")) is not bool:
            fail(f"{where}.prerelease must be a boolean")
        tag = text(release.get("tag_name"), f"{where}.tag_name")
        if tag in seen:
            fail(f"duplicate public release tag: {tag}")
        seen.add(tag)
        name = release.get("name")
        if name is not None and not isinstance(name, str):
            fail(f"{where}.name must be a string or null")
        published = text(release.get("published_at"), f"{where}.published_at")
        timestamp(published, f"{where}.published_at")
        url = release_url(release.get("html_url"), f"tag/{tag}", f"{where}.html_url")
        packages = []
        filenames = set()
        for asset in sequence(release.get("assets"), f"{where}.assets"):
            record(asset, f"{where} asset")
            label = asset.get("label")
            if label is not None and not isinstance(label, str):
                fail(f"{where} asset label must be a string or null")
            if not label or not label.startswith(PACKAGE_LABEL):
                continue
            display_name = text(label[len(PACKAGE_LABEL):].strip(), f"{where} package label")
            filename = text(asset.get("name"), f"{where} asset.name")
            if filename in filenames or "/" in filename or "\\" in filename or filename in (".", ".."):
                fail(f"invalid or duplicate package filename: {filename}")
            filenames.add(filename)
            if type(asset.get("size")) is not int or asset["size"] < 0:
                fail(f"{where} asset.size must be a nonnegative integer")
            text(asset.get("state"), f"{where} asset.state")
            download = release_url(
                asset.get("browser_download_url"), f"download/{tag}/{filename}", f"{where} asset URL"
            )
            if asset["state"] == "uploaded" and asset["size"] > 0:
                packages.append({"name": filename, "label": display_name, "url": download, "size": asset["size"]})
        releases.append({
            "tag": tag, "name": name or tag, "prerelease": release["prerelease"],
            "published_at": published, "url": url, "packages": packages,
        })
    return sorted(releases, key=lambda item: (timestamp(item["published_at"], "published_at"), item["tag"]), reverse=True)


def escape(value):
    return html.escape(str(value), quote=True)


def display(value):
    return "Not recorded" if value is None else escape(value)


def link(url, label, css=""):
    attribute = f' class="{escape(css)}"' if css else ""
    return f'<a href="{escape(url)}"{attribute}>{escape(label)}</a>'


def field(label, content):
    return f"<div><dt>{escape(label)}</dt><dd>{content}</dd></div>"


def render_observation(observation):
    identifier = observation["id"]
    level = observation["level"] or "No level established"
    reached = f"Level reached · {level}" if observation["level"] else level
    outcome = observation["outcome"]
    build = observation["build"]
    build_html = link(f"{REPO}/commit/{build}", build) if build else "Not recorded"
    fields = [field("Tested build", build_html)]
    for key, label in (("host", "Host"), ("adapter", "Interface"), ("cpu", "CPU"),
                       ("rdram_mib", "RDRAM (MiB)"), ("setup", "Setup"), ("origin", "Origin")):
        fields.append(field(label, display(observation[key])))
    observed = observation.get("tested_at")
    fields.append(field("Test date", f'<time datetime="{escape(observed)}">{escape(observed)}</time>' if observed else "Not recorded"))
    evidence = "".join(f"<li>{link(url, f'Evidence {index + 1}')}</li>" for index, url in enumerate(observation["evidence"]))
    evidence_html = f'<ul class="evidence">{evidence}</ul>' if evidence else '<p class="evidence">No public evidence linked.</p>'
    comparison = ""
    if observation.get("compared_with"):
        other = observation["compared_with"]
        comparison = f'<p class="compared-with">Compared with {link(f"#observation-{other}", other)}.</p>'
    return (
        f'<details class="observation" id="observation-{escape(identifier)}" '
        f'data-level="{escape(level)}" data-outcome="{escape(outcome)}">'
        '<summary><span class="observation-heading">'
        f'<span class="observation-title">{display(observation["scenario"])}</span>'
        f'<span class="observation-id">{escape(identifier)}</span></span>'
        f'<span class="observation-status"><span class="level">{escape(reached)}</span>'
        f'<span class="outcome" data-outcome="{escape(outcome)}">Scenario {escape(outcome)}</span></span></summary>'
        '<div class="observation-body">'
        f'<p class="record-result"><strong>Observed result.</strong> {display(observation["result"])}</p>'
        f'<p class="record-limits"><strong>Limits.</strong> {display(observation["limits"])}</p>'
        f'<dl class="record-fields">{"".join(fields)}</dl>{comparison}{evidence_html}'
        f'<p class="observation-permalink">{link(f"#observation-{identifier}", "Link to this observation")}</p>'
        '</div></details>'
    )


def render_compatibility(inventory):
    revisions = inventory["revisions"]
    count = sum(len(revision["observations"]) for revision in revisions)
    output = [f'<p class="inventory-summary">{len(revisions)} revision entries · {count} recorded observations.</p>']
    passed = {item["level"] for revision in revisions for item in revision["observations"]
              if item["outcome"] == "passed"}
    for level in ("Verified through completion", "Playable", "Gameplay demonstrated", "Title/menu", "Boots"):
        if level in passed:
            output.append(f'<p>Highest level on a passed scenario across all revisions · <strong>{level}</strong></p>')
            break
    if not revisions:
        output.append('<p class="compatibility-empty">No compatibility observations have been published yet.</p>')
    for index, revision in enumerate(revisions):
        observations = revision["observations"]
        levels = sorted({item["level"] or "No level established" for item in observations})
        outcomes = sorted({item["outcome"] for item in observations})
        search = " ".join(str(revision[key] or "") for key in ("title", "revision", "region", "sha256")).lower()
        source = revision["image"]
        source_html = link(source, "Public source") if source and source.startswith("https:") else display(source)
        meta = [field("Image source", source_html), field("SHA-256", f'<code>{display(revision["sha256"])}</code>'), field("Save hardware", display(revision["save_board"]))]
        output.append(
            f'<article class="game" aria-labelledby="game-{index + 1}-title" '
            f'data-search="{escape(search)}" data-levels="{escape(json.dumps(levels, ensure_ascii=False))}" '
            f'data-outcomes="{escape(json.dumps(outcomes, ensure_ascii=False))}">'
            f'<h3 class="game-heading" id="game-{index + 1}-title">{escape(revision["title"])}</h3>'
            f'<p class="game-meta">Revision {display(revision["revision"])} · {display(revision["region"])} · '
            f'{len(observations)} recorded observations</p><dl class="record-fields game-identity">{"".join(meta)}</dl>'
            f'<div class="observations">{"".join(render_observation(item) for item in observations)}</div></article>'
        )
    return "\n".join(output)


def render_downloads(releases):
    if not releases:
        return (
            '<div class="download-empty"><h3>Build from source</h3>'
            '<p>No public releases have been published. The current build instructions describe the development player and its requirements.</p>'
            f'{link(f"{REPO}/blob/main/frontend/qt/README.md", "Build the desktop player", "button")}'
            f' {link(f"{REPO}/releases", "View releases")}</div>'
        )
    output = []
    for preview, title in ((False, "Stable"), (True, "Preview")):
        channel = [release for release in releases if release["prerelease"] == preview]
        output.append(f'<article class="download-channel"><h3>{title}</h3>')
        if not channel:
            output.append(f'<p>No {title.lower()} releases have been published.</p></article>')
            continue
        latest = channel[0]
        selected = next((release for release in channel if release["packages"]), latest)
        output.append(f'<p class="release-title">{link(selected["url"], selected["name"])}</p>')
        published = timestamp(selected["published_at"], "published_at").strftime("%Y-%m-%d")
        output.append(f'<p class="release-meta">{escape(selected["tag"])} · Published <time datetime="{escape(selected["published_at"])}">{published}</time></p>')
        if selected["packages"]:
            output.append('<ul class="download-assets">')
            for package in selected["packages"]:
                size = f'{package["size"] / (1024 * 1024):.1f} MiB' if package["size"] >= 1024 * 1024 else f'{package["size"]:,} bytes'
                output.append(f'<li>{link(package["url"], package["label"], "button")}<span class="asset-meta"><code>{escape(package["name"])}</code> · {size}</span></li>')
            output.append('</ul><p>Read the release notes for tested platforms, setup and limitations.</p>')
        else:
            output.append(
                '<p>No application downloads are listed for this channel yet. See the release notes or '
                f'{link(f"{REPO}/blob/main/frontend/qt/README.md", "build from source")}.</p>'
            )
        if selected is not latest:
            output.append(f'<p class="release-followup">Newer release {link(latest["url"], latest["tag"])} has no listed application packages. These downloads belong to {escape(selected["tag"])}.</p>')
        output.append('</article>')
    return "\n".join(output)


def render_refresh(source_revision, generated_at):
    label = timestamp(generated_at, "generated_at").strftime("%Y-%m-%d %H:%M UTC")
    return (
        f'<p>Page generated <time datetime="{escape(generated_at)}">{label}</time> from '
        f'{link(f"{REPO}/commit/{source_revision}", source_revision[:12])}.</p>'
        '<p>Tested builds remain attached to individual observations. A page refresh does not retest a game. '
        '<a href="site.json">Publication details</a></p>'
    )


def write_output(output, files, root):
    output = output.absolute()
    resolved = output.resolve()
    root = root.resolve()
    if output.is_symlink() or resolved == root or root.is_relative_to(resolved):
        fail("output must not replace the repository or an ancestor")
    if resolved.is_relative_to(root) and (not resolved.is_relative_to(root / "target") or resolved == root / "target"):
        fail("outputs inside the checkout must be below target/")
    if output.exists():
        if not output.is_dir():
            fail("output must be a directory")
        entries = list(output.iterdir())
        if entries:
            if any(path.name not in GENERATED_FILES or path.is_symlink() or not path.is_file() for path in entries):
                fail("output contains files not owned by the public-site generator")
            marker = output / "site.json"
            if not marker.is_file() or record(read_json(marker), "output marker").get("producer") != PRODUCER:
                fail("existing output is not a generated Pinch64 site")
    output.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix=".pinch64-site-", dir=output.parent) as temporary:
        stage = Path(temporary)
        ready = stage / "new"
        ready.mkdir()
        for name, content in files.items():
            (ready / name).write_bytes(content)
        previous = stage / "previous"
        if output.exists():
            os.replace(output, previous)
        try:
            os.replace(ready, output)
        except OSError:
            if previous.exists():
                os.replace(previous, output)
            raise


def build_site(root, releases_path, source_revision, output, generated_at=None):
    if not isinstance(source_revision, str) or not SHA.fullmatch(source_revision):
        fail("source revision must be an exact 40-character lowercase commit SHA")
    generated_at = generated_at or datetime.now(timezone.utc).isoformat(timespec="seconds").replace("+00:00", "Z")
    timestamp(generated_at, "generated_at")
    inventory = validate_inventory(read_json(root / "docs" / "compatibility.json"))
    releases = public_releases(read_json(releases_path))
    template = (root / "site" / "index.html").read_text(encoding="utf-8")
    replacements = {
        "@@DOWNLOADS@@": render_downloads(releases),
        "@@COMPATIBILITY@@": render_compatibility(inventory),
        "@@REFRESH@@": render_refresh(source_revision, generated_at),
        "@@SOURCE_REVISION@@": source_revision,
    }
    for token in replacements:
        if token not in template:
            fail(f"site template is missing {token}")
    unknown = set(re.findall(r"@@[A-Z_]+@@", template)) - replacements.keys()
    if unknown:
        fail(f"unknown site template tokens: {', '.join(sorted(unknown))}")
    # Substitute in one pass so input containing token-like text stays literal.
    rendered = re.sub(r"@@[A-Z_]+@@", lambda match: replacements[match.group()], template)
    encoded = lambda value: (json.dumps(value, ensure_ascii=False, sort_keys=True, indent=2) + "\n").encode("utf-8")
    metadata = {
        "producer": PRODUCER,
        "generated_at": generated_at,
        "source_revision": source_revision,
        "compatibility_source": f"{REPO}/blob/{source_revision}/docs/compatibility.json",
        "compatibility_sha256": hashlib.sha256(encoded(inventory)).hexdigest(),
        "release_snapshot_sha256": hashlib.sha256(encoded(releases)).hexdigest(),
        "release_tags": [release["tag"] for release in releases],
        "revision_entries": len(inventory["revisions"]),
        "observations": sum(len(revision["observations"]) for revision in inventory["revisions"]),
        "evidence_scope": "Publication time is not a test date. Each observation identifies its own tested build and scenario.",
    }
    files = {
        "index.html": rendered.encode("utf-8"),
        "style.css": (root / "site" / "style.css").read_bytes(),
        "app.js": (root / "site" / "app.js").read_bytes(),
        "site.json": encoded(metadata),
        ".nojekyll": b"",
    }
    write_output(output, files, root)
    return metadata


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--releases", type=Path, required=True, help="fetched JSON array from the repository's releases API")
    parser.add_argument("--source-revision", required=True, help="exact commit containing the reviewed site sources")
    parser.add_argument("--output", type=Path, required=True, help="generated directory; use target/public-site inside the checkout")
    parser.add_argument("--generated-at", help="explicit ISO timestamp with timezone for a reproducible build")
    args = parser.parse_args()
    try:
        metadata = build_site(ROOT, args.releases, args.source_revision, args.output, args.generated_at)
    except (OSError, ValueError) as error:
        print(f"Could not build public site: {error}", file=sys.stderr)
        return 1
    print(f'Built public site: {metadata["revision_entries"]} revision entries, {metadata["observations"]} observations.')
    return 0


if __name__ == "__main__":
    sys.exit(main())
