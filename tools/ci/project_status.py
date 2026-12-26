# SPDX-License-Identifier: GPL-3.0-or-later
"""Apply explicit issue status requests; the live Project owns delivery state.

Receipts acknowledge request events, not desired Project values. They are never
replayed to repair a card. GitHub offers no conditional issue/Project writes:
fresh reads detect changes, but do not constitute a distributed lock.
"""

import argparse
import datetime
import json
import os
import re
import subprocess
import sys
import time
import urllib.error
import urllib.parse
import urllib.request


LABEL_STATUSES = {
    "status:ready": "Ready",
    "status:in-progress": "In progress",
    "status:review": "Review",
    "status:verification": "Verification",
}
STATUSES = ("Backlog", "Ready", "In progress", "Review", "Verification", "Done")
RECEIPT_MARKER = "<!-- pinch64:project-status-receipt:v1 -->"
BOT_LOGIN = "github-actions[bot]"


class GitHubError(RuntimeError):
    def __init__(self, message, status=None):
        super().__init__(message)
        self.status = status


class StateChanged(RuntimeError):
    """A fresh read invalidated a plan; do not retry a write blindly."""


class GitHub:
    """Small shared transport. REST uses issue access, GraphQL Project access.

    ``gh=None`` permits unauthenticated public REST reads only. Counters count
    request attempts, including failures and every pagination page. No mutation
    is automatically retried; callers must read state after an uncertain write.
    An optional absolute ``time.monotonic()`` deadline bounds request timeouts.
    """

    def __init__(self, issues_token=None, project_token=None, gh="gh", *, deadline=None):
        self.issues_token = issues_token if issues_token is not None else os.environ.get("ISSUES_TOKEN")
        self.project_token = project_token if project_token is not None else os.environ.get("PROJECT_TOKEN")
        self.gh = gh
        self.deadline = deadline
        self.reads = self.writes = 0

    @staticmethod
    def _path(path):
        parsed = urllib.parse.urlsplit(path)
        if parsed.scheme or parsed.netloc or parsed.fragment or not parsed.path:
            raise ValueError("Use a full GitHub REST path, not a URL or fragment")
        return path.lstrip("/")

    def _timeout(self, limit):
        if self.deadline is None:
            return limit
        remaining = self.deadline - time.monotonic()
        if remaining <= 0:
            raise GitHubError("GitHub request deadline exceeded; results are incomplete")
        return min(limit, remaining)

    def _request(self, path, method="GET", payload=None, *, project=False, write=None, job_log=False):
        path = self._path(path)
        method = method.upper()
        if method not in ("GET", "POST", "PATCH", "PUT", "DELETE"):
            raise ValueError("Unsupported GitHub request method")
        mutation = method != "GET" if write is None else write
        if self.gh is None and (method != "GET" or project):
            raise GitHubError("Public-read mode cannot mutate GitHub or access Projects")
        if project and not self.project_token:
            raise GitHubError("PROJECT_TOKEN is required for Projects; issue credentials are not reused")
        allow_escapes = False
        if job_log and self.gh is not None:
            # Newer gh rejects ANSI even in a pipe. Check local help before
            # the single GET so older versions never receive an unknown flag.
            try:
                help_text = subprocess.run([self.gh, "api", "--help"], capture_output=True,
                                           timeout=self._timeout(10), check=False)
            except (OSError, subprocess.TimeoutExpired) as error:
                raise GitHubError("Could not check GitHub CLI job log support") from error
            allow_escapes = not help_text.returncode and b"--allow-escape-sequences" in help_text.stdout
        timeout = self._timeout(30 if self.gh is None else 90)
        if mutation:
            self.writes += 1
        else:
            self.reads += 1
        if self.gh is None:
            request = urllib.request.Request(
                "https://api.github.com/" + path,
                headers={"Accept": "application/vnd.github+json", "User-Agent": "pinch64-project-work"},
            )
            try:
                with urllib.request.urlopen(request, timeout=timeout) as response:
                    body = response.read().decode("utf-8")
                    headers = {key.lower(): value for key, value in response.headers.items()}
            except urllib.error.HTTPError as error:
                raise GitHubError(f"GitHub GET {path} failed (HTTP {error.code})", error.code) from error
            except (OSError, urllib.error.URLError) as error:
                raise GitHubError(f"GitHub GET {path} failed: {error}") from error
        else:
            args = [self.gh, "api", path, "--include", "--method", method,
                    "-H", "Accept: application/vnd.github+json"]
            if allow_escapes:
                args.append("--allow-escape-sequences")
            if payload is not None:
                args.extend(["--input", "-"])
            env = os.environ.copy()
            token = self.project_token if project else self.issues_token
            if token:
                env["GH_TOKEN"] = token
            try:
                result = subprocess.run(
                    args, input=None if payload is None else json.dumps(payload),
                    capture_output=True, text=True, env=env, timeout=timeout, check=False,
                )
            except subprocess.TimeoutExpired as error:
                raise GitHubError("GitHub request timed out; reread state before retrying a mutation") from error
            except OSError as error:
                raise GitHubError(f"Could not run GitHub CLI: {error}") from error
            output = result.stdout.replace("\r\n", "\n")
            head, separator, body = output.partition("\n\n")
            match = re.match(r"HTTP/\S+\s+(\d{3})(?:\s|$)", head)
            status = int(match.group(1)) if match else None
            if result.returncode or status is None or status >= 400:
                if job_log:
                    # Neither stream is safe to replay in a terminal.
                    detail = f"HTTP {status}" if status else "no HTTP status"
                    raise GitHubError(f"GitHub GET {path} failed: job log unavailable ({detail})", status)
                message = result.stderr.strip() or "Missing or unsuccessful HTTP response"
                for secret in (self.issues_token, self.project_token, os.environ.get("GH_TOKEN")):
                    if secret:
                        message = message.replace(secret, "[redacted]")
                raise GitHubError(f"GitHub {method} {path} failed: {message}", status)
            if not separator:
                raise GitHubError("GitHub response has no header/body boundary", status)
            headers = {}
            for line in head.splitlines()[1:]:
                name, colon, value = line.partition(":")
                if colon:
                    headers[name.lower()] = value.strip()
        if job_log:
            return body, headers
        try:
            return (json.loads(body) if body.strip() else None), headers
        except (UnicodeError, json.JSONDecodeError) as error:
            raise GitHubError("GitHub returned unreadable JSON") from error

    def rest(self, path, method="GET", payload=None):
        return self._request(path, method, payload)[0]

    def job_log(self, job):
        if not positive_id(job):
            raise ValueError("Expected a positive job number")
        return self._request(
            f"repos/boburning/pinch64/actions/jobs/{job}/logs", job_log=True)[0]

    def graphql(self, query, variables=None):
        operation = re.sub(r"(?m)^\s*#.*$", "", query).lstrip()
        mutation = operation.startswith("mutation")
        response, _ = self._request(
            "graphql", "POST", {"query": query, "variables": variables or {}},
            project=True, write=mutation,
        )
        if not isinstance(response, dict) or response.get("errors") or not isinstance(response.get("data"), dict):
            raise GitHubError("Incomplete or failed GraphQL response")
        return response["data"]

    def paginate(self, path, *, key=None, max_pages=100):
        if max_pages < 1:
            raise ValueError("max_pages must be positive")
        path = self._path(path)
        parsed = urllib.parse.urlsplit(path)
        query = urllib.parse.parse_qsl(parsed.query, keep_blank_values=True)
        if not any(name == "per_page" for name, _ in query):
            query.append(("per_page", "100"))
        path = urllib.parse.urlunsplit(("", "", parsed.path, urllib.parse.urlencode(query), ""))
        items, visited = [], set()
        for _ in range(max_pages):
            if path in visited:
                raise GitHubError("GitHub pagination repeated a page")
            visited.add(path)
            data, headers = self._request(path)
            page = data.get(key) if key and isinstance(data, dict) else data if key is None else None
            if not isinstance(page, list):
                raise GitHubError("GitHub list response is missing or incomplete")
            items.extend(page)
            links = re.findall(r'<([^>]+)>;\s*rel="next"', headers.get("link", ""))
            if not links:
                return items
            if len(links) != 1 or not page:
                raise GitHubError("Invalid GitHub pagination")
            following = urllib.parse.urlsplit(links[0])
            if following.scheme != "https" or following.netloc != "api.github.com" or following.fragment:
                raise GitHubError("Refusing pagination outside api.github.com")
            path = self._path(urllib.parse.urlunsplit(("", "", following.path, following.query, "")))
        raise GitHubError(f"GitHub pagination exceeded {max_pages} pages; results are incomplete")


