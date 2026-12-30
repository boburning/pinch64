#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Exercise the nine trial conditions independently and through a stub CLI."""
import copy
import json
import os
from pathlib import Path
import runpy
import subprocess
import sys
import tempfile
import unittest

TOOL = Path(__file__).with_name("native_trial.py")
trial = runpy.run_path(str(TOOL))

POSITION = {"retired": 1000, "faults": 3}
REPORT = {
    "state_digest": "a" * 64, "rom_sha256": "b" * 64,
    "fields": [{"at": POSITION, "ticks": 3456, "event_tick": 3400}],
    "cpu": {"time": 3456, "gpr": [0] * 32},
    "drawing_percent": 100, "rsp": {"compiled": 50, "interpreted": 1},
    "timing": {"name": "fast", "version": 3, "costs": {
        "line_fill_ticks": 44, "slice_ticks": 3072, "burst_instruction_ticks": 1,
        "rsp_half_ticks": 3}},
}
SHARE = {"compiled": 950, "interpreted": 20, "stepped_inside": 20,
         "stepped_outside": 10, "by_word": 1}
PLAIN = {"compiled": 0, "interpreted": 970, "stepped_inside": 0,
         "stepped_outside": 30, "by_word": 0}
RECEIPT = {"at": POSITION, "starts": 1, "checkpoints": 1, "sha256": [7] * 32,
           "contract": {k: REPORT[k] for k in ("timing", "drawing_percent")}}
REPLAY = {"compiled": 860, "interpreted": 110, "stepped": 30, "faults": 3,
          "checkpoints": 1, "execution": "untimed", "recording": RECEIPT}


def result(share, ns):
    return {"report": REPORT, "share": share, "thread_cpu_ns": ns}


