# SPDX-License-Identifier: GPL-3.0-or-later
"""Independent vectors for the optional SM64 checks. No game or movie needed."""
from copy import deepcopy
import hashlib
import importlib.util
import json
from pathlib import Path
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch


spec = importlib.util.spec_from_file_location("sm64_m64", Path(__file__).with_name("sm64_m64.py"))
probe = importlib.util.module_from_spec(spec)
spec.loader.exec_module(probe)
replay = probe.replay

ZERO = bytes(4)
START = b"\x10\0\0\0"
SAMPLES = [ZERO] * 117 + [START] + [ZERO] * 18 + [b"\x80\x01\x80\x7f"]
COUNTS = [2] + [1] * 115 + [0] + [1] * 20
SCRIPT = (f"program {probe.GAME}\nstart boot\n116 0x1000 0 0\n118 0x0000 0 0\n"
          "136 0x8001 -128 127\nend 137\n").encode()
CONTROL = (f"program {probe.GAME}\nstart boot\n136 0x8001 -128 127\nend 137\n").encode()


def sha(data):
    return hashlib.sha256(data).hexdigest()


def report(content=None):
    offered = [ZERO] * 137
    source = {"source": "default"}
    if content:
        source = {"source": "script", "script_sha256": sha(content)}
        offered[136] = b"\x80\x01\x80\x7f"
        if content == SCRIPT:
            offered[116:118] = [START, START]
    fields = []
    for i, (state, count) in enumerate(zip(offered, COUNTS)):
        end = (i + 1) * 10
        poll = dict(count=count, guest_ticks=end, bytes=list(state)) if count else None
        if count == 2:
            poll["first"] = dict(guest_ticks=end - 1, bytes=list(state))
        fields.append(dict(index=i + 1, ticks=end, outcome="field", polls=[poll, None, None, None]))
    return dict(format="pinch64-cartridge-run", version=2, halt=None, renderer="test",
                cartridge_sha256=probe.GAME, expansion_pak=False, fields=fields,
                save=dict(kind="eeprom", bytes=512, initial_sha256=sha(b"\xff" * 512)),
                requested_fields=137, input=source,
                input_sha256=sha(b"".join(b"\x01" + s + bytes(15) for s in offered)))


