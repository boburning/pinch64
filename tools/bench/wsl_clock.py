#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Collect opt-in WSL clock evidence around one existing timed command.

This is clock agreement evidence, not a measurement of player pace or a
correction of its clock. The command's output is unchanged; a separate
new JSON file holds only clock marks, bounds, tolerance and verdict.
"""
import argparse
from fractions import Fraction
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import time

FORMAT = "pinch64-wsl-clock-evidence"
VERSION = 1
NANO = 1_000_000_000
MAX_COUNTER = 2**63 - 1
# Each native sample uses a fresh process; startup and exit overhead
# widen the corresponding Linux brackets, not the command interval.
POWERSHELL = r"""
if ($env:OS -ne 'Windows_NT' -or ![System.Diagnostics.Stopwatch]::IsHighResolution) { exit 2 }
$culture = [System.Globalization.CultureInfo]::InvariantCulture
$frequency = [System.Diagnostics.Stopwatch]::Frequency
$ticks = [System.Diagnostics.Stopwatch]::GetTimestamp()
[Console]::WriteLine($frequency.ToString($culture) + ' ' + $ticks.ToString($culture))
"""


class Invalid(ValueError):
    """A reason that contains no command, path or native diagnostic."""


class Parser(argparse.ArgumentParser):
    def error(self, message):
        self.exit(2, "invalid arguments, see --help\n")


def tolerance_of(text):
    if not isinstance(text, str) or not re.fullmatch(r"(?:0|[1-9][0-9]?)(?:\.[0-9]{1,6})?", text):
        raise Invalid("choose an explicit tolerance percent from 0 to below 100")
    return Fraction(text)


def linux_mark():
    # MONOTONIC brackets RAW so the two work-clock bounds describe one
    # common raw-to-raw interval, not slightly different intervals.
    try:
        before = time.clock_gettime_ns(time.CLOCK_MONOTONIC)
        raw = time.clock_gettime_ns(time.CLOCK_MONOTONIC_RAW)
        after = time.clock_gettime_ns(time.CLOCK_MONOTONIC)
    except (AttributeError, OSError):
        raise Invalid("Linux monotonic and monotonic raw clocks are unavailable") from None
    return {"monotonic_before_ns": before, "raw_ns": raw, "monotonic_after_ns": after}


def qpc_sample():
    before = linux_mark()
    try:
        done = subprocess.run(["powershell.exe", "-NoLogo", "-NoProfile", "-NonInteractive",
                               "-Command", POWERSHELL], capture_output=True, check=False,
                              timeout=15, encoding="ascii")
    except (OSError, subprocess.TimeoutExpired, UnicodeError):
        raise Invalid("could not read native Windows QPC") from None
    after = linux_mark()
    line = done.stdout.strip()
    if done.returncode or not re.fullmatch(r"[0-9]{1,19} [0-9]{1,19}", line):
        raise Invalid("could not read native Windows QPC")
    frequency, ticks = map(int, line.split())
    if not 0 < frequency <= MAX_COUNTER or not 0 <= ticks <= MAX_COUNTER:
        raise Invalid("invalid native QPC frequency or counter")
    return {"before": before, "after": after, "qpc_hz": frequency, "qpc_ticks": ticks}


def interval(lower, upper):
    # Widen for integer endpoint quantization (one unit per endpoint).
    lower, upper = lower - 2, upper + 2
    if not 0 < lower <= upper:
        raise Invalid("nonpositive or unordered elapsed bounds")
    return [lower, upper]


def ratio(numerator, denominator, tolerance, multiplier=Fraction(1)):
    lower = 100 * multiplier * Fraction(numerator[0], denominator[1])
    upper = 100 * multiplier * Fraction(numerator[1], denominator[0])
    band_low, band_high = 100 - tolerance, 100 + tolerance
    if band_low <= lower <= upper <= band_high:
        verdict = "agree"
    elif upper < band_low or lower > band_high:
        verdict = "disagree"
    else:
        verdict = "uncertain"
    # Exact fractions avoid rounded endpoints crossing a claim's tolerance.
    return {"lower_percent": str(lower), "upper_percent": str(upper), "verdict": verdict}


def analyse(before, work, after, tolerance):
    first, last = before["qpc_ticks"], after["qpc_ticks"]
    frequency = before["qpc_hz"]
    if (any(type(x) is not int for x in (first, last, frequency, after["qpc_hz"]))
            or not 0 < frequency <= MAX_COUNTER or frequency != after["qpc_hz"]
            or not 0 <= first < last <= MAX_COUNTER):
        raise Invalid("invalid or changed native QPC frequency or counter")
    # Every Linux mark is ordered, including the actual workload enclosed
    # by the native samples. Do not silently take an absolute difference.
    marks = (before["before"], before["after"], work["before"], work["after"],
             after["before"], after["after"])
    raw = [mark["raw_ns"] for mark in marks]
    mono = [mark[name] for mark in marks for name in ("monotonic_before_ns", "monotonic_after_ns")]
    if any(type(x) is not int or x < 0 for x in raw + mono) or raw != sorted(raw) or mono != sorted(mono):
        raise Invalid("Linux clock marks are negative or backward")
    first_before, first_after, work_before, work_after, last_before, last_after = marks
    qpc = interval(last - first, last - first)
    # At each QPC sample, use the closest available per-clock Linux bounds.
    monotonic = interval(last_before["monotonic_after_ns"] - first_after["monotonic_before_ns"],
                         last_after["monotonic_before_ns"] - first_before["monotonic_after_ns"])
    monotonic_raw = interval(last_before["raw_ns"] - first_after["raw_ns"],
                             last_after["raw_ns"] - first_before["raw_ns"])
    # Both work-clock bounds are for the exact same interval between the
    # two RAW reads, which encloses the command and its launch/exit costs.
    work_mono = interval(work_after["monotonic_before_ns"] - work_before["monotonic_after_ns"],
                         work_after["monotonic_after_ns"] - work_before["monotonic_before_ns"])
    raw_delta = work_after["raw_ns"] - work_before["raw_ns"]
    work_raw = interval(raw_delta, raw_delta)
    scale = Fraction(frequency, NANO)
    ratios = {"monotonic_to_qpc": ratio(monotonic, qpc, tolerance, scale),
              "raw_to_qpc": ratio(monotonic_raw, qpc, tolerance, scale),
              "work_monotonic_to_raw": ratio(work_mono, work_raw, tolerance)}
    verdicts = {value["verdict"] for value in ratios.values()}
    verdict = "disagree" if "disagree" in verdicts else "uncertain" if "uncertain" in verdicts else "agree"
    return {"elapsed_bounds": {"qpc_ticks": qpc, "monotonic_ns": monotonic,
                               "raw_ns": monotonic_raw, "work_monotonic_ns": work_mono,
                               "work_raw_ns": work_raw}, "ratios": ratios, "verdict": verdict}


def collect(command, tolerance_text):
    report = {"format": FORMAT, "version": VERSION, "tolerance_percent": tolerance_text,
              "before": None, "work": None, "after": None, "verdict": "invalid"}
    try:
        tolerance = tolerance_of(tolerance_text)
        report["before"] = qpc_sample()
        start = linux_mark()
        try:
            done = subprocess.run(command, check=False)
        except OSError:
            raise Invalid("could not launch the timed command") from None
        report["work"] = {"before": start, "after": None, "exit_status": done.returncode}
        report["work"]["after"] = linux_mark()
        report["after"] = qpc_sample()
        report.update(analyse(report["before"], report["work"], report["after"], tolerance))
        if done.returncode:
            raise Invalid("the timed command did not complete successfully")
    except Invalid as error:
        report.update(verdict="invalid", reason=str(error))
    return report


def main():
    parser = Parser(description=__doc__, allow_abbrev=False)
    parser.add_argument("--tolerance-percent", required=True, metavar="PERCENT",
                        help="claim-specific maximum clock disagreement, chosen before the interval")
    parser.add_argument("--out", type=Path, required=True, metavar="JSON",
                        help="new private clock-evidence file")
    parser.add_argument("command", nargs=argparse.REMAINDER, help="existing timed command after --")
    args = parser.parse_args()
    command = args.command[1:] if args.command[:1] == ["--"] else args.command
    if not command:
        parser.exit(2, "give the timed command after --\n")
    try:
        tolerance_of(args.tolerance_percent)
        # Refuse an existing file before starting the command. A killed
        # collection can leave an empty/partial JSON, never a verdict.
        with os.fdopen(os.open(args.out, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600), "w") as output:
            report = collect(command, args.tolerance_percent)
            json.dump(report, output, indent=2)
            output.write("\n")
    except Invalid as error:
        parser.exit(2, f"{error}\n")
    except OSError:
        parser.exit(2, "could not create or write the clock-evidence file\n")
    except KeyboardInterrupt:
        parser.exit(2, "clock evidence interrupted\n")
    return {"agree": 0, "disagree": 1, "invalid": 2, "uncertain": 3}[report["verdict"]]


if __name__ == "__main__":
    sys.exit(main())
