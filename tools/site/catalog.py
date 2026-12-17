# SPDX-License-Identifier: GPL-3.0-or-later
"""Read the pinned No-Intro export offline, or preview a replacement before review."""

import argparse
import csv
import hashlib
import io
import json
import re
import runpy
import xml.etree.ElementTree as ET
from collections import Counter, defaultdict, namedtuple
from pathlib import Path


SYSTEM = "Nintendo - Nintendo 64 (BigEndian)"
LINKED = "Recorded observations"
ABSENT = "No recorded test for this edition"
PENDING = "Match pending"
DIAGNOSTIC = "Known bad dump"
Report = namedtuple("Report", "totals aliases csv index entries")


def parse_dat(data):
    try:
        doc = ET.fromstring(data)
    except ET.ParseError as error:
        raise ValueError(f"Invalid DAT XML: {error}") from error
    version = doc.findtext("header/version", "")
    if (doc.tag != "datafile" or doc.findtext("header/id") != "24"
            or doc.findtext("header/name") != SYSTEM or not re.fullmatch(r"[0-9]{8}-[0-9]{6}", version)):
        raise ValueError("Expected a versioned No-Intro Nintendo 64 BigEndian DAT (system 24)")
    rows = {}
    content = {}
    diagnostic_by_sha1 = {}
    for game in doc.findall("game"):
        number = game.get("id", "")
        parent = game.get("cloneofid", "")
        if not re.fullmatch(r"[0-9]+", number) or number in rows or (parent and not parent.isdecimal()):
            raise ValueError(f"Invalid or duplicate archive ID {number!r}")
        files = game.findall("rom")
        if len(files) != 1:
            raise ValueError(f"Expected one file in archive {number}")
        rom = files[0]
        row = dict(id=number, name=game.get("name", ""), parent=parent, filename=rom.get("name", ""),
                   size=rom.get("size", ""), serial=rom.get("serial", ""), status=rom.get("status", ""),
                   categories="; ".join(item.text or "" for item in game.findall("category")))
        if not row["name"].strip() or not row["filename"].strip() or not re.fullmatch(r"[1-9][0-9]*", row["size"]):
            raise ValueError(f"Missing name, filename or size in archive {number}")
        if row["status"] not in ("", "verified", "baddump"):
            raise ValueError(f"Review unknown dump status in archive {number}")
        for field, length in (("crc", 8), ("md5", 32), ("sha1", 40), ("sha256", 64)):
            digest = rom.get(field, "").lower()
            optional = field == "sha256" and field not in rom.attrib
            if not optional and (len(digest) != length or not re.fullmatch("[0-9a-f]+", digest)):
                raise ValueError(f"Invalid {field} in archive {number}")
            row[field] = digest
        # Surveys exclude known bad bytes by SHA-1 even if an alias lacks SHA-256.
        diagnostic = row["status"] == "baddump"
        if diagnostic_by_sha1.setdefault(row["sha1"], diagnostic) != diagnostic:
            raise ValueError(f"Conflicting bad dump status for the same SHA-1 in archive {number}")
        if row["sha256"]:
            signature = (row["size"], row["crc"], row["md5"], row["sha1"])
            if content.setdefault(row["sha256"], signature) != signature:
                raise ValueError(f"Conflicting checksums for the same SHA-256 in archive {number}")
        rows[number] = row
    if not rows or len(doc) != len(rows) + 1:
        raise ValueError("Empty or unsupported DAT structure")
    return version, sorted(rows.values(), key=lambda row: (row["name"], row["id"]))


def load_catalog(root):
    folder = root / "site/catalog"
    manifest = json.loads((folder / "manifest.json").read_text(encoding="utf-8"))
    data = (folder / "n64-big-endian.dat").read_bytes()
    if not isinstance(manifest, dict) or hashlib.sha256(data).hexdigest() != manifest.get("sha256"):
        raise ValueError("DAT checksum disagrees with site/catalog/manifest.json")
    version, rows = parse_dat(data)
    if (manifest.get("version") != version or manifest.get("system_id") != "24"
            or manifest.get("name") != SYSTEM or manifest.get("file") != "n64-big-endian.dat"):
        raise ValueError("DAT identity disagrees with site/catalog/manifest.json")
    return manifest, rows


# (system, exact DAT SHA-256, archive) -> (normalized SHA-256, existing observation).
# Verification: https://github.com/boburning/pinch64/issues/39#issuecomment-7819909722
REVIEWED = {
    ("24", "6b5a122af8f0d5f3b1124e0d40dbf35d54c0540c8e345a20ea3d638e07695b81", "0351"):
        ("b7a2db013ff1e0628fec4dd87399eb01ede4a3f185be2e7653ff2e072bf42f6c", "survey-b7a2db013ff1-aee3efa-8mib"),
}


def reviewed_rows(manifest, rows, revisions):
    """Resolve publication identities without changing the DAT used by private identification."""
    result = []
    for row in rows:
        match = REVIEWED.get((manifest["system_id"], manifest["sha256"], row["id"]))
        if match:
            digest, observation = match
            targets = [r["sha256"] for r in revisions
                       if any(o["id"] == observation for o in r["observations"])]
            if not targets:
                # A partial inventory cannot establish the reviewed association.
                result.append(row)
                continue
            if (row["sha256"] or row["status"] == "baddump" or targets != [digest]
                    or any(other is not row and (other["sha1"] == row["sha1"] or other["sha256"] == digest)
                           for other in rows)):
                raise ValueError(f'Conflicting reviewed identity for archive {row["id"]}')
            row = dict(row, sha256=digest, reviewed=digest)
        result.append(row)
    return result


def retail_groups(root, rows, dat_sha256):
    return runpy.run_path(str(Path(__file__).with_name("retail.py")))["group_releases"](root, rows, dat_sha256)


