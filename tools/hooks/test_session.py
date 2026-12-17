# SPDX-License-Identifier: GPL-3.0-or-later
from test_install import Clone


class Session(Clone):
    def setUp(self):
        super().setUp()
        self.manage("install", "--codex")

    def test_orientation(self):
        other = self.root.parent / "linked"
        self.git("worktree", "add", "--detach", other)
        nested = other / "nested"
        nested.mkdir()
        path = nested / "sensitive"
        path.write_text("first")
        self.git("add", "nested", cwd=other)
        path.write_text("second")
        summary = str(self.fire("SessionStart", cwd=nested))
        for expected in ("linked checkout", "(detached)", "Staged 1, modified 1"):
            self.assertIn(expected, summary)
        self.assertNotIn("sensitive", summary)
        self.assertIn("main checkout", str(self.fire("SessionStart")))

    def test_recovery(self):
        self.env["CODEX_THREAD_ID"] = "one"
        self.manage("checkpoint", data='{"next":"reproduce failure"}')
        for event in ("PreCompact", "PostCompact", "Interrupt", "SessionEnd"):
            self.assertFalse(self.fire(event))
        self.assertIn("reproduce failure", str(self.fire("SessionStart", source="compact")))
        self.assertNotIn("reproduce failure", str(self.fire("SessionStart", session_id="two")))
        (self.root / "edit").touch()
        self.assertIn("Candidate changed", str(self.fire("SessionStart", source="resume")))
        self.assertNotIn("reproduce failure", str(self.fire("SessionStart", source="fork")))
        self.manage("checkpoint", data='{"transcript_path":"no"}', ok=False)
        self.manage("purge")
        self.assertEqual(self.manage("checkpoint", "--show").strip(), "{}")
