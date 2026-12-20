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


def line(ticks, physical, data, stores=None, rom=None):
    entry = {"line": {"ticks": ticks, "physical": f"0x{physical:08X}", "bytes": data.hex()}}
    if stores is not None:
        entry["line"]["stores"] = [None if pc is None else f"0x{pc:08X}" for pc in stores]
    if rom is not None:
        entry["line"]["rom"] = [None if offset is None else f"0x{0x1000_0000 + offset:08X}"
                                for offset in rom]
    return entry


def read(ticks, pc, offset, length):
    return {"read": {"ticks": ticks, "pc": f"0x{pc:08X}",
                     "cartridge": f"0x{0x1000_0000 + offset:08X}", "length": length}}


def only(kind, count=1):
    classes = dict.fromkeys(origin["CLASSES"], 0)
    classes[kind] = count
    return classes


class CodeOrigin(unittest.TestCase):
    def run_tool(self, entries, image=IMAGE, *options):
        with tempfile.TemporaryDirectory() as tmp:
            record = Path(tmp) / "code.jsonl"
            record.write_text("".join(json.dumps(entry) + "\n" for entry in entries))
            path = Path(tmp) / "image.z64"
            path.write_bytes(image)
            out = io.StringIO()
            with redirect_stdout(out):
                origin["main"]([str(record), str(path), *options])
        report = json.loads(out.getvalue())
        self.assertEqual(report["lines"], sum(1 for entry in entries if "line" in entry))
        self.assertEqual(report["loads"], sum(1 for entry in entries if "load" in entry))
        self.stores = report.get("stores")
        self.inputs = report.get("inputs")
        self.rom = report.get("rom")
        if not any("rom" in e.get("line", {}) for e in entries):
            self.assertNotIn("rom", report)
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

    def test_split_spans_and_restore_the_source_on_the_right(self):
        # Both patches start inside the old load. The later of two
        # equal-tick loads wins only where they overlap. The first patch
        # ends in the next line, which must resume the original source.
        first = IMAGE[0x200:0x210] + IMAGE[0x900:0x908] + IMAGE[0x600:0x608]
        second = IMAGE[0x910:0x918] + IMAGE[0x228:0x240]
        entries = [
            load(30, SAVE_CHIP, 0x410, 24),
            load(10, 0x200, 0x400, 64),
            load(20, 0x900, 0x410, 24),
            load(20, 0x600, 0x418, 8),
            line(30, 0x420, second),
            line(20, 0x400, first),
            line(20, 0x420, second),
            line(19, 0x400, IMAGE[0x200:0x220]),
        ]
        expected = only("loaded_verbatim", 3)
        expected["partly_loaded"] = 1
        self.assertEqual(self.run_tool(entries), expected)

    def test_a_load_ending_at_another_start_leaves_that_source_visible(self):
        entries = [
            load(1, 0x300, 0x410, 16),
            load(2, 0x500, 0x400, 16),
            line(3, 0x400, IMAGE[0x500:0x510] + IMAGE[0x300:0x310]),
        ]
        self.assertEqual(self.run_tool(entries), only("loaded_verbatim"))

    def test_sparse_pruning_needs_full_coverage_before_the_first_fetch(self):
        # Neither partial replacement at tick 2 hides the middle line.
        # The complete overwrite at tick 3 cannot hide earlier fetches.
        loads = [
            load(1, 0x100, 0x400, 96),
            load(1, 0x200, 0x400, 96),
            load(2, 0x600, 0x400, 32),
            load(2, 0x800, 0x440, 32),
            load(3, SAVE_CHIP, 0x400, 96),
            load(3, 0x900, 0x420, 32),
            load(4, 0xb00, 0x400, 96),
        ]
        fetches = [
            line(3, 0x400, CPU_MADE),
            line(2, 0x400, IMAGE[0x600:0x620]),
            line(2, 0x420, IMAGE[0x220:0x240]),
            line(2, 0x440, IMAGE[0x800:0x820]),
            line(3, 0x420, IMAGE[0x900:0x920]),
        ]
        expected = only("loaded_verbatim", 4)
        expected["not_in_image"] = 1
        self.assertEqual(self.run_tool(loads + fetches), expected)
        self.assertEqual(self.run_tool(loads), only("loaded_verbatim", 0))

    def test_sparse_filter_includes_the_conservative_unaligned_tail(self):
        # The requested four bytes stop before this line. The additional
        # eight bytes conservatively hide the start of the older load.
        entries = [
            load(1, 0x200, 0x800, 32),
            load(2, 0x600, 0x7fc, 4),
            line(2, 0x800, IMAGE[0x200:0x220]),
        ]
        self.assertEqual(self.run_tool(entries), only("partly_loaded"))

    def test_small_writes_and_a_later_covering_load_in_a_sparse_record(self):
        # Many descending writes miss the single fetched address. The
        # ones that overlap replace the first four bytes of each doubleword.
        entries = [load(1, 0x200, 0x400, 256)]
        entries += [load(2, 0x900 + i, 0x400 + i, 4) for i in range(248, -1, -8)]
        mixed = b"".join(IMAGE[0x900 + i:0x904 + i] + IMAGE[0x204 + i:0x208 + i]
                         for i in range(64, 96, 8))
        entries += [
            line(2, 0x440, mixed),
            load(3, 0x1100, 0x400, 256),
            line(3, 0x440, IMAGE[0x1140:0x1160]),
            load(4, SAVE_CHIP, 0x458, 8),
            line(4, 0x440, CPU_MADE),
        ]
        expected = only("loaded_verbatim", 2)
        expected["partly_loaded"] = 1
        self.assertEqual(self.run_tool(entries), expected)

    def test_many_uncovered_lines_keep_counts_and_alignment(self):
        # Mix aligned and unaligned windows, including duplicates, the
        # last possible match and one pattern absent from the image.
        entries = []
        for start in range(0, 4096, 4):
            for shift in (0, 1):
                data = IMAGE[start + shift:start + shift + 32]
                entries.append(line(1, 32 * len(entries), data))
        entries += [line(1, 0x20000, IMAGE[-32:]), line(1, 0x20020, IMAGE[:32]),
                    line(1, 0x20040, IMAGE[1:33]), line(1, 0x20060, CPU_MADE)]
        expected = only("image_elsewhere", 1026)
        expected["not_in_image"] = 1026
        self.assertEqual(self.run_tool(entries), expected)

    def test_a_cartridge_fetch_is_its_own_class(self):
        self.assertEqual(self.run_tool([line(1, 0x1000_0040, IMAGE[0x40:0x60])]),
                         only("cartridge_direct"))
        self.assertEqual(self.run_tool([line(1, 0x1fc0_07c0, CPU_MADE)]), only("not_in_image"))

    def test_stores_count_written_lines_per_class_and_rank_producers(self):
        everywhere = [0x8000_1000] * 8
        classes = self.run_tool([
            load(10, 0x1000, 0x400, 0x100),
            # Decompressed over its load: differs, every word stored.
            line(20, 0x400, CPU_MADE, everywhere),
            # Verbatim, but copied by the CPU: still loaded_verbatim.
            line(20, 0x420, IMAGE[0x1020:0x1040], [0x8000_2000] * 8),
            # One word left by the load keeps the line out of written_lines.
            line(20, 0x440, CPU_MADE, everywhere[:7] + [None]),
            # Uncovered lines split by whether the image holds their bytes.
            line(20, 0x2000, CPU_MADE, everywhere),
            # The same bytes elsewhere, one word not stored.
            line(20, 0x2060, CPU_MADE, [None] + everywhere[1:]),
            # Fetched from the cartridge, copied there by stores in the record.
            line(20, 0x1000_0000, IMAGE[:32], [0x8000_3000] * 8),
            line(20, 0x2020, IMAGE[0x40:0x60], [0x8000_0FF0] * 8),
            line(20, 0x2040, IMAGE[0x60:0x80], [None] * 8),
        ])
        expected = dict.fromkeys(origin["CLASSES"], 0)
        expected.update(cartridge_direct=1, loaded_verbatim=1, loaded_differs=2,
                        not_in_image=2, image_elsewhere=2)
        self.assertEqual(classes, expected)
        written = dict.fromkeys(origin["CLASSES"], 0)
        written.update(cartridge_direct=1, loaded_verbatim=1, loaded_differs=1,
                       not_in_image=1, image_elsewhere=1)
        self.assertEqual(self.stores, {
            "written_lines": written,
            "words": 54,
            "producers": [{"pc": "0x80001000", "words": 30},
                          {"pc": "0x80000FF0", "words": 8},
                          {"pc": "0x80002000", "words": 8},
                          {"pc": "0x80003000", "words": 8}],
        })

    def test_a_record_without_stores_reports_none(self):
        self.run_tool([load(10, 0x1000, 0x400, 0x100), line(20, 0x400, CPU_MADE)])
        self.assertIsNone(self.stores)
        self.assertIsNone(self.inputs)

    def test_equal_bytes_and_producer_can_have_different_rom_coverage(self):
        # Same-value store after the PI copy, then the opposite order.
        # The store PC survives either way. Only the later copy names word 0.
        offsets = list(range(0x40, 0x60, 4))
        stores = [0x8000_050C] + [None] * 7
        for rom, complete in (([None] + offsets[1:], 0), (offsets, 1)):
            entries = [load(1, 0x40, 0x800, 32), line(2, 0x800, IMAGE[0x40:0x60], stores, rom)]
            self.assertEqual(self.run_tool(entries), only("loaded_verbatim"))
            self.assertEqual(self.stores["producers"], [{"pc": "0x8000050C", "words": 1}])
            self.assertEqual(self.rom, {"words": 7 + complete, "complete_lines": complete,
                                        "partial_lines": 1 - complete, "versions": 1,
                                        "image_versions": complete})

    def test_rom_versions_need_one_complete_fill_at_that_address_with_those_bytes(self):
        offsets = list(range(0x40, 0x60, 4))
        data = IMAGE[0x40:0x60]
        empty = [None] * 8
        entries = [
            # Complementary partial fills cannot establish a complete version.
            line(1, 0x400, data, empty, [None] + offsets[1:]),
            line(2, 0x400, data, empty, offsets[:-1] + [None]),
            # Same bytes elsewhere. Two complete fills count once.
            line(3, 0x420, data, empty, offsets),
            line(4, 0x420, data, [0x8000_1000] * 8, offsets),
            line(5, 0x420, data, empty, empty),
            # Other bytes at a reused address, first partial then complete.
            line(6, 0x420, IMAGE[:32], empty, [0] + [None] * 7),
            line(7, 0x420, IMAGE[:32], empty, range(0, 32, 4)),
        ]
        for order in (entries, entries[::-1]):
            self.assertEqual(self.run_tool(order), only("image_elsewhere", 7))
            self.assertEqual(self.rom, {"words": 39, "complete_lines": 3, "partial_lines": 3,
                                        "versions": 3, "image_versions": 2})

    def test_rom_words_can_come_from_separate_places_up_to_the_image_end(self):
        offsets = [len(IMAGE) - 4, 0x102, 0x20, 0, 0x80, 0x84, 0x88, 0x8c]
        data = b"".join(IMAGE[i:i + 4] for i in offsets)
        self.assertEqual(self.run_tool([line(1, 0x400, data, [None] * 8, offsets)]),
                         only("not_in_image"))
        self.assertEqual(self.rom, {"words": 8, "complete_lines": 1, "partial_lines": 0,
                                    "versions": 1, "image_versions": 1})

    def test_only_named_rom_words_must_match(self):
        entry = line(1, 0x400, IMAGE[0x40:0x60], [None] * 8, [0x40] + [None] * 7)
        altered = bytearray(IMAGE)
        altered[0x44] ^= 1
        self.run_tool([entry], altered)
        self.assertEqual(self.rom["words"], 1)
        altered[0x43] ^= 1
        err = io.StringIO()
        with self.assertRaises(SystemExit), redirect_stderr(err):
            self.run_tool([entry], altered)
        self.assertIn("record line 1", err.getvalue())
        self.assertIn("match", err.getvalue())

    def test_mixed_missing_or_invalid_rom_evidence_is_refused(self):
        data, empty = IMAGE[32:64], [None] * 8
        tagged = line(1, 0x400, data, empty, empty)
        legacy = line(2, 0x420, data, empty)
        for entries in ([tagged, legacy], [legacy, tagged], [line(1, 0x400, data, rom=empty)],
                        [line(1, 0x404, data, empty, empty)],
                        [line(1, 1 << 32, data, empty, empty)]):
            with self.subTest(entries=entries), self.assertRaises(SystemExit), \
                    redirect_stderr(io.StringIO()):
                self.run_tool(entries)
        for rom in (None, {}, empty[:7], empty + [None], [1] * 8, ["unknown"] * 8,
                    ["0x1000_0020"] + empty[1:], ["0x0FFFFFFF"] * 8, ["0x1FC00000"] * 8,
                    [f"0x{0x1000_0000 + len(IMAGE) - 3:08X}"] + empty[1:]):
            with self.subTest(rom=rom), self.assertRaises(SystemExit), redirect_stderr(io.StringIO()):
                self.run_tool([{"line": {**tagged["line"], "rom": rom}}])

    def test_a_load_or_read_cannot_hide_a_line_in_the_same_entry(self):
        good = line(1, 0x400, IMAGE[:32], [None] * 8, range(0, 32, 4))
        bad = line(2, 0x420, IMAGE[32:64], [None] * 8, [None] * 7)
        for event in (load(2, 0, 0x400, 32), read(2, 0x8000_1000, 0, 4)):
            with self.subTest(event=event):
                err = io.StringIO()
                with self.assertRaises(SystemExit), redirect_stderr(err):
                    self.run_tool([good, {**event, **bad}])
                self.assertIn("record line 2", err.getvalue())

    def test_inputs_link_reads_near_a_routine_of_store_pcs(self):
        entries = [
            load(10, 0x1000, 0x3000, 0x100),
            # Stores 0x80 apart form one routine; the third is far away.
            line(30, 0x400, CPU_MADE, [0x8000_1000] * 6 + [0x8000_1080] * 2),
            line(30, 0x420, CPU_MADE, [0x8000_9000] * 8),
            # Reads just before, inside and after the routine, merged by extent.
            read(20, 0x8000_0F00, 0x1000, 0x10),
            read(21, 0x8000_1040, 0x1008, 0x20),
            read(22, 0x8000_1180, 0x1040, 0x8),
            # Too far from either routine, and an earlier extent.
            read(23, 0x8000_0EFC, 0x1000, 0x80),
            read(24, 0x8000_5000, 0x800, 0x10),
        ]
        self.run_tool(entries)
        self.assertEqual(self.inputs, {
            "window": 0x100, "reads": 5, "read_pcs": 5, "span_bytes": 0x90,
            "routines": [
                {"store_pcs": ["0x80001000", "0x80001080"], "words": 8,
                 "read_pcs": ["0x80000F00", "0x80001040", "0x80001180"], "span_bytes": 0x30,
                 "extents": [{"cartridge": "0x10001000", "length": 0x28},
                             {"cartridge": "0x10001040", "length": 0x8}]},
                {"store_pcs": ["0x80009000"], "words": 8, "read_pcs": [], "span_bytes": 0,
                 "extents": []},
            ]})
        # A smaller window splits the routine and links less.
        self.run_tool(entries, IMAGE, "--window", "0x40")
        self.assertEqual([(routine["store_pcs"], routine["read_pcs"])
                          for routine in self.inputs["routines"]],
                         [(["0x80009000"], []),
                          (["0x80001000"], ["0x80001040"]),
                          (["0x80001080"], ["0x80001040"])])

    def test_reads_need_a_record_with_stores(self):
        for entries in ([line(20, 0x400, CPU_MADE), read(10, 0x8000_1000, 0, 4)],
                        [read(10, 0x8000_1000, 0, 4)],
                        [line(20, 0x400, CPU_MADE, [None] * 8), read(10, 0x8000_1000, 0, 0)]):
            with self.subTest(entries=entries), self.assertRaises(SystemExit), \
                    redirect_stderr(io.StringIO()):
                self.run_tool(entries)

    def test_stores_on_some_lines_or_of_the_wrong_shape_are_refused(self):
        for entries in ([line(20, 0x400, CPU_MADE, [None] * 8), line(30, 0x420, CPU_MADE)],
                        [line(20, 0x400, CPU_MADE, [None] * 7)],
                        [line(20, 0x400, CPU_MADE, [1 << 32] + [None] * 7)],
                        [{"line": {**line(20, 0x400, CPU_MADE)["line"], "stores": [1] * 8}}]):
            with self.subTest(entries=entries), self.assertRaises(SystemExit), \
                    redirect_stderr(io.StringIO()):
                self.run_tool(entries)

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
