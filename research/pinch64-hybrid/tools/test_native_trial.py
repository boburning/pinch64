#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Tests for the verdict of `native_trial.py`. Run with `python3 -I`."""
import copy
import json
import os
from pathlib import Path
import runpy
import subprocess
import sys
import tempfile
import unittest

trial = runpy.run_path(str(Path(__file__).with_name("native_trial.py")))
GOOD = {
    "interpreted_status": 0, "compiled_status": 0, "replay_status": 0, "replay_ran": (900, 100),
    "interpreted": {"state_digest": "ab", "fields": [1, 2]},
    "compiled": {"state_digest": "ab", "fields": [1, 2]},
    "identity": {"retired": 1000, "faults": 3, "starts": 1, "checkpoints": 7},
    "share": {"retired": 1000, "faults": 3, "compiled": 950, "stepped_inside": 20,
              "stepped_outside": 10, "interpreted": 20},
}


class Verdict(unittest.TestCase):
    def failing(self, *changes):
        facts = copy.deepcopy(GOOD)
        for *path, name, value in changes:
            place = facts
            for step in path:
                place = place[step]
            place[name] = value
        conditions = trial["verdict"](facts)
        return [name for name, holds in conditions.items() if not holds]

    def test_exactly_the_threshold_passes(self):
        self.assertEqual(self.failing(), [])

    def test_each_condition_fails_by_itself(self):
        for changes, name in [
            ([("compiled_status", 1)], "runs_succeeded"),
            ([("replay_status", 1)], "every_checkpoint_matches"),
            ([("identity", "checkpoints", 0)], "every_checkpoint_matches"),
            ([("compiled", "fields", [1, 3])], "report_equal"),
            ([("identity", "retired", 1001)], "same_instructions"),
            ([("identity", "starts", 2)], "one_start"),
            ([("replay_ran", (0, 0))], "replay_ran_compiled"),
            ([("share", "interpreted", 21)], "parts_add_up"),
            ([("share", "compiled", 949), ("share", "interpreted", 21)], "share_reached"),
        ]:
            with self.subTest(name):
                self.assertEqual(self.failing(*changes), [name])

    def test_another_final_state_fails(self):
        self.assertEqual(self.failing(("compiled", "state_digest", "cd")),
                         ["final_state_equal", "report_equal"])

    def test_a_missing_state_is_not_an_equal_one(self):
        self.assertEqual(self.failing(("compiled", "state_digest", None),
                                      ("interpreted", "state_digest", None)),
                         ["final_state_equal"])

    def test_a_replay_says_what_it_ran(self):
        line = "hybrid engine: Counters { interpreted: 12, native: 345, native_calls: 6 }"
        self.assertEqual(trial["ran_compiled"](line), (345, 12))
        self.assertEqual(trial["ran_compiled"]("no such line"), (0, 0))


    def test_a_ratio_needs_a_control_that_did_the_same(self):
        logged = (0, {"state_digest": "ab", "fields": [1]}, 9.0)
        compare = lambda control: trial["comparison"](control, logged, 4.0)
        facts, ratio, seconds = compare((0, {"state_digest": "ab", "fields": [1]}, 8.0))
        self.assertEqual((ratio, seconds, facts["problem"]), (2.0, 8.0, None))
        self.assertTrue(facts["succeeded"] and facts["final_state_equal"]
                        and facts["report_equal"])
        for control in [
            (1, {"state_digest": "ab", "fields": [1]}, 8.0),
            (0, {"state_digest": "cd", "fields": [1]}, 8.0),
            (0, {"state_digest": "ab", "fields": [2]}, 8.0),
            (0, {"state_digest": "ab", "fields": [1]}, None),
            "the control run gave no report",
        ]:
            with self.subTest(control):
                self.assertIsNone(compare(control)[1])
        self.assertEqual(compare("why")[0]["problem"], "why")


# Stands in for the emulator. It does what the environment variable STUB says
# in one of its runs, and otherwise what a good one does.
STUB = """#!{python}
import json, os, sys, time
from pathlib import Path
said, mode = os.environ.get("STUB", ""), os.environ.get("PINCH64_HYBRID")
contract = [os.environ.get("PINCH64_HYBRID_" + name)
            for name in ("DRAWING", "RSP", "FILL", "DATA_FILL", "CPU")]
with open(sys.argv[0] + ".runs", "a") as runs:
    print(mode, *contract, file=runs)
if "native-build" in sys.argv:
    Path(sys.argv[-1]).mkdir(exist_ok=True)
    print("Built")
elif "bus-replay" in sys.argv:
    print("hybrid engine: Counters {{ interpreted: 1, native: 99, x }}", file=sys.stderr)
    sys.exit(said == "mismatch")
else:
    log, share = (os.environ.get(name) for name in ("PINCH64_BUS_LOG", "PINCH64_HYBRID_SHARE"))
    if log:
        Path(log).write_text("log")
        Path(os.environ["PINCH64_BUS_LOG_IDENTITY"]).write_text(json.dumps(
            dict(retired=100, faults=0, starts=1, checkpoints=5, sha256="")))
    if share:
        Path(share).write_text(json.dumps(dict(
            retired=100, faults=0, compiled=96, stepped_inside=4, stepped_outside=0,
            interpreted=0, functions=[])))
    control = not log and not share
    print('thread cpu ns by name: {{"stub": 2000000000}}', file=sys.stderr)
    if control and said == "silent control":
        sys.exit(3)
    if control and said in ("[]", "null", "nested control"):
        print("[" * 200000 if said == "nested control" else said)
        sys.exit()
    if control and said == "hung control":
        time.sleep(60)
    if control and said == "no control":
        os.kill(os.getpid(), 9)
    report = dict(state_digest="b" if control and said == "other control" else "a")
    if contract != ["100", "3", "44", "44", "4"] and said != "old build":
        report["flat_contract"] = dict(zip(
            ("drawing_percent", "rsp_half_ticks", "fill_instructions",
             "data_fill_instructions", "cpu_quarter_ticks"), map(int, contract)))
    if share and said == "one run":
        report.pop("flat_contract")
    print(json.dumps(report))
"""


