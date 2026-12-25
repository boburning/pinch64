#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Check the function starts of a code map against a decompilation key.

Read three files: a map in N64Recomp's symbol-file format, the image that
the map's `rom` offsets refer to and a key. Print how many of the starts
that the map reports are absent from the key, how many of the key's
functions the map found, and how many library functions the map names
right, wrong or not at all.

A key lists functions that a decompilation of the game names:

    {"format": "pinch64-map-key", "version": 1, "functions": [
      {"vram": 2147487744, "words": ["27bdffe8", "afbf0014"],
       "name": "optional", "library": true}]}

`vram` is the address where the function runs. `words` holds its first
instruction words as the key's own build has them: at most eight, each of
eight lowercase hexadecimal digits, or none. `name` and `library` are
optional. Entries ascend by `vram` and then by `words`, without repeats.

These rules read gate A1. On December 25, 2026 its owner accepted that
starts are compared by place, that every start counts and that the
figures per kind are reported and not gated. The other rules are this
tool's:

- Place. A reported start at an address is present in the key when the
  key has a function at that address whose words the image holds at the
  start. A relocation that the map lists at a word lets the field it
  rewrites differ, by the rule of `map_share.py`. A key function without
  words matches by address alone, and `by_address_only` counts the starts
  that only such a function matches.
- Every start counts. Each function of the map is one reported start,
  whatever it came from. The gated share is of them all. The share for
  each `basis` that the map states, and the share without
  `call_elsewhere` starts, are reported and not gated.
- Recall. A key function is found when some reported start matches it.
- Names. A library function with a name is compared with the name of
  each start that matches it. A name that `map_build.py` generates is
  unknown. Any wrong name fails the check.

A key is as good as the decompilation it came from. This tool makes no
key and does not verify one. Keys, maps and images of a private game are
private. The output holds counts only, unless `--list` asks for guest
addresses, and it never holds a name.

