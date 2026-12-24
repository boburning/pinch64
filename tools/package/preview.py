#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Find or request a published Pinch64 preview containing a merged commit."""

import argparse
import json
from pathlib import Path
import re
import subprocess
import sys
import time
import uuid

sys.path.insert(0, str(Path(__file__).resolve().parent))
sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "ci"))
import release
import wait_for_ci as ci

WORKFLOW = "actions/workflows/release.yml"


def suitable(minimum, publisher=None):
    tags = release.published_tags()
    for item in release.published(release.gh_pages("releases?per_page=100"), tags):
        if publisher and item["publisher"] != publisher:
            continue
        if release.covers(item["source"], minimum):
            return item


def main_release(run):
    return (run["path"] == ".github/workflows/release.yml" and run["head_branch"] == "main"
            and run["event"] in ("schedule", "workflow_dispatch"))


def find_run(api, request_id=None):
    runs = api.get(f"{WORKFLOW}/runs?branch=main&per_page=100")["workflow_runs"]
    if request_id:
        matches = [r for r in runs if main_release(r) and r["event"] == "workflow_dispatch"
                   and r["display_title"] == f"Preview {request_id}"]
        if len(matches) > 1:
            raise RuntimeError("ambiguous request ID; inspect Release runs")
        return matches[0] if matches else None
    active = [r for r in runs if main_release(r) and r["status"] != "completed"]
    return min(active, key=lambda r: (r["status"] != "in_progress", r["id"]), default=None)


def dispatch(api, state):
    # One POST only. The unique title also works on hosts returning no run ID.
    result = api.command(f"repos/{ci.REPO}/{WORKFLOW}/dispatches", "-f", "ref=main",
                         "-F", "return_run_details=true", "-f", f"inputs[minimum]={state['minimum']}",
                         "-f", f"inputs[request_id]={state['request_id']}",
                         "-f", f"inputs[rebuild]={str(state['rebuild']).lower()}")
    header, _, body = result.stdout.partition("\n\n")
    if result.returncode:
        raise RuntimeError(f"dispatch {header.splitlines()[:1]} (check Actions write and main inputs)")
    return json.loads(body)["workflow_run_id"] if body.strip() else None


def save(path, state):
    # Never remove a pending intent, including when a process dies during POST.
    temp = path.with_name(path.name + "." + uuid.uuid4().hex)
    temp.write_text(json.dumps(state))
    temp.replace(path)


def follow(api, state, path, end, evidence):
    if "id" in state:
        evidence["run"] = ci.run_url(state)
    if "request_id" in state:
        evidence["request_id"] = state["request_id"]
    for _ in api.wakeups(None, end):
        if time.monotonic() >= end:
            break
        if "id" not in state:
            match = find_run(api, state["request_id"])
            if not match:
                continue
            state.update(id=match["id"], run_attempt=1)
            save(path, state)
        url = ci.run_url(state)
        evidence["run"] = url
        endpoint = f"actions/runs/{state['id']}/attempts/{state['run_attempt']}"
        run = api.get(endpoint, conditional=True)
        if run is None:
            continue
        request_id = state.get("request_id")
        if (not main_release(run) or ci.run_url(run) != url or
                (request_id and run["event"] != "workflow_dispatch")):
            raise RuntimeError("unexpected release attempt; inspect request state")
        if request_id and run["display_title"] != f"Preview {request_id}":
            # GitHub can return the workflow name before evaluating run-name.
            # Wait on this exact dispatch without accepting the placeholder.
            if run["status"] == "queued" and run["display_title"] == "Release":
                continue
            raise RuntimeError("unexpected release attempt; inspect request state")
        evidence["workflow_sha"] = run["head_sha"]
        if run["status"] != "completed":
            continue
        evidence["conclusion"] = run["conclusion"]
        jobs = api.get(endpoint + "/jobs?per_page=100")["jobs"]
        steps = {s["name"] for job in jobs for s in job.get("steps", []) if s["conclusion"] == "success"}
        for job in jobs:
            match = re.fullmatch(r"Publish (v\S+) from ([0-9a-f]{40})", job["name"])
            if match:
                evidence["qualified_sha"] = match[2]
                if job.get("conclusion") != "skipped":
                    evidence["planned_tag"] = match[1]
        item = suitable(state["minimum"], url if state["rebuild"] else None)
        if item:
            if item["publisher"] == url:
                if (item["tag"], item["source"]) != (evidence.get("planned_tag"), evidence.get("qualified_sha")):
                    return dict(outcome="failed", reason="publisher and selected source disagree")
                return dict(item, outcome="published")
            return dict(item, outcome="reused")
        if "Preview eligibility blocked" in steps:
            return dict(outcome="blocked", reason="inspect plan gates and main push Required for minimum")
        if run["conclusion"] != "success":
            return dict(outcome="failed", reason="inspect exact attempt and any superseding Release")
        if "qualified_sha" in evidence and not release.contains(evidence["qualified_sha"], state["minimum"]):
            return dict(outcome="blocked", reason="adopted candidate predates minimum; request a fresh plan")
        if "planned_tag" in evidence or "Reused published preview" in steps:
            return dict(outcome="failed", reason="no complete matching publication; inspect tag, source and assets")
        return dict(outcome="skipped", reason="no suitable publication; inspect plan and compatible main CI")
    return dict(outcome="timeout", reason="resume with the same state file; do not dispatch again")


