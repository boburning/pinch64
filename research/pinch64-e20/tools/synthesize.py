#!/usr/bin/env python3
"""Build a synthetic code image and generator input from an E20 learning run.

E20 (#4), ROM-only preparation: the learning run (E20_LEARN) records the KSEG0
code pages as the game first ran them, the function starts it called, the
targets of each non-return `jr`, and the pages holding the jump tables those
`jr`s used. This tool lays the pages out linearly in an image (image offset =
0x1000 + KSEG0 offset, so a jump table resolves at its own address), sizes each
function by a static walk, names bound services, and writes the symbol file
N64Recomp reads with `symbols_file_path` + `rom_file_path`.

Overlays: a page the game reloaded with other code has several versions. Each
version index is a plane of the image (offset = 0x1000 + plane * 8 MiB + KSEG0
offset); starts, jump sites and jump-table pages carry the plane they were seen
in, so every plane is generated with its own tables.

`tables` mode reads the generated C and writes the jump tables each function
baked in, so the runtime can include them in its first-entry check.

Nothing here reads symbols or decompilation output: the only inputs are the
learning run and the service bindings found in the ROM (recognize.py).
"""

import argparse
import re
import struct
from pathlib import Path

BASE = 0x80000000
HEADER = 0x1000
PAGE = 0x1000
PLANE = 0x800000


def read_learning(path):
    starts, jumps, pages, data = set(), {}, {}, {}
    lines = Path(path).read_text().splitlines()
    i = 0
    while i < len(lines):
        f = lines[i].split()
        if f[0] == "start":
            starts.add((int(f[1], 16), int(f[2])))
            i += 1
        elif f[0] == "jump":
            jumps.setdefault((int(f[1], 16), int(f[3])), set()).add(int(f[2], 16))
            i += 1
        elif f[0] in ("page", "data"):
            words = [int(w, 16) for l in lines[i + 1 : i + 65] for w in l.split()]
            assert len(words) == 1024, lines[i]
            key = (int(f[1], 16), int(f[2]))
            (pages if f[0] == "page" else data)[key] = words
            i += 65
        else:
            raise SystemExit(f"bad line {lines[i]!r}")
    return starts, jumps, pages, data


def sections_of(pages):
    """Runs of contiguous pages within each plane: (plane, lo, hi)."""
    runs, cur = [], None
    for vram, plane in sorted(pages, key=lambda k: (k[1], k[0])):
        if cur and cur[0] == plane and cur[2] == vram:
            cur[2] += PAGE
        else:
            cur = [plane, vram, vram + PAGE]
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


def offset(plane, vram):
    return HEADER + plane * PLANE + vram - BASE


def build(args):
    starts, jumps, pages, data = read_learning(args.learning)
    names = {}
    for line in Path(args.bindings).read_text().splitlines():
        if line.strip():
            v, n = line.split()
            names[int(v, 16)] = n
    planes = 1 + max(p for _, p in pages)
    size = offset(planes - 1, max(v for v, _ in list(pages) + list(data)) + PAGE)
    image = bytearray(size)
    for (vram, plane), words in list(data.items()) + list(pages.items()):  # code wins
        image[offset(plane, vram) : offset(plane, vram) + PAGE] = struct.pack(">1024I", *words)

    runs = sections_of(pages)
    out = Path(args.out)
    out.mkdir(parents=True, exist_ok=True)
    (out / "image.bin").write_bytes(image)
    toml, total, named = [], 0, 0
    for plane in range(planes):
        def word_at(v, plane=plane):
            return struct.unpack_from(">I", image, offset(plane, v))[0]

        prun = [r for r in runs if r[0] == plane]

        def run_of(v):
            return next((r for r in prun if r[1] <= v < r[2]), None)

        pstarts = {v for v, p in starts if p == plane and run_of(v)}
        pjumps = {site: t for (site, p), t in jumps.items() if p == plane}
        while True:  # tail-jump targets in learned code are functions too
            found = set()
            for st in pstarts:
                _, tails = walk(word_at, st, run_of(st)[2], pstarts, pjumps)
                found |= {t for t in tails if run_of(t)}
            if found <= pstarts:
                break
            pstarts |= found
        for _, lo, hi in prun:
            toml += [
                "[[section]]",
                f'name = "code_{lo:08X}_{plane}"',
                f"rom = 0x{offset(plane, lo):08X}",
                f"vram = 0x{lo:08X}",
                f"size = 0x{hi - lo:X}",
                "functions = [",
            ]
            for st in sorted(x for x in pstarts if lo <= x < hi):
                end, _ = walk(word_at, st, hi, pstarts, pjumps)
                name = names.get(st) if plane == 0 else None
                named += name is not None
                name = name or (f"func_{st:08X}" if plane == 0 else f"func_{st:08X}_{plane}")
                toml.append(f'    {{ name = "{name}", vram = 0x{st:08X}, size = 0x{end - st:X} }},')
                total += 1
            toml += ["]", ""]
    (out / "symbols.toml").write_text("\n".join(toml))
    print(f"planes {planes} sections {len(runs)} functions {total} named_services {named} "
          f"code_pages {len(pages)} data_pages {len(data)} jump_sites {len(jumps)}")


def tables(args):
    """Jump tables baked into generated functions: 'ROM TABLE ENTRIES'."""
    roms, section = {}, None
    for line in Path(args.symbols).read_text().splitlines():
        m = re.match(r"rom = 0x([0-9A-F]+)", line)
        if m:
            section_rom = int(m.group(1), 16)
        m = re.match(r"vram = 0x([0-9A-F]+)", line)
        if m:
            section = int(m.group(1), 16)
        m = re.match(r'\s+\{ name = "(\w+)", vram = 0x([0-9A-F]+)', line)
        if m:
            roms[m.group(1)] = section_rom + int(m.group(2), 16) - section
    rows = []
    for c in sorted(Path(args.funcs).glob("funcs_*.c")):
        func, cases = None, 0
        for line in c.read_text().splitlines():
            m = re.match(r"RECOMP_FUNC void (\w+)\(", line)
            if m:
                func = m.group(1)
            if re.match(r"\s+case \d+: goto", line):
                cases += 1
            m = re.search(r"switch_error\(__func__, 0x([0-9A-F]+), 0x([0-9A-F]+)\)", line)
            if m:
                rows.append(f"{roms[func]:08X} {m.group(2)} {cases}")
                cases = 0
    Path(args.out).write_text("".join(r + "\n" for r in rows))
    print(f"jump tables {len(rows)}")


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    sub = ap.add_subparsers(dest="mode", required=True)
    b = sub.add_parser("build")
    b.add_argument("learning")
    b.add_argument("bindings", help="'vram name' lines from recognize.py")
    b.add_argument("out", help="output directory")
    t = sub.add_parser("tables")
    t.add_argument("symbols")
    t.add_argument("funcs")
    t.add_argument("out")
    args = ap.parse_args()
    build(args) if args.mode == "build" else tables(args)


if __name__ == "__main__":
    main()
