# SPDX-License-Identifier: GPL-3.0-or-later
"""Checks of the symbols check's parsing and matching (no build or tools)."""

import hashlib
import json
import tempfile
import unittest
import zipfile
from pathlib import Path
from unittest.mock import patch

import check_libretro

DLL = "pinch64_libretro.dll"
KEY = "5E65827195e000"
MAP = """ pinch64_libretro

 Timestamp is 0 (Repro mode)

 Preferred load address is 0000000180000000

 Start         Length     Name                   Class
 0001:00000000 0012a000H .text                   CODE

  Address         Publics by Value              Rva+Base               Lib:Object

 0001:0000c2c0       retro_reset                000000018000d2c0     a.o
 0001:0000c2d0       retro_run                  000000018000d2d0     b.o
"""
HEADERS = """  TimeDateStamp: 2020-03-08 23:49:37 (0x5E658271)
  ImageBase: 0x180000000
  SizeOfImage: 9822208
"""
EXPORTS = """  Export {
    Ordinal: 6
    Name: retro_reset
    RVA: 0xD2C0
  }
  Export {
    Ordinal: 7
    Name: retro_run
    RVA: 0xD2D0
  }
"""


def tools(exports=EXPORTS, headers=HEADERS):
    def output(cmd):
        return headers if "--file-headers" in cmd else exports
    return patch.object(check_libretro, "output", side_effect=output)


class WindowsSymbols(unittest.TestCase):
    def test_key_comes_from_the_headers(self):
        with tools():
            self.assertEqual(check_libretro.symbols_key(Path(DLL)), KEY)

    def test_debug_paths(self):
        self.assertEqual(
            check_libretro.debug_path(DLL, KEY),
            f"{DLL}/{KEY}/pinch64_libretro.map",
        )
        self.assertEqual(
            check_libretro.debug_path("pinch64_libretro.so", "abcdef"),
            ".build-id/ab/cdef.debug",
        )

    def test_finds_retro_run_at_the_exported_address(self):
        with tempfile.TemporaryDirectory() as tmp:
            map_file = Path(tmp) / "pinch64_libretro.map"
            map_file.write_text(MAP)
            with tools():
                line = check_libretro.retro_run_line(Path(DLL), map_file)
            self.assertIn("000000018000d2d0", line)
            moved = EXPORTS.replace("0xD2D0", "0xD2E0")
            with tools(moved), self.assertRaisesRegex(ValueError, "no retro_run"):
                check_libretro.retro_run_line(Path(DLL), map_file)

    def test_every_export_must_be_in_the_map(self):
        with tempfile.TemporaryDirectory() as tmp:
            map_file = Path(tmp) / "pinch64_libretro.map"
            map_file.write_text(MAP.replace("000000018000d2c0", "000000018000d2b0"))
            with tools(), self.assertRaisesRegex(ValueError, "no retro_reset"):
                check_libretro.retro_run_line(Path(DLL), map_file)

    def test_load_address_must_be_the_image_base(self):
        with tempfile.TemporaryDirectory() as tmp:
            map_file = Path(tmp) / "pinch64_libretro.map"
            map_file.write_text(MAP.replace("0000000180000000", "0000000140000000"))
            with tools(), self.assertRaisesRegex(ValueError, "load address"):
                check_libretro.retro_run_line(Path(DLL), map_file)


class LinuxSymbols(unittest.TestCase):
    def test_key_comes_from_the_build_id_note(self):
        notes = "  GNU                  0x00000014\tNT_GNU_BUILD_ID\n    Build ID: 58f4a8ca\n"
        with patch.object(check_libretro, "output", return_value=notes):
            self.assertEqual(check_libretro.symbols_key(Path("x.so")), "58f4a8ca")

    def test_core_with_debug_information_fails(self):
        sections = "  [28] .debug_line       PROGBITS\n"
        with patch.object(check_libretro, "output", return_value=sections), \
                self.assertRaisesRegex(ValueError, "debug information"):
            check_libretro.retro_run_line(Path("x.so"), Path("debug"))


