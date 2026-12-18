# SPDX-License-Identifier: GPL-3.0-or-later
"""Wait for Pinch64 CI. Never approve, merge, retry a run or change a PR."""

import argparse
import contextlib
from datetime import datetime
import json
import os
import queue
import re
import shutil
import signal
import subprocess
import sys
import threading
import time
import urllib.error
import urllib.request

REPO = "boburning/pinch64"
WEB = f"https://github.com/{REPO}"
CI = ".github/workflows/ci.yml"
EVENTS = ("check_suite.status.changed", "head.changed", "state.changed", "merge_conflict")
SHA = re.compile("[0-9a-f]{40}")
PR_REFRESH = 300  # seconds, independent of whether the Actions list changed


class GitHub:
    """Use gh's existing access, or public reads without credentials."""

    def __init__(self, gh):
        self.gh = gh
        self.reads = self.unchanged = self.attachments = self.events = self.writes = 0
        # Only the current Actions list is conditional. Reset on replacement.
        self.etag = None

    def command(self, *args):
        return subprocess.run(
            [self.gh, "api", "--hostname", "github.com", "--include", *args],
            capture_output=True, timeout=20, text=True, encoding="utf-8",
            env=dict(os.environ, GH_PROMPT_DISABLED="1", GH_NO_UPDATE_NOTIFIER="1"),
        )

    def get(self, path, conditional=False):
        self.reads += 1
        endpoint = f"repos/{REPO}/{path}"
        tag = self.etag if conditional else None
        if self.gh:
            headers = ["-H", f"If-None-Match: {tag}"] if tag else []
            result = self.command(endpoint, *headers)
            head, _, body = result.stdout.partition("\n\n")
            status = head.split("\n")[0]
            # gh exits nonzero for HTTP 304 too.
            unchanged = bool(re.match(r"HTTP/\S+ 304\b", status))
            if result.returncode and not unchanged:
                raise RuntimeError(f"gh read failed ({status or 'check access'}) for {path}")
            etag = re.search(r"(?im)^etag: (.+)$", head)
            etag = etag[1] if etag else None
        else:
            request = urllib.request.Request(f"https://api.github.com/{endpoint}")
            if tag:
                request.add_header("If-None-Match", tag)
            try:
                with urllib.request.urlopen(request, timeout=20) as response:
                    body = response.read()
                    etag = response.headers.get("ETag")
                unchanged = False
            except urllib.error.HTTPError as error:
                if error.code != 304:
                    raise
                unchanged = True

        if unchanged:
            if not tag:
                raise RuntimeError("Unexpected 304 without a prior observation")
            self.unchanged += 1
            return None
        if conditional:
            self.etag = etag
        return json.loads(body)

    def listen(self, number, end):
        """Reconcile on attachment, including reconnects without replay."""
        if subprocess.run(
            [self.gh, "event", "listen", "--help"], capture_output=True, timeout=10,
        ).returncode:
            return

        # 200 means reused, 201 means ours. Do not remove a shared subscription.
        fields = [f"event_types[]=com.github.pull_request.{kind}.v1" for kind in EVENTS]
        self.writes += 1
        result = self.command(
            "event-subscriptions", "-X", "POST", "-f", f"resource_url={WEB}/pull/{number}",
            *(arg for field in fields for arg in ("-f", field)), "--jq", ".id",
        )
        head, _, sub = result.stdout.partition("\n\n")
        sub = sub.strip()
        if result.returncode or not re.fullmatch(r"[A-Za-z0-9_-]+", sub):
            return
        messages = queue.SimpleQueue()
        try:
            timeout = max(1, int(end - time.monotonic()))
            with subprocess.Popen(
                [self.gh, "event", "listen", "--subscription", sub, "--follow",
                 "--timeout", f"{timeout}s", "--jq", ".type"],
                stdout=subprocess.PIPE, stderr=subprocess.STDOUT, encoding="utf-8", errors="replace",
                env=dict(os.environ, GH_HOST="github.com", GH_NO_UPDATE_NOTIFIER="1"),
            ) as listener:
                def receive():
                    for line in listener.stdout:
                        if line.startswith("Listening for events"):
                            self.attachments += 1
                            messages.put("attach")
                        elif line.startswith("com.github.pull_request."):
                            self.events += 1
                            messages.put("check" if ".check_suite." in line else "pr")
                    messages.put("end")

                reader = threading.Thread(target=receive, daemon=True)
                reader.start()
                try:
                    delay = 15
                    while (remaining := end - time.monotonic()) > 0:
                        try:
                            msg = messages.get(timeout=min(remaining, delay))
                        except queue.Empty:
                            if not self.attachments:
                                return
                            msg = "silence"
                        if msg == "end":
                            return
                        yield msg
                        # A completion hint can beat the Actions list update.
                        # Otherwise guard against a lost event on a quiet stream.
                        delay = 15 if msg == "check" else PR_REFRESH
                finally:
                    listener.terminate()
                    try:
                        listener.wait(timeout=5)
                    except subprocess.TimeoutExpired:
                        listener.kill()
                    reader.join(timeout=5)
        finally:
            if re.match(r"HTTP/\S+ 201\b", head):
                self.writes += 1
                if self.command(f"event-subscriptions/{sub}", "-X", "DELETE").returncode:
                    print("Check subscription cleanup in gh event subscription list.", file=sys.stderr)

    def wakeups(self, number, end):
        yield "initial"
        if number and self.gh:
            try:
                yield from self.listen(number, end)
            except (OSError, subprocess.SubprocessError):
                print("Event stream unavailable. Check subscription cleanup.", file=sys.stderr)
            if self.attachments:
                yield "disconnected"
        while (remaining := end - time.monotonic()) > 0:
            time.sleep(min(remaining, 60))
            yield "timer"


