# SPDX-License-Identifier: GPL-3.0-or-later
"""Cumulative emulation-thread samples paired with a six-request route."""
import json
from pathlib import Path
import runpy
import subprocess
import sys
import tempfile
import unittest

SCRIPT = Path(__file__).with_name("route_thread.py")
tool = runpy.run_path(str(SCRIPT))
Refusal = tool["Refusal"]
ALIGN = "private-onset"
ROUTE = "ab" * 32
PROGRAM = "cd" * 32

# First match on request 1 (zero-based), confirmed on 2. After onset
# CPU costs are 10, 21, 35 and 1000 ns. Column five can even decrease.
ROWS = [
    b"fieldcpu 100 200 0 0 8 0 0 0 0 0 0\n",
    b"fieldcpu 800 900 2 3 5 1 10 2 0 2 0\n",
    b"fieldcpu 810 940 2 3 4 1 10 2 0 2 0\n",
    b"fieldcpu 831 990 3 4 -2 1 10 2 0 3 0\n",
    b"fieldcpu 866 1100 3 4 90 2 12 3 1 3 2\n",
    b"fieldcpu 1866 2400 8 5 8000 3 15 3 2 5 2\n",
]
LOG = b"private diagnostic \xff\n".join(ROWS)


def report():
    rows = [{"index": i, "ticks": i * 250, "outcome": "field",
             "scanout": {"capture_stage": "renderer_scanout", "width": 320, "height": 240,
                         "rgb_sha256": "a" * 64}} for i in range(1, 7)]
    rows[0].update(outcome="no_field", scanout=None)
    action = {"kind": "wait", "name": ALIGN, "armed_request": 0, "status": "matched",
              "request": 1, "last_request": 2, "ticks": 500, "distance": 0}
    return {
        "format": "pinch64-cartridge-run", "version": 2, "cartridge_sha256": PROGRAM,
        "input": {"source": "route", "route_sha256": ROUTE}, "renderer": "device",
        "expansion_pak": True, "halt": None, "requested_fields": 9, "fields": rows,
        "route": {"sha256": ROUTE, "grid": "32x24", "status": "completed", "actions": [action]},
    }


def measure(log=LOG, *, run=None, skip=0, fields=2, align=ALIGN):
    return tool["measure"](report() if run is None else run, log, align, skip, fields)


class Thread(unittest.TestCase):
    def test_baseline_is_first_match_not_hold_confirmation(self):
        self.assertEqual(measure(), {
            "format": "pinch64-route-thread", "version": 1, "fields": 2, "skip": 0,
            "thread_cpu_ns": 31, "monotonic_ns": 90, "thread_cpu_ns_per_field": 16,
            "cpu_exceeds_monotonic": False})
        self.assertEqual(measure(fields=1)["thread_cpu_ns"], 10)
        self.assertEqual(measure(skip=1)["thread_cpu_ns"], 56)
        self.assertEqual(measure(skip=1)["monotonic_ns"], 160)
        self.assertEqual(measure(skip=3, fields=1)["thread_cpu_ns"], 1000)
        self.assertEqual(measure(fields=4)["thread_cpu_ns_per_field"], 267)

    def test_large_integer_clocks_and_shorter_elapsed_are_visible(self):
        high = 2**63 - 1
        later = LOG.replace(b"1866 2400", f"{high} 2400".encode())
        result = measure(later, fields=4)
        self.assertEqual(result["thread_cpu_ns"], high - 800)
        self.assertEqual(result["thread_cpu_ns_per_field"], 2**61 - 200)
        self.assertEqual(result["monotonic_ns"], 1500)
        self.assertTrue(result["cpu_exceeds_monotonic"])

    def test_require_all_requests_in_order_even_outside_the_span(self):
        for log in (b"", b"".join(ROWS[1:]), LOG + ROWS[-1], LOG[:-1],
                    LOG.replace(ROWS[1], ROWS[2]), LOG.replace(ROWS[4], ROWS[3]),
                    LOG.replace(b"1866 2400", b"1866 1099"),
                    LOG.replace(b"100 200", b"801 200"),
                    LOG.replace(b"1866 2400", b"866 2400")):
            with self.subTest(log=log), self.assertRaises(Refusal):
                measure(log)

    def test_no_counter_resets_spelling_changes_or_partial_records(self):
        for bad in (b" " + ROWS[0], b"prefix" + ROWS[0], ROWS[0].replace(b" ", b"\t"),
                    ROWS[0][:-3] + b"\n", ROWS[0][:-1] + b" 12\n",
                    b"fieldcpu " + b"9" * 5000 + b"\n"):
            with self.subTest(prefix=bad[:30]), self.assertRaises(Refusal):
                measure(LOG.replace(ROWS[0], bad))
        for column, value in [(1, b"+100"), (1, b"0"), (2, b"-1"), (2, b"0200"),
                              (1, b"1_00"), (3, b"3"), (5, b"-0"), (6, b"-1"),
                              (8, b"3"), (11, b"1"), (2, b"9223372036854775808"),
                              (5, b"-9223372036854775809"), (9, b"18446744073709551616")]:
            row = ROWS[0].split()
            row[column] = value
            with self.subTest(column=column, value=value), self.assertRaises(Refusal):
                measure(LOG.replace(ROWS[0], b" ".join(row) + b"\n"))

    def test_no_substituting_another_action_or_shortening_the_span(self):
        for options in ({"skip": 3}, {"skip": -1}, {"fields": True}, {"fields": 0},
                        {"fields": 2**32}, {"align": "absent"}):
            with self.subTest(options=options), self.assertRaises(Refusal):
                measure(**options)
        for target, change in [("match", {"armed_request": 1}), ("match", {"ticks": 499}),
                               ("route", {"status": "interrupted"}), ("report", {"halt": {}}),
                               ("report", {"renderer": None}), (2, {"scanout": None}),
                               (3, {"outcome": "no_field"}), (4, {"outcome": "no_field"}),
                               (5, {"ticks": 100}), (5, {"index": 5})]:
            run = report()
            route = run["route"]
            row = (run["fields"][target] if type(target) is int else
                   {"report": run, "route": route, "match": route["actions"][0]}[target])
            row.update(change)
            with self.subTest(target=target, change=change), self.assertRaises(Refusal):
                measure(run=run, skip=2, fields=1)

    def test_cli_prints_only_counts_or_private_safe_errors(self):
        with tempfile.TemporaryDirectory() as folder:
            data, log = (Path(folder) / name for name in ("secret-one", "secret-two"))
            data.write_text(json.dumps(report()))
            log.write_bytes(LOG)

            def invoke(*extra):
                result = subprocess.run([sys.executable, "-I", "-B", str(SCRIPT), "--align", ALIGN,
                                         "--fields", "2", str(data), str(log), *extra],
                                        capture_output=True, text=True)
                for secret in ("private", "secret", PROGRAM, ROUTE, folder, "Traceback"):
                    self.assertNotIn(secret, result.stdout + result.stderr)
                return result

            result = invoke()
            self.assertEqual(result.returncode, 0)
            self.assertEqual(json.loads(result.stdout), measure())
            self.assertEqual(result.stderr, "")
            self.assertEqual(invoke("--secret").returncode, 2)
            self.assertEqual(invoke("--skip", "03").returncode, 2)
            log.write_bytes(LOG + b"private fieldcpu\n")
            self.assertEqual(invoke().returncode, 2)
            log.unlink()
            self.assertEqual(invoke().returncode, 2)


if __name__ == "__main__":
    unittest.main()
