# SPDX-License-Identifier: GPL-3.0-or-later
import sys
import shlex
from test_install import Clone, SOURCE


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
        self.fire("PostToolUse", **self.args, tool_response='{"exit_code":0}')
        self.assertIn("unknown", str(self.fire("Stop")))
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
        self.request()
        self.assertEqual(self.fire("Stop")["decision"], "block")
        self.request()
        self.assertFalse(self.fire("Stop", stop_hook_active=True))
        self.assertNotIn("decision", self.fire("Stop"))

    def test_negative_control_and_help(self):
        for command in ("cargo test --no-run", "python3 -m unittest --help"):
            self.args["tool_input"]["command"] = command
            self.start()
            self.finish(exit_code=0)
        self.assertNotIn("checks", self.manage("checkpoint", "--session", "one", "--show"))
        self.args["tool_input"]["command"] = "pinch64 case run mismatch-control.json"
        self.start()
        self.finish(exit_code=1)
        self.assertIn("inspect expected mismatch", str(self.fire("Stop")))

    def test_explicit_runner(self):
        (self.root / "test_example.py").write_text(
            "import unittest\nclass Tests(unittest.TestCase):\n def test_simple(self): pass\n")
        self.call(sys.executable, "-I", SOURCE / "run.py", "--session", "one",
                  "--", sys.executable, "-B", "-m", "unittest", "test_example")
        self.assertIn("unittest passed", str(self.fire("SessionStart")))
        self.assertFalse(self.fire("Stop"))
        self.assertNotIn("test_example", self.manage("checkpoint", "--session", "one", "--show"))

    def request(self, turn="turn"):
        args = ["--session", "one", "--continue-once", "--", sys.executable,
                "-m", "unittest", "absent"]
        command = shlex.join(["python3", "-I", "tools/hooks/run.py", *args])
        payload = dict(tool_name="Bash", tool_input={"command": command},
                       tool_use_id="wrapper", turn_id=turn)
        self.assertFalse(self.fire("PreToolUse", **payload))
        self.call(sys.executable, "-I", SOURCE / "run.py", *args, ok=False)
        self.assertFalse(self.fire("PostToolUse", **payload))

    def test_no_carryover(self):
        for event in ("Interrupt", "SessionEnd", "Stop", None):
            self.request()
            if event:
                self.fire(event, permission_mode="plan")
            self.fire("PostToolUse", tool_name="apply_patch",
                      tool_input={"command": "patch"}, turn_id="another")
            self.assertNotIn("decision", self.fire("Stop", turn_id="another"))

    def test_structured_status_and_conflicts(self):
        for meta, expected in [
                ({"metadata": {"exit_code": 1}}, "failed"),
                ({"exitCode": 2}, "failed"),
                ({"exitCode": None, "sessionId": 123}, "running"),
                ({"exitCode": 0, "timedOut": True}, "interrupted"),
                ({"exitCode": False}, "unknown"),
                ({"metadata": {"exit_code": 1}, "exitCode": 0}, "unknown"),
                ({"output": "Exit code: 0"}, "unknown")]:
            self.start()
            self.finish(**meta)
            warning = str(self.fire("Stop"))
            self.assertIn(expected, warning)
            if expected == "unknown":
                self.assertIn("tools/hooks/run.py", warning)
