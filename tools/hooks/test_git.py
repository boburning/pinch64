# SPDX-License-Identifier: GPL-3.0-or-later
import subprocess

from protection import FIXTURES
from test_install import Clone, SOURCE


class GitHooks(Clone):
    def setUp(self):
        super().setUp()
        self.manage("install", "--git")

    def hook(self, name="pre-commit", data=""):
        result = subprocess.run([self.root / ".git/hooks" / name], cwd=self.root,
                                env=self.env, input=data, text=True, capture_output=True)
        self.assertEqual(result.returncode, 0)
        self.assertNotIn("hook unavailable", result.stderr)
        return result.stderr

    def test_index(self):
        path = self.root / "new file"
        path.write_text("space \n")
        self.git("add", ".")
        path.write_text("fixed\n")
        self.assertIn("whitespace", self.hook())
        self.assertEqual(self.git("show", ":new file"), "space \n")
        self.assertEqual(path.read_text(), "fixed\n")
        self.git("add", ".")
        self.assertFalse(self.hook())

    def test_history(self):
        old = self.git("rev-parse", "HEAD").strip()
        path = self.root / "personal\nsave.EEP"
        path.write_text("synthetic")
        self.git("add", ".")
        self.assertIn("private inputs", self.hook())
        self.git("commit", "-qm", "add")
        self.git("rm", path.name)
        self.git("commit", "-qm", "remove")
        head = self.git("rev-parse", "HEAD").strip()
        zero = "0" * 40
        deletion = f"(delete) {zero} refs/heads/old {old}\n"
        self.assertFalse(self.hook("pre-push", deletion))
        for base in (old, zero, "1" * 40):
            result = self.hook("pre-push", deletion + f"HEAD {head} refs/heads/test {base}\n")
            self.assertIn("private inputs", result)
            self.assertNotIn("personal", result)

    def test_fixtures(self):
        root = SOURCE.parents[1]
        fixtures = list(root.glob("crates/*/tests/fixtures/**/*.z64"))
        # Every checked-in cartridge fixture is approved by digest.
        self.assertEqual(
            sorted(fixture.relative_to(root).as_posix() for fixture in fixtures),
            sorted(FIXTURES))
        for fixture in fixtures:
            target = self.root / fixture.relative_to(root)
            target.parent.mkdir(parents=True, exist_ok=True)
            target.write_bytes(fixture.read_bytes())
        self.git("add", ".")
        self.assertFalse(self.hook())
        target.write_bytes(b"replacement")
        self.git("add", ".")
        self.assertIn("private inputs", self.hook())

    def test_staged_rust_and_template(self):
        tool = self.root.parent / "rustfmt"
        tool.write_text("#!/bin/sh\ncat | sed 's/bad/good/'\n")
        tool.chmod(0o700)
        self.env["PATH"] = str(tool.parent) + ":" + self.env["PATH"]
        path = self.root / "example.rs"
        path.write_text("bad\n")
        template = self.root / "tools/hooks/codex-hooks.template.json"
        template.parent.mkdir(parents=True)
        template.write_text('{"Stop":"["}')
        self.git("add", ".")
        path.write_text("good\n")
        template.write_text('{"Stop":null}')
        warnings = self.hook()
        self.assertIn("Rust formatting", warnings)
        self.assertIn("template", warnings)
        self.git("add", ".")
        self.assertFalse(self.hook())

    def test_real_commit_and_local_push(self):
        remote = self.root.parent / "offline.git"
        self.git("init", "--bare", "-q", remote)

        def run_git(*args):
            proc = subprocess.run(["git", *args], cwd=self.root, env=self.env, text=True,
                                  capture_output=True, timeout=15, check=True)
            self.assertNotIn("hook unavailable", proc.stderr)
            return proc.stderr

        (self.root / "synthetic.sav").write_bytes(b"synthetic")
        self.git("add", "synthetic.sav")
        self.assertIn("private inputs", run_git("commit", "-qm", "test staged data"))
        self.git("rm", "synthetic.sav")
        self.git("commit", "-qm", "remove transient input")
        self.assertIn("private inputs", run_git("push", "-q", remote, "HEAD:refs/heads/check"))
        self.assertEqual(self.git("rev-parse", "HEAD"),
                         self.git("rev-parse", "refs/heads/check", cwd=remote))

    def test_formatter_startup_failure(self):
        tool = self.root.parent / "rustfmt"
        tool.write_text("#!/bin/sh\nexit 1\n")
        tool.chmod(0o700)
        self.env["PATH"] = str(tool.parent) + ":" + self.env["PATH"]
        (self.root / "example.rs").write_text("fn f() {}\n")
        self.git("add", "example.rs")
        self.assertIn("failed to run", self.hook())
