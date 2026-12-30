# SPDX-License-Identifier: GPL-3.0-or-later
"""Measure a bounded window of PR and main Actions runs. Never authorize delivery."""

import argparse
from collections import Counter, defaultdict
from datetime import datetime, timedelta, timezone
import json
from pathlib import Path
import re
import statistics
import subprocess
import sys

if __name__ == "__main__":
    sys.path.insert(0, str(Path(__file__).resolve().parent))

import wait_for_ci as ci

ROOT = Path(__file__).resolve().parents[2]
UTC = "%Y-%m-%dT%H:%M:%SZ"
# Timing labels only. A mode or step rename needs a new comparison, never a
# presumption that the faster job exercised the same package.
WINDOWS_STEPS = {
    "Test the controls and rebuild the profile-guided Windows player from offline source": "candidate",
    "Test the controls and rebuild the Windows player from offline source": "package check",
    "Build and test the Windows development player": "development",
    "No Windows player changes": "no player work",
}


def instant(value):
    return datetime.strptime(value, UTC).replace(tzinfo=timezone.utc)


def seconds(start, finish):
    if start and finish:
        duration = (instant(finish) - instant(start)).total_seconds()
        if duration >= 0:
            return int(duration)


def distribution(samples):
    values = [v for v in samples if v is not None]
    n = len(values)
    if not n:
        return {"n": 0}
    result = {"n": n, "p50": statistics.median(values), "max": max(values)}
    # Linear interpolation. Do not estimate a tail from fewer than 1 / (1-p) samples.
    if n >= 10:
        cuts = statistics.quantiles(values, n=100, method="inclusive")
        result["p90"] = round(cuts[89], 2)
        if n >= 20:
            result["p95"] = round(cuts[94], 2)
    return result


def ci_jobs(sha=None):
    """Inspect the workflow as data, never execute selector or PR code."""
    if sha is None:
        source = (ROOT / ci.CI).read_text(encoding="utf-8")
    else:
        source = subprocess.check_output(
            ["git", "--no-replace-objects", "cat-file", "blob", f"{sha}:{ci.CI}"],
            cwd=ROOT, text=True, encoding="utf-8", timeout=10)
    blocks = re.split(r"^  ([\w-]+):\n", source.partition("\njobs:\n")[2], flags=re.M)
    names, commands, native = {}, {}, set()
    for key, body in zip(blocks[1::2], blocks[2::2]):
        name, = re.findall(r"^    name: ([\w -]+)$", body, re.M)
        names[key] = name
        # The jobs API reports step names. Require unconditional commands
        # but allow conditional steps such as the Renovate validator to skip.
        commands[name] = set()
        for step in body.split("\n      - name: ")[1:]:
            label = step.splitlines()[0]
            if "\n        run:" in step and "\n        if:" not in step:
                commands[name].add(label)
        if not commands[name]:
            raise ValueError(f"Inspect {name} command names in ci.yml")
        if "\n    if: needs.scope.outputs.native != 'false'\n" in body:
            native.add(name)
    needs, = re.findall(r"^    needs: \[([\w, -]+)\]$", source, re.M)
    if (not native or names.get("required") != "Required"
            or "scope" not in names or names["scope"] in native
            or set(needs.split(", ")) != set(names) - {"required"}
            or len(set(names.values())) != len(names)):
        raise ValueError("Unexpected ci.yml layout; inspect the trusted workflow")
    return commands, native


