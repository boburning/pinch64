# SPDX-License-Identifier: GPL-3.0-or-later
"""Authored Slint and published Qt observations. No game or device needed."""
from contextlib import redirect_stdout
from copy import deepcopy
import importlib.util
import io
import json
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch

SPEC = importlib.util.spec_from_file_location("player", Path(__file__).with_name("player.py"))
player = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(player)


def report():
    # Historical fields from the Qt player's PlayerModel::diagnosticReport.
    return {
        "scope": "pinch64-qt-player", "schema": 1, "outcome": "observed",
        "failure_category": "none",
        "build": {"architecture": "x86_64", "qt_runtime": "6.12.1", "executable_sha256": "a" * 64},
        "backend": {
            "window_system": "windows", "qt_graphics": "direct3d11",
            "configured_guest_renderer": "parallel-rdp-vulkan",
            "guest_vulkan": {"vendor_id": 1, "device_id": 2, "driver_id": 3, "driver_version": 4,
                             "api_version": 4206592, "device_type": "discrete_gpu", "rdram": "imported"},
        },
        "session": {
            "phase": "Paused", "input_sha256": "f" * 64, "save_blocked": False,
            "temporary_state": "Idle", "requested_memory_mib": None,
            "active_memory_mib": 8, "expansion_conflict": False,
            "controller_modes": ["Auto"] * 4, "requested_paks": ["AutoPak"] * 4,
            "active_paks": ["NoPak"] * 4, "cartridge_save": True,
            "save_board": {"device": "eeprom", "bytes": 512, "source": "header_hint"},
            "eeprom_activity": {"writes_accepted": 1, "writes_busy": 2, "reads_busy": 3},
            "worker_pacing": {"requests": 240, "late_requests": 7, "rebases": 1,
                              "max_late_ns": 80_000_000, "work_ns": 3_100_000_000,
                              "requested_wait_ns": 950_000_000, "elapsed_wait_ns": 970_000_000},
            "worker_window": {"guest_ns": 1_005_000_000, "work_ns": 900_000_000,
                              "sustained_over_budget": False},
            "audio_producer": {"batches": 300, "unavailable_batches": 0, "dropped_frames": 0,
                               "dry_restarts": 2, "peak_queued_frames": 3300,
                               "startup_silence_frames": 2400, "recovery_silence_frames": 2400},
            "audio_callback": {"requests": 390, "short_pulls": 2, "missing_frames": 130,
                               "low_after_pull": 5, "low_at_step_start": 2, "queued_frames": 0,
                               "failed_writes": 0, "failed_write_frames": 0},
        },
    }


def slint(value=None):
    # Same observations in the format from crates/pinch64-slint/src/report.rs.
    value = report() if value is None else value
    value["scope"] = "pinch64-slint-player"
    del value["build"]["qt_runtime"], value["backend"]["qt_graphics"]
    value["build"]["slint_version"] = "1.19.1"
    value["backend"].update(window_system="win32", slint_backend="winit",
                            slint_renderer="femtovg-wgpu", slint_graphics="dx12")
    session = value["session"]
    session.update(cpu_engine="reference", rsp_engine="native",
                   picture_quality={"mode": "fixed", "scale": 1, "reason": "only_qualified_setting"})
    session["audio_callback"].setdefault("trimmed_frames", 0)
    session["worker_pacing"].setdefault("guest_ticks", 375_000_000)
    return value


EXACT = {"name": "exact", "version": 1, "costs": {}}


def profiled(value=None, version=1):
    result = slint(value)
    fast = {"name": "fast", "version": version,
            "costs": {"slice_ticks": 3072, "burst_instruction_ticks": 1,
                      "line_fill_ticks": 44, "rsp_half_ticks": 3}}
    result["session"].update(timing_contract="fast", timing_reason="default",
                             timing={"requested": fast, "running": deepcopy(fast), "last_restore": None})
    return result


def markers(ticks=187_500_000):
    start, end = report(), report()
    for value in (start, end):
        session = value["session"]
        del session["input_sha256"]
        session["worker_pacing"]["guest_ticks"] = 375_000_000
        session["audio_callback"]["trimmed_frames"] = 10
    del start["session"]["worker_window"]
    session["worker_pacing"].update(guest_ticks=375_000_000 + ticks, requests=360,
                                    work_ns=4_300_000_000, elapsed_wait_ns=1_670_000_000,
                                    requested_wait_ns=1_700_000_000, late_requests=12, rebases=2)
    session["worker_run"] = {
        "requests": 120, "late_requests": 5, "late_bursts": 2, "longest_late_burst": 4,
        "consecutive_late": 1, "max_work_ns": 60_000_000, "max_work_request": 244,
        "max_late_ns": 70_000_000, "max_late_request": 245,
        "work_over_period": 4, "work_over_two_periods": 2, "work_over_four_periods": 0,
    }
    session["audio_producer"].update(batches=420, dropped_frames=12, recovery_silence_frames=4800)
    session["audio_callback"].update(requests=590, short_pulls=4, low_after_pull=8,
                                     missing_frames=200, trimmed_frames=13)
    return start, end


