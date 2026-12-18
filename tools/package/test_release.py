# SPDX-License-Identifier: GPL-3.0-or-later
import hashlib
import subprocess
import sys
import tempfile
import unittest
from unittest import mock
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import release

ORIGINAL = release.qt_source_names

A = "a" * 40
B = "b" * 40


class Plan(unittest.TestCase):
    def test_the_first_preview_is_one(self):
        self.assertEqual(release.plan("workflow_dispatch", "refs/heads/main", A, "0.1.0", {}), ("v0.1.0-preview.1", True))
        self.assertEqual(release.plan("schedule", "refs/heads/main", A, "0.1.0", {}), ("v0.1.0-preview.1", True))

    def test_numbers_follow_the_highest_preview_of_this_version(self):
        tags = {
            "v0.1.0-preview.1": B,
            "v0.1.0-preview.10": B,
            "v0.1.0-preview.2": B,
            "v0.2.0-preview.40": B,
            "v0.1.0-preview.03": B,
            "v0.1.0": B,
            "nightly": B,
        }
        self.assertEqual(release.plan("schedule", "refs/heads/main", A, "0.1.0", tags), ("v0.1.0-preview.11", True))

    def test_a_schedule_skips_an_unchanged_commit_but_a_manual_run_does_not(self):
        tags = {"v0.1.0-preview.1": B, "v0.1.0-preview.2": A}
        self.assertEqual(release.plan("schedule", "refs/heads/main", A, "0.1.0", tags), ("v0.1.0-preview.3", False))
        self.assertEqual(release.plan("workflow_dispatch", "refs/heads/main", A, "0.1.0", tags), ("v0.1.0-preview.3", True))
        # Only the latest preview counts.
        tags = {"v0.1.0-preview.1": A, "v0.1.0-preview.2": B}
        self.assertEqual(release.plan("schedule", "refs/heads/main", A, "0.1.0", tags), ("v0.1.0-preview.3", True))

    def test_a_pushed_tag_names_itself_and_must_be_a_preview_of_this_version(self):
        self.assertEqual(release.plan("push", "refs/tags/v0.1.0-preview.7", A, "0.1.0", {}), ("v0.1.0-preview.7", True))
        for ref in (
            "refs/heads/main",
            "refs/tags/v0.1.0",
            "refs/tags/vtest",
            "refs/tags/v0.2.0-preview.1",
            "refs/tags/v0.1.0-preview.0",
            "refs/tags/v0.1.0-preview.01",
        ):
            with self.assertRaises(release.Failure, msg=ref):
                release.plan("push", ref, A, "0.1.0", {})

    def test_numbered_previews_come_only_from_main(self):
        for event in ("schedule", "workflow_dispatch"):
            with self.assertRaises(release.Failure):
                release.plan(event, "refs/heads/feature", A, "0.1.0", {})

    def test_ls_remote_prefers_the_peeled_commit(self):
        listing = f"{B}\trefs/tags/v0.1.0-preview.1\n{A}\trefs/tags/v0.1.0-preview.1^{{}}\n{B}\trefs/tags/v0.1.0-preview.2\n"
        self.assertEqual(release.remote_tags(listing), {"v0.1.0-preview.1": A, "v0.1.0-preview.2": B})
        listing = f"{A}\trefs/tags/v0.1.0-preview.1^{{}}\n{B}\trefs/tags/v0.1.0-preview.1\n"
        self.assertEqual(release.remote_tags(listing), {"v0.1.0-preview.1": A})

    def test_the_workspace_version_must_be_plain(self):
        self.assertEqual(release.workspace_version('[workspace.package]\nversion = "0.1.0"\n'), "0.1.0")
        for text in ('[workspace.package]\nversion = "0.1.0-rc.1"\n', "[package]\nversion = '1.0.0'\n"):
            with self.assertRaises(release.Failure):
                release.workspace_version(text)