def utc_now():
    return datetime.datetime.now(datetime.timezone.utc)


def timestamp(value):
    if not isinstance(value, str):
        raise ValueError("Missing timestamp")
    result = datetime.datetime.fromisoformat(value.replace("Z", "+00:00"))
    if result.tzinfo is None:
        raise ValueError("Timestamp has no timezone")
    return result


def positive_id(value):
    return isinstance(value, int) and not isinstance(value, bool) and value > 0


def issue_path(repo, issue):
    if not re.fullmatch(r"[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+", repo) or not positive_id(issue):
        raise ValueError("Expected repository owner/name and a positive issue number")
    return f"repos/{repo}/issues/{issue}"


def parse_receipt(comment, repo, issue):
    """Return a trusted receipt plus its comment_id, or None for other comments."""
    if not isinstance(comment, dict):
        raise ValueError("Incomplete issue comment")
    body = comment.get("body")
    if not isinstance(body, str):
        raise ValueError("Incomplete issue comment body")
    if RECEIPT_MARKER not in body:
        return None
    author = comment.get("user")
    if not isinstance(author, dict) or not author.get("login") or not author.get("type"):
        raise ValueError("Missing Project status receipt author identity")
    if author["login"] != BOT_LOGIN or author["type"] != "Bot":
        return None
    if body.count(RECEIPT_MARKER) != 1 or not body.startswith(RECEIPT_MARKER + "\n"):
        raise ValueError("Ambiguous Project status receipt marker")
    blocks = re.findall(r"(?m)^```json\n(.*?)\n```\s*$", body, re.DOTALL)
    if len(blocks) != 1:
        raise ValueError("Malformed Project status receipt")
    try:
        receipt = json.loads(blocks[0])
    except json.JSONDecodeError as error:
        raise ValueError("Unreadable Project status receipt") from error
    if not isinstance(receipt, dict) or type(receipt.get("schema")) is not int or receipt["schema"] != 1:
        raise ValueError("Unknown Project status receipt schema")
    required = {"repository", "issue", "project_owner", "project_number", "event_id", "event",
                "label", "acknowledged_through", "observed_status", "run_url", "recorded_at",
                "state", "requested_status", "issue_state", "expected_item"}
    if (not required <= receipt.keys() or receipt["repository"] != repo
            or not positive_id(receipt["issue"]) or receipt["issue"] != issue):
        raise ValueError("Project status receipt does not identify this issue")
    if not positive_id(comment.get("id")) or not positive_id(receipt["project_number"]):
        raise ValueError("Invalid Project status receipt identity")
    if not isinstance(receipt["project_owner"], str) or not receipt["project_owner"]:
        raise ValueError("Invalid Project status receipt owner")
    if receipt["event"] not in ("labeled", "closed", "reopened", "repair"):
        raise ValueError("Invalid acknowledged event")
    if receipt["state"] not in ("pending", "applied") or receipt["issue_state"] not in ("open", "closed"):
        raise ValueError("Invalid Project request processing state")
    if receipt["requested_status"] not in STATUSES:
        raise ValueError("Unknown requested Project Status")
    expected = receipt["expected_item"]
    if expected is not None and (not isinstance(expected, dict) or not expected.get("id")
            or not isinstance(expected.get("archived"), bool)
            or expected.get("status") not in (*STATUSES, None)):
        raise ValueError("Invalid expected Project card in receipt")
    for name in ("event_id", "acknowledged_through"):
        if receipt[name] is not None and not positive_id(receipt[name]):
            raise ValueError("Invalid acknowledged event identity")
    if receipt["event"] != "repair" and receipt["event_id"] is None:
        raise ValueError("Missing acknowledged event identity")
    if receipt["event_id"] is not None and receipt["acknowledged_through"] is None:
        raise ValueError("Missing acknowledgement boundary")
    if receipt["event"] == "labeled" and receipt["label"] not in LABEL_STATUSES:
        raise ValueError("Invalid acknowledged status label")
    if receipt["event"] != "labeled" and receipt["label"] is not None:
        raise ValueError("Unexpected label in lifecycle receipt")
    if receipt["observed_status"] is not None and receipt["observed_status"] not in STATUSES:
        raise ValueError("Unknown observed Project Status in receipt")
    if not isinstance(receipt["run_url"], str):
        raise ValueError("Invalid receipt run URL")
    timestamp(receipt["recorded_at"])
    return dict(receipt, comment_id=comment["id"], comment_body=body)


