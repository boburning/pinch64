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

Version 2 of a key may also list the modules that the game loads at an
address it chooses as it runs, and relocates there:

    "modules": [{"functions": [
      {"offset": 0, "words": ["27bdffe8", "0c000000"],
       "fields": ["", "R_MIPS_26"], "name": "optional", "library": true}]}]

`offset` is the function's distance in bytes from the base of its module.
`words` holds one to eight words. `fields` names, for each word, the
relocation that the module's own table lists on it: `R_MIPS_26`,
`R_MIPS_HI16`, `R_MIPS_LO16`, or `""` for none. The functions of a module
ascend by `offset` without repeats. A version 2 key has `functions`,
`modules` or both.

These rules read gate A1. On December 25, 2026 its owner accepted that
starts are compared by place, that every start counts and that the
figures per kind are reported and not gated. The other rules are this
tool's:

- Place. A reported start at an address is present in the key when the
  key has a function at that address whose words the image holds at the
  start. A relocation that the map lists at a word lets the field it
  rewrites differ, by the rule of `map_share.py`. A key function without
  words matches by address alone, and `by_address_only` counts the starts
  that only such a function matches. Those starts still count as present
  for diagnostics, but any positive `by_address_only` makes the verdict
  `unscored`, not a pass or a fail: the key has not shown their place.
- Every start counts. Each function of the map is one reported start,
  whatever it came from. The gated share is of them all. The share for
  each `basis` that the map states, and the share without
  `call_elsewhere` starts, are reported and not gated. Only maps of the
  builder's version 1 carry such starts.
- Recall. A key function is found when some reported start matches it.
- Names. A library function with a name is compared with the name of
  each start that matches it. A name that `map_build.py` generates is
  unknown. Any wrong name fails a scored check.
- Modules. The owner accepted this rule on December 25, 2026, with a
  repeat counted once. A start that
  no function with an address matches is compared with the modules. It
  fits a module function when the image holds each of the function's
  words at the start, where a word with a field may differ in the bits
  its relocation rewrites, on the instructions that carry them. A fit
  puts the module's base at the start less the function's offset. The
  module is placed there when the image holds every function of the
  module at its offset from that base, in the bytes of the start's
  section, the module lies within the addresses, and its functions give
  at least four different words, not counting a word with a field or a
  word of zero. A start is present when it fits a function of a module
  placed so. A start that fits a module function at an image offset
  where a start is already present is a repeat: the same function start
  at one more address. It is counted once, so a repeat is neither
  present nor absent and is not among the starts of the share. Of the
  starts at one offset that are in a placed module, the one at the
  lowest address is present, whatever the order of the map, and none is
  where a function with an address matches a start. A repeat gives its
  name to the functions that the present start is present through. A name
  of one of the functions that a start fits is not a wrong name of
  another.

A key is as good as the decompilation it came from. This tool makes no
key and does not verify one. Keys, maps and images of a private game are
private. The output holds counts only, unless `--list` asks for guest
addresses, and it never holds a name.

Exit status: 0 pass, 1 fail, 2 usage or an input that cannot be checked,
3 unscored (diagnostic counts printed, address-only matches).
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
VERSION = 2
# The versions of a key. Only version 2 may list modules.
KEY_VERSIONS = (1, 2)
# The most first words of a function that a key may give.
WORDS = 8
WORD = re.compile("[0-9a-f]{8}")
# What a start came from, as `map_build.py` states it in `basis`.
KINDS = ("call", "call_in_code", "call_elsewhere", "retired", "after_function")
UNSTATED = "unstated"
# The name `map_build.py` gives a function: its address and image offset.
PLACEHOLDER = re.compile("func_[0-9A-F]{8}_[0-9A-F]{8}")
MEMBERS = frozenset(("vram", "words", "name", "library"))
MODULE_MEMBERS = frozenset(("offset", "words", "fields", "name", "library"))
# The relocations a module may list on a word of code. `R_MIPS_32`
# rewrites a whole word and leaves nothing of an instruction to compare.
FIELDS = ("R_MIPS_26", "R_MIPS_HI16", "R_MIPS_LO16")
# The fewest different words that the functions of a module give
# together, not counting a word with a field or a word of zero, before
# the module can be placed. Fewer are a stub or padding that other code
# holds by chance, and nothing but its words says where a module is. A
# word that is given again says nothing more.
PLAIN = 4