class OpeningTest(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)

    def save(self, name, value):
        path = self.root / name
        path.write_text(json.dumps(value), encoding="utf-8")
        return path

    def check(self, positive, negative):
        args = SimpleNamespace(movie=None, run=None, seed=self.save("seed", report()), write=None,
                               replay=self.save("positive", positive),
                               control=self.save("negative", negative))
        with patch.object(probe, "opening", return_value=SAMPLES):
            return probe.probe(args)

    def test_read_order_is_separate_from_offers_and_timing(self):
        # The first double consumes two zeroes. Request 116 offers Start
        # before the first actual read of that value at 117.
        poll = (f"poll-input-v1\nprogram {probe.GAME}\nstart boot\n117 0x1000 0 0\n"
                "118 0x0000 0 0\n136 0x8001 -128 127\nend 137\n").encode()
        run = report(SCRIPT)
        run["input"] = dict(source="poll_script", script_sha256=sha(poll), consumed=137, error=None)

        def check(value):
            return replay.delivered(value, replay.observations(value, probe.boot()), SAMPLES,
                                    probe.boot(), {117: "start_request"})

        result = check(run)
        self.assertEqual(result["start_request"], 117)
        self.assertEqual(result["received_sha256"], sha(b"".join(SAMPLES)))
        self.assertNotEqual(result["received_sha256"], run["input_sha256"])
        shifted = deepcopy(run)
        fields = shifted["fields"]
        fields[116]["polls"][0] = dict(count=1, guest_ticks=1170, bytes=list(START))
        fields[117]["polls"][0] = None
        shifted["input_sha256"] = sha(b"".join(
            b"\x01" + state + bytes(15) for state in [ZERO] * 116 + [START, ZERO] + SAMPLES[118:]))
        self.assertEqual(check(shifted)["received_sha256"], result["received_sha256"])
        with self.assertRaisesRegex(ValueError, "request 116"):
            replay.compare_fields(run, shifted, 137)

        for change in (dict(consumed=136), dict(error="refused"), dict(script_sha256="wrong")):
            with self.assertRaises(ValueError):
                check(dict(run, input=dict(run["input"], **change)))
        with self.assertRaisesRegex(ValueError, "offered"):
            check(dict(run, input_sha256="wrong"))
        # The extra read in a neutral stretch shifts Start one sample early.
        shifted = deepcopy(run)
        shifted["fields"][100]["polls"][0].update(
            count=2, first=dict(guest_ticks=1009, bytes=list(ZERO)))
        with self.assertRaisesRegex(ValueError, "request 115: .*sample 117"):
            check(shifted)
        run["fields"][0]["polls"][0]["first"]["bytes"][0] = 1
        with self.assertRaisesRegex(ValueError, "request 0: .*sample 0"):
            check(run)

    def test_incomplete_reads_and_ambiguous_order(self):
        for edit in ("missing", "partial", "tied", "omitted first"):
            run = report(SCRIPT)
            first = run["fields"][0]
            poll = first["polls"][0]
            if edit == "missing":
                del first["polls"]
            elif edit == "partial":
                poll["first"]["bytes"].pop()
            elif edit == "tied":
                poll["first"]["guest_ticks"] = poll["guest_ticks"]
            else:
                del poll["first"]
            with self.assertRaises(ValueError):
                replay.delivered(run, replay.observations(run, probe.boot()), SAMPLES,
                                 probe.boot(), {})

    def test_neutral_stretch_can_hide_two_different_timing_regressions(self):
        # Authored example with the historical discrepancy indices. Both
        # consume 174 words. The early tick change precedes a missing poll.
        a = b"\x80\0\0\0"
        samples = [ZERO] * 117 + [START] + [ZERO] * 17 + [a] + [ZERO] * 39
        script = (f"poll-input-v1\nprogram {probe.GAME}\nstart boot\n"
                  "117 0x1000 0 0\n118 0x0000 0 0\n135 0x8000 0 0\n136 0x0000 0 0\nend 175\n")
        offered = [ZERO] * 640
        offered[117:482] = [START] * 365
        offered[499] = a
        original, shifted = report(), report()
        for run in (original, shifted):
            fields = []
            for i in range(640):
                poll = None
                if i < 117 or 481 <= i <= 537:
                    poll = dict(count=1, guest_ticks=i * 10 + 5, bytes=list(offered[i]))
                fields.append(dict(index=i + 1, ticks=i * 10 + 10, outcome="field",
                                   polls=[poll, None, None, None]))
            run.update(requested_fields=640, fields=fields,
                       input=dict(source="poll_script", consumed=174, error=None,
                                  script_sha256=sha(script.encode())),
                       input_sha256=sha(b"".join(b"\1" + w + bytes(15) for w in offered)))
        fields = shifted["fields"]
        fields[483]["polls"][0]["guest_ticks"] += 1
        fields[519]["polls"][0] = None
        fields[538]["polls"][0] = dict(count=1, guest_ticks=5385, bytes=list(ZERO))
        for run in (original, shifted):
            actual = replay.observations(run, probe.boot())
            result = replay.delivered(run, actual, samples, probe.boot(), {})
            self.assertEqual(result["received_sha256"], sha(b"".join(samples[:174])))
        with self.assertRaisesRegex(ValueError, "request 483: changed polls"):
            replay.compare_fields(original, shifted, 640)
        fields[483]["polls"][0]["guest_ticks"] -= 1
        with self.assertRaisesRegex(ValueError, "request 519: changed polls"):
            replay.compare_fields(original, shifted, 640)

    def test_matching_images_or_stale_output_do_not_qualify_control(self):
        a, b = report(SCRIPT), report(CONTROL)
        image = self.root / "final.ppm"
        image.write_bytes(b"P6\n1 1\n255\nabc")
        for run in (a, b):
            run["scanout_written"] = True
            run["fields"][-1]["scanout"] = dict(
                capture_stage="renderer_scanout", width=1, height=1, rgb_sha256=sha(b"abc"))
            self.assertEqual(replay.final_image(run, image), sha(b"abc"))
        with self.assertRaisesRegex(ValueError, "inconclusive"):
            replay.check_control(a, b, 117)
        b["fields"][-1]["scanout"]["rgb_sha256"] = sha(b"xyz")
        replay.check_control(a, b, 117)
        with self.assertRaisesRegex(ValueError, "image differs"):
            replay.final_image(b, image)
        b["fields"][117]["polls"][0]["guest_ticks"] -= 1
        with self.assertRaisesRegex(ValueError, "matched timing"):
            replay.check_control(a, b, 117)
        a["fields"][-1]["scanout"] = None
        with self.assertRaisesRegex(ValueError, "missing final"):
            replay.final_image(a, image)

    def test_pin_includes_tail(self):
        path = self.root / "movie"
        raw = bytearray(562892)
        raw[1024:1028] = b"\x80\x00\xff\x7f"
        with patch.object(probe, "MOVIE", sha(raw)):
            path.write_bytes(raw)
            self.assertEqual(probe.opening(path), [b"\x80\x00\xff\x7f"] + [ZERO] * 2047)
            raw[-1] = 1
            path.write_bytes(raw)
            with self.assertRaises(ValueError):
                probe.opening(path)

    def test_proposal_holds_then_consumes_start_and_never_overwrites(self):
        dest = self.root / "scripts"
        args = SimpleNamespace(movie=None, run=None, seed=self.save("seed", report()), write=dest)
        with patch.object(probe, "opening", return_value=SAMPLES):
            self.assertEqual(probe.probe(args)["start_request"], 117)
            self.assertEqual((dest / "opening.txt").read_bytes(), SCRIPT)
            self.assertEqual((dest / "without-start.txt").read_bytes(), CONTROL)
            with self.assertRaises(FileExistsError):
                probe.probe(args)
        self.assertEqual(probe.script([ZERO], True),
                         f"program {probe.GAME}\nstart boot expansion-pak\nend 1\n".encode())

    def test_unrepresentable_windows(self):
        for counts in ([1] * 117, [1] * 116 + [2], [1] * 117 + [2], COUNTS + [0]):
            with self.subTest(counts=counts[-2:]), self.assertRaises(ValueError):
                probe.project(SAMPLES, counts)

    def test_duplicate_json_keys_are_ambiguous(self):
        path = self.root / "duplicate"
        path.write_text('{"polls": null, "polls": []}', encoding="ascii")
        with self.assertRaisesRegex(ValueError, "duplicate"):
            replay.load_run(path, probe.boot())

    def test_incomplete_evidence(self):
        for changes in ({"halt": {}}, {"requested_fields": 140}, {"cartridge_sha256": "wrong"},
                        {"save": {}}, {"paks": []}, {"renderer": None}):
            with self.subTest(changes=changes), self.assertRaises(ValueError):
                replay.observations(dict(report(), **changes), probe.boot())
        for poll in (dict(guest_ticks=1, bytes=list(ZERO)), dict(count=1, guest_ticks=1, bytes=[0]),
                     dict(count=3, guest_ticks=2, bytes=list(ZERO),
                          first=dict(guest_ticks=1, bytes=list(ZERO)))):
            run = report()
            run["fields"][0]["polls"][0] = poll
            with self.assertRaises(ValueError):
                replay.observations(run, probe.boot())

    def test_control_may_diverge_after_press(self):
        negative = report(CONTROL)
        negative["fields"][118]["polls"][0] = None
        result = self.check(report(SCRIPT), negative)
        self.assertEqual(result["result"], "input_and_control_match_only")

    def test_script_digest_offered_digest_and_replies_are_distinct_checks(self):
        for change in ({"input": report(CONTROL)["input"]}, {"input_sha256": "bad"},
                       {"expansion_pak": True}):
            with self.subTest(change=change), self.assertRaises(ValueError):
                self.check(dict(report(SCRIPT), **change), report(CONTROL))
        positive = report(SCRIPT)
        positive["fields"][0]["polls"][0]["first"]["bytes"][0] = 1
        with self.assertRaisesRegex(ValueError, "request 0: controller"):
            self.check(positive, report(CONTROL))

    def test_shifted_poll_and_false_control(self):
        positive = report(SCRIPT)
        positive["fields"][116]["polls"][0] = dict(count=1, guest_ticks=1170, bytes=list(START))
        positive["fields"][117]["polls"][0] = None
        with self.assertRaisesRegex(ValueError, "request 116: expected 0"):
            self.check(positive, report(CONTROL))
        negative = report(CONTROL)
        negative["fields"][117]["polls"][0]["guest_ticks"] -= 1
        with self.assertRaisesRegex(ValueError, "request 117: control"):
            self.check(report(SCRIPT), negative)
        negative["fields"][117]["polls"][0]["bytes"] = list(START)
        with self.assertRaisesRegex(ValueError, "request 117: controller"):
            self.check(report(SCRIPT), negative)


