# SPDX-License-Identifier: GPL-3.0-or-later
"""Exercise the actual comparator and checkpoint files with authored child reports."""
from contextlib import redirect_stderr, redirect_stdout
import hashlib
import io
import json
import os
from pathlib import Path
import runpy
import subprocess
import tempfile
import unittest
from unittest.mock import patch


sweep = runpy.run_path(str(Path(__file__).with_name("sweep.py")))
fixtures = runpy.run_path(str(Path(__file__).with_name("test_bench.py")))


class Sweep(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.cache = self.root / "matches"
        self.base = self.root / "baseline"
        self.candidate = self.root / "candidate"
        self.first = self.root / "private title.z64"
        self.second = self.root / "second.z64"
        for path in (self.base, self.candidate, self.first, self.second):
            path.write_bytes(b"\x80\x37\x12\x40" + path.name.encode().ljust(4092, b"."))
        self.change = lambda command, report: None
        self.calls = []
        self.environment = patch.dict(os.environ)
        self.environment.start()
        self.addCleanup(self.environment.stop)
        os.environ.pop("PINCH64_NATIVE_RSP", None)

    def child(self, command, capture_output, timeout, env):
        self.calls.append(command)
        self.assertTrue(capture_output)
        self.assertEqual(timeout, 10)
        self.assertIn("--controller-polls", command)
        self.assertIn("--input-digest", command)
        report = fixtures["report"]()
        if "--rsp-block-stats" in command:
            report.update(fixtures["rsp_report"](env["PINCH64_NATIVE_RSP"] == "1"))
        for field in report["fields"]:
            field["polls"] = [None] * 4
            field["audio"] = None
            field["scanout"] = None
        report.update(cartridge_sha256=hashlib.sha256(Path(command[-1]).read_bytes()).hexdigest(),
                      expansion_pak="--expansion-pak" in command, renderer=None, save=None,
                      eeprom_activity=None, state_digest="a" * 64, input_sha256="b" * 64,
                      audio={"frames": 0, "incomplete": False, "pcm_sha256": "c" * 64})
        self.change(command, report)
        return subprocess.CompletedProcess(command, 0, json.dumps(report).encode(), b"")

    def run_sweep(self, *roms, options=(), status=0):
        self.calls.clear()
        argv = ["--fields", "2", "--timeout", "10", "--cache", str(self.cache), *options,
                str(self.base), str(self.candidate), *map(str, roms)]
        out, err = io.StringIO(), io.StringIO()
        with (patch.object(subprocess, "run", self.child), redirect_stdout(out),
              redirect_stderr(err)):
            result = sweep["main"](argv)
        self.assertEqual(result, status, err.getvalue())
        self.assertNotIn("wall", out.getvalue())
        return out.getvalue(), err.getvalue()

    def test_interruption_retry_and_extension(self):
        def interrupt(command, report):
            if command[-1] == str(self.second):
                raise KeyboardInterrupt

        self.change = interrupt
        with self.assertRaises(KeyboardInterrupt):
            self.run_sweep(self.first, self.second)
        self.change = lambda *args: None
        out, _ = self.run_sweep(self.second, self.first)
        self.assertIn("matched 1, reused 1, failed 0", out)
        self.assertEqual([c[-1] for c in self.calls], [str(self.second)] * 2)
        self.assertNotIn(self.first.name, out)
        for record in self.cache.iterdir():
            self.assertNotIn(self.first.name, record.read_text())

    def test_reject_differences_and_retry_only_the_failure(self):
        def mismatch(command, report):
            if command[0] == str(self.candidate) and command[-1] == str(self.first):
                report["fields"][1]["polls"][0] = {"guest_ticks": 115, "bytes": [1, 0, 0, 0]}

        self.change = mismatch
        _, err = self.run_sweep(self.first, self.second, status=1)
        self.assertIn("/fields/1/polls/0", err)
        self.change = lambda *args: None
        self.run_sweep(self.first, self.second)
        self.assertEqual([c[-1] for c in self.calls], [str(self.first)] * 2)

    def test_input_bytes_and_recipe_are_bound(self):
        script = self.root / "local controls"
        script.write_text("A")
        options = ["--input", str(script)]
        self.run_sweep(self.first, options=options)
        self.assertIn(str(script), self.calls[0])
        self.run_sweep(self.first, options=options)
        self.assertEqual(self.calls, [])
        for path in (self.first, self.base, self.candidate, script):
            path.write_bytes(path.read_bytes()[:-1] + b"B")
            self.run_sweep(self.first, options=options)
            self.assertEqual(len(self.calls), 2)
        for extra in (["--expansion-pak"], ["--rsp-blocks", "off", "--rsp-blocks", "on"]):
            self.run_sweep(self.first, options=options + extra)
            self.assertEqual(len(self.calls), 2)

    def test_renderer_and_settings_scope_a_rendered_receipt(self):
        def rendered(command, report):
            self.assertIn("--render", command)
            report["renderer"] = "driver 1"
            report["fields"][-1]["scanout"] = {"width": 640, "height": 240, "rgb_sha256": "f" * 64}

        self.run_sweep(self.first)
        self.change = rendered
        options = ["--renderer", "driver 1"]
        self.run_sweep(self.first, options=options)
        self.assertEqual(len(self.calls), 2)
        self.run_sweep(self.first, options=options)
        self.assertEqual(self.calls, [])
        os.environ["PINCH64_RDP_DEFER"] = "0" if os.getenv("PINCH64_RDP_DEFER") != "0" else "1"
        self.run_sweep(self.first, options=options)
        self.assertEqual(len(self.calls), 2)
        self.run_sweep(self.first, options=["--renderer", "driver 2"], status=1)
        self.change = lambda cmd, report: report.update(renderer="driver 2")
        _, err = self.run_sweep(self.first, options=["--renderer", "driver 2"], status=1)
        self.assertIn("no rendered output", err)

    def test_no_receipt_for_timeout_or_incomplete_matching_reports(self):
        def timeout(command, report):
            raise subprocess.TimeoutExpired(command, 10)

        for self.change in (timeout, lambda cmd, r: r.pop("input_sha256"),
                            lambda cmd, r: r.pop("eeprom_activity"), lambda cmd, r: r.pop("save"),
                            lambda cmd, r: r.update(save={}),
                            lambda cmd, r: r.update(save=dict(kind="sram", busy=False, bytes=32768,
                                                              changed=False)),
                            lambda cmd, r: r.update(cartridge_sha256="d" * 64),
                            lambda cmd, r: r["audio"].update(incomplete=True),
                            lambda cmd, r: r["fields"].pop()):
            self.run_sweep(self.first, status=1)
            self.assertEqual(list(self.cache.iterdir()), [])

    def test_matching_corrupt_polls_and_audio_do_not_earn_checkpoints(self):
        first = {"guest_ticks": 50, "bytes": [128]}
        poll = {"guest_ticks": 90, "bytes": [0, 0, 0, 0], "count": 2, "first": first}
        segment = {"frames": 3, "clock_hz": 48681818, "clocks_per_sample": 1521}
        audio = dict(segment, incomplete=False, pcm_sha256="c" * 64, segments=[segment])

        def provide(command, report):
            report["fields"][0]["polls"][0] = poll
            report["fields"][0]["audio"] = audio
            report["audio"]["frames"] = 3

        for bad_poll, bad_audio in (
            ({}, audio), (dict(poll, bytes=[True]), audio),
            (dict(poll, count=1), audio), (dict(poll, first=dict(first, guest_ticks=99)), audio),
            (poll, None), (poll, {"incomplete": True}), (poll, dict(audio, incomplete=True)),
            (poll, dict(audio, frames=2)), (poll, dict(audio, segments=[])),
        ):
            def invalid(command, report):
                provide(command, report)
                report["fields"][0]["polls"][0] = bad_poll
                report["fields"][0]["audio"] = bad_audio

            self.change = invalid
            self.run_sweep(self.first, status=1)
            self.assertEqual(list(self.cache.iterdir()), [])
        self.change = provide
        self.run_sweep(self.first)
        self.assertEqual(len(self.calls), 2)

    def test_no_credit_for_fallback_only_or_changed_rom(self):
        def fallback(command, report):
            blocks = report["rsp_blocks"]
            if blocks["enabled"]:
                blocks.update(fixtures["rsp_report"]()["rsp_blocks"])
                blocks["issued"] = {"generated": 0, "helpers": 1, "jumps": 1, "outside": 3}

        def no_vi(command, report):
            for field in report["fields"]:
                field["outcome"] = "no_field"

        self.change = no_vi
        _, err = self.run_sweep(self.first, status=1)
        self.assertIn("no VI field", err)
        self.change = fallback
        _, err = self.run_sweep(self.first, options=["--rsp-blocks", "off", "--rsp-blocks", "on"],
                                status=1)
        self.assertIn("no generated work", err)

        def mutate(command, report):
            if command[0] == str(self.candidate):
                self.first.write_bytes(b"changed")

        self.change = mutate
        _, err = self.run_sweep(self.first, status=1)
        self.assertIn("changed during comparison", err)
        self.assertEqual(list(self.cache.iterdir()), [])

    def test_bad_marker_is_neither_trusted_nor_overwritten(self):
        self.run_sweep(self.first)
        path, = self.cache.iterdir()
        path.write_text("damaged")
        _, err = self.run_sweep(self.first, status=1)
        self.assertIn("invalid checkpoint", err)
        self.assertEqual(path.read_text(), "damaged")
        self.assertEqual(self.calls, [])

    def test_short_input_can_be_repaired_without_a_stale_match(self):
        original = self.first.read_bytes()
        self.first.write_bytes(original[:-1])
        _, error = self.run_sweep(self.first, status=1)
        self.assertIn("length", error)
        self.assertEqual(self.calls, [])
        self.assertEqual(list(self.cache.iterdir()), [])
        self.first.write_bytes(original)
        self.run_sweep(self.first)
        self.assertEqual(len(self.calls), 2)
        self.run_sweep(self.first)
        self.assertEqual(self.calls, [])

    def test_swapped_content_is_bound_to_canonical_identity(self):
        raw = self.first.read_bytes()
        expected = hashlib.sha256(raw).hexdigest()
        for width in (2, 4):
            swapped = b"".join(raw[i:i + width][::-1] for i in range(0, len(raw), width))
            self.first.write_bytes(swapped)
            self.assertEqual(sweep["cartridge"](self.first),
                             (hashlib.sha256(swapped).hexdigest(), expected))
