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

Three rules are interpretations of gate A1. Its owner accepted them on
December 25, 2026, and the call target rule as it now reads later that day:

- Content. An instruction (PC, word) lies inside a function only if the
  function's range holds the PC and the image holds that word at
  `rom + (PC - section vram)`. A relocation of that section at the PC
  lets the field it rewrites differ, and only on the instruction kinds
  that carry such a field. `R_MIPS_32` verifies no bit and gives no credit.
- Idle. Instructions that the machine passed while idle are in neither
  part of the share. A second share adds them to the total, and to the
  part inside where a version 2 record places them inside the map.
- Call target. A function counts for nothing when a recorded call target
  lies after its first instruction and inside its range, and the
  instruction that retired at the target is the function's code. The
  function's bytes also count as that instruction when they differ from
  it only in a field that a relocation could cover, whether or not the
  map states one.

The map and its relocations come from whoever made the map. This tool
does not verify them, and it scores only the image the run loaded unless
`--derived-image` says otherwise. Reports of a private game, its map and
its image are private. The output holds counts only, unless `--ranges`
asks for guest addresses.

Exit status: 0 pass, 1 the share is below the threshold, 2 usage or an
input that cannot be scored, 3 unscored because the image is not the
cartridge the record names.
"""
from fractions import Fraction
import hashlib
import json
from pathlib import Path
import re
import runpy
import statistics
import sys
import tomllib

routes = runpy.run_path(str(Path(__file__).with_name("route_compare.py")))
Refusal, unsigned = routes["Refusal"], routes["unsigned"]
U32, U64 = routes["U32"], routes["U64"]
FORMAT = "pinch64-map-share"
VERSION = 3
# The types `from_symbol_file` accepts. For each, the field it rewrites and
# the MIPS III opcodes that carry that field: `j` and `jal` have a 26-bit
# target, `lui` loads the high half of an address, and its low half is the
# immediate of `addiu` or `ori` or the displacement of a load or store.
# `R_MIPS_32` rewrites a whole data word, so no bit of an instruction
# under it can be checked against the image.
LOADS_AND_STORES = frozenset((
    0x20, 0x21, 0x22, 0x23, 0x24, 0x25, 0x26, 0x27,  # lb lh lwl lw lbu lhu lwr lwu
    0x28, 0x29, 0x2A, 0x2B, 0x2C, 0x2D, 0x2E,        # sb sh swl sw sdl sdr swr
    0x1A, 0x1B, 0x37, 0x3F,                          # ldl ldr ld sd
    0x31, 0x35, 0x39, 0x3D))                         # lwc1 ldc1 swc1 sdc1
RELOCATIONS = {"R_MIPS_HI16": (0xFFFF, frozenset((0x0F,))),
               "R_MIPS_LO16": (0xFFFF, LOADS_AND_STORES | {0x09, 0x0D}),
               "R_MIPS_26": (0x03FF_FFFF, frozenset((0x02, 0x03))),
               "R_MIPS_32": (0, frozenset())}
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
            or type(value.get("version")) is not int or value["version"] not in (1, 2)):
        raise Refusal("not a version 1 or 2 retire record")
    if not routes["matches"](routes["SHA256"], value.get("cartridge_sha256")):
        raise Refusal("no cartridge SHA-256")
    first = unsigned(value.get("from_request"), U32, "the first counted request")
    requests = unsigned(value.get("requests"), U32, "the request count")
    retired = unsigned(value.get("retired"), U64, "the retired count")
    idle = unsigned(value.get("idle_skipped"), U64, "the idle count")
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
    # Version 1 does not say where the machine stood when it passed idle laps.
    places = None
    if value["version"] == 2:
        places = value.get("idle")
        if not isinstance(places, list) or any(
                not isinstance(row, list) or len(row) != 2 for row in places):
            raise Refusal("idle places are not a list of pairs")
        for row in places:
            if unsigned(row[0], U32, "an idle address") % 4:
                raise Refusal("an idle address is not word aligned")
            if unsigned(row[1], U64, "an idle count") == 0:
                raise Refusal("an idle place is listed with no retirement")
        if any(first[0] >= second[0] for first, second in zip(places, places[1:])):
            raise Refusal("idle places are not in ascending order without repeats")
        if sum(row[1] for row in places) != idle:
            raise Refusal("the idle places do not add up to the idle count")
    return {"cartridge": value["cartridge_sha256"], "from_request": first, "requests": requests,
            "retired": retired, "idle_skipped": idle, "idle": places, "instructions": instructions,
            "targets": len(targets), "target_pairs": {(pc, word) for pc, word in targets}}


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
    """The sections of a symbol file: offset, relocation types and functions."""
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
        relocs = {}
        for reloc in tables(table, "relocs", "a section", False):
            kind = field(reloc, "type", str, "a relocation")
            if kind not in RELOCATIONS:
                raise Refusal("a relocation has a type the format does not read")
            field(reloc, "target_vram", int, "a relocation")
            at = field(reloc, "vram", int, "a relocation")
            if at in relocs:
                raise Refusal("two relocations name one address")
            relocs[at] = kind
        functions = []
        for function in tables(table, "functions", "a section", True):
            field(function, "name", str, "a function")
            first, length = (field(function, name, int, "a function") for name in ("vram", "size"))
            if first % 4 or length % 4 or (rom is not None and (rom + first - start) % 4):
                raise Refusal("a function is not word aligned")
            if first < start or first + length > start + size:
                raise Refusal("a function lies outside its section")
            functions.append((first, first + length))
        # An overlap would let a small function take credit for words of
        # an excluded one. A function of size 0 holds nothing.
        held = sorted(span for span in functions if span[0] != span[1])
        if any(later[0] < earlier[1] for earlier, later in zip(held, held[1:])):
            raise Refusal("two functions of a section overlap")
        sections.append({"delta": None if rom is None else rom - start, "relocs": relocs,
                         "functions": functions})
    return sections


def big_endian(image):
    if image[:4] in SWAPPED:
        raise Refusal("the image is not in z64 byte order")
    return image


EXACT, MASKED, UNVERIFIED = "exact", "masked", "unverified"


def agreement(stored, word, kind):
    """How the image word `stored` agrees with `word` under a relocation of
    type `kind` at its address, or `None`."""
    if kind == "R_MIPS_32":
        return UNVERIFIED
    if stored == word:
        return EXACT
    if kind is None:
        return None
    mask, opcodes = RELOCATIONS[kind]
    # Equal opcodes follow from equal bits outside the field.
    if (stored ^ word) & ~mask & U32 == 0 and stored >> 26 in opcodes:
        return MASKED
    return UNVERIFIED


def score(record, sections, image):
    """Place every retired instruction and return the counts.

    A record with `target_pairs` excludes by the target's instruction. One
    with `target_addresses` alone, which only `map_build.py` passes, gets
    the older rule by address."""
    spans = sorted((first, end, s, f) for s, section in enumerate(sections)
                   for f, (first, end) in enumerate(section["functions"]))
    mapped = len(spans)

    def stored(section, pc):
        """The image word of the section at `pc`, or `None`."""
        delta = sections[section]["delta"]
        if delta is None or not 0 <= pc + delta <= len(image) - 4:
            return None
        return int.from_bytes(image[pc + delta:pc + delta + 4], "big")

    def holds(section, pc, word):
        """How the section's bytes at `pc` agree with `word`, or `None`."""
        kind, there = sections[section]["relocs"].get(pc), stored(section, pc)
        if kind == "R_MIPS_32":
            return UNVERIFIED
        return None if there is None else agreement(there, word, kind)

    def could_hold(section, pc, word):
        """Whether the section's bytes at `pc` differ from `word` only in a
        field that some relocation could cover, stated or not."""
        there = stored(section, pc)
        return there is not None and any(
            agreement(there, word, kind) == MASKED for kind in RELOCATIONS)

    # A caller that gives addresses without words gets the older rule, by
    # address alone. It excludes every function that the pairs exclude.
    pairs_given = record.get("target_pairs")

    active, following = [], 0
    placed, interior, reached = [], set(), set()
    for pc, word, count in record["instructions"]:
        while following < mapped and spans[following][0] <= pc:
            active.append(spans[following])
            following += 1
        # Several sections may share a range.
        active = [span for span in active if span[1] > pc]
        found = [(span, holds(span[2], pc, word)) for span in active]
        reached.update(span for span, how in found if how in (EXACT, MASKED))
        # The instruction at the target must be the function's code. A
        # relocation that the map states says its bytes vary there, and
        # one that it leaves out cannot hide the target: the field of
        # every relocation type is tried.
        if pairs_given is None:
            if pc in record["target_addresses"]:
                interior.update(span for span in active if span[0] != pc)
        elif (pc, word) in pairs_given:
            # Without bytes there the function has no code to enter,
            # whatever relocation the map states.
            interior.update(span for span, how in found if span[0] != pc
                            and stored(span[2], pc) is not None
                            and (how is not None or could_hold(span[2], pc, word)))
        placed.append((pc, count, found))
    excluded = interior & reached

    counts = dict.fromkeys(("inside", "masked", "uncovered", "other_bytes",
                            "relocation_unverified", "excluded"), 0)
    reasons = []
    for pc, count, found in placed:
        credited = {how for span, how in found if span not in excluded}
        if EXACT in credited or MASKED in credited:
            reason = "inside"
            counts["masked"] += count * (EXACT not in credited)
        elif any(how in (EXACT, MASKED) for _, how in found):
            reason = "excluded"
        elif found:
            unverified = any(how == UNVERIFIED for _, how in found)
            reason = "relocation_unverified" if unverified else "other_bytes"
        else:
            reason = "uncovered"
        counts[reason] += count
        reasons.append((pc, count, reason))
    sizes = sorted(end - first for first, end, _, _ in spans)
    functions = {"mapped": mapped, "reached": len(reached), "excluded": len(excluded),
                 "smallest_bytes": sizes[0] if sizes else None,
                 "median_bytes": statistics.median_low(sizes) if sizes else None}
    return counts, functions, reasons


