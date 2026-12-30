# SPDX-License-Identifier: GPL-3.0-or-later
"""Private builder inputs, word selection and fixed-record comparisons."""
import copy
import hashlib
import json
import os
from pathlib import Path
import runpy
import subprocess
import sys
import tempfile
import unittest

HERE = Path(__file__).resolve().parent
builder = runpy.run_path(str(HERE / "test_map_build.py"))
tool = runpy.run_path(str(HERE / "map_fallback.py"))
Refusal = tool["Refusal"]
BASE, ROM = 0x8000_1000, 0x1000


def function(i):
    # Distinct constant sequences with a return and its slot.
    return [0x2402_0000 + i, 0x2443_0000 + i, 0x2464_0000 + i, 0x2485_0000 + i,
            0x24A6_0000 + i, 0x24C7_0000 + i, 0x03E0_0008, 0x24E8_0000 + i]


def ran(i):
    return [(BASE + i * 256 + n * 4, w) for n, w in enumerate(function(i))]


def sha(data):
    return hashlib.sha256(data).hexdigest()


def encoded(value):
    return json.dumps(value).encode()


IMAGE = builder["image_of"](*[(ROM + i * 256, function(i)) for i in range(3)])
SEED = builder["record"](IMAGE, ran(0))
FIRST = builder["build"]([SEED], IMAGE, swept=False)[0]
PLAN = "".join(f"{BASE + i * 256:08x} " + ",".join(f"{w:08x}" for w in function(i)) + "\n"
               for i in range(3)).encode().splitlines(keepends=True)
INPUTS = {"rom_sha256": sha(IMAGE), "runtime_sha256": "f" * 64,
          "derived_image_sha256": None, "map_sha256": sha(FIRST.encode()),
          "plan_sha256": sha(PLAN[0])}


def capture(i=1, *, inputs=INPUTS, loss=0):
    words = [[BASE, function(0)[0], 2, 5, 0]]  # a mapped slow path
    if i is not None:
        words.extend([pc, w, 3, 0, 1] for pc, w in ran(i))
    pairs = len(words) - 1
    counts = {"compiled": 20, "by_word": 1, "interpreted": 2 + pairs * 3 + loss,
              "stepped_inside": 5, "stepped_outside": pairs}
    last = {"at": {"retired": 27 + pairs * 4 + loss, "faults": 1},
            "event_tick": None, "ticks": 1200}
    report = {"rom_sha256": inputs["rom_sha256"], "state_digest": "c" * 64,
              "timing": {"name": "fast", "version": 4, "costs": {
                  "slice_ticks": 3072, "burst_instruction_ticks": 1,
                  "line_fill_ticks": 44, "rsp_half_ticks": 3}},
              "drawing_percent": 100, "takeover_ticks": 100,
              "fields": [{"at": {"retired": 1, "faults": 0}, "event_tick": 149,
                          "ticks": 150}, last],
              "cpu": {"time": 1200, "gpr": [0] * 32}, "rsp": {"compiled": 0, "interpreted": 0}}
    data = {"format": "pinch64-native-fallback", "version": 1, "inputs": inputs,
            "interval": {"takeover_ticks": 100, "requests": 2, "events": 1,
                         "last": last, "state_digest": "c" * 64},
            "timing": report["timing"], "drawing_percent": 100, "limit": len(words),
            "words": words, "share": counts, "observations_complete": not loss,
            "dropped": [loss, 0, 0], "unknown": [0] * 3, "unrepresentable": [0] * 3,
            "call_targets": [], "idle_ticks": 302, "idle_budget": 10}
    receipt = {"inputs": inputs, "pairs": len(words), "observations_complete": not loss,
               "sha256": sha(encoded(data))}
    return copy.deepcopy(data), copy.deepcopy({"report": report, "share": counts,
                                               "fallback": receipt, "thread_cpu_ns": None})


