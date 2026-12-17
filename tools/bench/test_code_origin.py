# SPDX-License-Identifier: GPL-3.0-or-later
"""Classify an authored record against an authored image."""
from contextlib import redirect_stdout
import io
import json
from pathlib import Path
import runpy
import tempfile
import unittest

origin = runpy.run_path(str(Path(__file__).with_name("code_origin.py")))

# A 4 KiB image whose 32-byte lines are all distinct.
IMAGE = bytes((index * 7 + index // 256) & 0xff for index in range(4096))
ELSEWHERE = IMAGE[0x800:0x820]
CPU_MADE = bytes(range(0xe0, 0x100))


def load(ticks, offset, dram, length):
    return {"load": {"ticks": ticks, "cartridge": f"0x{0x1000_0000 + offset:08X}",
                     "dram": f"0x{dram:08X}", "length": length}}


def line(ticks, physical, data):
    return {"line": {"ticks": ticks, "physical": f"0x{physical:08X}", "bytes": data.hex()}}


class CodeOrigin(unittest.TestCase):
    def run_tool(self, entries):
        with tempfile.TemporaryDirectory() as tmp:
            record = Path(tmp) / "code.jsonl"
            record.write_text("".join(json.dumps(entry) + "\n" for entry in entries))
            image = Path(tmp) / "image.z64"
            image.write_bytes(IMAGE)
            out = io.StringIO()
            with redirect_stdout(out):
                origin["main"]([str(record), str(image)])
        return json.loads(out.getvalue())

    def test_each_class_follows_the_latest_covering_load(self):
        changed = bytes(32)
        report = self.run_tool([
            load(10, 0xf00, 0x400, 0x100),
            line(20, 0x420, IMAGE[0xf20:0xf40]),
            line(30, 0x440, changed),
            # A later load replaces 0x420..0x43f with other image bytes.
            load(40, 0x200, 0x420, 0x20),
            line(50, 0x420, IMAGE[0x200:0x220]),
            # The first load would match, but the latest one decides.
            line(60, 0x420, IMAGE[0xf20:0xf40]),
            # Outside every load.
            line(70, 0x2000, ELSEWHERE),
            line(80, 0x2020, CPU_MADE),
        ])
        self.assertEqual(report, {"lines": 6, "loads": 2, "classes": {
            "loaded_verbatim": 2, "loaded_then_changed": 2,
            "image_elsewhere": 1, "not_in_image": 1}})

    def test_a_later_load_does_not_explain_an_earlier_fetch(self):
        report = self.run_tool([line(5, 0x400, CPU_MADE), load(10, 0x0, 0x400, 0x20)])
        self.assertEqual(report["classes"]["not_in_image"], 1)

    def test_partial_and_non_image_loads_do_not_cover(self):
        report = self.run_tool([
            load(1, 0x0, 0x400, 0x10),           # half the line
            load(2, 0x10_0000, 0x800, 0x20),     # past the end of the image
            line(3, 0x400, CPU_MADE),
            line(4, 0x800, CPU_MADE),
        ])
        self.assertEqual(report["classes"]["not_in_image"], 2)

    def test_a_short_line_is_refused(self):
        with self.assertRaisesRegex(ValueError, "32 bytes"):
            origin["read_record"]([json.dumps(line(1, 0, b"\0" * 4))])


if __name__ == "__main__":
    unittest.main()
