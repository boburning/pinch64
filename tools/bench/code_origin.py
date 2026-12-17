#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Classify the lines of a `cartridge run --code-record` file by where their code came from.

Each fetched line is compared with the canonical z64 image that was run:

- `loaded_verbatim`: the latest earlier cartridge load that covers the whole
  line copied these exact bytes from the image.
- `loaded_then_changed`: such a load covers the line, but the fetched bytes
  differ from what it copied, so something rewrote them (relocation,
  decompression in place, patching).
- `image_elsewhere`: no load covers the line, but the bytes appear somewhere
  in the image.
- `not_in_image`: no load covers the line and the bytes are not in the image,
  so the CPU or another device produced them.

Loads whose source is outside the image (save chips, other cartridge-bus
devices) and lines only partly covered by a load count as not covered.
The output is JSON counts only, so it can be shared without game content.
"""
import argparse
import bisect
import json
from pathlib import Path
import sys

CARTRIDGE_ROM = 0x1000_0000
LINE_BYTES = 32
CLASSES = ("loaded_verbatim", "loaded_then_changed", "image_elsewhere", "not_in_image")


def read_record(lines):
    loads, fetched = [], []
    for number, text in enumerate(lines, 1):
        entry = json.loads(text)
        if "load" in entry:
            load = entry["load"]
            loads.append((load["ticks"], int(load["cartridge"], 16), int(load["dram"], 16),
                          load["length"]))
        elif "line" in entry:
            line = entry["line"]
            data = bytes.fromhex(line["bytes"])
            if len(data) != LINE_BYTES:
                raise ValueError(f"line {number}: a code line holds {LINE_BYTES} bytes")
            fetched.append((line["ticks"], int(line["physical"], 16), data))
        else:
            raise ValueError(f"line {number}: neither a load nor a line")
    return loads, fetched


def classify(image, loads, fetched):
    loads = sorted(loads, key=lambda load: load[0])
    starts = [load[0] for load in loads]
    counts = dict.fromkeys(CLASSES, 0)
    for ticks, physical, data in fetched:
        source = None
        # The latest load at or before the fetch that covers the whole line.
        for index in range(bisect.bisect_right(starts, ticks) - 1, -1, -1):
            _, cartridge, dram, length = loads[index]
            offset = cartridge - CARTRIDGE_ROM
            if (dram <= physical and physical + LINE_BYTES <= dram + length
                    and 0 <= offset and offset + length <= len(image)):
                source = offset + physical - dram
                break
        if source is not None:
            same = image[source:source + LINE_BYTES] == data
            counts["loaded_verbatim" if same else "loaded_then_changed"] += 1
        else:
            counts["image_elsewhere" if image.find(data) >= 0 else "not_in_image"] += 1
    return counts


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("record", type=Path, help="a --code-record JSON-lines file")
    parser.add_argument("image", type=Path, help="the canonical z64 image that was run")
    args = parser.parse_args(argv)
    with args.record.open() as record:
        loads, fetched = read_record(record)
    counts = classify(args.image.read_bytes(), loads, fetched)
    json.dump({"lines": len(fetched), "loads": len(loads), "classes": counts}, sys.stdout)
    print()


if __name__ == "__main__":
    main()
