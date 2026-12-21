#!/usr/bin/env python3
"""Build a synthetic code image and generator input from an E20 learning run.

E20 (#4), ROM-only preparation: the learning run (E20_LEARN) records the KSEG0
code pages as the game first ran them, the function starts it called, the
targets of each non-return `jr`, and the pages holding the jump tables those
`jr`s used. This tool lays the pages out linearly in an image (image offset =
0x1000 + KSEG0 offset, so a jump table resolves at its own address), sizes each
function by a static walk, names bound services, and writes the symbol file
N64Recomp reads with `symbols_file_path` + `rom_file_path`.

Nothing here reads symbols or decompilation output: the only inputs are the
learning run and the service bindings found in the ROM (recognize.py).
"""

import argparse
import struct
from pathlib import Path

BASE = 0x80000000
HEADER = 0x1000
PAGE = 0x1000


def read_learning(path):
    starts, jumps, pages, data = set(), {}, {}, {}
    lines = Path(path).read_text().splitlines()
    i = 0
    while i < len(lines):
        f = lines[i].split()
        if f[0] == "start":
            starts.add(int(f[1], 16))
            i += 1
        elif f[0] == "jump":
            jumps.setdefault(int(f[1], 16), set()).add(int(f[2], 16))
            i += 1
        elif f[0] in ("page", "data"):
            words = [int(w, 16) for l in lines[i + 1 : i + 65] for w in l.split()]
            assert len(words) == 1024, lines[i]
            vram = int(f[1], 16)
            if f[0] == "page":
                if int(f[2]) != 0:
                    raise SystemExit(f"page {vram:08X} has more than one version: not handled")
                pages[vram] = words
            else:
                data[vram] = words
            i += 65
        else:
            raise SystemExit(f"bad line {lines[i]!r}")
    return starts, jumps, pages, data


def sections_of(pages):
    runs, cur = [], None
    for vram in sorted(pages):
        if cur and cur[1] == vram:
            cur[1] += PAGE
        else:
            cur = [vram, vram + PAGE]
            runs.append(cur)
    return runs


def walk(word_at, start, end_limit, starts, jumps):
    """Return (end, tail_targets) for the function at `start`."""
    pc, reach, tails = start, start, set()
    while pc < end_limit:
        if pc != start and pc in starts and pc > reach:
            return pc, tails
        w = word_at(pc)
        op, rs, rt = w >> 26, (w >> 21) & 31, (w >> 16) & 31
        ends = False
        if op == 0 and (w & 0x3F) == 0x08:  # jr
            if rs == 31 or pc not in jumps:
                ends = True
            else:
                reach = max([reach] + [t for t in jumps[pc] if start <= t < end_limit])
        elif op == 2:  # j
            t = (pc & 0xF0000000) | ((w & 0x3FFFFFF) << 2)
            if start <= t < end_limit and (t <= pc or t not in starts):
                reach = max(reach, t)
            else:
                tails.add(t)
            ends = True
        else:
            branch = None
            if op in (4, 5, 6, 7, 20, 21, 22, 23):
                branch = True
            elif op == 1 and rt in (0, 1, 2, 3, 16, 17, 18, 19):
                branch = True
            elif op == 0x11 and rs == 8:  # bc1
                branch = True
            if branch:
                imm = w & 0xFFFF
                t = pc + 4 + ((imm - 0x10000 if imm & 0x8000 else imm) << 2)
                if t > reach and t < end_limit:
                    reach = t
                ends = op == 4 and rs == 0 and rt == 0  # b
        if ends and reach <= pc + 4:
            return pc + 8, tails
        pc += 4
    return end_limit, tails


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("learning")
    ap.add_argument("bindings", help="'vram name' lines from recognize.py")
    ap.add_argument("out", help="output directory")
    args = ap.parse_args()

    starts, jumps, pages, data = read_learning(args.learning)
    names = {}
    for line in Path(args.bindings).read_text().splitlines():
        if line.strip():
            v, n = line.split()
            names[int(v, 16)] = n

    size = max(list(pages) + list(data)) + PAGE - BASE
    image = bytearray(HEADER + size)
    for vram, words in list(data.items()) + list(pages.items()):  # code pages win
        image[HEADER + vram - BASE : HEADER + vram - BASE + PAGE] = struct.pack(">1024I", *words)

    def word_at(v):
        return struct.unpack_from(">I", image, HEADER + v - BASE)[0]

    runs = sections_of(pages)

    def run_of(v):
        return next((r for r in runs if r[0] <= v < r[1]), None)

    starts = {s for s in starts if run_of(s)}
    while True:  # tail-jump targets in learned code are functions too
        found = set()
        for s in starts:
            _, tails = walk(word_at, s, run_of(s)[1], starts, jumps)
            found |= {t for t in tails if run_of(t)}
        if found <= starts:
            break
        starts |= found

    out = Path(args.out)
    out.mkdir(parents=True, exist_ok=True)
    (out / "image.bin").write_bytes(image)
    toml, total = [], 0
    for lo, hi in runs:
        toml += [
            "[[section]]",
            f'name = "code_{lo:08X}"',
            f"rom = 0x{HEADER + lo - BASE:08X}",
            f"vram = 0x{lo:08X}",
            f"size = 0x{hi - lo:X}",
            "functions = [",
        ]
        for s in sorted(x for x in starts if lo <= x < hi):
            end, _ = walk(word_at, s, hi, starts, jumps)
            name = names.get(s, f"func_{s:08X}")
            toml.append(f'    {{ name = "{name}", vram = 0x{s:08X}, size = 0x{end - s:X} }},')
            total += 1
        toml += ["]", ""]
    (out / "symbols.toml").write_text("\n".join(toml))
    named = sum(1 for s in starts if s in names)
    print(f"sections {len(runs)} functions {total} named_services {named} "
          f"code_pages {len(pages)} data_pages {len(data)} jump_sites {len(jumps)}")


if __name__ == "__main__":
    main()