def timed_run(ticks=172_500_000):
    # The first report can precede a qualifying run. In the second,
    # 1.84 s of guest time, 60 ms rebased and 10 ms still late fit
    # 1.9 s of work and waits inside the two-second wall interval.
    a, b = map(slint, markers(ticks))
    for report in (a, b):
        report["session"]["worker_pacing"].update(timeline=2, slow_requests=1, uncapped_requests=3)
    b["session"]["worker_run"].update(guest_ticks=ticks, rebased_late_ns=60_000_000,
                                      remaining_late_ns=10_000_000)
    return a, b


def repeated_late_run(requests, lag, reset, ticks=937_500, period=10_000_000):
    # The same work on every request. Multiple requests here model a
    # restart after each one, with no intervening waits.
    a, b = timed_run(requests * ticks)
    cost = period + lag
    session = b["session"]
    session["worker_pacing"].update(
        requests=240 + requests, late_requests=7 + requests, max_late_ns=max(80_000_000, lag),
        rebases=1 + (requests if reset else 0), work_ns=3_100_000_000 + requests * cost,
        requested_wait_ns=950_000_000, elapsed_wait_ns=970_000_000)
    session["worker_run"].update(
        requests=requests, late_requests=requests, late_bursts=1, longest_late_burst=requests,
        consecutive_late=requests, max_work_request=241, max_work_ns=cost,
        max_late_request=241, max_late_ns=lag, work_over_period=requests,
        work_over_two_periods=requests if cost > 2 * period else 0,
        work_over_four_periods=requests if cost > 4 * period else 0,
        rebased_late_ns=requests * lag if reset else 0, remaining_late_ns=0 if reset else lag)
    finish = requests * cost
    return a, b, (1_000_000_000, 0, 1, finish + 2, finish + 4)


QPC = (10_000_000, 1000, 1010, 20_001_010, 20_001_020)


