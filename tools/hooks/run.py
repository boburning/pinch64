# SPDX-License-Identifier: GPL-3.0-or-later
"""Run one explicit check and record its exit code, never its output."""
import argparse
import os
from pathlib import Path
import subprocess
import sys
import time
import uuid

if __name__ == "__main__":
    sys.path.insert(0, str(Path(__file__).resolve().parent))
from checkpoint import InvalidCheckpoint, load, record, refresh
from common import Repo, locked, save
from verification import category_for


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--session", default=os.environ.get("CODEX_THREAD_ID"))
    parser.add_argument("--continue-once", action="store_true", help=argparse.SUPPRESS)
    parser.add_argument("command", nargs=argparse.REMAINDER)
    args = parser.parse_args(argv)
    command = args.command
    if command[:1] == ["--"]:
        command = command[1:]
    kind = category_for(command)
    if not kind or not args.session:
        parser.error("Supply a recognized check and a Codex session ID")
    repo = Repo()
    if args.continue_once:
        print("Automatic continuation retired. Running once with advisory feedback.", file=sys.stderr)
    identity = uuid.uuid4().hex
    with locked(repo.home):
        path = record(repo, args.session)
        obj = load(path)
        runs = obj.setdefault("runs", {})
        run = dict(kind=kind, status="running", input=refresh(repo, obj), started=time.time())
        if obj.get("cancelled"):
            run["after_cancel"] = obj["cancelled"]
        runs[identity] = run
        save(path, obj)
    code = None
    try:
        code = subprocess.run(command).returncode
        return code
    finally:
        with locked(repo.home):
            obj = load(path)
            runs = obj.get("runs", {})
            current = runs.get(identity)
            if current:
                refresh(repo, obj)
                current["ended"] = max(current["started"], time.time())
                if code is not None:
                    current["exit_code"] = code
                if code is None or code < 0:
                    current["status"] = "interrupted"
                elif current["status"] == "running":
                    current["status"] = "finished"
                # Only retire terminal processes. Losing an old result must
                # never turn the retained history into an all-clear.
                done = sorted((v["ended"], k) for k, v in runs.items() if "ended" in v)
                for _, key in done[:-48]:
                    del runs[key]
                    obj["retired"] = True
                save(path, obj)


if __name__ == "__main__":
    try:
        sys.exit(main())
    except InvalidCheckpoint as error:
        sys.exit(str(error))
