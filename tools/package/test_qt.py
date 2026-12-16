# SPDX-License-Identifier: GPL-3.0-or-later
"""Package contract checks without an SDK or display."""

import contextlib
import hashlib
import io
import json
import os
import subprocess
import tarfile
import tempfile
import unittest
import zipfile
from pathlib import Path
from unittest.mock import patch

import qt


class Candidate(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name).resolve()
        self.info = {"commit": "f" * 40, "source_date_epoch": 1700000000}

    def stage(self, name):
        work = self.root / name
        files = [
            "bin/qt.conf",
            "qml/QtQuick/Controls/Basic/qmldir",
            qt.PLAYER,
        ]
        if qt.WINDOWS:
            files += ["bin/Qt6Core.dll", "bin/Qt6Quick.dll", "plugins/platforms/qwindows.dll"]
        else:
            files += ["lib/libQt6Core.so.6", "lib/libQt6Quick.so.6", "plugins/platforms/libqxcb.so"]
        for file in files:
            path = work / "stage" / file
            path.parent.mkdir(exist_ok=True, parents=True)
            path.write_bytes(file.encode())
        (work / "stage" / qt.PLAYER).chmod(0o755)
        return work

    def package(self, work):
        with contextlib.redirect_stdout(io.StringIO()):
            return qt.pack(work, self.info.copy())

    def test_source_excludes_local_edits_and_extra_files(self):
        def git(*args):
            subprocess.run(["git", *args], cwd=self.root, check=True, capture_output=True)

        git("init", "-q")
        source = self.root / "tracked"
        source.write_bytes(b"original")
        git("add", "--", "tracked")
        git("-c", "user.name=Test", "-c", "user.email=test@example.invalid",
            "-c", "commit.gpgSign=false", "-c", "core.hooksPath=/dev/null",
            "commit", "-qm", "initial")
        source.write_bytes(b"edited")
        (self.root / "extra").write_bytes(b"untracked")
        dest = self.root / "export"
        qt.export(self.root, "HEAD", dest)
        self.assertEqual([p.name for p in dest.iterdir()], ["tracked"])
        self.assertEqual((dest / "tracked").read_bytes(), b"original")
        self.assertEqual(source.read_bytes(), b"edited")

    def test_repeatable_roundtrip_records_installed_bytes(self):
        builds = []
        for i, directory in enumerate(["first", "different path"]):
            work = self.stage(directory)
            player = work / "stage" / qt.PLAYER
            os.utime(player, (10000 + i, 10000 + i))
            if not qt.WINDOWS:
                so = work / "stage/lib/libQt6Core.so.6"
                so.rename(so.with_suffix(".6.12.1"))
                so.symlink_to("libQt6Core.so.6.12.1")
            output = self.package(work)
            builds.append(output.read_bytes())
            tree = work / "unpacked"
            manifest = json.loads((tree / "MANIFEST.json").read_bytes())
            self.assertEqual(manifest["commit"], "f" * 40)
            files = manifest["files"]
            self.assertEqual(files[qt.PLAYER]["sha256"], hashlib.sha256(qt.PLAYER.encode()).hexdigest())
            self.assertNotIn("MANIFEST.json", files)
            self.assertEqual((tree / qt.PLAYER).read_bytes(), qt.PLAYER.encode())
            if not qt.WINDOWS:
                self.assertTrue(os.access(tree / qt.PLAYER, os.X_OK))
                self.assertEqual(os.readlink(tree / "lib/libQt6Core.so.6"), "libQt6Core.so.6.12.1")
                with tarfile.open(output) as tar:
                    self.assertEqual(tar.getmember(qt.PLAYER).mode, 0o755)
                    self.assertEqual(tar.getmember(qt.PLAYER).mtime, 1700000000)
        self.assertEqual(builds[0], builds[1])

    @patch.object(qt, "WINDOWS", True)
    @patch.object(qt, "PLAYER", "bin/pinch64.exe")
    def test_windows_zip_has_deployed_runtime_and_not_the_build(self):
        work = self.stage("windows")
        (work / "test.z64").write_bytes(b"test fixture")
        with zipfile.ZipFile(self.package(work)) as z:
            self.assertIn("plugins/platforms/qwindows.dll", z.namelist())
            self.assertIn("bin/pinch64.exe", z.namelist())
            self.assertNotIn("test.z64", z.namelist())
            self.assertIsNone(z.testzip())

    def test_nested_scan_failure_prevents_completion(self):
        work = self.stage("unreadable")
        layouts = work / "stage/qml/QtQuick/Layouts"
        layouts.mkdir()
        (layouts / "qmldir").write_bytes(b"module QtQuick.Layouts")
        scan = os.scandir

        def unreadable(path):
            if Path(path) == layouts:
                raise PermissionError("Layouts")
            return scan(path)

        with patch.object(os, "scandir", unreadable):
            with self.assertRaisesRegex(PermissionError, "Layouts"):
                self.package(work)
        self.assertEqual(list(work.glob("pinch64-*")), [])

    def test_missing_qml_rejects_the_candidate(self):
        work = self.stage("missing")
        (work / "stage/qml/QtQuick/Controls/Basic/qmldir").unlink()
        with self.assertRaisesRegex(qt.Failure, "qmldir"):
            self.package(work)
        self.assertFalse((work / "unpacked").exists())

    @unittest.skipIf(qt.WINDOWS, "Linux shared library links")
    def test_unsafe_and_broken_links(self):
        work = self.stage("links")
        (work / "other").write_bytes(b"other")
        for target in ("../../other", "missing", str(work / "stage/bin/qt.conf")):
            link = work / "stage/lib/another"
            link.symlink_to(target)
            with self.assertRaisesRegex(qt.Failure, "unexpected link"):
                self.package(work)
            link.unlink()

    def test_reject_corrupt_extraction_before_naming_the_archive(self):
        work = self.stage("broken")
        run = subprocess.run

        def damaged(*args, **kwargs):
            run(*args, **kwargs)
            (work / "unpacked" / qt.PLAYER).write_bytes(b"other bytes")

        with patch.object(subprocess, "run", damaged):
            with self.assertRaisesRegex(qt.Failure, "archive mismatch: bin/pinch64"):
                self.package(work)
        self.assertEqual(list(work.glob("pinch64-*")), [])
