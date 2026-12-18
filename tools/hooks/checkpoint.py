# SPDX-License-Identifier: GPL-3.0-or-later
"""One record per session and checkout. No transcript or prompt access."""
import json
import math
import os
import re
import time

from common import digest, git, locked, private, read, save

FIELDS = {"issue", "pr", "objective", "acceptance", "resources", "hypothesis",
          "rejected", "findings", "next"}


def candidate(repo):
    # Track index object IDs, tracked edits and untracked metadata without
    # opening untracked media or exporting file contents.
    raw = git("status", "--porcelain=v2", "-z", "--branch", "--no-renames",
              "-uall", cwd=repo.root, timeout=2)
    stats = bytearray(raw)
    for line in raw.split(b"\0"):
        if line.startswith((b"1 ", b"u ", b"? ")):
            path = line.split(b" ", {49: 8, 117: 10, 63: 1}[line[0]])[-1]
            try:
                info = (repo.root / os.fsdecode(path)).lstat()
                stats.extend(str((info.st_size, info.st_mtime_ns, info.st_ctime_ns)).encode())
            except FileNotFoundError:
                stats.extend(b"deleted")
    return digest(stats)


KINDS = {"negative control", "diagnostic", "rustfmt", "test", "clippy", "unittest",
         "skills", "CI wait"}
HINTS = {"edit", "runner", "direct", "failure", "interruption", "negative control"}
EVENTS = {"Interrupt", "SessionEnd", "PreCompact", "PostCompact"}


def validate_notes(notes):
    if (not isinstance(notes, dict) or notes.keys() - FIELDS or
            len(json.dumps(notes)) > 1400 or
            not all(isinstance(value, str) for value in notes.values())):
        raise ValueError("Expected short JSON string fields")


def fingerprint(value):
    return isinstance(value, str) and re.fullmatch("[0-9a-f]{64}", value)


def timestamp(value):
    return type(value) in (float, int) and 0 <= value < 1e12 and math.isfinite(value)


def load(path):
    """Read only the fields we own. Never import old command-keyed verdicts."""
    if path.exists() and path.stat().st_size > 256 * 1024:
        raise ValueError("Oversized checkpoint")
    data = read(path)
    if not isinstance(data, dict):
        raise ValueError("Invalid checkpoint")
    obj = {}
    if "notes" in data:
        validate_notes(data["notes"])
        obj["notes"] = data["notes"]
    for key in ("candidate", "compact_candidate"):
        if key in data:
            if not fingerprint(data[key]):
                raise ValueError("Invalid candidate fingerprint")
            obj[key] = data[key]
    for key, allowed in (("last_event", EVENTS), ("cancelled", ("Interrupt", "SessionEnd"))):
        if key in data:
            if not isinstance(data[key], str) or data[key] not in allowed:
                raise ValueError("Invalid lifecycle marker")
            obj[key] = data[key]
    if obj.get("last_event") in ("Interrupt", "SessionEnd"):
        obj["cancelled"] = obj["last_event"]
    if "retired" in data and type(data["retired"]) is not bool:
        raise ValueError("Invalid retirement marker")
    if data.get("checks") or data.get("wrappers") or data.get("retired"):
        obj["retired"] = True
    activity = data.get("activity", [])
    runs = data.get("runs", {})
    if not isinstance(activity, list) or len(activity) > 48 or not isinstance(runs, dict):
        raise ValueError("Invalid checkpoint structure")
    for item in activity:
        if (not isinstance(item, list) or not item or not fingerprint(item[0])
                or not all(isinstance(flag, str) and flag in HINTS for flag in item[1:])):
            raise ValueError("Invalid activity")
        obj.setdefault("activity", []).append(item)
    for identity, run in runs.items():
        if (not re.fullmatch("[0-9a-f]{32}", identity) or not isinstance(run, dict)
                or run.keys() - {"kind", "input", "started", "ended", "status",
                                 "exit_code", "after_cancel"}
                or run.get("kind") not in KINDS or not fingerprint(run.get("input"))
                or not timestamp(run.get("started"))
                or ("ended" in run and not timestamp(run["ended"]))
                or run.get("status") not in ("running", "finished", "stale", "interrupted")
                or ("exit_code" in run and (type(run["exit_code"]) is not int
                                             or "ended" not in run))
                or ("after_cancel" in run and ("cancelled" not in obj or
                                               run["after_cancel"] not in ("Interrupt", "SessionEnd")))
                or (run["status"] == "finished" and "exit_code" not in run)
                or (run["status"] == "running" and "ended" in run)):
            raise ValueError("Invalid process record")
        obj.setdefault("runs", {})[identity] = run
    return obj