def read_receipt(api, repo, issue):
    receipts = [parsed for comment in api.paginate(issue_path(repo, issue) + "/comments")
                if (parsed := parse_receipt(comment, repo, issue)) is not None]
    if len(receipts) > 1:
        raise ValueError("Multiple bot-owned Project status receipts; resolve them before retrying")
    return receipts[0] if receipts else None


def receipt_body(receipt):
    return (RECEIPT_MARKER + "\n\n"
            "Request processing record; inspect state below. The live Project owns Status.\n\n"
            "```json\n" + json.dumps(receipt, indent=2, sort_keys=True) + "\n```\n")


def read_source(api, repo, issue):
    path = issue_path(repo, issue)
    return validate_source(issue, api.rest(path), api.paginate(path + "/events"))


def validate_source(issue, data, events):
    """Check issue and event observations together before relying on either."""
    if (not isinstance(data, dict) or data.get("number") != issue or data.get("pull_request")
            or data.get("state") not in ("open", "closed") or not data.get("node_id")
            or not isinstance(data.get("labels"), list)):
        raise ValueError("Missing or invalid live issue state")
    labels = set()
    for label in data["labels"]:
        if not isinstance(label, dict) or not isinstance(label.get("name"), str):
            raise ValueError("Incomplete issue labels")
        if label["name"].startswith("status:"):
            labels.add(label["name"])
    history, seen, latest = [], set(), {}
    for event in events:
        if not isinstance(event, dict):
            raise ValueError("Incomplete issue history")
        kind = event.get("event")
        if kind in ("labeled", "unlabeled") and (
                not isinstance(event.get("label"), dict) or not isinstance(event["label"].get("name"), str)):
            raise ValueError("Incomplete issue label event")
        label = event["label"]["name"] if kind in ("labeled", "unlabeled") else None
        if kind not in ("closed", "reopened") and not (
            kind in ("labeled", "unlabeled") and isinstance(label, str) and label.startswith("status:")
        ):
            continue
        if not positive_id(event.get("id")) or event["id"] in seen:
            raise ValueError("Missing or repeated issue event identity")
        timestamp(event.get("created_at"))
        if history and timestamp(event["created_at"]) < timestamp(history[-1]["created_at"]):
            raise ValueError("Issue history is not chronological")
        seen.add(event["id"])
        history.append(event)
        if kind in ("labeled", "unlabeled"):
            latest[label] = event
    active = {name: event for name, event in latest.items() if event["event"] == "labeled"}
    if labels != set(active):
        raise StateChanged("Live status labels and complete label history differ; retry after history catches up")
    states = [event for event in history if event["event"] in ("closed", "reopened")]
    if (states and (states[-1]["event"] == "closed") != (data["state"] == "closed")) or (
        not states and data["state"] == "closed"
    ):
        raise StateChanged("Live issue state and lifecycle history differ; retry after history catches up")
    return {"issue": data, "labels": labels, "history": history, "active": active,
            "state_event": states[-1] if states else None}


