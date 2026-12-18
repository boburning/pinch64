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
        self.assertEqual(entries, [])  # Role and report headings need no persistent state.

    def test_malformed_and_unknown(self):
        import json
        import shlex
        config = json.loads((self.root / ".codex/hooks.json").read_bytes())
        command = config["hooks"]["SessionStart"][0]["hooks"][0]["command"]
        result = self.call(*shlex.split(command), data="{invalid private payload")
        self.assertNotIn("private payload", result)
        self.assertIn("systemMessage", json.loads(result))
        self.assertFalse(self.call(*shlex.split(command), data='{"hook_event_name":"Other"}'))

    def test_expiration(self):
        import os
        self.manage("checkpoint", "--session", "old", data='{"next":"expired"}')
        path, = self.root.parent.glob("pinch64-hooks/*/sessions/*/*.json")
        os.utime(path, (10, 10))
        self.fire("SessionStart", session_id="other")
        self.assertFalse(path.exists())
        self.assertNotIn("expired", str(self.fire("SessionStart", session_id="old")))

    def test_interrupted_atomic_write(self):
        import sys
        from test_install import SOURCE
        program = """
import sys
from pathlib import Path
from unittest.mock import patch
sys.path.insert(0, sys.argv[1])
import common
p = Path('record')
common.atomic(p, b'old')
with patch('common.os.replace', side_effect=OSError):
    try:
        common.atomic(p, b'new')
    except OSError:
        pass
assert p.read_bytes() == b'old'
"""
        self.call(sys.executable, "-I", "-B", "-c", program, SOURCE)

    def test_review_profiles(self):
        for name in ("reviewer", "code-reviewer", "independent_reviewer", "Review"):
            message = self.fire("SubagentStart", agent_id=name, agent_type=name)
            self.assertIn("Stay non-writing", str(message))
            self.assertNotIn("checkout", str(message))
        generic = self.fire("SubagentStart", agent_id="unknown", agent_type="other")
        self.assertIn("If assigned to review, stay non-writing", str(generic))
        self.assertNotIn("Stay non-writing", str(generic))

    def test_resume_and_compact_restore_even_without_replayed_history(self):
        self.fire("SessionStart", source="startup")
        self.manage("checkpoint", "--session", "one", data='{"next":"marker"}')
        resume = str(self.fire("SessionStart", source="resume"))
        self.assertIn("marker", resume)
        self.assertIn("main checkout", resume)
        self.assertIn("marker", str(self.fire("SessionStart", source="resume")))
        compact = str(self.fire("SessionStart", source="compact"))
        self.assertIn("marker", compact)
        self.assertIn("main checkout", compact)
        (self.root / "edit").touch()
        changed = str(self.fire("SessionStart", source="resume"))
        self.assertIn("Candidate changed", changed)
        self.assertIn("marker", changed)

    def test_persisted_data_revalidated(self):
        import json
        self.manage("checkpoint", "--session", "one", data='{"next":"task"}')
        path, = self.root.parent.glob("pinch64-hooks/*/sessions/*/*.json")
        for record in ({"notes": {"other": "UNVALIDATED"}},
                       {"notes": {"next": ["UNVALIDATED"]}},
                       {"notes": {"next": "UNVALIDATED" * 160}},
                       {"runs": {"a" * 32: {"kind": "UNVALIDATED", "status": "finished"}}}):
            path.write_text(json.dumps(record))
            result = str(self.fire("SessionStart", source="resume"))
            self.assertNotIn("UNVALIDATED", result)
            self.assertIn("unavailable", result)
            self.manage("checkpoint", "--session", "one", "--show", ok=False)

    def test_resume_feedback_and_truncation(self):
        from pathlib import Path
        client = Path(self.env["HOME"]) / ".codex" / "sessions"
        client.mkdir(parents=True)
        history = client / "synthetic.jsonl"
        history.write_text("opaque")
        self.manage("checkpoint", "--session", "one", data='{"next":"NOTE"}')

        def start(source):
            return str(self.fire("SessionStart", source=source, transcript_path=str(history)))

        def close():
            with history.open("a") as stream:
                stream.write("opaque")
            self.fire("SessionEnd", transcript_path=str(history))

        self.assertIn("NOTE", start("compact"))
        for _ in range(5):
            close()
            resumed = start("resume")
            self.assertNotIn("NOTE", resumed)
            self.assertNotIn("main checkout", resumed)
        close()
        history.write_text("shorter")
        self.assertIn("NOTE", start("resume"))
        close()
        self.manage("checkpoint", "--session", "one", data='{"next":"updated"}')
        self.assertIn("updated", start("resume"))
        close()
        self.assertIn("updated", start("compact"))

    def test_mixed_version_retirement(self):
        import json
        self.manage("checkpoint", "--session", "one", data='{"next":"original"}')
        path, = self.root.parent.glob("pinch64-hooks/*/sessions/*/*.v2.json")
        legacy = path.with_name(path.name.replace(".v2.json", ".json"))
        path.rename(legacy)
        old = json.loads(legacy.read_text())
        old["runs"] = {"a"*32: dict(status="finished", kind="test", started=1,
                                    ended=2, input="0"*64, exit_code=0)}
        legacy.write_text(json.dumps(old))
        first = str(self.fire("SessionStart"))
        self.assertIn("original", first)
        self.assertIn("retired", first)
        self.assertNotIn("exit 0", first)
        legacy.write_text('{"notes":{"next":"obsolete"}}')
        self.assertIn("original", str(self.fire("SessionStart")))
        self.manage("checkpoint", "--session", "one", "--clear")
        self.assertNotIn("obsolete", str(self.fire("SessionStart")))

    def test_cancellation_retention(self):
        import os
        self.fire("Interrupt")
        self.manage("checkpoint", "--session", "one", "--clear")
        marker, = self.root.parent.glob("pinch64-hooks/*/sessions/*.cancel")
        os.utime(marker, (10, 10))
        self.fire("SessionStart", session_id="other")
        self.assertTrue(marker.exists())
        self.assertIn("Interrupt", self.manage("checkpoint", "--session", "one", "--show"))
        self.manage("purge")
        self.assertFalse(marker.exists())