def check_pr(api, number, sha):
    pr = api.get(f"pulls/{number}")
    if pr["head"]["sha"] != sha or pr["base"]["ref"] != "main":
        raise RuntimeError("PR head or base changed. Reassess the candidate.")
    if pr["merged"]:
        raise RuntimeError(f"Already merged as {pr['merge_commit_sha']}. Resume on main.")
    if pr["state"] != "open" or pr["mergeable"] is False:
        raise RuntimeError("PR closed or conflicting. Inspect before continuing.")


def positive_id(value):
    return type(value) is int and value > 0


def records(data, key, label):
    """A repeated ID can conceal a missing run or job even when the count fits."""
    items = data[key]
    count = data["total_count"]
    if (not isinstance(items, list) or type(count) is not int or count != len(items)
            or not all(isinstance(item, dict) for item in items)):
        raise RuntimeError(f"Incomplete or invalid {label}")
    ids = [item.get("id") for item in items]
    if not all(map(positive_id, ids)) or len(set(ids)) != count:
        raise RuntimeError(f"Invalid or duplicate ID in {label}")
    return items


def run_url(run):
    if not positive_id(run.get("run_attempt")):
        raise RuntimeError("Invalid workflow attempt")
    return f"{WEB}/actions/runs/{run['id']}/attempts/{run['run_attempt']}"


def successful(run):
    if run["status"] != "completed":
        return False
    if run["conclusion"] != "success":
        raise RuntimeError(f"{run['path']} {run['conclusion']} {run_url(run)}")
    return True


def pr_run(api, number, sha, elapsed):
    data = api.get(f"actions/runs?event=pull_request&head_sha={sha}&per_page=100",
                   conditional=True)
    if data is None:
        return None
    runs = records(data, "workflow_runs", "PR workflow list")
    current = [r for r in runs if r["head_sha"] == sha and r["event"] == "pull_request"
               and any(p["number"] == number and p["head"]["sha"] == sha
                       and p["base"]["ref"] == "main" for p in r["pull_requests"])]
    ci = [r for r in current if r["path"] == CI]
    if len(ci) > 1:
        raise RuntimeError("Ambiguous PR CI runs")
    # Surface other workflow failures even when Required is still running.
    complete = [successful(r) for r in current]
    if not ci:
        # A fresh push may not be indexed yet. Reconcile missing associations
        # (including a closed PR) instead of waiting out the whole job budget.
        api.etag = None
        if elapsed >= 60:
            check_pr(api, number, sha)
            raise RuntimeError("Missing CI for this PR and head. Check Actions.")
    if ci and all(complete):
        return ci[0]
    return None


def main_tip(api):
    tip = api.get("git/ref/heads/main")["object"]["sha"]
    if not SHA.fullmatch(tip):
        raise RuntimeError("Invalid main tip")
    return tip


def require_ancestor(api, older, newer):
    if older != newer:
        comparison = api.get(f"compare/{older}...{newer}?per_page=1")
        if comparison["status"] != "ahead" or comparison["merge_base_commit"]["sha"] != older:
            raise RuntimeError(f"Cannot prove {newer} contains {older}")


def main_run(api, merges, sha, first):
    # A push can finish and be overtaken between reads. Keep its result,
    # including failures, even if the next push is already running.
    data = api.get(f"actions/workflows/ci.yml/runs?event=push&branch=main&head_sha={sha}",
                   conditional=True)
    if data is None:
        return sha, None
    runs = records(data, "workflow_runs", "main workflow list")
    if len(runs) > 1:
        raise RuntimeError("Ambiguous main CI runs")
    if not runs:
        # A new push can cancel CI before its own run appears in the list.
        api.etag = None
        if first:
            return sha, None
        tip = main_tip(api)
        if tip == sha:
            raise RuntimeError(f"Missing push CI for {sha}. Check Actions.")
        print(f"Main {sha} no push run listed, following {tip}", file=sys.stderr)
        return tip, None
    run = runs[0]
    if (run["event"] != "push" or run["path"] != CI or run["head_branch"] != "main"
            or run["head_sha"] != sha):
        raise RuntimeError("Unexpected main workflow")
    if run["status"] != "completed":
        return sha, None
    tip = main_tip(api)
    if run["conclusion"] == "cancelled" and tip != sha:
        api.etag = None
        print(f"Main {sha} cancelled {run_url(run)} following {tip}", file=sys.stderr)
        return tip, None
    successful(run)
    require_ancestor(api, sha, tip)
    for merge in merges:
        require_ancestor(api, merge, sha)
    return sha, run


