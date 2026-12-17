# SPDX-License-Identifier: GPL-3.0-or-later
"""Short, local orientation. Never include filenames or remotes."""
from common import git


def status(repo):
    raw = git("status", "--porcelain=v2", "-z", "--branch", "--no-renames",
              "--ignore-submodules=dirty", cwd=repo.root, timeout=2)
    head = branch = "unknown"
    ahead = ""
    staged = changed = untracked = 0
    for line in raw.split(b"\0"):
        if line.startswith(b"# branch.oid "):
            head = line.split()[-1].decode()
        elif line.startswith(b"# branch.head "):
            branch = line.split()[-1].decode("ascii", "replace")[:120]
        elif line.startswith(b"# branch.ab "):
            ahead = " upstream " + line[12:].decode()
        elif line.startswith(b"? "):
            untracked += 1
        elif line.startswith((b"1 ", b"u ")):
            staged += line[2:3] != b"."
            changed += line[3:4] != b"."
    kind = "main checkout" if repo.root == repo.main else "linked checkout"
    return (f"Pinch64 {kind}, branch {branch!r}, HEAD {head[:12]}{ahead}. "
            f"Staged {staged}, modified {changed}, untracked {untracked}.")


def context(event, message):
    return {"hookSpecificOutput": {"hookEventName": event,
                                   "additionalContext": message.encode()[:2048].decode(errors="ignore")}}
