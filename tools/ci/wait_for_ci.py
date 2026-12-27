# SPDX-License-Identifier: GPL-3.0-or-later
"""Wait for Pinch64 CI. Never approve, merge, retry a run or change a PR."""

import argparse
import contextlib
from datetime import datetime
import json
import os
from pathlib import Path
import queue
import re
import shutil
import signal
import subprocess
import sys
import threading
import time
import unicodedata
import urllib.error
import urllib.request

if __name__ == "__main__":
    sys.path.insert(0, str(Path(__file__).resolve().parent))

import pr_workflows

REPO = "boburning/pinch64"
WEB = f"https://github.com/{REPO}"
CI = ".github/workflows/ci.yml"
EVENTS = ("check_suite.status.changed", "head.changed", "state.changed", "merge_conflict")
SHA = re.compile("[0-9a-f]{40}")
JOB_REFRESH = 40  # Allow time for several bounded reads before the next minute.
PR_REFRESH = 300  # seconds, independent of whether the Actions list changed


class GitHub:
    """Use gh's existing access, or public reads without credentials."""

    def __init__(self, gh):
        self.gh = gh
        self.deadline = None
        self.reads = self.unchanged = self.attachments = self.events = self.writes = 0
        # A workflow list can be unchanged while its individual steps finish.
        self.etags = {}

    def command(self, *args, timeout=20):
        return subprocess.run(
            [self.gh, "api", "--hostname", "github.com", "--include", *args],
            capture_output=True, timeout=timeout, text=True, encoding="utf-8",
            env=dict(os.environ, GH_PROMPT_DISABLED="1", GH_NO_UPDATE_NOTIFIER="1"),
        )

    def remaining(self):
        if self.deadline is None:
            return 20
        remaining = self.deadline - time.monotonic()
        if remaining <= 0:
            raise TimeoutError("CI watch deadline reached")
        return min(20, remaining)

    def get(self, path, conditional=False):
        timeout = self.remaining()
        self.reads += 1
        endpoint = f"repos/{REPO}/{path}"
        tag = self.etags.get(path) if conditional else None
        if self.gh:
            headers = ["-H", f"If-None-Match: {tag}"] if tag else []
            result = self.command(endpoint, *headers, timeout=timeout)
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
                with urllib.request.urlopen(request, timeout=timeout) as response:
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
            self.etags[path] = etag
        return json.loads(body)

    def listen(self, number, end):
        """Reconcile on attachment, including reconnects without replay."""
        if subprocess.run(
            [self.gh, "event", "listen", "--help"], capture_output=True,
            timeout=min(10, self.remaining()),
        ).returncode:
            return

        # 200 means reused, 201 means ours. Do not remove a shared subscription.
        fields = [f"event_types[]=com.github.pull_request.{kind}.v1" for kind in EVENTS]
        self.writes += 1
        result = self.command(
            "event-subscriptions", "-X", "POST", "-f", f"resource_url={WEB}/pull/{number}",
            *(arg for field in fields for arg in ("-f", field)), "--jq", ".id",
            timeout=self.remaining(),
        )
        head, _, sub = result.stdout.partition("\n\n")
        sub = sub.strip()
        if result.returncode or not re.fullmatch(r"[A-Za-z0-9_-]+", sub):
            return
        messages = queue.SimpleQueue()
        try:
            if time.monotonic() >= end:
                return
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
                        delay = 15 if msg == "check" else JOB_REFRESH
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
        if number and self.gh and time.monotonic() < end:
            try:
                yield from self.listen(number, end)
            except (OSError, subprocess.SubprocessError):
                print("Event stream unavailable. Check subscription cleanup.", file=sys.stderr)
            if self.attachments:
                yield "disconnected"
        while (remaining := end - time.monotonic()) > 0:
            time.sleep(min(remaining, JOB_REFRESH))
            yield "timer"


