# SPDX-License-Identifier: GPL-3.0-or-later
"""Exercise the one-shot command without a toolchain download or a real checkout."""

import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest

SCRIPT = Path(__file__).with_name("cargo-scratch.sh").resolve()


@unittest.skipUnless(os.name == "posix" and shutil.which("sh"), "requires sh")
class Scratch(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory(prefix="cargo fixture ")
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        (self.root / "Cargo.toml").touch()
        self.existing = self.root / "target"
        self.existing.mkdir()
        (self.existing / "keep").write_text("receipt")
        cargo = self.root / "cargo"
        cargo.write_text("""#!/bin/sh
set -eu
test "$CARGO_TARGET_DIR" = "$CARGO_BUILD_BUILD_DIR"
case "$CARGO_TARGET_DIR" in
    "$PWD"/.local/cargo.*/target) ;;
    *) exit 91 ;;
esac
case "$1" in
    clean)
        test "$2" = --frozen
        test "$3" = --manifest-path
        test "$4" = "$PWD/Cargo.toml"
        test "$5" = --target-dir
        test "$6" = "$CARGO_TARGET_DIR"
        rmdir "$CARGO_TARGET_DIR"
        echo cleaned ;;
    *)
        test "$2" = --locked
        mkdir "$CARGO_TARGET_DIR"
        exit "${RESULT:-0}" ;;
esac
""")
        cargo.chmod(0o700)

    def invoke(self, *args, result=0):
        env = dict(os.environ, PATH=str(self.root) + ":" + os.environ["PATH"],
                   RESULT=str(result), CARGO_TARGET_DIR=str(self.existing),
                   CARGO_BUILD_BUILD_DIR=str(self.existing))
        run = subprocess.run(["sh", str(SCRIPT), *args], cwd=self.root, env=env,
                             capture_output=True, text=True)
        self.assertEqual((self.existing / "keep").read_text(), "receipt")
        return run

    def test_release_after_success(self):
        run = self.invoke("run", "--", "--version")
        self.assertEqual(run.returncode, 0, run.stderr)
        self.assertEqual(run.stdout.strip(), "cleaned")
        self.assertFalse(list((self.root / ".local").iterdir()))

    def test_keep_on_failure(self):
        run = self.invoke("test", result=17)
        self.assertEqual(run.returncode, 17)
        self.assertNotIn("cleaned", run.stdout)
        self.assertEqual(len(list(self.root.glob(".local/cargo.*/target"))), 1)

    def test_refuse_redirects_and_retained_builds(self):
        for args in (("clean",), ("test", "--no-run"), ("check", "--timings"), ("check", "--target-dir=target"),
                     ("run", "--config", "build.build-dir='target'")):
            self.assertEqual(self.invoke(*args).returncode, 2)
        (self.root / ".local").symlink_to(self.existing)
        self.assertNotEqual(self.invoke("check").returncode, 0)
        self.assertEqual(list(self.existing.iterdir()), [self.existing / "keep"])
