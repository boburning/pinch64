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
