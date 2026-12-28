# SPDX-License-Identifier: GPL-3.0-or-later
"""Public authored clock bounds and a CLI with a stand-in Windows QPC."""
import copy
from fractions import Fraction
import json
import os
from pathlib import Path
import runpy
import subprocess
import sys
import tempfile
import unittest

SCRIPT = Path(__file__).with_name("wsl_clock.py")
tool = runpy.run_path(str(SCRIPT))
Invalid = tool["Invalid"]
NANO = 1_000_000_000


def mark(mono, raw, width=0):
    return {"monotonic_before_ns": mono, "raw_ns": raw, "monotonic_after_ns": mono + width}


def samples(mono_end=10*NANO, work_end=9*NANO, margin=1_000_000):
    # QPC advances exactly 10 s at 10 MHz; arbitrary distinct Linux epochs.
    # Its samples are at most 1 ms from either Linux sample endpoint.
    m, r = 50*NANO, 80*NANO
    first = {"before": mark(m, r, 10), "after": mark(m + margin, r + margin, 10),
             "qpc_hz": 10_000_000, "qpc_ticks": 123_000_000}
    work = {"before": mark(m + NANO, r + NANO, 10),
            "after": mark(m + work_end, r + 9*NANO, 10), "exit_status": 0}
    last = {"before": mark(m + mono_end - margin, r + 10*NANO - margin, 10),
            "after": mark(m + mono_end, r + 10*NANO, 10),
            "qpc_hz": 10_000_000, "qpc_ticks": 223_000_000}
    return first, work, last


def bounds(result, name):
    value = result["ratios"][name]
    return Fraction(value["lower_percent"]), Fraction(value["upper_percent"])