class Verdict(unittest.TestCase):
    def setUp(self):
        self.logged = copy.deepcopy(result(PLAIN, 12))
        self.built = copy.deepcopy(result(SHARE, 4))
        self.identity = copy.deepcopy(RECEIPT)
        self.replay = REPLAY.copy()

    def conditions(self, live=0, replay=0):
        return trial["verdict"]((0, self.logged), (live, self.built), self.identity,
                                (replay, self.replay), 1)

    def fails(self, *names, **statuses):
        verdict = self.conditions(**statuses)
        self.assertEqual({k for k, v in verdict.items() if not v}, set(names))

    def test_exactly_the_threshold_passes(self):
        self.assertEqual(len(self.conditions()), 9)
        self.fails()
        self.built["share"].update(compiled=949, interpreted=21)
        self.fails("share_reached")

    def test_rounding_cannot_admit_a_near_miss(self):
        n = 10**17
        for run in self.logged, self.built:
            run["report"]["fields"][-1]["at"]["retired"] = n
        self.identity["at"]["retired"] = n
        self.logged["share"].update(interpreted=n - 30)
        self.built["share"].update(compiled=95 * n // 100 - 1, interpreted=n // 20 - 29)
        self.replay.update(compiled=n - 140)
        self.fails("share_reached")

    def test_exit_status_and_every_checkpoint_matter(self):
        self.fails("runs_succeeded", live=1)
        self.fails("every_checkpoint_matches", replay=1)
        self.replay["checkpoints"] = 0
        self.fails("every_checkpoint_matches")
        self.identity["checkpoints"] = 0
        self.fails("every_checkpoint_matches")

    def test_retirement_and_fault_counts_are_separate(self):
        self.identity["at"].update(retired=999, faults=4)
        self.fails("same_instructions")
        self.identity["at"] = POSITION
        self.replay.update(stepped=29, faults=4)
        self.fails("every_checkpoint_matches")

    def test_counts_must_describe_one_run(self):
        self.identity["starts"] = 2
        self.fails("one_start")
        self.identity["starts"] = 1
        self.replay.update(compiled=485, interpreted=485)
        self.fails("replay_ran_compiled")
        self.replay.update(REPLAY)
        self.built["share"]["interpreted"] += 1
        self.fails("parts_add_up")

    def test_empty_work_and_a_compiled_reference_cannot_pass(self):
        self.logged["share"].update(compiled=1, interpreted=969)
        self.fails("parts_add_up")
        for run in self.logged, self.built:
            run["report"]["fields"][0]["at"]["retired"] = 0
            run["share"] = dict.fromkeys(SHARE, 0)
        self.identity["at"]["retired"] = 0
        self.replay.update(compiled=0, interpreted=0, stepped=0)
        self.fails("parts_add_up", "share_reached", "replay_ran_compiled")

    def test_full_report_and_nonempty_digest(self):
        self.built["report"]["cpu"]["gpr"][1] = 7
        self.fails("report_equal")
        self.built["report"]["state_digest"] = "c" * 64
        self.fails("final_state_equal", "report_equal")
        for run in self.logged, self.built:
            run["report"] = dict(REPORT, state_digest=None)
        self.fails("final_state_equal")

    def test_json_boolean_and_integer_do_not_compare_equal(self):
        self.logged["report"]["cpu"]["gpr"][1] = False
        self.fails("report_equal")

    def test_counters_are_unsigned_integers(self):
        for bad in (True, 1.0, "1", -1, 2**64):
            with self.subTest(bad=bad):
                self.replay["checkpoints"] = bad
                with self.assertRaises(ValueError):
                    self.conditions()
        self.replay.update(REPLAY)
        self.built["share"].update(compiled=1001, interpreted=-31)
        with self.assertRaises(ValueError):
            self.conditions()


# Drive the same planner and command line as the real trial. Record arguments
# here to distinguish two matching reports from two invocations of one mode.
STUB = r"""
import json, os, signal, sys
from pathlib import Path
root = Path(__file__).parent
data = json.loads((root / "input").read_bytes())
args = sys.argv[1:]
flags = [key for key in os.environ if key.startswith("PINCH64")]
if args[:2] == ["cartridge", "bus-replay"]:
    mode = "replay"
elif "--record" in args:
    mode = "logged"
    out = Path(args[args.index("--record") + 1])
    out.mkdir()
    (out / "bus.log").write_bytes(b"recording")
    (out / "identity.json").write_text(json.dumps(data["identity"]))
else:
    mode = "built" if "--plan" in args else "control"
with (root / "runs").open("a") as log:
    print(json.dumps([mode, args, flags]), file=log)
fault = data["fault"]
if mode == "control":
    if fault == "silent":
        sys.exit(3)
    if fault == "signal":
        os.kill(os.getpid(), signal.SIGKILL)
    if fault == "nested":
        print("[" * 10000)
        sys.exit()
    if fault == "stuck":
        signal.pause()
if mode == "replay":
    print("hybrid engine: Counters { interpreted: 0, native: 777, x }", file=sys.stderr)
    if fault == "diverged":
        sys.exit(1)
    if fault == "no counts":
        sys.exit()
    if fault == "duplicate timing":
        print('{"execution":"fast",' + json.dumps(data[mode])[1:])
        sys.exit()
print(json.dumps(data[mode]))
if mode == "built" and fault == "failed live":
    sys.exit(1)
"""


class Command(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)
        self.binary = self.root / "fake cartridge"
        self.binary.write_text(f"#!{sys.executable} -I\n" + STUB)
        self.binary.chmod(0o700)
        self.rom = self.root / "image"
        self.rom.write_bytes(bytes.fromhex("80371240") + bytes(12))
        self.symbols = self.root / "map.toml"
        self.symbols.write_text(
            '[[section]]\nname = "a"\nrom = 4\nvram = 0x80000400\nsize = 8\n'
            'functions = [{ name = "f", vram = 0x80000400, size = 8 }]\n')
        self.work = self.root / "new work"
        self.data = {k: copy.deepcopy(v) for k, v in {
            "logged": result(PLAIN, 1000), "built": result(SHARE, 4),
            "control": result(PLAIN, 8), "replay": REPLAY, "identity": RECEIPT,
        }.items()}

    def invoke(self, *options, fault="", status=0):
        (self.root / "input").write_text(json.dumps(self.data | {"fault": fault}))
        poisoned = {"PINCH64_" + name: "9" for name in
                    ("FIELD_STOP", "HYBRID", "HYBRID_CPU", "BUS_LOG", "PICTURE", "RSP")}
        done = subprocess.run(
            [sys.executable, "-I", "-B", TOOL, "--binary", self.binary, "--map", self.symbols,
             "--image", self.rom, "--work", self.work, "--fields", "1", *options, self.rom],
            capture_output=True, timeout=30, env=os.environ | poisoned, check=False)
        self.assertEqual(done.returncode, status, done.stderr[-500:])
        if status == 2:
            self.assertFalse(done.stdout)
            return
        report = json.loads(done.stdout)
        self.assertIs(report["passed"], status == 0)
        return report

    def test_one_workload_with_fresh_code_and_no_inherited_options(self):
        verdict = self.invoke()
        self.assertEqual(verdict["interpreted_over_compiled"], 2)
        self.assertEqual(verdict["replay_ran"], REPLAY)
        self.assertEqual(verdict["thread_cpu_ns"]["interpreted_with_log"], 1000)
        self.assertEqual(verdict["plan"], {"functions": 1, "words": 2, "outside_image": 0})
        self.assertFalse((self.work / "recording/bus.log").exists())
        self.assertEqual(self.work.stat().st_mode & 0o077, 0)
        self.assertTrue(all(p.stat().st_mode & 0o077 == 0 for p in self.work.rglob("*")))
        plan = str(self.work / "cpu.plan")
        record = self.work / "recording"
        run = ["cartridge", "run", "--fields", "1", str(self.rom)]
        replay = ["cartridge", "bus-replay", "--identity", str(record / "identity.json"),
                  "--plan", plan, str(record / "bus.log")]
        calls = (self.root / "runs").read_text().splitlines()
        self.assertEqual([json.loads(line) for line in calls], [
            ["logged", run + ["--record", str(record)], []],
            ["built", run + ["--plan", plan], []],
            ["replay", replay, []],
            ["control", run, []],
        ])

    def test_check_both_contracts_even_if_they_agree(self):
        for run in ("logged", "built"):
            self.data[run]["report"]["timing"]["costs"]["line_fill_ticks"] = 43
        self.invoke(status=2)
        self.assertEqual(len((self.root / "runs").read_text().splitlines()), 1)

    def test_refuse_a_wrong_compiled_contract(self):
        self.data["built"]["report"]["timing"]["costs"]["rsp_half_ticks"] = 4
        self.invoke(status=2)
        self.assertEqual(len((self.root / "runs").read_text().splitlines()), 2)

    def test_failed_live_command_with_json_gives_no_timing_ratio(self):
        verdict = self.invoke(status=1, fault="failed live")
        self.assertFalse(verdict["conditions"]["runs_succeeded"])
        self.assertIsNone(verdict["interpreted_over_compiled"])

    def test_require_recorded_timing_and_untimed_replay_of_the_same_log(self):
        original = copy.deepcopy(self.data)
        for name in ("missing", "wrong", "timed", "other", "unlinked"):
            with self.subTest(change=name):
                self.work = self.root / name
                self.data = copy.deepcopy(original)
                receipt, replay = self.data["identity"], self.data["replay"]
                if name == "missing":
                    del receipt["contract"]
                elif name == "wrong":
                    receipt["contract"]["timing"]["costs"]["burst_instruction_ticks"] = True
                    replay["recording"] = receipt
                elif name == "timed":
                    replay["execution"] = "fast"
                elif name == "other":
                    replay["recording"]["sha256"][0] ^= 1
                else:
                    del replay["recording"]
                self.invoke(status=2)

        self.data = original
        self.work = self.root / "duplicate"
        self.invoke(fault="duplicate timing", status=2)

    def test_require_a_complete_independent_receipt(self):
        self.data["identity"]["sha256"] = [1, 2, 3]
        self.invoke(status=2)

    def test_no_stale_outputs_or_extra_switches(self):
        self.work.mkdir()
        saved = self.work / "cpu.plan"
        saved.write_text("private")
        self.invoke(status=2)
        self.assertEqual(saved.read_text(), "private")
        self.work = self.root / "link"
        self.work.symlink_to(saved.parent)
        self.invoke(status=2)
        self.assertTrue(self.work.is_symlink())
        self.work = self.root / "other"
        for option in ("--fields=0", "--fields=4294967296", "--plan=old",
                       "--drawing-percent=50", "--rsp-half-ticks=1", "--render"):
            self.invoke(option, status=2)
        self.assertFalse((self.root / "runs").exists())
        self.assertFalse(self.work.exists())

    def test_replay_failure_and_missing_counts_cannot_use_stderr(self):
        failed = self.invoke("--keep-log", fault="diverged", status=1)
        self.assertEqual((self.work / "recording/bus.log").read_bytes(), b"recording")
        self.assertFalse(failed["conditions"]["every_checkpoint_matches"])
        self.assertFalse(failed["conditions"]["replay_ran_compiled"])
        self.work = self.root / "no counts"
        self.invoke(fault="no counts", status=2)

    def test_faulty_controls_never_change_the_verdict(self):
        for case in ("silent", "signal", "nested", "stuck", "array", "null"):
            with self.subTest(case=case):
                self.work = self.root / case
                if case in ("array", "null"):
                    self.data["control"] = [] if case == "array" else None
                result = self.invoke(fault=case)
                self.assertIsNone(result["interpreted_over_compiled"])
                self.assertFalse(result["control"]["succeeded"])

    def test_a_ratio_needs_matching_reports_and_positive_samples(self):
        for name, change in (("blank", {"thread_cpu_ns": None}),
                             ("zero", {"thread_cpu_ns": 0}), ("flag", {"thread_cpu_ns": True}),
                             ("state", {"report": dict(REPORT, state_digest="c" * 64)}),
                             ("other", {"report": dict(REPORT, extra=1)})):
            with self.subTest(name=name):
                self.work = self.root / name
                self.data["control"] = result(PLAIN, 8) | change
                self.assertIsNone(self.invoke()["interpreted_over_compiled"])


if __name__ == "__main__":
    unittest.main()
