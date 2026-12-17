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

A load counts only if its whole source lies in the image; a load from a save
chip or another cartridge-bus device hides the image bytes beneath it. A
load into an RDRAM address that is not 8-byte aligned counts as uncovered,
because the PI skips and shifts bytes there. An odd length of 127 bytes or
more, or one that crosses a 2 KiB RDRAM row, also writes the next byte. The output is JSON counts only, so it can
be shared without game content.
"""
import argparse
import bisect
from collections import Counter
import json
from pathlib import Path
import sys

CARTRIDGE_ROM = 0x1000_0000
LINE_BYTES = 32
Z64_MAGIC = bytes.fromhex("80371240")
CARTRIDGE_ROM_END = 0x1fc0_0000
PI_BUFFER = 128
ROW_BYTES = 0x800
CLASSES = ("cartridge_direct", "loaded_verbatim", "loaded_differs", "partly_loaded",
           "image_elsewhere", "not_in_image")


def read_record(lines):
    loads, fetched = [], []
    for number, text in enumerate(lines, 1):
        try:
            entry = json.loads(text)
            if "load" in entry:
                load = entry["load"]
                ticks, length = load["ticks"], load["length"]
                if type(ticks) is not int or type(length) is not int or length <= 0:
                    raise ValueError("a load needs integer ticks and a positive length")
                loads.append((ticks, int(load["cartridge"], 16), int(load["dram"], 16), length))
            elif "line" in entry:
                line = entry["line"]
                data = bytes.fromhex(line["bytes"])
                if len(data) != LINE_BYTES:
                    raise ValueError(f"a code line holds {LINE_BYTES} bytes")
                if type(line["ticks"]) is not int:
                    raise ValueError("a line needs integer ticks")
                fetched.append((line["ticks"], int(line["physical"], 16), data))
            else:
                raise ValueError("neither a load nor a line")
        except (ValueError, KeyError, TypeError) as error:
            raise ValueError(f"record line {number}: {error}") from None
    return loads, fetched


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
    """Image offsets for the ranges covered by the latest loads so far.

    For each range start, the parallel entry is the amount to add to a
    DRAM address to find its image byte. None hides any earlier source.
    """

    def __init__(self, image):
        self.image = image
        self.starts = []
        self.offsets = []

    def load(self, cartridge, dram, length):
        size = written(dram, length)
        end = dram + size
        source = cartridge - CARTRIDGE_ROM
        valid = 0 <= source and source + size <= len(self.image) and dram % 8 == 0
        # Replace the boundaries in [dram, end] and resume the previous
        # mapping at end, including a range that started exactly there.
        first = bisect.bisect_left(self.starts, dram)
        after = bisect.bisect_right(self.starts, end)
        resume = self.offsets[after - 1] if after else None
        self.starts[first:after] = [dram, end]
        self.offsets[first:after] = [source - dram if valid else None, resume]

    def resolve(self, physical):
        """Return the image bytes covering this line, with gaps left as None."""
        result = [None] * LINE_BYTES
        index = bisect.bisect_right(self.starts, physical)
        start = physical
        end = physical + LINE_BYTES
        while start < end:
            stop = min(end, self.starts[index]) if index < len(self.starts) else end
            offset = self.offsets[index - 1] if index else None
            if offset is not None:
                result[start - physical:stop - physical] = self.image[start + offset:stop + offset]
            start = stop
            index += 1
        return result


def count_missing(image, lines):
    """Count unmatched occurrences. May consume the input counter."""
    # Keep bytes.find for short lists. For larger ones a single pass
    # bounds the cost even if every search would miss.
    if len(lines) < 512:
        return sum(count for data, count in lines.items() if aligned_find(image, data) < 0)
    for offset in range(0, len(image) - LINE_BYTES + 1, 4):
        lines.pop(image[offset:offset + LINE_BYTES], None)
        if not lines:
            break
    return sum(lines.values())


def classify(image, loads, fetched):
    # Keep record order among same-tick loads. All of them precede
    # a fetch at that tick, even when the input is out of time order.
    pending = iter(sorted(loads, key=lambda load: load[0]))
    next_load = next(pending, None)
    active = LoadMap(image)
    counts = dict.fromkeys(CLASSES, 0)
    uncovered = Counter()
    for ticks, physical, data in sorted(fetched, key=lambda line: line[0]):
        if CARTRIDGE_ROM <= physical < CARTRIDGE_ROM_END:
            counts["cartridge_direct"] += 1
            continue
        while next_load is not None and next_load[0] <= ticks:
            active.load(*next_load[1:])
            next_load = next(pending, None)
        sources = active.resolve(physical)
        loaded = sum(source is not None for source in sources)
        if loaded == LINE_BYTES:
            counts["loaded_verbatim" if bytes(sources) == data else "loaded_differs"] += 1
        elif loaded:
            counts["partly_loaded"] += 1
        else:
            uncovered[data] += 1
    total = sum(uncovered.values())
    counts["not_in_image"] = count_missing(image, uncovered)
    counts["image_elsewhere"] = total - counts["not_in_image"]
    return counts


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0], allow_abbrev=False)
    parser.add_argument("record", type=Path, help="a --code-record JSON-lines file")
    parser.add_argument("image", type=Path, help="the z64 image that was run")
    args = parser.parse_args(argv)
    image = args.image.read_bytes()
    if image[:4] != Z64_MAGIC:
        parser.error(f"{args.image} is not a big-endian z64 image; convert v64 or n64 first")
    try:
        with args.record.open(encoding="utf-8") as record:
            loads, fetched = read_record(record)
    except ValueError as error:
        parser.error(str(error))
    counts = classify(image, loads, fetched)
    json.dump({"lines": len(fetched), "loads": len(loads), "classes": counts}, sys.stdout)
    print()


if __name__ == "__main__":
    main()
