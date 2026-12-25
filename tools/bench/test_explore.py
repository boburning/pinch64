# SPDX-License-Identifier: GPL-3.0-or-later
"""explore.py against a stand-in for `pinch64` whose records are known by rule."""
import hashlib
import json
import math
from pathlib import Path
import random
import runpy
import subprocess
import sys
import tempfile
import unittest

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
        # was not kept keeps its script alone.
        kept = [f"nodes/{n:04d}/{name}" for n in range(len(nodes))
                for name in ("input.script", "retire.json", "state")]
        self.assertEqual([name for name in files if name.startswith("nodes/")], kept)
        self.assertEqual(len(files), len(kept) + 12 - (len(nodes) - 1))
        self.assertTrue(all(name.endswith("input.script") for name in files
                            if name.startswith("trials/")))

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


FAKE = '''import json, sys
from pathlib import Path
a = sys.argv[1:]
assert a[:4] == ["cartridge", "run", "--format", "json"], a
def opt(name): return a[a.index(name) + 1]
if "--expansion-pak" in a: sys.exit(1)
if "--render" not in a: sys.exit(3)
start = int(opt("--retire-from"))
Path(opt("--retire-record")).write_text(json.dumps(
    {"instructions": [[0x80001000 + 4 * k, k, 1] for k in range(100 * (start // 9 + 1))]}))
Path(opt("--state-out").split("=", 1)[1]).write_bytes(b"state")
'''


class CommandLine(unittest.TestCase):
    def run_tool(self, folder, *arguments):
        fake = folder / "pinch64"
        fake.write_text(f"#!{sys.executable}\n" + FAKE)
        fake.chmod(0o700)
        return subprocess.run([sys.executable, "-I", "-B", str(SCRIPT), *map(str, arguments)],
                              capture_output=True, text=True, check=False)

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
