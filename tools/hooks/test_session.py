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

    def test_delegation(self):
        from concurrent.futures import ThreadPoolExecutor
        with ThreadPoolExecutor(max_workers=2) as pool:
            jobs = [pool.submit(self.fire, "SubagentStart", agent_id=name, agent_type=name)
                    for name in ("reviewer", "worker")]
            self.assertIn("non-writing", str(jobs[0].result()))
            self.assertIn("assigned paths", str(jobs[1].result()))
        result = self.fire("SubagentStop", agent_id="reviewer",
                           last_assistant_message="Findings\nprivate note")
        self.assertIn("systemMessage", result)
        self.assertFalse(self.fire("SubagentStop", agent_id="worker",
                                   last_assistant_message="Checks\nNone\nBlockers\nNone"))
        entries = list(self.root.parent.glob("pinch64-hooks/*/sessions/*/*.json"))
        self.assertEqual(len(entries), 2)
        self.assertNotIn("private note", str([p.read_text() for p in entries]))
