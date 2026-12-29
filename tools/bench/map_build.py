#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Build a code map from what `cartridge run --retire-record` saw retire.

Read the cartridge image and one or more retire records of it. Write a map
in N64Recomp's symbol-file format, the one `map_share.py` scores, and print
counts. With --fallback-record, reconstruct the original map and plan,
check a private recording against its separate trusted run report, and
rebuild with eligible observations. --holdout scores a fixed whole route
without using it for placement.

1. Place. A retired instruction is a pair of PC and word. A run of retired
   pairs is placed at an offset of the image where the image holds those
   words. Code that the game copied from the cartridge to RAM is found this
   way, and two overlays that ran at one address become two sections. A
   word that differs from the image only in a field a loader rewrites (the
   target of a `jal` or `j`, or an address half) is placed with a
   relocation of that kind.
2. Start. Every recorded call target is the start of a function. So is the
   target of a `jal` in code that is already mapped, and the first word of
   retired code that no function holds.
3. Extend. A function is the code that control flow reaches from its
   start, up to the next start. Retired code after a function that jumps
   through a register (a `switch`) joins that function.
4. Sweep. Code between two functions, and near the ends of a section, is
   cut into functions where each begins after the last one ended.

`--check-sweep` lists a start of step 4 only where two signs of code
agree, and `--no-sweep` leaves step 4 out.

The reader excludes a function when a retired call went to an
instruction inside it that is the function's code. A call into another
overlay at the same address starts no function here. Where this overlay
holds the same instruction there, or one that differs only in a field a
relocation could cover, the reader excludes its function, and the
summary counts that as `excluded`.

Each function says where its start came from: `observed` (a retired call
went there) or `inferred` (all others). This tool marks none `validated`:
that needs a check it does not have.

Retired words that the image does not hold where they ran are left out.
`own_records` counts them, and `absent_from_image` counts those that the
image holds nowhere. Code that the cartridge holds compressed is of this
kind. A map of it needs a derived image, which this tool does not make.

The output names no path and no function. Its counts, the map and the
records of a private game are private.

