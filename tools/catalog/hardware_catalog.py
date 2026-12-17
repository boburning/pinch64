# SPDX-License-Identifier: GPL-3.0-or-later
"""Check the bundled hardware tables' keys and digests against their cleared records.

crates/pinch64-host/src/cartridge.rs embeds two versioned tables keyed by the
SHA-256 of a complete normalized cartridge image: memory requirements and
controller accessory recommendations. docs/HARDWARE_RESEARCH.md holds one
cleared record per key, with the identity, evidence and rights. This script
reads both files and checks that:

- each table has one version, and its documentation section links that version
  and states the SHA-256 of the table's canonical content;
- keys are 32 bytes, strictly ordered and unique, and every accessory entry
  names four ports and recommends something for at least one of them;
- each record has one identity bullet, which names one digest, either directly
  or through a link to another record in the file, and each digest has one
  record that states its size like "4,096 bytes";
- the keys of each table and the digests of its section are the same set.

The per-port values themselves are reviewed against the record by hand; the
stated content digest makes any change to them a visible documentation edit.

It prints the catalog in a canonical form, or lists the problems and exits 1.
With --images it also normalizes local z64, v64 or n64 files and reports which
records they reproduce, by digest and record title, never by file name. It
needs no network access and prints the same result for the same inputs.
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
# Literals are matched first so that "//" or '"' inside one is not taken as
# a comment or a string.
COMMENT = re.compile(r"b?'(?:\\.|[^'\\])'|\"(?:\\.|[^\"\\])*\"|//[^\n]*|/\*.*?\*/", re.S)
FENCE = re.compile(r"^```.*?^```[^\n]*$", re.M | re.S)
CONST = re.compile(r"^(?:pub(?:\([\w:]+\))? )?const (\w+): [^=]+= (.*?);$", re.M | re.S)
DIGEST = re.compile(r"`([0-9a-f]{64})`")
CONTENT = re.compile(r"[Cc]ontent SHA-256 `([0-9a-f]{64})`")
SIZE = re.compile(r"(?<![\d,])(\d{1,3}(?:,\d{3})*) bytes")
ANCHOR = re.compile(r"\]\(#([\w-]+)\)")
SIGNATURES = {b"\x80\x37\x12\x40": 1, b"\x37\x80\x40\x12": 2, b"\x40\x12\x37\x80": 4}
# CartridgeImage accepts images from the boot area to the ROM aperture.
IMAGE_BYTES = (0x1000, 0x0FC0_0000)


def tokens(text):
    """Split a Rust constant expression without comments into tokens."""
    position, found = 0, []
    while position < len(text.rstrip()):
        match = TOKEN.match(text, position)
        if not match:
            raise ValueError(f"unrecognized Rust near {text[position:position + 20]!r}")
        found.append(match.group(1))
        position = match.end()
    return found


def parse_value(items, resolve):
    """Evaluate a literal array, tuple, repeat, constant or AutoPak variant."""

    def take():
        if not items:
            raise ValueError("expression ends early")
        return items.pop(0)

    def value():
        token = take()
        if token in "[(":
            close = "]" if token == "[" else ")"
            elements = []
            while items and items[0] != close:
                elements.append(value())
                separator = take()
                if separator == ";" and token == "[":
                    count = int(take(), 0)
                    if take() != "]":
                        raise ValueError("unrecognized repeat expression")
                    return [elements[0]] * count
                if separator == close:
                    break
                if separator != ",":
                    raise ValueError(f"unexpected {separator!r}")
            else:
                take()
            return elements if token == "[" else tuple(elements)
        if token.startswith("0x") or token.isdigit():
            return int(token, 0)
        if token.startswith("AutoPak::") and token.count("::") == 1:
            return token.split("::")[1]
        return resolve(token)

    result = value()
    if items:
        raise ValueError(f"trailing tokens {items[:3]}")
    return result


def parse_rust(text):
    """Return {table prefix: (version, [key bytes or (key bytes, ports)])}."""
    expressions = {}
    for name, expression in CONST.findall(COMMENT.sub("", text)):
        expression = expression.strip()
        if expression.startswith(("[", "&[")):
            expressions[name] = expression.removeprefix("&")
    values = {}

    def resolve(name, pending=()):
        if name in values:
            return values[name]
        if name not in expressions or name in pending:
            raise ValueError(f"unknown name {name}")
        try:
            values[name] = parse_value(
                tokens(expressions[name]), lambda other: resolve(other, (*pending, name))
            )
        except ValueError as error:
            raise ValueError(f"{name}: {error}") from None
        return values[name]

    tables = {}
    for _, prefix, _ in TABLES:
        versions = [name for name in expressions if re.fullmatch(prefix + r"_V\d+", name)]
        if len(versions) != 1:
            raise ValueError(f"{prefix} has {len(versions)} versions, expected 1")
        tables[prefix] = (int(versions[0].rsplit("_V", 1)[1]), resolve(versions[0]))
    return tables


def anchor(title):
    """Return GitHub's anchor for a Markdown heading."""
    return re.sub(r"[^\w\- ]", "", title.lower()).replace(" ", "-")