def classify(row, jobs, steps, contract):
    """Report what ran. Only the workflow can authorize a reduced run."""
    expected, native = contract
    if row["run_attempt"] != 1:
        row["limit"] = "rerun"
        return

    names = {j["name"] for j in jobs}
    skipped = {j["name"] for j in jobs if j["conclusion"] == "skipped"}
    if row["path"] == ci.CI:
        if names != expected.keys() or skipped not in (set(), native) or len(jobs) != len(names):
            row["limit"] = "unexpected job set"
        else:
            row["scope"] = "reduced" if skipped else "full"
            if row["state"] == "success":
                for job in jobs:
                    if job["name"] in skipped:
                        continue
                    passed = Counter(s["name"] for s in job.get("steps") or ()
                                     if s["conclusion"] == "success")
                    if any(passed[name] != 1 for name in expected[job["name"]]):
                        row["limit"] = "missing or ambiguous CI command"
        if skipped or "limit" in row:
            row["jobs"] = {j["name"]: j["conclusion"] for j in jobs}
    elif row["path"] == ".github/workflows/windows-player.yml":
        modes = [WINDOWS_STEPS[s["name"]] for _, s in steps
                 if s["conclusion"] == "success" and s["name"] in WINDOWS_STEPS]
        if len(modes) == 1:
            row["scope"] = modes[0]
        elif row["state"] == "success":
            row["limit"] = "unclear Windows player mode"
    elif row["path"] == ".github/workflows/windows-session.yml":
        # Older sessions also tested the interface, some with a launch check or
        # the paired build. CI owns the interface tests now.
        launch = [s["conclusion"] for _, s in steps
                  if s["name"] == "Open and close the Windows development player and reject a bad shortcut"]
        labels = {s["name"] for _, s in steps if s["conclusion"] == "success"}
        if launch == ["success"]:
            row["scope"] = "development session"
        elif launch:
            row["limit"] = "incomplete or ambiguous Windows launch"
        elif "Exercise the Windows development player alongside qualification" in labels:
            row["scope"] = "session with development comparison"
        elif "No Windows session changes" in labels:
            row["scope"] = "no session work"
        elif (row["state"] == "success"
              and "Test the generated Slint UI and real control callbacks" not in labels):
            row["scope"] = "session without the interface"
        else:
            row["scope"] = "session"
    else:
        # Name the actually executed platform jobs, without copying trigger rules.
        row["scope"] = ", ".join(sorted(names - skipped))


def observe(run, jobs, contract):
    """Use all attempts for work, only first-attempt runs for latency and coverage."""
    attempt = run["run_attempt"]
    if not ci.positive_id(attempt) or any(
        not ci.positive_id(j["run_id"]) or j["run_id"] != run["id"]
        or j["head_sha"] != run["head_sha"] or not ci.positive_id(j["run_attempt"])
        or j["run_attempt"] > attempt for j in jobs
    ):
        raise ValueError(f"Inconsistent job identity for run {run['id']}")
    active = [j for j in jobs if j["conclusion"] != "skipped"]
    work = [seconds(j["started_at"], j["completed_at"]) for j in active]
    state = run["conclusion"] if run["status"] == "completed" else "pending"
    row = {k: run[k] for k in ("event", "path", "head_branch", "head_sha", "id",
                               "run_attempt", "created_at")}
    row.update(state=state, work=sum(t or 0 for t in work), untimed=work.count(None),
               head_repo=(run.get("head_repository") or {}).get("node_id"),
               same_head_prs=[(p["number"], p["base"]["ref"]) for p in run["pull_requests"]
                              if p["head"]["sha"] == run["head_sha"]],
               queue=[seconds(j["created_at"], j["started_at"]) for j in active],
               completed_at=None, scope=None)
    steps = [(j, s) for j in active if j["run_attempt"] == 1 for s in j.get("steps") or ()]
    classify(row, jobs, steps, contract)
    if attempt != 1:
        return row
    # Cancellation can supersede a run after a job has already failed.
    if state in ("failure", "cancelled"):
        # Required fails by design when a dependency is canceled.
        ignore_gate = state == "cancelled" and run["path"] == ci.CI
        failed = [(s["completed_at"], j["id"], s["name"]) for j, s in steps
                  if s["conclusion"] == "failure" and s["completed_at"]
                  and not (ignore_gate and j["name"] == "Required")]
        if failed:
            stamp, job, step = min(failed)
            ends = [j["completed_at"] for j in active]
            last = max(ends) if all(ends) else None
            row["first_failure"] = dict(job=job, step=step, seconds=seconds(run["created_at"], stamp),
                                        to_last_job=seconds(stamp, last))
    if state == "success" and "limit" not in row:
        successful = {j["id"] for j, s in steps if s["conclusion"] == "success"}
        if (not active or row["untimed"] or len(successful) != len(active)
                or any(j["status"] != "completed" for j in jobs)
                or any(j["conclusion"] != "success" for j in active)
                or any(s["conclusion"] not in ("skipped", "success") for _, s in steps)):
            row["limit"] = "incomplete job results"
        else:
            final = [j for j in active if run["path"] != ci.CI or j["name"] == "Required"]
            stamp = max(j["completed_at"] for j in final)
            if seconds(run["created_at"], stamp) is None:
                raise ValueError(f"Invalid completion for {run['id']}")
            if any(j["completed_at"] > stamp for j in active):
                row["limit"] = "Required completed before its dependencies"
            else:
                row["completed_at"] = stamp
    return row