Exit status: 0 when a map was written, 2 for usage or an input that cannot
be read.
"""
from array import array
from bisect import bisect_right, insort
from collections import Counter
import hashlib
import json
import os
from pathlib import Path
import runpy
import sys
import tempfile

share = runpy.run_path(str(Path(__file__).with_name("map_share.py")))
routes = share["routes"]
Refusal, unsigned, U32 = share["Refusal"], share["unsigned"], share["U32"]
FORMAT = "pinch64-map-build"
VERSION = 2

# A word that the image holds at most this often can anchor a placement.
RARE = 8
# A placement stands on three different such words among eight that the
# image holds, when it holds nine in ten of the retired words between the
# first and the last of them. A shorter run stands on one such word, when
# the image holds every word of the run.
ANCHORS, ENOUGH, SHORT = 3, 8, 3
# A run ends after this many retired words in a row that the image does not
# hold, or at a gap of this many bytes with nothing retired.
MISSES, RUN_GAP = 8, 0x10000
# The build stops after this many rounds of sweeping, settled or not.
ROUNDS = 200
# The longest function, and how far past retired code a sweep looks.
LONGEST, REACH = 0x40000, 0x40000
# `--check-sweep` trusts a section where calls gave at least this many
# starts, and at least one in this many of all its starts. A swept start
# there must take a stack frame within this many words.
ENTERED, ENTERED_SHARE, FRAME_WORDS = 20, 4, 8
# A relocated word joins a section when placed code lies this near.
NEAR = 0x20
# How many words an address half may lie after the `lui` of its base.
PAIR = 8
# Where the program begins in a cartridge image, after the boot code.
BOOT_END = 0x1000
# The most bytes of zero words that pad one function from the next past a
# section. More in a row are not code either.
PADDING = 0x40
LEAD, BETWEEN, TRAIL = range(3)
FIRM = (False, True, "call")
# The fewest words in a row that make a jump table.
TABLE = 3
# A second return after one function in this many shows a compiler that
# leaves them.
DOUBLED = 20
CALLED = ("call", "call_in_code")
# `addiu sp, sp, -N` without its low 15 bits: the word that opens a frame.
FRAME = 0x27BD_8000 >> 15

JR_RA = 0x03E0_0008
(PLAIN, BRANCH, ALWAYS, CALL, JUMP, LINK_REGISTER, RETURN, REGISTER, ERET,
 INVALID) = range(10)
# MIPS III as the VR4300 runs it. Reserved encodings end a sweep.
SPECIAL = frozenset((0, 2, 3, 4, 6, 7, 12, 13, 15, 16, 17, 18, 19, 20, 22, 23, 24, 25, 26, 27,
                     28, 29, 30, 31, 32, 33, 34, 35, 36, 37, 38, 39, 42, 43, 44, 45, 46, 47,
                     48, 49, 50, 51, 52, 54, 56, 58, 59, 60, 62, 63))
OPCODES = frozenset((8, 9, 10, 11, 12, 13, 14, 15, 24, 25, 26, 27, 32, 33, 34, 35, 36, 37, 38,
                     39, 40, 41, 42, 43, 44, 45, 46, 47, 48, 49, 52, 53, 55, 56, 57, 60, 61,
                     63))
TRAPS = frozenset((8, 9, 10, 11, 12, 14))
MASKED = {kind: field for kind, field in share["RELOCATIONS"].items() if field[0]}
LOW_HALF = MASKED["R_MIPS_LO16"][1]


def signed16(word):
    return (word & 0x7FFF) - (word & 0x8000)


def classify(pc, word):
    """What `word` at `pc` does to control flow, and where it may go."""
    opcode, rs, rt = word >> 26, word >> 21 & 31, word >> 16 & 31
    relative = (pc + 4 + (signed16(word) << 2)) & U32
    absolute = (pc + 4) & 0xF000_0000 | (word & 0x03FF_FFFF) << 2
    if opcode == 0:
        function = word & 63
        if function == 8:
            return (RETURN if rs == 31 else REGISTER), None
        if function == 9:
            return LINK_REGISTER, None
        return (PLAIN if function in SPECIAL else INVALID), None
    if opcode == 1:
        if rt in TRAPS:
            return PLAIN, None
        if rt & ~0x13:
            return INVALID, None
        if rt & 0x10:
            return CALL, relative
        # `bgez zero` always goes.
        return (ALWAYS if rs == 0 and rt & 1 else BRANCH), relative
    if opcode in (2, 3):
        return (JUMP if opcode == 2 else CALL), absolute
    if opcode in (4, 20):
        return (ALWAYS if rs == rt else BRANCH), relative
    if opcode in (5, 6, 7, 21, 22, 23):
        return BRANCH, relative
    if opcode == 16:
        if rs in (0, 1, 4, 5):
            return PLAIN, None
        function = word & 63
        if rs >= 16 and function == 24:
            return ERET, None
        return (PLAIN if rs >= 16 and function in (1, 2, 6, 8) else INVALID), None
    if opcode == 17:
        if rs == 8:
            return (BRANCH if rt < 4 else INVALID), relative
        return (PLAIN if rs in (0, 1, 2, 4, 5, 6, 16, 17, 20, 21) else INVALID), None
    return (PLAIN if opcode in OPCODES else INVALID), None


def read_records(values, digest, derived):
    """The pairs that retired on any record, and the pairs calls went to.

    Every record must name the cartridge `digest`, or with `derived` the
    cartridge that the first one names.
    """
    counts, targets, skipped, cartridge = Counter(), set(), 0, None
    for value in values:
        if (not isinstance(value, dict) or value.get("format") != "pinch64-retire-record"
                or type(value.get("version")) is not int or value["version"] not in (1, 2)):
            raise Refusal("not a version 1 or 2 retire record")
        if not routes["matches"](routes["SHA256"], value.get("cartridge_sha256")):
            raise Refusal("no cartridge SHA-256")
        cartridge = cartridge or value["cartridge_sha256"]
        if value["cartridge_sha256"] != cartridge:
            raise Refusal("the records are of different cartridges")
        if cartridge != digest and not derived:
            raise Refusal("a record is of another cartridge than the image")
        own = {}
        for pc, word, count in share["pairs"](value.get("instructions"), 3, "instructions"):
            if unsigned(count, share["U64"], "a count") == 0:
                raise Refusal("an instruction is listed with no retirement")
            own[pc, word] = count
        if sum(own.values()) != unsigned(value.get("retired"), share["U64"], "the retired count"):
            raise Refusal("the counts do not add up to the retired count")
        counts.update(own)
        for pc, word in share["pairs"](value.get("call_targets"), 2, "call targets"):
            if (pc, word) not in own:
                raise Refusal("a call target is not among the retired instructions")
            targets.add((pc, word))
        skipped += unsigned(value.get("idle_skipped"), share["U64"], "the idle count")
    if not counts:
        raise Refusal("the records count no retired instruction")
    return counts, targets, skipped, cartridge


class Image:
    """The image as big-endian words, and where it holds the wanted ones."""

    def __init__(self, data, wanted):
        self.words = array("I")
        self.words.frombytes(data[:len(data) & ~3])
        if sys.byteorder == "little":
            self.words.byteswap()
        self.offsets = {}
        for index, word in enumerate(self.words):
            if word in wanted:
                found = self.offsets.setdefault(word, [])
                if len(found) <= RARE:
                    found.append(4 * index)

    def at(self, offset):
        if offset & 3 or not 0 <= offset < 4 * len(self.words):
            return None
        return self.words[offset >> 2]

    def rare(self, word):
        return len(self.offsets.get(word, ())) <= RARE

    def holds(self, pc, word, delta):
        """`True` for the same word, a relocation type, or `None`."""
        stored = self.at(pc + delta)
        if stored is None:
            return None
        if stored == word:
            return True
        for kind, (mask, opcodes) in MASKED.items():
            if stored >> 26 in opcodes and (stored ^ word) & ~mask & U32 == 0:
                # An address half follows a `lui` of its base register. A
                # frame offset or a constant that differs is other code.
                return kind if kind != "R_MIPS_LO16" or self.paired(pc + delta, stored) else None
        return None

    def paired(self, offset, stored):
        """Whether a `lui` of the base register of `stored` lies in the
        eight image words before `offset`."""
        base = stored >> 21 & 31
        for before in range(offset - 4, offset - 4 * PAIR - 4, -4):
            other = self.at(before)
            if other is not None and other >> 26 == 0x0F and other >> 16 & 31 == base:
                return True
        return False


def place(image, counts):
    """Give each retired pair the image offset it ran from: pair to delta."""
    versions = {}
    for pc, word in sorted(counts):
        versions.setdefault(pc, []).append(word)
    pcs = sorted(versions)
    placed = {}

    def run(seed, delta):
        """The pairs around `pcs[seed]` that the image holds under `delta`."""
        hits, missed, clean = [], [], True
        for step in (1, -1):
            index, misses, last = (seed if step == 1 else seed - 1), 0, pcs[seed]
            while 0 <= index < len(pcs) and abs(pcs[index] - last) <= RUN_GAP:
                pc = pcs[index]
                index += step
                free = [word for word in versions[pc] if (pc, word) not in placed]
                found = [(pc, word, how) for word in free
                         if (how := image.holds(pc, word, delta))]
                if any(how is True for _, _, how in found):
                    found = [hit for hit in found if hit[2] is True]
                if found:
                    hits += found
                    misses, last = 0, pc
                elif free:
                    missed.append(pc)
                    clean = clean and abs(pc - last) > 4
                    misses += 1
                    if misses > MISSES:
                        break
        hits.sort()
        anchors = [n for n, (_, word, how) in enumerate(hits) if how is True and image.rare(word)]
        exact = sum(how is True for _, _, how in hits)
        if not anchors:
            return 0, exact, []
        short = exact >= SHORT and clean
        different = len({hits[n][1] for n in anchors})
        # A common word past the last anchor may be any section's, unless
        # it is the only word that ran there and lies in an unbroken row
        # of words with the anchor, as the first words of a function do.
        first, last = anchors[0], anchors[-1]

        def joins(n, other):
            pc, _, how = hits[n]
            return (how is True and len(versions[pc]) == 1
                    and abs(pc - hits[other][0]) == 4)

        while first > 0 and joins(first - 1, first):
            first -= 1
        while last + 1 < len(hits) and joins(last + 1, last):
            last += 1
        hits = hits[first:last + 1]
        between = sum(hits[0][0] < pc < hits[-1][0] for pc in missed)
        dense = 10 * between <= len({pc for pc, _, _ in hits}) + between
        if dense and different >= ANCHORS and exact >= ENOUGH:
            return 2, exact, hits
        return int(short), exact, hits

    weak, strong = 0, set()
    for needed in (2, 1):
        for seed, pc in enumerate(pcs):
            for word in versions[pc]:
                if (pc, word) in placed or not image.rare(word):
                    continue
                best = max((run(seed, offset - pc) + (offset - pc,)
                            for offset in image.offsets.get(word, ())),
                           key=lambda found: found[:2], default=None)
                if best and best[0] >= needed:
                    weak += best[0] == 1
                    if best[0] == 2:
                        strong.add(best[3])
                    placed.update(((at, hit), best[3]) for at, hit, _ in best[2])

    # Inside a placed span, a common word that the image holds there is
    # that section's, where the address ran only one word.
    spans = {}
    for (pc, _), delta in placed.items():
        low, high = spans.get(delta, (pc, pc))
        spans[delta] = (min(low, pc), max(high, pc))
    order = sorted(spans, key=lambda delta: (spans[delta], delta))
    lows = [spans[delta][0] for delta in order]
    for pc in pcs:
        if len(versions[pc]) != 1 or (pc, versions[pc][0]) in placed:
            continue
        word = versions[pc][0]
        for delta in order[:bisect_right(lows, pc)]:
            if spans[delta][1] >= pc and image.holds(pc, word, delta) is True:
                placed[pc, word] = delta
                break
    # A relocated word that an anchor did not span joins placed code beside it.
    for n, pc in enumerate(pcs):
        if len(versions[pc]) != 1 or (pc, versions[pc][0]) in placed:
            continue
        word = versions[pc][0]
        for near in pcs[max(n - 1, 0):n + 2]:
            delta = next((placed[near, other] for other in versions[near]
                          if (near, other) in placed), None)
            if (delta is not None and abs(near - pc) <= NEAR
                    and image.holds(pc, word, delta)):
                placed[pc, word] = delta
                break
    return placed, weak, strong


class Section:
    """Retired code that one offset of the image holds."""

    def __init__(self, image, delta, pairs, strong):
        self.image, self.delta, self.strong = image, delta, strong
        self.low, self.high = pairs[0][0], pairs[-1][0] + 4
        # The word that ran, where it is not the image's.
        self.ran, self.relocs = {}, {}
        self.retired = sorted({pc for pc, _ in pairs})
        for pc, word in pairs:
            kind = image.holds(pc, word, delta)
            if kind is not True and pc not in self.relocs:
                self.ran[pc], self.relocs[pc] = word, kind
        self.linked = any(kind == "R_MIPS_26" for kind in self.relocs.values())
        # start -> (observed, trusted, basis)
        self.starts = {}
        # start -> (bound, roots) it was extended with, and the result
        self.done, self.functions, self.roots = {}, {}, {}
        self.named = None
        self.ran_at = set(self.retired)
        # Starts that a jump table took from the sweep, and gaps that a
        # sweep found nothing in: neither is tried again.
        self.taken, self.swept = set(), set()
        # Whether the compiler leaves a second return, once it is seen.
        self.twice = False

    def code(self, pc):
        word = self.ran.get(pc)
        return self.image.at(pc + self.delta) if word is None else word

    def descend(self, start, bound, roots=()):
        """Follow control flow from `start` inside `[start, bound)`.

        Return the end of the code reached, the calls in it, whether it
        jumps through a register, whether a path ends, and whether a path
        reaches a word that is no instruction. `None` if `start` is none.
        """
        seen, calls = set(), set()
        through_register = ended = ragged = False
        stack = [start, *roots]
        while stack:
            pc, zeros = stack.pop(), 0
            while start <= pc < bound and pc not in seen:
                word = self.code(pc)
                kind, target = (INVALID, None) if word is None else classify(pc, word)
                if kind == INVALID and pc in self.ran_at:
                    # It retired, so this machine runs it.
                    kind = PLAIN
                zeros = zeros + 4 if word == 0 and pc not in self.ran_at else 0
                if kind == INVALID or zeros > PADDING:
                    # Not code: the path before it stands.
                    ragged = True
                    break
                seen.add(pc)
                if kind == PLAIN:
                    pc += 4
                    continue
                if kind == ERET:
                    ended = True
                    break
                if pc + 4 < bound:
                    slot = self.code(pc + 4)
                    if slot is None or classify(pc + 4, slot)[0] == INVALID:
                        ragged = True
                        break
                    seen.add(pc + 4)
                inside = target is not None and start <= target < bound
                if kind in (CALL, LINK_REGISTER):
                    if kind == CALL:
                        # The word that ran names the target. A `jal` that
                        # did not run in a linked section may not be linked.
                        linked = pc in self.ran or not self.linked or word >> 26 != 3
                        calls.add((target, linked))
                    if (self.code(pc + 8) or 0) >> 15 == FRAME:
                        # The call does not return: a word that opens a
                        # stack frame after it begins the next function.
                        ended = True
                        break
                elif kind == BRANCH:
                    if inside:
                        stack.append(target)
                elif kind in (ALWAYS, JUMP):
                    ended = ended or not inside
                    if inside:
                        stack.append(target)
                    break
                else:
                    ended = True
                    through_register = through_register or kind == REGISTER
                    break
                pc += 8
        if not seen:
            return None
        return max(seen) + 4, calls, through_register, ended, ragged

    def bare(self, pc):
        """Whether a return with an empty delay slot is at `pc`."""
        return self.code(pc) == JR_RA and self.code(pc + 4) == 0

    def doubled(self, ends):
        """Whether this code's compiler leaves a second return after a
        function's own. Of the functions that a call gave, that do more
        than return and that end in a bare return, one in `DOUBLED` or
        more is followed by a bare return that no call goes to and that
        did not run."""
        own = twice = 0
        for start, end in ends.items():
            if self.starts[start][2] in CALLED and end - start > 8 and self.bare(end - 8):
                own += 1
                twice += self.bare(end) and end not in self.ran_at and (
                    end not in self.starts or self.starts[end][2] not in CALLED)
        return own >= DOUBLED and twice * DOUBLED >= own

    def enters(self, start, end, before, spans):
        """The functions that a jump or branch in `[start, end)` goes into
        the middle of: `before`, the function that begins there and holds
        the code up to `start`, or one of the sorted `spans`. A jump to a
        function's first word is a call of it, and enters none."""
        entered = set()
        for pc in range(start, end, 4):
            kind, target = classify(pc, self.code(pc) or 0)
            if kind not in (BRANCH, ALWAYS, JUMP) or start <= target < end:
                continue
            if before is not None and before < target < start:
                entered.add(before)
            elif inside(spans, target):
                entered.add(spans[bisect_right(spans, (target,)) - 1][0])
        return entered

    def tables(self, start, bound):
        """The targets after `start` and before `bound` that jump tables
        name: three or more words in a row, in the image near this section,
        that are addresses of code there. A word that opens a stack frame
        begins a function, so an address of one is in no jump table."""
        if self.named is None:
            words, base = self.image.words, self.delta >> 2
            first = max((self.low - REACH >> 2) + base, 0)
            last = min((self.high + max(REACH, 2 * (self.high - self.low)) >> 2) + base,
                       len(words))
            low, high = self.low - REACH, self.high + REACH
            self.named = sorted((word, index) for index, word
                                in enumerate(words[first:last], first)
                                if low <= word < high and not word & 3)
        after = bisect_right(self.named, (start, len(self.image.words)))
        indexes = []
        for word, index in self.named[after:]:
            if word >= bound:
                break
            if (self.code(word) or 0) >> 15 != FRAME and valid(self, word):
                indexes.append(index)
        indexes.sort()
        targets, row = set(), []
        for index in [*indexes, None]:
            if row and index != row[-1] + 1:
                if len(row) >= TABLE:
                    targets |= {self.image.words[at] for at in row}
                row = []
            row.append(index)
        return targets

    def bound(self, start, ordered):
        after = bisect_right(ordered, start)
        limit = min(start + LONGEST, 1 << 32)
        if not self.strong:
            # Too little ran here to say what lies far past it.
            limit = min(limit, self.high + PADDING)
        return min(ordered[after], limit) if after < len(ordered) else limit


