#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Compare headless throughput of pinch64 binaries on cartridge images.

Runs `BINARY cartridge run --fields FIELDS [EXTRA...] ROM` for every binary,
alternating binaries within each round so host noise affects them alike.
Reports the best wall time per binary as fields/s and as guest instructions
per second (1,562,500 retired instructions per NTSC field), and checks that
every binary printed the same standard output as the first one.

Usage: bench.py [--fields N] [--runs N] [--arg EXTRA]... ROM BINARY...
Exit status is 1 when any binary's output differs or a run fails.
"""
import argparse
import subprocess
import sys
import time

TICKS_PER_FIELD = 1_562_500  # 93.75 MHz / 60 fields, one retired instruction per tick


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[1])
    parser.add_argument("--fields", type=int, default=120)
    parser.add_argument("--runs", type=int, default=3)
    parser.add_argument("--arg", action="append", default=[], help="extra cartridge run argument")
    parser.add_argument("rom")
    parser.add_argument("binaries", nargs="+")
    args = parser.parse_args()

    best = {binary: float("inf") for binary in args.binaries}
    output = {}
    for _ in range(args.runs):
        for binary in args.binaries:
            command = [binary, "cartridge", "run", "--fields", str(args.fields), *args.arg, args.rom]
            start = time.perf_counter()
            result = subprocess.run(command, capture_output=True, text=True)
            elapsed = time.perf_counter() - start
            if result.returncode != 0:
                sys.exit(f"{binary} failed ({result.returncode}): {result.stderr.strip()}")
            best[binary] = min(best[binary], elapsed)
            output.setdefault(binary, result.stdout)

    reference = output[args.binaries[0]]
    same = True
    for binary in args.binaries:
        rate = args.fields / best[binary]
        matches = output[binary] == reference
        same &= matches
        print(f"{binary}: {rate:.1f} fields/s, {rate * TICKS_PER_FIELD / 1e6:.1f}M instr/s "
              f"(best {best[binary]:.3f} s of {args.runs}); output {'same' if matches else 'DIFFERENT'}")
    sys.exit(0 if same else 1)


if __name__ == "__main__":
    main()
