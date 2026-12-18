# SPDX-License-Identifier: GPL-3.0-or-later
"""Record linked checkouts before retirement and verify their absence afterward."""

import argparse
import json
import os
from pathlib import Path
import subprocess
import sys


def git(cwd, *args):
    return subprocess.check_output(["git", "--no-optional-locks", *args], cwd=cwd)


def git_path(cwd, option):
    raw = git(cwd, "rev-parse", "--path-format=absolute", option)
    return Path(os.fsdecode(raw.removesuffix(b"\n"))).resolve(strict=True)


def registered():
    records = git(".", "worktree", "list", "--porcelain", "-z").split(b"\0\0")
    if records.pop() or not records:
        raise ValueError("incomplete Git worktree list")
    paths = set()
    for record in records:
        first = record.split(b"\0", 1)[0]
        if not first.startswith(b"worktree "):
            raise ValueError("unexpected Git worktree record")
        paths.add(Path(os.fsdecode(first[len(b"worktree "):])))
    return paths


def capture(common, paths, owned):
    trees = {}
    for path in owned:
        if path.absolute() != path.resolve(strict=True):
            raise ValueError(f"use the canonical checkout path: {path}")
        path = path.absolute()
        if path not in paths or path == Path.cwd().resolve():
            raise ValueError(f"expected another registered worktree: {path}")
        admin = git_path(path, "--absolute-git-dir")
        if (admin.parent != common / "worktrees" or git_path(path, "--git-common-dir") != common
                or git_path(path, "--show-toplevel") != path):
            raise ValueError(f"expected a linked worktree of this repository: {path}")
        if admin.name in trees:
            raise ValueError(f"duplicate worktree: {path}")
        trees[admin.name] = str(path)
    print(json.dumps({"common": str(common), "trees": trees}))


def present(path):
    # exists() can hide permission errors and dangling symlinks.
    try:
        path.lstat()
    except FileNotFoundError:
        return False
    return True


def verify(common, paths, record):
    if not isinstance(record, dict) or record.get("common") != str(common):
        raise ValueError("receipt belongs to another repository or is invalid")
    trees = record.get("trees")
    if not isinstance(trees, dict) or not trees:
        raise ValueError("expected a nonempty worktree inventory")
    pending = False
    for key, raw in trees.items():
        if (not key or key in (".", "..") or Path(key).name != key
                or not isinstance(raw, str) or not Path(raw).is_absolute() or ".." in Path(raw).parts):
            raise ValueError("invalid worktree entry")
        path = Path(raw)
        reasons = []
        if path.resolve() != path:
            reasons.append("redirected path")
        if present(path):
            reasons.append("directory entry remains")
        if path in paths:
            reasons.append("still registered")
        if present(common / "worktrees" / key):
            reasons.append("Git metadata remains (possibly moved or reused)")
        if reasons:
            pending = True
            print(f"{path}: {', '.join(reasons)}", file=sys.stderr)
    if pending:
        return 1
    print(f"Verified removal of {len(trees)} recorded worktree(s).")
    return 0


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="action", required=True)
    commands.add_parser("capture").add_argument("paths", type=Path, nargs="+")
    commands.add_parser("verify", help="read the private JSON receipt from stdin")
    args = parser.parse_args()
    try:
        if any(key in os.environ for key in ("GIT_DIR", "GIT_COMMON_DIR", "GIT_WORK_TREE")):
            raise ValueError("run outside Git hooks without repository overrides")
        common = git_path(".", "--git-common-dir")
        paths = registered()
        if args.action == "capture":
            capture(common, paths, args.paths)
            return 0
        return verify(common, paths, json.load(sys.stdin))
    except (OSError, ValueError, subprocess.CalledProcessError, RuntimeError) as error:
        print(f"Cleanup unverified: {error}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    sys.exit(main())
