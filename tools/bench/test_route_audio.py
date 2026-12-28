# SPDX-License-Identifier: GPL-3.0-or-later
"""Hand-counted stereo frame totals for route_audio.py."""
import json
from pathlib import Path
import runpy
import subprocess
import sys
import tempfile
import unittest

SCRIPT = Path(__file__).with_name("route_audio.py")
tool = runpy.run_path(str(SCRIPT))
Refusal = tool["Refusal"]
ALIGN = "private-play"
ROUTE = "ab" * 32
PROGRAM = "cd" * 32
PCM = "ef" * 32


def batch(frames):
    if not frames:
        return None
    segment = {"frames": frames, "clock_hz": 48_681_818, "clocks_per_sample": 1521}
    return {**segment, "segments": [segment], "incomplete": False, "pcm_sha256": PCM}


def report(counts=(400, 600), *, boot=(20, 50), tail=(80,)):
    # The last boot row is the picture's onset. Confirmation on the next
    # row must not move the alignment or discard that row's audio.
    all_counts = boot + counts + tail
    rows = [{"index": i, "ticks": i * 1_562_500, "outcome": "field", "audio": batch(n),
             "scanout": {"width": 320, "height": 240, "capture_stage": "renderer_scanout",
                         "rgb_sha256": "a" * 64}}
            for i, n in enumerate(all_counts, 1)]
    first = len(boot) - 1
    action = {"kind": "wait", "name": ALIGN, "armed_request": 0, "status": "matched",
              "request": first, "last_request": first + 1, "ticks": rows[first]["ticks"],
              "distance": 0}
    return {
        "format": "pinch64-cartridge-run", "version": 2, "cartridge_sha256": PROGRAM,
        "input": {"source": "route", "route_sha256": ROUTE},
        "renderer": "device", "expansion_pak": False, "halt": None, "save": None,
        "requested_fields": 100, "fields": rows,
        "audio": {"frames": sum(all_counts), "incomplete": False, "pcm_sha256": PCM},
        "route": {"sha256": ROUTE, "grid": "32x24", "status": "completed", "actions": [action]},
    }


def compare(candidate, reference=None, *, skip=0, fields=2, align=ALIGN):
    return tool["compare"](report() if reference is None else reference, candidate,
                           align, skip, fields)


