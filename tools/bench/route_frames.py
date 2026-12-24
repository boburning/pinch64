#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Count flips to a different picture between two preselected route actions.

Read one cartridge run report, never a game or a route file. Report counts
only. The run's provenance and independent picture review are separate checks.
"""
import argparse
from collections import Counter
import json
from pathlib import Path
import re
import runpy
import sys

# The same bounded v2 input and action checks as the named-action comparison.
routes = runpy.run_path(str(Path(__file__).with_name("route_compare.py")))
Refusal = routes["Refusal"]
unsigned = routes["unsigned"]
matches = routes["matches"]
WORD = re.compile("0x[0-9A-F]{8}")
GUEST_HZ = 93_750_000  # CPU PClock, pinch64-core/src/m1.rs.


def span(report, start, end):
    """Return the zero-based requests of the first pictures in the two matches."""
    route = routes["route_of"](report)
    if route["status"] != "completed" or "halt" not in report or report["halt"] is not None:
        raise Refusal("need a completed route without a halt")
    rows = report.get("fields")
    budget = unsigned(report.get("requested_fields"), routes["U32"], "field budget")
    # A route can end before its request budget.
    if not isinstance(rows, list) or not 0 < len(rows) <= budget:
        raise Refusal("invalid field count")
    previous = -1
    for index, row in enumerate(rows, 1):
        if (not isinstance(row, dict) or type(row.get("index")) is not int
                or row["index"] != index or row.get("outcome") not in ("field", "no_field")):
            raise Refusal("missing or invalid request")
        ticks = unsigned(row.get("ticks"), routes["U64"], "guest ticks")
        if ticks <= previous:
            raise Refusal("guest ticks must advance")
        previous = ticks

    actions = {action["name"]: action for action in route["actions"]}

    def endpoint(name):
        action = actions.get(name)
        if action is None or action["status"] != "matched":
            raise Refusal("both actions must have matched")
        first, last = action["request"], action["last_request"]
        if first == action["armed_request"]:
            raise Refusal("an endpoint matched at arming")
        if last >= len(rows) or rows[first]["ticks"] != action["ticks"]:
            raise Refusal("a match disagrees with the recorded requests")
        for index in range(first, last + 1):
            scanout(rows[index])
        return first

    first, last = endpoint(start), endpoint(end)
    if first >= last:
        raise Refusal("the start action must match before the end action")
    return first, last


def scanout(row):
    image = row.get("scanout")
    if (row["outcome"] != "field" or not isinstance(image, dict)
            or image.get("capture_stage") != "renderer_scanout"
            or not matches(routes["SHA256"], image.get("rgb_sha256"))
            or any(type(image.get(side)) is not int or not 0 < image[side] <= 65535
                   for side in ("width", "height"))):
        raise Refusal("need each field's own RGB8 renderer scanout")
    return image


def source_extent(window, scale, divisor):
    """Number of source pixels through the last nominal sample, including offset."""
    if window & ~0x03FF03FF or scale & ~0x0FFF0FFF:
        raise Refusal("invalid VI window or scale")
    # A vertical window is in half-lines. Round a partial line up, so a
    # narrow separation cannot qualify two overlapping buffers.
    count = ((window & 1023) - (window >> 16) + divisor - 1) // divisor
    step = scale & 4095
    if count <= 0 or step == 0:
        raise Refusal("empty VI window or scale")
    return 1 + ((scale >> 16) + (count - 1) * step) // 1024


def source(row, memory):
    """Return the stable mode, buffer origin and nominal size in whole strides."""
    probe = row.get("vi_memory")
    if not isinstance(probe, dict):
        raise Refusal("missing VI probe, record with --vi-memory 1")
    words = probe.get("registers")
    if (not isinstance(words, list) or len(words) != 14
            or not all(matches(WORD, word) for word in words)
            or probe.get("physical") != words[1]
            or not matches(routes["SHA256"], probe.get("sha256"))):
        raise Refusal("invalid VI probe")
    vi = tuple(int(word, 16) for word in words)
    control, origin, width = vi[:3]
    # A still image can alternate between two fields, or receive different
    # gamma noise at every scanout. The digests cannot distinguish that.
    if control & 4:
        raise Refusal("VI gamma dither makes the pictures ambiguous")
    if control & 64 or vi[6] % 2 == 0:
        raise Refusal("interlaced fields cannot be counted as frames")
    if (control > 0x1FFFF or (control & 3) not in (2, 3) or not 0 < width <= 4095
            or not 3 <= vi[6] <= 1021 or vi[4] > 1023 or vi[10] >> 17 >= (vi[6] + 1) // 2):
        raise Refusal("need an active 16-bit or 32-bit VI source")
    # As in the host's readback check, exclude negative starts.
    # VideoInterface::decode_vi_registers moves the source offset when it
    # clips the top or left, without shortening the vertical sample count.
    left, top, bottom = (128, 44, 620) if vi[6] > 550 else (108, 34, 514)
    x, y = vi[9] >> 16, vi[10] >> 16
    if not (left <= x < left + 640 and top <= y < bottom and (vi[10] & 1023) >= y + 2):
        raise Refusal("clipped VI start or empty scanout window")
    size = 2 if (control & 3) == 2 else 4
    columns = source_extent(vi[9], vi[12], 1)
    lines = source_extent(vi[10], vi[13], 2)
    length = unsigned(probe.get("length"), memory, "VI probe length")
    extent = lines * width * size
    if (not length or columns > width or not origin or origin % size
            or origin + max(length, extent) > memory):
        raise Refusal("invalid VI source range")
    # Ignore the interrupt setting and current line, but keep field parity.
    return (control, width, vi[4] & 1, vi[5:]), origin, extent


def measure(report, start, end):
    first, last = span(report, start, end)
    scale = report.get("render_scale", 1)
    if (not isinstance(report.get("renderer"), str) or not report["renderer"]
            or type(scale) is not int or scale != 1 or type(report.get("expansion_pak")) is not bool):
        raise Refusal("need a native-scale rendered run with known memory size")
    memory = (8 if report["expansion_pak"] else 4) << 20
    rows = report["fields"]
    seed = rows[first]["ticks"]
    ticks = rows[last]["ticks"] - seed
    seconds, tail = divmod(ticks, GUEST_HZ)
    origins = set()
    flips = frames = in_place = 0
    per_second = Counter()
    for request in range(first, last + 1):
        row = rows[request]
        image = scanout(row)
        mode, origin, extent = source(row, memory)
        origins.add(origin)
        geometry = (mode, image["width"], image["height"])
        rgb = image["rgb_sha256"]
        if request == first:
            initial = geometry
        elif geometry != initial:
            raise Refusal("VI mode or scanout dimensions changed")
        elif origin != previous_origin:
            flips += 1
            if rgb != previous_rgb:
                frames += 1
                # (start, end] also applies to each complete guest second.
                per_second[(row["ticks"] - seed - 1) // GUEST_HZ] += 1
        elif rgb != previous_rgb:
            in_place += 1
        previous_origin, previous_rgb = origin, rgb

    # Even a nonconsecutive pair of origins can refer to one scrolling image.
    ordered = sorted(origins)
    if any(b - a < extent for a, b in zip(ordered, ordered[1:])):
        raise Refusal("overlapping VI source buffers")

    # Count empty seconds too. Never allocate an array sized by reported ticks.
    tail_frames = per_second.pop(seconds, 0)
    histogram = Counter(per_second.values())
    if seconds > len(per_second):
        histogram[0] = seconds - len(per_second)
    peak = max(histogram.values(), default=0)
    modes = [n for n, count in histogram.items() if count == peak]
    return {
        "format": "pinch64-route-frames", "version": 1,
        "guest_ticks": ticks, "ticks_per_second": GUEST_HZ, "fields": last - first,
        "flips": flips, "in_place_changes": in_place, "frames": frames,
        "frames_per_guest_second": frames * GUEST_HZ / ticks,
        "whole_seconds": seconds,
        "histogram": [{"frames": n, "seconds": histogram[n]} for n in sorted(histogram)],
        "mode": modes[0] if len(modes) == 1 else None,
        "tail_ticks": tail, "tail_frames": tail_frames,
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0], allow_abbrev=False)
    parser.add_argument("--start", required=True, metavar="NAME", help="first action, seed only")
    parser.add_argument("--end", required=True, metavar="NAME", help="last action, included")
    parser.add_argument("report", type=Path, metavar="RUN.json")
    args = parser.parse_args()
    try:
        result = measure(routes["load"](args.report), args.start, args.end)
    except Refusal as error:
        parser.error(str(error))
    except (MemoryError, RecursionError):
        parser.error("report too large or too deep")
    print(json.dumps(result, indent=2))


if __name__ == "__main__":
    main()
