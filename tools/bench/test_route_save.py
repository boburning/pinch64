# SPDX-License-Identifier: GPL-3.0-or-later
"""Ordinary save, Controller Pak, replay and cold-boot controls for route_save.py."""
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
CARD, HELD, NOTE, FULL = (hashlib.sha256(c * 32768).hexdigest() for c in (b"E", b"F", b"G", b"H"))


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


def pak(initial, final, written=None):
    card = {"kind": "controller", "initial_sha256": initial, "final_sha256": final,
            "changed": final != initial}
    return card if written is None else dict(card, written=written)


def pak_reports(port=1, *, prior=HELD, earned=NOTE, board=False, **hits):
    # The same five runs with the progress on one port's Controller Pak.
    # Only the replays export it. A cartridge save starts every run alike.
    runs = reports(**hits)
    cards = [pak(CARD, FULL), pak(CARD, prior, True), pak(CARD, earned, True),
             pak(prior, FULL), pak(earned, FULL)]
    for run, card in zip(runs, cards):
        run["paks"] = [None] * 4
        run["paks"][port - 1] = card
        if board:
            run["save"] = save(INITIAL, run["save"]["final_sha256"])
        else:
            run.update(save=None, save_written=False)
    return runs


def check_pak(runs, port=1):
    return tool["compare"](runs, START, END, RESUME, port)