Exit status: 0 pass, 1 fail, 2 usage or an input that cannot be checked.
"""
from fractions import Fraction
import json
from pathlib import Path
import re
import runpy
import sys
import tomllib

share = runpy.run_path(str(Path(__file__).with_name("map_share.py")))
routes = share["routes"]
Refusal, unsigned, U32 = share["Refusal"], share["unsigned"], share["U32"]
FORMAT, KEY_FORMAT = "pinch64-map-key-check", "pinch64-map-key"
VERSION = 1
# The most first words of a function that a key may give.
WORDS = 8
WORD = re.compile("[0-9a-f]{8}")
# What a start came from, as `map_build.py` states it in `basis`.
KINDS = ("call", "call_in_code", "call_elsewhere", "retired", "after_function")
UNSTATED = "unstated"
# The name `map_build.py` gives a function: its address and image offset.
PLACEHOLDER = re.compile("func_[0-9A-F]{8}_[0-9A-F]{8}")
MEMBERS = frozenset(("vram", "words", "name", "library"))


def key_of(value):
    """Check a key and return its functions as (vram, words, name, library)."""
    if (not isinstance(value, dict) or value.get("format") != KEY_FORMAT
            or type(value.get("version")) is not int or value["version"] != VERSION):
        raise Refusal("not a version 1 map key")
    if set(value) != {"format", "version", "functions"}:
        raise Refusal("the key has a member the format does not read")
    if not isinstance(value["functions"], list):
        raise Refusal("the key has no list of functions")
    functions, previous = [], None
    for entry in value["functions"]:
        if not isinstance(entry, dict) or "vram" not in entry or "words" not in entry:
            raise Refusal("an entry of the key is malformed")
        if not set(entry) <= MEMBERS:
            raise Refusal("an entry of the key has a member the format does not read")
        vram = unsigned(entry["vram"], U32, "an address of the key")
        if vram % 4:
            raise Refusal("an address of the key is not word aligned")
        words = entry["words"]
        if not isinstance(words, list) or len(words) > WORDS:
            raise Refusal("an entry of the key has no list of at most 8 words")
        if any(not routes["matches"](WORD, word) for word in words):
            raise Refusal("a word of the key is not 8 lowercase hexadecimal digits")
        if vram + 4 * len(words) > U32 + 1:
            raise Refusal("the words of an entry of the key pass the last address")
        name, library = entry.get("name"), entry.get("library", False)
        if "name" in entry and (not isinstance(name, str) or not name):
            raise Refusal("a name of the key is not a string with text")
        if type(library) is not bool:
            raise Refusal("a library mark of the key is not true or false")
        place = (vram, tuple(int(word, 16) for word in words))
        if previous is not None and place <= previous:
            raise Refusal("the key is not in ascending order without repeats")
        previous = place
        functions.append((*place, name, library))
    if not functions:
        raise Refusal("the key lists no function")
    return functions


def starts_of(data):
    """The reported starts of a map: (vram, section, name, kind) each.

    `kind` is `None` where the function states no `basis`.
    """
    sections = share["map_of"](data)
    # `map_of` has checked every table that is read again here, in its order.
    tables = tomllib.loads(data.decode("utf-8"))["section"]
    starts, places = [], set()
    for section, table in zip(sections, tables):
        for (first, _), function in zip(section["functions"], table["functions"]):
            kind = function.get("basis")
            if kind is not None and kind not in KINDS:
                raise Refusal("a function has a basis the builder does not write")
            # A second function at one place would count one start twice.
            place = (section["delta"], first)
            if place in places:
                raise Refusal("two functions of the map start at one place")
            places.add(place)
            starts.append((first, section, function["name"], kind))
    if not starts:
        raise Refusal("the map lists no function")
    return starts


def matched(start, section, words, image):
    """How the image at `start` holds `words`: exact, masked or `None`."""
    delta, found = section["delta"], share["EXACT"]
    for index, word in enumerate(words):
        pc = start + 4 * index
        if delta is None or not 0 <= pc + delta <= len(image) - 4:
            return None
        stored = int.from_bytes(image[pc + delta:pc + delta + 4], "big")
        how = share["agreement"](stored, word, section["relocs"].get(pc))
        if how not in (share["EXACT"], share["MASKED"]):
            return None
        if how == share["MASKED"]:
            found = how
    return found


def figure(reported, absent):
    """The count of starts, those absent, and their share where there is one."""
    found = {"reported": reported, "absent": absent}
    if reported:
        found.update(share["shares"]("absent_share", absent, reported))
    else:
        found.update({"absent_share": None, "absent_share_percent": None})
    return found


def check(map_bytes, image, key, threshold="5", listed=0):
    if not isinstance(threshold, str) or not share["THRESHOLD"].fullmatch(threshold):
        raise Refusal("the threshold is not a percentage")
    limit = Fraction(threshold)
    if limit > 100:
        raise Refusal("the threshold is above 100")
    starts = starts_of(map_bytes)
    image = share["big_endian"](image)
    functions = key_of(key)
    by_address = {}
    for index, (vram, *_) in enumerate(functions):
        by_address.setdefault(vram, []).append(index)

    found, named = set(), {}
    absent, address_only, masked = [], 0, 0
    kinds = dict.fromkeys((*KINDS, UNSTATED), (0, 0))
    for start, section, name, kind in starts:
        hits = []
        for index in by_address.get(start, ()):
            words = functions[index][1]
            how = matched(start, section, words, image)
            if how:
                hits.append((bool(words), how))
                found.add(index)
                named.setdefault(index, []).append(name)
        reported, missing = kinds[kind or UNSTATED]
        kinds[kind or UNSTATED] = (reported + 1, missing + (not hits))
        if not hits:
            absent.append(start)
        elif not any(worded for worded, _ in hits):
            address_only += 1
        elif all(how == share["MASKED"] for worded, how in hits if worded):
            masked += 1

    names = dict.fromkeys(("library", "named", "right", "wrong", "unknown", "not_reported"), 0)
    for index, (_, _, name, library) in enumerate(functions):
        if not library:
            continue
        names["library"] += 1
        if name is None:
            continue
        names["named"] += 1
        given = [other for other in named.get(index, ()) if not PLACEHOLDER.fullmatch(other)]
        if index not in named:
            names["not_reported"] += 1
        elif any(other != name for other in given):
            # One start under another name is a wrong name, whatever the rest say.
            names["wrong"] += 1
        else:
            names["right" if given else "unknown"] += 1

    reported = len(starts)
    passes = Fraction(len(absent) * 100, reported) <= limit and not names["wrong"]
    stated = any(kind is not None for *_, kind in starts)
    elsewhere = kinds["call_elsewhere"]
    result = {
        "format": FORMAT, "version": VERSION,
        "verdict": "pass" if passes else "fail",
        "threshold_percent": threshold,
        # Gated: every start the map lists, whatever it came from.
        **figure(reported, len(absent)),
        # Present only by a key function that gives no words.
        "by_address_only": address_only,
        # Present only through a relocation that the map lists itself.
        "through_relocation": masked,
        # Not gated. `None` when no function of the map states a basis.
        "kinds": {kind: figure(*counts) for kind, counts in kinds.items() if counts[0]}
                 if stated else None,
        "without_call_elsewhere": figure(reported - elsewhere[0], len(absent) - elsewhere[1])
                                  if stated else None,
        # Not gated: the key's functions that some reported start matches.
        "key": {"functions": len(functions), "found": len(found),
                **share["shares"]("recall", len(found), len(functions))},
        "library_names": names,
    }
    if listed:
        result["lowest_absent"] = [f"0x{start:08x}" for start in sorted(absent)[:listed]]
    return result


def main():
    parser = routes["PrivateParser"](description=__doc__, allow_abbrev=False)
    parser.add_argument("--threshold", default="5", metavar="PERCENT",
                        help="pass when at most this share of the reported starts is "
                             "absent from the key (default 5)")
    parser.add_argument("--list", default="0", metavar="N",
                        help="also list the N lowest absent starts; the list names guest "
                             "addresses and is private")
    parser.add_argument("map", type=Path, metavar="MAP.toml")
    parser.add_argument("image", type=Path, metavar="IMAGE")
    parser.add_argument("key", type=Path, metavar="KEY.json")
    args = parser.parse_args()
    if args.list != "0" and not share["COUNT"].fullmatch(args.list):
        parser.exit(2, "expected a count of starts from 0 to 9999\n")
    try:
        loaded = []
        for role, path, reader in (("map", args.map, routes["read_bytes"]),
                                   ("image", args.image, routes["read_bytes"]),
                                   ("key", args.key, routes["load"])):
            try:
                loaded.append(reader(path))
            except Refusal as error:
                raise Refusal(f"{role}: {error}") from None
        result = check(*loaded, args.threshold, int(args.list))
    except Refusal as error:
        parser.exit(2, f"{error}\n")
    except (MemoryError, RecursionError):
        parser.exit(2, "input too large or too deep\n")
    print(json.dumps(result, indent=2))
    return {"pass": 0, "fail": 1}[result["verdict"]]


if __name__ == "__main__":
    sys.exit(main())
