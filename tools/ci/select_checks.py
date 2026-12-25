# SPDX-License-Identifier: GPL-3.0-or-later
"""Run native checks unless the tested change has an approved lighter path."""

import json
import os
import re
import subprocess
import sys
from pathlib import Path

# The workflow invokes this script with python3 -I.
if __name__ == "__main__":
    sys.path.insert(0, str(Path(__file__).resolve().parent))


def regular_changes(raw_diff: bytes) -> dict:
    """Read Git's NUL-delimited raw diff, including statuses and file modes."""
    if not raw_diff or not raw_diff.endswith(b"\0"):
        return {}
    records = raw_diff[:-1].split(b"\0")
    if len(records) % 2:
        return {}
    changes = {}
    for header, path in zip(records[::2], records[1::2]):
        fields = header.split()
        if len(fields) != 5 or not path or path in changes:
            return {}
        old_mode, new_mode, before, after, status = fields
        # Offline hooks may supply abbreviated object names.
        if not all(re.fullmatch(rb"[0-9a-f]{4,64}", oid) for oid in (before, after)):
            return {}
        # Deletions, renames, type changes and executable documentation stay
        # on the full path. --no-renames exposes both sides of a rename.
        if (old_mode, new_mode, status) not in (
            (b":100644", b"100644", b"M"),
            (b":000000", b"100644", b"A"),
        ):
            return {}
        changes[path] = status
    return changes


def approved(changes: dict, allow_inventory: bool) -> bool:
    # Site tests always validate and render the checked-out inventory.
    if allow_inventory and changes == {b"docs/compatibility.json": b"M"}:
        return True
    return bool(changes) and all(
        path in (b"README.md", b"CONTRIBUTING.md", b"SECURITY.md")
        or (path.startswith(b"docs/") and path.endswith(b".md"))
        for path in changes
    )


def documentation_only(raw_diff: bytes, *, allow_inventory: bool = True) -> bool:
    """The offline hooks recommend only the approved lighter path."""
    return approved(regular_changes(raw_diff), allow_inventory)


def shadow(changes: dict) -> str:
    """Propose only edits within one known family. Never authorizes a skip."""
    if not changes or any(status != b"M" for status in changes.values()):
        return "full"
    paths = changes.keys()
    # Rendered by tools/site/build.py. The shared catalog also feeds survey.py.
    site = {b"site/index.html", b"site/app.js", b"site/style.css",
            b"site/catalog.html", b"site/catalog.js", b"tools/site/build.py"}
    if paths & site and paths <= site | {b"tools/site/test_build.py", b"tools/site/README.md"}:
        return "site"
    # Reads already captured records. Headless tests execute other bench
    # tools directly, and roms.py supplies training inputs to the packager.
    if b"tools/bench/code_origin.py" in paths and paths <= {
        b"tools/bench/code_origin.py", b"tools/bench/test_code_origin.py", b"tools/bench/README.md"
    }:
        return "tool"
    return "full"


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


def selection(event: str) -> tuple[bool, str]:
    if event not in ("pull_request", "push"):
        return True, "full"
    try:
        parents = subprocess.run(
            ["git", "rev-list", "--parents", "--max-count=1", "HEAD"],
            check=True,
            capture_output=True,
        ).stdout.decode("ascii").split()
        # PRs must test the merge against its first parent. A main push
        # must be one commit on top of the previously verified tip.
        is_pr = event == "pull_request"
        if len(parents) != (3 if is_pr else 2):
            return True, "unknown"
        diff = subprocess.run(
            ["git", "diff", "--raw", "-z", "--no-renames", "--no-ext-diff",
             "--ignore-submodules=none", "HEAD^1", "HEAD", "--"],
            check=True,
            capture_output=True,
        )
        changes = regular_changes(diff.stdout)
        if approved(changes, allow_inventory=is_pr) and (
            is_pr or verified_parent(parents[0], parents[1])
        ):
            return False, "existing"
        return True, shadow(changes) if is_pr else "full"
    except (OSError, subprocess.SubprocessError, RuntimeError, ValueError, KeyError, TypeError):
        print("Could not verify the diff or its baseline; selecting all native checks.")
        return True, "unknown"


def main() -> None:
    event = os.environ.get("GITHUB_EVENT_NAME", "")
    selected, comparison = selection(event)
    output = f"native={'true' if selected else 'false'}\n"
    if event == "pull_request":
        output += f"shadow={comparison}\n"
    print(output, end="")
    if output_path := os.environ.get("GITHUB_OUTPUT"):
        with Path(output_path).open("a", encoding="utf-8") as stream:
            stream.write(output)


if __name__ == "__main__":
    main()