def check_pr(api, number, sha):
    pr = api.get(f"pulls/{number}")
    if (pr["number"] != number or pr["base"]["repo"]["full_name"] != REPO
            or pr["head"]["sha"] != sha or pr["base"]["ref"] != "main"):
        raise RuntimeError("PR head or base changed. Reassess the candidate.")
    if pr["merged"]:
        raise RuntimeError(f"Already merged as {pr['merge_commit_sha']}. Resume on main.")
    if pr["state"] != "open" or pr["mergeable"] is False:
        raise RuntimeError("PR closed or conflicting. Inspect before continuing.")
    return pr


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
        raise RuntimeError(f"{run['head_sha']} {run['path']} {run['conclusion']} {run_url(run)}")
    return True


def associated(run, number, sha):
    return (run["head_sha"] == sha and run["event"] == "pull_request"
            and any(p["number"] == number and p["head"]["sha"] == sha
                    and p["base"]["ref"] == "main" for p in run["pull_requests"]))


def attempt_jobs(api, run, *, conditional=False):
    attempt = run_url(run)
    path = f"actions/runs/{run['id']}"
    # Re-read the latest platform jobs before success so a retry cannot reuse
    # a previous attempt's green result.
    query = (f"/attempts/{run['run_attempt']}/jobs?per_page=100" if conditional
             else "/jobs?filter=latest&per_page=100")
    data = api.get(path + query, conditional=conditional)
    if data is None and conditional:
        return []
    items = records(data, "jobs", f"jobs for {attempt}")
    if any(not positive_id(j.get("run_id")) or not positive_id(j.get("run_attempt"))
           or j["run_id"] != run["id"] or j["run_attempt"] != run["run_attempt"]
           or j["head_sha"] != run["head_sha"] for j in items):
        raise RuntimeError(f"Stale or unrelated job on {attempt}")
    return items


def failure(job):
    for step in job.get("steps", []):
        if step["conclusion"] in ("failure", "timed_out"):
            return f"step {step['number']} {step['name']!r} {step['conclusion']}"
    if job["conclusion"] in ("failure", "timed_out"):
        return f"job {job['conclusion']}"
    return None


class Progress:
    """Early failure can stop the watch. Only the final verifier can return success."""

    def __init__(self, api, number, expected, seen=None):
        self.api = api
        self.number = number
        self.expected = set(expected)
        self.runs = []
        self.last = ""
        self.seen = {} if seen is None else seen

    def remember(self, run):
        """Keep run identity and attempt across tip changes and racing reads."""
        run_url(run)
        key = (run["head_sha"], run["path"])
        prior = self.seen.get(key)
        if any(k != key and r["id"] == run["id"] for k, r in self.seen.items()):
            raise RuntimeError(f"Conflicting workflow identity {run_url(run)}")
        if prior:
            terminal = prior["status"] == "completed" and prior["run_attempt"] == run["run_attempt"]
            if (prior["id"] != run["id"] or prior["run_attempt"] > run["run_attempt"]
                    or (terminal and (run["status"] != "completed" or prior["conclusion"] != run["conclusion"]))):
                raise RuntimeError(f"Changed or stale workflow for {key} {run_url(run)}")
        self.seen[key] = run

    def observe(self, runs=None):
        """False invalidates the entire snapshot, including terminal conclusions."""
        if runs is not None:
            for run in runs:
                self.remember(run)
            self.runs = runs
        for run in self.runs:
            if run["status"] in ("queued", "waiting", "pending") or run["conclusion"] in (
                "success", "cancelled", "skipped",
            ):
                continue
            for job in attempt_jobs(self.api, run, conditional=True):
                problem = failure(job)
                if not problem or (job["name"] == "Required" and run["status"] != "completed"):
                    # Required can fail while GitHub is cancelling a superseded push.
                    continue
                # A supersession or rerun can race the attempt-specific read.
                current = self.api.get(f"actions/runs/{run['id']}")
                keys = ("id", "path", "event", "head_sha")
                if any(current[k] != run[k] for k in keys):
                    raise RuntimeError("Workflow identity changed during failure inspection")
                self.remember(current)
                if (current["run_attempt"] != run["run_attempt"]
                        or current["conclusion"] in ("cancelled", "success")):
                    self.api.etags.clear()
                    self.runs = []
                    return False
                if self.number:
                    check_pr(self.api, self.number, run["head_sha"])
                    if not associated(current, self.number, run["head_sha"]):
                        raise RuntimeError("PR association changed during failure inspection")
                elif current["head_branch"] != "main":
                    raise RuntimeError("Main branch changed during failure inspection")
                raise RuntimeError(
                    f"Observed failure on {run['head_sha']} {run['path']} {run_url(run)}\n"
                    f"{job['name']!r}, {problem} {WEB}/actions/runs/{run['id']}/job/{job['id']}\n"
                    "Inspect the failed attempt. This watch never cancels other work."
                )
        return True

    def pending(self, missing):
        waiting = [f"{r['path']} {run_url(r)}" for r in self.runs if r["status"] != "completed"]
        waiting.extend(f"{name} (not listed)" for name in missing)
        message = ", ".join(sorted(waiting))
        if message and message != self.last:
            print(f"Pending: {message}", file=sys.stderr, flush=True)
        self.last = message

    def platform_results(self):
        results = []
        for run in self.runs:
            if run["path"] == CI:
                continue
            jobs = attempt_jobs(self.api, run)
            if (len(jobs) != 1 or jobs[0]["status"] != "completed"
                    or jobs[0]["conclusion"] != "success" or failure(jobs[0])):
                raise RuntimeError(f"Missing or unsuccessful platform jobs {run_url(run)}")
            passed = [s["name"] for s in jobs[0]["steps"] if s["conclusion"] == "success"]
            for command in sorted(pr_workflows.commands(run["path"])):
                if passed.count(command) != 1:
                    raise RuntimeError(f"Missing or ambiguous passing step {command!r} {run_url(run)}")
            results.append(f"{run['path']} passed {run_url(run)}")
        return results


