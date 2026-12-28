# SPDX-License-Identifier: GPL-3.0-or-later
"""Hand-counted maps, images and keys for map_key.py."""
import json
from pathlib import Path
import runpy
import subprocess
import sys
import tempfile
import unittest

SCRIPT = Path(__file__).with_name("map_key.py")
tool = runpy.run_path(str(SCRIPT))
Refusal, check = tool["Refusal"], tool["check"]

BASE, ROM = 0x8000_1000, 0x100
OVERLAY, ROM_A, ROM_B = 0x8000_2000, 0x200, 0x300
# Twelve words at ROM 0x100: f, g and h have four each. The second word of
# f is a `jal` that the image holds unlinked.
JAL, LINKED = 0x0C00_0000, 0x0C00_0400
WORDS = [0x2402_0000 + index for index in range(12)]
WORDS[1] = JAL
# Two overlays that run at one address. B ends the image.
A_WORDS = [0x2403_0000 + index for index in range(4)]
B_WORDS = [0x2404_0000 + index for index in range(4)]


def packed(words):
    return b"".join(word.to_bytes(4, "big") for word in words)


IMAGE = (bytes(ROM) + packed(WORDS)).ljust(ROM_A, b"\0") + packed(A_WORDS)
IMAGE = IMAGE.ljust(ROM_B, b"\0") + packed(B_WORDS)
F, G, H = BASE, BASE + 0x10, BASE + 0x20


def section(rom, vram, size, functions, relocs=(), inline=True):
    """One section. A function is (name, vram, size) and may add a basis."""
    head = '[[section]]\nname = "private_section"\n'
    head += ("" if rom is None else f"rom = 0x{rom:08X}\n")
    head += f"vram = 0x{vram:08X}\nsize = 0x{size:X}\n"
    if not inline:
        return head + "".join(
            f'[[section.functions]]\nname = "{row[0]}"\nvram = 0x{row[1]:08X}\n'
            f"size = 0x{row[2]:X}\n" + "".join(f'basis = "{basis}"\n' for basis in row[3:])
            for row in functions)
    if relocs:
        head += "\nrelocs = [\n" + "".join(
            f'    {{ type = "{kind}", vram = 0x{at:08X}, target_vram = 0x{at:08X} }},\n'
            for kind, at in relocs) + "]\n"
    return head + "\nfunctions = [\n" + "".join(
        f'    {{ name = "{row[0]}", vram = 0x{row[1]:08X}, size = 0x{row[2]:X}'
        + "".join(f', basis = "{basis}"' for basis in row[3:]) + " },\n"
        for row in functions) + "]\n\n"


THREE = (("private_f", F, 0x10), ("private_g", G, 0x10), ("private_h", H, 0x10))


def main_map(functions=THREE, relocs=(), inline=True):
    return section(ROM, BASE, 0x30, functions, relocs, inline).encode()


def overlay(rom, name="private_o", basis=()):
    return section(rom, OVERLAY, 0x10, ((name, OVERLAY, 0x10, *basis),)).encode()


def diluted_map():
    """299 distinct image places at one wordless address, plus an absent start."""
    rom = 0x400
    words = [0x2405_0000 + index for index in range(299 * 4)]
    image = IMAGE.ljust(rom, b"\0") + packed(words)
    text = main_map((THREE[0],)) + b"".join(overlay(rom + 16 * index) for index in range(299))
    return text, image, words[0]


def entry(vram, words=(), **more):
    return {"vram": vram, "words": [f"{word:08x}" for word in words], **more}


def key(*entries):
    return {"format": "pinch64-map-key", "version": 1, "functions": list(entries)}


KEY_F = entry(F, WORDS[:1])
KEY_G = entry(G, WORDS[4:6])
KEY_H = entry(H, WORDS[8:12])
KEY_A, KEY_B = entry(OVERLAY, A_WORDS[:2]), entry(OVERLAY, B_WORDS[:2])


# A module of three functions with four words each, as its own build has
# them and as the image holds them where the game loaded it. p calls and
# takes an address, and r loads through one: the loader rewrote the fields.
MODULE, ROM_M = 0x8010_0000, 0x400
P_BUILT = [0x27BD_FFE8, 0x0C00_0000, 0x3C04_0000, 0x2484_0000]
P_FIELDS = ["", "R_MIPS_26", "R_MIPS_HI16", "R_MIPS_LO16"]
P_HELD = [0x27BD_FFE8, 0x0C04_0010, 0x3C04_8010, 0x2484_0123]
Q_HELD = [0x2407_0001, 0x2407_0002, 0x2407_0003, 0x2407_0004]
R_BUILT, R_FIELDS = [0x2408_0001, 0x8C82_0000], ["", "R_MIPS_LO16"]
R_HELD = [0x2408_0001, 0x8C82_0040, 0x2408_0003, 0x2408_0004]
M_HELD = P_HELD + Q_HELD + R_HELD
PQR = ("private_p", "private_q", "private_r")


def image_with(*parts):
    """`IMAGE` and then words at image offsets, ascending."""
    image = IMAGE
    for rom, words in parts:
        image = image.ljust(rom, b"\0") + packed(words)
    return image


M_IMAGE = image_with((ROM_M, M_HELD))


def module_map(rom=ROM_M, vram=MODULE, names=PQR):
    """A section of 0x30 bytes with a start each 0x10, for each name given."""
    return section(rom, vram, 0x30, [(name, vram + 0x10 * index, 0x10)
                                     for index, name in enumerate(names) if name]).encode()


def part(offset, words, fields=None, **more):
    return {"offset": offset, "words": [f"{word:08x}" for word in words],
            "fields": [""] * len(words) if fields is None else list(fields), **more}


PART_P, PART_Q = part(0, P_BUILT, P_FIELDS), part(0x10, Q_HELD[:2])
PART_R = part(0x20, R_BUILT, R_FIELDS)


def keyed(*modules, functions=None):
    """A version 2 key. A module is a list of its functions."""
    value = {"format": "pinch64-map-key", "version": 2,
             "modules": [{"functions": list(module)} for module in modules]}
    if functions is not None:
        value["functions"] = list(functions)
    return value


M_KEY = keyed([PART_P, PART_Q, PART_R])


def placed(result):
    found = result["modules"]
    return [found[name] for name in ("modules", "unplaceable", "placements", "placed",
                                     "starts", "fit_unsupported", "ambiguous")]


def module_recall(result):
    found = result["modules"]
    return [found["functions"], found["found"], found["recall"], found["recall_percent"]]


def absent(result):
    return [result[name] for name in ("reported", "absent", "absent_share",
                                      "absent_share_percent", "verdict")]


def recall(result):
    found = result["key"]
    return [found["functions"], found["found"], found["recall"], found["recall_percent"]]