class Read(unittest.TestCase):
    def check(self, data, run, raw=None):
        raw = encoded(data) if raw is None else raw
        # Refresh only the outer digest, so the test reaches the structural checks.
        run["fallback"]["sha256"] = sha(raw)
        expected = {k: v for k, v in INPUTS.items() if k != "runtime_sha256"}
        return tool["observation"](raw, run, expected)

    def test_rehashed_corruption(self):
        data, run = capture()
        self.assertEqual(self.check(data, run), data)
        words = data["words"]
        for change in [
            {"version": True}, {"format": "pinch64-retire-record"}, {"more": 1},
            {"words": words[:-1]}, {"words": words[::-1]}, {"words": words + words[-1:]},
            {"limit": len(words) - 1}, {"limit": 262145}, {"limit": 0},
            {"idle_ticks": 9}, {"idle_ticks": 1101}, {"idle_budget": -1}, {"unknown": [0, 0]},
            {"unrepresentable": [True, 0, 0]}, {"dropped": [2**64, 0, 0]},
            {"call_targets": [words[0][:2]]}, {"observations_complete": 1},
            {"share": data["share"] | {"by_word": True}},
            {"inputs": INPUTS | {"runtime_sha256": "1" * 64}},
            {"timing": data["timing"] | {"version": True}}, {"drawing_percent": 99},
            *({"interval": data["interval"] | {key: value}} for key, value in [
                ("requests", 1), ("events", 2), ("takeover_ticks", 101),
                ("last", run["report"]["fields"][0]), ("state_digest", "a" * 64)]),
        ]:
            with self.subTest(change=change), self.assertRaises(Refusal):
                self.check(data | change, run)
        for row in [[BASE + 1, 0, 2, 5, 0], [BASE, -1, 2, 5, 0], [BASE, 0, 5, 2, 0],
                    [BASE, 0, 2, 5, False], [BASE, 0, 0, 0, 0], [BASE, 0, 2, 5],
                    [BASE, 0, 2.0, 5, 0], [BASE, 0, 2**64, 5, 0]]:
            with self.subTest(row=row), self.assertRaises(Refusal):
                self.check(data | {"words": [row, *words[1:]]}, run)
        for raw in (b'{"version":1,' + encoded(data)[1:], encoded(data)[:-1], b'\xff'):
            with self.assertRaises(Refusal):
                self.check(data, run, raw)

    def test_path_losses_and_an_unverifiable_mapping(self):
        data, run = capture(loss=3)
        data["limit"] += 1
        with self.assertRaises(Refusal):
            self.check(data, run)
        data["unknown"], data["unrepresentable"], data["dropped"] = (
            [1, 0, 0], [2, 0, 0], [0, 0, 0])
        observed = self.check(data, run)
        section = {"delta": ROM - BASE, "relocs": {BASE: "R_MIPS_32"},
                   "functions": [(BASE, BASE + 32)]}
        _, step = tool["selection"](observed, [section], IMAGE)
        self.assertTrue(step["partial"])
        self.assertEqual(step["paths"]["unknown"]["interpreted"], 1)
        self.assertEqual(step["paths"]["unrepresentable"]["interpreted"], 2)
        self.assertEqual(step["paths"]["unresolved"]["stepped_inside"], 5)
        with self.assertRaises(Refusal):
            tool["selection"](capture(None)[0], [section], IMAGE)

    def test_bad_share_and_costs_even_if_both_agree(self):
        for key, n in (("by_word", 21), ("compiled", 21), ("compiled", 20.0)):
            data, run = capture()
            data["share"][key] = run["share"][key] = n
            with self.assertRaises(Refusal):
                self.check(data, run)
        data, run = capture()
        for v in (data, run["report"]):
            v["timing"]["costs"]["line_fill_ticks"] = 45
        with self.assertRaises(ValueError):
            self.check(data, run)

    def test_scoring_keeps_per_pair_losses_and_interior_calls(self):
        pc = BASE
        a, b = 0x3C08_1234, 0x3C08_5678
        rows = {"instructions": [(pc, a, 7), (pc, b, 7), (pc + 4, 8, 9)],
                "target_pairs": set()}
        image = b"".join(w.to_bytes(4, "big") for w in [a, 8, b, 8])
        first = [{"delta": -pc, "functions": [(pc, pc + 8)], "relocs": {}}]
        second = [{"delta": 8 - pc, "functions": [(pc, pc + 8)],
                   "relocs": {pc: "R_MIPS_HI16"}}]
        score = tool["change"](rows, first, second, image)
        self.assertEqual(score["before"], {"exact": 16, "masked": 0})
        self.assertEqual(score["after"], {"exact": 16, "masked": 7})
        self.assertEqual(score["lost"], {"exact": 7, "masked": 0})
        self.assertEqual(score["gained"], {"exact": 7, "masked": 7})
        rows["target_pairs"].add((pc + 4, 8))
        self.assertEqual(tool["change"](rows, first, second, image)["after"],
                         {"exact": 0, "masked": 0})

    def test_overlays_and_native_build_boundaries(self):
        hi, other = 0x3C08_1234, 0x3C09_1234
        image = hi.to_bytes(4, "big") + other.to_bytes(4, "big")
        first, second = ({"delta": d - BASE, "relocs": {}} for d in (0, 4))
        a = BASE, BASE + 4, 0, 0
        b = BASE, BASE + 4, 1, 0

        def match(word, spans=(a,), kind=None):
            first["relocs"] = {BASE: kind} if kind else {}
            return tool["membership"](BASE, word, spans, [first, second], image)

        self.assertEqual(match(hi, ()), "unmapped")
        self.assertEqual(match(other), "new_variant")
        self.assertEqual(match(other, (a, b)), "mapped_built")
        self.assertEqual(match(hi + 1, kind="R_MIPS_HI16"), "mapped_built")
        self.assertEqual(match(other, kind="R_MIPS_HI16"), "new_variant")
        self.assertEqual(match(hi + 1, kind="R_MIPS_26"), "new_variant")
        self.assertEqual(match(hi, kind="R_MIPS_32"), "unresolved")
        self.assertEqual(match(other, (a, b), "R_MIPS_32"), "mapped_built")
        self.assertEqual(match(hi, [(BASE, BASE + 12, 0, 0)]), "unresolved")
        for pc, size, want in [(0x9FFF_FFFC, 4, "mapped_built"), (0x9FFF_FFFC, 8, "mapped_unbuilt"),
                               (0xA000_0000, 4, "mapped_unbuilt"), (0xBFFF_FFFC, 8, "mapped_unbuilt"),
                               (0xC000_0000, 4, "mapped_built"), (0x1000, 4, "mapped_built"),
                               (0x7FFF_FFFC, 4, "mapped_built"), (0x7FFF_FFFC, 8, "mapped_unbuilt")]:
            first["delta"] = -pc
            self.assertEqual(tool["membership"](pc, hi, [(pc, pc + size, 0, 0)], [first], image),
                             want)


