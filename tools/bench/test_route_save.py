# SPDX-License-Identifier: GPL-3.0-or-later
"""Ordinary save, replay and cold-boot controls for route_save.py."""
from copy import deepcopy
import hashlib
import json
from pathlib import Path
import runpy
import subprocess
import sys
import tempfile
import unittest

SCRIPT = Path(__file__).with_name("route_save.py")
tool = runpy.run_path(str(SCRIPT))
Refusal = tool["Refusal"]
START, END, RESUME = "private-first", "private-last", "private-return"
GAME, PLAY, SCRIPT_ID, RETURN, INPUT, STATE = (c * 64 for c in "123456")
INITIAL, PRIOR, EARNED, LATER = (hashlib.sha256(c * 512).hexdigest() for c in (b"A", b"B", b"C", b"D"))


def save(initial, final):
    return {"kind": "eeprom", "bytes": 512, "initial_sha256": initial, "final_sha256": final,
            "changed": final != initial, "busy": False}


def row(i, colour):
    return {"index": i + 1, "outcome": "field", "ticks": (i + 1) * 100,
            "scanout": {"width": 320, "height": 240, "capture_stage": "renderer_scanout",
                        "rgb_sha256": colour * 64}}


def mark(name, request):
    return {"name": name, "kind": "mark", "armed_request": 0, "status": "matched",
            "request": request, "last_request": request + 1, "ticks": (request + 1) * 100,
            "distance": 0, "best": {"request": request, "distance": 0}}


def route(digest, colours, actions):
    return {
        "format": "pinch64-cartridge-run", "version": 2, "cartridge_sha256": GAME,
        "renderer": "device", "expansion_pak": False, "halt": None, "state_digest": STATE,
        "requested_fields": 12, "fields": [row(i, c) for i, c in enumerate(colours)],
        "input": {"source": "route", "route_sha256": digest},
        "route": {"sha256": digest, "grid": "32x24", "status": "completed", "actions": actions},
        "timing_contract": "exact", "save_written": False,
    }


def reports(*, prior=PRIOR, earned=EARNED, control_hit=False, reload_hit=True):
    # Two held matches in reverse file order. The prefix ends at picture
    # onset. A startup write and a further write after the span do not count.
    play = route(PLAY, "abbaccd", [mark(END, 4), mark(START, 1)])
    play["save"] = save(INITIAL, LATER)
    play["timing_contract"] = "coarse"
    play["route"]["script_out"] = {"requests": 7, "written": True, "sha256": SCRIPT_ID}

    def prefix(n, final):
        run = deepcopy(play)
        del run["route"]
        run.update(input={"source": "script", "script_sha256": SCRIPT_ID},
                   fields=run["fields"][:n], requested_fields=n, save_written=True,
                   save=save(INITIAL, final))
        return run

    def cold(initial, hit):
        run = route(RETURN, "aabb" if hit else "aacc", [mark(RESUME, 2)])
        run.update(save=save(initial, LATER), input_sha256=INPUT)
        if not hit:
            run["route"].update(status="mark_missed", actions=[
                {"name": RESUME, "kind": "mark", "armed_request": 0, "status": "missed",
                 "best": {"request": 2, "distance": 500}}])
        return run

    return [play, prefix(2, prior), prefix(5, earned),
            cold(prior, control_hit), cold(earned, reload_hit)]


def check(runs):
    return tool["compare"](runs, START, END, RESUME)


