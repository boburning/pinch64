#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Read paired timing rounds as a ratio with its interval.

The input is a JSON object with a list of rounds. Each round holds one
baseline and one candidate measurement taken together, in the same unit:

    {"rounds": [{"baseline": 5.51, "candidate": 5.84}, ...]}

The ratio is baseline over candidate, so a value above 1 means that the
candidate is cheaper. The summary is the geometric mean of the per-round
ratios with a two-sided 95% t interval, the method of the base runtime gate.

With --threshold the reading is one of three words. "reached" means the whole
interval is at or above the threshold. "not_reached" means the whole interval
is below it. "undecided" means the interval contains the threshold. The words
describe the interval; the rule declared for the experiment decides what
follows from them.

With --control, a second file of rounds in which both sides ran the same
build shows what the host does to an unchanged comparison.

Exit 0 means the rounds were read. Exit 2 means they could not be used. The
exit status never reports whether a threshold was reached.
"""

import argparse
import json
import math
import sys

SCHEMA = 1
MIN_ROUNDS = 3
MAX_ROUNDS = 10_000
MAX_BYTES = 4 * 1024 * 1024

# Two-sided 95% critical values of Student's t for 1 to 30 degrees of freedom.
T_95 = (
    12.706205, 4.302653, 3.182446, 2.776445, 2.570582, 2.446912, 2.364624,
    2.306004, 2.262157, 2.228139, 2.200985, 2.178813, 2.160369, 2.144787,
    2.131450, 2.119905, 2.109816, 2.100922, 2.093024, 2.085963, 2.079614,
    2.073873, 2.068658, 2.063899, 2.059539, 2.055529, 2.051831, 2.048407,
    2.045230, 2.042272,
)
Z_95 = 1.959964


class Unusable(Exception):
    """The input cannot support a reading."""


def t_critical(freedom):
    if freedom < 1:
        raise Unusable("at least two rounds are needed for an interval")
    if freedom <= len(T_95):
        return T_95[freedom - 1]
    z = Z_95
    return (
        z
        + (z**3 + z) / (4 * freedom)
        + (5 * z**5 + 16 * z**3 + 3 * z) / (96 * freedom**2)
        + (3 * z**7 + 19 * z**5 + 17 * z**3 - 15 * z) / (384 * freedom**3)
    )


def positive(value, where):
    if isinstance(value, bool) or not isinstance(value, (int, float)):
        raise Unusable(f"{where} is not a number")
    try:
        number = float(value)
    except OverflowError as error:
        raise Unusable(f"{where} is too large") from error
    if not math.isfinite(number) or number <= 0:
        raise Unusable(f"{where} is not a positive finite number")
    return number


def unique_keys(pairs):
    keys = [key for key, _ in pairs]
    if len(keys) != len(set(keys)):
        raise Unusable("an object repeats a key")
    return dict(pairs)


def no_constant(name):
    raise Unusable(f"{name} is not a finite number")


def load_rounds(path):
    try:
        with open(path, "rb") as handle:
            data = handle.read(MAX_BYTES + 1)
    except OSError as error:
        raise Unusable(f"{path}: {error.strerror}") from error
    if len(data) > MAX_BYTES:
        raise Unusable(f"{path}: larger than {MAX_BYTES} bytes")
    try:
        document = json.loads(data, object_pairs_hook=unique_keys, parse_constant=no_constant)
    except Unusable as error:
        raise Unusable(f"{path}: {error}") from error
    except (ValueError, RecursionError) as error:
        raise Unusable(f"{path}: not JSON") from error
    if not isinstance(document, dict) or not isinstance(document.get("rounds"), list):
        raise Unusable(f"{path}: expected an object with a list named rounds")
    rounds = document["rounds"]
    if not MIN_ROUNDS <= len(rounds) <= MAX_ROUNDS:
        raise Unusable(f"{path}: {len(rounds)} rounds; {MIN_ROUNDS} to {MAX_ROUNDS} are accepted")
    pairs = []
    for index, entry in enumerate(rounds, start=1):
        if not isinstance(entry, dict) or set(entry) != {"baseline", "candidate"}:
            raise Unusable(f"{path}: round {index} needs exactly baseline and candidate")
        pairs.append(
            (
                positive(entry["baseline"], f"{path}: round {index} baseline"),
                positive(entry["candidate"], f"{path}: round {index} candidate"),
            )
        )
    return pairs


def summarize(pairs):
    """Geometric mean of baseline/candidate with its 95% t interval."""
    # Subtracting logarithms keeps an extreme pair finite where a quotient would not be.
    logs = [math.log(baseline) - math.log(candidate) for baseline, candidate in pairs]
    count = len(logs)
    mean = math.fsum(logs) / count
    variance = math.fsum((value - mean) ** 2 for value in logs) / (count - 1)
    half = t_critical(count - 1) * math.sqrt(variance / count)
    try:
        ratios = [math.exp(value) for value in logs]
        bounds = math.exp(mean - half), math.exp(mean + half), math.exp(half)
    except OverflowError as error:
        raise Unusable("the rounds differ by more than a ratio can express") from error
    if min(ratios) == 0.0 or bounds[0] == 0.0:
        raise Unusable("the rounds differ by more than a ratio can express")
    return {
        "rounds": count,
        "ratio": math.exp(mean),
        "low": bounds[0],
        "high": bounds[1],
        "half_width": bounds[2],
        "round_min": min(ratios),
        "round_max": max(ratios),
        "log_sd": math.sqrt(variance),
    }


def read_threshold(summary, threshold):
    if summary["low"] >= threshold:
        reading = "reached"
    elif summary["high"] < threshold:
        reading = "not_reached"
    else:
        reading = "undecided"
    needed = threshold * summary["half_width"]
    if not math.isfinite(needed):
        raise Unusable("the threshold is too large to read against")
    return {
        "threshold": threshold,
        "reading": reading,
        # With this spread and round count, the estimate must be at least this
        # large for the whole interval to clear the threshold.
        "estimate_needed_to_reach": needed,
    }


def rounds_for(summary, half_width):
    """Rounds at which this spread gives an interval no wider than half_width."""
    target = math.log(half_width)
    for count in range(MIN_ROUNDS, MAX_ROUNDS + 1):
        if t_critical(count - 1) * summary["log_sd"] / math.sqrt(count) <= target:
            return count
    return None


def rounded(summary):
    return {
        key: (round(value, 4) if isinstance(value, float) else value)
        for key, value in summary.items()
        if key != "log_sd"
    }


def report(args):
    summary = summarize(load_rounds(args.rounds))
    result = {"schema": SCHEMA, "confidence": 0.95, "comparison": rounded(summary)}
    if args.threshold is not None:
        reading = read_threshold(summary, args.threshold)
        reading["estimate_needed_to_reach"] = round(reading["estimate_needed_to_reach"], 4)
        result["threshold"] = reading
    if args.resolve is not None:
        result["resolve"] = {
            "half_width": args.resolve,
            "rounds_at_this_spread": rounds_for(summary, args.resolve),
        }
    if args.control is not None:
        control = summarize(load_rounds(args.control))
        result["control"] = rounded(control)
        result["control"]["contains_one"] = control["low"] <= 1.0 <= control["high"]
    return result


def ratio_argument(text):
    try:
        value = float(text)
    except ValueError as error:
        raise argparse.ArgumentTypeError("not a number") from error
    if not math.isfinite(value) or value <= 0:
        raise argparse.ArgumentTypeError("must be a positive finite ratio")
    return value


def half_width_argument(text):
    value = ratio_argument(text)
    if value <= 1:
        raise argparse.ArgumentTypeError("must be above 1, such as 1.03")
    return value


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("rounds", help="JSON file of paired rounds")
    parser.add_argument("--threshold", type=ratio_argument, help="ratio to read the interval against")
    parser.add_argument("--control", help="JSON file of rounds with the same build on both sides")
    parser.add_argument(
        "--resolve",
        type=half_width_argument,
        help="report the rounds needed for an interval this narrow, as a factor such as 1.03",
    )
    args = parser.parse_args(argv)
    try:
        text = json.dumps(report(args), indent=2, allow_nan=False)
    except Unusable as error:
        print(f"paired_ratio: {error}", file=sys.stderr)
        return 2
    except ValueError:
        print("paired_ratio: the result is not a finite number", file=sys.stderr)
        return 2
    sys.stdout.write(text + "\n")
    return 0


if __name__ == "__main__":
    sys.exit(main())
