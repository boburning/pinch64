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
scanout = routes["scanout"]
WORD = re.compile("0x[0-9A-F]{8}")
GUEST_HZ = 93_750_000  # CPU PClock, pinch64-core/src/m1.rs.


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


def source(row, memory, dither):
    """Return the stable mode, the buffer origin and the nominal size in bytes.

    The size is whole strides through the last sampled row, and one pixel
    more where a row ends one sample past the stride. `dither` says whether
    the renderer adds the gamma dither noise that VI_CTRL bit 2 asks for.
    """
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
    # Gamma dither gives a still image different noise at every scanout, so
    # its digests never repeat and every flip would count as a frame.
    if control & 4 and dither:
        raise Refusal("VI gamma dither: record with --no-vi-gamma-dither")
    # A still image can alternate between two fields. The digests cannot
    # distinguish that.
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
    # A row may end one sample past the stride, as a half-pixel step over an
    # odd window does: that sample is the next row's first pixel and, on the
    # last row, the pixel after the whole strides.
    extent = (lines * width + max(columns - width, 0)) * size
    if (not length or columns > width + 1 or not origin or origin % size
            or origin + max(length, extent) > memory):
        raise Refusal("invalid VI source range")
    # Ignore the interrupt setting and current line, but keep field parity.
    return (control, width, vi[4] & 1, vi[5:]), origin, extent


def measure(report, start, end):
    _, (first, last) = routes["measurement"](report, start, end)
    if first >= last:
        raise Refusal("the start action must match before the end action")
    scale = report.get("render_scale", 1)
    if (not isinstance(report.get("renderer"), str) or not report["renderer"]
            or type(scale) is not int or scale != 1 or type(report.get("expansion_pak")) is not bool):
        raise Refusal("need a native-scale rendered run with known memory size")
    # `cartridge run` reports the member only for --no-vi-gamma-dither, and
    # then as false: the scanouts have no gamma dither noise.
    dither = report.get("vi_gamma_dither", True)
    if "vi_gamma_dither" in report and dither is not False:
        raise Refusal("invalid VI gamma dither setting")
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
        mode, origin, extent = source(row, memory, dither)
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
        # False for a run recorded with --no-vi-gamma-dither.
        "vi_gamma_dither": dither,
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