class Starts(unittest.TestCase):
    def test_every_start_present(self):
        # A fourth key function that the map lacks costs recall alone.
        extra = entry(0x8000_3000, [0x2405_0000])
        for inline in (True, False):
            result = check(main_map(inline=inline), IMAGE, key(KEY_F, KEY_G, KEY_H, extra))
            self.assertEqual(result, {
                "format": "pinch64-map-key-check", "version": 2, "verdict": "pass",
                "threshold_percent": "5", "reported": 3, "counted": 3, "absent": 0, "absent_share": "0/1",
                "absent_share_percent": "0.0000", "by_address_only": 0,
                "through_relocation": 0, "kinds": None, "without_call_elsewhere": None,
                "key": {"functions": 4, "found": 3, "recall": "3/4",
                        "recall_percent": "75.0000"},
                "library_names": {"library": 0, "named": 0, "right": 0, "wrong": 0,
                                  "unknown": 0, "not_reported": 0},
                "modules": None})

    def test_a_start_the_key_lacks_is_absent(self):
        result = check(main_map(), IMAGE, key(KEY_F, KEY_H))
        self.assertEqual(absent(result), [3, 1, "1/3", "33.3333", "fail"])
        self.assertEqual(recall(result), [2, 2, "1/1", "100.0000"])
        self.assertNotIn("lowest_absent", result)

    def test_a_start_is_compared_by_place_and_not_by_address_alone(self):
        cases = (
            # Other code at g's address.
            entry(G, [0x2402_00FF]),
            # Only the second word differs: every listed word counts.
            entry(G, [WORDS[4], 0x2402_00FF]),
            # Only the eighth and last word differs.
            entry(G, WORDS[4:11] + [0x2402_00FF]),
            # h's words at g's address.
            entry(G, WORDS[8:12]),
        )
        for other in cases:
            with self.subTest(other=other):
                result = check(main_map(), IMAGE, key(KEY_F, other, KEY_H))
                self.assertEqual(absent(result), [3, 1, "1/3", "33.3333", "fail"])
                self.assertEqual(recall(result), [3, 2, "2/3", "66.6666"])
        # Eight words that the image holds: g's four and h's four.
        result = check(main_map(), IMAGE, key(KEY_F, entry(G, WORDS[4:12]), KEY_H))
        self.assertEqual(absent(result)[:2], [3, 0])

    def test_overlays_at_one_address_are_told_apart_by_words(self):
        both = overlay(ROM_A) + overlay(ROM_B)
        result = check(both, IMAGE, key(KEY_A, KEY_B))
        self.assertEqual(absent(result), [2, 0, "0/1", "0.0000", "pass"])
        self.assertEqual(recall(result), [2, 2, "1/1", "100.0000"])
        # The key knows one overlay: the other start is absent.
        result = check(both, IMAGE, key(KEY_A))
        self.assertEqual(absent(result), [2, 1, "1/2", "50.0000", "fail"])
        self.assertEqual(recall(result), [1, 1, "1/1", "100.0000"])
        # The map has one overlay and the key the other.
        result = check(overlay(ROM_A), IMAGE, key(KEY_B))
        self.assertEqual(absent(result), [1, 1, "1/1", "100.0000", "fail"])
        self.assertEqual(recall(result), [1, 0, "0/1", "0.0000"])
        # The map has one overlay and the key both.
        result = check(overlay(ROM_B), IMAGE, key(KEY_A, KEY_B))
        self.assertEqual(absent(result)[:2], [1, 0])
        self.assertEqual(recall(result), [2, 1, "1/2", "50.0000"])

    def test_words_the_image_does_not_hold_at_the_start(self):
        # Overlay B ends the image: a fifth word is not there.
        result = check(overlay(ROM_B), IMAGE, key(entry(OVERLAY, B_WORDS)))
        self.assertEqual(absent(result)[:2], [1, 0])
        result = check(overlay(ROM_B), IMAGE, key(entry(OVERLAY, B_WORDS + [0])))
        self.assertEqual(absent(result)[:2], [1, 1])
        # A section without `rom` has no word. Its start has an address.
        bare = section(None, OVERLAY, 0x10, (("private_o", OVERLAY, 0x10),)).encode()
        self.assertEqual(absent(check(bare, IMAGE, key(KEY_A)))[:2], [1, 1])
        result = check(bare, IMAGE, key(entry(OVERLAY)))
        self.assertEqual((absent(result), result["by_address_only"]), ([1, 0, "0/1", "0.0000", "unscored"], 1))
        # Not even where its addresses are offsets of the image.
        low = section(None, ROM_A, 0x10, (("private_o", ROM_A, 0x10),)).encode()
        self.assertEqual(absent(check(low, IMAGE, key(entry(ROM_A, A_WORDS))))[:2], [1, 1])
        # A section whose bytes lie past the image.
        far = section(0x1000, OVERLAY, 0x10, (("private_o", OVERLAY, 0x10),)).encode()
        self.assertEqual(absent(check(far, IMAGE, key(KEY_A)))[:2], [1, 1])

    def test_a_relocation_of_the_map_lets_its_field_differ(self):
        linked = key(entry(F, [WORDS[0], LINKED]), KEY_G, KEY_H)
        result = check(main_map(), IMAGE, linked)
        self.assertEqual(absent(result), [3, 1, "1/3", "33.3333", "fail"])
        self.assertEqual(result["through_relocation"], 0)
        result = check(main_map(relocs=(("R_MIPS_26", F + 4),)), IMAGE, linked)
        self.assertEqual(absent(result), [3, 0, "0/1", "0.0000", "pass"])
        self.assertEqual(result["through_relocation"], 1)
        self.assertEqual(recall(result), [3, 3, "1/1", "100.0000"])
        for relocs in (
                # At another word.
                (("R_MIPS_26", F + 8),),
                # Of a type whose field a `jal` does not carry.
                (("R_MIPS_HI16", F + 4),),
                # A full word verifies nothing.
                (("R_MIPS_32", F + 4),)):
            with self.subTest(relocs=relocs):
                result = check(main_map(relocs=relocs), IMAGE, linked)
                self.assertEqual(absent(result)[:2], [3, 1])
        # The relocation does not excuse a bit outside its field.
        other = key(entry(F, [WORDS[0], 0x0800_0400]), KEY_G, KEY_H)
        result = check(main_map(relocs=(("R_MIPS_26", F + 4),)), IMAGE, other)
        self.assertEqual(absent(result)[:2], [3, 1])
        # The same words under a full-word relocation give no credit, as in the reader.
        exact = key(entry(F, WORDS[:2]), KEY_G, KEY_H)
        self.assertEqual(absent(check(main_map(), IMAGE, exact))[:2], [3, 0])
        result = check(main_map(relocs=(("R_MIPS_32", F + 4),)), IMAGE, exact)
        self.assertEqual(absent(result)[:2], [3, 1])
        # A start that one key function matches exactly is not through a relocation.
        two = key(entry(F, [WORDS[0]]), entry(F, [WORDS[0], LINKED]), KEY_G, KEY_H)
        result = check(main_map(relocs=(("R_MIPS_26", F + 4),)), IMAGE, two)
        self.assertEqual((result["through_relocation"], recall(result)[:2]), (0, [4, 4]))

    def test_a_key_function_without_words_matches_by_address(self):
        result = check(main_map(), IMAGE, key(KEY_F, entry(G), KEY_H))
        self.assertEqual(absent(result), [3, 0, "0/1", "0.0000", "unscored"])
        self.assertEqual(result["by_address_only"], 1)
        self.assertEqual(recall(result), [3, 3, "1/1", "100.0000"])
        # Words that match as well: not by address only.
        result = check(main_map(), IMAGE, key(KEY_F, entry(G), KEY_G, KEY_H))
        self.assertEqual((result["by_address_only"], recall(result)[:2], result["verdict"]),
                         (0, [4, 4], "pass"))
        # Words that do not match beside it: by address only, and not found.
        result = check(main_map(), IMAGE, key(KEY_F, entry(G), entry(G, [0x2402_00FF]), KEY_H))
        self.assertEqual((absent(result), result["by_address_only"]),
                         ([3, 0, "0/1", "0.0000", "unscored"], 1))
        self.assertEqual(recall(result), [4, 3, "3/4", "75.0000"])
        # It matches both overlays at its address, and no other address.
        both = overlay(ROM_A) + overlay(ROM_B) + main_map()
        result = check(both, IMAGE, key(entry(OVERLAY)))
        self.assertEqual(absent(result), [5, 3, "3/5", "60.0000", "unscored"])
        self.assertEqual((result["by_address_only"], recall(result)[:2]), (2, [1, 1]))

    def test_diluted_address_only_counts_are_diagnostic_not_gate_evidence(self):
        text, image, first_word = diluted_map()
        for version in (1, 2):
            with self.subTest(version=version):
                wordless = key(entry(OVERLAY)) | {"version": version}
                for threshold in ("5", "0", "100"):
                    result = check(text, image, wordless, threshold, listed=1)
                    self.assertEqual(absent(result), [300, 1, "1/300", "0.3333", "unscored"])
                    self.assertEqual((result["counted"], result["by_address_only"], result["threshold_percent"]),
                                     (300, 299, threshold))
                    self.assertEqual(recall(result), [1, 1, "1/1", "100.0000"])
                    self.assertEqual(result["lowest_absent"], ["0x80001000"])
                # A real worded place at one of those addresses only
                # supports that start, not the 298 other image places.
                worded = key(entry(OVERLAY, [first_word])) | {"version": version}
                result = check(text, image, worded)
                self.assertEqual(absent(result), [300, 299, "299/300", "99.6666", "fail"])
                self.assertEqual(result["by_address_only"], 0)
                # A wordless hit beside one genuine hit still relies on
                # address-only evidence for 298 starts.
                mixed = key(entry(OVERLAY), entry(OVERLAY, [first_word])) | {"version": version}
                result = check(text, image, mixed)
                self.assertEqual(absent(result), [300, 1, "1/300", "0.3333", "unscored"])
                self.assertEqual(result["by_address_only"], 298)

    def test_mixed_key_without_reliance_on_address_only_is_still_scored(self):
        unmatched = entry(0x8000_3000)
        worded_g = entry(G, WORDS[4:6], name="secret_g", library=True)
        for version in (1, 2):
            with self.subTest(version=version):
                fixed = key(KEY_F, entry(G), worded_g, KEY_H, unmatched) | {"version": version}
                text = main_map((("private_f", F, 0x10), ("secret_g", G, 0x10), THREE[2]))
                result = check(text, IMAGE, fixed, "0")
                self.assertEqual(absent(result), [3, 0, "0/1", "0.0000", "pass"])
                self.assertEqual((result["by_address_only"], result["library_names"]["right"]), (0, 1))
                self.assertEqual(recall(result), [5, 4, "4/5", "80.0000"])
                wrong = check(main_map(), IMAGE, fixed, "100")
                self.assertEqual((wrong["verdict"], wrong["by_address_only"], wrong["library_names"]["wrong"]),
                                 ("fail", 0, 1))
                lacking = key(KEY_F, entry(G), worded_g, unmatched) | {"version": version}
                self.assertEqual(absent(check(text, IMAGE, lacking)), [3, 1, "1/3", "33.3333", "fail"])

    def test_shares_by_basis_and_without_call_elsewhere(self):
        text = main_map((("private_f", F, 0x10, "call"),
                         ("private_g", G, 0x10, "call_elsewhere"),
                         ("private_h", H, 0x10, "after_function")))
        text += overlay(ROM_A, basis=("call_elsewhere",)) + overlay(ROM_B)
        # Present: f, overlay A. Absent: g, h, overlay B.
        result = check(text, IMAGE, key(KEY_F, KEY_A))
        self.assertEqual(absent(result), [5, 3, "3/5", "60.0000", "fail"])
        one = {"reported": 1, "counted": 1, "absent": 1, "absent_share": "1/1",
               "absent_share_percent": "100.0000"}
        self.assertEqual(result["kinds"], {
            "call": {"reported": 1, "counted": 1, "absent": 0, "absent_share": "0/1",
                     "absent_share_percent": "0.0000"},
            "call_elsewhere": {"reported": 2, "counted": 2, "absent": 1, "absent_share": "1/2",
                               "absent_share_percent": "50.0000"},
            "after_function": one, "unstated": one})
        self.assertEqual(result["without_call_elsewhere"], {
            "reported": 3, "counted": 3, "absent": 2, "absent_share": "2/3",
            "absent_share_percent": "66.6666"})
        # The gate counts every start: without them this map would differ.
        result = check(text, IMAGE, key(KEY_F, KEY_H, KEY_B), "20")
        self.assertEqual(absent(result), [5, 2, "2/5", "40.0000", "fail"])
        self.assertEqual(result["without_call_elsewhere"], {
            "reported": 3, "counted": 3, "absent": 0, "absent_share": "0/1",
            "absent_share_percent": "0.0000"})
        # Every start is of that kind: no share without them.
        result = check(overlay(ROM_A, basis=("call_elsewhere",)), IMAGE, key(KEY_A))
        self.assertEqual(result["without_call_elsewhere"], {
            "reported": 0, "counted": 0, "absent": 0, "absent_share": None, "absent_share_percent": None})
        self.assertEqual(list(result["kinds"]), ["call_elsewhere"])
        for basis in ("call", "call_in_code", "call_elsewhere", "retired", "after_function"):
            result = check(overlay(ROM_A, basis=(basis,)), IMAGE, key(KEY_B))
            self.assertEqual(result["kinds"], {basis: one})

    def test_threshold_is_compared_exactly(self):
        words = [0x2406_0000 + index for index in range(20)]
        image = bytes(ROM) + packed(words)
        text = section(ROM, BASE, 0x50, [(f"private_{index}", BASE + 4 * index, 4)
                                         for index in range(20)]).encode()
        entries = [entry(BASE + 4 * index, [words[index]]) for index in range(20)]
        # One of twenty is exactly 5%.
        for threshold, verdict in (("5", "pass"), ("5.000000", "pass"), ("4.999999", "fail"),
                                   ("100", "pass"), ("0", "fail")):
            result = check(text, image, key(*entries[1:]), threshold)
            self.assertEqual(absent(result), [20, 1, "1/20", "5.0000", verdict])
            self.assertEqual(result["threshold_percent"], threshold)
        for threshold, verdict in (("5", "fail"), ("9.999999", "fail"), ("10", "pass")):
            result = check(text, image, key(*entries[:7], *entries[8:19]), threshold)
            self.assertEqual(absent(result), [20, 2, "1/10", "10.0000", verdict])
        self.assertEqual(absent(check(text, image, key(*entries), "0")),
                         [20, 0, "0/1", "0.0000", "pass"])
        self.assertEqual(check(text, image, key(*entries[1:]))["verdict"], "pass")

    def test_lowest_absent_starts(self):
        text = overlay(ROM_A) + main_map()
        result = check(text, IMAGE, key(KEY_G), listed=2)
        self.assertEqual(result["lowest_absent"], ["0x80001000", "0x80001020"])
        result = check(text, IMAGE, key(KEY_G), listed=9)
        self.assertEqual(result["lowest_absent"], ["0x80001000", "0x80001020", "0x80002000"])
        self.assertEqual(check(text, IMAGE, key(KEY_F, KEY_G, KEY_H, KEY_A), listed=2)
                         ["lowest_absent"], [])