class Arithmetic(unittest.TestCase):
    def test_exact_widened_bounds_for_agreeing_clocks_with_distinct_epochs(self):
        result = tool["analyse"](*samples(), Fraction(1, 10))
        self.assertEqual(result["verdict"], "agree")
        self.assertEqual(result["elapsed_bounds"], {
            "qpc_ticks": [99_999_998, 100_000_002],
            "monotonic_ns": [9_998_000_008, 9_999_999_992],
            "raw_ns": [9_997_999_998, 10_000_000_002],
            "work_monotonic_ns": [7_999_999_988, 8_000_000_012],
            "work_raw_ns": [7_999_999_998, 8_000_000_002]})
        # Independently calculated percent: (ns / 1e9)/(ticks / 1e7)*100.
        self.assertEqual(bounds(result, "monotonic_to_qpc"),
                         (Fraction(9_998_000_008, 100_000_002), Fraction(9_999_999_992, 99_999_998)))
        self.assertEqual(bounds(result, "raw_to_qpc"),
                         (Fraction(9_997_999_998, 100_000_002), Fraction(10_000_000_002, 99_999_998)))

    def test_observed_roughly_ninety_percent_monotonic_not_explained_by_probe_margin(self):
        result = tool["analyse"](*samples(mono_end=9*NANO, work_end=8_200_000_000), Fraction(1))
        self.assertEqual(result["verdict"], "disagree")
        lo, hi = bounds(result, "monotonic_to_qpc")
        self.assertTrue(Fraction("89.9") < lo < hi < Fraction("90.1"))
        lo, hi = bounds(result, "raw_to_qpc")
        self.assertTrue(Fraction("99.9") < lo < hi < Fraction("100.1"))
        self.assertEqual(result["ratios"]["raw_to_qpc"]["verdict"], "agree")
        self.assertEqual(result["ratios"]["work_monotonic_to_raw"]["verdict"], "disagree")

    def test_compensation_in_outer_margins_does_not_hide_work_clock_difference(self):
        result = tool["analyse"](*samples(work_end=8_200_000_000), Fraction(1))
        self.assertEqual([result["ratios"][name]["verdict"] for name in
                          ("monotonic_to_qpc", "raw_to_qpc", "work_monotonic_to_raw")],
                         ["agree", "agree", "disagree"])
        self.assertEqual(result["verdict"], "disagree")
        # Conversely, all agreeing endpoint intervals cannot exclude a
        # compensated jump *within* those endpoints; this is not tracing.

    def test_broad_brackets_and_threshold_boundary_are_uncertain(self):
        # Broad native-sample uncertainty on each end leaves actual
        # 84–100% possible, despite the apparent 100% endpoint.
        result = tool["analyse"](*samples(margin=800_000_000), Fraction(1))
        self.assertEqual(result["verdict"], "uncertain")
        self.assertEqual(result["ratios"]["raw_to_qpc"]["verdict"], "uncertain")
        lo, hi = bounds(result, "raw_to_qpc")
        self.assertLess(lo, 99)
        self.assertGreater(hi, 99)
        # Exact bounds, not rounded decimals, determine the verdict.
        self.assertEqual(tool["ratio"]([99, 101], [100, 100], Fraction(1))["verdict"], "agree")
        self.assertEqual(tool["ratio"]([99, 101], [100, 100], Fraction("0.999999"))["verdict"], "uncertain")
        self.assertEqual(tool["ratio"]([102, 103], [100, 100], Fraction(1))["verdict"], "disagree")
        self.assertEqual(tool["ratio"]([98, 99], [100, 100], Fraction(1))["verdict"], "uncertain")

    def test_bad_counter_and_linux_order_are_not_scored(self):
        cases = (
            lambda a, w, b: b.update(qpc_hz=a["qpc_hz"] + 1),
            lambda a, w, b: a.update(qpc_hz=0),
            lambda a, w, b: a.update(qpc_ticks=-1),
            lambda a, w, b: b.update(qpc_ticks=a["qpc_ticks"]),
            lambda a, w, b: b.update(qpc_ticks=a["qpc_ticks"] - 1),
            lambda a, w, b: b.update(qpc_ticks=a["qpc_ticks"] + 1),
            lambda a, w, b: b.update(qpc_ticks=2**63),
            lambda a, w, b: w["before"].update(raw_ns=-1),
            lambda a, w, b: w["after"].update(raw_ns=w["before"]["raw_ns"] - 1),
            lambda a, w, b: w["after"].update(raw_ns=w["before"]["raw_ns"]),
            lambda a, w, b: w["before"].update(monotonic_after_ns=w["before"]["monotonic_before_ns"] - 1),
            lambda a, w, b: b["before"].update(monotonic_after_ns=b["before"]["monotonic_before_ns"] - 1),
        )
        for change in cases:
            with self.subTest(change=change):
                a, w, b = copy.deepcopy(samples())
                change(a, w, b)
                with self.assertRaises(Invalid):
                    tool["analyse"](a, w, b, Fraction(1))
        for text in ("", "-1", "100", "nan", "1e-2", "1.0000001"):
            with self.assertRaises(Invalid):
                tool["tolerance_of"](text)


FAKE_QPC = '''import sys, time
from pathlib import Path
root = Path(__file__).parent
log = root / "samples"
with log.open("a") as f: f.write("QPC\\n")
mode = (root / "mode").read_text()
if mode == "bad" or mode == "second-bad" and len(log.read_text().splitlines()) == 2:
    print("private native diagnostic", file=sys.stderr)
    print("malformed private output")
elif mode == "zero": print("0 1")
elif mode == "error": sys.exit(17)
elif mode == "far": print(1000000000, len(log.read_text().splitlines()) * 10**15)
else: print(1000000000, time.clock_gettime_ns(time.CLOCK_MONOTONIC_RAW))
'''


