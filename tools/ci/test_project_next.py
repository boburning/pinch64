# SPDX-License-Identifier: GPL-3.0-or-later
"""Synthetic scenarios using real issue numbers, never live claims or mutations."""

import copy
import io
import json
import unittest
from unittest.mock import patch

import project_next as choose
import project_status as status
import project_work as work


WHEN = "2026-12-29T18:00:00+00:00"


def issue(number, priority=None, *, parent=None, children=0, labels=(), state="open", reason=None):
    names = list(labels)
    if priority:
        names.append("priority:" + priority)
    value = {
        "number": number, "title": f"Synthetic issue {number}", "state": state, "state_reason": reason,
        "url": f"https://api.github.com/{choose.API}/issues/{number}",
        "html_url": f"{choose.WEB}/issues/{number}", "updated_at": WHEN,
        "labels": [{"name": name} for name in names],
        "sub_issues_summary": {"total": children, "completed": 0, "percent_completed": 0},
        "issue_dependencies_summary": {"blocked_by": 0, "total_blocked_by": 0, "blocking": 0, "total_blocking": 0},
    }
    if parent:
        value["parent_issue_url"] = f"https://api.github.com/{choose.API}/issues/{parent}"
    return value


class ReadOnlyAPI:
    def __init__(self, issues, dependencies=None):
        self.items = {row["number"]: copy.deepcopy(row) for row in issues}
        self.dependencies = dependencies or {}
        for number, blockers in self.dependencies.items():
            summary = self.items[number]["issue_dependencies_summary"]
            summary["total_blocked_by"] = len(blockers)
            summary["blocked_by"] = sum(self.items[n]["state"] == "open" for n in blockers)
        self.extra, self.calls = {}, []
        self.reads = self.writes = 0
        self.listing = None

    def rest(self, path, method="GET", payload=None):
        self.calls.append((method, path))
        if method != "GET" or payload is not None:
            self.writes += 1
            raise AssertionError("Selection must not write")
        self.reads += 1
        if path in self.extra:
            value = self.extra[path]
            if isinstance(value, Exception):
                raise value
            return copy.deepcopy(value)
        number = int(path.rsplit("/", 1)[1])
        if number not in self.items:
            raise status.GitHubError("Parent unavailable", 404)
        return copy.deepcopy(self.items[number])

    def paginate(self, path, *, max_pages=100):
        self.calls.append(("GET", path))
        self.reads += 1
        if max_pages != choose.MAX_PAGES:
            raise AssertionError("Selection reads must be bounded")
        if path in self.extra:
            value = self.extra[path]
            if isinstance(value, Exception):
                raise value
            return copy.deepcopy(value)
        if path == choose.OPEN:
            return copy.deepcopy(self.listing if self.listing is not None else
                                 [row for row in self.items.values() if row["state"] == "open"])
        number = int(path.split("/issues/", 1)[1].split("/", 1)[0])
        return copy.deepcopy([self.items[n] for n in self.dependencies.get(number, [])])


def selected(result):
    return [row["issue"] for row in result["candidates"]]


class SelectionTest(unittest.TestCase):
    def run_query(self, api, *args, **kwargs):
        with patch.object(choose, "utc_now", return_value=WHEN):
            result = choose.candidates(api, *args, **kwargs)
        self.assertEqual(api.writes, 0)
        self.assertTrue(all(method == "GET" for method, _ in api.calls))
        return result