def parse_doc(text):
    """Return {section: (version, content digest, {anchor: record})}.

    Backtick fences starting in column 0 are ignored. Record titles must have distinct anchors
    within the table sections.
    """
    sections, seen = {}, {}
    tables = {heading for heading, _, _ in TABLES}
    for block in re.split(r"^## ", FENCE.sub("", text), flags=re.M)[1:]:
        heading, _, body = block.partition("\n")
        intro, *records = re.split(r"^### ", body, flags=re.M)
        intro = " ".join(intro.split())
        link = re.search(
            r"\[[^\]]*?\bv(\d+)\]\(\.\./crates/pinch64-host/src/cartridge\.rs\)", intro
        )
        content = CONTENT.search(intro)
        parsed = {}
        for record in records:
            title, _, details = record.partition("\n")
            title = title.strip()
            if heading.strip() in tables:
                if anchor(title) in seen:
                    raise ValueError(
                        f"records {seen[anchor(title)]!r} and {title!r} share an anchor"
                    )
                seen[anchor(title)] = title
            bullets = re.split(r"^- ", details, flags=re.M)[1:]
            identities = [bullet for bullet in bullets if bullet.startswith("**Identity")]
            identity = identities[0] if len(identities) == 1 else ""
            digests = set(DIGEST.findall(identity))
            size = SIZE.search(identity)
            links = ANCHOR.findall(identity)
            parsed[anchor(title)] = {
                "title": title,
                "identities": len(identities),
                "digests": digests,
                "size": int(size.group(1).replace(",", "")) if size else None,
                "link": links[0] if not digests and links else None,
            }
        sections[heading.strip()] = (
            int(link.group(1)) if link else None,
            content.group(1) if content else None,
            parsed,
        )
    return sections


def row(key, ports):
    """Return the canonical text of one table entry."""
    return key if ports is None else f"{key} {','.join(ports)}"


def content_digest(entries):
    """Return the SHA-256 of a table's canonical keys and values."""
    text = "".join(row(key, ports) + "\n" for key, ports in entries)
    return hashlib.sha256(text.encode()).hexdigest()


