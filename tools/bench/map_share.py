#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Score a code map against what one `cartridge run --retire-record` retired.

Read three files: the retire record, a map in N64Recomp's symbol-file
format and the image that the map's `rom` offsets refer to. Print the
share of the record's retired instructions that lie inside mapped
functions, and where the rest went.

The format is the one `Context::from_symbol_file` reads in N64Recomp's
`src/config.cpp` at commit 598ce208: `[[section]]` tables with `name`,
`rom`, `vram`, `size`, a `functions` array of `name`, `vram`, `size`, and
an optional `relocs` array of `type`, `vram`, `target_vram`.

Three rules are interpretations of gate A1 that its owner has yet to accept:

- Content. An instruction (PC, word) lies inside a function only if the
  function's range holds the PC and the image holds that word at
  `rom + (PC - section vram)`. Bits that a relocation of that section
  rewrites at the PC are not compared.
- Idle. Instructions that the machine passed while idle are in neither
  part of the share. The record's count of them is printed apart.
- Call target. A function counts for nothing when a recorded call target
  lies after its first instruction, inside its range, with its section's
  bytes there by the content rule.

Reports of a private game, its map and its image are private. The output
holds counts only, unless `--ranges` asks for guest addresses.

Exit status: 0 pass, 1 the share is below the threshold, 2 usage or an
input that cannot be scored.
"""
from fractions import Fraction
import hashlib
import json
from pathlib import Path
import re
import runpy
import sys
import tomllib

routes = runpy.run_path(str(Path(__file__).with_name("route_compare.py")))
Refusal, unsigned = routes["Refusal"], routes["unsigned"]
U32, U64 = routes["U32"], routes["U64"]
FORMAT = "pinch64-map-share"
VERSION = 1
# The types `from_symbol_file` accepts, and the instruction bits each one
# rewrites: the 16-bit immediate, the 26-bit jump target or the whole word.
RELOCATIONS = {"R_MIPS_HI16": 0xFFFF, "R_MIPS_LO16": 0xFFFF,
               "R_MIPS_26": 0x03FF_FFFF, "R_MIPS_32": 0xFFFF_FFFF}
# The first word of a cartridge image in the two orders that are not z64.
SWAPPED = (bytes.fromhex("37804012"), bytes.fromhex("40123780"))
THRESHOLD = re.compile(r"(0|[1-9][0-9]{0,2})(\.[0-9]{1,6})?")
COUNT = re.compile("[1-9][0-9]{0,3}")
PLACES = 4


def pairs(rows, width, what):
    """Rows of `width` integers whose first two are a PC and a word, ascending."""
    if not isinstance(rows, list):
        raise Refusal(f"{what} is not a list")
    previous = None
    for row in rows:
        if not isinstance(row, list) or len(row) != width:
            raise Refusal(f"an entry of {what} is malformed")
        pc, word = unsigned(row[0], U32, "a PC"), unsigned(row[1], U32, "an instruction word")
        if pc % 4:
            raise Refusal("a PC is not word aligned")
        if previous is not None and (pc, word) <= previous:
            raise Refusal(f"{what} is not in ascending order without repeats")
        previous = (pc, word)
    return rows


def record_of(value):
    """Check a retire record and return its parts."""
    if (not isinstance(value, dict) or value.get("format") != "pinch64-retire-record"
            or type(value.get("version")) is not int or value["version"] != 1):
        raise Refusal("not a version 1 retire record")
    if not routes["matches"](routes["SHA256"], value.get("cartridge_sha256")):
        raise Refusal("no cartridge SHA-256")
    first = unsigned(value.get("from_request"), U32, "the first counted request")
    requests = unsigned(value.get("requests"), U32, "the request count")
    retired = unsigned(value.get("retired"), U64, "the retired count")
    idle = value.get("idle_skipped")
    if idle is not None:
        unsigned(idle, U64, "the idle count")
    instructions = pairs(value.get("instructions"), 3, "instructions")
    total = 0
    for row in instructions:
        if unsigned(row[2], U64, "a count") == 0:
            raise Refusal("an instruction is listed with no retirement")
        total += row[2]
    if total != retired:
        raise Refusal("the counts do not add up to the retired count")
    if retired == 0:
        raise Refusal("the record counts no retired instruction")
    targets = pairs(value.get("call_targets"), 2, "call targets")
    known = {(pc, word) for pc, word, _ in instructions}
    if any((pc, word) not in known for pc, word in targets):
        raise Refusal("a call target is not among the retired instructions")
    return {"cartridge": value["cartridge_sha256"], "from_request": first, "requests": requests,
            "retired": retired, "idle_skipped": idle, "instructions": instructions,
            "targets": {(pc, word) for pc, word in targets}}


def field(table, name, kind, what):
    value = table.get(name)
    if kind is str:
        if not isinstance(value, str):
            raise Refusal(f"{what} has no {name}")
        return value
    if type(value) is not int or not 0 <= value <= U32:
        raise Refusal(f"{what} has no {name} of 32 bits")
    return value


def tables(table, name, what, required):
    rows = table.get(name)
    if rows is None and not required:
        return []
    if not isinstance(rows, list) or any(not isinstance(row, dict) for row in rows):
        raise Refusal(f"{what} has no array of {name} tables")
    return rows


def map_of(data):
    """The sections of a symbol file: offset, relocation masks and functions."""
    try:
        parsed = tomllib.loads(data.decode("utf-8"))
    except (ValueError, RecursionError):
        raise Refusal("the map is not valid TOML in UTF-8") from None
    sections = []
    for table in tables(parsed, "section", "the map", True):
        field(table, "name", str, "a section")
        start, size = (field(table, name, int, "a section") for name in ("vram", "size"))
        # N64Recomp requires `rom`. A section without one has no bytes.
        rom = field(table, "rom", int, "a section") if "rom" in table else None
        masks = {}
        for reloc in tables(table, "relocs", "a section", False):
            kind = field(reloc, "type", str, "a relocation")
            if kind not in RELOCATIONS:
                raise Refusal("a relocation has a type the format does not read")
            field(reloc, "target_vram", int, "a relocation")
            at = field(reloc, "vram", int, "a relocation")
            masks[at] = masks.get(at, 0) | RELOCATIONS[kind]
        functions = []
        for function in tables(table, "functions", "a section", True):
            field(function, "name", str, "a function")
            first, length = (field(function, name, int, "a function") for name in ("vram", "size"))
            if first % 4 or length % 4 or (rom is not None and (rom + first - start) % 4):
                raise Refusal("a function is not word aligned")
            if first < start or first + length > start + size:
                raise Refusal("a function lies outside its section")
            functions.append((first, first + length))
        sections.append({"delta": None if rom is None else rom - start, "masks": masks,
                         "functions": functions})
    return sections


def big_endian(image):
    if image[:4] in SWAPPED:
        raise Refusal("the image is not in z64 byte order")
    return image


def score(record, sections, image):
    """Place every retired instruction and return the counts."""
    spans = sorted((first, end, s, f) for s, section in enumerate(sections)
                   for f, (first, end) in enumerate(section["functions"]))
    mapped = len(spans)

    def holds(section, pc, word):
        delta = sections[section]["delta"]
        if delta is None or not 0 <= pc + delta <= len(image) - 4:
            return False
        stored = int.from_bytes(image[pc + delta:pc + delta + 4], "big")
        return (stored ^ word) & ~sections[section]["masks"].get(pc, 0) & U32 == 0

    active, following = [], 0
    placed, excluded, reached = [], set(), set()
    for pc, word, count in record["instructions"]:
        while following < mapped and spans[following][0] <= pc:
            active.append(spans[following])
            following += 1
        # Functions may overlap, and several sections may share a range.
        active = [span for span in active if span[1] > pc]
        matching = [span for span in active if holds(span[2], pc, word)]
        reached.update(matching)
        if (pc, word) in record["targets"]:
            excluded.update(span for span in matching if span[0] != pc)
        placed.append((pc, count, matching, bool(active)))

    counts = {"inside": 0, "uncovered": 0, "other_bytes": 0, "excluded": 0}
    reasons = []
    for pc, count, matching, covered in placed:
        if any(span not in excluded for span in matching):
            reason = "inside"
        elif matching:
            reason = "excluded"
        else:
            reason = "other_bytes" if covered else "uncovered"
        counts[reason] += count
        reasons.append((pc, count, reason))
    return counts, {"mapped": mapped, "reached": len(reached), "excluded": len(excluded)}, reasons


def ranges(reasons, limit):
    """The runs of adjacent addresses outside the map with most retirements."""
    runs = []
    for pc, count, reason in reasons:
        last = runs[-1] if runs else None
        if reason == "inside":
            # A word inside the map ends the run before it.
            runs.append(None)
        elif last and last[3] == reason and pc - last[1] in (0, 4):
            last[1], last[2] = pc, last[2] + count
        else:
            runs.append([pc, pc, count, reason])
    largest = sorted((run for run in runs if run), key=lambda run: (-run[2], run[0]))[:limit]
    return [{"start": f"0x{start:08x}", "end": f"0x{last + 4:08x}", "retired": count,
             "reason": reason} for start, last, count, reason in largest]


def measure(record, map_bytes, image, threshold="95", listed=0):
    if not isinstance(threshold, str) or not THRESHOLD.fullmatch(threshold):
        raise Refusal("the threshold is not a percentage")
    limit = Fraction(threshold)
    if limit > 100:
        raise Refusal("the threshold is above 100")
    record = record_of(record)
    counts, functions, reasons = score(record, map_of(map_bytes), big_endian(image))
    retired, inside = record["retired"], counts.pop("inside")
    assert inside + sum(counts.values()) == retired
    scaled = inside * 100 * 10**PLACES // retired
    result = {
        "format": FORMAT, "version": VERSION,
        "verdict": "pass" if Fraction(inside * 100, retired) >= limit else "fail",
        "threshold_percent": threshold,
        "retired": retired, "inside": inside,
        "share": str(Fraction(inside, retired)) if inside % retired else f"{inside // retired}/1",
        "share_percent": f"{scaled // 10**PLACES}.{scaled % 10**PLACES:0{PLACES}d}",
        "outside": counts,
        "idle_skipped": record["idle_skipped"],
        "from_request": record["from_request"], "requests": record["requests"],
        "functions": functions, "call_targets": len(record["targets"]),
        "image": "cartridge" if hashlib.sha256(image).hexdigest() == record["cartridge"] else "other",
    }
    if listed:
        result["largest_outside"] = ranges(reasons, listed)
    return result


def main():
    parser = routes["PrivateParser"](description=__doc__, allow_abbrev=False)
    parser.add_argument("--threshold", default="95", metavar="PERCENT",
                        help="pass at this share or above (default 95)")
    parser.add_argument("--ranges", default="0", metavar="N",
                        help="also list the N largest address ranges outside the map; "
                             "the list names guest addresses and is private")
    parser.add_argument("record", type=Path, metavar="RECORD.json")
    parser.add_argument("map", type=Path, metavar="MAP.toml")
    parser.add_argument("image", type=Path, metavar="IMAGE")
    args = parser.parse_args()
    if args.ranges != "0" and not COUNT.fullmatch(args.ranges):
        parser.exit(2, "expected a count of ranges from 0 to 9999\n")
    try:
        loaded = []
        for role, path, reader in (("record", args.record, routes["load"]),
                                   ("map", args.map, routes["read_bytes"]),
                                   ("image", args.image, routes["read_bytes"])):
            try:
                loaded.append(reader(path))
            except Refusal as error:
                raise Refusal(f"{role}: {error}") from None
        result = measure(*loaded, args.threshold, int(args.ranges))
    except Refusal as error:
        parser.exit(2, f"{error}\n")
    except (MemoryError, RecursionError):
        parser.exit(2, "input too large or too deep\n")
    print(json.dumps(result, indent=2))
    return 0 if result["verdict"] == "pass" else 1


if __name__ == "__main__":
    sys.exit(main())
