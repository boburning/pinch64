# SPDX-License-Identifier: GPL-3.0-or-later
"""Exercise the reviewed release scope separately from changing evidence."""

import json
from pathlib import Path
import tempfile
import unittest

import build
import catalog
import retail


class RetailSelection(unittest.TestCase):
    def test_current_selection_has_reviewed_families(self):
        manifest, rows = catalog.load_catalog(build.ROOT)
        families = retail.group_releases(build.ROOT, rows, manifest["sha256"])
        self.assertTrue(families, "Review retail.json for this DAT before publishing")
        self.assertEqual(families["0686"], families["0387"])  # Star Fox 64 and Lylatwars
        self.assertEqual(families["0089"], families["0051"])  # USA and Baku Bomberman
        self.assertNotEqual(families["0089"], families["0088"])  # Japan's other Bomberman 64
        self.assertEqual(families["0351"], "0349")  # Daikatana, independent of missing SHA-256
        for key in ("1168", "1070", "1084", "1128", "1066", "1074", "1210", "1161", "0788", "0162"):
            self.assertNotIn(key, families)
        self.assertEqual(retail.group_releases(build.ROOT, rows, "different export"), {})

    def test_scope_rejects_invalid_or_unreviewed_links(self):
        rows = [dict(id="01", parent="", status=""), dict(id="02", parent="01", status="verified")]
        with tempfile.TemporaryDirectory() as path:
            root = Path(path)
            selection = root / "site/catalog/retail.json"
            selection.parent.mkdir(parents=True)
            self.assertEqual(retail.group_releases(root, rows, "new"), {})
            for ids in (["02"], ["01", "02", "03"], ["01", "01"]):
                selection.write_text(json.dumps(dict(catalog_sha256="new", filtered_ids=ids, excluded={})),
                                     encoding="utf-8")
                with self.subTest(ids=ids), self.assertRaises(ValueError):
                    retail.group_releases(root, rows, "new")
            selection.write_text(json.dumps(dict(catalog_sha256="new", filtered_ids=["01", "02"], excluded={})),
                                 encoding="utf-8")
            self.assertEqual(retail.group_releases(root, rows, "new"), {"01": "01", "02": "01"})
            rows[1]["status"] = "baddump"
            with self.assertRaisesRegex(ValueError, "bad dump"):
                retail.group_releases(root, rows, "new")