def report(rows, revisions, record_id, families=None):
    """Resolve each release once for preview, CSV, exact search and browsing."""
    families = families or {}
    indexed = {r["sha256"]: r for r in revisions if r["sha256"] and r["observations"]}
    index, owners, entries = {}, {}, []
    aliases = defaultdict(list)
    states = Counter()
    ids = {row["id"] for row in rows}
    missing = []
    output = io.StringIO(newline="")
    writer = csv.writer(output, lineterminator="\n")
    writer.writerow(["no_intro_name", "evidence", "observations", "record", "archive_id", "parent_id",
                     "categories", "filename", "size", "serial", "dump_status", "crc", "md5", "sha1", "sha256",
                     "reviewed_sha256", "retail_family_id"])
    for row in rows:
        digest = row["sha256"]
        revision = indexed.get(digest)
        family = families.get(row["id"], "")
        if row["status"] == "baddump":
            if revision or family:
                raise ValueError(f'Archive {row["id"]} is a known bad dump. Review conflicting evidence or grouping.')
            state, target = DIAGNOSTIC, "bad-dump"
        elif revision:
            aliases[digest].append(row["name"])
            state, target = LINKED, "game-" + record_id(revision)
        elif digest:
            state, target = ABSENT, "unrecorded"
        else:
            state, target = PENDING, "pending"
        # Filenames can carry additional tags. Never guess by stripping a suffix.
        for name in (row["name"], row["filename"]):
            key = name.lower().replace("’", "'")
            if owners.setdefault(key, row["id"]) != row["id"]:
                raise ValueError(f"Ambiguous No-Intro name or filename {name!r}")
            index[key] = target
        anchor = target if revision else ""
        entries.append(dict(row, anchor=anchor, state=state, family=family,
                            result="linked" if revision else target))
        states[state] += 1
        if row["parent"] and row["parent"] not in ids:
            missing.append(f'{row["id"]} -> {row["parent"]}')
        # Refuse formula-like fields rather than changing the spelling of a release.
        if any(value.lstrip().startswith(("=", "+", "-", "@")) for value in row.values()):
            raise ValueError(f'Unsafe CSV field in archive {row["id"]}')
        writer.writerow([row["name"], state, len(revision["observations"]) if revision else "",
                         f"https://boburning.github.io/pinch64/#{anchor}" if anchor else "",
                         row["id"], row["parent"], row["categories"],
                         row["filename"], row["size"], row["serial"], row["status"], row["crc"], row["md5"],
                         row["sha1"], "" if "reviewed" in row else digest, row.get("reviewed", ""), family])
    retail = [item for item in entries if item["family"]]
    recorded = [item for item in retail if item["anchor"]]
    totals = dict(archives=len(rows), linked_archives=states[LINKED], no_record=states[ABSENT],
                  pending=states[PENDING], known_bad=states[DIAGNOSTIC],
                  verified=sum(row["status"] == "verified" for row in rows),
                  retail_editions=len(retail), recorded_retail_editions=len(recorded),
                  retail_titles=len({item["family"] for item in retail}),
                  recorded_retail_titles=len({item["family"] for item in recorded}),
                  linked_revisions=len(aliases), unlinked_revisions=len(revisions) - len(aliases),
                  linked_observations=sum(len(indexed[key]["observations"]) for key in aliases),
                  missing_parents=missing)
    return Report(totals, aliases, output.getvalue().encode("utf-8-sig"), index, entries)


def changes(before, after, inventory):
    old = {row["id"]: row for row in before}
    new = {row["id"]: row for row in after}
    for key in sorted(old.keys() | new.keys()):
        a, b = old.get(key, {}), new.get(key, {})
        if a == b:
            continue
        fields = ", ".join(field for field in a if a[field] != b.get(field))
        action = "added" if not a else "removed" if not b else fields
        prior, now = (inventory.get(row.get("sha256"), "none") for row in (a, b))
        yield f'{key} [{action}] {a.get("name", "")} -> {b.get("name", "")} | linked revision {prior} -> {now}'


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("candidate", type=Path, nargs="?", help="unpacked replacement BigEndian DAT")
    parser.add_argument("--unlinked", action="store_true", help="list public revisions without a confirmed match")
    args = parser.parse_args()
    root = Path(__file__).resolve().parents[2]
    try:
        manifest, rows = load_catalog(root)
        inventory = json.loads((root / "docs/compatibility.json").read_text(encoding="utf-8"))
        revisions = inventory["revisions"]
        rows = reviewed_rows(manifest, rows, revisions)
        candidate = rows
        if args.candidate:
            data = args.candidate.read_bytes()
            version, candidate = parse_dat(data)
            print(f'{manifest["version"]} -> {version} ({len(rows)} -> {len(candidate)} archives)')
            fingerprint = hashlib.sha256(data).hexdigest()
            print("Candidate SHA-256", fingerprint)
            if fingerprint == manifest["sha256"]:
                candidate = rows
            indexed = {r["sha256"]: r["sha256"] for r in revisions if r["sha256"] and r["observations"]}
            for line in changes(rows, candidate, indexed):
                print(line)
        groups = retail_groups(root, rows, manifest["sha256"]) if candidate is rows else {}
        if candidate is not rows:
            print("Changed DAT. Review retail groups and associations before publishing.")
        result = report(candidate, revisions, lambda r: r["sha256"], groups)
        print(json.dumps(result.totals, sort_keys=True))
        if args.unlinked:
            for revision in revisions:
                if revision["sha256"] not in result.aliases:
                    print(revision["sha256"] or "unknown", revision["title"], revision["region"], revision["revision"])
    except (ValueError, OSError) as error:
        parser.error(str(error))


if __name__ == "__main__":
    main()