def field_mask(word, kind):
    """The bits of `word` that a relocation of type `kind` may rewrite.

    None where the instruction does not carry the field: `agreement` of
    `map_share.py` gives no credit there unless the words are equal."""
    mask, opcodes = share["RELOCATIONS"][kind]
    return mask if word >> 26 in opcodes else 0


def module_of(value):
    """Check a module and return its functions as (offset, words, masks,
    name, library)."""
    if not isinstance(value, dict) or not isinstance(value.get("functions"), list):
        raise Refusal("a module of the key has no list of functions")
    if set(value) != {"functions"}:
        raise Refusal("a module of the key has a member the format does not read")
    functions, previous = [], None
    for entry in value["functions"]:
        if not isinstance(entry, dict) or not {"offset", "words", "fields"} <= set(entry):
            raise Refusal("an entry of a module is malformed")
        if not set(entry) <= MODULE_MEMBERS:
            raise Refusal("an entry of a module has a member the format does not read")
        offset = unsigned(entry["offset"], U32, "an offset of a module")
        if offset % 4:
            raise Refusal("an offset of a module is not word aligned")
        words, fields = entry["words"], entry["fields"]
        if not isinstance(words, list) or not 1 <= len(words) <= WORDS:
            raise Refusal("an entry of a module has no list of 1 to 8 words")
        if any(not routes["matches"](WORD, word) for word in words):
            raise Refusal("a word of the key is not 8 lowercase hexadecimal digits")
        if not isinstance(fields, list) or len(fields) != len(words):
            raise Refusal("an entry of a module has no field for each word")
        if any(not isinstance(kind, str) or kind and kind not in FIELDS for kind in fields):
            raise Refusal("a field of a module is not a relocation of a code word")
        if offset + 4 * len(words) > U32 + 1:
            raise Refusal("the words of an entry of a module pass the last address")
        name, library = entry.get("name"), entry.get("library", False)
        if "name" in entry and (not isinstance(name, str) or not name):
            raise Refusal("a name of the key is not a string with text")
        if type(library) is not bool:
            raise Refusal("a library mark of the key is not true or false")
        if previous is not None and offset <= previous:
            raise Refusal("a module is not in ascending order of offset without repeats")
        previous = offset
        words = tuple(int(word, 16) for word in words)
        masks = tuple(field_mask(word, kind) if kind else 0
                      for word, kind in zip(words, fields))
        functions.append((offset, words, masks, name, library))
    if not functions:
        raise Refusal("a module of the key lists no function")
    return functions


def key_of(value):
    """Check a key and return its functions as (vram, words, name, library),
    and its modules."""
    if (not isinstance(value, dict) or value.get("format") != KEY_FORMAT
            or type(value.get("version")) is not int
            or value["version"] not in KEY_VERSIONS):
        raise Refusal("not a version 1 or 2 map key")
    if value["version"] == 1:
        if set(value) != {"format", "version", "functions"}:
            raise Refusal("the key has a member the format does not read")
    elif not set(value) <= {"format", "version", "functions", "modules"}:
        raise Refusal("the key has a member the format does not read")
    elif "functions" not in value and "modules" not in value:
        raise Refusal("the key has neither functions nor modules")
    if not isinstance(value.get("functions", []), list):
        raise Refusal("the key has no list of functions")
    if not isinstance(value.get("modules", []), list):
        raise Refusal("the key has no list of modules")
    modules = [module_of(module) for module in value.get("modules", ())]
    functions, previous = [], None
    for entry in value.get("functions", ()):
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
    if not functions and not modules:
        raise Refusal("the key lists no function")
    return functions, modules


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


def held(image, at, words, masks):
    """Whether the image at offset `at` holds `words` outside `masks`."""
    if not 0 <= at <= len(image) - 4 * len(words):
        return False
    return all((int.from_bytes(image[at + 4 * index:at + 4 * index + 4], "big") ^ word)
               & ~mask & U32 == 0 for index, (word, mask) in enumerate(zip(words, masks)))


def index_of(modules):
    """The module functions in a tree by their words outside their masks.

    A branch is (the word outside its mask, the mask). The functions that
    end at a node are under `None`: (module, function), both as indexes."""
    tree = {}
    for m, functions in enumerate(modules):
        for f, (_, words, masks, *_) in enumerate(functions):
            node = tree
            for word, mask in zip(words, masks):
                node = node.setdefault((word & ~mask & U32, mask), {})
            node.setdefault(None, []).append((m, f))
    return tree


