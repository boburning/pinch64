# SPDX-License-Identifier: GPL-3.0-or-later
"""Run one explicit check and record its exit code, never its output."""
import argparse
import os
from pathlib import Path
import subprocess
import sys
import uuid

sys.path.insert(0, str(Path(__file__).resolve().parent))
from checkpoint import record, refresh
from common import Repo, locked, read, save
from verification import begin, category_for, check_key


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
    key = check_key(Path.cwd(), command)
    call = uuid.uuid4().hex
    with locked(repo.home):
        path = record(repo, args.session)
        obj = read(path)
        wrapper_key = check_key(Path.cwd(), sys.argv[1:])
        wrapper = obj.get("wrappers", {}).pop(wrapper_key, {})
        begin(repo, obj, key, kind, call, wrapper.get("turn"),
              wrapper=wrapper.get("call"), wrapper_key=wrapper_key, continue_once=args.continue_once)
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
                refresh(repo, obj)
                if current["status"] == "running":
                    current["status"] = result
                else:
                    current["process_status"] = result
                save(path, obj)


if __name__ == "__main__":
    sys.exit(main())