def source_signature(source, history_length=None):
    """Compare issue identity and ordered events, ignoring mutable actor metadata."""
    issue = source["issue"]
    events = [(e["id"], e["event"], e["label"]["name"] if e["event"] in ("labeled", "unlabeled") else None)
              for e in source["history"][:history_length]]
    return issue["node_id"], issue["state"], issue.get("state_reason"), events


def ensure_source(api, repo, issue, source):
    fresh = read_source(api, repo, issue)
    if fresh["labels"] != source["labels"] or source_signature(fresh) != source_signature(source):
        raise StateChanged("The issue changed during this run; no further writes were attempted")
    return fresh


def status_request(history, labels):
    """Return the newest active labeled event, after validating present labels."""
    labels = {name for name in labels if isinstance(name, str) and name.startswith("status:")}
    active = {}
    for event in history:
        label = (event.get("label") or {}).get("name")
        if event.get("event") == "labeled" and label in labels:
            active[label] = event
        elif event.get("event") == "unlabeled":
            active.pop(label, None)
    if set(active) != set(labels):
        raise StateChanged("A present status label is missing from current label history")
    return next((event for event in reversed(history) if event in active.values()), None)


def history_index(source, event_id):
    if event_id is None:
        return -1
    for index, event in enumerate(source["history"]):
        if event["id"] == event_id:
            return index
    raise StateChanged("The receipt's acknowledged event is missing from complete issue history")


def validate_receipt_history(source, receipt):
    through = history_index(source, receipt["acknowledged_through"])
    if receipt["event_id"] is not None:
        index = history_index(source, receipt["event_id"])
        event = source["history"][index]
        if (index > through or event["event"] != receipt["event"]
                or (receipt["event"] == "labeled" and event["label"]["name"] != receipt["label"])):
            raise StateChanged("The receipt contradicts its source event history")


