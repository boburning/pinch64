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
IMAGE = b"".join(word.to_bytes(4, "big") for word in WORDS)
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
    def run_tool(self, text, image=IMAGE, existing=None):
        self.directory = tempfile.TemporaryDirectory()
        self.addCleanup(self.directory.cleanup)
        here = Path(self.directory.name)
        (here / "map").write_text(text)
        (here / "image").write_bytes(image)
        if existing is not None:
            (here / "plan").write_bytes(existing)
        return here, subprocess.run(
            [sys.executable, "-I", TOOL, here / "map", here / "image", here / "plan"],
            capture_output=True, text=True, check=False)

    def test_words_come_from_the_image_and_letters_from_the_relocations(self):
        here, done = self.run_tool(MAP)
        self.assertEqual(done.returncode, 0, done.stderr)
        # A NOP has no low half to relocate, so its word stays exact.
        self.assertEqual((here / "plan").read_text().splitlines(), [
            "80000400 3c088001h,25081234h,0c004000j,00000000",
            "80000410 03e00008,00000000x",
            "80000410 03e00008",
        ])
        self.assertEqual(json.loads(done.stdout),
                         {"functions": 3, "words": 7, "outside_image": 1})

    def test_only_identical_plans_collapse_at_one_address(self):
        # The first two sections name the same word. The third has a
        # different word at the same PC. The last has no bytes in the image.
        sections = """
[[section]]
name = "{name}"
{offset}
vram = 0x80001000
size = 4
functions = [{{ name = "entry", vram = 0x80001000, size = 4 }}]
"""
        text = "".join(sections.format(name=name, offset=offset) for name, offset in (
            ("a", "rom = 4"), ("copy", "rom = 4"), ("b", "rom = 8"), ("bss", "")))
        here, done = self.run_tool(text, bytes.fromhex("80371240 24020001 24020002"))
        self.assertEqual(done.returncode, 0, done.stderr)
        self.assertEqual((here / "plan").read_text(), "80001000 24020001\n80001000 24020002\n")
        self.assertEqual(json.loads(done.stdout),
                         {"functions": 2, "words": 2, "outside_image": 1})

    def test_relocations_must_fit_the_opcode(self):
        # ADDIU cannot take HI16, LUI cannot take LO16 and BEQ has no
        # jump target. LW does have a relocatable displacement.
        image = bytes.fromhex("80371240 25081234 3c088001 11090004 8d090010")
        here, done = self.run_tool(MAP, image)
        self.assertEqual(done.returncode, 0, done.stderr)
        self.assertEqual((here / "plan").read_text(),
                         "80000400 25081234,3c088001,11090004,8d090010h\n")
        self.assertEqual(json.loads(done.stdout),
                         {"functions": 1, "words": 4, "outside_image": 3})

    def test_a_malformed_map_leaves_no_plan(self):
        here, done = self.run_tool(MAP.replace("size = 0x10", "size = 0x11"))
        self.assertEqual(done.returncode, 2)
        self.assertIn("word aligned", done.stderr)
        self.assertFalse((here / "plan").exists())

    def test_swapped_images_leave_no_plan(self):
        for header in ("37804012", "40123780"):
            with self.subTest(header=header):
                here, done = self.run_tool(MAP, bytes.fromhex(header) + IMAGE[4:])
                self.assertEqual(done.returncode, 2)
                self.assertIn("z64 byte order", done.stderr)
                self.assertFalse((here / "plan").exists())

    def test_an_existing_plan_is_never_overwritten(self):
        here, done = self.run_tool(MAP, existing=b"keep me")
        self.assertEqual(done.returncode, 2)
        self.assertEqual(done.stdout, "")
        self.assertEqual((here / "plan").read_bytes(), b"keep me")


if __name__ == "__main__":
    unittest.main()