def workflows(rows):
    by_workflow = defaultdict(list)
    for r in rows:
        by_workflow[f"{r['event']} {r['path']}"].append(r)
    for key, group in sorted(by_workflow.items()):
        success, failures = defaultdict(list), defaultdict(list)
        for r in group:
            if r["completed_at"]:
                success[r["scope"]].append(r)
            if "first_failure" in r:
                failures[r["state"]].append(r["first_failure"]["seconds"])
        yield key, {
            "runs": len(group), "outcomes": Counter(r["state"] for r in group),
            "limits": Counter(r["limit"] for r in group if "limit" in r),
            "runner_seconds": sum(r["work"] for r in group),
            "cancelled_run_seconds": sum(r["work"] for r in group if r["state"] == "cancelled"),
            "untimed_jobs": sum(r["untimed"] for r in group),
            "queue_seconds": distribution(t for r in group for t in r["queue"]),
            "success_seconds": {
                scope: distribution(seconds(r["created_at"], r["completed_at"]) for r in runs)
                for scope, runs in success.items()},
            "success_runner_seconds": {
                scope: distribution(r["work"] for r in runs) for scope, runs in success.items()},
            "first_failed_step_seconds": distribution(failures["failure"]),
            "cancelled_first_failed_step_seconds": distribution(failures["cancelled"]),
        }


def deliveries(rows, merges, history):
    """Match only descendants in the actual main chain, never by arrival order."""
    rank = {sha: i for i, sha in enumerate(history)}
    pushes = [r for r in rows if r["event"] == "push" and r["head_branch"] == "main"
              and r["path"] == ci.CI]
    counts = Counter(r["head_sha"] for r in pushes)
    green = sorted((r for r in pushes if r["completed_at"] and counts[r["head_sha"]] == 1
                    and r["head_sha"] in rank), key=lambda r: r["completed_at"])
    for pr in merges:
        merged, squash = pr["mergedAt"], pr["mergeCommit"]["oid"]
        result = dict(pr=pr["number"], squash=squash, merged_at=merged,
                      lead=seconds(pr["createdAt"], merged), coverage="pending")
        for r in green:
            if (squash in rank and rank[r["head_sha"]] <= rank[squash]
                    and r["completed_at"] >= merged):
                result.update(coverage="exact" if r["head_sha"] == squash else "descendant",
                              tested=r["head_sha"], run=r["id"], delay=seconds(merged, r["completed_at"]))
                break
        else:
            result["reason"] = ("outside local main history" if squash not in rank else
                                "no unambiguous covering success in sample")
        # A deleted or reused branch can have no association or a newer head's
        # PR. Keep this proxy separate from historical verification.
        repo = (pr.get("headRepository") or {}).get("id")
        batch = [r for r in rows if r["event"] == "pull_request" and
                 r["head_sha"] == pr["headRefOid"] and r["head_branch"] == pr["headRefName"]
                 and pr["createdAt"] <= r["created_at"] <= merged]
        paths = {r["path"] for r in batch}
        if (repo and ci.CI in paths and len(batch) == len(paths)
                and all(r["head_repo"] == repo for r in batch)
                and all(not r["same_head_prs"] or r["same_head_prs"] == [(pr["number"], "main")]
                        for r in batch)
                and all(r["completed_at"] and r["completed_at"] <= merged for r in batch)):
            finish = max(r["completed_at"] for r in batch)
            result.update(observed=seconds(min(r["created_at"] for r in batch), finish),
                          cohort=sorted(r["scope"] for r in batch),
                          linked=all(r["same_head_prs"] for r in batch),
                          residual=seconds(finish, merged))
        yield result


def summary(rows, merges, history):
    deliveries_seen = list(deliveries(rows, merges, history))
    return {
        "main_tip": history[0],
        "workflows": dict(workflows(rows)),
        "inspect": [{k: v for k, v in r.items() if k != "queue"} for r in rows
                    if r["scope"] == "reduced" or
                    r["state"] not in ("success", "cancelled") or "first_failure" in r or "limit" in r],
        "main_coverage": Counter(d["coverage"] for d in deliveries_seen),
        "merge_seconds": {key: distribution(d.get(key) for d in deliveries_seen)
                          for key in ("lead", "observed", "residual", "delay")},
        "merges": deliveries_seen,
    }


