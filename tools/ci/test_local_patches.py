# SPDX-License-Identifier: GPL-3.0-or-later

import hashlib
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

import local_patches


class PatchedDependency(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.packages = []
        self.files = {}
        self.db = self.root / "advisory-db-test" / "crates"
        self.notice = self.db / "rfd/notice.md"
        inventory = {}
        for (name, version), directory in local_patches.PATCHED_SOURCES.items():
            self.packages.append({"name": name, "version": version, "source": None})
            (self.db / name).mkdir(parents=True)
            (self.db / name / "notice.md").write_bytes(b"known")
            source = self.root / directory
            source.mkdir(parents=True)
            self.files[name] = source / "lib.rs"
            self.files[name].write_bytes(b"fixed")
            inventory[name, version] = (
                hashlib.sha256(b"lib.rs\0" + hashlib.sha256(b"fixed").digest()).hexdigest(),
                {"notice.md": hashlib.sha256(b"known").hexdigest()},
            )
        reviewed = patch.object(local_patches, "PATCHES", inventory)
        reviewed.start()
        self.addCleanup(reviewed.stop)

    def check(self, graph=None):
        local_patches.check_sources(self.packages if graph is None else graph, self.root)
        if changed := local_patches.changed_advisories(self.root):
            raise local_patches.Failure(f"reassess {changed}")

    def test_the_source_check_needs_no_advisory_database(self):
        self.db.rename(self.root / "elsewhere")
        local_patches.check_sources(self.packages, self.root)
        with self.assertRaises(local_patches.Failure):
            local_patches.changed_advisories(self.root)
        self.files["rfd"].write_bytes(b"different")
        (self.root / "elsewhere").rename(self.db)
        self.assertEqual(local_patches.changed_advisories(self.root), {})
        (self.db / "rfd/new.md").write_bytes(b"new")
        self.assertEqual(local_patches.changed_advisories(self.root),
                         {local_patches.RFD: ["new.md", "notice.md"]})

    def test_only_one_reviewed_source_can_supply_each_patch(self):
        self.check()
        for source in self.packages:
            registry = dict(source, source="registry")
            other = [p for p in self.packages if p != source]
            for graph in (other, other + [registry], self.packages + [registry]):
                with self.subTest(graph=graph), self.assertRaises(local_patches.Failure):
                    self.check(graph)
            file = self.files[source["name"]]
            file.write_bytes(b"different")
            with self.assertRaises(local_patches.Failure):
                self.check()
            file.write_bytes(b"fixed")
        self.check()

    def test_new_changed_or_missing_known_advisories_need_review(self):
        self.check()
        extra = self.db / "rfd/new.md"
        extra.write_bytes(b"new")
        with self.assertRaises(local_patches.Failure):
            self.check()
        extra.unlink()
        self.notice.write_bytes(b"changed")
        with self.assertRaises(local_patches.Failure):
            self.check()
        self.notice.unlink()
        with self.assertRaises(local_patches.Failure):
            self.check()
        self.notice.parent.rmdir()
        with self.assertRaises(local_patches.Failure):
            self.check()

    def test_missing_empty_advisory_directory_is_distinct_from_missing_database(self):
        folder = self.notice.parent
        self.notice.unlink()
        folder.rmdir()
        tree, _ = local_patches.PATCHES[local_patches.RFD]
        local_patches.PATCHES[local_patches.RFD] = (tree, {})
        self.check()  # rfd had no advisory directory at the reviewed revision.
        folder.mkdir()
        self.check()
        (folder / "new.md").write_bytes(b"new")
        with self.assertRaises(local_patches.Failure):
            self.check()
        (folder / "new.md").unlink()
        folder.rmdir()
        self.db.rename(self.root / "elsewhere")
        with self.assertRaises(local_patches.Failure):
            self.check()

    def test_all_package_patches_must_have_a_review_record(self):
        self.check()
        with patch.object(local_patches, "PATCHES", {}):
            with self.assertRaises(local_patches.Failure):
                self.check()