def sections_of(image, placed, strong):
    """One section for each image offset that retired code was placed at."""
    by_delta = {}
    for pair, delta in placed.items():
        by_delta.setdefault(delta, []).append(pair)
    sections = [Section(image, delta, sorted(pairs), delta in strong)
                for delta, pairs in by_delta.items()]
    sections.sort(key=lambda section: (section.low, section.delta))
    return sections


def route(sections, source, target, sure):
    """The section a call from `source` to `target` lands in, or `None`."""
    holding = [section for section in sections if section.low <= target < section.high]
    if source in holding:
        return source
    if not sure and source.linked:
        # An unlinked `jal` names an address of the link, not of the load.
        return None
    if len(holding) == 1:
        return holding[0]
    near = source.strong and source.low - REACH <= target < source.high + REACH
    return source if not holding and near else None


def grow(sections):
    """Extend every function, adding the starts that mapped code calls."""
    changed = True
    while changed:
        changed = False
        # Where functions lay when this round began.
        spans = {id(section): sorted(section.ends().items()) for section in sections}
        for section in sections:
            ordered = sorted(section.starts)
            # A start that only retired code gave ends no function that
            # has a better one, and goes when such a function holds it.
            firm = [start for start in ordered if section.starts[start][2] != "retired"]
            strong = [start for start in firm if section.starts[start][2] != "after_function"]
            for start in ordered:
                if start not in section.starts:
                    continue
                guess = section.starts[start][2] == "retired"
                bound = section.bound(start, ordered if guess else firm)
                roots = tuple(sorted(root for root in section.roots.get(start, ()) if root < bound))
                if section.done.get(start) == (bound, roots):
                    continue
                section.done[start] = (bound, roots)
                found = section.descend(start, bound, roots)
                if found is None:
                    # No function: a reserved word is reached from here.
                    section.functions[start] = None
                    continue
                section.functions[start] = found
                if found[2]:
                    # It jumps through a register: its tables name more of
                    # it, past any start that a sweep or retired code gave.
                    named = section.tables(start, section.bound(start, strong))
                    swept = [at for at in ordered if start < at <= max(named, default=start)
                             and section.starts.get(at, FIRM)[2] in ("retired", "after_function")]
                    for at in swept:
                        del section.starts[at]
                        section.functions.pop(at, None)
                        section.done.pop(at, None)
                    section.taken.update(swept)
                    if swept or named - section.roots.get(start, set()):
                        section.roots.setdefault(start, set()).update(named)
                        section.done.pop(start, None)
                        changed = True
                trusted = section.starts[start][1]
                for target, sure in found[1]:
                    to = route(sections, section, target, sure)
                    if to is None or target in to.starts or target & 3:
                        continue
                    if not trusted and inside(spans[id(to)], target):
                        continue
                    if not whole(to.descend(target, target + LONGEST)):
                        continue
                    to.starts[target] = (False, trusted, "call_in_code")
                    changed = True
        for section in sections:
            changed = section.adopt() or changed


