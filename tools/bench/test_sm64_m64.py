# SPDX-License-Identifier: GPL-3.0-or-later
"""Independent vectors for the optional opening probe. No game or movie needed."""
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
        args = SimpleNamespace(movie=None, seed=self.save("seed", report()), write=None,
                               replay=self.save("positive", positive),
                               control=self.save("negative", negative))
        with patch.object(probe, "opening", return_value=SAMPLES):
            return probe.probe(args)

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
        args = SimpleNamespace(movie=None, seed=self.save("seed", report()), write=dest)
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

    def test_incomplete_evidence(self):
        for changes in ({"halt": {}}, {"requested_fields": 140}, {"cartridge_sha256": "wrong"},
                        {"save": {}}, {"paks": []}, {"renderer": None}):
            with self.subTest(changes=changes), self.assertRaises(ValueError):
                probe.observations(dict(report(), **changes))
        for poll in (dict(guest_ticks=1, bytes=list(ZERO)), dict(count=1, guest_ticks=1, bytes=[0]),
                     dict(count=3, guest_ticks=2, bytes=list(ZERO),
                          first=dict(guest_ticks=1, bytes=list(ZERO)))):
            run = report()
            run["fields"][0]["polls"][0] = poll
            with self.assertRaises(ValueError):
                probe.observations(run)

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
