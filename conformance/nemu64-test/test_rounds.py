# SPDX-License-Identifier: GPL-3.0-or-later
"""A host failure must not add a guest skip or discard the last ROM text."""

import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

import walk


def result(text="", code=0):
    return subprocess.CompletedProcess([], code, text, "")


def round_result(output, halt=None, code=1, fields=2, interrupted=False):
    return result(json.dumps({
        "format": "pinch64-cartridge-run", "version": 2, "requested_fields": 2,
        "fields": [
            {"index": i, "ticks": 10 * i,
             "outcome": "halted" if i == fields and (halt or interrupted) else "field"}
            for i in range(1, fields + 1)
        ], "halt": halt,
        "is_viewer": {"output": output, "dropped": 0, "output_found": False},
    }), code)


class RoundTests(unittest.TestCase):
    def run_until_error(self, expected, commands, *options, hook=True, retained=None):
        with tempfile.TemporaryDirectory() as root:
            out = Path(root)
            argv = ["walk.py", root, "pinch64", root, "--fields", "2",
                    "--build-timeout", "10", "--run-timeout", "20", *options]
            with patch.object(sys, "argv", argv), patch.object(
                walk, "run_identity", return_value={"skip_patch_sha256": "test" if hook else None}
            ), patch.object(
                walk, "run_command", side_effect=commands
            ) as run, self.assertRaisesRegex(SystemExit, expected):
                walk.main()
            self.assertEqual(run.call_args_list[0].kwargs["timeout"], 10)
            self.assertEqual(run.call_args_list[1].kwargs["timeout"], 20)
            self.assertFalse((out / "baseline.json").exists())
            if retained is not None:
                self.assertEqual(json.loads((out / "report.json").read_text()), retained)
            path = out / "skips.json"
            skips = json.loads(path.read_text())["skips"] if path.exists() else {}
            return skips, (out / "output.txt").read_text()

    def test_unpatched_stop_keeps_report_without_attributing_or_retrying(self):
        stop = {"kind": "unsupported_instruction", "pc": "0x0000000000000020",
                "detail": None, "ticks": 10}
        for text, halt in [("Running First...\nRunning Second...\n", stop),
                           ("Running First...\nRunning ", None)]:
            with self.subTest(text=text):
                report = round_result(text, halt=halt, fields=1 if halt else 2)
                self.assertEqual(self.run_until_error(
                    "unpatched", [result(), report], hook=False, retained=json.loads(report.stdout)
                ), ({}, text))

    def test_incomplete_progress_cannot_blame_the_previous_test_even_with_hook(self):
        for partial in ("Running ", "Running Second", "Running Second...", "Skipping "):
            with self.subTest(partial=partial):
                text = "Running First...\n" + partial
                self.assertEqual(self.run_until_error(
                    "cannot be attributed", [result(), round_result(text)]
                ), ({}, text))

    def test_unrequested_skip_is_not_progress(self):
        text = "Skipping First...\nRunning Second...\n"
        for hook in (True, False):
            with self.subTest(hook=hook):
                self.assertEqual(self.run_until_error(
                    "unexpected skip", [result(), round_result(text)], hook=hook
                ), ({}, text))

    def test_skips_cannot_repeat_or_overwrite_the_original_stop(self):
        stop = {"kind": "unsupported_instruction", "pc": "0x0000000000000020",
                "detail": None, "ticks": 10}
        first = round_result("Running Probe...\n", halt=stop, fields=1)
        repeated = "Running Probe...\nsecond attempt\n"
        skips, output = self.run_until_error(
            "no progress", [result(), first, result(), round_result(repeated)]
        )
        self.assertEqual(skips, {"Probe": "unsupported_instruction (PC 0x0000000000000020)"})
        self.assertEqual(output, repeated)

    def test_a_static_hint_cannot_attribute_or_rewrite_a_skip(self):
        stop = {"kind": "unsupported_instruction", "pc": "0xFFFFFFFF80001204",
                "detail": "word 0x10800008", "ticks": 10}
        observed = round_result("Running Probe...\n", halt=stop, fields=1)
        payload = json.loads(observed.stdout)
        payload["cartridge_sha256"] = "a" * 64
        for hint in (None, ("SomeOtherTest::run", 4, 0x1604)):
            with self.subTest(hint=hint), patch.object(walk, "stop_location", return_value=hint) as locate:
                skips, _ = self.run_until_error(
                    "building the ROM failed", [result(), result(json.dumps(payload), 1), result(code=1)],
                    "--explain-stops", "llvm-readobj",
                )
                locate.assert_called_once()
                self.assertEqual(skips, {
                    "Probe": "unsupported_instruction: word 0x10800008 (PC 0xFFFFFFFF80001204)",
                })

    def test_host_failures_do_not_turn_into_blocked_tests(self):
        text = "Running Probe...\n"
        for error, report in [
            ("inconsistent field", round_result(text, interrupted=True)),
            ("invalid request count", round_result(text, fields=3)),
            ("unexpected halt", round_result(text, halt={"kind": "invalid"})),
            ("invalid halt", round_result(text, halt={
                "kind": "tlb_shutdown", "pc": "not a PC", "detail": None, "ticks": 20,
            })),
            ("unexpected Pinch64 exit", round_result(text, code=2)),
            ("host execution failed", round_result(text, halt={"kind": "render"})),
            ("before the guest field budget", round_result(text, fields=1)),
        ]:
            with self.subTest(error=error):
                self.assertEqual(self.run_until_error(error, [result(), report]), ({}, text))

    def test_summary_contradicting_the_completion_flag_is_not_a_skip(self):
        text = "Running Probe...\nFinished in 0.12s. Base: Failed 0 of 1 tests (100% success rate)\n"
        self.assertEqual(self.run_until_error(
            "inconsistent summary", [result(), round_result(text)]
        ), ({}, text))

    def test_interrupted_rebuild_retains_previous_budget_stop(self):
        text = "Running Probe...\n"
        skips, output = self.run_until_error(
            "building the ROM failed", [result(), round_result(text), result(code=1)]
        )
        self.assertEqual(skips, {"Probe": "no summary within 2 field requests"})
        self.assertEqual(output, text)
