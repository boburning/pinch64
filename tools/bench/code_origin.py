#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Classify the lines of a `cartridge run --code-record` file by where their bytes could come from.

Each fetched 32-byte line is compared with the big-endian (z64) image that
was run. Every byte of the line takes its source from the latest load at or
before the fetch that wrote that address, so a line may be filled by
several loads.

- `cartridge_direct`: the line was fetched from cartridge ROM space.
- `loaded_verbatim`: loads cover every byte, and the fetched bytes equal the
  image bytes those loads requested.
- `loaded_differs`: loads cover every byte, but the fetched bytes differ.
  The record cannot say why: code rewritten after the load, a fetch while the
  transfer was still running, or a transfer cut short all look the same.
- `partly_loaded`: loads cover some bytes of the line but not all.
- `image_elsewhere`: no load covers the line, but its bytes appear at a
  4-byte-aligned offset in the image (common fills such as zeros match too).
- `not_in_image`: no load covers the line, and its bytes are not at any
  aligned offset in the image.

A record made with `--code-stores` names, for each word of a line, the PC of
the CPU store that wrote it, or null. If it has lines, the report adds
`stores`: per class, the lines whose every word names a store
(`written_lines`); the words that name one (`words`); and each producer
store PC with its word count (`producers`, most words first). A record names
stores on every line or on none.

When the lines also name cartridge words, `rom` counts the words that
match the image at their recorded addresses, and lines with all or some
words named. A distinct (physical address, bytes) version counts toward
`image_versions` if one entry names every word. A same-value CPU store
can clear a word's origin without changing the load comparison.

A load counts only if its whole source lies in the image; a load from a save
chip or another cartridge-bus device hides the image bytes beneath it. A
load into an RDRAM address that is not 8-byte aligned counts as uncovered,
because the PI skips and shifts bytes there. An odd length of 127 bytes or
more, or one that crosses a 2 KiB RDRAM row, also writes the next byte.

A `--code-stores` record also has `read` entries: the cartridge ROM bytes
that CPU loads at each PC read back from RDRAM after a PI copy. The report
then adds `inputs`, which links producers to the cartridge bytes they read.
This link is a heuristic. Producer store PCs no more than `--window` bytes
apart form one routine. A routine's inputs are the reads at PCs from
`--window` bytes before its first store PC to `--window` bytes after its
last. Nothing shows that a read value reached a store. A routine that reads
a table nearby links it too, and a routine whose loads sit further from its
stores than the window links nothing. Routines are listed by words written,
each with its store and read PCs, and the merged cartridge extents read.
The core merges extents of one PC across up to 64 unread bytes, so
`span_bytes` (the length of those extents) bounds the bytes read from above.

