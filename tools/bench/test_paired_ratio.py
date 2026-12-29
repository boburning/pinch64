# SPDX-License-Identifier: GPL-3.0-or-later
"""Paired rounds read as a ratio with a 95% t interval."""
import json
import math
from pathlib import Path
import runpy
import subprocess
import sys
import tempfile
import unittest

SCRIPT = Path(__file__).with_name("paired_ratio.py")
tool = runpy.run_path(str(SCRIPT))
Unusable = tool["Unusable"]
summarize = tool["summarize"]
read_threshold = tool["read_threshold"]


def pairs(ratios, candidate=100.0):
    return [(candidate * ratio, candidate) for ratio in ratios]


def run(document, *options, control=None):
    with tempfile.TemporaryDirectory() as directory:
        path = Path(directory, "rounds.json")
        path.write_text(document if isinstance(document, str) else json.dumps(document))
        command = [sys.executable, "-I", "-B", str(SCRIPT), str(path), *options]
        if control is not None:
            other = Path(directory, "control.json")
            other.write_text(json.dumps(control))
            command += ["--control", str(other)]
        return subprocess.run(command, capture_output=True, text=True, check=False)


def rounds(ratios):
    return {"rounds": [{"baseline": 100.0 * ratio, "candidate": 100.0} for ratio in ratios]}


class Interval(unittest.TestCase):
    def test_matches_an_independent_calculation(self):
        # Logs are -d, 0, +d: mean 0, sample deviation d, three rounds.
        d = math.log(1.1)
        summary = summarize(pairs([1 / 1.1, 1.0, 1.1]))
        self.assertAlmostEqual(summary["ratio"], 1.0, places=12)
        half = 4.302653 * d / math.sqrt(3)
        self.assertAlmostEqual(summary["high"], math.exp(half), places=6)
        self.assertAlmostEqual(summary["low"], math.exp(-half), places=6)
        self.assertEqual(summary["rounds"], 3)

    def test_reproduces_published_seven_round_intervals(self):
        # Per-round ratios and their published intervals from the time split of #2128.
        published = (
            ([1.135, 1.088, 1.207, 1.146, 1.188, 1.168, 1.145], (1.153, 1.118, 1.190)),
            ([0.830, 0.899, 0.847, 0.815, 0.781, 0.790, 0.821], (0.825, 0.791, 0.862)),
        )
        for ratios, (ratio, low, high) in published:
            summary = summarize(pairs(ratios))
            self.assertAlmostEqual(summary["ratio"], ratio, delta=0.0011)
            self.assertAlmostEqual(summary["low"], low, delta=0.0011)
            self.assertAlmostEqual(summary["high"], high, delta=0.0011)

    def test_critical_values_match_the_published_table(self):
        table = {1: 12.706, 2: 4.303, 3: 3.182, 4: 2.776, 5: 2.571, 6: 2.447, 7: 2.365,
                 8: 2.306, 9: 2.262, 10: 2.228, 12: 2.179, 15: 2.131, 20: 2.086,
                 25: 2.060, 29: 2.045, 30: 2.042}
        for freedom, value in table.items():
            self.assertAlmostEqual(tool["t_critical"](freedom), value, delta=0.0006, msg=freedom)
        values = [tool["t_critical"](freedom) for freedom in range(1, 200)]
        self.assertEqual(values, sorted(values, reverse=True))

    def test_every_critical_value_leaves_five_percent_in_the_tails(self):
        # Integrate Student's density with Simpson's rule, independently of the table.
        def inside(freedom, limit, steps=4000):
            scale = math.exp(math.lgamma((freedom + 1) / 2) - math.lgamma(freedom / 2))
            scale /= math.sqrt(freedom * math.pi)
            density = lambda x: scale * (1 + x * x / freedom) ** (-(freedom + 1) / 2)
            width = limit / steps
            total = density(0.0) + density(limit)
            total += sum((4 if index % 2 else 2) * density(index * width) for index in range(1, steps))
            return 2 * total * width / 3
        for freedom in list(range(1, 41)) + [60, 120, 500]:
            self.assertAlmostEqual(inside(freedom, tool["t_critical"](freedom)), 0.95, delta=2e-5,
                                   msg=freedom)

    def test_reports_the_smallest_and_largest_round(self):
        summary = summarize(pairs([1.04, 0.91, 1.20, 1.07]))
        self.assertAlmostEqual(summary["round_min"], 0.91, places=12)
        self.assertAlmostEqual(summary["round_max"], 1.20, places=12)

    def test_the_half_width_is_the_upper_end_over_the_estimate(self):
        summary = summarize(pairs([1.04, 1.10, 0.99, 1.07, 1.05]))
        self.assertAlmostEqual(summary["half_width"], summary["high"] / summary["ratio"], places=12)
        self.assertAlmostEqual(summary["half_width"], summary["ratio"] / summary["low"], places=12)
        self.assertGreater(summary["half_width"], 1.0)

    def test_is_geometric_and_symmetric_in_direction(self):
        forward = summarize(pairs([1.2, 1.3, 1.25, 1.22]))
        backward = summarize([(c, b) for b, c in pairs([1.2, 1.3, 1.25, 1.22])])
        self.assertAlmostEqual(forward["ratio"] * backward["ratio"], 1.0, places=12)
        self.assertAlmostEqual(forward["low"] * backward["high"], 1.0, places=12)
        self.assertLess(forward["ratio"], (1.2 + 1.3 + 1.25 + 1.22) / 4)

    def test_large_samples_approach_the_normal_value(self):
        self.assertAlmostEqual(tool["t_critical"](30), 2.042272, places=5)
        self.assertAlmostEqual(tool["t_critical"](40), 2.021075, places=4)
        self.assertAlmostEqual(tool["t_critical"](120), 1.979930, places=4)
        self.assertLess(tool["t_critical"](31), tool["t_critical"](30))