class Ordering(SelectionTest):
    def test_fresh_agent_gets_priority_source_and_scoped_next_action(self):
        api = ReadOnlyAPI([issue(4, "now", children=1), issue(2394, parent=4)])
        result = self.run_query(api)
        self.assertEqual(selected(result), [2394])
        candidate = result["candidates"][0]
        self.assertEqual(candidate["priority_source"]["issue"], 4)
        self.assertEqual(candidate["ancestors"], [4])
        self.assertIn("context 2394", candidate["next_context"])
        self.assertEqual(result["initiatives"][0]["issue"], 4)
        self.assertEqual(api.reads, 1)

    def test_explicit_child_priority_overrides_inheritance_and_unranked_is_not_normal(self):
        api = ReadOnlyAPI([issue(4, "now", children=2), issue(2230, "later", parent=4),
                           issue(2394, parent=4), issue(2350)])
        result = self.run_query(api)
        self.assertEqual(selected(result), [2394, 2230])
        self.assertEqual(result["candidates"][1]["priority_source"]["issue"], 2230)
        self.assertEqual(result["counts"]["unranked"], 1)

    def test_parent_pause_dominates_child_override_and_urgent(self):
        api = ReadOnlyAPI([issue(4, "later", children=1, labels=["work:paused"]),
                           issue(2394, "now", parent=4, labels=["work:urgent"])])
        result = self.run_query(api)
        self.assertEqual(selected(result), [])
        self.assertEqual(result["bypassed"][0]["issue"], 2394)
        self.assertIn("Paused by #4", result["bypassed"][0]["reasons"][0])

    def test_closest_parent_rank_and_any_ancestor_pause(self):
        api = ReadOnlyAPI([issue(3, "later", children=1, labels=["work:paused"]),
                           issue(4, "next", parent=3, children=1), issue(2394, parent=4)])
        result = self.run_query(api)
        row = next(x for x in result["bypassed"] if x["issue"] == 2394)
        self.assertEqual(row["priority"], "next")
        self.assertEqual(row["priority_source"]["issue"], 4)
        self.assertIn("Paused by #3", row["reasons"][0])

    def test_each_query_adopts_owner_promotion_demotion_pause_and_resume(self):
        api = ReadOnlyAPI([issue(2394, "next"), issue(2350, "now")])
        self.assertEqual(selected(self.run_query(api)), [2350, 2394])
        api.items[2394]["labels"] = [{"name": "priority:now"}]
        api.items[2350]["labels"] = [{"name": "priority:later"}]
        self.assertEqual(selected(self.run_query(api)), [2394, 2350])
        api.items[2394]["labels"].append({"name": "work:paused"})
        self.assertEqual(selected(self.run_query(api)), [2350])
        api.items[2394]["labels"].pop()
        self.assertEqual(selected(self.run_query(api)), [2394, 2350])

    def test_urgent_is_specific_and_distinct_from_strategic_priority(self):
        api = ReadOnlyAPI([issue(4, "now", children=1, labels=["work:urgent"]),
                           issue(2394, parent=4), issue(2364, labels=["work:urgent"])])
        result = self.run_query(api)
        self.assertEqual(selected(result), [2364, 2394])
        self.assertIsNone(result["candidates"][0]["priority"])
        self.assertFalse(result["candidates"][1]["urgent"])

    def test_four_same_observations_agree_but_do_not_claim(self):
        inputs = [issue(2394, "now"), issue(2232, "next"), issue(2230, "next")]
        packets = [self.run_query(ReadOnlyAPI(order)) for order in
                   (inputs, inputs[::-1], [inputs[1], inputs[0], inputs[2]], inputs)]
        self.assertTrue(all(packet == packets[0] for packet in packets))
        self.assertEqual(selected(packets[0]), [2394, 2230, 2232])
        self.assertIn("not an atomic snapshot", " ".join(packets[0]["limits"]))

    def test_environment_claim_and_overlap_skips_do_not_change_priority(self):
        api = ReadOnlyAPI([issue(12, "now"), issue(2394, "now"), issue(2232, "next"), issue(2364, "next")])
        before = copy.deepcopy(api.items)
        result = self.run_query(api, skips=["12:physical Android device unavailable",
                                           "2394:active claim belongs to another session",
                                           "2232:overlapping write scope under integration"])
        self.assertEqual(selected(result), [2364])
        self.assertEqual({x["issue"] for x in result["bypassed"]}, {12, 2394, 2232})
        self.assertEqual(api.items, before)
        self.assertTrue(all(x["priority"] for x in result["bypassed"]))

    def test_terminated_agent_is_not_inferred_released_from_a_status_label(self):
        result = self.run_query(ReadOnlyAPI([issue(2394, "now", labels=["status:in-progress"])]))
        self.assertEqual(result["candidates"][0]["requested_status"], "In progress")
        self.assertIn("overdue claim never grants takeover", " ".join(result["limits"]))

    def test_specialist_can_assess_valuable_work_outside_its_usual_area(self):
        result = self.run_query(ReadOnlyAPI([issue(2394, "now", labels=["area:execution"])]))
        self.assertEqual(selected(result), [2394])
        self.assertIn("capabilities", result["limits"][0])

    def test_negative_research_result_parked_and_no_useful_work_stops(self):
        api = ReadOnlyAPI([issue(1895, "now", labels=["work:paused"]), issue(2337)])
        result = self.run_query(api)
        self.assertEqual(result["result"], "no_candidates")
        self.assertIn("pause when no authorized useful work remains", result["next_action"])
        self.assertEqual(result["bypassed"][0]["issue"], 1895)

    def test_limits_bound_all_display_lists_and_preserve_omission_counts(self):
        api = ReadOnlyAPI([issue(n, "now") for n in range(1, 5)] +
                          [issue(n, "next", labels=["work:paused"]) for n in range(10, 14)] +
                          [issue(n, "later", children=1) for n in range(20, 24)])
        result = self.run_query(api, limit=2)
        self.assertEqual([len(result[k]) for k in ("candidates", "bypassed", "initiatives")], [2, 2, 2])
        self.assertEqual([result["counts"]["omitted_" + k] for k in
                          ("candidates", "bypassed", "initiatives")], [2, 2, 2])

    def test_cli_wires_public_read_mode_and_existing_operation_counts(self):
        api = ReadOnlyAPI([issue(2394, "now")])
        stream = io.StringIO()
        with patch.object(work.status, "GitHub", return_value=api) as constructor, \
                patch("sys.argv", ["project_work.py", "--public", "next", "--limit", "1"]), \
                patch("sys.stdout", stream):
            self.assertEqual(work.main(), 0)
        result = json.loads(stream.getvalue())
        self.assertEqual(selected(result), [2394])
        self.assertEqual(result["operations"]["reads"], 1)
        self.assertEqual(result["operations"]["writes"], 0)
        self.assertIsNone(constructor.call_args.kwargs["gh"])
        self.assertIsNotNone(constructor.call_args.kwargs["deadline"])