def select_event(source, receipt, trigger):
    """Choose current unacknowledged intent, never a standing acknowledged label."""
    request = status_request(source["history"], source["labels"])
    through = history_index(source, receipt["acknowledged_through"]) if receipt else -1
    state_event = source["state_event"]
    if source["issue"]["state"] == "closed":
        if (request and request["label"]["name"] not in LABEL_STATUSES
                and history_index(source, request["id"]) > through):
            # Closure owns Done; an unsupported label must not become a broken
            # acknowledgement that prevents safe removal of stale labels.
            return state_event, "Done"
        newest = request if request and history_index(source, request["id"]) > history_index(source, state_event["id"]) else state_event
        return (newest, "Done") if history_index(source, newest["id"]) > through else (None, None)
    if source["labels"] - LABEL_STATUSES.keys():
        raise ValueError("Unknown status request label; use ready, in-progress, review or verification")
    if request and history_index(source, request["id"]) > through:
        if not receipt:
            # Legacy retained labels lack acknowledgements. Only the precise
            # delivered label event may initialize a receipt; lifecycle runs
            # must not guess that an old label is a pending request.
            label = (trigger.get("label") or {}).get("name")
            actor = (trigger.get("sender") or {}).get("login")
            event_time = (trigger.get("issue") or {}).get("updated_at")
            matches = [event for event in source["history"]
                       if event["event"] == "labeled" and (event.get("label") or {}).get("name") == label
                       and event["created_at"] == event_time
                       and (event.get("actor") or {}).get("login") == actor]
            if trigger.get("action") != "labeled" or len(matches) != 1 or matches[0]["id"] != request["id"]:
                raise StateChanged("A retained label has no acknowledgement. Re-add the intended status label or use explicit repair")
        return request, LABEL_STATUSES[request["label"]["name"]]
    if state_event and state_event["event"] == "reopened" and history_index(source, state_event["id"]) > through:
        return state_event, "Backlog"
    return None, None


PROJECT_QUERY = """
query($owner: String!, $number: Int!) {
  user(login: $owner) { projectV2(number: $number) {
    id
    field(name: "Status") { ... on ProjectV2SingleSelectField { id options { id name } } }
  } }
}
"""
ITEMS_QUERY = """
query($issue: ID!, $cursor: String) {
  node(id: $issue) { ... on Issue { projectItems(first: 100, after: $cursor, includeArchived: true) {
    pageInfo { hasNextPage endCursor }
    nodes { id isArchived createdAt project { id }
      fieldValueByName(name: "Status") { ... on ProjectV2ItemFieldSingleSelectValue { name } }
    }
  } } }
}
"""
ITEM_QUERY = """
query($item: ID!) { node(id: $item) { ... on ProjectV2Item {
  id isArchived createdAt project { id }
  fieldValueByName(name: "Status") { ... on ProjectV2ItemFieldSingleSelectValue { name } }
} } }
"""


def read_project(api, owner, number):
    response = api.graphql(PROJECT_QUERY, {"owner": owner, "number": number})
    project = (response.get("user") or {}).get("projectV2")
    field = (project or {}).get("field")
    if not project or not project.get("id") or not field or not field.get("id") or not isinstance(field.get("options"), list):
        raise ValueError("Project has no single-select Status field")
    options = {}
    for option in field["options"]:
        if not option.get("id") or not option.get("name") or option["name"] in options:
            raise ValueError("Project Status options are incomplete or ambiguous")
        options[option["name"]] = option["id"]
    return {"id": project["id"], "field": field["id"], "options": options}


def checked_item(item, project_id):
    if (not isinstance(item, dict) or not item.get("id")
            or (item.get("project") or {}).get("id") != project_id
            or not isinstance(item.get("isArchived"), bool)):
        raise ValueError("Missing or invalid Project card")
    timestamp(item.get("createdAt"))
    value = item.get("fieldValueByName")
    if value is not None and (not isinstance(value, dict) or value.get("name") not in STATUSES):
        raise ValueError("Incomplete Project Status value")
    return {"id": item["id"], "archived": item["isArchived"], "created_at": item["createdAt"],
            "status": value["name"] if value else None}


def find_item(api, issue_node, project_id):
    cursor, seen, items = None, set(), []
    for _ in range(100):
        response = api.graphql(ITEMS_QUERY, {"issue": issue_node, "cursor": cursor})
        connection = (response.get("node") or {}).get("projectItems")
        if not connection or not isinstance(connection.get("nodes"), list) or not isinstance(connection.get("pageInfo"), dict):
            raise ValueError("Incomplete issue Project membership")
        for item in connection["nodes"]:
            if not isinstance(item, dict) or not isinstance(item.get("project"), dict):
                raise ValueError("Incomplete Project membership card")
            if item["project"].get("id") == project_id:
                items.append(checked_item(item, project_id))
        info = connection["pageInfo"]
        if info.get("hasNextPage") is False:
            if len(items) > 1:
                raise ValueError("Issue has multiple cards in this Project")
            return items[0] if items else None
        following = info.get("endCursor")
        if info.get("hasNextPage") is not True or not following or following in seen or not connection["nodes"]:
            raise ValueError("Incomplete Project membership pagination")
        seen.add(following)
        cursor = following
    raise ValueError("Project membership pagination exceeded its bound")


def read_item(api, item_id, project_id):
    return checked_item(api.graphql(ITEM_QUERY, {"item": item_id}).get("node"), project_id)


