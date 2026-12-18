# SPDX-License-Identifier: GPL-3.0-or-later
"""Checkout-local notes and processes, clone-wide cancellation by thread."""
import json
import math
import os
import re
import stat
import time
from pathlib import Path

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


def validated(path):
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
    for key in ("candidate", "applied"):
        if key in data:
            if not fingerprint(data[key]):
                raise ValueError("Invalid candidate fingerprint")
            obj[key] = data[key]
    if "resume" in data:
        resume = data["resume"]
        if (not isinstance(resume, dict) or set(resume) != {"file", "size", "parts"}
                or not fingerprint(resume["file"]) or type(resume["size"]) is not int
                or resume["size"] < 0 or not isinstance(resume["parts"], dict)
                or resume["parts"].keys() - {"checkout", "warning", "notes", "history"}
                or not all(fingerprint(value) for value in resume["parts"].values())):
            raise ValueError("Invalid resume metadata")
        obj["resume"] = resume
    for key, allowed in (("last_event", EVENTS), ("cancelled", ("Interrupt", "SessionEnd"))):
        if key in data:
            if not isinstance(data[key], str) or data[key] not in allowed:
                raise ValueError("Invalid lifecycle marker")
            obj[key] = data[key]
    if "cancelled" not in obj and obj.get("last_event") in ("Interrupt", "SessionEnd"):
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
                or not isinstance(run.get("kind"), str) or run["kind"] not in KINDS or not fingerprint(run.get("input"))
                or not timestamp(run.get("started"))
                or ("ended" in run and (not timestamp(run["ended"]) or run["ended"] < run["started"]))
                or run.get("status") not in ("running", "finished", "stale", "interrupted")
                or ("exit_code" in run and (type(run["exit_code"]) is not int
                                             or "ended" not in run))
                or ("after_cancel" in run and ("cancelled" not in obj or
                                               run["after_cancel"] not in ("Interrupt", "SessionEnd")))
                or (run["status"] == "finished" and run.get("exit_code", -1) < 0)
                or (run["status"] == "running" and "ended" in run)):
            raise ValueError("Invalid process record")
        obj.setdefault("runs", {})[identity] = run
    return obj


class InvalidCheckpoint(ValueError):
    """Safe to surface without including stored data."""


def barrier(path):
    return path.parent.parent / (path.name.split(".")[0] + ".cancel")


def load(path):
    """Under the clone lock, reconcile before every registration, exit and read."""
    try:
        old = path.with_name(path.name.replace(".v2.json", ".json"))
        if not path.exists() and old.exists():
            # Older tools may still write their own files. Import the handoff
            # once, never their process results or command-based verdicts.
            obj = validated(old)
            if obj.pop("runs", None):
                obj["retired"] = True
            obj.pop("activity", None)
            obj.pop("resume", None)
            obj.pop("applied", None)
        else:
            obj = validated(path)
        marker = barrier(path)
        if marker.exists():
            data = read(marker)
            if (not isinstance(data, dict) or not fingerprint(data.get("id"))
                    or data.get("event") not in ("Interrupt", "SessionEnd")):
                raise ValueError("Invalid cancellation")
            if obj.get("applied") != data["id"]:
                for run in obj.get("runs", {}).values():
                    if "ended" not in run:
                        run["status"] = "interrupted"
                obj.update(applied=data["id"], cancelled=data["event"])
            elif obj.get("cancelled") != data["event"]:
                raise ValueError("Inconsistent cancellation")
        elif "applied" in obj:
            raise ValueError("Missing cancellation")
        return obj
    except (TypeError, ValueError, RecursionError):
        raise InvalidCheckpoint("Invalid Pinch64 checkpoint. Preserve the record and inspect "
                                "local hook state before clearing.") from None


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
    return repo.sessions / (digest(session.encode()) + ".v2.json")


