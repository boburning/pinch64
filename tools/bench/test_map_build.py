# SPDX-License-Identifier: GPL-3.0-or-later
"""Authored images and records for map_build.py, with maps derived by hand."""
import hashlib
import json
from pathlib import Path
import runpy
import subprocess
import sys
import tempfile
import tomllib
import unittest

SCRIPT = Path(__file__).with_name("map_build.py")
tool = runpy.run_path(str(SCRIPT))
Refusal, build, classify = tool["Refusal"], tool["build"], tool["classify"]
measure = runpy.run_path(str(SCRIPT.with_name("map_share.py")))["measure"]

# Code at image offset 0x1000 runs at BASE, as a boot segment does.
BASE, ROM = 0x8000_1000, 0x1000
NOP, JR_RA = 0, 0x03E0_0008
ZERO, AT, V0, A0, T0, SP, RA = 0, 1, 2, 4, 8, 29, 31


def immediate(opcode, rt, rs, value):
    return opcode << 26 | rs << 21 | rt << 16 | value & 0xFFFF


def addiu(rt, rs, value):
    return immediate(9, rt, rs, value)


def lui(rt, value):
    return immediate(15, rt, 0, value)


def lw(rt, value, rs):
    return immediate(0x23, rt, rs, value)


def sw(rt, value, rs):
    return immediate(0x2B, rt, rs, value)


def beq(rs, rt, words):
    """Branch `words` past the delay slot."""
    return immediate(4, rt, rs, words)


def bne(rs, rt, words):
    return immediate(5, rt, rs, words)


def jal(address):
    return 3 << 26 | address >> 2 & 0x03FF_FFFF


def jr(rs):
    return rs << 21 | 8


def at(index, base=BASE):
    return base + 4 * index


def image_of(*parts):
    """An image with each `(offset, words)` in place and zeros elsewhere."""
    size = max(offset + 4 * len(words) for offset, words in parts) + 0x200
    data = bytearray(size)
    data[:4] = bytes.fromhex("80371240")
    for offset, words in parts:
        data[offset:offset + 4 * len(words)] = b"".join(w.to_bytes(4, "big") for w in words)
    return bytes(data)


def record(image, instructions, targets=(), idle=0):
    """A retire record of `image`: `(pc, word)` pairs retire once each."""
    instructions = set(instructions)
    return {"format": "pinch64-retire-record", "version": 1,
            "cartridge_sha256": hashlib.sha256(image).hexdigest(),
            "from_request": 0, "requests": 1, "retired": len(instructions),
            "idle_skipped": idle,
            "instructions": [[pc, word, 1] for pc, word in sorted(instructions)],
            "call_targets": [list(pair) for pair in sorted(targets)]}


def ran(words, indexes, base=BASE):
    return [(at(index, base), words[index]) for index in indexes]


def functions(text):
    """Each section of a map: its image offset, start, and functions as
    `(first word, word after the last, provenance, basis)`."""
    found = []
    for section in tomllib.loads(text)["section"]:
        start = section["vram"]
        found.append((section["rom"], start, [
            ((function["vram"] - start) // 4, (function["vram"] - start + function["size"]) // 4,
             function["provenance"], function["basis"])
            for function in section["functions"]]))
    return found


# main enters f. f calls g on a path that does not run. Nothing names h.
PROGRAM = [
    addiu(SP, SP, -24),   #  0 main
    sw(RA, 20, SP),       #  1
    jal(at(10)),          #  2
    addiu(A0, ZERO, 1),   #  3
    beq(V0, ZERO, 2),     #  4 to 7
    NOP,                  #  5
    addiu(V0, V0, 5),     #  6
    lw(RA, 20, SP),       #  7
    JR_RA,                #  8
    addiu(SP, SP, 24),    #  9
    addiu(V0, A0, 3),     # 10 f
    bne(A0, ZERO, 3),     # 11 to 15
    NOP,                  # 12
    jal(at(17)),          # 13
    NOP,                  # 14
    JR_RA,                # 15
    NOP,                  # 16
    addiu(V0, ZERO, 7),   # 17 g
    JR_RA,                # 18
    NOP,                  # 19
    addiu(V0, ZERO, 9),   # 20 h
    JR_RA,                # 21
    addiu(V0, V0, 1),     # 22
]
PROGRAM_RAN = [*range(10), 10, 11, 12, 15, 16]


class Classify(unittest.TestCase):
    def test_control_flow_of_each_kind_of_word(self):
        names = ("PLAIN", "BRANCH", "ALWAYS", "CALL", "JUMP", "LINK_REGISTER", "RETURN",
                 "REGISTER", "ERET", "INVALID")
        pc = 0x8000_1000
        for word, kind, target in (
                (NOP, "PLAIN", None),
                (addiu(V0, V0, 1), "PLAIN", None),
                (JR_RA, "RETURN", None),
                (jr(T0), "REGISTER", None),
                (T0 << 21 | RA << 11 | 9, "LINK_REGISTER", None),    # jalr t0
                (jal(0x8000_2000), "CALL", 0x8000_2000),
                (2 << 26 | 0x800, "JUMP", 0x8000_2000),               # j
                (beq(V0, ZERO, 3), "BRANCH", pc + 16),
                (beq(ZERO, ZERO, -1), "ALWAYS", pc),                  # b to itself
                (immediate(1, 1, ZERO, 4), "ALWAYS", pc + 20),        # bgez zero
                (immediate(1, 1, V0, 4), "BRANCH", pc + 20),          # bgez v0
                (immediate(1, 0x11, ZERO, 1), "CALL", pc + 8),        # bal
                (immediate(1, 0x0C, V0, 0), "PLAIN", None),           # teqi
                (immediate(1, 0x04, V0, 0), "INVALID", None),
                (0x4200_0018, "ERET", None),
                (0x4080_6000, "PLAIN", None),                         # mtc0
                (0x4500_0002, "BRANCH", pc + 12),                     # bc1f
                (0x4600_0000, "PLAIN", None),                         # add.s
                (0x0000_0001, "INVALID", None),                       # a reserved function
                (0x7000_0000, "INVALID", None),                       # a reserved opcode
                (0xFFFF_FFFF, "PLAIN", None),                         # sd
                (0x4142_4344, "INVALID", None)):                      # "ABCD"
            found = classify(pc, word)
            self.assertEqual((names[found[0]], found[1]), (kind, target), f"{word:08x}")