def ends(self):
    """Where each function ends: the code it reaches, up to the next start.

    A start that only retired code gave does not end a function that has
    a better start.
    """
    ordered = sorted(self.starts)
    firm = [start for start in ordered if self.starts[start][2] != "retired"]
    found = {}
    for start in ordered:
        function = self.functions.get(start)
        if function:
            guess = self.starts[start][2] == "retired"
            found[start] = min(function[0], self.bound(start, ordered if guess else firm))
    return found


def inside(spans, pc):
    """Whether `pc` lies in one of the sorted `spans` after its start."""
    before = bisect_right(spans, (pc,)) - 1
    return before >= 0 and spans[before][0] < pc < spans[before][1]


def adopt(self):
    """Give retired code that no function holds to one, or start one."""
    ends = self.ends()
    firm = sorted(start for start in ends if self.starts[start][2] != "retired")
    # A function with a better start now holds this one.
    held = [start for start in self.starts if self.starts[start][2] == "retired"
            and (before := bisect_right(firm, start) - 1) >= 0 and start < ends[firm[before]]]
    for start in held:
        del self.starts[start]
        self.functions.pop(start, None)
        self.done.pop(start, None)
    if held:
        return True
    changed, n = False, 0
    ordered = sorted(self.starts)
    while n < len(self.retired):
        pc = self.retired[n]
        n += 1
        before = bisect_right(ordered, pc) - 1
        start = ordered[before] if before >= 0 else None
        if pc == start or start in ends and pc < ends[start]:
            continue
        bound = self.bound(start, ordered) if start in ends else None
        if bound is not None and self.functions[start][2] and pc < bound:
            # The function jumps through a register: a table names this.
            # Flow goes on from the first word of each row of retired
            # words, and a later word may be a delay slot.
            roots = self.roots.setdefault(start, set())
            before = len(roots)
            roots.add(pc)
            while n < len(self.retired) and self.retired[n] < bound:
                if self.retired[n] != self.retired[n - 1] + 4:
                    roots.add(self.retired[n])
                n += 1
            changed = changed or len(roots) != before
            continue
        else:
            # Extend it now, so that it holds the retired words after it.
            self.starts[pc] = (False, True, "retired")
            ordered = sorted(self.starts)
            self.done.pop(pc, None)
            self.functions[pc] = self.descend(pc, self.bound(pc, ordered))
            if self.functions[pc]:
                ends[pc] = min(self.functions[pc][0], self.bound(pc, ordered))
        changed = True
    return changed


