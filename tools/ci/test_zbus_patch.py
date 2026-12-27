# SPDX-License-Identifier: GPL-3.0-or-later

import hashlib
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

import zbus_patch


class PatchedDependency(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.packages = [{"name": "zbus", "version": "5.19.0", "source": None}]
        source = self.root / zbus_patch.ZBUS_SOURCE
        source.mkdir(parents=True)
        self.file = source / "lib.rs"
        self.file.write_bytes(b"fixed")
        self.db = self.root / "advisory-db-test" / "crates" / "zbus"
        self.db.mkdir(parents=True)
        self.notice = self.db / "notice.md"
        self.notice.write_bytes(b"known")
        inventory = patch.multiple(
            zbus_patch,
            PATCH=hashlib.sha256(b"lib.rs\0" + hashlib.sha256(b"fixed").digest()).hexdigest(),
            ADVISORIES={"notice.md": hashlib.sha256(b"known").hexdigest()},
        )
        inventory.start()
        self.addCleanup(inventory.stop)

    def check(self):
        zbus_patch.check(self.packages, self.root, self.root)

    def test_only_the_reviewed_patch_can_supply_zbus(self):
        self.check()
        registry = dict(self.packages[0], source="registry")
        for graph in ([], [registry], self.packages + [registry]):
            with self.assertRaises(zbus_patch.Failure):
                zbus_patch.check(graph, self.root, self.root)
        self.file.write_bytes(b"different")
        with self.assertRaises(zbus_patch.Failure):
            self.check()

    def test_new_changed_or_missing_advisories_need_review(self):
        self.check()
        extra = self.db / "new.md"
        extra.write_bytes(b"new")
        with self.assertRaises(zbus_patch.Failure):
            self.check()
        extra.unlink()
        self.notice.write_bytes(b"changed")
        with self.assertRaises(zbus_patch.Failure):
            self.check()
        self.notice.unlink()
        with self.assertRaises(zbus_patch.Failure):
            self.check()
        self.db.rmdir()
        with self.assertRaises(zbus_patch.Failure):
            self.check()