class Build(unittest.TestCase):
    def built(self, image, *records, derived=False):
        text, summary = build(list(records), image, derived)
        return functions(text), summary, text

    def test_starts_come_from_calls_code_and_the_end_of_a_function(self):
        image = image_of((ROM, PROGRAM))
        taken = record(image, ran(PROGRAM, PROGRAM_RAN), [(at(10), PROGRAM[10])], idle=5)
        found, summary, text = self.built(image, taken)
        # main retired and no call entered it. A retired call went to f.
        # The `jal` at 13 did not run and names g. h begins where g ends.
        self.assertEqual(found, [(ROM, BASE, [
            (0, 10, "inferred", "retired"), (10, 17, "observed", "call"),
            (17, 20, "inferred", "call_in_code"), (20, 23, "inferred", "after_function")])])
        self.assertNotIn("relocs", text)
        self.assertEqual(summary["functions"], {
            "mapped": 4, "call": 1, "call_in_code": 1, "retired": 1,
            "after_function": 1, "bytes": 4 * 23, "smallest_bytes": 12, "median_bytes": 12})
        self.assertEqual(summary["pairs"], {"retired": 15, "anchored": 15, "relocated": 0})
        self.assertEqual(summary["absent_from_image"], {"pairs": 0, "retired": 0})
        self.assertEqual(summary["sections"], {"mapped": 1, "relocated": 0})
        self.assertEqual(summary["call_targets"], {"recorded": 1, "unplaced": 0})
        self.assertEqual((summary["retired"], summary["idle_skipped"], summary["records"]),
                         (15, 5, 1))
        self.assertEqual(summary["image"], "cartridge")
        self.assertEqual(summary["own_records"]["share"], "1/1")
        self.assertEqual((summary["own_records"]["inside_masked"],
                          summary["own_records"]["share_exact"]), (0, "1/1"))
        self.assertEqual((summary["own_records"]["inside_unplaced"], summary["settled"]),
                         (0, True))
        # The reader agrees, and a run that takes the other path of f and
        # enters g and h is inside the same map.
        self.assertEqual(measure(taken, text.encode(), image)["share"], "1/1")
        other = record(image, ran(PROGRAM, range(23)),
                       [(at(10), PROGRAM[10]), (at(17), PROGRAM[17]), (at(20), PROGRAM[20])])
        result = measure(other, text.encode(), image)
        self.assertEqual((result["share"], result["functions"]["excluded"]), ("1/1", 0))

    def test_records_add_up(self):
        image = image_of((ROM, PROGRAM))
        first = record(image, ran(PROGRAM, range(10)))
        second = record(image, ran(PROGRAM, [10, 11, 12, 15, 16]), [(at(10), PROGRAM[10])])
        found, summary, _ = self.built(image, first, second)
        self.assertEqual([entry[3] for entry in found[0][2]],
                         ["retired", "call", "call_in_code", "after_function"])
        self.assertEqual((summary["records"], summary["retired"]), (2, 15))
        # Without the second record nothing says where f begins but the
        # `jal` in main.
        found, _, _ = self.built(image, first)
        self.assertEqual(found[0][2][:2], [(0, 10, "inferred", "retired"),
                                           (10, 17, "inferred", "call_in_code")])

    def test_a_loader_s_relocations_are_listed_with_their_targets(self):
        linked = [
            addiu(SP, SP, -24),       # 0
            lui(T0, 0x8040),          # 1
            addiu(T0, T0, 0x1234),    # 2
            jal(0x8040_2000),         # 3
            sw(RA, 20, SP),           # 4
            lui(AT, 0x8041),          # 5
            lw(V0, -8, AT),           # 6: 0x8040fff8
            lw(RA, 20, SP),           # 7
            addiu(A0, V0, 2),         # 8
            addiu(V0, A0, 3),         # 9
            addiu(V0, V0, 4),         # 10
            addiu(V0, V0, 5),         # 11
            addiu(V0, V0, 6),         # 12
            addiu(V0, V0, 7),         # 13
            JR_RA,                    # 14
            addiu(SP, SP, 24),        # 15
        ]
        stored = list(linked)
        stored[1], stored[2], stored[3] = lui(T0, 0), addiu(T0, T0, 0), jal(0)
        stored[5], stored[6] = lui(AT, 0), lw(V0, 0, AT)
        image = image_of((ROM, stored))
        taken = record(image, ran(linked, range(16)), [(BASE, linked[0])])
        found, summary, text = self.built(image, taken)
        self.assertEqual(found, [(ROM, BASE, [(0, 16, "observed", "call")])])
        self.assertEqual(tomllib.loads(text)["section"][0]["relocs"], [
            {"type": "R_MIPS_HI16", "vram": at(1), "target_vram": 0x8040_1234},
            {"type": "R_MIPS_LO16", "vram": at(2), "target_vram": 0x8040_1234},
            {"type": "R_MIPS_26", "vram": at(3), "target_vram": 0x8040_2000},
            {"type": "R_MIPS_HI16", "vram": at(5), "target_vram": 0x8040_FFF8},
            {"type": "R_MIPS_LO16", "vram": at(6), "target_vram": 0x8040_FFF8}])
        self.assertEqual(summary["pairs"], {"retired": 16, "anchored": 16, "relocated": 5})
        self.assertEqual(summary["sections"], {"mapped": 1, "relocated": 1})
        result = measure(taken, text.encode(), image)
        self.assertEqual((result["share"], result["inside_masked"]), ("1/1", 5))
        # The builder's own share says the same as the reader: five of the
        # sixteen retirements rest on relocations that it listed itself.
        own = summary["own_records"]
        self.assertEqual((own["inside"], own["inside_masked"]), (16, 5))
        self.assertEqual((own["share"], own["share_exact"]), ("1/1", "11/16"))
        self.assertEqual(own["share_exact"], result["share_exact"])
        self.assertEqual(own["share_exact_percent"], "68.7500")
        # A word that differs outside such a field is not this image's.
        patched = list(linked)
        patched[8] = addiu(T0, V0, 2)
        taken = record(image, ran(patched, range(16)), [(BASE, linked[0])])
        found, summary, text = self.built(image, taken)
        self.assertEqual(found, [(ROM, BASE, [(0, 16, "observed", "call")])])
        self.assertEqual(summary["own_records"]["outside"]["other_bytes"], 1)
        self.assertEqual(summary["absent_from_image"], {"pairs": 1, "retired": 1})

    def overlays(self):
        """Two overlays that run at one address, apart in the image."""
        first = [addiu(V0, A0, 0x100 + n) for n in range(12)] + [JR_RA, NOP]
        second = [addiu(V0, A0, 0x200 + n) for n in range(8)] + [
            JR_RA, NOP, addiu(V0, A0, 0x300), addiu(V0, V0, 0x301), JR_RA, NOP]
        return first, second, image_of((0x2000, first), (0x3000, second))

    def test_two_overlays_at_one_address_are_two_sections(self):
        first, second, image = self.overlays()
        run = 0x8010_0000
        taken = record(image, ran(first, range(14), run) + ran(second, range(10), run),
                       [(run, first[0]), (run, second[0])])
        found, summary, text = self.built(image, taken)
        # The second overlay's function at word 10 did not run. It begins
        # where the one before it ends.
        self.assertEqual(found, [
            (0x2000, run, [(0, 14, "observed", "call")]),
            (0x3000, run, [(0, 10, "observed", "call"), (10, 14, "inferred", "after_function")])])
        self.assertEqual(summary["sections"], {"mapped": 2, "relocated": 0})
        self.assertEqual(measure(taken, text.encode(), image)["share"], "1/1")

    def test_a_call_into_another_overlay_s_address_splits_no_function(self):
        _, second, _ = self.overlays()
        first = [addiu(A0, V0, 0x100 + n) for n in range(12)] + [JR_RA, NOP]
        image = image_of((0x2000, first), (0x3000, second))
        run = 0x8010_0000
        # A retired call went to word 10 of the second overlay. The first
        # overlay ran other code at that address, with other registers:
        # its function is whole, and the reader excludes nothing.
        taken = record(image, ran(first, range(14), run) + ran(second, range(14), run),
                       [(run, first[0]), (run, second[0]), (at(10, run), second[10])])
        found, summary, text = self.built(image, taken)
        self.assertEqual(found, [
            (0x2000, run, [(0, 14, "observed", "call")]),
            (0x3000, run, [(0, 10, "observed", "call"), (10, 14, "observed", "call")])])
        result = measure(taken, text.encode(), image)
        self.assertEqual((result["share"], result["functions"]["excluded"]), ("1/1", 0))
        own = summary["own_records"]
        self.assertEqual((own["share"], own["outside"]["excluded"]), ("1/1", 0))
        self.assertNotIn("call_elsewhere", summary["functions"])
        # Where the two words differ only in a field that a relocation
        # could cover, the reader takes the call to have landed on the
        # first overlay's code too, and excludes its function. The
        # builder puts no start there to prevent it: the function is
        # lost to the share, and the summary says the same.
        first, second, image = self.overlays()
        taken = record(image, ran(first, range(14), run) + ran(second, range(14), run),
                       [(run, first[0]), (run, second[0]), (at(10, run), second[10])])
        found, summary, text = self.built(image, taken)
        self.assertEqual(found[0], (0x2000, run, [(0, 14, "observed", "call")]))
        result = measure(taken, text.encode(), image)
        own = summary["own_records"]
        self.assertEqual((result["share"], result["functions"]["excluded"]), ("7/13", 1))
        self.assertEqual((own["share"], own["outside"]), (result["share"], result["outside"]))

    def doubled(self, dead, called=20, reached=False):
        """`called` called functions, `dead` of them with a second return
        that nothing reaches, then two functions that did not run: the
        first with a second return. With `reached` each second return
        of a called function ran: it is a function that a jump enters."""
        code, starts = [], []
        for n in range(called):
            starts.append(len(code))
            code += [addiu(V0, A0, 0x400 + n), JR_RA, NOP] + [JR_RA, NOP] * (n < dead)
        after = len(code)
        code += [addiu(V0, A0, 0x500), JR_RA, NOP, JR_RA, NOP, addiu(V0, A0, 0x501), JR_RA, NOP]
        image = image_of((ROM, code))
        words = [start + n for start in starts for n in range(3)]
        if reached:
            words += [start + n for start in starts[:dead] for n in (3, 4)]
        taken = record(image, ran(code, words), [(at(start), code[start]) for start in starts])
        found, _, _ = self.built(image, taken)
        (_, _, mapped), = found
        self.assertEqual([(first, last) for first, last, _, basis in mapped if basis == "call"],
                         [(start, start + 3) for start in starts])
        self.assertEqual([first for first, _, _, basis in mapped if basis == "retired"],
                         [start + 3 for start in starts[:dead]] if reached else [])
        return after, [(first, last) for first, last, _, basis in mapped
                       if basis == "after_function"]

    def test_a_second_return_begins_no_function_where_the_compiler_leaves_them(self):
        # Two of the twenty called functions have a second return: this
        # compiler leaves them. None is a function, after code that ran
        # or after code that did not.
        after, swept = self.doubled(2)
        self.assertEqual(swept, [(after, after + 3), (after + 5, after + 8)])
        # None of the called functions has one: the bare return is a
        # function that only returns.
        after, swept = self.doubled(0)
        self.assertEqual(swept, [(after, after + 3), (after + 3, after + 5),
                                 (after + 5, after + 8)])
        # One in twenty is enough, and nineteen functions are too few to
        # say: each bare return is then a function.
        after, swept = self.doubled(1)
        self.assertEqual(swept, [(after, after + 3), (after + 5, after + 8)])
        after, swept = self.doubled(19, called=19)
        self.assertEqual(len(swept), 19 + 3)
        self.assertEqual(swept[-3:], [(after, after + 3), (after + 3, after + 5),
                                      (after + 5, after + 8)])
        # The rate is one in twenty: two of forty show the habit, two
        # of forty-one do not.
        after, swept = self.doubled(2, called=40)
        self.assertEqual(swept, [(after, after + 3), (after + 5, after + 8)])
        after, swept = self.doubled(2, called=41)
        self.assertEqual(len(swept), 2 + 3)
        self.assertEqual(swept[-3:], [(after, after + 3), (after + 3, after + 5),
                                      (after + 5, after + 8)])
        # A bare return that ran is a function, whatever entered it. It
        # shows no habit, though no call went to it.
        after, swept = self.doubled(2, reached=True)
        self.assertEqual(swept, [(after, after + 3), (after + 3, after + 5),
                                 (after + 5, after + 8)])

    def test_second_returns_that_show_late_undo_the_sweep_before_them(self):
        # Nineteen called functions with a second return, and a function
        # that did not run and calls a twentieth past a row of zeros. The
        # first sweep finds the caller, and takes each second return for
        # a function. The call then shows the twentieth, and with it the
        # compiler's habit: the sweep is done again.
        code, starts = [], []
        for n in range(19):
            starts.append(len(code))
            code += [addiu(V0, A0, 0x400 + n), JR_RA, NOP, JR_RA, NOP]
        caller = len(code)
        last = caller + 5 + 20
        code += [addiu(SP, SP, -24), jal(at(last)), NOP, JR_RA, addiu(SP, SP, 24)]
        code += [NOP] * 20 + [addiu(V0, A0, 0x500), JR_RA, NOP, JR_RA, NOP]
        image = image_of((ROM, code))
        taken = record(image, ran(code, [start + n for start in starts for n in range(3)]),
                       [(at(start), code[start]) for start in starts])
        (_, _, mapped), = self.built(image, taken)[0]
        self.assertEqual([(first, last_, basis) for first, last_, _, basis in mapped
                          if basis != "call"],
                         [(caller, caller + 5, "after_function"),
                          (last, last + 3, "call_in_code")])

    def test_a_block_that_jumps_into_a_function_begins_none(self):
        code = [
            addiu(SP, SP, -24),    #  0 f
            sw(RA, 20, SP),        #  1
            addiu(V0, ZERO, 1),    #  2
            addiu(V0, V0, 2),      #  3
            addiu(V0, V0, 3),      #  4
            addiu(V0, V0, 4),      #  5
            lw(RA, 20, SP),        #  6
            JR_RA,                 #  7
            addiu(SP, SP, 24),     #  8
            addiu(V0, V0, 7),      #  9 a block of f, after its return
            jal(at(3)) ^ 1 << 26,  # 10 j to word 3
            NOP,                   # 11
            addiu(V0, ZERO, 9),    # 12 g
            JR_RA,                 # 13
            NOP,                   # 14
            addiu(V0, V0, 8),      # 15 a block of f, after g
            jal(at(3)) ^ 1 << 26,  # 16 j to word 3
            NOP,                   # 17
            addiu(V0, ZERO, 5),    # 18 h
            JR_RA,                 # 19
            NOP,                   # 20
        ]
        image = image_of((ROM, code))
        taken = record(image, ran(code, range(9)), [(BASE, code[0])])
        found, _, _ = self.built(image, taken)
        # The block after f joins it. The block after g is of no function
        # that ends there: it is left out. Neither begins a function.
        self.assertEqual(found, [(ROM, BASE, [
            (0, 12, "observed", "call"), (12, 15, "inferred", "after_function"),
            (18, 21, "inferred", "after_function")])])
        # A branch does as a jump does. A jump to the first word of f is
        # a call of it, and a `jal` into f is a call too: each of those
        # blocks is a function.
        for word, joins in ((beq(ZERO, V0, 3 - 11), True), (jal(at(0)) ^ 1 << 26, False),
                            (jal(at(3)), False)):
            other = list(code)
            other[10] = word
            if word >> 26 != 2:
                other[11:12] = [NOP, JR_RA, NOP]
            image = image_of((ROM, other))
            mapped = self.built(image, record(image, ran(other, range(9)),
                                              [(BASE, other[0])]))[0][0][2]
            self.assertEqual(mapped[0][:2], (0, 14) if joins else (0, 9), hex(word))
            self.assertEqual((9 in [first for first, *_ in mapped]), not joins, hex(word))

    def test_a_block_before_the_first_function_breaks_the_row_and_no_more(self):
        def small(n):
            return [addiu(V0, ZERO, 0x600 + n), JR_RA, NOP]
        called = [addiu(V0, A0, 0x700 + n) for n in range(8)] + [JR_RA, NOP]
        # A return, two functions, a block that jumps into the called
        # function, one more function, and the called function.
        lead = [JR_RA, NOP] + small(1) + small(2)
        block = [addiu(V0, V0, 7), 0, NOP]
        code = lead + block + small(3) + called
        first = len(code) - len(called)
        code[len(lead) + 1] = jal(at(first + 3)) ^ 1 << 26
        image = image_of((ROM, code))
        taken = record(image, ran(code, range(first, len(code))), [(at(first), code[first])])
        (_, start, mapped), = self.built(image, taken)[0]
        # Only the unbroken row up to the called function stands: the
        # section begins at the function after the block.
        self.assertEqual(start, at(first - 3))
        self.assertEqual([(a, b, basis) for a, b, _, basis in mapped],
                         [(0, 3, "after_function"), (3, 13, "call")])

    def switch(self, rows):
        """A function that jumps through a table of `rows` case addresses."""
        code = [
            immediate(11, AT, A0, 3),       #  0 sltiu at, a0, 3
            beq(AT, ZERO, 6),               #  1 to the default at 8
            A0 << 16 | T0 << 11 | 2 << 6,   #  2 sll t0, a0, 2
            lui(AT, 0x8000),                #  3
            AT << 21 | T0 << 16 | AT << 11 | 0x21,  # 4 addu at, at, t0
            lw(T0, 0x1100, AT),             #  5 the table at BASE + 0x100
            jr(T0),                         #  6
            NOP,                            #  7
            addiu(V0, ZERO, 0),             #  8 default
            JR_RA,                          #  9
            NOP,                            # 10
            addiu(V0, ZERO, 10),            # 11 case 0
            JR_RA,                          # 12
            NOP,                            # 13
            addiu(V0, ZERO, 11),            # 14 case 1
            JR_RA,                          # 15
            NOP,                            # 16
            addiu(V0, ZERO, 12),            # 17 case 2
            JR_RA,                          # 18
            NOP,                            # 19
        ]
        table = [at(11), at(14), at(17)][:rows] + [0xFFFF_FFFF]
        return code, image_of((ROM, code), (ROM + 0x100, table))

    def test_a_jump_table_keeps_its_cases_in_the_function(self):
        code, image = self.switch(3)
        taken = record(image, ran(code, [*range(8), 14, 15, 16]), [(BASE, code[0])])
        found, _, _ = self.built(image, taken)
        self.assertEqual(found, [(ROM, BASE, [(0, 20, "observed", "call")])])
        # Two addresses in a row are no table. The case that ran still
        # joins the function, because it jumps through a register. The
        # case after it looks like the next function.
        code, image = self.switch(2)
        taken = record(image, ran(code, [*range(8), 14, 15, 16]), [(BASE, code[0])])
        found, _, _ = self.built(image, taken)
        self.assertEqual(found, [(ROM, BASE, [(0, 17, "observed", "call"),
                                              (17, 20, "inferred", "after_function")])])

    def test_a_call_that_does_not_return_ends_its_function(self):
        code = [
            addiu(SP, SP, -24),    #  0 caller
            sw(RA, 20, SP),        #  1
            addiu(A0, ZERO, 1),    #  2
            addiu(A0, A0, 2),      #  3
            addiu(A0, A0, 3),      #  4
            addiu(A0, A0, 4),      #  5
            jal(at(14)),           #  6 a call that never returns
            addiu(A0, A0, 5),      #  7
            addiu(SP, SP, -32),    #  8 the next function opens its frame
            addiu(V0, ZERO, 6),    #  9
            JR_RA,                 # 10
            addiu(SP, SP, 32),     # 11
            NOP,                   # 12
            NOP,                   # 13
            beq(ZERO, ZERO, -1),   # 14 the callee spins
            NOP,                   # 15
        ]
        image = image_of((ROM, code))
        taken = record(image, ran(code, [*range(8), 14, 15]),
                       [(BASE, code[0]), (at(14), code[14])])
        found, _, _ = self.built(image, taken)
        self.assertEqual(found, [(ROM, BASE, [
            (0, 8, "observed", "call"), (8, 12, "inferred", "after_function"),
            (14, 16, "observed", "call")])])

    def test_code_that_the_image_does_not_hold_is_counted_and_not_mapped(self):
        image = image_of((ROM, PROGRAM))
        # The same program with other constants, as decompressed code is.
        # Of its 23 words the image holds only the four `jr ra` and the
        # five zero words, and not where they ran.
        other = [word ^ 0x40 if word not in (NOP, JR_RA) else word for word in PROGRAM]
        loaded = 0x8020_0000
        taken = record(image, ran(PROGRAM, PROGRAM_RAN) + ran(other, range(23), loaded),
                       [(at(10), PROGRAM[10]), (loaded, other[0])])
        found, summary, text = self.built(image, taken)
        self.assertEqual(len(found), 1)
        self.assertEqual(found[0][:2], (ROM, BASE))
        self.assertEqual(summary["pairs"], {"retired": 38, "anchored": 15, "relocated": 0})
        self.assertEqual(summary["absent_from_image"], {"pairs": 14, "retired": 14})
        self.assertEqual(summary["call_targets"], {"recorded": 2, "unplaced": 1})
        self.assertEqual(summary["own_records"]["inside"], 15)
        self.assertEqual(summary["own_records"]["outside"]["uncovered"], 23)
        self.assertEqual(summary["own_records"]["share"], "15/38")
        # With nothing placed there is no map.
        with self.assertRaisesRegex(Refusal, "holds none of the retired code"):
            build([record(image, ran(other, range(23), loaded))], image)

    def test_a_few_common_words_place_nothing(self):
        # Many functions end in these two words, so the image holding them
        # somewhere says nothing about where a run of them came from.
        filler = [addiu(V0, A0, n) for n in range(12)]
        image = image_of((ROM, PROGRAM), (0x2000, [word for _ in range(12)
                                                   for word in (filler[0], JR_RA, NOP)]))
        loaded = 0x8020_0000
        taken = record(image, ran(PROGRAM, PROGRAM_RAN)
                       + [(loaded, addiu(V0, A0, 0x7777)), (loaded + 4, JR_RA), (loaded + 8, NOP)],
                       [(at(10), PROGRAM[10])])
        found, summary, _ = self.built(image, taken)
        self.assertEqual([section[:2] for section in found], [(ROM, BASE)])
        self.assertEqual(summary["pairs"]["anchored"], 15)

    def test_the_first_words_of_a_function_stay_with_it(self):
        # Every function opens with these two words, so they anchor
        # nothing. They are the only words that ran at their addresses and
        # lie in a row with the anchors, so they are placed with them and
        # the call target keeps its function.
        opening = [addiu(SP, SP, -24), sw(RA, 20, SP)]
        body = [addiu(V0, A0, 0x500 + n) for n in range(8)] + [JR_RA, addiu(SP, SP, 24)]
        image = image_of((ROM, opening + body), (0x2000, opening * 12))
        taken = record(image, ran(opening + body, range(12)), [(BASE, opening[0])])
        found, summary, _ = self.built(image, taken)
        self.assertEqual(found, [(ROM, BASE, [(0, 12, "observed", "call")])])
        self.assertEqual(summary["call_targets"], {"recorded": 1, "unplaced": 0})
        self.assertEqual(summary["pairs"]["anchored"], 12)

    def test_a_frame_offset_that_differs_is_no_relocation(self):
        # The image holds this function with a frame of 24 bytes. What ran
        # has one of 40: other code. Its loads and its `addiu` differ only
        # in their low halves, as a relocated address half would, but no
        # `lui` of their base register comes before them.
        def version(frame):
            return [addiu(SP, SP, -frame), sw(RA, frame - 4, SP)] + [
                addiu(V0, A0, 0x600 + n) for n in range(8)] + [
                lw(RA, frame - 4, SP), JR_RA, addiu(SP, SP, frame)]
        image = image_of((ROM, version(24)))
        taken = record(image, ran(version(40), range(13)), [(BASE, version(40)[0])])
        found, summary, text = self.built(image, taken)
        self.assertNotIn("relocs", text)
        self.assertEqual(summary["pairs"]["relocated"], 0)
        # The eight words between are the image's, and the function's
        # start is not: no call target is placed.
        self.assertEqual(summary["call_targets"], {"recorded": 1, "unplaced": 1})
        self.assertEqual(summary["own_records"]["inside"], 9)
        self.assertEqual(summary["own_records"]["outside"]["other_bytes"]
                         + summary["own_records"]["outside"]["uncovered"], 4)

    def test_code_far_apart_at_one_offset_is_one_section(self):
        # Sixty functions of eight words. Only the first and the last ran.
        def function(n):
            return [addiu(V0, A0, 0x1000 + 8 * n + k) for k in range(6)] + [JR_RA, NOP]
        words = [word for n in range(60) for word in function(n)]
        image = image_of((ROM, words))
        taken = record(image, ran(words, [*range(8), *range(472, 480)]),
                       [(BASE, words[0]), (at(472), words[472])])
        found, summary, text = self.built(image, taken)
        self.assertEqual(len(found), 1)
        self.assertEqual(found[0][2], [
            (8 * n, 8 * n + 8, *(("observed", "call") if n in (0, 59)
                                 else ("inferred", "after_function"))) for n in range(60)])
        names = [line.split('"')[1] for line in text.splitlines() if "func_" in line]
        self.assertEqual(len(names), len(set(names)))

    def test_a_short_placement_is_not_swept_or_stretched(self):
        # Four words that ran once at a vector, copied from the middle of
        # the program. The words after them in the image are other code.
        words = PROGRAM
        vector = 0x8000_0180
        taken = record(image_of((ROM, words)),
                       ran(words, PROGRAM_RAN) + ran(words, [17, 18, 19], vector - 4 * 17),
                       [(at(10), words[10])])
        found, summary, _ = self.built(image_of((ROM, words)), taken)
        self.assertEqual(found[0], (ROM + 4 * 17, vector, [(0, 3, "inferred", "retired")]))
        self.assertEqual(summary["weak_placements"], 1)
        self.assertEqual(len(found[1][2]), 4)
        self.assertEqual(summary["own_records"]["inside_unplaced"], 0)

    def test_a_row_of_addresses_that_are_not_code_is_no_jump_table(self):
        # f ends in `jr t0`. Three addresses in a row name a string after
        # it. They name no code, so f ends at its jump, the function after
        # it is found, and the build ends.
        code = [addiu(V0, ZERO, 1), jr(T0), NOP, addiu(V0, ZERO, 2), JR_RA, NOP] + [NOP] * 24 + [
            0x4142_4344, 0x4546_4748, 0x494A_4B4C]
        code = PROGRAM[:10] + code
        image = image_of((ROM, code), (ROM + 0x400, [at(40), at(41), at(42)]))
        taken = record(image, ran(code, range(13)), [(at(10), code[10])])
        found, summary, _ = self.built(image, taken)
        self.assertEqual(found[0][2], [
            (0, 10, "inferred", "retired"), (10, 13, "observed", "call"),
            (13, 16, "inferred", "after_function")])
        self.assertTrue(summary["settled"])

    def test_a_retired_word_is_code_whatever_its_encoding(self):
        # `mfc2` retires on this machine when the game enables COP2. It
        # follows a function that jumps through a register and joins it.
        code = PROGRAM[:10] + [addiu(V0, ZERO, 1), jr(T0), NOP, 0x4800_0000,
                               addiu(V0, V0, 2), JR_RA, NOP]
        image = image_of((ROM, code))
        taken = record(image, ran(code, range(17)), [(at(10), code[10])])
        found, summary, _ = self.built(image, taken)
        self.assertEqual(found[0][2], [(0, 10, "inferred", "retired"),
                                       (10, 17, "observed", "call")])
        self.assertEqual(summary["own_records"]["share"], "1/1")

    def test_zero_words_end_a_path_only_where_they_did_not_run(self):
        # Twenty `nop` words in a row that retired are a delay loop's
        # body, not padding. The same words in a function that did not
        # run end the sweep's path after sixteen.
        def function(n):
            return [addiu(V0, A0, 0x700 + 8 * n + k) for k in range(8)] + [NOP] * 20 + [
                JR_RA, NOP]
        words = function(0) + function(1)
        image = image_of((ROM, words))
        taken = record(image, ran(words, range(30)), [(BASE, words[0])])
        found, summary, _ = self.built(image, taken)
        self.assertEqual(found, [(ROM, BASE, [(0, 30, "observed", "call")])])
        self.assertEqual(summary["own_records"]["share"], "1/1")

    def test_a_derived_image_must_be_asked_for(self):
        image = image_of((ROM, PROGRAM))
        taken = record(image, ran(PROGRAM, PROGRAM_RAN), [(at(10), PROGRAM[10])])
        derived = image + bytes(4)
        with self.assertRaisesRegex(Refusal, "another cartridge than the image"):
            build([taken], derived)
        found, summary, _ = self.built(derived, taken, derived=True)
        self.assertEqual(len(found[0][2]), 4)
        self.assertEqual(summary["image"], "derived, unverified")
        self.assertEqual(summary["image_sha256"], hashlib.sha256(derived).hexdigest())

    def test_refusals(self):
        image = image_of((ROM, PROGRAM))
        good = record(image, ran(PROGRAM, PROGRAM_RAN), [(at(10), PROGRAM[10])])
        other = dict(good, cartridge_sha256="0" * 64)
        cases = (
            ([dict(good, version=3)], "not a version 1 or 2 retire record"),
            ([dict(good, retired=good["retired"] + 1)], "do not add up"),
            ([dict(good, instructions=[[BASE, PROGRAM[0], 0]], retired=0, call_targets=[])],
             "listed with no retirement"),
            # A call target must be among its own record's instructions.
            ([good, dict(good, instructions=good["instructions"][:3], retired=3,
                         call_targets=[[at(10), PROGRAM[10]]])], "not among the retired"),
            ([dict(good, cartridge_sha256="x")], "no cartridge SHA-256"),
            ([good, other], "different cartridges"),
            ([dict(good, call_targets=[[BASE + 0x400, 0]])], "not among the retired"),
            ([dict(good, instructions=[], retired=0, call_targets=[])], "count no retired instruction"),
            ([dict(good, idle_skipped=-1)], "idle count"),
        )
        for records, message in cases:
            with self.assertRaisesRegex(Refusal, message):
                build(records, image)
        with self.assertRaisesRegex(Refusal, "z64 byte order"):
            build([good], bytes.fromhex("37804012") + image[4:])
        # A version 2 record adds where the machine stood idle. The map
        # is the same.
        idle = dict(good, version=2, idle=[[at(4), good["idle_skipped"]]])
        self.assertEqual(build([idle], image)[0], build([good], image)[0])


