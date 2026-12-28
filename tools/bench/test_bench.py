#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Check benchmark inputs and report diagnostics without running the guest."""

from contextlib import redirect_stderr, redirect_stdout
import importlib.util
import io
import json
from pathlib import Path
import subprocess
import sys
from types import SimpleNamespace
import unittest
from unittest.mock import patch

SPEC = importlib.util.spec_from_file_location("bench", Path(__file__).with_name("bench.py"))
bench = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(bench)


def report():
    return {
        "format": "pinch64-cartridge-run", "version": 2,
        "requested_fields": 2, "halt": None,
        "fields": [
            {"index": 1, "outcome": "field", "ticks": 100, "audio": {"sha256": "1111"}},
            {"index": 2, "outcome": "field", "ticks": 200, "audio": {"sha256": "2222"}},
        ],
    }


def native_report():
    result = report()
    # Authored accounting example: two productive entries retire 75 of
    # 100 CPU instructions. The same guest can use different execution tiers.
    result["execution"] = {
        "engine": "native", "entries": 2, "zero_retirement_entries": 0,
        "iterations": 10, "side_exits": 1,
        "native_retired": 75, "reference_retired": 25,
        "byte_reads": 0, "byte_writes": 0, "word_reads": 3,
        "halfword_reads": 0, "halfword_writes": 0, "word_writes": 3,
        "doubleword_reads": 0, "doubleword_writes": 0, "compiled_regions": 1, "compiled_bytes": 64,
        "compilation_ns": 12000, "changed_code": 0,
        "fallback": {
            "unsupported_region": 5, "instruction_view": 1, "data_guard": 0,
            "observation_boundary": 1, "compile_failure": 0,
        },
    }
    return result


def interval_report(policy="stop"):
    result = native_report()
    # First entry retires 35 words before the boundary and the second
    # retires 40 after. Ten ordinary words follow the boundary.
    result["execution"]["interval"] = {
        "policy": policy, "after_request": 1, "status": "measured",
        "elapsed_ns": 25000, "entries": 1, "zero_retirement_entries": 0,
        "native_retired": 40, "reference_retired": 10,
        "compilation_attempts": 0, "compiled_regions": 0,
        "compiled_bytes": 0, "compilation_ns": 0,
    }
    return result


def rsp_report(enabled=True):
    result = report()
    # Two generated words, one helper, an exit-only jump and a BREAK.
    # The host ran another block speculatively.
    result["rsp_blocks"] = {
        "enabled": enabled, "runs": 2, "clocks": 10, "segment_calls": 2,
        "interpreted_words": 2, "builds": 1, "compiled": 1, "flushes": 0,
        "issued": {"generated": 2, "helpers": 1, "jumps": 1, "outside": 1},
    } if enabled else {
        "enabled": False, "runs": 0, "clocks": 0, "segment_calls": 0,
        "interpreted_words": 0, "builds": 0, "compiled": 0, "flushes": 0,
        "issued": {"generated": 0, "helpers": 0, "jumps": 0, "outside": 5},
    }
    return result


def paired_report(enabled=True):
    # Two scalar/vector pairs and a separate BREAK. The generated plan
    # calls the interpreter for each vector operation.
    result = rsp_report(enabled)
    stats = result["rsp_blocks"]
    stats.update(promotions=0, product_words=0, transfer_words=0, sum_words=0,
                 select_words=0, logic_words=0, move_words=0, issue_pairs=2,
                 block_words=4 if enabled else 0)
    if enabled:
        stats.update(runs=1, segment_calls=1, clocks=2)
        stats["issued"].update(helpers=2, jumps=0)
    return result


class BenchmarkInputs(unittest.TestCase):
    def test_sdl_profile_patch_applies_to_current_sources(self):
        subprocess.run(
            ["git", "apply", "--check", "--whitespace=error-all",
             "tools/bench/sdl-pgo-observations.patch"],
            cwd=Path(__file__).resolve().parents[2], check=True,
        )


