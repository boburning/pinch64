# SPDX-License-Identifier: GPL-3.0-or-later
import json
import shlex
import subprocess
import sys
import time
from test_install import Clone, SOURCE


class Verification(Clone):
    def setUp(self):
        super().setUp()
        self.manage("install", "--codex")
        self.direct = "python3 -B -m unittest test_local"
        self.wrapper = "python3 -I tools/hooks/run.py -- " + self.direct
        self.test = self.root / "test_local.py"
        self.test.write_text("""import os, time, unittest
from pathlib import Path
class T(unittest.TestCase):
    def test_check(self):
        print("PRIVATE-OUTPUT")
        if os.getenv("WAIT"):
            Path("../started").touch()
            for _ in range(1000):
                if Path("../release").exists():
                    break
                time.sleep(.01)
            else:
                raise TimeoutError()
        self.assertFalse(os.getenv("FAIL"))
""")

    def event(self, name, command=None, call="call", turn="turn", response=None):
        result = self.fire(name, tool_name="Bash", tool_input={"command": command or self.direct},
                           tool_use_id=call, turn_id=turn, tool_response=response)
        self.assertFalse(result)

    def show(self):
        raw = self.manage("checkpoint", "--session", "one", "--show")
        for private in ("test_local", "PRIVATE-OUTPUT"):
            self.assertNotIn(private, raw)
        return json.loads(raw)

    def runs(self):
        return self.show()["runs"]

    def runner(self, fail=False, wait=False, delayed=False, legacy=False, cwd=None, session="one"):
        args = [sys.executable, "-I", "-B", SOURCE / "run.py"]
        if legacy:
            args.append("--continue-once")
        args.extend(["--", *shlex.split(self.direct)])
        if delayed:
            # Hold the process before even importing the runner.
            args = [sys.executable, "-I", "-c", """
import os, sys, time
from pathlib import Path
Path("../waiting").touch()
for _ in range(1000):
    if Path("../register").exists():
        os.execv(sys.argv[1], sys.argv[1:])
    time.sleep(.01)
raise TimeoutError()
""", *args]
        env = dict(self.env, CODEX_THREAD_ID=session, FAIL="1" if fail else "",
                   WAIT="1" if wait else "")
        proc = subprocess.Popen(args, cwd=cwd or self.root, env=env,
                                stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        self.addCleanup(self.cleanup_process, proc)
        if delayed or wait:
            marker = self.root.parent / ("waiting" if delayed else "started")
            for _ in range(500):
                if marker.exists():
                    return proc
                if proc.poll() is not None:
                    break
                time.sleep(.01)
            self.fail("process did not reach barrier")
        return proc

    def cleanup_process(self, proc):
        if proc.poll() is None:
            proc.kill()
            proc.communicate()

    def finish(self, proc, code=0):
        stdout, stderr = proc.communicate(timeout=12)
        self.assertEqual(proc.returncode, code, stderr)
        self.assertIn(b"Ran 1 test", stderr)
        self.assertIn(b"PRIVATE-OUTPUT", stdout)

    def test_direct_never_proves_success(self):
        self.event("PreToolUse")
        for response in [
                '{"exit_code":0}', {"output": "Exit code: 0"}, {"exit_code": 0},
                {"session_id": 321, "exit_code": None, "metadata": {"exit_code": 0}},
                {"exitCode": False}, {"exitCode": 0, "metadata": {"exit_code": 1}},
                {"session_id": {}}, {"session_id": 3}, {"session_id": 4},
                {"exit_code": 0, "sessionId": 2}, {"exit_code": None, "exitCode": 0},
                {"exit_code": 0, "signal": 9}, {"exit_code": 0, "status": "running"},
                {"exit_code": 0, "timeout": True}, {"exit_code": 0, "cancelled": True}]:
            self.event("PostToolUse", response=response)
            message = str(self.fire("Stop"))
            self.assertIn("unknown", message)
            self.assertIn('git-common-dir)/pinch64-hooks" run -- COMMAND', message)
            self.assertNotIn("tools/hooks/run.py", message)
            self.assertNotIn("passed", message)
        self.assertNotIn("runs", self.show())
        self.assertIn("interruption", message)

    def test_replay_after_eviction(self):
        self.event("PreToolUse")
        self.call(*shlex.split(self.direct))
        self.event("PostToolUse", response={"exit_code": 0})
        self.test.write_text(self.test.read_text().replace("self.assertFalse", "self.assertTrue"))
        for i in range(96):
            self.event("PreToolUse", call=str(i))
        self.event("PreToolUse", call="new")
        self.call(*shlex.split(self.direct), ok=False)
        self.event("PostToolUse", call="new", response={"exit_code": 1})
        self.event("PreToolUse")
        self.event("PostToolUse", response={"exit_code": 0})
        self.assertIn("failure", str(self.fire("Stop")))
        self.assertNotIn("passed", str(self.fire("SessionStart")))
        self.assertNotIn("runs", self.show())
        self.call(*shlex.split(self.direct), ok=False)

    def test_repeated_and_delayed_posts(self):
        self.event("PreToolUse")
        self.test.touch()
        self.event("PostToolUse", response={"session_id": 4})
        self.event("PreToolUse", turn="new")
        self.event("PostToolUse", turn="new", response={"metadata": {"exit_code": 1}})
        for turn in ("turn", "new", "new"):
            self.event("PostToolUse", turn=turn, response={"exitCode": 0})
        self.assertIn("failure", str(self.fire("Stop", turn_id="new")))
        self.assertNotIn("runs", self.show())
        self.assertFalse(self.fire("Stop", turn_id="other"))

    def test_negative_control_and_help(self):
        for cmd in ("cargo test --no-run", "python3 -m unittest --help"):
            self.event("PreToolUse", cmd)
            self.event("PostToolUse", cmd, response={"exit_code": 0})
        self.assertFalse(self.show())
        self.event("PreToolUse", "pinch64 case run mismatch-control.json")
        self.assertIn("inspect expected mismatch", str(self.fire("Stop")))

    def test_legacy_migration(self):
        self.manage("checkpoint", "--session", "one", data='{"next":"preserve"}')
        path, = self.root.parent.glob("pinch64-hooks/*/sessions/*/*.json")
        original = json.loads(path.read_bytes())
        for version in (None, 2):
            old = dict(kind="test", status="passed", call="old", turn="turn")
            if version:
                old["version"] = version
            path.write_text(json.dumps(dict(original, checks={"legacy": old},
                                            wrappers={"key": {"call": "old"}})))
            self.event("PreToolUse", call="old")
            self.event("PostToolUse", call="old", response={"exit_code": 0})
            record = self.show()
            self.assertTrue(record["retired"])
            self.assertNotIn("checks", record)
            self.assertNotIn("wrappers", record)
            self.assertIn("preserve", str(self.fire("SessionStart")))
            self.assertNotIn("passed", str(record))

    def test_explicit_runner(self):
        self.finish(self.runner(fail=True), 1)
        self.finish(self.runner())
        records = self.runs()
        self.assertEqual(sorted(run["exit_code"] for run in records.values()), [0, 1])
        self.assertEqual(len(records), 2)
        self.assertTrue(all(len(identity) == 32 for identity in records))
        self.assertTrue(all("turn" not in r and "wrapper" not in r for r in records.values()))
        self.assertIn("No turn attribution", str(self.fire("SessionStart")))

    def test_stale_during_execution(self):
        proc = self.runner(wait=True)
        initial = self.runs()
        (self.root / "edited").touch()
        (self.root.parent / "release").touch()
        self.finish(proc)
        self.event("PostToolUse", response={"exit_code": 0})
        identity, = initial
        run = self.runs()[identity]
        self.assertEqual(run["input"], initial[identity]["input"])
        self.assertEqual(run["status"], "stale")
        self.assertEqual(run["exit_code"], 0)

    def test_staleness_survives_revert(self):
        self.event("PreToolUse", self.wrapper)
        for event in ("Stop", "SessionStart", "PreCompact", "show"):
            self.finish(self.runner())
            edit = self.root / event
            edit.touch()
            if event == "show":
                self.show()
            else:
                self.fire(event)
            edit.unlink()
            self.assertEqual({r["status"] for r in self.runs().values()}, {"stale"})
        self.finish(self.runner())
        self.assertEqual(sum(r["status"] == "finished" for r in self.runs().values()), 1)

    def test_surviving_runner(self):
        for event in ("Interrupt", "SessionEnd"):
            for marker in ("release", "started"):
                (self.root.parent / marker).unlink(missing_ok=True)
            proc = self.runner(wait=True)
            self.fire(event)
            (self.root.parent / "release").touch()
            self.finish(proc)
            for run in self.runs().values():
                self.assertEqual(run["status"], "interrupted")
                self.assertEqual(run["exit_code"], 0)

    def test_cancellation_before_registration(self):
        for event in ("Interrupt", "SessionEnd"):
            for marker in ("register", "waiting"):
                (self.root.parent / marker).unlink(missing_ok=True)
            self.event("PreToolUse", self.wrapper, turn="A")
            proc = self.runner(delayed=True)
            self.fire(event, turn_id="A")
            self.event("PreToolUse", self.wrapper, turn="B")
            (self.root.parent / "register").touch()
            self.finish(proc)
            self.event("PostToolUse", self.wrapper, turn="A", response={"exit_code": 0})
            summary = str(self.fire("Stop", turn_id="B"))
            self.assertIn("unattributed after cancellation", summary)
            self.assertNotIn("exit 0", summary)
            run, = self.runs().values()
            self.assertEqual(run["after_cancel"], event)
            self.assertNotIn("turn", run)
            self.finish(self.runner(fail=True), 1)
            self.assertEqual(len(self.runs()), 2)
            self.assertIn("failed", str(self.fire("Stop", turn_id="B")))
            self.manage("checkpoint", "--session", "one", "--clear")

    def test_overlapping_results(self):
        self.event("PreToolUse", self.wrapper)
        for older_fails in (False, True):
            for marker in ("release", "started"):
                (self.root.parent / marker).unlink(missing_ok=True)
            older = self.runner(fail=older_fails, wait=True)
            self.finish(self.runner(fail=not older_fails), int(not older_fails))
            self.assertIn("running", str(self.fire("Stop")))
            (self.root.parent / "release").touch()
            self.finish(older, int(older_fails))
            self.assertIn("failed", str(self.fire("Stop")))
        self.assertEqual(sorted(r["exit_code"] for r in self.runs().values()), [0, 0, 1, 1])

    def test_eviction_preserves_inflight(self):
        proc = self.runner(fail=True, wait=True)
        path, = self.root.parent.glob("pinch64-hooks/*/sessions/*/*.json")
        obj = json.loads(path.read_bytes())
        key, = obj["runs"]
        for i in range(48):
            obj["runs"][f"{i:032x}"] = dict(obj["runs"][key], ended=time.time(),
                                             status="finished", exit_code=0)
        path.write_text(json.dumps(obj))
        self.finish(self.runner())
        self.assertEqual(self.runs()[key]["status"], "running")
        self.assertTrue(self.show()["retired"])
        (self.root.parent / "release").touch()
        self.finish(proc, 1)
        self.assertEqual(self.runs()[key]["exit_code"], 1)
        summary = str(self.fire("SessionStart"))
        self.assertIn("retired", summary)
        self.assertIn("failed", summary)

    def test_player_check_suggestions(self):
        self.test.unlink()
        marker = ".codex/.gitignore"
        (self.root / marker).write_bytes((SOURCE.parents[1] / marker).read_bytes())
        source = self.root / "crates" / "pinch64-slint" / "ui" / "home.slint"
        service = self.root / "crates" / "pinch64-player" / "src" / "lib.rs"
        readme = self.root / "README.md"
        for path in (source, service):
            path.parent.mkdir(parents=True)
        service.touch()
        readme.touch()
        self.git("add", "--", marker, service, readme)
        self.git("commit", "-qm", "fixture")

        def advice():
            self.fire("PostToolUse", tool_name="apply_patch", tool_input={"command": "patch"})
            return self.fire("Stop")["systemMessage"]

        readme.write_text("Player guide")
        self.assertEqual(advice(), "Check documentation links and whitespace.")
        core = self.root / "crates" / "pinch64-core" / "src" / "lib.rs"
        core.parent.mkdir(parents=True)
        core.touch()
        message = advice()
        self.assertIn("conformance", message)
        self.assertNotIn("Slint", message)
        core.unlink()
        source.touch()
        message = advice()
        self.assertIn("Slint controls", message)
        self.assertNotIn("standalone player service tests", message)
        self.assertNotIn("home.slint", message)
        self.git("add", "--", source)
        self.git("commit", "-qm", "Track the UI", "--", source)
        service.write_text("// Updated")
        message = advice()
        self.assertIn("standalone player service tests", message)
        self.assertNotIn("Slint controls", message)
        source.write_text("// Updated")
        message = advice()
        self.assertIn("standalone player service tests", message)
        self.assertIn("Slint controls", message)
        self.assertNotIn("Qt", message)
        self.assertNotIn("passed", message)
        self.assertNotIn("home.slint", message)
        self.assertNotIn("runs", self.show())

    def test_no_automatic_continuation(self):
        self.fire("PostToolUse", tool_name="apply_patch", tool_input={"command": "patch"})
        cmd = self.wrapper.replace(" -- ", " --continue-once -- ")
        self.event("PreToolUse", cmd)
        self.finish(self.runner(fail=True, legacy=True), 1)
        self.event("PostToolUse", cmd)
        self.assertIn("failed", str(self.fire("Stop")))
        self.assertNotIn("decision", self.fire("Stop"))
        self.assertFalse(self.fire("Stop", permission_mode="plan"))
        self.assertFalse(self.fire("Stop", stop_hook_active=True))
        self.assertFalse(self.fire("Stop", turn_id="another"))

    def test_malformed_cancellation_cannot_clear_barrier(self):
        self.fire("Interrupt")
        self.finish(self.runner())
        self.fire("PreCompact")
        path, = self.root.parent.glob("pinch64-hooks/*/sessions/*/*.json")
        original = json.loads(path.read_bytes())
        for marker in (None, "invalid"):
            obj = original.copy()
            if marker is None:
                del obj["cancelled"]
            else:
                obj["cancelled"] = marker
            data = json.dumps(obj)
            path.write_text(data)
            self.assertIn("unavailable", str(self.fire("SessionStart", source="resume")))
            self.manage("checkpoint", "--session", "one", "--show", ok=False)
            self.assertEqual(path.read_text(), data)

    def test_cross_checkout_cancellation(self):
        linked = self.root.parent / "linked"
        self.git("worktree", "add", "--detach", linked)
        (linked / self.test.name).write_bytes(self.test.read_bytes())
        for origin, worker in ((self.root, linked), (linked, self.root)):
            for event in ("Interrupt", "SessionEnd"):
                for delayed in (False, True):
                    session = f"{origin.name}-{event}-{delayed}"
                    args = ["checkpoint", "--session", session]
                    for name in ("register", "waiting", "started", "release"):
                        (self.root.parent / name).unlink(missing_ok=True)
                    self.manage(*args, cwd=origin, data='{"next":"ORIGIN"}')
                    self.manage(*args, cwd=worker, data='{"next":"WORKER"}')
                    proc = self.runner(cwd=worker, session=session, delayed=delayed,
                                       wait=not delayed, fail=event == "SessionEnd")
                    self.assertFalse(self.fire(event, cwd=origin, session_id=session))
                    if delayed:
                        self.manage(*args, "--clear", cwd=origin)
                        (self.root.parent / "register").touch()
                    else:
                        active = json.loads(self.manage(*args, "--show", cwd=worker))
                        self.assertEqual(next(iter(active["runs"].values()))["status"], "interrupted")
                        (self.root.parent / "release").touch()
                    self.finish(proc, int(event == "SessionEnd"))
                    state = json.loads(self.manage(*args, "--show", cwd=worker))
                    run, = state["runs"].values()
                    self.assertEqual(state["cancelled"], event)
                    self.assertEqual(run["exit_code"], int(event == "SessionEnd"))
                    if delayed:
                        self.assertEqual(run["after_cancel"], event)
                    else:
                        self.assertEqual(run["status"], "interrupted")
                    self.assertEqual(state["notes"], {"next": "WORKER"})
                    self.assertNotIn("WORKER", self.manage(*args, "--show", cwd=origin))
                    self.assertNotIn("exit 0", str(self.fire("SessionStart", source="resume",
                                                             cwd=worker, session_id=session)))
        self.finish(self.runner(cwd=linked, session="other"))
        other = self.manage("checkpoint", "--session", "other", "--show", cwd=linked)
        self.assertNotIn("cancel", other)
        self.assertIn("finished", other)

    def test_multiple_cancellations_and_active_clear(self):
        linked = self.root.parent / "other"
        self.git("worktree", "add", "--detach", linked)
        self.fire("Interrupt", cwd=linked)
        proc = self.runner(wait=True)
        self.assertEqual(next(iter(self.runs().values()))["status"], "running")
        self.manage("checkpoint", "--session", "one", "--clear")
        self.fire("Interrupt", cwd=linked)
        (self.root.parent / "release").touch()
        self.finish(proc)
        run, = self.runs().values()
        self.assertEqual(run["status"], "interrupted")
        self.assertEqual(run["exit_code"], 0)

    def test_invalid_origin_still_publishes_cancellation(self):
        linked = self.root.parent / "other"
        self.git("worktree", "add", "--detach", linked)
        self.manage("checkpoint", "--session", "one", data='{"next":"task"}', cwd=linked)
        path, = self.root.parent.glob("pinch64-hooks/*/sessions/*/*.json")
        path.write_text("{broken")
        self.assertIn("checkpoint unavailable", str(self.fire("SessionEnd", cwd=linked)))
        self.finish(self.runner())
        run, = self.runs().values()
        self.assertEqual(run["after_cancel"], "SessionEnd")
        self.assertEqual(path.read_text(), "{broken")