def shares(name, inside, total):
    """An exact fraction and the percentage rounded down."""
    scaled = inside * 100 * 10**PLACES // total
    return {name: str(Fraction(inside, total)) if inside % total else f"{inside // total}/1",
            f"{name}_percent": f"{scaled // 10**PLACES}.{scaled % 10**PLACES:0{PLACES}d}"}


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


def measure(record, map_bytes, image, threshold="95", listed=0, derived=False):
    if not isinstance(threshold, str) or not THRESHOLD.fullmatch(threshold):
        raise Refusal("the threshold is not a percentage")
    limit = Fraction(threshold)
    if limit > 100:
        raise Refusal("the threshold is above 100")
    record = record_of(record)
    counts, functions, reasons = score(record, map_of(map_bytes), big_endian(image))
    retired, inside, masked = record["retired"], counts.pop("inside"), counts.pop("masked")
    assert inside + sum(counts.values()) == retired
    idle = record["idle_skipped"]
    # An idle lap that was passed counts inside only where every instruction
    # that retired stepped at its one recorded address is inside. That is an
    # estimate and neither bound. Version 1 places none.
    verdicts = {}
    for pc, _, reason in reasons:
        verdicts.setdefault(pc, set()).add(reason)
    idle_inside = sum(count for pc, count in record["idle"] or ()
                      if verdicts.get(pc) == {"inside"})
    passes = Fraction(inside * 100, retired) >= limit
    loaded = hashlib.sha256(image).hexdigest() == record["cartridge"]
    result = {
        "format": FORMAT, "version": VERSION,
        # Only the image the run loaded binds the map to what retired.
        "verdict": ("pass" if passes else "fail") if loaded or derived else "unscored",
        "threshold_percent": threshold,
        "retired": retired, "inside": inside, "inside_masked": masked,
        **shares("share", inside, retired),
        # Without the instructions that matched through a relocation.
        **shares("share_exact", inside - masked, retired),
        "masked_changes_verdict": passes != (Fraction((inside - masked) * 100, retired) >= limit),
        # With the idle instructions passed, placed by where the machine stood.
        **shares("share_with_idle", inside + idle_inside, retired + idle),
        "idle_changes_verdict": passes != (
            Fraction((inside + idle_inside) * 100, retired + idle) >= limit),
        "outside": counts,
        "idle_skipped": idle, "idle_inside": idle_inside,
        "idle_placed": record["idle"] is not None,
        "from_request": record["from_request"], "requests": record["requests"],
        "functions": functions, "call_targets": record["targets"],
        "image": "cartridge" if loaded else "derived, unverified" if derived else "other",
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
    parser.add_argument("--derived-image", action="store_true",
                        help="give a verdict for an image that is not the cartridge the "
                             "record names; nothing verifies how it was derived")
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
        result = measure(*loaded, args.threshold, int(args.ranges), args.derived_image)
    except Refusal as error:
        parser.exit(2, f"{error}\n")
    except (MemoryError, RecursionError):
        parser.exit(2, "input too large or too deep\n")
    print(json.dumps(result, indent=2))
    return {"pass": 0, "fail": 1, "unscored": 3}[result["verdict"]]


if __name__ == "__main__":
    sys.exit(main())