class Cli(unittest.TestCase):
    def test_plan_reads_the_given_version_and_reports_the_latest_preview(self):
        with tempfile.TemporaryDirectory() as temp:
            tags, cargo = Path(temp) / "tags", Path(temp) / "Cargo.toml"
            tags.write_text(f"{B}\trefs/tags/v0.2.0-preview.1\n{A}\trefs/tags/v0.1.0-preview.4\n")
            cargo.write_text('[workspace.package]\nversion = "0.2.0"\n')
            out = subprocess.run(
                [sys.executable, "-I", "-B", release.__file__, "plan", "--event", "schedule",
                 "--ref", "refs/heads/main", "--commit", A, "--tags", tags, "--cargo-toml", cargo],
                check=True, capture_output=True, text=True,
            ).stdout
        self.assertEqual(out.splitlines(), ["tag=v0.2.0-preview.2", "build=true", f"latest={B}"])


QT_SOURCES = ("qtbase-everywhere-src-6.12.1.tar.xz", "icu4c-73_2-src.tgz")


def fake_sources(folder):
    """Write stand-in Qt and ICU archives and pin their digests."""
    pinned = {}
    for name in QT_SOURCES:
        data = b"upstream " + name.encode()
        (Path(folder) / name).write_bytes(data)
        pinned[name] = hashlib.sha256(data).hexdigest()
    return pinned


class Assemble(unittest.TestCase):
    def setUp(self):
        self.pinned = {}
        patcher = mock.patch.object(release, "qt_source_names", lambda: self.pinned)
        patcher.start()
        self.addCleanup(patcher.stop)

    def test_the_real_source_pins_come_from_qt_py(self):
        with mock.patch.object(release, "qt_source_names", ORIGINAL):
            names = release.qt_source_names()
        self.assertIn("qttranslations-everywhere-src-6.12.1.tar.xz", names)
        self.assertIn("icu4c-73_2-src.tgz", names)
        self.assertEqual(len(names), 5)

    def test_assets_come_from_linux_first_with_sums_and_notes(self):
        c12 = A[:12]
        with tempfile.TemporaryDirectory() as temp:
            linux, windows, out = (Path(temp) / name for name in ("linux", "windows", "out"))
            linux.mkdir()
            windows.mkdir()
            self.pinned = fake_sources(linux)
            for name in release.asset_names(c12):
                if name in self.pinned:
                    continue
                if "windows" not in name:
                    (linux / name).write_bytes(b"linux " + name.encode())
                if "linux" not in name:
                    (windows / name).write_bytes(b"windows " + name.encode())
            written = release.assemble(A, "v0.1.0-preview.1", out, [linux, windows])
            self.assertEqual([path.name for path in written], release.asset_names(c12) + ["SHA256SUMS"])
            source = f"pinch64-{c12}-source.tar.gz"
            self.assertEqual((out / source).read_bytes(), b"linux " + source.encode())
            sums = (out / "SHA256SUMS").read_text(encoding="utf-8").splitlines()
            self.assertEqual(len(sums), 9)
            for line, name in zip(sums, release.asset_names(c12)):
                self.assertEqual(line, hashlib.sha256((out / name).read_bytes()).hexdigest() + "  " + name)
            text = (out / "NOTES.md").read_text(encoding="utf-8")
            self.assertIn(f"/commit/{A}", text)
            self.assertIn("v0.1.0-preview.1", text)

    def test_a_changed_qt_source_fails(self):
        c12 = A[:12]
        with tempfile.TemporaryDirectory() as temp:
            self.pinned = fake_sources(temp)
            for name in release.asset_names(c12):
                if name not in self.pinned:
                    (Path(temp) / name).write_bytes(b"x")
            (Path(temp) / "icu4c-73_2-src.tgz").write_bytes(b"changed")
            with self.assertRaisesRegex(release.Failure, "icu4c-73_2-src.tgz is not the pinned"):
                release.find_assets(c12, [temp])

    def test_a_missing_asset_fails(self):
        with tempfile.TemporaryDirectory() as temp:
            (Path(temp) / f"pinch64-{A[:12]}-source.tar.gz").write_bytes(b"x")
            with self.assertRaisesRegex(release.Failure, "windows-x86_64.zip"):
                release.find_assets(A[:12], [temp])


if __name__ == "__main__":
    unittest.main()
