# SPDX-License-Identifier: GPL-3.0-or-later
"""Exercise request identity and recovery without GitHub writes or real waits."""

import copy
import datetime
import json
import os
import subprocess
import unittest
import urllib.error
from unittest.mock import Mock, patch

import project_status as status


REPO = "boburning/pinch64"
ISSUE = 1986
NOW = datetime.datetime(2026, 12, 24, 22, tzinfo=datetime.timezone.utc)


def event(event_id, kind="labeled", label="status:review", seconds=0):
    value = {"id": event_id, "event": kind, "actor": {"login": "boburning"},
             "created_at": (NOW + datetime.timedelta(seconds=seconds)).isoformat().replace("+00:00", "Z")}
    if kind in ("labeled", "unlabeled"):
        value["label"] = {"name": label}
    return value


def receipt(event_id=1, label="status:review", observed="Review", through=None):
    return {"schema": 1, "repository": REPO, "issue": ISSUE, "project_owner": "boburning",
            "project_number": 3, "event_id": event_id, "event": "labeled", "label": label,
            "acknowledged_through": event_id if through is None else through,
            "observed_status": observed, "run_url": "https://github.com/boburning/pinch64/actions/runs/1",
            "recorded_at": NOW.isoformat(), "state": "applied", "requested_status": observed,
            "issue_state": "open", "expected_item": {"id": "PVTI_item", "archived": False, "status": "Ready"}}


def comment(value, comment_id=70, author=status.BOT_LOGIN, author_type="Bot"):
    return {"id": comment_id, "body": status.receipt_body(value),
            "user": {"login": author, "type": author_type}}


class MemoryGitHub:
    def __init__(self, phase="Ready", history=None, archived=False, card=True):
        self.reads = self.writes = 0
        self.history = history if history is not None else [event(1)]
        self.comments = []
        self.phase = phase
        self.archived = archived
        self.card = card
        self.created = (NOW - datetime.timedelta(days=1)).isoformat()
        self.calls = []
        self.on_project_read = self.on_status_write = self.on_receipt_write = self.on_delete = self.after_delete = None
        self.default_statuses = []
        self.refresh()

    def refresh(self):
        self.labels, self.state, self.reason = set(), "open", None
        for item in self.history:
            kind = item["event"]
            if kind == "labeled":
                self.labels.add(item["label"]["name"])
            elif kind == "unlabeled":
                self.labels.discard(item["label"]["name"])
            elif kind == "closed":
                self.state, self.reason = "closed", "completed"
            elif kind == "reopened":
                self.state, self.reason = "open", "reopened"

    def append(self, kind, label="status:review"):
        last = self.history[-1]["id"] if self.history else 0
        self.history.append(event(last + 1, kind, label, seconds=last))
        reason = self.reason
        self.refresh()
        if kind in ("labeled", "unlabeled"):
            self.reason = reason  # Label edits cannot change the issue's close reason.

    def issue(self):
        return {"number": ISSUE, "node_id": "I_issue", "state": self.state, "state_reason": self.reason,
                "labels": [{"name": name} for name in sorted(self.labels)],
                "updated_at": self.history[-1]["created_at"] if self.history else NOW.isoformat()}

    def trigger(self, kind="labeled", label="status:review"):
        return {"action": kind, "label": {"name": label}, "sender": {"login": "boburning"},
                "issue": self.issue(), "repository": {"full_name": REPO}}

    def item(self):
        return {"id": "PVTI_item", "isArchived": self.archived, "createdAt": self.created,
                "project": {"id": "PVT_project"},
                "fieldValueByName": None if self.phase is None else {"name": self.phase}}

    def rest(self, path, method="GET", payload=None):
        self.calls.append((method, path, copy.deepcopy(payload)))
        if method == "GET":
            self.reads += 1
            if path == status.issue_path(REPO, ISSUE):
                return self.issue()
            if path.startswith(f"repos/{REPO}/issues/comments/"):
                return copy.deepcopy(next(c for c in self.comments if str(c["id"]) == path.rsplit("/", 1)[1]))
        self.writes += 1
        if method in ("POST", "PATCH") and "/comments" in path:
            saved = {"id": self.comments[0]["id"] if method == "PATCH" else 70,
                     "body": payload["body"], "user": {"login": status.BOT_LOGIN, "type": "Bot"}}
            self.comments = [saved]
            if self.on_receipt_write:
                callback, self.on_receipt_write = self.on_receipt_write, None
                callback(self)
            return copy.deepcopy(saved)
        if method == "DELETE" and "/labels/" in path:
            if self.on_delete:
                callback, self.on_delete = self.on_delete, None
                callback(self)
            self.append("unlabeled", status.urllib.parse.unquote(path.rsplit("/", 1)[1]))
            if self.after_delete:
                callback, self.after_delete = self.after_delete, None
                callback(self)
            return None
        raise AssertionError((method, path))

    def paginate(self, path, **_kwargs):
        self.reads += 1
        self.calls.append(("GET", path, None))
        if path.endswith("/comments"):
            return copy.deepcopy(self.comments)
        if path.endswith("/events"):
            return copy.deepcopy(self.history)
        raise AssertionError(path)

    def graphql(self, query, variables=None):
        self.calls.append(("GRAPHQL", query, copy.deepcopy(variables)))
        if query.lstrip().startswith("mutation"):
            self.writes += 1
            if "updateProjectV2ItemFieldValue" in query:
                self.phase = variables["option"]
                if self.on_status_write:
                    callback, self.on_status_write = self.on_status_write, None
                    callback(self)
                return {"updateProjectV2ItemFieldValue": {"projectV2Item": {"id": "PVTI_item"}}}
            if "addProjectV2ItemById" in query:
                self.card = True
                self.created = NOW.isoformat()
                return {"addProjectV2ItemById": {"item": {"id": "PVTI_item"}}}
            if "unarchiveProjectV2Item" in query:
                self.archived = False
                return {"unarchiveProjectV2Item": {"item": {"id": "PVTI_item"}}}
            raise AssertionError(query)
        self.reads += 1
        if "user(login:" in query:
            if self.on_project_read:
                callback, self.on_project_read = self.on_project_read, None
                callback(self)
            return {"user": {"projectV2": {"id": "PVT_project", "field": {"id": "PVTSSF_status",
                    "options": [{"name": name, "id": name} for name in status.STATUSES]}}}}
        if "projectItems(" in query:
            return {"node": {"projectItems": {"nodes": [self.item()] if self.card else [],
                    "pageInfo": {"hasNextPage": False, "endCursor": None}}}}
        if "node(id: $item)" in query:
            if self.default_statuses:
                self.phase = self.default_statuses.pop(0)
            return {"node": self.item()}
        raise AssertionError(query)

    def mutations(self, text=""):
        return [call for call in self.calls if call[0] == "GRAPHQL"
                and call[1].lstrip().startswith("mutation") and text in call[1]]


