#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Write the plan that `pinch64-hybrid cartridge native-build` compiles.

Read a code map in N64Recomp's symbol-file format and the image that its
`rom` offsets refer to: the cartridge image, or one that
`tools/bench/derived_image.py` made. Write one line for each mapped
function: its address and its words, in hexadecimal. A letter after a word
says which bits a relocation of the map leaves open: `h` the low 16, `j` the
low 26 and `x` all of them. Print counts as JSON.

`tools/bench/map_share.py` reads the map, so both take the same map to mean
the same functions. Its opcode rule holds here too: a relocation on an
instruction without that field is ignored.

A plan holds the game's code. Keep that of a private game private.

Exit status: 0 when a plan was written, 2 for usage or an input that cannot
be used.
"""
import json
from pathlib import Path
import runpy
import sys

share = runpy.run_path(
    str(Path(__file__).resolve().parents[3] / "tools" / "bench" / "map_share.py"))
Refusal, RELOCATIONS = share["Refusal"], share["RELOCATIONS"]
LETTERS = {0xFFFF: "h", 0x03FF_FFFF: "j"}


def letter(word, kind):
    """The letter for a relocation of type `kind` on the image word `word`."""
    if kind == "R_MIPS_32":
        return "x"
    if kind is None:
        return ""
    field, opcodes = RELOCATIONS[kind]
    return LETTERS[field] if word >> 26 in opcodes else ""


def plan(sections, image):
    """The lines of the plan, without repeats, and the counts."""
    lines, outside = {}, 0
    for section in sections:
        delta = section["delta"]
        for first, end in section["functions"]:
            if first == end:
                continue
            if delta is None or first + delta < 0 or end + delta > len(image):
                outside += 1
                continue
            words = []
            for pc in range(first, end, 4):
                at = pc + delta
                word = int.from_bytes(image[at:at + 4], "big")
                words.append(f"{word:08x}{letter(word, section['relocs'].get(pc))}")
            lines[f"{first:08x} {','.join(words)}"] = len(words)
    return list(lines), {"functions": len(lines), "words": sum(lines.values()),
                         "outside_image": outside}


def main():
    if len(sys.argv) != 4:
        print("usage: native_plan.py MAP.toml IMAGE PLAN", file=sys.stderr)
        return 2
    try:
        sections = share["map_of"](Path(sys.argv[1]).read_bytes())
        image = share["big_endian"](Path(sys.argv[2]).read_bytes())
        lines, counts = plan(sections, image)
        with open(sys.argv[3], "x", encoding="ascii") as out:
            out.writelines(line + "\n" for line in lines)
    except (OSError, Refusal) as error:
        print(f"native_plan.py: {error}", file=sys.stderr)
        return 2
    print(json.dumps(counts))
    return 0


if __name__ == "__main__":
    sys.exit(main())