def write_receipt(api, repo, issue, previous, receipt):
    # Concurrency is serialized per issue by the workflow. This extra read also
    # detects a repair or another writer that did not participate in that group.
    current = read_receipt(api, repo, issue)
    if current != previous:
        raise StateChanged("The request receipt changed during this run")
    payload = {"body": receipt_body(receipt)}
    path = (f"repos/{repo}/issues/comments/{previous['comment_id']}" if previous
            else issue_path(repo, issue) + "/comments")
    result = api.rest(path, "PATCH" if previous else "POST", payload)
    saved = parse_receipt(result, repo, issue)
    if saved is None or any(saved.get(key) != value for key, value in receipt.items()):
        raise StateChanged("The receipt write was not confirmed as the GitHub Actions bot; inspect it before retrying")
    return saved


def read_cleanup_source(api, repo, issue, previous):
    # Preserve every event seen so far, even removals after a pending receipt.
    # Matching live labels cannot reveal a missing removal and re-addition.
    current = read_source(api, repo, issue)
    if source_signature(current, len(previous["history"])) != source_signature(previous):
        raise StateChanged("Issue or earlier events changed during status-label cleanup")
    return current


def cleanup_labels(api, repo, issue, source, receipt, *, fresh=None):
    """Use each delete's read-back as the guard for the next operation."""
    keep = receipt["label"] if source["issue"]["state"] == "open" else None
    stale = source["labels"] - {keep}
    if fresh is None:
        # An acknowledged duplicate needs no further reads unless it has cleanup.
        if not stale:
            return [], source
        fresh = read_cleanup_source(api, repo, issue, source)

    def check_cleanup(current):
        through = history_index(current, receipt["acknowledged_through"])
        if any(
            event["event"] != "unlabeled" or event["label"]["name"] not in stale
            for event in current["history"][through + 1:]
        ):
            raise StateChanged("A newer request or lifecycle event arrived; stale-label cleanup stopped")

    check_cleanup(fresh)
    removed = []
    for name in sorted(stale):
        if name not in fresh["labels"]:
            continue
        if fresh["active"][name]["id"] != source["active"][name]["id"]:
            raise StateChanged("A status label was re-added; cleanup will not remove the newer request")
        encoded = urllib.parse.quote(name, safe="")
        api.rest(issue_path(repo, issue) + "/labels/" + encoded, "DELETE")
        removed.append(name)
        fresh = read_cleanup_source(api, repo, issue, fresh)
        check_cleanup(fresh)
        if any(label in fresh["labels"] for label in removed):
            raise StateChanged("Status-label removal was not confirmed")
    return removed, fresh


def receipt_source(source, receipt):
    """Recover only the source already recorded before an interrupted write."""
    through = history_index(source, receipt["acknowledged_through"])
    active = {}
    for event in source["history"][:through + 1]:
        name = (event.get("label") or {}).get("name")
        if event["event"] == "labeled":
            active[name] = event
        elif event["event"] == "unlabeled":
            active.pop(name, None)
    keep = receipt["label"] if receipt["issue_state"] == "open" else None
    if source["issue"]["state"] != receipt["issue_state"] or any(
        event["event"] != "unlabeled" or (event.get("label") or {}).get("name") not in set(active) - {keep}
        for event in source["history"][through + 1:]
    ):
        raise StateChanged("A pending request's source changed; use guarded explicit repair")
    return dict(source, labels=set(active), active=active, history=source["history"][:through + 1])


def expected_item(item):
    return {name: item[name] for name in ("id", "archived", "status")} if item else None


def finish_pending(api, repo, issue, source, pending, owner, project_number, now):
    original = receipt_source(source, pending)
    project = read_project(api, owner, project_number)
    item = find_item(api, source["issue"]["node_id"], project["id"])
    expected = pending["expected_item"]
    preserved_archive = bool(expected and expected["archived"]
                             and not (pending["issue_state"] == "open" and pending["label"] is not None))
    observed = expected["status"] if preserved_archive else pending["requested_status"]
    if (item is None or (expected and item["id"] != expected["id"])
            or item["archived"] != preserved_archive or item["status"] != observed):
        raise StateChanged("Pending request has no matching verified Project result; use guarded explicit repair")
    # A retry only confirms an already matching result. It never repeats an
    # uncertain Project mutation or restores a missing/archived card.
    fresh = read_cleanup_source(api, repo, issue, source)
    removed, fresh = cleanup_labels(api, repo, issue, original, pending, fresh=fresh)
    receipt_source(fresh, pending)
    if read_item(api, item["id"], project["id"]) != item:
        raise StateChanged("Project changed while confirming a pending request")
    completed = {key: value for key, value in pending.items() if key not in ("comment_id", "comment_body")}
    completed.update(state="applied", observed_status=item["status"], recorded_at=now().isoformat())
    saved = write_receipt(api, repo, issue, pending, completed)
    return {"repository": repo, "issue": issue, "result": "confirmed_pending",
            "request_event_id": pending["event_id"], "requested_status": pending["requested_status"],
            "observed_status": item["status"], "receipt_comment_id": saved["comment_id"],
            "removed_labels": removed}


