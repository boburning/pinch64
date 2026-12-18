# SPDX-License-Identifier: GPL-3.0-or-later
"""Check proposed objects, including transient files in outgoing history."""
import json
import os
import re
import subprocess
import sys
import time

from common import digest, git
from protection import FIXTURES, PRIVATE, sensitive

RAW = ["--no-abbrev", "--raw", "-z", "--no-renames", "--no-ext-diff"]


def changes(raw):
    parts = raw.split(b"\0")
    if parts[-1] or len(parts) % 2 != 1:
        raise ValueError("Incomplete raw diff")
    for header, path in zip(parts[::2], parts[1::2]):
        _, mode, _, oid, status = header.split()
        if status != b"D":
            yield os.fsdecode(path), mode, oid.decode()


def inspect_paths(raw):
    for path, mode, oid in changes(raw):
        if sensitive(path):
            if path not in FIXTURES or mode != b"100644":
                return {PRIVATE}
            if digest(git("cat-file", "blob", oid)) != FIXTURES[path]:
                return {PRIVATE}
    return set()


def formatting(raw, deadline):
    warnings = set()
    for path, mode, oid in changes(raw):
        if not mode.startswith(b"100"):
            continue
        if time.monotonic() >= deadline:
            warnings.add("Formatting budget reached. Run applicable checks separately.")
            break
        if path == "tools/hooks/codex-hooks.template.json":
            try:
                events = json.loads(git("cat-file", "blob", oid))
                if not isinstance(events, dict) or not events:
                    raise ValueError
                for matcher in events.values():
                    if matcher is not None:
                        re.compile(matcher)
            except (ValueError, TypeError, re.error):
                warnings.add("Check the staged Codex hook template.")
        if path.endswith(".rs"):
            data = git("cat-file", "blob", oid)
            try:
                result = subprocess.run(
                    ["rustfmt", "--edition", "2024", "--emit", "stdout", "--config", "skip_children=true"],
                    input=data, capture_output=True, timeout=max(.01, deadline - time.monotonic()),
                    env=dict(os.environ, RUSTUP_AUTO_INSTALL="0"))
                if result.returncode:
                    warnings.add("Rust formatting check failed to run. Check rustfmt and source syntax.")
                elif result.stdout != data:
                    warnings.add("Check Rust formatting on the proposed snapshot.")
            except (OSError, subprocess.TimeoutExpired):
                warnings.add("Rust formatting unavailable. Run cargo fmt --all -- --check separately.")
                break
    return warnings


def staged():
    deadline = time.monotonic() + 1.5
    raw = git("diff", "--cached", *RAW)
    warnings = inspect_paths(raw)
    try:
        git("diff", "--cached", "--check")
    except subprocess.CalledProcessError:
        warnings.add("Review staged whitespace with git diff --cached --check.")
    return warnings | formatting(raw, deadline)


def outgoing(lines):
    deadline = time.monotonic() + 8
    warnings = set()
    for line in lines:
        _, local, _, remote = line.split()
        if not all(re.fullmatch(r"[0-9a-f]{40}(?:[0-9a-f]{24})?", oid) for oid in (local, remote)):
            raise ValueError("Invalid object ID")
        if not local.strip("0"):
            continue
        start = []
        if remote.strip("0"):
            try:
                git("rev-parse", "--verify", remote + "^{commit}")
                start = ["^" + remote]
            except subprocess.CalledProcessError:
                warnings.add("Remote base unavailable. Checking all reachable local history.")
        if git("rev-parse", "--is-shallow-repository").strip() == b"true":
            warnings.add("History checks limited to available shallow commits.")
        raw = git("log", "--format=", "--root", "--diff-merges=first-parent",
                  *RAW, local, *start, "--", timeout=max(.01, deadline - time.monotonic()))
        warnings.update(inspect_paths(raw))
        if start:
            diff = git("diff", *RAW, remote, local, "--")
            warnings.update(formatting(diff, deadline))
            try:
                git("diff", "--check", remote, local, "--")
            except subprocess.CalledProcessError:
                warnings.add("Check whitespace on outgoing changes.")
        else:
            warnings.add("No comparison base. Verify formatting and targeted tests separately.")
    return warnings


def run(repo, action):
    warnings = staged() if action == "pre-commit" else outgoing(sys.stdin)
    for message in sorted(warnings):
        print("Pinch64 advisory:", message, file=sys.stderr)
    return 0
