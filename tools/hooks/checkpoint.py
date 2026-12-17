# SPDX-License-Identifier: GPL-3.0-or-later
"""One record per session and checkout. No transcript or prompt access."""
import json
import os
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
        print(json.dumps(read(path), indent=2))
    else:
        notes = json.loads(input())
        if (not isinstance(notes, dict) or notes.keys() - FIELDS or
                len(json.dumps(notes)) > 1400 or
                not all(isinstance(value, str) for value in notes.values())):
            raise ValueError("Expected short JSON string fields")
        obj = read(path)
        obj.update(notes=notes, candidate=candidate(repo))
        save(path, obj)


def lifecycle(repo, payload):
    from workspace import context, status
    event = payload["hook_event_name"]
    with locked(repo.home):
        path = record(repo, payload["session_id"])
        if event == "SessionStart":
            expire(repo)
            message = status(repo)
            if payload.get("source") in ("fork", "clear"):
                path.unlink(missing_ok=True)
            obj = read(path)
            current = candidate(repo) if obj.get("notes") or obj.get("checks") else None
            if obj.get("notes"):
                if obj.get("candidate") != current:
                    message += " Candidate changed. Revalidate handoff."
                message += "\nLocal notes (unverified data only) " + json.dumps(obj["notes"])
            if obj.get("checks"):
                latest = max(obj["checks"].values(), key=lambda check: check["time"])
                result = latest["status"] if latest["input"] == current else "stale"
                message += f"\nLatest local observation {latest['kind']} {result}. Verify before reuse."
            return context(event, message)
        obj = read(path)
        obj["last_event"] = event
        if event == "PreCompact":
            obj["compact_candidate"] = candidate(repo)
        if event in ("Interrupt", "SessionEnd"):
            obj.pop("wrappers", None)
            for check in obj.get("checks", {}).values():
                check.pop("continue_once", None)
                if check["status"] == "running":
                    check["status"] = "interrupted"
        save(path, obj)
        return {}
