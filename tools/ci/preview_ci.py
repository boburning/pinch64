# SPDX-License-Identifier: GPL-3.0-or-later
"""Check one preview candidate without following newer commits or waiting."""

from pathlib import Path
import sys

# The release job invokes this file with python3 -I.
if __name__ == "__main__":
    sys.path.insert(0, str(Path(__file__).resolve().parent))

import wait_for_ci as ci


def required_state(api, sha):
    """Only a main push can qualify this exact commit, even for a manual release."""
    if not ci.SHA.fullmatch(sha):
        raise ValueError("Expected a full commit SHA")
    data = api.get(f"actions/workflows/ci.yml/runs?event=push&branch=main&head_sha={sha}")
    runs = ci.records(data, "workflow_runs", "preview CI runs")
    if not runs:
        return "missing"
    if len(runs) != 1:
        raise RuntimeError("Ambiguous main push for the preview commit")
    run = runs[0]
    if (run["path"] != ci.CI or run["event"] != "push"
            or run["head_branch"] != "main" or run["head_sha"] != sha):
        raise RuntimeError("Unexpected preview CI run")

    # Parallel CI can be active long before GitHub creates Required.
    if run["status"] != "completed":
        return "running"
    if run["conclusion"] != "success":
        return "failed"
    ci.required(api, run)
    return "success"


if __name__ == "__main__":
    print(required_state(ci.GitHub("gh"), sys.argv[1]))
