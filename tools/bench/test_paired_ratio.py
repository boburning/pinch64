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