def reconcile(api, repo, issue, trigger, *, owner="boburning", project_number=3,
              repair_status=None, expected_status=None, now=utc_now, sleep=time.sleep, run_url=""):
    source = read_source(api, repo, issue)
    previous = read_receipt(api, repo, issue)
    if previous and (previous["project_owner"] != owner or previous["project_number"] != project_number):
        raise ValueError("Receipt belongs to a different Project")
    if previous:
        validate_receipt_history(source, previous)
    if previous and previous["state"] == "pending" and repair_status is None:
        return finish_pending(api, repo, issue, source, previous, owner, project_number, now)
    if repair_status is not None:
        if repair_status not in STATUSES or expected_status not in (*STATUSES, "missing", "unset"):
            raise ValueError("Explicit repair needs a known target and expected current Status")
        if (source["issue"]["state"] == "closed") != (repair_status == "Done"):
            raise ValueError("Repair cannot close or reopen an issue: Done requires a closed issue")
        selected, desired = None, repair_status
    else:
        selected, desired = select_event(source, previous, trigger)
    result = {"repository": repo, "issue": issue, "result": "no_request", "request_event_id": None,
              "requested_status": desired, "observed_status": None, "receipt_comment_id": None,
              "removed_labels": []}
    if desired is None:
        if previous:
            result.update(result="already_acknowledged", receipt_comment_id=previous["comment_id"])
            result["removed_labels"], _ = cleanup_labels(api, repo, issue, source, previous)
        return result
    project = read_project(api, owner, project_number)
    if desired not in project["options"]:
        raise ValueError(f"Project has no Status option {desired!r}")
    item = find_item(api, source["issue"]["node_id"], project["id"])
    observed = "missing" if item is None else item["status"] or "unset"
    if repair_status is not None and observed != expected_status:
        raise StateChanged(f"Repair expected {expected_status!r}, but the Project shows {observed!r}")
    chosen = selected["label"]["name"] if selected and selected["event"] == "labeled" else None
    archived = bool(item and item["archived"])
    if archived and repair_status is not None:
        raise ValueError("Repair preserves archived cards; add a fresh status label on an open issue to restore one")
    event_kind = selected["event"] if selected else "repair"
    receipt = {
        "schema": 1, "repository": repo, "issue": issue, "project_owner": owner,
        "project_number": project_number, "event_id": selected["id"] if selected else None,
        "event": event_kind, "label": chosen, "state": "pending", "requested_status": desired,
        "issue_state": source["issue"]["state"], "expected_item": expected_item(item),
        "acknowledged_through": source["history"][-1]["id"] if source["history"] else None,
        "observed_status": item["status"] if item else None, "run_url": run_url,
        "recorded_at": now().isoformat(),
    }
    keep = chosen if source["issue"]["state"] == "open" else None
    changes_project = (item is None or (archived and keep is not None)
                       or (not archived and item["status"] != desired))
    changes_labels = bool(source["labels"] - {keep})
    pending = previous
    if changes_project or changes_labels:
        ensure_source(api, repo, issue, source)
        pending = write_receipt(api, repo, issue, previous, receipt)
    if archived and chosen and source["issue"]["state"] == "open":
        ensure_source(api, repo, issue, source)
        api.graphql("""mutation($project: ID!, $item: ID!) {
          unarchiveProjectV2Item(input: {projectId: $project, itemId: $item}) { item { id } }
        }""", {"project": project["id"], "item": item["id"]})
        item = read_item(api, item["id"], project["id"])
        if item["archived"]:
            raise StateChanged("Project card restoration was not confirmed")
        archived = False
    if item is None:
        ensure_source(api, repo, issue, source)
        added = api.graphql("""mutation($project: ID!, $content: ID!) {
          addProjectV2ItemById(input: {projectId: $project, contentId: $content}) { item { id } }
        }""", {"project": project["id"], "content": source["issue"]["node_id"]})
        item_id = ((added.get("addProjectV2ItemById") or {}).get("item") or {}).get("id")
        if not isinstance(item_id, str) or not item_id.startswith("PVTI_"):
            raise ValueError("Adding the issue returned no Project card")
        item = read_item(api, item_id, project["id"])
    if not archived:
        age = (now() - timestamp(item["created_at"])).total_seconds()
        if item["status"] is None and age < 300:
            for _ in range(30):
                sleep(2)
                item = read_item(api, item["id"], project["id"])
                if item["status"] is not None:
                    break
            if item["status"] is None:
                raise StateChanged("The new card has no default Status after 60 seconds; its item-added automation may still overwrite a request")
        ensure_source(api, repo, issue, source)
        fresh_item = read_item(api, item["id"], project["id"])
        if fresh_item != item:
            raise StateChanged("The Project card changed before the status write")
        if item["status"] != desired:
            api.graphql("""mutation($project: ID!, $item: ID!, $field: ID!, $option: String!) {
              updateProjectV2ItemFieldValue(input: {projectId: $project, itemId: $item,
                fieldId: $field, value: {singleSelectOptionId: $option}}) { projectV2Item { id } }
            }""", {"project": project["id"], "item": item["id"], "field": project["field"],
                   "option": project["options"][desired]})
            item = read_item(api, item["id"], project["id"])
        if item["archived"] or item["status"] != desired:
            raise StateChanged("The Project did not retain the requested Status; inspect the card before retrying")
    fresh_source = ensure_source(api, repo, issue, source)
    removed, fresh_source = cleanup_labels(api, repo, issue, source, receipt, fresh=fresh_source)
    receipt_source(fresh_source, receipt)
    if read_item(api, item["id"], project["id"]) != item:
        raise StateChanged("Project changed after label cleanup; inspect the pending receipt")
    receipt.update(state="applied", observed_status=item["status"], recorded_at=now().isoformat())
    saved = write_receipt(api, repo, issue, pending, receipt)
    result.update(result="archived" if archived else "repaired" if repair_status else "applied",
                  request_event_id=receipt["event_id"], observed_status=item["status"],
                  receipt_comment_id=saved["comment_id"])
    result["removed_labels"] = removed
    return result


