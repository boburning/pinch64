# SPDX-License-Identifier: GPL-3.0-or-later
"""Run native checks unless the tested change has an approved lighter path."""

import json
import os
import subprocess
import sys
from pathlib import Path

# The workflow invokes this script with python3 -I.
if __name__ == "__main__":
    sys.path.insert(0, str(Path(__file__).resolve().parent))


def documentation_only(raw_diff: bytes, *, allow_inventory: bool = True) -> bool:
    """Read Git's NUL-delimited raw diff, including statuses and file modes."""
    if not raw_diff or not raw_diff.endswith(b"\0"):
        return False
    records = raw_diff[:-1].split(b"\0")
    if len(records) % 2:
        return False
    for header, path in zip(records[::2], records[1::2]):
        fields = header.split()
        if len(fields) != 5:
            return False
        old_mode, new_mode, _, _, status = fields
        # Deletions, renames, type changes and executable documentation stay
        # on the full path. --no-renames exposes both sides of a rename.
        if (old_mode, new_mode, status) not in (
            (b":100644", b"100644", b"M"),
            (b":000000", b"100644", b"A"),
        ):
            return False
        # The site tests always validate and render the checked-out inventory.
        # Even a prose edit alongside this file requires the full native suite.
        if path == b"docs/compatibility.json":
            return allow_inventory and len(records) == 2 and status == b"M"
        # These files are prose, not compiled/fixture inputs. A new consumer
        # must remove its input from this allowlist before using it as data.
        if path not in (b"README.md", b"CONTRIBUTING.md", b"SECURITY.md") and not (
            path.startswith(b"docs/") and path.endswith(b".md")
        ):
            return False
    return True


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


def native_checks(event: str) -> bool:
    if event not in ("pull_request", "push"):
        return True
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
            return True
        diff = subprocess.run(
            ["git", "diff", "--raw", "-z", "--no-renames", "--no-ext-diff",
             "--ignore-submodules=none", "HEAD^1", "HEAD", "--"],
            check=True,
            capture_output=True,
        )
        if not documentation_only(diff.stdout, allow_inventory=is_pr):
            return True
        return not (is_pr or verified_parent(parents[0], parents[1]))
    except (OSError, subprocess.SubprocessError, RuntimeError, ValueError, KeyError, TypeError):
        print("Could not verify the diff or its baseline; selecting all native checks.")
        return True


def main() -> None:
    selected = native_checks(os.environ.get("GITHUB_EVENT_NAME", ""))
    output = f"native={'true' if selected else 'false'}\n"
    print(output, end="")
    if output_path := os.environ.get("GITHUB_OUTPUT"):
        with Path(output_path).open("a", encoding="utf-8") as stream:
            stream.write(output)


if __name__ == "__main__":
    main()
