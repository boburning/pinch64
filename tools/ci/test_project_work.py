# SPDX-License-Identifier: GPL-3.0-or-later
"""Independent lifecycle observations: no network or production mutations."""

import base64
import copy
import io
import json
import unittest
from unittest.mock import patch

import project_work as work
import test_project_next as selection
import test_project_status as controller


BODY = "## Acceptance\nAnswer the bounded question and retain its evidence.\n"
HEAD, MERGE, MAIN = "a" * 40, "b" * 40, "c" * 40


def packet():
    return dict(schema=1, issue=1, operation="session-1-finish", session="runner-1",
                body_sha256=work.digest(BODY), reopened_event_id=None,
                kind="investigation", outcome="completed", acceptance_confirmed=True,
                summary="The controlled experiment answered its question; stop this approach.",
                criteria=[dict(criterion="Answer the question", result="satisfied",
                               explanation="The negative control and comparison establish the outcome.",
                               evidence=[work.WEB + "/issues/1#issuecomment-9"])])


def issue(number=1, **changes):
    return dict(id=number + 40, node_id=f"I_{number}", number=number, title="Bounded investigation", body=BODY,
                state="open", state_reason=None, comments=0, labels=[],
                html_url=f"{work.WEB}/issues/{number}",
                updated_at="2026-12-24T10:00:00Z", **changes)


def comment(identifier, body, number=1, **changes):
    return dict(id=identifier, body=body, author_association="OWNER",
                user={"login": "boburning", "type": "User"},
                html_url=f"{work.WEB}/issues/{number}#issuecomment-{identifier}",
                issue_url=f"https://api.github.com/{work.API}/issues/{number}",
                updated_at="2026-12-24T10:00:00Z", **changes)


class API:
    def __init__(self):
        self.item = issue()
        self.comments = []
        self.events = []
        self.reads = self.writes = 0
        self.on_post = self.on_close = None
        self.on_label = None
        self.extra = {}
        self.requests = []

    def rest(self, path, method="GET", payload=None):
        self.requests.append((method, path, copy.deepcopy(payload)))
        if method == "GET":
            self.reads += 1
        else:
            self.writes += 1
        if path == work.issue_path(1):
            if method == "PATCH":
                self.item.update(payload)
                if payload.get("state") == "closed":
                    self.events.append(dict(id=500, event="closed"))
                if self.on_close:
                    self.on_close(self)
            return copy.deepcopy(dict(self.item, comments=len(self.comments)))
        if path == work.issue_path(2):
            return issue(2)
        if path == work.issue_path(1) + "/labels" and method == "POST":
            self.item["labels"] = [{"name": name} for name in payload["labels"]]
            self.events.append(dict(id=400, event="labeled", label={"name": payload["labels"][0]},
                                    created_at="2026-12-24T12:00:00Z"))
            if self.on_label:
                self.on_label(self)
            return copy.deepcopy(self.item["labels"])
        if path == work.issue_path(1) + "/comments" and method == "POST":
            created = comment(100 + len(self.comments), payload["body"])
            self.comments.append(created)
            if self.on_post:
                self.on_post(self)
            return copy.deepcopy(created)
        prefix = work.API + "/issues/comments/"
        if path.startswith(prefix):
            identifier = int(path[len(prefix):])
            for row in self.comments:
                if row["id"] == identifier:
                    if method == "PATCH":
                        row.update(payload)
                    return copy.deepcopy(row)
        if path in self.extra:
            value = self.extra[path]
            if isinstance(value, Exception):
                raise value
            return copy.deepcopy(value)
        raise AssertionError((method, path, payload))

    def paginate(self, path, **kwargs):
        self.reads += 1
        if path in self.extra:
            value = self.extra[path]
            if isinstance(value, Exception):
                raise value
            return copy.deepcopy(value)
        if "/events?" in path or path.endswith("/events"):
            return [dict(created_at="2026-12-24T10:00:00Z", **copy.deepcopy(row))
                    if "created_at" not in row else copy.deepcopy(row) for row in self.events]
        if "/comments?" in path or path.endswith("/comments"):
            return copy.deepcopy(self.comments)
        if path in self.extra:
            value = self.extra[path]
            if isinstance(value, Exception):
                raise value
            return copy.deepcopy(value)
        raise AssertionError(path)

    def job_log(self, job):
        return self.rest(f"{work.API}/actions/jobs/{job}/logs")


def run(identifier, sha, event):
    return dict(id=identifier, run_attempt=1, path=work.ci.CI, event=event,
                head_sha=sha, head_branch="main", status="completed", conclusion="success")


def jobs(run_value):
    return {"total_count": 1, "jobs": [
        dict(id=run_value["id"] + 20, run_id=run_value["id"], run_attempt=1, name="Required",
             head_sha=run_value["head_sha"], status="completed", conclusion="success",
             completed_at="2026-12-24T12:00:00Z")]}


def implementation(api):
    value = packet() | {
        "kind": "implementation", "main_sha": MAIN,
        "pull_requests": [dict(number=3, head=HEAD, merge=MERGE, pr_ci_run=10,
                               review_url=work.WEB + "/pull/3#issuecomment-9",
                               review_confirmed=True)],
    }
    pr_ci = run(10, HEAD, "pull_request")
    pr_ci["pull_requests"] = [dict(number=3, head={"sha": HEAD}, base={"ref": "main"})]
    api.extra.update({
        work.API + "/pulls/3": {
            "merged": True, "base": {"ref": "main", "repo": {"full_name": work.REPO}},
            "head": {"sha": HEAD}, "merge_commit_sha": MERGE},
        work.API + "/issues/comments/9": comment(9, "Independent review approved.", number=3),
        work.API + "/actions/runs/10": pr_ci,
        work.API + f"/actions/runs?event=pull_request&head_sha={HEAD}&per_page=100":
            {"total_count": 1, "workflow_runs": [pr_ci]},
        work.API + "/actions/runs/10/jobs?filter=latest": jobs(run(10, HEAD, "pull_request")),
        work.API + "/actions/workflows/ci.yml/runs?event=push&branch=main&head_sha=" + MAIN:
            {"total_count": 1, "workflow_runs": [run(11, MAIN, "push")]},
        work.API + "/actions/runs/11/jobs?filter=latest": jobs(run(11, MAIN, "push")),
        work.API + "/git/ref/heads/main": {"object": {"sha": MAIN}},
        work.API + f"/compare/{MERGE}...{MAIN}?per_page=1":
            {"status": "ahead", "merge_base_commit": {"sha": MERGE}},
    })
    return value


def historical_implementation(api):
    value = implementation(api)
    pr = api.extra[work.API + "/pulls/3"]
    pr.update(number=3, created_at="2026-12-24T10:00:00Z", merged_at="2026-12-24T12:10:00Z")
    pr["head"].update(ref="work/selected", repo={"full_name": work.REPO})
    run = api.extra[work.API + "/actions/runs/10"]
    run.update(pull_requests=[], head_branch="work/selected", repository={"full_name": work.REPO},
               head_repository={"full_name": work.REPO}, created_at="2026-12-24T11:00:00Z")
    api.extra[work.API + "/issues/3/events?per_page=100"] = [
        dict(id=200, event="merged", commit_id=MERGE, created_at=pr["merged_at"]),
        dict(id=201, event="closed", created_at=pr["merged_at"]),
        dict(id=202, event="head_ref_deleted", created_at="2026-12-24T12:10:02Z")]
    for event in api.extra[work.API + "/issues/3/events?per_page=100"]:
        event["url"] = f"https://api.github.com/{work.API}/issues/events/{event['id']}"
    checkout = dict(id=31, run_id=10, run_attempt=1, head_sha=HEAD, name="Select native checks",
                    status="completed", conclusion="success", steps=[
                        dict(name="Check out the tested source", number=2, status="completed", conclusion="success")])
    rows = api.extra[work.API + "/actions/runs/10/jobs?filter=latest"]
    rows["jobs"].append(checkout)
    rows["total_count"] += 1
    tested, base = "d" * 40, "e" * 40
    api.extra[work.API + "/git/commits/" + tested] = {
        "sha": tested, "parents": [{"sha": base}, {"sha": HEAD}]}
    api.extra[work.API + "/actions/jobs/31/logs"] = "\n".join([
        "2026-12-24T11:00:02.1234567Z [command]/usr/bin/git -c protocol.version=2 fetch --no-tags "
        f"--prune --no-recurse-submodules --depth=2 origin +{tested}:refs/remotes/pull/3/merge",
        "2026-12-24T11:00:03.1234567Z [command]/usr/bin/git checkout --progress --force refs/remotes/pull/3/merge",
        "2026-12-24T11:00:04.1234567Z [command]/usr/bin/git log -1 --format=%H",
        f"2026-12-24T11:00:04.1234568Z {tested}"])
    return value