class Audio(unittest.TestCase):
    def test_inclusive_one_percent_of_reference_in_both_directions(self):
        for n, expected in [(0, "fail"), (989, "fail"), (990, "pass"), (1010, "pass"),
                            (1011, "fail")]:
            with self.subTest(n=n):
                result = compare(report((0, n)))
                self.assertEqual(result["verdict"], expected)
                self.assertEqual(result["reference_frames"], 1000)
                self.assertEqual(result["candidate_frames"], n)
                self.assertEqual(result["difference"], n - 1000)
        # 10/990 exceeds 1% even though 10/1000 passes.
        self.assertEqual(compare(report(), report((990, 0)))["verdict"], "fail")
        self.assertEqual(compare(report((0, 9999)), report((0, 9900)))["verdict"], "pass")
        self.assertEqual(compare(report((0, 9999)), report((0, 9899)))["verdict"], "fail")

    def test_first_match_skips_and_tail_are_local_to_each_run(self):
        reference = report((900, 125, 0, 275), tail=())
        candidate = report((40, 300, 100, 0), boot=(0, 2600, 80, 1200), tail=(800, 800))
        candidate["fields"][0].update(outcome="no_field", scanout=None)
        self.assertEqual(compare(candidate, reference, skip=1, fields=3), {
            "format": "pinch64-route-audio", "version": 1, "verdict": "pass",
            "skip": 1, "fields": 3, "reference_frames": 400, "candidate_frames": 400,
            "difference": 0, "timing": "unknown"})
        self.assertEqual(compare(candidate, reference, fields=1)["difference"], -860)
        self.assertEqual(compare(candidate, reference, skip=2, fields=2)["difference"], -175)

    def test_equal_whole_run_totals_cannot_conceal_a_shortfall(self):
        self.assertEqual(compare(report((400, 580), tail=(100,)))["verdict"], "fail")

    def test_rate_change_and_different_digests_do_not_change_the_frame_count(self):
        run = report()
        audio = run["fields"][2]["audio"]
        audio["segments"] = [{**audio["segments"][0], "frames": 35, "clocks_per_sample": 2208},
                             {**audio["segments"][0], "frames": 365}]
        audio["pcm_sha256"] = run["audio"]["pcm_sha256"] = "a" * 64
        self.assertEqual(compare(run)["candidate_frames"], 1000)

    def test_no_reference_or_insufficient_evidence(self):
        with self.assertRaisesRegex(Refusal, "no reference"):
            compare(report((0, 0)), report((0, 0)))
        for options in ({"align": "missing"}, {"skip": 2}, {"skip": -1}, {"skip": True},
                        {"fields": 0}, {"fields": 2**32}, {"fields": 1.0}):
            with self.subTest(options=options), self.assertRaises(Refusal):
                compare(report(), **options)
        with self.assertRaisesRegex(Refusal, "candidate"):
            compare(report((400,), tail=()))
        for at in (2, 3, 4):
            run = report()
            run["fields"][at].update(outcome="no_field", scanout=None)
            with self.subTest(at=at), self.assertRaises(Refusal):
                compare(run, skip=1)

    def test_incomplete_capture_outside_the_span_does_not_enter_the_measure(self):
        run = report(boot=(65_534, 0))
        run["fields"][0]["audio"]["incomplete"] = run["audio"]["incomplete"] = True
        self.assertEqual(compare(run)["verdict"], "pass")
        run = report((65_534, 0))
        run["fields"][2]["audio"]["incomplete"] = run["audio"]["incomplete"] = True
        with self.assertRaisesRegex(Refusal, "incomplete"):
            compare(run)

    def test_missing_bad_or_contradictory_captures(self):
        for target, changes in [
            ("summary", [{"frames": 1000}, {"incomplete": True}, {"pcm_sha256": "bad"}]),
            ("audio", [{"frames": 401}, {"frames": 400.0}, {"segments": []}, {"segments": [1]},
                       {"incomplete": 0}, {"clock_hz": 0}, {"clocks_per_sample": 1522}]),
            ("segment", [{"frames": True}, {"frames": 0}, {"frames": -1}, {"frames": 399},
                         {"clocks_per_sample": 0x4001}, {"clock_hz": 48_681_818.0}]),
        ]:
            for change in changes:
                run = report()
                audio = run["fields"][2]["audio"]
                {"summary": run["audio"], "audio": audio,
                 "segment": audio["segments"][0]}[target].update(change)
                with self.subTest(target=target, change=change), self.assertRaises(Refusal):
                    compare(run)
        for at in (0, 2, -1):
            run = report()
            del run["fields"][at]["audio"]
            with self.assertRaises(Refusal):
                compare(run)
        with self.assertRaises(Refusal):
            compare(report((65_535, 1)))

    def test_alignment_identity_setup_and_timeline(self):
        for target, changes in [
            ("run", [{"version": 1}, {"cartridge_sha256": "f" * 64}, {"halt": {}},
                     {"expansion_pak": True}, {"expansion_pak": 0}, {"renderer": "other"},
                     {"render_scale": 0}, {"save": {"kind": "sram"}}, {"requested_fields": 4}]),
            ("route", [{"grid": "8x8"}, {"status": "interrupted"}]),
            ("match", [{"armed_request": 1}, {"ticks": 42}, {"last_request": 5},
                       {"kind": "mark"}]),
            ("hold", [{"scanout": None}, {"index": 4}, {"ticks": 1}]),
        ]:
            for change in changes:
                run = report()
                route = run["route"]
                {"run": run, "route": route, "match": route["actions"][0],
                 "hold": run["fields"][2]}[target].update(change)
                with self.subTest(target=target, change=change), self.assertRaises(Refusal):
                    compare(run)
        run = report()
        run["route"]["sha256"] = run["input"]["route_sha256"] = "0" * 64
        with self.assertRaisesRegex(Refusal, "route files"):
            compare(run)

    def test_explicit_timing_label_applies_to_the_reference_only(self):
        coarse = dict(report(), timing_contract="coarse")
        exact = dict(report(), timing_contract="exact")
        self.assertEqual(compare(coarse, exact)["verdict"], "pass")
        for label in ("coarse", None, True):
            with self.subTest(label=label), self.assertRaisesRegex(Refusal, "timing"):
                compare(exact, dict(report(), timing_contract=label))
        # An early --fast report could carry the renderer's "exact" label.
        with self.assertRaisesRegex(Refusal, "timing"):
            compare(exact, dict(exact, engine="fast"))

    def test_inconsistent_holds_and_impossible_other_matches(self):
        run = report()
        run["route"]["actions"][0]["last_request"] = 1
        with self.assertRaisesRegex(Refusal, "hold"):
            compare(run)
        for request, last, ticks in [(3, 3, 6_250_001), (3, 5, 6_250_000), (5, 5, 9_375_000)]:
            run = report()
            run["route"]["actions"].append({
                "kind": "mark", "name": "other", "armed_request": 3, "status": "matched",
                "request": request, "last_request": last, "ticks": ticks, "distance": 0})
            with self.subTest(request=request, last=last), self.assertRaises(Refusal):
                compare(run, run)

    def test_cli_only_prints_counts_or_a_private_safe_error(self):
        with tempfile.TemporaryDirectory() as folder:
            exact, candidate = (Path(folder) / name for name in ("secret-one", "secret-two"))
            exact.write_text(json.dumps(report()))
            for doc, fields, code in [
                (json.dumps(report()), "2", 0), (json.dumps(report((400, 611))), "2", 1),
                (json.dumps(report()), "02", 2), ('{"audio":0,' + exact.read_text()[1:], "2", 2),
                (json.dumps(report()), "4", 2), (None, "2", 2),
            ]:
                if doc is None:
                    candidate.unlink()
                else:
                    candidate.write_text(doc)
                out = subprocess.run([sys.executable, "-I", "-B", str(SCRIPT),
                                      "--align", ALIGN, "--fields", fields, str(exact), str(candidate)],
                                     text=True, capture_output=True, check=False)
                self.assertEqual(out.returncode, code, out.stderr)
                for value in (ALIGN, str(folder), "secret-", ROUTE, PROGRAM, PCM):
                    self.assertNotIn(value, out.stderr + out.stdout)
                if code == 2:
                    self.assertFalse(out.stdout)
                else:
                    self.assertEqual(json.loads(out.stdout)["verdict"], "fail" if code else "pass")


if __name__ == "__main__":
    unittest.main()
