# SPDX-License-Identifier: GPL-3.0-or-later
"""Hand-counted maps, records and images for map_share.py."""
from copy import deepcopy
import hashlib
import json
from pathlib import Path
import runpy
import subprocess
import sys
import tempfile
import unittest

SCRIPT = Path(__file__).with_name("map_share.py")
tool = runpy.run_path(str(SCRIPT))
Refusal, measure = tool["Refusal"], tool["measure"]

BASE, ROM = 0x8000_1000, 0x100
# Twelve words at ROM 0x100: f, g and h have four each.
WORDS = [0x2402_0000 + index for index in range(12)]
OTHER = 0x3C1C_8001
IMAGE = bytes(ROM) + b"".join(word.to_bytes(4, "big") for word in WORDS) + bytes(16)
F, G, H = BASE, BASE + 0x10, BASE + 0x20
FAR = 0x8000_2000


def section(name, rom, vram, size, functions, relocs=(), inline=True):
    """One section as N64Recomp dumps it, or with a table for each entry."""
    head = f'[[section]]\nname = "{name}"\n' + ("" if rom is None else f"rom = 0x{rom:08X}\n")
    head += f"vram = 0x{vram:08X}\nsize = 0x{size:X}\n"
    if not inline:
        return head + "".join(
            f'[[section.relocs]]\ntype = "{kind}"\nvram = 0x{at:08X}\ntarget_vram = 0x{to:08X}\n'
            for kind, at, to in relocs) + "".join(
            f'[[section.functions]]\nname = "{label}"\nvram = 0x{at:08X}\nsize = 0x{length:X}\n'
            for label, at, length in functions)
    if relocs:
        head += "\nrelocs = [\n" + "".join(
            f'    {{ type = "{kind}", vram = 0x{at:08X}, target_vram = 0x{to:08X} }},\n'
            for kind, at, to in relocs) + "]\n"
    return head + "\nfunctions = [\n" + "".join(
        f'    {{ name = "{label}", vram = 0x{at:08X}, size = 0x{length:X} }},\n'
        for label, at, length in functions) + "]\n\n"


THREE = (("private_f", F, 0x10), ("private_g", G, 0x10), ("private_h", H, 0x10))


def one_map(functions=THREE, relocs=(), inline=True):
    return section("private_main", ROM, BASE, 0x30, functions, relocs, inline).encode()


def record(instructions, targets=(), idle=0):
    instructions = sorted(instructions)
    return {"format": "pinch64-retire-record", "version": 1,
            "cartridge_sha256": hashlib.sha256(IMAGE).hexdigest(),
            "from_request": 3, "requests": 5,
            "retired": sum(count for _, _, count in instructions), "idle_skipped": idle,
            "instructions": [list(row) for row in instructions],
            "call_targets": [list(row) for row in sorted(targets)]}


def body(first, count, words=WORDS):
    """The four words of the function at `first`, each retired `count` times."""
    index = (first - BASE) // 4
    return [(first + 4 * i, words[index + i], count) for i in range(4)]


# f ten times, g five times, seven retirements that no function covers
# and three in h's range of a word the image does not hold there.
MIXED = body(F, 10) + body(G, 5) + [(FAR, OTHER, 7), (H, OTHER, 3)]
CALLED = [(F, WORDS[0]), (G, WORDS[4])]


def outside(result):
    return [result["outside"][key] for key in ("uncovered", "other_bytes", "excluded")]


def functions(result):
    return [result["functions"][key] for key in ("mapped", "reached", "excluded")]


