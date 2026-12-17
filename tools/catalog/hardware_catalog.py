# SPDX-License-Identifier: GPL-3.0-or-later
"""Check the bundled hardware tables against their cleared source records.

crates/pinch64-host/src/cartridge.rs embeds two versioned tables keyed by the
SHA-256 of a complete normalized cartridge image: memory requirements and
controller accessory recommendations. docs/HARDWARE_RESEARCH.md holds one
cleared record per key, with the identity, evidence and rights. This script
reads both files and checks that:

- each table has one version, and its documentation section links that version;
- keys are 32 bytes, strictly ordered and unique, and every accessory entry
  recommends something for at least one port;
- each record's identity bullet names one digest, either directly or through a
  link to another record in the file, and each digest has one record;
- the keys of each table and the digests of its section are the same set.

It prints the catalog in a canonical form and that text's SHA-256, or lists the
problems and exits 1. With --images it also normalizes local z64, v64 or n64
files and reports which records they reproduce, by record title only. It needs
no network access and prints the same result for the same inputs.
"""

import argparse
import hashlib
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
RUST_FILE = ROOT / "crates/pinch64-host/src/cartridge.rs"
DOC_FILE = ROOT / "docs/HARDWARE_RESEARCH.md"

# Documentation section, Rust table prefix and canonical name.
TABLES = (
    ("Expansion Pak requirements", "REQUIRED_MEMORY", "memory-requirements"),
    ("Controller accessory recommendations", "AUTO_PAKS", "controller-accessories"),
)

TOKEN = re.compile(
    r"\s*(0x[0-9a-fA-F]+|\d+|[A-Za-z_]\w*(?:::[A-Za-z_]\w*)*|[\[\]();,])"
)
CONST = re.compile(r"^(?:pub(?:\([\w:]+\))? )?const (\w+): [^=]+= (.*?);$", re.M | re.S)
DIGEST = re.compile(r"`([0-9a-f]{64})`")
SIZE = re.compile(r"(\d{1,3}(?:,\d{3})*) bytes")
ANCHOR = re.compile(r"\]\(#([\w-]+)\)")
SIGNATURES = {b"\x80\x37\x12\x40": 1, b"\x37\x80\x40\x12": 2, b"\x40\x12\x37\x80": 4}


def tokens(text):
    """Split a Rust constant expression without comments into tokens."""
    text = re.sub(r"//[^\n]*", "", text)
    position, found = 0, []
    while position < len(text.rstrip()):
        match = TOKEN.match(text, position)
        if not match:
            raise ValueError(f"unrecognized Rust near {text[position:position + 20]!r}")
        found.append(match.group(1))
        position = match.end()
    return found


def parse_value(items, constants):
    """Evaluate a literal array, tuple, repeat or constant name from a token list."""

    def value():
        token = items.pop(0)
        if token in "[(":
            close = "]" if token == "[" else ")"
            elements = []
            while items[0] != close:
                elements.append(value())
                separator = items.pop(0)
                if separator == ";" and token == "[":
                    count = int(items.pop(0), 0)
                    if items.pop(0) != "]":
                        raise ValueError("unrecognized repeat expression")
                    return [elements[0]] * count
                if separator == close:
                    break
                if separator != ",":
                    raise ValueError(f"unexpected {separator!r}")
            else:
                items.pop(0)
            return elements if token == "[" else tuple(elements)
        if token.startswith("0x") or token.isdigit():
            return int(token, 0)
        if token in constants:
            return constants[token]
        if "::" in token:
            return token.rsplit("::", 1)[1]
        raise ValueError(f"unknown name {token}")

    result = value()
    if items:
        raise ValueError(f"trailing tokens {items[:3]}")
    return result


def parse_rust(text):
    """Return {table prefix: (version, [(key bytes, ports or None)])}."""
    constants, tables = {}, {}
    for name, expression in CONST.findall(text):
        expression = expression.removeprefix("&")
        try:
            items = tokens(expression)
        except ValueError:
            continue
        if not items or items[0] != "[":
            continue
        constants[name] = parse_value(items, constants)
        for _, prefix, _ in TABLES:
            if match := re.fullmatch(prefix + r"_V(\d+)", name):
                if prefix in tables:
                    raise ValueError(f"{prefix} has more than one version")
                tables[prefix] = (int(match.group(1)), constants[name])
    missing = [prefix for _, prefix, _ in TABLES if prefix not in tables]
    if missing:
        raise ValueError(f"missing tables {', '.join(missing)}")
    return tables


def anchor(title):
    """Return GitHub's anchor for a Markdown heading."""
    return re.sub(r"[^\w\- ]", "", title.lower()).replace(" ", "-")


