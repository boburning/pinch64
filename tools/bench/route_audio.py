#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Compare guest audio frames in a preselected span of two completed route reports.

Align at the first picture of the first action in play. Count the next
--fields fields after --skip fields. The first file must be the Exact run.
Only the operator can establish the builds, the action and the span in play.
"""
import argparse
import json
from pathlib import Path
import runpy
import sys

routes = runpy.run_path(str(Path(__file__).with_name("route_compare.py")))
Refusal = routes["Refusal"]
unsigned = routes["unsigned"]
# AI capture drains after each request (pinch64-core/src/m1/ai.rs).
MAX_FRAMES = 0x3fff8 // 4


def digest(audio):
    """Fields common to an AudioDigest and the whole run's summary."""
    if (not isinstance(audio, dict) or type(audio.get("incomplete")) is not bool
            or not routes["matches"](routes["SHA256"], audio.get("pcm_sha256"))):
        raise Refusal("invalid audio digest")
    return unsigned(audio.get("frames"), routes["U64"], "audio frames"), audio["incomplete"]


def rate(batch):
    if not isinstance(batch, dict):
        raise Refusal("invalid audio segment")
    clock = unsigned(batch.get("clock_hz"), routes["U32"], "audio clock")
    divisor = unsigned(batch.get("clocks_per_sample"), 0x4000, "clocks per sample")
    if not clock or not divisor:
        raise Refusal("invalid audio rate")
    return clock, divisor


def capture(row):
    if "audio" not in row:
        raise Refusal("missing request audio")
    audio = row["audio"]
    if audio is None:  # The runner drained no batches.
        return 0, False
    frames, incomplete = digest(audio)
    segments = audio.get("segments")
    if not isinstance(segments, list) or not segments or frames > MAX_FRAMES:
        raise Refusal("invalid audio capture")
    total = 0
    for segment in segments:
        last = rate(segment)
        count = unsigned(segment.get("frames"), MAX_FRAMES, "segment frames")
        if not count:
            raise Refusal("empty audio segment")
        total += count
    if total != frames or last != rate(audio):
        raise Refusal("audio disagrees with its segments")
    return frames, incomplete


def count(report, align, skip, fields):
    route, (anchor,) = routes["measurement"](report, align)
    if (not isinstance(report.get("renderer"), str) or not report["renderer"]
            or type(report.get("expansion_pak")) is not bool
            or type(report.get("render_scale", 1)) is not int
            or report.get("render_scale", 1) not in (1, 2)
            or type(report.get("buffered_eeprom", False)) is not bool):
        raise Refusal("invalid launch settings")
    start = anchor + 1 + skip
    stop = start + fields
    rows = report["fields"]
    if stop > len(rows):
        raise Refusal("not enough requests after alignment")
    for action in route["actions"]:
        if action["status"] == "matched":
            first, last = action["request"], action["last_request"]
            if last >= len(rows) or rows[first]["ticks"] != action["ticks"]:
                raise Refusal("a match disagrees with the recorded requests")
            routes["scanout"](rows[first])
            routes["scanout"](rows[last])
    total = selected = 0
    lost = False
    for request, row in enumerate(rows):
        frames, incomplete = capture(row)
        total += frames
        lost |= incomplete
        if anchor < request < stop and row["outcome"] != "field":
            raise Refusal("missing field between alignment and the end of the span")
        if start <= request < stop:
            if incomplete:
                raise Refusal("incomplete audio in the span")
            selected += frames
    if digest(report.get("audio")) != (total, lost):
        raise Refusal("run audio disagrees with the requests")
    return route, selected


def compare(reference, candidate, align, skip, fields):
    unsigned(skip, routes["U32"], "skip")
    if not unsigned(fields, routes["U32"], "fields"):
        raise Refusal("need at least one field")
    runs = []
    for role, report in (("reference", reference), ("candidate", candidate)):
        try:
            runs.append(count(report, align, skip, fields))
        except Refusal as error:
            raise Refusal(f"{role} report: {error}") from None
    (first, exact), (second, measured) = runs
    # Older v2 reports predate the timing label. Build provenance must
    # still be checked independently, even when the report says Exact.
    if "timing_contract" in reference and reference["timing_contract"] != "exact":
        raise Refusal("the reference timing contract is not Exact")
    for left, right in routes["action_pairs"](first, second):
        # A hold is a fixed number of consecutive requests in the route.
        if left["status"] == right["status"] == "matched":
            if left["last_request"] - left["request"] != right["last_request"] - right["request"]:
                raise Refusal("the reports disagree on a matched action's hold")
    if first["setup"] != second["setup"]:
        raise Refusal("the reports differ in launch settings")
    if not exact:
        raise Refusal("no reference audio frames in the span")
    difference = measured - exact
    # Equal numbers of fields cancel. Do not round at either boundary.
    within = abs(difference) * 100 <= exact
    return {"format": "pinch64-route-audio", "version": 1,
            "verdict": "pass" if within else "fail", "skip": skip, "fields": fields,
            "reference_frames": exact, "candidate_frames": measured, "difference": difference}


class Parser(argparse.ArgumentParser):
    def error(self, message):
        # argparse can quote private arguments on a typo.
        self.print_usage(sys.stderr)
        self.exit(2, "invalid arguments, see --help\n")


def main():
    parser = Parser(description=__doc__, allow_abbrev=False)
    parser.add_argument("--align", required=True, metavar="NAME")
    parser.add_argument("--skip", default="0", metavar="N")
    parser.add_argument("--fields", required=True, metavar="N")
    parser.add_argument("reference", type=Path, metavar="EXACT.json")
    parser.add_argument("candidate", type=Path, metavar="CANDIDATE.json")
    args = parser.parse_args()
    if not all(routes["WINDOW"].fullmatch(value) for value in (args.skip, args.fields)):
        parser.exit(2, "expected decimal field counts without signs or leading zeros\n")
    try:
        result = compare(routes["load"](args.reference), routes["load"](args.candidate),
                         args.align, int(args.skip), int(args.fields))
    except Refusal as error:
        parser.exit(2, f"{error}\n")
    except (MemoryError, RecursionError):
        parser.exit(2, "reports too large or too deep\n")
    print(json.dumps(result, indent=2))
    return 0 if result["verdict"] == "pass" else 1


if __name__ == "__main__":
    sys.exit(main())
