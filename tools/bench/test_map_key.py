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


def entry(vram, words=(), **more):
    return {"vram": vram, "words": [f"{word:08x}" for word in words], **more}


def key(*entries):
    return {"format": "pinch64-map-key", "version": 1, "functions": list(entries)}


KEY_F = entry(F, WORDS[:1])
KEY_G = entry(G, WORDS[4:6])
KEY_H = entry(H, WORDS[8:12])
KEY_A, KEY_B = entry(OVERLAY, A_WORDS[:2]), entry(OVERLAY, B_WORDS[:2])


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
                "format": "pinch64-map-key-check", "version": 1, "verdict": "pass",
                "threshold_percent": "5", "reported": 3, "absent": 0, "absent_share": "0/1",
                "absent_share_percent": "0.0000", "by_address_only": 0,
                "through_relocation": 0, "kinds": None, "without_call_elsewhere": None,
                "key": {"functions": 4, "found": 3, "recall": "3/4",
                        "recall_percent": "75.0000"},
                "library_names": {"library": 0, "named": 0, "right": 0, "wrong": 0,
                                  "unknown": 0, "not_reported": 0}})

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
        self.assertEqual((absent(result)[:2], result["by_address_only"]), ([1, 0], 1))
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
        self.assertEqual(absent(result), [3, 0, "0/1", "0.0000", "pass"])
        self.assertEqual(result["by_address_only"], 1)
        self.assertEqual(recall(result), [3, 3, "1/1", "100.0000"])
        # Words that match as well: not by address only.
        result = check(main_map(), IMAGE, key(KEY_F, entry(G), KEY_G, KEY_H))
        self.assertEqual((result["by_address_only"], recall(result)[:2]), (0, [4, 4]))
        # Words that do not match beside it: by address only, and not found.
        result = check(main_map(), IMAGE, key(KEY_F, entry(G), entry(G, [0x2402_00FF]), KEY_H))
        self.assertEqual((absent(result)[:2], result["by_address_only"]), ([3, 0], 1))
        self.assertEqual(recall(result), [4, 3, "3/4", "75.0000"])
        # It matches both overlays at its address, and no other address.
        both = overlay(ROM_A) + overlay(ROM_B) + main_map()
        result = check(both, IMAGE, key(entry(OVERLAY)))
        self.assertEqual(absent(result), [5, 3, "3/5", "60.0000", "fail"])
        self.assertEqual((result["by_address_only"], recall(result)[:2]), (2, [1, 1]))

    def test_shares_by_basis_and_without_call_elsewhere(self):
        text = main_map((("private_f", F, 0x10, "call"),
                         ("private_g", G, 0x10, "call_elsewhere"),
                         ("private_h", H, 0x10, "after_function")))
        text += overlay(ROM_A, basis=("call_elsewhere",)) + overlay(ROM_B)
        # Present: f, overlay A. Absent: g, h, overlay B.
        result = check(text, IMAGE, key(KEY_F, KEY_A))
        self.assertEqual(absent(result), [5, 3, "3/5", "60.0000", "fail"])
        one = {"reported": 1, "absent": 1, "absent_share": "1/1",
               "absent_share_percent": "100.0000"}
        self.assertEqual(result["kinds"], {
            "call": {"reported": 1, "absent": 0, "absent_share": "0/1",
                     "absent_share_percent": "0.0000"},
            "call_elsewhere": {"reported": 2, "absent": 1, "absent_share": "1/2",
                               "absent_share_percent": "50.0000"},
            "after_function": one, "unstated": one})
        self.assertEqual(result["without_call_elsewhere"], {
            "reported": 3, "absent": 2, "absent_share": "2/3",
            "absent_share_percent": "66.6666"})
        # The gate counts every start: without them this map would differ.
        result = check(text, IMAGE, key(KEY_F, KEY_H, KEY_B), "20")
        self.assertEqual(absent(result), [5, 2, "2/5", "40.0000", "fail"])
        self.assertEqual(result["without_call_elsewhere"], {
            "reported": 3, "absent": 0, "absent_share": "0/1",
            "absent_share_percent": "0.0000"})
        # Every start is of that kind: no share without them.
        result = check(overlay(ROM_A, basis=("call_elsewhere",)), IMAGE, key(KEY_A))
        self.assertEqual(result["without_call_elsewhere"], {
            "reported": 0, "absent": 0, "absent_share": None, "absent_share_percent": None})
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
        self.assertEqual(self.names(text, *entries), [2, 2, 0, 0, 0, 2])

    def test_every_start_that_matches_is_compared(self):
        anywhere = self.library(OVERLAY, (), "secret_o")
        for first, second, counts, verdict in (
                ("secret_o", "secret_o", [1, 1, 1, 0, 0, 0], "pass"),
                ("secret_o", "func_80002000_00000300", [1, 1, 1, 0, 0, 0], "pass"),
                ("func_80002000_00000200", "func_80002000_00000300", [1, 1, 0, 0, 1, 0], "pass"),
                ("secret_o", "secret_b", [1, 1, 0, 1, 0, 0], "fail"),
                ("func_80002000_00000200", "secret_b", [1, 1, 0, 1, 0, 0], "fail")):
            with self.subTest(first=first, second=second):
                text = overlay(ROM_A, first) + overlay(ROM_B, second)
                self.assertEqual(self.names(text, anywhere, verdict=verdict), counts)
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
        present = {"reported": 1, "absent": 0, "absent_share": "0/1",
                   "absent_share_percent": "0.0000"}
        self.assertEqual(result["kinds"], {
            "call": present, "call_in_code": present, "retired": present,
            "after_function": {"reported": 1, "absent": 1, "absent_share": "1/1",
                               "absent_share_percent": "100.0000"}})
        self.assertEqual(result["without_call_elsewhere"], {
            "reported": 4, "absent": 1, "absent_share": "1/4",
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
        envelope = "not a version 1 map key"
        for value in ([], None, "private", {**good, "format": "pinch64-map-key-check"},
                      {**good, "version": 2}, {**good, "version": True},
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

    def test_refusals_exit_2_without_private_text(self):
        with tempfile.TemporaryDirectory() as folder:
            cases = (
                ((), {"answer": {"format": "private_other"}}, "not a version 1 map key\n"),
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
