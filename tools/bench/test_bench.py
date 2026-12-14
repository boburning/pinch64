#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Report comparison diagnostics without guest execution or benchmark timing."""

from contextlib import redirect_stdout
import importlib.util
import io
import json
from pathlib import Path
import sys
from types import SimpleNamespace
import unittest
from unittest.mock import patch

SPEC = importlib.util.spec_from_file_location("bench", Path(__file__).with_name("bench.py"))
bench = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(bench)


def report():
    return {
        "format": "pinch64-cartridge-run", "version": 2,
        "requested_fields": 2, "halt": None,
        "fields": [
            {"index": 1, "outcome": "field", "ticks": 100, "audio": {"sha256": "1111"}},
            {"index": 2, "outcome": "field", "ticks": 200, "audio": {"sha256": "2222"}},
        ],
    }


class BenchmarkDiagnostics(unittest.TestCase):
    def run_comparison(self, baseline, candidate):
        completed = [SimpleNamespace(
            returncode=0, stdout=json.dumps(value).encode(), stderr=b"",
        ) for value in (baseline, candidate)]
        stdout = io.StringIO()
        arguments = ["bench.py", "--runs", "1", "--fields", "2", "--format", "json",
                     "probe.z64", "baseline", "candidate"]
        with (patch.object(sys, "argv", arguments),
              patch.object(bench, "executable_sha256", side_effect=lambda path: path.name),
              patch.object(bench.subprocess, "run", side_effect=completed) as run,
              redirect_stdout(stdout)):
            try:
                bench.main()
            except SystemExit as error:
                self.assertEqual(run.call_count, 2)
                self.assertEqual(stdout.getvalue(), "")
                self.assertIsInstance(error.code, str)
                return error.code
        self.assertEqual(run.call_count, 2)
        return json.loads(stdout.getvalue())

    def test_equal_reports_keep_ignored_metadata_and_key_order(self):
        baseline = report()
        baseline.update(host={"os": "baseline"}, pinch64_version="baseline")
        candidate = dict(reversed(list(report().items())))
        candidate.update(host={"os": "candidate"}, pinch64_version="candidate")
        result = self.run_comparison(baseline, candidate)
        self.assertEqual(result["completed_vi_fields"], 2)
        self.assertEqual(result["guest_ticks"], 200)
        self.assertEqual([build["path"] for build in result["builds"]],
                         ["baseline", "candidate"])

    def test_nested_field_difference_names_observation_and_values(self):
        candidate = report()
        candidate["fields"][1]["audio"]["sha256"] = "3333"
        self.assertEqual(self.run_comparison(report(), candidate),
                         'candidate: cartridge report differs from baseline at JSON pointer '
                         '"/fields/1/audio/sha256": baseline "2222"; current "3333"')

    def test_missing_field_is_distinct_from_null(self):
        candidate = report()
        del candidate["halt"]
        self.assertIn('"/halt": baseline null; current <missing>',
                      self.run_comparison(report(), candidate))

    def test_new_field_and_array_shape_remain_failures(self):
        candidate = report()
        candidate["fields"][1]["new"] = None
        self.assertIn('"/fields/1/new": baseline <missing>; current null',
                      self.run_comparison(report(), candidate))
        candidate = report()
        candidate["fields"].pop()
        self.assertIn('"/fields/1": baseline <4 object members>; current <missing>',
                      self.run_comparison(report(), candidate))

    def test_serialized_types_and_signed_zero_stay_distinct(self):
        for before, after in ((False, 0), (1, 1.0), (0.0, -0.0), ([], {})):
            with self.subTest(before=before, after=after):
                baseline, candidate = report(), report()
                baseline["sample"], candidate["sample"] = before, after
                message = self.run_comparison(baseline, candidate)
                self.assertIn('"/sample": baseline ', message)
                self.assertIn('; current ', message)

    def test_optional_observation_gate_is_preserved(self):
        baseline, candidate = report(), report()
        baseline["eeprom_activity"] = {"busy_commands": 1}
        candidate["eeprom_activity"] = {"busy_commands": 2}
        self.assertEqual(self.run_comparison(baseline, candidate),
                         "candidate: eeprom_activity differs between builds")

    def test_pointer_tokens_and_stable_object_order(self):
        difference = bench.first_difference(
            {"z": 1, "a~/": [False]}, {"z": 2, "a~/": [0]},
        )
        self.assertEqual(difference[0], "/a~0~1/0")
        self.assertIs(difference[1], False)
        self.assertEqual(type(difference[2]), int)
        self.assertEqual(bench.describe_difference(None, 0),
                         ' at JSON pointer "": baseline null; current 0')

    def test_value_and_path_previews_are_bounded_and_escape_controls(self):
        for text in ("x" * 10_000, "\n\x1b" * 10_000):
            message = bench.describe_difference({text: text}, {text: text + "!"})
            self.assertLess(len(message), 700)
            self.assertIn("(truncated)", message)
            self.assertNotIn("\n", message)
            self.assertNotIn("\x1b", message)
        self.assertEqual(bench.preview(list(range(10_000))), "<10000 array entries>")
        self.assertEqual(bench.preview({"payload": "x" * 10_000}), "<1 object members>")


if __name__ == "__main__":
    unittest.main()
