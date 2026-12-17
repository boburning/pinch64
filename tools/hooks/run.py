# SPDX-License-Identifier: GPL-3.0-or-later
"""Run one explicit check and record its exit code, never its output."""
import argparse
import os
from pathlib import Path
import shlex
import subprocess
import sys
import time
import uuid

sys.path.insert(0, str(Path(__file__).resolve().parent))
from checkpoint import candidate, record
from common import Repo, digest, locked, read, save
from verification import category_for


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--session", default=os.environ.get("CODEX_THREAD_ID"))
    parser.add_argument("--continue-once", action="store_true")
    parser.add_argument("command", nargs=argparse.REMAINDER)
    args = parser.parse_args()
    command = args.command
    if command[:1] == ["--"]:
        command = command[1:]
    kind = category_for(command)
    if not kind or not args.session:
        parser.error("Supply a recognized check and a Codex session ID")
    repo = Repo()
    key = digest((str(Path.cwd()) + "\0" + shlex.join(command)).encode())
    call = uuid.uuid4().hex
    with locked(repo.home):
        path = record(repo, args.session)
        obj = read(path)
        checks = obj.setdefault("checks", {})
        fingerprint = candidate(repo)
        checks[key] = dict(kind=kind, status="running", input=fingerprint,
                           time=time.time(), call=call, turn="explicit")
        if len(checks) > 48:
            del checks[min(checks, key=lambda k: checks[k]["time"])]
        save(path, obj)
    result = "interrupted"
    try:
        code = subprocess.run(command).returncode
        if code >= 0:
            result = "failed" if code else "passed"
        if kind == "negative control":
            result = "inspect expected mismatch"
        return code
    finally:
        with locked(repo.home):
            obj = read(path)
            current = obj.get("checks", {}).get(key)
            if current and current["call"] == call:
                if fingerprint != candidate(repo):
                    result = "stale"
                current.update(status=result, continue_once=args.continue_once)
                save(path, obj)


if __name__ == "__main__":
    sys.exit(main())