def read_runs(api, event, window):
    items, count = [], None
    path = f"actions/runs?event={event}&created={window}&per_page=100"
    for page in range(1, 11):
        batch = api.get(f"{path}&page={page}")
        if count is None:
            count = batch["total_count"]
        if count >= 1000 or count != batch["total_count"]:
            raise ValueError("Run list too large or changing; narrow the time window")
        items.extend(batch["workflow_runs"])
        if len(items) >= count or not batch["workflow_runs"]:
            break
    return ci.records(dict(total_count=count, workflow_runs=items), "workflow_runs", "Actions runs")


def read_merges(api, window):
    """Read PRs merged into main in the window, newest update first."""
    start, end = window.split("..")
    seen, merges = set(), []
    for page in range(1, 101):
        batch = api.get("pulls?state=closed&base=main&sort=updated&direction=desc"
                        f"&per_page=100&page={page}")
        for pr in batch:
            # An update while paging moves a PR forward and repeats another.
            if pr["number"] in seen:
                raise ValueError("PR list changed while reading; retry")
            seen.add(pr["number"])
            if start <= (pr["merged_at"] or "") <= end:
                head = pr["head"]
                merges.append(dict(
                    number=pr["number"], createdAt=pr["created_at"], mergedAt=pr["merged_at"],
                    headRefName=head["ref"], headRefOid=head["sha"],
                    headRepository=head["repo"] and dict(id=head["repo"]["node_id"]),
                    mergeCommit=dict(oid=pr["merge_commit_sha"])))
        # A merge also updates the PR, so older updates cannot be in the window.
        if len(batch) < 100 or batch[-1]["updated_at"] < start:
            return merges
    raise ValueError("Too many PRs; choose a later window")


def collect(api, window, main_only=False):
    tip = ci.main_tip(api)
    history = subprocess.check_output(
        ["git", "--no-replace-objects", "rev-list", "--first-parent", tip],
        cwd=ROOT, text=True, timeout=30).splitlines()
    merges = read_merges(api, window)
    checkout, integrated = ci_jobs(), set(history)
    rows = []
    events = ["push&branch=main"] if main_only else ["pull_request", "push&branch=main"]
    for event in events:
        for r in read_runs(api, event, window):
            if (r["repository"]["full_name"] != ci.REPO or not ci.SHA.fullmatch(r["head_sha"])
                    or r["event"] != event.split("&")[0]
                    or r["event"] == "push" and r["head_branch"] != "main"):
                raise ValueError(f"Unexpected run {r['id']}")
            jobs = api.get(f"actions/runs/{r['id']}/jobs?filter=all&per_page=100")
            # The accepted push may predate today's required steps. Use only
            # a verified first-parent revision. A PR cannot set its own scope.
            contract = checkout
            if r["path"] == ci.CI and r["event"] == "push" and r["head_sha"] in integrated:
                contract = ci_jobs(r["head_sha"])
            rows.append(observe(r, ci.records(jobs, "jobs", f"jobs for {r['id']}"), contract))
    return summary(rows, merges, history)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("start", help="inclusive UTC start, YYYY-MM-DD or YYYY-MM-DDThh:mm:ssZ")
    parser.add_argument("end", help="exclusive UTC end, same format")
    parser.add_argument("--main", action="store_true", help="only main pushes and merged PRs")
    args = parser.parse_args()
    try:
        start, end = (instant(v + "T00:00:00Z" if len(v) == 10 else v)
                      for v in (args.start, args.end))
        if end <= start:
            raise ValueError("End must be after start")
        window = start.strftime(UTC) + ".." + (end - timedelta(seconds=1)).strftime(UTC)
        api = ci.GitHub("gh")
        observed = datetime.now(timezone.utc).strftime(UTC)
        result = collect(api, window, args.main)
        print(json.dumps(dict(window=window, read_started_at=observed, main_only=args.main,
                              rest_reads=api.reads, **result), indent=2))
    except (KeyError, ValueError, TypeError, RuntimeError, OSError, subprocess.SubprocessError) as error:
        parser.error(f"Incomplete metrics: {error}")


if __name__ == "__main__":
    main()