class Reading(unittest.TestCase):
    def test_three_readings(self):
        quiet = summarize(pairs([1.10, 1.11, 1.10, 1.12, 1.11]))
        self.assertEqual(read_threshold(quiet, 1.05)["reading"], "reached")
        self.assertEqual(read_threshold(quiet, 1.20)["reading"], "not_reached")
        noisy = summarize(pairs([0.90, 1.10, 0.95, 1.08]))
        self.assertEqual(read_threshold(noisy, 1.02)["reading"], "undecided")

    def test_both_ends_belong_to_the_interval(self):
        interval = {"low": 1.0, "high": 1.05, "half_width": 1.025}
        self.assertEqual(read_threshold(interval, 1.0)["reading"], "reached")
        self.assertEqual(read_threshold(interval, 1.05)["reading"], "undecided")
        self.assertEqual(read_threshold(interval, 1.0500001)["reading"], "not_reached")

    def test_an_interval_that_contains_the_threshold_is_never_a_miss(self):
        # The screen of #2384: an estimate below the mark whose interval still spans it.
        noisy = summarize(pairs([0.93, 1.09, 0.95, 0.98]))
        self.assertLess(noisy["ratio"], 1.02)
        self.assertGreater(noisy["high"], 1.02)
        self.assertEqual(read_threshold(noisy, 1.02)["reading"], "undecided")

    def test_rounding_cannot_admit_a_near_miss(self):
        summary = summarize(pairs([1.10, 1.11, 1.10, 1.12, 1.11]))
        just_above = summary["low"] + 1e-9
        self.assertEqual(read_threshold(summary, just_above)["reading"], "undecided")
        self.assertEqual(round(just_above, 4), round(summary["low"], 4))

    def test_rounds_needed_use_the_t_value_of_each_count(self):
        summary = summarize(pairs([0.97, 1.03, 1.00, 0.98, 1.02]))
        needed = tool["rounds_for"](summary, 1.03)
        spread = summary["log_sd"]
        fits = lambda count: tool["t_critical"](count - 1) * spread / math.sqrt(count) <= math.log(1.03)
        self.assertTrue(fits(needed))
        self.assertFalse(fits(needed - 1))
        normal_only = next(n for n in range(3, 100) if 1.959964 * spread / math.sqrt(n) <= math.log(1.03))
        self.assertGreater(needed, normal_only)

    def test_reports_the_estimate_this_design_needs(self):
        summary = summarize(pairs([0.90, 1.10, 0.95, 1.08]))
        needed = read_threshold(summary, 1.10)["estimate_needed_to_reach"]
        self.assertAlmostEqual(needed, 1.10 * summary["half_width"], places=12)
        self.assertGreater(needed, 1.10)


