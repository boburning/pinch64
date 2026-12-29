#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Grow the public cartridge's map and execute only the newly found function."""
import json
from pathlib import Path
import runpy
import subprocess
import sys
import tempfile
import tomllib
import unittest

HERE = Path(__file__).resolve().parent
TRIAL = runpy.run_path(str(HERE / "check_native_trial.py"))
BUILDER = TRIAL["GUEST"]["ROOT"] / "tools/bench/map_build.py"
TARGET = 0x8001_0400
# s1 gains 1 through 9, including 9 in the slot of jr ra.
CALLEE = [0x2631_0000 + n for n in range(1, 9)] + [0x03E0_0008, 0x2631_0009]


def guest():
    g = TRIAL["GUEST"]
    rom = g["ROM"]
    # Use the production boot, kernel, four syscalls and RSP task. The
    # first field stops in the countdown, before any visit to the callee.
    words = g["guest"]()[:-len(rom["compute"]())] + rom["program_vi"]()
    words += [
        0x2410_0000, 0x2411_0000, 0x2412_0000,  # calls, sum, returns
        0x3C0A_8001, 0x354A_0400,               # t2 = TARGET
        0x3C13_0004, 0x2673_FFFF, 0x1660_FFFE, 0,  # count down from 2**18
        0x2610_0001, 0x0140_F809, 0,            # count a call, jalr ra,t2
        0x2652_0001, 0x1000_FFFB, 0,            # count a return and repeat
    ]
    # A direct jal would give the builder the target even without a sweep.
    gap = (TARGET - TRIAL["ENTRY"]) // 4 - len(words)
    assert gap > 0
    return words + [0] * gap + CALLEE


class Rebuild(unittest.TestCase):
    def invoke(self, *args):
        result = subprocess.run(args, capture_output=True, check=False, timeout=120, umask=0o077)
        self.assertEqual(result.returncode, 0, result.stderr[-500:])
        return json.loads(result.stdout)

    def test_observed_function_rebuilt_and_executed(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            cart, offset, _ = TRIAL["cartridge"](root, guest())
            seed, fixed = root / "one field", root / "two fields"
            # Whole exact retire records for placement and scoring only.
            for n, path in enumerate((seed, fixed), 1):
                self.invoke(ORDINARY, "cartridge", "run", cart, "--fields", str(n),
                            "--format", "json", "--retire-record", path)
            old, new = root / "old", root / "new"
            words, report = root / "observations", root / "trusted run"
            py = (sys.executable, "-I", "-B")
            build = (*py, BUILDER, "--no-sweep", cart, seed, "--out")
            self.invoke(*build, old)
            live = (HYBRID, "cartridge", "run", cart, "--fields", "2")
            control = self.invoke(*live, "--record", root / "control")
            plan = (*py, HERE / "native_plan.py")
            before, after = root / "before", root / "after"
            self.invoke(*plan, old, cart, before)
            log = root / "recording"
            shallow = self.invoke(*live, "--plan", before, "--fallback-map", old,
                                  "--fallback-record", words, "--record", log)
            report.write_text(json.dumps(shallow))
            result = self.invoke(*build, new, "--fallback-record", words, report, "--holdout", fixed)
            self.invoke(*plan, new, cart, after)
            full = self.invoke(*live, "--plan", after, "--record", root / "full")
            self.assertEqual(control["report"], shallow["report"])
            self.assertEqual(control["report"], full["report"])
            for case in ("control", "full"):
                self.assertEqual((log / "bus.log").read_bytes(), (root / case / "bus.log").read_bytes())

            gpr = control["report"]["cpu"]["gpr"]
            calls, total, returns = gpr[16:19]
            self.assertEqual(gpr[21], 4)
            self.assertGreater(returns, 10_000)
            self.assertIn(calls, (returns, returns + 1))
            self.assertEqual(total, 45 * returns)
            observed = {(pc, word): row for pc, word, *row in json.loads(words.read_bytes())["words"]}
            for i, word in enumerate(CALLEE):
                self.assertEqual(observed[TARGET + 4 * i, word], [returns, 0, 0])
            gain = len(CALLEE) * returns
            step, = result["fallback"]["steps"]
            self.assertFalse(step["partial"])
            self.assertGreater(step["paths"]["mapped_kseg0"]["stepped_inside"], 0)
            self.assertGreater(step["paths"]["mapped_unbuilt"]["stepped_outside"], 0)
            original, = result["fallback"]["original"]
            holdout = result["fallback"]["holdout"]
            self.assertEqual(original["before"], original["after"])
            for score in (original, holdout, step["observed"]):
                self.assertEqual(score["lost"], {"exact": 0, "masked": 0})
            fixed_rows = json.loads(fixed.read_bytes())["instructions"]
            fixed_gain = sum(n for pc, _, n in fixed_rows if TARGET <= pc < TARGET + 4 * len(CALLEE))
            self.assertGreater(fixed_gain, 0)
            self.assertEqual(holdout["gained"], {"exact": fixed_gain, "masked": 0})
            self.assertEqual(step["observed"]["gained"], {"exact": gain, "masked": 0})
            # Twenty handler retirements (5 words, 4 faults) still have no image placement.
            self.assertEqual(step["observed"]["retired"] - step["observed"]["after"]["exact"], 20)
            self.assertGreater(shallow["share"]["compiled"], 0)
            self.assertEqual(full["share"]["compiled"] - shallow["share"]["compiled"], gain)

            line = f"{TARGET:08x} " + ",".join(f"{w:08x}" for w in CALLEE)
            first, second = (set(path.read_text().splitlines()) for path in (before, after))
            self.assertNotIn(line, first)
            self.assertEqual(second, first | {line})
            found, = [(s["rom"] + TARGET - s["vram"], f["basis"], f["provenance"])
                      for s in tomllib.loads(new.read_text())["section"] for f in s["functions"]
                      if f["vram"] == TARGET]
            self.assertEqual(found, (offset + TARGET - TRIAL["ENTRY"], "retired", "inferred"))

            def replay(code):
                r = self.invoke(HYBRID, "cartridge", "bus-replay", "--identity",
                                log / "identity.json", log / "bus.log", "--plan", code)
                self.assertEqual((r["checkpoints"], r["faults"]), (2, 4))
                return r["compiled"]

            self.assertEqual(replay(after) - replay(before), gain)
            # Aggregate gains alone could come from another function.
            for name, body, expected in [("only", line, gain),
                                         ("stale", line.replace("26310005", "26310006"), 0)]:
                code = root / name
                code.write_text(body + "\n")
                single = self.invoke(*live, "--plan", code)
                self.assertEqual(single["report"], control["report"])
                self.assertEqual(single["share"]["compiled"], expected)
                self.assertEqual(replay(code), expected)
            print(f"rebuilt {gain} fallback retirements, {fixed_gain} exact on the fixed route, "
                  f"no loss, {gain} generated in isolation live and in replay, zero stale")


if __name__ == "__main__":
    ORDINARY, HYBRID = sys.argv[1:3]
    del sys.argv[1:3]
    unittest.main()