def bot_receipt(**changes):
    value = dict(schema=1, repository=work.REPO, issue=1, project_owner="boburning",
                 project_number=3, event_id=400, event="labeled", label="status:review",
                 acknowledged_through=401, observed_status="Review", requested_status="Review",
                 run_url=work.WEB + "/actions/runs/1", recorded_at="2026-12-24T12:00:00Z",
                 state="applied", issue_state="open",
                 expected_item=dict(id="PVTI_1", archived=False, status="In progress"))
    value.update(changes)
    row = comment(90, work.status.receipt_body(value))
    row["user"] = dict(login="github-actions[bot]", type="Bot")
    return row


FOOTER = "\n\n---\n_Generated by [Claude Code](https://claude.ai/code)_"


class FooterAPI(API):
    """An access that appends its own footer to every comment it writes."""

    def rest(self, path, method="GET", payload=None):
        if method in ("POST", "PATCH") and "/comments" in path and "body" in (payload or {}):
            payload = dict(payload, body=payload["body"] + FOOTER)
        return super().rest(path, method, payload)


class ProviderFooter(unittest.TestCase):
    def test_finish_closes_and_repeats_when_the_access_appends_its_footer(self):
        api = FooterAPI()
        result = work.finish(api, 1, packet(), apply=True)
        self.assertEqual(result["result"], "closed")
        self.assertTrue(api.comments[0]["body"].endswith(FOOTER))
        self.assertEqual(len(api.comments), 1)
        before = api.writes
        self.assertEqual(work.finish(api, 1, packet(), apply=True)["result"], "already_closed")
        self.assertEqual(api.writes, before)

    def test_a_reader_without_the_footer_accepts_a_record_that_has_one(self):
        api = API()
        work.finish(api, 1, packet(), apply=True)
        plain = work.record(api.comments[0], work.DISPOSITION)
        footed = dict(api.comments[0], body=api.comments[0]["body"] + FOOTER)
        self.assertEqual(work.record(footed, work.DISPOSITION), plain)

    def test_any_other_change_beside_the_footer_still_reads_as_an_edit(self):
        api = API()
        work.finish(api, 1, packet(), apply=True)
        body = api.comments[0]["body"]
        marker, _, text = body.partition("\n\n")
        edits = {
            "text added before the footer": body + "Actually unverified\n" + FOOTER,
            "text added after the footer": body + FOOTER + "\nActually unverified\n",
            "a footer that differs by a character": body + FOOTER.replace("Claude Code", "Claude code"),
            "a footer without its rule": body + "\n\n_Generated by [Claude Code](https://claude.ai/code)_",
            "a footer run into the last line": body.rstrip() + " " + FOOTER.lstrip(),
            "the footer twice": body + FOOTER + FOOTER,
            "text removed before the footer": marker + "\n\n" + text[:-30] + FOOTER,
            "the footer alone in place of the text": marker + "\n\n" + FOOTER.lstrip(),
            "blank space added before the text": marker + "\n\n " + text + FOOTER,
            "a newline after the footer": body + FOOTER + "\n",
            "a space after the footer": body + FOOTER + " ",
            "no blank line before the footer": body + FOOTER[1:],
            "more blank lines before the footer": body + "\n" + FOOTER,
            "spaces at the end of the text": body[:-1] + "  \n" + FOOTER,
            "a no-break space before the footer": body + "\u00a0" + FOOTER,
            "a footer with CRLF line ends": body + FOOTER.replace("\n", "\r\n"),
        }
        for name, changed in edits.items():
            with self.subTest(edit=name), self.assertRaisesRegex(ValueError, "was edited"):
                work.record(dict(api.comments[0], body=changed), work.DISPOSITION)
        api.comments[0]["body"] = edits["text added before the footer"]
        with self.assertRaises(ValueError):
            work.finish(api, 1, packet(), apply=True)

    def test_a_footer_that_the_text_itself_ends_with_is_part_of_the_record(self):
        rendered = work.record_body(work.CHECKPOINT, {"schema": 1}, "Claim." + FOOTER)
        stored = comment(7, rendered)
        self.assertEqual(work.record(stored, work.CHECKPOINT)["schema"], 1)
        self.assertEqual(work.record(dict(stored, body=rendered + FOOTER), work.CHECKPOINT)["schema"], 1)
        with self.assertRaisesRegex(ValueError, "was edited"):
            work.record(dict(stored, body=rendered.replace("Claim.", "Claim!")), work.CHECKPOINT)

    def test_a_digest_that_covers_the_footer_still_verifies(self):
        # Hand-made records on #2230 digest their text with the footer in it.
        text = "Claim." + FOOTER
        data = {"schema": 1, "issue": 1, "session": "runner-hand", "state": "released",
                "text_sha256": work.digest(text)}
        body = work.CHECKPOINT + "\n" + json.dumps(data, sort_keys=True) + "\n\n" + text
        self.assertEqual(work.record(comment(8, body), work.CHECKPOINT)["session"], "runner-hand")
        with self.assertRaisesRegex(ValueError, "was edited"):
            work.record(comment(8, body.replace("Claim.", "Claim!")), work.CHECKPOINT)

    def test_checkpoint_records_repeats_and_edits_under_its_guard(self):
        api = FooterAPI()
        first = work.checkpoint(api, 1, "runner-foot", "Only the parser slice.")
        self.assertEqual(first["result"], "recorded")
        self.assertTrue(api.comments[0]["body"].endswith(FOOTER))
        writes = api.writes
        again = work.checkpoint(api, 1, "runner-foot", "Only the parser slice.")
        self.assertEqual(again["result"], "unchanged")
        self.assertEqual((len(api.comments), api.writes), (1, writes))
        with self.assertRaises(ValueError):
            work.checkpoint(api, 1, "runner-foot", "A changed checkpoint without an edit guard.")
        stored_sha = work.digest(api.comments[0]["body"])
        self.assertEqual(first["comment"]["body_sha256"], stored_sha)
        same = work.checkpoint(api, 1, "runner-foot", "Only the parser slice.",
                               comment_id=first["comment"]["id"], expected_comment_sha=stored_sha)
        self.assertEqual(same["result"], "unchanged")
        self.assertEqual(api.writes, writes)
        with self.assertRaises(ValueError):
            work.checkpoint(api, 1, "runner-foot", "Paused.", state="paused",
                            next_check="2026-12-31T00:00:00Z", comment_id=first["comment"]["id"],
                            expected_comment_sha=work.digest(api.comments[0]["body"][:-len(FOOTER)]))
        edited = work.checkpoint(api, 1, "runner-foot", "Paused.", state="paused",
                                 next_check="2026-12-31T00:00:00Z", comment_id=first["comment"]["id"],
                                 expected_comment_sha=stored_sha)
        self.assertEqual(edited["result"], "recorded")
        self.assertEqual(work.record(api.comments[0], work.CHECKPOINT)["state"], "paused")
        self.assertEqual(len(api.comments), 1)

    def test_a_checkpoint_edited_beside_its_footer_is_refused_as_edited(self):
        api = FooterAPI()
        work.checkpoint(api, 1, "runner-foot", "Only the parser slice.")
        api.comments[0]["body"] = api.comments[0]["body"].replace("parser", "lexer")
        with self.assertRaisesRegex(ValueError, "was edited"):
            work.checkpoint(api, 1, "runner-foot", "Only the parser slice.")

    def test_a_different_valid_record_after_the_write_is_unconfirmed(self):
        for edit in (False, True):
            with self.subTest(edit=edit):
                api = FooterAPI()
                first = None
                if edit:
                    first = work.checkpoint(api, 1, "runner-foot", "Only the parser slice.")["comment"]
                other = work.record_body(
                    work.CHECKPOINT, {"schema": 1, "issue": 1, "session": "runner-foot",
                                      "state": "released", "next_check": None},
                    "Someone else's text.") + FOOTER
                original = api.rest
                def rest(path, method="GET", payload=None):
                    out = original(path, method, payload)
                    if method in ("POST", "PATCH") and "/comments" in path:
                        api.comments[0]["body"] = other
                    return out
                api.rest = rest
                with self.assertRaisesRegex(RuntimeError, "unconfirmed"):
                    if edit:
                        work.checkpoint(api, 1, "runner-foot", "Paused.", state="paused",
                                        next_check="2026-12-31T00:00:00Z", comment_id=first["id"],
                                        expected_comment_sha=first["body_sha256"])
                    else:
                        work.checkpoint(api, 1, "runner-foot", "Only the parser slice.")

    def test_same_text_with_another_state_is_not_the_same_checkpoint(self):
        api = FooterAPI()
        work.checkpoint(api, 1, "runner-foot", "Only the parser slice.")
        writes = api.writes
        with self.assertRaisesRegex(ValueError, "already has a checkpoint"):
            work.checkpoint(api, 1, "runner-foot", "Only the parser slice.", state="released")
        self.assertEqual(api.writes, writes)

    def test_a_plain_access_still_handles_text_that_ends_with_the_footer(self):
        api = API()
        text = "Claim." + FOOTER
        self.assertEqual(work.checkpoint(api, 1, "runner-own", text)["result"], "recorded")
        self.assertEqual(work.checkpoint(api, 1, "runner-own", text)["result"], "unchanged")
        self.assertEqual(len(api.comments), 1)


