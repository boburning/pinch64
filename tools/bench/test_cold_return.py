# SPDX-License-Identifier: GPL-3.0-or-later
"""Exercise both launches with controlled cartridge reports and real save files."""
from contextlib import redirect_stderr, redirect_stdout
import hashlib
import io
import json
from pathlib import Path
import runpy
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

replay = runpy.run_path(str(Path(__file__).with_name("cold_return.py")))
fixtures = runpy.run_path(str(Path(__file__).with_name("test_bench.py")))
BLANK = b"\xff" * 512
EARNED = b"\x20" + BLANK[1:]
RESUMED = b"\x21" + BLANK[1:]


def sha(data):
    return hashlib.sha256(data).hexdigest()


class ColdReturn(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.build = self.root / "player"
        self.build.write_bytes(b"test build")
        self.rom = self.root / "private.z64"
        self.rom.write_bytes(b"authored image")
        self.argv = ["cold_return.py", str(self.build), str(self.rom), "--timeout", "10",
                     "--earn", "start", "1", sha(EARNED), "--resume", "continue", "1",
                     sha(RESUMED), "--poll", "1", "40000000"]
        self.calls = 0
        self.fills = (None, None)
        self.alter = lambda report: None

    def child(self, command, *, cwd, capture_output, check, timeout):
        self.calls += 1
        self.assertTrue(capture_output and check and timeout == 10)
        self.assertEqual(command[0], self.build)
        self.assertIn("--controller-polls", command)
        output = command[command.index("--save-out") + 1]
        self.assertEqual(output.parent, cwd)
        self.assertFalse(output.exists())
        if self.calls == 1:
            self.assertNotIn("--save", command)
            initial, final = BLANK, EARNED
            self.first = output
        else:
            self.assertEqual(command[command.index("--save") + 1], self.first)
            self.assertEqual(self.first.read_bytes(), EARNED)
            initial, final = EARNED, EARNED if "--render" in command else RESUMED
        output.write_bytes(final)
        render = "--render" in command
        poll = {"count": 1, "guest_ticks": 50, "bytes": [64, 0, 0, 0]}
        report = {
            "version": 2, "format": "pinch64-cartridge-run", "requested_fields": 1,
            "expansion_pak": False, "renderer": "test" if render else None, "halt": None,
            "cartridge_sha256": sha(self.rom.read_bytes()),
            "save_written": True, "save": {"busy": False, "kind": "eeprom", "bytes": 512,
                "changed": initial != final, "initial_sha256": sha(initial), "final_sha256": sha(final)},
            "fields": [{"index": 1, "outcome": "field", "ticks": 100, "polls": [poll, None, None, None],
                        "scanout": {"rgb_sha256": "a" * 64} if render else None}],
        }
        if "--native" in self.argv:
            self.assertEqual(command[command.index("--engine") + 1], "native")
            self.assertIn("--require-native-retirement", command)
            stats = fixtures["native_report"]()["execution"]
            fills = self.fills[self.calls - 1]
            if fills is not None:
                stats["data_fills"] = fills
            report["execution"] = stats
        if self.calls == 2:
            self.alter(report)
        return subprocess.CompletedProcess(command, 0, json.dumps(report).encode())

    def run_case(self, failure=None):
        out = io.StringIO()
        with (patch.object(sys, "argv", self.argv), patch.object(subprocess, "run", self.child),
              redirect_stdout(out), redirect_stderr(io.StringIO())):
            if failure:
                with self.assertRaisesRegex(SystemExit, failure):
                    replay["main"]()
                self.assertEqual(out.getvalue(), "")
            else:
                replay["main"]()
                self.assertEqual(json.loads(out.getvalue())["resume"]["save_bytes"], 512)
                self.assertNotIn("private", out.getvalue())
                self.assertNotIn(sha(EARNED), out.getvalue())
        if self.calls:
            self.assertFalse(self.first.exists())

    def test_fresh_process_with_only_committed_progress(self):
        self.run_case()
        self.assertEqual(self.calls, 2)

    def test_native_fills_can_vary_but_the_schema_must_match_on_reopen(self):
        self.argv.append("--native")
        for fills, reason in (
            ((None, None), None),
            ((0, 2), None),
            ((2, 0), None),
            ((None, 0), "resume: .*data_fills availability changed"),
            ((2, None), "resume: .*data_fills availability changed"),
            ((False, 0), "earn: .*unsigned 64-bit integer execution.data_fills"),
            ((1, 7), "resume: .*fills exceed memory transfers"),
        ):
            with self.subTest(fills=fills):
                self.calls = 0
                self.fills = fills
                self.run_case(reason)
                self.assertEqual(self.calls, 1 if reason and reason.startswith("earn:") else 2)

    def test_wrong_earned_progress_stops_before_reopen(self):
        self.argv[self.argv.index(sha(EARNED))] = "f" * 64
        self.run_case("earn: committed progress")
        self.assertEqual(self.calls, 1)

    def test_unchanged_save_requires_matching_image_and_poll(self):
        self.argv[self.argv.index(sha(RESUMED))] = sha(EARNED)
        self.run_case("2")
        self.assertEqual(self.calls, 0)
        self.argv.extend(("--render", "--resume-rgb", "a" * 64))
        self.run_case()
        self.calls = 0
        self.argv[-1] = "b" * 64
        self.run_case("unexpected final resumed frame")

    def test_incomplete_or_inconsistent_return_fails(self):
        for reason, alter in (
            ("mounted", lambda r: r["save"].update(initial_sha256=sha(BLANK))),
            ("completed", lambda r: r["save"].update(busy=True)),
            ("completed", lambda r: r.update(save_written=False)),
            ("differs", lambda r: r["save"].update(final_sha256=sha(EARNED))),
            ("controller", lambda r: r["fields"][0].update(polls=[None] * 4)),
            ("invalid controller", lambda r: r["fields"][0]["polls"][0].update(count=0)),
            ("interval", lambda r: r["fields"][0]["polls"][0].update(guest_ticks=101)),
            ("changed on disk", lambda r: self.first.write_bytes(BLANK)),
            ("cartridge", lambda r: r.update(cartridge_sha256="0" * 64)),
        ):
            with self.subTest(reason=reason):
                self.calls = 0
                self.alter = alter
                self.run_case(f"resume: .*{reason}")
