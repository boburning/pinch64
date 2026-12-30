# SPDX-License-Identifier: GPL-3.0-or-later
"""Compare hand-written route reports. No emulator and no game is involved."""
from contextlib import redirect_stderr, redirect_stdout
import copy
import io
import json
from pathlib import Path
import runpy
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

SCRIPT = Path(__file__).with_name("route_compare.py")
tool = runpy.run_path(str(SCRIPT))

ROUTE = "a1" * 32
PROGRAM = "b2" * 32
# The route's actions in file order: three segments, ended by the two waits.
KINDS = {"logo": "mark", "title": "wait", "star": "mark", "door": "wait", "flag": "mark"}
EXACT = {"logo": 40, "title": 100, "star": 900, "door": 1200, "flag": 1500}
ZERO = {"judged": 0, "within": 0, "outside": 0, "not_reached": 0, "reference_missing": 0,
        "not_judged": 0, "at_arming": 0, "order_inversions": 0, "setup_differences": 0}


def actions(requests, ticks=None, status=None, armed=None, last=None):
    """One action per name. A request of None is an action that was not matched.

    As in a run, an action is armed at its segment's first request unless
    `armed` says later, and the actions after a wait that did not match are
    not armed.
    """
    listed = []
    start = 0
    for name, kind in KINDS.items():
        request = requests[name]
        entry = {"name": name, "kind": kind, "status": "matched",
                 "armed_request": (armed or {}).get(name, start)}
        if request is None:
            entry["status"] = (status or {}).get(name, "missed" if kind == "mark" else "timed_out")
            if start is None:
                entry["status"] = "not_armed"
            entry["best"] = None
            if entry["status"] == "not_armed":
                entry["armed_request"] = None
        else:
            assert start is not None, name
            entry.update(request=request, ticks=(ticks or {}).get(name, 1000 * request),
                         distance=0, last_request=(last or {}).get(name, request),
                         best={"request": request, "distance": 0})
        if kind == "wait":
            start = None if request is None else entry["last_request"] + 1
        listed.append(entry)
    return listed


def report(listed, status="completed", route=ROUTE, program=PROGRAM, grid="32x24"):
    return {"format": "pinch64-cartridge-run", "version": 2, "cartridge_sha256": program,
            "input": {"source": "route", "route_sha256": route}, "fields": [],
            "route": {"sha256": route, "grid": grid, "status": status, "actions": listed}}


def run(status="completed", ticks=None, unmatched=None, armed=None, last=None, **requests):
    return report(actions({**EXACT, **requests}, ticks, unmatched, armed, last), status)


def one(name, kind, armed, request=None, status=None):
    """One action written out: matched at `request`, or with `status`."""
    if request is None:
        return {"name": name, "kind": kind, "status": status, "armed_request": armed, "best": None}
    return {"name": name, "kind": kind, "status": "matched", "armed_request": armed,
            "request": request, "ticks": 1000 * request, "distance": 0, "last_request": request,
            "best": {"request": request, "distance": 0}}


def timed(*, fast=False, switch=None, reset=False, version=2):
    """Two matches after boot. The last two requests can be a new boot."""
    exact = {"name": "exact", "version": 1, "costs": {}}
    coarse = {"name": "fast", "version": version, "costs": {
        "slice_ticks": 3072, "burst_instruction_ticks": 1, "line_fill_ticks": 44, "rsp_half_ticks": 3}}
    data = report([one("logo", "mark", 0, 1), one("flag", "mark", 0, 2)])
    data["fields"] = [{"index": i, "ticks": n} for i, n in enumerate((500, 1000, 2000), 1)]
    history = [{"event": "boot", "request": 0, "ticks": 0, "profile": exact}]
    if reset:
        data["snap_station"] = {"resets_before": [1]}
        history.append({"event": "reset", "request": 1, "ticks": 0, "profile": exact})
    data["timing_contract"] = "exact"
    if switch is not None:
        history.append({"event": "switch", "request": 1, "ticks": switch, "profile": coarse})
        data.update(timing_contract="mixed", engine="fast")
    data["timing"] = {"schema": 1, "requested": coarse if fast else exact, "effective": history}
    data["route"]["timing"] = copy.deepcopy(data["timing"])
    return data


def unmatch(damaged, index, status):
    """Make the action at `index` of a report one that did not match."""
    action = damaged["route"]["actions"][index]
    for key in ("request", "ticks", "distance", "last_request"):
        action.pop(key, None)
    action.update(status=status, best=None)
    if status == "not_armed":
        action["armed_request"] = None


