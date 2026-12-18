# SPDX-License-Identifier: GPL-3.0-or-later
import struct
import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import check_qt

RED, GREY = (0xF8, 0x00, 0x00), (0x20, 0x20, 0x20)


def dump(pixels, bits, msb):
    """An X window dump of rows of (r, g, b) pixels, with a two-entry colormap."""
    height, width = len(pixels), len(pixels[0])
    step = bits // 8
    line = width * step
    name = b"root\0"
    header = [0] * 25
    header[0] = 100 + len(name)
    header[3], header[4], header[5] = 24, width, height
    header[7], header[11], header[12], header[19] = int(msb), bits, line, 2
    data = struct.pack(">25I", *header) + name + bytes(24)
    for row in pixels:
        for r, g, b in row:
            raw = bytes((b, g, r)) if not msb else bytes((r, g, b))
            if step == 4:
                raw = raw + b"\0" if not msb else b"\0" + raw
            data += raw
    return data


class ScreenDump(unittest.TestCase):
    def test_red_share_in_every_supported_layout(self):
        # Rows 0 and 4 are sampled: one fully red, one half red.
        rows = [[RED] * 4] + [[GREY] * 4] * 3 + [[RED, RED, GREY, GREY]] + [[GREY] * 4] * 3
        for bits in (24, 32):
            for msb in (False, True):
                with self.subTest(bits=bits, msb=msb):
                    self.assertEqual(check_qt.xwd_red_fraction(dump(rows, bits, msb)), 0.75)

    def test_other_depths_are_refused(self):
        data = bytearray(dump([[RED]], 32, False))
        data[12:16] = (16).to_bytes(4, "big")
        with self.assertRaises(check_qt.Failure):
            check_qt.xwd_red_fraction(bytes(data))


class Manifest(unittest.TestCase):
    FILES = {name: {} for name in check_qt.REQUIRED}

    def test_complete_packages_pass(self):
        check_qt.check({"files": self.FILES}, windows=False)
        runtime = {name: {} for name in check_qt.WINDOWS_RUNTIME}
        check_qt.check({"files": {**self.FILES, **runtime}}, windows=True)

    def test_windows_needs_the_runtime_beside_the_player(self):
        with self.assertRaisesRegex(check_qt.Failure, "vcruntime140.dll, vcruntime140_1.dll, msvcp140.dll"):
            check_qt.check({"files": self.FILES}, windows=True)
        with self.assertRaisesRegex(check_qt.Failure, "msvcp140.dll"):
            check_qt.check({"files": {**self.FILES, "vcruntime140.dll": {}, "vcruntime140_1.dll": {}, "bin/msvcp140.dll": {}}}, windows=True)

    def test_missing_notices_or_license_texts_fail(self):
        files = dict(self.FILES)
        del files["licenses/Qt/NOTICES.md"]
        with self.assertRaisesRegex(check_qt.Failure, "NOTICES"):
            check_qt.check({"files": files}, windows=False)
        with self.assertRaisesRegex(check_qt.Failure, "ICU"):
            check_qt.check({"files": self.FILES, "missing_license_texts": ["ICU"]}, windows=False)


if __name__ == "__main__":
    unittest.main()