Section.ends, Section.adopt = ends, adopt


def sweep(sections):
    """Cut unmapped code beside mapped functions into functions."""
    added = reset = False
    for section in sections:
        found = section.ends()
        ordered = sorted(found)
        if not ordered or not section.strong:
            continue
        ends = [found[start] for start in ordered]
        # Before the first function: as far back as words are code, from
        # the first word after a return. The boot code ends where the
        # program begins in every cartridge, so no gap crosses that.
        delta = section.delta
        floor = max(BOOT_END - delta if ordered[0] + delta >= BOOT_END else 0, 0)
        back = ordered[0]
        if (LEAD, back) not in section.swept:
            while back > max(ordered[0] - REACH, floor) and valid(section, back - 4):
                back -= 4
        last = min(ends[-1] + REACH, 1 << 32)
        if ends[-1] + delta <= BOOT_END:
            last = min(last, BOOT_END - delta)
        if not section.twice and section.doubled(found):
            # The second returns show only now. What the sweep gave
            # before did not know of them, nor did the starts that its
            # functions gave: they go, and it is swept again.
            section.twice = True
            for start in [start for start, basis in section.starts.items()
                          if basis[2] == "after_function"
                          or basis[1:] == (False, "call_in_code")]:
                del section.starts[start]
                section.functions.pop(start, None)
                section.done.pop(start, None)
                section.roots.pop(start, None)
            section.swept.clear()
            reset = True
            continue
        doubled, spans = section.twice, sorted(found.items())
        gaps = [(back, ordered[0], LEAD, None)]
        gaps += [(ends[n], ordered[n + 1], BETWEEN, ordered[n])
                 for n in range(len(ordered) - 1)]
        gaps.append((ends[-1], last, TRAIL, ordered[-1]))
        for at, end, where, before in gaps:
            # A gap that gave nothing gives nothing again. One before the
            # first function is known by where that function starts.
            gap = (where, end) if where == LEAD else (where, at, end)
            if gap in section.swept:
                continue
            grew = added
            added = False
            after_return, padding, chain, dead = where == LEAD, 0, [], None
            while at < end:
                word = section.code(at)
                if word is None:
                    chain = []
                    break
                if after_return:
                    # Go to the word after the next return and its slot.
                    after_return = word != JR_RA
                    at += 4 if after_return else 8
                    continue
                if doubled and at - 8 != dead and section.bare(at) and section.bare(at - 8):
                    # A bare return right after a bare return, in code
                    # whose compiler leaves a second return that nothing
                    # reaches: it begins no function. The bare return
                    # after it may be a function that only returns.
                    before, padding, dead = None, 0, at
                    at += 8
                    continue
                if word == 0:
                    # Past the last function, more padding than an
                    # alignment needs is not code.
                    padding += 4
                    if where == TRAIL and padding > PADDING:
                        break
                    if where == LEAD and padding > PADDING:
                        chain = []
                    at += 4
                    continue
                padding = 0
                tried = at in section.starts or at in section.taken
                found = None if tried else section.descend(at, end)
                if not whole(found) or not found[3]:
                    if where == TRAIL:
                        break
                    # Before the first function only an unbroken row of
                    # functions up to it stands: other code may lie there.
                    after_return, chain, before = True, [], None
                    continue
                entered = section.enters(at, found[0], before, spans)
                if entered:
                    # It jumps into the middle of a function, which no
                    # function does: it is a block of that function, or
                    # no code. It begins no function. A block of the
                    # function before it, which a compiler put after
                    # that function's return, joins it.
                    if where == LEAD:
                        chain, at = [], found[0]
                        continue
                    if entered == {before}:
                        if at not in section.roots.get(before, ()):
                            section.roots.setdefault(before, set()).add(at)
                            added = True
                    else:
                        before = None
                    at = found[0]
                    continue
                chain.append(at)
                # A later block of this sweep may jump into this one.
                insort(spans, (at, found[0]))
                before, at = at, found[0]
                if where != LEAD:
                    section.starts[chain.pop()] = (False, False, "after_function")
                    added = True
            for start in chain:
                section.starts[start] = (False, False, "after_function")
                added = True
            if not added:
                section.swept.add(gap)
            added = added or grew
    return added or reset