class RouteCompare(unittest.TestCase):
    def call(self, reference, candidate, *options):
        with tempfile.TemporaryDirectory() as tmp:
            paths = []
            for name, content in (("reference.json", reference), ("candidate.json", candidate)):
                paths.append(Path(tmp) / name)
                if content is not None:
                    paths[-1].write_bytes(content if isinstance(content, bytes)
                                          else json.dumps(content).encode())
            out, err = io.StringIO(), io.StringIO()
            with redirect_stdout(out), redirect_stderr(err):
                try:
                    code = tool["main"]([*map(str, paths), *options])
                except SystemExit as stop:
                    code = stop.code
        return code, out.getvalue(), err.getvalue()

    def judge(self, reference, candidate, *options):
        code, out, err = self.call(reference, candidate, "--json", *options)
        self.assertEqual(err, "")
        result = json.loads(out)
        self.assertEqual(code, {"pass": 0, "fail": 1}[result["verdict"]])
        self.assertEqual(result["verdict"] == "pass", result["failures"] == [])
        return result

    def refused(self, reference, candidate, reason, *options):
        code, out, err = self.call(reference, candidate, *options)
        self.assertEqual((code, out), (2, ""), err)
        self.assertRegex(err, reason)
        self.assertNotIn("Traceback", err)
        for private in (*KINDS, ROUTE, PROGRAM):
            self.assertNotIn(private, err.split("error:", 1)[1])

    def verdicts(self, result):
        return {row["name"]: (row["difference"], row["verdict"]) for row in result["actions"]}

    def counts(self, result, **expected):
        self.assertEqual(result["counts"], {**ZERO, **expected})

    def test_request_actual_handover_and_action_verdict_are_independent(self):
        asked = timed(fast=True)
        result = self.judge(timed(), asked)
        self.assertEqual(result["timing"], "same")
        self.assertIs(result["timing_requests_differ"], True)
        self.assertEqual(result["candidate_timing"], asked["timing"])
        first = timed(fast=True, switch=617)
        for other in (asked, timed(fast=True, switch=618)):
            result = self.judge(first, other, "--window", "0")
            self.assertEqual(result["verdict"], "pass")
            self.assertEqual(result["timing"], "different")
            self.assertIs(result["timing_requests_differ"], False)
            self.assertEqual(result["reference_timing"], first["timing"])
        self.assertEqual(self.judge(first, first)["timing"], "same")
        # Another version of the profile is another timing.
        older = timed(fast=True, switch=617, version=1)
        self.assertEqual(self.judge(older, first)["timing"], "different")
        self.refused(first, timed(fast=True, switch=617, version=3), "version")
        mixed = timed(fast=True, switch=617)
        mixed["timing"]["requested"] = older["timing"]["requested"]
        mixed["route"]["timing"] = mixed["timing"]
        self.refused(first, mixed, "inconsistent timing switch")
        # An old renderer could say exact on a run that ended in fast.
        old = timed()
        del old["timing"], old["route"]["timing"]
        old["engine"] = "fast"
        result = self.judge(old, first)
        self.assertEqual(result["timing"], "unknown")
        self.assertNotIn("reference_timing", result)
        self.assertNotIn("timing_requests_differ", result)

    def test_counts_leave_out_the_timing_history(self):
        first, second = timed(), timed(fast=True, switch=617)
        code, out, err = self.call(first, second)
        self.assertEqual((code, err), (0, ""))
        self.assertIn("Candidate requested fast v2", out)
        self.assertIn("switch at request 1 tick 617: fast v2", out)
        for options in ([], ["--json"]):
            code, out, err = self.call(first, second, "--counts-only", *options)
            self.assertEqual((code, err), (0, ""))
            for private in ("logo", "flag", "fast", "exact", "617", "3072", "costs", "switch"):
                self.assertNotIn(private, out)
            if options:
                self.assertEqual(json.loads(out)["timing"], "different")
                self.assertIs(json.loads(out)["timing_requests_differ"], True)
            else:
                self.assertTrue(out.rstrip().endswith("timing different, timing requests differ"))

    def test_a_reset_restarts_the_switch_clock(self):
        after = timed(fast=True, switch=37, reset=True)
        after["fields"][0]["ticks"] = 3000
        self.assertEqual(self.judge(after, after)["timing"], "same")
        for resets in ([], [True], [2]):
            bad = copy.deepcopy(after)
            bad["snap_station"]["resets_before"] = resets
            self.refused(after, bad, "timing resets")
        self.refused(after, timed(fast=True, switch=37), "outside its request")

    def test_a_switch_cannot_use_a_backwards_clock_in_an_unmatched_field(self):
        bad = timed(fast=True, switch=617)
        # The switch looks plausible against its adjacent fields alone.
        # An earlier field already ran beyond both of those clocks.
        bad["fields"].insert(0, {"index": 1, "ticks": 3000})
        for row in bad["fields"][1:]:
            row["index"] += 1
        for action in bad["route"]["actions"]:
            action["request"] += 1
            action["last_request"] += 1
        bad["timing"]["effective"][1]["request"] = 2
        bad["route"]["timing"] = bad["timing"]
        self.refused(timed(), bad, "ticks go back")

    def test_malformed_timing_never_becomes_a_label_or_unknown(self):
        first = timed(fast=True, switch=617)
        for nested in (False, True):
            bad = copy.deepcopy(first)
            del (bad["route"] if nested else bad)["timing"]
            self.refused(first, bad, "timing")
        bad = copy.deepcopy(first)
        bad["route"]["timing"]["schema"] = True
        self.refused(first, bad, "route timing")
        for change in ({"engine": "exact"}, {"timing_contract": "fast"}, {"state": {}}):
            self.refused(first, dict(first, **change), "timing")
        for path, value in (
                (["schema"], 2), (["schema"], True), (["requested", "name"], "flag"),
                (["requested", "version"], 3), (["requested", "version"], True),
                (["requested", "costs", "burst_instruction_ticks"], 1.0),
                (["requested", "costs", "line_fill_ticks"], 43),
                (["requested", "costs", "private"], 42), (["effective"], []),
                (["effective", 0, "ticks"], 0.0), (["effective", 0, "event"], "restore"),
                (["effective", 1, "request"], True), (["effective", 1, "request"], 3),
                (["effective", 1, "ticks"], 1001), (["effective", 1, "ticks"], 499),
                (["effective", 1, "event"], "boot"), (["effective", 1, "profile", "costs"], {})):
            with self.subTest(path=path, value=value):
                bad = copy.deepcopy(first)
                part = bad["timing"]
                for key in path[:-1]:
                    part = part[key]
                part[path[-1]] = value
                bad["route"]["timing"] = bad["timing"]
                self.refused(first, bad, "timing", "--counts-only")
        self.refused(first, timed(switch=617), "timing switch")
        bad = copy.deepcopy(first)
        bad["fields"][1]["index"] = 1
        self.refused(first, bad, "timing history")
        for change in ({"ticks": 2001}, {"last_request": 3}):
            bad = copy.deepcopy(first)
            bad["route"]["actions"][1].update(change)
            self.refused(first, bad, "matched action disagrees")

    def test_no_guest_work_is_explicit_and_cannot_support_a_match(self):
        empty = timed(fast=True)
        empty["timing"]["effective"] = []
        empty["route"]["timing"] = empty["timing"]
        empty.update(timing_contract="none", fields=[])
        self.refused(timed(), empty, "matched action disagrees")
        empty["route"]["status"] = "interrupted"
        for index in range(2):
            unmatch(empty, index, "not_armed")
        result = self.judge(timed(), empty)
        self.assertEqual(result["timing"], "unknown")
        self.assertIs(result["timing_requests_differ"], True)
        self.assertEqual(result["verdict"], "fail")

    def test_identical_runs_pass_with_no_difference(self):
        result = self.judge(run(), run())
        self.assertEqual(result["failures"], [])
        self.assertEqual(result["alignment"], {"name": "logo", "selected": "earliest_matched_in_both",
                                               "offset": 0, "tick_offset": 0})
        self.assertEqual(self.verdicts(result), {
            "logo": (0, "aligned"), "title": (0, "within"), "star": (0, "within"),
            "door": (0, "within"), "flag": (0, "within")})
        self.counts(result, judged=4, within=4)
        self.assertEqual(result["largest_difference"], 0)
        self.assertEqual((result["reference_status"], result["candidate_status"]),
                         ("completed", "completed"))
        self.assertEqual((result["order_pair"], result["setup_differences"]), (None, []))
        self.assertEqual([row["tick_difference"] for row in result["actions"]], [0] * 5)

    def test_alignment_absorbs_a_constant_offset(self):
        late = {name: request + 8 for name, request in EXACT.items()}
        result = self.judge(run(), run(ticks={name: 1000 * request + 77
                                              for name, request in late.items()}, **late))
        # 48 - 40 requests, and (48,000 + 77) - 40,000 ticks.
        self.assertEqual(result["alignment"]["offset"], 8)
        self.assertEqual(result["alignment"]["tick_offset"], 8077)
        self.assertEqual({row["difference"] for row in result["actions"]}, {0})
        self.assertEqual({row["tick_difference"] for row in result["actions"]}, {0})
        self.assertEqual((result["verdict"], result["largest_difference"]), ("pass", 0))

    def test_the_window_is_inclusive_on_both_sides(self):
        # With the logo 8 late, star at 938 is 30 late and at 878 is 30 early.
        for star, difference, verdict in ((938, 30, "within"), (939, 31, "outside"),
                                          (878, -30, "within"), (877, -31, "outside")):
            with self.subTest(star=star):
                result = self.judge(run(), run(logo=48, title=108, star=star, door=1208, flag=1508))
                self.assertEqual(self.verdicts(result)["star"], (difference, verdict))
                self.assertEqual(result["largest_difference"], abs(difference))
                self.assertEqual(result["failures"], [] if verdict == "within" else ["outside_window"])
                outside = int(verdict == "outside")
                self.counts(result, judged=4, within=4 - outside, outside=outside)

    def test_window_option(self):
        candidate = run(star=931)
        self.assertEqual(self.judge(run(), candidate)["verdict"], "fail")
        result = self.judge(run(), candidate, "--window", "31")
        self.assertEqual((result["verdict"], result["window"]), ("pass", 31))
        self.assertEqual(self.judge(run(), run(star=901), "--window", "0")["failures"],
                         ["outside_window"])
        self.assertEqual(self.judge(run(), run(), "--window", "0")["verdict"], "pass")
        self.assertEqual(self.judge(run(), run(), "--window=4294967295")["window"], 2**32 - 1)
        # One spelling: decimal digits with no sign and no leading zero.
        for window in ("-1", "4294967296", "1.5", "many", "+30", "3_0", "030", "00", " 30", "30 ",
                       "", "0x1e", "1e1", "\uff13\uff10", "3\uff10", "\u0663\u0660", "3\u0660",
                       "9" * 5000):
            with self.subTest(window=window[:12]):
                self.refused(run(), run(), "--window must be a decimal number", f"--window={window}")

    def test_an_action_the_candidate_did_not_reach_fails(self):
        # The wait for the door timed out, so the flag after it was never armed.
        stopped = run("wait_timed_out", door=None, flag=None)
        self.assertEqual([action["status"] for action in stopped["route"]["actions"]][3:],
                         ["timed_out", "not_armed"])
        result = self.judge(run(), stopped)
        self.assertEqual(result["failures"], ["candidate_wait_timed_out", "not_reached"])
        self.counts(result, judged=4, within=2, not_reached=2)
        self.assertEqual(self.verdicts(result)["door"], (None, "not_reached"))
        self.assertEqual(result["candidate_status"], "wait_timed_out")
        self.assertEqual(result["actions"][3]["candidate"],
                         {"status": "timed_out", "armed_request": 101, "request": None, "ticks": None})

    def test_a_candidate_that_stopped_before_its_route_ended_fails(self):
        # Every action is matched and within the window: only the status fails.
        for status in ("budget_exhausted", "halted", "interrupted"):
            with self.subTest(status=status):
                result = self.judge(run(), run(status))
                self.assertEqual(result["failures"], [f"candidate_{status}"])
                self.assertEqual(result["candidate_status"], status)
                self.counts(result, judged=4, within=4)
                self.assertEqual(self.judge(run(status), run(status))["failures"],
                                 ["reference_not_completed", f"candidate_{status}"])
                code, out, err = self.call(run(), run(status), "--counts-only")
                self.assertEqual((code, err), (1, ""))
                self.assertTrue(out.startswith(f"Route comparison fail (candidate_{status}): "
                                               f"reference completed, candidate {status}, "), out)
        # A halt in the route's last request leaves an armed mark pending.
        halted = run("halted", flag=None, unmatched={"flag": "pending"})
        self.assertEqual(self.judge(run(), halted)["failures"], ["candidate_halted", "not_reached"])
        # A halt can come with a wait that timed out.
        halted = run("halted", door=None, flag=None)
        self.assertEqual(self.judge(run(), halted)["failures"], ["candidate_halted", "not_reached"])
        short = run("budget_exhausted", door=None, flag=None, unmatched={"door": "pending"})
        self.assertEqual(self.judge(run(), short)["failures"],
                         ["candidate_budget_exhausted", "not_reached"])

    def test_a_candidate_whose_route_ended_fails_only_through_its_actions(self):
        # A missed mark is the one way a route reaches its end without completing.
        self.assertEqual(self.judge(run(), run("mark_missed", flag=None))["failures"],
                         ["not_reached"])
        result = self.judge(run(), run("mark_missed", logo=None), "--align", "title")
        self.assertEqual((result["verdict"], result["candidate_status"]), ("pass", "mark_missed"))
        self.assertEqual(self.judge(run(), run())["candidate_status"], "completed")

    def test_a_reference_that_did_not_complete_fails(self):
        short = run("budget_exhausted", flag=None, unmatched={"flag": "pending"})
        for candidate, stopped in ((run(), []), (short, ["candidate_budget_exhausted"])):
            with self.subTest(candidate=candidate["route"]["status"]):
                result = self.judge(short, candidate)
                self.assertEqual(result["failures"],
                                 ["reference_not_completed", *stopped, "reference_missing"])
                self.assertEqual(self.verdicts(result)["flag"], (None, "reference_missing"))
                self.counts(result, judged=4, within=3, reference_missing=1)
                self.assertEqual(result["reference_status"], "budget_exhausted")
        # Even with every action matched, where its status allows that.
        for status in ("budget_exhausted", "halted", "interrupted"):
            with self.subTest(status=status):
                self.assertEqual(self.judge(run(status), run())["failures"],
                                 ["reference_not_completed"])
        self.assertEqual(self.judge(run("mark_missed", flag=None), run())["failures"],
                         ["reference_not_completed", "reference_missing"])
        self.assertEqual(self.judge(run("wait_timed_out", door=None, flag=None), run())["failures"],
                         ["reference_not_completed", "reference_missing"])

    def test_an_alignment_action_that_did_not_match_fails(self):
        missed = run("mark_missed", star=None)
        result = self.judge(run(), missed, "--align", "star")
        self.assertEqual(result["failures"], ["alignment_unmatched"])
        self.assertEqual(result["alignment"], {"name": "star", "selected": "named",
                                               "offset": None, "tick_offset": None})
        # The reference has the logo and the title before its star: left out.
        # The door and the flag come after it and have no offset to be judged by.
        self.assertEqual(self.verdicts(result), {
            "logo": (None, "not_judged"), "title": (None, "not_judged"),
            "star": (None, "alignment_unmatched"), "door": (None, "not_judged"),
            "flag": (None, "not_judged")})
        self.counts(result, not_judged=4)
        self.assertEqual(result["order_pair"], None)
        self.assertEqual(self.judge(missed, run(), "--align", "star")["failures"],
                         ["reference_not_completed", "alignment_unmatched"])

    def test_runs_with_no_action_in_common_fail(self):
        nothing = run("wait_timed_out", logo=None, title=None, star=None, door=None, flag=None)
        result = self.judge(run(), nothing)
        self.assertEqual(result["failures"],
                         ["candidate_wait_timed_out", "alignment_unmatched", "not_reached"])
        self.assertEqual(result["alignment"]["name"], None)
        self.counts(result, judged=5, not_reached=5)
        self.assertEqual(self.judge(report([]), report([]))["failures"], ["alignment_unmatched"])

    def test_a_named_alignment_leaves_out_what_the_reference_matched_before_it(self):
        # The logo comes 260 requests later and after the title: a different boot.
        candidate = run(logo=300, title=108, star=908, door=1208, flag=1508)
        result = self.judge(run(), candidate)
        self.assertEqual(result["alignment"]["offset"], 260)
        # 108 - 260 - 100.
        self.assertEqual(self.verdicts(result)["title"], (-252, "outside"))
        self.assertEqual(result["failures"], ["outside_window"])
        # The logo and the title changed places, which is counted and not judged.
        self.counts(result, judged=4, outside=4, order_inversions=1)

        result = self.judge(run(), candidate, "--align", "title")
        self.assertEqual(result["failures"], [])
        self.assertEqual(result["alignment"], {"name": "title", "selected": "named",
                                               "offset": 8, "tick_offset": 8000})
        # 300 - 8 - 40: listed, and neither judged nor in the largest difference.
        self.assertEqual(self.verdicts(result), {
            "logo": (252, "not_judged"), "title": (0, "aligned"), "star": (0, "within"),
            "door": (0, "within"), "flag": (0, "within")})
        self.counts(result, judged=3, within=3, not_judged=1)
        self.assertEqual(result["largest_difference"], 0)

    def test_a_named_alignment_leaves_out_by_time_and_not_by_file_order(self):
        # `answered` is above `question` in the file and armed first, and the
        # reference sees it three requests after the question.
        def listed(answered, question=5, result=12, missed="missed"):
            return [one("answered", "mark", 0, answered, missed),
                    one("question", "mark", 2, question),
                    one("result", "wait", 10, result)]

        reference = report(listed(8))
        never = report(listed(None), "mark_missed")
        for options in ([], ["--align", "question"]):
            with self.subTest(options=options):
                result = self.judge(reference, never, *options)
                self.assertEqual(result["alignment"]["name"], "question")
                self.assertEqual(self.verdicts(result), {
                    "answered": (None, "not_reached"), "question": (0, "aligned"),
                    "result": (0, "within")})
                self.assertEqual(result["failures"], ["not_reached"])
                self.counts(result, judged=2, within=1, not_reached=1)
                self.assertEqual(self.call(reference, never, "--counts-only", *options)[0], 1)
                # A candidate that shows it is judged by when.
                result = self.judge(reference, report(listed(9)), *options)
                self.assertEqual(self.verdicts(result)["answered"], (1, "within"))
                self.counts(result, judged=2, within=2)
                result = self.judge(reference, report(listed(8, result=43)), *options)
                self.assertEqual(self.verdicts(result)["result"], (31, "outside"))
        # At the alignment action's own request in the reference it is judged too.
        tie = report(listed(5))
        self.assertEqual(self.verdicts(self.judge(tie, never, "--align", "question"))["answered"],
                         (None, "not_reached"))
        self.assertEqual(self.verdicts(self.judge(tie, tie, "--align", "question"))["answered"],
                         (0, "within"))
        # One request before it, the name leaves it out, whatever the candidate did.
        before = report(listed(4))
        for candidate in (never, before, report(listed(11))):
            result = self.judge(before, candidate, "--align", "question")
            self.assertEqual(self.verdicts(result)["answered"][1], "not_judged")
            self.assertEqual(result["verdict"], "pass")
            self.counts(result, judged=1, within=1, not_judged=1)
        # Below the alignment action in the file and before it in the reference:
        # left out too, whatever the candidate did. 140 - 8 - 100 would be outside.
        late_logo = run(logo=500)
        for title in (108, 140):
            result = self.judge(late_logo, run(logo=508, title=title, star=908, door=1208,
                                               flag=1508), "--align", "logo")
            self.assertEqual(self.verdicts(result), {
                "logo": (0, "aligned"), "title": (title - 108, "not_judged"), "star": (0, "within"),
                "door": (0, "within"), "flag": (0, "within")})
            self.assertEqual(result["verdict"], "pass")
            self.counts(result, judged=3, within=3, not_judged=1)
        # An action the reference never matched cannot be placed, so it is judged.
        result = self.judge(never, reference, "--align", "question")
        self.assertEqual(self.verdicts(result)["answered"], (None, "reference_missing"))
        self.assertEqual(result["failures"], ["reference_not_completed", "reference_missing"])

    def test_the_default_alignment_is_the_earliest_action_in_the_reference(self):
        # The logo is first in the file and the reference sees it after the title.
        result = self.judge(run(logo=500), run(logo=530, title=108, star=908, door=1208, flag=1508))
        self.assertEqual(result["alignment"], {"name": "title", "selected": "earliest_matched_in_both",
                                               "offset": 8, "tick_offset": 8000})
        # 530 - 8 - 500: nothing is left out without a name.
        self.assertEqual(self.verdicts(result)["logo"], (22, "within"))
        self.counts(result, judged=4, within=4)
        # Of two at one request, the first in the file.
        result = self.judge(run(logo=100), run(logo=100))
        self.assertEqual(result["alignment"]["name"], "logo")
        self.assertEqual(self.verdicts(result)["title"], (0, "within"))
        # The earliest that both matched: the candidate has no logo.
        result = self.judge(run(), run("mark_missed", logo=None))
        self.assertEqual(result["alignment"]["name"], "title")

    def test_an_unknown_alignment_name_is_refused(self):
        for name in ("castle", "Title", "title ", ""):
            with self.subTest(name=name):
                self.refused(run(), run(), "--align: the route has no action", f"--align={name}")

    def test_the_default_alignment_does_not_skip_a_missed_action(self):
        candidate = run("mark_missed", logo=None, title=108, star=908, door=1208, flag=1508)
        result = self.judge(run(), candidate)
        self.assertEqual(result["alignment"]["name"], "title")
        self.assertEqual(self.verdicts(result)["logo"], (None, "not_reached"))
        self.assertEqual(result["failures"], ["not_reached"])
        self.counts(result, judged=4, within=3, not_reached=1)
        # Named, the earlier action is left out and the candidate's status is only reported.
        result = self.judge(run(), candidate, "--align", "title")
        self.assertEqual(self.verdicts(result)["logo"], (None, "not_judged"))
        self.assertEqual((result["verdict"], result["candidate_status"]), ("pass", "mark_missed"))
        self.counts(result, judged=3, within=3, not_judged=1)

    def test_an_alignment_with_nothing_after_it_fails(self):
        result = self.judge(run(), run(), "--align", "flag")
        self.assertEqual(result["failures"], ["nothing_judged"])
        self.counts(result, not_judged=4)
        only = report(actions(EXACT)[:1])
        self.assertEqual(self.judge(only, only)["failures"], ["nothing_judged"])

    def test_earlier_lets_a_faster_candidate_pass_and_keeps_the_later_limit(self):
        fast = run(star=600, door=800, flag=1000)
        plain = self.judge(run(), fast)
        self.assertEqual(plain["failures"], ["outside_window"])
        self.assertNotIn("earlier_allowed", plain)
        result = self.judge(run(), fast, "--earlier")
        self.assertEqual((result["verdict"], result["earlier_allowed"]), ("pass", True))
        self.assertEqual(self.verdicts(result), {
            "logo": (0, "aligned"), "title": (0, "within"), "star": (-300, "earlier"),
            "door": (-400, "earlier"), "flag": (-500, "earlier")})
        self.counts(result, judged=4, within=1, earlier=3)
        self.assertEqual(result["largest_difference"], 500)
        # Sooner inside the window is within, as without the option.
        near = self.judge(run(), run(star=880), "--earlier")
        self.assertEqual(self.verdicts(near)["star"], (-20, "within"))
        self.assertEqual(self.verdicts(self.judge(run(), run(star=870), "--earlier"))["star"],
                         (-30, "within"))
        self.assertEqual(self.verdicts(self.judge(run(), run(star=869), "--earlier"))["star"],
                         (-31, "earlier"))
        self.counts(near, judged=4, within=4, earlier=0)
        # Later is held to the window still.
        late = self.judge(run(), run(star=600, flag=1531), "--earlier")
        self.assertEqual(self.verdicts(late)["flag"], (31, "outside"))
        self.assertEqual(late["failures"], ["outside_window"])
        edge = self.judge(run(), run(star=600, flag=1530), "--earlier")
        self.assertEqual(edge["verdict"], "pass")

    def test_earlier_fails_a_changed_order(self):
        # The door comes before the star: allowed sooner, but not out of order.
        swapped = run(star=700, door=650, flag=1000)
        result = self.judge(run(), swapped, "--earlier")
        self.assertEqual(result["failures"], ["order_changed"])
        self.counts(result, judged=4, within=1, earlier=3, order_inversions=1)
        # Inside the window too, where the plain comparison only counts it.
        near, close = run(star=900, door=910), run(star=915, door=905)
        self.assertEqual(self.judge(near, close)["verdict"], "pass")
        self.assertEqual(self.judge(near, close, "--earlier")["failures"], ["order_changed"])
        # Two actions that the candidate has at one request have not changed order.
        level = self.judge(run(), run(star=650, door=650, flag=1000), "--earlier")
        self.assertEqual((level["verdict"], level["counts"]["order_inversions"]), ("pass", 0))

    def test_earlier_fails_an_action_the_candidate_had_at_arming(self):
        # The star is armed at 101, after the title. Matched there, its
        # picture was already showing: sooner by 799 says nothing.
        stale = run(star=101)
        result = self.judge(run(), stale, "--earlier")
        self.assertEqual(self.verdicts(result)["star"], (-799, "earlier"))
        self.assertEqual(result["failures"], ["earlier_at_arming"])
        self.assertEqual(self.judge(run(), stale)["failures"], ["outside_window"])
        # At arming and inside the window is reported and passes, as without the option.
        near = self.judge(run(star=120), stale, "--earlier")
        self.assertEqual((near["verdict"], near["counts"]["at_arming"]), ("pass", 1))

    def test_earlier_shows_in_the_counts_line_and_the_table(self):
        fast = run(star=600, door=800, flag=1000)
        code, out, _ = self.call(run(), fast, "--earlier", "--counts-only")
        self.assertEqual(code, 0)
        self.assertIn("within 1, earlier 3, outside 0,", out)
        _, plain, _ = self.call(run(), run(), "--counts-only")
        self.assertNotIn("earlier", plain)
        _, table, _ = self.call(run(), run(star=700, door=650, flag=1000), "--earlier")
        self.assertIn("Order, judged: first, reference has star before door", table)
        public = json.loads(self.call(run(), fast, "--earlier", "--counts-only", "--json")[1])
        self.assertEqual(public["earlier_allowed"], True)

    def test_a_changed_order_is_counted_and_not_judged(self):
        # Both within the window, but the door now comes before the star.
        result = self.judge(run(star=900, door=910), run(star=915, door=905))
        self.assertEqual(self.verdicts(result)["star"], (15, "within"))
        self.assertEqual(self.verdicts(result)["door"], (-5, "within"))
        self.assertEqual((result["verdict"], result["failures"]), ("pass", []))
        self.counts(result, judged=4, within=4, order_inversions=1)
        self.assertEqual(result["order_pair"], {"reference_first": "star", "candidate_first": "door"})
        # A mark that shows after three later actions: three pairs. The first
        # is the title, which the candidate has before the earlier logo.
        late = run(logo=1300)
        result = self.judge(run(), late, "--window", "2000")
        self.assertEqual(result["verdict"], "pass")
        self.counts(result, judged=4, within=4, order_inversions=3)
        self.assertEqual(result["order_pair"], {"reference_first": "logo", "candidate_first": "title"})
        # Of two earlier actions that the candidate has at one request, the first is named.
        def listed(*requests):
            return report([one(name, kind, 0, request) for (name, kind), request
                           in zip((("lamp", "mark"), ("bell", "mark"), ("gate", "wait")), requests)])

        result = self.judge(listed(1, 2, 3), listed(9, 9, 5), "--align", "lamp")
        self.counts(result, judged=2, within=2, order_inversions=2)
        self.assertEqual(result["order_pair"], {"reference_first": "lamp", "candidate_first": "gate"})
        # Only the actions the verdict rests on are counted.
        result = self.judge(run(), late, "--align", "title")
        self.counts(result, judged=3, within=3, not_judged=1)
        self.assertEqual(result["order_pair"], None)
        missed = run("mark_missed", star=915, door=905, flag=None)
        self.counts(self.judge(run(star=900, door=910), missed), judged=4, within=3, not_reached=1,
                    order_inversions=1)

    def test_equal_requests_are_no_inversion(self):
        tie = run(star=900, door=900)
        apart = run(star=905, door=903)
        for reference, candidate in ((tie, tie), (tie, apart), (apart, tie), (apart, apart),
                                     (tie, run(star=900, door=903))):
            result = self.judge(reference, candidate)
            self.assertEqual(result["verdict"], "pass")
            self.counts(result, judged=4, within=4)
            self.assertEqual(result["order_pair"], None)
        self.counts(self.judge(run(star=902, door=903), apart), judged=4, within=4,
                    order_inversions=1)

    def test_ticks_are_reported_and_not_judged(self):
        ticks = {"logo": 50_000, "title": 110_000, "star": 9_000_000, "door": 1_200_000_000,
                 "flag": 2**64 - 1}
        result = self.judge(run(), run(ticks=ticks))
        self.assertEqual(result["verdict"], "pass")
        self.assertEqual(result["alignment"]["tick_offset"], 10_000)
        # (110,000 - 10,000) - 100,000, then (9,000,000 - 10,000) - 900,000.
        self.assertEqual([row["tick_difference"] for row in result["actions"]][:3],
                         [0, 0, 8_090_000])
        self.assertEqual(result["actions"][4]["tick_difference"], 2**64 - 1 - 10_000 - 1_500_000)
        self.assertEqual(result["actions"][2]["candidate"],
                         {"status": "matched", "armed_request": 101, "request": 900,
                          "ticks": 9_000_000})

    def test_a_match_at_the_armed_request_is_noted_and_not_failed(self):
        def notes(result):
            return {row["name"]: row["at_arming"] for row in result["actions"]}

        # Armed at the request it matched at: the picture was already showing.
        result = self.judge(run(armed={"star": 900, "door": 1200}),
                            run(armed={"title": 99, "door": 1200, "flag": 1500}))
        self.assertEqual(notes(result), {"logo": None, "title": None, "star": "reference",
                                         "door": "both", "flag": "candidate"})
        self.assertEqual(result["verdict"], "pass")
        self.counts(result, judged=4, within=4, at_arming=3)
        self.assertEqual(result["actions"][3]["reference"]["armed_request"], 1200)
        # The alignment action is counted too, and there it fails: see below.
        result = self.judge(run(armed={"logo": 40}), run())
        self.assertEqual((notes(result)["logo"], result["counts"]["at_arming"]), ("reference", 1))
        # Left out by a named alignment action, it is noted and not counted.
        result = self.judge(run(armed={"logo": 40}), run(), "--align", "title")
        self.assertEqual((notes(result)["logo"], result["counts"]["at_arming"]), ("reference", 0))
        # So is an action whose difference could not be taken.
        result = self.judge(run(armed={"flag": 1500}), run("mark_missed", flag=None))
        self.assertEqual((notes(result)["flag"], result["counts"]["at_arming"]), ("reference", 0))
        self.assertEqual(result["failures"], ["not_reached"])
        # An outside action is counted, and a held row counts from its first request.
        result = self.judge(run(), run(star=940, armed={"star": 940}, last={"star": 944}))
        self.assertEqual((notes(result)["star"], result["counts"]["at_arming"]), ("candidate", 1))
        self.assertEqual(result["failures"], ["outside_window"])
        # An action that was armed and never matched has no request to note.
        result = self.judge(run(), run("mark_missed", flag=None, armed={"flag": 1500}))
        self.assertEqual(notes(result)["flag"], None)
        # Nor has one that was never armed, in either run or in both.
        unarmed = run("budget_exhausted", flag=None, unmatched={"flag": "not_armed"})
        self.assertEqual(unarmed["route"]["actions"][4]["armed_request"], None)
        for reference, candidate in ((run(), unarmed), (unarmed, run()), (unarmed, unarmed)):
            self.assertEqual(notes(self.judge(reference, candidate))["flag"], None)

    def test_an_alignment_action_matched_at_arming_fails(self):
        # Its request is when it was armed, so no offset can be taken from it.
        early = {"logo": 40}
        for reference, candidate, note in ((run(armed=early), run(), "reference"),
                                           (run(), run(armed=early), "candidate"),
                                           (run(armed=early), run(armed=early), "both")):
            with self.subTest(note=note):
                # The earliest action that both matched, without a name.
                result = self.judge(reference, candidate)
                self.assertEqual(result["alignment"]["name"], "logo")
                self.assertEqual(result["actions"][0]["at_arming"], note)
                self.assertEqual(result["failures"], ["alignment_at_arming"])
                # The table and the counts are as without the failure.
                self.assertEqual(self.verdicts(result), self.verdicts(self.judge(run(), run())))
                self.counts(result, judged=4, within=4, at_arming=1)
                code, out, err = self.call(reference, candidate, "--counts-only")
                self.assertEqual((code, err), (1, ""))
                self.assertTrue(out.startswith("Route comparison fail (alignment_at_arming): "), out)
                # Named elsewhere, the logo is left out and the comparison passes.
                result = self.judge(reference, candidate, "--align", "title")
                self.assertEqual((result["verdict"], result["actions"][0]["at_arming"]),
                                 ("pass", note))
        # A named alignment action whose picture was showing when it was armed
        # leaves out what the reference saw before that arming: a wrong pass.
        door = {"door": 1200}
        for reference, candidate, note in (
            (run(armed=door), run("mark_missed", star=None), "reference"),
            (run(), run("mark_missed", star=None, armed=door), "candidate"),
            (run(armed=door), run("mark_missed", star=None, armed=door), "both"),
        ):
            with self.subTest(named=note):
                result = self.judge(reference, candidate, "--align", "door")
                self.assertEqual(self.verdicts(result), {
                    "logo": (0, "not_judged"), "title": (0, "not_judged"),
                    "star": (None, "not_judged"), "door": (0, "aligned"), "flag": (0, "within")})
                self.assertEqual(result["actions"][3]["at_arming"], note)
                self.assertEqual(result["failures"], ["alignment_at_arming"])
                self.counts(result, judged=1, within=1, not_judged=3, at_arming=1)
                self.assertEqual(self.call(reference, candidate, "--align", "door")[0], 1)
        # The same alignment armed one request before its picture passes.
        result = self.judge(run(armed={"door": 1199}), run("mark_missed", star=None),
                            "--align", "door")
        self.assertEqual(result["verdict"], "pass")
        # With the other failures, after the alignment's own.
        result = self.judge(run(armed=early), run("halted", star=931, flag=None,
                                                  unmatched={"flag": "pending"}))
        self.assertEqual(result["failures"], ["candidate_halted", "alignment_at_arming",
                                              "outside_window", "not_reached"])
        # An alignment action that only one run matched, at arming: both reasons.
        result = self.judge(run(armed={"star": 900}), run("mark_missed", star=None),
                            "--align", "star")
        self.assertEqual(result["failures"], ["alignment_unmatched", "alignment_at_arming"])

    def test_the_last_request_of_a_held_row_changes_no_verdict(self):
        # The next segment starts after the row, so its actions are armed later.
        held = run(last={"title": 104, "star": 2**32 - 1})
        self.assertEqual(held["route"]["actions"][1]["last_request"], 104)
        self.assertEqual(held["route"]["actions"][2]["armed_request"], 105)
        for reference, candidate in ((run(), held), (held, run())):
            result = self.judge(reference, candidate)
            self.assertEqual(result["verdict"], "pass")
            self.assertEqual(self.verdicts(result), self.verdicts(self.judge(run(), run())))
            self.counts(result, judged=4, within=4)

    def test_launch_settings_that_differ_are_noted_and_not_judged(self):
        def with_setup(**members):
            return {**run(), **members}

        save = {"kind": "eeprom", "bytes": 512, "initial_sha256": "d4" * 32,
                "final_sha256": "d4" * 32, "changed": False, "busy": False}
        cheats = {"sha256": "e5" * 32, "codes": 1, "stores": 40, "skipped": 0}
        pak = {"kind": "controller", "initial_sha256": "f6" * 32, "final_sha256": "f6" * 32,
               "changed": False}
        base = with_setup(expansion_pak=False, renderer="one device", save=save, cheats=cheats,
                          paks=[pak, None, None, None])
        # What happened in the run is no setting: the final save, the stores of a cheat.
        after = with_setup(expansion_pak=False, renderer="one device",
                           save={**save, "final_sha256": "07" * 32, "changed": True, "busy": True},
                           cheats={**cheats, "stores": 41, "skipped": 2},
                           paks=[{**pak, "final_sha256": "18" * 32, "changed": True}, None, None, None],
                           fields=[{"index": 1}], state_digest="29" * 32, requested_fields=9000,
                           host={"os": "another"}, execution={"ir_retired": 1}, halt=None)
        result = self.judge(base, after)
        self.assertEqual((result["verdict"], result["setup_differences"]), ("pass", []))
        self.counts(result, judged=4, within=4)
        for member, changed in (
            ("expansion_pak", {"expansion_pak": True}),
            ("buffered_eeprom", {"buffered_eeprom": True}),
            ("render_scale", {"render_scale": 2}),
            ("vi_gamma_dither", {"vi_gamma_dither": False}),
            ("renderer", {"renderer": "another device"}),
            ("cheats", {"cheats": {**cheats, "sha256": "3a" * 32}}),
            ("patches", {"patches": {"original_sha256": "4b" * 32, "applied": []}}),
            ("save", {"save": {**save, "initial_sha256": "5c" * 32}}),
            ("save", {"save": {**save, "kind": "sram", "bytes": 32768}}),
            ("save", {"save": None}),
            ("paks", {"paks": [None, pak, None, None]}),
            ("paks", {"paks": [{**pak, "initial_sha256": "6d" * 32}, None, None, None]}),
            ("paks", {"paks": [{"kind": "rumble", "motor_on": False}, None, None, None]}),
            ("disk_drive", {"disk_drive": {"ipl_sha256": "7e" * 32}}),
            ("disk", {"disk": {"inserted": True, "written_blocks": 0, "sha256": "8f" * 32}}),
            ("mouse", {"mouse": {"port": 1}}),
            ("sd_card", {"sd_card": {"written_sectors": 0, "sha256": "90" * 32}}),
            ("voice_unit", {"voice_unit": {}}),
            ("snap_station", {"snap_station": {}}),
            ("is_viewer", {"is_viewer": {"output": "", "bytes": 0, "dropped": 0}}),
        ):
            with self.subTest(member=member):
                for pair in ((base, {**base, **changed}), ({**base, **changed}, base)):
                    result = self.judge(*pair)
                    self.assertEqual((result["verdict"], result["setup_differences"]),
                                     ("pass", [member]))
                    self.counts(result, judged=4, within=4, setup_differences=1)
        # A setting that is spelt out and one that is left out are the same.
        self.assertEqual(self.judge(base, {**base, "render_scale": 1, "buffered_eeprom": False})
                         ["setup_differences"], [])
        # A cheat on one machine alone, as the public test's second machine has.
        plain = dict(base)
        del plain["cheats"]
        differing = {**plain, "expansion_pak": True, "save": None}
        result = self.judge(base, differing)
        self.assertEqual(result["setup_differences"], ["expansion_pak", "cheats", "save"])
        self.counts(result, judged=4, within=4, setup_differences=3)
        code, out, _ = self.call(base, differing)
        self.assertEqual(code, 0)
        self.assertEqual(out.splitlines()[-2], "Setup differs, not judged: expansion_pak, cheats, save")
        self.assertIn(", setup differences 3, window 30, timing unknown", out.splitlines()[-1])
        # The values are data from another program and are never printed.
        odd = {**base, "renderer": ["\x1b[2J", {"deep": [1, 2]}], "save": "sram", "paks": {"1": 2},
               "cheats": 7, "mouse": "\x1b]0;title\x07"}
        code, out, err = self.call(base, odd)
        self.assertEqual((code, err), (0, ""))
        self.assertEqual(out.splitlines()[-2],
                         "Setup differs, not judged: renderer, cheats, save, paks, mouse")
        self.assertNotIn("\x1b", out)

    def test_reports_of_different_runs_are_refused(self):
        other = "c3" * 32
        renamed = run()
        renamed["route"]["actions"][2]["name"] = "moon"
        swapped = run()
        swapped["route"]["actions"][2]["name"] = "flag"
        swapped["route"]["actions"][4]["name"] = "star"
        shorter = run()
        del shorter["route"]["actions"][4]
        kind = run()
        kind["route"]["actions"][4]["kind"] = "wait"
        for reason, candidate in (
            ("different route files", report(actions(EXACT), route=other)),
            ("different cartridge images", report(actions(EXACT), program=other)),
            ("different grids", report(actions(EXACT), grid="16x12")),
            ("different action names", renamed),
            ("different action names", swapped),
            ("different action names", shorter),
            ("different kind", kind),
        ):
            with self.subTest(reason=reason):
                self.refused(run(), candidate, reason)
                self.refused(candidate, run(), reason)

    def test_same_actions_takes_two_route_files_that_list_the_same_actions(self):
        other = "c3" * 32
        added = {"route_files_differ": True, "candidate_route_sha256": other}
        # A copy with idle requests added: every action 8 later, the star 12.
        late = {name: request + 8 for name, request in EXACT.items()}
        copy_ = report(actions({**late, "star": 912}), route=other)
        self.refused(run(), copy_, "different route files")
        self.refused(run(), copy_, "different route files", "--align", "title", "--counts-only")
        for options in ([], ["--align", "title"], ["--window", "3"]):
            with self.subTest(options=options):
                result = self.judge(run(), copy_, "--same-actions", *options)
                self.assertEqual({key: result[key] for key in added}, added)
                self.assertEqual(result["route_sha256"], ROUTE)
                # Otherwise it is the comparison of the same runs of one file.
                same = report(actions({**late, "star": 912}))
                expected = self.judge(run(), same, *options)
                self.assertEqual({key: value for key, value in result.items() if key not in added},
                                 expected)
                self.assertEqual(self.verdicts(result)["star"][0], 4)
                self.assertEqual(result["verdict"], "fail" if "3" in options else "pass")
                # Either file can be the reference.
                back = self.judge(copy_, run(), "--same-actions", *options)
                self.assertEqual((back["route_sha256"], back["candidate_route_sha256"]),
                                 (other, ROUTE))
                self.assertEqual(back["verdict"], result["verdict"])
        # The table names the second file, and the last line says so without it.
        code, out, err = self.call(run(), copy_, "--same-actions", "--align", "title")
        self.assertEqual((code, err), (0, ""))
        base = self.call(run(), report(actions({**late, "star": 912})), "--align", "title")[1]
        lines = out.splitlines()
        self.assertEqual(lines[1], f"Candidate route SHA-256 {other}: "
                                   "the route files differ and list the same actions")
        self.assertEqual("\n".join([*lines[:1], *lines[2:-1]]),
                         "\n".join(base.splitlines()[:-1]))
        self.assertEqual(lines[-1], base.splitlines()[-1] + ", route files differ")
        line = ("Route comparison pass: reference completed, candidate completed, judged 3, "
                "within 3, outside 0, not reached 0, reference missing 0, not judged 1, "
                "largest difference 4, matched at arming 0, order inversions 0, "
                "setup differences 0, window 30, timing unknown, route files differ")
        self.assertEqual(lines[-1], line)
        # The counts alone say that the files differ, and name neither.
        code, out, err = self.call(run(), copy_, "--same-actions", "--align", "title",
                                   "--counts-only")
        self.assertEqual((code, out, err), (0, line + "\n", ""))
        code, data, err = self.call(run(), copy_, "--same-actions", "--align", "title",
                                    "--counts-only", "--json")
        self.assertEqual((code, err), (0, ""))
        self.assertEqual(sorted(json.loads(data)), [
            "candidate_status", "counts", "failures", "format", "largest_difference",
            "reference_status", "route_files_differ", "timing", "verdict", "version", "window"])
        self.assertIs(json.loads(data)["route_files_differ"], True)
        for private in (*KINDS, ROUTE, PROGRAM, other, "32x24", "sha256"):
            self.assertNotIn(private, out)
            self.assertNotIn(private, data)

    def test_same_actions_changes_nothing_for_one_route_file(self):
        candidate = run("mark_missed", title=108, star=939, door=1207, flag=None)
        for options in ([], ["--json"], ["--counts-only"], ["--counts-only", "--json"],
                        ["--align", "title", "--window", "40"]):
            with self.subTest(options=options):
                plain = self.call(run(), candidate, *options)
                self.assertEqual(self.call(run(), candidate, "--same-actions", *options), plain)
                self.assertNotIn("differ", plain[1].replace("difference", ""))
                self.assertNotIn("candidate_route_sha256", plain[1])

    def test_same_actions_still_refuses_other_runs_and_other_actions(self):
        other = "c3" * 32
        # Two files of one image and grid whose actions are not the same list.
        renamed = report(actions(EXACT), route=other)
        renamed["route"]["actions"][2]["name"] = "moon"
        swapped = report(actions(EXACT), route=other)
        swapped["route"]["actions"][2]["name"] = "flag"
        swapped["route"]["actions"][4]["name"] = "star"
        shorter = report(actions(EXACT), route=other)
        del shorter["route"]["actions"][4]
        longer = report(actions(EXACT), route=other)
        longer["route"]["actions"].append(one("gate", "mark", 1201, 1600))
        kind = report(actions(EXACT), route=other)
        kind["route"]["actions"][4]["kind"] = "wait"
        for reason, candidate in (
            ("different action names", renamed),
            ("different action names", swapped),
            ("different action names", shorter),
            ("different action names", longer),
            ("different kind", kind),
            # The same actions for another image or on another grid.
            ("different cartridge images", report(actions(EXACT), route=other, program="d4" * 32)),
            ("different cartridge images", report(actions(EXACT), program="d4" * 32)),
            ("different grids", report(actions(EXACT), route=other, grid="16x12")),
        ):
            with self.subTest(reason=reason):
                self.refused(run(), candidate, reason, "--same-actions")
                self.refused(candidate, run(), reason, "--same-actions")
        # The option takes no value and has one spelling.
        self.refused(run(), run(), "unrecognized arguments|ambiguous|expected", "--same")
        self.refused(run(), run(), "explicit argument", "--same-actions=1")

    def test_a_file_that_is_not_a_route_report_is_refused(self):
        plain = run()
        del plain["route"]
        plain["input"] = {"source": "default"}
        startup = dict(run(), format="pinch64-cartridge-startup")
        for reason, content in (
            ("no route", plain),
            ("not a version 2 cartridge run report", startup),
            ("not a version 2 cartridge run report", dict(run(), version=3)),
            ("not a version 2 cartridge run report", dict(run(), version="2")),
            ("not a version 2 cartridge run report", dict(run(), version=2.0)),
            ("not a version 2 cartridge run report", [run()]),
            ("not a version 2 cartridge run report", "route"),
            ("not a version 2 cartridge run report", b"null"),
            ("not a version 2 cartridge run report", b"{}"),
        ):
            with self.subTest(reason=reason, content=str(content)[:40]):
                for pair in ((run(), content), (content, run())):
                    code, out, err = self.call(*pair)
                    self.assertEqual((code, out), (2, ""))
                    self.assertRegex(err, reason)
        # Each side is named by its role, never by its path.
        self.assertRegex(self.call(plain, run())[2], "error: reference report: no route")
        self.assertRegex(self.call(run(), plain)[2], "error: candidate report: no route")
        self.assertNotIn(".json", self.call(run(), plain)[2].split("error:", 1)[1])

    def test_a_missing_file_or_a_directory_is_refused(self):
        with tempfile.TemporaryDirectory() as tmp:
            good = Path(tmp) / "good.json"
            good.write_text(json.dumps(run()))
            for other in (Path(tmp) / "absent.json", Path(tmp)):
                err = io.StringIO()
                with redirect_stderr(err), self.assertRaises(SystemExit) as stop:
                    tool["main"]([str(good), str(other)])
                self.assertEqual(stop.exception.code, 2)
                self.assertIn("candidate report: expected a regular file", err.getvalue())

    def test_text_that_is_not_one_json_document_is_refused(self):
        good = json.dumps(run()).encode()
        twice = good.replace(b'"version": 2', b'"version": 2, "version": 2')
        self.assertNotEqual(twice, good)
        for reason, content in (
            ("not one valid JSON document", b""),
            ("not one valid JSON document", b"{"),
            ("not one valid JSON document", good[:-1]),
            ("not one valid JSON document", good + b"\n" + good),
            ("not one valid JSON document", b"Route completed grid 32x24\n"),
            ("not one valid JSON document", b"\xff" + good),
            ("not one valid JSON document", b"\xef\xbb\xbf" + good),
            ("not one valid JSON document", good.decode().encode("utf-16")),
            ("not one valid JSON document", b"[" * 200_000),
            ("not one valid JSON document|ticks is not an unsigned integer",
             good.replace(b"1500000", b"9" * 5000)),
            ("a member is given twice", twice),
            ("a number is not finite", good.replace(b"1500000", b"NaN")),
            ("a number is not finite", good.replace(b"1500000", b"-Infinity")),
        ):
            with self.subTest(content=content[:24]):
                self.refused(run(), content, f"candidate report: .*({reason})")
        self.assertEqual(self.call(run(), good + b"\n")[0], 0)

    def test_a_report_above_the_size_limit_is_refused(self):
        good = json.dumps(run()).encode()
        with patch.dict(tool["main"].__globals__, LIMIT=len(good)):
            self.assertEqual(self.call(good, good)[0], 0)
            self.refused(good, good + b" ", "candidate report: larger than")
        self.assertEqual(tool["LIMIT"], 64 * 1024 * 1024)

    def test_wrong_types_and_inconsistent_actions_are_refused(self):
        def star(**changes):
            return lambda r: r["route"]["actions"][2].update(changes)

        def logo(**changes):
            return lambda r: r["route"]["actions"][0].update(changes)

        def without(key):
            return lambda r: r["route"]["actions"][2].pop(key)

        def no_sighting(r):
            for key in ("request", "ticks", "distance"):
                r["route"]["actions"][2].pop(key)
            r["route"]["actions"][2].update(status="missed")
            r["route"].update(status="mark_missed")

        between = "action 3: request, ticks, distance or last_request without a match"
        for reason, damage in (
            ("action 3: request is not an unsigned integer", star(request=True)),
            ("action 3: request is not an unsigned integer", star(request=-1)),
            ("action 3: request is not an unsigned integer", star(request=900.0)),
            ("action 3: request is not an unsigned integer", star(request="900")),
            ("action 3: request is not an unsigned integer", star(request=2**32)),
            ("action 3: request is not an unsigned integer", star(request=None)),
            ("action 3: ticks is not an unsigned integer", star(ticks=2**64)),
            ("action 3: ticks is not an unsigned integer", star(ticks=[900000])),
            ("action 3: distance is not an unsigned integer", star(distance=-1)),
            ("action 3: distance is not an unsigned integer", star(distance=0.5)),
            ("action 3: matched without request", without("request")),
            ("action 3: matched without request", without("ticks")),
            ("action 3: matched without request", without("distance")),
            ("action 3: matched without request", without("last_request")),
            ("action 3: last_request is not an unsigned integer", star(last_request="900")),
            ("action 3: last_request is not an unsigned integer", star(last_request=True)),
            ("action 3: last_request is not an unsigned integer", star(last_request=900.0)),
            ("action 3: last_request is not an unsigned integer", star(last_request=-1)),
            ("action 3: last_request is not an unsigned integer", star(last_request=2**32)),
            ("action 3: last_request is not an unsigned integer", star(last_request=None)),
            ("action 3: last_request is before request", star(last_request=899)),
            (between, star(status="missed")),
            (between, star(status="pending")),
            (between, no_sighting),
            ("action 3: unknown status", star(status="timed_out")),
            ("action 3: unknown status", star(status="done")),
            ("action 3: unknown status", star(status=None)),
            ("action 3: unknown status", star(status=["matched"])),
            ("action 3: unknown kind", star(kind="jump")),
            ("action 3: unknown kind", star(kind=["mark"])),
            ("action 3: unknown kind", star(kind={})),
            ("action 3: invalid name", star(name=3)),
            ("action 3: invalid name", star(name="")),
            ("action 3: invalid name", star(name="Star")),
            ("action 3: invalid name", star(name="star\n")),
            ("action 3: invalid name", star(name="../star")),
            ("action 3: invalid name", star(name="s" * 33)),
            ("action 3: invalid name", without("name")),
            ("an action name is listed twice", star(name="logo")),
            ("action 3: no armed_request", without("armed_request")),
            ("action 3: armed_request is not an unsigned integer", star(armed_request="0")),
            ("action 3: armed_request is not an unsigned integer", star(armed_request=False)),
            ("action 3: armed_request disagrees", star(armed_request=None)),
            ("action 3: matched before it was armed", star(armed_request=901)),
            ("action 3: not an object", lambda r: r["route"]["actions"].__setitem__(2, "star")),
            ("action 1: not an object", lambda r: r["route"]["actions"].__setitem__(0, None)),
            ("the ticks of the matched actions", star(ticks=99_999)),
            ("the ticks of the matched actions", logo(request=100, last_request=100)),
            ("no route actions", lambda r: r["route"].update(actions={"star": 900})),
            ("no route actions", lambda r: r["route"].pop("actions")),
            ("no route", lambda r: r.update(route=[r["route"]])),
            ("unknown route status", lambda r: r["route"].update(status="done")),
            ("unknown route status", lambda r: r["route"].update(status=0)),
            ("unknown route status", lambda r: r["route"].update(status=["completed"])),
            ("invalid route grid", lambda r: r["route"].update(grid="0x24")),
            ("invalid route grid", lambda r: r["route"].update(grid="65x24")),
            ("invalid route grid", lambda r: r["route"].update(grid="32x24x1")),
            ("invalid route grid", lambda r: r["route"].update(grid=32)),
            ("no route SHA-256", lambda r: r["route"].update(sha256=ROUTE.upper())),
            ("no route SHA-256", lambda r: r["route"].update(sha256=ROUTE[:-1])),
            ("no route SHA-256", lambda r: r["route"].update(sha256=None)),
            ("no cartridge SHA-256", lambda r: r.pop("cartridge_sha256")),
            ("no cartridge SHA-256", lambda r: r.update(cartridge_sha256=PROGRAM + "\n")),
            ("no cartridge SHA-256", lambda r: r.update(cartridge_sha256=7)),
            ("the input is not the reported route", lambda r: r.update(input={"source": "script"})),
            ("the input is not the reported route", lambda r: r["input"].update(route_sha256="c3" * 32)),
            ("the input is not the reported route", lambda r: r.pop("input")),
            ("the input is not the reported route", lambda r: r.update(input="route")),
        ):
            with self.subTest(reason=reason):
                damaged = copy.deepcopy(run())
                damage(damaged)
                self.refused(run(), damaged, f"candidate report: {reason}")
                self.refused(damaged, damaged, f"reference report: {reason}")

    def test_a_status_that_its_actions_contradict_is_refused(self):
        def status(name):
            return lambda r: r["route"].update(status=name)

        def then(*steps):
            return lambda r: [step(r) for step in steps]

        def lose(index, name):
            return lambda r: unmatch(r, index, name)

        disagree = "the route status disagrees with its actions"
        for reason, damage in (
            # A route that reached its end is past every wait and left no mark pending.
            (disagree, lose(4, "pending")),
            (disagree, lose(4, "missed")),
            (disagree, then(lose(4, "not_armed"), lose(3, "timed_out"))),
            (disagree, then(lose(4, "not_armed"), lose(3, "pending"))),
            (disagree, then(lose(4, "not_armed"), lose(3, "not_armed"))),
            (disagree, status("mark_missed")),
            (disagree, then(status("mark_missed"), lose(4, "pending"))),
            (disagree, then(status("mark_missed"), lose(0, "missed"), lose(4, "pending"))),
            # Only a wait that timed out stops a route that way.
            (disagree, status("wait_timed_out")),
            (disagree, then(status("wait_timed_out"), lose(4, "not_armed"), lose(3, "pending"))),
            (disagree, then(status("budget_exhausted"), lose(4, "not_armed"), lose(3, "timed_out"))),
            (disagree, then(status("interrupted"), lose(4, "not_armed"), lose(3, "timed_out"))),
            # Nothing is armed after a wait that did not match.
            ("action 5: armed after a wait that did not match",
             then(status("wait_timed_out"), lose(3, "timed_out"))),
            ("action 5: armed after a wait that did not match",
             then(status("halted"), lose(3, "pending"), lose(4, "pending"))),
            ("action 3: armed after a wait that did not match",
             then(status("budget_exhausted"), lose(1, "pending"), lose(3, "not_armed"),
                  lose(4, "not_armed"))),
            ("action 4: armed after a wait that did not match",
             then(status("halted"), lose(1, "not_armed"), lose(2, "not_armed"),
                  lose(3, "timed_out"), lose(4, "not_armed"))),
            # A segment starts at the request after its wait's row.
            ("action 3: armed before the wait before it was over",
             lambda r: r["route"]["actions"][2].update(armed_request=100)),
            ("action 4: armed before the wait before it was over",
             lambda r: r["route"]["actions"][3].update(armed_request=0)),
            ("action 5: armed before the wait before it was over",
             lambda r: r["route"]["actions"][3].update(last_request=1500)),
            ("action 5: armed before the wait before it was over",
             then(status("mark_missed"), lose(4, "missed"),
                  lambda r: r["route"]["actions"][4].update(armed_request=1200))),
        ):
            with self.subTest(reason=reason):
                damaged = copy.deepcopy(run())
                damage(damaged)
                self.refused(run(), damaged, f"candidate report: {reason}")
                self.refused(damaged, run(), f"reference report: {reason}")
        # What a run can report is read.
        for good in (
            run("mark_missed", logo=None),
            run("wait_timed_out", title=None, star=None, door=None, flag=None),
            run("halted", door=None, flag=None),
            run("halted", door=None, flag=None, unmatched={"door": "pending"}),
            run("interrupted", star=None, door=None, flag=None,
                unmatched={"star": "pending", "door": "not_armed"}),
            run("budget_exhausted", star=None, flag=None, unmatched={"star": "missed"}),
            # A mark at the field the route ends at is never armed.
            run(flag=None, unmatched={"flag": "not_armed"}),
        ):
            self.assertIn(self.call(run(), good)[0], (0, 1))

    def test_not_enough_memory_is_refused(self):
        with patch.object(json, "loads", side_effect=MemoryError):
            self.refused(run(), run(), "reference report: too large to read into memory")
        with patch.dict(tool["main"].__globals__, compare=unittest.mock.Mock(side_effect=MemoryError)):
            self.refused(run(), run(), "too large or too deep to compare")

    def test_unread_members_do_not_matter(self):
        candidate = run()
        candidate.update(fields=[{"index": 1}], halt=None, audio={"frames": 7},
                         pinch64_version="9.9.9", requested_fields=9000)
        candidate["route"]["script_out"] = {"requests": 1700, "written": True, "sha256": "d4" * 32}
        candidate["route"]["actions"][0]["best"] = {"request": 7, "distance": 3}
        self.assertEqual(self.judge(run(), candidate), self.judge(run(), run()))

    def test_json_shape(self):
        # Both logos and the candidate's title matched at the request they were armed at.
        result = self.judge(run(armed={"logo": 40}),
                            run("mark_missed", title=108, star=939, door=1207, flag=None,
                                ticks={"title": 108_500}, armed={"logo": 40, "title": 108}),
                            "--align", "title")
        self.assertEqual(result, {
            "format": "pinch64-route-comparison", "version": 1,
            "verdict": "fail",
            "failures": ["alignment_at_arming", "outside_window", "not_reached"],
            "window": 30,
            "counts": {"judged": 3, "within": 1, "outside": 1, "not_reached": 1,
                       "reference_missing": 0, "not_judged": 1, "at_arming": 1,
                       "order_inversions": 0, "setup_differences": 0},
            "largest_difference": 31,
            "reference_status": "completed", "candidate_status": "mark_missed", "timing": "unknown",
            "order_pair": None, "setup_differences": [],
            "program_sha256": PROGRAM, "route_sha256": ROUTE, "grid": "32x24",
            "alignment": {"name": "title", "selected": "named", "offset": 8, "tick_offset": 8500},
            "actions": [
                {"name": "logo", "kind": "mark",
                 "reference": {"status": "matched", "armed_request": 40, "request": 40,
                               "ticks": 40_000},
                 "candidate": {"status": "matched", "armed_request": 40, "request": 40,
                               "ticks": 40_000},
                 "difference": -8, "tick_difference": -8500, "verdict": "not_judged",
                 "at_arming": "both"},
                {"name": "title", "kind": "wait",
                 "reference": {"status": "matched", "armed_request": 0, "request": 100,
                               "ticks": 100_000},
                 "candidate": {"status": "matched", "armed_request": 108, "request": 108,
                               "ticks": 108_500},
                 "difference": 0, "tick_difference": 0, "verdict": "aligned",
                 "at_arming": "candidate"},
                {"name": "star", "kind": "mark",
                 "reference": {"status": "matched", "armed_request": 101, "request": 900,
                               "ticks": 900_000},
                 "candidate": {"status": "matched", "armed_request": 109, "request": 939,
                               "ticks": 939_000},
                 "difference": 31, "tick_difference": 30_500, "verdict": "outside",
                 "at_arming": None},
                {"name": "door", "kind": "wait",
                 "reference": {"status": "matched", "armed_request": 101, "request": 1200,
                               "ticks": 1_200_000},
                 "candidate": {"status": "matched", "armed_request": 109, "request": 1207,
                               "ticks": 1_207_000},
                 "difference": -1, "tick_difference": -1500, "verdict": "within",
                 "at_arming": None},
                {"name": "flag", "kind": "mark",
                 "reference": {"status": "matched", "armed_request": 1201, "request": 1500,
                               "ticks": 1_500_000},
                 "candidate": {"status": "missed", "armed_request": 1208, "request": None,
                               "ticks": None},
                 "difference": None, "tick_difference": None, "verdict": "not_reached",
                 "at_arming": None},
            ],
        })

    def test_text_table(self):
        candidate = run("mark_missed", title=108, star=939, door=1207, flag=None,
                        ticks={"title": 108_500}, armed={"logo": 40, "title": 108})
        code, out, err = self.call(run(armed={"logo": 40}), candidate, "--align", "title")
        self.assertEqual((code, err), (1, ""))
        self.assertEqual(out.splitlines(), [
            f"Route SHA-256 {ROUTE} grid 32x24",
            f"Program SHA-256 {PROGRAM}",
            "Alignment title (named) offset +8 ticks +8500",
            "name   kind  reference  candidate  difference  ticks   verdict      note",
            "logo   mark  40         40         -8          -8500   not_judged   at_arming both",
            "title  wait  100        108        +0          +0      aligned      at_arming candidate",
            "star   mark  900        939        +31         +30500  outside",
            "door   wait  1200       1207       -1          -1500   within",
            "flag   mark  1500       missed     -           -       not_reached",
            ("Route comparison fail (alignment_at_arming, outside_window, not_reached): "
             "reference completed, candidate mark_missed, judged 3, within 1, outside 1, not reached 1, "
             "reference missing 0, not judged 1, largest difference 31, matched at arming 1, "
             "order inversions 0, setup differences 0, window 30, timing unknown"),
        ])
        code, out, _ = self.call(run(star=900, door=910), run(star=915, door=905))
        self.assertEqual(code, 0)
        self.assertEqual(out.splitlines()[2],
                         "Alignment logo (earliest matched in both) offset +0 ticks +0")
        self.assertEqual(out.splitlines()[-2], "Order, not judged: first, reference has star before "
                                               "door, candidate has them the other way round")
        self.assertIn(", order inversions 1, ", out.splitlines()[-1])
        code, out, _ = self.call(run(), run("mark_missed", star=None), "--align", "star")
        self.assertEqual((code, out.splitlines()[2]), (1, "Alignment star (named) not matched in both"))
        self.assertIn("largest difference none", out.splitlines()[-1])
        self.assertEqual(self.call(report([]), report([]))[1].splitlines()[2],
                         "Alignment none: no action matched in both")

    def test_counts_only_has_no_name_and_no_digest(self):
        cheated = {**run(armed={"star": 900, "flag": 1500}), "cheats": {"sha256": "e5" * 32}}
        cases = (
            (run(), run(), [], 0,
             ("Route comparison pass: reference completed, candidate completed, judged 4, "
              "within 4, outside 0, not reached 0, reference missing 0, not judged 0, "
              "largest difference 0, matched at arming 0, order inversions 0, "
              "setup differences 0, window 30, timing unknown")),
            (run(armed={"star": 900}), cheated, ["--align", "title"], 0,
             ("Route comparison pass: reference completed, candidate completed, judged 3, "
              "within 3, outside 0, not reached 0, reference missing 0, not judged 1, "
              "largest difference 0, matched at arming 2, order inversions 0, "
              "setup differences 1, window 30, timing unknown")),
            (run(star=900, door=910), run("mark_missed", star=915, door=905, flag=None), [], 1,
             ("Route comparison fail (not_reached): reference completed, candidate mark_missed, "
              "judged 4, within 3, outside 0, not reached 1, reference missing 0, not judged 0, "
              "largest difference 15, matched at arming 0, order inversions 1, "
              "setup differences 0, window 30, timing unknown")),
            (run(), run("mark_missed", star=None), ["--align", "star"], 1,
             ("Route comparison fail (alignment_unmatched): reference completed, "
              "candidate mark_missed, judged 0, within 0, outside 0, not reached 0, "
              "reference missing 0, not judged 4, largest difference none, matched at arming 0, "
              "order inversions 0, setup differences 0, window 30, timing unknown")),
            (run("budget_exhausted", flag=None, unmatched={"flag": "pending"}),
             run("halted", door=None, flag=None), ["--window", "7"], 1,
             ("Route comparison fail (reference_not_completed, candidate_halted, not_reached, "
              "reference_missing): reference budget_exhausted, candidate halted, judged 4, "
              "within 2, outside 0, not reached 1, reference missing 1, not judged 0, "
              "largest difference 0, matched at arming 0, order inversions 0, "
              "setup differences 0, window 7, timing unknown")),
        )
        for reference, candidate, options, status, line in cases:
            with self.subTest(line=line):
                code, out, err = self.call(reference, candidate, "--counts-only", *options)
                self.assertEqual((code, out, err), (status, line + "\n", ""))
                code, data, err = self.call(reference, candidate, "--counts-only", "--json", *options)
                self.assertEqual((code, err), (status, ""))
                self.assertEqual(sorted(json.loads(data)), [
                    "candidate_status", "counts", "failures", "format", "largest_difference",
                    "reference_status", "timing", "verdict", "version", "window"])
                full = self.judge(reference, candidate, *options)
                self.assertEqual(json.loads(data), {key: full[key] for key in json.loads(data)})
                self.assertEqual(sorted(json.loads(data)["counts"]), sorted(ZERO))
                for private in (*KINDS, ROUTE, PROGRAM, "32x24", "sha256", "cheats", "e5" * 32):
                    self.assertNotIn(private, out)
                    self.assertNotIn(private, data)

    def test_exit_status_of_the_command(self):
        with tempfile.TemporaryDirectory() as tmp:
            files = {"exact": run(), "late": run(star=931),
                     "other": report(actions(EXACT), route="c3" * 32)}
            for name, content in files.items():
                (Path(tmp) / f"{name}.json").write_text(json.dumps(content))
            (Path(tmp) / "broken.json").write_text("{")
            for status, arguments in (
                (0, ["exact.json", "exact.json"]),
                (0, ["exact.json", "late.json", "--window", "31", "--counts-only", "--json"]),
                (1, ["exact.json", "late.json"]),
                (1, ["exact.json", "late.json", "--counts-only"]),
                (2, ["exact.json", "other.json"]),
                (0, ["exact.json", "other.json", "--same-actions"]),
                (1, ["late.json", "other.json", "--same-actions", "--counts-only"]),
                (2, ["exact.json", "broken.json"]),
                (2, ["exact.json", "absent.json"]),
                (2, ["exact.json", "exact.json", "--align", "castle"]),
                (2, ["exact.json", "exact.json", "--win", "3"]),
                (2, ["exact.json"]),
            ):
                with self.subTest(arguments=arguments):
                    child = subprocess.run([sys.executable, "-I", "-B", str(SCRIPT), *arguments],
                                           cwd=tmp, capture_output=True, text=True, timeout=60,
                                           check=False)
                    self.assertEqual(child.returncode, status, child.stderr)
                    self.assertNotIn("Traceback", child.stderr)
                    self.assertEqual(child.stdout == "", status == 2)
                    self.assertEqual(child.stderr == "", status != 2)


if __name__ == "__main__":
    unittest.main()