def apply(api, trigger=None, **kwargs):
    return status.reconcile(api, REPO, ISSUE, api.trigger() if trigger is None else trigger,
                            now=lambda: NOW, sleep=Mock(), **kwargs)


class TransportTests(unittest.TestCase):
    @patch("project_status.subprocess.run")
    def test_job_log_is_a_read_with_plain_text_and_normal_issue_credentials(self, run):
        log = "\x1b[32mcheckout evidence\x1b[0m\n"
        run.side_effect = [
            subprocess.CompletedProcess([], 0, b"  --allow-escape-sequences[=true|false]\n", b""),
            subprocess.CompletedProcess([], 0, "HTTP/2.0 200 OK\nContent-Type: text/plain\n\n" + log, ""),
        ]
        api = status.GitHub(issues_token="issue-token", project_token="project-token")
        self.assertEqual(api.job_log(123), log)
        self.assertEqual(run.call_args_list[0].args[0], ["gh", "api", "--help"])
        self.assertTrue(all(call.kwargs["capture_output"] for call in run.call_args_list))
        self.assertEqual(run.call_args.args[0][2], "repos/boburning/pinch64/actions/jobs/123/logs")
        self.assertIn("--allow-escape-sequences", run.call_args.args[0])
        self.assertEqual(run.call_args.kwargs["env"]["GH_TOKEN"], "issue-token")
        self.assertEqual((api.reads, api.writes), (1, 0))
        with self.assertRaises(ValueError):
            api.job_log(True)
        self.assertEqual(run.call_count, 2)

    @patch("project_status.subprocess.run")
    def test_older_cli_reads_job_log_without_unknown_flag(self, run):
        run.side_effect = [
            subprocess.CompletedProcess([], 0, b"  --include\n", b""),
            subprocess.CompletedProcess([], 0, "HTTP/2.0 200 OK\n\ncheckout evidence\n", ""),
        ]
        api = status.GitHub(gh="gh-old")
        self.assertEqual(api.job_log(123), "checkout evidence\n")
        self.assertEqual(run.call_args_list[0].args[0], ["gh-old", "api", "--help"])
        self.assertNotIn("--allow-escape-sequences", run.call_args.args[0])
        self.assertEqual((api.reads, api.writes), (1, 0))

    @patch("project_status.subprocess.run")
    def test_failed_log_read_never_replays_captured_output(self, run):
        for code in (200, 403):
            with self.subTest(code=code):
                run.reset_mock()
                run.side_effect = [
                    subprocess.CompletedProcess([], 0, b"  --allow-escape-sequences\n", b""),
                    subprocess.CompletedProcess([], 1, f"HTTP/2.0 {code}\n\n\x1b[31mraw", "\x1b[31mraw"),
                ]
                api = status.GitHub()
                with self.assertRaises(status.GitHubError) as caught:
                    api.job_log(123)
                self.assertEqual(caught.exception.status, code)
                self.assertNotIn("\x1b", str(caught.exception))
                self.assertNotIn("raw", str(caught.exception))
                self.assertEqual((run.call_count, api.reads, api.writes), (2, 1, 0))

    @patch("project_status.time.monotonic", side_effect=[114, 115])
    @patch("project_status.subprocess.run")
    def test_expired_deadline_after_cli_help_prevents_log_read(self, run, _clock):
        run.return_value = subprocess.CompletedProcess([], 0, b"  --allow-escape-sequences\n", b"")
        api = status.GitHub(deadline=115)
        with self.assertRaisesRegex(status.GitHubError, "deadline exceeded"):
            api.job_log(123)
        self.assertEqual(run.call_args.kwargs["timeout"], 1)
        self.assertEqual((run.call_count, api.reads, api.writes), (1, 0, 0))

    @patch("project_status.urllib.request.urlopen")
    def test_public_job_log_is_plain_text_or_explicitly_unavailable(self, open_url):
        response = Mock()
        response.read.return_value = b"checkout evidence\n"
        response.headers = {"Content-Type": "text/plain"}
        open_url.return_value.__enter__.return_value = response
        api = status.GitHub(gh=None)
        self.assertEqual(api.job_log(123), "checkout evidence\n")
        open_url.side_effect = status.urllib.error.HTTPError("https://api.github.com", 403, "Forbidden", {}, None)
        with self.assertRaises(status.GitHubError) as caught:
            api.job_log(123)
        self.assertEqual(caught.exception.status, 403)
        self.assertEqual((api.reads, api.writes), (2, 0))

    @patch.dict(os.environ, {"GH_TOKEN": "normal-local-token"}, clear=True)
    @patch("project_status.subprocess.run")
    def test_credentials_json_and_counters_are_separate(self, run):
        run.side_effect = [
            subprocess.CompletedProcess([], 0, 'HTTP/2.0 200 OK\nContent-Type: application/json\n\n{"number":1986}', ""),
            subprocess.CompletedProcess([], 0, 'HTTP/2.0 200 OK\n\n{"data":{"user":{"login":"boburning"}}}', ""),
            subprocess.CompletedProcess([], 0, 'HTTP/2.0 200 OK\n\n{"data":{"done":true}}', ""),
        ]
        api = status.GitHub(issues_token="issue-token", project_token="project-token")
        self.assertEqual(api.rest(f"repos/{REPO}/issues/{ISSUE}"), {"number": ISSUE})
        self.assertEqual(api.graphql("query($owner:String!) { user(login:$owner) { login } }", {"owner": "boburning"}),
                         {"user": {"login": "boburning"}})
        api.graphql("mutation { operation }", {})
        calls = run.call_args_list
        self.assertTrue(all("--allow-escape-sequences" not in call.args[0] for call in calls))
        self.assertEqual(calls[0].kwargs["env"]["GH_TOKEN"], "issue-token")
        self.assertEqual(calls[1].kwargs["env"]["GH_TOKEN"], "project-token")
        self.assertEqual(json.loads(calls[1].kwargs["input"])["variables"], {"owner": "boburning"})
        self.assertEqual((api.reads, api.writes), (2, 1))
        self.assertNotIn("issue-token", calls[0].args[0])
        self.assertNotIn("project-token", calls[1].args[0])
        self.assertEqual(calls[0].kwargs["timeout"], 90)

    @patch("project_status.time.monotonic", side_effect=[100, 114, 115])
    @patch("project_status.subprocess.run")
    def test_deadline_bounds_cli_requests_and_stops_before_expired_attempt(self, run, _clock):
        run.return_value = subprocess.CompletedProcess([], 0, 'HTTP/2.0 200 OK\n\n{}', "")
        api = status.GitHub(deadline=115)
        api.rest(f"repos/{REPO}/issues/{ISSUE}")
        api.rest(f"repos/{REPO}/issues/{ISSUE}")
        with self.assertRaisesRegex(status.GitHubError, "deadline exceeded"):
            api.rest(f"repos/{REPO}/issues/{ISSUE}")
        self.assertEqual([call.kwargs["timeout"] for call in run.call_args_list], [15, 1])
        self.assertEqual((api.reads, api.writes), (2, 0))

    @patch("project_status.time.monotonic", return_value=100)
    @patch("project_status.urllib.request.urlopen")
    def test_public_request_timeout_uses_remaining_deadline_without_retry(self, open_url, _clock):
        open_url.side_effect = TimeoutError("timed out")
        api = status.GitHub(gh=None, deadline=112)
        with self.assertRaisesRegex(status.GitHubError, "timed out"):
            api.rest(f"repos/{REPO}/issues/{ISSUE}")
        self.assertEqual(open_url.call_args.kwargs["timeout"], 12)
        self.assertEqual((open_url.call_count, api.reads, api.writes), (1, 1, 0))

    @patch("project_status.subprocess.run")
    def test_errors_preserve_http_status_and_do_not_retry_writes(self, run):
        run.return_value = subprocess.CompletedProcess([], 1, 'HTTP/2.0 429 Too Many Requests\n\n{}', "limited")
        api = status.GitHub()
        with self.assertRaises(status.GitHubError) as caught:
            api.rest(f"repos/{REPO}/issues/{ISSUE}", "PATCH", {"state": "closed"})
        self.assertEqual(caught.exception.status, 429)
        self.assertEqual((run.call_count, api.reads, api.writes), (1, 0, 1))

    @patch("project_status.subprocess.run")
    def test_graphql_partial_data_is_not_success(self, run):
        run.return_value = subprocess.CompletedProcess([], 0, 'HTTP/2.0 200 OK\n\n{"data":{},"errors":[{}]}', "")
        with self.assertRaises(status.GitHubError):
            status.GitHub(project_token="only-project").graphql("query { user { id } }")

    @patch("project_status.subprocess.run")
    def test_pagination_cannot_return_partial_success(self, run):
        run.side_effect = [
            subprocess.CompletedProcess([], 0, 'HTTP/2.0 200 OK\nLink: <https://api.github.com/repos/o/r/issues?page=2>; rel="next"\n\n[{"id":1}]', ""),
            subprocess.CompletedProcess([], 1, 'HTTP/2.0 503 Unavailable\n\n{}', "unavailable"),
        ]
        api = status.GitHub()
        with self.assertRaises(status.GitHubError):
            api.paginate("repos/o/r/issues")
        self.assertEqual(api.reads, 2)

    def test_pagination_bounds_and_rejects_foreign_links(self):
        for link in ('<https://api.github.com/repos/o/r/issues?page=2>; rel="next"',
                     '<https://other.example/issues>; rel="next"'):
            api = status.GitHub()
            api._request = Mock(return_value=([{"id": 1}], {"link": link}))
            with self.subTest(link=link), self.assertRaises(status.GitHubError):
                api.paginate("repos/o/r/issues", max_pages=1)

    @patch("project_status.urllib.request.urlopen")
    def test_public_mode_cannot_write_or_use_project_token(self, open_url):
        response = Mock()
        response.read.return_value = b'{"number":1986}'
        response.headers = {"Content-Type": "application/json"}
        open_url.return_value.__enter__.return_value = response
        api = status.GitHub(gh=None, project_token="not-used")
        self.assertEqual(api.rest(f"repos/{REPO}/issues/{ISSUE}"), {"number": ISSUE})
        with self.assertRaises(status.GitHubError):
            api.rest(f"repos/{REPO}/issues/{ISSUE}", "PATCH", {"state": "closed"})
        with self.assertRaises(status.GitHubError):
            api.graphql("query { user { id } }")
        self.assertEqual((api.reads, api.writes, open_url.call_count), (1, 0, 1))
        self.assertFalse(open_url.call_args.args[0].has_header("Authorization"))


