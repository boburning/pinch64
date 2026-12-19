# SPDX-License-Identifier: GPL-3.0-or-later
import hashlib
import io
import json
import sys
import tarfile
import tempfile
import unittest
import zipfile
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import check_player as check


def player_files(windows=False, omit="", extra=None, edit=None, executable=True):
    program = "pinch64.exe" if windows else "bin/pinch64"
    runtime = check.WINDOWS_RUNTIME if windows else check.LINUX_RUNTIME
    names = [*check.REQUIRED, program, *runtime, "licenses/slint-1.19.1/GPL-3.0-only.txt"]
    files = {key: key.encode() for key in names if key != omit}

    def info(name, data):
        entry = {"size": len(data), "sha256": hashlib.sha256(data).hexdigest()}
        if not windows:
            entry["executable"] = name == program and executable
        return entry

    manifest = {
        "format": "pinch64-player-candidate/v1",
        "target": "x86_64-pc-windows-msvc" if windows else "x86_64-unknown-linux-gnu",
        "cpu": "reference", "native_rsp_default": True, "player": program,
        "slint": "1.19.1", "license": "GPL-3.0-only", "missing_license_texts": [],
        "files": {key: info(key, data) for key, data in files.items()},
    }
    manifest.update(edit or {})
    files["MANIFEST.json"] = json.dumps(manifest).encode()
    files.update(extra or {})
    return files


class PlayerArchive(unittest.TestCase):
    def archive(self, windows=False, omit="", extra=None, edit=None, executable=True):
        work = tempfile.TemporaryDirectory()
        self.addCleanup(work.cleanup)
        directory = Path(work.name)
        files = player_files(windows, omit, extra, edit, executable)
        if windows:
            out = directory / "player.zip"
            with zipfile.ZipFile(out, "x") as archive:
                for key, data in files.items():
                    # Preserve literal separators in the test archive
                    # so the reader sees exactly the same fixture everywhere.
                    entry = zipfile.ZipInfo()
                    entry.filename = key
                    archive.writestr(entry, data)
        else:
            out = directory / "player.tar.gz"
            with tarfile.open(out, "x:gz") as archive:
                for key, data in files.items():
                    header = tarfile.TarInfo(key)
                    header.size = len(data)
                    if key == "bin/pinch64" and executable:
                        header.mode = 0o755
                    archive.addfile(header, io.BytesIO(data))
        return check.check_package(out, directory / "unpacked")

    def test_player_layouts(self):
        self.assertEqual(self.archive().read_bytes(), b"bin/pinch64")
        self.assertEqual(self.archive(windows=True).read_bytes(), b"pinch64.exe")

    def test_required_files_and_engines(self):
        for name, windows in [
            ("vcruntime140_1.dll", True), ("licenses/native/Cantarell-OFL-1.1.txt", False),
            ("licenses/slint-1.19.1/GPL-3.0-only.txt", True), ("THIRD_PARTY.md", False),
            ("licenses/SDL/LICENSE.txt", True), ("SBOM.cdx.json", False),
        ]:
            with self.subTest(name=name), self.assertRaisesRegex(check.Failure, "Missing or empty"):
                self.archive(windows=windows, omit=name)
        for field, bad in [
            ("target", "x86_64-pc-windows-msvc"), ("slint", "1.19.1/foo"),
            ("native_rsp_default", False), ("cpu", "native"), ("license", "GPL-3.0-or-later"),
            ("missing_license_texts", ["SDL"]), ("slint", ""), ("format", "legacy"),
        ]:
            with self.subTest(field=field), self.assertRaises(check.Failure):
                self.archive(edit={field: bad})
        with self.assertRaisesRegex(check.Failure, "executable"):
            self.archive(executable=False)

    def test_payload_must_match(self):
        for key in ("bin/pinch64", "extra.txt"):
            with self.subTest(key=key), self.assertRaisesRegex(check.Failure, "contents differ"):
                self.archive(extra={key: b"changed"})
        for name in ("../outside", "License", "A:bad", "nested\\bad"):
            with self.subTest(name=name), self.assertRaisesRegex(check.Failure, "Unexpected"):
                self.archive(windows=True, extra={name: b"unexpected"})


class WindowPixels(unittest.TestCase):
    def test_software_is_observed_even_when_the_request_can_fall_back(self):
        software = b"Slint: Build config: release; Backend: software\r\n"
        gpu = b"Slint: Build config: debug; Backend: FemtoVG renderer with WGPU backend\n"
        check.check_renderer(b"irrelevant\n" + software)
        for output in (b"", b"SLINT_BACKEND=winit-software", gpu, software + gpu):
            with self.subTest(output), self.assertRaisesRegex(check.Failure, "software renderer"):
                check.check_renderer(output)

    def test_known_red_fraction(self):
        for little, red, black in [(True, b"\0\0\xf8\xff", b"\0\0\0\xff"),
                                   (False, b"\xff\xf8\0\0", b"\xff\0\0\0")]:
            pixels = (red + black * 3) * 8
            self.assertEqual(check.red_fraction(pixels, 4, 8, little), 0.25)
            with self.assertRaises(check.Failure):
                check.red_fraction(pixels[:-1], 4, 8, little)


if __name__ == "__main__":
    unittest.main()
