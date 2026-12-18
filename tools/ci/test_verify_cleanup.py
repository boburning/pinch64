# SPDX-License-Identifier: GPL-3.0-or-later
"""Run the verifier against disposable local repositories, without network access."""

import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest

SCRIPT = Path(__file__).with_name("verify_cleanup.py").resolve()


class Cleanup(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory(prefix="cleanup test ")
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name).resolve()
        # A hook can export absolute Git paths into the test process. Even the
        # first init must be isolated from the caller's index and checkout.
        self.env = {k: v for k, v in os.environ.items() if not k.upper().startswith("GIT_")}
        self.env.update(GIT_CONFIG_NOSYSTEM="1", GIT_CONFIG_GLOBAL=os.devnull,
                        GIT_TEMPLATE_DIR="")
        self.main = self.root / "main"
        self.main.mkdir()
        self.git("init", "-q")
        self.git("-c", "user.name=Test", "-c", "user.email=test@example.invalid",
                 "-c", "commit.gpgSign=false", "commit", "-q", "--allow-empty", "-m", "base")
        self.task = self.root / "task with spaces"
        self.git("worktree", "add", "-q", "-b", "task", self.task)
        self.other = self.root / "comparison"
        self.git("worktree", "add", "-q", "--detach", self.other)

    def git(self, *args):
        subprocess.run(["git", *args], cwd=self.main, env=self.env, check=True)

    def cli(self, *args, receipt="", code=0, cwd=None):
        result = subprocess.run([sys.executable, "-I", SCRIPT, *args], input=receipt,
                                cwd=cwd or self.main, env=self.env, text=True, capture_output=True)
        self.assertEqual(result.returncode, code, result.stderr)
        return result.stderr if code else result.stdout

    def test_multiple_owned_and_unrelated(self):
        receipt = self.cli("capture", self.task, self.other)
        nested = self.other / "target/variant/x86_64-unknown-linux-gnu/release"
        nested.mkdir(parents=True)
        evidence = nested / "keep"
        evidence.write_bytes(b"result")
        self.git("worktree", "remove", self.task)
        self.assertIn("still registered", self.cli("verify", receipt=receipt, code=1))
        self.assertEqual(evidence.read_bytes(), b"result")
        # Simulate the owner's separate preservation and retirement step.
        evidence.rename(self.root / "preserved")
        self.git("worktree", "remove", self.other)
        self.assertIn("2 recorded", self.cli("verify", receipt=receipt))
        self.assertTrue(self.main.exists())

    def test_stale_registration(self):
        receipt = self.cli("capture", self.task)
        shutil.rmtree(self.task)
        self.assertIn("still registered", self.cli("verify", receipt=receipt, code=1))

    def test_moved_and_recreated_paths(self):
        receipt = self.cli("capture", self.task)
        moved = self.root / "moved"
        self.git("worktree", "move", self.task, moved)
        self.assertIn("metadata remains", self.cli("verify", receipt=receipt, code=1))
        self.git("worktree", "remove", moved)
        self.cli("verify", receipt=receipt)
        self.assertTrue(self.other.is_dir())
        self.task.mkdir()
        self.assertIn("directory entry", self.cli("verify", receipt=receipt, code=1))

    @unittest.skipUnless(os.name == "posix", "requires symlink support")
    def test_dangling_link(self):
        alias = self.root / "alias"
        alias.symlink_to(self.other)
        self.cli("capture", alias, code=2)
        receipt = self.cli("capture", self.other)
        self.git("worktree", "remove", self.other)
        self.other.symlink_to(self.root / "missing")
        self.cli("verify", receipt=receipt, code=1)
        self.assertTrue(self.other.is_symlink())

    def test_bad_scope(self):
        for paths in [[], [self.main], [self.main, self.task], [self.task, self.task],
                      [self.root], [self.root / "missing"], [self.task / ".git"]]:
            self.cli("capture", *paths, code=2)
        self.cli("capture", self.other, cwd=self.other, code=2)
        self.cli("capture", self.main, cwd=self.other, code=2)
        receipt = self.cli("capture", self.task)
        foreign = self.root / "foreign"
        self.git("init", "-q", foreign)
        self.cli("verify", receipt=receipt, cwd=foreign, code=2)
        for bad in ["", "null", "{}", "bad", json.dumps(dict(json.loads(receipt), trees={}))]:
            self.cli("verify", receipt=bad, code=2)
