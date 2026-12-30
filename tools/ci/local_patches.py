# SPDX-License-Identifier: GPL-3.0-or-later
"""Verify patched crate sources and their entries in the upstream advisory database."""

import hashlib
import os
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "tools" / "package"))
from package_inputs import Failure, PATCHED_SOURCES, RFD, metadata, source_tree_sha256

# RustSec a2b2d223. Match only the reviewed local sources and advisories.
# A new or changed entry must be assessed before changing these hashes.
PATCHES = {
    RFD: (
        "cefb7a8227b0c1001d883797561b92de841bd846746c969ea8e08dc0d64e08c9",
        {},  # No rfd advisory directory in this revision of RustSec.
    ),
}


def check_sources(packages, root):
    """The tested merge alone decides this part, so every Required run has it."""
    # metadata() also checks the path and license.
    if PATCHES.keys() != PATCHED_SOURCES.keys():
        raise Failure("local package inventory and patch review differ")
    for (name, version), (tree, _) in PATCHES.items():
        sources = [(p["version"], p["source"]) for p in packages if p["name"] == name]
        if sources != [(version, None)]:
            raise Failure(f"expected the single patched {name}, got {sources}")
        if source_tree_sha256(root / PATCHED_SOURCES[name, version]) != tree:
            raise Failure(f"{name} source changed, review the patch and package inventory")


def changed_advisories(databases):
    """Patched crates whose RustSec entries differ from the reviewed ones.

    A local path is not scanned as a registry crate by Cargo Deny. Use the
    database it just checked. The result depends on the date, so this part
    runs with the advisory lookup.
    """
    matches = list(databases.glob("advisory-db-*/crates"))
    if len(matches) != 1 or not matches[0].is_dir():
        raise Failure(f"expected one RustSec crate directory under {databases}")
    changed = {}
    for patch, (_, advisories) in PATCHES.items():
        folder = matches[0] / patch[0]
        actual = {
            path.name: hashlib.sha256(path.read_bytes()).hexdigest()
            for path in folder.iterdir()
        } if folder.exists() else {}
        if actual != advisories:
            changed[patch] = sorted(actual)
    return changed


def advisory_databases(env=os.environ):
    return Path(env.get("CARGO_HOME", Path.home() / ".cargo")) / "advisory-dbs"


if __name__ == "__main__":
    try:
        check_sources(metadata(ROOT, os.environ, "--offline", "--all-features"), ROOT)
    except (Failure, OSError) as error:
        sys.exit(str(error))
    print("Verified the patched crate sources.")