def whole(found):
    """Whether a descent found code and no word that is no instruction."""
    return found is not None and not found[4]


def valid(section, pc):
    word = section.code(pc)
    return word is not None and classify(pc, word)[0] != INVALID


def relocation(section, pc):
    """The address that the relocated word at `pc` forms, as far as seen."""
    word, kind = section.ran[pc], section.relocs[pc]
    if kind == "R_MIPS_26":
        return (pc + 4) & 0xF000_0000 | (word & 0x03FF_FFFF) << 2

    def low(other):
        return other & 0xFFFF if other >> 26 == 0x0D else signed16(other)

    if kind == "R_MIPS_HI16":
        # The low half is the next use of the register as a base.
        for at in range(pc + 4, pc + 36, 4):
            other = section.code(at)
            if other is None:
                break
            if other >> 26 in LOW_HALF and other >> 21 & 31 == word >> 16 & 31:
                return ((word & 0xFFFF) << 16) + low(other) & U32
        return (word & 0xFFFF) << 16
    for at in range(pc - 4, pc - 36, -4):
        other = section.code(at)
        if other is None:
            break
        if other >> 26 == 0x0F and other >> 16 & 31 == word >> 21 & 31:
            return ((other & 0xFFFF) << 16) + low(word) & U32
    return low(word) & U32