class Finish(unittest.TestCase):
    def test_preview_does_not_mutate_and_non_code_needs_no_pr(self):
        api = API()
        result = work.finish(api, 1, packet())
        self.assertEqual(result["result"], "preview")
        self.assertEqual(result["close"], {"state": "closed", "state_reason": "completed"})
        self.assertEqual(api.writes, 0)
        self.assertFalse(any("/actions/" in p for _, p, _ in api.requests))

    def test_explicit_acceptance_precedes_closure_and_retry_is_read_only(self):
        api = API()
        result = work.finish(api, 1, packet(), apply=True)
        self.assertEqual(result["result"], "closed")
        writes = [(method, path) for method, path, _ in api.requests if method != "GET"]
        self.assertEqual(writes, [("POST", work.issue_path(1) + "/comments"),
                                  ("PATCH", work.issue_path(1))])
        self.assertIn("stop this approach", api.comments[0]["body"])
        before = api.writes
        self.assertEqual(work.finish(api, 1, packet(), apply=True)["result"], "already_closed")
        self.assertEqual(api.writes, before)

    def test_delayed_closure_history_keeps_bounded_wait_and_checks_episode(self):
        for reopened in (False, True):
            api = API()
            def lag(target):
                target.events.clear()
                target.comments.append(bot_receipt(event="closed", event_id=500, label=None,
                    acknowledged_through=500, issue_state="closed", requested_status="Done", observed_status="Done"))
            api.on_close = lag
            original = api.paginate
            def delayed(path, **kwargs):
                rows = original(path, **kwargs)
                if path.endswith("/events") and not api.events:
                    if reopened:
                        api.events.extend([dict(id=498, event="closed"), dict(id=499, event="reopened")])
                    api.events.append(dict(id=500, event="closed"))
                return rows
            api.paginate = delayed
            with patch.object(work.time, "monotonic", side_effect=[0, 0, 1]):
                if reopened:
                    with self.assertRaisesRegex(RuntimeError, "reopening changed"):
                        work.finish(api, 1, packet(), apply=True, wait_seconds=1)
                else:
                    result = work.finish(api, 1, packet(), apply=True, wait_seconds=1)
                    self.assertTrue(result["projection"]["confirmed"])
            self.assertEqual(api.writes, 2)

    def test_interrupted_disposition_resumes_without_a_second_comment(self):
        api = API()
        def stop_after_write(_):
            raise OSError("Lost response after comment was saved")
        api.on_post = stop_after_write
        with self.assertRaises(OSError):
            work.finish(api, 1, packet(), apply=True)
        self.assertEqual(api.item["state"], "open")
        self.assertEqual(len(api.comments), 1)
        api.on_post = None
        self.assertEqual(work.finish(api, 1, packet(), apply=True)["result"], "closed")
        self.assertEqual(len(api.comments), 1)

    def test_lost_closure_response_resumes_without_another_close(self):
        api = API()
        api.on_close = lambda _: (_ for _ in ()).throw(OSError("Lost close response"))
        with self.assertRaises(OSError):
            work.finish(api, 1, packet(), apply=True)
        self.assertEqual(api.item["state"], "closed")
        writes = api.writes
        api.on_close = None
        work.finish(api, 1, packet(), apply=True)
        self.assertEqual(api.writes, writes)

    def test_unmet_or_unassessed_criteria_never_close(self):
        for change in ("unmet", "unconfirmed", "empty"):
            api, value = API(), packet()
            if change == "unmet":
                value["criteria"][0]["result"] = "unmet"
            elif change == "empty":
                value["criteria"] = []
            else:
                value["acceptance_confirmed"] = False
            with self.subTest(change=change), self.assertRaises(ValueError):
                work.finish(api, 1, value, apply=True)
            self.assertEqual(api.writes, 0)

    def test_scope_change_and_reopening_invalidate_old_acceptance(self):
        for change in ("body", "reopened"):
            api = API()
            if change == "body":
                api.item["body"] += "A second required behavior.\n"
            else:
                api.events = [dict(id=50, event="reopened")]
            with self.subTest(change=change), self.assertRaises(ValueError):
                work.finish(api, 1, packet(), apply=True)
            self.assertEqual(api.writes, 0)

    def test_concurrent_change_after_evidence_stops_before_closing(self):
        for change in ("scope", "reopen", "second_record"):
            api = API()
            def alter(target):
                if change == "scope":
                    target.item["body"] += "New acceptance"
                elif change == "reopen":
                    target.events.append(dict(id=50, event="reopened"))
                else:
                    duplicate = copy.deepcopy(target.comments[0])
                    duplicate["id"] = 999
                    target.comments.append(duplicate)
            api.on_post = alter
            with self.subTest(change=change), self.assertRaises(RuntimeError):
                work.finish(api, 1, packet(), apply=True)
            self.assertEqual(api.item["state"], "open")

    def test_foreign_or_edited_record_cannot_establish_completion(self):
        api = API()
        work.finish(api, 1, packet(), apply=True)
        api.comments[0]["author_association"] = "NONE"
        with self.assertRaises(RuntimeError):
            work.finish(api, 1, packet(), apply=True)
        api.comments[0]["author_association"] = "OWNER"
        api.comments[0]["body"] += "Actually unverified\n"
        with self.assertRaises(ValueError):
            work.finish(api, 1, packet(), apply=True)

    def test_disposition_metadata_must_match_its_issue_and_input(self):
        for field, bad in (("issue", 2), ("outcome", "not_planned"), ("session", "another")):
            api = API()
            work.finish(api, 1, packet(), apply=True)
            body = api.comments[0]["body"].splitlines()
            metadata = json.loads(body[1])
            metadata[field] = bad
            body[1] = json.dumps(metadata)
            api.comments[0]["body"] = "\n".join(body) + "\n"
            with self.subTest(field=field), self.assertRaises((ValueError, RuntimeError)):
                work.finish(api, 1, packet(), apply=True)

    def test_closure_projection_requires_exact_applied_closure_acknowledgement(self):
        for state, event_id, archived, observed, confirmed in (
                ("pending", 500, False, "Done", False),
                ("applied", 400, False, "Done", False),
                ("applied", 500, False, "Done", True),
                ("applied", 500, True, "Review", True)):
            api = API()
            api.item.update(state="closed", state_reason="completed")
            api.events = [dict(id=400, event="closed"), dict(id=450, event="reopened"),
                          dict(id=500, event="closed")]
            api.comments = [bot_receipt(state=state, event="closed", label=None,
                                       event_id=event_id, acknowledged_through=event_id,
                                       issue_state="closed", requested_status="Done", observed_status=observed,
                                       expected_item=dict(id="PVTI_1", archived=archived, status="Review"))]
            with self.subTest(state=state, event_id=event_id, archived=archived):
                self.assertEqual(work.closure_projection(api, 1, "completed")["confirmed"], confirmed)
                self.assertEqual(api.writes, 0)

    def test_later_label_or_explicit_repair_can_confirm_current_closed_episode(self):
        for event in ("labeled", "repair"):
            api = API()
            api.item.update(state="closed", state_reason="completed")
            api.events = [dict(id=500, event="closed"),
                          dict(id=300, event="labeled", label={"name": "status:verification"}),
                          dict(id=301, event="unlabeled", label={"name": "status:verification"})]
            api.comments = [bot_receipt(event=event, event_id=300 if event == "labeled" else None,
                                       label="status:verification" if event == "labeled" else None,
                                       acknowledged_through=300, issue_state="closed",
                                       requested_status="Done", observed_status="Done")]
            with self.subTest(event=event):
                self.assertTrue(work.closure_projection(api, 1, "completed")["confirmed"])
                api.events.append(dict(id=302, event="reopened"))
                # A fresh close whose event has not appeared yet cannot use the old acknowledgement.
                self.assertFalse(work.closure_projection(api, 1, "completed")["confirmed"])
                api.events.append(dict(id=303, event="closed"))
                self.assertFalse(work.closure_projection(api, 1, "completed")["confirmed"])

    def test_closure_projection_rejects_contradictory_history_and_changed_reason(self):
        api = API()
        api.item.update(state="closed", state_reason="completed")
        api.events = [dict(id=500, event="closed")]
        api.comments = [bot_receipt(event="repair", event_id=None, label=None,
                                   acknowledged_through=999, issue_state="closed",
                                   requested_status="Done", observed_status="Done")]
        with self.assertRaises(RuntimeError):
            work.closure_projection(api, 1, "completed")
        api.comments = []
        api.item["state_reason"] = "not_planned"
        with self.assertRaises(RuntimeError):
            work.closure_projection(api, 1, "completed")

    def test_stopped_and_duplicate_work_preserve_their_close_reasons(self):
        for reason in ("not_planned", "duplicate"):
            api, value = API(), packet()
            value.update(outcome=reason, acceptance_confirmed=False)
            value["criteria"][0]["result"] = "unmet"
            if reason == "duplicate":
                value["duplicate_of"] = 2
            work.finish(api, 1, value, apply=True)
            self.assertEqual(api.item["state_reason"], reason)
            if reason == "duplicate":
                self.assertEqual(api.item["duplicate_issue_id"], 42)

    def test_implementation_reuses_exact_pr_and_main_verifiers(self):
        api = API()
        value = implementation(api)
        result = work.finish(api, 1, value)
        self.assertEqual(result["result"], "preview")
        self.assertIn(MAIN, result["comment"])
        self.assertEqual(api.writes, 0)

    def test_partial_pr_or_unrelated_failed_and_stale_ci_cannot_complete(self):
        for change in ("unmerged", "head", "pr_event", "review", "main_attempt", "ancestry"):
            api = API()
            value = implementation(api)
            if change == "unmerged":
                api.extra[work.API + "/pulls/3"]["merged"] = False
            elif change == "head":
                api.extra[work.API + "/pulls/3"]["head"]["sha"] = MAIN
            elif change == "pr_event":
                api.extra[work.API + "/actions/runs/10"]["event"] = "workflow_dispatch"
            elif change == "review":
                api.extra[work.API + "/issues/comments/9"]["issue_url"] = "another issue"
            elif change == "main_attempt":
                api.extra[work.API + "/actions/runs/11/jobs?filter=latest"]["jobs"][0]["run_attempt"] = 2
            else:
                api.extra[work.API + f"/compare/{MERGE}...{MAIN}?per_page=1"]["status"] = "diverged"
            with self.subTest(change=change), self.assertRaises((ValueError, RuntimeError)):
                work.finish(api, 1, value, apply=True)
            self.assertEqual(api.writes, 0)

    def test_pr_ci_requires_current_association_and_the_selected_run(self):
        for change in ("other_pr", "other_base", "missing", "ambiguous", "wrong_run"):
            api = API()
            value = implementation(api)
            data = api.extra[work.API + f"/actions/runs?event=pull_request&head_sha={HEAD}&per_page=100"]
            observed = data["workflow_runs"][0]
            if change == "other_pr":
                observed["pull_requests"][0]["number"] = 999
            elif change == "other_base":
                observed["pull_requests"][0]["base"]["ref"] = "release/other"
            elif change == "missing":
                observed["pull_requests"] = []
            elif change == "ambiguous":
                data["workflow_runs"].append(dict(copy.deepcopy(observed), id=12))
                data["total_count"] = 2
            else:
                value["pull_requests"][0]["pr_ci_run"] = 12
            with self.subTest(change=change), self.assertRaises((ValueError, RuntimeError)):
                work.finish(api, 1, value, apply=True)
            self.assertEqual(api.writes, 0)