def pr_run(api, number, sha, elapsed, progress=None):
    data = api.get(f"actions/runs?event=pull_request&head_sha={sha}&per_page=100",
                   conditional=True)
    if data is None:
        if progress:
            progress.observe()
        return None
    runs = records(data, "workflow_runs", "PR workflow list")
    current = [r for r in runs if associated(r, number, sha)]
    paths = {r["path"] for r in current}
    if len(paths) != len(current):
        raise RuntimeError("Ambiguous PR workflow runs")
    if progress:
        if any(r["head_sha"] == sha and not r["pull_requests"] for r in runs):
            check_pr(api, number, sha)
            raise RuntimeError("Unconfirmed PR workflow association. Check Actions.")
        # Once observed, an attached platform check cannot disappear into a pass.
        progress.expected.update(paths)
        if not progress.observe(current):
            return None
    complete = [successful(r) for r in current]
    missing = ({CI} | (progress.expected if progress else set())) - paths
    if progress:
        progress.pending(missing)
    if missing:
        api.etags = {}
        if elapsed >= 60:
            check_pr(api, number, sha)
            raise RuntimeError(f"Missing CI for this PR and head: {', '.join(sorted(missing))}")
    elif all(complete):
        return next(r for r in current if r["path"] == CI)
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


def push_runs(api, sha, *, conditional):
    data = api.get(f"actions/workflows/ci.yml/runs?event=push&branch=main&head_sha={sha}",
                   conditional=conditional)
    if data is None:
        return None
    runs = records(data, "workflow_runs", "main workflow list")
    if len(runs) > 1:
        raise RuntimeError("Ambiguous main CI runs")
    for run in runs:
        if (run["event"] != "push" or run["path"] != CI or run["head_branch"] != "main"
                or run["head_sha"] != sha):
            raise RuntimeError("Unexpected main workflow")
    return runs


