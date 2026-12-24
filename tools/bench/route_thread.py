#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Measure emulation-thread CPU per field in a completed route.

Use the v2 report and the raw PINCH64_FIELD_CPU stderr of the same research
run. Select the first action in play, skip and field count before measuring.
The log has no run ID. Verify its provenance and host clocks separately.
"""
import io
import json
from pathlib import Path
import runpy
import sys

routes = runpy.run_path(str(Path(__file__).with_name("route_compare.py")))
Refusal = routes["Refusal"]
I64 = 2**63 - 1


def sample(line):
    """The eleven decimal columns of report_field_cpu at f92b2b5b."""
    # Bound the split and conversion even on a long unrelated diagnostic.
    if len(line) > 240 or not line.endswith(b"\n"):
        raise Refusal("oversize or truncated fieldcpu record")
    tag, *parts = line[:-1].split(b" ")
    if tag != b"fieldcpu" or len(parts) != 11:
        raise Refusal("invalid fieldcpu record")
    try:
        values = [int(part) for part in parts]
    except ValueError:
        raise Refusal("invalid fieldcpu number") from None
    if any(str(value).encode() != part for part, value in zip(parts, values)):
        raise Refusal("invalid fieldcpu spelling")
    cpu, elapsed, graphics, syncs, other, *later = values
    if not (0 < cpu <= I64 and 0 < elapsed <= I64 and -I64 - 1 <= other <= I64):
        raise Refusal("invalid fieldcpu clock")
    # The process and thread clocks are sampled separately. Their difference
    # (column five) need not advance and cannot identify helper threads.
    counters = [graphics, syncs, *later]
    if any(not 0 <= value <= routes["U64"] for value in counters):
        raise Refusal("invalid fieldcpu counter")
    return cpu, elapsed, counters


def measure(report, log, align, skip, fields):
    _, start, stop = routes["play_window"](report, align, skip, fields)
    requests = len(report["fields"])
    count = 0
    for line in io.BytesIO(log):
        if b"fieldcpu" not in line:
            continue
        cpu, elapsed, counters = sample(line)
        if count:
            if cpu <= previous_cpu or elapsed <= previous_elapsed:
                raise Refusal("fieldcpu clocks must advance")
            if any(new < old for new, old in zip(counters, previous_counters)):
                raise Refusal("fieldcpu counter went backwards")
        previous_cpu, previous_elapsed, previous_counters = cpu, elapsed, counters
        count += 1
        # Each row is cumulative through this request. After 'start'
        # requests we have the baseline just before the first field counted.
        if count == start:
            base_cpu, base_elapsed = cpu, elapsed
        if count == stop:
            thread_ns, elapsed_ns = cpu - base_cpu, elapsed - base_elapsed
    if count != requests:
        raise Refusal("need one fieldcpu record per request")
    return {"format": "pinch64-route-thread", "version": 1, "skip": skip, "fields": fields,
            "thread_cpu_ns": thread_ns, "monotonic_ns": elapsed_ns,
            "cpu_exceeds_monotonic": thread_ns > elapsed_ns,
            "thread_cpu_ns_per_field": (2 * thread_ns + fields) // (2 * fields)}


def main():
    parser = routes["PrivateParser"](description=__doc__, allow_abbrev=False)
    parser.add_argument("--align", required=True, metavar="NAME")
    parser.add_argument("--skip", default="0", metavar="N")
    parser.add_argument("--fields", required=True, metavar="N")
    parser.add_argument("report", type=Path, metavar="RUN.json")
    parser.add_argument("log", type=Path, metavar="RUN.stderr")
    args = parser.parse_args()
    if not all(routes["WINDOW"].fullmatch(value) for value in (args.skip, args.fields)):
        parser.exit(2, "expected decimal field counts without signs or leading zeros\n")
    try:
        result = measure(routes["load"](args.report), routes["read_bytes"](args.log),
                         args.align, int(args.skip), int(args.fields))
    except Refusal as error:
        parser.exit(2, f"{error}\n")
    except (MemoryError, RecursionError):
        parser.exit(2, "input too large or too deep\n")
    print(json.dumps(result, indent=2))


if __name__ == "__main__":
    main()
