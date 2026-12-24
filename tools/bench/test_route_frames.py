# SPDX-License-Identifier: GPL-3.0-or-later
"""Independent picture and guest-clock controls for route_frames.py."""
import json
from pathlib import Path
import runpy
import subprocess
import sys
import tempfile
import unittest

SCRIPT = Path(__file__).with_name("route_frames.py")
tool = runpy.run_path(str(SCRIPT))
Refusal = tool["Refusal"]
A, B, C = 0x100000, 0x180000, 0x200000
SECOND = 93_750_000
START = "private-start"
END = "private-end"


def word(value):
    return f"0x{value:08X}"


def field(index, ticks, origin, color):
    # The progressive NTSC layout of the authored headless route guest.
    registers = [0x3302, origin, 640, 256, 36, 0x03e52239, 525, 3093, 0x0c150c15,
                 0x006c02ec, 0x002501ff, 0x000e0204, 1024, 1024]
    return {
        "index": index, "outcome": "field", "ticks": ticks,
        "scanout": {"capture_stage": "renderer_scanout", "width": 640, "height": 240,
                    "rgb_sha256": color * 64},
        # Neither the one byte at the origin nor a coarse luma change is
        # the picture. Both observations are constant in these fixtures.
        "vi_memory": {"physical": word(origin), "length": 1, "sha256": "f" * 64,
                      "registers": list(map(word, registers))},
        "picture": {"luma": 1, "delta": 0},
    }


def report(pictures=((A, "a"), (B, "b")), offsets=None):
    # Request 0 is outside the interval. Request 1 is its seed. Include
    # another flip after the end so neither fencepost may move unnoticed.
    if offsets is None:
        offsets = [i * 1_562_500 for i in range(len(pictures))]
    seed = 5 * SECOND + 1923
    rows = [field(1, seed - 1, C, "d")]
    for i, (origin, color) in enumerate(pictures):
        rows.append(field(i + 2, seed + offsets[i], origin, color))
    rows.append(field(len(rows) + 1, rows[-1]["ticks"] + 1, C, "e"))

    def mark(name, request):
        return {"kind": "mark", "name": name, "armed_request": 0, "status": "matched",
                "request": request, "last_request": request, "ticks": rows[request]["ticks"],
                "distance": 0}

    return {
        "format": "pinch64-cartridge-run", "version": 2, "cartridge_sha256": "a0" * 32,
        "input": {"source": "route", "route_sha256": "b1" * 32},
        "renderer": "renderer", "expansion_pak": False, "halt": None,
        "requested_fields": len(rows) + 20, "fields": rows,
        "route": {"sha256": "b1" * 32, "grid": "32x24", "status": "completed",
                  "actions": [mark(END, len(pictures)), mark(START, 1)]},
    }


def measure(run, start=START, end=END):
    return tool["measure"](run, start, end)