class CheckSymbols(unittest.TestCase):
    def archives(self, tmp, record_changes=(), path=None, manifest_id=KEY):
        core = b"MZ core"
        package = Path(tmp) / "package.zip"
        with zipfile.ZipFile(package, "w") as archive:
            archive.writestr("MANIFEST.json", json.dumps({
                "target": "x86_64-pc-windows-msvc", "commit": "c" * 40, "build_id": manifest_id,
            }))
            archive.writestr(DLL, core)
        path = path or f"{DLL}/{KEY}/pinch64_libretro.map"
        record = {
            "format": "pinch64-libretro-symbols/v1",
            "core": DLL,
            "target": "x86_64-pc-windows-msvc",
            "commit": "c" * 40,
            "core_sha256": hashlib.sha256(core).hexdigest(),
            "build_id": KEY,
            "debug_file": path,
            "debug_sha256": hashlib.sha256(MAP.encode()).hexdigest(),
            **dict(record_changes),
        }
        symbols = Path(tmp) / "symbols.zip"
        with zipfile.ZipFile(symbols, "w") as archive:
            archive.writestr("SYMBOLS.json", json.dumps(record))
            archive.writestr(path, MAP)
        return package, symbols

    def check(self, *args, **kwargs):
        with tempfile.TemporaryDirectory() as tmp, tools():
            check_libretro.check_symbols(*self.archives(tmp, *args, **kwargs))

    def test_matching_archives_pass(self):
        with patch("builtins.print"):
            self.check()

    def test_mismatches_fail(self):
        for change in (
            ("commit", "d" * 40), ("build_id", "0" * 14), ("target", "x"),
            ("format", "x"), ("core", "x"), ("debug_sha256", "0" * 64),
            ("debug_file", "x.map"),
        ):
            with self.subTest(change[0]), self.assertRaisesRegex(ValueError, change[0]):
                self.check([change])

    def test_map_filed_under_another_key_fails(self):
        other = f"{DLL}/00000000{KEY[8:]}/pinch64_libretro.map"
        with self.assertRaisesRegex(ValueError, "has no"):
            self.check([("debug_file", other)], path=other)

    def test_manifest_build_id_must_match_the_core(self):
        with self.assertRaisesRegex(ValueError, "package's build_id"):
            self.check(manifest_id="0" * 14)


class BootImage(unittest.TestCase):
    def test_the_guest_follows_the_ipl3_and_declares_its_length_and_sram(self):
        ipl3 = check_libretro.IPL3.read_bytes()
        image = check_libretro.boot_image(ipl3)
        self.assertEqual(image[:0x10], ipl3[:0x10])
        self.assertEqual(image[0x14:0x3C], ipl3[0x14:0x3C])
        self.assertEqual(image[0x3C:0x40], b"EDE\x30")
        self.assertEqual(image[0x40:0x1000], ipl3[0x40:0x1000])
        code = image[0x1000:]
        self.assertEqual(int.from_bytes(image[0x10:0x14], "big"), len(code))
        words = [int.from_bytes(code[i : i + 4], "big") for i in range(0, len(code), 4)]
        # The saved word goes to RDRAM, then PI DMA copies 4 bytes to SRAM.
        self.assertEqual(words[:4], [0x3C08_A000, 0x3C09_5036, 0x3529_3421, 0xAD09_0C00])
        self.assertEqual(words[4], 0x3C08_A460)
        self.assertEqual(words[11:14], [0x3C09_0000, 0x3529_0003, 0xAD09_0008])
        # The fill stores RED and loops back to that store.
        loop = words.index(0x1540_FFFC)
        self.assertEqual(words[loop + 1 - 4], 0xAD09_0000)
        self.assertIn(0x3529_F801, words[:loop])
        # The VI starts last, before the idle loop.
        self.assertEqual(words[-5:], [0x3C09_0000, 0x3529_3302, 0xAD09_0000, 0x1000_FFFF, 0])


class PackageFiles(unittest.TestCase):
    """The manifest checks, which run before the core is extracted or loaded."""

    def package(self, directory, extra=None, missing=()):
        files = {
            name: b"data " + name.encode()
            for name in ("pinch64_libretro.so", "pinch64_libretro.info", "SBOM.cdx.json", "THIRD_PARTY.md")
        }
        manifest = {
            "format": "pinch64-libretro-package/v1",
            "target": "x86_64-unknown-linux-gnu",
            "files": {name: hashlib.sha256(data).hexdigest() for name, data in files.items()},
            "missing_license_texts": list(missing),
        }
        path = Path(directory) / "package.zip"
        with zipfile.ZipFile(path, "w") as archive:
            archive.writestr("MANIFEST.json", json.dumps(manifest))
            for name, data in {**files, **(extra or {})}.items():
                archive.writestr(name, data)
        return path

    def test_an_unlisted_file_is_refused(self):
        with tempfile.TemporaryDirectory() as temp:
            with self.assertRaisesRegex(ValueError, "differ from its manifest"):
                check_libretro.check(self.package(temp, extra={"extra.txt": b"x"}))

    def test_a_changed_notice_is_refused(self):
        with tempfile.TemporaryDirectory() as temp:
            with self.assertRaisesRegex(ValueError, "SHA-256 mismatch for THIRD_PARTY.md"):
                check_libretro.check(self.package(temp, extra={"THIRD_PARTY.md": b"changed"}))

    def test_missing_license_texts_are_refused(self):
        with tempfile.TemporaryDirectory() as temp:
            with self.assertRaisesRegex(ValueError, "license texts are missing for some-crate"):
                check_libretro.check(self.package(temp, missing=["some-crate"]))


if __name__ == "__main__":
    unittest.main()