def group_settled(api, commits, target, progress, final):
    """Surface other named pushes' failures. Only the covering push can pass."""
    current = []
    for sha in dict.fromkeys(commits):
        if sha == target:
            continue
        previous = progress.seen.get((sha, CI))
        runs = push_runs(api, sha, conditional=bool(previous) and not final)
        if runs is None:
            current.append(previous)
        elif not runs and previous:
            raise RuntimeError(f"Missing previously observed main CI for {sha}")
        else:
            current.extend(runs)
    if not progress.observe(current):
        return False
    progress.pending(())
    for run in current:
        if run["status"] == "completed" and run["conclusion"] != "cancelled":
            successful(run)
    return all(r["status"] == "completed" for r in current)


def main_run(api, merges, sha, first, progress=None):
    # A push can finish and be overtaken between reads. Keep its result,
    # including failures, even if the next push is already running.
    runs = push_runs(api, sha, conditional=True)
    if runs is None:
        if progress:
            progress.observe()
        return sha, None
    if not runs:
        if progress:
            if (sha, CI) in progress.seen:
                raise RuntimeError(f"Missing previously observed main CI for {sha}")
            progress.runs = []
            progress.pending({f"main CI for {sha}"})
        # A new push can cancel CI before its own run appears in the list.
        api.etags = {}
        if first:
            return sha, None
        tip = main_tip(api)
        if tip == sha:
            raise RuntimeError(f"Missing push CI for {sha}. Check Actions.")
        print(f"Main {sha} no push run listed, following {tip}", file=sys.stderr)
        return tip, None
    run = runs[0]
    if progress and not progress.observe([run]):
        return sha, None
    if progress:
        progress.pending(())
    if run["status"] != "completed":
        return sha, None
    tip = main_tip(api)
    if run["conclusion"] == "cancelled" and tip != sha:
        api.etags = {}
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


def squash_message(pr):
    """Capture metadata as data for an optional, separately authorized merge."""
    title, body = pr["title"], pr["body"]
    if (not isinstance(title, str) or not title.strip() or title != title.strip()
            or any(unicodedata.category(c) in ("Cc", "Zl", "Zp") for c in title)):
        raise RuntimeError("Use a nonempty, single-line PR title without surrounding whitespace or controls")
    if (not positive_id(pr["number"]) or not SHA.fullmatch(pr["head"]["sha"])
            or pr["draft"] or (body is not None and not isinstance(body, str))):
        raise RuntimeError("Cannot capture a merge message from draft or invalid PR metadata")
    return dict(sha=pr["head"]["sha"], merge_method="squash",
                commit_title=f"{title} (#{pr['number']})", commit_message=body or "")


