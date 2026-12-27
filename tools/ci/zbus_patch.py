# SPDX-License-Identifier: GPL-3.0-or-later
"""Keep the patched Linux desktop library tied to its source and upstream advisories."""

import hashlib
import os
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "tools" / "package"))
from package_inputs import Failure, ZBUS, ZBUS_SOURCE, metadata, source_tree_sha256

# The exact backport reviewed against the D-Bus header field table.
PATCH = "20e0dc6a36fc1be1f331f06630d05e6532ec02dd048f29768b72b23f8377607c"
# RustSec a2b2d223. Any change requires reassessing the local backport.
ADVISORIES = {
    "RUSTSEC-2026-0724.md": "e8ad6ff76c2637020aab6a2526ca3abc66d64e3ddd3eff1762083a9e1fa5e6bc",
}


def check(packages, root, databases):
    # metadata() also checks the path and license. Reject another version
    # anywhere in the graph, including target-specific and optional edges.
    sources = [(p["version"], p["source"]) for p in packages if p["name"] == ZBUS[0]]
    if sources != [(ZBUS[1], None)]:
        raise Failure(f"expected the single patched zbus, got {sources}")
    if source_tree_sha256(root / ZBUS_SOURCE) != PATCH:
        raise Failure("zbus source changed, review the patch and package inventory")

    # Cargo Deny scans the registry. Watch the same database after its
    # normal online check so a path patch cannot hide a future advisory.
    matches = list(databases.glob("advisory-db-*/crates/zbus"))
    if len(matches) != 1:
        raise Failure(f"expected one RustSec zbus directory under {databases}")
    actual = {
        path.name: hashlib.sha256(path.read_bytes()).hexdigest()
        for path in matches[0].iterdir()
    }
    if actual != ADVISORIES:
        raise Failure(f"reassess the zbus patch against RustSec: {sorted(actual)}")


if __name__ == "__main__":
    cargo_home = Path(os.environ.get("CARGO_HOME", Path.home() / ".cargo"))
    try:
        graph = metadata(ROOT, os.environ, "--offline", "--all-features")
        check(graph, ROOT, cargo_home / "advisory-dbs")
    except (Failure, OSError) as error:
        sys.exit(str(error))
    print("Verified the patched zbus source and RustSec advisory inventory.")
