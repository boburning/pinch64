# SPDX-License-Identifier: GPL-3.0-or-later
import json
from pathlib import Path
import sys
import tempfile
import time
import unittest
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parent))
import preview
import release

SOURCE = "1" * 40
TIP = "2" * 40
URL = "https://github.com/boburning/pinch64/actions/runs/52/attempts/1"
RUN = dict(id=52, run_attempt=1, path=".github/workflows/release.yml", head_branch="main",
           event="workflow_dispatch", head_sha=TIP, status="completed", conclusion="success",
           display_title="Preview token")


class Request(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.path = Path(temp.name) / "request"
        self.api = mock.Mock()
        self.api.wakeups.return_value = ["initial"]
        self.end = time.monotonic() + 600
        self.evidence = {}
        self.item = dict(source=SOURCE, publisher=URL, tag="v1.2.0-preview.10")
        self.enterContext(mock.patch.object(release, "validate_minimum"))
        self.lookup = self.enterContext(mock.patch.object(preview, "suitable", return_value=None))

    def request(self):
        return preview.request(self.api, SOURCE, self.path, False, self.end, self.evidence)

    def test_reuse_without_dispatch(self):
        self.lookup.return_value = self.item
        self.assertEqual(self.request()["outcome"], "reused")
        self.api.command.assert_not_called()
        self.assertFalse(self.path.exists())

    def test_active_run_is_adopted_and_checked_even_when_head_differs(self):
        self.api.get.side_effect = [
            {"workflow_runs": [dict(RUN, id=91), dict(RUN, status="in_progress")]},
            RUN, {"jobs": [{"name": f"Publish v1.2.0-preview.10 from {SOURCE}"}]}]
        self.lookup.side_effect = [None, self.item]
        result = self.request()
        self.assertEqual((result["outcome"], result["source"]), ("published", SOURCE))
        self.assertEqual(self.evidence["workflow_sha"], TIP)
        self.assertEqual(self.evidence["qualified_sha"], SOURCE)
        self.assertEqual(self.evidence["run"], URL)
        self.api.command.assert_not_called()

    def test_rebuild_follows_returned_id_and_requires_matching_source(self):
        self.api.command.return_value = mock.Mock(returncode=0, stdout=(
            'HTTP/2.0 200 OK\n\n{"workflow_run_id":52}'))
        self.api.get.side_effect = [
            {"workflow_runs": []}, RUN, {"jobs": [{"name": f"Publish v1.2.0-preview.10 from {TIP}"}]}]
        self.lookup.return_value = self.item
        with mock.patch.object(preview.uuid, "uuid4", return_value=mock.Mock(hex="token")):
            result = preview.request(self.api, SOURCE, self.path, True, self.end, self.evidence)
        self.assertEqual(result["outcome"], "failed")
        self.assertIn("disagree", result["reason"])
        self.lookup.assert_called_once_with(SOURCE, URL)
        self.assertIn("inputs[rebuild]=true", self.api.command.call_args.args)
        self.assertIn(f"inputs[minimum]={SOURCE}", self.api.command.call_args.args)
        self.assertEqual(json.loads(self.path.read_text())["id"], 52)

    def test_queued_dispatch_can_gain_its_title_on_the_next_check(self):
        self.api.command.return_value = mock.Mock(returncode=0, stdout=(
            'HTTP/2.0 200 OK\n\n{"workflow_run_id":52}'))
        self.api.wakeups.return_value = ["initial", "timer"]
        self.api.get.side_effect = [
            {"workflow_runs": []}, dict(RUN, status="queued", conclusion=None, display_title="Release"),
            RUN, {"jobs": [{"name": f"Publish v1.2.0-preview.10 from {SOURCE}"}]}]
        self.lookup.side_effect = [None, self.item]
        with mock.patch.object(preview.uuid, "uuid4", return_value=mock.Mock(hex="token")):
            self.assertEqual(self.request()["outcome"], "published")
        self.api.command.assert_called_once()
        attempt = mock.call("actions/runs/52/attempts/1", conditional=True)
        self.assertEqual(self.api.get.call_args_list[1:3], [attempt, attempt])
        self.assertEqual(self.evidence["run"], URL)

    def test_queued_title_never_confirms_a_request_or_hides_a_mismatch(self):
        state = dict(id=52, run_attempt=1, minimum=SOURCE, rebuild=False, request_id="token")
        self.path.write_text(json.dumps(state))
        queued = dict(RUN, status="queued", conclusion=None, display_title="Release")
        self.api.get.return_value = queued
        self.assertEqual(self.request()["outcome"], "timeout")
        self.assertEqual(json.loads(self.path.read_text()), state)
        self.assertNotIn("workflow_sha", self.evidence)
        for change in (dict(id=53), dict(run_attempt=2), dict(head_branch="other"),
                       dict(path="another.yml"), dict(event="schedule"),
                       dict(event="schedule", display_title="Preview token"),
                       dict(display_title="Preview other"), dict(status="in_progress"),
                       dict(status="completed", conclusion="success")):
            with self.subTest(change=change):
                self.api.get.return_value = dict(queued, **change)
                with self.assertRaisesRegex(RuntimeError, "unexpected release attempt"):
                    self.request()
        self.lookup.assert_not_called()
        self.api.command.assert_not_called()

    def test_lost_response_reconciles_only_the_owned_title_on_restart(self):
        self.api.command.side_effect = TimeoutError()
        self.api.get.side_effect = [{"workflow_runs": []}, {"workflow_runs": []}]
        self.assertEqual(self.request()["outcome"], "uncertain")
        token = json.loads(self.path.read_text())["request_id"]
        run = dict(RUN, display_title=f"Preview {token}")
        self.api.get.side_effect = [{"workflow_runs": [dict(RUN, id=99), run]}, run, {"jobs": []}]
        self.assertEqual(self.request()["outcome"], "skipped")
        self.assertEqual(self.evidence["run"], URL)
        self.api.command.assert_called_once()

    def test_attempt_failure_cancellation_block_and_timeout(self):
        self.path.write_text(json.dumps(dict(id=52, run_attempt=1, minimum=SOURCE, rebuild=False)))
        for conclusion, step, expected in [
                ("failure", "Preview eligibility blocked", "blocked"),
                ("cancelled", "", "failed"), ("failure", "", "failed"),
                ("success", "Reused published preview", "failed")]:
            self.api.get.side_effect = [dict(RUN, conclusion=conclusion),
                                        {"jobs": [{"name": "Plan", "steps": [
                                            {"name": step, "conclusion": "success"}]}]}]
            self.assertEqual(self.request()["outcome"], expected)
            self.assertEqual(self.evidence["conclusion"], conclusion)
        self.end = 0
        self.assertEqual(self.request()["outcome"], "timeout")
        self.api.command.assert_not_called()