class HistoricalFinish(unittest.TestCase):
    def test_merged_deleted_branch_uses_retained_checkout_and_issue_events(self):
        api = API()
        value = historical_implementation(api)
        api.extra[work.API + "/actions/jobs/31/logs"] += "\n\x1b[32mFinished checkout\x1b[0m"
        result = work.finish(api, 1, value)
        self.assertEqual(result["result"], "preview")
        self.assertIn("historical checkout and issue events", result["comment"])
        self.assertIn('"tested_merge": "' + "d" * 40, result["comment"])
        self.assertNotIn("Finished checkout", result["comment"])
        self.assertEqual(api.writes, 0)

    def test_historical_identity_failures_never_write(self):
        cases = ("wrong_ref", "formatted_ref", "duplicate_fetch", "wrong_logged_sha", "wrong_parent", "missing_log",
                 "retarget", "automatic_retarget", "incomplete_events", "duplicate_event", "foreign_event",
                 "missing_merge", "foreign_repo", "foreign_head_repo", "wrong_branch", "wrong_attempt",
                 "wrong_job_head", "ambiguous_job", "bad_step", "required_after_merge", "run_before_pr",
                 "run_after_merge", "missing_commit", "known_wrong_pr", "known_wrong_base", "ambiguous_run")
        for case in cases:
            api = API()
            value = historical_implementation(api)
            run = api.extra[work.API + "/actions/runs/10"]
            events = api.extra[work.API + "/issues/3/events?per_page=100"]
            rows = api.extra[work.API + "/actions/runs/10/jobs?filter=latest"]
            job = rows["jobs"][1]
            log_path = work.API + "/actions/jobs/31/logs"
            commit_path = work.API + "/git/commits/" + "d" * 40
            if case == "wrong_ref":
                api.extra[log_path] = api.extra[log_path].replace("pull/3/merge", "pull/999/merge")
            elif case == "formatted_ref":
                api.extra[log_path] = api.extra[log_path].replace("pull/3/merge", "pull/\x1b[32m3\x1b[0m/merge")
            elif case == "duplicate_fetch":
                api.extra[log_path] += "\n" + api.extra[log_path].splitlines()[0]
            elif case == "wrong_logged_sha":
                api.extra[log_path] = api.extra[log_path].rsplit("d" * 40, 1)[0] + "e" * 40
            elif case == "wrong_parent":
                api.extra[commit_path]["parents"][1]["sha"] = MAIN
            elif case == "missing_log":
                api.extra[log_path] = work.status.GitHubError("Logs unavailable", 403)
            elif case in ("retarget", "automatic_retarget"):
                events[-1]["event"] = "base_ref_changed" if case == "retarget" else "automatic_base_change_succeeded"
            elif case == "incomplete_events":
                api.extra[work.API + "/issues/3/events?per_page=100"] = work.status.GitHubError("Page unavailable")
            elif case == "duplicate_event":
                events.append(copy.deepcopy(events[0]))
            elif case == "foreign_event":
                events[0]["url"] = "https://api.github.com/repos/other/project/issues/events/200"
            elif case == "missing_merge":
                events.pop(0)
            elif case == "foreign_repo":
                run["repository"]["full_name"] = "other/project"
            elif case == "foreign_head_repo":
                run["head_repository"]["full_name"] = "other/project"
            elif case == "wrong_branch":
                run["head_branch"] = "another/branch"
            elif case == "wrong_attempt":
                job["run_attempt"] = 2
            elif case == "wrong_job_head":
                job["head_sha"] = MAIN
            elif case == "ambiguous_job":
                rows["jobs"].append(copy.deepcopy(job))
                rows["total_count"] += 1
            elif case == "bad_step":
                job["steps"][0]["conclusion"] = "failure"
            elif case == "required_after_merge":
                rows["jobs"][0]["completed_at"] = "2026-12-24T12:11:00Z"
            elif case == "run_before_pr":
                run["created_at"] = "2026-12-24T09:59:59Z"
            elif case == "run_after_merge":
                run["created_at"] = "2026-12-24T12:11:00Z"
            elif case == "missing_commit":
                api.extra[commit_path] = work.status.GitHubError("Commit unavailable", 404)
            elif case.startswith("known_wrong"):
                run["pull_requests"] = [dict(number=999 if case == "known_wrong_pr" else 3,
                                            head={"sha": HEAD}, base={"ref": "main" if case == "known_wrong_pr" else "other"})]
            else:
                listing = api.extra[work.API + f"/actions/runs?event=pull_request&head_sha={HEAD}&per_page=100"]
                listing["workflow_runs"].append(dict(copy.deepcopy(run), id=12))
                listing["total_count"] += 1
            with self.subTest(case=case), self.assertRaises((RuntimeError, ValueError)):
                work.finish(api, 1, value, apply=True)
            self.assertEqual(api.writes, 0)

    def test_other_unassociated_workflows_still_have_to_succeed(self):
        for native in (False, True):
            for state, conclusion in (("completed", "failure"), ("in_progress", None)):
                api = API()
                value = historical_implementation(api)
                listing = api.extra[work.API + f"/actions/runs?event=pull_request&head_sha={HEAD}&per_page=100"]
                row = copy.deepcopy(listing["workflow_runs"][0])
                row.update(id=12, path=".github/workflows/player.yml", status=state, conclusion=conclusion)
                listing["workflow_runs"].append(row)
                listing["total_count"] += 1
                if native:
                    listing["workflow_runs"][0]["pull_requests"] = [
                        dict(number=3, head={"sha": HEAD}, base={"ref": "main"})]
                with self.subTest(native=native, state=state), self.assertRaises((RuntimeError, ValueError)):
                    work.finish(api, 1, value, apply=True)
                self.assertEqual(api.writes, 0)

    def test_pr_is_rechecked_after_historical_reads(self):
        api = API()
        value = historical_implementation(api)
        original = api.rest
        reads = 0

        def changed(path, *args, **kwargs):
            nonlocal reads
            observed = original(path, *args, **kwargs)
            if path == work.API + "/pulls/3":
                reads += 1
                if reads == 2:
                    observed["base"]["ref"] = "other"
            return observed

        api.rest = changed
        with self.assertRaisesRegex(ValueError, "identity changed"):
            work.finish(api, 1, value, apply=True)
        self.assertEqual(api.writes, 0)

    def test_unknown_workflow_identity_never_becomes_irrelevant(self):
        absent = object()
        variants = [("head_branch", item) for item in (absent, None, "", " ", 7, {}, [])]
        variants += [(key, item) for key in ("head_repository", "repository")
                     for item in (absent, None, "", 7, [], {}, {"full_name": None},
                                  {"full_name": ""}, {"full_name": 7}, {"full_name": []},
                                  {"full_name": "missing-owner"})]
        for native in (False, True):
            for state, conclusion in (("completed", "failure"), ("in_progress", None)):
                for key, invalid in variants:
                    api = API()
                    value = historical_implementation(api)
                    listing = api.extra[work.API + f"/actions/runs?event=pull_request&head_sha={HEAD}&per_page=100"]
                    row = copy.deepcopy(listing["workflow_runs"][0])
                    row.update(id=12, path=".github/workflows/player.yml", status=state, conclusion=conclusion)
                    if invalid is absent:
                        del row[key]
                    else:
                        row[key] = invalid
                    listing["workflow_runs"].append(row)
                    listing["total_count"] += 1
                    if native:
                        listing["workflow_runs"][0]["pull_requests"] = [
                            dict(number=3, head={"sha": HEAD}, base={"ref": "main"})]
                    with self.subTest(native=native, state=state, key=key, invalid=invalid), self.assertRaisesRegex(ValueError, "identity is incomplete"):
                        work.finish(api, 1, value, apply=True)
                    self.assertEqual(api.writes, 0)

    def test_complete_identity_can_distinguish_an_unrelated_failed_workflow(self):
        api = API()
        value = historical_implementation(api)
        listing = api.extra[work.API + f"/actions/runs?event=pull_request&head_sha={HEAD}&per_page=100"]
        row = copy.deepcopy(listing["workflow_runs"][0])
        row.update(id=12, path=".github/workflows/player.yml", head_branch="another/branch", conclusion="failure")
        listing["workflow_runs"].append(row)
        listing["total_count"] += 1
        self.assertEqual(work.finish(api, 1, value)["result"], "preview")
        self.assertEqual(api.writes, 0)

    def test_unknown_pr_branch_cannot_exclude_an_unassociated_workflow(self):
        absent = object()
        for native in (False, True):
            for state, conclusion in (("completed", "failure"), ("in_progress", None)):
                for invalid in (absent, None, "", " ", 7, {}, []):
                    api = API()
                    value = historical_implementation(api)
                    listing = api.extra[work.API + f"/actions/runs?event=pull_request&head_sha={HEAD}&per_page=100"]
                    row = copy.deepcopy(listing["workflow_runs"][0])
                    row.update(id=12, path=".github/workflows/player.yml", status=state, conclusion=conclusion)
                    listing["workflow_runs"].append(row)
                    listing["total_count"] += 1
                    if native:
                        listing["workflow_runs"][0]["pull_requests"] = [
                            dict(number=3, head={"sha": HEAD}, base={"ref": "main"})]
                    head = api.extra[work.API + "/pulls/3"]["head"]
                    if invalid is absent:
                        del head["ref"]
                    else:
                        head["ref"] = invalid
                    with self.subTest(native=native, state=state, invalid=invalid), self.assertRaisesRegex(ValueError, "identity is incomplete"):
                        work.finish(api, 1, value, apply=True)
                    self.assertEqual(api.writes, 0)


