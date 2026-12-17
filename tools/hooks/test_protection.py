# SPDX-License-Identifier: GPL-3.0-or-later
from test_install import Clone


class Protection(Clone):
    def test_advice(self):
        self.manage("install", "--codex")
        (self.root / "link").symlink_to(self.root.parent)

        def check(command, tool="Bash"):
            return self.fire("PreToolUse", tool_name=tool, tool_input={"command": command})

        for command in ("git -C .. reset --hard", "git worktree remove -f other",
                        "git clean -fdx", "git add 'personal save.EEP'", "rm link/file",
                        "cd .. && git reset --hard", "echo abc > private.z64"):
            result = check(command)
            self.assertEqual(list(result), ["systemMessage"])
            self.assertNotIn("unavailable", str(result))
            self.assertNotIn(command, str(result))
        self.assertIn("systemMessage", check("*** Move to: ../other", "apply_patch"))
        for command in ("git status", "cargo build", "touch local", "git add src/lib.rs"):
            self.assertFalse(check(command))
