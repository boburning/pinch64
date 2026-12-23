#!/usr/bin/env python3
"""E20 (#4) service recognizer: find libultra entry points from code bytes.

make:  ELF + ROM image -> signature file (private: it holds SDK code bytes).
match: code image + its vram -> "vram name" bind lines for E20_BIND.

A signature is a function's words with relocatable fields masked, so the
same SDK function matches wherever it was linked: J-type targets, LUI
immediates and the immediates of loads, stores and ADDIU off a non-$sp base.
A name matches only if exactly one place in the image matches; ambiguous or
missing names are reported as gaps, never guessed.
"""
import argparse
import hashlib
import json
import struct
import subprocess
import sys

import numpy as np

SP = 29
MIN_WORDS = 3


def mask(word):
    op = word >> 26
    if op in (0x02, 0x03):  # j, jal
        return 0xFC000000
    if op == 0x0F:  # lui: device registers (KSEG1 0xA400xxxx-0xA4FFxxxx) are not relocated
        return 0xFFFFFFFF if 0xA400 <= (word & 0xFFFF) <= 0xA4FF else 0xFFFF0000
    base = (word >> 21) & 31
    if (op == 0x09 or 0x20 <= op <= 0x2F or op in (0x31, 0x35, 0x39, 0x3D)) and base != SP:
        return 0xFFFF0000
    return 0xFFFFFFFF


def words(data):
    return list(struct.unpack(f">{len(data) // 4}I", data[: len(data) // 4 * 4]))


def make(args):
    names = set(open(args.names).read().split())
    out = subprocess.run(["readelf", "-sW", args.elf], capture_output=True, text=True, check=True).stdout
    rom = open(args.rom, "rb").read()
    funcs = []
    for line in out.splitlines():
        p = line.split()
        if len(p) >= 8 and p[3] == "FUNC" and p[6] != "UND":
            funcs.append((int(p[1], 16) & 0xFFFFFFFF, int(p[2]), p[7]))
    starts = sorted({vram for vram, _, _ in funcs})
    sigs = {}
    for vram, size, name in funcs:
        if name not in names:
            continue
        if size == 0:  # assembly functions: up to the next symbol
            later = [s for s in starts if s > vram]
            size = (later[0] - vram) if later else 0
        if size < 4 * MIN_WORDS:
            continue
        start = vram - args.vram + args.rom_offset
        if not 0 <= start < len(rom) - size:
            continue
        w = words(rom[start : start + size])
        # Drop trailing nops (alignment padding).
        while w and w[-1] == 0:
            w.pop()
        sigs[name] = [[x & mask(x), mask(x)] for x in w]
    by_vram = {vram: name for vram, _, name in funcs}
    calls = []
    for name, sig in sigs.items():
        vram = next(v for v, _, n in funcs if n == name)
        start = vram - args.vram + args.rom_offset
        for k, word in enumerate(words(rom[start : start + 4 * len(sig)])):
            if word >> 26 == 0x03:
                callee = by_vram.get((vram & 0xF0000000) | ((word & 0x3FFFFFF) << 2))
                if callee in sigs:
                    calls.append([name, k, callee])
    text = json.dumps(sigs, sort_keys=True)
    open(args.out, "w").write(text)
    open(args.out + ".calls", "w").write(json.dumps(sorted(calls)))
    print(f"{len(sigs)} signatures, sha256 {hashlib.sha256(text.encode()).hexdigest()}", file=sys.stderr)


def match(args):
    sigs = json.load(open(args.signatures))
    data = open(args.image, "rb").read()[args.offset :]
    if args.length:
        data = data[: args.length]
    image = words(data)
    arr = np.array(image, dtype=np.uint32)

    def scan(sig, anchored):
        # Candidates from the first word, then each further word filters them.
        v, m = sig[0]
        hits = np.nonzero((arr[: len(arr) - len(sig) + 1] & m) == v)[0]
        for k, (v, m) in enumerate(sig[1:], 1):
            if not len(hits):
                break
            hits = hits[(arr[hits + k] & m) == v]
        hits = [int(i) for i in hits]
        if anchored:
            # Keep only places whose jal targets are consistent with names
            # already found: a jal to a found function must hit it exactly.
            known = set(found.values())
            keep = []
            for i in hits:
                good = True
                for k in range(len(sig)):
                    word = image[i + k]
                    if word >> 26 == 0x03:
                        target = (args.vram & 0xF0000000) | ((word & 0x3FFFFFF) << 2)
                        expect = sig_targets.get((name_of[id(sig)], k))
                        if expect is not None and found.get(expect) != target:
                            good = False
                if good:
                    keep.append(i)
            hits = keep
        return [args.vram + 4 * i for i in hits]

    sig_targets = {(n, k): t for n, k, t in (tuple(x) for x in json.load(open(args.calls)))} if args.calls else {}
    name_of = {id(sig): name for name, sig in sigs.items()}
    found, ambiguous = {}, []
    for name, sig in sorted(sigs.items()):
        hits = scan(sig, False)
        if len(hits) == 1:
            found[name] = hits[0]
        elif hits:
            ambiguous.append(name)
    gaps = [(n, "missing") for n in sigs if n not in found and n not in ambiguous]
    for name in ambiguous:
        hits = scan(sigs[name], True) if sig_targets else []
        if len(hits) == 1:
            found[name] = hits[0]
        else:
            gaps.append((name, "ambiguous"))
    for name, vram in sorted(found.items(), key=lambda x: x[1]):
        print(f"{vram:08X} {name}")
    for name, why in gaps:
        print(f"gap {name} {why}", file=sys.stderr)
    print(f"{len(found)} found, {len(gaps)} gaps", file=sys.stderr)


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    sub = ap.add_subparsers(dest="cmd", required=True)
    m = sub.add_parser("make")
    m.add_argument("--elf", required=True)
    m.add_argument("--rom", required=True)
    m.add_argument("--names", required=True, help="service names, one per line")
    m.add_argument("--vram", type=lambda x: int(x, 0), required=True)
    m.add_argument("--rom-offset", type=lambda x: int(x, 0), required=True)
    m.add_argument("--out", required=True)
    m.set_defaults(func=make)
    q = sub.add_parser("match")
    q.add_argument("--signatures", required=True)
    q.add_argument("--image", required=True)
    q.add_argument("--offset", type=lambda x: int(x, 0), default=0)
    q.add_argument("--vram", type=lambda x: int(x, 0), required=True)
    q.add_argument("--length", type=lambda x: int(x, 0), default=0)
    q.add_argument("--calls", help="signature call facts: [name, word, callee name]")
    q.set_defaults(func=match)
    args = ap.parse_args()
    args.func(args)


if __name__ == "__main__":
    main()
