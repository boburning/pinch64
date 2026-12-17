# SPDX-License-Identifier: GPL-3.0-or-later
"""Classify authored records against an authored image."""
from contextlib import redirect_stderr, redirect_stdout
import hashlib
import io
import json
from pathlib import Path
import runpy
import tempfile
import unittest

origin = runpy.run_path(str(Path(__file__).with_name("code_origin.py")))

# A z64 header word, then 8 KiB with no repeated 8-byte window.
IMAGE = bytes.fromhex("80371240") + b"".join(
    hashlib.sha256(index.to_bytes(4, "big")).digest() for index in range(256))
CPU_MADE = bytes(range(0xe0, 0x100))
SAVE_CHIP = 0x0800_0000 - 0x1000_0000


def load(ticks, offset, dram, length):
    return {"load": {"ticks": ticks, "cartridge": f"0x{0x1000_0000 + offset:08X}",
                     "dram": f"0x{dram:08X}", "length": length}}


def line(ticks, physical, data):
    return {"line": {"ticks": ticks, "physical": f"0x{physical:08X}", "bytes": data.hex()}}


def only(kind, count=1):
    classes = dict.fromkeys(origin["CLASSES"], 0)
    classes[kind] = count
    return classes


class CodeOrigin(unittest.TestCase):
    def run_tool(self, entries, image=IMAGE):
        with tempfile.TemporaryDirectory() as tmp:
            record = Path(tmp) / "code.jsonl"
            record.write_text("".join(json.dumps(entry) + "\n" for entry in entries))
            path = Path(tmp) / "image.z64"
            path.write_bytes(image)
            out = io.StringIO()
            with redirect_stdout(out):
                origin["main"]([str(record), str(path)])
        report = json.loads(out.getvalue())
        self.assertEqual(report["lines"], sum(1 for entry in entries if "line" in entry))
        self.assertEqual(report["loads"], sum(1 for entry in entries if "load" in entry))
        return report["classes"]

    def test_a_covered_line_matches_or_differs_from_its_load(self):
        self.assertEqual(self.run_tool([load(10, 0x1000, 0x400, 0x100),
                                        line(20, 0x420, IMAGE[0x1020:0x1040])]),
                         only("loaded_verbatim"))
        self.assertEqual(self.run_tool([load(10, 0x1000, 0x400, 0x100),
                                        line(20, 0x420, CPU_MADE)]),
                         only("loaded_differs"))

    def test_the_latest_load_decides(self):
        classes = self.run_tool([load(10, 0x1000, 0x400, 0x100), load(40, 0x200, 0x420, 0x20),
                                 line(50, 0x420, IMAGE[0x1020:0x1040])])
        self.assertEqual(classes, only("loaded_differs"))

    def test_a_load_at_the_fetch_tick_comes_first(self):
        self.assertEqual(self.run_tool([load(10, 0x200, 0x400, 0x20),
                                        line(10, 0x400, IMAGE[0x200:0x220])]),
                         only("loaded_verbatim"))

    def test_a_later_load_does_not_explain_an_earlier_fetch(self):
        self.assertEqual(self.run_tool([line(5, 0x400, CPU_MADE), load(10, 0x0, 0x400, 0x20)]),
                         only("not_in_image"))

    def test_two_loads_can_fill_one_line(self):
        data = IMAGE[0x300:0x310] + IMAGE[0x1800:0x1810]
        self.assertEqual(self.run_tool([load(1, 0x2f0, 0x3f0, 0x20), load(2, 0x1800, 0x410, 0x40),
                                        line(3, 0x400, data)]),
                         only("loaded_verbatim"))

    def test_uncovered_bytes_leave_a_line_partly_loaded(self):
        self.assertEqual(self.run_tool([load(1, 0x0, 0x400, 0x10), line(2, 0x400, CPU_MADE)]),
                         only("partly_loaded"))
        # A load that runs past the end of the image is not from the image.
        end = len(IMAGE) - 0x10
        self.assertEqual(self.run_tool([load(1, end, 0x400, 0x20), line(2, 0x400, CPU_MADE)]),
                         only("not_in_image"))

    def test_a_save_chip_load_hides_the_image_bytes_beneath(self):
        self.assertEqual(self.run_tool([load(1, 0x40, 0x400, 0x20),
                                        load(2, SAVE_CHIP, 0x400, 0x20),
                                        line(3, 0x400, IMAGE[0x40:0x60])]),
                         only("image_elsewhere"))

    def test_an_unaligned_load_covers_nothing(self):
        for dram in (0x402, 0x404, 0x7fc):
            start = (dram + 0x9e) & ~0x1f
            # Covered, these would be the linearly copied image bytes.
            source = 0x100 + start - dram
            found = "image_elsewhere" if source % 4 == 0 else "not_in_image"
            self.assertEqual(self.run_tool([load(1, 0x100, dram, 0x200),
                                            line(2, start, IMAGE[source:source + 0x20])]),
                             only(found), hex(dram))

    def test_an_odd_length_over_one_buffer_writes_one_more_byte(self):
        # 0x7d bytes end in a short first buffer; 0x81 bytes need two
        # buffers, so the PI also writes the byte after the length.
        self.assertEqual(self.run_tool([load(1, 0x200, 0x460, 0x20), load(2, 0x0, 0x400, 0x7d),
                                        line(3, 0x460, IMAGE[0x60:0x7d] + IMAGE[0x21d:0x220])]),
                         only("loaded_verbatim"))
        self.assertEqual(self.run_tool([load(1, 0x200, 0x420, 0x80), load(2, 0x0, 0x400, 0x81),
                                        line(3, 0x480, IMAGE[0x80:0x82] + IMAGE[0x262:0x280])]),
                         only("loaded_verbatim"))

    def test_a_full_or_row_split_first_buffer_rounds_an_odd_length(self):
        # 0x7f bytes fill a whole first buffer; 0x41 bytes from 0x7c0 split at
        # the row end. Both write one more byte over the older load.
        for dram, length in ((0x400, 0x7f), (0x7c0, 0x41)):
            end = dram + length
            line_at = end & ~0x1f
            data = IMAGE[line_at - dram:end + 1 - dram] + IMAGE[0x200 + end + 1 - line_at:][
                :line_at + 0x20 - end - 1]
            self.assertEqual(self.run_tool([load(1, 0x200, line_at, 0x20),
                                            load(2, 0x0, dram, length), line(3, line_at, data)]),
                             only("loaded_verbatim"), hex(dram))

    def test_a_load_may_end_at_the_image_end(self):
        end = len(IMAGE) - 0x20
        self.assertEqual(self.run_tool([load(1, end, 0x400, 0x20),
                                        line(2, 0x400, IMAGE[end:])]),
                         only("loaded_verbatim"))

    def test_only_aligned_image_bytes_count(self):
        self.assertEqual(self.run_tool([line(1, 0x400, IMAGE[0x41:0x61])]), only("not_in_image"))
        self.assertEqual(self.run_tool([line(1, 0x400, IMAGE[0x44:0x64])]),
                         only("image_elsewhere"))

    def test_a_cartridge_fetch_is_its_own_class(self):
        self.assertEqual(self.run_tool([line(1, 0x1000_0040, IMAGE[0x40:0x60])]),
                         only("cartridge_direct"))
        self.assertEqual(self.run_tool([line(1, 0x1fc0_07c0, CPU_MADE)]), only("not_in_image"))

    def test_a_byteswapped_image_or_short_line_is_refused(self):
        swapped = b"".join(IMAGE[i + 1:i + 2] + IMAGE[i:i + 1] for i in range(0, len(IMAGE), 2))
        for entries, image, message in (([], swapped, "z64"),
                                        ([line(1, 0, b"\0" * 4)], IMAGE, "32 bytes")):
            err = io.StringIO()
            with self.assertRaises(SystemExit), redirect_stderr(err):
                self.run_tool(entries, image)
            self.assertIn(message, err.getvalue())


if __name__ == "__main__":
    unittest.main()