class Modules(unittest.TestCase):
    def test_a_module_is_found_where_the_image_holds_it(self):
        # p, q and r start at the module's base and 0x10 and 0x20 after.
        result = check(module_map(), M_IMAGE, M_KEY)
        self.assertEqual(absent(result), [3, 0, "0/1", "0.0000", "pass"])
        self.assertEqual(result["modules"], {
            "modules": 1, "unplaceable": 0, "placements": 1, "placed": 1, "starts": 3,
            "fit_unsupported": 0, "repeated": 0, "ambiguous": 0, "functions": 3, "found": 3,
            "recall": "1/1", "recall_percent": "100.0000"})
        # The key has no function with an address, and these starts are
        # present by no relocation of the map.
        self.assertEqual(result["key"], {"functions": 0, "found": 0, "recall": None,
                                         "recall_percent": None})
        self.assertEqual((result["by_address_only"], result["through_relocation"]), (0, 0))
        # The same module at another address and another image offset.
        result = check(module_map(0x800, 0x8040_0000), image_with((0x800, M_HELD)), M_KEY)
        self.assertEqual((absent(result)[:2], placed(result)),
                         ([3, 0], [1, 0, 1, 1, 3, 0, 0]))
        # One start is enough: the image holds the other functions there.
        result = check(module_map(names=(None, "private_q", None)), M_IMAGE, M_KEY)
        self.assertEqual((absent(result)[:2], placed(result)),
                         ([1, 0], [1, 0, 1, 1, 1, 0, 0]))
        self.assertEqual(module_recall(result), [3, 1, "1/3", "33.3333"])
        # A start between the functions fits none.
        text = section(ROM_M, MODULE, 0x30, (("private_p", MODULE + 4, 4),)).encode()
        result = check(text, M_IMAGE, M_KEY)
        self.assertEqual((absent(result)[:2], placed(result)),
                         ([1, 1], [1, 0, 0, 0, 0, 0, 0]))
        # A section without `rom` has no words.
        bare = section(None, MODULE, 0x30, (("private_p", MODULE, 0x10),)).encode()
        result = check(bare, M_IMAGE, M_KEY)
        self.assertEqual((absent(result)[:2], placed(result)),
                         ([1, 1], [1, 0, 0, 0, 0, 0, 0]))

    def test_a_fit_where_the_image_does_not_hold_the_module_is_absent(self):
        # The four words of q once more, right after the module. As q they
        # put the base at r, where the image does not hold p.
        image = image_with((ROM_M, M_HELD + Q_HELD))
        text = section(ROM_M, MODULE, 0x40, [
            (name, MODULE + 0x10 * index, 0x10)
            for index, name in enumerate((*PQR, "private_s"))]).encode()
        result = check(text, image, M_KEY, listed=9)
        self.assertEqual(absent(result), [4, 1, "1/4", "25.0000", "fail"])
        self.assertEqual(placed(result), [1, 0, 1, 1, 3, 1, 0])
        self.assertEqual(result["lowest_absent"], ["0x80100030"])
        self.assertEqual(module_recall(result), [3, 3, "1/1", "100.0000"])
        # The words of q alone in other bytes: one function of three.
        image = image_with((0x800, Q_HELD))
        stray = section(0x800, 0x8040_0000, 0x10, (("private_s", 0x8040_0000, 0x10),)).encode()
        result = check(stray, image, M_KEY)
        self.assertEqual((absent(result)[:2], placed(result)),
                         ([1, 1], [1, 0, 0, 0, 0, 1, 0]))
        self.assertEqual(module_recall(result), [3, 0, "0/1", "0.0000"])
        # At the lowest address they would put the base below zero, and
        # the image offset of p before the image.
        low = section(0, 0, 0x10, (("private_s", 0, 0x10),)).encode()
        self.assertEqual(placed(check(low, packed(Q_HELD), M_KEY)), [1, 0, 0, 0, 0, 1, 0])
        # p and q without r: two functions of three do not place the module.
        # The start of r fits nothing.
        image = image_with((ROM_M, P_HELD + Q_HELD + [0] * 4))
        result = check(module_map(), image, M_KEY)
        self.assertEqual((absent(result)[:2], placed(result)),
                         ([3, 3], [1, 0, 0, 0, 0, 2, 0]))
        # The image ends inside r: the same.
        result = check(module_map(), image_with((ROM_M, M_HELD[:9])), M_KEY)
        self.assertEqual((absent(result)[:2], placed(result)),
                         ([3, 3], [1, 0, 0, 0, 0, 2, 0]))
        # A second function right after the image's end is not there, not
        # even one whose word is zero.
        image = image_with((0x800, Q_HELD))
        result = check(stray, image, keyed([part(0, Q_HELD), part(0x10, [0])]))
        self.assertEqual((absent(result)[:2], placed(result)),
                         ([1, 1], [1, 0, 0, 0, 0, 1, 0]))
        # Another section with the same addresses and other bytes does not
        # borrow the place: q's words are there and the module is not. Its
        # three starts are absent, and one of them fits.
        image = image_with((ROM_M, M_HELD), (0x800, [0] * 4 + Q_HELD + [0] * 4))
        result = check(module_map() + module_map(0x800), image, M_KEY)
        self.assertEqual((absent(result)[:2], placed(result)),
                         ([6, 3], [1, 0, 1, 1, 3, 1, 0]))

    def test_a_module_of_one_function(self):
        image = image_with((0x800, Q_HELD))
        text = section(0x800, 0x8040_0000, 0x10, (("private_q", 0x8040_0000, 0x10),)).encode()
        # Four words without a field place it.
        result = check(text, image, keyed([part(0, Q_HELD)]))
        self.assertEqual((absent(result)[:2], placed(result)),
                         ([1, 0], [1, 0, 1, 1, 1, 0, 0]))
        # The image ends after them: a fifth word is not there, not even zero.
        result = check(text, image, keyed([part(0, Q_HELD + [0])]))
        self.assertEqual((absent(result)[:2], placed(result)),
                         ([1, 1], [1, 0, 0, 0, 0, 0, 0]))
        # Three do not, whatever the image holds.
        result = check(text, image, keyed([part(0, Q_HELD[:3])]))
        self.assertEqual((absent(result)[:2], placed(result)),
                         ([1, 1], [1, 1, 0, 0, 0, 1, 0]))
        # A word with a field is not one of the four.
        image = image_with((0x800, P_HELD + Q_HELD))
        text = section(0x800, 0x8040_0000, 0x10, (("private_p", 0x8040_0000, 0x10),)).encode()
        result = check(text, image, keyed([part(0, P_BUILT + Q_HELD[:2], P_FIELDS + ["", ""])]))
        self.assertEqual((absent(result)[:2], placed(result)),
                         ([1, 1], [1, 1, 0, 0, 0, 1, 0]))
        result = check(text, image, keyed([part(0, P_BUILT + Q_HELD[:3], P_FIELDS + [""] * 3)]))
        self.assertEqual((absent(result)[:2], placed(result)),
                         ([1, 0], [1, 0, 1, 1, 1, 0, 0]))
        # The four are different words, and none is zero.
        words = [*Q_HELD[:3], Q_HELD[0], 0, Q_HELD[3]]
        image = image_with((0x800, words))
        text = section(0x800, 0x8040_0000, 0x18, (("private_q", 0x8040_0000, 0x18),)).encode()
        for count, counts in ((4, [1, 1, 0, 0, 0, 1, 0]), (5, [1, 1, 0, 0, 0, 1, 0]),
                              (6, [1, 0, 1, 1, 1, 0, 0])):
            with self.subTest(count=count):
                self.assertEqual(placed(check(text, image, keyed([part(0, words[:count])]))),
                                 counts)
        # Two stubs that return, and padding: at every start of such bytes
        # the image holds them, and they are placed at none.
        stubs = [0x03E0_0008, 0] * 4
        text = section(0x800, 0x8040_0000, 0x20, [
            (f"private_{index}", 0x8040_0000 + 8 * index, 8) for index in range(4)]).encode()
        for module in ([part(0, stubs[:2]), part(8, stubs[:2])], [part(0, stubs[:8])],
                       [part(0, [0, 0, 0, 0])], [part(0, [0] * 8), part(0x20, [0] * 8)]):
            with self.subTest(module=module):
                for held in (stubs, [0] * 8):
                    result = check(text, image_with((0x800, held + [0] * 16)), keyed(module))
                    self.assertEqual((absent(result)[:2], placed(result)[:5]),
                                     ([4, 4], [1, 1, 0, 0, 0]))
        # The four may come from more than one function.
        self.assertEqual(placed(check(module_map(), M_IMAGE, keyed(
            [part(0, P_BUILT[:1]), part(0x10, Q_HELD[:2]), part(0x20, R_HELD[:1])]))),
            [1, 0, 1, 1, 3, 0, 0])
        self.assertEqual(placed(check(module_map(), M_IMAGE, keyed(
            [part(0, P_BUILT[:1]), part(0x10, Q_HELD[:1]), part(0x20, R_HELD[:1])]))),
            [1, 1, 0, 0, 0, 3, 0])

    def test_a_word_fits_only_outside_its_field(self):
        def fits(*functions):
            return placed(check(module_map(), M_IMAGE, keyed(list(functions)))) \
                == [1, 0, 1, 1, 3, 0, 0]
        self.assertTrue(fits(PART_P, PART_Q, PART_R))
        for index, word in (
                # The first word, which has no field.
                (0, 0x27BD_FFE0),
                # `j` where the image holds `jal`.
                (1, 0x0800_0000),
                # `lui` of another register.
                (2, 0x3C05_0000),
                # `addiu` from another register.
                (3, 0x24A4_0000)):
            with self.subTest(index=index):
                words = list(P_BUILT)
                words[index] = word
                result = check(module_map(), M_IMAGE,
                               keyed([part(0, words, P_FIELDS), PART_Q, PART_R]))
                # p fits nothing. q and r fit, and the module is not placed.
                self.assertEqual((absent(result)[:2], placed(result)),
                                 ([3, 3], [1, 0, 0, 0, 0, 2, 0]))
        # A field that the key does not state excuses nothing.
        for index in (1, 2, 3):
            fields = list(P_FIELDS)
            fields[index] = ""
            self.assertFalse(fits(part(0, P_BUILT, fields), PART_Q, PART_R))
        self.assertFalse(fits(PART_P, PART_Q, part(0x20, R_BUILT)))
        # A relocation of the map excuses nothing in a module either.
        text = section(ROM_M, MODULE, 0x30, [
            (name, MODULE + 0x10 * index, 0x10) for index, name in enumerate(PQR)],
            (("R_MIPS_LO16", MODULE + 0x24),)).encode()
        result = check(text, M_IMAGE, keyed([PART_P, PART_Q, part(0x20, R_BUILT)]))
        self.assertEqual(placed(result), [1, 0, 0, 0, 0, 2, 0])
        # All eight words count: q's four and the four of r after them.
        eight = Q_HELD + R_BUILT + R_HELD[2:]
        fields = [""] * 5 + ["R_MIPS_LO16", "", ""]
        self.assertTrue(fits(PART_P, part(0x10, eight, fields), PART_R))
        other = part(0x10, eight[:7] + [0x2408_00FF], fields)
        self.assertFalse(fits(PART_P, other, PART_R))
        # The start of q does not fit it at all: p and r alone fit.
        self.assertEqual(placed(check(module_map(), M_IMAGE, keyed([PART_P, other, PART_R]))),
                         [1, 0, 0, 0, 0, 2, 0])
        self.assertFalse(fits(PART_P, part(0x10, eight, [""] * 8), PART_R))
        # Functions of one, two and three words.
        for count in (1, 2, 3):
            self.assertTrue(fits(part(0, P_BUILT[:count], P_FIELDS[:count]), PART_Q, PART_R))
        self.assertFalse(fits(part(0, P_BUILT[:3], ["", "R_MIPS_26", ""]), PART_Q, PART_R))

    def test_a_field_counts_only_on_an_instruction_that_carries_it(self):
        def fits(words, fields):
            result = check(module_map(), M_IMAGE, keyed([PART_P, PART_Q, part(0x20, words, fields)]))
            return placed(result) == [1, 0, 1, 1, 3, 0, 0]
        self.assertTrue(fits(R_BUILT, R_FIELDS))
        # The load of r differs in its low half. `lw` has no high half of
        # an address and no call target.
        self.assertFalse(fits(R_BUILT, ["", "R_MIPS_HI16"]))
        self.assertFalse(fits(R_BUILT, ["", "R_MIPS_26"]))
        # Equal words fit under any field.
        self.assertTrue(fits(R_HELD[:2], ["", "R_MIPS_HI16"]))
        # p's `jal` is not a load, and its `lui` is not an `addiu`.
        for fields in (["", "R_MIPS_LO16", "R_MIPS_HI16", "R_MIPS_LO16"],
                       ["", "R_MIPS_HI16", "R_MIPS_HI16", "R_MIPS_LO16"],
                       ["", "R_MIPS_26", "R_MIPS_LO16", "R_MIPS_LO16"],
                       ["", "R_MIPS_26", "R_MIPS_HI16", "R_MIPS_HI16"]):
            with self.subTest(fields=fields):
                result = check(module_map(), M_IMAGE,
                               keyed([part(0, P_BUILT, fields), PART_Q, PART_R]))
                self.assertEqual(placed(result), [1, 0, 0, 0, 0, 2, 0])
        # A word that is no instruction with the field does not count as
        # one of the four without a field either: it is compared whole.
        image = image_with((0x800, R_HELD))
        text = section(0x800, 0x8040_0000, 0x10, (("private_r", 0x8040_0000, 0x10),)).encode()
        result = check(text, image, keyed([part(0, R_HELD, ["", "R_MIPS_HI16", "", ""])]))
        self.assertEqual(placed(result), [1, 0, 1, 1, 1, 0, 0])
        result = check(text, image, keyed([part(0, R_HELD, ["", "R_MIPS_LO16", "", ""])]))
        self.assertEqual(placed(result), [1, 1, 0, 0, 0, 1, 0])

    def test_a_module_loaded_twice_is_placed_twice(self):
        # The second copy has other values in its fields.
        second = [0x27BD_FFE8, 0x0C0C_0010, 0x3C04_8030, 0x2484_0456,
                  *Q_HELD, 0x2408_0001, 0x8C82_0080, 0x2408_0003, 0x2408_0004]
        image = image_with((ROM_M, M_HELD), (0x800, second))
        text = module_map() + module_map(0x800, 0x8030_0000)
        result = check(text, image, M_KEY)
        self.assertEqual(absent(result), [6, 0, "0/1", "0.0000", "pass"])
        self.assertEqual(placed(result), [1, 0, 2, 1, 6, 0, 0])
        self.assertEqual(module_recall(result), [3, 3, "1/1", "100.0000"])
        # Two copies in one section, one right after the other.
        image = image_with((ROM_M, M_HELD + second))
        text = section(ROM_M, MODULE, 0x60, [
            (f"private_{index}", MODULE + 0x10 * index, 0x10) for index in range(6)]).encode()
        result = check(text, image, M_KEY)
        self.assertEqual((absent(result)[:2], placed(result)),
                         ([6, 0], [1, 0, 2, 1, 6, 0, 0]))

    def test_a_start_in_a_module_is_counted_once_at_each_image_offset(self):
        def counts(result):
            return [result["counted"], result["modules"]["starts"],
                    result["modules"]["repeated"], result["modules"]["fit_unsupported"]]
        # A module that ran at two addresses, once in the image. The map
        # lists q at both: one function start, found once.
        again = section(ROM_M + 0x10, 0x8030_0010, 0x10,
                        (("private_q", 0x8030_0010, 0x10),)).encode()
        # q is found at the lower address, wherever the map lists it.
        for text, places in ((module_map() + again, 1), (again + module_map(), 1)):
            result = check(text, M_IMAGE, M_KEY, listed=9)
            self.assertEqual(absent(result), [4, 0, "0/1", "0.0000", "pass"])
            self.assertEqual(counts(result), [3, 3, 1, 0])
            self.assertEqual(result["lowest_absent"], [])
            self.assertEqual(placed(result)[:4], [1, 0, places, 1])
            self.assertEqual(module_recall(result), [3, 3, "1/1", "100.0000"])
        # The whole module at two addresses.
        result = check(module_map() + module_map(vram=0x8030_0000), M_IMAGE, M_KEY)
        self.assertEqual(absent(result), [6, 0, "0/1", "0.0000", "pass"])
        self.assertEqual(counts(result), [3, 3, 3, 0])
        # Every start at the offset gives its name to the function, the
        # repeat as well, at the lower address or the higher: right,
        # wrong, unknown and not reported.
        named = keyed([PART_P, part(0x10, Q_HELD[:2], name="secret_q", library=True), PART_R])
        builder = "func_80100010_00000410"
        for one, other, counts_of_names in (
                ("secret_q", "secret_q", [1, 0, 0, 0]),
                ("secret_q", builder, [1, 0, 0, 0]),
                (builder, builder, [0, 0, 1, 0]),
                # One start under another name is a wrong name, whatever
                # the other says.
                ("secret_other", builder, [0, 1, 0, 0]),
                ("secret_other", "secret_q", [0, 1, 0, 0]),
                ("secret_other", "secret_b", [0, 1, 0, 0])):
            for low, high in ((one, other), (other, one)):
                first = module_map(names=("private_p", low, "private_r"))
                second = module_map(vram=0x8030_0000, names=("private_p", high, "private_r"))
                for text in (first + second, second + first):
                    with self.subTest(low=low, high=high):
                        result = check(text, M_IMAGE, named)
                        found = result["library_names"]
                        self.assertEqual([found[name] for name in (
                            "right", "wrong", "unknown", "not_reported")], counts_of_names)
                        self.assertEqual(result["verdict"],
                                         "fail" if counts_of_names[1] else "pass")
                        self.assertEqual((absent(result)[:2], counts(result)),
                                         ([6, 0], [3, 3, 3, 0]))
        # A repeat finds no function: q is listed where the module is not
        # placed, and its name is compared with none.
        low = section(ROM_M + 0x10, 0, 0x10, (("secret_other", 0, 0x10),)).encode()
        result = check(low, M_IMAGE, named)
        self.assertEqual((module_recall(result)[:2], result["library_names"]["not_reported"]),
                         ([3, 0], 1))
        # 40 starts that the key lacks and the module: 40 of 43 are absent.
        other = [0x2409_0000 + index for index in range(40)]
        image = image_with((ROM_M, M_HELD), (0x800, other))
        lacking = section(0x800, 0x8050_0000, 0xA0, [
            (f"private_{index}", 0x8050_0000 + 4 * index, 4) for index in range(40)]).encode()
        result = check(lacking + module_map(), image, M_KEY)
        self.assertEqual(absent(result), [43, 40, "40/43", "93.0232", "fail"])
        self.assertEqual(counts(result), [43, 3, 0, 0])
        # 300 more sections over the bytes of the module list 900 more
        # starts and change no share: still 40 of 43.
        more = b"".join(module_map(vram=0x8100_0000 + 0x100 * index) for index in range(300))
        for text in (lacking + module_map() + more, more + lacking + module_map()):
            result = check(text, image, M_KEY)
            self.assertEqual(absent(result), [943, 40, "40/43", "93.0232", "fail"])
            self.assertEqual(counts(result), [43, 3, 900, 0])
            self.assertEqual(placed(result)[:4], [1, 0, 1, 1])
        # The verdict is of 40 in 43, and not of 40 in 943.
        self.assertEqual(check(lacking + module_map() + more, image, M_KEY, "93.02")["verdict"],
                         "fail")
        self.assertEqual(check(lacking + module_map() + more, image, M_KEY, "93.03")["verdict"],
                         "pass")
        # A start that a function with an address matches takes its image
        # offset wherever the map lists it. p has an address in this key.
        both = keyed([PART_P, PART_Q, PART_R], functions=(entry(MODULE, P_HELD[:1]),))
        for text in (module_map() + module_map(vram=0x8030_0000),
                     module_map(vram=0x8030_0000) + module_map()):
            result = check(text, M_IMAGE, both)
            self.assertEqual(absent(result), [6, 0, "0/1", "0.0000", "pass"])
            self.assertEqual(counts(result), [3, 2, 3, 0])
            self.assertEqual(recall(result), [1, 1, "1/1", "100.0000"])
        # A repeat fits a function. It need not fit where a module is
        # placed: q once more at address 0 would put the base below zero.
        low = section(ROM_M + 0x10, 0, 0x10, (("private_q", 0, 0x10),)).encode()
        # It is at the lowest address, and is still not the start that counts.
        for text in (module_map() + low, low + module_map()):
            result = check(text, M_IMAGE, M_KEY)
            self.assertEqual((absent(result)[:2], counts(result)), ([4, 0], [3, 3, 1, 0]))
        # Alone it is absent.
        result = check(low, M_IMAGE, M_KEY)
        self.assertEqual((absent(result)[:2], counts(result)), ([1, 1], [1, 0, 0, 1]))
        # A start that fits no module function is no repeat: f once more
        # at another address, where the key has f at its own.
        key_f = keyed([PART_P, PART_Q, PART_R], functions=(KEY_F,))
        alias = section(ROM, 0x8060_0000, 0x10, (("private_f", 0x8060_0000, 0x10),)).encode()
        result = check(main_map() + alias, M_IMAGE, key_f)
        self.assertEqual(absent(result), [4, 3, "3/4", "75.0000", "fail"])
        self.assertEqual(counts(result), [4, 0, 0, 0])

    def test_shares_by_basis_do_not_count_a_repeat(self):
        rows = (("private_p", MODULE, 0x10, "call"), ("private_x", MODULE + 0x14, 4, "call"),
                ("private_r", MODULE + 0x20, 0x10, "call_elsewhere"))
        other = 0x8030_0000
        more = (("private_p", other, 0x10, "call_elsewhere"),
                ("private_q", other + 0x10, 0x10, "call_elsewhere"),
                ("private_r", other + 0x20, 0x10, "retired"))
        text = (section(ROM_M, MODULE, 0x30, rows) + section(ROM_M, other, 0x30, more)).encode()
        # At the lower address p and r are present and x is absent. At the
        # higher one p and r are repeats, and q is present: no other
        # start is at its image offset. So p counts as `call` and r as
        # `call_elsewhere`, and no start counts as `retired`.
        result = check(text, M_IMAGE, M_KEY, listed=9)
        # In any order of the sections and of their functions.
        for first, second in ((rows, more), (rows[::-1], more[::-1]),
                              ((rows[1], rows[2], rows[0]), (more[2], more[0], more[1]))):
            lower = section(ROM_M, MODULE, 0x30, first)
            higher = section(ROM_M, other, 0x30, second)
            for permuted in (lower + higher, higher + lower):
                self.assertEqual(check(permuted.encode(), M_IMAGE, M_KEY, listed=9), result)
        self.assertEqual(result["lowest_absent"], ["0x80100014"])
        self.assertEqual(absent(result), [6, 1, "1/4", "25.0000", "fail"])
        self.assertEqual((result["counted"], result["modules"]["repeated"]), (4, 2))
        self.assertEqual(result["kinds"], {
            "call": {"reported": 2, "counted": 2, "absent": 1, "absent_share": "1/2",
                     "absent_share_percent": "50.0000"},
            "call_elsewhere": {"reported": 3, "counted": 2, "absent": 0, "absent_share": "0/1",
                               "absent_share_percent": "0.0000"},
            "retired": {"reported": 1, "counted": 0, "absent": 0, "absent_share": None,
                        "absent_share_percent": None}})
        self.assertEqual(result["without_call_elsewhere"], {
            "reported": 3, "counted": 2, "absent": 1, "absent_share": "1/2",
            "absent_share_percent": "50.0000"})
        for name in ("reported", "counted", "absent"):
            self.assertEqual(sum(kind[name] for kind in result["kinds"].values()), result[name])

    def test_a_module_runs_at_addresses(self):
        image = image_with((0x800, M_HELD))
        # q at address 0 would put the base of the module below zero,
        # though the image holds p before it.
        text = section(0x810, 0, 0x20, (("private_q", 0, 0x10),
                                        ("private_r", 0x10, 0x10))).encode()
        result = check(text, image, M_KEY)
        self.assertEqual((absent(result)[:2], placed(result)),
                         ([2, 2], [1, 0, 0, 0, 0, 2, 0]))
        # The base at address 0.
        text = section(0x800, 0, 0x20, (("private_p", 0, 0x10),)).encode()
        self.assertEqual(placed(check(text, image, M_KEY)), [1, 0, 1, 1, 1, 0, 0])
        # The second and last word of r ends at the last address.
        top = 0x1_0000_0000 - 0x28
        text = section(0x800, top, 0x20, (("private_p", top, 0x10),)).encode()
        self.assertEqual(placed(check(text, image, M_KEY)), [1, 0, 1, 1, 1, 0, 0])
        # One word later it would pass it.
        text = section(0x800, top + 4, 0x20, (("private_p", top + 4, 0x10),)).encode()
        self.assertEqual(placed(check(text, image, M_KEY)), [1, 0, 0, 0, 0, 1, 0])
        # An image offset below zero is not an offset from the image's
        # end: q and r begin this image and p ends it. The key gives three
        # words of p.
        image = packed(Q_HELD + R_HELD + P_HELD)
        text = section(0, 0x8010_0010, 0x20, (("private_q", 0x8010_0010, 0x10),)).encode()
        result = check(text, image, keyed([part(0, P_BUILT[:3], P_FIELDS[:3]), PART_Q, PART_R]))
        self.assertEqual(placed(result), [1, 0, 0, 0, 0, 1, 0])

    def test_functions_with_an_address_and_modules_in_one_key(self):
        both = keyed([PART_P, PART_Q, PART_R], functions=(KEY_F, KEY_G, KEY_H))
        result = check(main_map() + module_map(), M_IMAGE, both)
        self.assertEqual(absent(result), [6, 0, "0/1", "0.0000", "pass"])
        self.assertEqual(recall(result), [3, 3, "1/1", "100.0000"])
        self.assertEqual(placed(result), [1, 0, 1, 1, 3, 0, 0])
        self.assertEqual(module_recall(result), [3, 3, "1/1", "100.0000"])
        # Each part of the key finds its own starts and no other.
        result = check(main_map() + module_map(), M_IMAGE, keyed(functions=(KEY_F, KEY_H)))
        self.assertEqual((absent(result)[:2], result["modules"]), ([6, 4], None))
        result = check(main_map() + module_map(), M_IMAGE, M_KEY)
        self.assertEqual(absent(result), [6, 3, "1/2", "50.0000", "fail"])
        # The words of g are in no module at g's own address either.
        result = check(main_map(), IMAGE, keyed([part(0x10, WORDS[4:8])],
                                                functions=(KEY_F, KEY_H)))
        self.assertEqual((absent(result)[:2], placed(result)),
                         ([3, 0], [1, 0, 1, 1, 1, 0, 0]))
        # Shares by basis count a start in a module as present.
        text = section(ROM_M, MODULE, 0x30, (
            ("private_p", MODULE, 0x10, "call"),
            ("private_x", MODULE + 0x14, 4, "call"),
            ("private_r", MODULE + 0x20, 0x10, "call_elsewhere"))).encode()
        result = check(text, M_IMAGE, M_KEY)
        self.assertEqual(result["kinds"], {
            "call": {"reported": 2, "counted": 2, "absent": 1, "absent_share": "1/2",
                     "absent_share_percent": "50.0000"},
            "call_elsewhere": {"reported": 1, "counted": 1, "absent": 0, "absent_share": "0/1",
                               "absent_share_percent": "0.0000"}})

    def test_a_start_found_by_address_is_not_counted_in_a_module(self):
        # p has an address in the key as well, with the words the image holds.
        both = keyed([PART_P, PART_Q, PART_R], functions=(entry(MODULE, P_HELD[:1]),))
        result = check(module_map(), M_IMAGE, both)
        self.assertEqual(absent(result), [3, 0, "0/1", "0.0000", "pass"])
        self.assertEqual(recall(result), [1, 1, "1/1", "100.0000"])
        self.assertEqual(placed(result), [1, 0, 1, 1, 2, 0, 0])
        self.assertEqual(module_recall(result), [3, 2, "2/3", "66.6666"])
        # A function at the address with other words: the start is a module's.
        both = keyed([PART_P, PART_Q, PART_R], functions=(entry(MODULE, [0x2402_00FF]),))
        result = check(module_map(), M_IMAGE, both)
        self.assertEqual(absent(result), [3, 0, "0/1", "0.0000", "pass"])
        self.assertEqual(recall(result), [1, 0, "0/1", "0.0000"])
        self.assertEqual(placed(result), [1, 0, 1, 1, 3, 0, 0])
        # By address alone, and where the module is not placed.
        both = keyed([PART_P, PART_Q, part(0x20, R_BUILT)], functions=(entry(MODULE),))
        result = check(module_map(), M_IMAGE, both)
        # q fits and r does not: both are absent.
        self.assertEqual((absent(result), result["by_address_only"]),
                         ([3, 2, "2/3", "66.6666", "unscored"], 1))
        self.assertEqual(placed(result), [1, 0, 0, 0, 0, 1, 0])

    def test_a_start_that_fits_two_placed_functions_is_ambiguous(self):
        # Two modules with the same functions. A third begins as they do.
        third = [part(0, P_BUILT[:1]), part(0x10, Q_HELD)]
        twice = keyed([PART_P, PART_Q, PART_R], [PART_P, PART_Q, PART_R], third)
        result = check(module_map(), M_IMAGE, twice)
        self.assertEqual(absent(result), [3, 0, "0/1", "0.0000", "pass"])
        # p and q fit three functions and r two.
        self.assertEqual(placed(result), [3, 0, 3, 3, 3, 0, 3])
        self.assertEqual(module_recall(result), [8, 8, "1/1", "100.0000"])
        # A function that is placed and one that is not: not ambiguous.
        other = [part(0, Q_HELD), part(0x10, [0x2409_0000])]
        result = check(module_map(), M_IMAGE, keyed([PART_P, PART_Q, PART_R], other))
        self.assertEqual(placed(result), [2, 0, 1, 1, 3, 0, 0])
        self.assertEqual(module_recall(result), [5, 3, "3/5", "60.0000"])
        # The order of the modules changes nothing.
        modules = [[PART_P, PART_Q, PART_R], other, third]
        self.assertEqual(check(module_map(), M_IMAGE, keyed(*modules)),
                         check(module_map(), M_IMAGE, keyed(*reversed(modules))))

    def test_a_key_without_modules_reads_as_before(self):
        text = main_map(relocs=(("R_MIPS_26", F + 4),)) + overlay(ROM_A) + overlay(ROM_B)
        entries = (entry(F, [WORDS[0], LINKED]), entry(G), KEY_H, entry(OVERLAY, name="secret_o",
                                                                       library=True), KEY_A)
        first = check(text, IMAGE, key(*entries), listed=3)
        # The overlays have another name than the key's, but address-only
        # evidence leaves this result unscored; retain the wrong-name count.
        self.assertEqual(absent(first), [5, 0, "0/1", "0.0000", "unscored"])
        self.assertEqual((first["by_address_only"], first["through_relocation"],
                          recall(first), first["modules"]),
                         (2, 1, [5, 5, "1/1", "100.0000"], None))
        self.assertEqual(first["library_names"], {
            "library": 1, "named": 1, "right": 0, "wrong": 1, "unknown": 0, "not_reported": 0})
        for value in ({**key(*entries), "version": 2},
                      {**key(*entries), "version": 2, "modules": []}):
            self.assertEqual(check(text, IMAGE, value, listed=3), first)

    def test_names_of_library_functions_in_modules(self):
        def names(q_name, *more, verdict="pass"):
            functions = [PART_P, part(0x10, Q_HELD[:2], name="secret_q", library=True), PART_R]
            text = module_map(names=("private_p", q_name, "private_r"))
            result = check(text, M_IMAGE, keyed(functions, *more))
            self.assertEqual(result["verdict"], verdict)
            for name in ("secret", "private", "func_"):
                self.assertNotIn(name, json.dumps(result))
            found = result["library_names"]
            return [found[name] for name in ("library", "named", "right", "wrong", "unknown",
                                             "not_reported")]
        self.assertEqual(names("secret_q"), [1, 1, 1, 0, 0, 0])
        self.assertEqual(names("func_80100010_00000410"), [1, 1, 0, 0, 1, 0])
        # A wrong name fails though no start is absent.
        self.assertEqual(names("secret_other", verdict="fail"), [1, 1, 0, 1, 0, 0])
        self.assertEqual(names(None), [1, 1, 0, 0, 0, 1])
        # A library function of a module that is not placed is not reported.
        other = [part(0, Q_HELD[:1], name="secret_o", library=True), part(4, [0x2409_0000])]
        self.assertEqual(names("secret_q", other), [2, 2, 1, 0, 0, 1])
        # Two modules with the same functions under two names. The name of
        # one of them is not a wrong name of the other, which stays unknown.
        def twins(q_name, verdict):
            modules = [[PART_P, part(0x10, Q_HELD[:2], name=name, library=True), PART_R]
                       for name in ("secret_q", "secret_b")]
            result = check(module_map(names=("private_p", q_name, "private_r")), M_IMAGE,
                           keyed(*modules))
            self.assertEqual((result["verdict"], result["modules"]["ambiguous"]), (verdict, 3))
            found = result["library_names"]
            return [found[name] for name in ("library", "named", "right", "wrong", "unknown",
                                             "not_reported")]
        self.assertEqual(twins("secret_q", "pass"), [2, 2, 1, 0, 1, 0])
        self.assertEqual(twins("secret_b", "pass"), [2, 2, 1, 0, 1, 0])
        self.assertEqual(twins("func_80100010_00000410", "pass"), [2, 2, 0, 0, 2, 0])
        # The name of neither is a wrong name of both.
        self.assertEqual(twins("secret_other", "fail"), [2, 2, 0, 2, 0, 0])
        # Only named functions marked `library` are compared.
        functions = [part(0, P_BUILT, P_FIELDS, name="secret_p"),
                     part(0x10, Q_HELD[:2], name="secret_q", library=False),
                     part(0x20, R_BUILT, R_FIELDS, library=True)]
        result = check(module_map(), M_IMAGE, keyed(functions))
        self.assertEqual(result["library_names"], {
            "library": 1, "named": 0, "right": 0, "wrong": 0, "unknown": 0, "not_reported": 0})

    def test_many_functions_that_begin_alike(self):
        # 300 modules of 4 functions that share their first three words,
        # all in the image, and a start at each function.
        count, held, modules, rows = 300, [], [], []
        for m in range(count):
            functions = []
            for f in range(4):
                words = [0x27BD_FFE8, 0xAFBF_0014, 0x0C00_0000, 0x2402_0000 + 4 * m + f]
                functions.append(part(0x10 * f, words, ["", "", "R_MIPS_26", ""]))
                held += words[:2] + [0x0C00_0000 + 4 * m + f, words[3]]
                rows.append((f"private_{m}_{f}", MODULE + 0x40 * m + 0x10 * f, 0x10))
            modules.append(functions)
        text = section(ROM_M, MODULE, 0x40 * count, rows).encode()
        result = check(text, image_with((ROM_M, held)), keyed(*modules))
        self.assertEqual(absent(result), [1200, 0, "0/1", "0.0000", "pass"])
        self.assertEqual(placed(result), [300, 0, 300, 300, 1200, 0, 0])
        self.assertEqual(module_recall(result), [1200, 1200, "1/1", "100.0000"])


