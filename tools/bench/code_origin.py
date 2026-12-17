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


def resolve(image, loads, count, physical):
    """The image byte each line byte was loaded from, or None, by the loads before `count`."""
    sources = [None] * LINE_BYTES
    settled = [False] * LINE_BYTES
    remaining = LINE_BYTES
    for index in range(count - 1, -1, -1):
        _, cartridge, dram, length = loads[index]
        length = written(dram, length)
        low, high = max(dram, physical), min(dram + length, physical + LINE_BYTES)
        if low >= high:
            continue
        offset = cartridge - CARTRIDGE_ROM
        in_image = 0 <= offset and offset + length <= len(image) and dram % 8 == 0
        for address in range(low, high):
            position = address - physical
            if settled[position]:
                continue
            settled[position] = True
            remaining -= 1
            if in_image:
                sources[position] = image[offset + address - dram]
        if remaining == 0:
            break
    return sources


def classify(image, loads, fetched):
    loads = sorted(loads, key=lambda load: load[0])
    starts = [load[0] for load in loads]
    counts = dict.fromkeys(CLASSES, 0)
    found = {}
    for ticks, physical, data in fetched:
        if CARTRIDGE_ROM <= physical < CARTRIDGE_ROM_END:
            counts["cartridge_direct"] += 1
            continue
        sources = resolve(image, loads, bisect.bisect_right(starts, ticks), physical)
        loaded = sum(source is not None for source in sources)
        if loaded == LINE_BYTES:
            kind = "loaded_verbatim" if bytes(sources) == data else "loaded_differs"
        elif loaded:
            kind = "partly_loaded"
        else:
            if data not in found:
                found[data] = aligned_find(image, data) >= 0
            kind = "image_elsewhere" if found[data] else "not_in_image"
        counts[kind] += 1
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
