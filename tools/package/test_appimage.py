# SPDX-License-Identifier: GPL-3.0-or-later
import configparser
import gzip
import hashlib
import io
import json
import os
import shutil
import struct
import sys
import tarfile
import tempfile
import unittest
import unittest.mock
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import appimage
import check_player
from test_check_player import player_files

SQUASHFS_TOOLS = shutil.which("mksquashfs") and shutil.which("unsquashfs")


def runtime(body=b"code", last_section=None):
    """A 64-bit little-endian ELF header with AppImage magic, `body`, then one
    section header for a section at (offset, size) `last_section`."""
    header = bytearray(64)
    header[:4] = b"\x7fELF"
    header[4], header[5] = 2, 1
    header[8:11] = b"AI\x02"
    struct.pack_into("<Q", header, 0x28, 64 + len(body))
    struct.pack_into("<HH", header, 0x3A, 64, 1)
    section = bytearray(64)
    struct.pack_into("<QQ", section, 0x18, *(last_section or (64, len(body))))
    return bytes(header) + body + bytes(section)


def tar_gz(path, files, top):
    """A tar.gz without folder entries, like player.py's, with fixed times."""
    with path.open("wb") as raw, gzip.GzipFile(filename="", mode="wb", fileobj=raw, mtime=0) as data:
        with tarfile.open(fileobj=data, mode="w") as tar:
            for name, content in files.items():
                item = tarfile.TarInfo(f"{top}/{name}" if top else name)
                item.size = len(content)
                item.mode = 0o755 if name.startswith("bin/") else 0o644
                tar.addfile(item, io.BytesIO(content))


class Runtime(unittest.TestCase):
    def test_the_image_starts_after_the_section_headers(self):
        self.assertEqual(appimage.elf_size(runtime(b"x" * 100)), 64 + 100 + 64)

    def test_or_after_a_last_section_beyond_them(self):
        # As runtime.c's read_elf64: whichever ends later.
        self.assertEqual(appimage.elf_size(runtime(b"x" * 100, last_section=(200, 1000))), 1200)

    def test_truncated_headers_are_refused(self):
        for size in (0, 4, 11, 63):
            with self.subTest(size=size), self.assertRaisesRegex(appimage.Failure, "truncated"):
                appimage.elf_size(runtime()[:size])
        with self.assertRaisesRegex(appimage.Failure, "truncated"):
            appimage.elf_size(runtime()[:-1])

    def test_the_build_script_uses_the_pinned_archives(self):
        script = (Path(appimage.__file__).parent / "appimage/build-runtime.sh").read_text()
        for name in appimage.SOURCES:
            if not name.startswith("musl-"):
                self.assertIn(f"/in/{name}", script)
        self.assertIn("/in/type2-runtime-", script)
        self.assertIn('grep -qx "$MUSL_DEV"', script)

    def test_other_executables_are_refused(self):
        for offset in (0, 4, 8):
            data = bytearray(runtime())
            data[offset] ^= 0xFF
            with self.subTest(offset=offset), self.assertRaises(appimage.Failure):
                appimage.elf_size(bytes(data))