def takes_frame(section, start):
    """Whether the function lowers the stack pointer at its start."""
    for pc in range(start, start + 4 * FRAME_WORDS, 4):
        word = section.code(pc)
        if word is None or word == JR_RA:
            return False
        if word >> 15 == FRAME:
            return True
    return False


def checked(section, functions):
    """The functions without the swept ones that lack a sign of code: calls
    into their section, and a stack frame."""
    called = sum(1 for *_, found in functions if found[2] in CALLED)
    trusted = called >= ENTERED and called * ENTERED_SHARE >= len(functions)
    return [function for function in functions if function[2][2] != "after_function"
            or trusted and takes_frame(section, function[0])]


def render(sections, check=False):
    """The map as TOML, and its functions as `(section, start, end, basis)`.
    With `check` a swept function is listed only when it passes `checked`."""
    text = ["# A code map built by tools/bench/map_build.py.\n"]
    listed = []
    for section in sections:
        functions = [(start, end, section.starts[start])
                     for start, end in sorted(section.ends().items())]
        if check:
            functions = checked(section, functions)
        if not functions:
            continue
        low, high = functions[0][0], max(end for _, end, _ in functions)
        rom = low + section.delta
        text.append(f'\n[[section]]\nname = "section_{rom:08X}_{low:08X}"\nrom = 0x{rom:08X}\n'
                    f"vram = 0x{low:08X}\nsize = 0x{high - low:X}\n")
        relocs = [pc for pc in sorted(section.relocs) if low <= pc < high]
        if relocs:
            text.append("\nrelocs = [\n")
            text += [f'    {{ type = "{section.relocs[pc]}", vram = 0x{pc:08X}, '
                     f"target_vram = 0x{relocation(section, pc):08X} }},\n" for pc in relocs]
            text.append("]\n")
        text.append("\nfunctions = [\n")
        for start, end, (observed, _, basis) in functions:
            provenance = "observed" if observed else "inferred"
            text.append(f'    {{ name = "func_{start:08X}_{start + section.delta:08X}", '
                        f"vram = 0x{start:08X}, size = 0x{end - start:X}, "
                        f'provenance = "{provenance}", basis = "{basis}" }},\n')
            listed.append((section, start, end, basis))
        text.append("]\n")
    return "".join(text), listed


