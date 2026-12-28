# SPDX-License-Identifier: GPL-3.0-or-later
"""explore.py against a stand-in for `pinch64` whose records are known by rule."""
import hashlib
import json
import math
import os
from pathlib import Path
import random
import runpy
import shutil
import signal
import subprocess
import sys
import tempfile
import time
import unittest
from unittest.mock import patch

SCRIPT = Path(__file__).with_name("explore.py")
tool = runpy.run_path(str(SCRIPT))
Refusal = tool["Refusal"]
IMAGE = bytes.fromhex("80371240") + bytes(60)
PINNED = ["1c27032aee4e6777", "c3de0fce5730d903", "753843b460598303"]
FIELDS = 10
BASE = 0x8000_1000


def option(arguments, name):
    return arguments[arguments.index(name) + 1]


class Depths:
    """A guest that retires 100 more pairs for each segment it is deep.

    A segment's depth is how many segments of nine new fields came before
    it. Pair k is `(BASE + 4k, k)`. Memory after a run holds pair k at
    its address when k is under 100 times the depth and `hidden` does not
    name the depth's last hundred.
    """

    def __init__(self, hidden=()):
        self.calls, self.hidden, self.cut = [], hidden, None

    def run(self, fields, script, state, extra):
        self.calls.append((fields, Path(script).read_text(), state is not None, tuple(extra)))
        if "--retire-record" in extra:
            start = int(option(extra, "--retire-from"))
            pairs = 100 * (start // (FIELDS - 1) + 1)
            record = {"instructions": [[BASE + 4 * k, k, 1] for k in range(pairs)]}
            Path(option(extra, "--retire-record")).write_text(json.dumps(record))
            before, out = option(extra, "--state-out").split("=", 1)
            assert int(before) == fields - 1
            Path(out).write_bytes(b"state")
        if "--memory-out" in extra:
            depth = (fields - 1) // (FIELDS - 1)
            memory = bytearray(0x40_0000)
            for k in range(100 * depth):
                if k // 100 + 1 not in self.hidden or k // 100 + 1 != depth:
                    at = BASE - 0x8000_0000 + 4 * k
                    memory[at:at + 4] = k.to_bytes(4, "big")
            Path(option(extra, "--memory-out")).write_bytes(memory[:self.cut])


def options(**changed):
    return {"seed": 5, "rounds": 12, "tries": 1, "fields": FIELDS, "start_fields": FIELDS,
            "keep": 100, "last": 0, "launch": ["--render"]} | changed


class Segment(unittest.TestCase):
    def test_lines_rise_inside_the_segment_and_follow_from_the_seed(self):
        styles = set()
        for seed in range(300):
            style, lines = tool["segment"](random.Random(seed), 1000, 600)
            styles.add(style)
            fields = [line[0] for line in lines]
            self.assertEqual(fields, sorted(set(fields)), seed)
            self.assertTrue(lines and 1000 <= fields[0] and fields[-1] < 1600, seed)
            for _, buttons, x, y in lines:
                self.assertTrue(0 <= buttons <= 0xFFFF and (x, y) in tool["STICK"], seed)
                if style == "walk":
                    self.assertEqual(buttons & ~tool["WALK"], 0, seed)
                if style == "idle":
                    self.assertEqual(lines, [(1000, 0, 0, 0)], seed)
            self.assertEqual(tool["segment"](random.Random(seed), 1000, 600), (style, lines))
        self.assertEqual(styles, {"mash", "play", "walk", "idle"})

    def test_the_draws_are_pinned(self):
        # Not an independent expectation: these digests are this
        # generator's own output, kept so that an edit which changes what
        # a seed draws fails here. Such an edit changes every recipe that
        # names a seed, and needs a new VERSION.
        def drawn(seed):
            rng = random.Random(seed)
            text = "".join(tool["script_text"](tool["segment"](rng, 600 * n, 600)[1])
                           for n in range(40))
            pool = [{"new": 50 * n, "visits": n % 3} for n in range(7)]
            picks = rng.choices(range(7), tool["weights"](pool), k=40)
            return hashlib.sha256((text + repr(picks)).encode()).hexdigest()
        self.assertEqual([drawn(seed)[:16] for seed in (0, 1, 2)], PINNED)

    def test_a_snapshot_weighs_more_when_it_found_more_was_tried_less_or_came_later(self):
        # By hand: sqrt(1 + new) / (1 + visits) * (1 + place / count).
        pool = [{"new": 0, "visits": 0}, {"new": 99, "visits": 0}, {"new": 99, "visits": 4},
                {"new": 0, "visits": 0}]
        self.assertEqual(tool["weights"](pool), [1.0, 10 * 1.25, 10 / 5 * 1.5, 1.75])

    def test_a_script_is_one_line_for_each_change(self):
        self.assertEqual(tool["script_text"]([(0, 0x9000, 0, 0), (3, 0, -80, 57)]),
                         "0 0x9000 0 0\n3 0x0000 -80 57\n")
        self.assertEqual(tool["read_script"]("0 0x9000 0 0\n3 0x0000 -80 57\n", 4),
                         [(0, 0x9000, 0, 0), (3, 0, -80, 57)])
        for text in ("3 0x0 0 0\n3 0x0 0 0\n", "4 0x0 0 0\n", "0 0x10000 0 0\n", "0 0x0 128 0\n",
                     "0 0x0 0\n", "0 0x0 0 0 0\n", "x 0x0 0 0\n", "-1 0x0 0 0\n"):
            with self.assertRaises(Refusal, msg=text):
                tool["read_script"](text, 4)


class Presses(unittest.TestCase):
    def test_presses_are_merged_in_field_order(self):
        # START at 0 and 36, A at 18 and 54, each held for three fields.
        lines = tool["presses"]([(0, 36, 2, 0x1000), (18, 36, 2, 0x8000)], 3, 60)
        self.assertEqual(tool["script_text"](lines),
                         "0 0x1000 0 0\n3 0x0000 0 0\n18 0x8000 0 0\n21 0x0000 0 0\n"
                         "36 0x1000 0 0\n39 0x0000 0 0\n54 0x8000 0 0\n57 0x0000 0 0\n")
        self.assertEqual(tool["read_script"](tool["script_text"](lines), 60), lines)
        for specs, hold, fields in (([(0, 2, 2, 0x1000)], 3, 60),      # a press into the next
                                    ([(0, 36, 2, 0x1000), (1, 36, 1, 0x8000)], 3, 60),
                                    ([(0, 36, 1, 0x1000), (3, 36, 1, 0x8000)], 3, 60),
                                    ([(56, 36, 1, 0x1000)], 4, 60)):   # released at the end
            with self.assertRaises(Refusal, msg=specs):
                tool["presses"](specs, hold, fields)


class Explore(unittest.TestCase):
    def explored(self, runner, **changed):
        with tempfile.TemporaryDirectory() as folder:
            work = Path(folder) / "work"
            work.mkdir()
            manifest = tool["explore"](runner, work, "image", options(**changed), [(2, 0x1000, 0, 0)])
            files = sorted(str(path.relative_to(work)) for path in work.rglob("*")
                           if path.is_file())
            return manifest, files

    def test_a_segment_is_kept_when_it_goes_deeper_than_any_before(self):
        runner = Depths()
        manifest, files = self.explored(runner)
        nodes = manifest["nodes"]
        self.assertEqual(nodes[0] | {"script_sha256": 0, "record_sha256": 0},
                         {"id": 0, "parent": None, "style": "start", "start": 0, "end": 9,
                          "new": 100, "script_sha256": 0, "record_sha256": 0})
        # The first trial starts at the only snapshot and is kept. From
        # then on a trial is kept only from the deepest snapshot, and the
        # kept ones form one line: each adds its hundred pairs.
        self.assertGreaterEqual(len(nodes), 3)
        for n, node in enumerate(nodes[1:], 1):
            self.assertEqual((node["id"], node["parent"], node["new"]), (n, n - 1, 100))
            self.assertEqual((node["start"], node["end"]), (9 * n, 9 * n + 9))
        self.assertEqual((manifest["trials"], manifest["fields_run"]), (12, 130))
        self.assertEqual(manifest["pairs"], 100 * len(nodes))
        # Each run got the whole input from boot, with the start script's
        # line first, and every run but the first began at a snapshot.
        self.assertEqual([call[2] for call in runner.calls], [False] + [True] * 12)
        self.assertTrue(all(call[1].startswith("2 0x1000 0 0\n") for call in runner.calls))
        # A segment's input is its parent's whole input before the field
        # it starts at, and then its own lines from that field on. So a
        # run from boot with it plays every segment before it again.
        scripts = {}
        for fields, text, _, extra in runner.calls:
            start = int(option(extra, "--retire-from"))
            lines = tool["read_script"](text, fields)
            if start:
                before = [line for line in lines if line[0] < start]
                self.assertEqual(before, [line for line in scripts[start] if line[0] < start])
                self.assertTrue(len(lines) > len(before) and lines[len(before)][0] >= start)
            if fields - 1 not in scripts and (start // 9 + 1) * 100 > 100 * len(scripts):
                # The first segment to end at this field is the kept one.
                scripts[fields - 1] = lines
        self.assertGreater(len([line for line in scripts[27] if line[0] < 27]), 1)
        for fields, _, _, extra in runner.calls:
            self.assertEqual(int(option(extra, "--retire-from")) + FIELDS, fields)
        # A kept segment keeps its script, record and snapshot. One that
        # was not kept keeps its script alone. Both also retain a receipt.
        kept = [f"nodes/{n:04d}/{name}" for n in range(len(nodes))
                for name in ("input.script", "receipt.json", "retire.json", "state")]
        self.assertEqual([name for name in files if name.startswith("nodes/")], kept)
        self.assertEqual(len(files), len(kept) + 2 * (12 - (len(nodes) - 1)) + 1)
        self.assertTrue(all(name.endswith(("input.script", "receipt.json")) for name in files
                            if name.startswith("trials/")))
        self.assertIn("progress.json", files)

    def test_the_same_seed_gives_the_same_manifest_and_another_seed_another(self):
        first, _ = self.explored(Depths())
        again, _ = self.explored(Depths())
        self.assertEqual(first, again)
        other, _ = self.explored(Depths(), seed=6)
        self.assertNotEqual([node["script_sha256"] for node in first["nodes"]],
                            [node["script_sha256"] for node in other["nodes"]])

    def test_a_higher_bar_keeps_nothing_and_the_latest_snapshot_goes_deepest(self):
        manifest, _ = self.explored(Depths(), keep=101)
        self.assertEqual(len(manifest["nodes"]), 1)
        # From the latest snapshot alone every trial goes one deeper.
        manifest, _ = self.explored(Depths(), last=1)
        self.assertEqual(len(manifest["nodes"]), 13)


def trace(runner):
    return [(fields, text, state, int(option(extra, "--retire-from")))
            for fields, text, state, extra in runner.calls]


class Resume(unittest.TestCase):
    recipe = options(tries=3, rounds=7, last=3)
    start = [(2, 0x1000, 0, 0)]

    def run_explore(self, runner, work):
        return tool["explore"](runner, work, "image", self.recipe, self.start)

    def test_multi_try_trace_from_the_original_generator_is_unchanged(self):
        # Captured from version 1 before resume was added. This pins the
        # existing parent batch, visits and random draw order as well as
        # kept decisions; it is not an independent emulator expectation.
        with tempfile.TemporaryDirectory() as folder:
            runner = Depths()
            manifest = self.run_explore(runner, Path(folder))
        self.assertEqual((manifest["trials"], manifest["fields_run"], manifest["pairs"]), (21, 220, 800))
        self.assertEqual([call[3] for call in trace(runner)],
                         [0, 9, 9, 9, 18, 18, 9, 27, 18, 27, 36, 27, 18, 45, 45, 27, 36, 45, 54, 45, 54, 63])
        self.assertEqual(hashlib.sha256("".join(call[1] for call in trace(runner)).encode()).hexdigest(),
                         "fa9a85c34fbd787f2e60a92d40222cafad908fbcb846c4dff0f435b90d29f4b4")
        self.assertEqual([node["record_sha256"][:16] for node in manifest["nodes"]],
                         ["edb6ca1d8eb78000", "62c32432d7dac64e", "2feb28e1b53aa010", "ee67acf161a5e332",
                          "87342c06cac40169", "88734f52db5c8158", "c000786db435908d", "8ca144dc541bea02"])
        self.assertEqual([node["script_sha256"][:16] for node in manifest["nodes"]],
                         ["39ae58eec45ab5e2", "35a9158a776a7cd2", "352ed931fb1d3ce9", "f0748dd646645c81",
                          "19e4194e68f9b810", "2e57e3f673164c28", "c88c17fca6a164e0", "3644f77394cdf99e"])

    def test_interruption_at_atomic_commit_boundary(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            full = root / "full"
            full.mkdir()
            control = Depths()
            expected = self.run_explore(control, full)
            rename = Path.rename
            # Start (attempt 0), kept trial 1, rejected trial 2. Exercise
            # both sides of the atomic directory rename, including a lagging
            # progress watermark. Published attempts are never rerun.
            for attempt in (0, 1, 2, 21):
                for committed in (False, True):
                    with self.subTest(attempt=attempt, committed=committed):
                        work = root / f"{attempt}-{committed}"
                        work.mkdir()
                        interrupted = Depths()
                        def stop(source, destination):
                            if len(interrupted.calls) == attempt + 1:
                                if committed:
                                    rename(source, destination)
                                raise KeyboardInterrupt
                            return rename(source, destination)
                        with patch.object(Path, "rename", stop), self.assertRaises(KeyboardInterrupt):
                            self.run_explore(interrupted, work)
                        self.assertEqual(json.loads((work / "progress.json").read_bytes())["committed"], attempt)
                        resumed = Depths()
                        self.assertEqual(self.run_explore(resumed, work), expected)
                        self.assertEqual(trace(interrupted), trace(control)[:attempt + 1])
                        self.assertEqual(trace(resumed), trace(control)[attempt + int(committed):])
                        self.assertFalse(list(work.glob(".pending-*")))
                        self.assertEqual(json.loads((work / "progress.json").read_bytes())["committed"], 22)
                        for path in full.glob("nodes/*/retire.json"):
                            self.assertEqual((work / path.relative_to(full)).read_bytes(), path.read_bytes())
                        never = Depths()
                        self.assertEqual(self.run_explore(never, work), expected)
                        self.assertEqual(never.calls, [])


class Choose(unittest.TestCase):
    def test_dumps_are_picked_by_what_they_add(self):
        pairs = set(range(10))
        held = {0: {0, 1, 2, 3}, 1: {0, 1, 2, 3, 4, 5}, 2: {4, 5, 6}, 3: {7}, 4: {0, 1, 2, 3, 4, 5}}
        # Node 1 holds six, and node 4 the same six later. Then node 2
        # adds one and node 3 one: the earlier goes first. Pairs 8 and 9
        # are in no dump.
        self.assertEqual(tool["choose"](pairs, held, 1, 10), ([1, 2, 3], 2))
        self.assertEqual(tool["choose"](pairs, held, 2, 10), ([1], 4))
        self.assertEqual(tool["choose"](pairs, held, 0, 2), ([1, 2], 3))
        self.assertEqual(tool["choose"](pairs, {}, 0, 2), ([], 10))

    def test_only_addresses_in_memory_count(self):
        for pc, offset in ((0x8000_0400, 0x400), (0xA000_0400, 0x400), (0x803F_FFFC, 0x3F_FFFC),
                           (0x8040_0000, None), (0x803F_FFFE, None), (0x0000_0400, None),
                           (0xA400_0040, None)):
            self.assertEqual(tool["physical"](pc, 0x40_0000), offset, hex(pc))


class Image(unittest.TestCase):
    def test_the_derived_image_holds_the_dumps_that_add_code(self):
        with tempfile.TemporaryDirectory() as folder:
            work = Path(folder) / "work"
            work.mkdir()
            # Depth 3's own hundred pairs are missing from its dump, as
            # code that was unloaded again would be.
            runner = Depths(hidden=(3,))
            manifest = tool["explore"](runner, work, "image", options(last=1, rounds=3), [])
            self.assertEqual(len(manifest["nodes"]), 4)
            whole, layout = tool["image"](runner, work, IMAGE, manifest, 0x40_0000, 1, 10)
        # The dump after node n holds the first 100 * (n + 1) pairs, but
        # node 2's lacks its last hundred. Node 3's holds all 400 and is
        # picked first. Nothing is left for another to add.
        self.assertEqual([part["node"] for part in layout["parts"]], [3])
        self.assertEqual((layout["memory_pairs"], layout["memory_pairs_in_no_part"]), (400, 0))
        part = layout["parts"][0]
        self.assertEqual((part["offset"], part["bytes"], part["fields"], part["holds_pairs"]),
                         (64, 0x40_0000, 37, 400))
        self.assertEqual(len(whole), 64 + 0x40_0000)
        at = 64 + 0x1000 + 4 * 399
        self.assertEqual(whole[at:at + 4], (399).to_bytes(4, "big"))
        self.assertEqual(layout["sha256"], hashlib.sha256(whole).hexdigest())
        # The dump runs went one field past each snapshot, from it.
        dumps = [call for call in runner.calls if "--memory-out" in call[3]]
        self.assertEqual(manifest["python"], ".".join(map(str, sys.version_info[:3])))
        self.assertEqual([(call[0], call[2]) for call in dumps],
                         [(10, True), (19, True), (28, True), (37, True)])
        self.assertTrue(all(option(call[3], "--memory") == "0:0x400000" for call in dumps))

    def test_a_work_directory_that_does_not_fit_is_refused(self):
        with tempfile.TemporaryDirectory() as folder:
            work = Path(folder) / "work"
            work.mkdir()
            runner = Depths()
            manifest = tool["explore"](runner, work, "image", options(last=1, rounds=2), [])
            tool["image"](runner, work, IMAGE, manifest, 0x40_0000, 1, 10)
            whole, layout = tool["image"](runner, work, IMAGE, manifest, 0x40_0000, 1, 10)
            # A dump of the right length with other bytes, as an earlier
            # or interrupted call might leave, is not used: every dump is
            # made again, and the image is the same.
            dump = work / "nodes" / "0002" / "memory-400000.bin"
            dump.write_bytes(bytes(0x40_0000))
            self.assertEqual(tool["image"](runner, work, IMAGE, manifest, 0x40_0000, 1, 10),
                             (whole, layout))
            self.assertEqual(hashlib.sha256(dump.read_bytes()).hexdigest(),
                             layout["parts"][0]["sha256"])
            # A `pinch64` that writes a short dump is refused.
            short = Depths()
            short.cut = 0x10_0000
            with self.assertRaisesRegex(Refusal, "dump in the work directory is not whole"):
                tool["image"](short, work, IMAGE, manifest, 0x40_0000, 1, 10)
            # A retire record that is valid but not the kept one: here
            # with one pair more, which would change what the dumps are
            # chosen for.
            record = work / "nodes" / "0001" / "retire.json"
            kept = record.read_bytes()
            changed = json.loads(kept)
            changed["instructions"].append([BASE + 0x8000, 7, 1])
            record.write_text(json.dumps(changed))
            with self.assertRaisesRegex(Refusal, "retire record is not the one the manifest"):
                tool["image"](runner, work, IMAGE, manifest, 0x40_0000, 1, 10)
            record.write_bytes(kept)
            script = work / "nodes" / "0002" / "input.script"
            script.write_text(script.read_text() + "999 0x8000 0 0\n")
            with self.assertRaisesRegex(Refusal, "not the one the manifest names"):
                tool["image"](runner, work, IMAGE, manifest, 0x40_0000, 1, 10)


FAKE = '''import hashlib, json, os, signal, sys, time
from pathlib import Path
a = sys.argv[1:]
assert a[:4] == ["cartridge", "run", "--format", "json"], a
def opt(name): return a[a.index(name) + 1]
if "--expansion-pak" in a: sys.exit(1)
fields = int(opt("--fields"))
parent = os.getppid()
root = Path(__file__).parent
cartridge = hashlib.sha256(Path(a[-1]).read_bytes()).hexdigest()
origin, state_request, state_payload = 0, None, None
if "--state" in a:
    raw = Path(opt("--state")).read_bytes()
    if raw.startswith(b"pinch64-cartridge-state 1\\n"):
        tag, checksum, covered = raw.split(b"\\n", 2)
        assert checksum == b"sha256 " + hashlib.sha256(covered).hexdigest().encode()
        request, scale, state_payload = covered.split(b"\\n", 2)
        state_request = int(request.split()[1])
        expected = b"render-scale 1" if "--render" in a else b"render-scale none"
        if scale != expected: sys.exit(23)
        token, origin_text, state_cart = state_payload.split(b":")
        if token != b"authored-deep" or state_cart.decode() != cartridge: sys.exit(24)
        origin = int(origin_text)
        assert origin <= state_request < fields
        lines = Path(opt("--input")).read_text().splitlines()
        assert all(origin <= int(row.split()[0]) < fields for row in lines)
if "--render" not in a and state_payload is None: sys.exit(3)
def word(k):
    if k % 100 == 98: return 0x03E00008  # JR RA
    if k % 100 == 99: return 0          # NOP
    return 0x24020000 | k               # ADDIU V0, ZERO, k
if "--memory-out" in a:
    if state_payload is not None:
        assert state_request == fields - 1
    depth = (fields - 1 - origin) // 9
    memory = bytearray(0x40_0000)
    for k in range(100 * depth):
        at = 0x1000 + 4 * k
        memory[at:at+4] = word(k).to_bytes(4, "big")
    Path(opt("--memory-out")).write_bytes(memory)
    sys.exit(0)
start = int(opt("--retire-from"))
if state_payload is not None:
    assert state_request <= start < fields
    with (root / "deep-calls.jsonl").open("a") as log:
        log.write(json.dumps([state_request, start, fields, fields - state_request]) + "\\n")
log = root / "calls.jsonl"
with log.open("a") as f:
    f.write(json.dumps([fields, start, "--state" in a,
                        hashlib.sha256(Path(opt("--input")).read_bytes()).hexdigest()]) + "\\n")
ordinal = len(log.read_text().splitlines())
record = Path(opt("--retire-record"))
state = Path(opt("--state-out").split("=", 1)[1]) if "--state-out" in a else None
interrupt = root / "interrupt"
if interrupt.exists() and int(interrupt.read_text()) == ordinal:
    interrupt.unlink()
    record.write_bytes(b"partial record")
    state.write_bytes(b"")
    if parent > 1 and os.getppid() == parent:
        os.kill(parent, signal.SIGKILL)
    os._exit(0)
invalid = root / "invalid"
if invalid.exists() and int(invalid.read_text()) == ordinal:
    invalid.unlink()
    record.write_text(json.dumps({"instructions": [[0x80001000, 0, 1]]}))
    state.write_bytes(b"")
    sys.exit(0)
pause = root / "pause"
if pause.exists() and int(pause.read_text()) == ordinal:
    (root / "ready").touch()
    while not (root / "release").exists(): time.sleep(.01)
rows = [[0x80001000 + 4 * k, word(k), 1] for k in range(100 * ((start - origin) // 9 + 1))]
counted = fields - start if state_payload is not None else fields
short = root / "short-span"
if short.exists():
    short.unlink()
    counted -= 1
record.write_text(json.dumps({"format": "pinch64-retire-record", "version": 2,
    "cartridge_sha256": cartridge,
    "from_request": start, "requests": counted, "retired": len(rows), "idle_skipped": 0,
    "instructions": rows, "call_targets": [], "idle": []}))
if state is not None:
    if state_payload is None:
        state.write_bytes(b"state")
    else:
        assert int(opt("--state-out").split("=", 1)[0]) == fields - 1
        out_request, out_scale = fields - 1, expected
        wrong = root / "wrong-state"
        if wrong.exists():
            index, kind = wrong.read_text().split(":")
            if int(index) == ordinal:
                wrong.unlink()
                if kind == "request": out_request -= 1
                if kind == "scale": out_scale = b"render-scale 2"
        covered = b"request " + str(out_request).encode() + b"\\n" + out_scale + b"\\n" + state_payload
        state.write_bytes(b"pinch64-cartridge-state 1\\nsha256 " + hashlib.sha256(covered).hexdigest().encode() + b"\\n" + covered)
extra = root / "extra"
if extra.exists():
    index, name = extra.read_text().split(":")
    if int(index) == ordinal:
        extra.unlink()
        (state.parent / name).write_bytes(b"unexpected worker output")
'''


class CommandLine(unittest.TestCase):
    def make_fake(self, folder):
        fake = folder / "pinch64"
        if not fake.exists():
            fake.write_text(f"#!{sys.executable}\n" + FAKE)
            fake.chmod(0o700)
        return fake

    def command(self, folder, *arguments, script=SCRIPT):
        self.make_fake(folder)
        return [sys.executable, "-I", "-B", str(script), *map(str, arguments)]

    def run_tool(self, folder, *arguments, script=SCRIPT, cwd=None, env=None):
        return subprocess.run(self.command(folder, *arguments, script=script),
                              capture_output=True, text=True, check=False, timeout=60, cwd=cwd, env=env)

    def calls(self, folder):
        log = folder / "calls.jsonl"
        return [json.loads(line) for line in log.read_text().splitlines()] if log.exists() else []

    def common_recipe(self, folder):
        (folder / "private-game.z64").write_bytes(IMAGE)
        (folder / "private-start.script").write_text("2 0x1000 0 0\n")
        return ["--binary", folder / "pinch64", "--fields", "10", "--start-fields", "10",
                "--keep", "100", "--rounds", "7", "--tries", "3", "--last", "3", "--seed", "5",
                "--start-script", folder / "private-start.script"]

    def run_recipe(self, folder, common, work, *flags, script=SCRIPT, cwd=None, env=None):
        return self.run_tool(folder, "run", *common, "--work", work, *flags,
                             folder / "private-game.z64", script=script, cwd=cwd, env=env)

    def wait_unlocked(self, work):
        # SIGKILL of the explorer can leave its child alive for a moment.
        # The child's inherited POSIX lock must be released before resume.
        import fcntl
        with (work / ".run.lock").open("rb") as lock:
            deadline = time.monotonic() + 5
            while True:
                try:
                    fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
                    return
                except BlockingIOError:
                    if time.monotonic() > deadline:
                        self.fail("the interrupted worker did not release its lock")
                    time.sleep(.01)

    def assert_refused(self, done, phrase=None):
        self.assertEqual((done.returncode, done.stdout), (2, ""), done.stderr)
        self.assertNotIn("Traceback", done.stderr)
        self.assertNotIn("private", done.stderr)
        if phrase is not None:
            self.assertIn(phrase, done.stderr)

    def authored_state(self, request, scale="1", cartridge=IMAGE, origin=None):
        """Public stand-in envelope in the exact headless state.rs layout."""
        origin = request if origin is None else origin
        payload = f"authored-deep:{origin}:{hashlib.sha256(cartridge).hexdigest()}".encode()
        covered = f"request {request}\nrender-scale {scale}\n".encode() + payload
        return b"pinch64-cartridge-state 1\nsha256 " + hashlib.sha256(covered).hexdigest().encode() + b"\n" + covered

    @unittest.skipUnless(sys.platform.startswith("linux"), "the stand-in uses a shebang and POSIX signals")
    def test_deep_start_absolute_requests_resume_replay_and_map(self):
        with tempfile.TemporaryDirectory() as path:
            folder = Path(path)
            common = self.common_recipe(folder)
            first = 180
            checkpoint = folder / "private-checkpoint"
            checkpoint.write_bytes(self.authored_state(first))
            (folder / "private-start.script").write_text("182 0x1000 0 0\n")
            full = folder / "full"
            started = self.run_recipe(folder, common, full, "--start-state", checkpoint)
            self.assertEqual((started.returncode, started.stderr), (0, ""))
            manifest = json.loads(started.stdout)
            identity = {"sha256": hashlib.sha256(checkpoint.read_bytes()).hexdigest(),
                        "request": first, "render_scale": 1}
            self.assertEqual((manifest["version"], manifest["start_state"]), (2, identity))
            self.assertEqual(json.loads((full / "recipe.json").read_bytes())["start_state"], identity)
            self.assertNotIn("private", started.stdout)
            self.assertEqual((manifest["fields_run"], manifest["pairs"], manifest["trials"]), (220, 800, 21))
            self.assertEqual(len(manifest["nodes"]), 8)
            self.assertEqual((manifest["nodes"][0]["start"], manifest["nodes"][0]["end"]), (first, first + 9))
            calls = self.calls(folder)
            deep = [json.loads(line) for line in (folder / "deep-calls.jsonl").read_text().splitlines()]
            self.assertEqual(len(calls), 22)
            self.assertEqual(deep[0], [first, first, first + 10, 10])
            self.assertTrue(all(restored == counted >= first and end - restored == duration == 10
                                for restored, counted, end, duration in deep))
            self.assertEqual(sum(call[3] for call in deep), manifest["fields_run"])
            self.assertTrue(all(call[2] for call in calls))
            (folder / "calls.jsonl").unlink()
            (folder / "deep-calls.jsonl").unlink()
            (folder / "interrupt").write_text("7")
            work = folder / "interrupted"
            stopped = self.run_recipe(folder, common, work, "--start-state", checkpoint)
            self.assertEqual(stopped.returncode, -signal.SIGKILL)
            self.wait_unlocked(work)
            copied = folder / "same-state"
            copied.write_bytes(checkpoint.read_bytes())
            resumed = self.run_recipe(folder, common, work, "--start-state", copied, "--resume")
            self.assertEqual((resumed.returncode, resumed.stderr, resumed.stdout), (0, "", started.stdout))
            self.assertEqual(self.calls(folder), calls[:7] + calls[6:])
            self.assertEqual((work / "manifest.json").read_bytes(), (full / "manifest.json").read_bytes())
            self.assertEqual(checkpoint.read_bytes(), copied.read_bytes())
            for node in manifest["nodes"]:
                relative = Path("nodes") / f"{node['id']:04d}"
                for name in ("input.script", "retire.json", "state"):
                    self.assertEqual((work / relative / name).read_bytes(), (full / relative / name).read_bytes())
                self.assertEqual(hashlib.sha256((work / relative / "state").read_bytes()).hexdigest(), node["state_sha256"])
                # Independent replay of each kept script from the original
                # checkpoint, not boot or the explorer's derived state.
                replay = folder / f"replayed-{node['id']}.json"
                record_from = subprocess.run([str(folder / "pinch64"), "cartridge", "run", "--format", "json",
                                              "--render", "--fields", str(node["end"] + 1),
                                              "--input", str(work / relative / "input.script"), "--state", str(checkpoint),
                                              "--retire-from", str(node["start"]), "--retire-record", str(replay),
                                              str(folder / "private-game.z64")], check=False, capture_output=True)
                self.assertEqual(record_from.returncode, 0, record_from.stderr)
                self.assertEqual(hashlib.sha256(replay.read_bytes()).hexdigest(), node["record_sha256"])
            for run, name in ((full, "first"), (work, "resumed")):
                out = folder / f"{name}.z64"
                derived = self.run_tool(folder, "image", "--binary", folder / "pinch64", "--work", run,
                                        "--out", out, folder / "private-game.z64")
                self.assertEqual((derived.returncode, derived.stderr), (0, ""))
                self.assertEqual(json.loads(derived.stdout)["start_state"], identity)
                mapped = subprocess.run([sys.executable, "-I", "-B", str(SCRIPT.with_name("map_build.py")),
                                         "--derived-image", "--no-sweep", "--out", str(out.with_suffix(".toml")), str(out),
                                         *map(str, sorted(run.glob("nodes/*/retire.json")))],
                                        capture_output=True, text=True, check=False, timeout=60)
                self.assertEqual((mapped.returncode, mapped.stderr), (0, ""))
                self.assertEqual(json.loads(mapped.stdout)["functions"]["mapped"], 8)
                if run == full:
                    layout, score = derived.stdout, mapped.stdout
                else:
                    self.assertEqual((derived.stdout, mapped.stdout), (layout, score))
            self.assertEqual((folder / "first.z64").read_bytes(), (folder / "resumed.z64").read_bytes())
            self.assertEqual((folder / "first.toml").read_bytes(), (folder / "resumed.toml").read_bytes())
            # A valid-looking state at the wrong request must not make
            # image replay extra fields before the desired dump.
            (work / "nodes/0000/state").write_bytes(self.authored_state(first + 8, origin=first))
            refused = self.run_tool(folder, "image", "--binary", folder / "pinch64", "--work", work,
                                    "--out", folder / "wrong.z64", folder / "private-game.z64")
            self.assert_refused(refused, "expected request")
            # Same request and matching render scale are insufficient:
            # an otherwise valid different snapshot is not the kept state.
            (work / "nodes/0000/state").write_bytes(self.authored_state(first + 9, origin=first - 1))
            refused = self.run_tool(folder, "image", "--binary", folder / "pinch64", "--work", work,
                                    "--out", folder / "wrong.z64", folder / "private-game.z64")
            self.assert_refused(refused, "state is not the one the manifest names")
            # A manifest with an unknown version must not silently take
            # the boot image path and bypass the deep state checks.
            for version in (2.0, 3, True, None):
                changed = manifest | {"version": version}
                (work / "manifest.json").write_text(json.dumps(changed))
                refused = self.run_tool(folder, "image", "--binary", folder / "pinch64", "--work", work,
                                        "--out", folder / "wrong.z64", folder / "private-game.z64")
                self.assert_refused(refused, "unsupported version")
            self.assertFalse((folder / "wrong.z64").exists())

    @unittest.skipUnless(sys.platform.startswith("linux"), "the stand-in uses a shebang and POSIX signals")
    def test_deep_start_rejects_wrong_snapshot_even_with_valid_retire_span(self):
        with tempfile.TemporaryDirectory() as path:
            folder = Path(path)
            common = self.common_recipe(folder)[:-2]
            checkpoint = folder / "checkpoint"
            checkpoint.write_bytes(self.authored_state(180))
            # Start, kept trial and rejected trial with a zero-exit worker,
            # exact reported retire span, and wrong snapshot request/scale.
            for ordinal, kind in ((1, "request"), (2, "scale"), (3, "request")):
                with self.subTest(ordinal=ordinal, kind=kind):
                    (folder / "calls.jsonl").unlink(missing_ok=True)
                    (folder / "wrong-state").write_text(f"{ordinal}:{kind}")
                    work = folder / f"wrong-{ordinal}"
                    stopped = self.run_recipe(folder, common, work, "--start-state", checkpoint)
                    self.assert_refused(stopped, "expected request" if kind == "request" else "render options")
                    self.assertEqual(len(self.calls(folder)), ordinal)
                    self.assertEqual(json.loads((work / "progress.json").read_bytes())["committed"], ordinal - 1)
                    self.assertEqual(len(list(work.glob("*/*/receipt.json"))), ordinal - 1)
                    self.assertFalse((work / "manifest.json").exists())
                    self.assertFalse(list(work.glob(".pending-*")))
            # A previously committed, internally consistent receipt with
            # wrong state boundary must still refuse on replay, independent
            # of the receipt digest. Simulate this below the last marker.
            (folder / "calls.jsonl").unlink()
            (folder / "interrupt").write_text("3")
            work = folder / "committed-wrong"
            stopped = self.run_recipe(folder, common, work, "--start-state", checkpoint)
            self.assertEqual(stopped.returncode, -signal.SIGKILL)
            self.wait_unlocked(work)
            state = work / "nodes/0000/state"
            state.write_bytes(self.authored_state(188, origin=180))
            receipt = work / "nodes/0000/receipt.json"
            sealed = json.loads(receipt.read_bytes())
            sealed["receipt"]["files"]["state"] = hashlib.sha256(state.read_bytes()).hexdigest()
            sealed["sha256"] = hashlib.sha256(tool["encoded_json"](sealed["receipt"])).hexdigest()
            receipt.write_text(json.dumps(sealed))
            before = self.calls(folder)
            refused = self.run_recipe(folder, common, work, "--start-state", checkpoint, "--resume")
            self.assert_refused(refused, "expected request")
            self.assertEqual(self.calls(folder), before)
            self.assertFalse((work / "manifest.json").exists())

    @unittest.skipUnless(sys.platform.startswith("linux"), "the stand-in uses a shebang")
    def test_deep_start_rejects_invalid_boundary_launch_recipe_and_short_span(self):
        with tempfile.TemporaryDirectory() as path:
            folder = Path(path)
            common = self.common_recipe(folder)
            common = common[:-2]  # no start script: controller rests
            checkpoint = folder / "private-checkpoint"
            valid = self.authored_state(180)
            for name, raw, flags, message in (
                    ("truncated", valid[:-1], (), "start state"),
                    ("header", valid.replace(b"request 180", b"request 181"), (), "start state"),
                    ("scale", self.authored_state(180, "2"), (), "render options"),
                    ("rendered", valid, ("--no-render",), "render options"),
                    ("unrendered", self.authored_state(180, "none"), (), "render options"),
                    ("overflow", self.authored_state(2**32 - 2), (), "request count")):
                with self.subTest(name=name):
                    checkpoint.write_bytes(raw)
                    work = folder / name
                    self.assert_refused(self.run_recipe(folder, common, work, "--start-state", checkpoint, *flags), message)
                    self.assertFalse(work.exists())
                    self.assertEqual(self.calls(folder), [])
            checkpoint.write_bytes(valid)
            script = folder / "absolute.script"
            for text in ("179 0x0000 0 0\n", "190 0x0000 0 0\n"):
                script.write_text(text)
                self.assert_refused(self.run_recipe(folder, common, folder / "bad-script", "--start-state", checkpoint,
                                                     "--start-script", script), "out of order or out of range")
                self.assertFalse((folder / "bad-script").exists())
            # A checksummed envelope cannot prove cartridge/profile match.
            # The worker's restore error is authoritative; no attempt commits.
            checkpoint.write_bytes(self.authored_state(180, cartridge=b"other"))
            other = folder / "wrong-cart"
            self.assert_refused(self.run_recipe(folder, common, other, "--start-state", checkpoint), "status 24")
            self.assertFalse((other / "manifest.json").exists())
            self.assertEqual(json.loads((other / "progress.json").read_bytes())["committed"], 0)
            checkpoint.write_bytes(valid)
            work = folder / "short-span-work"
            (folder / "short-span").touch()
            short = self.run_recipe(folder, common, work, "--start-state", checkpoint, "--rounds", "0")
            self.assert_refused(short, "post-start span")
            self.assertEqual(json.loads((work / "progress.json").read_bytes())["committed"], 0)
            before = self.calls(folder)
            for changed in (None, self.authored_state(181), self.authored_state(180, origin=179)):
                if changed is None:
                    args = ()
                else:
                    checkpoint.write_bytes(changed)
                    args = ("--start-state", checkpoint)
                refused = self.run_recipe(folder, common, work, *args, "--rounds", "0", "--resume")
                self.assert_refused(refused, "recipe does not match")
                self.assertEqual(self.calls(folder), before)
            checkpoint.write_bytes(valid)
            # Never let journal cleanup remove a supplied checkpoint, even
            # an identical copy under an uncommitted staging directory.
            pending = work / ".pending-copy"
            pending.mkdir()
            local_state = pending / "checkpoint"
            local_state.write_bytes(valid)
            self.assert_refused(self.run_recipe(folder, common, work, "--start-state", local_state,
                                                 "--rounds", "0", "--resume"), "outside the disposable")
            self.assertEqual(local_state.read_bytes(), valid)
            local_state.unlink()
            pending.rmdir()
            resumed = self.run_recipe(folder, common, work, "--start-state", checkpoint, "--rounds", "0", "--resume")
            self.assertEqual((resumed.returncode, resumed.stderr), (0, ""))
            result = json.loads(resumed.stdout)
            self.assertEqual((result["fields_run"], result["pairs"], result["trials"]), (10, 100, 0))
            self.assertEqual((work / "nodes/0000/input.script").read_bytes(), b"")
            self.assertEqual(len(self.calls(folder)), len(before) + 1)
            # Matching non-rendered state also works; no hidden render default.
            checkpoint.write_bytes(self.authored_state(180, "none"))
            neutral = self.run_recipe(folder, common, folder / "non-rendered", "--start-state", checkpoint,
                                      "--no-render", "--rounds", "0")
            self.assertEqual((neutral.returncode, neutral.stderr), (0, ""))
            self.assertIsNone(json.loads(neutral.stdout)["start_state"]["render_scale"])
            # Last legal absolute count still runs just two requests. A
            # subsequent choice that exceeds u32 is refused before launch.
            checkpoint.write_bytes(self.authored_state(2**32 - 3))
            final = self.run_recipe(folder, common, folder / "last-legal", "--start-state", checkpoint,
                                    "--start-fields", "2", "--rounds", "0")
            self.assertEqual((final.returncode, final.stderr), (0, ""))
            self.assertEqual(json.loads(final.stdout)["fields_run"], 2)
            self.assertEqual(self.calls(folder)[-1][:3], [2**32 - 1, 2**32 - 3, True])
            before = len(self.calls(folder))
            overflow = folder / "trial-overflow"
            self.assert_refused(self.run_recipe(folder, common, overflow, "--start-state", checkpoint,
                                                 "--start-fields", "2", "--rounds", "1"), "request count")
            self.assertEqual(len(self.calls(folder)), before + 1)
            self.assertEqual(json.loads((overflow / "progress.json").read_bytes())["committed"], 1)
            self.assertFalse((overflow / "manifest.json").exists())

    @unittest.skipUnless(sys.platform.startswith("linux"), "the stand-in uses a shebang and POSIX signals")
    def test_cli_killed_exploration_retries_only_the_inflight_attempt(self):
        with tempfile.TemporaryDirectory() as path:
            folder = Path(path)
            common = self.common_recipe(folder)
            full = folder / "full"
            done = self.run_recipe(folder, common, full)
            self.assertEqual((done.returncode, done.stderr), (0, ""))
            expected = (full / "manifest.json").read_bytes()
            calls = self.calls(folder)
            self.assertEqual(len(calls), 22)
            self.assertEqual((len(list((full / "nodes").iterdir())), len(list((full / "trials").iterdir()))), (8, 14))
            for ordinal in (1, 3, 6, 22):
                with self.subTest(ordinal=ordinal):
                    (folder / "calls.jsonl").unlink()
                    (folder / "interrupt").write_text(str(ordinal))
                    work = folder / f"interrupted-{ordinal}"
                    stopped = self.run_recipe(folder, common, work)
                    self.assertEqual(stopped.returncode, -signal.SIGKILL)
                    self.assertFalse((work / "manifest.json").exists())
                    self.assertEqual(self.calls(folder), calls[:ordinal])
                    self.assertTrue(list(work.glob(".pending-*")))
                    self.wait_unlocked(work)
                    resumed = self.run_recipe(folder, common, work, "--resume")
                    self.assertEqual((resumed.returncode, resumed.stderr), (0, ""))
                    self.assertEqual(resumed.stdout, done.stdout)
                    self.assertEqual((work / "manifest.json").read_bytes(), expected)
                    self.assertEqual(self.calls(folder), calls[:ordinal] + calls[ordinal - 1:])
                    self.assertFalse(list(work.glob(".pending-*")))
                    for record in full.glob("nodes/*/retire.json"):
                        self.assertEqual((work / record.relative_to(full)).read_bytes(), record.read_bytes())
                    for script in full.glob("trials/*/input.script"):
                        self.assertEqual((work / script.relative_to(full)).read_bytes(), script.read_bytes())
                    again = self.run_recipe(folder, common, work, "--resume")
                    self.assertEqual((again.returncode, again.stdout, again.stderr), (0, done.stdout, ""))
                    self.assertEqual(self.calls(folder), calls[:ordinal] + calls[ordinal - 1:])
            # The completed manifest still drives the image entry point.
            for work, out in ((full, folder / "first.z64"), (work, folder / "resumed.z64")):
                made = self.run_tool(folder, "image", "--binary", folder / "pinch64", "--work", work,
                                     "--out", out, folder / "private-game.z64")
                self.assertEqual((made.returncode, made.stderr), (0, ""))
                if work == full:
                    layout = made.stdout
                else:
                    self.assertEqual(made.stdout, layout)
            self.assertEqual((folder / "first.z64").read_bytes(), (folder / "resumed.z64").read_bytes())
            # Run the actual scorer's map-building recipe on each resulting
            # image and kept record set, not only the explorer itself.
            for source, work in ((folder / "first.z64", full), (folder / "resumed.z64", work)):
                out = source.with_suffix(".toml")
                mapped = subprocess.run([sys.executable, "-I", "-B", str(SCRIPT.with_name("map_build.py")),
                                         "--derived-image", "--no-sweep", "--out", str(out), str(source),
                                         *map(str, sorted(work.glob("nodes/*/retire.json")))],
                                        capture_output=True, text=True, check=False, timeout=60)
                self.assertEqual((mapped.returncode, mapped.stderr), (0, ""))
                self.assertGreater(json.loads(mapped.stdout)["functions"]["mapped"], 0)
                if work == full:
                    map_summary = mapped.stdout
                else:
                    self.assertEqual(mapped.stdout, map_summary)
            self.assertEqual((folder / "first.toml").read_bytes(), (folder / "resumed.toml").read_bytes())
            before = self.calls(folder)
            self.assertEqual(self.run_recipe(folder, common, work, "--resume").stdout, done.stdout)
            self.assertEqual(self.calls(folder), before)

    @unittest.skipUnless(sys.platform.startswith("linux"), "the stand-in uses a shebang and POSIX signals")
    def test_cli_resume_rejects_recipe_changes_and_corrupt_commits_before_running(self):
        with tempfile.TemporaryDirectory() as path:
            folder = Path(path)
            common = self.common_recipe(folder)
            stopped = folder / "private-work"
            (folder / "interrupt").write_text("7")
            self.assertEqual(self.run_recipe(folder, common, stopped).returncode, -signal.SIGKILL)
            self.wait_unlocked(stopped)
            before = self.calls(folder)
            # Every changed option must refuse before a new guest invocation.
            for flags in (("--seed", "6"), ("--rounds", "8"), ("--tries", "2"), ("--fields", "11"),
                          ("--start-fields", "11"), ("--keep", "101"), ("--last", "2"), ("--no-render",),
                          ("--expansion-pak",)):
                self.assert_refused(self.run_recipe(folder, common, stopped, "--resume", *flags), "recipe does not match")
            for source, replacement in ((folder / "private-game.z64", IMAGE[:-1] + b"x"),
                                        (folder / "private-start.script", b"2 0x1000 0 0 \n"),
                                        (folder / "pinch64", (folder / "pinch64").read_bytes() + b"\n# changed build\n")):
                original = source.read_bytes()
                source.write_bytes(replacement)
                self.assert_refused(self.run_recipe(folder, common, stopped, "--resume"), "recipe does not match")
                source.write_bytes(original)
            copied = folder / "other-tool"
            copied.mkdir()
            for name in ("explore.py", "derived_image.py", "route_compare.py"):
                shutil.copyfile(SCRIPT.with_name(name), copied / name)
            with (copied / "explore.py").open("a") as source:
                source.write("\n# changed tool identity\n")
            self.assert_refused(self.run_recipe(folder, common, stopped, "--resume", script=copied / "explore.py"),
                                "recipe does not match")
            old = folder / "old"
            old.mkdir()
            self.assert_refused(self.run_recipe(folder, common, old, "--resume"), "no recipe")

            def change_json(work, name, transform):
                file = work / name
                value = json.loads(file.read_bytes())
                transform(value)
                file.write_text(json.dumps(value))

            def reseal(work, name, transform):
                def change(value):
                    transform(value["receipt"])
                    value["sha256"] = hashlib.sha256(tool["encoded_json"](value["receipt"])).hexdigest()
                change_json(work, name, change)

            cases = {
                "record": lambda w: (w / "nodes/0001/retire.json").write_bytes(b'{"instructions": []}'),
                "snapshot": lambda w: (w / "nodes/0001/state").write_bytes(b"other"),
                "missing-state": lambda w: (w / "nodes/0001/state").unlink(),
                "rejected-script": lambda w: (w / "trials/00002/input.script").write_text("0 0x0000 0 0\n"),
                "partial-receipt": lambda w: (w / "nodes/0001/receipt.json").write_bytes(b"{"),
                "missing-receipt": lambda w: (w / "trials/00002/receipt.json").unlink(),
                "wrong-parent": lambda w: reseal(w, "nodes/0001/receipt.json", lambda v: v.update(parent=8)),
                "wrong-coverage": lambda w: reseal(w, "nodes/0001/receipt.json", lambda v: v.update(new=101)),
                "missing-middle": lambda w: shutil.rmtree(w / "nodes/0001"),
                "duplicate": lambda w: shutil.copytree(w / "trials/00002", w / "trials/99999"),
                "progress": lambda w: (w / "progress.json").unlink(),
                "python": lambda w: change_json(w, "recipe.json", lambda v: v.update(python="0.0.0")),
                "oversized-recipe": lambda w: (w / "recipe.json").write_bytes(b" " * (64 * 1024 + 1)),
                "duplicate-progress-key": lambda w: (w / "progress.json").write_bytes(
                    b'{"committed":0,' + (w / "progress.json").read_bytes().lstrip()[1:]),
                "premature-manifest": lambda w: (w / "manifest.json").write_text("{}"),
            }
            # Choose the actual tail name from the last committed receipt.
            tail = next(p.parent.relative_to(stopped) for p in stopped.glob("*/*/receipt.json")
                        if json.loads(p.read_bytes())["receipt"]["attempt"] == 5)
            cases["missing-tail"] = lambda w: shutil.rmtree(w / tail)
            for name, change in cases.items():
                with self.subTest(name=name):
                    work = folder / f"corrupt-{name}"
                    shutil.copytree(stopped, work)
                    change(work)
                    self.assert_refused(self.run_recipe(folder, common, work, "--resume"))
                    self.assertEqual(self.calls(folder), before)
            self.assertEqual(self.calls(folder), before)
            # Nothing attempted in the original has been rewritten or lost.
            good = self.run_recipe(folder, common, stopped, "--resume")
            self.assertEqual((good.returncode, good.stderr), (0, ""))
            self.assertEqual(len(self.calls(folder)), 23)
            self.assertEqual(len(json.loads(good.stdout)["nodes"]), 8)
            after = self.calls(folder)
            (stopped / "manifest.json").write_text("{}")
            self.assert_refused(self.run_recipe(folder, common, stopped, "--resume"), "completed manifest")
            self.assertEqual(self.calls(folder), after)

    @unittest.skipUnless(sys.platform.startswith("linux"), "the stand-in uses a shebang")
    def test_cli_incomplete_success_and_concurrent_writer(self):
        with tempfile.TemporaryDirectory() as path:
            folder = Path(path)
            common = self.common_recipe(folder)
            work = folder / "private-work"
            (folder / "invalid").write_text("2")
            self.assert_refused(self.run_recipe(folder, common, work), "missing or incomplete files")
            self.assertEqual(len(self.calls(folder)), 2)
            self.assertEqual(json.loads((work / "progress.json").read_bytes())["committed"], 1)
            # Pause the new worker before it finishes the retry. A second
            # run/resume must not get past the lock or rerun any attempt.
            (folder / "pause").write_text("3")
            command = self.command(folder, "run", *common, "--work", work, "--resume", folder / "private-game.z64")
            player = subprocess.Popen(command, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
            try:
                deadline = time.monotonic() + 5
                while not (folder / "ready").exists():
                    self.assertIsNone(player.poll())
                    self.assertLess(time.monotonic(), deadline)
                    time.sleep(.01)
                self.assert_refused(self.run_recipe(folder, common, work, "--resume"), "another run")
                self.assertEqual(len(self.calls(folder)), 3)
                # Dead explorer, live child: it still holds the run lock.
                player.kill()
                player.wait(timeout=5)
                self.assert_refused(self.run_recipe(folder, common, work, "--resume"), "another run")
                self.assertEqual(len(self.calls(folder)), 3)
            finally:
                (folder / "release").touch()
                if player.poll() is None:
                    player.kill()
                player.communicate(timeout=5)
                self.wait_unlocked(work)
            resumed = self.run_recipe(folder, common, work, "--resume")
            self.assertEqual((resumed.returncode, resumed.stderr), (0, ""))
            self.assertEqual(len(self.calls(folder)), 24)
            self.assertFalse(list(work.glob(".pending-*")))

    @unittest.skipUnless(sys.platform.startswith("linux"), "the stand-in uses executable shebangs")
    def test_binary_name_search_and_explicit_local_path_agree_for_run_and_image(self):
        with tempfile.TemporaryDirectory() as path:
            folder = Path(path)
            common = self.common_recipe(folder)
            local, searched = folder / "local", folder / "path-bin"
            local.mkdir()
            searched.mkdir()
            local_binary, path_binary = self.make_fake(local), self.make_fake(searched)
            local_binary.write_text(f"#!{sys.executable}\nfrom pathlib import Path\n"
                                    "Path(__file__).with_name('local-used').touch()\n" + FAKE)
            env = os.environ | {"PATH": str(searched) + os.pathsep + os.environ.get("PATH", "")}
            path_work = folder / "bare-work"
            common[1] = "pinch64"
            done = self.run_recipe(folder, common, path_work, "--rounds", "1", "--tries", "1", cwd=local, env=env)
            self.assertEqual((done.returncode, done.stderr), (0, ""))
            self.assertEqual(len(self.calls(searched)), 2)
            self.assertFalse((local / "local-used").exists())
            recipe = json.loads((path_work / "recipe.json").read_bytes())
            self.assertEqual(recipe["binary_sha256"], hashlib.sha256(path_binary.read_bytes()).hexdigest())
            made = self.run_tool(folder, "image", "--binary", "pinch64", "--work", path_work,
                                 "--out", folder / "bare.z64", folder / "private-game.z64", cwd=local, env=env)
            self.assertEqual((made.returncode, made.stderr), (0, ""))
            self.assertFalse((local / "local-used").exists())
            # Changing the PATH search changes the resolved executable, so
            # it must not resume the earlier work even if the name matches.
            other_env = env | {"PATH": str(local) + os.pathsep + env["PATH"]}
            self.assert_refused(self.run_recipe(folder, common, path_work, "--rounds", "1", "--tries", "1",
                                                 "--resume", cwd=local, env=other_env), "recipe does not match")
            self.assertFalse((local / "local-used").exists())
            self.assertEqual(len(self.calls(searched)), 2)
            # Preserve the distinction between a bare name and ./name.
            common[1] = "./pinch64"
            local_work = folder / "explicit-work"
            explicit = self.run_recipe(folder, common, local_work, "--rounds", "1", "--tries", "1", cwd=local, env=env)
            self.assertEqual((explicit.returncode, explicit.stderr), (0, ""))
            self.assertTrue((local / "local-used").exists())
            recipe = json.loads((local_work / "recipe.json").read_bytes())
            self.assertEqual(recipe["binary_sha256"], hashlib.sha256(local_binary.read_bytes()).hexdigest())
            (local / "local-used").unlink()
            explicit_image = self.run_tool(folder, "image", "--binary", "./pinch64", "--work", local_work,
                                           "--out", folder / "explicit.z64", folder / "private-game.z64", cwd=local, env=env)
            self.assertEqual((explicit_image.returncode, explicit_image.stderr), (0, ""))
            self.assertTrue((local / "local-used").exists())
            self.assertEqual(explicit_image.stdout, made.stdout)

    @unittest.skipUnless(sys.platform.startswith("linux"), "the stand-in is a script with a shebang")
    def test_zero_exit_worker_with_extra_output_does_not_commit(self):
        with tempfile.TemporaryDirectory() as path:
            folder = Path(path)
            common = self.common_recipe(folder)
            # Start, kept trial and rejected trial, including a filename
            # that image may create only after the exploration is complete.
            for ordinal, extra in ((1, "receipt.json"), (2, "memory-400000.bin"), (3, "unexpected")):
                with self.subTest(ordinal=ordinal, extra=extra):
                    (folder / "calls.jsonl").unlink(missing_ok=True)
                    (folder / "extra").write_text(f"{ordinal}:{extra}")
                    work = folder / f"extra-{ordinal}"
                    failed = self.run_recipe(folder, common, work)
                    self.assert_refused(failed, "missing or unexpected files")
                    self.assertEqual(len(self.calls(folder)), ordinal)
                    self.assertEqual(json.loads((work / "progress.json").read_bytes())["committed"], ordinal - 1)
                    self.assertFalse((work / "manifest.json").exists())
                    self.assertFalse(list(work.glob(".pending-*")))
                    self.assertEqual(len(list(work.glob("*/*/receipt.json"))), ordinal - 1)
                    resumed = self.run_recipe(folder, common, work, "--resume")
                    self.assertEqual((resumed.returncode, resumed.stderr), (0, ""))
                    self.assertEqual(len(self.calls(folder)), 23)
                    self.assertEqual(self.calls(folder)[ordinal - 1], self.calls(folder)[ordinal])
                    self.assertEqual(self.run_recipe(folder, common, work, "--resume").stdout, resumed.stdout)
                    self.assertEqual(len(self.calls(folder)), 23)

    @unittest.skipUnless(sys.platform.startswith("linux"), "the stand-in is a script with a shebang")
    def test_runs_write_a_manifest_and_print_no_path(self):
        with tempfile.TemporaryDirectory() as folder:
            folder = Path(folder)
            (folder / "private-game.z64").write_bytes(IMAGE)
            common = ["--binary", folder / "pinch64", "--fields", "10", "--start-fields", "10",
                      "--keep", "100", "--rounds", "4", "--last", "1", "--seed", "3"]
            done = self.run_tool(folder, "run", *common, "--work", folder / "private-work",
                                 folder / "private-game.z64")
            self.assertEqual((done.returncode, done.stderr), (0, ""))
            printed = json.loads(done.stdout)
            self.assertEqual((printed["format"], printed["version"]), ("pinch64-explore", 1))
            self.assertEqual(printed["image_sha256"], hashlib.sha256(IMAGE).hexdigest())
            self.assertEqual(len(printed["nodes"]), 5)
            self.assertEqual(printed["options"]["launch"], ["--render"])
            self.assertNotIn("private", done.stdout)
            self.assertEqual(json.loads((folder / "private-work" / "manifest.json").read_text()),
                             printed)
            # The work directory must be new, and a failed run leaves no
            # manifest behind.
            again = self.run_tool(folder, "run", *common, "--work", folder / "private-work",
                                  folder / "private-game.z64")
            self.assertEqual((again.returncode, again.stdout), (2, ""))
            self.assertIn("it must be new", again.stderr)
            (folder / "bad.script").write_text("0 0x0000 0 0 0\n")
            bad = self.run_tool(folder, "run", *common, "--work", folder / "w2",
                                "--start-script", folder / "bad.script", folder / "private-game.z64")
            self.assertEqual((bad.returncode, bad.stdout), (2, ""))
            self.assertIn("a start script line", bad.stderr)
            self.assertFalse((folder / "w2").exists())
            # A `pinch64` run that fails ends the exploration, and the
            # launch options reach `pinch64`: the stand-in fails with an
            # Expansion Pak and without a renderer.
            for flag, status in (("--expansion-pak", 1), ("--no-render", 3)):
                failed = self.run_tool(folder, "run", *common, flag, "--work", folder / "w5",
                                       folder / "private-game.z64")
                self.assertEqual((failed.returncode, failed.stdout), (2, ""), flag)
                self.assertEqual(failed.stderr, f"a pinch64 run ended with status {status}\n")
                self.assertFalse((folder / "w5" / "manifest.json").exists())
                again = self.run_tool(folder, "run", *common, "--work", folder / "w5",
                                      folder / "private-game.z64")
                self.assertIn("it must be new", again.stderr)
                (folder / "w5").rename(folder / f"w5{flag}")
            # An existing output is refused as a refusal, not a traceback.
            for arguments in (("script", "--out", folder / "private-game.z64", "--fields", "60",
                               "0:36:1:1000"),
                              ("image", "--binary", folder / "pinch64", "--work",
                               folder / "private-work", "--out", folder / "private-game.z64",
                               folder / "private-game.z64")):
                kept = self.run_tool(folder, *arguments)
                self.assertEqual((kept.returncode, kept.stdout), (2, ""), arguments[0])
                self.assertNotIn("Traceback", kept.stderr)
                self.assertNotIn("private", kept.stderr)
            self.assertEqual((folder / "private-game.z64").read_bytes(), IMAGE)
            for value in ("-1", "1.5", "x", ""):
                usage = self.run_tool(folder, "run", *common[:-1], value, "--work", folder / "w3",
                                      folder / "private-game.z64")
                self.assertEqual((usage.returncode, usage.stdout), (2, ""), value)
            made = self.run_tool(folder, "script", "--out", folder / "private.script",
                                 "--fields", "60", "0:36:2:1000", "18:36:2:8000")
            self.assertEqual((made.returncode, made.stderr), (0, ""))
            text = (folder / "private.script").read_text()
            self.assertEqual(text.splitlines()[:3], ["0 0x1000 0 0", "3 0x0000 0 0", "18 0x8000 0 0"])
            self.assertEqual(json.loads(made.stdout), {
                "format": "pinch64-explore", "version": 1, "lines": 8,
                "script_sha256": hashlib.sha256(text.encode()).hexdigest()})
            for press in ("0:36:2", "0:36:2:0", "0:0:2:1000", "0:36:2:xyz", "0:1:2:1000"):
                refused = self.run_tool(folder, "script", "--out", folder / "no.script",
                                        "--fields", "60", press)
                self.assertEqual((refused.returncode, refused.stdout), (2, ""), press)
            self.assertFalse((folder / "no.script").exists())
            other = self.run_tool(folder, "image", "--binary", folder / "pinch64", "--work",
                                  folder / "w4", "--out", folder / "d.z64",
                                  folder / "private-game.z64")
            self.assertEqual((other.returncode, other.stdout), (2, ""))
            self.assertIn("no manifest of a completed run", other.stderr)
            self.assertNotIn("private", other.stderr)


if __name__ == "__main__":
    unittest.main()