def required(api, run):
    attempt = run_url(run)
    jobs = api.get(f"actions/runs/{run['id']}/jobs?filter=latest")
    items = records(jobs, "jobs", f"Required job list {attempt}")
    checks = [j for j in items if j["name"] == "Required"]
    if len(checks) != 1:
        raise RuntimeError(f"Missing or ambiguous Required job {attempt}")
    job = checks[0]
    if (not positive_id(job.get("run_id")) or not positive_id(job.get("run_attempt"))
            or job["run_id"] != run["id"] or job["run_attempt"] != run["run_attempt"]
            or job["head_sha"] != run["head_sha"]
            or job["status"] != "completed" or job["conclusion"] != "success"):
        raise RuntimeError(f"Invalid, stale or unsuccessful Required job {attempt}")
    # GitHub returns Actions job completion in UTC, e.g. 2026-12-18T18:49:03Z.
    stamp = job.get("completed_at")
    try:
        if datetime.strptime(stamp, "%Y-%m-%dT%H:%M:%SZ").isoformat() + "Z" != stamp:
            raise ValueError
    except (TypeError, ValueError):
        raise RuntimeError(f"Invalid Required completion time {attempt}") from None
    return job


def wait(api, number, commits, timeout):
    start = time.monotonic()
    end = start + timeout
    refresh = start
    target = commits[0] if len(commits) == 1 else main_tip(api)
    first = True
    with contextlib.closing(api.wakeups(number, end)) as wakeups:
        for reason in wakeups:
            now = time.monotonic()
            if now >= end:
                break
            if number:
                # Even a still-associated, unchanged run can belong to a PR
                # that has since moved, closed or become conflicting.
                if now >= refresh or reason in ("attach", "pr", "disconnected", "silence"):
                    check_pr(api, number, commits[0])
                    refresh = now + PR_REFRESH
                run = pr_run(api, number, commits[0], now - start)
            else:
                watched, run = main_run(api, commits, target, first)
                first = watched != target
                target = watched
            if run:
                job = required(api, run)
                if number:
                    check_pr(api, number, commits[0])
                result = (f"Required passed on {run['head_sha']} at {job['completed_at']} {run_url(run)}"
                          f"\n{WEB}/actions/runs/{run['id']}/job/{job['id']}")
                if not number and (len(commits) > 1 or target != commits[0]):
                    result += f"\nCovers main {' '.join(commits)}"
                return result

    raise RuntimeError("Timed out. Check for missing or superseded CI.")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    scope = parser.add_mutually_exclusive_group(required=True)
    scope.add_argument("--pr", type=int, help="PR number, followed by the expected head")
    scope.add_argument("--main", action="store_true", help="cover one or more confirmed squashes")
    parser.add_argument("commits", nargs="+", metavar="SHA")
    parser.add_argument("--public", action="store_true", help="use unauthenticated REST only")
    parser.add_argument("--timeout", type=int, help="wait budget in seconds (PR 1800, main 2700)")
    args = parser.parse_args()
    if args.pr is not None and (args.pr <= 0 or len(args.commits) != 1):
        parser.error("supply one positive PR number and one head SHA")
    if args.timeout is None:
        args.timeout = 1800 if args.pr else 2700
    if args.timeout <= 0 or not all(SHA.fullmatch(s) for s in args.commits):
        parser.error("supply a positive timeout and full lowercase commit SHAs")
    api = GitHub(None if args.public else shutil.which("gh") or shutil.which("gh.exe"))
    started = time.monotonic()
    target = f"{WEB}/pull/{args.pr}" if args.pr else f"{WEB}/actions/workflows/ci.yml"
    try:
        print(wait(api, args.pr, args.commits, args.timeout))
    except (RuntimeError, OSError, subprocess.SubprocessError, ValueError, KeyError,
            TypeError, KeyboardInterrupt) as error:
        reason = "Interrupted" if isinstance(error, KeyboardInterrupt) else str(error)
        print(f"Unverified. {reason}\nInspect {target} for {' '.join(args.commits)}",
              file=sys.stderr)
        return 1
    finally:
        print(f"{api.reads} API reads ({api.unchanged} unchanged), "
              f"{api.writes} subscription requests, {api.attachments} stream attachments, "
              f"{api.events} events, "
              f"{time.monotonic() - started:.1f}s", file=sys.stderr)
    return 0


if __name__ == "__main__":
    signal.signal(signal.SIGTERM, signal.default_int_handler)
    sys.exit(main())