class SourceBundle(unittest.TestCase):
    TAG = "v0.1.0-preview.9"
    COMMIT = "a" * 40
    ROOT = "Pinch64-0.1.0-preview.9-AppImage-runtime-source"

    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.temp = Path(temp.name)
        self.sources = {}
        for name in appimage.PUBLISHED:
            path = self.temp / name
            path.write_bytes(f"original source bytes: {name}\n".encode())
            self.sources[name] = path
        pins = {
            name: (url, hashlib.sha256(self.sources[name].read_bytes()).hexdigest(), *rest)
            for name, (url, _, *rest) in appimage.SOURCES.items()
        }
        patcher = unittest.mock.patch.dict(appimage.SOURCES, pins)
        patcher.start()
        self.addCleanup(patcher.stop)

    def bundle(self, name="sources.tar.gz"):
        out = self.temp / name
        appimage.bundle_sources(self.sources, out, self.TAG, self.COMMIT)
        return out

    def unpack(self, archive=None):
        out = self.temp / "unpacked"
        out.mkdir()
        with tarfile.open(archive or self.bundle()) as tar:
            tar.extractall(out, filter="data")
        return out / self.ROOT

    def test_bundle_preserves_sources_markers_and_reconstruction_identity(self):
        directory = self.unpack()
        self.assertEqual(
            {path.name for path in directory.iterdir()},
            {*self.sources, "README.md", "SOURCES.json", "type2-runtime.commit", "aports.commit"},
        )
        for name, original in self.sources.items():
            self.assertEqual((directory / name).read_bytes(), original.read_bytes())
        self.assertEqual((directory / "type2-runtime.commit").read_text(), appimage.RUNTIME_COMMIT + "\n")
        self.assertEqual((directory / "aports.commit").read_text(), appimage.APORTS_COMMIT + "\n")
        index = appimage.check_extracted_sources(directory)
        self.assertEqual(index["pinch64"], self.COMMIT)
        self.assertEqual(index["release"], self.TAG)
        self.assertEqual(index["sources"], {
            name: hashlib.sha256(path.read_bytes()).hexdigest() for name, path in self.sources.items()
        })
        guide = (directory / "README.md").read_text()
        self.assertIn("Pinch64-0.1.0-preview.9-source.tar.gz", guide)
        self.assertIn("prepare-sources RUNTIME_SOURCES", guide)
        self.assertIn("not entirely offline", guide)
        self.assertNotIn(str(self.temp), guide)

    def test_bundle_is_independent_of_paths_order_permissions_and_times(self):
        first = self.bundle()
        alternate = self.temp / "other-inputs"
        alternate.mkdir()
        sources = {}
        for name, original in reversed(list(self.sources.items())):
            path = alternate / name
            path.write_bytes(original.read_bytes())
            path.chmod(0o600)
            os.utime(path, (1, 1))
            sources[name] = path
        second = self.temp / "another-name.tar.gz"
        old_mask = os.umask(0o077)
        try:
            appimage.bundle_sources(sources, second, self.TAG, self.COMMIT)
        finally:
            os.umask(old_mask)
        self.assertEqual(first.read_bytes(), second.read_bytes())
        with tarfile.open(second) as tar:
            entries = tar.getmembers()
            self.assertEqual([entry.name for entry in entries], sorted(entry.name for entry in entries))
            for entry in entries:
                self.assertEqual((entry.mode, entry.uid, entry.gid, entry.mtime), (0o644, 0, 0, 0))

    def test_bundle_needs_the_exact_six_regular_input_files(self):
        out = self.temp / "rejected.tar.gz"
        missing = dict(self.sources)
        missing.pop(appimage.RUNTIME_SOURCE)
        extra = {**self.sources, "unrelated.tar.gz": next(iter(self.sources.values()))}
        for sources in (missing, extra):
            with self.subTest(names=list(sources)), self.assertRaisesRegex(appimage.Failure, "exactly the six"):
                appimage.bundle_sources(sources, out, self.TAG, self.COMMIT)
            self.assertFalse(out.exists())
        self.sources[appimage.RUNTIME_SOURCE].unlink()
        with self.assertRaisesRegex(appimage.Failure, "missing regular"):
            appimage.bundle_sources(self.sources, out, self.TAG, self.COMMIT)
        self.assertFalse(out.exists())

    def test_bundle_readback_rejects_missing_extra_duplicate_and_changed_members(self):
        archive = self.bundle()
        with tarfile.open(archive) as tar:
            members = [(entry.name, tar.extractfile(entry).read()) for entry in tar]
        runtime_name = f"{self.ROOT}/{appimage.RUNTIME_SOURCE}"
        runtime_member = next(item for item in members if item[0] == runtime_name)
        variants = {
            "missing": [item for item in members if item[0] != runtime_name],
            "extra": [*members, (f"{self.ROOT}/unexpected", b"extra")],
            "duplicate": [*members, runtime_member],
            "changed": [(name, b"changed" if name == runtime_name else data) for name, data in members],
            "outside": [*members, ("../outside", b"extra")],
        }
        for kind, entries in variants.items():
            changed = self.temp / f"{kind}.tar.gz"
            with tarfile.open(changed, "w:gz") as tar:
                for name, data in entries:
                    entry = tarfile.TarInfo(name)
                    entry.mode = 0o644
                    entry.size = len(data)
                    tar.addfile(entry, io.BytesIO(data))
            with self.subTest(kind=kind), self.assertRaises(appimage.Failure):
                appimage.check_source_bundle(changed, self.sources, self.TAG, self.COMMIT)

    def test_extracted_inventory_and_metadata_are_checked_before_network_access(self):
        directory = self.unpack()
        for name, replacement in (
            ("unexpected", b"extra"),
            ("type2-runtime.commit", b"b" * 40 + b"\n"),
            ("SOURCES.json", b"[]"),
            (appimage.RUNTIME_SOURCE, b"changed archive"),
        ):
            path = directory / name
            original = path.read_bytes() if path.exists() else None
            path.write_bytes(replacement)
            with self.subTest(name=name), unittest.mock.patch.object(appimage, "download") as download:
                with self.assertRaises(appimage.Failure):
                    appimage.prepare_sources(directory)
                download.assert_not_called()
            if original is None:
                path.unlink()
            else:
                path.write_bytes(original)
        marker = directory / "aports.commit"
        marker.unlink()
        with self.assertRaisesRegex(appimage.Failure, "inventory"):
            appimage.check_extracted_sources(directory)

    def test_a_rewritten_index_cannot_replace_pinned_library_sources(self):
        directory = self.unpack()
        name = next(iter(appimage.SOURCES))
        data = b"replacement library"
        (directory / name).write_bytes(data)
        index_path = directory / "SOURCES.json"
        index = json.loads(index_path.read_bytes())
        index["sources"][name] = hashlib.sha256(data).hexdigest()
        index_path.write_bytes((json.dumps(index, sort_keys=True, indent=2) + "\n").encode())
        with self.assertRaisesRegex(appimage.Failure, "unexpected SHA-256"):
            appimage.check_extracted_sources(directory)
        index["runtime"] = "b" * 40
        index_path.write_bytes((json.dumps(index, sort_keys=True, indent=2) + "\n").encode())
        with self.assertRaisesRegex(appimage.Failure, "pinned build inputs"):
            appimage.check_extracted_sources(directory)

    def test_prepare_command_fetches_only_the_build_root_and_reuses_it(self):
        root_bytes = b"separate build root"
        alpine = (appimage.ALPINE[0], "https://example.invalid/root.tar.gz", hashlib.sha256(root_bytes).hexdigest())

        def fetch(url, digest, path):
            self.assertEqual((url, digest), alpine[1:])
            path.write_bytes(root_bytes)

        with unittest.mock.patch.object(appimage, "ALPINE", alpine):
            directory = self.unpack()
            with unittest.mock.patch.object(appimage, "download", side_effect=fetch) as download:
                with unittest.mock.patch.object(sys, "argv", ["appimage.py", "prepare-sources", str(directory)]):
                    with unittest.mock.patch.object(sys, "stdout", io.StringIO()):
                        self.assertEqual(appimage.main(), 0)
                download.assert_called_once_with(alpine[1], alpine[2], directory.resolve() / alpine[0])
                with unittest.mock.patch.object(sys, "stdout", io.StringIO()):
                    appimage.prepare_sources(directory)
                self.assertEqual(download.call_count, 1)
                for name, source in self.sources.items():
                    self.assertEqual((directory / name).read_bytes(), source.read_bytes())
                (directory / alpine[0]).write_bytes(b"wrong root")
                with self.assertRaisesRegex(appimage.Failure, "unexpected SHA-256"):
                    appimage.prepare_sources(directory)
                self.assertEqual(download.call_count, 1)


