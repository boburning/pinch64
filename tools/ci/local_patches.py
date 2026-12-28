# SPDX-License-Identifier: GPL-3.0-or-later
"""Verify patched crate sources and watch the same upstream advisory database."""

import hashlib
import os
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "tools" / "package"))
from package_inputs import Failure, PATCHED_SOURCES, RFD, ZBUS, metadata, source_tree_sha256

# RustSec a2b2d223. Match only the reviewed local sources and advisories.
# A new or changed entry must be assessed before changing these hashes.
PATCHES = {
    ZBUS: (
        "704298216af8937ad5425de70b09df51211c0f99d313c2843370a21186f5ae06", # Only PINCH64.md link changed.
        {"RUSTSEC-2026-0724.md": "e8ad6ff76c2637020aab6a2526ca3abc66d64e3ddd3eff1762083a9e1fa5e6bc"},
    ),
    RFD: (
        "13d57848c7e0e01e8de8c4319310d647be123e5d36b096514c80b1bb4a1ddaeb",
        {},  # No rfd advisory directory in this revision of RustSec.
    ),
}


def check(packages, root, databases):
    # metadata() also checks the path and license. A local path is not scanned
    # as a registry crate by Cargo Deny; use the database it just checked.
    if PATCHES.keys() != PATCHED_SOURCES.keys():
        raise Failure("local package inventory and patch review differ")
    matches = list(databases.glob("advisory-db-*/crates"))
    if len(matches) != 1 or not matches[0].is_dir():
        raise Failure(f"expected one RustSec crate directory under {databases}")
    for (name, version), (tree, advisories) in PATCHES.items():
        sources = [(p["version"], p["source"]) for p in packages if p["name"] == name]
        if sources != [(version, None)]:
            raise Failure(f"expected the single patched {name}, got {sources}")
        if source_tree_sha256(root / PATCHED_SOURCES[name, version]) != tree:
            raise Failure(f"{name} source changed, review the patch and package inventory")
        folder = matches[0] / name
        actual = {
            path.name: hashlib.sha256(path.read_bytes()).hexdigest()
            for path in folder.iterdir()
        } if folder.exists() else {}
        if actual != advisories:
            raise Failure(f"reassess the {name} patch against RustSec: {sorted(actual)}")


if __name__ == "__main__":
    cargo_home = Path(os.environ.get("CARGO_HOME", Path.home() / ".cargo"))
    try:
        graph = metadata(ROOT, os.environ, "--offline", "--all-features")
        check(graph, ROOT, cargo_home / "advisory-dbs")
    except (Failure, OSError) as error:
        sys.exit(str(error))
    print("Verified the patched crate sources and RustSec advisory inventories.")
