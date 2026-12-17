# SPDX-License-Identifier: GPL-3.0-or-later
from test_install import Clone


class Verification(Clone):
    def setUp(self):
        super().setUp()
        self.manage("install", "--codex")
        self.args = dict(tool_name="Bash", tool_input={"command": "cargo test -p example"},
                         tool_use_id="test")

    def start(self):
        self.assertFalse(self.fire("PreToolUse", **self.args))

    def finish(self, **meta):
        self.assertFalse(self.fire("PostToolUse", **self.args, tool_response=meta))

    def test_results(self):
        self.start()
        self.assertIn("running", str(self.fire("Stop")))
        self.finish(session_id=4)
        self.assertIn("running", str(self.fire("Stop")))
        self.finish(exit_code=1)
        self.assertIn("failed", str(self.fire("Stop")))
        self.assertFalse(self.fire("Stop", permission_mode="plan"))
        self.assertFalse(self.fire("Stop", turn_id="question"))
        self.start()
        self.finish(interrupted=True)
        self.assertIn("interrupted", str(self.fire("Stop")))
        self.start()
        self.finish(output="exit_code=0")
        self.assertIn("unknown", str(self.fire("Stop")))
        self.start()
        self.finish(exit_code=0)
        self.assertFalse(self.fire("Stop"))
        (self.root / "example.rs").touch()
        self.assertIn("stale", str(self.fire("Stop")))

    def test_continuation(self):
        self.fire("PostToolUse", tool_name="apply_patch", tool_input={"command": "patch"})
        self.start()
        self.finish(exit_code=1)
        self.assertNotIn("decision", self.fire("Stop"))
        self.env["PINCH64_HOOK_CONTINUE_TURN"] = "turn"
        self.assertEqual(self.fire("Stop")["decision"], "block")
        self.assertFalse(self.fire("Stop", stop_hook_active=True))
        self.assertNotIn("decision", self.fire("Stop"))