class ReceiptTests(unittest.TestCase):
    def test_parse_one_known_comment_requires_exact_bot_identity(self):
        value = receipt()
        self.assertEqual(status.parse_receipt(comment(value), REPO, ISSUE)["event_id"], 1)
        self.assertIsNone(status.parse_receipt(comment(value, author="boburning", author_type="User"), REPO, ISSUE))
        self.assertIsNone(status.parse_receipt(comment(value, author_type="User"), REPO, ISSUE))

    def test_duplicate_malformed_or_wrong_issue_receipts_fail(self):
        api = MemoryGitHub()
        api.comments = [comment(receipt()), comment(receipt(), comment_id=71)]
        with self.assertRaises(ValueError):
            status.read_receipt(api, REPO, ISSUE)
        for value in (dict(receipt(), issue=99), dict(receipt(), schema=2), dict(receipt(), event_id=None)):
            with self.subTest(value=value), self.assertRaises(ValueError):
                status.parse_receipt(comment(value), REPO, ISSUE)
        malformed = comment(receipt())
        malformed["body"] += status.RECEIPT_MARKER
        with self.assertRaises(ValueError):
            status.parse_receipt(malformed, REPO, ISSUE)

    def test_failed_comment_read_does_not_mean_no_receipt(self):
        api = MemoryGitHub()
        api.paginate = Mock(side_effect=status.GitHubError("incomplete", 503))
        with self.assertRaises(status.GitHubError):
            status.read_receipt(api, REPO, ISSUE)

    def test_receipt_with_missing_author_is_unknown_not_absent(self):
        broken = comment(receipt())
        del broken["user"]
        with self.assertRaises(ValueError):
            status.parse_receipt(broken, REPO, ISSUE)

    def test_request_selection_ignores_classification_labels(self):
        chosen = status.status_request([event(1)], ["area:frontend", "bug", "status:review"])
        self.assertEqual(chosen["id"], 1)

    def test_incomplete_acknowledgement_boundary_is_not_a_new_request(self):
        with self.assertRaises(ValueError):
            status.parse_receipt(comment(dict(receipt(), acknowledged_through=None)), REPO, ISSUE)