class Pack(unittest.TestCase):
    def setUp(self):
        self.temp = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, self.temp)
        self.sources = self.temp / "sources"
        self.sources.mkdir()
        tar_gz(self.sources / appimage.RUNTIME_SOURCE, {"LICENSE": b"MIT runtime"}, "type2-runtime")
        tar_gz(self.sources / appimage.MUSL_PACKAGING, {"main/musl/APKBUILD": b"pkgrel=12"}, "alpine-musl")
        (self.sources / "type2-runtime.commit").write_text(appimage.RUNTIME_COMMIT + "\n")
        (self.sources / "aports.commit").write_text(appimage.APORTS_COMMIT + "\n")
        for name, (_, _, component, _, _, text) in appimage.SOURCES.items():
            path = self.sources / name
            with tarfile.open(path, "w:xz" if name.endswith(".xz") else "w:gz") as tar:
                item = tarfile.TarInfo(f"{component}/{text}")
                data = f"{component} license".encode()
                item.size = len(data)
                tar.addfile(item, io.BytesIO(data))
        # The pinned digests, for these stand-in archives.
        digests = {name: appimage.sha256(self.sources / name) for name in appimage.SOURCES}
        patched = {name: (u, digests[name], *rest) for name, (u, _, *rest) in appimage.SOURCES.items()}
        patcher = unittest.mock.patch.dict(appimage.SOURCES, patched)
        patcher.start()
        self.addCleanup(patcher.stop)
        self.runtime = self.temp / "runtime"
        self.runtime.mkdir()
        (self.runtime / "runtime-x86_64").write_bytes(runtime())
        (self.runtime / "packages.txt").write_text("gcc-14.2.0-r4\nmusl-dev-1.2.5-r12\n")
        (self.runtime / "link-inputs.txt").write_text("/usr/lib/libc.a\n")
        record = {
            "commit": appimage.RUNTIME_COMMIT, "alpine": appimage.ALPINE[0],
            "musl_dev": appimage.MUSL_DEV, "aports": appimage.APORTS_COMMIT,
            "sha256": appimage.sha256(self.runtime / "runtime-x86_64"),
            "sources": {name: appimage.sha256(self.sources / name) for name in appimage.PUBLISHED},
        }
        (self.runtime / "runtime.json").write_text(json.dumps(record))
        files = player_files(edit={"source_date_epoch": 1700000000})
        self.player = self.temp / "player.tar.gz"
        tar_gz(self.player, files, "")

    def test_notices_name_every_source_with_its_license_text(self):
        appdir = self.temp / "AppDir"
        appdir.mkdir()
        appimage.notices(appdir, self.runtime, self.sources)
        notes = (appdir / "licenses/AppImage-runtime/README.md").read_text()
        for name, (_, digest, component, version, license_, text) in appimage.SOURCES.items():
            if component == "musl":
                packaging = appimage.sha256(self.sources / appimage.MUSL_PACKAGING)
                self.assertIn(
                    f"| musl | 1.2.5-r12 (Alpine) | MIT | musl.COPYRIGHT | {name} ({digest})"
                    f" with {appimage.MUSL_PACKAGING} ({packaging}) |", notes,
                )
            else:
                self.assertIn(f"| {component} | {version} | {license_} | {component}.{text} | {name} ({digest}) |", notes)
            self.assertEqual(
                (appdir / f"licenses/AppImage-runtime/{component}.{text}").read_text(), f"{component} license"
            )
        bom = json.loads((appdir / "licenses/AppImage-runtime/RUNTIME.cdx.json").read_text())
        self.assertEqual(bom["metadata"]["component"]["version"], appimage.RUNTIME_COMMIT)
        self.assertEqual(
            {c["name"]: c["licenses"][0]["expression"] for c in bom["components"]},
            {
                "libfuse": "LGPL-2.1-only", "squashfuse": "BSD-2-Clause", "zstd": "BSD-3-Clause", "musl": "MIT",
                "GCC startup objects and libgcc": "GPL-3.0-or-later WITH GCC-exception-3.1",
            },
        )
        for name in appimage.RECORDS:
            self.assertTrue((appdir / "licenses/AppImage-runtime" / name).is_file())

    @unittest.skipUnless(SQUASHFS_TOOLS, "needs squashfs-tools")
    def test_packing_twice_gives_the_same_checked_appimage(self):
        out = self.temp / "Pinch64.AppImage"
        appimage.pack(self.player, self.runtime, self.sources, out, verify=True)
        self.assertEqual(json.loads((self.temp / "Pinch64.AppImage.inputs.json").read_bytes()), {
            "player": hashlib.sha256(self.player.read_bytes()).hexdigest(),
            "image": hashlib.sha256(out.read_bytes()).hexdigest(),
            "sources": {
                name: hashlib.sha256((self.sources / name).read_bytes()).hexdigest()
                for name in appimage.PUBLISHED
            },
        })
        self.assertEqual(out.read_bytes()[: len(runtime())], runtime())
        binary = check_player.check_package(out, self.temp / "checked")
        self.assertTrue(os.access(binary, os.X_OK))
        self.assertEqual(binary.read_bytes(), out.read_bytes())
        listing = appimage.image_listing(out)
        self.assertEqual(listing["bin/pinch64"], ("-rwxr-xr-x", "0/0", "2023-11-14 22:13"))
        self.assertEqual(listing["bin"][0], "drwxr-xr-x")
        self.assertEqual(listing["AppRun"][0], "lrwxrwxrwx")
        self.assertEqual(listing["LICENSE"][0], "-rw-r--r--")

    @unittest.skipUnless(SQUASHFS_TOOLS, "needs squashfs-tools")
    def test_the_packer_umask_does_not_change_the_bytes(self):
        digests = []
        for mask in (0o022, 0o002, 0o077):
            out = self.temp / f"Pinch64-{mask:o}.AppImage"
            old = os.umask(mask)
            try:
                appimage.pack(self.player, self.runtime, self.sources, out, verify=False)
                self.assertFalse(out.with_name(out.name + ".inputs.json").exists())
            finally:
                os.umask(old)
            digests.append(appimage.sha256(out))
        self.assertEqual(len(set(digests)), 1)

    def test_a_runtime_built_from_other_sources_is_refused(self):
        (self.runtime / "runtime.json").write_text('{"sources": {}}')
        with self.assertRaisesRegex(appimage.Failure, "built from other sources"):
            appimage.pack(self.player, self.runtime, self.sources, self.temp / "x.AppImage", verify=False)

    def test_a_runtime_must_match_its_pins_and_digest(self):
        info = self.runtime / "runtime.json"
        original = json.loads(info.read_text())
        for name in ["commit", "alpine", "aports", "musl_dev", "sha256"]:
            with self.subTest(name=name), self.assertRaisesRegex(appimage.Failure, "build record"):
                info.write_text(json.dumps({**original, name: "changed"}))
                appimage.pack(self.player, self.runtime, self.sources, self.temp / "x.AppImage", verify=False)

    def test_sources_of_another_aports_commit_are_refused(self):
        (self.sources / "aports.commit").write_text("0" * 40 + "\n")
        with self.assertRaisesRegex(appimage.Failure, "another aports commit"):
            appimage.check_sources(self.sources)

    def test_sources_of_another_runtime_commit_are_refused(self):
        (self.sources / "type2-runtime.commit").write_text("0" * 40 + "\n")
        with self.assertRaisesRegex(appimage.Failure, "another runtime commit"):
            appimage.check_sources(self.sources)

    @unittest.skipUnless(SQUASHFS_TOOLS, "needs squashfs-tools")
    def test_the_image_has_only_the_expected_links_notices_and_player_files(self):
        out = self.temp / "Pinch64.AppImage"
        appimage.pack(self.player, self.runtime, self.sources, out, verify=False)
        image = self.temp / "image"
        offset = appimage.elf_size(out.read_bytes())
        appimage.subprocess.run(["unsquashfs", "-q", "-no-progress", "-o", str(offset), "-d", image, out], check=True)

        def reject(reason, name):
            changed = self.temp / f"{name}.squashfs"
            appimage.subprocess.run(
                ["mksquashfs", image, changed, "-quiet", "-no-progress", "-processors", "2"], check=True,
            )
            bad = self.temp / f"{name}.AppImage"
            bad.write_bytes(out.read_bytes()[:offset] + changed.read_bytes())
            with self.assertRaisesRegex(check_player.Failure, reason):
                check_player.check_package(bad, self.temp / name)

        desktop = configparser.ConfigParser(interpolation=None)
        desktop.optionxform = str  # Desktop entry keys are case-sensitive.
        desktop.read(image / "pinch64.desktop")
        launcher = desktop["Desktop Entry"]
        self.assertEqual(launcher["Exec"], "pinch64 %f")
        self.assertEqual(launcher["StartupWMClass"], "io.github.boburning.pinch64")
        icon = image / (launcher["Icon"] + ".svg")
        self.assertTrue(icon.samefile(image / ".DirIcon"))
        self.assertEqual(icon.read_bytes(), (appimage.HERE / "appimage/pinch64.svg").read_bytes())

        entry = image / "AppRun"
        entry.unlink()
        entry.symlink_to("pinch64.svg")
        reject("Incorrect AppImage link AppRun", "link")
        entry.unlink()
        entry.symlink_to("bin/pinch64")

        player = image / "bin/pinch64"
        original = player.read_bytes()
        player.write_bytes(b"another player")
        reject("contents differ", "changed")
        player.write_bytes(original)

        shutil.rmtree(image / "licenses/AppImage-runtime")
        reject("AppImage lacks .*AppImage-runtime", "missing")

    @unittest.skipUnless(SQUASHFS_TOOLS, "needs squashfs-tools")
    def test_the_build_record_must_match_the_preceding_runtime(self):
        out = self.temp / "Pinch64.AppImage"
        appimage.pack(self.player, self.runtime, self.sources, out, verify=False)
        altered = bytearray(out.read_bytes())
        altered[64] ^= 1
        out.write_bytes(altered)
        with self.assertRaisesRegex(check_player.Failure, "runtime differs"):
            check_player.check_package(out, self.temp / "checked")


if __name__ == "__main__":
    unittest.main()