def request(api, minimum, path, rebuild, end, evidence):
    try:
        release.validate_minimum(minimum)
    except release.Failure as error:
        return dict(outcome="blocked", reason=str(error))
    if path and path.exists():
        state = json.loads(path.read_text())
        if "id" in state and not (ci.positive_id(state["id"]) and ci.positive_id(state["run_attempt"])):
            raise RuntimeError("invalid saved run identity")
        if (state["minimum"], state["rebuild"]) != (minimum, rebuild):
            raise RuntimeError("state belongs to a different request")
    else:
        if not rebuild:
            item = suitable(minimum)
            if item:
                return dict(item, outcome="reused")
        run = find_run(api)
        if not path or (run and rebuild):
            if run:
                return dict(outcome="active", run=ci.run_url(run), workflow_sha=run["head_sha"],
                            reason="candidate not yet verified; reconcile after completion")
            return dict(outcome="missing", reason="no suitable published preview or active main release")
        state = dict(minimum=minimum, rebuild=rebuild)
        if run:
            state.update(id=run["id"], run_attempt=run["run_attempt"])
        else:
            state.update(request_id=uuid.uuid4().hex)
        if time.monotonic() >= end:
            raise TimeoutError("deadline before dispatch")
        with path.open("x") as stream:
            json.dump(state, stream)
        if not run:
            try:
                number = dispatch(api, state)
            except (RuntimeError, TimeoutError, subprocess.TimeoutExpired, ValueError, KeyError) as error:
                evidence["dispatch_error"] = str(error)
                match = find_run(api, state["request_id"])
                if not match:
                    return dict(outcome="uncertain", request_id=state["request_id"],
                                reason="inspect Release by request ID, then resume same state")
                number = match["id"]
            if number:
                state.update(id=number, run_attempt=1)
                save(path, state)
    print(f"Following {ci.run_url(state) if 'id' in state else state['request_id']}", file=sys.stderr)
    return follow(api, state, path, end, evidence)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("minimum", help="full SHA on main")
    parser.add_argument("--state", type=Path, help="request and wait, resuming this private file if present")
    parser.add_argument("--rebuild", action="store_true")
    parser.add_argument("--timeout", type=int, default=5400, help="wait budget in seconds")
    parser.add_argument("--json", action="store_true")
    args = parser.parse_args()
    if args.timeout <= 0 or (args.rebuild and not args.state):
        parser.error("use a positive timeout and supply --state for rebuild")
    result = {"minimum": args.minimum}
    try:
        result.update(request(ci.GitHub("gh"), args.minimum, args.state, args.rebuild,
                              time.monotonic() + args.timeout, result))
    except (OSError, ValueError, KeyError, TypeError, RuntimeError, release.Failure,
            subprocess.SubprocessError, KeyboardInterrupt) as error:
        result.update(outcome="timeout" if isinstance(error, TimeoutError) else "failed",
                      reason=str(error) or "interrupted; resume the same state")
    if args.json:
        print(json.dumps(result))
    else:
        for key, value in result.items():
            if value is not None:
                print(f"{key}={value}")
    return 0 if result["outcome"] in ("reused", "published") else 1


if __name__ == "__main__":
    sys.exit(main())