def wait(api, number, commits, timeout, merge_message=None):
    if merge_message is not None and not number:
        raise ValueError("A merge message requires a PR")
    start = time.monotonic()
    api.deadline = start + timeout if timeout is not None else None
    expected = {}
    if number:
        pr = check_pr(api, number, commits[0])
        paths = pr_workflows.changed_paths(api, number, pr["changed_files"])
        expected = pr_workflows.selected(paths)
        if CI not in expected:
            raise RuntimeError("Missing CI trigger in the trusted checkout")
    if timeout is None:
        timeout = (max(expected.values()) + 10) * 60 if number else 2700
    progress = Progress(api, number, expected)
    others = Progress(api, None, (CI,), progress.seen) if len(commits) > 1 else None
    end = api.deadline = start + timeout
    refresh = start + PR_REFRESH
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
                if now + JOB_REFRESH >= refresh or reason in ("attach", "pr", "disconnected"):
                    check_pr(api, number, commits[0])
                    refresh = now + PR_REFRESH
                run = pr_run(api, number, commits[0], now - start, progress)
            else:
                watched, run = main_run(api, commits, target, first, progress)
                if others:
                    settled = group_settled(api, commits, target, others, bool(run))
                    if run and not settled:
                        # Recheck the covering push after other named attempts settle.
                        api.etags.clear()
                        run = None
                first = watched != target
                target = watched
            if run:
                job = required(api, run)
                platforms = progress.platform_results()
                if number:
                    pr = check_pr(api, number, commits[0])
                result = (f"Required passed on {run['head_sha']} at {job['completed_at']} {run_url(run)}"
                          f"\n{WEB}/actions/runs/{run['id']}/job/{job['id']}")
                if platforms:
                    result += "\n" + "\n".join(platforms)
                if not number and (len(commits) > 1 or target != commits[0]):
                    result += f"\nCovers main {' '.join(commits)}"
                if time.monotonic() < end:
                    if merge_message is not None:
                        payload = json.dumps(squash_message(pr), ensure_ascii=True, indent=2) + "\n"
                        with open(merge_message, "x", encoding="utf-8", newline="\n") as output:
                            output.write(payload)
                        result += f"\nReview squash message in {merge_message}; no merge performed."
                    return result
                break

    pending = ", ".join(filter(None, [progress.last, others and others.last]))
    raise RuntimeError(f"Timed out after {timeout}s. Pending: {pending or target}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    scope = parser.add_mutually_exclusive_group(required=True)
    scope.add_argument("--pr", type=int, help="PR number, followed by the expected head")
    scope.add_argument("--main", action="store_true", help="cover one or more confirmed squashes")
    parser.add_argument("commits", nargs="+", metavar="SHA")
    parser.add_argument("--public", action="store_true", help="use unauthenticated REST only")
    parser.add_argument("--timeout", type=int, help="seconds (default: longest selected PR job + 10 minutes, main 2700)")
    parser.add_argument("--merge-message", type=Path, metavar="FILE",
                        help="capture final PR title/body as merge API JSON in a new file; never merge")
    args = parser.parse_args()
    if args.pr is not None and (args.pr <= 0 or len(args.commits) != 1):
        parser.error("supply one positive PR number and one head SHA")
    if (args.timeout is not None and args.timeout <= 0) or not all(SHA.fullmatch(s) for s in args.commits):
        parser.error("supply a positive timeout and full lowercase commit SHAs")
    if args.merge_message is not None and (args.pr is None or args.merge_message.exists()):
        parser.error("--merge-message needs a PR and a new file path")
    api = GitHub(None if args.public else shutil.which("gh") or shutil.which("gh.exe"))
    started = time.monotonic()
    target = f"{WEB}/pull/{args.pr}" if args.pr else f"{WEB}/actions/workflows/ci.yml"
    try:
        print(wait(api, args.pr, args.commits, args.timeout, args.merge_message))
    except (RuntimeError, OSError, subprocess.SubprocessError, ValueError, KeyError,
            TypeError, KeyboardInterrupt) as error:
        reason = "Interrupted" if isinstance(error, KeyboardInterrupt) else str(error)
        scope = f"--pr {args.pr}" if args.pr else "--main"
        public = " --public" if args.public else ""
        budget = f" --timeout {args.timeout}" if args.timeout else ""
        resume = (f"python3 -I tools/ci/wait_for_ci.py {scope} "
                  f"{' '.join(args.commits)}{public}{budget}")
        if args.merge_message is not None:
            # Paths may contain shell syntax. Preserve the argument data rather
            # than guessing quoting rules for POSIX shells, cmd or PowerShell.
            argv = ["python3", "-I", "tools/ci/wait_for_ci.py", "--pr", str(args.pr), *args.commits]
            if args.public:
                argv.append("--public")
            if args.timeout is not None:
                argv.extend(["--timeout", str(args.timeout)])
            argv.extend(["--merge-message", str(args.merge_message)])
            resume = "argument vector (JSON): " + json.dumps(argv, ensure_ascii=True)
        print(f"Unverified. {reason}\nInspect {target} for {' '.join(args.commits)}\n"
              f"Resume after reconciling: {resume}", file=sys.stderr)
        if args.merge_message is not None:
            print("No message export is confirmed. If the destination exists, inspect it and "
                  "choose a new path; never overwrite or reuse an unconfirmed file. "
                  "Pass the JSON argument values using your shell's quoting rules.", file=sys.stderr)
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
