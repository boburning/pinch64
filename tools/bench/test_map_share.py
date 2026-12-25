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
    assert result["outside"]["relocation_unverified"] == 0
    return [result["outside"][key] for key in ("uncovered", "other_bytes", "excluded")]


def functions(result):
    return [result["functions"][key] for key in ("mapped", "reached", "excluded")]


def placed(result):
    """Inside, of them through a relocation, and the four places outside."""
    return [result["inside"], result["inside_masked"],
            *(result["outside"][key] for key in
              ("uncovered", "other_bytes", "relocation_unverified", "excluded"))]


class Share(unittest.TestCase):
    def test_share_and_each_place_the_rest_goes(self):
        result = measure(record(MIXED, CALLED, idle=41), one_map(), IMAGE)
        # 40 + 20 inside of 70: six sevenths, 85.714285...%, shown rounded
        # down. With the 41 idle instructions, 60 of 111 is 20/37, 54.054054...%.
        self.assertEqual(result, {
            "format": "pinch64-map-share", "version": 3, "verdict": "fail",
            "threshold_percent": "95", "retired": 70, "inside": 60, "inside_masked": 0,
            "share": "6/7", "share_percent": "85.7142",
            "share_exact": "6/7", "share_exact_percent": "85.7142",
            "masked_changes_verdict": False,
            "share_with_idle": "20/37", "share_with_idle_percent": "54.0540",
            "idle_changes_verdict": False,
            "outside": {"uncovered": 7, "other_bytes": 3, "relocation_unverified": 0,
                        "excluded": 0},
            "idle_skipped": 41, "idle_inside": 0, "idle_placed": False,
            "from_request": 3, "requests": 5,
            "functions": {"mapped": 3, "reached": 2, "excluded": 0, "smallest_bytes": 16,
                          "median_bytes": 16},
            "call_targets": 2, "image": "cartridge",
        })
        # A table for each function and relocation reads as the inline arrays do.
        self.assertEqual(measure(record(MIXED, CALLED, idle=41), one_map(inline=False), IMAGE),
                         result)

    def test_another_image_than_the_cartridge_is_unscored(self):
        # The counts are the same. Only the verdict and the image differ.
        scored = measure(record(MIXED, CALLED), one_map(), IMAGE, "50")
        self.assertEqual((scored["verdict"], scored["image"]), ("pass", "cartridge"))
        other = IMAGE + bytes(4)
        result = measure(record(MIXED, CALLED), one_map(), other, "50")
        self.assertEqual({key: result[key] for key in ("verdict", "image")},
                         {"verdict": "unscored", "image": "other"})
        self.assertEqual({**result, "verdict": "pass", "image": "cartridge"}, scored)
        # Said to be derived, it gets a verdict and stays marked.
        for threshold, verdict in (("50", "pass"), ("95", "fail")):
            result = measure(record(MIXED, CALLED), one_map(), other, threshold, derived=True)
            self.assertEqual((result["verdict"], result["image"]),
                             (verdict, "derived, unverified"))
        # The option changes nothing for the cartridge itself.
        self.assertEqual(measure(record(MIXED, CALLED), one_map(), IMAGE, "50", derived=True),
                         scored)

    def test_idle_instructions_give_a_lower_bound(self):
        # 19 of 20 passes at 95. One idle instruction makes it 19 of 21.
        run = [(F, WORDS[0], 19), (FAR, OTHER, 1)]
        result = measure(record(run), one_map(), IMAGE)
        self.assertEqual((result["verdict"], result["share_with_idle"],
                          result["idle_changes_verdict"]), ("pass", "19/20", False))
        result = measure(record(run, idle=1), one_map(), IMAGE)
        self.assertEqual((result["verdict"], result["share"], result["share_with_idle"],
                          result["share_with_idle_percent"], result["idle_changes_verdict"]),
                         ("pass", "19/20", "19/21", "90.4761", True))
        # Where both fail, or both pass, nothing is flagged.
        result = measure(record(run, idle=1), one_map(), IMAGE, "96")
        self.assertEqual((result["verdict"], result["idle_changes_verdict"]), ("fail", False))
        result = measure(record(run, idle=1), one_map(), IMAGE, "90")
        self.assertEqual((result["verdict"], result["idle_changes_verdict"]), ("pass", False))

    def test_a_version_2_record_places_its_idle_instructions(self):
        def placed(run, places, *more):
            made = record(run, idle=sum(count for _, count in places))
            made.update(version=2, idle=[list(row) for row in sorted(places)])
            result = measure(made, one_map(), IMAGE, *more)
            return (result["verdict"], result["share"], result["idle_inside"],
                    result["share_with_idle"], result["idle_changes_verdict"],
                    result["idle_placed"])

        run = [(F, WORDS[0], 19), (FAR, OTHER, 1)]
        # Idle laps passed inside the map count inside: 19 + 80 of 100.
        self.assertEqual(placed(run, [(F, 80)]), ("pass", "19/20", 80, "99/100", False, True))
        # Passed outside the map they count outside: 19 of 100.
        self.assertEqual(placed(run, [(FAR, 80)]), ("pass", "19/20", 0, "19/100", True, True))
        # At an address where nothing retired stepped, they count outside.
        self.assertEqual(placed(run, [(F + 4, 80)]), ("pass", "19/20", 0, "19/100", True, True))
        # Each place by itself: 19 + 30 of 20 + 30 + 50.
        self.assertEqual(placed(run, [(F, 30), (FAR, 50)]),
                         ("pass", "19/20", 30, "49/100", True, True))
        # An address that also retired a word the image does not hold is not inside.
        mixed = [(F, WORDS[0], 19), (F, OTHER, 1)]
        self.assertEqual(placed(mixed, [(F, 80)]), ("pass", "19/20", 0, "19/100", True, True))
        # Idle laps inside the map can lift a failing share over the line,
        # and the verdict still goes by the share alone.
        low = [(F, WORDS[0], 9), (FAR, OTHER, 1)]
        self.assertEqual(placed(low, [(F, 990)]), ("fail", "9/10", 990, "999/1000", True, True))
        # A version 1 record places none, whatever it holds.
        old = record(run, idle=80)
        old["idle"] = [[F, 80]]
        result = measure(old, one_map(), IMAGE)
        self.assertEqual((result["idle_inside"], result["idle_placed"], result["share_with_idle"]),
                         (0, False, "19/100"))
        # No idle laps: nothing to place.
        self.assertEqual(placed(run, []), ("pass", "19/20", 0, "19/20", False, True))

    def test_function_sizes_show_a_degenerate_map(self):
        # One function for each word passes, and the sizes say so.
        words = tuple((f"private_{i}", F + 4 * i, 4) for i in range(8))
        result = measure(record(body(F, 10) + body(G, 5), CALLED), one_map(words), IMAGE)
        self.assertEqual((result["verdict"], result["share"], result["functions"]),
                         ("pass", "1/1", {"mapped": 8, "reached": 8, "excluded": 0,
                                          "smallest_bytes": 4, "median_bytes": 4}))
        # Sizes 0, 16 and 32: the lower median of an even count is taken.
        mixed = one_map((("private_f", F, 0x10), ("private_gh", G, 0x20),
                         ("private_none", F, 0)))
        sizes = measure(record(body(F, 1)), mixed, IMAGE)["functions"]
        self.assertEqual((sizes["smallest_bytes"], sizes["median_bytes"]), (0, 16))
        four = one_map((("private_f", F, 0x10), ("private_gh", G, 0x20),
                        ("private_none", F, 0), ("private_empty", G, 0)))
        sizes = measure(record(body(F, 1)), four, IMAGE)["functions"]
        self.assertEqual((sizes["smallest_bytes"], sizes["median_bytes"]), (0, 0))
        sizes = measure(record(body(F, 1)), b"section = []\n", IMAGE)["functions"]
        self.assertEqual((sizes["smallest_bytes"], sizes["median_bytes"]), (None, None))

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
        # The instruction at the target must be g's code. A `lui` that
        # retired at g's second address, where the image holds an
        # `addiu`, was other code: g keeps its 20.
        elsewhere = MIXED + [(G + 4, OTHER, 2)]
        result = measure(record(elsewhere, CALLED + [(G + 4, OTHER)]), one_map(), IMAGE)
        self.assertEqual((result["inside"], outside(result), functions(result)),
                         (60, [7, 5, 0], [3, 2, 0]))
        # The word that the image holds there excludes g, also when the
        # other word is a target at the same address.
        for more in ([], [(G + 4, OTHER)]):
            result = measure(record(elsewhere, CALLED + [(G + 4, WORDS[5])] + more),
                             one_map(), IMAGE)
            self.assertEqual((result["inside"], outside(result), functions(result)),
                             (40, [7, 5, 20], [3, 2, 1]))
        result = measure(record(MIXED, CALLED + [(G + 4, WORDS[5])]), one_map(), IMAGE)
        self.assertEqual((result["inside"], outside(result), functions(result)),
                         (40, [7, 3, 20], [3, 2, 1]))
        # Idle laps passed in the excluded function count outside, and
        # those in a function that still counts are inside.
        made = record(MIXED, CALLED + [(G + 4, WORDS[5])], idle=9)
        made.update(version=2, idle=[[F, 4], [G, 5]])
        result = measure(made, one_map(), IMAGE)
        self.assertEqual((result["inside"], result["idle_inside"]), (40, 4))
        # A function that no retired instruction is credited to is not
        # counted as excluded: h holds a target and nothing else.
        result = measure(record(MIXED + [(H + 4, OTHER, 1)], CALLED + [(H + 4, OTHER)]),
                         one_map(), IMAGE)
        self.assertEqual((result["inside"], outside(result), functions(result)),
                         (60, [7, 4, 0], [3, 2, 0]))

    def test_a_target_whose_relocation_the_map_omits_still_excludes(self):
        # A merged function of f and g. g starts with a relocated word,
        # so the word that retired there differs from the image. With the
        # relocation left out of the map, that one word is other bytes
        # and the other seven are credited. The image's word differs from
        # the target's only in the field of a relocation that its opcode
        # could carry, so the function is excluded all the same.
        for kind, stored, field in (("R_MIPS_HI16", 0x3C04_0000, 0x8012),
                                    ("R_MIPS_LO16", 0x2484_0000, 0x3456),
                                    ("R_MIPS_LO16", 0x8C85_0000, 0x3456),
                                    ("R_MIPS_26", 0x0C00_0000, 0x012_3456)):
            image = IMAGE[:ROM + 0x10] + stored.to_bytes(4, "big") + IMAGE[ROM + 0x14:]
            run = body(F, 1) + [(G, stored | field, 1)] + body(G, 1)[1:]
            for relocs, expected in (((), [0, 0, 0, 1, 0, 7]),
                                     (((kind, G, 0x8012_0000),), [0, 0, 0, 0, 0, 8])):
                merged = one_map((("private_fg", F, 0x20),), relocs)
                made = record(run, [(F, WORDS[0]), (G, stored | field)])
                made["cartridge_sha256"] = hashlib.sha256(image).hexdigest()
                result = measure(made, merged, image)
                self.assertEqual((placed(result), functions(result)), (expected, [1, 1, 1]),
                                 (kind, relocs))
                self.assertEqual(result["verdict"], "fail")

    def test_a_target_counts_only_on_an_instruction_kind_that_a_relocation_covers(self):
        def scored(stored, retired, relocs=(), cut=None):
            image = IMAGE[:ROM + 0x14] + stored.to_bytes(4, "big") + IMAGE[ROM + 0x18:]
            run = body(G, 5)[:1] + [(G + 4, retired, 5)] + body(G, 5)[2:]
            made = record(run, [(G, WORDS[4]), (G + 4, retired)])
            image = image[:cut]
            made["cartridge_sha256"] = hashlib.sha256(image).hexdigest()
            result = measure(made, one_map(relocs=relocs), image)
            return placed(result), functions(result)

        kept, excluded = ([15, 0, 0, 5, 0, 0], [3, 1, 0]), ([0, 0, 0, 5, 0, 15], [3, 1, 1])
        andi, ori, beq, jal = 0x3085_0000, 0x3485_0000, 0x1085_0000, 0x0C00_0000
        # The words differ only in their low half. An `ori` may carry the
        # low half of an address there and an `andi` may not: g's other
        # three words, five times each, stay inside under the `andi`.
        self.assertEqual(scored(ori, ori | 0x1234), excluded)
        self.assertEqual(scored(andi, andi | 0x1234), kept)
        # Only a jump has a 26-bit target. This `beq` differs within one.
        self.assertEqual(scored(jal, jal | 0x0155_5555), excluded)
        self.assertEqual(scored(beq, beq ^ 0x0015_5555), kept)
        # A bit outside the field: not g's code.
        self.assertEqual(scored(ori, ori | 0x0002_1234), kept)
        self.assertEqual(scored(andi, OTHER), kept)
        # A relocation that the map states there says that g's bytes
        # vary, so the target counts though no bit is verified.
        stated = ([0, 0, 0, 0, 5, 15], [3, 1, 1])
        self.assertEqual(scored(andi, andi | 0x1234, (("R_MIPS_LO16", G + 4, 0),)), stated)
        self.assertEqual(scored(ori, ori | 0x0002_1234, (("R_MIPS_LO16", G + 4, 0),)), stated)
        self.assertEqual(scored(andi, OTHER, (("R_MIPS_32", G + 4, 0),)), stated)
        # An image that ends before the target has no bytes of g there.
        # g's first word alone is credited: its last two are not there.
        self.assertEqual(scored(ori, ori | 0x1234, cut=ROM + 0x14),
                         ([5, 0, 0, 15, 0, 0], [3, 1, 0]))
        # A stated relocation does not change that. The word under it is
        # counted as unverified, as anywhere, and g is not excluded.
        self.assertEqual(scored(ori, ori | 0x1234, (("R_MIPS_32", G + 4, 0),), cut=ROM + 0x14),
                         ([5, 0, 0, 10, 5, 0], [3, 1, 0]))

    def test_a_target_excludes_only_the_overlay_whose_code_retired_there(self):
        # Overlay A holds f and g at ROM 0x100. Overlay B holds eight
        # `addu` words at the same addresses, from ROM 0x130.
        other = [0x0000_0021 | index + 1 << 11 for index in range(8)]
        image = IMAGE[:ROM + 0x30] + b"".join(word.to_bytes(4, "big") for word in other)
        ran_a = body(F, 10) + body(G, 10)
        ran_b = [(F + 4 * index, word, 3) for index, word in enumerate(other)]
        entries = [(F, WORDS[0]), (F, other[0])]

        def scored(functions_a, functions_b, targets, more=()):
            text = (section("private_a", ROM, F, 0x20, functions_a)
                    + section("private_b", ROM + 0x30, F, 0x20, functions_b))
            made = record(ran_a + ran_b + list(more), entries + targets)
            made["cartridge_sha256"] = hashlib.sha256(image).hexdigest()
            result = measure(made, text.encode(), image)
            return result["inside"], outside(result), functions(result)

        whole_a, whole_b = (("private_a_fg", F, 0x20),), (("private_b_fg", F, 0x20),)
        self.assertEqual(scored(whole_a, whole_b, []), (104, [0, 0, 0], [2, 2, 0]))
        # A call into the middle of B's function, on B's word: A keeps
        # its 80 and B's 24 are excluded. The other way round likewise.
        self.assertEqual(scored(whole_a, whole_b, [(G, other[4])]), (80, [0, 0, 24], [2, 2, 1]))
        self.assertEqual(scored(whole_a, whole_b, [(G, WORDS[4])]), (24, [0, 0, 80], [2, 2, 1]))
        self.assertEqual(scored(whole_a, whole_b, [(G, WORDS[4]), (G, other[4])]),
                         (0, [0, 0, 104], [2, 2, 2]))
        # A third program's word retired twice at that address and was
        # called. It is the code of neither function.
        self.assertEqual(scored(whole_a, whole_b, [(G, OTHER)], [(G, OTHER, 2)]),
                         (104, [0, 2, 0], [2, 2, 0]))
        # A starts a function where B is in the middle of one. A call of
        # A's function excludes nothing, and a call on B's word excludes B.
        split_a = (("private_a_f", F, 0x10), ("private_a_g", G, 0x10))
        self.assertEqual(scored(split_a, whole_b, [(G, WORDS[4])]), (104, [0, 0, 0], [3, 3, 0]))
        self.assertEqual(scored(split_a, whole_b, [(G, other[4])]), (80, [0, 0, 24], [3, 3, 1]))

    def test_overlapping_functions_of_a_section_are_refused(self):
        # A merged function with one-word functions over it would keep
        # the credit that its exclusion takes away.
        cases = (
            THREE + (("private_fg", F, 0x20),),
            (("private_fg", F, 0x20),) + tuple((f"private_{i}", F + 4 * i, 4) for i in range(8)),
            (("private_f", F, 0x14), ("private_g", G, 0x10)),
            (("private_f", F, 0x10), ("private_again", F, 0x10)),
        )
        for listed in cases:
            with self.assertRaises(Refusal) as caught:
                measure(record(MIXED, CALLED), one_map(listed), IMAGE)
            self.assertEqual(str(caught.exception), "two functions of a section overlap")
        # Functions that touch do not overlap, and one of size 0 holds nothing.
        touching = one_map(THREE + (("private_none", F + 4, 0),))
        self.assertEqual(functions(measure(record(MIXED, CALLED), touching, IMAGE)), [4, 2, 0])

    def test_each_relocation_type_masks_its_field_on_its_instruction_kinds(self):
        jal, lui, addiu, lw, ori = 0x0C00_0000, 0x3C04_0000, 0x2484_0000, 0x8C85_0000, 0x3484_0000

        def scored(kind, stored, retired):
            image = IMAGE[:ROM + 0x14] + stored.to_bytes(4, "big") + IMAGE[ROM + 0x18:]
            made = record(body(G, 5)[:1] + [(G + 4, retired, 5)])
            made["cartridge_sha256"] = hashlib.sha256(image).hexdigest()
            relocs = () if kind is None else ((kind, G + 4, 0x8004_0000),)
            return placed(measure(made, one_map(relocs=relocs), image))

        masked, unverified, other = ([10, 5, 0, 0, 0, 0], [5, 0, 0, 0, 5, 0],
                                     [5, 0, 0, 5, 0, 0])
        # Each bit apart: only a bit of the type's own field may differ.
        for kind, stored, field in (("R_MIPS_26", jal, 0x03FF_FFFF), ("R_MIPS_HI16", lui, 0xFFFF),
                                    ("R_MIPS_LO16", addiu, 0xFFFF), ("R_MIPS_LO16", lw, 0xFFFF)):
            for bit in range(32):
                expected = masked if field >> bit & 1 else unverified
                self.assertEqual(scored(kind, stored, stored ^ 1 << bit), expected, (kind, bit))
                # Without the relocation no bit may differ.
                self.assertEqual(scored(None, stored, stored ^ 1 << bit), other, (kind, bit))
            # The whole field at once.
            self.assertEqual(scored(kind, stored, stored | field), masked, kind)
        # The same word needs no mask, and is not counted as masked.
        self.assertEqual(scored("R_MIPS_26", jal | 0x400, jal | 0x400), [10, 0, 0, 0, 0, 0])
        # The instruction kinds of each type, by opcode, both ways.
        low = (0x09, 0x0D, 0x20, 0x21, 0x22, 0x23, 0x24, 0x25, 0x26, 0x27, 0x28, 0x29, 0x2A,
               0x2B, 0x2C, 0x2D, 0x2E, 0x1A, 0x1B, 0x37, 0x3F, 0x31, 0x35, 0x39, 0x3D)
        kinds = {"R_MIPS_26": (0x02, 0x03), "R_MIPS_HI16": (0x0F,), "R_MIPS_LO16": low}
        for kind, accepted in kinds.items():
            for opcode in range(64):
                stored = opcode << 26 | 0x0085_0000
                expected = masked if opcode in accepted else unverified
                self.assertEqual(scored(kind, stored, stored | 0x1234), expected, (kind, opcode))
        # `addi`, `slti`, `andi`, `xori`, `daddiu`, `cache`, `ll` and `sc`
        # take no address half, and SPECIAL has no immediate.
        for opcode in (0x00, 0x08, 0x0A, 0x0C, 0x0E, 0x19, 0x2F, 0x30, 0x38):
            self.assertNotIn(opcode, low)
        self.assertEqual(scored("R_MIPS_LO16", ori, ori | 0x1234), masked)
        # A `lui` and `addiu` pair that names another address than the image's.
        pair = one_map(relocs=(("R_MIPS_HI16", G, 0x8012_3456), ("R_MIPS_LO16", G + 4, 0x8012_3456)))
        image = IMAGE[:ROM + 0x10] + (lui.to_bytes(4, "big") + addiu.to_bytes(4, "big")
                                      ) + IMAGE[ROM + 0x18:]
        made = record([(G, lui | 0x8012, 4), (G + 4, addiu | 0x3456, 4)] + body(G, 4)[2:])
        made["cartridge_sha256"] = hashlib.sha256(image).hexdigest()
        result = measure(made, pair, image)
        # All sixteen are inside, eight of them through a relocation:
        # the share without those is one half.
        self.assertEqual(placed(result), [16, 8, 0, 0, 0, 0])
        self.assertEqual((result["share"], result["share_exact"], result["share_exact_percent"],
                          result["verdict"]), ("1/1", "1/2", "50.0000", "pass"))
        # The pass rests on the relocated words, and the flag says so.
        self.assertEqual(result["masked_changes_verdict"], True)
        self.assertEqual(measure(made, pair, image, "50")["masked_changes_verdict"], False)

    def test_a_full_word_relocation_verifies_nothing(self):
        # `R_MIPS_32` on every word of a function, over an image that
        # holds none of the words that retired there.
        every = tuple(("R_MIPS_32", G + 4 * i, 0) for i in range(4))
        wrong = [(G + 4 * i, OTHER + i, 5) for i in range(4)]
        result = measure(record(body(F, 10) + wrong), one_map(relocs=every), IMAGE)
        self.assertEqual((placed(result), result["verdict"], functions(result)),
                         ([40, 0, 0, 0, 20, 0], "fail", [3, 1, 0]))
        # Nor does it credit the image's own words there.
        result = measure(record(body(F, 10) + body(G, 5)), one_map(relocs=every), IMAGE)
        self.assertEqual(placed(result), [40, 0, 0, 0, 20, 0])
        # `R_MIPS_26` on every word does no better where the six
        # opcode bits agree: these words are not jumps.
        jumps = tuple(("R_MIPS_26", G + 4 * i, 0) for i in range(4))
        near = [(G + 4 * i, WORDS[4 + i] ^ 0x0155_5555, 5) for i in range(4)]
        result = measure(record(body(F, 10) + near), one_map(relocs=jumps), IMAGE)
        self.assertEqual(placed(result), [40, 0, 0, 0, 20, 0])
        # A wrong overlay under a full-word relocation: the map names
        # only overlay A at f's address and covers it with `R_MIPS_32`.
        # Overlay B's words retired there. Nothing is credited.
        overlay_b = [(F + 4 * i, WORDS[8 + i], 3) for i in range(4)]
        claimed = section("private_a", ROM, F, 0x10, (("private_a_entry", F, 0x10),),
                          tuple(("R_MIPS_32", F + 4 * i, 0) for i in range(4)))
        result = measure(record(overlay_b, [(F, WORDS[8])]), claimed.encode(), IMAGE)
        self.assertEqual((placed(result), result["share"], result["verdict"],
                          functions(result)), ([0, 0, 0, 0, 12, 0], "0/1", "fail", [1, 0, 0]))

    def test_a_relocation_masks_only_in_its_own_section(self):
        # Two sections over one range. Only the first has the relocation,
        # and only the second has a function at the address.
        jal = 0x0C00_0000
        image = IMAGE[:ROM + 0x10] + jal.to_bytes(4, "big") + IMAGE[ROM + 0x14:]
        made = record([(G, jal | 0x1234, 6)])
        made["cartridge_sha256"] = hashlib.sha256(image).hexdigest()
        text = (section("private_a", ROM, BASE, 0x30, (("private_f", F, 0x10),),
                        (("R_MIPS_26", G, 0),))
                + section("private_b", ROM, BASE, 0x30, (("private_g", G, 0x10),)))
        self.assertEqual(placed(measure(deepcopy(made), text.encode(), image)),
                         [0, 0, 0, 6, 0, 0])
        # In the section of the function it credits.
        text = (section("private_a", ROM, BASE, 0x30, (("private_f", F, 0x10),))
                + section("private_b", ROM, BASE, 0x30, (("private_g", G, 0x10),),
                          (("R_MIPS_26", G, 0),)))
        self.assertEqual(placed(measure(made, text.encode(), image)), [6, 6, 0, 0, 0, 0])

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
        # A target inside the second overlay excludes the first one's
        # function too: both words there are `addiu` and differ only in
        # the low half, which a relocation could cover.
        inner = targets + [(F + 8, WORDS[10])]
        result = measure(record(run, inner), first.encode(), IMAGE)
        self.assertEqual((result["inside"], outside(result), functions(result)),
                         (0, [0, 12, 40], [1, 1, 1]))
        result = measure(record(run, inner), two.encode(), IMAGE)
        self.assertEqual((result["inside"], outside(result), functions(result)),
                         (0, [0, 0, 52], [2, 2, 2]))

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
        # A NOP just past the end is not there either, with or without
        # bytes short of a word before it.
        for cut in (ROM + 0x18, ROM + 0x1A):
            past = [(G + 8, 0, 4)]
            made = record(past)
            result = measure(made, one_map(), IMAGE[:cut], derived=True)
            self.assertEqual((result["inside"], outside(result)), (0, [0, 4, 0]), cut)
        # The last whole word of the image is.
        result = measure(record([(G + 4, WORDS[5], 4)]), one_map(), IMAGE[:ROM + 0x18],
                         derived=True)
        self.assertEqual(result["inside"], 4)
        # A section without `rom` does not read from offset 0: this image
        # holds f's words there, where `vram` alone would point.
        low = IMAGE[ROM:ROM + 0x30]
        bare = section("private_bss", None, BASE, 0x30, THREE).encode()
        result = measure(record(body(F, 10)), bare, low, derived=True)
        self.assertEqual((result["inside"], outside(result)), (0, [0, 40, 0]))
        with_rom = section("private_text", 0, BASE, 0x30, THREE).encode()
        self.assertEqual(measure(record(body(F, 10)), with_rom, low, derived=True)["inside"], 40)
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
            ([], "not a version 1 or 2 retire record"),
            (changed(format="pinch64-code-record"), "not a version 1 or 2 retire record"),
            (changed(version=3), "not a version 1 or 2 retire record"),
            (changed(version=0), "not a version 1 or 2 retire record"),
            # Version 2 says where the idle laps were passed.
            (changed(version=2), "idle places are not a list of pairs"),
            (changed(version=2, idle=[[G]]), "idle places are not a list of pairs"),
            (changed(version=2, idle=[[G, 0]]), "an idle place is listed with no retirement"),
            (changed(version=2, idle=[[-4, 1]]), "an idle address is not an unsigned integer in range"),
            (changed(version=2, idle=[[G, 1], [G, 1]], idle_skipped=2),
             "idle places are not in ascending order without repeats"),
            (changed(version=2, idle=[[G, 1]], idle_skipped=2),
             "the idle places do not add up to the idle count"),
            (changed(version=2, idle=[[G, 3]], idle_skipped=2),
             "the idle places do not add up to the idle count"),
            (changed(version=2, idle=[[G + 4, 1], [G, 1]], idle_skipped=2),
             "idle places are not in ascending order without repeats"),
            (changed(version=2, idle=[[G, 1, 1]], idle_skipped=1),
             "idle places are not a list of pairs"),
            (changed(version=2, idle=[[G + 2, 1]], idle_skipped=1),
             "an idle address is not word aligned"),
            (changed(version=True), "not a version 1 or 2 retire record"),
            (changed(cartridge_sha256="A" * 64), "no cartridge SHA-256"),
            (changed(from_request=-1),
             "the first counted request is not an unsigned integer in range"),
            (changed(requests=2**32), "the request count is not an unsigned integer in range"),
            (changed(retired=70.0), "the retired count is not an unsigned integer in range"),
            (changed(idle_skipped="none"), "the idle count is not an unsigned integer in range"),
            # The count is part of the record: without it there is no bound.
            (changed(idle_skipped=None), "the idle count is not an unsigned integer in range"),
            ({key: value for key, value in record(MIXED, CALLED).items()
              if key != "idle_skipped"}, "the idle count is not an unsigned integer in range"),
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
            (one_map(relocs=(("R_MIPS_HI16", G, 0), ("R_MIPS_LO16", G, 0))),
             "two relocations name one address"),
            (one_map(relocs=(("R_MIPS_26", G, 0), ("R_MIPS_26", G, 4))),
             "two relocations name one address"),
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
            # Another image is unscored, with its own exit status.
            done = self.run_tool(folder, "--threshold", "85.5", image=IMAGE + bytes(4))
            printed = json.loads(done.stdout)
            self.assertEqual((done.returncode, done.stderr, printed["verdict"], printed["image"],
                              printed["inside"]), (3, "", "unscored", "other", 60))
            self.private(folder, done)
            for threshold, status, verdict in (("85.5", 0, "pass"), ("95", 1, "fail")):
                done = self.run_tool(folder, "--derived-image", "--threshold", threshold,
                                     image=IMAGE + bytes(4))
                printed = json.loads(done.stdout)
                self.assertEqual((done.returncode, printed["verdict"], printed["image"]),
                                 (status, verdict, "derived, unverified"))
            done = self.run_tool(folder, "--ranges", "1", "--threshold", "85.5")
            self.assertEqual(done.returncode, 0)
            self.assertEqual(json.loads(done.stdout)["largest_outside"], [
                {"start": "0x80002000", "end": "0x80002004", "retired": 7, "reason": "uncovered"}])
            self.private(folder, done)

    def test_refusals_exit_2_without_private_text(self):
        with tempfile.TemporaryDirectory() as folder:
            duplicate = json.dumps(record(MIXED, CALLED))[:-1] + ', "retired": 70}'
            cases = (
                ((), {"run": {"format": "private_other"}}, "not a version 1 or 2 retire record\n"),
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