class Counts(unittest.TestCase):
    def test_both_changes_must_coincide(self):
        # A change in place becomes the predecessor of the next flip.
        run = report([(A, "a"), (B, "a"), (B, "b"), (C, "b"), (B, "a"),
                      (A, "b"), (B, "b"), (A, "b"), (B, "c")])
        result = measure(run)
        self.assertEqual(result["fields"], 8)
        self.assertEqual(result["flips"], 7)
        self.assertEqual(result["in_place_changes"], 1)
        self.assertEqual(result["frames"], 3)
        self.assertEqual(result["frames_per_guest_second"], 22.5)
        self.assertEqual(result["tail_frames"], 3)
        self.assertEqual(result["tail_ticks"], 12_500_000)
        self.assertEqual(result["histogram"], [])
        self.assertIsNone(result["mode"])

    def test_held_actions_use_first_match_even_in_reverse_file_order(self):
        run = report([(A, "a"), (A, "a"), (B, "b")])
        end, start = run["route"]["actions"]
        start["last_request"] += 1
        end["last_request"] += 1
        # Match holds may span different RGB pictures within a tolerance.
        run["fields"][0] = {"index": 1, "ticks": 42, "outcome": "no_field", "scanout": None}
        result = measure(run)
        self.assertEqual(result["frames"], 1)
        self.assertEqual(result["flips"], 1)
        self.assertEqual(result["guest_ticks"], 3_125_000)
        self.assertEqual(result["frames_per_guest_second"], 30)

    def test_whole_seconds_include_right_edge_and_stills_but_not_the_tail(self):
        run = report([(A, "a"), (B, "b"), (A, "a"), (A, "a"), (A, "a"),
                      (B, "b"), (A, "a"), (B, "b")],
                     [0, SECOND // 2, SECOND, 3 * SECOND // 2, 2 * SECOND,
                      3 * SECOND, 3 * SECOND + 1, 7 * SECOND // 2])
        result = measure(run)
        self.assertEqual(result["histogram"], [{"frames": n, "seconds": 1} for n in (0, 1, 2)])
        self.assertIsNone(result["mode"])
        self.assertEqual(result["whole_seconds"], 3)
        self.assertEqual((result["tail_ticks"], result["tail_frames"]), (SECOND // 2, 2))
        self.assertEqual(result["frames"], 5)
        self.assertEqual(result["frames_per_guest_second"], 10 / 7)

    def test_mode_counts_empty_seconds_and_omits_empty_tail(self):
        result = measure(report([(A, "a"), (B, "b"), (A, "b")], [0, SECOND, 3 * SECOND]))
        self.assertEqual(result["histogram"], [{"frames": 0, "seconds": 2},
                                               {"frames": 1, "seconds": 1}])
        self.assertEqual(result["mode"], 0)
        self.assertEqual((result["tail_ticks"], result["tail_frames"]), (0, 0))

    def test_mode_is_a_count_not_the_average(self):
        # One flip, two, two. The last flip falls exactly on the right edge.
        run = report([(A, "a"), (B, "b")] * 3,
                     [0, SECOND, 2 * SECOND - 1, 2 * SECOND, 2 * SECOND + 1, 3 * SECOND])
        result = measure(run)
        self.assertEqual(result["histogram"], [{"frames": 1, "seconds": 1},
                                               {"frames": 2, "seconds": 2}])
        self.assertEqual(result["mode"], 2)
        self.assertEqual(result["frames_per_guest_second"], 5 / 3)

    def test_neighbouring_16_and_32_bit_buffers(self):
        # Active vertical window (511-37)/2 = 237 lines with unit scale.
        for size in (2, 4):
            delta = 237 * 640 * size
            for gap in (delta, delta - size):
                run = report([(A, "a"), (A + gap, "b")])
                for row in run["fields"]:
                    row["vi_memory"]["registers"][0] = word(0x3302 if size == 2 else 0x3303)
                if gap == delta:
                    self.assertEqual(measure(run)["frames"], 1)
                else:
                    with self.assertRaisesRegex(Refusal, "overlap"):
                        measure(run)

    def test_nonconsecutive_buffer_overlap(self):
        with self.assertRaisesRegex(Refusal, "overlap"):
            measure(report([(A, "a"), (C, "a"), (A + 1280, "b")]))

    def test_clipping_can_shift_the_last_sample_into_the_next_buffer(self):
        # At half step, 236 nominal lines use rows 0..117. Starting at
        # half-line 32 instead of 34 adds 512 to Y without shortening the
        # scan, so the last center sample is in row 118. It aliases the next
        # buffer in the first case and falls past 4 MiB in the second.
        for origin in (A + 118 * 1280, (4 << 20) - 118 * 1280):
            run = report([(A, "a"), (origin, "b")])
            for row in run["fields"]:
                vi = row["vi_memory"]["registers"]
                vi[10], vi[13] = word(0x002001f8), word(512)
            with self.subTest(origin=origin), self.assertRaises(Refusal):
                measure(run)

    def test_visible_start_of_ntsc_and_pal_windows(self):
        for sync, left, top, bottom in [(525, 108, 34, 514), (625, 128, 44, 620)]:
            for x, y, end in [(left, top, bottom), (left - 1, top, bottom),
                              (left, top - 1, bottom), (left, top, top + 1),
                              (left + 640, top, bottom), (left, bottom, bottom + 4)]:
                run = report()
                for row in run["fields"]:
                    vi = row["vi_memory"]["registers"]
                    vi[6] = word(sync)
                    vi[9], vi[10] = word(x << 16 | x + 128), word(y << 16 | end)
                if (x, y, end) == (left, top, bottom):
                    self.assertEqual(measure(run)["frames"], 1)
                else:
                    with self.subTest(x=x, y=y, end=end), self.assertRaises(Refusal):
                        measure(run)

    def test_half_width_with_an_offset_and_expansion_memory(self):
        # 640 positions at half step use 320 columns. The source starts
        # one line in, so the 237 lines occupy 238 strides from the origin.
        for lines in (237, 238):
            run = report([(0x400000, "a"), (0x400000 + 320 * 2 * lines, "b")])
            run["expansion_pak"] = True
            for row in run["fields"]:
                vi = row["vi_memory"]["registers"]
                vi[2], vi[12], vi[13] = word(320), word(512), word(0x04000400)
            if lines == 237:
                with self.assertRaisesRegex(Refusal, "overlap"):
                    measure(run)
            else:
                self.assertEqual(measure(run)["frames"], 1)

    def test_missing_or_unmeasured_actions(self):
        for start, end in [(END, START), (START, START), ("missing", END)]:
            with self.assertRaises(Refusal):
                measure(report(), start, end)
        for change in ({"armed_request": 1}, {"ticks": 123}, {"last_request": 4},
                       {"request": False}, {"name": END}):
            run = report()
            run["route"]["actions"][1].update(change)
            with self.subTest(change=change), self.assertRaises(Refusal):
                measure(run)
        run = report()
        run["route"]["actions"][0]["last_request"] += 1
        run["fields"][-1]["scanout"] = None
        with self.assertRaises(Refusal):
            measure(run)

    def test_incomplete_or_wrong_run(self):
        for change in ({"halt": {}}, {"fields": []}, {"input": {"source": "script"}},
                       {"requested_fields": 3}, {"render_scale": True}, {"render_scale": 2},
                       {"renderer": None}, {"expansion_pak": 1}):
            with self.subTest(change=change), self.assertRaises(Refusal):
                measure({**report(), **change})
        run = report()
        run["route"]["status"] = "budget_exhausted"
        with self.assertRaises(Refusal):
            measure(run)

    def test_missing_or_malformed_middle_observations_are_never_bridged(self):
        for section, changes in [
            (None, [{"outcome": "no_field"}, {"scanout": None}, {"index": 2}, {"index": 3.0},
                    {"ticks": 5 * SECOND + 1923}, {"ticks": 2**64}, {"vi_memory": None}]),
            ("vi_memory", [{"length": 0}, {"length": True}, {"sha256": None},
                           {"physical": word(A)}, {"registers": []}]),
            ("scanout", [{"rgb_sha256": "bad"}, {"height": 241}, {"width": True},
                         {"capture_stage": "generated"}]),
        ]:
            for change in changes:
                run = report([(A, "a"), (B, "b"), (C, "c")])
                mid = run["fields"][2]
                (mid[section] if section else mid).update(change)
                with self.subTest(section=section, change=change), self.assertRaises(Refusal):
                    measure(run)

    def test_ambiguous_or_unsupported_sources(self):
        for origin in (0, A + 1, 0x3ffffe, 0x400000):
            with self.subTest(origin=origin), self.assertRaises(Refusal):
                measure(report([(origin, "a"), (B, "b")]))
        for index, value in [(0, 0), (0, 0x3306), (0, 0x3342), (2, 0), (2, 320),
                             (0, 0x23302), (4, 1024), (6, 524), (6, 1), (6, 31),
                             (9, 0), (10, 0), (12, 0), (13, 0), (12, 0x1400), (10, 0x002505ff)]:
            run = report()
            for row in run["fields"]:
                row["vi_memory"]["registers"][index] = word(value)
            with self.subTest(index=index, value=value), self.assertRaises(Refusal):
                measure(run)
        for index, value in [(0, 0x330a), (4, 37), (13, 512)]:
            run = report()
            run["fields"][2]["vi_memory"]["registers"][index] = word(value)
            with self.subTest(index=index), self.assertRaises(Refusal):
                measure(run)

    def test_a_row_may_end_one_sample_past_the_stride(self):
        # 585 output pixels at half a source pixel each end at source pixel
        # 292, the 293rd, with a stride of 292.
        def run(width, second):
            run = report([(A, "a"), (second, "b")])
            for row in run["fields"]:
                registers = row["vi_memory"]["registers"]
                registers[2], registers[9], registers[12] = word(width), word(0x008c02d5), word(512)
            return run

        extent = (237 * 292 + 1) * 2
        self.assertEqual(tool["source"](run(292, B)["fields"][1], 4 << 20)[2], extent)
        self.assertEqual(measure(run(292, A + extent))["frames"], 1)
        # The pixel after the whole strides belongs to the picture, so the
        # next buffer cannot start on it.
        with self.assertRaisesRegex(Refusal, "overlapping"):
            measure(run(292, A + extent - 2))
        # Two samples past the stride is still refused.
        with self.assertRaisesRegex(Refusal, "source range"):
            measure(run(291, B))

    def test_gamma_dither_takes_the_picture_from_the_buffer_bytes(self):
        # Under gamma dither every scanout differs, a still included, so
        # only the bytes at the origin can say whether a flip shows another
        # picture. The scanout digests here change at every field.
        def dithered(pictures, length=None):
            run = report([(origin, color) for origin, color, _ in pictures])
            extent = tool["source"](run["fields"][1], 4 << 20)[2]
            for row in run["fields"]:
                probe = row["vi_memory"]
                probe["registers"][0] = word(0x3306)
                probe["length"] = extent if length is None else length(extent)
            for row, (_, _, memory) in zip(run["fields"][1:], pictures):
                row["vi_memory"]["sha256"] = memory * 64
            return run, extent

        # Seed, a flip to the same bytes, a flip to other bytes, a change in
        # place, and a flip back to bytes shown before.
        pictures = [(A, "1", "a"), (B, "2", "a"), (A, "3", "b"), (A, "4", "c"), (B, "5", "a")]
        run, extent = dithered(pictures)
        result = measure(run)
        self.assertEqual((result["flips"], result["frames"], result["in_place_changes"]), (3, 2, 1))
        self.assertEqual(result["pictures"], "vi_memory")
        self.assertEqual(measure(report())["pictures"], "scanout")
        # Without dither the same report counts its scanouts: every flip.
        for row in run["fields"]:
            row["vi_memory"]["registers"][0] = word(0x3302)
        result = measure(run)
        self.assertEqual((result["flips"], result["frames"], result["in_place_changes"]), (3, 3, 1))
        self.assertEqual(result["pictures"], "scanout")
        # The probe must cover the buffer and nothing past it, and the
        # refusal names the length to record with.
        for length in (lambda extent: 1, lambda extent: extent - 1, lambda extent: extent + 1):
            run, extent = dithered(pictures, length)
            with self.subTest(length=length(extent)), self.assertRaisesRegex(
                    Refusal, f"--vi-memory {extent}$"):
                measure(run)
        self.assertEqual(extent, 237 * 640 * 2)
        # Dither that starts inside the span is a mode change, as before.
        run, _ = dithered(pictures)
        run["fields"][1]["vi_memory"]["registers"][0] = word(0x3302)
        with self.assertRaisesRegex(Refusal, "mode"):
            measure(run)

    def test_command_with_private_inputs(self):
        run = report()
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / "private-report.json"
            for document, code in [(json.dumps(run), 0), ('{"fields":[],' + json.dumps(run)[1:], 2),
                                   (json.dumps(report([(A, "a"), (A + 2, "b")])), 2)]:
                path.write_text(document)
                out = subprocess.run([sys.executable, "-I", "-B", str(SCRIPT),
                                      "--start", START, "--end", END, str(path)],
                                     text=True, capture_output=True, check=False)
                self.assertEqual(out.returncode, code, out.stderr)
                for private in (START, END, str(path), "a0" * 32, "b1" * 32, "a" * 64):
                    self.assertNotIn(private, out.stderr + out.stdout)
                if code:
                    self.assertFalse(out.stdout)
                else:
                    self.assertEqual(json.loads(out.stdout)["frames"], 1)


if __name__ == "__main__":
    unittest.main()