def fits_of(image, at, tree):
    """The module functions whose words the image holds at offset `at`."""
    fits, nodes = [], [tree]
    for position in range(WORDS):
        there = at + 4 * position
        if not nodes or not 0 <= there <= len(image) - 4:
            break
        stored = int.from_bytes(image[there:there + 4], "big")
        # The word as it is, and without each field that its opcode carries.
        branches = [(stored, 0)]
        for kind in FIELDS:
            mask = field_mask(stored, kind)
            if mask:
                branches.append((stored & ~mask & U32, mask))
        nodes = [node[branch] for node in nodes for branch in branches if branch in node]
        for node in nodes:
            fits += node.get(None, ())
    return sorted(fits)


def recall_of(found, functions):
    result = {"functions": functions, "found": found}
    if functions:
        result.update(share["shares"]("recall", found, functions))
    else:
        result.update({"recall": None, "recall_percent": None})
    return result


def figure(reported, counted, absent):
    """The starts listed, those counted, those absent, and the share of the
    counted ones that are absent, where there is one."""
    found = {"reported": reported, "counted": counted, "absent": absent}
    if counted:
        found.update(share["shares"]("absent_share", absent, counted))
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
    functions, modules = key_of(key)
    by_address = {}
    for index, (vram, *_) in enumerate(functions):
        by_address.setdefault(vram, []).append(index)
    tree = index_of(modules)
    # A module with too few words that say where it is is placed nowhere.
    placeable = [len({word for _, words, masks, *_ in module
                      for word, mask in zip(words, masks) if word and not mask}) >= PLAIN
                 for module in modules]
    # The bytes from the base of a module to the end of its last word.
    extent = [max(offset + 4 * len(words) for offset, words, *_ in module)
              for module in modules]
    # Whether the image holds a module at a base, by (module, base, delta).
    placements = {}

    def placed(m, base, delta):
        place = (m, base, delta)
        if place not in placements:
            # A module runs at addresses, from its base to its end.
            placements[place] = placeable[m] and 0 <= base <= U32 + 1 - extent[m] and all(
                held(image, base + offset + delta, words, masks)
                for offset, words, masks, *_ in modules[m])
        return placements[place]

    found, named = set(), {}
    # The image offsets of the starts that are present. Another start
    # that fits a module function at one of them is a repeat: the same
    # function start at one more address, counted once. An address costs
    # a map nothing in a module, so more sections over the same bytes
    # would otherwise add starts that are present without one more
    # function found. Nothing here depends on the order of the map.
    taken, all_hits = set(), []
    for start, section, name, _ in starts:
        hits = []
        for index in by_address.get(start, ()):
            words = functions[index][1]
            how = matched(start, section, words, image)
            if how:
                hits.append((bool(words), how))
                found.add(index)
                named.setdefault(index, []).append(name)
        if hits and section["delta"] is not None:
            taken.add(start + section["delta"])
        all_hits.append(hits)

    # A start that no function with an address matches may be a module's:
    # the functions it fits, and those of them in a module placed there.
    all_fits, lowest = [], {}
    for (start, section, _, _), hits in zip(starts, all_hits):
        fits, there, delta = [], [], section["delta"]
        if not hits and modules and delta is not None:
            fits = fits_of(image, start + delta, tree)
            there = [(m, f) for m, f in fits if placed(m, start - modules[m][f][0], delta)]
            # Of the starts at one image offset, the one at the lowest
            # address is present. Two at one address are one place.
            if there and start + delta not in taken:
                lowest[start + delta] = min((start, there),
                                            lowest.get(start + delta, (start, there)))
        all_fits.append((fits, there))

    in_modules, unsupported, ambiguous, repeated, used = 0, 0, 0, 0, set()
    absent, address_only, masked = [], 0, 0
    kinds = dict.fromkeys((*KINDS, UNSTATED), (0, 0, 0))
    for (start, section, name, kind), hits, (fits, there) in zip(starts, all_hits, all_fits):
        if fits:
            delta = section["delta"]
            # The start that is present at this image offset through a
            # module, and the functions it is present through.
            first, theirs = lowest.get(start + delta, (None, ()))
            # Every start at the offset gives its name to those functions,
            # as every start that matches a function with an address does.
            # A name of one of the functions is not a wrong name of another.
            names_there = {modules[m][f][3] for m, f in theirs}
            for m, f in theirs:
                if name == modules[m][f][3] or name not in names_there:
                    named.setdefault((m, f), []).append(name)
            if first == start:
                in_modules += 1
                ambiguous += len(there) > 1
                for m, f in there:
                    found.add((m, f))
                    named.setdefault((m, f), [])
                    used.add((m, start - modules[m][f][0], delta))
            elif start + delta in taken or first is not None:
                # The same bytes of a module at one more address: the same
                # function start, which is counted once. It is neither
                # present nor absent.
                repeated += 1
                reported, counted, missing = kinds[kind or UNSTATED]
                kinds[kind or UNSTATED] = (reported + 1, counted, missing)
                continue
            else:
                unsupported += 1
                fits = []
        present = bool(hits or fits)
        reported, counted, missing = kinds[kind or UNSTATED]
        kinds[kind or UNSTATED] = (reported + 1, counted + 1, missing + (not present))
        if not present:
            absent.append(start)
        elif not hits:
            # Present through a module, and counted with the modules.
            pass
        elif not any(worded for worded, _ in hits):
            address_only += 1
        elif all(how == share["MASKED"] for worded, how in hits if worded):
            masked += 1

    names = dict.fromkeys(("library", "named", "right", "wrong", "unknown", "not_reported"), 0)
    listed_functions = [(index, name, library)
                        for index, (_, _, name, library) in enumerate(functions)]
    listed_functions += [((m, f), name, library) for m, module in enumerate(modules)
                         for f, (_, _, _, name, library) in enumerate(module)]
    for index, name, library in listed_functions:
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
    # A repeat is of a start that is counted, so some start is.
    counted = reported - repeated
    passes = Fraction(len(absent) * 100, counted) <= limit and not names["wrong"]
    # A wordless key entry can count arbitrarily many sections at its
    # address. Preserve the diagnostic counts, but neither qualify nor
    # contradict a map on a result whose evidence relies on those matches.
    verdict = "unscored" if address_only else ("pass" if passes else "fail")
    stated = any(kind is not None for *_, kind in starts)
    elsewhere = kinds["call_elsewhere"]
    fixed = sum(type(index) is int for index in found)
    result = {
        "format": FORMAT, "version": VERSION,
        "verdict": verdict,
        "threshold_percent": threshold,
        # Gated: every start the map lists, whatever it came from, but a
        # repeat of a start in a module.
        **figure(reported, counted, len(absent)),
        # Present only by a key function that gives no words.
        "by_address_only": address_only,
        # Present only through a relocation that the map lists itself.
        "through_relocation": masked,
        # Not gated. `None` when no function of the map states a basis.
        "kinds": {kind: figure(*counts) for kind, counts in kinds.items() if counts[0]}
                 if stated else None,
        "without_call_elsewhere": figure(reported - elsewhere[0], counted - elsewhere[1],
                                         len(absent) - elsewhere[2])
                                  if stated else None,
        # Not gated: the key's functions that some reported start matches.
        "key": recall_of(fixed, len(functions)),
        "library_names": names,
        # Not gated. `None` when the key lists no module.
        "modules": {
            "modules": len(modules),
            # Modules with too few words without a field to be placed.
            "unplaceable": placeable.count(False),
            # Bases, in the bytes of a section, where the image holds a
            # whole module and a start is present, and the modules they place.
            "placements": len(used),
            "placed": len({m for m, _, _ in used}),
            # Present through a module, and absent though a function fits:
            # where no module is placed, and at an image offset where
            # another start is present.
            "starts": in_modules,
            "fit_unsupported": unsupported,
            "repeated": repeated,
            # Present through more than one function of placed modules.
            "ambiguous": ambiguous,
            **recall_of(len(found) - fixed, sum(len(module) for module in modules)),
        } if modules else None,
    }
    if listed:
        result["lowest_absent"] = [f"0x{start:08x}" for start in sorted(absent)[:listed]]
    return result


def main():
    parser = routes["PrivateParser"](description=__doc__, allow_abbrev=False)
    parser.add_argument("--threshold", default="5", metavar="PERCENT",
                        help="maximum absent share for a scored result (default 5)")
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
    return {"pass": 0, "fail": 1, "unscored": 3}[result["verdict"]]


if __name__ == "__main__":
    sys.exit(main())