class Names(unittest.TestCase):
    def names(self, text, *entries, verdict="pass"):
        result = check(text, IMAGE, key(*entries))
        self.assertEqual(result["verdict"], verdict)
        self.assertEqual(result["absent"], 0)
        for name in ("secret", "private", "func_"):
            self.assertNotIn(name, json.dumps(result))
        found = result["library_names"]
        return [found[name] for name in ("library", "named", "right", "wrong", "unknown",
                                         "not_reported")]

    def library(self, vram, words, name="secret_g"):
        return entry(vram, words, name=name, library=True)

    def test_right_wrong_and_unknown(self):
        g = self.library(G, WORDS[4:6])
        for name, counts, verdict in (
                ("secret_g", [1, 1, 1, 0, 0, 0], "pass"),
                # A wrong name fails though no start is absent.
                ("secret_other", [1, 1, 0, 1, 0, 0], "fail"),
                ("secret_G", [1, 1, 0, 1, 0, 0], "fail"),
                # The builder's name for a function says nothing.
                ("func_80001010_00000110", [1, 1, 0, 0, 1, 0], "pass"),
                # Other names that begin so are names.
                ("func_80001010", [1, 1, 0, 1, 0, 0], "fail"),
                ("func_80001010_00000110_b", [1, 1, 0, 1, 0, 0], "fail"),
                ("func_8000101g_00000110", [1, 1, 0, 1, 0, 0], "fail"),
                # The builder writes capital digits.
                ("func_8000101A_0000011F", [1, 1, 0, 0, 1, 0], "pass"),
                ("func_8000101a_00000110", [1, 1, 0, 1, 0, 0], "fail")):
            with self.subTest(name=name):
                text = main_map((("private_f", F, 0x10), (name, G, 0x10), ("private_h", H, 0x10)))
                self.assertEqual(self.names(text, KEY_F, g, KEY_H, verdict=verdict), counts)

    def test_only_named_library_functions_are_compared(self):
        # f: a name and no library mark. g: marked false. h: marked, no name.
        entries = (entry(F, WORDS[:1], name="secret_f"),
                   entry(G, WORDS[4:6], name="secret_g", library=False),
                   entry(H, WORDS[8:12], library=True))
        self.assertEqual(self.names(main_map(), *entries), [1, 0, 0, 0, 0, 0])

    def test_a_library_function_no_start_matches(self):
        text = main_map((("private_f", F, 0x10), ("secret_g", G, 0x10), ("private_h", H, 0x10)))
        # Its words are not at the start with its address and name.
        entries = (KEY_F, entry(G), self.library(G, [0x2402_00FF]), KEY_H,
                   self.library(0x8000_3000, [0x2405_0000], "secret_far"))
        self.assertEqual(self.names(text, *entries, verdict="unscored"), [2, 2, 0, 0, 0, 2])

    def test_every_start_that_matches_is_compared(self):
        anywhere = self.library(OVERLAY, (), "secret_o")
        for first, second, counts in (
                ("secret_o", "secret_o", [1, 1, 1, 0, 0, 0]),
                ("secret_o", "func_80002000_00000300", [1, 1, 1, 0, 0, 0]),
                ("func_80002000_00000200", "func_80002000_00000300", [1, 1, 0, 0, 1, 0]),
                ("secret_o", "secret_b", [1, 1, 0, 1, 0, 0]),
                ("func_80002000_00000200", "secret_b", [1, 1, 0, 1, 0, 0])):
            with self.subTest(first=first, second=second):
                text = overlay(ROM_A, first) + overlay(ROM_B, second)
                self.assertEqual(self.names(text, anywhere, verdict="unscored"), counts)
        # With words the function is one overlay's, and the other's name is its own.
        text = overlay(ROM_A, "secret_o") + overlay(ROM_B, "secret_b")
        self.assertEqual(self.names(text, self.library(OVERLAY, A_WORDS[:2], "secret_o"), KEY_B),
                         [1, 1, 1, 0, 0, 0])