class Save(unittest.TestCase):
    def test_prefixes_and_restarts_do_not_require_unchanged_saves(self):
        self.assertEqual(check(reports()), {"format": "pinch64-route-save", "version": 1,
                                            "verdict": "pass", "failures": []})
        runs = reports(prior=INITIAL)
        for run in runs:
            del run["timing_contract"]  # Earlier v2 reports had no timing label.
        self.assertEqual(check(runs)["verdict"], "pass")

    def test_a_write_at_boot_or_an_erasure_is_not_earned_progress(self):
        erased = hashlib.sha256(b"\xff" * 512).hexdigest()
        for value, reason in [(PRIOR, "unchanged"), (INITIAL, "same_as_boot"), (erased, "erased")]:
            with self.subTest(reason=reason):
                result = check(reports(earned=value))
                self.assertEqual(result["verdict"], "fail")
                self.assertEqual(result["failures"], [reason])

    def test_reaching_the_same_marker_on_both_boots_is_insufficient(self):
        for before, after, expected in [(True, True, ["control_matched"]),
                                        (False, False, ["reload_missed"]),
                                        (True, False, ["control_matched", "reload_missed"])]:
            result = check(reports(control_hit=before, reload_hit=after))
            self.assertEqual(result["failures"], expected)
            self.assertEqual(result["verdict"], "fail")

    def test_carry_requires_the_same_board_and_exact_exported_bytes(self):
        for pos in range(5):
            for change in ({"version": 1}, {"cartridge_sha256": "a" * 64}, {"halt": {}},
                           {"state": {}}, {"expansion_pak": 0}, {"renderer": "other"},
                           {"save": None}, {"save_written": 1}):
                runs = reports()
                runs[pos].update(change)
                with self.subTest(pos=pos, change=change), self.assertRaises(Refusal):
                    check(runs)
            for change in ({"initial_sha256": STATE}, {"bytes": 2048}, {"kind": "sram"},
                           {"final_sha256": "bad"}, {"changed": 1}, {"busy": 0}):
                runs = reports()
                runs[pos]["save"].update(change)
                with self.subTest(pos=pos, change=change), self.assertRaises(Refusal):
                    check(runs)
        for pos in (1, 2):
            for change in ("save_written", "busy"):
                runs = reports()
                if change == "busy":
                    runs[pos]["save"]["busy"] = True
                else:
                    runs[pos]["save_written"] = False
                with self.assertRaisesRegex(Refusal, "completed save"):
                    check(runs)

    def test_replay_must_be_the_selected_prefix_of_the_resolved_script(self):
        for change in ({"written": False}, {"requests": 7.0}, {"requests": 6}, {"sha256": GAME}):
            runs = reports()
            runs[0]["route"]["script_out"].update(change)
            with self.assertRaises(Refusal):
                check(runs)
        for pos in (1, 2):
            for change in ({"input": {"source": "route"}}, {"requested_fields": 9},
                           {"timing_contract": "exact"}, {"execution": {"engine": "native"}}):
                runs = reports()
                runs[pos].update(change)
                with self.assertRaises(Refusal):
                    check(runs)
            runs = reports()
            runs[pos]["fields"].append(runs[0]["fields"][len(runs[pos]["fields"])])
            runs[pos]["requested_fields"] += 1
            with self.assertRaisesRegex(Refusal, "selected request"):
                check(runs)
            for key, value in (("ticks", 101), ("scanout", None), ("index", True)):
                runs = reports()
                runs[pos]["fields"][0][key] = value
                with self.subTest(pos=pos, key=key), self.assertRaises(Refusal):
                    check(runs)
        runs = reports()
        runs[2]["fields"][2]["scanout"]["width"] = 320.0
        with self.assertRaisesRegex(Refusal, "observations"):
            check(runs)

    def test_a_full_replay_also_checks_final_state_and_save(self):
        runs = reports()
        play, _, after, _, _ = runs
        play["fields"] = play["fields"][:5]
        play["route"]["actions"][0]["last_request"] = 4
        play["route"]["script_out"]["requests"] = 5
        with self.assertRaisesRegex(Refusal, "full replay"):
            check(runs)
        play["save"] = deepcopy(after["save"])
        self.assertEqual(check(runs)["verdict"], "pass")
        play["state_digest"] = GAME
        with self.assertRaisesRegex(Refusal, "full replay"):
            check(runs)

    def test_cold_controls_cannot_differ_in_inputs_arming_or_visibility(self):
        for pos in (3, 4):
            for change in ({"input_sha256": None}, {"input_sha256": GAME},
                           {"timing_contract": "coarse"}, {"execution": {"engine": "native"}}):
                runs = reports()
                runs[pos].update(change)
                with self.assertRaises(Refusal):
                    check(runs)
            for key, value in (("name", "unknown"), ("armed_request", 1), ("kind", "wait")):
                runs = reports()
                runs[pos]["route"]["actions"][0][key] = value
                with self.assertRaises(Refusal):
                    check(runs)
            runs = reports()
            runs[pos]["fields"][2]["scanout"] = None
            with self.assertRaises(Refusal):
                check(runs)
        runs = reports()
        runs[3]["fields"].pop()
        with self.assertRaises(Refusal):
            check(runs)
        runs = reports()
        runs[3]["route"]["sha256"] = runs[3]["input"]["route_sha256"] = GAME
        with self.assertRaisesRegex(Refusal, "route files"):
            check(runs)
        runs = reports()
        runs[3]["fields"] = deepcopy(runs[4]["fields"])
        with self.assertRaisesRegex(Refusal, "identical"):
            check(runs)

    def test_control_needs_an_observed_comparison_that_could_have_missed(self):
        for pos, best in [(3, None), (3, {"request": 4, "distance": 1}),
                          (3, {"request": 1, "distance": 25_501}),
                          (4, {"request": 1, "distance": 50}),
                          (4, {"request": 3, "distance": 0})]:
            runs = reports()
            runs[pos]["route"]["actions"][0]["best"] = best
            with self.assertRaises(Refusal):
                check(runs)
        runs = reports()
        runs[3]["route"]["actions"][0]["best"]["distance"] = 0
        # The two identical perfect pictures at requests 2 and 3 cannot
        # miss. Replace only the second one to make an isolated hit.
        with self.assertRaisesRegex(Refusal, "hold"):
            check(runs)
        runs[3]["fields"][3] = row(3, "d")
        # One perfect picture can still miss a two-picture hold.
        self.assertEqual(check(runs)["verdict"], "pass")
        runs[4]["route"]["actions"][0]["last_request"] = 2
        with self.assertRaisesRegex(Refusal, "hold"):
            check(runs)

    def test_the_control_cannot_have_an_earlier_hold_of_the_same_pictures(self):
        for start in range(3):
            runs = reports()
            for i in (start, start + 1):
                runs[3]["fields"][i] = row(i, "b")
            with self.subTest(start=start), self.assertRaisesRegex(Refusal, "identical"):
                check(runs)
        runs = reports()
        runs[4]["fields"][1] = row(1, "b")
        with self.assertRaisesRegex(Refusal, "identical"):
            check(runs)
        runs = reports()
        runs[3]["fields"][0] = row(0, "b")
        runs[3]["fields"][2] = row(2, "b")
        runs[3]["route"]["actions"][0]["best"] = {"request": 0, "distance": 0}
        self.assertEqual(check(runs)["verdict"], "pass")

    def test_do_not_assume_how_long_the_mark_stays_armed_after_the_match(self):
        runs = reports()
        for pos in (3, 4):
            runs[pos]["fields"].extend([row(4, "b"), row(5, "b")])
        self.assertEqual(check(runs)["verdict"], "pass")

    def test_replay_interventions_are_not_part_of_the_resolved_route(self):
        for key in ("roundtrip", "pak_changes", "disk_changes", "movie_out", "memory_objective",
                    "verify_trace", "is_viewer", "sd_card"):
            runs = reports()
            runs[2][key] = {}
            with self.subTest(key=key), self.assertRaises(Refusal):
                check(runs)
        runs = reports()
        for run in runs:
            run["voice_unit"] = {"port": 4, "said": []}
        self.assertEqual(check(runs)["verdict"], "pass")
        runs[2]["voice_unit"]["said"].append({})
        with self.assertRaises(Refusal):
            check(runs)
        for run in runs:
            run["voice_unit"] = {"port": 1, "said": []}
        with self.assertRaises(Refusal):
            check(runs)

    def test_optional_rsp_settings_must_agree_within_each_group(self):
        runs = reports()
        for i, run in enumerate(runs):
            run["rsp_blocks"] = {"enabled": i < 3, "runs": i}
        self.assertEqual(check(runs)["verdict"], "pass")
        for i in range(5):
            for rsp in ({"enabled": i >= 3}, {"enabled": 0}, None):
                changed = deepcopy(runs)
                changed[i]["rsp_blocks"] = rsp
                with self.subTest(i=i, rsp=rsp), self.assertRaises(Refusal):
                    check(changed)
            changed = deepcopy(runs)
            del changed[i]["rsp_blocks"]
            with self.assertRaises(Refusal):
                check(changed)

    def test_roles_and_endpoint_order_are_not_interchangeable(self):
        for i in range(4):
            runs = reports()
            runs[i], runs[i + 1] = runs[i + 1], runs[i]
            with self.assertRaises(Refusal):
                check(runs)
        for start, end in [(START, START), (END, START), ("absent", END)]:
            with self.assertRaises(Refusal):
                tool["compare"](reports(), start, end, RESUME)

    def test_private_cli_and_exit_codes(self):
        with tempfile.TemporaryDirectory() as folder:
            paths = [Path(folder) / f"secret-{i}.json" for i in range(5)]
            for runs, code in [(reports(), 0), (reports(control_hit=True), 1), (reports(), 2)]:
                for path, run in zip(paths, runs):
                    path.write_text(json.dumps(run))
                if code == 2:
                    paths[-1].unlink()
                out = subprocess.run([sys.executable, "-I", "-B", str(SCRIPT), "--start", START,
                                      "--end", END, "--resume", RESUME, *map(str, paths)],
                                     capture_output=True, text=True, check=False)
                self.assertEqual(out.returncode, code, out.stderr)
                for value in (folder, "secret-", START, END, RESUME, GAME, EARNED, SCRIPT_ID):
                    self.assertNotIn(value, out.stdout + out.stderr)
                if code == 2:
                    self.assertFalse(out.stdout)
                else:
                    self.assertEqual(json.loads(out.stdout), check(runs))


if __name__ == "__main__":
    unittest.main()