@unittest.skipUnless(sys.platform.startswith("linux"), "requires Linux clocks and a shebang")
class CommandLine(unittest.TestCase):
    def test_real_cli_uses_two_samples_and_keeps_command_output_separate(self):
        with tempfile.TemporaryDirectory() as path:
            root = Path(path)
            fake = root / "powershell.exe"
            fake.write_text(f"#!{sys.executable}\n" + FAKE_QPC)
            fake.chmod(0o700)
            mode = root / "mode"
            mode.write_text("good")
            env = os.environ | {"PATH": str(root) + os.pathsep + os.environ.get("PATH", "")}
            command = [sys.executable, "-c", "import time; time.sleep(.5); print('private workload output')"]

            def run(name, target=command, tolerance="90"):
                # Deliberately broad *test-only* tolerance keeps this
                # real host scheduling control from claiming precision.
                report = root / name
                done = subprocess.run([sys.executable, "-I", "-B", str(SCRIPT),
                                       "--tolerance-percent", tolerance, "--out", str(report), "--", *target],
                                      env=env, capture_output=True, text=True, check=False, timeout=20)
                return done, report

            done, report_file = run("private-clock.json")
            self.assertEqual((done.stdout, done.stderr), ("private workload output\n", ""))
            report = json.loads(report_file.read_bytes())
            self.assertEqual((report["format"], report["version"], report["work"]["exit_status"]),
                             ("pinch64-wsl-clock-evidence", 1, 0))
            # The real host may be descheduled even at a broad tolerance.
            # The unit cases above establish exact arithmetic; the CLI
            # control checks valid output and the matching exit status.
            self.assertIn(report["verdict"], ("agree", "disagree", "uncertain"))
            self.assertEqual(done.returncode, {"agree": 0, "disagree": 1, "uncertain": 3}[report["verdict"]])
            self.assertEqual((root / "samples").read_text().splitlines(), ["QPC", "QPC"])
            self.assertNotIn("private", report_file.read_text())
            self.assertNotIn(str(root), report_file.read_text())
            before = report_file.read_bytes()
            repeated, _ = run("private-clock.json")
            self.assertEqual((repeated.returncode, repeated.stdout), (2, ""))
            self.assertEqual(report_file.read_bytes(), before)
            self.assertEqual((root / "samples").read_text().splitlines(), ["QPC", "QPC"])
            self.assertNotIn(str(root), repeated.stderr)

            invalid_tolerance, missing = run("bad-tolerance.json", tolerance="100")
            self.assertEqual((invalid_tolerance.returncode, invalid_tolerance.stdout), (2, ""))
            self.assertFalse(missing.exists())
            self.assertEqual((root / "samples").read_text().splitlines(), ["QPC", "QPC"])
            mode.write_text("far")
            (root / "samples").unlink()
            discordant, file = run("discordant.json")
            self.assertEqual((discordant.returncode, discordant.stdout, discordant.stderr),
                             (1, "private workload output\n", ""))
            self.assertEqual(json.loads(file.read_bytes())["verdict"], "disagree")
            self.assertEqual((root / "samples").read_text().splitlines(), ["QPC", "QPC"])
            mode.write_text("good")
            failed, failed_file = run("failed.json", [sys.executable, "-c", "raise SystemExit(7)"])
            self.assertEqual(failed.returncode, 2)
            failed_report = json.loads(failed_file.read_bytes())
            self.assertEqual((failed_report["verdict"], failed_report["work"]["exit_status"]), ("invalid", 7))
            for bad_mode in ("bad", "zero", "error"):
                mode.write_text(bad_mode)
                (root / "samples").unlink()
                invalid, file = run(f"{bad_mode}.json")
                self.assertEqual((invalid.returncode, invalid.stdout, invalid.stderr), (2, "", ""))
                value = json.loads(file.read_bytes())
                self.assertEqual((value["verdict"], value["work"]), ("invalid", None))
                self.assertEqual((root / "samples").read_text().splitlines(), ["QPC"])
                self.assertNotIn("private", file.read_text())
            mode.write_text("second-bad")
            (root / "samples").unlink()
            invalid, file = run("second-bad.json")
            self.assertEqual((invalid.returncode, invalid.stdout, invalid.stderr), (2, "private workload output\n", ""))
            value = json.loads(file.read_bytes())
            self.assertEqual((value["verdict"], value["work"]["exit_status"], value["after"]), ("invalid", 0, None))
            self.assertEqual((root / "samples").read_text().splitlines(), ["QPC", "QPC"])
            self.assertNotIn("private", file.read_text())


if __name__ == "__main__":
    unittest.main()