class CastleTest(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.rom = self.root / "game"
        self.rom.write_bytes(b"test")
        game = patch.object(probe, "GAME", sha(b"test"))
        game.start()
        self.addCleanup(game.stop)
        self.samples = [ZERO] * 2048
        self.samples[117] = START
        self.samples[135] = b"\x80\0\0\0"
        self.samples[1610:1613] = [b"\0\0\x01\x02", b"\x80\x01\x80\x7f", b"\x10\x02\x7f\xff"]
        self.samples[-1] = b"\x40\0\xfe\xfe"
        self.control = self.samples.copy()
        self.control[1611:1613] = [b"\x80\x01\0\0", b"\x10\x02\0\0"]
        self.control[-1] = b"\x40\0\0\0"

    def simulate(self, command, *, stdout, stderr, timeout):
        self.assertEqual(command[command.index("--fields") + 1], "3840")
        script = command[command.index("--poll-input") + 1]
        image = command[command.index("--scanout") + 1]
        centered = image.stem in ("control", "control-repeat")
        words = self.control if centered else self.samples
        change = ("1611 0x8001 0 0\n1612 0x1002 0 0\n" if centered else
                  "1611 0x8001 -128 127\n1612 0x1002 127 -1\n")
        tail = "0 0" if centered else "-2 -2"
        expected = (f"poll-input-v1\nprogram {sha(b'test')}\nstart boot\n"
                    "117 0x1000 0 0\n118 0x0000 0 0\n135 0x8000 0 0\n136 0x0000 0 0\n"
                    f"1610 0x0000 1 2\n{change}1613 0x0000 0 0\n2047 0x4000 {tail}\nend 2048\n")
        self.assertEqual(script.read_bytes(), expected.encode())
        # One double, then 1,609 singles. Hold the next offer through
        # request 3,514, then read every other request for 163 reads.
        offered = words[:1] + words[2:1611] + [words[1611]] * 1905
        offered += [word for word in words[1612:1774] for _ in range(2)] + [words[1774]]
        run = report()
        run["save"].update(busy=False, changed=False, final_sha256=sha(b"\xff" * 512))
        run.update(requested_fields=3840, fields=[], scanout_written=True, save_written=False,
                   state_digest=sha(b"state"), audio=dict(frames=0, incomplete=False, pcm_sha256=sha(b"")),
                   eeprom_activity=dict(reads_busy=0, writes_busy=0, writes_accepted=0),
                   input=dict(source="poll_script", consumed=1774, error=None,
                              script_sha256=sha(script.read_bytes())),
                   input_sha256=sha(b"".join(b"\x01" + w + bytes(15) for w in offered)))
        for i, word in enumerate(offered):
            end = (i + 1) * 10
            poll = None
            if i < 1610 or (i >= 3514 and i % 2 == 0):
                tick = end - int(centered and i > 3514)
                poll = dict(count=1, bytes=list(word), guest_ticks=tick)
                if i == 0:
                    poll.update(count=2, first=dict(bytes=list(ZERO), guest_ticks=9))
            rgb = b"abc" if centered or i < 3584 else b"xyz"
            shot = dict(capture_stage="renderer_scanout", width=1, height=1, rgb_sha256=sha(rgb))
            run["fields"].append(dict(index=i + 1, ticks=end, outcome="field",
                                      polls=[poll, None, None, None], scanout=shot, audio=None))
        image.write_bytes(b"P6\n1 1\n255\n" + rgb)
        self.edit(image.stem, run)
        stdout.write(json.dumps(run).encode())
        return SimpleNamespace(returncode=0)

    def trial(self, name, edit=lambda label, run: None, baseline=None):
        self.edit = edit
        args = SimpleNamespace(movie=None, run=[self.root / "exe", self.rom, self.root / name],
                               castle=True, baseline=baseline)
        with patch.object(probe, "opening", return_value=self.samples), \
                patch.object(replay.subprocess, "run", self.simulate):
            return probe.probe(args)

    def test_castle_pair_and_frozen_comparison(self):
        result = self.trial("base")
        self.assertEqual(result["result"], "inspect_scenes_privately")
        self.assertEqual(result["first_changed_scanout"], 3584)
        runs = result["runs"]
        for name, words in (("positive", self.samples), ("control", self.control)):
            repeat = "repeat" if name == "positive" else "control-repeat"
            for case in (name, repeat):
                self.assertEqual(runs[case]["stick_request"], 3514)
                self.assertEqual(runs[case]["received_sha256"], sha(b"".join(words[:1774])))
        base = self.root / "base"
        prior = json.loads((base / "control.json").read_bytes())
        prior["fields"][3516]["polls"][0]["guest_ticks"] -= 1
        (base / "control.json").write_text(json.dumps(prior))
        with self.assertRaisesRegex(ValueError, "request 3516: changed polls"):
            self.trial("candidate", baseline=base)

    def test_incorrect_reply_despite_matching_offers(self):
        def wrong_button(label, run):
            if label == "control":
                run["fields"][3516]["polls"][0]["bytes"][0] = 0
        with self.assertRaisesRegex(ValueError, "request 3516: .*sample 1612"):
            self.trial("bad", wrong_button)

    def test_missing_last_neutral_read_with_consistent_position(self):
        def short(label, run):
            run["fields"][3838]["polls"][0] = None
            run["input"]["consumed"] -= 1
        with self.assertRaisesRegex(ValueError, "expected 1774 reads, observed 1773"):
            self.trial("short", short)

    def test_changed_timing_scanout_and_control_repeat(self):
        def shift(label, run):
            if label == "control":
                run["fields"][3514]["polls"][0]["guest_ticks"] -= 1

        def early(label, run):
            if label == "positive":
                run["fields"][3583]["scanout"]["rgb_sha256"] = sha(b"xyz")

        def missing(label, run):
            run["fields"][3584]["scanout"] = None

        def late(label, run):
            run["fields"][3584]["scanout"]["rgb_sha256"] = sha(b"abc")

        def drift(label, run):
            if label == "control-repeat":
                run["fields"][3516]["polls"][0]["guest_ticks"] -= 1

        for change, request in ((shift, 3514), (early, 3583), (missing, 3584), (late, 3584),
                                (drift, 3516)):
            with self.subTest(change=change.__name__), self.assertRaisesRegex(
                    ValueError, f"request {request}"):
                self.trial(change.__name__, change)