The output is JSON counts, plus the producer PCs with `stores` and the read
PCs and cartridge extents with `inputs`. It holds no game bytes, but those
are guest code and cartridge addresses of that game.
"""
import argparse
import bisect
from collections import Counter
import json
from pathlib import Path
import re
import sys

CARTRIDGE_ROM = 0x1000_0000
LINE_BYTES = 32
WORDS = LINE_BYTES // 4
HEX32 = re.compile(r"0x[0-9a-fA-F]{8}")
Z64_MAGIC = bytes.fromhex("80371240")
CARTRIDGE_ROM_END = 0x1fc0_0000
PI_BUFFER = 128
ROW_BYTES = 0x800
CLASSES = ("cartridge_direct", "loaded_verbatim", "loaded_differs", "partly_loaded",
           "image_elsewhere", "not_in_image")


def read_record(lines, image):
    loads, fetched, reads = [], [], []
    coverage = Counter()
    versions = {}
    for number, text in enumerate(lines, 1):
        try:
            entry = json.loads(text)
            if type(entry) is not dict or len(entry.keys() & {"read", "load", "line"}) != 1:
                raise ValueError("expected exactly one read, load or line")
            if "read" in entry:
                read = entry["read"]
                ticks, length = read["ticks"], read["length"]
                if type(ticks) is not int or type(length) is not int or length <= 0:
                    raise ValueError("a read needs integer ticks and a positive length")
                reads.append((ticks, int(read["pc"], 16), int(read["cartridge"], 16), length))
            elif "load" in entry:
                load = entry["load"]
                ticks, length = load["ticks"], load["length"]
                if type(ticks) is not int or type(length) is not int or length <= 0:
                    raise ValueError("a load needs integer ticks and a positive length")
                loads.append((ticks, int(load["cartridge"], 16), int(load["dram"], 16), length))
            else:
                line = entry["line"]
                data = bytes.fromhex(line["bytes"])
                if len(data) != LINE_BYTES:
                    raise ValueError(f"a code line holds {LINE_BYTES} bytes")
                if type(line["ticks"]) is not int:
                    raise ValueError("a line needs integer ticks")
                physical = int(line["physical"], 16)
                stores = read_stores(line)
                if "rom" in line:
                    if stores is None:
                        raise ValueError("rom needs a line with stores")
                    if not 0 <= physical < 1 << 32 or physical % LINE_BYTES:
                        raise ValueError("rom needs an aligned 32-bit line address")
                    words = count_rom_words(line["rom"], data, image)
                    coverage[words] += 1
                    # A later partial fill cannot undo an earlier complete
                    # one. Two partial fills cannot make a complete one.
                    version = (physical, data)
                    versions[version] = words == WORDS or versions.get(version, False)
                fetched.append((line["ticks"], physical, data, stores))
        except (ValueError, KeyError, TypeError) as error:
            raise ValueError(f"record line {number}: {error}") from None
    if len({stores is None for *_, stores in fetched}) > 1:
        raise ValueError("some lines name stores and others do not")
    if reads and (not fetched or fetched[0][3] is None):
        raise ValueError("reads need a record with stored lines")
    rom = None
    if coverage:
        if sum(coverage.values()) != len(fetched):
            raise ValueError("some lines name rom words and others do not")
        rom = {
            "words": sum(words * count for words, count in coverage.items()),
            "complete_lines": coverage[WORDS],
            "partial_lines": len(fetched) - coverage[WORDS] - coverage[0],
            "versions": len(versions),
            "image_versions": sum(versions.values()),
        }
    return loads, fetched, reads, rom


def count_rom_words(rom, data, image):
    """Check each named word independently. Adjacent words can come from different loads."""
    if type(rom) is not list or len(rom) != WORDS:
        raise ValueError(f"rom names {WORDS} words")
    limit = min(len(image), CARTRIDGE_ROM_END - CARTRIDGE_ROM)
    count = 0
    for index, address in enumerate(rom):
        if address is None:
            continue
        if type(address) is not str or not HEX32.fullmatch(address):
            raise ValueError("a rom word needs a hex address or null")
        offset = int(address, 16) - CARTRIDGE_ROM
        if offset < 0 or offset + 4 > limit:
            raise ValueError("a rom word lies outside the image")
        if image[offset:offset + 4] != data[4 * index:4 * index + 4]:
            raise ValueError("a rom word does not match the image")
        count += 1
    return count


def read_stores(line):
    """The store PC of each word, or None if the record has no stores."""
    if "stores" not in line:
        return None
    stores = line["stores"]
    if type(stores) is not list or len(stores) != WORDS:
        raise ValueError(f"stores names {WORDS} words")
    if any(pc is not None and type(pc) is not str for pc in stores):
        raise ValueError("a store is a hex PC or null")
    pcs = tuple(None if pc is None else int(pc, 16) for pc in stores)
    if any(pc is not None and not 0 <= pc < 1 << 32 for pc in pcs):
        raise ValueError("a store PC has 32 bits")
    return pcs


def aligned_find(image, data, start=0):
    while (found := image.find(data, start)) >= 0:
        if found % 4 == 0:
            return found
        start = found + 1
    return -1


def written(dram, length):
    """Bytes a load may write, an aligned one exactly.

    An odd length rounds up unless one short buffer holds it all. An
    unaligned load can reach a few bytes further after a row end, so it
    claims eight more; its bytes count as uncovered anyway.
    """
    if dram % 8:
        return length + 8
    single = length < PI_BUFFER - 1 and length <= ROW_BYTES - (dram % ROW_BYTES)
    return length if single else length + (length & 1)


class LoadMap:
    """Latest load covering each range between possible load boundaries.

    A segment tree lets a load replace a long range without visiting every
    boundary inside it. Leaves name elementary ranges in address order.
    Each node remembers the last load covering that whole node.
    """

    def __init__(self, image, loads):
        self.image = image
        self.cuts = sorted({at for _, _, dram, length in loads
                            for at in (dram, dram + written(dram, length))})
        # Leaf N + i covers addresses from cuts[i] to the next cut.
        # The last leaf and all addresses before the first cut are gaps.
        # The parent of each node is its index divided by two.
        self.latest = [0] * (2 * len(self.cuts))
        # A load number maps to the amount to add to a DRAM address
        # to find the corresponding image byte. Load number zero means no load yet.
        self.offsets = [None]

    def load(self, cartridge, dram, length):
        size = written(dram, length)
        source = cartridge - CARTRIDGE_ROM
        valid = 0 <= source and source + size <= len(self.image) and dram % 8 == 0
        order = len(self.offsets)
        # A load without an image offset still hides earlier bytes.
        self.offsets.append(source - dram if valid else None)
        left = len(self.cuts) + bisect.bisect_left(self.cuts, dram)
        right = len(self.cuts) + bisect.bisect_left(self.cuts, dram + size)
        while left < right:
            # Cover each unpaired end, then cover whole pairs one level up.
            if left % 2:
                self.latest[left] = order
                left += 1
            if right % 2:
                right -= 1
                self.latest[right] = order
            left //= 2
            right //= 2

    def classify_line(self, physical, data):
        """Compare covered spans in this line. Return None if all are gaps."""
        covered = 0
        matches = True
        index = bisect.bisect_right(self.cuts, physical)
        start = physical
        end = physical + LINE_BYTES
        while start < end:
            stop = min(end, self.cuts[index]) if index < len(self.cuts) else end
            # The most recent write on the path to the root wins.
            node = len(self.cuts) + index - 1 if index else 0
            order = 0
            while node:
                if self.latest[node] > order:
                    order = self.latest[node]
                node //= 2
            offset = self.offsets[order]
            if offset is not None:
                covered += stop - start
                if self.image[start + offset:stop + offset] != data[start - physical:stop - physical]:
                    matches = False
            start = stop
            index += 1
        if covered == LINE_BYTES:
            return "loaded_verbatim" if matches else "loaded_differs"
        return "partly_loaded" if covered else None


def relevant_loads(loads, fetched):
    """Keep writes that may supply at least one fetched line, in order."""
    if not fetched:
        return []
    starts = sorted({address for _, address, *_ in fetched})
    keep = []
    for load in reversed(loads):
        ticks, _, dram, length = load
        if ticks > fetched[-1][0]:
            continue
        # Skip lines ending at or before the start of this load.
        index = bisect.bisect_right(starts, dram - LINE_BYTES)
        if index == len(starts):
            continue
        end = dram + written(dram, length)
        if starts[index] < end:
            keep.append(load)
            # A full replacement before the first fetch hides all older
            # writes, even when this source lies outside the image.
            if ticks <= fetched[0][0] and dram <= starts[0] and end >= starts[-1] + LINE_BYTES:
                break
    keep.reverse()
    return keep


def missing(image, lines):
    """The distinct lines found at no aligned offset in the image."""
    # Keep bytes.find for short lists. For larger ones a single pass
    # bounds the cost even if every search would miss.
    if len(lines) < 512:
        return {data for data in lines if aligned_find(image, data) < 0}
    left = set(lines)
    for offset in range(0, len(image) - LINE_BYTES + 1, 4):
        left.discard(image[offset:offset + LINE_BYTES])
        if not left:
            break
    return left


def classify(image, loads, fetched):
    # Keep record order among same-tick loads. All of them precede
    # a fetch at that tick, even when the input is out of time order.
    loads = sorted(loads, key=lambda load: load[0])
    fetched = sorted(fetched, key=lambda line: line[0])
    # Sparse fetches can otherwise require a large tree just to look up
    # one line. Only index the fetch addresses when they are fewer.
    if len(fetched) < len(loads):
        loads = relevant_loads(loads, fetched)
    pending = iter(loads)
    next_load = next(pending, None)
    active = LoadMap(image, loads)
    counts = dict.fromkeys(CLASSES, 0)
    written_lines = dict.fromkeys(CLASSES, 0)
    producers = Counter()
    # Uncovered lines by bytes: how many, and how many with every word stored.
    uncovered = Counter()
    uncovered_written = Counter()
    for ticks, physical, data, stores in fetched:
        if stores is not None:
            producers.update(pc for pc in stores if pc is not None)
        all_stored = stores is not None and None not in stores
        if CARTRIDGE_ROM <= physical < CARTRIDGE_ROM_END:
            kind = "cartridge_direct"
        else:
            while next_load is not None and next_load[0] <= ticks:
                active.load(*next_load[1:])
                next_load = next(pending, None)
            kind = active.classify_line(physical, data)
        if kind:
            counts[kind] += 1
            written_lines[kind] += all_stored
        else:
            uncovered[data] += 1
            uncovered_written[data] += all_stored
    absent = missing(image, uncovered)
    for data, count in uncovered.items():
        kind = "not_in_image" if data in absent else "image_elsewhere"
        counts[kind] += count
        written_lines[kind] += uncovered_written[data]
    if not fetched or fetched[0][3] is None:
        return counts, None
    stores = {
        "written_lines": written_lines,
        "words": sum(producers.values()),
        "producers": [{"pc": f"0x{pc:08X}", "words": words}
                      for pc, words in sorted(producers.items(), key=lambda item: (-item[1], item[0]))],
    }
    return counts, stores


def merge(extents):
    """Sorted, merged (start, end) extents and their total length."""
    merged = []
    for start, end in sorted(extents):
        if merged and start <= merged[-1][1]:
            merged[-1][1] = max(merged[-1][1], end)
        else:
            merged.append([start, end])
    return merged, sum(end - start for start, end in merged)


def link_inputs(producers, reads, window):
    """Group producer store PCs into routines and link nearby reads."""
    by_pc = {}
    for _, pc, cartridge, length in reads:
        by_pc.setdefault(pc, []).append((cartridge, cartridge + length))
    read_pcs = sorted(by_pc)
    routines = []
    for pc in sorted(producers):
        if routines and pc - routines[-1]["last"] <= window:
            routines[-1]["last"] = pc
            routines[-1]["stores"].append(pc)
        else:
            routines.append({"first": pc, "last": pc, "stores": [pc]})
    report = []
    for routine in routines:
        low = bisect.bisect_left(read_pcs, routine["first"] - window)
        high = bisect.bisect_right(read_pcs, routine["last"] + window)
        linked = read_pcs[low:high]
        extents, total = merge(extent for pc in linked for extent in by_pc[pc])
        report.append({
            "store_pcs": [f"0x{pc:08X}" for pc in routine["stores"]],
            "words": sum(producers[pc] for pc in routine["stores"]),
            "read_pcs": [f"0x{pc:08X}" for pc in linked],
            "span_bytes": total,
            "extents": [{"cartridge": f"0x{start:08X}", "length": end - start}
                        for start, end in extents],
        })
    report.sort(key=lambda routine: -routine["words"])
    _, total = merge((cartridge, cartridge + length) for _, _, cartridge, length in reads)
    return {"window": window, "reads": len(reads), "read_pcs": len(read_pcs),
            "span_bytes": total, "routines": report}


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0], allow_abbrev=False)
    parser.add_argument("record", type=Path, help="a --code-record JSON-lines file")
    parser.add_argument("image", type=Path, help="the z64 image that was run")
    parser.add_argument("--window", type=lambda text: int(text, 0), default=0x100,
                        help="bytes between store and read PCs of one routine (default 0x100)")
    args = parser.parse_args(argv)
    if args.window < 0:
        parser.error("--window must not be negative")
    image = args.image.read_bytes()
    if image[:4] != Z64_MAGIC:
        parser.error(f"{args.image} is not a big-endian z64 image; convert v64 or n64 first")
    try:
        with args.record.open(encoding="utf-8") as record:
            loads, fetched, reads, rom = read_record(record, image)
    except ValueError as error:
        parser.error(str(error))
    counts, stores = classify(image, loads, fetched)
    report = {"lines": len(fetched), "loads": len(loads), "classes": counts}
    if stores is not None:
        report["stores"] = stores
        producers = {int(producer["pc"], 16): producer["words"] for producer in stores["producers"]}
        report["inputs"] = link_inputs(producers, reads, args.window)
    if rom is not None:
        report["rom"] = rom
    json.dump(report, sys.stdout)
    print()


if __name__ == "__main__":
    main()
