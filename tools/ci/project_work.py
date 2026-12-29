# SPDX-License-Identifier: GPL-3.0-or-later
"""Read one task, confirm requests, or finish an explicitly accepted outcome.

GitHub remains the authority. JSON output is an observation, not a task ledger.
No command merges PRs, approves reviews, takes over claims, or closes parents.
"""

import argparse
import base64
from datetime import datetime, timedelta, timezone
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import time
from urllib.parse import quote

if __name__ == "__main__":
    sys.path.insert(0, str(Path(__file__).resolve().parent))

import project_status as status
import wait_for_ci as ci
import project_next as next_work

REPO = "boburning/pinch64"
API = f"repos/{REPO}"
WEB = f"https://github.com/{REPO}"
CHECKPOINT = "<!-- pinch64:work-checkpoint:v1 -->"
DISPOSITION = "<!-- pinch64:work-disposition:v1 -->"
PHASES = {"ready": "Ready", "in-progress": "In progress",
          "review": "Review", "verification": "Verification"}
KEY = re.compile(r"[A-Za-z0-9][A-Za-z0-9_.:-]{0,119}")

# This is an ephemeral input to finish, not a separately maintained plan.
EXAMPLE = {
    "schema": 1, "issue": 123, "operation": "session-123-finish",
    "session": "distinct-session", "body_sha256": "from context",
    "reopened_event_id": None, "kind": "implementation", "outcome": "completed",
    "acceptance_confirmed": True,
    "summary": "Describe the observed outcome and any limits.",
    "criteria": [{"criterion": "The behavior required by the issue",
                  "result": "satisfied", "evidence": [f"{WEB}/pull/456"],
                  "explanation": "What was actually observed."}],
    "pull_requests": [{"number": 456, "head": "full reviewed head SHA",
                       "merge": "confirmed squash SHA", "pr_ci_run": 123456,
                       "review_url": f"{WEB}/pull/456#issuecomment-123",
                       "review_confirmed": True}],
    "main_sha": "qualifying main SHA reported by wait_for_ci.py --main",
}


def now():
    return datetime.now(timezone.utc).isoformat()


def timestamp(value):
    if not isinstance(value, str):
        raise ValueError("Missing timestamp")
    result = datetime.fromisoformat(value.replace("Z", "+00:00"))
    if result.tzinfo is None:
        raise ValueError("Timestamp must include its UTC offset")
    return result


def digest(value):
    text = value if isinstance(value, str) else json.dumps(value, sort_keys=True)
    return hashlib.sha256(text.encode("utf-8")).hexdigest()


def issue_path(number):
    if type(number) is not int or number <= 0:
        raise ValueError("Expected a positive issue number")
    return f"{API}/issues/{number}"


def read_issue(api, number):
    item = api.rest(issue_path(number))
    if item.get("number") != number or item.get("state") not in ("open", "closed"):
        raise ValueError("Incomplete issue observation")
    if "pull_request" in item:
        raise ValueError("Use the existing PR workflow for PR-only work")
    return item


def label_names(issue):
    return [x["name"] if isinstance(x, dict) else x for x in issue["labels"]]


def history(api, number):
    return api.paginate(f"{issue_path(number)}/events?per_page=100")


def check_project(receipt):
    if receipt and (receipt["project_owner"], receipt["project_number"]) != ("boburning", 3):
        raise RuntimeError("Acknowledgement belongs to another Project")


def checked_source(api, issue, receipt=None):
    number = issue["number"]
    source = status.validate_source(number, issue, history(api, number))
    if receipt:
        check_project(receipt)
        status.validate_receipt_history(source, receipt)
    return source


def checked_history(api, issue, receipt=None):
    return checked_source(api, issue, receipt)["history"]


def reopened_event(events):
    relevant = [e for e in events if e.get("event") == "reopened"]
    return relevant[-1]["id"] if relevant else None


def record_body(marker, record, text):
    text = text.rstrip() + "\n"
    record = dict(record, text_sha256=digest(text))
    return marker + "\n" + json.dumps(record, sort_keys=True) + "\n\n" + text


def record(comment, marker):
    body = comment.get("body") or ""
    if not body.startswith(marker + "\n"):
        return None
    try:
        data = json.loads(body.splitlines()[1])
    except (IndexError, json.JSONDecodeError) as error:
        raise ValueError("Malformed work record; inspect the original comment") from error
    if not isinstance(data, dict) or data.get("schema") != 1:
        raise ValueError("Unrecognized work record; inspect the original comment")
    if data.get("text_sha256") != digest(body.partition("\n\n")[2]):
        raise ValueError("Work record text was edited; reassess the original evidence")
    return data


def comment_view(comment):
    return {k: comment.get(k) for k in ("id", "html_url", "body", "updated_at")} | {
        "body_sha256": digest(comment.get("body") or ""),
        "author": (comment.get("user") or {}).get("login"),
    }


def checked_comment_id(comment, number):
    if (not isinstance(comment, dict) or not ci.positive_id(comment.get("id"))
            or comment.get("issue_url") != f"https://api.github.com/{issue_path(number)}"):
        raise ValueError("Incomplete comment or comment belongs to another issue")
    return comment["id"]