class Command(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory(prefix="private-map-")
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)
        self.image = self.put("cartridge", IMAGE)
        self.seed = self.put("seed", SEED)
        self.out = self.root / "rebuilt.toml"

    def put(self, name, value):
        path = self.root / name
        path.write_bytes(value if isinstance(value, bytes) else encoded(value))
        return path

    def args(self, data, run, name="first"):
        return ["--fallback-record", self.put(name + "-words", data), self.put(name + "-run", run)]

    def invoke(self, *args, bad=False):
        result = subprocess.run([sys.executable, "-I", "-B", HERE / "map_build.py",
                                 "--no-sweep", "--out", self.out, self.image, self.seed, *args],
                                check=False, capture_output=True, umask=0)
        self.assertNotIn(os.fsencode(self.root), result.stderr + result.stdout)
        self.assertNotIn(b"Traceback", result.stderr)
        self.assertEqual(result.returncode, 2 if bad else 0, result.stderr)
        if bad:
            self.assertEqual(result.stdout, b"")
            self.assertNotIn(INPUTS["map_sha256"].encode(), result.stderr)
            return result.stderr
        return json.loads(result.stdout)["fallback"]

    def test_partial_record_stays_partial_without_fabricating_calls(self):
        data, run = capture(loss=90)
        args = self.args(data, run)
        outcome = self.invoke(*args)
        self.assertIsNone(outcome["holdout"])
        step, = outcome["steps"]
        self.assertTrue(step["partial"])
        self.assertEqual(step["paths"]["dropped"]["interpreted"], 90)
        self.assertEqual(step["paths"]["mapped_built"],
                         {"interpreted": 2, "stepped_inside": 5, "stepped_outside": 0})
        self.assertEqual(step["observed"]["gained"], {"exact": 32, "masked": 0})
        self.assertEqual(step["observed"]["retired"], 39)
        self.assertEqual(step["selected_pairs"], 8)
        self.assertEqual(builder["functions"](self.out.read_text()), [
            (ROM, BASE, [(0, 8, "inferred", "retired"), (64, 72, "inferred", "retired")])])
        if os.name == "posix":
            self.assertEqual(self.out.stat().st_mode & 0o777, 0o600)
        original = self.out.read_bytes()
        self.invoke(*args, bad=True)
        self.assertEqual(self.out.read_bytes(), original)
        with self.assertRaises(builder["Refusal"]):
            builder["tool"]["read_records"]([data], sha(IMAGE), False)
        with self.assertRaises(Refusal):
            tool["share"]["record_of"](data)

    def test_no_work_only_when_known(self):
        self.invoke(*self.args(*capture(None, loss=1)), bad=True)
        self.assertFalse(self.out.exists())
        for empty in (False, True):
            data, run = capture(None)
            if empty:
                data["words"] = []
                data["share"].update(compiled=27, interpreted=0, stepped_inside=0)
                run["share"] = data["share"]
                run["fallback"].update(pairs=0, sha256=sha(encoded(data)))
            result = self.invoke(*self.args(data, run))
            self.assertEqual(result["steps"][0]["selected_pairs"], 0)
            self.assertEqual(self.out.read_bytes(), FIRST.encode())
            self.out.unlink()

    def test_file_and_trusted_run_must_agree_on_the_actual_recipe(self):
        data, run = capture()
        for key in ("plan_sha256", "map_sha256", "rom_sha256", "derived_image_sha256",
                    "runtime_sha256"):
            # Alter both copies to test the local reconstruction or required identity.
            value = "" if key == "runtime_sha256" else "3" * 64
            bad = capture(inputs=INPUTS | {key: value})
            self.invoke(*self.args(*bad), bad=True)
        for wrong in [run | {"fallback": {}}, run | {"report": False},
                      run | {"fallback": run["fallback"] | {"pairs": True}}]:
            self.invoke(*self.args(data, wrong), bad=True)
        self.invoke(*self.args(encoded(data) + b" ", run), bad=True)
        self.invoke(*self.args(data, run), "--derived-image", bad=True)
        wrong = SEED | {"cartridge_sha256": "7" * 64}
        self.invoke(*self.args(data, run), "--holdout", self.put("other", wrong), bad=True)
        self.seed.write_bytes(encoded(builder["record"](IMAGE, ran(2))))
        self.invoke(*self.args(data, run), bad=True)
        self.assertFalse(self.out.exists())

    @unittest.skipUnless(os.name == "posix", "POSIX path length")
    def test_oversized_destination_is_a_private_refusal(self):
        self.out = self.root / ("private-name-" + "x" * 4096)
        self.assertIn(b"could not create the map file", self.invoke(*self.args(*capture()), bad=True))

    def test_limits_and_private_destination(self):
        data, run = capture()
        args = self.args(data, run)
        original = encoded(data)
        with args[1].open("wb") as out:
            out.truncate(32 * 1024 * 1024 + 1)
        self.assertIn(b"larger than", self.invoke(*args, bad=True))
        args[1].write_bytes(original)
        if os.name == "posix":
            self.out.symlink_to(self.root / "missing")
            self.invoke(*args, bad=True)
            self.assertTrue(self.out.is_symlink())
            self.assertFalse(self.out.exists())

    def test_derived_image_and_ordered_rebuild(self):
        # A separate derived image must match the exact bytes the user named.
        image = IMAGE + bytes(16)
        self.image.write_bytes(image)
        inputs = INPUTS | {"derived_image_sha256": sha(image)}
        args = ["--derived-image", *self.args(*capture(inputs=inputs))]
        second = builder["build"]([SEED, builder["record"](IMAGE, ran(1))], image,
                                  derived=True, swept=False)[0]
        next_inputs = inputs | {"map_sha256": sha(second.encode()),
                                "plan_sha256": sha(b"".join(PLAN[:2]))}
        newer = self.args(*capture(2, inputs=next_inputs), "next")
        self.invoke("--derived-image", *newer, *args[1:], bad=True)
        self.image.write_bytes(image + bytes(4))
        self.invoke(*args, bad=True)
        self.image.write_bytes(image)
        mixed = self.args(*capture(2, inputs=next_inputs | {"runtime_sha256": "e" * 64}), "mixed")
        self.invoke(*args, *mixed, bad=True)
        self.assertFalse(self.out.exists())
        fixed = self.put("fixed", builder["record"](IMAGE, ran(0) + ran(1) + ran(2)))
        outcome = self.invoke(*args, *newer, "--holdout", fixed)
        self.assertEqual([s["selected_pairs"] for s in outcome["steps"]], [8, 8])
        self.assertEqual(outcome["holdout"]["gained"], {"exact": 16, "masked": 0})
        self.assertEqual(outcome["holdout"]["after"], {"exact": 24, "masked": 0})


if __name__ == "__main__":
    unittest.main()