class Share(unittest.TestCase):
    def test_share_and_each_place_the_rest_goes(self):
        result = measure(record(MIXED, CALLED, idle=41), one_map(), IMAGE)
        # 40 + 20 inside of 70: six sevenths, 85.714285...%, shown rounded down.
        self.assertEqual(result, {
            "format": "pinch64-map-share", "version": 1, "verdict": "fail",
            "threshold_percent": "95", "retired": 70, "inside": 60, "share": "6/7",
            "share_percent": "85.7142",
            "outside": {"uncovered": 7, "other_bytes": 3, "excluded": 0},
            "idle_skipped": 41, "from_request": 3, "requests": 5,
            "functions": {"mapped": 3, "reached": 2, "excluded": 0},
            "call_targets": 2, "image": "cartridge",
        })
        # A table for each function and relocation reads as the inline arrays do.
        self.assertEqual(measure(record(MIXED, CALLED, idle=41), one_map(inline=False), IMAGE),
                         result)
        # An unknown idle count is carried as unknown.
        unknown = record(MIXED, CALLED)
        unknown["idle_skipped"] = None
        self.assertIsNone(measure(unknown, one_map(), IMAGE)["idle_skipped"])
        # Another image than the record's cartridge is scored and named.
        other = IMAGE + bytes(4)
        self.assertEqual(measure(record(MIXED, CALLED), one_map(), other)["image"], "other")

    def test_threshold_is_compared_exactly(self):
        run = record(MIXED, CALLED)
        for threshold, verdict in (("85.7142", "pass"), ("85.714285", "pass"),
                                   ("85.714286", "fail"), ("85.7143", "fail"), ("0", "pass"),
                                   ("100", "fail")):
            result = measure(deepcopy(run), one_map(), IMAGE, threshold)
            self.assertEqual((result["verdict"], result["threshold_percent"]),
                             (verdict, threshold))
        # 19 of 20 is 95% exactly, and passes the default.
        edge = record([(F, WORDS[0], 19), (FAR, OTHER, 1)])
        result = measure(edge, one_map(), IMAGE)
        self.assertEqual((result["verdict"], result["share"], result["share_percent"]),
                         ("pass", "19/20", "95.0000"))
        # 18,999 of 20,000 shows as 94.9950 and fails.
        under = record([(F, WORDS[0], 18999), (FAR, OTHER, 1001)])
        result = measure(under, one_map(), IMAGE)
        self.assertEqual((result["verdict"], result["share_percent"]), ("fail", "94.9950"))
        whole = measure(record(body(F, 2)), one_map(), IMAGE, "100")
        self.assertEqual((whole["verdict"], whole["share"], whole["share_percent"]),
                         ("pass", "1/1", "100.0000"))
        none = measure(record([(FAR, OTHER, 4)]), one_map(), IMAGE)
        self.assertEqual((none["verdict"], none["share"], none["share_percent"]),
                         ("fail", "0/1", "0.0000"))

    def test_a_call_target_inside_a_function_excludes_it(self):
        merged = one_map((("private_fg", F, 0x20), ("private_h", H, 0x10)))
        result = measure(record(MIXED + body(H, 1), CALLED), merged, IMAGE)
        # g's first word is a call target inside private_fg: its 60 count
        # for nothing and stay in the 74. h still counts.
        self.assertEqual((result["inside"], result["retired"], outside(result)),
                         (4, 74, [7, 3, 60]))
        self.assertEqual(functions(result), [2, 2, 1])
        # A target at a function's first instruction excludes nothing.
        result = measure(record(MIXED, CALLED), one_map(), IMAGE)
        self.assertEqual(functions(result), [3, 2, 0])
        # A target whose word the section does not hold there excludes
        # nothing: it is other code at that address.
        elsewhere = MIXED + [(G + 4, OTHER, 2)]
        result = measure(record(elsewhere, CALLED + [(G + 4, OTHER)]), one_map(), IMAGE)
        self.assertEqual((result["inside"], outside(result), functions(result)),
                         (60, [7, 5, 0], [3, 2, 0]))
        # The same target with the section's own word does.
        result = measure(record(MIXED, CALLED + [(G + 4, WORDS[5])]), one_map(), IMAGE)
        self.assertEqual((result["inside"], outside(result), functions(result)),
                         (40, [7, 3, 20], [3, 2, 1]))

    def test_overlapping_functions_count_once_and_exclude_apart(self):
        # private_fg overlaps f and g. Every instruction counts once.
        both = one_map(THREE + (("private_fg", F, 0x20),))
        result = measure(record(MIXED, [(F, WORDS[0])]), both, IMAGE)
        self.assertEqual((result["inside"], outside(result), functions(result)),
                         (60, [7, 3, 0], [4, 3, 0]))
        # With g called, private_fg is excluded. f and g still hold theirs.
        result = measure(record(MIXED, CALLED), both, IMAGE)
        self.assertEqual((result["inside"], outside(result), functions(result)),
                         (60, [7, 3, 0], [4, 3, 1]))
        # Alone, the excluded function leaves f's words out too. Without
        # h, its three other words have no function.
        alone = one_map((("private_fg", F, 0x20), ("private_g", G, 0x10)))
        result = measure(record(MIXED, CALLED), alone, IMAGE)
        self.assertEqual((result["inside"], outside(result), functions(result)),
                         (20, [10, 0, 40], [2, 2, 1]))

    def test_each_relocation_type_masks_its_own_bits(self):
        # g's second word differs from the image in the bits named.
        for kind, mask in (("R_MIPS_HI16", 0xFFFF), ("R_MIPS_LO16", 0xFFFF),
                           ("R_MIPS_26", 0x03FF_FFFF), ("R_MIPS_32", 0xFFFF_FFFF)):
            relocated = one_map(relocs=((kind, G + 4, 0x8004_0000),))
            for bit in range(32):
                word = WORDS[5] ^ 1 << bit
                run = record(body(G, 5)[:1] + [(G + 4, word, 5)])
                result = measure(run, relocated, IMAGE)
                expected = 10 if mask >> bit & 1 else 5
                self.assertEqual(result["inside"], expected, (kind, bit))
                self.assertEqual(outside(result), [0, 10 - expected, 0], (kind, bit))
                # Without the relocation, and with one at the next word,
                # no bit may differ.
                for other in (one_map(), one_map(relocs=((kind, G + 8, 0x8004_0000),))):
                    self.assertEqual(measure(deepcopy(run), other, IMAGE)["inside"], 5)
        # All of the masked bits at once, and two types at one address.
        run = record([(G + 4, WORDS[5] ^ 0xFFFF, 2), (G + 8, WORDS[6] ^ 0x03FF_FFFF, 3)])
        relocated = one_map(relocs=(("R_MIPS_LO16", G + 4, 0), ("R_MIPS_26", G + 8, 0)))
        self.assertEqual(measure(deepcopy(run), relocated, IMAGE)["inside"], 5)
        stacked = one_map(relocs=(("R_MIPS_LO16", G + 8, 0), ("R_MIPS_26", G + 8, 0)))
        self.assertEqual(measure(run, stacked, IMAGE)["inside"], 3)

    def test_a_relocation_masks_only_in_its_own_section(self):
        # Two sections over one range. Only the first has the relocation,
        # and only the second has a function at the address.
        text = (section("private_a", ROM, BASE, 0x30, (("private_f", F, 0x10),),
                        (("R_MIPS_32", G, 0),))
                + section("private_b", ROM, BASE, 0x30, (("private_g", G, 0x10),)))
        result = measure(record([(G, OTHER, 6)]), text.encode(), IMAGE)
        self.assertEqual((result["inside"], outside(result)), (0, [0, 6, 0]))

    def test_overlays_at_one_address_are_told_apart_by_content(self):
        # Overlay B holds h's words at f's address.
        second = body(H, 3)
        shifted = [(F + 4 * i, word, count) for i, (_, word, count) in enumerate(second)]
        run = body(F, 10) + shifted
        two = (section("private_a", ROM, F, 0x10, (("private_a_entry", F, 0x10),))
               + section("private_b", ROM + 0x20, F, 0x10, (("private_b_entry", F, 0x10),)))
        targets = [(F, WORDS[0]), (F, WORDS[8])]
        result = measure(record(run, targets), two.encode(), IMAGE)
        self.assertEqual((result["inside"], result["retired"], functions(result)),
                         (52, 52, [2, 2, 0]))
        # With the first overlay alone, the second one's twelve are other bytes.
        first = section("private_a", ROM, F, 0x10, (("private_a_entry", F, 0x10),))
        result = measure(record(run, targets), first.encode(), IMAGE)
        self.assertEqual((result["inside"], outside(result), functions(result)),
                         (40, [0, 12, 0], [1, 1, 0]))
        # A function of the first overlay that spans the second's inner
        # target is not excluded by it: the bytes there are not its own.
        inner = targets + [(F + 8, WORDS[10])]
        result = measure(record(run, inner), first.encode(), IMAGE)
        self.assertEqual(functions(result), [1, 1, 0])
        # Its own word there does exclude it.
        result = measure(record(run, targets + [(F + 8, WORDS[2])]), first.encode(), IMAGE)
        self.assertEqual((result["inside"], outside(result), functions(result)),
                         (0, [0, 12, 40], [1, 1, 1]))

    def test_identical_sections_count_once_and_are_excluded_together(self):
        twice = (section("private_a", ROM, BASE, 0x30, (("private_fg", F, 0x20),))
                 + section("private_copy", ROM, BASE, 0x30, (("private_fg_copy", F, 0x20),)))
        result = measure(record(MIXED, [(F, WORDS[0])]), twice.encode(), IMAGE)
        self.assertEqual((result["inside"], result["retired"], functions(result)),
                         (60, 70, [2, 2, 0]))
        result = measure(record(MIXED, CALLED), twice.encode(), IMAGE)
        self.assertEqual((result["inside"], outside(result), functions(result)),
                         (0, [10, 0, 60], [2, 2, 2]))

    def test_sections_and_functions_that_supply_no_word(self):
        run = record(body(F, 10) + body(G, 5))
        # No `rom`: the section has no bytes to compare.
        bss = section("private_bss", None, BASE, 0x30, THREE).encode()
        result = measure(deepcopy(run), bss, IMAGE)
        self.assertEqual((result["inside"], outside(result), functions(result)),
                         (0, [0, 60, 0], [3, 0, 0]))
        # The image ends inside g: its last two words are not there.
        short = IMAGE[:ROM + 0x18]
        result = measure(deepcopy(run), one_map(), short)
        self.assertEqual((result["inside"], outside(result)), (50, [0, 10, 0]))
        result = measure(deepcopy(run), one_map(), IMAGE[:ROM + 0x1B])
        self.assertEqual(result["inside"], 50)
        # A `rom` past the end, and one that wraps below the section.
        far = section("private_far", 0xFFFF_FFF0, BASE, 0x30, THREE).encode()
        self.assertEqual(outside(measure(deepcopy(run), far, IMAGE)), [0, 60, 0])
        # A function of size 0 is mapped and holds nothing.
        empty = one_map((("private_f", F, 0x10), ("private_none", G, 0)))
        result = measure(deepcopy(run), empty, IMAGE)
        self.assertEqual((result["inside"], outside(result), functions(result)),
                         (40, [20, 0, 0], [2, 1, 0]))
        # A map without sections, and a section without functions.
        for text in (b"section = []\n",
                     section("private_main", ROM, BASE, 0x30, ()).encode()):
            result = measure(deepcopy(run), text, IMAGE)
            self.assertEqual((result["inside"], outside(result), functions(result)),
                             (0, [60, 0, 0], [0, 0, 0]))

    def test_largest_ranges_outside_the_map(self):
        run = record(MIXED + [(FAR + 4, OTHER, 2), (FAR + 4, OTHER + 1, 1), (FAR + 12, OTHER, 1),
                              (H + 4, OTHER, 9)], CALLED)
        self.assertNotIn("largest_outside", measure(deepcopy(run), one_map(), IMAGE))
        listed = measure(deepcopy(run), one_map(), IMAGE, listed=5)["largest_outside"]
        # h's two words are one run of 12. The far words are 7 + 2 + 1 at
        # two adjacent addresses, then one apart.
        self.assertEqual(listed, [
            {"start": "0x80001020", "end": "0x80001028", "retired": 12, "reason": "other_bytes"},
            {"start": "0x80002000", "end": "0x80002008", "retired": 10, "reason": "uncovered"},
            {"start": "0x8000200c", "end": "0x80002010", "retired": 1, "reason": "uncovered"},
        ])
        self.assertEqual(measure(deepcopy(run), one_map(), IMAGE, listed=1)["largest_outside"],
                         listed[:1])
        # An excluded function is one run, apart from what follows it.
        merged = one_map((("private_fg", F, 0x20), ("private_h", H, 0x10)))
        listed = measure(run, merged, IMAGE, listed=2)["largest_outside"]
        self.assertEqual(listed, [
            {"start": "0x80001000", "end": "0x80001020", "retired": 60, "reason": "excluded"},
            {"start": "0x80001020", "end": "0x80001028", "retired": 12, "reason": "other_bytes"},
        ])