def recent_comments(api, issue, limit=10):
    """Read the final page(s), explicitly retaining the omitted-history count."""
    count = issue["comments"]
    if type(count) is not int or count < 0 or not 1 <= limit <= 100:
        raise ValueError("Invalid comment count or limit")
    if not count:
        return [], 0
    first = max(1, (max(0, count - limit) // 100) + 1)
    last = (count - 1) // 100 + 1
    rows = []
    for page in range(first, last + 1):
        result = api.rest(f"{issue_path(issue['number'])}/comments?per_page=100&page={page}")
        expected = min(100, count - (page - 1) * 100)
        if not isinstance(result, list) or len(result) != expected:
            raise ValueError("Comments changed or a page is incomplete; refresh task context")
        rows.extend(result)
    identifiers = {checked_comment_id(c, issue["number"]) for c in rows}
    if len(rows) < min(count, limit) or len(identifiers) != len(rows):
        raise ValueError("Comments changed during pagination; refresh task context")
    return rows[-limit:], max(0, count - limit)


def project_snapshot(api):
    data = api.rest(f"{API}/contents/project.json?ref=project-snapshot")
    if data.get("encoding") != "base64":
        raise ValueError("Unrecognized Project snapshot encoding")
    snapshot = json.loads(base64.b64decode(data["content"], validate=False))
    if (snapshot.get("schema") != 1 or not isinstance(snapshot.get("issues"), dict)
            or snapshot.get("project") != "https://github.com/users/boburning/projects/3"):
        raise ValueError("Unrecognized Project snapshot")
    timestamp(snapshot["read_started_at"])
    return snapshot | {"source_sha": data["sha"]}


def observed_phase(snapshot, issue, events=None):
    card = snapshot["issues"].get(str(issue["number"]))
    relevant = [e["created_at"] for e in events or []
                if e.get("event") in ("closed", "reopened")
                or (e.get("event") in ("labeled", "unlabeled")
                    and (e.get("label") or {}).get("name", "").startswith("status:"))]
    known_after = max(map(timestamp, relevant), default=None)
    stale = known_after is not None and timestamp(snapshot["read_started_at"]) < known_after
    return {
        "status": card.get("status") if card else None,
        "read_started_at": snapshot["read_started_at"], "source_sha": snapshot["source_sha"],
        "predates_known_change": stale, "missing": card is None,
        "limits": "Snapshot observation only; direct board changes may be newer.",
    }


def optional_read(output, name, function):
    try:
        output[name] = function()
    except (RuntimeError, ValueError, KeyError, TypeError, OSError) as error:
        output.setdefault("unknown", []).append({"field": name, "reason": str(error)})


def related(issue):
    return {k: issue.get(k) for k in ("number", "html_url", "title", "state", "state_reason")}


def context(api, number, comments=(), prs=(), *, defer_closed_ci=False, recent_comments_only=False):
    if comments and recent_comments_only:
        raise ValueError("Choose either --recent-comments or --comment ID")
    issue = read_issue(api, number)
    # This limit needs only the issue body. No history has been checked on refusal.
    pointers = set(comments) if comments else set(map(int, re.findall(
        rf"https://github\.com/{re.escape(REPO)}/issues/{number}#issuecomment-(\d+)",
        issue.get("body") or "")))
    pointed = set() if recent_comments_only else pointers
    if len(pointed) > 20:
        raise ValueError(f"{len(pointed)} distinct comment pointers (limit 20) for {WEB}/issues/{number}. "
                         "Use --recent-comments for triage or repeat --comment ID for selected evidence. "
                         "History and ownership unchecked.")
    if not all(ci.positive_id(i) for i in pointed):
        raise ValueError("Expected positive comment IDs")
    output = {
        "issue": {k: issue.get(k) for k in
                  ("number", "html_url", "title", "body", "state", "state_reason", "updated_at")},
        "body_sha256": digest(issue.get("body") or ""),
        "guides": [f"{WEB}/blob/main/docs/DEVELOPMENT.md#claim-and-hand-off-a-slice",
                   f"{WEB}/blob/main/docs/DEVELOPMENT.md#finish-the-claimed-outcome"],
        "unknown": [], "observed_at": now(),
    }
    optional_read(output, "parent", lambda: related(api.rest(f"{issue_path(number)}/parent")))
    for relation in ("sub_issues", "dependencies/blocked_by", "dependencies/blocking"):
        optional_read(output, relation, lambda relation=relation: [
            related(x) for x in api.paginate(f"{issue_path(number)}/{relation}?per_page=100")])
    optional_read(output, "history", lambda: checked_history(api, issue))
    events = output.pop("history", None)
    if events is not None:
        output["reopened_event_id"] = reopened_event(events)
        optional_read(output, "project", lambda: observed_phase(project_snapshot(api), issue, events))
    else:
        output["unknown"].append({"field": "project", "reason": "Cannot assess snapshot freshness without history."})
    recent, omitted = recent_comments(api, issue)
    by_id = {c["id"]: c for c in recent}
    for identifier in sorted(pointed):
        if identifier not in by_id:
            comment = api.rest(f"{API}/issues/comments/{identifier}")
            if checked_comment_id(comment, number) != identifier:
                raise ValueError("Comment pointer does not match the requested comment")
            by_id[identifier] = comment
    remaining = issue["comments"] - len(by_id)
    if remaining < 0:
        raise ValueError("Comments changed during expansion. Refresh task context.")
    output["comments"] = [comment_view(c) for c in by_id.values()]
    if recent_comments_only:
        output["comment_discovery"] = ("Recent comments only. Inspect omitted claims and decisions "
                                       "with --comment ID before relying on them.")
        output["unread_comment_pointers"] = len(pointers - by_id.keys())
        if output["unread_comment_pointers"]:
            output["unknown"].append({"field": "comment_pointers",
                                      "reason": "Unexpanded body links may contain relevant evidence or PRs."})
    elif comments:
        output["comment_discovery"] = "Recent comments and explicit selections only."
    output["older_comments_before_expansion"] = omitted
    output["older_comments_omitted"] = remaining
    if omitted:
        output["unknown"].append({"field": "historical_ownership",
                                  "reason": "Read current pointers; older unlinked claims may exist."})
    candidates = set(prs)
    if not prs:
        texts = [issue.get("body") or ""] + [c.get("body") or "" for c in by_id.values()]
        for text in texts:
            candidates.update(map(int, re.findall(
                rf"https://github\.com/{re.escape(REPO)}/pull/(\d+)\b", text)))
        open_prs = api.paginate(f"{API}/pulls?state=open&per_page=100")
        reference = re.compile(rf"(?<![\w/])(?:#{number}(?!\d)|{re.escape(WEB)}/issues/{number}\b)")
        for pr in open_prs:
            if reference.search(pr.get("body") or ""):
                candidates.add(pr["number"])
    if len(candidates) > 20:
        raise ValueError("More than 20 PR links; inspect the selected task's current scope")
    output["pull_requests"] = []
    for pr_number in sorted(candidates):
        pr = api.rest(f"{API}/pulls/{pr_number}")
        if (not isinstance(pr, dict) or not ci.positive_id(pr.get("number"))
                or pr["number"] != pr_number or pr.get("state") not in ("open", "closed")):
            raise ValueError("Incomplete or mismatched task PR observation")
        result = {k: pr.get(k) for k in ("number", "html_url", "state", "draft", "merged")}
        result["head"] = pr["head"]["sha"]
        result["merge"] = pr.get("merge_commit_sha") if pr.get("merged") else None
        if defer_closed_ci and pr["state"] == "closed":
            result["ci_deferred"] = True
        else:
            runs = api.rest(f"{API}/actions/runs?event=pull_request"
                            f"&head_sha={pr['head']['sha']}&per_page=100")
            result["ci"] = [{k: r.get(k) for k in ("html_url", "path", "status", "conclusion")}
                            for r in ci.records(runs, "workflow_runs", "task PR CI")
                            if r["head_sha"] == pr["head"]["sha"]]
        output["pull_requests"].append(result)
    output["pr_discovery"] = ("Explicitly selected PRs only." if prs else
                              "Open PR references plus selected comment/body links; not all history.")
    return output


def checkpoint_records(api, number, session):
    matches = []
    for comment in api.paginate(f"{issue_path(number)}/comments?per_page=100"):
        value = record(comment, CHECKPOINT)
        if value and value.get("session") == session:
            if value.get("issue") != number:
                raise ValueError("Checkpoint identity differs from its containing issue")
            matches.append(comment)
    if len(matches) > 1:
        raise RuntimeError("Multiple checkpoints identify this session; inspect before retrying")
    return matches


def checkpoint(api, number, session, body, state="active", next_check=None,
               comment_id=None, expected_comment_sha=None):
    issue = read_issue(api, number)
    if not KEY.fullmatch(session) or state not in ("active", "paused", "released") or not body.strip():
        raise ValueError("Supply a distinct session, valid claim state, and meaningful checkpoint")
    if state == "paused" and next_check is None:
        raise ValueError("A paused claim needs an explicit next check")
    if next_check:
        timestamp(next_check)
    if issue["state"] == "closed" and state != "released":
        raise ValueError("Cannot reserve work on a closed issue")
    data = {"schema": 1, "issue": number, "session": session, "state": state,
            "next_check": next_check}
    rendered = record_body(CHECKPOINT, data, body)
    existing = checkpoint_records(api, number, session)
    if comment_id:
        if len(existing) != 1 or existing[0]["id"] != comment_id:
            raise ValueError("Checkpoint identity changed; reread before editing")
        previous = api.rest(f"{API}/issues/comments/{comment_id}")
        old = record(previous, CHECKPOINT)
        if (previous.get("issue_url") != f"https://api.github.com/{issue_path(number)}"
                or not old or old.get("session") != session or old.get("issue") != number
                or digest(previous["body"]) != expected_comment_sha):
            raise ValueError("Checkpoint changed or belongs to another claim; reread before editing")
        if previous["body"] == rendered:
            return {"result": "unchanged", "comment": comment_view(previous)}
        updated = api.rest(f"{API}/issues/comments/{comment_id}", "PATCH", {"body": rendered})
    elif existing:
        if existing[0]["body"] != rendered:
            raise ValueError("This session already has a checkpoint; use its ID and expected body for an edit")
        return {"result": "unchanged", "comment": comment_view(existing[0])}
    else:
        updated = api.rest(f"{issue_path(number)}/comments", "POST", {"body": rendered})
    observed = api.rest(f"{API}/issues/comments/{updated['id']}")
    matching = checkpoint_records(api, number, session)
    if (observed["body"] != rendered or len(matching) != 1
            or matching[0]["id"] != updated["id"] or matching[0]["body"] != rendered):
        raise RuntimeError("Checkpoint write is unconfirmed; inspect concurrent edits")
    return {"result": "recorded", "comment": comment_view(observed),
            "ownership": "Cooperative claim; inspect overlapping scope before implementing."}


def receipt_view(receipt):
    return {key: value for key, value in receipt.items() if key != "comment_body"}


def pending_request(api, issue, receipt):
    """Only the controller can confirm the recorded write against the live card."""
    check_project(receipt)
    try:
        status.receipt_source(checked_source(api, issue, receipt), receipt)
    except (status.StateChanged, status.GitHubError, ValueError, OSError, subprocess.SubprocessError):
        # A unique receipt still identifies the attempt even if its source
        # is no longer verifiable. Never present that evidence as current.
        action = "The source changed or is incomplete. Inspect the issue and card before any repair."
    else:
        action = "Inspect the original run, issue and card. A mismatch needs guarded recovery."
    if issue["state"] == "closed":
        action = "The issue is closed. " + action
    if receipt["event"] == "repair":
        action += " Do not replay the manual repair."
    return {"result": "unconfirmed", "event_id": receipt["event_id"],
            "receipt": receipt_view(receipt), "next": action + " Do not re-label the issue."}


def request_status(api, number, phase, wait_seconds=90, sleep=time.sleep):
    issue = read_issue(api, number)
    receipt = status.read_receipt(api, REPO, number)
    if receipt and receipt["state"] == "pending":
        return pending_request(api, issue, receipt)
    if issue["state"] != "open" or phase not in PHASES:
        raise ValueError("Status requests require an open issue and a supported phase")
    label = "status:" + phase
    source = checked_source(api, issue, receipt)
    before = source["history"]
    if label in source["labels"]:
        api.rest(f"{issue_path(number)}/labels/{quote(label, safe='')}", "DELETE")
        # Re-adding a retained label takes two writes. Stop if a controller
        # recorded a pending attempt or the removal was not our only change.
        current = read_issue(api, number)
        observed = status.read_receipt(api, REPO, number)
        if observed and observed["state"] == "pending":
            return pending_request(api, current, observed)
        after = checked_source(api, current, observed)
        if (observed != receipt
                or status.source_signature(after, len(before)) != status.source_signature(source)
                or len(after["history"]) != len(before) + 1
                or after["labels"] != source["labels"] - {label}):
            raise status.StateChanged("Status request changed during label removal. Inspect before retrying.")
    api.rest(f"{issue_path(number)}/labels", "POST", {"labels": [label]})
    current = read_issue(api, number)
    events = checked_history(api, current)
    active = status.status_request(events, label_names(current))
    if (not active or active["label"]["name"] != label
            or active["id"] in {e["id"] for e in before}):
        raise RuntimeError("No unique fresh request observed; inspect overlapping requests")
    request_id = active["id"]
    previous_receipt = None if not receipt else (
        receipt.get("event_id"), receipt.get("acknowledged_through"), receipt.get("state"))
    end = time.monotonic() + wait_seconds
    while True:
        if receipt:
            observed = api.rest(f"{API}/issues/comments/{receipt['comment_id']}")
            receipt = status.parse_receipt(observed, REPO, number)
            if receipt is None:
                raise RuntimeError("Acknowledgement disappeared or changed ownership")
        else:
            receipt = status.read_receipt(api, REPO, number)
        check_project(receipt)
        if receipt and receipt.get("state") == "applied" and receipt.get("event_id") == request_id:
            if receipt.get("label") != label or receipt.get("observed_status") != PHASES[phase]:
                raise RuntimeError("Request acknowledgement contradicts the requested phase")
            latest = read_issue(api, number)
            latest_request = status.status_request(checked_history(api, latest, receipt), label_names(latest))
            if latest["state"] != "open" or not latest_request or latest_request["id"] != request_id:
                raise RuntimeError("Request was superseded after acknowledgement")
            return {"result": "acknowledged", "event_id": request_id,
                    "receipt": receipt_view(receipt),
                    "limits": "Confirmed at receipt time; later board changes remain possible."}
        identity = None if not receipt else (
            receipt.get("event_id"), receipt.get("acknowledged_through"), receipt.get("state"))
        if receipt and receipt.get("event_id") != request_id and identity != previous_receipt:
            current = read_issue(api, number)
            newest = status.status_request(checked_history(api, current), label_names(current))
            if current["state"] != "open" or not newest or newest["id"] != request_id:
                raise RuntimeError("A newer operation superseded this request")
        previous_receipt = identity
        if time.monotonic() >= end:
            if receipt and receipt["state"] == "pending" and receipt.get("event_id") == request_id:
                return {"result": "unconfirmed", "event_id": request_id, "receipt": receipt_view(receipt),
                        "next": "Inspect the original run, issue and card. Do not re-label the issue."}
            return {"result": "unconfirmed", "event_id": request_id,
                    "next": f"Inspect {WEB}/actions/workflows/project-status.yml; do not blindly retry."}
        sleep(min(10, max(0, end - time.monotonic())))


class CIReads:
    """Adapt the shared transport to the existing CI verifier; no new CI policy."""

    def __init__(self, api):
        self.api = api
        self.etag = None
        self.observed = {}

    def get(self, path, conditional=False):
        result = self.api.rest(f"{API}/{path}")
        self.observed[path] = result
        return result


def merged_pr_identity(pr):
    return (pr["number"], pr.get("merged"), pr["base"]["ref"], pr["base"]["repo"]["full_name"],
            pr["head"]["sha"], pr["head"]["ref"], pr["head"]["repo"]["full_name"],
            pr["merge_commit_sha"], pr["created_at"], pr["merged_at"])


def historical_pr_identity(api, checks, pr, number, run):
    """Corroborate a merged PR whose native run association has disappeared."""
    identity = merged_pr_identity(pr)
    if (pr["number"] != number or run.get("pull_requests") != [] or run["repository"]["full_name"] != REPO
            or run["head_repository"]["full_name"] != pr["head"]["repo"]["full_name"]
            or run["head_branch"] != pr["head"]["ref"]
            or not timestamp(pr["created_at"]) <= timestamp(run["created_at"]) <= timestamp(pr["merged_at"])):
        raise ValueError("Historical CI repository, branch, time or missing association is unconfirmed")
    # Base-change events are supported by issue EVENTS, not the timeline API.
    events = history(api, number)
    seen = set()
    merged = []
    for event in events:
        if (not ci.positive_id(event.get("id")) or event["id"] in seen
                or not isinstance(event.get("event"), str) or not event["event"]
                or event.get("url") != f"https://api.github.com/{API}/issues/events/{event['id']}"
                or timestamp(event["created_at"]) < timestamp(pr["created_at"])):
            raise ValueError("Incomplete or conflicting historical PR events")
        seen.add(event["id"])
        if event["event"] in ("base_ref_changed", "automatic_base_change_succeeded"):
            raise ValueError("Historical CI for a retargeted PR needs explicit assessment")
        if event["event"] == "merged":
            merged.append(event)
    if (len(merged) != 1 or merged[0].get("commit_id") != pr["merge_commit_sha"]
            or timestamp(merged[0]["created_at"]) != timestamp(pr["merged_at"])):
        raise ValueError("Historical PR merge event is missing or conflicting")
    rows = ci.records(checks.get(f"actions/runs/{run['id']}/jobs?filter=latest"),
                      "jobs", "historical PR jobs")
    jobs = [job for job in rows if job["name"] == "Select native checks"]
    if len(jobs) != 1:
        raise ValueError("Historical checkout job is missing or ambiguous")
    job = jobs[0]
    if (not ci.positive_id(job.get("id")) or job.get("run_id") != run["id"]
            or job.get("run_attempt") != run["run_attempt"] or job.get("head_sha") != run["head_sha"]
            or job.get("status") != "completed" or job.get("conclusion") != "success"):
        raise ValueError("Historical checkout job does not match the successful run attempt")
    steps = [step for step in job["steps"] if step["name"] == "Check out the tested source"]
    if (len(steps) != 1 or steps[0].get("status") != "completed"
            or steps[0].get("conclusion") != "success" or not ci.positive_id(steps[0].get("number"))):
        raise ValueError("Historical checkout step is missing or unsuccessful")
    log = api.job_log(job["id"])
    lines = "\n".join(re.sub(r"^\d{4}-\d\d-\d\dT\S+\s", "", line) for line in log.splitlines())
    fetched = re.findall(r"(?m)^\[command\][^\n]*\bgit\b[^\n]*\bfetch\b[^\n]* "
                         r"\+([0-9a-f]{40}):refs/remotes/pull/(\d+)/merge$", lines)
    checked = re.findall(r"(?m)^\[command\][^\n]*\bgit checkout --progress --force "
                         r"refs/remotes/pull/(\d+)/merge$", lines)
    tested = re.findall(r"(?m)^\[command\][^\n]*\bgit log -1 --format=%H\n([0-9a-f]{40})$", lines)
    if (len(fetched) != 1 or checked != [str(number)] or len(tested) != 1
            or fetched[0] != (tested[0], str(number))):
        raise ValueError("Historical checkout log has missing or conflicting PR identity")
    commit = api.rest(f"{API}/git/commits/{tested[0]}")
    parents = commit.get("parents")
    if (commit.get("sha") != tested[0] or not isinstance(parents, list) or len(parents) != 2
            or not ci.SHA.fullmatch(parents[0].get("sha", "")) or parents[1].get("sha") != run["head_sha"]):
        raise ValueError("Historical tested merge does not contain the reviewed PR head")
    required = ci.required(checks, run)
    if timestamp(required["completed_at"]) > timestamp(pr["merged_at"]):
        raise ValueError("Historical Required result did not finish before merge")
    if merged_pr_identity(api.rest(f"{API}/pulls/{number}")) != identity:
        raise ValueError("Merged PR identity changed during historical verification")
    return {"route": "historical checkout and issue events", "checkout_job": job["id"],
            "checkout_step": steps[0]["number"], "tested_merge": tested[0],
            "tested_base": parents[0]["sha"], "issue_events_read": len(events),
            "limits": "Retargeted PRs and unavailable, expired or unfamiliar logs stay unconfirmed."}


def completed_pr_run(api, checks, pr, number, sha, expected_run):
    """Reuse the live CI verifier, with conservative post-merge corroboration."""
    native = ci.pr_run(checks, number, sha, 0)
    path = f"actions/runs?event=pull_request&head_sha={sha}&per_page=100"
    runs = ci.records(checks.observed[path], "workflow_runs", "completed PR workflow list")
    selected = [run for run in runs if run["id"] == expected_run]
    if len(selected) != 1:
        raise ValueError("Supplied PR CI run is missing or ambiguous")
    run = selected[0]
    if (run["path"] != ci.CI or run["event"] != "pull_request" or run["head_sha"] != sha
            or not ci.positive_id(run.get("run_attempt"))):
        raise ValueError("Supplied PR CI workflow, event, head or attempt differs")
    relevant = []
    for row in runs:
        if row["head_sha"] != sha or row["event"] != "pull_request":
            continue
        if not isinstance(row.get("pull_requests"), list):
            raise ValueError("PR workflow association is incomplete")
        associated = any(p["number"] == number and p["head"]["sha"] == sha
                         and p["base"]["ref"] == "main" for p in row["pull_requests"])
        missing = False
        if row["pull_requests"] == []:
            branches = (row.get("head_branch"), pr["head"].get("ref"))
            repositories = (row.get("head_repository"), row.get("repository"), pr["head"].get("repo"))
            if (any(not isinstance(branch, str) or not branch or re.search(r"\s", branch)
                    for branch in branches)
                    or any(not isinstance(repo, dict) or not isinstance(repo.get("full_name"), str)
                           or not re.fullmatch(r"[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+", repo["full_name"])
                           for repo in repositories)):
                raise ValueError("Unassociated PR workflow identity is incomplete; relevance is unknown")
            missing = (branches[0] == branches[1]
                       and repositories[0]["full_name"] == repositories[2]["full_name"]
                       and repositories[1]["full_name"] == REPO)
        if associated or missing:
            relevant.append(row)
            if not ci.successful(row):
                raise ValueError("A relevant PR workflow is incomplete")
    matching = [row for row in relevant if row["path"] == ci.CI]
    if len(matching) != 1 or matching[0]["id"] != expected_run:
        raise ValueError("PR CI is ambiguous or belongs to another PR, base or repository")
    if native is not None:
        if native["id"] != expected_run:
            raise ValueError("Supplied PR CI is not the qualifying native run")
        proof = {"route": "native PR association"}
    else:
        proof = historical_pr_identity(api, checks, pr, number, run)
    if native is not None:
        ci.required(checks, run)
    return run, proof


def public_link(value):
    if not isinstance(value, str) or not value.startswith("https://") or any(
            x in value for x in ("\n", "\r", " ")):
        raise ValueError("Evidence must be public HTTPS links, not private paths or inputs")
    return value


def validate_packet(packet, number):
    if (packet.get("schema") != 1 or packet.get("issue") != number
            or not KEY.fullmatch(packet.get("operation", ""))
            or not KEY.fullmatch(packet.get("session", ""))
            or not re.fullmatch(r"[0-9a-f]{64}", packet.get("body_sha256", ""))
            or "reopened_event_id" not in packet
            or packet.get("outcome") not in ("completed", "not_planned", "duplicate")
            or packet.get("kind") not in ("implementation", "investigation", "planning")
            or not isinstance(packet.get("summary"), str) or not packet["summary"].strip()):
        raise ValueError("Incomplete disposition; see finish --example")
    if packet["outcome"] == "completed" and packet.get("acceptance_confirmed") is not True:
        raise ValueError("Explicitly assess all applicable current acceptance before completion")
    criteria = packet.get("criteria")
    if not isinstance(criteria, list) or not criteria:
        raise ValueError("A disposition must name its applicable criteria")
    for criterion in criteria:
        if (not isinstance(criterion, dict) or not criterion.get("criterion")
                or not criterion.get("explanation")
                or criterion.get("result") not in ("satisfied", "not_applicable", "unmet")):
            raise ValueError("Each criterion needs an explicit result and explanation")
        if packet["outcome"] == "completed" and criterion["result"] == "unmet":
            raise ValueError("Unmet acceptance cannot close as completed")
        evidence = criterion.get("evidence")
        if not isinstance(evidence, list) or not evidence:
            raise ValueError("Each criterion needs evidence or its disposition link")
        for link in evidence:
            public_link(link)
    if packet["outcome"] == "duplicate":
        target = packet.get("duplicate_of")
        if type(target) is not int or target <= 0 or target == number:
            raise ValueError("Duplicate closure needs another accessible issue number")


def verify_delivery(api, packet):
    if packet["kind"] != "implementation" or packet["outcome"] != "completed":
        return {"kind": packet["kind"], "ci": "not inferred; assess applicable disposition"}
    prs = packet.get("pull_requests")
    if not isinstance(prs, list) or not prs:
        raise ValueError("Completed implementation needs the applicable PR evidence")
    checks = CIReads(api)
    merges = []
    evidence = []
    for supplied in prs:
        number = supplied["number"]
        if type(number) is not int or number <= 0:
            raise ValueError("Invalid PR number")
        pr = api.rest(f"{API}/pulls/{number}")
        if (not pr.get("merged") or pr["base"]["ref"] != "main"
                or pr["base"]["repo"]["full_name"] != REPO
                or pr["head"]["sha"] != supplied["head"]
                or pr["merge_commit_sha"] != supplied["merge"]
                or not ci.SHA.fullmatch(supplied["merge"])
                or supplied.get("review_confirmed") is not True):
            raise ValueError("PR identity, merge, or explicit review confirmation is missing")
        review_url = public_link(supplied["review_url"])
        if not re.fullmatch(re.escape(f"{WEB}/pull/{number}") +
                            r"#(?:issuecomment-|pullrequestreview-)\d+", review_url):
            raise ValueError("Link the applicable independent review record on this PR")
        review_id = int(review_url.rsplit("-", 1)[1])
        if "#issuecomment-" in review_url:
            review = api.rest(f"{API}/issues/comments/{review_id}")
            if review.get("issue_url") != f"https://api.github.com/{API}/issues/{number}":
                raise ValueError("Review comment belongs to another PR")
        else:
            review = api.rest(f"{API}/pulls/{number}/reviews/{review_id}")
            if review.get("commit_id") != supplied["head"]:
                raise ValueError("Review submission does not cover the declared head")
        if not review.get("body"):
            raise ValueError("Review record has no substantive assessment")
        run_id = supplied["pr_ci_run"]
        if not ci.positive_id(run_id):
            raise ValueError("Invalid PR CI run")
        run, identity = completed_pr_run(api, checks, pr, number, supplied["head"], run_id)
        merges.append(supplied["merge"])
        evidence.append({"pr": number, "head": supplied["head"], "merge": supplied["merge"],
                         "pr_ci": ci.run_url(run), "review": review_url, "ci_identity": identity})
    target = packet.get("main_sha", "")
    if not ci.SHA.fullmatch(target):
        raise ValueError("Supply the qualifying main SHA from the existing CI waiter")
    watched, run = ci.main_run(checks, merges, target, False)
    if not run or watched != target:
        raise RuntimeError("Integration is unconfirmed; run wait_for_ci.py --main for these merges")
    job = ci.required(checks, run)
    return {"pull_requests": evidence, "main_sha": target, "main_ci": ci.run_url(run),
            "required_completed_at": job["completed_at"],
            "limits": "The caller assesses review quality and behavioral acceptance."}


def dispositions(api, number):
    found = []
    for comment in api.paginate(f"{issue_path(number)}/comments?per_page=100"):
        if comment.get("author_association") not in ("OWNER", "MEMBER", "COLLABORATOR"):
            continue
        value = record(comment, DISPOSITION)
        if value:
            if value.get("issue") != number:
                raise ValueError("Disposition identity differs from its containing issue")
            found.append((comment, value))
    return found


def closure_projection(api, number, reason, wait_seconds=0, sleep=time.sleep, *, packet=None):
    """Confirm the separate closure projection, including preserved archives."""
    end = time.monotonic() + wait_seconds
    receipt = None
    while True:
        if receipt:
            receipt = status.parse_receipt(
                api.rest(f"{API}/issues/comments/{receipt['comment_id']}"), REPO, number)
        else:
            receipt = status.read_receipt(api, REPO, number)
        if receipt and (receipt.get("project_owner"), receipt.get("project_number")) != ("boburning", 3):
            raise RuntimeError("Closure acknowledgement belongs to another Project")
        try:
            source = status.read_source(api, REPO, number)
        except status.StateChanged:
            # An issue write and its event history can become visible separately.
            source = None
        if source:
            observed = source["issue"]
            if packet and (reopened_event(source["history"]) != packet["reopened_event_id"]
                           or digest(observed.get("body") or "") != packet["body_sha256"]):
                raise RuntimeError("Issue scope or reopening changed while confirming closure")
            if observed["state"] != "closed" or observed.get("state_reason") != reason:
                raise RuntimeError("Issue state changed while confirming Project closure")
        covered = False
        if receipt and source:
            status.validate_receipt_history(source, receipt)
            closed = source["state_event"]
            covered = bool(closed and closed["event"] == "closed"
                           and status.history_index(source, receipt["acknowledged_through"])
                           >= status.history_index(source, closed["id"]))
        if (receipt and receipt.get("state") == "applied" and covered
                and receipt.get("issue_state") == "closed" and receipt.get("requested_status") == "Done"):
            archived = bool((receipt.get("expected_item") or {}).get("archived"))
            if receipt.get("observed_status") == "Done" or archived:
                return {"confirmed": True, "receipt_comment_id": receipt["comment_id"],
                        "observed_status": receipt["observed_status"], "preserved_archive": archived,
                        "recorded_at": receipt["recorded_at"]}
            raise RuntimeError("Closure acknowledgement has an unexpected Project result")
        if time.monotonic() >= end:
            return {"confirmed": False,
                    "next": "Inspect the closure workflow; rerun this finish without duplicating evidence."}
        sleep(min(10, max(0, end - time.monotonic())))


def finish(api, number, packet, apply=False, wait_seconds=0):
    validate_packet(packet, number)
    issue = read_issue(api, number)
    epoch = reopened_event(checked_history(api, issue))
    expected = (packet["body_sha256"], packet["reopened_event_id"])
    if (digest(issue.get("body") or ""), epoch) != expected:
        raise ValueError("Issue scope or reopening changed; reassess and refresh the disposition")
    packet_hash = digest(packet)
    prior = dispositions(api, number)
    same = [(c, r) for c, r in prior if r.get("operation") == packet["operation"]]
    identity = {key: packet[key] for key in ("issue", "operation", "session", "body_sha256",
                                            "reopened_event_id", "kind", "outcome")}
    if len(same) > 1 or any(r.get("packet_sha256") != packet_hash or
                          any(r.get(key) != value for key, value in identity.items())
                          for _, r in same):
        raise RuntimeError("Conflicting or duplicate completion records; reconcile before retrying")
    other = [r for _, r in prior if r.get("operation") != packet["operation"]
             and r.get("reopened_event_id") == epoch]
    if other:
        raise RuntimeError("Another disposition exists for this issue episode; inspect it")
    if issue["state"] == "closed":
        if len(same) == 1 and issue.get("state_reason") == packet["outcome"]:
            return {"result": "already_closed", "disposition": same[0][0]["html_url"],
                    "projection": closure_projection(api, number, packet["outcome"], wait_seconds, packet=packet)}
        raise RuntimeError("Issue was closed outside this finish operation; inspect its disposition")
    delivery = verify_delivery(api, packet)
    close = {"state": "closed", "state_reason": packet["outcome"]}
    if packet["outcome"] == "duplicate":
        close["duplicate_issue_id"] = read_issue(api, packet["duplicate_of"])["id"]
    metadata = {"schema": 1, "issue": number, "operation": packet["operation"],
                "session": packet["session"], "packet_sha256": packet_hash,
                "body_sha256": packet["body_sha256"], "reopened_event_id": epoch,
                "kind": packet["kind"], "outcome": packet["outcome"]}
    lines = [f"## Disposition: {packet['outcome']}", "", packet["summary"], "",
             "### Acceptance and evidence", ""]
    for criterion in packet["criteria"]:
        lines.append(f"- **{criterion['criterion']} — {criterion['result']}.** "
                     f"{criterion['explanation']} " + " ".join(criterion["evidence"]))
    lines.extend(["", "### Delivery evidence", "", json.dumps(delivery, indent=2),
                  "", f"Claim {packet['session']} released for this completed scope.",
                  "Parent and milestone acceptance remain separate."])
    rendered = record_body(DISPOSITION, metadata, "\n".join(lines))
    if not apply:
        return {"result": "preview", "close": close, "comment": rendered,
                "next": "Assess the criteria and rerun this same input with --apply."}
    current = read_issue(api, number)
    if (current["state"] != "open" or digest(current.get("body") or "") != expected[0]
            or reopened_event(checked_history(api, current)) != epoch):
        raise RuntimeError("Issue changed before disposition; no closure attempted")
    if same:
        comment = same[0][0]
    else:
        comment = api.rest(f"{issue_path(number)}/comments", "POST", {"body": rendered})
    seen = dispositions(api, number)
    live = read_issue(api, number)
    relevant = [(c, r) for c, r in seen if r.get("reopened_event_id") == epoch]
    if (len(relevant) != 1 or relevant[0][1].get("packet_sha256") != packet_hash
            or relevant[0][0]["id"] != comment["id"]
            or digest(live.get("body") or "") != expected[0]
            or live["state"] != "open" or reopened_event(checked_history(api, live)) != epoch):
        raise RuntimeError("Disposition is conflicting or scope changed; issue was not closed")
    api.rest(issue_path(number), "PATCH", close)
    # Reject a visible reopening immediately. Let closure_projection wait for
    # the new close event to become visible before confirming its receipt.
    closed = read_issue(api, number)
    if (closed["state"] != "closed" or closed.get("state_reason") != packet["outcome"]
            or digest(closed.get("body") or "") != expected[0]
            or reopened_event(history(api, number)) != epoch):
        raise RuntimeError("Closure is unconfirmed; inspect without blindly repeating")
    return {"result": "closed", "disposition": comment["html_url"], "reason": packet["outcome"],
            "projection": closure_projection(api, number, packet["outcome"], wait_seconds, packet=packet)}


def search_candidates(api, qualifier, limit, cutoff):
    """Bounded discovery only. Search indexes never certify current issue state."""
    query = f"repo:{REPO} is:issue {qualifier} created:<={cutoff}"
    result = {"query": query, "numbers": [], "total_count": None, "complete": True,
              "limits": []}
    size = min(100, limit)
    for page in range(1, (limit + size - 1) // size + 1):
        try:
            data = api.rest("search/issues?q=" + quote(query, safe="") +
                            f"&sort=created&order=desc&per_page={size}&page={page}")
        except (RuntimeError, ValueError, KeyError, TypeError, OSError) as error:
            result["limits"].append(f"Search page {page} unavailable: {error}")
            break
        if (not isinstance(data, dict) or type(data.get("total_count")) is not int
                or data["total_count"] < 0 or not isinstance(data.get("items"), list)):
            raise ValueError("Incomplete issue search response")
        total = data["total_count"]
        if result["total_count"] is None:
            result["total_count"] = total
        elif total != result["total_count"]:
            result["limits"].append("Search membership changed during pagination")
        if data.get("incomplete_results") is not False:
            result["limits"].append("GitHub reported incomplete search results")
        expected = min(size, max(0, total - (page - 1) * size))
        if len(data["items"]) != expected:
            result["limits"].append("Search page did not match its reported count")
        for item in data["items"]:
            number = item.get("number")
            if (not ci.positive_id(number) or "pull_request" in item
                    or item.get("repository_url") != f"https://api.github.com/{API}"):
                raise ValueError("Search returned an unexpected issue identity")
            if number in result["numbers"]:
                result["limits"].append("Search repeated an issue during pagination")
            elif len(result["numbers"]) < limit:
                result["numbers"].append(number)
        if page * size >= min(total, limit) or not data["items"]:
            break
    if result["total_count"] is not None and result["total_count"] > len(result["numbers"]):
        result["limits"].append("Search discovery is bounded; additional issues were not read")
    result["limits"] = sorted(set(result["limits"]))
    result["complete"] = not result["limits"]
    return result


def audit(api, limit=200, budget_seconds=180):
    """Bounded report only: never treat absent structured evidence as acceptance."""
    if not 1 <= limit <= 1000:
        raise ValueError("Audit limit must be between 1 and 1000")
    deadline = time.monotonic() + budget_seconds
    output = {"observed_at": now(), "mode": "report-only", "findings": [],
              "unknown": [], "discovery": [], "checked_issues": 0, "changes": 0}
    optional_read(output, "snapshot", lambda: project_snapshot(api))
    snapshot = output.pop("snapshot", None)
    if snapshot:
        output["snapshot_read_started_at"] = snapshot["read_started_at"]
    cutoff = output["observed_at"].replace("+00:00", "Z")
    since = (timestamp(output["observed_at"]) - timedelta(days=7)).isoformat().replace("+00:00", "Z")
    numbers = []
    for query in ("is:open", "is:closed updated:>=" + since):
        try:
            found = search_candidates(api, query, limit, cutoff)
            output["discovery"].append(found)
            numbers.extend(n for n in found["numbers"] if n not in numbers)
            if not found["complete"]:
                output["unknown"].append({"field": query, "reason": found["limits"]})
        except (RuntimeError, ValueError, KeyError, TypeError, OSError) as error:
            output["unknown"].append({"field": query, "reason": str(error)})
    if len(numbers) > limit:
        output["unknown"].append({"field": "issues", "reason": "Combined issue limit reached",
                                  "not_read": numbers[limit:]})
    for offset, number in enumerate(numbers[:limit]):
        if time.monotonic() >= deadline:
            output["unknown"].append({"field": "issues", "reason": "Audit time budget reached",
                                      "not_read": numbers[offset:limit]})
            break
        try:
            issue = read_issue(api, number)
        except (RuntimeError, ValueError, KeyError, TypeError, OSError) as error:
            output["unknown"].append({"issue": number, "field": "issue", "reason": str(error)})
            continue
        output["checked_issues"] += 1
        card = snapshot["issues"].get(str(number)) if snapshot else None
        if card and ((issue["state"] == "open" and card["status"] == "Done")
                     or (issue["state"] == "closed" and card["status"] != "Done")):
            output["findings"].append({"issue": number, "kind": "closure_projection",
                                       "snapshot_status": card["status"], "state": issue["state"],
                                       "action": "Inspect freshness and repair only confirmed state."})
        try:
            comments, omitted = recent_comments(api, issue, limit=20)
            claims = {}
            completed = []
            receipts = []
            for comment in comments:
                claim = record(comment, CHECKPOINT)
                disposition = record(comment, DISPOSITION)
                receipt = status.parse_receipt(comment, REPO, number)
                if claim and claim.get("issue") == number:
                    claims[claim["session"]] = claim
                if (disposition and disposition.get("issue") == number
                        and comment.get("author_association") in ("OWNER", "MEMBER", "COLLABORATOR")):
                    completed.append(disposition)
                if receipt:
                    receipts.append(receipt)
            released = {r.get("session") for r in completed}
            for session, claim in claims.items():
                if (session not in released and claim["state"] != "released"
                        and claim.get("next_check")
                        and timestamp(claim["next_check"]) < timestamp(output["observed_at"])):
                    output["findings"].append({"issue": number, "kind": "overdue_checkpoint",
                                               "session": session,
                                               "action": "Check activity and coordinate; no takeover."})
            if any(x.startswith("status:") for x in label_names(issue)):
                events = checked_history(api, issue)
                request = status.status_request(events, label_names(issue))
                if request and not any(r.get("state") == "applied"
                                       and r.get("event_id") == request["id"] for r in receipts):
                    output["findings"].append({"issue": number, "kind": "request_unconfirmed",
                                               "event_id": request["id"],
                                               "action": "Read the exact acknowledgement; do not replay an old label."})
                if snapshot and observed_phase(snapshot, issue, events)["predates_known_change"]:
                    output["findings"].append({"issue": number, "kind": "snapshot_predates_request"})
            if issue["state"] == "closed" and issue.get("state_reason") == "completed" and not completed:
                output["unknown"].append({"issue": number, "field": "acceptance",
                                          "reason": "No disposition in selected comments; inspect legacy evidence."})
            if omitted:
                output["unknown"].append({"issue": number, "field": "older_claims",
                                          "reason": f"{omitted} older comments not scanned."})
        except (RuntimeError, ValueError, KeyError, TypeError, OSError) as error:
            output["unknown"].append({"issue": number, "field": "work_records", "reason": str(error)})
    output["coverage"] = "partial" if output["unknown"] else "selected observations read"
    output["limits"] = ("Search discovery of open and last-seven-day updated closed issues only, "
                        "then fresh issue reads and recent structured records. Search indexing "
                        "can lag, and the bounded report is not an absence proof. "
                        "Legacy claims, review quality, semantic acceptance, and direct board edits "
                        "are not certified. No parent, claim, issue, label, or Project was changed.")
    return output


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--public", action="store_true", help="unauthenticated read-only REST")
    commands = parser.add_subparsers(dest="command", required=True)
    choose = commands.add_parser("next", help="rank live issue candidates; context and cooperative claims still required")
    choose.add_argument("--limit", type=int, default=5)
    choose.add_argument("--skip", action="append", default=[], metavar="ISSUE:REASON",
                        help="bypass an unavailable candidate without changing its priority")
    read = commands.add_parser("context", help="bounded task context; missing access stays unknown")
    read.add_argument("issue", type=int)
    selection = read.add_mutually_exclusive_group()
    selection.add_argument("--comment", action="append", type=int, default=[], metavar="ID",
                           help="replace body pointers with selected comment IDs, keeping recent comments")
    selection.add_argument("--recent-comments", action="store_true",
                           help="triage only: keep the latest ten comments without expanding body pointers")
    read.add_argument("--pr", action="append", type=int, default=[], metavar="NUMBER",
                      help="replace automatic PR discovery with selected PR numbers")
    read.add_argument("--defer-closed-ci", action="store_true",
                      help="triage only: omit CI reads for closed PRs and mark each deferral")
    claim = commands.add_parser("checkpoint", help="create/update one explicit cooperative claim")
    claim.add_argument("issue", type=int)
    claim.add_argument("--session", required=True)
    claim.add_argument("--body-file", type=Path, required=True)
    claim.add_argument("--state", choices=("active", "paused", "released"), default="active")
    claim.add_argument("--next-check")
    claim.add_argument("--comment-id", type=int)
    claim.add_argument("--expected-comment-sha")
    move = commands.add_parser("request-status", help="submit and confirm one fresh phase request")
    move.add_argument("issue", type=int)
    move.add_argument("phase", choices=PHASES)
    move.add_argument("--wait", type=int, default=90)
    complete = commands.add_parser("finish", help="preview or apply an explicit disposition")
    complete.add_argument("issue", type=int, nargs="?")
    complete.add_argument("--receipt-file", type=Path)
    complete.add_argument("--apply", action="store_true")
    complete.add_argument("--wait", type=int, default=90, help="closure acknowledgement budget, seconds")
    complete.add_argument("--example", action="store_true", help="print the ephemeral JSON input shape")
    report = commands.add_parser("audit", help="bounded read-only exception report")
    report.add_argument("--limit", type=int, default=200)
    report.add_argument("--summary", action="store_true")
    args = parser.parse_args()
    if args.command == "finish" and args.example:
        print(json.dumps(EXAMPLE, indent=2))
        return 0
    if args.command == "finish" and (not args.issue or not args.receipt_file):
        parser.error("finish requires ISSUE and --receipt-file, or --example")
    if args.command in ("request-status", "finish") and not 0 <= args.wait <= 300:
        parser.error("--wait must be between 0 and 300 seconds")
    if args.public and (args.command in ("checkpoint", "request-status")
                        or (args.command == "finish" and args.apply)):
        parser.error("--public permits reads and finish previews only")
    started = time.monotonic()
    deadline = started + 180 if args.command in ("audit", "next") else None
    api = status.GitHub(gh=None, deadline=deadline) if args.public else status.GitHub(deadline=deadline)
    try:
        if args.command == "next":
            result = next_work.candidates(api, args.limit, args.skip)
        elif args.command == "context":
            result = context(api, args.issue, args.comment, args.pr,
                             defer_closed_ci=args.defer_closed_ci, recent_comments_only=args.recent_comments)
        elif args.command == "checkpoint":
            result = checkpoint(api, args.issue, args.session, args.body_file.read_text(),
                                args.state, args.next_check, args.comment_id, args.expected_comment_sha)
        elif args.command == "request-status":
            result = request_status(api, args.issue, args.phase, args.wait)
        elif args.command == "finish":
            result = finish(api, args.issue, json.loads(args.receipt_file.read_text()),
                            args.apply, args.wait)
        else:
            result = audit(api, args.limit)
        result["operations"] = {"reads": api.reads, "writes": api.writes,
                                "elapsed_seconds": round(time.monotonic() - started, 3)}
        rendered = json.dumps(result, indent=2)
        print(rendered)
        if args.command == "audit" and args.summary and os.environ.get("GITHUB_STEP_SUMMARY"):
            with open(os.environ["GITHUB_STEP_SUMMARY"], "a", encoding="utf-8") as output:
                output.write("## Project reconciliation (report only)\n\n"
                             + "~~~json\n" + rendered + "\n~~~\n")
        return 1 if (result.get("result") == "unconfirmed"
                     or result.get("projection", {}).get("confirmed") is False) else 0
    except (RuntimeError, ValueError, KeyError, TypeError, OSError,
            subprocess.SubprocessError, KeyboardInterrupt) as error:
        print(json.dumps({"result": "unconfirmed", "error": str(error),
                          "reads": api.reads, "writes": api.writes}), file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main())
