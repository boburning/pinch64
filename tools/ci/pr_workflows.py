# SPDX-License-Identifier: GPL-3.0-or-later
"""Find expected PR workflows from the trusted checkout, even if a run is absent."""

from fnmatch import fnmatchcase
from pathlib import Path
import re

WORKFLOWS = Path(__file__).resolve().parents[2] / ".github/workflows"


def changed_paths(api, number, count):
    """Use the PR comparison that feeds path triggers. Include both sides of moves."""
    if type(count) is not int or not 0 < count <= 3000:
        raise RuntimeError("Cannot establish PR workflow scope from the files API")
    files = set()
    paths = set()
    for start in range(0, count, 100):
        rows = api.get(f"pulls/{number}/files?per_page=100&page={start // 100 + 1}")
        if not isinstance(rows, list) or len(rows) != min(count - start, 100):
            raise RuntimeError("Incomplete PR files for workflow selection")
        for row in rows:
            name = row["filename"]
            if not isinstance(name, str) or not name or name in files:
                raise RuntimeError("Invalid or duplicate PR file")
            files.add(name)
            if row["status"] not in ("added", "removed", "modified", "renamed", "copied", "changed"):
                raise RuntimeError("Unknown change in the PR files list")
            if row["status"] == "renamed":
                old = row["previous_filename"]
                if not isinstance(old, str) or not old:
                    raise RuntimeError("Missing previous PR filename")
                paths.add(old)
    return paths | files


def matches(pattern, path):
    # The repository uses only positive paths, single-segment * and final /**.
    parts = pattern.removesuffix("/**").split("/")
    names = path.split("/")
    if pattern.endswith("/**"):
        if len(names) <= len(parts):
            return False
    elif len(parts) != len(names):
        return False
    return all(fnmatchcase(name, part) for part, name in zip(parts, names))


def selected(paths, directory=WORKFLOWS):
    """Read our narrow trigger format. Refuse unfamiliar filters instead of guessing."""
    expected = {}
    for file in directory.iterdir():
        if file.suffix not in (".yml", ".yaml"):
            continue
        text = file.read_text(encoding="utf-8")
        triggers = re.search(r"^on:\n((?:[ \t].*\n|#.*\n|\n)*)", text, re.M)
        if not triggers:
            raise RuntimeError(f"Inspect the triggers in {file.name}")
        block = triggers[1]
        if "pull_request" not in block:
            continue
        section = re.search(r"^  pull_request:\n((?:    .*\n|\n)*)", block, re.M)
        if not section:
            raise RuntimeError(f"Inspect the PR trigger in {file.name}")
        lines = [line for line in section[1].splitlines() if line.strip()]
        if lines:
            patterns = [re.fullmatch(r'      - "([a-zA-Z0-9_./*-]+)"', line)
                        for line in lines[1:]]
            if (lines[0] != "    paths:" or not patterns
                    or any(not p or "**" in p[1].removesuffix("/**") for p in patterns)):
                raise RuntimeError(f"Inspect the PR paths in {file.name}")
            if not any(matches(p[1], path) for p in patterns for path in paths):
                continue
        limits = re.findall(r"^    timeout-minutes: ([0-9]+)$", text, re.M)
        if not limits:
            raise RuntimeError(f"Inspect the timeouts in {file.name}")
        expected[f".github/workflows/{file.name}"] = max(map(int, limits))
    return expected
