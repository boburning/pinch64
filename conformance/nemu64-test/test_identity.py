# SPDX-License-Identifier: GPL-3.0-or-later
"""A resumed skip must describe the same inputs as its original guest stop."""

import argparse
import contextlib
import copy
import io
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

import walk


class IdentityTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        self.source = self.root / "source"
        self.source.mkdir()
        self.git("init", "-q")
        (self.source / ".gitignore").write_text("target/\n")
        self.probe = self.source / "src/tests/mod.rs"
        self.probe.parent.mkdir(parents=True)
        self.probe.write_text("original expectation\n")
        self.git("add", ".")
        self.git("-c", "user.name=Fixture", "-c", "user.email=fixture@example.invalid",
                 "commit", "-qm", "authored input")
        self.revision = self.git("rev-parse", "HEAD").strip()
        self.probe.write_text("original expectation\nskip hook\n")
        self.patch_file = self.root / "skip.patch"
        self.patch_file.write_text(self.git("diff", "--no-ext-diff"))
        self.binary = self.root / "pinch64"
        self.binary.write_bytes(b"first staged executable")
        self.out = self.root / "results"
        self.out.mkdir()
        self.args = argparse.Namespace(
            nemu_dir=str(self.source), pinch64=str(self.binary), out_dir=str(self.out),
            pinch64_source=None, fields=2, render=False, engine="reference",
        )
        self.enterContext(patch.object(walk, "REVISION", self.revision))
        self.enterContext(patch.object(walk, "PATCH", self.patch_file))

    def git(self, *args):
        return subprocess.check_output(["git", *args], cwd=self.source, text=True,
                                       stderr=subprocess.PIPE)

    def identity(self):
        return walk.run_identity(self.args)

    def main(self, *extra):
        argv = ["walk.py", str(self.source), str(self.binary), str(self.out),
                "--fields", "2", "--no-render", *extra]
        with patch.object(sys, "argv", argv), contextlib.redirect_stdout(io.StringIO()):
            walk.main()

    def assert_resume_refused(self):
        for name in ("output.txt", "report.json", "baseline.json"):
            (self.out / name).write_text("retained evidence")
        before = {p.name: p.read_bytes() for p in self.out.iterdir()}
        with patch.object(walk, "run_rom") as run, self.assertRaisesRegex(
            SystemExit, "cannot resume.*fresh output directory"
        ):
            self.main("--resume")
        run.assert_not_called()
        self.assertEqual({p.name: p.read_bytes() for p in self.out.iterdir()}, before)

    def report(self, output="Running Good...\n"):
        return {
            "pinch64_version": "fixture-version",
            "host": {"os": "fixture-os", "arch": "fixture-arch"},
            "renderer": None, "cartridge_sha256": "a" * 64,
            "execution": {"native_retired": 7},
            "fields": [{"ticks": 10}], "halt": None,
            "is_viewer": {"output": output, "output_found": "Finished in" in output},
        }

    def test_executable_source_patch_and_options_are_bound(self):
        original = self.identity()
        self.assertIsNone(original["pinch64_source"])
        self.assertEqual(original["source_provenance"], "unavailable")
        self.binary.write_bytes(b"new executable at the same path")
        self.assertNotEqual(self.identity(), original)
        self.binary.write_bytes(b"first staged executable")
        self.assertEqual(self.identity(), original)

        # HEAD stays fixed for both staged and untracked edits.
        extra = self.source / "another.rs"
        extra.write_text("different expectation\n")
        untracked = self.identity()
        self.assertNotEqual(untracked, original)
        self.git("add", "another.rs")
        self.assertEqual(self.identity(), untracked)
        self.git("reset", "-q", "HEAD", "another.rs")
        extra.unlink()
        self.assertEqual(self.identity(), original)
        (self.source / "target").mkdir()
        (self.source / "target" / "artifact").write_text("disposable output")
        self.assertEqual(self.identity(), original)

        self.patch_file.write_text(self.patch_file.read_text() + "\n")
        self.assertNotEqual(self.identity(), original)
        for key, value in (("fields", 3), ("render", True), ("engine", "native")):
            args = copy.copy(self.args)
            setattr(args, key, value)
            with self.subTest(option=key):
                changed = walk.run_identity(args)
                self.assertNotEqual(changed["options"], original["options"])

    def test_environment_values_are_not_published(self):
        with patch.dict(os.environ, {"RUSTFLAGS": "private-path", "CARGO_REGISTRY_TOKEN": "secret",
                                     "PINCH64_LIBRARY_HOST": "private-service",
                                     "PINCH64_RDP_DEFER": "0", "PINCH64_NATIVE_RSP": "1"}):
            identity = self.identity()
        self.assertNotIn("private-path", json.dumps(identity))
        overrides = identity["environment_sha256"]
        self.assertNotIn("CARGO_REGISTRY_TOKEN", overrides)
        self.assertNotIn("PINCH64_LIBRARY_HOST", overrides)
        self.assertIn("PINCH64_RDP_DEFER", overrides)
        self.assertIn("PINCH64_NATIVE_RSP", overrides)
        self.assertNotEqual(identity, self.identity())

    def test_upstream_runner_needs_no_patch_and_partial_hook_is_refused(self):
        hooked = self.identity()
        self.assertIsNotNone(hooked["skip_patch_sha256"])
        self.probe.write_text("original expectation\npartial hook\n")
        with self.assertRaisesRegex(SystemExit, "cannot check ROM source"):
            self.identity()
        self.probe.write_text("original expectation\n")
        self.patch_file.unlink()
        upstream = self.identity()
        self.assertIsNone(upstream["skip_patch_sha256"])
        self.assertNotEqual(upstream["nemu64_source_sha256"], hooked["nemu64_source_sha256"])

    def test_switching_to_hook_during_an_upstream_run_cannot_publish_results(self):
        patched = self.probe.read_text()
        self.probe.write_text("original expectation\n")

        def changed(*_):
            self.probe.write_text(patched)
            return [], self.report()

        with patch.object(walk, "run_rom", side_effect=changed), self.assertRaisesRegex(
            SystemExit, "walk inputs changed"
        ):
            self.main()
        self.assertEqual({p.name for p in self.out.iterdir()}, {"skips.json"})
        record = json.loads((self.out / "skips.json").read_text())
        self.assertIsNone(record["identity"]["skip_patch_sha256"])
        self.assertEqual(record["skips"], {})

    def test_upstream_walk_and_resume_record_no_hook(self):
        self.probe.write_text("original expectation\n")
        report = self.report("Running Good...\n"
                             "Finished in 0.12s. Base: Failed 0 of 1 tests (100% success rate)\n")
        with patch.object(walk, "run_rom", return_value=([], report)) as run:
            self.main()
            before = {p.name: p.read_bytes() for p in self.out.iterdir()}
            self.main("--resume")
        self.assertEqual([call.args[1] for call in run.call_args_list], [{}, {}])
        self.assertEqual({p.name: p.read_bytes() for p in self.out.iterdir()}, before)
        baseline = json.loads(before["baseline.json"])
        self.assertIsNone(baseline["identity"]["skip_patch_sha256"])
        self.assertIsNone(baseline["nemu64_test"]["skip_patch_sha256"])
        self.assertEqual(baseline["tests"], [{"name": "Good", "status": "pass"}])

    def test_resume_cannot_switch_hooks_or_supply_skips_to_upstream(self):
        patched = self.probe.read_text()
        original = "original expectation\n"
        hooked = self.identity()
        self.probe.write_text(original)
        upstream = self.identity()
        for source, identity, skips in [
            (original, hooked, {}),
            (patched, upstream, {}),
            (original, upstream, {"Bad": "fabricated stop"}),
        ]:
            with self.subTest(source=source, skips=skips):
                self.probe.write_text(source)
                self.git("add", "src/tests/mod.rs")
                walk.save_skips(self.out / "skips.json", identity, skips)
                self.assert_resume_refused()

    def test_incompatible_and_legacy_resume_preserve_all_outputs_without_running(self):
        path = self.out / "skips.json"
        identity = self.identity()
        valid = {"format": "pinch64-nemu64-skips", "version": 1,
                 "identity": identity, "skips": {"Blocked": "old stop"}}
        wrong = copy.deepcopy(valid)
        wrong["identity"]["pinch64_sha256"] = "b" * 64
        malformed = copy.deepcopy(valid)
        malformed["skips"] = {"two\ntests": "invalid"}
        for record in ({"Blocked": "legacy stop"}, wrong, malformed):
            with self.subTest(record=record):
                path.write_text(json.dumps(record))
                self.assert_resume_refused()

    def test_compatible_resume_keeps_stop_and_reports_observed_identity(self):
        identity = self.identity()
        walk.save_skips(self.out / "skips.json", identity, {"Blocked": "old stop"})
        report = self.report("Skipping Blocked...\nRunning Good...\n"
                             "Finished in 0.12s. Base: Failed 0 of 1 tests (100% success rate)\n")
        with patch.object(walk, "run_rom", return_value=(["cartridge", "run", "ROM.z64"], report)) as run:
            self.main("--resume")
        self.assertEqual(run.call_args.args[1], {"Blocked": "old stop"})
        baseline = json.loads((self.out / "baseline.json").read_text())
        self.assertEqual(baseline["version"], 2)
        self.assertEqual(baseline["identity"], identity)
        self.assertEqual(baseline["observed"]["execution"], {"native_retired": 7})
        self.assertEqual(baseline["observed"]["host"], report["host"])
        self.assertEqual(baseline["tests"][0]["stop"], "old stop")
        self.assertEqual(json.loads((self.out / "report.json").read_text()), report)

    def test_changed_inputs_during_round_cannot_publish_skips_or_baseline(self):
        def changed(*_):
            self.binary.write_bytes(b"replacement during guest work")
            return [], self.report()

        with patch.object(walk, "run_rom", side_effect=changed), self.assertRaisesRegex(
            SystemExit, "walk inputs changed"
        ):
            self.main()
        self.assertEqual(json.loads((self.out / "skips.json").read_text())["skips"], {})
        self.assertFalse((self.out / "baseline.json").exists())
        self.assertFalse((self.out / "report.json").exists())

    def test_fresh_run_cannot_leave_a_stale_baseline_or_clear_skips(self):
        old = self.out / "baseline.json"
        old.write_text("last completed result")
        with patch.object(walk, "run_rom") as run, self.assertRaisesRegex(
            SystemExit, "results already exist"
        ):
            self.main()
        run.assert_not_called()
        self.assertEqual(old.read_text(), "last completed result")

    def test_atomic_skip_publication_retains_previous_record_on_failure(self):
        path = self.out / "skips.json"
        walk.save_skips(path, self.identity(), {})
        before = path.read_bytes()
        with patch.object(os, "replace", side_effect=OSError("injected publication failure")):
            with self.assertRaisesRegex(OSError, "injected publication"):
                walk.save_skips(path, self.identity(), {"Blocked": "stop"})
        self.assertEqual(path.read_bytes(), before)
        self.assertEqual(list(self.out.iterdir()), [path])


if __name__ == "__main__":
    unittest.main()
