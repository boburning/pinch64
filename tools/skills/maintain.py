#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Check instruction-only skills and generated Claude mirrors; --write refreshes them.

No installs, network, hooks or model calls. The deliberately small frontmatter
profile uses a plain name and a JSON-quoted description (a valid YAML subset).
"""
import argparse
import hashlib
import json
from pathlib import Path
import re
import sys

ROOT = Path(__file__).resolve().parents[2]
NAME = re.compile(r"[a-z0-9]+(?:-[a-z0-9]+)*")
FILES = {"SKILL.md", "LICENSE.txt"}


def inventory(root, relative, required=False):
    folder = root / relative
    for ancestor in (folder.parent, folder):
        if ancestor.is_symlink():
            raise ValueError(f"symlink is not supported: {ancestor.relative_to(root)}")
        if ancestor.exists() and not ancestor.is_dir():
            raise ValueError(f"expected directory: {ancestor.relative_to(root)}")
    found = {}
    if folder.exists():
        for path in sorted(folder.rglob("*")):
            rel = path.relative_to(folder)
            if path.is_symlink():
                raise ValueError(f"symlink is not supported: {path.relative_to(root)}")
            if len(rel.parts) == 1 and path.is_dir():
                if not NAME.fullmatch(rel.name) or len(rel.name) > 64:
                    raise ValueError(f"invalid skill directory: {rel}")
            elif len(rel.parts) == 2 and rel.name in FILES and path.is_file():
                found[rel] = path.read_bytes()
            else:
                raise ValueError(f"unexpected skill component: {path.relative_to(root)}")
        if required:
            for child in folder.iterdir():
                if Path(child.name, "SKILL.md") not in found:
                    raise ValueError(f"missing SKILL.md: {child.name}")
    if required and not found:
        raise ValueError("no canonical skills found")
    return found


def heading_ids(path):
    """Plain Markdown ATX headings used by local skill links, outside fences."""
    seen = set()
    fence = None
    for line in path.read_text(encoding="utf-8").splitlines():
        if fence:
            if re.fullmatch(r" {0,3}" + fence + r"[ \t]*", line):
                fence = None
            continue
        marker = re.match(r" {0,3}(`{3,}|~{3,})", line)
        if marker:
            token = marker[1]
            fence = token[0] + "{" + str(len(token)) + ",}"
            continue
        heading = re.match(r" {0,3}#{1,6}[ \t]+(.+)", line)
        if heading:
            title = re.sub(r"\s+#+$", "", heading[1].strip())
            base = re.sub(r"[^\w -]", "", title.lower()).replace(" ", "-")
            slug = base
            suffix = 0
            while slug in seen:
                suffix += 1
                slug = f"{base}-{suffix}"
            seen.add(slug)
    return seen


def validate(root, files):
    headings = {}
    names = set()
    for relative, data in files.items():
        if relative.name != "SKILL.md":
            continue
        name = relative.parent.name
        lines = data.decode("utf-8").splitlines()
        if (len(lines) < 6 or lines[0] != "---" or lines[1] != f"name: {name}"
                or not lines[2].startswith("description: ") or lines[3] != "---"):
            raise ValueError(f"{name}: expected only name and quoted description frontmatter")
        description = json.loads(lines[2][len("description: "):])
        if (not isinstance(description, str) or not description.strip()
                or len(description) > 1024 or "\n" in description or "\r" in description):
            raise ValueError(f"{name}: invalid description")
        body = "\n".join(lines[4:])
        if not body.strip() or "[TODO" in body:
            raise ValueError(f"{name}: empty or unfinished body")
        if "!`" in body:
            raise ValueError(f"{name}: dynamic shell injection is outside the instruction-only profile")
        for link in re.findall(r"\]\(([^\s)]+)\)", body):
            if link.startswith(("https://", "http://")):
                continue
            path, _, anchor = link.partition("#")
            source = root / ".agents/skills" / relative
            target = (source.parent / path if path else source).resolve()
            if not target.is_relative_to(root) or not target.is_file():
                raise ValueError(f"{name}: missing or external local reference: {link}")
            if anchor and target.suffix.lower() == ".md":
                if target not in headings:
                    headings[target] = heading_ids(target)
                if anchor not in headings[target]:
                    raise ValueError(f"{name}: missing local heading: {link}")
        names.add(name)
    record = json.loads((root / "tools/skills/provenance.json").read_text())
    if (not isinstance(record, dict) or record.get("version") != 1
            or not isinstance(record.get("adaptations"), list)):
        raise ValueError("invalid provenance record")
    licensed = set()
    for entry in record["adaptations"]:
        name = entry["skill"]
        if name not in names or name in licensed:
            raise ValueError(f"unknown or duplicate adaptation: {name}")
        if not re.fullmatch(r"[0-9a-f]{40}", entry["revision"]):
            raise ValueError(f"{name}: unpinned upstream revision")
        if not re.fullmatch(r"[0-9a-f]{64}", entry["source_sha256"]):
            raise ValueError(f"{name}: missing upstream fingerprint")
        license_data = files.get(Path(name, "LICENSE.txt"), b"")
        if not license_data or hashlib.sha256(license_data).hexdigest() != entry["license_sha256"]:
            raise ValueError(f"{name}: missing or changed upstream license")
        licensed.add(name)
    if {p.parent.name for p in files if p.name == "LICENSE.txt"} != licensed:
        raise ValueError("every bundled license needs an adaptation provenance record")
    return names


def maintain(root, write=False):
    root = root.resolve()
    canonical = inventory(root, ".agents/skills", required=True)
    names = validate(root, canonical)
    mirror = inventory(root, ".claude/skills")
    extra = set(mirror) - set(canonical)
    if extra:
        raise ValueError("unexpected mirror files; inspect/remove explicitly: " + ", ".join(map(str, sorted(extra))))
    drift = [p for p, data in canonical.items() if mirror.get(p) != data]
    if write:
        for relative in drift:
            destination = root / ".claude/skills" / relative
            destination.parent.mkdir(parents=True, exist_ok=True)
            destination.write_bytes(canonical[relative])
    elif drift:
        raise ValueError("mirror drift; run with --write: " + ", ".join(map(str, drift)))
    return len(names), len(drift)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--write", action="store_true", help="refresh known generated files; never delete extras")
    parser.add_argument("--root", type=Path, default=ROOT, help="checkout to check (default: this checkout)")
    args = parser.parse_args()
    try:
        count, drift = maintain(args.root, args.write)
    except (OSError, ValueError, KeyError, TypeError) as error:
        print(f"skills: {error}", file=sys.stderr)
        return 1
    print(f"skills: {count} valid; " + (f"{drift} mirrored files refreshed" if args.write else "mirrors match"))
    return 0


if __name__ == "__main__":
    sys.exit(main())
