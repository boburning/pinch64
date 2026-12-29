#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Run the public native trial with the production IPL3 and a local map."""
import hashlib
import json
import os
from pathlib import Path
import runpy
import struct
import subprocess
import sys
import tempfile
import unittest

HERE = Path(__file__).resolve().parent
GUEST = runpy.run_path(str(HERE / "check_native_run.py"))
IPL3 = GUEST["ROOT"] / "crates/pinch64-core/tests/fixtures/libdragon-ipl3-prod.z64"
ENTRY = 0x80010000
CONDITIONS = {
    "runs_succeeded", "final_state_equal", "report_equal", "same_instructions",
    "every_checkpoint_matches", "replay_ran_compiled", "one_start", "parts_add_up",
    "share_reached",
}


def cartridge(root, words):
    code = struct.pack(f">{len(words)}I", *words)
    # Same big-endian MIPS ELF layout as src/cartridge_tests.rs. One
    # executable segment with the cartridge entry at its first word.
    elf = struct.pack(">16sHH5I6H", b"\x7fELF\x01\x02\x01", 2, 8, 1, ENTRY, 52, 0,
                      0x20000000, 52, 32, 1, 40, 0, 0)
    elf += struct.pack(">8I", 1, 128, ENTRY, ENTRY, len(code), len(code), 7, 16)
    data = IPL3.read_bytes()
    data += bytes(-len(data) % 256 + 512) + elf.ljust(128, b"\0")
    offset = len(data)
    data += code
    rom = root / "public.z64"
    rom.write_bytes(data + bytes(-len(data) % 4096))

    return rom, offset, len(code)


def fixture(root, full):
    words = GUEST["guest"]()
    rom, offset, size = cartridge(root, words)
    # Map the authored runs of CPU instructions. Leave the general
    # exception vector in RAM to the interpreter in both trials.
    bench = GUEST["ROM"]
    compute = ENTRY + size - 4 * len(bench["compute"]())
    launch = compute - 4 * len(bench["start_rsp"]())
    functions = [("install", ENTRY, launch), ("start", launch, compute)]
    if full:
        functions.append(("compute", compute, ENTRY + size))
    entries = [f'{{ name = "{name}", vram = {pc:#x}, size = {end - pc} }}'
               for name, pc, end in functions]
    symbols = root / "public.toml"
    symbols.write_text(f'[[section]]\nname = ".text"\nrom = {offset}\nvram = {ENTRY:#x}\n'
                       f'size = {size}\nfunctions = [{", ".join(entries)}]\n')
    return rom, symbols


class PublicTrial(unittest.TestCase):
    def exercise(self, full):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            rom, symbols = fixture(root, full)
            work = root / "private trial"
            command = [sys.executable, "-I", "-B", HERE / "native_trial.py",
                       "--binary", BINARY, "--map", symbols, "--image", rom, "--work", work,
                       "--fields", "2", rom]
            if full:
                command.append("--keep-log")
            done = subprocess.run(command, capture_output=True, check=False, timeout=180,
                                  env=os.environ | {"PINCH64_HYBRID_CPU": "8",
                                                    "PINCH64_BUS_LOG": str(root / "other")})
            self.assertEqual(done.returncode, 0 if full else 1, done.stderr[-500:])
            self.assertFalse((root / "other").exists())
            outcome = json.loads(done.stdout)
            missed = set() if full else {"share_reached", "replay_ran_compiled"}
            expected = {name: name not in missed for name in CONDITIONS}
            self.assertEqual(outcome["conditions"], expected)
            self.assertTrue(all(type(v) is bool for v in outcome["conditions"].values()))
            self.assertIs(outcome["passed"], full)
            self.assertEqual(outcome["plan"]["functions"], 3 if full else 2)
            self.assertEqual(outcome["plan"]["outside_image"], 0)

            def read(name):
                return json.loads((work / (name + ".json")).read_bytes())

            report = read("interpreted")["report"]
            built = read("compiled")
            self.assertEqual(report, built["report"])
            self.assertEqual(report["rom_sha256"], hashlib.sha256(rom.read_bytes()).hexdigest())
            self.assertEqual(report["cpu"]["gpr"][21], 4)  # guest kernel calls
            self.assertEqual(report["drawing_percent"], 100)
            self.assertEqual(report["timing"]["costs"], {
                "slice_ticks": 3072, "burst_instruction_ticks": 1,
                "line_fill_ticks": 44, "rsp_half_ticks": 3})
            self.assertGreater(report["cpu"]["gpr"][11], 0)  # compute laps
            self.assertGreater(report["rsp"]["compiled"], 0)
            first, last = report["fields"]
            self.assertLess(report["takeover_ticks"], first["event_tick"])
            self.assertLess(first["event_tick"], last["event_tick"])
            self.assertEqual(last["at"]["faults"], 4)
            retired = last["at"]["retired"]
            share = built["share"]
            self.assertEqual(share | last["at"], outcome["share"])
            self.assertEqual(sum(share[k] for k in (
                "compiled", "interpreted", "stepped_inside", "stepped_outside")), retired)
            self.assertEqual(100 * share["compiled"] >= 95 * retired, full)

            receipt = read("recording/identity")
            self.assertEqual(receipt, outcome["recording"])
            self.assertEqual(receipt["at"], last["at"])
            self.assertEqual(receipt["contract"], outcome["contract"])
            self.assertEqual((receipt["starts"], receipt["checkpoints"]), (1, 2))
            log = work / "recording/bus.log"
            self.assertEqual(log.exists(), full)
            if full:
                self.assertEqual(hashlib.sha256(log.read_bytes()).digest(), bytes(receipt["sha256"]))
            replay = read("replay")
            self.assertEqual(outcome["replay_ran"], replay)
            self.assertEqual(replay["execution"], "untimed")
            self.assertEqual(replay["recording"], receipt)
            self.assertEqual((replay["faults"], replay["checkpoints"]), (4, 2))
            self.assertEqual(sum(replay[k] for k in ("compiled", "interpreted", "stepped")), retired)
            self.assertEqual(replay["compiled"] > replay["interpreted"], full)
            label = "full map" if full else "without compute"
            print(f'{label} compiled {share["compiled"]} of {retired} live, '
                  f'{replay["compiled"]} compiled and {replay["interpreted"]} interpreted '
                  'in replay, two checkpoints and four faults')
            return outcome, report, read("control")

    def test_all_nine_on_production_ipl3(self):
        outcome, report, control = self.exercise(True)
        self.assertEqual(control["report"], report)
        self.assertEqual(control["share"]["compiled"], 0)
        self.assertTrue(outcome["control"]["report_equal"])

    def test_equal_reports_can_miss_both_coverage_checks(self):
        self.exercise(False)


if __name__ == "__main__":
    BINARY = Path(sys.argv.pop(1)).resolve()
    unittest.main()
