#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Tests for the verdict of `native_trial.py`. Run with `python3 -I`."""
import copy
from pathlib import Path
import runpy
import unittest

trial = runpy.run_path(str(Path(__file__).with_name("native_trial.py")))
GOOD = {
    "interpreted_status": 0, "compiled_status": 0, "replay_status": 0, "replay_ran": (900, 100),
    "interpreted": {"state_digest": "ab", "fields": [1, 2]},
    "compiled": {"state_digest": "ab", "fields": [1, 2]},
    "identity": {"retired": 1000, "faults": 3, "starts": 1, "checkpoints": 7},
    "share": {"retired": 1000, "faults": 3, "compiled": 950, "stepped_inside": 20,
              "stepped_outside": 10, "interpreted": 20},
}


class Verdict(unittest.TestCase):
    def failing(self, *changes):
        facts = copy.deepcopy(GOOD)
        for *path, name, value in changes:
            place = facts
            for step in path:
                place = place[step]
            place[name] = value
        conditions = trial["verdict"](facts)
        return [name for name, holds in conditions.items() if not holds]

    def test_exactly_the_threshold_passes(self):
        self.assertEqual(self.failing(), [])

    def test_each_condition_fails_by_itself(self):
        for changes, name in [
            ([("compiled_status", 1)], "runs_succeeded"),
            ([("replay_status", 1)], "every_checkpoint_matches"),
            ([("identity", "checkpoints", 0)], "every_checkpoint_matches"),
            ([("compiled", "fields", [1, 3])], "report_equal"),
            ([("identity", "retired", 1001)], "same_instructions"),
            ([("identity", "starts", 2)], "one_start"),
            ([("replay_ran", (0, 0))], "replay_ran_compiled"),
            ([("share", "interpreted", 21)], "parts_add_up"),
            ([("share", "compiled", 949), ("share", "interpreted", 21)], "share_reached"),
        ]:
            with self.subTest(name):
                self.assertEqual(self.failing(*changes), [name])

    def test_another_final_state_fails(self):
        self.assertEqual(self.failing(("compiled", "state_digest", "cd")),
                         ["final_state_equal", "report_equal"])

    def test_a_missing_state_is_not_an_equal_one(self):
        self.assertEqual(self.failing(("compiled", "state_digest", None),
                                      ("interpreted", "state_digest", None)),
                         ["final_state_equal"])

    def test_a_replay_says_what_it_ran(self):
        line = "hybrid engine: Counters { interpreted: 12, native: 345, native_calls: 6 }"
        self.assertEqual(trial["ran_compiled"](line), (345, 12))
        self.assertEqual(trial["ran_compiled"]("no such line"), (0, 0))


if __name__ == "__main__":
    unittest.main()
