# SPDX-License-Identifier: GPL-3.0-or-later
import hashlib
import json
import subprocess
import sys
import tempfile
import unittest
import zipfile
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

    def write_inputs(self, temp):
        """Stand-in Linux and Windows build folders for commit A."""
        linux, windows = Path(temp) / "linux", Path(temp) / "windows"
        linux.mkdir()
        windows.mkdir()
        self.pinned = fake_sources(linux)
        for name in release.asset_names(A[:12]):
            if name in self.pinned:
                continue
            for folder in (linux, windows):
                if folder.name not in name and ("linux" in name or "windows" in name):
                    continue
                path = folder / name
                if name.endswith("-symbols.zip"):
                    with zipfile.ZipFile(path, "w") as archive:
                        archive.writestr(zipfile.ZipInfo("SYMBOLS.json", (2026, 12, 18, 12, 3, 48)), folder.name)
                        archive.writestr(zipfile.ZipInfo("key/core.debug", (2026, 12, 18, 12, 3, 48)), b"debug " + name.encode())
                else:
                    path.write_bytes(folder.name.encode() + b" " + name.encode())
        return linux, windows

    def test_assets_get_plain_names_with_sums_and_notes(self):
        tag = "v0.1.0-preview.4"
        with tempfile.TemporaryDirectory() as temp:
            linux, windows = self.write_inputs(temp)
            out = Path(temp) / "out"
            published, sources = release.assemble(A, tag, out, [linux, windows])
            names = [path.name for path in published]
            self.assertEqual(names, [
                "Pinch64-0.1.0-preview.4-Windows-x64.zip",
                "Pinch64-0.1.0-preview.4-Linux-x64.tar.gz",
                "Pinch64-RetroArch-core-0.1.0-preview.4-Windows-x64.zip",
                "Pinch64-RetroArch-core-0.1.0-preview.4-Linux-x64.zip",
                "Pinch64-0.1.0-preview.4-source.tar.gz",
                "Pinch64-0.1.0-preview.4-debug-symbols.zip",
                "SHA256SUMS",
            ])
            self.assertTrue(all(path.parent == out / "release" for path in published))
            self.assertEqual(
                (out / "release/Pinch64-0.1.0-preview.4-source.tar.gz").read_bytes(),
                f"linux pinch64-{A[:12]}-source.tar.gz".encode(),
            )
            self.assertEqual(
                (out / "release/Pinch64-0.1.0-preview.4-Windows-x64.zip").read_bytes(),
                f"windows pinch64-qt-{A[:12]}-x86_64-pc-windows-msvc.zip".encode(),
            )
            sums = (out / "release/SHA256SUMS").read_text(encoding="utf-8").splitlines()
            self.assertEqual(len(sums), 6)
            for line, path in zip(sums, published):
                self.assertEqual(line, hashlib.sha256(path.read_bytes()).hexdigest() + "  " + path.name)
            text = (out / "release/NOTES.md").read_text(encoding="utf-8")
            self.assertIn(f"/commit/{A}", text)
            self.assertIn(tag, text)
            self.assertIn("Which download do I need?", text)
            for name in names[:4]:
                self.assertIn(f"[`{name}`](https://github.com/boburning/pinch64/releases/download/{tag}/{name})", text)
            self.assertIn(f"/releases/tag/{release.qt_sources_tag()}", text)
            self.assertNotIn("everywhere-src", text)
            self.assertEqual([path.name for path in sources], sorted(self.pinned) + ["SHA256SUMS"])
            self.assertTrue(all(path.parent == out / "qt-sources" for path in sources))
            qt_sums = (out / "qt-sources/SHA256SUMS").read_text(encoding="utf-8").splitlines()
            self.assertEqual(qt_sums, [f"{self.pinned[name]}  {name}" for name in sorted(self.pinned)])
            qt_text = (out / "qt-sources/NOTES.md").read_text(encoding="utf-8")
            self.assertTrue(qt_text.startswith("**You don't need these files to play.**"))
            self.assertRegex(release.qt_title(), r"^Qt \d+\.\d+\.\d+ source code \(license requirement\)$")

    def test_the_symbols_merge_into_one_reproducible_archive(self):
        with tempfile.TemporaryDirectory() as temp:
            linux, windows = self.write_inputs(temp)
            first, _ = release.assemble(A, "v0.1.0-preview.4", Path(temp) / "one", [linux, windows])
            second, _ = release.assemble(A, "v0.1.0-preview.4", Path(temp) / "two", [linux, windows])
            self.assertEqual(first[5].read_bytes(), second[5].read_bytes())
            with zipfile.ZipFile(first[5]) as merged:
                self.assertEqual(merged.namelist(), [
                    "linux-x64/SYMBOLS.json", "linux-x64/key/core.debug",
                    "windows-x64/SYMBOLS.json", "windows-x64/key/core.debug",
                ])
                self.assertEqual(merged.read("windows-x64/SYMBOLS.json"), b"windows")
                self.assertEqual(merged.getinfo("linux-x64/key/core.debug").date_time, (2026, 12, 18, 12, 3, 48))

    def test_the_qt_sources_tag_changes_with_any_pin_but_not_their_order(self):
        with mock.patch.object(release, "qt_source_names", ORIGINAL):
            real = release.qt_sources_tag()
        self.assertRegex(real, r"^qt-sources-6\.12\.1-[0-9a-f]{8}$")
        self.pinned = {"qtbase.tar.xz": "1" * 64, "icu.tgz": "2" * 64}
        tag = release.qt_sources_tag()
        self.pinned = {"icu.tgz": "2" * 64, "qtbase.tar.xz": "1" * 64}
        self.assertEqual(release.qt_sources_tag(), tag)
        for changed in (
            {"icu.tgz": "3" * 64, "qtbase.tar.xz": "1" * 64},
            {"icu.tgz": "2" * 64, "qtbase.tar.xz": "1" * 64, "qtsvg.tar.xz": "4" * 64},
        ):
            self.pinned = changed
            self.assertNotEqual(release.qt_sources_tag(), tag)
            self.assertTrue(release.qt_sources_tag().startswith("qt-sources-6.12.1-"))

    def test_a_published_qt_sources_release_must_hold_the_pinned_files(self):
        with tempfile.TemporaryDirectory() as temp:
            linux, windows = self.write_inputs(temp)
            _, sources = release.assemble(A, "v0.1.0-preview.4", Path(temp) / "out", [linux, windows])
            folder = sources[0].parent

            def published(**changes):
                assets = [{
                    "name": path.name, "state": "uploaded", "size": path.stat().st_size,
                    "digest": "sha256:" + hashlib.sha256(path.read_bytes()).hexdigest(),
                } for path in sources]
                for asset in assets:
                    asset.update(changes.get(asset["name"], {}))
                return {"tag_name": "qt-sources-6.12.1", "assets": assets}

            release.check_qt_sources(published(), folder)
            unreported = published(**{path.name: {"digest": None} for path in sources})
            release.check_qt_sources(unreported, folder)
            for changes, error in (
                ({"icu4c-73_2-src.tgz": {"digest": "sha256:" + "0" * 64}}, "icu4c-73_2-src.tgz in release"),
                ({"icu4c-73_2-src.tgz": {"size": 1, "digest": None}}, "icu4c-73_2-src.tgz in release"),
                ({"icu4c-73_2-src.tgz": {"state": "open"}}, "not the pinned"),
            ):
                with self.subTest(changes=changes), self.assertRaisesRegex(release.Failure, error):
                    release.check_qt_sources(published(**changes), folder)
            extra = published()
            extra["assets"].append({"name": "other.tar.xz", "state": "uploaded", "size": 1, "digest": None})
            with self.assertRaisesRegex(release.Failure, "not the pinned"):
                release.check_qt_sources(extra, folder)

    def test_the_command_line_prints_paths_under_out(self):
        with tempfile.TemporaryDirectory() as temp:
            linux, windows = self.write_inputs(temp)
            sources = json.dumps(self.pinned)
            script = (
                "import json, sys; sys.path.insert(0, sys.argv[1]); import release;"
                f"release.qt_source_names = lambda: json.loads({sources!r});"
                "sys.argv = sys.argv[1:]; sys.exit(release.main())"
            )
            out = subprocess.run(
                [sys.executable, "-I", "-B", "-c", script, str(Path(release.__file__).parent), "assemble",
                 "--commit", A, "--tag", "v0.1.0-preview.4", "--out", str(Path(temp) / "out"),
                 str(linux), str(windows)],
                check=True, capture_output=True, text=True,
            ).stdout.splitlines()
            self.assertEqual(out[0], "release/Pinch64-0.1.0-preview.4-Windows-x64.zip")
            self.assertEqual(out[6], "release/SHA256SUMS")
            self.assertEqual(out[7:], [f"qt-sources/{name}" for name in sorted(self.pinned)] + ["qt-sources/SHA256SUMS"])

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