class Built(unittest.TestCase):
    def test_a_map_from_the_builder_states_each_basis_and_names_nothing(self):
        # The builder's authored program: main at word 0, f at 10, g at 17
        # and h at 20, with one basis each. The key knows all but h.
        authored = runpy.run_path(str(SCRIPT.with_name("test_map_build.py")))
        program, at = authored["PROGRAM"], authored["at"]
        image = authored["image_of"]((authored["ROM"], program))
        taken = authored["record"](image, authored["ran"](program, authored["PROGRAM_RAN"]),
                                   [(at(10), program[10])])
        text, _ = authored["build"]([taken], image)
        entries = [entry(at(index), program[index:index + 2], name=name, library=True)
                   for index, name in ((0, "secret_main"), (10, "secret_f"), (17, "secret_g"))]
        result = check(text.encode(), image, key(*entries), "25")
        self.assertEqual(absent(result), [4, 1, "1/4", "25.0000", "pass"])
        present = {"reported": 1, "counted": 1, "absent": 0, "absent_share": "0/1",
                   "absent_share_percent": "0.0000"}
        self.assertEqual(result["kinds"], {
            "call": present, "call_in_code": present, "retired": present,
            "after_function": {"reported": 1, "counted": 1, "absent": 1, "absent_share": "1/1",
                               "absent_share_percent": "100.0000"}})
        self.assertEqual(result["without_call_elsewhere"], {
            "reported": 4, "counted": 4, "absent": 1, "absent_share": "1/4",
            "absent_share_percent": "25.0000"})
        self.assertEqual(recall(result), [3, 3, "1/1", "100.0000"])
        self.assertEqual(result["library_names"], {
            "library": 3, "named": 3, "right": 0, "wrong": 0, "unknown": 3, "not_reported": 0})