class Command(unittest.TestCase):
    def test_reports_comparison_threshold_control_and_rounds(self):
        done = run(rounds([1.04, 1.10, 0.99, 1.07, 1.05, 1.02, 1.08]), "--threshold", "1.02",
                   "--resolve", "1.02", control=rounds([1.03, 0.97, 1.01, 0.99]))
        self.assertEqual(done.returncode, 0, done.stderr)
        result = json.loads(done.stdout)
        self.assertEqual(result["schema"], 1)
        self.assertEqual(result["comparison"]["rounds"], 7)
        self.assertEqual(result["threshold"]["reading"], "undecided")
        self.assertTrue(result["control"]["contains_one"])
        self.assertGreater(result["resolve"]["rounds_at_this_spread"], 7)
        self.assertNotIn("log_sd", result["comparison"])

    def test_the_command_reads_the_threshold_before_rounding(self):
        document = rounds([1.10, 1.11, 1.10, 1.12, 1.11])
        low = summarize(pairs([1.10, 1.11, 1.10, 1.12, 1.11]))["low"]
        shown = round(low, 4)
        above = shown if shown > low else shown + 0.0001
        self.assertGreater(above, low)
        result = json.loads(run(document, "--threshold", repr(above)).stdout)
        self.assertEqual(result["threshold"]["reading"], "undecided")
        below = json.loads(run(document, "--threshold", repr(low - 1e-9)).stdout)
        self.assertEqual(below["threshold"]["reading"], "reached")

    def test_refuses_values_a_ratio_cannot_express(self):
        huge = '{"rounds": [' + ",".join(['{"baseline": 1' + "0" * 400 + ', "candidate": 1}'] * 3) + "]}"
        for document in (
            huge,
            '{"rounds": [{"baseline": NaN, "candidate": 1}, {"baseline": 1, "candidate": 1}, {"baseline": 1, "candidate": 1}]}',
            '{"rounds": [{"baseline": Infinity, "candidate": 1}, {"baseline": 1, "candidate": 1}, {"baseline": 1, "candidate": 1}]}',
            '{"rounds": [{"baseline": 1, "baseline": 2, "candidate": 1}, {"baseline": 1, "candidate": 1}, {"baseline": 1, "candidate": 1}]}',
            '{"rounds": [], "rounds": [{"baseline": 1, "candidate": 1}, {"baseline": 1, "candidate": 1}, {"baseline": 1, "candidate": 1}]}',
            '{"rounds": [{"baseline": 1e400, "candidate": 1}, {"baseline": 1, "candidate": 1}, {"baseline": 1, "candidate": 1}]}',
            {"rounds": [{"baseline": 1e300, "candidate": 1e-300}] * 3},
            {"rounds": [{"baseline": 1e-300, "candidate": 1e300}] * 3},
        ):
            done = run(document, "--threshold", "1.02")
            self.assertEqual(done.returncode, 2, str(document)[:60])
            self.assertEqual(done.stdout, "")
            self.assertIn("paired_ratio:", done.stderr)
            self.assertNotIn("Traceback", done.stderr)

    def test_refuses_a_threshold_too_large_to_read_against(self):
        done = run(rounds([1.04, 1.10, 0.99, 1.07]), "--threshold", "1.7e308")
        self.assertEqual(done.returncode, 2)
        self.assertEqual(done.stdout, "")
        self.assertNotIn("Traceback", done.stderr)

    def test_bounds_the_rounds_and_the_file(self):
        one = {"baseline": 1.0, "candidate": 1.0}
        self.assertEqual(run({"rounds": [one] * 10_000}).returncode, 0)
        self.assertEqual(run({"rounds": [one] * 10_001}).returncode, 2)
        padded = json.dumps({"rounds": [one] * 3}) + " " * (4 * 1024 * 1024)
        self.assertEqual(run(padded).returncode, 2)

    def test_a_biased_control_is_shown(self):
        done = run(rounds([1.1, 1.1, 1.1]), control=rounds([1.20, 1.21, 1.19, 1.20]))
        self.assertEqual(done.returncode, 0, done.stderr)
        self.assertFalse(json.loads(done.stdout)["control"]["contains_one"])

    def test_the_exit_status_does_not_report_the_reading(self):
        for ratios in ([1.5, 1.5, 1.51], [0.5, 0.5, 0.51]):
            self.assertEqual(run(rounds(ratios), "--threshold", "1.02").returncode, 0)

    def test_refuses_unusable_rounds(self):
        for document in (
            "not json",
            {"rounds": []},
            {"rounds": [{"baseline": 1, "candidate": 1}] * 2},
            {"rounds": [{"baseline": 1, "candidate": 0}] * 3},
            {"rounds": [{"baseline": 1, "candidate": True}] * 3},
            {"rounds": [{"baseline": 1, "candidate": 1, "note": "x"}] * 3},
            {"rounds": [{"baseline": -1, "candidate": 1}] * 3},
            {"rounds": [[1, 1]] * 3},
            [1, 2, 3],
        ):
            done = run(document, "--threshold", "1.02")
            self.assertEqual(done.returncode, 2, document)
            self.assertEqual(done.stdout, "")
            self.assertIn("paired_ratio:", done.stderr)

    def test_refuses_a_missing_file_and_bad_options(self):
        missing = subprocess.run([sys.executable, "-I", "-B", str(SCRIPT), "/nonexistent/rounds.json"],
                                 capture_output=True, text=True, check=False)
        self.assertEqual(missing.returncode, 2)
        self.assertEqual(run(rounds([1, 1, 1]), "--threshold", "0").returncode, 2)
        self.assertEqual(run(rounds([1, 1, 1]), "--resolve", "1").returncode, 2)

    def test_identical_rounds_give_a_point_interval(self):
        done = run(rounds([1.25, 1.25, 1.25]), "--threshold", "1.25", "--resolve", "1.01")
        result = json.loads(done.stdout)
        self.assertEqual(result["comparison"]["low"], 1.25)
        self.assertEqual(result["threshold"]["reading"], "reached")
        self.assertEqual(result["resolve"]["rounds_at_this_spread"], 3)


if __name__ == "__main__":
    unittest.main()