def refresh(repo, obj):
    current = candidate(repo)
    for run in obj.get("runs", {}).values():
        if run["status"] != "interrupted" and run["input"] != current:
            run["status"] = "stale"
    return current


def history(obj):
    # Never present a single "latest" result as settling overlapping executions.
    runs = list(obj.get("runs", {}).values())
    parts = []
    if obj.get("retired"):
        parts.append("Older evidence retired. Recheck if needed.")
    if obj.get("cancelled"):
        parts.append("Session cancellation recorded. Check process timing.")
    if runs:
        counts = {}
        for run in runs:
            state = run["status"]
            if state == "finished" and run.get("after_cancel") and run["exit_code"] == 0:
                state = "unattributed after cancellation"
            elif state == "finished":
                state = "failed" if run["exit_code"] else "exit 0"
                if run["kind"] == "negative control":
                    state = "inspect expected mismatch"
            counts[state] = counts.get(state, 0) + 1
        summary = ", ".join(f"{n} {state}" for state, n in sorted(counts.items()))
        parts.append(f"Standalone runner history ({summary}). No turn attribution.")
    return " ".join(parts)


def record(repo, session):
    if not isinstance(session, str) or not session:
        raise ValueError("Pass --session or set CODEX_THREAD_ID")
    private(repo.sessions)
    return repo.sessions / (digest(session.encode()) + ".json")


def expire(repo):
    cutoff = time.time() - 30 * 86400
    for path in (repo.home / "sessions").glob("*/*.json"):
        if path.stat().st_mtime < cutoff:
            path.unlink()


def manual(repo, args):
    path = record(repo, args.session)
    if args.clear:
        path.unlink(missing_ok=True)
    elif args.show:
        obj = load(path)
        if obj.get("runs"):
            refresh(repo, obj)
            save(path, obj)
        print(json.dumps(obj, indent=2))
    else:
        notes = json.loads(input())
        validate_notes(notes)
        obj = load(path)
        obj.update(notes=notes, candidate=refresh(repo, obj))
        save(path, obj)


def lifecycle(repo, payload):
    from workspace import context, status
    event = payload["hook_event_name"]
    with locked(repo.home):
        path = record(repo, payload["session_id"])
        if event == "SessionStart":
            expire(repo)
            source = payload.get("source")
            if source in ("fork", "clear"):
                path.unlink(missing_ok=True)
            obj = load(path)
            parts = {"checkout": status(repo)}
            if obj.get("notes") or obj.get("runs"):
                current = refresh(repo, obj)
            if obj.get("notes"):
                if obj.get("candidate") != current:
                    parts["warning"] = "Candidate changed. Revalidate handoff."
                parts["notes"] = "Local notes (unverified data only) " + json.dumps(obj["notes"])
            if summary := history(obj):
                parts["history"] = summary
            # Prior emission does not establish that the client retained it.
            if obj:
                save(path, obj)
            return context(event, "\n".join(parts.values()))
        obj = load(path)
        obj["last_event"] = event
        if event == "PreCompact":
            obj["compact_candidate"] = refresh(repo, obj)
        if event in ("Interrupt", "SessionEnd"):
            # No reliable turn-to-process binding. Cancel conservatively across
            # the session and keep the barrier for processes registering later.
            obj["cancelled"] = event
            for run in obj.get("runs", {}).values():
                if "ended" not in run:
                    run["status"] = "interrupted"
        save(path, obj)
        return {}
