# SPDX-License-Identifier: GPL-3.0-or-later
import json
import os
from pathlib import Path
import shlex
import subprocess
import sys
import tempfile
import unittest

SOURCE = Path(__file__).resolve().parent


class Clone(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name).resolve() / "test ' repo"
        self.root.mkdir()
        self.env = dict(PATH=os.environ["PATH"], HOME=tmp.name, XDG_STATE_HOME=tmp.name,
                        GIT_CONFIG_NOSYSTEM="1", GIT_CONFIG_GLOBAL=os.devnull,
                        GIT_AUTHOR_NAME="Test", GIT_AUTHOR_EMAIL="test@example.org",
                        GIT_COMMITTER_NAME="Test", GIT_COMMITTER_EMAIL="test@example.org")
        self.git("init", "-q")
        self.git("commit", "-qm", "base", "--allow-empty")

    def call(self, *args, data="", cwd=None, ok=True):
        result = subprocess.run(args, cwd=cwd or self.root, env=self.env, text=True,
                                input=data, capture_output=True, timeout=15)
        self.assertEqual(ok, result.returncode == 0, result)
        return result.stdout

    def git(self, *args, **kwargs):
        return self.call("git", *args, **kwargs)

    def manage(self, *args, **kwargs):
        return self.call(sys.executable, "-I", "-B", SOURCE / "manage.py", *args, **kwargs)

    def fire(self, name, cwd=None, **fields):
        hooks = json.loads((self.root / ".codex/hooks.json").read_bytes())["hooks"]
        command = hooks[name][0]["hooks"][0]["command"]
        event = dict(session_id="one", turn_id="turn", hook_event_name=name) | fields
        return json.loads(self.call(*shlex.split(command), data=json.dumps(event), cwd=cwd) or "{}")


class Install(Clone):
    def test_fresh_worktree_has_discovery_directory_without_local_config(self):
        # Exercise the checked-in layout independently of Codex and the user's clone.
        marker = Path(".codex/.gitignore")
        (self.root / marker.parent).mkdir()
        (self.root / marker).write_bytes((SOURCE.parents[1] / marker).read_bytes())
        self.git("add", ".codex")
        self.git("commit", "-qm", "Track discovery directory")
        self.manage("install", "--codex")
        self.assertEqual(self.git("status", "--porcelain"), "")
        linked = self.root.parent / "fresh"
        self.git("worktree", "add", "--detach", linked)
        self.assertTrue((linked / ".codex").is_dir())
        self.assertFalse((linked / ".codex/hooks.json").exists())
        self.git("check-ignore", ".codex/hooks.json", cwd=linked)
        self.assertIn("linked checkout", str(self.fire("SessionStart", cwd=linked)))

    def test_manage(self):
        self.manage("install", "--codex")
        self.assertNotIn("unavailable", str(self.fire("SessionStart")))
        self.manage("install", "--git")
        self.manage("update")
        self.manage("rollback")
        self.manage("doctor")
        hook = self.root / ".git/hooks/pre-commit"
        self.assertFalse(hook.exists())
        self.manage("rollback")
        self.assertTrue(os.access(hook, os.X_OK))
        self.manage("uninstall")
        self.assertFalse(hook.exists())
        self.assertFalse((self.root / ".codex/hooks.json").exists())

    def test_conflicts(self):
        hook = self.root / ".git/hooks/pre-push"
        hook.write_text("existing")
        self.manage("install", "--git", "--codex", ok=False)
        self.assertEqual(hook.read_text(), "existing")
        self.assertFalse((self.root / ".codex/hooks.json").exists())
        hook.unlink()
        self.git("config", "core.hooksPath", "other")
        self.manage("install", "--git", ok=False)
        self.manage("install", "--codex")
        config = self.root / ".codex/hooks.json"
        config.write_text("custom")
        self.manage("uninstall", ok=False)
        self.assertEqual(config.read_text(), "custom")

    def test_private_state(self):
        link = self.root.parent / "private"
        link.symlink_to(self.root)
        self.env["XDG_STATE_HOME"] = str(link)
        self.manage("install", "--codex", ok=False)
        self.assertFalse((self.root / "pinch64-hooks").exists())

    def test_missing_archive(self):
        self.manage("install", "--git")
        for path in self.root.parent.glob("pinch64-hooks/*/*.pyz"):
            path.unlink()
        for hook in ("pre-commit", "pre-push"):
            self.call(self.root / ".git/hooks" / hook)
        self.manage("doctor", ok=False)
        self.manage("uninstall")

    def test_git_discovery_changes_after_install(self):
        self.manage("install", "--git")
        self.manage("doctor")
        self.git("config", "core.hooksPath", "different")
        for action in ("doctor", "status", "update"):
            self.manage(action, ok=False)
        self.assertEqual(self.git("config", "core.hooksPath").strip(), "different")
        self.git("config", "--unset", "core.hooksPath")
        self.manage("doctor")

    def test_executable_health(self):
        self.manage("install", "--codex", "--git")
        for name in ("pre-commit", "pre-push"):
            path = self.root / ".git/hooks" / name
            path.chmod(0o600)
            for action in ("doctor", "status"):
                self.manage(action, ok=False)
            path.chmod(0o700)
            self.manage("status")

    def test_installed_launcher_with_older_checkout(self):
        self.manage("install", "--codex")
        other = self.root.parent / "old"
        self.git("worktree", "add", "--detach", other)
        launcher = self.root / ".git/pinch64-hooks"
        self.assertFalse((other / "tools/hooks/run.py").exists())
        (other / "test_local.py").write_text(
            "import unittest\nclass T(unittest.TestCase):\n def test_exit(self): pass\n")
        self.fire("Interrupt")
        for name, expected in (("test_local", 0), ("missing", 1)):
            self.call(launcher, "run", "--session", "one", "--", sys.executable,
                      "-B", "-m", "unittest", name, cwd=other, ok=not expected)
        args = ["checkpoint", "--session", "one", "--show"]
        result = json.loads(self.call(launcher, *args, cwd=other))
        self.assertEqual(result, json.loads(self.manage(*args, cwd=other)))
        self.assertEqual(sorted(c["exit_code"] for c in result["runs"].values()), [0, 1])
        self.assertTrue(all(c["after_cancel"] == "Interrupt" for c in result["runs"].values()))
        launcher.chmod(0o600)
        self.manage("status", ok=False)
        launcher.chmod(0o700)
        self.manage("uninstall")
        self.assertFalse(launcher.exists())

    def test_launcher_conflict(self):
        launcher = self.root / ".git/pinch64-hooks"
        launcher.write_text("existing")
        self.manage("install", "--codex", ok=False)
        self.assertEqual(launcher.read_text(), "existing")