class Refused(unittest.TestCase):
    def refused(self, said, *arguments):
        with self.assertRaises(Refusal) as caught:
            check(*arguments)
        self.assertEqual(str(caught.exception), said)

    def test_keys(self):
        good = key(KEY_F, KEY_G)
        check(main_map(), IMAGE, good)
        envelope = "not a version 1 or 2 map key"
        for value in ([], None, "private", {**good, "format": "pinch64-map-key-check"},
                      {**good, "version": 3}, {**good, "version": 0}, {**good, "version": True},
                      {**good, "version": 1.0}, {"version": 1, "functions": []}):
            self.refused(envelope, main_map(), IMAGE, value)
        self.refused("the key has a member the format does not read", main_map(), IMAGE,
                     {**good, "private_note": 1})
        self.refused("the key has a member the format does not read", main_map(), IMAGE,
                     {"format": "pinch64-map-key", "version": 1})
        self.refused("the key has no list of functions", main_map(), IMAGE,
                     {**good, "functions": {}})
        self.refused("the key lists no function", main_map(), IMAGE, key())
        cases = (
            ("an entry of the key is malformed",
             [F], None, {"vram": F}, {"words": []}),
            ("an entry of the key has a member the format does not read",
             {**KEY_F, "libary": True}, {**KEY_F, "size": 16}),
            ("an address of the key is not an unsigned integer in range",
             entry(-4), entry(1 << 32), {"vram": "80001000", "words": []},
             {"vram": 4.0, "words": []}, {"vram": True, "words": []}),
            ("an address of the key is not word aligned", entry(F + 2), entry(F + 1)),
            ("an entry of the key has no list of at most 8 words",
             {"vram": F, "words": "24020000"}, {"vram": F, "words": None},
             entry(F, range(9))),
            ("a word of the key is not 8 lowercase hexadecimal digits",
             {"vram": F, "words": [0x2402_0000]}, {"vram": F, "words": ["2402000"]},
             {"vram": F, "words": ["240200000"]}, {"vram": F, "words": ["0C000000"]},
             {"vram": F, "words": ["0x240200"]}, {"vram": F, "words": ["2402000g"]},
             {"vram": F, "words": ["24020000\n"]}),
            ("the words of an entry of the key pass the last address",
             entry(0xFFFF_FFFC, [0, 0]), entry(0xFFFF_FFE4, range(8))),
            ("a name of the key is not a string with text",
             entry(F, name=""), entry(F, name=None), entry(F, name=7)),
            ("a library mark of the key is not true or false",
             entry(F, library=1), entry(F, library=None), entry(F, library="true")),
        )
        for said, *entries in cases:
            for bad in entries:
                with self.subTest(said=said, bad=bad):
                    self.refused(said, main_map(), IMAGE, key(bad))
        # The last address and the most words are in range.
        check(main_map(), IMAGE, key(entry(0xFFFF_FFFC, [0]), ))
        check(main_map(), IMAGE, key(entry(0xFFFF_FFE0, range(8))))
        order = "the key is not in ascending order without repeats"
        for entries in ((KEY_G, KEY_F), (KEY_F, KEY_F), (entry(F), entry(F)),
                        (KEY_F, entry(F)), (KEY_B, KEY_A),
                        # The same place under two names is one place.
                        (entry(F, WORDS[:1], name="secret_a"),
                         entry(F, WORDS[:1], name="secret_b")),
                        (entry(F, [2, 1]), entry(F, [2]))):
            with self.subTest(entries=entries):
                self.refused(order, main_map(), IMAGE, key(*entries))
        # Ascending: by address, then no words, then by words as numbers.
        check(main_map(), IMAGE, key(entry(F), entry(F, [2]), entry(F, [2, 1]),
                                     entry(F, [0x10]), entry(G)))

    def test_keys_with_modules(self):
        good = keyed([PART_P, PART_Q, PART_R], functions=(KEY_F,))
        check(main_map(), IMAGE, good)
        member = "the key has a member the format does not read"
        # Version 1 has no modules, and neither version another member.
        self.refused(member, main_map(), IMAGE, {**good, "version": 1})
        self.refused(member, main_map(), IMAGE, {**good, "private_note": 1})
        self.refused("the key has neither functions nor modules", main_map(), IMAGE,
                     {"format": "pinch64-map-key", "version": 2})
        for value in ({}, None, "private"):
            self.refused("the key has no list of modules", main_map(), IMAGE,
                         {**good, "modules": value})
            self.refused("the key has no list of functions", main_map(), IMAGE,
                         {**good, "functions": value})
        for value in (keyed(), keyed(functions=()), {**keyed(), "functions": []}):
            self.refused("the key lists no function", main_map(), IMAGE, value)
        for value in ([], None, {}, {"functions": {}}, {"functions": None}):
            self.refused("a module of the key has no list of functions", main_map(), IMAGE,
                         {**good, "modules": [value]})
        self.refused("a module of the key has a member the format does not read",
                     main_map(), IMAGE, {**good, "modules": [{"functions": [PART_P],
                                                              "name": "private_m"}]})
        self.refused("a module of the key lists no function", main_map(), IMAGE, keyed([]))
        self.refused("a module of the key lists no function", main_map(), IMAGE,
                     keyed([PART_P], [], functions=(KEY_F,)))
        without = {name: value for name, value in PART_P.items() if name != "fields"}
        cases = (
            ("an entry of a module is malformed",
             [0], None, without, {"words": [], "fields": []}, {"offset": 0, "fields": []},
             {**without, "vram": F}),
            ("an entry of a module has a member the format does not read",
             {**PART_P, "vram": F}, {**PART_P, "libary": True}, {**PART_P, "size": 16}),
            ("an offset of a module is not an unsigned integer in range",
             part(-4, [0]), part(1 << 32, [0]), part("0", [0]), part(4.0, [0]),
             part(True, [0])),
            ("an offset of a module is not word aligned", part(2, [0]), part(5, [0])),
            ("an entry of a module has no list of 1 to 8 words",
             part(0, []), part(0, range(9)), {"offset": 0, "words": "24020000", "fields": [""]},
             {"offset": 0, "words": None, "fields": []}),
            ("a word of the key is not 8 lowercase hexadecimal digits",
             {"offset": 0, "words": [0x2402_0000], "fields": [""]},
             {"offset": 0, "words": ["0C000000"], "fields": [""]},
             {"offset": 0, "words": ["2402000"], "fields": [""]}),
            ("an entry of a module has no field for each word",
             part(0, [0, 0], [""]), part(0, [0], ["", ""]), part(0, [0], []),
             {**part(0, [0]), "fields": ""}, {**part(0, [0]), "fields": None},
             {**part(0, [0]), "fields": {"0": ""}}),
            ("a field of a module is not a relocation of a code word",
             part(0, [0], ["R_MIPS_32"]), part(0, [0], ["r_mips_26"]),
             part(0, [0], ["R_MIPS_16"]), part(0, [0], [None]), part(0, [0], [0]),
             part(0, [0], [["R_MIPS_26"]]), part(0, [0], [" "]),
             part(0, [0, 0], ["", "R_MIPS_26 "])),
            ("the words of an entry of a module pass the last address",
             part(0xFFFF_FFFC, [0, 0]), part(0xFFFF_FFE4, range(8))),
            ("a name of the key is not a string with text",
             part(0, [0], name=""), part(0, [0], name=None), part(0, [0], name=7)),
            ("a library mark of the key is not true or false",
             part(0, [0], library=1), part(0, [0], library=None)),
        )
        for said, *entries in cases:
            for bad in entries:
                with self.subTest(said=said, bad=bad):
                    self.refused(said, main_map(), IMAGE, keyed([bad], functions=(KEY_F,)))
                    # In a second module as well.
                    self.refused(said, main_map(), IMAGE, keyed([PART_P], [PART_Q, bad]))
        check(main_map(), IMAGE, keyed([part(0xFFFF_FFFC, [0])]))
        check(main_map(), IMAGE, keyed([part(0xFFFF_FFE0, range(8))]))
        order = "a module is not in ascending order of offset without repeats"
        for functions in ((PART_Q, PART_P), (PART_P, PART_P), (PART_P, PART_R, PART_Q),
                          # One offset holds one function, whatever its words.
                          (part(0, [1]), part(0, [2])), (part(0, [1]), part(0, [1, 2]))):
            with self.subTest(functions=functions):
                self.refused(order, main_map(), IMAGE, keyed(functions))
        # Each module has its own offsets, and modules have no order.
        check(main_map(), IMAGE, keyed([PART_Q, PART_R], [PART_P, PART_Q], [PART_P]))
        # A fixed function is still checked in a version 2 key.
        self.refused("the key is not in ascending order without repeats", main_map(), IMAGE,
                     keyed([PART_P], functions=(KEY_G, KEY_F)))

    def test_maps(self):
        good = key(KEY_F)
        cases = (
            (b"\xff", "the map is not valid TOML in UTF-8"),
            (b'section = "private_text"', "the map has no array of section tables"),
            (b"", "the map has no array of section tables"),
            (b"section = []", "the map lists no function"),
            (section(ROM, BASE, 0x30, ()).encode(), "the map lists no function"),
            (main_map((("private_f", F + 2, 4),)), "a function is not word aligned"),
            # One place twice: in a section, and in two sections with the same bytes.
            (main_map((("private_f", F, 0), ("private_g", F, 0x10))),
             "two functions of the map start at one place"),
            (main_map() + main_map(), "two functions of the map start at one place"),
            (section(None, BASE, 0x10, (("private_f", F, 4),)).encode() * 2,
             "two functions of the map start at one place"),
            (main_map((("private_f", F, 0x10, "private_basis"),)),
             "a function has a basis the builder does not write"),
            (main_map((("private_f", F, 0x10, ""),)),
             "a function has a basis the builder does not write"),
            (b'[[section]]\nname = "s"\nrom = 256\nvram = 4096\nsize = 16\n'
             b'functions = [{ name = "f", vram = 4096, size = 4, basis = 1 }]\n',
             "a function has a basis the builder does not write"),
        )
        for text, said in cases:
            with self.subTest(said=said):
                self.refused(said, text, IMAGE, good)
        # One address in two places is two starts.
        both = overlay(ROM_A) + overlay(ROM_B)
        self.assertEqual(check(both, IMAGE, good)["reported"], 2)
        # The same bytes at two addresses are two starts as well.
        twice = main_map() + section(ROM, OVERLAY, 0x30, (("private_f", OVERLAY, 4),)).encode()
        self.assertEqual(check(twice, IMAGE, good)["reported"], 4)

    def test_images_and_thresholds(self):
        good = key(KEY_F)
        for first in ("37804012", "40123780"):
            self.refused("the image is not in z64 byte order",
                         main_map(), bytes.fromhex(first) + IMAGE[4:], good)
        for threshold in ("", "5%", "-1", "1e1", " 5", "5.", ".5", "05", "5.0000001", 5, None):
            self.refused("the threshold is not a percentage", main_map(), IMAGE, good, threshold)
        self.refused("the threshold is above 100", main_map(), IMAGE, good, "100.000001")