class BenchmarkDiagnostics(unittest.TestCase):
    def run_comparison(self, baseline, candidate, options=(), *, same_binary=False):
        completed = [SimpleNamespace(
            returncode=0, stdout=json.dumps(value).encode(), stderr=b"",
        ) for value in (baseline, candidate)]
        stdout = io.StringIO()
        arguments = ["bench.py", "--runs", "1", "--fields", "2", "--format", "json",
                     *options, "probe.z64", "baseline", "candidate"]
        with (patch.object(sys, "argv", arguments),
              patch.object(bench, "executable_sha256",
                           side_effect=lambda path: "same" if same_binary else path.name),
              patch.object(bench.subprocess, "run", side_effect=completed) as run,
              redirect_stdout(stdout)):
            try:
                bench.main()
            except SystemExit as error:
                self.assertEqual(run.call_count, 2)
                self.assertEqual(stdout.getvalue(), "")
                self.assertIsInstance(error.code, str)
                return error.code
        self.assertEqual(run.call_count, 2)
        return json.loads(stdout.getvalue())

    def test_equal_reports_keep_ignored_metadata_and_key_order(self):
        baseline = report()
        baseline.update(host={"os": "baseline"}, pinch64_version="baseline")
        candidate = dict(reversed(list(report().items())))
        candidate.update(host={"os": "candidate"}, pinch64_version="candidate")
        result = self.run_comparison(baseline, candidate)
        self.assertEqual(result["completed_vi_fields"], 2)
        self.assertEqual(result["guest_ticks"], 200)
        self.assertEqual([build["path"] for build in result["builds"]],
                         ["baseline", "candidate"])

    def test_nested_field_difference_names_observation_and_values(self):
        candidate = report()
        candidate["fields"][1]["audio"]["sha256"] = "3333"
        self.assertEqual(self.run_comparison(report(), candidate),
                         'candidate: cartridge report differs from baseline at JSON pointer '
                         '"/fields/1/audio/sha256": baseline "2222"; current "3333"')

    def test_missing_field_is_distinct_from_null(self):
        candidate = report()
        del candidate["halt"]
        self.assertIn('"/halt": baseline null; current <missing>',
                      self.run_comparison(report(), candidate))

    def test_new_field_and_array_shape_remain_failures(self):
        candidate = report()
        candidate["fields"][1]["new"] = None
        self.assertIn('"/fields/1/new": baseline <missing>; current null',
                      self.run_comparison(report(), candidate))
        candidate = report()
        candidate["fields"].pop()
        self.assertIn('"/fields/1": baseline <4 object members>; current <missing>',
                      self.run_comparison(report(), candidate))

    def test_serialized_types_and_signed_zero_stay_distinct(self):
        for before, after in ((False, 0), (1, 1.0), (0.0, -0.0), ([], {})):
            with self.subTest(before=before, after=after):
                baseline, candidate = report(), report()
                baseline["sample"], candidate["sample"] = before, after
                message = self.run_comparison(baseline, candidate)
                self.assertIn('"/sample": baseline ', message)
                self.assertIn('; current ', message)

    def test_optional_observation_gate_is_preserved(self):
        baseline, candidate = report(), report()
        baseline["eeprom_activity"] = {"busy_commands": 1}
        candidate["eeprom_activity"] = {"busy_commands": 2}
        self.assertEqual(self.run_comparison(baseline, candidate),
                         "candidate: eeprom_activity differs between builds")

    def test_native_measurement_drift_is_retained_outside_guest_comparison(self):
        baseline, candidate = native_report(), native_report()
        candidate["execution"].update(
            native_retired=90, reference_retired=10, compilation_ns=17000,
        )
        candidate["execution"]["fallback"]["unsupported_region"] = 10
        result = self.run_comparison(baseline, candidate,
                                     ("--engine", "native", "--engine", "native"))
        samples = [build["execution_samples"][0] for build in result["builds"]]
        self.assertEqual(samples[0]["stats"], baseline["execution"])
        self.assertEqual(samples[1]["stats"], candidate["execution"])
        self.assertEqual([sample["cpu_total_retired"] for sample in samples], [100, 100])
        self.assertEqual(samples[0]["cpu_native_retirement_fraction"], 0.75)
        self.assertEqual(samples[1]["cpu_native_retirement_fraction"], 0.9)
        self.assertIsNone(samples[0]["rsp_native_retirement_fraction"])
        self.assertEqual(result["builds"][0]["requested_engine"], "native")

    def test_native_data_fills_are_per_executable_work_counters(self):
        options = ("--engine", "native", "--engine", "native")
        old = native_report()
        first = native_report()
        first["execution"]["data_fills"] = 0
        second = native_report()
        second["execution"]["data_fills"] = 1
        for a, b, same in ((old, first, False), (second, old, False), (first, second, True)):
            builds = self.run_comparison(a, b, options, same_binary=same)["builds"]
            for build, report_in in zip(builds, (a, b)):
                self.assertEqual(build["execution_samples"][0]["stats"], report_in["execution"])
        for a, b in ((first, old), (old, second)):
            self.assertIn("data_fills availability changed",
                          self.run_comparison(a, b, options, same_binary=True))
        for bad in (-1, False, 0.0, 2**64, None):
            with self.subTest(bad=bad):
                other = native_report()
                other["execution"]["data_fills"] = bad
                self.assertIn("unsigned 64-bit integer execution.data_fills",
                              self.run_comparison(old, other, options))
        second["execution"]["other_counter"] = 0
        self.assertIn("unsupported execution", self.run_comparison(old, second, options))
        del second["execution"]["other_counter"], second["execution"]["word_reads"]
        self.assertIn("unsupported execution", self.run_comparison(old, second, options))

    def test_native_data_fills_cannot_disappear_between_rounds(self):
        first = native_report()
        first["execution"]["data_fills"] = 0
        completed = [SimpleNamespace(returncode=0, stdout=json.dumps(value).encode(), stderr=b"")
                     for value in (first, native_report())]
        with (patch.object(bench, "executable_sha256", return_value="same-hash"),
              patch.object(bench.subprocess, "run", side_effect=completed) as run,
              redirect_stdout(io.StringIO()) as output, self.assertRaises(SystemExit) as error):
            bench.main(["--runs", "2", "--fields", "2", "--engine", "native", "probe.z64", "same"])
        self.assertEqual(run.call_count, 2)
        self.assertEqual(output.getvalue(), "")
        self.assertIn("data_fills availability changed", error.exception.code)

    def test_native_data_fills_need_memory_transfers(self):
        names = ("byte_reads", "halfword_reads", "word_reads", "doubleword_reads",
                 "byte_writes", "halfword_writes", "word_writes", "doubleword_writes")
        for name in names:
            with self.subTest(name=name):
                for count in (1, 2):
                    sample = native_report()
                    stats = sample["execution"]
                    stats.update(dict.fromkeys(names, 0))
                    stats[name] = 1
                    stats["data_fills"] = count
                    if count == 1:
                        self.assertEqual(bench.execution_evidence(sample, "native", None)["stats"], stats)
                    else:
                        with self.assertRaisesRegex(ValueError, "fills exceed memory transfers"):
                            bench.execution_evidence(sample, "native", None)

    def test_data_fills_belong_to_the_whole_run(self):
        options = ("--engine", "reference", "--engine", "native",
                   "--cpu-interval", "none", "--cpu-interval", "stop:1")
        candidate = interval_report()
        stats = candidate["execution"]
        stats["data_fills"] = 1
        builds = self.run_comparison(report(), candidate, options)["builds"]
        self.assertEqual(builds[1]["execution_samples"][0]["stats"], stats)
        stats["interval"]["data_fills"] = 0
        self.assertIn("unsupported execution.interval",
                      self.run_comparison(report(), candidate, options))

    def test_native_data_fills_do_not_mask_guest_or_retirement_changes(self):
        options = ("--engine", "native", "--engine", "native")
        first = native_report()
        second = native_report()
        first["execution"]["data_fills"] = 0
        second["execution"]["data_fills"] = 6
        second["fields"][1]["audio"]["sha256"] = "3333"
        self.assertIn("/fields/1/audio/sha256", self.run_comparison(first, second, options))
        second["fields"] = first["fields"]
        second["execution"]["reference_retired"] += 1
        self.assertIn("total CPU retirements differ", self.run_comparison(first, second, options))

    def test_whole_run_cpu_retirements_fit_the_guest_clock(self):
        options = ("--engine", "reference", "--engine", "native")
        candidate = native_report()
        candidate["execution"].update(native_retired=175, reference_retired=25)
        self.assertEqual(self.run_comparison(report(), candidate, options)["guest_ticks"], 200)
        candidate["execution"]["reference_retired"] += 1
        self.assertIn("retirements exceed", self.run_comparison(report(), candidate, options))

    def test_total_cpu_retirements_must_match_across_native_builds(self):
        candidate = native_report()
        candidate["execution"].update(native_retired=250, reference_retired=50)
        self.assertEqual(self.run_comparison(
            native_report(), candidate, ("--engine", "native", "--engine", "native"),
        ), "candidate: total CPU retirements differ between native samples: baseline 100; current 300")

        # A zero total is an observation, not an unavailable baseline.
        empty = native_report()
        empty["execution"].update(zero_retirement_entries=2, native_retired=0, reference_retired=0)
        self.assertEqual(self.run_comparison(
            empty, native_report(), ("--engine", "native", "--engine", "native"),
        ), "candidate: total CPU retirements differ between native samples: baseline 0; current 100")

    def test_cpu_interval_compares_matching_work_without_crediting_preparation(self):
        demand = interval_report("demand")
        demand["execution"].update(compiled_regions=2, compiled_bytes=130, compilation_ns=17000,
                                   native_retired=80, reference_retired=20)
        demand["execution"]["interval"].update(
            compilation_attempts=2, compiled_regions=1, compiled_bytes=66, compilation_ns=5000,
            native_retired=45, reference_retired=5,
        )
        options = ("--arg=--engine=native", "--cpu-interval", "demand:1", "--cpu-interval", "stop:1")
        result = self.run_comparison(demand, interval_report(), options)
        first, second = [b["execution_samples"][0] for b in result["builds"]]
        self.assertEqual(first["cpu_interval_total_retired"], 50)
        self.assertEqual(first["cpu_interval_native_retirement_fraction"], 0.9)
        self.assertEqual(second["cpu_interval_native_retirement_fraction"], 0.8)
        self.assertEqual(second["stats"]["interval"]["compilation_attempts"], 0)
        changed = interval_report()
        changed["execution"]["interval"]["reference_retired"] -= 1
        self.assertIn("interval retirement totals differ",
                      self.run_comparison(demand, changed, options))
        changed = interval_report()
        changed["fields"][1]["audio"]["sha256"] = "changed"
        self.assertIn("/fields/1/audio", self.run_comparison(demand, changed, options))

    def test_cpu_interval_rejects_inconsistent_evidence_even_with_matching_totals(self):
        options = ("--engine", "reference", "--engine", "native",
                   "--cpu-interval", "none", "--cpu-interval", "stop:1")
        for changes in ({"status": "not_reached"}, {"after_request": True},
                        {"after_request": 2}, {"policy": "demand"}, {"unknown": 0},
                        {"native_retired": 75}, {"reference_retired": 26},
                        {"entries": 0}, {"entries": 2}, {"elapsed_ns": -1},
                        {"zero_retirement_entries": 1}, {"compiled_bytes": 1},
                        {"compiled_regions": 1}, {"compilation_attempts": 1},
                        {"compilation_ns": 1}, {"compilation_attempts": False}):
            with self.subTest(changes=changes):
                candidate = interval_report()
                candidate["execution"]["interval"].update(changes)
                self.assertIsInstance(self.run_comparison(report(), candidate, options), str)
        for tick in (49, 151):
            candidate = interval_report()
            candidate["fields"][0]["ticks"] = tick
            self.assertIn("interval clocks", self.run_comparison(report(), candidate, options))
        self.assertIn("unsupported execution", self.run_comparison(report(), native_report(), options))
        self.assertIn("unsupported execution", self.run_comparison(report(), interval_report(), options[:4]))

    def test_cold_cpu_interval_must_cover_every_counter_and_has_no_prepared_code(self):
        options = ("--engine", "reference", "--engine", "native",
                   "--cpu-interval", "none", "--cpu-interval", "stop:0")
        candidate = interval_report()
        stats = candidate["execution"]
        span = stats["interval"]
        span["after_request"] = 0
        self.assertIn("whole-run", self.run_comparison(report(), candidate, options))
        stats.update(compiled_regions=0, compiled_bytes=0, compilation_ns=0)
        span.update({k: stats[k] for k in bench.INTERVAL_DELTAS})
        self.assertIn("compilation evidence", self.run_comparison(report(), candidate, options))
        for sample in (stats, span):
            sample.update(entries=0, native_retired=0, reference_retired=0)
        for key in bench.NATIVE_COUNTERS:
            stats[key] = 0
        for key in bench.NATIVE_REFUSALS:
            stats["fallback"][key] = 0
        result = self.run_comparison(report(), candidate, options)
        sample = result["builds"][1]["execution_samples"][0]
        self.assertIsNone(sample["cpu_interval_native_retirement_fraction"])
        stats["data_fills"] = 0
        for counters, key in [(stats, "iterations"), (stats, "word_reads"), (stats, "data_fills"),
                              (stats["fallback"], "compile_failure")]:
            counters[key] = 1
            self.assertIn("cold compilation", self.run_comparison(report(), candidate, options))
            counters[key] = 0

    def test_native_requirement_checks_the_selected_interval_even_on_successful_exit(self):
        options = ("--arg=--engine=native", "--arg=--require-native-retirement")
        candidate = interval_report()
        stats = candidate["execution"]
        stats.update(entries=1, native_retired=35, reference_retired=65)
        stats["interval"].update(entries=0, native_retired=0, reference_retired=50)
        interval = ("--cpu-interval", "demand:1", "--cpu-interval", "stop:1")
        self.assertIn("--require-native-retirement", self.run_comparison(
            interval_report("demand"), candidate, options + interval,
        ))
        del stats["interval"]
        stats.update(entries=0, native_retired=0, reference_retired=100)
        self.assertIn("--require-native-retirement", self.run_comparison(
            native_report(), candidate, options,
        ))

    def test_cpu_interval_rejects_impossible_elapsed_time_and_compiler_calls(self):
        options = ("--arg=--engine=native", "--cpu-interval", "none", "--cpu-interval", "demand:1")
        for key, value, message in (("elapsed_ns", 2**64 - 1, "process sample"),
                                    ("compilation_attempts", 301, "compilation evidence")):
            candidate = interval_report("demand")
            candidate["execution"]["interval"][key] = value
            self.assertIn(message, self.run_comparison(native_report(), candidate, options))

    def test_rsp_issue_totals_are_independent_of_host_work_and_cpu_engine(self):
        ordinary, compiled = rsp_report(False), rsp_report()
        ordinary["execution"] = native_report()["execution"]
        result = self.run_comparison(ordinary, compiled, (
            "--engine", "native", "--engine", "reference",
            "--rsp-blocks", "off", "--rsp-blocks", "on",
        ))
        left, right = [b["execution_samples"][0] for b in result["builds"]]
        self.assertEqual(left["cpu_native_retirement_fraction"], 0.75)
        self.assertIsNone(right["cpu_native_retirement_fraction"])
        self.assertEqual(left["rsp_native_retirement_fraction"], 0.0)
        self.assertEqual(right["rsp_native_retirement_fraction"], 2 / 5)
        self.assertEqual(right["rsp_total_issued"], 5)
        self.assertEqual(right["rsp_blocks"], compiled["rsp_blocks"])
        compiled["fields"][0]["audio"]["sha256"] = "4444"
        self.assertIn('"/fields/0/audio/sha256"', self.run_comparison(
            rsp_report(False), compiled, ("--arg=--rsp-block-stats",),
        ))

    def test_rsp_legacy_and_empty_denominators_are_unavailable(self):
        legacy, empty = rsp_report(), rsp_report()
        del legacy["rsp_blocks"]["issued"]
        empty["rsp_blocks"]["issued"] = dict.fromkeys(bench.RSP_ISSUES, 0)
        result = self.run_comparison(legacy, empty, ("--arg=--require-rsp-segment",))
        samples = [b["execution_samples"][0] for b in result["builds"]]
        self.assertEqual([s["rsp_total_issued"] for s in samples], [None, 0])
        for sample in samples:
            self.assertIsNone(sample["rsp_native_retirement_fraction"])
        self.assertIn("total RSP issues differ", self.run_comparison(
            empty, rsp_report(), ("--arg=--rsp-block-stats",),
        ))

    def test_rsp_report_and_mode_must_match_the_request(self):
        for candidate, options, error in (
            (report(), ("--arg=--rsp-block-stats",), "missing"),
            (rsp_report(False), ("--arg=--require-rsp-segment",), "segment did not run"),
            (rsp_report(False), ("--rsp-blocks", "on", "--rsp-blocks", "on"), "disagrees"),
        ):
            self.assertIn(error, self.run_comparison(rsp_report(), candidate, options))
        self.assertIn("unexpected RSP", self.run_comparison(report(), rsp_report()))

    def test_matching_rsp_totals_cannot_double_count_host_clocks_or_skip_slots(self):
        options = ("--rsp-blocks", "off", "--rsp-blocks", "on")
        for calls, interpreted, generated, helpers, jumps, outside in (
            (1, 3, 4, 0, 0, 1),  # Discarded helpers still used host clocks.
            (2, 2, 0, 1, 1, 3),  # Calls and helpers leave no clock for J.
            (1, 1, 0, 0, 1, 4),  # No committed slot for J.
        ):
            candidate = rsp_report()
            candidate["rsp_blocks"].update(runs=1, clocks=4, segment_calls=calls,
                                           interpreted_words=interpreted)
            candidate["rsp_blocks"]["issued"].update(
                generated=generated, helpers=helpers, jumps=jumps, outside=outside,
            )
            self.assertIn("inconsistent RSP", self.run_comparison(
                rsp_report(False), candidate, options,
            ))

    def test_rsp_guest_clock_limit_includes_only_the_due_phase(self):
        # Four possible issues at ticks 2, 3, 5 and 6. Tick 8 allows five.
        for ticks in (6, 7, 8):
            legacy, candidate = rsp_report(), rsp_report()
            del legacy["rsp_blocks"]["issued"]
            for sample in (legacy, candidate):
                sample["fields"][0]["ticks"] = 3
                sample["fields"][1]["ticks"] = ticks
            result = self.run_comparison(legacy, candidate, ("--arg=--rsp-block-stats",))
            if ticks < 8:
                self.assertIn("available guest clocks", result)
            else:
                self.assertEqual(result["guest_ticks"], ticks)

    def test_rsp_clock_limit_counts_paired_words_once_per_clock(self):
        # The third clock is due at tick 5. Both arms issue five words.
        for ticks in (4, 5):
            off, on = paired_report(False), paired_report()
            # A host-only baseline leaves the clock check to the candidate.
            if ticks == 4:
                off = rsp_report(False)
                del off["rsp_blocks"]["issued"]
            for sample in (off, on):
                sample["fields"][0]["ticks"] = 3
                sample["fields"][1]["ticks"] = ticks
            result = self.run_comparison(off, on, (
                "--rsp-blocks", "off", "--rsp-blocks", "on",
            ), same_binary=ticks == 5)
            if ticks == 4:
                self.assertIn("available guest clocks", result)
                continue
            sample = result["builds"][1]["execution_samples"][0]
            self.assertEqual(sample["rsp_total_issued"], 5)
            self.assertEqual(sample["rsp_native_retirement_fraction"], 2 / 5)
            self.assertEqual(sample["rsp_blocks"], on["rsp_blocks"])

    def test_rsp_pairs_and_their_availability_must_agree(self):
        options = ("--arg=--rsp-block-stats",)
        other = paired_report(False)
        other["rsp_blocks"]["issue_pairs"] = 1
        self.assertIn("issue_pairs differs", self.run_comparison(paired_report(), other, options))
        old = paired_report(False)
        del old["rsp_blocks"]["block_words"], old["rsp_blocks"]["issue_pairs"]
        self.assertEqual(self.run_comparison(old, paired_report(), options)["guest_ticks"], 200)
        self.assertIn("issue_pairs changed", self.run_comparison(
            old, paired_report(), options, same_binary=True,
        ))
        # Losing both counters does not buy older reports extra host clocks.
        old = paired_report()
        del old["rsp_blocks"]["block_words"], old["rsp_blocks"]["issue_pairs"]
        self.assertIn("inconsistent RSP", self.run_comparison(paired_report(), old, options))

    def test_rsp_pairs_cannot_hide_missing_or_double_counted_work(self):
        stats = paired_report()["rsp_blocks"]
        for key in ("issue_pairs", "block_words"):
            partial = stats.copy()
            del partial[key]
            with self.assertRaisesRegex(ValueError, "schema"):
                bench.rsp_evidence({"rsp_blocks": partial}, True, "on", False)
            with self.assertRaisesRegex(ValueError, "integer"):
                bench.rsp_evidence({"rsp_blocks": dict(stats, **{key: True})}, True, "on", False)
        for changes in (
            {"block_words": 5},  # Only two clocks.
            {"block_words": 3},  # Not enough words for all generated issues and helpers.
            {"issue_pairs": 1},  # Three committed clocks in two host clocks.
            {"issue_pairs": 3},  # Too few words.
            {"interpreted_words": 3},  # A discarded helper still costs a host word.
            {"issued": dict(generated=1, helpers=2, jumps=0, outside=1)},  # Split a pair.
            {"issued": dict(generated=1, helpers=2, jumps=1, outside=1)},  # Paired J slot.
        ):
            with self.subTest(changes=changes), self.assertRaisesRegex(ValueError, "inconsistent RSP"):
                bench.rsp_evidence({"rsp_blocks": dict(stats, **changes)}, True, "on", False)

    def test_rsp_pairs_need_both_units_and_separate_clocks_for_discarded_work(self):
        for reason, changes in (
            # Four committed single issues use all four clocks.
            ("discarded", dict(runs=2, builds=2, compiled=2, clocks=4, block_words=7,
                               interpreted_words=3, issue_pairs=0,
                               issued=dict(generated=4, helpers=0, jumps=0, outside=1))),
            # No VU operations among the four generated scalar words.
            ("scalar only", dict(interpreted_words=0,
                                 issued=dict(generated=4, helpers=0, jumps=0, outside=1))),
            # Neither J can share its clock with the other J or either slot.
            ("two jumps", dict(runs=2, clocks=3, segment_calls=0, issue_pairs=1,
                               issued=dict(generated=0, helpers=2, jumps=2, outside=1))),
            # Two more scalar words on a discarded run need two more clocks.
            ("discarded scalars", dict(runs=2, builds=2, compiled=2, segment_calls=2,
                                       clocks=3, block_words=6)),
        ):
            off, on = paired_report(False), paired_report()
            on["rsp_blocks"].update(changes)
            off["rsp_blocks"]["issue_pairs"] = on["rsp_blocks"]["issue_pairs"]
            with self.subTest(reason=reason):
                error = self.run_comparison(off, on, ("--rsp-blocks", "off", "--rsp-blocks", "on"))
                self.assertIsInstance(error, str)
                self.assertIn("inconsistent RSP", error)

    def test_rsp_pairs_need_a_scalar_word_even_with_spare_clocks(self):
        # Two vector words per run. After promotion both show up in
        # logic_words. Even treating *all* earlier helpers as SU words
        # leaves only 4,094 scalar operations for 4,096 claimed pairs.
        on = paired_report()
        stats = on["rsp_blocks"]
        stats.update(runs=4096, clocks=4098, block_words=8192, segment_calls=0,
                     compiled=2, promotions=1, logic_words=4098, interpreted_words=4094,
                     issued=dict(generated=4098, helpers=4094, jumps=0, outside=1),
                     issue_pairs=4096)
        with self.assertRaisesRegex(ValueError, "inconsistent RSP issue pairs"):
            bench.rsp_evidence({"rsp_blocks": stats}, True, "on", False)

        # ADDIU + VXOR throughout, with VXOR generated only on the last run.
        stats.update(runs=2048, clocks=2048, block_words=4096, segment_calls=2048,
                     logic_words=1, interpreted_words=2047,
                     issued=dict(generated=2049, helpers=2047, jumps=0, outside=1),
                     issue_pairs=2048)
        result = bench.rsp_evidence({"rsp_blocks": stats}, True, "on", True)
        self.assertEqual(result["rsp_total_issued"], 4097)

    def test_rsp_jump_can_pair_with_a_preceding_vector_word(self):
        # VXOR + J, then a scalar slot. Two discarded scalar words
        # costs two further clocks. Two more words issue outside in one clock.
        on = paired_report()
        on["rsp_blocks"].update(runs=2, builds=2, compiled=2, segment_calls=2,
                                clocks=4, block_words=5, interpreted_words=1,
                                issued=dict(generated=1, helpers=1, jumps=1, outside=2))
        result = self.run_comparison(paired_report(False), on, ("--arg=--rsp-block-stats",))
        self.assertEqual(result["builds"][1]["execution_samples"][0]["rsp_total_issued"], 5)

    def test_same_executable_cannot_lose_its_rsp_issues_between_rounds(self):
        legacy = rsp_report()
        del legacy["rsp_blocks"]["issued"]
        completed = [SimpleNamespace(returncode=0, stdout=json.dumps(value).encode(), stderr=b"")
                     for value in (rsp_report(), legacy)]
        arguments = ["bench.py", "--runs", "2", "--fields", "2", "--rsp-blocks", "on",
                     "probe.z64", "same"]
        with (patch.object(sys, "argv", arguments),
              patch.object(bench, "executable_sha256", return_value="same-hash"),
              patch.object(bench.subprocess, "run", side_effect=completed),
              redirect_stdout(io.StringIO()) as output, self.assertRaises(SystemExit) as error):
            bench.main()
        self.assertEqual(output.getvalue(), "")
        self.assertIn("rsp_blocks.issued availability changed", error.exception.code)

    def test_generated_product_slot_does_not_require_a_scalar_call(self):
        # A hot J with a VMADH slot. One promoted run was discarded.
        candidate = rsp_report()
        stats = candidate["rsp_blocks"]
        stats.update(builds=2, compiled=3, promotions=1, product_words=3,
                     runs=2051, clocks=6151, segment_calls=0, interpreted_words=2048)
        stats["issued"].update(generated=2, helpers=2048, jumps=2050, outside=0)
        sample = bench.rsp_evidence(dict(candidate), True, "on", False)
        self.assertEqual(sample["rsp_total_issued"], 4100)
        self.assertEqual(sample["rsp_native_retirement_fraction"], 2 / 4100)
        with self.assertRaisesRegex(ValueError, "segment did not run"):
            bench.rsp_evidence(dict(candidate), True, "on", True)

        for change, error in (
            ({"promotions": False}, "integer"),
            ({"product_words": -1}, "integer"),
            ({"promotions": 0}, "inconsistent"),
            ({"promotions": 2}, "inconsistent"),  # Only one original plan.
            ({"compiled": 4}, "inconsistent"),  # More originals than entries.
            ({"product_words": 2}, "inconsistent"),  # Missing a host run.
            ({"product_words": 2054}, "inconsistent"),  # No room for every J.
            ({"issued": dict(stats["issued"], generated=4)}, "inconsistent"),
        ):
            with self.subTest(change=change), self.assertRaisesRegex(ValueError, error):
                bench.rsp_evidence({"rsp_blocks": dict(stats, **change)}, True, "on", False)

        for key in ("promotions", "product_words", "issued"):
            incomplete = dict(stats)
            del incomplete[key]
            with self.subTest(key=key), self.assertRaisesRegex(ValueError, "schema"):
                bench.rsp_evidence({"rsp_blocks": incomplete}, True, "on", False)

    def test_transfer_promotion_counts_generated_work_without_scalar_or_products(self):
        # One pair of transfers per run. One promoted run is discarded.
        stats = rsp_report()["rsp_blocks"]
        stats.update(builds=1, compiled=2, promotions=1, product_words=0, transfer_words=4,
                     runs=2049, clocks=4098, segment_calls=0, interpreted_words=4094)
        stats["issued"].update(generated=2, helpers=4094, jumps=0, outside=0)
        sample = bench.rsp_evidence({"rsp_blocks": stats}, True, "on", False)
        self.assertEqual(sample["rsp_total_issued"], 4096)
        with self.assertRaisesRegex(ValueError, "segment did not run"):
            bench.rsp_evidence({"rsp_blocks": stats}, True, "on", True)
        for change, error in (
            ({"transfer_words": False}, "integer"),
            ({"transfer_words": 0}, "inconsistent"),
            ({"product_words": 1}, "inconsistent"),  # Would exceed available clocks.
            ({"issued": dict(stats["issued"], generated=5)}, "inconsistent"),
        ):
            with self.subTest(change=change), self.assertRaisesRegex(ValueError, error):
                bench.rsp_evidence({"rsp_blocks": dict(stats, **change)}, True, "on", False)

    def test_vector_arithmetic_can_promote_alone_in_a_jump_slot(self):
        # J with a vector operation in its slot. Only the final slot ran in generated code.
        stats = rsp_report()["rsp_blocks"]
        stats.update(builds=2, compiled=2, promotions=1, product_words=0, transfer_words=0,
                     runs=2048, clocks=6143, segment_calls=0, interpreted_words=2047)
        stats["issued"].update(generated=1, helpers=2047, jumps=2048, outside=0)
        for counter in ("sum_words", "select_words", "logic_words", "move_words"):
            slot = dict(stats, sum_words=0, select_words=0, logic_words=0, move_words=0)
            slot[counter] = 1
            sample = bench.rsp_evidence({"rsp_blocks": slot}, True, "on", False)
            self.assertEqual(sample["rsp_total_issued"], 4096)
            for value, error in ((True, "integer"), (0, "inconsistent"), (4096, "inconsistent")):
                with self.subTest(counter=counter, value=value):
                    changed = {**slot, counter: value}
                    with self.assertRaisesRegex(ValueError, error):
                        bench.rsp_evidence({"rsp_blocks": changed}, True, "on", False)
            for missing in ("transfer_words", "logic_words", "move_words"):
                incomplete = slot.copy()
                del incomplete[missing]
                with self.subTest(missing=missing), self.assertRaisesRegex(ValueError, "schema"):
                    bench.rsp_evidence({"rsp_blocks": incomplete}, True, "on", False)

    def test_vector_counters_can_differ_by_build_but_cannot_disappear(self):
        current = rsp_report()
        current["rsp_blocks"].update(promotions=0, product_words=0)
        options = ("--arg=--rsp-block-stats",)
        latest = rsp_report()
        latest["rsp_blocks"].update(promotions=0, product_words=0, transfer_words=0)
        sums = rsp_report()
        sums["rsp_blocks"].update(promotions=0, product_words=0, transfer_words=0, sum_words=0)
        selections = rsp_report()
        selections["rsp_blocks"].update(sums["rsp_blocks"], select_words=0)
        logic = rsp_report()
        logic["rsp_blocks"].update(selections["rsp_blocks"], logic_words=0, move_words=0)
        reports = (rsp_report(), current, latest, sums, selections, logic)
        for old, new in zip(reports, reports[1:]):
            result = self.run_comparison(old, new, options)
            self.assertEqual(result["completed_vi_fields"], 2)
            self.assertIn("availability changed", self.run_comparison(
                new, old, options, same_binary=True,
            ))

    def test_unknown_malformed_and_inconsistent_rsp_counters_fail_closed(self):
        for changes, error in (
            ({"enabled": 1}, "schema"), ({"future": 1}, "schema"),
            ({"issued": None}, "schema"), ({"issued": {}}, "schema"),
            ({"runs": -1}, "integer"), ({"clocks": 2**64}, "integer"),
            ({"enabled": False}, "inconsistent"), ({"segment_calls": 0}, "inconsistent"),
            ({"runs": 10}, "inconsistent"), ({"compiled": 0}, "inconsistent"),
            ({"interpreted_words": 0}, "inconsistent"), ({"clocks": 2}, "inconsistent"),
        ):
            candidate = rsp_report()
            candidate["rsp_blocks"].update(changes)
            self.assertIn(error, self.run_comparison(
                rsp_report(), candidate, ("--arg=--rsp-block-stats",),
            ))
        for key, value, error in (
            ("extra", 0, "schema"), ("outside", False, "integer"),
            ("helpers", 0.5, "integer"), ("jumps", 3, "inconsistent"),
            ("generated", 100, "inconsistent"),
        ):
            candidate = rsp_report()
            candidate["rsp_blocks"]["issued"][key] = value
            self.assertIn(error, self.run_comparison(
                rsp_report(), candidate, ("--arg=--rsp-block-stats",),
            ))

    def test_missing_reference_evidence_and_zero_native_work_are_explicit(self):
        for ordinary, fraction in ((100, 0.0), (0, None)):
            with self.subTest(ordinary=ordinary):
                candidate = native_report()
                candidate["execution"].update(
                    zero_retirement_entries=2, native_retired=0,
                    reference_retired=ordinary, iterations=0, side_exits=0,
                )
                result = self.run_comparison(report(), candidate,
                                             ("--engine", "reference", "--engine", "native"))
                reference, native = [b["execution_samples"][0] for b in result["builds"]]
                self.assertIsNone(reference["stats"])
                self.assertIsNone(reference["cpu_total_retired"])
                self.assertIsNone(reference["cpu_native_retirement_fraction"])
                self.assertEqual(native["cpu_total_retired"], ordinary)
                self.assertEqual(native["cpu_native_retirement_fraction"], fraction)
                self.assertEqual(native["stats"]["zero_retirement_entries"], 2)
                self.assertIsNone(native["rsp_native_retirement_fraction"])

    def test_native_measurements_do_not_hide_guest_or_optional_observations(self):
        for key in ("state_digest", "memory", "save", "new_guest_field"):
            with self.subTest(key=key):
                baseline, candidate = native_report(), native_report()
                baseline[key], candidate[key] = {"value": 1}, {"value": 2}
                candidate["execution"]["compilation_ns"] += 1
                result = self.run_comparison(baseline, candidate,
                                             ("--engine", "native", "--engine", "native"))
                self.assertIn(f'"/{key}/value"', result)
        baseline, candidate = native_report(), native_report()
        baseline["eeprom_activity"], candidate["eeprom_activity"] = {"busy": 1}, {"busy": 2}
        self.assertEqual(self.run_comparison(
            baseline, candidate, ("--engine", "native", "--engine", "native"),
        ), "candidate: eeprom_activity differs between builds")

    def test_unknown_or_incomplete_execution_schemas_are_not_ignored(self):
        malformed = []
        for key in ("entries", "zero_retirement_entries", "fallback"):
            stats = native_report()["execution"]
            del stats[key]
            malformed.append(stats)
        for key, value in (("new_semantic_field", 1), ("engine", "future"), ("fallback", [])):
            stats = native_report()["execution"]
            stats[key] = value
            malformed.append(stats)
        stats = native_report()["execution"]
        stats["fallback"]["unknown"] = 0
        malformed.append(stats)
        for stats in [None, [], "native", *malformed]:
            with self.subTest(stats=stats):
                candidate = native_report()
                candidate["execution"] = stats
                self.assertIn("unsupported execution", self.run_comparison(
                    native_report(), candidate, ("--engine", "native", "--engine", "native"),
                ))

    def test_counter_types_ranges_and_productive_entries_are_checked(self):
        for key, value in (("native_retired", -1), ("entries", True),
                           ("compilation_ns", 1.5), ("compiled_bytes", 2**64)):
            with self.subTest(key=key, value=value):
                candidate = native_report()
                candidate["execution"][key] = value
                self.assertIn("expected an unsigned 64-bit integer", self.run_comparison(
                    native_report(), candidate, ("--engine", "native", "--engine", "native"),
                ))
        candidate = native_report()
        candidate["execution"]["fallback"]["data_guard"] = False
        self.assertIn("execution.fallback.data_guard", self.run_comparison(
            native_report(), candidate, ("--engine", "native", "--engine", "native"),
        ))
        for changes in ({"zero_retirement_entries": 3}, {"entries": 0},
                        {"native_retired": 0}, {"native_retired": 1}):
            with self.subTest(changes=changes):
                candidate = native_report()
                candidate["execution"].update(changes)
                self.assertIn("inconsistent native entry", self.run_comparison(
                    native_report(), candidate, ("--engine", "native", "--engine", "native"),
                ))

    def test_selected_engine_must_match_reported_evidence(self):
        self.assertIn("native engine requested but execution evidence is missing",
                      self.run_comparison(native_report(), report(),
                                          ("--engine", "native", "--engine", "native")))
        self.assertIn("reference engine requested but native execution evidence was reported",
                      self.run_comparison(report(), native_report()))

    def test_shared_legacy_engine_arguments_remain_supported(self):
        for options in (("--arg=--engine", "--arg=native"), ("--arg=--engine=native",)):
            with self.subTest(options=options):
                result = self.run_comparison(native_report(), native_report(), options)
                self.assertEqual([b["requested_engine"] for b in result["builds"]],
                                 ["native", "native"])

    def test_conflicting_or_incomplete_engine_selection_fails_before_launch(self):
        for options in (("--engine", "native"),
                        ("--arg=--require-native-retirement",),
                        ("--cpu-interval", "none"),
                        ("--cpu-interval", "none", "--cpu-interval", "stop:0"),
                        ("--arg=--cpu-interval=demand:0",),
                        ("--arg=--engine=native", "--cpu-interval", "stop:+1", "--cpu-interval", "none"),
                        ("--arg=--engine=native", "--cpu-interval", "demand:120", "--cpu-interval", "none"),
                        ("--rsp-blocks", "on"),
                        ("--rsp-blocks", "on", "--rsp-blocks", "off",
                         "--arg=--require-rsp-segment"),
                        ("--engine", "native", "--engine", "reference", "--arg=--engine=native"),
                        ("--arg=--engine",), ("--arg=--engine=unknown",),
                        ("--arg=--engine=native", "--arg=--engine=reference")):
            with self.subTest(options=options):
                arguments = ["bench.py", *options, "probe.z64", "base", "candidate"]
                with (patch.object(sys, "argv", arguments),
                      patch.object(bench.subprocess, "run") as run,
                      redirect_stderr(io.StringIO()), self.assertRaises(SystemExit) as error):
                    bench.main()
                self.assertEqual(error.exception.code, 2)
                run.assert_not_called()

    def test_per_round_execution_and_wall_samples_follow_rotated_builds(self):
        values = [native_report() for _ in range(4)]
        for value, enabled in zip(values, (False, True, True, False)):
            value.update(rsp_report(enabled))
        for value, compilation in zip(values, (100, 200, 300, 400)):
            value["execution"]["compilation_ns"] = compilation
        completed = [SimpleNamespace(returncode=0, stdout=json.dumps(value).encode(), stderr=b"")
                     for value in values]
        stdout = io.StringIO()
        arguments = ["bench.py", "--runs", "2", "--fields", "2", "--format", "json",
                     "--engine", "native", "--engine", "native",
                     "--rsp-blocks", "off", "--rsp-blocks", "on", "probe.z64", "base", "next"]
        with (patch.object(sys, "argv", arguments),
              patch.object(bench, "executable_sha256", side_effect=lambda path: path.name),
              patch.object(bench.subprocess, "run", side_effect=completed) as run,
              patch.object(bench.time, "perf_counter", side_effect=(1, 2, 10, 12, 20, 23, 30, 34)),
              redirect_stdout(stdout)):
            bench.main()
        result = json.loads(stdout.getvalue())
        self.assertEqual([Path(call.args[0][0]).name for call in run.call_args_list],
                         ["base", "next", "next", "base"])
        self.assertEqual([b["wall_seconds"] for b in result["builds"]], [[1, 4], [2, 3]])
        self.assertEqual([[s["stats"]["compilation_ns"] for s in b["execution_samples"]]
                          for b in result["builds"]], [[100, 400], [200, 300]])
        self.assertEqual([call.kwargs["env"]["PINCH64_NATIVE_RSP"] for call in run.call_args_list],
                         ["0", "1", "1", "0"])
        self.assertTrue(all(call.args[0].count("--rsp-block-stats") == 1
                            for call in run.call_args_list))
        self.assertEqual([b["requested_rsp_blocks"] for b in result["builds"]], ["off", "on"])

    def test_total_cpu_retirement_drift_in_a_later_round_fails_without_summary(self):
        first, second = native_report(), native_report()
        second["execution"].update(native_retired=76, reference_retired=25)
        completed = [SimpleNamespace(returncode=0, stdout=json.dumps(value).encode(), stderr=b"")
                     for value in (first, second)]
        stdout = io.StringIO()
        arguments = ["bench.py", "--runs", "2", "--fields", "2", "--format", "json",
                     "--engine", "native", "probe.z64", "same"]
        with (patch.object(sys, "argv", arguments),
              patch.object(bench, "executable_sha256", return_value="same-hash"),
              patch.object(bench.subprocess, "run", side_effect=completed) as run,
              redirect_stdout(stdout), self.assertRaises(SystemExit) as error):
            bench.main()
        self.assertEqual(run.call_count, 2)
        self.assertEqual(stdout.getvalue(), "")
        self.assertEqual(error.exception.code,
                         "same: total CPU retirements differ between native samples: baseline 100; current 101")

    def test_same_executable_can_run_reference_and_native(self):
        completed = [SimpleNamespace(returncode=0, stdout=json.dumps(value).encode(), stderr=b"")
                     for value in (report(), native_report())]
        arguments = ["bench.py", "--runs", "1", "--fields", "2", "--format", "json",
                     "--engine", "reference", "--engine", "native", "probe.z64", "same", "same"]
        with (patch.object(sys, "argv", arguments),
              patch.object(bench, "executable_sha256", return_value="same-hash"),
              patch.object(bench.subprocess, "run", side_effect=completed) as run,
              redirect_stdout(io.StringIO())):
            bench.main()
        ordinary, native = [call.args[0] for call in run.call_args_list]
        self.assertEqual(ordinary[0], native[0])
        self.assertNotIn("--engine", ordinary)
        index = native.index("--engine")
        self.assertEqual(native[index + 1], "native")

    def test_pointer_tokens_and_stable_object_order(self):
        difference = bench.first_difference(
            {"z": 1, "a~/": [False]}, {"z": 2, "a~/": [0]},
        )
        self.assertEqual(difference[0], "/a~0~1/0")
        self.assertIs(difference[1], False)
        self.assertEqual(type(difference[2]), int)
        self.assertEqual(bench.describe_difference(None, 0),
                         ' at JSON pointer "": baseline null; current 0')

    def test_value_and_path_previews_are_bounded_and_escape_controls(self):
        for text in ("x" * 10_000, "\n\x1b" * 10_000):
            message = bench.describe_difference({text: text}, {text: text + "!"})
            self.assertLess(len(message), 700)
            self.assertIn("(truncated)", message)
            self.assertNotIn("\n", message)
            self.assertNotIn("\x1b", message)
        self.assertEqual(bench.preview(list(range(10_000))), "<10000 array entries>")
        self.assertEqual(bench.preview({"payload": "x" * 10_000}), "<1 object members>")