def append_summary(result):
    path = os.environ.get("GITHUB_STEP_SUMMARY")
    if path:
        with open(path, "a", encoding="utf-8") as output:
            output.write("\n### Project status request\n\n```json\n")
            output.write(json.dumps(result, indent=2, sort_keys=True))
            output.write("\n```\n")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--repo", default=os.environ.get("REPO", "boburning/pinch64"))
    parser.add_argument("--owner", default=os.environ.get("PROJECT_OWNER", "boburning"))
    parser.add_argument("--project", type=int, default=int(os.environ.get("PROJECT_NUMBER", "3")))
    parser.add_argument("--summary", action="store_true")
    commands = parser.add_subparsers(dest="command", required=True)
    event = commands.add_parser("event", help="Handle one GitHub issues event")
    event.add_argument("--event-file", default=os.environ.get("GITHUB_EVENT_PATH"))
    repair = commands.add_parser("repair", help="Explicitly repair one card after checking its current state")
    repair.add_argument("--issue", required=True, type=int)
    repair.add_argument("--status", required=True, choices=STATUSES)
    repair.add_argument("--expected-status", required=True, choices=(*STATUSES, "missing", "unset"))
    args = parser.parse_args()
    api = GitHub()
    issue = getattr(args, "issue", None)
    try:
        trigger = {}
        if args.command == "event":
            if not args.event_file:
                raise ValueError("GITHUB_EVENT_PATH or --event-file is required")
            with open(args.event_file, encoding="utf-8") as source:
                trigger = json.load(source)
            if trigger.get("action") not in ("labeled", "closed", "reopened"):
                raise ValueError("Only labeled, closed and reopened issue events are supported")
            issue = (trigger.get("issue") or {}).get("number")
            if (trigger.get("repository") or {}).get("full_name") != args.repo:
                raise ValueError("Event repository does not match the requested repository")
        result = reconcile(
            api, args.repo, issue, trigger, owner=args.owner, project_number=args.project,
            repair_status=getattr(args, "status", None), expected_status=getattr(args, "expected_status", None),
            run_url=(f"https://github.com/{args.repo}/actions/runs/{os.environ['GITHUB_RUN_ID']}"
                     if os.environ.get("GITHUB_RUN_ID") else ""),
        )
        code = 0
    except (GitHubError, StateChanged, ValueError, KeyError, TypeError, OSError, subprocess.SubprocessError) as error:
        result = {"repository": args.repo, "issue": issue, "result": "failed", "error": str(error)}
        code = 1
    result["api_reads"] = api.reads
    result["api_writes"] = api.writes
    print(json.dumps(result, indent=2, sort_keys=True))
    if args.summary:
        append_summary(result)
    return code


if __name__ == "__main__":
    sys.exit(main())