class CommandLine(unittest.TestCase):
    LIBRARY = key(entry(F, WORDS[:1], name="secret-name", library=True), KEY_G)

    def run_tool(self, folder, *arguments, text=None, image=IMAGE, answer=None):
        paths = [Path(folder) / f"secret-{name}" for name in ("map", "image", "key")]
        paths[0].write_bytes(main_map() if text is None else text)
        paths[1].write_bytes(image)
        paths[2].write_text(json.dumps(self.LIBRARY if answer is None else answer))
        return subprocess.run([sys.executable, "-I", "-B", str(SCRIPT), *arguments, *paths],
                              capture_output=True, text=True, check=False)

    def private(self, folder, done):
        for value in (folder, "secret-", "private_", "Traceback"):
            self.assertNotIn(value, done.stdout + done.stderr)

    def test_pass_fail_and_counts_only_output(self):
        with tempfile.TemporaryDirectory() as folder:
            # h is absent: one of three.
            done = self.run_tool(folder)
            self.assertEqual((done.returncode, done.stderr), (1, ""))
            printed = json.loads(done.stdout)
            self.assertEqual(printed, check(main_map(), IMAGE, self.LIBRARY))
            self.assertEqual((absent(printed), printed["library_names"]["wrong"]),
                             ([3, 1, "1/3", "33.3333", "fail"], 1))
            self.private(folder, done)
            # No guest address either, until `--list` asks.
            for address in ("8000", "2147"):
                self.assertNotIn(address, done.stdout)
            # The share passes at this threshold and the wrong name still fails.
            done = self.run_tool(folder, "--threshold", "33.34")
            self.assertEqual((done.returncode, json.loads(done.stdout)["verdict"]), (1, "fail"))
            text = main_map((("secret-name", F, 0x10), *THREE[1:]))
            done = self.run_tool(folder, "--threshold", "33.34", text=text)
            self.assertEqual((done.returncode, done.stderr), (0, ""))
            self.assertEqual(json.loads(done.stdout)["verdict"], "pass")
            self.private(folder, done)
            done = self.run_tool(folder, text=text)
            self.assertEqual((done.returncode, json.loads(done.stdout)["verdict"]), (1, "fail"))
            done = self.run_tool(folder, "--list", "5", text=text)
            self.assertEqual(done.returncode, 1)
            self.assertEqual(json.loads(done.stdout)["lowest_absent"], ["0x80001020"])
            self.private(folder, done)

    def test_address_only_cli_preserves_counts_with_distinct_exit_status(self):
        with tempfile.TemporaryDirectory() as folder:
            text, image, first_word = diluted_map()
            for version in (1, 2):
                answer = key(entry(OVERLAY, name="secret-name", library=True)) | {"version": version}
                # Wrong library name, even when the diluted share would
                # otherwise pass, is diagnostic only in an unscored result.
                done = self.run_tool(folder, text=text, image=image, answer=answer)
                self.assertEqual((done.returncode, done.stderr), (3, ""))
                result = json.loads(done.stdout)
                self.assertEqual(result, check(text, image, answer))
                self.assertEqual(absent(result), [300, 1, "1/300", "0.3333", "unscored"])
                self.assertEqual((result["by_address_only"], result["library_names"]["wrong"]), (299, 1))
                self.private(folder, done)
                for address in ("8000", "2147"):
                    self.assertNotIn(address, done.stdout)
                listed = self.run_tool(folder, "--threshold", "0", "--list", "1", text=text,
                                       image=image, answer=answer)
                self.assertEqual((listed.returncode, listed.stderr), (3, ""))
                self.assertEqual(json.loads(listed.stdout)["lowest_absent"], ["0x80001000"])
                self.private(folder, listed)
                worded = key(entry(OVERLAY, [first_word])) | {"version": version}
                rejected = self.run_tool(folder, text=text, image=image, answer=worded)
                self.assertEqual((rejected.returncode, json.loads(rejected.stdout)["verdict"]), (1, "fail"))
                # Same address matched by both wordless and worded key
                # functions: no reliance, and real pass/fail status.
                mixed = key(entry(OVERLAY), KEY_A, entry(0x8000_3000)) | {"version": version}
                scored = self.run_tool(folder, text=overlay(ROM_A), answer=mixed)
                self.assertEqual((scored.returncode, scored.stderr), (0, ""))
                self.assertEqual((json.loads(scored.stdout)["verdict"], json.loads(scored.stdout)["by_address_only"]),
                                 ("pass", 0))
                self.private(folder, scored)

    def test_a_key_with_modules(self):
        with tempfile.TemporaryDirectory() as folder:
            functions = [PART_P, part(0x10, Q_HELD[:2], name="secret-name", library=True), PART_R]
            answer = keyed(functions, functions=(KEY_F, KEY_G, KEY_H))
            text = main_map() + module_map(names=("private_p", "secret-name", "private_r"))
            done = self.run_tool(folder, text=text, image=M_IMAGE, answer=answer)
            self.assertEqual((done.returncode, done.stderr), (0, ""))
            printed = json.loads(done.stdout)
            self.assertEqual(printed, check(text, M_IMAGE, answer))
            self.assertEqual((absent(printed), placed(printed)),
                             ([6, 0, "0/1", "0.0000", "pass"], [1, 0, 1, 1, 3, 0, 0]))
            self.assertEqual(printed["library_names"]["right"], 1)
            self.private(folder, done)
            for address in ("8000", "8010", "2147", "2148"):
                self.assertNotIn(address, done.stdout)
            done = self.run_tool(folder, text=text, image=M_IMAGE, answer={
                **answer, "modules": [{"functions": [{**PART_P, "fields": ["private_"] * 4}]}]})
            self.assertEqual((done.returncode, done.stdout, done.stderr), (
                2, "", "a field of a module is not a relocation of a code word\n"))

    def test_refusals_exit_2_without_private_text(self):
        with tempfile.TemporaryDirectory() as folder:
            cases = (
                ((), {"answer": {"format": "private_other"}}, "not a version 1 or 2 map key\n"),
                ((), {"answer": key({"vram": F, "words": ["private_"]})},
                 "a word of the key is not 8 lowercase hexadecimal digits\n"),
                ((), {"text": b'section = "private_text"'},
                 "the map has no array of section tables\n"),
                ((), {"image": bytes.fromhex("40123780")},
                 "the image is not in z64 byte order\n"),
                (("--threshold", "private_5"), {}, "the threshold is not a percentage\n"),
                (("--list", "private_3"), {}, "expected a count of starts from 0 to 9999\n"),
                (("--list", "10000"), {}, "expected a count of starts from 0 to 9999\n"),
            )
            for arguments, files, said in cases:
                with self.subTest(said=said):
                    done = self.run_tool(folder, *arguments, **files)
                    self.assertEqual((done.returncode, done.stdout), (2, ""))
                    self.assertEqual(done.stderr, said)
                    self.private(folder, done)
            paths = [Path(folder) / f"secret-{name}" for name in ("map", "image", "key")]
            paths[0].write_bytes(main_map())
            paths[2].write_text(json.dumps(self.LIBRARY)[:-1] + ', "version": 1}')
            done = subprocess.run([sys.executable, "-I", "-B", str(SCRIPT), *paths],
                                  capture_output=True, text=True, check=False)
            self.assertEqual((done.returncode, done.stdout, done.stderr),
                             (2, "", "key: a member is given twice\n"))
            paths[2].write_text("private_text")
            done = subprocess.run([sys.executable, "-I", "-B", str(SCRIPT), *paths],
                                  capture_output=True, text=True, check=False)
            self.assertEqual((done.returncode, done.stdout, done.stderr),
                             (2, "", "key: not one valid JSON document in UTF-8\n"))
            # Each file missing or a directory, named by its role alone.
            paths[2].write_text(json.dumps(self.LIBRARY))
            roles = ("map", "image", "key")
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
