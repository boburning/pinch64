# SPDX-License-Identifier: GPL-3.0-or-later
"""Keep missing or ambiguous CI selection on the full verification path."""

import contextlib
import io
import os
import subprocess
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

import select_checks


class Selection(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        self.change = 0
        self.git("init", "-q")
        self.git("config", "user.email", "test@example.invalid")
        self.git("config", "user.name", "CI selection test")
        self.git("config", "commit.gpgsign", "false")
        for name in ("docs/TESTING.md", "README.md", "crates/core.rs"):
            self.write(name, "initial\n")
        self.commit()

    def git(self, *args):
        return subprocess.run(
            ["git", *args], cwd=self.root, check=True, capture_output=True,
        )

    def write(self, name, content):
        path = self.root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(content, encoding="utf-8")

    def commit(self):
        parent = subprocess.run(
            ["git", "rev-parse", "--verify", "HEAD"], cwd=self.root,
            capture_output=True,
        )
        if parent.returncode == 0:
            base = self.git("symbolic-ref", "--short", "HEAD").stdout.decode().strip()
            self.change += 1
            branch = f"change-{self.change}"
            self.git("checkout", "-qb", branch)
        self.git("add", ".")
        self.git("commit", "-qm", "fixture")
        if parent.returncode == 0:
            self.git("checkout", "-q", base)
            self.git("merge", "--no-ff", "-qm", "tested merge", branch)

    def native(self, event="pull_request"):
        # The production command always runs at the checkout root.
        with contextlib.chdir(self.root):
            return select_checks.native_checks(event)

    def test_regular_prose_additions_and_edits_skip_native_checks(self):
        self.write("docs/TESTING.md", "revised\n")
        self.write("docs/audits/name with spaces\nand newline.md", "new\n")
        self.write("CONTRIBUTING.md", "new\n")
        self.commit()
        self.assertFalse(self.native())

    def test_only_a_standalone_inventory_edit_skips_native_checks(self):
        inventory = "docs/compatibility.json"
        self.write(inventory, "initial\n")
        self.commit()
        self.assertTrue(self.native())
        self.write(inventory, "updated\n")
        self.commit()
        self.assertFalse(self.native())
        for event in ("push", "schedule", "workflow_dispatch"):
            self.assertTrue(self.native(event))
        for other in ("README.md", "docs/extra.md", "crates/core.rs"):
            with self.subTest(other=other):
                self.write(inventory, other + "\n")
                self.write(other, "mixed\n")
                self.commit()
                self.assertTrue(self.native())

    def test_inventory_replacements_require_native_checks(self):
        for diff in (
            b":100644 100755 a b M\0docs/compatibility.json\0",
            b":120000 120000 a b M\0docs/compatibility.json\0",
            b":100644 000000 a 0 D\0docs/compatibility.json\0",
            b":100644 100644 a b R100\0other.json\0docs/compatibility.json\0",
            b":100644 100644 a b M\0docs/compatibility.json\0:100644 100644 a b M\0docs/z.md\0",
        ):
            with self.subTest(diff=diff):
                self.assertFalse(select_checks.documentation_only(diff))

    def test_source_and_unknown_inputs_require_native_checks(self):
        for name in (
            "crates/core.rs", "Cargo.toml", "Cargo.lock", ".gitmodules",
            ".github/workflows/ci.yml", "tools/ci/select_checks.py",
            ".agents/skills/example/SKILL.md", "AGENTS.md", "CLAUDE.md",
            "docs/compatibility.json", "docs/generated.bin", "new.md",
            "tools/package/PLAYER.md", "docs/other/compatibility.json",
        ):
            with self.subTest(path=name):
                self.write(name, "changed\n")
                self.write("docs/TESTING.md", name + "\n")
                self.commit()
                self.assertTrue(self.native())

    def test_deletions_and_renames_require_native_checks(self):
        self.git("mv", "crates/core.rs", "docs/renamed.md")
        self.commit()
        self.assertTrue(self.native())
        (self.root / "docs/TESTING.md").unlink()
        self.commit()
        self.assertTrue(self.native())

    def test_non_pr_events_never_use_path_selection(self):
        self.write("docs/TESTING.md", "changed\n")
        self.commit()
        for event in ("push", "schedule", "workflow_dispatch", "", "unknown"):
            with self.subTest(event=event), patch.object(select_checks.subprocess, "run") as run:
                self.assertTrue(self.native(event))
                run.assert_not_called()

    def test_missing_or_single_parent_and_empty_diff_require_native_checks(self):
        with contextlib.redirect_stdout(io.StringIO()):
            self.assertTrue(self.native())
        self.write("docs/TESTING.md", "head-only documentation change\n")
        self.git("commit", "-qam", "head only")
        self.assertTrue(self.native())
        self.git("checkout", "-qb", "empty")
        self.git("commit", "--allow-empty", "-qm", "empty")
        self.git("checkout", "-")
        self.git("merge", "--no-ff", "-qm", "empty merge", "empty")
        self.assertTrue(self.native())

    def test_only_the_merge_parent_diff_selects_the_pr(self):
        self.git("branch", "base")
        self.git("checkout", "-qb", "docs")
        self.write("docs/TESTING.md", "PR prose\n")
        self.commit()
        self.git("checkout", "-q", "base")
        self.write("crates/core.rs", "unrelated base advance\n")
        self.commit()
        self.git("merge", "--no-ff", "-qm", "tested merge", "docs")
        self.assertFalse(self.native())

    def test_malformed_or_nonregular_diff_requires_native_checks(self):
        for diff in (
            b"", b":100644 100644 a b M\0docs/a.md", b"docs/a.md\0",
            b":100644 100755 a b M\0docs/a.md\0",
            b":120000 120000 a b M\0docs/a.md\0",
            b":100644 100644 a b R100\0README.md\0docs/a.md\0",
        ):
            with self.subTest(diff=diff):
                self.assertFalse(select_checks.documentation_only(diff))

    def test_git_failure_selects_the_full_path(self):
        for error in (OSError("unavailable"), subprocess.CalledProcessError(1, "git")):
            with self.subTest(error=error), patch.object(
                select_checks.subprocess, "run", side_effect=error,
            ), contextlib.redirect_stdout(io.StringIO()):
                self.assertTrue(self.native())

    def test_cli_writes_an_explicit_result(self):
        self.write("docs/TESTING.md", "changed\n")
        self.commit()
        output = self.root / "output"
        with contextlib.chdir(self.root), patch.dict(os.environ, {
            "GITHUB_EVENT_NAME": "pull_request", "GITHUB_OUTPUT": str(output),
        }), contextlib.redirect_stdout(io.StringIO()) as printed:
            select_checks.main()
        self.assertEqual(output.read_text(), "native=false\n")
        self.assertEqual(printed.getvalue(), "native=false\n")


if __name__ == "__main__":
    unittest.main()
