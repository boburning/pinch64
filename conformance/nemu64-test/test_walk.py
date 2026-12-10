# SPDX-License-Identifier: GPL-3.0-or-later
"""Parser checks using the pinned ROM's src/tests/mod.rs output format."""

import unittest

from walk import results


class ResultsTests(unittest.TestCase):
    def test_complete_summary_preserves_test_order_and_blocked_results(self):
        output = (
            "Running First...\nSkipping Blocked...\nRunning Last...\n"
            "n64-systemtest 0.1.0 (base=1 timing=0 cycle=0 cp0-hazards=0)\n"
            "Finished in 3.37s. Base: Failed 0 of 4 tests (100% success rate)\n"
            "\nSlowest tests: First (1.00s), Last (0.50s)\n"
        )
        self.assertEqual(results(output, {"Blocked": "unsupported operation"}), [
            {"name": "First", "status": "pass"},
            {"name": "Blocked", "status": "blocked", "stop": "unsupported operation"},
            {"name": "Last", "status": "pass"},
        ])

    def test_all_categories_contribute_to_the_failure_count(self):
        output = (
            "Running CPU...\nRunning Clock...\nRunning Pipeline...\n"
            "Test 'Pipeline' failed with exception: AddressError\n\n"
            "Running Hazard...\nRunning Quirk...\n"
            "Test 'Quirk' with unknown arguments failed: incorrect result\n\n"
            "Finished in 1.00s. Base: Failed 0 of 2 tests (100% success rate)\n"
            "Timing: Failed 0 of 3 tests (100% success rate)\n"
            "Cycle: Failed 1 of 4 tests (75% success rate)\n"
            "CP0-hazards: Failed 0 of 5 tests (100% success rate)\n"
            "Poorly-understood-quirk: Failed 1 of 6 tests (83% success rate)\n"
        )
        parsed = results(output, {})
        self.assertEqual([test["status"] for test in parsed], [
            "pass", "pass", "fail", "pass", "fail",
        ])
        self.assertEqual(parsed[2]["failures"], [
            {"input": None, "message": "AddressError", "kind": "exception"},
        ])

    def test_a_summary_can_begin_with_a_non_base_category(self):
        output = (
            "Running Clock...\n"
            "Finished in 1.00s. Timing: Failed 0 of 2 tests (100% success rate)\n"
        )
        self.assertEqual(results(output, {}), [{"name": "Clock", "status": "pass"}])

    def test_multiline_failure_and_repeated_names_remain_distinct(self):
        output = (
            "Running Repeated...\n"
            "Test 'Repeated' with '7' failed: wrong value\nexpected 8, got 7\n\n"
            "Running Repeated...\n"
            "Finished in 1.00s. Base: Failed 1 of 3 tests (66% success rate)\n"
        )
        self.assertEqual(results(output, {}), [
            {"name": "Repeated", "status": "fail", "failures": [
                {"input": "7", "message": "wrong value\nexpected 8, got 7"},
            ]},
            {"name": "Repeated", "status": "pass", "occurrence": 2},
        ])

    def test_missing_truncated_or_inconsistent_summary_is_rejected(self):
        complete = "Finished in 1.00s. Base: Failed 0 of 1 tests (100% success rate)\n"
        for summary in [
            "", "Finished in", "Finished in 1.00s.\n", "Finished in 1.00s. \n",
            "Finished in 1.00s. Base: Failed 0 of 1\n", complete.rstrip("\n"),
            complete.replace("Failed 0 of 1", "Failed 0 of 0"),
            complete.replace("Failed 0 of 1", "Failed 2 of 1"),
            complete.replace("100%", "99%"),
            complete.replace("Base:", "Unknown:"),
            complete + "Timing: Failed 0 of",  # A later category is truncated.
            complete + "Base: Failed 0 of 1 tests (100% success rate)\n",
            complete.replace("Base:", "Cycle:")
            + "Timing: Failed 0 of 1 tests (100% success rate)\n",
        ]:
            with self.subTest(summary=summary), self.assertRaisesRegex(SystemExit, "summary"):
                results("Running Example...\n" + summary, {})

    def test_failure_count_mismatch_is_rejected_in_both_directions(self):
        for failure, summary in [
            ("", "Base: Failed 1 of 1 tests (0% success rate)\n"),
            ("Test 'Example' failed: wrong value\n\n",
             "Base: Failed 0 of 1 tests (100% success rate)\n"),
        ]:
            with self.subTest(failure=failure), self.assertRaisesRegex(SystemExit, "disagrees"):
                results("Running Example...\n" + failure + "Finished in 1.00s. " + summary, {})


if __name__ == "__main__":
    unittest.main()
