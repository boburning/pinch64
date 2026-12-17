# SPDX-License-Identifier: GPL-3.0-or-later
"""Run native checks unless a PR changes only prose or the site inventory."""

import os
import subprocess
from pathlib import Path


def documentation_only(raw_diff: bytes) -> bool:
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
            return len(records) == 2 and status == b"M"
        # These files are prose, not compiled/fixture inputs. A new consumer
        # must remove its input from this allowlist before using it as data.
        if path not in (b"README.md", b"CONTRIBUTING.md", b"SECURITY.md") and not (
            path.startswith(b"docs/") and path.endswith(b".md")
        ):
            return False
    return True


def native_checks(event: str) -> bool:
    if event != "pull_request":
        return True
    try:
        parents = subprocess.run(
            ["git", "rev-list", "--parents", "--max-count=1", "HEAD"],
            check=True,
            capture_output=True,
        )
        # actions/checkout uses GitHub's tested PR merge. A head-only checkout
        # would compare only its last commit and could miss earlier code edits.
        if len(parents.stdout.split()) != 3:
            return True
        diff = subprocess.run(
            ["git", "diff", "--raw", "-z", "--no-renames", "--no-ext-diff",
             "--ignore-submodules=none", "HEAD^1", "HEAD", "--"],
            check=True,
            capture_output=True,
        )
    except (OSError, subprocess.CalledProcessError):
        print("Could not establish the PR diff; selecting all native checks.")
        return True
    return not documentation_only(diff.stdout)


def main() -> None:
    selected = native_checks(os.environ.get("GITHUB_EVENT_NAME", ""))
    output = f"native={'true' if selected else 'false'}\n"
    print(output, end="")
    if output_path := os.environ.get("GITHUB_OUTPUT"):
        with Path(output_path).open("a", encoding="utf-8") as stream:
            stream.write(output)


if __name__ == "__main__":
    main()