class Prerequisites(SelectionTest):
    def test_unranked_transitive_prerequisite_is_advanced_before_other_now_work(self):
        api = ReadOnlyAPI([issue(2394, "now"), issue(2230), issue(2232), issue(12, "now")],
                          {2394: [2230], 2230: [2232]})
        result = self.run_query(api)
        self.assertEqual(selected(result), [2232, 12])
        self.assertEqual(result["candidates"][0]["priority_source"]["issue"], 2394)
        self.assertIn(2394, result["candidates"][0]["unblocks"])
        self.assertEqual({x["issue"] for x in result["bypassed"]}, {2394, 2230})

    def test_explicit_demotion_and_pause_are_not_overridden_by_unblocking(self):
        for labels in ([], ["work:paused"]):
            api = ReadOnlyAPI([issue(2394, "now"), issue(2232, "later", labels=labels), issue(12, "next")],
                              {2394: [2232]})
            result = self.run_query(api)
            self.assertEqual(selected(result)[0], 12)
            if not labels:
                self.assertEqual(result["candidates"][1]["priority"], "later")
                self.assertEqual(result["candidates"][1]["unblocks"], [])
            else:
                self.assertNotIn(2232, selected(result))

    def test_inherited_lower_priority_blocker_can_serve_a_now_outcome(self):
        api = ReadOnlyAPI([issue(2394, "now"), issue(423, "later", children=1), issue(2232, parent=423)],
                          {2394: [2232]})
        result = self.run_query(api)
        self.assertEqual(selected(result), [2232])
        self.assertEqual(result["candidates"][0]["priority"], "now")

    def test_closed_blocker_requires_completed_disposition_without_inferring_acceptance(self):
        for reason in ("not_planned", "duplicate", None, "completed"):
            api = ReadOnlyAPI([issue(2394, "now"), issue(2127, state="closed", reason=reason)], {2394: [2127]})
            result = self.run_query(api)
            self.assertEqual(selected(result), [2394] if reason == "completed" else [])
            if reason != "completed":
                self.assertEqual(result["bypassed"][0]["blockers"][0]["state_reason"], reason)
            self.assertEqual(api.reads, 2)

    def test_external_open_dependency_is_visible_and_never_claimed(self):
        api = ReadOnlyAPI([issue(2394, "now"), issue(5)], {2394: [5]})
        external = issue(5)
        external.update(url="https://api.github.com/repos/example/upstream/issues/5",
                        html_url="https://github.com/example/upstream/issues/5")
        path = f"{choose.API}/issues/2394/dependencies/blocked_by?per_page=100"
        api.extra[path] = [external]
        result = self.run_query(api)
        self.assertEqual(selected(result), [])
        self.assertFalse(result["bypassed"][0]["blockers"][0]["local"])

    def test_unranked_dependency_does_not_restart_paused_research(self):
        api = ReadOnlyAPI([issue(1895, "now", labels=["work:paused"]), issue(1891)], {1895: [1891]})
        result = self.run_query(api)
        self.assertEqual(selected(result), [])
        self.assertEqual(result["counts"]["unranked"], 1)