class Save(unittest.TestCase):
    def test_a_fast_legacy_boot_is_not_an_exact_control(self):
        runs = reports()
        for run in runs[3:]:
            run["engine"] = "fast"
        with self.assertRaisesRegex(Refusal, "timing"):
            check(runs)

    def test_a_prefix_needs_the_same_timing_up_to_its_last_request(self):
        runs = reports()
        exact = {"name": "exact", "version": 1, "costs": {}}
        fast = {"name": "fast", "version": 3, "costs": {
            "slice_ticks": 3072, "burst_instruction_ticks": 1, "line_fill_ticks": 44, "rsp_half_ticks": 3}}
        boot = {"event": "boot", "profile": exact, "request": 0, "ticks": 0}
        switch = {"event": "switch", "profile": fast, "request": 2, "ticks": 230}
        for run in runs[:3]:
            switched = len(run["fields"]) > 2
            run["timing"] = {"schema": 1, "requested": fast,
                             "effective": [boot, switch.copy()] if switched else [boot]}
            run["timing_contract"] = "mixed" if switched else "exact"
            if switched:
                run["engine"] = "fast"
        runs[0]["route"]["timing"] = runs[0]["timing"]
        for run in runs[3:]:
            run["route"]["timing"] = run["timing"] = {"schema": 1, "requested": exact,
                                                       "effective": [boot]}
        result = check(runs)
        self.assertEqual(result["verdict"], "pass")
        self.assertEqual(result["timing"], "different")
        # Identical final profile, different instant of takeover.
        runs[2]["timing"]["effective"][1]["ticks"] += 1
        with self.assertRaisesRegex(Refusal, "replay launch"):
            check(runs)

    def test_prefixes_and_restarts_do_not_require_unchanged_saves(self):
        self.assertEqual(check(reports()), {"format": "pinch64-route-save", "version": 1, "timing": "unknown",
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


class Pak(unittest.TestCase):
    def test_a_controller_pak_in_any_port_carries_the_progress(self):
        passed = {"format": "pinch64-route-save", "version": 1, "timing": "unknown",
                  "verdict": "pass", "failures": []}
        for port in (1, 2, 3, 4):
            for board in (False, True):
                with self.subTest(port=port, board=board):
                    self.assertEqual(check_pak(pak_reports(port, board=board), port), passed)
        self.assertEqual(check_pak(pak_reports(prior=CARD)), passed)

    def test_neither_mode_reads_the_other_medium(self):
        # Without a save board the cartridge reader has nothing to check.
        with self.assertRaisesRegex(Refusal, "cartridge save"):
            check(pak_reports())
        # Here the cartridge save alone passes and the Pak never changes.
        runs = reports()
        for pos, run in enumerate(runs):
            run["paks"] = [pak(CARD, CARD, True if pos in (1, 2) else None), None, None, None]
        self.assertEqual(check(runs)["verdict"], "pass")
        with self.assertRaisesRegex(Refusal, "cold boot"):
            check_pak(runs)
        # With the cartridge save held, only the Pak decides.
        for run in runs[3:]:
            run["save"] = save(INITIAL, LATER)
        self.assertEqual(check_pak(runs)["failures"], ["unchanged", "same_as_boot"])
        with self.assertRaisesRegex(Refusal, "cold boot"):
            check(runs)

    def test_a_pak_write_at_boot_or_an_empty_card_is_not_earned_progress(self):
        blank, erased = (hashlib.sha256(c * 32768).hexdigest() for c in (b"\0", b"\xff"))
        for value, reason in [(HELD, "unchanged"), (CARD, "same_as_boot"), (blank, "erased"),
                              (erased, "erased")]:
            with self.subTest(value=value):
                result = check_pak(pak_reports(earned=value))
                self.assertEqual((result["verdict"], result["failures"]), ("fail", [reason]))
        # An erased cartridge save has another size, and a zeroed one is not erased.
        for size in (512, 2048):
            self.assertEqual(check_pak(pak_reports(
                earned=hashlib.sha256(b"\xff" * size).hexdigest()))["verdict"], "pass")
        runs = reports(earned=hashlib.sha256(bytes(512)).hexdigest())
        self.assertEqual(check(runs)["verdict"], "pass")

    def test_the_progress_mark_decides_for_a_pak_too(self):
        for before, after, expected in [(True, True, ["control_matched"]),
                                        (False, False, ["reload_missed"]),
                                        (True, False, ["control_matched", "reload_missed"])]:
            result = check_pak(pak_reports(control_hit=before, reload_hit=after))
            self.assertEqual((result["verdict"], result["failures"]), ("fail", expected))

    def test_every_run_needs_a_valid_controller_pak_in_the_chosen_port(self):
        other = {"kind": "transfer_pak", "initial_ram_sha256": CARD, "final_ram_sha256": CARD,
                 "changed": False, "written": True}
        for pos in range(5):
            for wrong in (None, {"kind": "rumble", "motor_on": False}, other, [], "controller"):
                runs = pak_reports()
                runs[pos]["paks"][0] = wrong
                with self.subTest(pos=pos, wrong=wrong), self.assertRaisesRegex(Refusal, "chosen"):
                    check_pak(runs)
            for paks in (None, {}, [], [pak(CARD, FULL)], [pak(CARD, FULL)] + [None] * 4):
                runs = pak_reports()
                runs[pos]["paks"] = paks
                with self.subTest(pos=pos, paks=paks), self.assertRaisesRegex(Refusal, "chosen"):
                    check_pak(runs)
            runs = pak_reports()
            del runs[pos]["paks"]
            with self.assertRaisesRegex(Refusal, "chosen"):
                check_pak(runs)
            # The card of another port is not the chosen one.
            with self.assertRaisesRegex(Refusal, "chosen"):
                check_pak(pak_reports(), 2)
            # A record that names no kind is not a card.
            runs = pak_reports()
            del runs[pos]["paks"][0]["kind"]
            with self.assertRaisesRegex(Refusal, "chosen"):
                check_pak(runs)
            for change in ({"initial_sha256": "bad"}, {"final_sha256": None}, {"changed": 1},
                           {"changed": False}, {"written": 1}, {"written": None}):
                runs = pak_reports()
                runs[pos]["paks"][0].update(change)
                with self.subTest(pos=pos, change=change), self.assertRaisesRegex(Refusal, "invalid"):
                    check_pak(runs)
        for port in (0, 5, -1, True, 1.0, "1"):
            with self.subTest(port=port), self.assertRaisesRegex(Refusal, "1 to 4"):
                check_pak(pak_reports(), port)

    def test_an_empty_save_record_is_not_a_missing_save_board(self):
        # Only null means no board. Any other value must be a valid record.
        for wrong in ({}, [], 0, False, ""):
            runs = pak_reports()
            for run in runs:
                run["save"] = wrong
            with self.subTest(wrong=wrong), self.assertRaisesRegex(Refusal, "cartridge save"):
                check_pak(runs)

    def test_each_replay_must_export_a_pak_that_started_as_the_route_did(self):
        for pos in (1, 2):
            for written in (False, None):
                runs = pak_reports()
                if written is None:
                    del runs[pos]["paks"][0]["written"]
                else:
                    runs[pos]["paks"][0]["written"] = False
                with self.subTest(pos=pos), self.assertRaisesRegex(Refusal, "written"):
                    check_pak(runs)
            runs = pak_reports()
            runs[pos]["paks"][0] = pak(HELD, NOTE, True)
            with self.assertRaisesRegex(Refusal, "replay launch"):
                check_pak(runs)
        # A cartridge export does not stand in for the Pak's.
        runs = pak_reports(board=True)
        del runs[2]["paks"][0]["written"]
        self.assertTrue(runs[2]["save_written"])
        with self.assertRaisesRegex(Refusal, "written"):
            check_pak(runs)
        # The route itself may export its Pak or not.
        runs = pak_reports()
        runs[0]["paks"][0]["written"] = True
        self.assertEqual(check_pak(runs)["verdict"], "pass")

    def test_each_cold_boot_must_mount_the_bytes_its_replay_ended_with(self):
        for pos, other in ((3, NOTE), (4, HELD), (3, CARD), (4, CARD), (4, FULL)):
            runs = pak_reports()
            runs[pos]["paks"][0] = pak(other, FULL)
            with self.subTest(pos=pos), self.assertRaisesRegex(Refusal, "cold boot"):
                check_pak(runs)
        runs = pak_reports()
        runs[3]["paks"], runs[4]["paks"] = runs[4]["paks"], runs[3]["paks"]
        with self.assertRaisesRegex(Refusal, "cold boot"):
            check_pak(runs)

    def test_only_the_starting_bytes_of_the_chosen_port_may_differ(self):
        rumble = {"kind": "rumble", "motor_on": False}
        for pos in range(5):
            for there, here in ((rumble, None), (pak(CARD, CARD), pak(HELD, HELD)),
                                (pak(CARD, CARD), rumble)):
                runs = pak_reports(2)
                for run in runs:
                    run["paks"][3] = deepcopy(there)
                self.assertEqual(check_pak(runs, 2)["verdict"], "pass")
                runs[pos]["paks"][3] = here
                with self.subTest(pos=pos, here=here), self.assertRaises(Refusal):
                    check_pak(runs, 2)
            # What another port's card holds at the end is not a setting.
            runs = pak_reports(2)
            for run in runs:
                run["paks"][3] = pak(CARD, CARD)
            runs[pos]["paks"][3] = pak(CARD, FULL)
            self.assertEqual(check_pak(runs, 2)["verdict"], "pass")
            for change in ({"cartridge_sha256": "a" * 64}, {"expansion_pak": True},
                           {"renderer": "other"}, {"pak_changes": []}, {"halt": {}}):
                runs = pak_reports()
                runs[pos].update(change)
                with self.subTest(pos=pos, change=change), self.assertRaises(Refusal):
                    check_pak(runs)

    def test_a_cartridge_save_is_other_storage_that_every_run_starts_alike(self):
        for pos in range(5):
            runs = pak_reports(board=True)
            runs[pos]["save"] = save(PRIOR, LATER)
            with self.subTest(pos=pos), self.assertRaises(Refusal):
                check_pak(runs)
            for change in ({"save": None}, {"save": {}}, {"save": "eeprom"}):
                runs = pak_reports(board=True)
                runs[pos].update(change)
                with self.subTest(pos=pos, change=change), self.assertRaises(Refusal):
                    check_pak(runs)
            for change in ({"kind": "sram"}, {"bytes": 2048}, {"final_sha256": "bad"}):
                runs = pak_reports(board=True)
                runs[pos]["save"].update(change)
                with self.subTest(pos=pos, change=change), self.assertRaises(Refusal):
                    check_pak(runs)
            # Its export and programming do not matter: it is not carried.
            runs = pak_reports(board=True)
            runs[pos]["save"]["busy"] = True
            runs[pos]["save_written"] = False
            self.assertEqual(check_pak(runs)["verdict"], "pass")
            runs = pak_reports()
            runs[pos]["save"] = save(INITIAL, LATER)
            with self.subTest(pos=pos), self.assertRaises(Refusal):
                check_pak(runs)

    def test_a_full_pak_replay_also_checks_the_final_card_and_state(self):
        runs = pak_reports()
        play, _, after, _, _ = runs
        play["fields"] = play["fields"][:5]
        play["route"]["actions"][0]["last_request"] = 4
        play["route"]["script_out"]["requests"] = 5
        with self.assertRaisesRegex(Refusal, "full replay"):
            check_pak(runs)
        play["paks"][0] = pak(CARD, NOTE)
        self.assertEqual(check_pak(runs)["verdict"], "pass")
        after["state_digest"] = GAME
        with self.assertRaisesRegex(Refusal, "full replay"):
            check_pak(runs)

    def test_the_port_option_and_its_exit_codes(self):
        with tempfile.TemporaryDirectory() as folder:
            paths = [Path(folder) / f"secret-{i}.json" for i in range(5)]

            def run(runs, *options):
                for path, report in zip(paths, runs):
                    path.write_text(json.dumps(report))
                out = subprocess.run([sys.executable, "-I", "-B", str(SCRIPT), "--start", START,
                                      "--end", END, "--resume", RESUME, *options,
                                      *map(str, paths)], capture_output=True, text=True, check=False)
                for value in (folder, "secret-", START, END, RESUME, GAME, NOTE, CARD):
                    self.assertNotIn(value, out.stdout + out.stderr)
                return out

            for runs, port, code in [(pak_reports(3), 3, 0), (pak_reports(3, earned=HELD), 3, 1),
                                     (pak_reports(3), 2, 2), (pak_reports(3), None, 2),
                                     (reports(), 1, 2)]:
                out = run(runs, *(() if port is None else ("--pak", str(port))))
                self.assertEqual(out.returncode, code, out.stderr)
                if code == 2:
                    self.assertFalse(out.stdout)
                else:
                    self.assertEqual(json.loads(out.stdout), check_pak(runs, port))
            for port in ("0", "5", "-1", "1.0", "one", ""):
                out = run(pak_reports(), "--pak", port)
                self.assertEqual((out.returncode, out.stdout), (2, ""), port)
                self.assertTrue(out.stderr.endswith("invalid arguments, see --help\n"), out.stderr)


if __name__ == "__main__":
    unittest.main()
