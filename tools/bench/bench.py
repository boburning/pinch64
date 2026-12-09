#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Compare headless throughput of pinch64 builds on one cartridge image.

Runs `BUILD cartridge run --fields FIELDS [EXTRA...] ROM` for every build,
rotating the build order each round so host noise and order affect them
alike. Reports each build's best wall time as fields/s and as guest ticks/s,
from the retired count on the last field line. A tick is one retired
instruction, or one tick skipped while the guest idles. Every run of every
build must print the same standard output as the first build's first run.

Usage: bench.py [--fields N] [--runs N] [--arg=EXTRA]... ROM BUILD...
Pass extra `cartridge run` options in the `--arg=--option` form.
Exit status: 0 when all output matches, 1 when any output differs or a
run fails, 2 for a usage error.
"""
import argparse
import re
import subprocess
import sys
import time

FULL_SPEED_FIELDS = 59.83  # NTSC: 3,094 clocks x 263 lines at 48,681,818 Hz
FIELD_RETIRED = re.compile(r"^Field \d+ \S+ retired (\d+)\b", re.MULTILINE)


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[1])
    parser.add_argument("--fields", type=int, default=120)
    parser.add_argument("--runs", type=int, default=3)
    parser.add_argument("--arg", action="append", default=[], help="extra cartridge run option")
    parser.add_argument("rom")
    parser.add_argument("builds", nargs="+")
    args = parser.parse_args()
    if args.runs < 1 or args.fields < 1:
        parser.error("--runs and --fields must be at least 1")

    count = len(args.builds)
    best = [float("inf")] * count
    outputs = [[] for _ in range(count)]
    for round_index in range(args.runs):
        for offset in range(count):
            index = (round_index + offset) % count
            command = [args.builds[index], "cartridge", "run", "--fields", str(args.fields),
                       *args.arg, args.rom]
            start = time.perf_counter()
            try:
                result = subprocess.run(command, capture_output=True, text=True)
            except OSError as error:
                sys.exit(f"{args.builds[index]} could not start: {error}")
            elapsed = time.perf_counter() - start
            if result.returncode != 0:
                detail = (result.stderr or result.stdout).strip() or "no output"
                sys.exit(f"{args.builds[index]} failed with status {result.returncode}: {detail}")
            best[index] = min(best[index], elapsed)
            outputs[index].append(result.stdout)

    reference = outputs[0][0]
    differs = [any(stdout != reference for stdout in runs) for runs in outputs]
    for index, build in enumerate(args.builds):
        rate = args.fields / best[index]
        retired = FIELD_RETIRED.findall(outputs[index][0])
        ticks = (f"{int(retired[-1]) / best[index] / 1e6:.1f}M guest ticks/s"
                 if retired else "guest ticks/s n/a")
        print(f"{build}: {rate:.1f} fields/s ({rate / FULL_SPEED_FIELDS:.2f}x), {ticks} "
              f"(best {best[index]:.3f} s of {args.runs}); "
              f"output {'DIFFERENT' if differs[index] else 'same'}")
    sys.exit(1 if any(differs) else 0)


if __name__ == "__main__":
    main()