class TaskContext(unittest.TestCase):
    def reader(self, count=0):
        api = API()
        root = work.issue_path(1)
        api.comments = [comment(i, f"Evidence {i}") for i in range(1, count + 1)]
        api.extra.update({
            root + "/parent": OSError("unavailable"),
            root + "/sub_issues?per_page=100": [],
            root + "/dependencies/blocked_by?per_page=100": [],
            root + "/dependencies/blocking?per_page=100": [],
            root + "/comments?per_page=100&page=1": api.comments,
            work.API + "/contents/project.json?ref=project-snapshot": OSError("unavailable"),
            work.API + "/pulls?state=open&per_page=100": [],
        })
        return api

    def test_inconsistent_history_withholds_epoch_and_projection_without_losing_claims(self):
        for state, labels, events in (
            ("closed", [], []),
            ("open", [], [dict(id=18, event="labeled", label="bad")]),
            ("open", [{"name": "status:review"}], []),
            ("open", [], [dict(id=17, event="closed")]),
        ):
            api = self.reader(1)
            api.item.update(state=state, labels=labels)
            api.events = events
            result = work.context(api, 1)
            self.assertEqual(result["comments"][0]["id"], 1)
            self.assertNotIn("reopened_event_id", result)
            self.assertNotIn("project", result)
            self.assertIn("history", [row["field"] for row in result["unknown"]])
            with self.assertRaises((work.status.StateChanged, ValueError)):
                work.finish(api, 1, packet(), apply=True)
            if state == "open":
                with self.assertRaises((work.status.StateChanged, ValueError)):
                    work.request_status(api, 1, "review", wait_seconds=0)
            self.assertEqual(api.writes, 0)

    def test_related_issues_are_links_without_their_bodies(self):
        api = self.reader()
        root, long = work.issue_path(1), dict(issue(2), body="Long roadmap", state_reason=None)
        api.extra.update({root + "/parent": long, root + "/sub_issues?per_page=100": [long]})
        result = work.context(api, 1)
        expected = {k: long[k] for k in ("number", "html_url", "title", "state", "state_reason")}
        self.assertEqual(result["parent"], expected)
        self.assertEqual(result["sub_issues"], [expected])
        self.assertIn("body", result["issue"])

    def test_overflow_stops_on_issue_read_and_selection_keeps_recent_comments(self):
        api = self.reader(21)
        api.item["body"] = "\n".join(c["html_url"] for c in api.comments)
        for selection in ((), list(range(1, 22))):
            before = api.reads
            with self.assertRaisesRegex(ValueError, r"21 .*--comment ID") as error:
                work.context(api, 1, selection)
            self.assertIn(api.item["html_url"], str(error.exception))
            self.assertEqual(api.reads - before, 1)
        result = work.context(api, 1, [1, 1])
        self.assertEqual({c["id"] for c in result["comments"]}, {1, *range(12, 22)})
        self.assertEqual(result["older_comments_before_expansion"], 11)
        self.assertEqual(result["older_comments_omitted"], 10)
        self.assertIn("explicit", result["comment_discovery"])
        self.assertIn("historical_ownership", {x["field"] for x in result["unknown"]})
        self.assertEqual(api.writes, 0)

    def test_at_limit_count_only_distinct_same_issue_comments_and_retain_warning(self):
        api = self.reader(20)
        links = [c["html_url"] for c in api.comments]
        api.item["body"] = "\n".join(links + [links[0], comment(21, "", number=2)["html_url"]])
        result = work.context(api, 1)
        self.assertEqual(len(result["comments"]), 20)
        self.assertEqual(result["older_comments_before_expansion"], 10)
        self.assertEqual(result["older_comments_omitted"], 0)
        self.assertIn("historical_ownership", {x["field"] for x in result["unknown"]})

    def test_recent_comments_exposes_unread_links_without_fetching_them(self):
        api = self.reader(23)
        links = [c["html_url"] for c in api.comments]
        api.item["body"] = "\n".join(links + [links[0], comment(24, "", 2)["html_url"]])
        result = work.context(api, 1, recent_comments_only=True)
        self.assertEqual(result["issue"]["body"], api.item["body"])
        self.assertEqual([c["id"] for c in result["comments"]], list(range(14, 24)))
        self.assertEqual(result["older_comments_omitted"], 13)
        self.assertEqual(result["unread_comment_pointers"], 13)
        self.assertIn("--comment", result["comment_discovery"])
        self.assertIn("historical_ownership", {x["field"] for x in result["unknown"]})
        self.assertFalse(any("/issues/comments/" in path for _, path, _ in api.requests))
        self.assertEqual(result["dependencies/blocked_by"], [])
        self.assertEqual(api.writes, 0)
        with self.assertRaisesRegex(ValueError, "--comment"):
            work.context(api, 1, [1], recent_comments_only=True)

    def test_missing_pointer_is_unknown_even_when_all_recent_comments_fit(self):
        api = self.reader(1)
        api.item["body"] = comment(99, "old claim")["html_url"]
        result = work.context(api, 1, recent_comments_only=True)
        self.assertEqual(result["older_comments_omitted"], 0)
        self.assertEqual(result["unread_comment_pointers"], 1)
        self.assertIn("comment_pointers", {x["field"] for x in result["unknown"]})
        self.assertEqual(api.writes, 0)

    def test_open_issue_links_find_related_work_and_keep_failed_checks(self):
        api = self.reader(1)
        url = f"{work.WEB}/issues/1"
        api.extra[work.API + "/pulls?state=open&per_page=100"] = [
            {"number": 2, "body": f"[evidence]({url}#issuecomment-9) and {url}."},
            {"number": 3, "body": f"{url}0 #11 https://github.com/other/repo/issues/1"},
            {"number": 4, "body": f"{work.WEB}/pull/1 {url}abc"},
        ]
        api.extra[f"{work.API}/pulls/2"] = dict(number=2, state="open", head={"sha": HEAD})
        api.extra[f"{work.API}/actions/runs?event=pull_request&head_sha={HEAD}&per_page=100"] = {
            "total_count": 1, "workflow_runs": [dict(run(2, HEAD, "pull_request"), conclusion="failure")]}
        for recent in (False, True):
            result = work.context(api, 1, recent_comments_only=recent, defer_closed_ci=True)
            self.assertEqual([pr["number"] for pr in result["pull_requests"]], [2])
            self.assertEqual(result["pull_requests"][0]["ci"][0]["conclusion"], "failure")
        self.assertEqual(api.writes, 0)

    def test_recent_comments_keeps_the_pr_limit_and_explicit_pr_selection(self):
        api = self.reader()
        api.extra[work.API + "/pulls?state=open&per_page=100"] = [
            {"number": n, "body": f"{work.WEB}/issues/1"} for n in range(2, 23)]
        with self.assertRaisesRegex(ValueError, "20 PR links"):
            work.context(api, 1, recent_comments_only=True)
        api.extra[f"{work.API}/pulls/3"] = dict(number=3, state="closed", head={"sha": HEAD})
        selected = work.context(api, 1, prs=[3], recent_comments_only=True, defer_closed_ci=True)
        self.assertEqual([pr["number"] for pr in selected["pull_requests"]], [3])
        self.assertTrue(selected["pull_requests"][0]["ci_deferred"])
        self.assertEqual(selected["unread_comment_pointers"], 0)
        self.assertEqual(api.writes, 0)

    def test_recent_page_must_belong_to_this_issue_before_expansion(self):
        for invalid in (comment(11, "foreign", 2), {"id": 11}, None):
            api = self.reader(11)
            api.extra[work.issue_path(1) + "/comments?per_page=100&page=1"] = [
                *api.comments[:-1], invalid]
            with self.subTest(row=invalid), self.assertRaises(ValueError):
                work.context(api, 1, comments=[1])
            self.assertEqual(api.writes, 0)

    def test_bad_expansion_never_implies_complete_coverage(self):
        for row in (comment(22, "wrong ID"), comment(21, "foreign", 2), comment(21, "new")):
            api = self.reader(1)
            api.extra[work.API + "/issues/comments/21"] = row
            with self.subTest(row=row), self.assertRaises(ValueError):
                work.context(api, 1, [21])
            self.assertEqual(api.writes, 0)

    def test_triage_rejects_incomplete_or_unrelated_pr_identity(self):
        for number, state in [(99, "closed"), (3, None)]:
            api = self.reader()
            api.extra[work.API + "/pulls/3"] = dict(number=number, state=state, head={"sha": HEAD})
            with self.subTest(number=number, state=state), self.assertRaises(ValueError):
                work.context(api, 1, prs=[3], defer_closed_ci=True)
            self.assertEqual(api.writes, 0)

    def test_only_explicit_triage_defers_closed_pr_checks(self):
        api = self.reader()
        api.item["body"] = work.WEB + "/pull/3"
        api.extra[work.API + "/pulls?state=open&per_page=100"] = [{"number": 4, "body": "Refs #1"}]
        for number, sha, state in [(3, HEAD, "closed"), (4, MAIN, "open")]:
            api.extra[f"{work.API}/pulls/{number}"] = dict(
                number=number, state=state, html_url=f"{work.WEB}/pull/{number}", head={"sha": sha},
                draft=False, merged=state == "closed", merge_commit_sha=MERGE)
            failed = dict(run(number, sha, "pull_request"), conclusion="failure")
            api.extra[f"{work.API}/actions/runs?event=pull_request&head_sha={sha}&per_page=100"] = {
                "total_count": 1, "workflow_runs": [failed]}
        full = work.context(api, 1)
        reads = api.reads
        triage = work.context(api, 1, defer_closed_ci=True)
        self.assertEqual(api.reads - reads, reads - 1)
        closed, current = triage["pull_requests"]
        self.assertTrue(closed["ci_deferred"])
        self.assertNotIn("ci", closed)
        self.assertEqual((closed["head"], closed["merge"]), (HEAD, MERGE))
        self.assertEqual(full["pull_requests"][0]["ci"][0]["conclusion"], "failure")
        self.assertEqual(current, full["pull_requests"][1])
        self.assertEqual(current["ci"][0]["conclusion"], "failure")
        self.assertEqual(triage["unknown"], full["unknown"])
        self.assertEqual(api.writes, 0)