def build(values, data, derived=False, swept=True, check=False):
    """The map of `data` from the retire records `values`, and its counts.
    Without `swept` no start comes from the sweep. With `check` only those
    that `checked` keeps do."""
    data = share["big_endian"](data)
    digest = hashlib.sha256(data).hexdigest()
    counts, targets, skipped, cartridge = read_records(values, digest, derived)
    image = Image(data, {word for _, word in counts})
    placed, weak, strong = place(image, counts)
    if not placed:
        raise Refusal("the image holds none of the retired code where it ran")
    sections = sections_of(image, placed, strong)
    by_delta = {}
    for section in sections:
        by_delta.setdefault(section.delta, []).append(section)
    unplaced_targets = 0
    for pc, word in sorted(targets):
        delta = placed.get((pc, word))
        owner = next((section for section in by_delta.get(delta, ())
                      if section.low <= pc < section.high), None)
        if owner is None:
            unplaced_targets += 1
        else:
            owner.starts[pc] = (True, True, "call")
    grow(sections)
    rounds = 0
    while rounds < ROUNDS and swept and sweep(sections):
        grow(sections)
        rounds += 1
    text, listed = render(sections, check)

    # The share of these same records inside the map, by the reader's rules.
    retired = sum(counts.values())
    merged = {"instructions": [(pc, word, count) for (pc, word), count in sorted(counts.items())],
              "target_pairs": set(targets)}
    outside, functions, reasons = share["score"](merged, share["map_of"](text.encode()), data)
    inside, masked = outside.pop("inside"), outside.pop("masked")
    # What the reader credits though no rule here placed it: a common word
    # that the image also holds where a function of the map lies.
    unplaced = sum(count for (pc, word, count), reason in zip(merged["instructions"], reasons)
                   if reason[2] == "inside" and (pc, word) not in placed)
    absent = [count for pair, count in counts.items()
              if pair[1] not in image.offsets and pair not in placed]
    summary = {
        "format": FORMAT, "version": VERSION,
        "image_sha256": digest,
        "image": "cartridge" if cartridge == digest else "derived, unverified",
        "records": len(values),
        "retired": retired, "idle_skipped": skipped,
        "pairs": {"retired": len(counts), "anchored": len(placed),
                  "relocated": sum(len(section.relocs) for section in sections)},
        # Words that the image holds nowhere, relocated words that were
        # placed apart: compressed or generated code.
        "absent_from_image": {"pairs": len(absent), "retired": sum(absent)},
        "weak_placements": weak,
        # Whether sweeping stopped because nothing more was found.
        "settled": rounds < ROUNDS,
        "swept": swept,
        "sweep_checked": swept and check,
        "call_targets": {"recorded": len(targets), "unplaced": unplaced_targets},
        "sections": {"mapped": len({id(section) for section, *_ in listed}),
                     "relocated": len({id(section) for section, *_ in listed if section.relocs})},
        "functions": {"mapped": len(listed),
                      **{basis: sum(1 for *_, found in listed if found == basis)
                         for basis in ("call", "call_in_code", "retired", "after_function")},
                      "bytes": sum(end - start for _, start, end, _ in listed),
                      "smallest_bytes": functions["smallest_bytes"],
                      "median_bytes": functions["median_bytes"]},
        # Of the records the map was built from: no measure of another run.
        # `inside_masked` retired through a relocation that this tool put
        # in the map itself, and `share_exact` is the share without them.
        "own_records": {"inside": inside, "inside_masked": masked,
                        "inside_unplaced": unplaced, "outside": outside,
                        **share["shares"]("share", inside, retired),
                        **share["shares"]("share_exact", inside - masked, retired)},
    }
    return text, summary


def main():
    parser = routes["PrivateParser"](description=__doc__, allow_abbrev=False)
    parser.add_argument("--out", type=Path, required=True, metavar="MAP.toml",
                        help="write the map to this new file")
    parser.add_argument("--derived-image", action="store_true",
                        help="map an image that is not the cartridge the records name; "
                             "nothing verifies how it was derived")
    sweeping = parser.add_mutually_exclusive_group()
    sweeping.add_argument("--no-sweep", action="store_true",
                          help="list no start that only the sweep gives: every start then "
                               "comes from a call or from retired code")
    sweeping.add_argument("--check-sweep", action="store_true",
                          help="list a start that only the sweep gives where calls reach its "
                               "section and it takes a stack frame")
    parser.add_argument("--fallback-record", type=Path, nargs=2, action="append",
                        metavar=("WORDS.json", "RUN.json"),
                        help="check against the trusted run that produced the fallback file, "
                             "repeat in order to reproduce previous expansions")
    parser.add_argument("--holdout", type=Path, metavar="RECORD.json",
                        help="with --fallback-record, also compare this whole retire record")
    parser.add_argument("image", type=Path, metavar="IMAGE")
    parser.add_argument("records", type=Path, nargs="+", metavar="RECORD.json")
    args = parser.parse_args()
    try:
        try:
            if args.out.exists() or args.out.is_symlink():
                raise Refusal("could not create the map file")
        except OSError:
            raise Refusal("could not create the map file") from None
        try:
            data = routes["read_bytes"](args.image)
        except Refusal as error:
            raise Refusal(f"image: {error}") from None
        values = []
        for path in args.records:
            try:
                values.append(routes["load"](path))
            except Refusal as error:
                raise Refusal(f"record: {error}") from None
        options = {"derived": args.derived_image, "swept": not args.no_sweep,
                   "check": args.check_sweep}
        if args.fallback_record:
            reader = runpy.run_path(str(Path(__file__).with_name("map_fallback.py")))
            try:
                text, summary = reader["rebuild"](build, values, data, args.fallback_record,
                                                  args.holdout, **options)
            except reader["Refusal"] as error:
                raise Refusal(str(error)) from None
        elif args.holdout:
            raise Refusal("--holdout needs --fallback-record")
        else:
            text, summary = build(values, data, **options)
        try:
            if args.fallback_record:
                # Publish a complete owner-only file without replacing a racing writer.
                with tempfile.NamedTemporaryFile(dir=args.out.parent) as file:
                    file.write(text.encode())
                    file.flush()
                    os.link(file.name, args.out)
            else:
                with open(args.out, "x", encoding="utf-8") as file:
                    file.write(text)
        except OSError:
            raise Refusal("could not create the map file") from None
    except Refusal as error:
        parser.exit(2, f"{error}\n")
    except (MemoryError, RecursionError):
        parser.exit(2, "input too large or too deep\n")
    print(json.dumps(summary, indent=2))
    return 0


if __name__ == "__main__":
    sys.exit(main())