def expire(repo):
    cutoff = time.time() - 30 * 86400
    sessions = repo.home / "sessions"
    active = set()
    for path in sessions.glob("*/*.json"):
        if path.stat().st_mtime < cutoff:
            path.unlink()
        else:
            active.add(path.name.split(".")[0])
    for marker in sessions.glob("*.cancel"):
        if marker.stem not in active and marker.stat().st_mtime < cutoff:
            marker.unlink()


def clear(path):
    # Keep unfinished work and cancellation. An empty record also prevents
    # importing handoff notes from an old working-tree script again.
    obj = load(path)
    kept = {k: obj[k] for k in ("applied", "cancelled") if k in obj}
    unfinished = {k: run for k, run in obj.get("runs", {}).items() if "ended" not in run}
    if unfinished:
        kept["runs"] = unfinished
    save(path, kept)


def checkpoint_options(parser):
    parser.add_argument("--session", default=os.environ.get("CODEX_THREAD_ID"))
    group = parser.add_mutually_exclusive_group()
    group.add_argument("--show", action="store_true")
    group.add_argument("--clear", action="store_true")


def manual(repo, args):
    if not (args.clear or args.show):
        # Do not hold the lifecycle lock while waiting for interactive input.
        notes = json.loads(input())
        validate_notes(notes)
    with locked(repo.home):
        path = record(repo, args.session)
        if args.clear:
            clear(path)
            return
        obj = load(path)
        if args.show:
            if obj.get("runs"):
                refresh(repo, obj)
        else:
            obj.update(notes=notes, candidate=refresh(repo, obj))
        if obj:
            save(path, obj)
    if args.show:
        print(json.dumps(obj, indent=2))


def session_file(payload):
    """Use only local file identity and size. Never open or parse history."""
    name = payload.get("transcript_path")
    if not isinstance(name, str):
        return None
    path = Path(name)
    home = Path(os.environ.get("CODEX_HOME") or Path.home() / ".codex")
    try:
        if (not path.is_absolute() or not path.is_relative_to(home / "sessions")
                or ".." in path.parts or path.suffix != ".jsonl"):
            return None
        info = path.lstat()
        if stat.S_ISREG(info.st_mode) and info.st_size > 0:
            return digest(f"{info.st_dev}:{info.st_ino}".encode()), info.st_size
    except (OSError, ValueError):
        pass
    return None


def orientation(obj, payload, parts):
    # Suppress unchanged sections only after a recorded close of the same
    # file. Missing metadata, replacement, shrink or compact restore all.
    previous = obj.pop("resume", None)
    current = session_file(payload)
    if current:
        file_id, size = current
        hashes = {key: digest(value.encode()) for key, value in parts.items()}
        obj["resume"] = dict(file=file_id, size=size, parts=hashes)
        if (payload.get("source") == "resume" and previous and obj.get("last_event") == "SessionEnd"
                and previous["file"] == file_id and size >= previous["size"]):
            parts = {k: v for k, v in parts.items() if previous["parts"].get(k) != hashes[k]}
    obj.pop("last_event", None)
    return "\n".join(parts.values())


def lifecycle(repo, payload):
    from workspace import context, status
    event = payload["hook_event_name"]
    with locked(repo.home):
        path = record(repo, payload["session_id"])
        if event in ("Interrupt", "SessionEnd"):
            # Publish first. No sibling scans, wall-clock comparisons or
            # dependence on the originating checkout having a valid record.
            save(barrier(path), {"id": os.urandom(32).hex(), "event": event})
        if event == "SessionStart":
            expire(repo)
            source = payload.get("source")
            if source in ("fork", "clear"):
                clear(path)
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
            message = orientation(obj, payload, parts)
            if obj or path.exists():
                save(path, obj)
            return context(event, message) if message else {}
        obj = load(path)
        obj["last_event"] = event
        if event == "PreCompact":
            refresh(repo, obj)
        if event == "SessionEnd" and "resume" in obj:
            current = session_file(payload)
            previous = obj["resume"]
            if current and current[0] == previous["file"] and current[1] > previous["size"]:
                previous["size"] = current[1]
            else:
                del obj["resume"]
        save(path, obj)
        return {}
