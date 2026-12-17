# SPDX-License-Identifier: GPL-3.0-or-later
"""Group a reviewed selection of original physical releases for browsing only."""

import json


def group_releases(root, rows, dat_sha256):
    """Return archive ID to No-Intro parent ID, never guessing on another DAT."""
    path = root / "site/catalog/retail.json"
    if not path.exists():
        return {}
    selection = json.loads(path.read_text(encoding="utf-8"))
    if selection["catalog_sha256"] != dat_sha256:
        return {}

    archives = {row["id"]: row for row in rows}
    filtered = selection["filtered_ids"]
    excluded = [key for ids in selection["excluded"].values() for key in ids]
    if (filtered != sorted(set(filtered)) or len(excluded) != len(set(excluded))
            or not set(excluded) <= set(filtered) <= archives.keys()):
        raise ValueError("Review invalid or duplicate archive IDs in retail.json")

    families = {}
    for key in sorted(set(filtered) - set(excluded)):
        row = archives[key]
        if row["status"] == "baddump":
            raise ValueError(f"Known bad dump {key} cannot be a retail release")
        families[key] = row["parent"] or key
    for key, parent in families.items():
        if families.get(parent) != parent:
            raise ValueError(f"Retail archive {key} needs a selected root parent {parent}")
    return families