class CheckSweep(unittest.TestCase):
    """Main calls `called` leaves, and `swept` functions after them are
    named by nothing."""

    LEAF = (addiu(V0, ZERO, 1), JR_RA, NOP)

    def program(self, called, swept, base=BASE):
        """The words, the length of main and where each swept function is."""
        # main: one call a leaf, then its return.
        main = [addiu(SP, SP, -24), sw(RA, 20, SP)]
        first = 2 + 2 * called + 4
        for n in range(called):
            main += [jal(at(first + 3 * n, base)), NOP]
        main += [lw(RA, 20, SP), JR_RA, addiu(SP, SP, 24), NOP]
        words = main + [*self.LEAF] * called
        places = []
        for function in swept:
            places.append(len(words))
            words = [*words, *function]
        return words, first, places

    def checked(self, called, swept):
        words, first, places = self.program(called, swept)
        image = image_of((ROM, words))
        # The calls of the first half of the leaves ran, those of the rest
        # are only in main's code.
        half = range(first, first + 3 * (called // 2))
        run = record(image, ran(words, [*range(first - 1), *half]),
                     [(at(leaf), words[leaf]) for leaf in half[::3]])
        whole, before = build([run], image)
        kept, after = build([run], image, check=True)
        (_, _, everything), = functions(whole)
        (_, _, listed), = functions(kept)
        self.assertEqual([first for first, _, _, basis in everything
                          if basis == "after_function"], places)
        self.assertEqual((before["functions"]["call"], before["functions"]["call_in_code"]),
                         (called // 2, called - called // 2))
        # What the check drops is swept, and nothing else changes.
        self.assertEqual(listed, [function for function in everything if function in listed])
        self.assertEqual([function for function in everything if function not in listed],
                         [function for function in everything
                          if function[3] == "after_function" and function not in listed])
        self.assertEqual((before["sweep_checked"], after["sweep_checked"]), (False, True))
        self.assertEqual(after["functions"]["mapped"], len(listed))
        self.assertEqual(after["own_records"]["share"], "1/1")
        found = [places.index(first) for first, _, _, basis in listed if basis == "after_function"]
        self.assertEqual(after["functions"]["after_function"], len(found))
        return found

    def test_a_swept_function_needs_a_stack_frame_near_its_start(self):
        fill = addiu(V0, V0, 1)
        frame, back = addiu(SP, SP, -16), addiu(SP, SP, 16)
        self.assertEqual(self.checked(20, [
            [frame, NOP, JR_RA, back],                # 0: the first word
            self.LEAF,                                # 1: none
            [fill] * 7 + [frame, JR_RA, back],        # 2: the eighth word
            [fill] * 8 + [frame, JR_RA, back],        # 3: the ninth
            [back, JR_RA, NOP],                       # 4: raises it
            [fill, JR_RA, frame],                     # 5: after the return
            [addiu(V0, SP, -16), JR_RA, NOP],         # 6: another register
        ]), [0, 2])

    def test_a_section_needs_twenty_called_functions(self):
        framed = [addiu(SP, SP, -16), JR_RA, addiu(SP, SP, 16)]
        self.assertEqual(self.checked(20, [framed]), [0])
        self.assertEqual(self.checked(19, [framed]), [])

    def test_a_quarter_of_a_section_s_functions_must_be_called(self):
        framed = [addiu(SP, SP, -16), JR_RA, addiu(SP, SP, 16)]
        # main, 20 called and 59 swept functions are 80.
        self.assertEqual(self.checked(20, [framed] * 59), list(range(59)))
        self.assertEqual(self.checked(20, [framed] * 60), [])

    def test_each_section_stands_on_its_own_calls(self):
        framed = [addiu(SP, SP, -16), JR_RA, addiu(SP, SP, 16)]
        far = 0x8010_0000
        words, first, places = self.program(20, [framed])
        fewer, second, others = self.program(19, [framed], far)
        image = image_of((ROM, words), (0x3000, fewer))
        run = record(image, ran(words, range(first - 1)) + ran(fewer, range(second - 1), far))
        swept = [[start for start, _, _, basis in listed if basis == "after_function"]
                 for _, _, listed in functions(build([run], image)[0])]
        self.assertEqual(swept, [places, others])
        kept = [[start for start, _, _, basis in listed if basis == "after_function"]
                for _, _, listed in functions(build([run], image, check=True)[0])]
        self.assertEqual(kept, [places, []])


class CommandLine(unittest.TestCase):
    def run_tool(self, *arguments):
        return subprocess.run([sys.executable, "-I", "-B", str(SCRIPT), *map(str, arguments)],
                              capture_output=True, text=True, check=False)

    def test_writes_a_new_map_and_prints_counts_only(self):
        image = image_of((ROM, PROGRAM))
        with tempfile.TemporaryDirectory() as folder:
            folder = Path(folder)
            (folder / "private-game.z64").write_bytes(image)
            (folder / "private.json").write_text(json.dumps(
                record(image, ran(PROGRAM, PROGRAM_RAN), [(at(10), PROGRAM[10])])))
            out = folder / "private-map.toml"
            done = self.run_tool("--out", out, folder / "private-game.z64",
                                 folder / "private.json")
            self.assertEqual((done.returncode, done.stderr), (0, ""))
            summary = json.loads(done.stdout)
            self.assertEqual((summary["format"], summary["version"]), ("pinch64-map-build", 2))
            self.assertEqual(summary["functions"]["mapped"], 4)
            self.assertNotIn("private", done.stdout)
            self.assertNotIn("func_", done.stdout)
            self.assertEqual(len(functions(out.read_text())[0][2]), 4)
            self.assertIs(summary["swept"], True)
            # Without the sweep h, which nothing names, is no function.
            bare = folder / "private-bare.toml"
            done = self.run_tool("--no-sweep", "--out", bare, folder / "private-game.z64",
                                 folder / "private.json")
            self.assertEqual((done.returncode, done.stderr), (0, ""))
            summary = json.loads(done.stdout)
            self.assertEqual((summary["swept"], summary["functions"]["after_function"],
                              summary["own_records"]["share"]), (False, 0, "1/1"))
            self.assertEqual(functions(bare.read_text())[0][2], [
                (0, 10, "inferred", "retired"), (10, 17, "observed", "call"),
                (17, 20, "inferred", "call_in_code")])
            # The sweep's h has neither sign of code, so the check drops it.
            few = folder / "private-checked.toml"
            done = self.run_tool("--check-sweep", "--out", few, folder / "private-game.z64",
                                 folder / "private.json")
            self.assertEqual((done.returncode, done.stderr), (0, ""))
            summary = json.loads(done.stdout)
            self.assertEqual((summary["swept"], summary["sweep_checked"]), (True, True))
            self.assertEqual(few.read_text(), bare.read_text())
            both = self.run_tool("--check-sweep", "--no-sweep", "--out", folder / "both.toml",
                                 folder / "private-game.z64", folder / "private.json")
            self.assertEqual((both.returncode, both.stdout), (2, ""))
            # The map is not written twice, and a missing input is named
            # by its role alone.
            again = self.run_tool("--out", out, folder / "private-game.z64",
                                  folder / "private.json")
            self.assertEqual((again.returncode, again.stdout), (2, ""))
            self.assertIn("could not create the map file", again.stderr)
            missing = self.run_tool("--out", folder / "other.toml", folder / "private-game.z64",
                                    folder / "private-absent.json")
            self.assertEqual((missing.returncode, missing.stdout), (2, ""))
            self.assertTrue(missing.stderr.startswith("record: "))
            self.assertNotIn("private", missing.stderr)
            self.assertFalse((folder / "other.toml").exists())


if __name__ == "__main__":
    unittest.main()