def build(rust, doc):
    """Return (catalog rows by table, key to records, problems)."""
    problems, rows, by_key = [], {}, {}
    everything = {}
    for heading, _, _ in TABLES:
        everything.update(doc.get(heading, (None, None, {}))[2])
    for heading, prefix, name in TABLES:
        version, entries = rust[prefix]
        doc_version, doc_content, records = doc.get(heading, (None, None, {}))
        if doc_version != version:
            problems.append(f"{name}: Rust v{version}, documentation v{doc_version}")
        keys = []
        for entry in entries:
            if prefix == "REQUIRED_MEMORY":
                key, ports = entry, None
            elif isinstance(entry, tuple) and len(entry) == 2:
                key, ports = entry
            else:
                problems.append(f"{name}: entry is not a (key, ports) pair")
                continue
            if not isinstance(key, list) or len(key) != 32 or not all(
                isinstance(byte, int) and 0 <= byte < 256 for byte in key
            ):
                problems.append(f"{name}: key is not 32 bytes")
                continue
            if ports is not None and (
                not isinstance(ports, list)
                or len(ports) != 4
                or not all(isinstance(port, str) for port in ports)
                or set(ports) == {"Empty"}
            ):
                problems.append(f"{name}: {bytes(key).hex()} does not recommend four ports")
                continue
            keys.append((bytes(key).hex(), ports))
        hexes = [key for key, _ in keys]
        if hexes != sorted(set(hexes)):
            problems.append(f"{name}: keys are not strictly ordered and unique")
        actual = content_digest(keys)
        if doc_content != actual:
            problems.append(f"{name}: content SHA-256 {actual}, documentation {doc_content}")
        documented = {}
        for record in records.values():
            if record["identities"] != 1:
                count = record["identities"]
                problems.append(f"{name}: record {record['title']!r} has {count} identity bullets")
                continue
            target = record
            if record["link"]:
                target = everything.get(record["link"], {"digests": set()})
            if len(target["digests"]) != 1:
                problems.append(f"{name}: record {record['title']!r} names no single digest")
                continue
            if target["size"] is None:
                title = record["title"]
                problems.append(f"{name}: record {title!r} states no size like '4,096 bytes'")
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
        rows[(name, version, actual)] = [
            (key, ports, documented.get(key, {}).get("title", "")) for key, ports in keys
        ]
        for key, _ in keys:
            if key in documented:
                by_key.setdefault(key, []).append(documented[key])
    return rows, by_key, problems


def canonical(rows):
    """Return the catalog as stable text."""
    lines = []
    for (name, version, digest), entries in rows.items():
        lines.append(f"{name} v{version} content {digest}")
        lines.extend(f"{row(key, ports)} {title}" for key, ports, title in entries)
    return "\n".join(lines) + "\n"


def normalized_digest(data):
    """Return the SHA-256 of a z64, v64 or n64 image in z64 order, or None."""
    unit = SIGNATURES.get(data[:4])
    if unit is None or len(data) % unit or not IMAGE_BYTES[0] <= len(data) <= IMAGE_BYTES[1]:
        return None
    if unit > 1:
        array = bytearray(data)
        for offset in range(unit):
            array[offset::unit] = data[unit - 1 - offset :: unit]
        data = bytes(array)
    return hashlib.sha256(data).hexdigest()


def reproduce(directory, by_key):
    """Return report lines and problems for the images in a directory."""
    found, unreadable = {}, 0
    for path in sorted(directory.iterdir()):
        try:
            if not path.is_file():
                continue
            if not IMAGE_BYTES[0] <= path.stat().st_size <= IMAGE_BYTES[1]:
                continue
            data = path.read_bytes()
        except OSError:
            unreadable += 1
            continue
        digest = normalized_digest(data)
        if digest in by_key:
            found[digest] = len(data)
    lines, problems = [], []
    if unreadable:
        problems.append(f"files that could not be read: {unreadable}")
    for digest in sorted(by_key):
        records = by_key[digest]
        titles = " / ".join(record["title"] for record in records)
        if digest not in found:
            lines.append(f"absent {digest} {titles}")
            continue
        sizes = {record["size"] for record in records}
        if sizes != {found[digest]}:
            problems.append(f"{titles}: {found[digest]} bytes, documented {sorted(sizes)}")
        lines.append(f"reproduced {digest} {titles}")
    return lines, problems


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("--rust", type=Path, default=RUST_FILE, help="cartridge.rs to check")
    parser.add_argument("--doc", type=Path, default=DOC_FILE, help="HARDWARE_RESEARCH.md")
    parser.add_argument("--images", type=Path, help="directory of local cartridge images")
    args = parser.parse_args(argv)

    try:
        rust = parse_rust(args.rust.read_text(encoding="utf-8"))
        doc = parse_doc(args.doc.read_text(encoding="utf-8"))
    except ValueError as error:
        print(error)
        return 1
    rows, by_key, problems = build(rust, doc)
    if not problems:
        print(canonical(rows), end="")
    if args.images and not problems:
        try:
            lines, problems = reproduce(args.images, by_key)
        except OSError:
            print("images directory not found or unreadable")
            return 1
        print("\n".join(lines))
    if problems:
        print("\n".join(problems))
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