def parse_doc(text):
    """Return {section: (version, {anchor: record})} for the table sections."""
    sections = {}
    for block in re.split(r"^## ", text, flags=re.M)[1:]:
        heading, _, body = block.partition("\n")
        intro, *records = re.split(r"^### ", body, flags=re.M)
        link = re.search(
            r"\[[^\]]*?\bv(\d+)\]\(\.\./crates/pinch64-host/src/cartridge\.rs\)",
            " ".join(intro.split()),
        )
        parsed = {}
        for record in records:
            title, _, details = record.partition("\n")
            identity = details.strip().split("\n- ", 1)[0]
            digests = set(DIGEST.findall(identity))
            size = SIZE.search(identity)
            links = ANCHOR.findall(identity)
            parsed[anchor(title.strip())] = {
                "title": title.strip(),
                "digests": digests,
                "size": int(size.group(1).replace(",", "")) if size else None,
                "link": links[0] if not digests and links else None,
            }
        sections[heading.strip()] = (int(link.group(1)) if link else None, parsed)
    return sections


def build(rust, doc):
    """Return (catalog rows by table, key to record, problems)."""
    problems, rows, by_key = [], {}, {}
    everything = {}
    for _, records in doc.values():
        everything.update(records)
    for heading, prefix, name in TABLES:
        version, entries = rust[prefix]
        doc_version, records = doc.get(heading, (None, {}))
        if doc_version != version:
            problems.append(f"{name}: Rust v{version}, documentation v{doc_version}")
        keys = []
        for entry in entries:
            key, ports = (entry, None) if prefix == "REQUIRED_MEMORY" else entry
            if len(key) != 32 or not all(0 <= byte < 256 for byte in key):
                problems.append(f"{name}: key is not 32 bytes")
                continue
            if ports is not None and (len(ports) != 4 or set(ports) == {"Empty"}):
                problems.append(f"{name}: {bytes(key).hex()} recommends nothing")
            keys.append((bytes(key).hex(), ports))
        hexes = [key for key, _ in keys]
        if hexes != sorted(set(hexes)):
            problems.append(f"{name}: keys are not strictly ordered and unique")
        documented = {}
        for record_anchor, record in records.items():
            target = record
            if record["link"]:
                target = everything.get(record["link"], {"digests": set()})
            if len(target["digests"]) != 1:
                problems.append(f"{name}: record {record['title']!r} names no single digest")
                continue
            digest = next(iter(target["digests"]))
            if digest in documented:
                problems.append(
                    f"{name}: {digest} has records {documented[digest]['title']!r}"
                    f" and {record['title']!r}"
                )
                continue
            documented[digest] = {**record, "size": record["size"] or target["size"]}
        for digest in sorted(set(hexes) - documented.keys()):
            problems.append(f"{name}: {digest} has no record")
        for digest in sorted(documented.keys() - set(hexes)):
            problems.append(f"{name}: record {documented[digest]['title']!r} is not in the table")
        rows[(name, version)] = [
            (key, ports, documented.get(key, {}).get("title", "")) for key, ports in keys
        ]
        for key, _ in keys:
            if key in documented:
                by_key.setdefault(key, []).append(documented[key])
    return rows, by_key, problems


def canonical(rows):
    """Return the catalog as stable text."""
    lines = []
    for (name, version), entries in rows.items():
        lines.append(f"{name} v{version}")
        for key, ports, title in entries:
            choice = "" if ports is None else " " + ",".join(ports)
            lines.append(f"{key}{choice} {title}")
    return "\n".join(lines) + "\n"


def normalized_digest(data):
    """Return the SHA-256 of a z64, v64 or n64 image in z64 order, or None."""
    unit = SIGNATURES.get(data[:4])
    if unit is None or len(data) % unit:
        return None
    if unit > 1:
        array = bytearray(data)
        for offset in range(unit):
            array[offset::unit] = data[unit - 1 - offset :: unit]
        data = bytes(array)
    return hashlib.sha256(data).hexdigest()


def reproduce(directory, by_key):
    """Return report lines and problems for the images in a directory."""
    found = {}
    for path in sorted(directory.iterdir()):
        if path.is_file():
            data = path.read_bytes()
            digest = normalized_digest(data)
            if digest in by_key:
                found[digest] = len(data)
    lines, problems = [], []
    for digest in sorted(by_key):
        records = by_key[digest]
        titles = " / ".join(record["title"] for record in records)
        if digest not in found:
            lines.append(f"absent {digest} {titles}")
            continue
        sizes = {record["size"] for record in records} - {None}
        if sizes and sizes != {found[digest]}:
            problems.append(f"{titles}: {found[digest]} bytes, documented {sorted(sizes)}")
        lines.append(f"reproduced {digest} {titles}")
    return lines, problems


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("--rust", type=Path, default=RUST_FILE, help="cartridge.rs to check")
    parser.add_argument("--doc", type=Path, default=DOC_FILE, help="HARDWARE_RESEARCH.md")
    parser.add_argument("--images", type=Path, help="directory of local cartridge images")
    args = parser.parse_args(argv)

    rust = parse_rust(args.rust.read_text(encoding="utf-8"))
    doc = parse_doc(args.doc.read_text(encoding="utf-8"))
    rows, by_key, problems = build(rust, doc)
    if not problems:
        text = canonical(rows)
        print(text, end="")
        print(f"catalog sha256 {hashlib.sha256(text.encode()).hexdigest()}")
    if args.images and not problems:
        lines, problems = reproduce(args.images, by_key)
        print("\n".join(lines))
    if problems:
        print("\n".join(problems))
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
