# SPDX-License-Identifier: GPL-3.0-or-later
import json
import subprocess
import time
import uuid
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
        self.args["tool_use_id"] = uuid.uuid4().hex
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
                       tool_use_id=uuid.uuid4().hex, turn_id=turn)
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

    def check(self):
        record = json.loads(self.manage("checkpoint", "--session", "one", "--show"))
        check, = record["checks"].values()
        return check

    def test_changed_during_execution(self):
        edit = self.root / "edit"
        for first in (dict(session_id=4), dict(exit_code=0)):
            with self.subTest(first=first):
                edit.unlink(missing_ok=True)
                self.start()
                original = self.check()["input"]
                edit.touch()
                self.finish(**first)
                self.finish(exit_code=0)
                self.assertIn("stale", str(self.fire("Stop")))
                self.assertEqual(self.check()["input"], original)
                edit.unlink()
                self.fire("PreToolUse", **self.args)
                self.finish(exit_code=0)
                self.assertIn("stale", str(self.fire("SessionStart")))
                self.start()
                self.finish(session_id=4)
                self.finish(exit_code=0)
                self.assertFalse(self.fire("Stop"))

    def test_observed_staleness_survives_revert(self):
        for event in ("Stop", "SessionStart", "PreCompact", "show"):
            with self.subTest(event=event):
                self.start()
                self.finish(exit_code=0)
                edit = self.root / event
                edit.touch()
                if event == "show":
                    self.assertEqual(self.check()["status"], "stale")
                else:
                    self.fire(event)
                edit.unlink()
                self.assertEqual(self.check()["status"], "stale")
                self.assertEqual(self.check()["previous_status"], "passed")

    def test_reordered_events(self):
        self.start()
        older = self.args.copy()
        latest = dict(older, turn_id="new")
        self.fire("PreToolUse", **latest)
        self.fire("Interrupt")
        self.finish(exit_code=0)
        self.assertEqual(self.check()["status"], "running")
        self.fire("PostToolUse", **latest, tool_response={"exit_code": 1})
        self.fire("PostToolUse", **latest, tool_response={"exit_code": 0})
        self.fire("PreToolUse", **older)
        self.finish(exit_code=0)
        self.assertIn("failed", str(self.fire("Stop", turn_id="new")))

    def test_ambiguous_completion(self):
        for response in (dict(session_id=321, exit_code=None, metadata={"exit_code": 0}),
                         dict(exitCode=0, metadata={"sessionId": 2}),
                         dict(session_id=False, exit_code=None),
                         dict(session_id="", exit_code=None),
                         dict(session_id={}, exit_code=None),
                         dict(session_id=4, metadata={"sessionId": 5}),
                         dict(exit_code=0, timedOut="true"),
                         dict(exit_code=None, exitCode=0)):
            self.start()
            self.finish(**response)
            self.assertEqual(self.check()["status"], "unknown")
            self.finish(exit_code=0)
            self.assertEqual(self.check()["status"], "unknown")
        self.start()
        self.finish(session_id=4)
        self.finish(session_id=5)
        self.finish(exit_code=0)
        self.assertEqual(self.check()["status"], "unknown")

    def test_interrupted_completion(self):
        self.start()
        self.finish(session_id=4)
        self.fire("Interrupt")
        self.finish(exit_code=0)
        self.assertIn("interrupted", str(self.fire("Stop")))

    def test_surviving_runner(self):
        ready = self.root.parent / "ready"
        release = self.root.parent / "release"
        (self.root / "test_slow.py").write_text(
            "from pathlib import Path\nimport time\n"
            "import unittest\nclass Slow(unittest.TestCase):\n    def test_slow(self): pass\n"
            "Path('../ready').touch()\n"
            "for _ in range(500):\n"
            "    if Path('../release').exists(): break\n"
            "    time.sleep(0.01)\nelse: raise TimeoutError\n")
        for event in ("Interrupt", "SessionEnd"):
            ready.unlink(missing_ok=True)
            release.unlink(missing_ok=True)
            with subprocess.Popen([sys.executable, "-I", "-B", SOURCE / "run.py",
                                   "--session", "one", "--", sys.executable, "-B",
                                   "-m", "unittest", "test_slow"],
                                  cwd=self.root, env=self.env, stderr=subprocess.PIPE) as proc:
                try:
                    for _ in range(500):
                        if ready.exists() or proc.poll() is not None:
                            break
                        time.sleep(0.01)
                    self.assertTrue(ready.exists())
                    self.fire(event)
                finally:
                    release.touch()
                _, errors = proc.communicate(timeout=10)
                self.assertEqual(proc.returncode, 0, errors)
            self.assertEqual(self.check()["status"], "interrupted")
            self.assertEqual(self.check()["process_status"], "passed")

    def test_legacy_pass_needs_new_execution(self):
        self.start()
        self.finish(exit_code=0)
        path, = self.root.parent.glob("pinch64-hooks/*/sessions/*/*.json")
        obj = json.loads(path.read_bytes())
        check, = obj["checks"].values()
        del check["version"]
        path.write_text(json.dumps(obj))
        self.assertIn("stale", str(self.fire("SessionStart")))
        self.finish(exit_code=0)
        self.assertEqual(self.check()["status"], "stale")