class ClientGitHub(controller.MemoryGitHub):
    """Use the controller's in-memory board with both client label operations."""

    def paginate(self, path, **kwargs):
        return super().paginate(path.split("?")[0], **kwargs)

    def rest(self, path, method="GET", payload=None):
        if method == "POST" and path == work.issue_path(controller.ISSUE) + "/labels":
            self.calls.append((method, path, copy.deepcopy(payload)))
            self.writes += 1
            self.append("labeled", payload["labels"][0])
            return self.issue()["labels"]
        return super().rest(path, method, payload)


class PendingStatus(unittest.TestCase):
    def lost_reply(self):
        def interrupted(_current):
            raise work.status.GitHubError("lost response")

        api = ClientGitHub()
        api.on_status_write = interrupted
        with self.assertRaisesRegex(work.status.GitHubError, "lost response"):
            controller.apply(api, run_url=work.WEB + "/actions/runs/17")
        api.on_status_write = None
        self.assertEqual(api.phase, "Review")
        self.assertEqual(len(api.mutations()), 1)
        return api

    def unconfirmed(self, api, phase):
        argv = ["project_work.py", "request-status", str(controller.ISSUE), phase, "--wait", "0"]
        with (patch.object(work.status, "GitHub", return_value=api),
              patch("sys.argv", argv), patch("sys.stdout", new_callable=io.StringIO) as out):
            self.assertEqual(work.main(), 1)
        return json.loads(out.getvalue())

    def test_retries_preserve_the_original_request_and_unrelated_work(self):
        for phase in ("review", "verification"):
            with self.subTest(phase=phase):
                api = self.lost_reply()
                before = api.writes
                result = self.unconfirmed(api, phase)
                self.assertEqual(api.writes, before)
                self.assertEqual((result["result"], result["event_id"]), ("unconfirmed", 1))
                self.assertEqual(result["receipt"]["state"], "pending")
                self.assertEqual(result["receipt"]["comment_id"], 70)
                self.assertEqual(result["receipt"]["run_url"], work.WEB + "/actions/runs/17")
                self.assertNotIn("comment_body", result["receipt"])
                self.assertIn("original", result["next"])
                self.assertEqual(api.labels, {"status:review"})
                listing = selection.ReadOnlyAPI([selection.issue(1000, "now"),
                                                 selection.issue(controller.ISSUE, "next", labels=api.labels)])
                ranked = work.next_work.candidates(listing)
                self.assertTrue(ranked["complete"])
                self.assertIn(1000, selection.selected(ranked))
                self.assertEqual(listing.writes, 0)
                confirmed = controller.apply(api)
                self.assertEqual((confirmed["result"], confirmed["request_event_id"]), ("confirmed_pending", 1))
                self.assertEqual(len(api.mutations()), 1)
                self.assertEqual(api.writes, before + 1)  # Only the final receipt.
                saved = work.status.read_receipt(api, work.REPO, controller.ISSUE)
                self.assertEqual((saved["event_id"], saved["state"]), (1, "applied"))

    def test_changed_or_unprovable_attempts_never_authorize_fresh_writes(self):
        for case in ("changed", "archive", "competing", "closed", "reopened", "missing"):
            with self.subTest(case=case):
                api = self.lost_reply()
                if case == "changed":
                    api.phase = "Verification"
                if case == "archive":
                    api.archived = True
                if case == "competing":
                    api.append("labeled", "status:ready")
                if case in ("closed", "reopened"):
                    api.append("closed")
                if case == "reopened":
                    api.append("reopened")
                if case == "missing":
                    api.history.clear()
                before = api.writes
                blocked = self.unconfirmed(api, "verification")
                self.assertEqual((blocked["result"], blocked["event_id"]), ("unconfirmed", 1))
                self.assertEqual(blocked["receipt"]["comment_id"], 70)
                self.assertEqual(blocked["receipt"]["run_url"], work.WEB + "/actions/runs/17")
                if case in ("competing", "reopened", "missing", "closed"):
                    self.assertIn("source", blocked["next"])
                if case == "closed":
                    self.assertIn("closed", blocked["next"])
                with self.assertRaises(work.status.StateChanged):
                    controller.apply(api)
                self.assertEqual(api.writes, before)

    def test_ambiguous_or_wrong_project_receipts_are_not_recovery_evidence(self):
        for ambiguous in (True, False):
            api = self.lost_reply()
            if ambiguous:
                api.comments.append(dict(api.comments[0], id=71))
            else:
                api.comments = [controller.comment(dict(controller.receipt(), state="pending", project_number=4))]
            before = api.writes
            with self.assertRaisesRegex((ValueError, RuntimeError), "Multiple|another Project"):
                work.request_status(api, controller.ISSUE, "review", 0)
            self.assertEqual(api.writes, before)

    def test_interrupted_manual_repair_is_identified_without_an_issue_event(self):
        api = ClientGitHub()
        api.on_status_write = lambda _: (_ for _ in ()).throw(work.status.GitHubError("lost"))
        with self.assertRaises(work.status.GitHubError):
            controller.apply(api, {}, repair_status="Review", expected_status="Ready",
                             run_url=work.WEB + "/actions/runs/23")
        before = api.writes
        result = self.unconfirmed(api, "verification")
        self.assertEqual((result["result"], result["event_id"]), ("unconfirmed", None))
        self.assertEqual(result["receipt"]["run_url"], work.WEB + "/actions/runs/23")
        self.assertIn("manual repair", result["next"])
        self.assertEqual(api.writes, before)

    def test_applied_and_legacy_labels_still_allow_an_intended_fresh_event(self):
        for applied in (True, False):
            with self.subTest(applied=applied):
                api = ClientGitHub()
                if applied:
                    controller.apply(api)
                before = api.writes
                result = work.request_status(api, controller.ISSUE, "review", 0)
                self.assertEqual((result["result"], result["event_id"]), ("unconfirmed", 3))
                self.assertEqual(api.writes, before + 2)
                self.assertEqual([e["event"] for e in api.history], ["labeled", "unlabeled", "labeled"])
                controller.apply(api)
                saved = work.status.read_receipt(api, work.REPO, controller.ISSUE)
                self.assertEqual((saved["state"], saved["event_id"]), ("applied", 3))

    def test_change_between_label_removal_and_replacement_stops_the_post(self):
        for pending in (True, False):
            with self.subTest(pending=pending):
                api = ClientGitHub()
                if pending:
                    original = self.lost_reply()
                    api.after_delete = lambda current: current.comments.extend(original.comments)
                    result = work.request_status(api, controller.ISSUE, "review", 0)
                    self.assertEqual(result["result"], "unconfirmed")
                    self.assertEqual(result["receipt"]["event_id"], 1)
                    self.assertIn("repair", result["next"])
                else:
                    api.after_delete = lambda current: current.append("labeled", "status:verification")
                    with self.assertRaises(work.status.StateChanged):
                        work.request_status(api, controller.ISSUE, "review", 0)
                self.assertEqual(api.writes, 1)
                self.assertNotIn("status:review", api.labels)