class Uncertainty(SelectionTest):
    def test_missing_parent_bad_parent_and_parent_cycle_withhold_candidate(self):
        for rows in ([issue(2394, "now", parent=4)],
                     [issue(4, "now", parent=2394), issue(2394, parent=4)]):
            result = self.run_query(ReadOnlyAPI(rows))
            self.assertFalse(result["complete"])
            self.assertEqual(selected(result), [])
        row = issue(2394, "now")
        row["parent_issue_url"] = "https://api.github.com/repos/another/project/issues/4"
        result = self.run_query(ReadOnlyAPI([row]))
        self.assertFalse(result["complete"])
        self.assertEqual(selected(result), [])

    def test_closed_parent_is_read_once_and_its_explicit_pause_is_preserved(self):
        api = ReadOnlyAPI([issue(4, "now", state="closed", reason="completed", labels=["work:paused"]),
                           issue(2394, parent=4), issue(2230, parent=4)])
        result = self.run_query(api)
        self.assertEqual(selected(result), [])
        self.assertEqual(api.reads, 2)

    def test_conflicting_unknown_priority_and_reduced_summaries_are_not_guessed(self):
        rows = [issue(2394, "now", labels=["priority:later"]), issue(2394, "highest"),
                issue(2394, "now", labels=["status:ready", "status:review"])]
        reduced = issue(2394, "now")
        del reduced["issue_dependencies_summary"]
        rows.append(reduced)
        for row in rows:
            with self.subTest(row=row):
                result = self.run_query(ReadOnlyAPI([row]))
                self.assertEqual(selected(result), [])
                self.assertFalse(result["complete"])
                self.assertEqual(result["result"], "unconfirmed")

    def test_incomplete_open_listing_failure_or_duplicate_never_returns_partial_queue(self):
        api = ReadOnlyAPI([issue(2394, "now")])
        api.extra[choose.OPEN] = status.GitHubError("pagination exceeded 20 pages; results are incomplete")
        self.assertEqual(self.run_query(api)["result"], "unconfirmed")
        api.extra.clear()
        api.listing = [issue(2394, "now"), issue(2394, "now")]
        result = self.run_query(api)
        self.assertEqual(result["result"], "unconfirmed")
        self.assertEqual(selected(result), [])

    def test_blocker_list_summary_change_access_failure_and_duplicate_are_unknown(self):
        path = f"{choose.API}/issues/2394/dependencies/blocked_by?per_page=100"
        for value in ([], status.GitHubError("unavailable"), [issue(2230), issue(2230)]):
            api = ReadOnlyAPI([issue(2394, "now"), issue(2230)], {2394: [2230]})
            if isinstance(value, list) and len(value) == 2:
                api.items[2394]["issue_dependencies_summary"].update(blocked_by=2, total_blocked_by=2)
            api.extra[path] = value
            result = self.run_query(api)
            self.assertNotIn(2394, selected(result))
            self.assertFalse(result["complete"])

    def test_changed_blocker_metadata_or_state_withholds_both_candidates(self):
        path = f"{choose.API}/issues/2394/dependencies/blocked_by?per_page=100"
        for changed in (issue(2230, "later"), issue(2230, state="closed", reason="completed")):
            api = ReadOnlyAPI([issue(2394, "now"), issue(2230, "now")], {2394: [2230]})
            api.extra[path] = [changed]
            result = self.run_query(api)
            self.assertEqual(selected(result), [])
            self.assertFalse(result["complete"])

    def test_late_parent_pause_invalidates_inherited_and_explicit_child_priority(self):
        for child_priority in (None, "now"):
            api = ReadOnlyAPI([issue(4, "now", children=1), issue(2394, child_priority, parent=4),
                               issue(2500, "next")], {2500: [4]})
            paused = copy.deepcopy(api.items[4])
            paused["labels"].append({"name": "work:paused"})
            api.extra[f"{choose.API}/issues/2500/dependencies/blocked_by?per_page=100"] = [paused]
            result = self.run_query(api)
            self.assertEqual(selected(result), [])
            self.assertEqual({row["issue"] for row in result["unknown"]}, {4, 2394, 2500})
            self.assertEqual(result["result"], "unconfirmed")
            self.assertIn("Reconcile unknown", result["next_action"])
            self.assertNotIn("leading candidate", result["next_action"])

    def test_late_parent_pause_cannot_promote_descendant_prerequisites(self):
        api = ReadOnlyAPI([issue(4, "now", children=1), issue(2394, parent=4),
                           issue(2500, "next"), issue(2501)], {2394: [2501], 2500: [4]})
        paused = copy.deepcopy(api.items[4])
        paused["labels"].append({"name": "work:paused"})
        api.extra[f"{choose.API}/issues/2500/dependencies/blocked_by?per_page=100"] = [paused]
        result = self.run_query(api)
        self.assertEqual(selected(result), [])
        self.assertEqual(result["counts"]["unranked"], 1)
        self.assertNotIn(2501, {row["issue"] for row in result["unknown"]})

    def test_malformed_later_blocker_invalidates_its_cached_identity_and_descendants(self):
        for malformed in ("labels", "summary", "state"):
            api = ReadOnlyAPI([issue(12, "now", children=1), issue(2394, "now"),
                               issue(2395, parent=12)], {2394: [12]})
            changed = copy.deepcopy(api.items[12])
            if malformed == "labels":
                changed["labels"].append({"name": "priority:later"})
            elif malformed == "summary":
                del changed["issue_dependencies_summary"]
            else:
                changed["state"] = None
            api.extra[f"{choose.API}/issues/2394/dependencies/blocked_by?per_page=100"] = [changed]
            result = self.run_query(api)
            self.assertEqual(selected(result), [])
            self.assertEqual({row["issue"] for row in result["unknown"]}, {12, 2394, 2395})

    def test_uncertainty_reaches_consumers_of_a_previously_completed_prerequisite(self):
        api = ReadOnlyAPI([issue(4, "now", state="closed", reason="completed"),
                           issue(2394, parent=4), issue(2500, "now"), issue(2600, "next")],
                          {2500: [4], 2600: [4]})
        changed = copy.deepcopy(api.items[4])
        changed["labels"] = [{"name": "priority:later"}]
        api.extra[f"{choose.API}/issues/2600/dependencies/blocked_by?per_page=100"] = [changed]
        result = self.run_query(api)
        self.assertEqual(selected(result), [])
        self.assertEqual({row["issue"] for row in result["unknown"]}, {4, 2394, 2500, 2600})

    def test_native_dependency_cycle_is_not_promoted(self):
        api = ReadOnlyAPI([issue(2394, "now"), issue(2230)], {2394: [2230], 2230: [2394]})
        result = self.run_query(api)
        self.assertEqual(selected(result), [])
        self.assertTrue(all("cycle" in row["reasons"][0] for row in result["unknown"]))

    def test_repeated_closed_blocker_disposition_change_invalidates_all_consumers(self):
        api = ReadOnlyAPI([issue(2127, state="closed", reason="completed"),
                           issue(2230, "now"), issue(2232, "next")], {2230: [2127], 2232: [2127]})
        changed = copy.deepcopy(api.items[2127])
        changed["state_reason"] = "not_planned"
        api.extra[f"{choose.API}/issues/2232/dependencies/blocked_by?per_page=100"] = [changed]
        result = self.run_query(api)
        self.assertEqual(selected(result), [])
        self.assertEqual({row["issue"] for row in result["unknown"]}, {2127, 2230, 2232})
        self.assertEqual(result["result"], "unconfirmed")

    def test_external_prerequisite_consistency_preserves_repository_identity(self):
        for change in ("none", "foreign_priority", "disposition", "reopened", "state", "identity"):
            with self.subTest(change=change):
                api = ReadOnlyAPI([issue(2127, "next"), issue(2230, "now"), issue(2232, "next")])
                external = issue(2127, "later", state="closed", reason="completed")
                external.update(url="https://api.github.com/repos/example/upstream/issues/2127",
                                html_url="https://github.com/example/upstream/issues/2127")
                for consumer in (2230, 2232):
                    api.items[consumer]["issue_dependencies_summary"].update(total_blocked_by=1)
                    api.extra[f"{choose.API}/issues/{consumer}/dependencies/blocked_by?per_page=100"] = [external]
                later = copy.deepcopy(external)
                if change == "foreign_priority":
                    later["labels"] = [{"name": "priority:now"}]
                elif change == "disposition":
                    later["state_reason"] = "not_planned"
                elif change == "reopened":
                    later["state"], later["state_reason"] = "open", None
                elif change == "state":
                    later["state"] = None
                elif change == "identity":
                    later["number"] = None
                api.extra[f"{choose.API}/issues/2232/dependencies/blocked_by?per_page=100"] = [later]
                result = self.run_query(api)
                if change in ("none", "foreign_priority"):
                    self.assertTrue(result["complete"])
                    self.assertEqual(selected(result), [2230, 2127, 2232])
                else:
                    self.assertEqual(result["result"], "unconfirmed")
                    self.assertEqual(selected(result), [2127])
                    self.assertEqual({row["issue"] for row in result["unknown"]}, {2230, 2232})
                    self.assertIn("Reconcile unknown", result["next_action"])
                local = next(row for row in result["candidates"] if row["issue"] == 2127)
                self.assertEqual(local["priority"], "next")
                self.assertEqual(local["priority_source"]["url"], f"{choose.WEB}/issues/2127")

    def test_limits_and_skips_are_validated_before_reading(self):
        api = ReadOnlyAPI([])
        for limit in (0, 51, True):
            with self.assertRaises(ValueError):
                choose.candidates(api, limit=limit)
        for skips in (["12"], ["12:"], ["0:no device"], ["12:a", "12:b"]):
            with self.assertRaises(ValueError):
                choose.candidates(api, skips=skips)
        self.assertEqual(api.reads, 0)
        result = self.run_query(api, skips=["12:device unavailable"])
        self.assertEqual(result["unknown"][0]["issue"], 12)


if __name__ == "__main__":
    unittest.main()
