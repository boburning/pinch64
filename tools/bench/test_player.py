# SPDX-License-Identifier: GPL-3.0-or-later
"""Authored Qt observations for the offline comparison. No game or device needed."""
from contextlib import redirect_stdout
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
    # Fields consumed from PlayerModel::diagnosticReport in frontend/qt/player.cpp.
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


def native():
    result = report()
    result["build"]["executable_sha256"] = "b" * 64
    result["session"]["native_cpu"] = {
        "native_retired": 75, "reference_retired": 25, "entries": 12,
        "zero_retirement_entries": 3, "compiled_regions": 2, "compiled_bytes": 1024,
        "compilation_ns": 15_000, "reused_blocks": 0, "reused_retired": 0,
    }
    return result


class PlayerComparison(unittest.TestCase):
    def compare(self, *reports, error=None):
        with tempfile.TemporaryDirectory() as folder:
            paths = []
            for i, value in enumerate(reports):
                path = Path(folder, f"private-{i}.json")
                path.write_text(value if isinstance(value, str) else json.dumps(value), encoding="utf8")
                paths.append(str(path))
            output = io.StringIO()
            with patch.object(sys, "argv", ["player.py", *paths]), redirect_stdout(output):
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
        first, second, third = result["samples"]
        self.assertEqual(second["executable_sha256"], "b" * 64)
        self.assertNotIn("native_retired", first["counters"])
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

    def test_native_totals_checked_even_after_a_reference_control(self):
        other = native()
        cpu = other["session"]["native_cpu"]
        cpu.update(native_retired=80, reference_retired=20, compilation_ns=17_000)
        result = self.compare(native(), other)
        delta = result["samples"][1]["delta_from_first"]
        self.assertEqual(delta["compilation_ns"], 2_000)
        self.assertEqual(delta["native_retired"], 5)
        self.assertNotIn("native_retired", self.compare(report(), other)["samples"][1]["delta_from_first"])
        cpu["reference_retired"] = 21
        self.compare(report(), native(), other, error="report 3: .*retirement")
        cpu["entries"] = 0
        self.compare(report(), other, error="native execution")

    def test_same_binary_cannot_lose_native_evidence(self):
        other = native()
        del other["session"]["native_cpu"]
        self.compare(native(), other, error="same executable")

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
