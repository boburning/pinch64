# SPDX-License-Identifier: GPL-3.0-or-later
import io
import json
import shutil
import struct
import sys
import tarfile
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import appimage
import check_qt

SQUASHFS_TOOLS = shutil.which("mksquashfs") and shutil.which("unsquashfs")


def runtime(body=b"code"):
    """A 64-bit little-endian ELF header with AppImage magic and one section header after `body`."""
    header = bytearray(64)
    header[:4] = b"\x7fELF"
    header[4], header[5] = 2, 1
    header[8:11] = b"AI\x02"
    struct.pack_into("<Q", header, 0x28, 64 + len(body))
    struct.pack_into("<HH", header, 0x3A, 64, 1)
    return bytes(header) + body + bytes(64)


def tar_gz(path, files, top):
    with tarfile.open(path, "w:gz") as tar:
        for name, data in files.items():
            item = tarfile.TarInfo(f"{top}/{name}" if top else name)
            item.size = len(data)
            item.mode = 0o755 if name.startswith("bin/") else 0o644
            tar.addfile(item, io.BytesIO(data))


class Runtime(unittest.TestCase):
    def test_the_image_starts_after_the_section_headers(self):
        self.assertEqual(appimage.elf_size(runtime(b"x" * 100)), 64 + 100 + 64)

    def test_other_executables_are_refused(self):
        for offset in (0, 4, 8):
            data = bytearray(runtime())
            data[offset] ^= 0xFF
            with self.subTest(offset=offset), self.assertRaises(appimage.Failure):
                appimage.elf_size(bytes(data))


class Pack(unittest.TestCase):
    def setUp(self):
        self.temp = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, self.temp)
        self.sources = self.temp / "sources"
        self.sources.mkdir()
        tar_gz(self.sources / appimage.RUNTIME_SOURCE, {"LICENSE": b"MIT runtime"}, "type2-runtime")
        for name, (_, _, component, _, _, text) in appimage.SOURCES.items():
            path = self.sources / name
            with tarfile.open(path, "w:xz" if name.endswith(".xz") else "w:gz") as tar:
                item = tarfile.TarInfo(f"{component}/{text}")
                data = f"{component} license".encode()
                item.size = len(data)
                tar.addfile(item, io.BytesIO(data))
        (self.temp / "runtime").mkdir()
        (self.temp / "runtime/runtime-x86_64").write_bytes(runtime())
        files = {name: b"" for name in check_qt.REQUIRED}
        files["MANIFEST.json"] = json.dumps(
            {"source_date_epoch": 1700000000, "files": {name: {} for name in check_qt.REQUIRED}}
        ).encode()
        files["bin/pinch64"] = b"#!/bin/sh\n"
        self.player = self.temp / "player.tar.gz"
        tar_gz(self.player, files, "")

    def test_notices_name_every_source_with_its_license_text(self):
        appdir = self.temp / "AppDir"
        appdir.mkdir()
        appimage.notices(appdir, self.temp / "runtime/runtime-x86_64", self.sources)
        notes = (appdir / "licenses/AppImage-runtime/README.md").read_text()
        for name, (_, digest, component, version, license_, text) in appimage.SOURCES.items():
            self.assertIn(f"| {component} | {version} | {license_} | {component}.{text} | {name} ({digest}) |", notes)
            self.assertEqual(
                (appdir / f"licenses/AppImage-runtime/{component}.{text}").read_text(), f"{component} license"
            )
        bom = json.loads((appdir / "licenses/AppImage-runtime/RUNTIME.cdx.json").read_text())
        self.assertEqual(bom["metadata"]["component"]["version"], appimage.RUNTIME_COMMIT)
        self.assertEqual(
            {c["name"]: c["licenses"][0]["expression"] for c in bom["components"]},
            {"libfuse": "LGPL-2.1-only", "squashfuse": "BSD-2-Clause", "zstd": "BSD-3-Clause", "musl": "MIT"},
        )

    @unittest.skipUnless(SQUASHFS_TOOLS, "needs squashfs-tools")
    def test_packing_twice_gives_the_same_checked_appimage(self):
        out = self.temp / "Pinch64.AppImage"
        appimage.pack(self.player, self.temp / "runtime", self.sources, out, verify=True)
        self.assertEqual(out.read_bytes()[: len(runtime())], runtime())
        manifest = check_qt.manifest_of(out)
        self.assertEqual(manifest["source_date_epoch"], 1700000000)
        check_qt.check(manifest, windows=False)

    @unittest.skipUnless(SQUASHFS_TOOLS, "needs squashfs-tools")
    def test_an_appimage_without_the_runtime_notices_is_refused(self):
        out = self.temp / "Pinch64.AppImage"
        appimage.pack(self.player, self.temp / "runtime", self.sources, out, verify=False)
        image = self.temp / "image"
        offset = appimage.elf_size(out.read_bytes()[:64])
        appimage.subprocess.run(["unsquashfs", "-q", "-no-progress", "-o", str(offset), "-d", image, out], check=True)
        shutil.rmtree(image / "licenses/AppImage-runtime")
        stripped = self.temp / "stripped.squashfs"
        appimage.subprocess.run(["mksquashfs", image, stripped, "-quiet", "-no-progress"], check=True)
        bad = self.temp / "Bad.AppImage"
        bad.write_bytes(out.read_bytes()[:offset] + stripped.read_bytes())
        with self.assertRaisesRegex(check_qt.Failure, "AppImage lacks licenses/AppImage-runtime/README.md"):
            check_qt.manifest_of(bad)


if __name__ == "__main__":
    unittest.main()