class PairedBenchmarkSummaries(unittest.TestCase):
    def run_timed(self, elapsed, *, options=(), builds=("base", "candidate"),
                  reports=None, output_format="json", fingerprints=None, check_report=None):
        """Feed authored process times/reports in invocation order through the real CLI."""
        reports = reports if reports is not None else [report() for _ in elapsed]
        completed = [SimpleNamespace(returncode=0, stdout=json.dumps(value).encode(), stderr=b"")
                     for value in reports]
        clocks = [value for index, seconds in enumerate(elapsed)
                  for value in (index * 1000, index * 1000 + seconds)]
        arguments = ["--runs", str(len(elapsed) // len(builds)), "--fields", "2",
                     "--format", output_format, *options, "probe.z64", *builds]
        output = io.StringIO()
        with (patch.object(bench, "executable_sha256",
                           side_effect=fingerprints or (lambda path: path.name)),
              patch.object(bench.subprocess, "run", side_effect=completed) as run,
              patch.object(bench.time, "perf_counter", side_effect=clocks),
              redirect_stdout(output)):
            try:
                bench.main(arguments, check_report=check_report)
            except SystemExit:
                self.assertEqual(output.getvalue(), "")
                raise
        self.assertEqual(run.call_count, len(elapsed))
        result = output.getvalue()
        return (json.loads(result) if output_format == "json" else result), run.call_args_list

    def test_best_improves_while_paired_median_worsens_and_legacy_fields_are_preserved(self):
        # Invocation order: base, candidate; candidate, base; base, candidate.
        elapsed = (10, 5, 11, 10, 10, 12)
        legacy, _ = self.run_timed(elapsed)
        result, calls = self.run_timed(elapsed, options=("--baseline", "1"))
        self.assertEqual(set(legacy), {"format", "version", "requested_fields", "completed_requests",
                                      "completed_vi_fields", "guest_ticks", "halted", "builds"})
        self.assertEqual(result["version"], 1)
        self.assertEqual({key: value for key, value in result.items() if key != "paired_comparisons"},
                         legacy)
        self.assertEqual(set(legacy["builds"][0]), {
            "path", "executable_sha256", "requested_engine", "requested_rsp_blocks",
            "wall_seconds", "execution_samples", "best_wall_seconds", "vi_fields_per_second",
            "guest_ticks_per_second", "guest_clock_ratio",
        })
        self.assertEqual([Path(call.args[0][0]).name for call in calls],
                         ["base", "candidate", "candidate", "base", "base", "candidate"])
        self.assertEqual([build["wall_seconds"] for build in result["builds"]],
                         [[10, 10, 10], [5, 11, 12]])
        self.assertEqual([build["best_wall_seconds"] for build in result["builds"]], [10, 5])
        self.assertEqual(result["paired_comparisons"], [{
            "baseline_build_index": 1, "build_index": 2, "sample_count": 3,
            "descriptive_only": True,
            "process_wall": {
                "change_seconds": {"samples": [-5, 1, 2], "median": 1, "min": -5, "max": 2},
                "relative_change": {"samples": [-0.5, 0.1, 0.2], "median": 0.1,
                                    "min": -0.5, "max": 0.2},
            },
        }])
        old_text, _ = self.run_timed(elapsed, output_format="text")
        text, _ = self.run_timed(elapsed, options=("--baseline", "1"), output_format="text")
        self.assertNotIn("Paired", old_text)
        self.assertTrue(text.startswith(old_text))
        self.assertIn("3 same-round pairs, descriptive only", text)
        self.assertIn("process wall: median change +1 s; range [-5, +2] s; "
                      "median relative change +10.00%; range [-50.00%, +20.00%]", text)

    def test_relative_summary_uses_each_round_denominator_and_even_medians(self):
        changes = bench.paired_elapsed_changes([1, 10, 100], [2, 8, 90])
        self.assertEqual(changes["change_seconds"],
                         {"samples": [1, -2, -10], "median": -2, "min": -10, "max": 1})
        # Dividing either median by median(baseline) would incorrectly give -20%.
        self.assertEqual(changes["relative_change"],
                         {"samples": [1, -0.2, -0.1], "median": -0.1, "min": -0.2, "max": 1})
        changes = bench.paired_elapsed_changes([2, 4], [3, 2])
        self.assertEqual(changes["change_seconds"]["median"], -0.5)
        self.assertEqual(changes["relative_change"]["median"], 0)

    def test_second_baseline_pairs_rotated_positions_even_for_one_path_and_different_modes(self):
        a, b, c = rsp_report(False), native_report(), rsp_report()
        b.update(rsp_report(False))
        checked = []
        result, calls = self.run_timed(
            (4, 8, 12, 10, 5, 15, 18, 9, 6), builds=("same", "same", "same"),
            reports=(a, b, c, b, c, a, c, a, b), options=(
                "--baseline", "2", "--engine", "reference", "--engine", "native",
                "--engine", "reference", "--rsp-blocks", "off", "--rsp-blocks", "off",
                "--rsp-blocks", "on",
            ), check_report=lambda guest, evidence: checked.append((guest, evidence)),
        )
        self.assertEqual(len(checked), 9)
        self.assertEqual([build["wall_seconds"] for build in result["builds"]],
                         [[4, 15, 9], [8, 10, 6], [12, 5, 18]])
        self.assertEqual([call.kwargs["env"]["PINCH64_NATIVE_RSP"] for call in calls],
                         ["0", "0", "1", "0", "1", "0", "1", "0", "0"])
        first, third = result["paired_comparisons"]
        self.assertEqual([item["baseline_build_index"] for item in (first, third)], [2, 2])
        self.assertEqual([item["build_index"] for item in (first, third)], [1, 3])
        self.assertEqual(first["process_wall"]["change_seconds"],
                         {"samples": [-4, 5, 3], "median": 3, "min": -4, "max": 5})
        self.assertEqual(third["process_wall"]["change_seconds"],
                         {"samples": [4, -5, 12], "median": 4, "min": -5, "max": 12})
        self.assertEqual(first["process_wall"]["relative_change"],
                         {"samples": [-0.5, 0.5, 0.5], "median": 0.5, "min": -0.5, "max": 0.5})
        self.assertEqual(third["process_wall"]["relative_change"],
                         {"samples": [0.5, -0.5, 2], "median": 0.5, "min": -0.5, "max": 2})
        for build, expected in zip(result["builds"], (None, b["execution"], None)):
            self.assertEqual([entry["stats"] for entry in build["execution_samples"]], [expected] * 3)

    def test_single_sample_is_explicitly_descriptive_in_text_and_json(self):
        options = ("--baseline", "1")
        result, _ = self.run_timed((8, 6), options=options)
        pair = result["paired_comparisons"][0]
        self.assertEqual(pair["sample_count"], 1)
        self.assertIs(pair["descriptive_only"], True)
        self.assertEqual(pair["process_wall"], {
            "change_seconds": {"samples": [-2], "median": -2, "min": -2, "max": -2},
            "relative_change": {"samples": [-0.25], "median": -0.25, "min": -0.25, "max": -0.25},
        })
        text, _ = self.run_timed((8, 6), options=options, output_format="text")
        self.assertIn("single sample, descriptive only", text)
        self.assertIn("candidate minus baseline; negative is less time", text)
        self.assertIn("median relative change -25.00%", text)

    def test_matching_cpu_interval_has_separate_changes_and_retains_raw_evidence(self):
        options = ("--baseline", "1", "--arg=--engine=native",
                   "--cpu-interval", "demand:1", "--cpu-interval", "stop:1")
        reports = [interval_report(policy) for policy in ("demand", "stop", "stop", "demand")]
        for value, nanoseconds in zip(reports, (20_000_000, 30_000_000, 20_000_000, 40_000_000)):
            value["execution"]["interval"]["elapsed_ns"] = nanoseconds
        result, _ = self.run_timed((8, 6, 5, 4), options=options, reports=reports,
                                   builds=("same", "same"))
        pair = result["paired_comparisons"][0]
        self.assertEqual(pair["sample_count"], 2)
        self.assertEqual(pair["process_wall"]["change_seconds"],
                         {"samples": [-2, 1], "median": -0.5, "min": -2, "max": 1})
        span = pair["cpu_interval"]
        self.assertEqual((span["after_request"], span["baseline_policy"], span["candidate_policy"]),
                         (1, "demand", "stop"))
        self.assertAlmostEqual(span["change_seconds"]["median"], -0.005)
        self.assertAlmostEqual(span["change_seconds"]["min"], -0.02)
        self.assertAlmostEqual(span["change_seconds"]["max"], 0.01)
        for actual, expected in zip(span["relative_change"]["samples"], (0.5, -0.5)):
            self.assertAlmostEqual(actual, expected)
        self.assertAlmostEqual(span["relative_change"]["median"], 0)
        self.assertEqual([[entry["stats"]["interval"]["elapsed_ns"] for entry in build["execution_samples"]]
                          for build in result["builds"]], [[20_000_000, 40_000_000], [30_000_000, 20_000_000]])
        text, _ = self.run_timed((8, 6, 5, 4), options=options, reports=reports, output_format="text")
        self.assertIn("CPU interval after request 1 (demand to stop)", text)
        self.assertIn("process wall: median change -0.5 s", text)
        self.assertIn("median change -0.005 s", text)

    def test_invalid_baseline_and_incomparable_intervals_fail_before_launch(self):
        bad_options = [("--baseline", value) for value in ("0", "-1", "3", "1.5", "base")]
        bad_options.extend(("--baseline", "1", "--arg=--engine=native",
                            "--cpu-interval", before, "--cpu-interval", after)
                           for before, after in (("none", "stop:1"), ("demand:1", "none"),
                                                 ("demand:0", "stop:1")))
        for options, builds in [*((options, ("base", "candidate")) for options in bad_options),
                                (("--baseline", "1"), ("base",))]:
            with (self.subTest(options=options, builds=builds),
                  patch.object(bench, "executable_sha256") as fingerprint,
                  patch.object(bench.subprocess, "run") as run,
                  redirect_stderr(io.StringIO()) as error_output,
                  redirect_stdout(io.StringIO()) as output, self.assertRaises(SystemExit) as error):
                bench.main([*options, "probe.z64", *builds])
            self.assertEqual(error.exception.code, 2)
            self.assertIn("--baseline", error_output.getvalue())
            self.assertEqual(output.getvalue(), "")
            fingerprint.assert_not_called()
            run.assert_not_called()

    def test_missing_or_inconsistent_cpu_interval_evidence_has_no_paired_summary(self):
        options = ("--baseline", "1", "--arg=--engine=native",
                   "--cpu-interval", "demand:1", "--cpu-interval", "stop:1")
        bad = [report(), native_report()]
        for change in ({"policy": "demand"}, {"after_request": 0}, {"status": "not_reached"},
                       {"reference_retired": 9}, {"elapsed_ns": 3_000_000_000}):
            candidate = interval_report()
            candidate["execution"]["interval"].update(change)
            bad.append(candidate)
        for candidate in bad:
            with self.subTest(candidate=candidate), self.assertRaises(SystemExit):
                self.run_timed((1, 1), options=options, reports=(interval_report("demand"), candidate))
        # Zero is representable in the old raw evidence but cannot support elapsed ratios.
        for index in (0, 1):
            reports = [interval_report("demand"), interval_report()]
            reports[index]["execution"]["interval"]["elapsed_ns"] = 0
            with self.subTest(zero_index=index), self.assertRaisesRegex(SystemExit, "finite positive"):
                self.run_timed((1, 1), options=options, reports=reports)
            result, _ = self.run_timed((1, 1), options=options[2:], reports=reports)
            self.assertNotIn("paired_comparisons", result)

    def test_invalid_process_times_and_invalid_pairs_fail_without_summary(self):
        for value in (0, -1, float("nan"), float("inf"), -float("inf")):
            for index in (0, 1):
                elapsed = [1, 1]
                elapsed[index] = value
                with self.subTest(value=value, index=index), self.assertRaisesRegex(
                        SystemExit, "process wall time must be finite and positive"):
                    self.run_timed(elapsed, options=("--baseline", "1"))
        for before, after in (([], []), ([1], []), ([1], [1, 2]), (None, [1])):
            with self.subTest(before=before, after=after), self.assertRaisesRegex(ValueError, "count"):
                bench.paired_elapsed_changes(before, after)
        for value in (0, -1, float("nan"), float("inf"), True, "1"):
            for before, after in (([value], [1]), ([1], [value])):
                with self.subTest(before=before, after=after), self.assertRaisesRegex(ValueError, "finite positive"):
                    bench.paired_elapsed_changes(before, after)
        for before, after in (([1e-300], [1e300]), ([1, 1], [1e308, 1e308])):
            with self.subTest(before=before, after=after), self.assertRaisesRegex(ValueError, "changes must be finite"):
                bench.paired_elapsed_changes(before, after)

    def test_baseline_selection_preserves_guest_identity_and_rsp_guards(self):
        changed = report()
        changed["fields"][1]["audio"]["sha256"] = "3333"
        with self.assertRaisesRegex(SystemExit, "candidate: cartridge report differs from base"):
            self.run_timed((1, 1), options=("--baseline", "2"), reports=(report(), changed))
        with self.assertRaisesRegex(SystemExit, "executable changed"):
            self.run_timed((1, 1), options=("--baseline", "1"),
                           fingerprints=("base-hash", "candidate-hash", "base-hash", "changed"))
        with self.assertRaisesRegex(SystemExit, "rsp_blocks.enabled disagrees"):
            self.run_timed((1, 1), options=("--baseline", "1", "--rsp-blocks", "off", "--rsp-blocks", "on"),
                           reports=(rsp_report(False), rsp_report(False)))


if __name__ == "__main__":
    unittest.main()