class PlayerComparison(unittest.TestCase):
    def compare(self, *reports, error=None, qpc=None):
        with tempfile.TemporaryDirectory() as folder:
            paths = []
            for i, value in enumerate(reports):
                path = Path(folder, f"private-{i}.json")
                path.write_text(value if isinstance(value, str) else json.dumps(value), encoding="utf8")
                paths.append(str(path))
            output = io.StringIO()
            args = [] if qpc is None else ["--qpc", *map(str, qpc)]
            with patch.object(sys, "argv", ["player.py", *paths, *args]), redirect_stdout(output):
                if error:
                    with self.assertRaisesRegex(SystemExit, error) as raised:
                        player.main()
                    self.assertEqual(output.getvalue(), "")
                    self.assertNotIn("private", str(raised.exception))
                    self.assertNotIn("f" * 64, str(raised.exception))
                    return
                player.main()
            self.assertNotIn("private", output.getvalue())
            self.assertNotIn("f" * 64, output.getvalue())
            return json.loads(output.getvalue())

    def test_slint_compares_two_builds_on_the_same_observed_backend(self):
        reference, candidate = slint(), slint()
        candidate["build"]["executable_sha256"] = "b" * 64
        candidate["session"]["audio_callback"]["trimmed_frames"] = 93
        candidate["session"]["private"] = "private"
        result = self.compare(reference, candidate)
        self.assertIn("Slint", result["scope"])
        second = result["samples"][1]
        self.assertEqual(second["delta_from_first"]["trimmed_frames"], 93)
        for value in (reference, candidate):
            value["backend"].update(window_system="x11", slint_renderer="software", slint_graphics="software")
            value["session"]["rsp_engine"] = "reference"
        self.assertEqual(self.compare(reference, candidate)["requests"], 240)

    def test_slint_compares_profiles_even_when_the_engine_names_agree(self):
        before = profiled()
        timing = before["session"]["timing"]
        self.assertEqual(self.compare(before, profiled())["timing"], timing)
        # Different rules can have identical costs.
        self.compare(before, profiled(version=2), error="timing")
        altered = profiled()
        altered["session"]["timing"]["running"]["costs"]["line_fill_ticks"] = 45
        self.compare(before, altered, error="costs")
        waiting = profiled()
        waiting["session"].update(timing_contract="exact", timing_reason="not_switched")
        waiting["session"]["timing"]["running"] = EXACT
        exact = profiled()
        exact["session"]["timing"].update(requested=EXACT, running=EXACT)
        exact["session"]["timing_contract"] = "exact"
        self.compare(waiting, exact, error="timing differs")

    def test_slint_older_reports_cannot_supply_a_version(self):
        earlier = slint()
        earlier["session"]["timing_contract"] = "fast"
        self.assertIsNone(self.compare(earlier, earlier)["timing"])
        self.compare(earlier, profiled(), error="timing differs")
        self.compare(profiled(), earlier, error="timing differs")
        before, after = markers()
        self.compare(slint(before), profiled(after), qpc=QPC, error="timing differs")
        before, after = markers()
        self.compare(profiled(before), slint(after), qpc=QPC, error="timing differs")

    def test_slint_restores_rule_out_a_cold_run_but_can_precede_the_interval(self):
        saved = {"profile": EXACT, "matches_request": False}
        loaded = profiled()
        loaded["session"]["timing"]["last_restore"] = saved
        self.compare(loaded, loaded, error="restore")
        before, after = map(profiled, markers())
        before["session"]["timing"]["last_restore"] = saved
        self.compare(before, after, qpc=QPC, error="timing differs")
        after["session"]["timing"]["last_restore"] = saved
        result = self.compare(before, after, qpc=QPC)
        self.assertEqual(result["timing"]["last_restore"], saved)
        after["session"]["timing"]["last_restore"] = dict(saved, matches_request=True)
        self.compare(before, after, qpc=QPC, error="timing")

    def test_slint_rejects_inconsistent_or_unbounded_timing_evidence(self):
        for field, value in [
            ("timing", None), ("timing_contract", "exact"), ("timing_reason", "not_switched"),
            ("timing", dict(profiled()["session"]["timing"], path="private")),
        ]:
            with self.subTest(field=field):
                invalid = profiled()
                invalid["session"][field] = value
                self.compare(invalid, invalid, error="timing")
        self.compare(profiled(version=True), profiled(), error="timing")
        for saved in [dict(profile=EXACT, matches_request=0),
                      dict(profile=EXACT, matches_request=False, path="private"),
                      dict(profile=dict(EXACT, path="private"), matches_request=False)]:
            before, after = map(profiled, markers())
            for report in (before, after):
                report["session"]["timing"]["last_restore"] = saved
            self.compare(before, after, qpc=QPC, error="timing")

    def test_slint_a_build_uses_one_version_per_engine(self):
        mixed = profiled()
        mixed["session"]["timing"]["running"]["version"] = 2
        self.compare(mixed, mixed, error="timing")
        before, after = map(profiled, markers())
        for report in (before, after):
            prior = profiled(version=2)["session"]["timing"]["running"]
            report["session"]["timing"]["last_restore"] = dict(profile=prior, matches_request=False)
        self.compare(before, after, qpc=QPC, error="timing")

    def test_slint_interval_preserves_guest_clock_and_requires_a_single_setup(self):
        before, after = map(slint, markers())
        result = self.compare(before, after, qpc=QPC)
        self.assertEqual(result["guest_ticks"], 187_500_000)
        self.assertEqual(result["worker"]["late_bursts"], 2)
        self.assertEqual(result["audio"]["trimmed_frames"], 3)
        after["session"]["timing_contract"] = "fast"
        self.compare(before, after, qpc=QPC, error="same build")
        after = slint(markers()[1])
        after["session"]["rsp_engine"] = "reference"
        self.compare(before, after, qpc=QPC, error="same build")
        self.compare(before, markers()[1], qpc=QPC, error="same build")

    def test_slint_run_distinguishes_remaining_and_rebased_lag_without_correcting_pace(self):
        a, b = timed_run()
        current = self.compare(a, b, qpc=QPC)
        self.assertEqual(current["relative_to_1x"], "below")
        for key in ("guest_ticks", "rebased_late_ns", "remaining_late_ns"):
            self.assertEqual(current["worker"].pop(key), b["session"]["worker_run"].pop(key))
        self.assertEqual(current, self.compare(a, b, qpc=QPC))

    def test_slint_run_checks_clock_progress_even_when_request_counts_match(self):
        a, b = timed_run()
        # A held step before the first paced request advanced the clock.
        # A later Resume clears the run without losing a paced request.
        b["session"]["worker_pacing"]["guest_ticks"] += 1_562_500
        self.compare(a, b, qpc=QPC, error="guest ticks")

    def test_slint_requires_complete_run_timing_when_reported(self):
        for key in ("guest_ticks", "rebased_late_ns", "remaining_late_ns"):
            for value in (None, -1, True, 1.5, 2**63):
                with self.subTest(key=key, value=value):
                    a, b = timed_run()
                    run = b["session"]["worker_run"]
                    if value is None:
                        del run[key]
                    else:
                        run[key] = value
                    self.compare(a, b, qpc=QPC, error=".")
        a, b = timed_run()
        prior = dict(b["session"]["worker_run"], guest_ticks=187_500_000, max_work_request=124,
                     max_late_request=125, remaining_late_ns=0, consecutive_late=0, rebased_late_ns=0)
        a["session"]["worker_run"] = prior.copy()
        self.assertEqual(self.compare(a, b, qpc=QPC)["worker"]["guest_ticks"], 172_500_000)
        for key in ("guest_ticks", "rebased_late_ns", "remaining_late_ns"):
            del a["session"]["worker_run"][key]
        self.compare(a, b, qpc=QPC, error="timing")
        a["session"]["worker_run"] = prior
        for key in ("guest_ticks", "rebased_late_ns", "remaining_late_ns"):
            del b["session"]["worker_run"][key]
        self.compare(a, b, qpc=QPC, error="timing")

    def test_slint_charges_a_final_rebase_only_once(self):
        # Finishing late keeps the burst open, but there is no lag left
        # after the reset. Only 60 ms can extend the 1.84 s schedule.
        for ticks in (172_500_000, 172_500_000 - 12):
            a, b = timed_run(ticks)
            b["session"]["worker_run"]["remaining_late_ns"] = 0
            if ticks == 172_500_000:
                self.assertEqual(self.compare(a, b, qpc=QPC)["worker"]["consecutive_late"], 1)
            else:
                self.compare(a, b, qpc=QPC, error="schedule")

    def test_slint_rejects_inconsistent_lag(self):
        for values in (dict(remaining_late_ns=70_000_001), dict(consecutive_late=0),
                       dict(rebased_late_ns=0), dict(rebased_late_ns=70_000_001),
                       dict(max_late_request=360), dict(max_late_request=360, remaining_late_ns=0)):
            with self.subTest(values=values):
                a, b = timed_run()
                b["session"]["worker_run"].update(values)
                self.compare(a, b, qpc=QPC, error="lag")
        # A late finish including the lag must fit inside the wall bracket.
        self.compare(*timed_run(187_500_000), qpc=QPC, error="wall")

    def test_slint_limits_lag_by_the_schedule_and_active_time(self):
        a, b = timed_run()
        run, totals = b["session"]["worker_run"], b["session"]["worker_pacing"]
        # All five late finishes rebased, so the total must include the peak.
        totals.update(rebases=6)
        run.update(remaining_late_ns=0)
        self.compare(a, b, qpc=QPC, error="lag")
        # Even when the final request was on time, rebases used wall time.
        totals.update(max_late_ns=600_000_000)
        run.update(max_late_ns=600_000_000, consecutive_late=0, rebased_late_ns=2_500_000_000)
        self.compare(a, b, qpc=QPC, error="wall")

        # A 300 ms peak must have rebased. The last request may still
        # owe up to 267 ms, at which point another nanosecond forces a reset.
        a, b = timed_run(125_000_000)
        b["session"]["worker_pacing"]["max_late_ns"] = 300_000_000
        run = b["session"]["worker_run"]
        run.update(max_late_ns=300_000_000, rebased_late_ns=300_000_000, remaining_late_ns=267_000_000)
        self.assertEqual(self.compare(a, b, qpc=QPC)["worker"]["remaining_late_ns"], 267_000_000)
        run["remaining_late_ns"] += 1
        self.compare(a, b, qpc=QPC, error="lag")

    def test_slint_requires_a_separate_rebase_for_each_reset(self):
        # The peak at 245 exceeded the cap. The late last request at 360
        # left no lag, so it must have reset the schedule again.
        a, b = timed_run(150_000_000)
        b["session"]["worker_pacing"]["max_late_ns"] = 300_000_000
        b["session"]["worker_run"].update(max_late_ns=300_000_000, rebased_late_ns=300_000_000,
                                          remaining_late_ns=0)
        self.compare(a, b, qpc=QPC, error="lag")
        # If every late request rebased, four resets in addition to the
        # peak must each exceed sixteen of the shortest possible periods.
        a, b = timed_run()
        b["session"]["worker_pacing"]["rebases"] = 6
        run = b["session"]["worker_run"]
        run.update(remaining_late_ns=0, rebased_late_ns=70_000_000)
        self.compare(a, b, qpc=QPC, error="lag")
        run["rebased_late_ns"] += 4 * (16 * 11 + 1) - 1
        self.compare(a, b, qpc=QPC, error="lag")
        run["rebased_late_ns"] += 1
        self.compare(a, b, qpc=QPC)

    def test_slint_records_the_first_of_equal_late_peaks(self):
        for final_reset in (False, True):
            with self.subTest(final_reset=final_reset):
                a, b = timed_run()
                run = b["session"]["worker_run"]
                b["session"]["worker_pacing"]["rebases"] += int(final_reset)
                run.update(rebased_late_ns=140_000_000 if final_reset else 70_000_000,
                           remaining_late_ns=0 if final_reset else 70_000_000)
                self.compare(a, b, qpc=QPC)
                run["max_late_request"] = 360
                self.compare(a, b, qpc=QPC, error="lag")
                run["rebased_late_ns"] -= 1
                self.compare(a, b, qpc=QPC)

    def test_slint_single_request_uses_the_actual_period_for_catch_up(self):
        # A ten-millisecond request can keep exactly 160 ms of lag.
        for lag in (160_000_000, 160_000_001):
            for reset in (False, True):
                with self.subTest(lag=lag, reset=reset):
                    a, b, qpc = repeated_late_run(1, lag, reset)
                    error = None if reset == (lag > 160_000_000) else "lag"
                    self.compare(a, b, qpc=qpc, error=error)

    def test_slint_a_first_peak_in_the_middle_excludes_earlier_ties(self):
        a, b, qpc = repeated_late_run(3, 161_000_000, True)
        self.compare(a, b, qpc=qpc)
        run = b["session"]["worker_run"]
        run["max_late_request"] = 242
        self.compare(a, b, qpc=qpc, error="lag")
        # Shorten the first request. The third can still tie the second.
        run["rebased_late_ns"] -= 1
        run["max_work_request"] = 242
        b["session"]["worker_pacing"]["work_ns"] -= 1
        self.compare(a, b, qpc=qpc)

    def test_slint_all_resets_must_cover_the_guest_periods_unless_capped(self):
        # Two resets of a millisecond each cannot cover 20 ms of guest
        # time, even when the two periods differ.
        a, b, qpc = repeated_late_run(2, 1_000_000, True)
        self.compare(a, b, qpc=qpc, error="lag")
        a, b, qpc = repeated_late_run(2, 267_000_001, True, ticks=1_875_000, period=20_000_000)
        self.compare(a, b, qpc=qpc)

    def test_slint_interval_cannot_span_a_restart_or_load(self):
        # Resume has already cleared the state message. Even a small rewind
        # can leave net progress positive and turn a 1x boundary into a miss.
        before, after = map(slint, markers())
        start, end = (r["session"]["worker_pacing"] for r in (before, after))
        legacy = self.compare(before, after, qpc=QPC)
        self.assertEqual(legacy["relative_to_1x"], "unresolved")
        for timeline in (0, 3):
            start["timeline"] = end["timeline"] = timeline
            self.assertEqual(self.compare(before, after, qpc=QPC), legacy)
        end["timeline"] += 1
        self.compare(before, after, qpc=QPC, error="timeline")
        end["guest_ticks"] -= 1_562_500
        self.compare(before, after, qpc=QPC, error="timeline")

    def test_slint_interval_cannot_include_fast_forward(self):
        # An uncapped step advances guest time without a paced request,
        # even before the first paced request after Resume.
        before, after = map(slint, markers())
        start, end = (r["session"]["worker_pacing"] for r in (before, after))
        legacy = self.compare(before, after, qpc=QPC)
        start["uncapped_requests"] = end["uncapped_requests"] = 5
        self.assertEqual(self.compare(before, after, qpc=QPC), legacy)
        end["uncapped_requests"] += 1
        self.compare(before, after, qpc=QPC, error="fast-forward")
        del end["uncapped_requests"]
        self.compare(before, after, qpc=QPC, error="fast-forward")
        start["uncapped_requests"] = end["uncapped_requests"] = -1
        self.compare(before, after, qpc=QPC, error="uncapped_requests")

    def test_slint_interval_cannot_include_slow_motion(self):
        before, after = map(slint, markers())
        start, end = (r["session"]["worker_pacing"] for r in (before, after))
        legacy = self.compare(before, after, qpc=QPC)
        start["slow_requests"] = end["slow_requests"] = 7
        self.assertEqual(self.compare(before, after, qpc=QPC), legacy)
        end["slow_requests"] += 1
        self.compare(before, after, qpc=QPC, error="slow motion")
        del end["slow_requests"]
        self.compare(before, after, qpc=QPC, error="slow motion")

    def test_slint_interval_requires_consistent_timeline_evidence(self):
        for i in (0, 1):
            pair = list(map(slint, markers()))
            pair[i]["session"]["worker_pacing"]["timeline"] = 0
            self.compare(*pair, qpc=QPC, error="timeline")
        for invalid in (False, -1, 1.0, "1", None, 2**63):
            with self.subTest(invalid=invalid):
                pair = list(map(slint, markers()))
                for item in pair:
                    item["session"]["worker_pacing"]["timeline"] = invalid
                self.compare(*pair, qpc=QPC, error="timeline")

    def test_distinct_frontends_and_mismatched_slint_observations_do_not_compare(self):
        published = report()
        published["backend"]["qt_graphics"] = "unavailable"
        self.assertIn("Qt", self.compare(published, published)["scope"])
        self.compare(report(), slint(), error="scope differs")
        self.compare(slint(), report(), error="scope differs")
        for path, value in [
            ("build.slint_version", "1.19.2"), ("backend.slint_graphics", "vulkan"),
            ("backend.window_system", "x11"), ("session.rsp_engine", "reference"),
            ("session.picture_quality.scale", 2), ("session.worker_pacing.guest_ticks", 375_000_001),
        ]:
            with self.subTest(path=path):
                other = slint()
                target = other
                *parents, key = path.split(".")
                for parent in parents:
                    target = target[parent]
                target[key] = value
                self.compare(slint(), other, error="differs")

    def test_missing_or_inconsistent_slint_evidence_fails_even_if_both_reports_agree(self):
        for path, value in [
            ("build.slint_version", "unavailable"), ("backend.window_system", "unavailable"),
            ("backend.slint_backend", "headless"), ("backend.guest_vulkan.rdram", "unavailable"),
            ("backend.slint_renderer", "unavailable"), ("backend.slint_graphics", "unavailable"),
            ("backend.slint_graphics", "software"), ("backend.guest_vulkan.api_version", 0),
            ("session.cpu_engine", "native"), ("session.rsp_engine", "unavailable"),
            ("session.picture_quality.scale", True),
        ]:
            with self.subTest(path=path):
                sample = slint()
                target = sample
                *parents, key = path.split(".")
                for parent in parents:
                    target = target[parent]
                target[key] = value
                self.compare(sample, sample, error="report 1:")
        sample = slint()
        del sample["session"]["audio_callback"]["trimmed_frames"]
        self.compare(sample, sample, error="trimmed_frames")

    def test_interval_uses_both_clock_brackets_and_only_current_run_peaks(self):
        result = self.compare(*markers(), qpc=QPC)
        self.assertEqual(result["guest_ticks"], 187_500_000)
        self.assertEqual(result["elapsed_seconds"], [1.9999998, 2.0000022])
        self.assertEqual(result["pace"], [20_000_000 / 20_000_022, 20_000_000 / 19_999_998])
        self.assertEqual(result["relative_to_1x"], "unresolved")
        self.assertEqual(result["worker"]["max_late_ns"], 70_000_000)
        self.assertEqual(result["worker"]["work_ns"], 1_200_000_000)
        self.assertEqual(result["worker"]["late_bursts"], 2)
        self.assertEqual(result["worker"]["rebases"], 1)
        self.assertEqual(result["audio"]["missing_frames"], 70)
        self.assertEqual(result["audio"]["trimmed_frames"], 3)
        self.assertEqual(result["audio"]["dropped_frames"], 12)
        self.assertNotIn("a" * 64, json.dumps(result))

    def test_pace_classification_uses_exact_integer_boundaries(self):
        # Even when float division would round the ratio to one.
        edge = 2**54
        for ticks, outcome in [(edge - 1, "below"), (edge, "unresolved"),
                               (edge + 4, "unresolved"), (edge + 5, "above")]:
            self.assertEqual(self.compare(*markers(ticks), qpc=(93_750_000, 0, 0, edge + 2, edge + 2))
                             ["relative_to_1x"], outcome)

    def test_interval_checks_work_against_the_resumed_schedule(self):
        # A late last request cannot have waited for Pause. 1.76 s of
        # guest time plus a rebase and final lateness, each 70 ms,
        # can just cover 1.2 s of work and 0.7 s of waits.
        self.assertEqual(self.compare(*markers(165_000_000), qpc=QPC)["relative_to_1x"], "below")
        # Twelve fewer ticks remove 128 ns, more than one ns per request.
        for ticks in (165_000_000 - 12, 99_375_000, 120):
            with self.subTest(ticks=ticks):
                self.compare(*markers(ticks), qpc=QPC, error="schedule")

    def test_on_time_finish_allows_a_final_wait_but_no_extra_lateness(self):
        for ticks, valid in [(109_687_500, True), (103_125_000, False)]:
            a, b = markers(ticks)
            b["session"]["worker_run"]["consecutive_late"] = 0
            b["session"]["worker_pacing"].update(requested_wait_ns=970_000_000,
                                                  elapsed_wait_ns=1_050_000_000)
            # Through completion: 1.2 s of work, with at most 70 ms
            # from the rebase. The 80 ms wait can end after completion.
            if valid:
                self.assertEqual(self.compare(a, b, qpc=QPC)["relative_to_1x"], "below")
            else:
                self.compare(a, b, qpc=QPC, error="schedule")

    def test_interval_accepts_eeprom_writes_and_one_low_sample_per_step(self):
        a, b = markers()
        for value in (a, b):
            value["session"]["eeprom_activity"]["buffered"] = True
        b["session"]["eeprom_activity"]["writes_accepted"] += 1
        b["session"]["audio_callback"]["low_at_step_start"] += 120
        self.assertEqual(self.compare(a, b, qpc=QPC)["audio"]["low_at_step_start"], 120)

    def test_interval_refuses_invalid_cuts_and_inconsistent_evidence(self):
        for qpc in [(0, *QPC[1:]), (10, 2, 1, 40, 41), (10, 1, 2, 4, 5),
                    (10, 0, 1, 33, 32), (10, 1, 2, 11, 12)]:
            self.compare(*markers(), qpc=qpc, error=".")
        for key, value in [
            ("phase", "Playing"), ("active_memory_mib", 4), ("worker_pacing.requests", 359),
            ("worker_pacing.guest_ticks", 375_000_000), ("worker_run.requests", 119),
            ("worker_pacing.guest_ticks", 375_000_119),
            ("worker_run.max_late_request", 240), ("worker_run.max_work_request", 361),
            ("worker_run.max_late_request", 359),  # on-time separator before the tail
            ("worker_run.late_bursts", 0), ("worker_run.consecutive_late", 6),
            ("worker_run.consecutive_late", 2), ("worker_run.max_work_ns", 1),
            ("worker_run.work_over_period", 1), ("worker_run.late_requests", 6),
            ("worker_run.max_work_ns", True), ("worker_pacing.rebases", 0),
            ("audio_producer.batches", 300), ("audio_callback.requests", 390),
            ("audio_callback.trimmed_frames", 9), ("audio_callback.missing_frames", 130),
            ("audio_callback.failed_writes", 1), ("audio_callback.failed_write_frames", 1),
            ("audio_producer.dry_restarts", 123), ("audio_producer.recovery_silence_frames", 9100),
            ("audio_callback.low_at_step_start", 123),
            ("eeprom_activity.writes_accepted", 0), ("eeprom_activity.writes_busy", 1),
            ("eeprom_activity.reads_busy", 2), ("eeprom_activity.buffered", True),
            ("eeprom_activity.buffered", None),
        ]:
            with self.subTest(key=key):
                a, b = markers()
                obj = b["session"]
                *parents, field = key.split(".")
                for name in parents:
                    obj = obj[name]
                obj[field] = value
                self.compare(a, b, qpc=QPC, error=".")
        a, b = markers()
        for key in ("worker_run", "worker_pacing"):
            b["session"][key]["max_late_ns"] = 2_100_000_000
        self.compare(a, b, qpc=QPC, error=".")
        a, b = markers()
        b["session"]["worker_run"].update(late_bursts=1, longest_late_burst=5, consecutive_late=5)
        self.compare(a, b, qpc=QPC, error=".")
        a, b = markers()
        b["build"]["executable_sha256"] = "b" * 64
        self.compare(a, b, qpc=QPC, error=".")
        self.compare(a, a, b, qpc=QPC, error=".")
        self.compare(a, "private", qpc=QPC, error=".")
        a, b = markers()
        del b["session"]["worker_run"]
        self.compare(a, b, qpc=QPC, error="missing")
        a, b = markers()
        b["backend"]["guest_vulkan"]["rdram"] = "mirrored"
        self.compare(a, b, qpc=QPC, error="same build")
        a, b = markers()
        for value in (a, b):
            del value["session"]["audio_callback"]["trimmed_frames"]
        self.compare(a, b, qpc=QPC, error="trim")

    def test_on_time_run_ignores_the_prior_session_lateness(self):
        a, b = markers()
        s = b["session"]
        s["worker_pacing"].update(late_requests=7, rebases=1)
        s["worker_run"].update(late_requests=0, late_bursts=0, longest_late_burst=0,
                               consecutive_late=0, max_late_ns=0, max_late_request=0)
        s["worker_run"]["private"] = "private"
        s["audio_callback"]["private"] = "private"
        result = self.compare(a, b, qpc=QPC)
        self.assertEqual(result["worker"]["max_late_ns"], 0)
        self.assertEqual(result["worker"]["late_bursts"], 0)
        self.assertEqual(result["audio"]["short_pulls"], 2)

    def test_repeated_samples_preserve_costs_and_independent_shortage_signals(self):
        other = report()
        other["build"]["executable_sha256"] = "b" * 64
        session = other["session"]
        session["private"] = "private"
        session["worker_pacing"].update(work_ns=3_000_000_000, late_requests=3)
        session["audio_callback"].update(short_pulls=1, missing_frames=50, requests=387)
        session["audio_producer"].update(batches=298, unavailable_batches=2, dropped_frames=45)
        result = self.compare(report(), other, report())
        self.assertEqual(result["requests"], 240)
        self.assertEqual(result["guest_audio_batches"], 300)
        _, second, third = result["samples"]
        self.assertEqual(second["executable_sha256"], "b" * 64)
        self.assertEqual(second["counters"]["recovery_silence_frames"], 2400)
        delta = second["delta_from_first"]
        self.assertEqual(delta["work_ns"], -100_000_000)
        self.assertEqual(delta["late_requests"], -4)
        self.assertEqual(delta["callback_requests"], -3)
        self.assertEqual(delta["missing_frames"], -80)
        self.assertEqual(delta["recovery_silence_frames"], 0)
        self.assertEqual(delta["unavailable_batches"], 2)
        self.assertEqual(delta["dropped_frames"], 45)
        self.assertEqual(set(third["delta_from_first"].values()), {0})

    def test_trim_counts_are_separate_and_older_builds_have_no_delta(self):
        first, second = report(), report()
        for sample, trimmed in ((first, 6688), (second, 0)):
            sample["build"]["executable_sha256"] = "b" * 64
            sample["session"]["audio_producer"].update(dropped_frames=2400,
                                                        peak_queued_frames=12_000)
            sample["session"]["audio_callback"]["trimmed_frames"] = trimmed
        earlier, current = self.compare(report(), first)["samples"]
        self.assertNotIn("trimmed_frames", earlier["counters"])
        self.assertEqual(current["counters"]["trimmed_frames"], 6688)
        self.assertNotIn("trimmed_frames", current["delta_from_first"])
        delta = self.compare(first, second)["samples"][1]["delta_from_first"]
        self.assertEqual(delta["trimmed_frames"], -6688)
        self.assertEqual(delta["dropped_frames"], 0)
        self.assertEqual(delta["missing_frames"], 0)
        second["session"]["audio_callback"]["trimmed_frames"] = True
        self.compare(first, second, error="invalid counter trimmed_frames")
        del second["session"]["audio_callback"]["trimmed_frames"]
        self.compare(first, second, error="trim counter availability")

    def test_playing_without_a_cartridge_save_or_audio_shortfall(self):
        clean = report()
        session = clean["session"]
        del session["save_board"], session["eeprom_activity"]
        session.update(cartridge_save=False, phase="Playing")
        session["audio_callback"].update(short_pulls=0, missing_frames=0)
        session["audio_producer"].update(recovery_silence_frames=0)
        result = self.compare(clean, clean)
        self.assertEqual(result["samples"][0]["counters"]["missing_frames"], 0)

    def test_different_observations_and_missing_evidence_do_not_compare(self):
        for path, value in [
            ("input_sha256", "e" * 64), ("worker_pacing.requests", 241),
            ("worker_window.guest_ns", 1_006_000_000), ("audio_producer.batches", 301),
            ("active_paks", ["ControllerPak"] * 4), ("active_memory_mib", 4),
            ("save_board.bytes", 2048), ("eeprom_activity.writes_busy", 0), ("phase", "Playing"),
            ("worker_pacing.late_requests", 241), ("worker_pacing.rebases", True),
            ("audio_producer.recovery_silence_frames", -1), ("audio_callback.short_pulls", 6),
            ("audio_callback.requests", 0), ("audio_callback.missing_frames", 0),
            ("temporary_state", "Loaded"), ("save_blocked", True), ("phase", "Home"),
        ]:
            with self.subTest(path=path):
                other = report()
                target = other["session"]
                *parents, key = path.split(".")
                for parent in parents:
                    target = target[parent]
                target[key] = value
                self.compare(report(), other, error="report 2:")
        for key in ("worker_window", "audio_callback", "input_sha256", "worker_pacing"):
            other = report()
            del other["session"][key]
            self.compare(report(), other, error=key)

    def test_reject_different_backends_errors_and_malformed_reports(self):
        other = report()
        other["backend"]["guest_vulkan"]["driver_version"] += 1
        self.compare(report(), other, error="backend differs")
        other = report()
        other["build"]["executable_sha256"] = None
        self.compare(report(), other, error="executable_sha256")
        for invalid in ("private", '["private"]', '{"private":1,"private":2}',
                        dict(report(), schema=True), dict(report(), outcome="error")):
            self.compare(report(), invalid, error="report 2:")


if __name__ == "__main__":
    unittest.main()