class StatusTests(unittest.TestCase):
    def test_one_history_read_per_cleanup_boundary(self):
        for closed in (False, True):
            api = MemoryGitHub("Done" if closed else "Review")
            if closed:
                api.append("closed")
            else:
                api.append("labeled", "status:verification")
            trigger = api.trigger("closed" if closed else "labeled", "status:verification")
            with self.subTest(closed=closed):
                result = apply(api, trigger)
                self.assertEqual(result["removed_labels"], ["status:review"])
                self.assertEqual(result["observed_status"], "Done" if closed else "Verification")
                # Initial, pre-receipt, pre-card, pre-delete and post-delete.
                self.assertEqual(sum(path.endswith("/events") for _, path, _ in api.calls), 5)
                self.assertEqual((api.reads, api.writes), (17, 3) if closed else (18, 4))

    def test_second_delete_and_acknowledgement_stop_on_intervening_request(self):
        api = MemoryGitHub()
        api.append("labeled", "status:verification")
        api.append("closed")
        api.after_delete = lambda current: current.append("labeled", "status:ready")
        with self.assertRaises(status.StateChanged):
            apply(api, api.trigger("closed"))
        self.assertEqual(sum(method == "DELETE" for method, _, _ in api.calls), 1)
        self.assertIn("status:ready", api.labels)
        self.assertEqual(status.read_receipt(api, REPO, ISSUE)["state"], "pending")

    def test_cleanup_cannot_acknowledge_a_disappearing_pair_of_events(self):
        api = MemoryGitHub()
        api.append("labeled", "status:verification")

        def drop_pair(current):
            # The first label and its removal vanish together. The live labels
            # still agree with the truncated history and the request ID survives.
            current.history = current.history[1:-1]

        api.after_delete = drop_pair
        with self.assertRaises(status.StateChanged):
            apply(api, api.trigger(label="status:verification"))
        self.assertEqual(api.labels, {"status:verification"})
        self.assertEqual(status.read_receipt(api, REPO, ISSUE)["state"], "pending")

    def test_pending_retry_retains_removals_seen_after_receipt_boundary(self):
        api = MemoryGitHub(phase="Verification")
        api.append("labeled", "status:verification")
        api.append("unlabeled", "status:review")
        api.comments = [comment(dict(receipt(2, "status:verification", "Verification"), state="pending"))]
        api.on_project_read = lambda current: current.append("labeled", "status:review")
        original = api.paginate

        def hide_removal_and_readdition(path, **kwargs):
            rows = original(path, **kwargs)
            if path.endswith("/events") and len(rows) >= 4:
                return [row for row in rows if row["id"] not in (3, 4)]
            return rows

        api.paginate = hide_removal_and_readdition
        with self.assertRaises(status.StateChanged):
            apply(api)
        self.assertIn("status:review", api.labels)
        self.assertEqual(api.writes, 0)

    def test_second_removal_cannot_replace_first_removal_event(self):
        api = MemoryGitHub(phase="Done")
        api.append("labeled", "status:verification")
        api.append("closed")

        def replace_first_removal(current):
            current.history[-2]["id"] = 99

        api.after_delete = lambda current: setattr(current, "after_delete", replace_first_removal)
        with self.assertRaises(status.StateChanged):
            apply(api, api.trigger("closed"))
        self.assertEqual(sum(method == "DELETE" for method, _, _ in api.calls), 2)
        self.assertEqual(status.read_receipt(api, REPO, ISSUE)["state"], "pending")

    def test_changed_close_reason_during_cleanup_prevents_confirmation(self):
        api = MemoryGitHub(phase="Done")
        api.append("closed")
        api.after_delete = lambda current: setattr(current, "reason", "not_planned")
        with self.assertRaises(status.StateChanged):
            apply(api, api.trigger("closed"))
        self.assertEqual(status.read_receipt(api, REPO, ISSUE)["state"], "pending")

    def test_card_edit_during_cleanup_prevents_confirmation(self):
        api = MemoryGitHub()
        api.append("labeled", "status:verification")
        api.after_delete = lambda current: setattr(current, "phase", "In progress")
        with self.assertRaises(status.StateChanged):
            apply(api, api.trigger(label="status:verification"))
        self.assertEqual(api.phase, "In progress")
        self.assertEqual(status.read_receipt(api, REPO, ISSUE)["state"], "pending")

    def test_new_request_applies_and_duplicate_does_not_replay_board_edit(self):
        api = MemoryGitHub()
        trigger = api.trigger()
        result = apply(api, trigger)
        self.assertEqual((result["result"], result["request_event_id"], api.phase), ("applied", 1, "Review"))
        self.assertEqual(len(api.mutations("updateProject")), 1)
        self.assertEqual(len(api.comments), 1)
        api.phase = "Verification"  # Later direct board change remains authoritative.
        before = api.writes
        result = apply(api, trigger)
        self.assertEqual(result["result"], "already_acknowledged")
        self.assertEqual(api.phase, "Verification")
        self.assertEqual(api.writes, before)

    def test_matching_card_skips_project_mutation_but_acknowledges_event(self):
        api = MemoryGitHub(phase="Review")
        result = apply(api)
        self.assertEqual(result["result"], "applied")
        self.assertEqual(api.mutations(), [])
        self.assertEqual(api.writes, 1)

    def test_newest_unacknowledged_label_wins_and_older_labels_are_pruned(self):
        api = MemoryGitHub(history=[event(1, label="status:in-progress"), event(2, seconds=1)])
        api.comments = [comment(receipt(1, label="status:in-progress", observed="In progress"))]
        result = apply(api, api.trigger(label="status:in-progress"))  # Out-of-order delivery.
        self.assertEqual(result["request_event_id"], 2)
        self.assertEqual(api.labels, {"status:review"})
        self.assertEqual(len(api.comments), 1)

    def test_reopen_does_not_replay_a_retained_acknowledged_label(self):
        api = MemoryGitHub(phase="Done", history=[event(1), event(2, "closed", seconds=1),
                                                  event(3, "reopened", seconds=2)])
        api.comments = [comment(receipt())]
        result = apply(api, api.trigger("reopened"))
        self.assertEqual((api.phase, api.state, result["request_event_id"]), ("Backlog", "open", 3))
        self.assertEqual(api.labels, set())

    def test_legacy_label_on_reopen_is_uncertain_not_pending(self):
        api = MemoryGitHub(phase="Done", history=[event(1), event(2, "closed", seconds=1),
                                                  event(3, "reopened", seconds=2)])
        with self.assertRaises(status.StateChanged):
            apply(api, api.trigger("reopened"))
        self.assertEqual(api.writes, 0)

    def test_closed_issue_enrolls_as_done_and_keeps_close_reason(self):
        api = MemoryGitHub(card=False, phase="Backlog", history=[event(1), event(2, "closed", seconds=1)])
        api.reason = "not_planned"
        result = apply(api, api.trigger("closed"))
        self.assertEqual((result["result"], api.phase), ("applied", "Done"))
        self.assertTrue(api.card)
        self.assertEqual(api.reason, "not_planned")
        self.assertFalse(any(call[0] == "PATCH" and call[1] == status.issue_path(REPO, ISSUE) for call in api.calls))
        self.assertEqual(api.labels, set())

    def test_archived_lifecycle_stays_archived_and_open_label_can_restore(self):
        api = MemoryGitHub(archived=True, history=[event(1, "closed")])
        result = apply(api, api.trigger("closed"))
        self.assertEqual(result["result"], "archived")
        self.assertEqual(api.mutations(), [])
        self.assertTrue(api.archived)
        api.append("reopened")
        apply(api, api.trigger("reopened"))
        self.assertTrue(api.archived)
        api.append("labeled")
        apply(api)
        self.assertFalse(api.archived)
        self.assertEqual(api.phase, "Review")

    def test_history_lag_unknown_labels_and_ambiguous_first_event_fail_without_writes(self):
        cases = []
        missing = MemoryGitHub()
        missing.history = []
        cases.append(missing)
        unknown = MemoryGitHub(history=[event(1, label="status:done")])
        cases.append(unknown)
        ambiguous = MemoryGitHub(history=[event(1), event(2, "unlabeled"), event(3)])
        cases.append(ambiguous)
        for api in cases:
            with self.subTest(api=api), self.assertRaises((status.StateChanged, ValueError)):
                apply(api)
            self.assertEqual(api.writes, 0)

    def test_source_change_before_write_stops_without_project_mutations(self):
        api = MemoryGitHub()
        api.on_project_read = lambda current: current.append("closed")
        with self.assertRaises(status.StateChanged):
            apply(api)
        self.assertEqual(api.mutations(), [])

    def test_new_request_after_acknowledgement_is_not_pruned(self):
        api = MemoryGitHub(history=[event(1, label="status:in-progress"), event(2, seconds=1)])
        api.comments = [comment(receipt(1, label="status:in-progress", observed="In progress"))]
        api.on_receipt_write = lambda current: current.append("labeled", "status:verification")
        with self.assertRaises(status.StateChanged):
            apply(api)
        self.assertIn("status:verification", api.labels)
        self.assertFalse(any(call[0] == "DELETE" for call in api.calls))

    def test_readded_label_during_cleanup_is_detected_not_silently_acknowledged(self):
        api = MemoryGitHub(history=[event(1, label="status:in-progress"), event(2, seconds=1)])
        api.comments = [comment(receipt(1, label="status:in-progress", observed="In progress"))]
        def readd(current):
            current.append("unlabeled", "status:in-progress")
            current.append("labeled", "status:in-progress")
        api.on_delete = readd
        with self.assertRaises(status.StateChanged):
            apply(api)

    def test_explicit_repair_requires_expected_status_and_cannot_close_issues(self):
        api = MemoryGitHub(phase="Review")
        with self.assertRaises(status.StateChanged):
            apply(api, {}, repair_status="Verification", expected_status="Ready")
        with self.assertRaises(ValueError):
            apply(api, {}, repair_status="Done", expected_status="Review")
        self.assertEqual(api.writes, 0)
        result = apply(api, {}, repair_status="Verification", expected_status="Review")
        self.assertEqual((result["result"], api.phase, api.state), ("repaired", "Verification", "open"))
        self.assertEqual(api.labels, set())

    def test_new_card_waits_for_default_but_old_unset_card_does_not(self):
        api = MemoryGitHub(phase=None)
        api.created = NOW.isoformat()
        api.default_statuses = [None, "Backlog"]
        sleeps = Mock()
        status.reconcile(api, REPO, ISSUE, api.trigger(), now=lambda: NOW, sleep=sleeps)
        self.assertEqual(sleeps.call_count, 2)
        self.assertEqual(api.phase, "Review")
        old = MemoryGitHub(phase=None)
        apply(old)
        self.assertEqual(old.phase, "Review")

    def test_new_card_without_default_fails_after_bounded_wait(self):
        api = MemoryGitHub(phase=None)
        api.created = NOW.isoformat()
        sleeps = Mock()
        with self.assertRaises(status.StateChanged):
            status.reconcile(api, REPO, ISSUE, api.trigger(), now=lambda: NOW, sleep=sleeps)
        self.assertEqual(sleeps.call_count, 30)
        self.assertEqual(api.mutations(), [])

    def test_pending_before_write_failure_never_replays_on_retry(self):
        api = MemoryGitHub()
        def interrupted(_current):
            raise status.GitHubError("Receipt write outcome was initially uncertain")
        api.on_receipt_write = interrupted
        with self.assertRaises(status.GitHubError):
            apply(api)
        saved = status.read_receipt(api, REPO, ISSUE)
        self.assertEqual(saved["state"], "pending")
        self.assertEqual(api.mutations(), [])
        with self.assertRaises(status.StateChanged):
            apply(api)
        self.assertEqual(api.mutations(), [])
        self.assertEqual(api.phase, "Ready")

    def test_unknown_field_write_can_only_confirm_matching_observation(self):
        api = MemoryGitHub()
        def interrupted(_current):
            raise status.GitHubError("Field write response lost")
        api.on_status_write = interrupted
        with self.assertRaises(status.GitHubError):
            apply(api)
        self.assertEqual(api.phase, "Review")
        self.assertEqual(status.read_receipt(api, REPO, ISSUE)["state"], "pending")
        before = len(api.mutations())
        result = apply(api)
        self.assertEqual(result["result"], "confirmed_pending")
        self.assertEqual(len(api.mutations()), before)
        self.assertEqual(status.read_receipt(api, REPO, ISSUE)["state"], "applied")

    def test_pending_retry_does_not_overwrite_a_later_board_edit(self):
        api = MemoryGitHub()
        api.on_status_write = lambda _current: (_ for _ in ()).throw(status.GitHubError("lost response"))
        with self.assertRaises(status.GitHubError):
            apply(api)
        api.phase = "Verification"
        before = api.writes
        with self.assertRaises(status.StateChanged):
            apply(api)
        self.assertEqual((api.phase, api.writes), ("Verification", before))
        apply(api, {}, repair_status="Verification", expected_status="Verification")
        self.assertEqual(status.read_receipt(api, REPO, ISSUE)["state"], "applied")

    def test_failure_after_label_cleanup_resumes_without_repeating_project_write(self):
        api = MemoryGitHub(history=[event(1, label="status:in-progress"), event(2, seconds=1)])
        api.comments = [comment(receipt(1, label="status:in-progress", observed="In progress"))]
        api.after_delete = lambda _current: (_ for _ in ()).throw(status.GitHubError("cleanup response lost"))
        with self.assertRaises(status.GitHubError):
            apply(api)
        self.assertEqual(api.labels, {"status:review"})
        self.assertEqual(status.read_receipt(api, REPO, ISSUE)["state"], "pending")
        before = len(api.mutations())
        result = apply(api)
        self.assertEqual(result["result"], "confirmed_pending")
        self.assertEqual(len(api.mutations()), before)

    def test_failure_before_final_receipt_is_recoverable(self):
        api = MemoryGitHub()
        original = api.rest
        def fail_final(path, method="GET", payload=None):
            if method == "PATCH" and payload and '"state": "applied"' in payload.get("body", ""):
                raise status.GitHubError("Final acknowledgement failed", 503)
            return original(path, method, payload)
        api.rest = fail_final
        with self.assertRaises(status.GitHubError):
            apply(api)
        self.assertEqual(status.read_receipt(api, REPO, ISSUE)["state"], "pending")
        api.rest = original
        before = len(api.mutations())
        self.assertEqual(apply(api)["result"], "confirmed_pending")
        self.assertEqual(len(api.mutations()), before)

    def test_failure_after_final_receipt_is_an_acknowledged_noop(self):
        api = MemoryGitHub()
        def lose_applied_response(current):
            saved = status.parse_receipt(current.comments[0], REPO, ISSUE)
            if saved["state"] == "pending":
                current.on_receipt_write = lose_applied_response
            else:
                raise status.GitHubError("Final acknowledgement response lost")
        api.on_receipt_write = lose_applied_response
        with self.assertRaises(status.GitHubError):
            apply(api)
        before = api.writes
        self.assertEqual(apply(api)["result"], "already_acknowledged")
        self.assertEqual(api.writes, before)

    def test_closed_issue_removes_unknown_status_label_without_bad_receipt(self):
        api = MemoryGitHub(history=[event(1, "closed"), event(2, label="status:unknown", seconds=1)])
        apply(api, api.trigger("closed"))
        self.assertEqual((api.phase, api.labels), ("Done", set()))
        saved = status.read_receipt(api, REPO, ISSUE)
        self.assertEqual((saved["state"], saved["event"]), ("applied", "closed"))

    def test_receipt_that_disagrees_with_history_cannot_replay_or_suppress_intent(self):
        api = MemoryGitHub()
        api.comments = [comment(dict(receipt(), label="status:ready"))]
        with self.assertRaises(status.StateChanged):
            apply(api)
        self.assertEqual(api.writes, 0)

    def test_unknown_project_status_fails_before_recording_a_pending_request(self):
        api = MemoryGitHub(phase="Undocumented phase")
        with self.assertRaises(ValueError):
            apply(api)
        self.assertEqual(api.writes, 0)


if __name__ == "__main__":
    unittest.main()
