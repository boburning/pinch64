#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Tests for `native_plan.py`. Run with `python3 -I`."""
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

TOOL = Path(__file__).with_name("native_plan.py")
# Sixteen words: a cartridge image's first, then words at 4, 8 and so on.
WORDS = [0x80371240, 0x3C08_8001, 0x2508_1234, 0x0C00_4000, 0x0000_0000,
         0x03E0_0008, 0x0000_0000, 0x8D09_0010] + [0] * 8
MAP = """
[[section]]
name = "a"
rom = 0x4
vram = 0x80000400
size = 0x18
functions = [
    { name = "f", vram = 0x80000400, size = 0x10 },
    { name = "empty", vram = 0x80000410, size = 0 },
    { name = "g", vram = 0x80000410, size = 0x8 },
]
relocs = [
    { type = "R_MIPS_HI16", vram = 0x80000400, target_vram = 0x80011234 },
    { type = "R_MIPS_LO16", vram = 0x80000404, target_vram = 0x80011234 },
    { type = "R_MIPS_26", vram = 0x80000408, target_vram = 0x80010000 },
    { type = "R_MIPS_LO16", vram = 0x8000040c, target_vram = 0x80011234 },
    { type = "R_MIPS_32", vram = 0x80000414, target_vram = 0x80011234 },
]
[[section]]
name = "beyond"
rom = 0x3c
vram = 0x80200000
size = 0x8
functions = [ { name = "h", vram = 0x80200000, size = 0x8 } ]
[[section]]
name = "again"
rom = 0x14
vram = 0x80000410
size = 0x4
functions = [ { name = "i", vram = 0x80000410, size = 0x4 } ]
"""


class Plan(unittest.TestCase):
    def run_tool(self, text, image):
        self.directory = tempfile.TemporaryDirectory()
        self.addCleanup(self.directory.cleanup)
        here = Path(self.directory.name)
        (here / "map").write_text(text)
        (here / "image").write_bytes(image)
        return here, subprocess.run(
            [sys.executable, "-I", TOOL, here / "map", here / "image", here / "plan"],
            capture_output=True, text=True, check=False)

    def test_words_come_from_the_image_and_letters_from_the_relocations(self):
        image = b"".join(word.to_bytes(4, "big") for word in WORDS)
        here, done = self.run_tool(MAP, image)
        self.assertEqual(done.returncode, 0, done.stderr)
        # A NOP has no low half to relocate, so its word stays exact.
        self.assertEqual((here / "plan").read_text().splitlines(), [
            "80000400 3c088001h,25081234h,0c004000j,00000000",
            "80000410 03e00008,00000000x",
            "80000410 03e00008",
        ])
        self.assertEqual(json.loads(done.stdout),
                         {"functions": 3, "words": 7, "outside_image": 1})

    def test_a_swapped_image_is_refused(self):
        here, done = self.run_tool(MAP, bytes.fromhex("37804012") + bytes(60))
        self.assertEqual(done.returncode, 2)
        self.assertFalse((here / "plan").exists())


if __name__ == "__main__":
    unittest.main()
