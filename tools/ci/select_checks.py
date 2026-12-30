# SPDX-License-Identifier: GPL-3.0-or-later
"""Run every check unless the tested change has an approved lighter path."""

import json
import os
import re
import subprocess
import sys
from pathlib import Path

# The workflow invokes this script with python3 -I.
if __name__ == "__main__":
    sys.path.insert(0, str(Path(__file__).resolve().parent))


def raw_records(raw_diff: bytes):
    """Split Git's NUL-delimited raw diff into (fields, path); None if unreadable."""
    if not raw_diff or not raw_diff.endswith(b"\0"):
        return None
    records = raw_diff[:-1].split(b"\0")
    if len(records) % 2:
        return None
    changes = []
    paths = set()
    for header, path in zip(records[::2], records[1::2]):
        fields = header.split()
        if len(fields) != 5 or not path or path in paths:
            return None
        # Offline hooks may supply abbreviated object names.
        if not all(re.fullmatch(rb"[0-9a-f]{4,64}", oid) for oid in fields[2:4]):
            return None
        paths.add(path)
        changes.append((fields, path))
    return changes


def regular_changes(raw_diff: bytes) -> dict:
    """Read Git's raw diff, including statuses and file modes."""
    changes = {}
    for (old_mode, new_mode, _, _, status), path in raw_records(raw_diff) or ():
        # Deletions, renames, type changes and executable documentation stay
        # on the full path. --no-renames exposes both sides of a rename.
        if (old_mode, new_mode, status) not in (
            (b":100644", b"100644", b"M"),
            (b":000000", b"100644", b"A"),
        ):
            return {}
        changes[path] = status
    return changes


def dependency_inputs(raw_diff: bytes) -> bool:
    """Whether a change can alter what the RustSec lookup finds or how it runs.

    Any Cargo manifest or lockfile, Cargo configuration, the advisory policy
    and the lookup's own tools qualify, whatever the kind of change. An
    unreadable diff qualifies too.
    """
    records = raw_records(raw_diff)
    if not records:
        return True
    return any(
        path.rpartition(b"/")[2] in (b"Cargo.lock", b"Cargo.toml")
        or path in (b"deny.toml", b"tools/ci/advisories.py", b"tools/ci/local_patches.py")
        or path.startswith((b".cargo/", b".github/actions/cargo-deny/"))
        for _, path in records
    )


def documentation_only(raw_diff: bytes, *, allow_inventory: bool = True) -> bool:
    """Share the approved lighter path with the offline hooks."""
    changes = regular_changes(raw_diff)
    # Site tests always validate and render the checked-out inventory.
    if allow_inventory and changes == {b"docs/compatibility.json": b"M"}:
        return True
    return bool(changes) and all(
        path in (b"README.md", b"CONTRIBUTING.md", b"SECURITY.md")
        or (path.startswith(b"docs/") and path.endswith(b".md"))
        for path in changes
    )


def verified_parent(head: str, parent: str) -> bool:
    """Reuse only the exact prior main push, never a PR or a newer run."""
    # The offline hook archive imports documentation_only from this file
    # without bundling the CI clients.
    import preview_ci
    import wait_for_ci as ci

    if (os.environ.get("GITHUB_REPOSITORY") != ci.REPO
            or os.environ.get("GITHUB_REF") != "refs/heads/main"
            or os.environ.get("GITHUB_SHA") != head):
        return False
    event = json.loads(Path(os.environ["GITHUB_EVENT_PATH"]).read_text(encoding="utf-8"))
    if (event["ref"] != "refs/heads/main" or event["forced"] is not False
            or event["before"] != parent or event["after"] != head):
        return False
    # A superseding push may have just cancelled its parent. The preview
    # check requires the exact successful run and its matching Required job.
    state = preview_ci.required_state(ci.GitHub("gh"), parent)
    print(f"Parent {parent} main CI: {state}")
    return state == "success"


def select(event: str) -> tuple:
    """Whether to run the native checks and the advisory lookup. Doubt runs both."""
    if event not in ("pull_request", "push"):
        return True, True
    is_pr = event == "pull_request"
    try:
        parents = subprocess.run(
            ["git", "rev-list", "--parents", "--max-count=1", "HEAD"],
            check=True,
            capture_output=True,
        ).stdout.decode("ascii").split()
        # PRs must test the merge against its first parent. A main push
        # must be one commit on top of the previously verified tip.
        if len(parents) != (3 if is_pr else 2):
            return True, is_pr
        diff = subprocess.run(
            ["git", "diff", "--raw", "-z", "--no-renames", "--no-ext-diff",
             "--ignore-submodules=none", "HEAD^1", "HEAD", "--"],
            check=True,
            capture_output=True,
        ).stdout
        # The lookup reads a database that changes by the day. A main push
        # never runs it: the PR that changed a dependency already did, and
        # the Advisories workflow owns the unchanged lock.
        advisories = is_pr and dependency_inputs(diff)
        if not documentation_only(diff, allow_inventory=is_pr):
            return True, advisories
        return not (is_pr or verified_parent(parents[0], parents[1])), advisories
    except (OSError, subprocess.SubprocessError, RuntimeError, ValueError, KeyError, TypeError):
        print("Could not verify the diff or its baseline; selecting all checks.")
        return True, is_pr


def needs_native(event: str) -> bool:
    return select(event)[0]


def needs_advisories(event: str) -> bool:
    return select(event)[1]


def main() -> None:
    native, advisories = select(os.environ.get("GITHUB_EVENT_NAME", ""))
    output = (f"native={'true' if native else 'false'}\n"
              f"advisories={'true' if advisories else 'false'}\n")
    print(output, end="")
    if output_path := os.environ.get("GITHUB_OUTPUT"):
        with Path(output_path).open("a", encoding="utf-8") as stream:
            stream.write(output)


if __name__ == "__main__":
    main()