class Refused(unittest.TestCase):
    def refused(self, reason, run=None, text=None, image=IMAGE, threshold="95"):
        run = record(MIXED, CALLED) if run is None else run
        with self.assertRaises(Refusal) as caught:
            measure(run, one_map() if text is None else text, image, threshold)
        self.assertEqual(str(caught.exception), reason)

    def test_records(self):
        def changed(**members):
            run = record(MIXED, CALLED)
            run.update(members)
            return run

        rows = record(MIXED, CALLED)["instructions"]
        cases = (
            ([], "not a version 1 retire record"),
            (changed(format="pinch64-code-record"), "not a version 1 retire record"),
            (changed(version=2), "not a version 1 retire record"),
            (changed(version=True), "not a version 1 retire record"),
            (changed(cartridge_sha256="A" * 64), "no cartridge SHA-256"),
            (changed(from_request=-1),
             "the first counted request is not an unsigned integer in range"),
            (changed(requests=2**32), "the request count is not an unsigned integer in range"),
            (changed(retired=70.0), "the retired count is not an unsigned integer in range"),
            (changed(idle_skipped="none"), "the idle count is not an unsigned integer in range"),
            (changed(instructions={}), "instructions is not a list"),
            (changed(instructions=rows[:1] + [rows[1][:2]] + rows[2:]),
             "an entry of instructions is malformed"),
            (changed(instructions=[[F + 2, 0, 70]]), "a PC is not word aligned"),
            (changed(instructions=[[2**32, 0, 70]]), "a PC is not an unsigned integer in range"),
            (changed(instructions=[[F, True, 70]]),
             "an instruction word is not an unsigned integer in range"),
            (changed(instructions=rows[1:] + rows[:1]),
             "instructions is not in ascending order without repeats"),
            (changed(instructions=rows[:1] + rows),
             "instructions is not in ascending order without repeats"),
            (changed(instructions=[[F, WORDS[0], 0]] + rows[1:]),
             "an instruction is listed with no retirement"),
            (changed(retired=71), "the counts do not add up to the retired count"),
            # An empty counted part has no share.
            (changed(retired=0, instructions=[], call_targets=[]),
             "the record counts no retired instruction"),
            (changed(call_targets=None), "call targets is not a list"),
            (changed(call_targets=[[F, WORDS[0], 1]]), "an entry of call targets is malformed"),
            (changed(call_targets=[[G, WORDS[4]], [F, WORDS[0]]]),
             "call targets is not in ascending order without repeats"),
            (changed(call_targets=[[F + 4, WORDS[0]]]),
             "a call target is not among the retired instructions"),
        )
        for run, reason in cases:
            with self.subTest(reason=reason):
                self.refused(reason, run=run)

    def test_maps(self):
        good = one_map().decode()
        cases = (
            (b"\xff", "the map is not valid TOML in UTF-8"),
            (b"[[section]\n", "the map is not valid TOML in UTF-8"),
            (b"", "the map has no array of section tables"),
            (b"[section]\nname = 'private'\n", "the map has no array of section tables"),
            (b"section = [1]\n", "the map has no array of section tables"),
            (good.replace('name = "private_main"\n', ""), "a section has no name"),
            (good.replace("vram = 0x80001000\nsize", "size"), "a section has no vram of 32 bits"),
            (good.replace("size = 0x30\n", "size = -1\n"), "a section has no size of 32 bits"),
            (good.replace("rom = 0x00000100", "rom = 0x100000000"),
             "a section has no rom of 32 bits"),
            (good.replace("rom = 0x00000100", 'rom = "none"'), "a section has no rom of 32 bits"),
            (good[:good.index("functions")], "a section has no array of functions tables"),
            (good.replace('name = "private_g", ', ""), "a function has no name"),
            (good.replace("vram = 0x80001010, ", ""), "a function has no vram of 32 bits"),
            (good.replace("vram = 0x80001010, size = 0x10", "vram = 0x80001010, size = true"),
             "a function has no size of 32 bits"),
            (good.replace("0x80001010", "0x80001012"), "a function is not word aligned"),
            (good.replace("vram = 0x80001010, size = 0x10", "vram = 0x80001010, size = 0x12"),
             "a function is not word aligned"),
            (good.replace("rom = 0x00000100", "rom = 0x00000102"),
             "a function is not word aligned"),
            (good.replace("vram = 0x80001020, size = 0x10", "vram = 0x80001020, size = 0x14"),
             "a function lies outside its section"),
            (good.replace("vram = 0x80001000, size = 0x10", "vram = 0x80000FFC, size = 0x10"),
             "a function lies outside its section"),
            (one_map(relocs=(("R_MIPS_GPREL16", G, 0),)),
             "a relocation has a type the format does not read"),
            (one_map(relocs=(("R_MIPS_NONE", G, 0),)),
             "a relocation has a type the format does not read"),
            (one_map(relocs=(("R_MIPS_26", G, 0),)).decode().replace(", target_vram = 0x00000000",
                                                                     ""),
             "a relocation has no target_vram of 32 bits"),
            (one_map(relocs=(("R_MIPS_26", G, 0),)).decode().replace('type = "R_MIPS_26", ', ""),
             "a relocation has no type"),
            (good.replace("functions = [", "relocs = 3\nfunctions = ["),
             "a section has no array of relocs tables"),
        )
        for text, reason in cases:
            text = text.encode() if isinstance(text, str) else text
            with self.subTest(reason=reason, text=text[:40]):
                self.refused(reason, text=text)

    def test_images_and_thresholds(self):
        # The first word of a byte-swapped or little-endian cartridge image.
        for magic in ("37804012", "40123780"):
            self.refused("the image is not in z64 byte order",
                         image=bytes.fromhex(magic) + IMAGE[4:])
        for threshold in ("", "95%", "+95", "-1", "1e2", "095", "95.", ".5", "95.1234567", 95):
            with self.subTest(threshold=threshold):
                self.refused("the threshold is not a percentage", threshold=threshold)
        for threshold in ("101", "100.000001", "999"):
            self.refused("the threshold is above 100", threshold=threshold)