class Command(unittest.TestCase):
    def run_tool(self, said, *options):
        done, self.runs = self.start_tool(said, *options)
        self.assertTrue(done.stdout, done.stderr)
        return done.returncode, json.loads(done.stdout)

    def start_tool(self, said, *options):
        with tempfile.TemporaryDirectory() as directory:
            here = Path(directory)
            stub = here / "stub"
            stub.write_text(STUB.format(python=sys.executable))
            stub.chmod(0o755)
            (here / "image").write_bytes(bytes.fromhex("80371240") + bytes(12))
            (here / "map").write_text(
                '[[section]]\nname = "a"\nrom = 4\nvram = 0x80000400\nsize = 8\n'
                'functions = [ { name = "f", vram = 0x80000400, size = 8 } ]\n')
            done = subprocess.run(
                [sys.executable, "-I", str(Path(__file__).with_name("native_trial.py")),
                 "--binary", str(stub), "--map", str(here / "map"), "--image",
                 str(here / "image"), "--work", str(here / "work"), *options,
                 str(here / "image")],
                capture_output=True, text=True, check=False,
                env=os.environ | {"STUB": said} | {
                    "PINCH64_HYBRID_" + name: "9"
                    for name in ("DRAWING", "RSP", "FILL", "DATA_FILL", "CPU")})
            runs = here / "stub.runs"
            return done, runs.read_text().splitlines() if runs.exists() else []

    def test_a_good_trial_passes_with_a_ratio(self):
        status, report = self.run_tool("")
        self.assertEqual((status, report["passed"]), (0, True))
        self.assertEqual(report["interpreted_over_compiled"], 1.0)
        # Not what the environment has.
        self.assertIsNone(report["flat_contract"])
        self.assertEqual(self.runs, ["None" + 5 * " None"] + [
            mode + " 100 3 44 44 4" for mode in ("rsp", "native", "native", "rsp")])

    def test_every_run_gets_the_contract(self):
        status, report = self.run_tool(
            "", "--drawing-percent", "50", "--rsp-half-ticks", "1", "--fill-instructions", "0",
            "--data-fill-instructions", "7", "--cpu-quarter-ticks", "5")
        self.assertEqual((status, report["passed"]), (0, True))
        self.assertEqual(report["flat_contract"], {
            "drawing_percent": 50, "rsp_half_ticks": 1, "fill_instructions": 0,
            "data_fill_instructions": 7, "cpu_quarter_ticks": 5})
        self.assertEqual(report["interpreted_over_compiled"], 1.0)
        # Building takes none. Then the two runs, the replay and the control.
        self.assertEqual(self.runs, ["None" + 5 * " None"] + [
            mode + " 50 1 0 7 5" for mode in ("rsp", "native", "native", "rsp")])

    def test_a_run_without_the_contract_gives_no_verdict(self):
        for said, name, usual in (
                ("old build", "drawing-percent", 100), ("one run", "drawing-percent", 100),
                ("old build", "rsp-half-ticks", 3), ("old build", "fill-instructions", 44),
                ("old build", "data-fill-instructions", 44),
                ("old build", "cpu-quarter-ticks", 4)):
            with self.subTest(said=said, name=name):
                done, _ = self.start_tool(said, "--" + name, "50")
                self.assertEqual((done.returncode, done.stdout), (2, ""))
                self.assertIn(f"reported {name.replace('-', '_')} {usual}, not 50", done.stderr)

    def test_a_contract_out_of_range_is_refused(self):
        for option, value in (("--drawing-percent", "101"), ("--drawing-percent", "-1"),
                              ("--rsp-half-ticks", "0"), ("--fill-instructions", "65537"),
                              ("--data-fill-instructions", "65537"),
                              ("--data-fill-instructions", "-1"),
                              ("--cpu-quarter-ticks", "3"), ("--cpu-quarter-ticks", "65537")):
            with self.subTest(option=option, value=value):
                done, runs = self.start_tool("", f"{option}={value}")
                self.assertEqual((done.returncode, runs), (2, []))

    def test_a_bad_control_changes_no_verdict(self):
        for said in ("silent control", "no control", "other control", "[]", "null",
                     "nested control", "hung control"):
            with self.subTest(said):
                status, report = self.run_tool(said)
                self.assertEqual((status, report["passed"]), (0, True))
                self.assertIsNone(report["interpreted_over_compiled"])
                self.assertFalse(report["control"]["final_state_equal"])

    def test_a_mismatch_fails(self):
        status, report = self.run_tool("mismatch")
        self.assertEqual(status, 1)
        self.assertEqual([name for name, holds in report["conditions"].items() if not holds],
                         ["every_checkpoint_matches"])


if __name__ == "__main__":
    unittest.main()
