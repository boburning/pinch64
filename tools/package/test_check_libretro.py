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

  Address         Publics by Value              Rva+Base               Lib:Object

 0001:0000c2c0       retro_reset                000000018000d2c0     a.o
 0001:0000c2d0       retro_run                  000000018000d2d0     b.o
"""
HEADERS = """  TimeDateStamp: 2020-03-08 23:49:37 (0x5E658271)
  ImageBase: 0x180000000
  SizeOfImage: 9822208
"""
EXPORTS = """  Export {
    Ordinal: 7
    Name: retro_run
    RVA: 0xD2D0
  }
"""


def tools(exports=EXPORTS):
    def output(cmd):
        return HEADERS if "--file-headers" in cmd else exports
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
            moved = EXPORTS.replace("0xD2D0", "0xD2C0")
            with tools(moved), self.assertRaisesRegex(ValueError, "no retro_run"):
                check_libretro.retro_run_line(Path(DLL), map_file)


class CheckSymbols(unittest.TestCase):
    def archives(self, tmp, record_changes=(), path=None):
        core = b"MZ core"
        package = Path(tmp) / "package.zip"
        with zipfile.ZipFile(package, "w") as archive:
            archive.writestr("MANIFEST.json", json.dumps({
                "target": "x86_64-pc-windows-msvc", "commit": "c" * 40, "build_id": KEY,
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
        for change in (("commit", "d" * 40), ("build_id", "0" * 14), ("target", "x")):
            with self.subTest(change[0]), self.assertRaisesRegex(ValueError, change[0]):
                self.check([change])

    def test_map_filed_under_another_key_fails(self):
        other = f"{DLL}/00000000{KEY[8:]}/pinch64_libretro.map"
        with self.assertRaises(KeyError):
            self.check([("debug_file", other)], path=other)


if __name__ == "__main__":
    unittest.main()