class CommandLine(unittest.TestCase):
    def run_tool(self, folder, *arguments, run=None, text=None, image=IMAGE):
        paths = [Path(folder) / f"secret-{name}" for name in ("record", "map", "image")]
        paths[0].write_text(json.dumps(record(MIXED, CALLED) if run is None else run))
        paths[1].write_bytes(one_map() if text is None else text)
        paths[2].write_bytes(image)
        return subprocess.run([sys.executable, "-I", "-B", str(SCRIPT), *arguments, *paths],
                              capture_output=True, text=True, check=False)

    def private(self, folder, done):
        for value in (folder, "secret-", "private_", "Traceback", hashlib.sha256(IMAGE).hexdigest()):
            self.assertNotIn(value, done.stdout + done.stderr)

    def test_pass_fail_and_counts_only_output(self):
        with tempfile.TemporaryDirectory() as folder:
            done = self.run_tool(folder)
            self.assertEqual((done.returncode, done.stderr), (1, ""))
            self.assertEqual(json.loads(done.stdout), measure(record(MIXED, CALLED), one_map(), IMAGE))
            self.private(folder, done)
            # No guest address either, until `--ranges` asks.
            for address in ("8000", "2147"):
                self.assertNotIn(address, done.stdout)
            done = self.run_tool(folder, "--threshold", "85.5")
            self.assertEqual((done.returncode, json.loads(done.stdout)["verdict"]), (0, "pass"))
            done = self.run_tool(folder, "--ranges", "1", "--threshold", "85.5")
            self.assertEqual(done.returncode, 0)
            self.assertEqual(json.loads(done.stdout)["largest_outside"], [
                {"start": "0x80002000", "end": "0x80002004", "retired": 7, "reason": "uncovered"}])
            self.private(folder, done)

    def test_refusals_exit_2_without_private_text(self):
        with tempfile.TemporaryDirectory() as folder:
            duplicate = json.dumps(record(MIXED, CALLED))[:-1] + ', "retired": 70}'
            cases = (
                ((), {"run": {"format": "private_other"}}, "not a version 1 retire record\n"),
                ((), {"text": b'section = "private_text"'},
                 "the map has no array of section tables\n"),
                ((), {"image": bytes.fromhex("40123780")},
                 "the image is not in z64 byte order\n"),
                (("--threshold", "private_95"), {}, "the threshold is not a percentage\n"),
                (("--ranges", "private_3"), {}, "expected a count of ranges from 0 to 9999\n"),
                (("--ranges", "10000"), {}, "expected a count of ranges from 0 to 9999\n"),
            )
            for arguments, files, said in cases:
                with self.subTest(said=said):
                    done = self.run_tool(folder, *arguments, **files)
                    self.assertEqual((done.returncode, done.stdout), (2, ""))
                    self.assertEqual(done.stderr, said)
                    self.private(folder, done)
            paths = [Path(folder) / f"secret-{name}" for name in ("record", "map", "image")]
            paths[0].write_text(duplicate)
            done = subprocess.run([sys.executable, "-I", "-B", str(SCRIPT), *paths],
                                  capture_output=True, text=True, check=False)
            self.assertEqual((done.returncode, done.stderr),
                             (2, "record: a member is given twice\n"))
            # Each file missing or a directory, named by its role alone.
            paths[0].write_text(json.dumps(record(MIXED, CALLED)))
            roles = ("record", "map", "image")
            for index, other in ((0, "secret-missing"), (1, "secret-missing"), (2, "."), (0, ".")):
                given = list(paths)
                given[index] = Path(folder) / other
                done = subprocess.run([sys.executable, "-I", "-B", str(SCRIPT), *given],
                                      capture_output=True, text=True, check=False)
                self.assertEqual((done.returncode, done.stdout), (2, ""))
                self.assertEqual(done.stderr, f"{roles[index]}: expected a regular file\n")
                self.private(folder, done)
            for given in (paths[:2], paths + paths[:1], ["--private_option", *paths]):
                done = subprocess.run([sys.executable, "-I", "-B", str(SCRIPT), *given],
                                      capture_output=True, text=True, check=False)
                self.assertEqual((done.returncode, done.stdout), (2, ""))
                self.assertTrue(done.stderr.endswith("invalid arguments, see --help\n"))
                self.private(folder, done)


if __name__ == "__main__":
    unittest.main()
