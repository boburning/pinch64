#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Check the private fallback file against authored cartridges and a separate run."""
import hashlib
import json
import os
from pathlib import Path
import runpy
import shutil
import subprocess
import sys
import tempfile
import unittest

HERE = Path(__file__).resolve().parent
TRIAL = runpy.run_path(str(HERE / "check_native_trial.py"))
ROM = TRIAL["GUEST"]["ROM"]
PLAN = runpy.run_path(str(HERE / "native_plan.py"))
ENTRY = TRIAL["ENTRY"]
LIMIT = 262144
PATHS = ("interpreted", "stepped_inside", "stepped_outside")


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


class Fallback(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        # Install the caller and start the RSP, but omit the hot loop.
        self.rom, self.symbols = TRIAL["fixture"](self.root, False)
        self.plan = self.root / "private plan"
        self.output = self.root / "fallback words"
        self.make_plan()

    def make_plan(self):
        sections = PLAN["share"]["map_of"](self.symbols.read_bytes())
        lines, _ = PLAN["plan"](sections, self.rom.read_bytes())
        self.plan.write_bytes("".join(line + "\n" for line in lines).encode("ascii"))

    def invoke(self, *args, fields=1, status=0, env=None):
        result = subprocess.run([BINARY, "cartridge", "run", self.rom, "--fields", str(fields), *args],
                                capture_output=True, check=False, timeout=90, umask=0, env=env)
        self.assertEqual(result.returncode, status, result.stderr[-500:])
        if status:
            self.assertEqual(result.stdout, b"")
            self.assertNotIn(os.fsencode(self.root), result.stderr)
            return result.stderr
        return json.loads(result.stdout)

    def observe(self, *args, **options):
        return self.invoke("--plan", self.plan, "--fallback-record", self.output,
                           "--fallback-map", self.symbols, *args, **options)

    def record(self, run, limit=LIMIT, derived=None):
        self.assertEqual(self.output.stat().st_mode & 0o777, 0o600)
        raw = self.output.read_bytes()
        self.assertLess(len(raw), 32 * 1024**2)
        self.assertNotIn(os.fsencode(self.root), raw)
        data = json.loads(raw)
        self.assertEqual(set(data), {
            "format", "version", "inputs", "interval", "timing", "drawing_percent", "share",
            "limit", "observations_complete", "words", "call_targets", "unknown",
            "dropped", "unrepresentable", "idle_ticks", "idle_budget"})
        self.assertEqual((data["format"], data["version"]), ("pinch64-native-fallback", 1))
        report = run["report"]
        fields = report["fields"]
        self.assertEqual(data["interval"], {
            "requests": len(fields),
            "events": sum(stop["event_tick"] is not None for stop in fields),
            "takeover_ticks": report["takeover_ticks"],
            "last": fields[-1], "state_digest": report["state_digest"]})
        self.assertEqual(data["share"], run["share"])
        self.assertEqual(data["timing"], report["timing"])
        self.assertEqual(data["drawing_percent"], 100)
        inputs = data["inputs"]
        self.assertRegex(inputs["runtime_sha256"], r"^[a-f0-9]{64}$")
        self.assertEqual(inputs, {
            "runtime_sha256": inputs["runtime_sha256"],
            "rom_sha256": report["rom_sha256"], "map_sha256": digest(self.symbols),
            "plan_sha256": digest(self.plan),
            "derived_image_sha256": digest(derived) if derived else None})
        self.assertEqual(data["limit"], limit)
        self.assertEqual(data["call_targets"], [])
        pairs = {}
        for pc, word, *counts in data["words"]:
            self.assertEqual(pc % 4, 0)
            for n in (pc, word, *counts):
                self.assertIs(type(n), int)
                self.assertGreaterEqual(n, 0)
            self.assertLess(max(pc, word), 2**32)
            self.assertEqual(len(counts), len(PATHS))
            self.assertGreater(sum(counts), 0)
            pairs[pc, word] = counts
        self.assertEqual(len(pairs), len(data["words"]))
        self.assertEqual(list(pairs), sorted(pairs))
        self.assertLessEqual(len(pairs), limit)
        self.assertEqual(data["unknown"], [0] * 3)
        self.assertEqual(data["unrepresentable"], [0] * 3)
        for i, path in enumerate(PATHS):
            self.assertEqual(sum(row[i] for row in pairs.values()) + data["dropped"][i],
                             run["share"][path])
        self.assertIs(data["observations_complete"], not any(data["dropped"]))
        self.assertEqual(run["fallback"], {
            "sha256": hashlib.sha256(raw).hexdigest(), "inputs": inputs,
            "pairs": len(pairs), "observations_complete": data["observations_complete"]})
        return data, pairs

    def test_actual_words_preserve_dispatch_state_and_bus_bytes(self):
        first, other = self.root / "first", self.root / "other"
        plain = self.invoke("--plan", self.plan, "--record", first, fields=2)
        self.assertNotIn("fallback", plain)
        self.assertFalse(self.output.exists())
        observed = self.observe("--record", other, fields=2)
        self.assertEqual(plain["report"], observed["report"])
        self.assertEqual(plain["share"], observed["share"])
        self.assertGreater(observed["share"]["compiled"], 0)
        for name in ("bus.log", "identity.json"):
            self.assertTrue((first / name).read_bytes() == (other / name).read_bytes())
        data, pairs = self.record(observed)
        with (first / "bus.log").open("rb") as stream:
            tag = b"pinch64/hybrid-bus/v2\0"
            self.assertEqual(stream.read(len(tag)), tag)
            self.assertEqual(data["inputs"]["runtime_sha256"], stream.read(32).hex())
        self.assertTrue(data["observations_complete"])
        self.assertEqual(data["interval"]["events"], 2)
        self.assertEqual(data["interval"]["last"]["at"]["faults"], 4)
        for pc, word in [(0x80000180, 0x401A7000), (0x80000188, 0x409A7000),
                         (0x80000190, 0x42000018)]:
            self.assertEqual(pairs[pc, word], [0, 0, 4])
        self.assertEqual(pairs[0x8000018C, 0x26B50001], [4, 0, 0])
        self.assertEqual(pairs[ENTRY, 0x40806000], [0, 1, 0])
        self.assertNotIn((ENTRY + 4, 0x3C08A000), pairs)  # generated LUI
        self.assertNotIn(0x0000000C, {word for pc, word in pairs if ENTRY <= pc < ENTRY + 256})
        # Each completed compute lap increments t3 once before the back edge.
        words = TRIAL["GUEST"]["guest"]()
        increment = ENTRY + 4 * (len(words) - 16 - 3)
        laps = observed["report"]["cpu"]["gpr"][11]
        self.assertGreater(laps, 1000)
        self.assertEqual(pairs[increment, 0x256B0001], [laps, 0, 0])

    def test_cap_and_normalized_cartridge_with_a_separate_map_image(self):
        image = self.root / "derived"
        cart = self.rom.read_bytes()
        image.write_bytes(cart + b"derived image only")
        original = digest(self.rom)
        swapped = bytearray(cart)
        swapped[0::2], swapped[1::2] = cart[1::2], cart[0::2]
        self.rom.write_bytes(swapped)
        self.assertNotEqual(original, digest(self.rom))
        observed = self.observe("--derived-image", image, "--fallback-limit", "1")
        data, pairs = self.record(observed, limit=1, derived=image)
        self.assertEqual(data["inputs"]["rom_sha256"], original)
        self.assertEqual(list(pairs), [(0x803FF880, 0x27BDFFA0)])  # first IPL3 word at takeover
        self.assertFalse(data["observations_complete"])
        self.assertTrue(all(n > 0 for n in data["dropped"]))

    def test_store_replacement_and_idle_budget_are_distinct(self):
        words = [0x3C08A000, 0x3C092410, 0x3529002A, 0x24110000,
                 0xAD090410,  # SW at 80000410 installs ADDIU s0, zero, 42 over itself
                 0x1220FFFE, 0x26310001, 0x1000FFFF, 0] + [0] * 16
        self.rom.write_bytes(ROM["image"](words))
        self.symbols.write_text('[[section]]\nname = ".text"\nrom = 4096\nvram = 0x80000400\n'
                                'size = 16\nfunctions = [{ name = "setup", vram = 0x80000400, size = 16 }]\n')
        self.make_plan()
        observed = self.observe("--fallback-limit", str(LIMIT))
        data, pairs = self.record(observed)
        self.assertEqual(observed["report"]["cpu"]["gpr"][16:18], [42, 2])
        for word in (0xAD090410, 0x2410002A):
            self.assertEqual(pairs[0x80000410, word], [1, 0, 0])
        self.assertEqual(data["interval"]["events"], 0)
        self.assertIsNone(data["interval"]["last"]["event_tick"])
        self.assertGreaterEqual(data["idle_ticks"], data["idle_budget"])
        self.assertGreater(data["idle_budget"], 0)
        self.assertNotIn((0x8000041C, 0x1000FFFF), pairs)

    def test_refuse_incomplete_requests_and_inputs_without_naming_them(self):
        plan = ("--plan", self.plan)
        record = ("--fallback-record", self.output)
        symbols = ("--fallback-map", self.symbols)
        for args in [(*record, *symbols), (*plan, *record), (*plan, *symbols),
                     (*plan, "--derived-image", self.rom), (*plan, "--fallback-limit", "1")]:
            self.invoke(*args, status=2)
        self.observe("--fallback-limit", "0", status=2)
        self.observe("--fallback-limit", str(LIMIT + 1), status=1)
        self.observe("--derived-image", self.root / "absent", status=1)
        special = self.root / "pipe"
        os.mkfifo(special)
        self.observe("--derived-image", special, status=1)
        huge = self.root / "too big"
        with huge.open("wb") as file:
            file.truncate(64 * 1024**2 + 1)
        self.observe("--derived-image", huge, status=1)
        good = self.symbols.read_bytes()
        for bad in (b"", b" \n", b"\xff"):
            self.symbols.write_bytes(bad)
            self.observe(status=1)
        self.symbols.write_bytes(good)
        self.plan.write_bytes(b"private-invalid-input")
        self.assertNotIn(b"private-invalid-input", self.observe(status=1))
        self.assertFalse(self.output.exists())

    def test_stop_and_output_collisions_leave_no_new_record(self):
        self.observe("--record", self.output, status=1)
        self.assertFalse(self.output.exists())
        old = self.output
        self.output = self.root / "both" / "bus.log"
        self.observe("--record", self.output.parent, status=1)
        self.assertFalse(self.output.parent.exists())
        self.output = old
        self.output.write_bytes(b"previous")
        self.observe(status=1)
        self.assertEqual(self.output.read_bytes(), b"previous")
        self.output.unlink()
        original = self.plan.read_bytes()
        self.output.symlink_to(self.plan)
        self.observe(status=1)
        self.assertTrue(self.output.is_symlink())
        self.assertEqual(self.plan.read_bytes(), original)
        self.output.unlink()
        missing = self.root / "missing"
        self.output.symlink_to(missing)
        self.observe(status=1)
        self.assertTrue(self.output.is_symlink())
        self.assertFalse(missing.exists())
        self.output.unlink()
        # Reach a reserved CACHE word after startup, with code active.
        words = [0x24110007, 0xBD120000] + [0] * 15
        self.rom.write_bytes(ROM["image"](words))
        self.symbols.write_text('[[section]]\nname = ".text"\nrom = 4096\nvram = 0x80000400\n'
                                'size = 8\nfunctions = [{ name = "stop", vram = 0x80000400, size = 8 }]\n')
        self.make_plan()
        failed = self.root / "failed"
        error = self.observe("--record", failed, status=1)
        self.assertTrue(error.startswith(b"cartridge stopped"), error)
        self.assertNotIn(b"bd120000", error.lower())
        self.assertTrue((failed / "bus.log").is_file())
        self.assertFalse((failed / "identity.json").exists())
        self.assertFalse(self.output.exists())

    def test_refuse_a_new_destination_arriving_during_compilation(self):
        # Insert the competing writer after the initial path check. Still
        # use the real compiler and let the guest complete its request.
        clang = self.root / "clang"
        clang.write_text('#!/bin/sh\nif [ "$1" = "--version" ]; then\n'
                         '  printf previous > "$DESTINATION"\nfi\nexec "$COMPILER" "$@"\n')
        clang.chmod(0o700)
        env = os.environ | {"PATH": f"{self.root}:{os.environ['PATH']}",
                            "DESTINATION": str(self.output), "COMPILER": shutil.which("clang")}
        self.assertIn(b"cannot publish", self.observe(status=1, env=env))
        self.assertEqual(self.output.read_bytes(), b"previous")
        self.assertEqual(list(self.root.glob("*.partial")), [])


if __name__ == "__main__":
    BINARY = Path(sys.argv.pop(1)).resolve()
    unittest.main()