class ContextAndClaims(unittest.TestCase):
    def test_replayed_checkpoint_and_lost_post_response_reuse_one_comment(self):
        for lost in (False, True):
            api = API()
            if lost:
                api.on_post = lambda _: (_ for _ in ()).throw(OSError("lost POST response"))
                with self.assertRaises(OSError):
                    work.checkpoint(api, 1, "runner-repeat", "Only the parser slice.")
                api.on_post = None
            else:
                work.checkpoint(api, 1, "runner-repeat", "Only the parser slice.")
            writes = api.writes
            observed = work.checkpoint(api, 1, "runner-repeat", "Only the parser slice.")
            self.assertEqual(observed["result"], "unchanged")
            self.assertEqual(len(api.comments), 1)
            self.assertEqual(api.writes, writes)
            with self.assertRaises(ValueError):
                work.checkpoint(api, 1, "runner-repeat", "A changed checkpoint without an edit guard.")
            self.assertEqual(api.writes, writes)

    def test_concurrent_duplicate_checkpoint_is_visible_and_never_overwritten(self):
        api = API()
        api.on_post = lambda target: target.comments.append(dict(copy.deepcopy(target.comments[0]), id=999))
        with self.assertRaises(RuntimeError):
            work.checkpoint(api, 1, "runner-repeat", "Only the parser slice.")
        writes = api.writes
        with self.assertRaises(RuntimeError):
            work.checkpoint(api, 1, "runner-repeat", "Only the parser slice.")
        self.assertEqual(api.writes, writes)
        self.assertEqual(len(api.comments), 2)

    def test_pending_receipt_is_never_accepted_despite_later_cleanup_watermark(self):
        api = API()
        api.on_label = lambda target: target.comments.append(bot_receipt(state="pending"))
        result = work.request_status(api, 1, "review", wait_seconds=0)
        self.assertEqual(result["result"], "unconfirmed")
        self.assertEqual(result["receipt"]["run_url"], work.WEB + "/actions/runs/1")

    def test_missing_receipt_history_blocks_writes_and_confirmation(self):
        api = API()
        api.comments = [bot_receipt(event_id=399, acknowledged_through=399)]
        with self.assertRaises(work.status.StateChanged):
            work.request_status(api, 1, "review", wait_seconds=0)
        self.assertEqual(api.writes, 0)
        api = API()
        api.on_label = lambda target: target.comments.append(bot_receipt(acknowledged_through=401))
        with self.assertRaises(work.status.StateChanged):
            work.request_status(api, 1, "review", wait_seconds=0)
        self.assertEqual(api.writes, 1)

    def test_status_confirmation_identifies_request_and_rechecks_current_intent(self):
        api = API()
        api.on_label = lambda target: target.comments.append(bot_receipt(acknowledged_through=400))
        result = work.request_status(api, 1, "review", wait_seconds=0)
        self.assertEqual(result["result"], "acknowledged")
        self.assertEqual(result["event_id"], 400)
        self.assertEqual(result["receipt"]["comment_id"], 90)
        self.assertEqual(result["receipt"]["acknowledged_through"], 400)
        self.assertNotIn("comment_body", result["receipt"])
        api = API()
        def superseded(target):
            target.comments.append(bot_receipt())
            target.item["state"] = "closed"
        api.on_label = superseded
        with self.assertRaises(RuntimeError):
            work.request_status(api, 1, "review", wait_seconds=0)

    def test_new_checkpoint_has_explicit_scope_and_guarded_updates(self):
        api = API()
        result = work.checkpoint(api, 1, "runner-1", "Only the parser slice.")
        first = result["comment"]
        work.checkpoint(api, 1, "runner-1", "Paused at candidate abc; next: verify.",
                        state="paused", next_check="2026-12-25T12:00:00Z",
                        comment_id=first["id"], expected_comment_sha=first["body_sha256"])
        self.assertEqual(len(api.comments), 1)
        with self.assertRaises(ValueError):
            work.checkpoint(api, 1, "runner-1", "Overwrite a newer checkpoint",
                            comment_id=first["id"], expected_comment_sha=first["body_sha256"])

    def test_paused_claim_needs_next_check_but_does_not_expire_ownership(self):
        api = API()
        with self.assertRaises(ValueError):
            work.checkpoint(api, 1, "runner-1", "Paused", state="paused")
        work.checkpoint(api, 1, "runner-1", "Paused; local patch is retained.",
                        state="paused", next_check="2020-01-01T00:00:00Z")
        self.assertEqual(work.record(api.comments[0], work.CHECKPOINT)["state"], "paused")
        self.assertEqual(api.item["state"], "open")

    def test_recent_comment_window_preserves_uncertainty_and_handles_page_boundary(self):
        api = API()
        observed = dict(api.item, comments=105)
        api.extra[work.issue_path(1) + "/comments?per_page=100&page=1"] = [
            comment(i, "older record") for i in range(1, 101)]
        api.extra[work.issue_path(1) + "/comments?per_page=100&page=2"] = [
            comment(i, "newer record") for i in range(101, 106)]
        rows, omitted = work.recent_comments(api, observed)
        self.assertEqual([r["id"] for r in rows], list(range(96, 106)))
        self.assertEqual(omitted, 95)
        api.extra[work.issue_path(1) + "/comments?per_page=100&page=2"] = []
        with self.assertRaises(ValueError):
            work.recent_comments(api, observed)

    def test_snapshot_does_not_claim_freshness_after_known_phase_change(self):
        snapshot = dict(issues={"1": {"status": "Review"}}, source_sha=HEAD,
                        read_started_at="2026-12-24T10:00:00Z")
        events = [dict(event="labeled", created_at="2026-12-24T11:00:00Z",
                       label={"name": "status:verification"})]
        result = work.observed_phase(snapshot, issue(), events)
        self.assertTrue(result["predates_known_change"])
        self.assertIn("direct board changes", result["limits"])

    def test_failed_optional_relation_is_unknown_not_empty(self):
        output = {}
        work.optional_read(output, "parent", lambda: (_ for _ in ()).throw(OSError("403")))
        self.assertNotIn("parent", output)
        self.assertEqual(output["unknown"][0]["field"], "parent")

    def test_audit_reports_and_never_mutates(self):
        api = API()
        snapshot = dict(schema=1, project="https://github.com/users/boburning/projects/3",
                        read_started_at="2026-12-24T09:00:00Z",
                        issues={"1": {"status": "Done"}})
        api.extra[work.API + "/contents/project.json?ref=project-snapshot"] = {
            "encoding": "base64", "sha": HEAD,
            "content": base64.b64encode(json.dumps(snapshot).encode()).decode()}
        original = api.rest
        def reads(path, *args, **kwargs):
            if path.startswith("search/issues?"):
                rows = [] if "is%3Aclosed" in path else [dict(number=1, repository_url="https://api.github.com/" + work.API)]
                return dict(total_count=len(rows), incomplete_results=False, items=rows)
            return original(path, *args, **kwargs)
        api.rest = reads
        result = work.audit(api)
        self.assertEqual(result["checked_issues"], 1)
        self.assertEqual(result["findings"][0]["kind"], "closure_projection")
        self.assertEqual(api.writes, 0)
        self.assertEqual(api.item["state"], "open")

    def test_search_discovery_exposes_incomplete_truncated_and_foreign_results(self):
        for incomplete, total in ((True, 1), (False, 2)):
            api = API()
            api.rest = lambda *args, **kwargs: dict(total_count=total, incomplete_results=incomplete,
                    items=[dict(number=1, repository_url="https://api.github.com/" + work.API)])
            result = work.search_candidates(api, "is:open", 1, "2026-12-24T12:00:00Z")
            self.assertFalse(result["complete"])
            self.assertEqual(result["numbers"], [1])
        api.rest = lambda *args, **kwargs: dict(total_count=1, incomplete_results=False,
                items=[dict(number=1, repository_url="https://api.github.com/repos/elsewhere/repo")])
        with self.assertRaises(ValueError):
            work.search_candidates(api, "is:open", 1, "2026-12-24T12:00:00Z")

    def test_audit_time_budget_reports_unread_issues(self):
        api = API()
        api.extra[work.API + "/contents/project.json?ref=project-snapshot"] = OSError("offline")
        found = dict(numbers=[1], complete=True, total_count=1, limits=[])
        with patch.object(work, "search_candidates", return_value=found):
            result = work.audit(api, budget_seconds=0)
        self.assertEqual(result["checked_issues"], 0)
        self.assertEqual(result["coverage"], "partial")
        self.assertIn("time budget", json.dumps(result["unknown"]))
        self.assertEqual(api.writes, 0)

    def test_later_search_failure_preserves_the_observed_sample(self):
        api = API()
        def pages(path):
            if "page=2" in path:
                raise OSError("rate limit")
            return dict(total_count=101, incomplete_results=False,
                        items=[dict(number=n, repository_url="https://api.github.com/" + work.API)
                               for n in range(1, 101)])
        api.rest = pages
        result = work.search_candidates(api, "is:open", 101, "2026-12-24T12:00:00Z")
        self.assertEqual(len(result["numbers"]), 100)
        self.assertFalse(result["complete"])
        self.assertIn("rate limit", " ".join(result["limits"]))

    def test_malformed_metadata_is_not_accepted_as_an_empty_record(self):
        for body in (work.DISPOSITION + "\n", work.DISPOSITION + "\n{}\n\nEvidence"):
            with self.subTest(body=body), self.assertRaises(ValueError):
                work.record(comment(1, body), work.DISPOSITION)


if __name__ == "__main__":
    unittest.main()
