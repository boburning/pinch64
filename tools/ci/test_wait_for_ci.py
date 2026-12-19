# SPDX-License-Identifier: GPL-3.0-or-later
"""Exercise the delivery contract without contacting GitHub or sleeping."""

import io
import subprocess
import unittest
from unittest.mock import MagicMock, Mock, patch

import wait_for_ci as ci


HEAD, MERGE, TIP = "1" * 40, "2" * 40, "3" * 40
PR = {"state": "open", "merged": False, "mergeable": True,
      "head": {"sha": HEAD}, "base": {"ref": "main"}}
RUN = {"id": 71, "run_attempt": 2, "path": ".github/workflows/ci.yml",
       "event": "pull_request", "head_sha": HEAD, "status": "completed",
       "conclusion": "success", "pull_requests": [dict(PR, number=5)]}
PUSH = dict(RUN, event="push", head_branch="main", head_sha=TIP, pull_requests=[])
PENDING = dict(RUN, status="in_progress", conclusion=None)
JOB = {"id": 531, "run_id": 71, "run_attempt": 2, "name": "Required", "head_sha": HEAD,
       "status": "completed", "conclusion": "success", "completed_at": "2026-12-16T12:00:00Z"}


def runs(*items):
    return {"total_count": len(items), "workflow_runs": list(items)}


def jobs(*items):
    return {"total_count": len(items), "jobs": list(items)}


def observe(responses, number=5, commits=(HEAD,), signals=()):
    api = ci.GitHub(None)
    api.get = Mock(side_effect=responses)
    api.wakeups = lambda *_: (s for s in ("initial", *signals))
    return ci.wait(api, number, commits, 120)


class Clock:
    now = 0

    def monotonic(self):
        return self.now

    def sleep(self, seconds):
        self.now += seconds


class Delivery(unittest.TestCase):
    def test_ready_before_start_or_while_attaching(self):
        for before in ([], [runs(PENDING), PR]):
            result = observe([PR, *before, runs(RUN), jobs(JOB), PR], signals=["attach"])
            self.assertIn(HEAD, result)
            self.assertIn("/runs/71/attempts/2", result)
            self.assertIn("https://github.com/boburning/pinch64/actions/runs/71/job/531", result)
            self.assertNotIn("Covers", result)

    def test_other_suite_and_duplicate_wakes_do_not_decide_ci(self):
        player = dict(RUN, path=".github/workflows/player.yml", id=72)
        result = observe([PR, runs(player), runs(player, PENDING), None, PR, runs(player, RUN), jobs(JOB), PR],
                         signals=["check", "check", "silence"])
        self.assertIn(HEAD, result)
        with self.assertRaisesRegex(RuntimeError, "failure.*runs/72"):
            observe([PR, runs(PENDING, dict(player, conclusion="failure"))])

    def test_wrong_or_missing_run_cannot_supply_required(self):
        for wrong in (runs(), runs(dict(RUN, head_sha=TIP)), runs(dict(RUN, event="push")),
                      runs(dict(RUN, pull_requests=[dict(PR, number=6)])),
                      runs(dict(RUN, path="other.yml")), runs(RUN, dict(RUN, id=72)),
                      dict(runs(RUN), total_count=2)):
            with self.subTest(wrong=wrong), self.assertRaises(RuntimeError):
                observe([PR, wrong, jobs(JOB), PR])

    def test_job_is_from_the_same_successful_attempt(self):
        for bad in (jobs(), jobs(JOB, JOB), jobs(dict(JOB, run_id=72)),
                    jobs(dict(JOB, head_sha=MERGE)), jobs(dict(JOB, name="optional")),
                    jobs(dict(JOB, run_attempt=1)), jobs(dict(JOB, status="queued")),
                    jobs(dict(JOB, conclusion="skipped")), jobs(dict(JOB, conclusion="neutral"))):
            with self.subTest(jobs=bad), self.assertRaisesRegex(RuntimeError, "Required"):
                observe([PR, runs(RUN), bad, PR])

    def test_incomplete_or_invalid_job_evidence_cannot_report_success(self):
        for fields in ({"id": None}, {"id": True}, {"id": 0}, {"completed_at": None},
                       {"completed_at": ""}, {"completed_at": "2026-02-31T12:00:00Z"},
                       {"completed_at": "2026-12-16T12Z"},
                       {"completed_at": "2026-12-16T12:00:00+00:90"},
                       {"completed_at": "2026-12-16T12:00:00"}):
            with self.subTest(fields=fields), self.assertRaisesRegex(RuntimeError, "Required"):
                observe([PR, runs(RUN), jobs(dict(JOB, **fields)), PR])

    def test_ambiguous_identity_cannot_supply_links(self):
        for run in (dict(RUN, id=None), dict(RUN, run_attempt=True)):
            with self.subTest(run=run), self.assertRaisesRegex(RuntimeError, "workflow"):
                observe([PR, runs(run)])
        with self.assertRaisesRegex(RuntimeError, "Invalid main tip"):
            observe([{"object": {"sha": TIP[:8]}}], None, [MERGE, TIP])

    def test_conflicting_ids_and_boolean_counts_cannot_identify_a_result(self):
        optional = dict(JOB, name="optional")
        valid = jobs(JOB, dict(optional, id=532))
        self.assertIn("/job/531", observe([PR, runs(RUN), valid, PR]))
        for bad in (jobs(JOB, optional), dict(jobs(JOB), total_count=True)):
            with self.subTest(bad=bad), self.assertRaisesRegex(RuntimeError, "Required"):
                observe([PR, runs(RUN), bad, PR])
        with self.assertRaisesRegex(RuntimeError, "workflow"):
            observe([PR, runs(RUN, dict(RUN, path="optional.yml")), valid, PR])
        with self.assertRaisesRegex(RuntimeError, "main"):
            observe([dict(runs(PUSH), total_count=True), {"object": {"sha": TIP}},
                     jobs(dict(JOB, head_sha=TIP))], None, [TIP])

    def test_stale_or_closed_pr_even_after_green_result(self):
        for pr in (dict(PR, head={"sha": TIP}), dict(PR, base={"ref": "release"}),
                   dict(PR, state="closed"), dict(PR, merged=True, merge_commit_sha=MERGE),
                   dict(PR, mergeable=False)):
            with self.subTest(pr=pr), self.assertRaises(RuntimeError):
                observe([PR, runs(RUN), jobs(JOB), pr])

    def test_changed_head_and_disconnected_listener(self):
        with self.assertRaisesRegex(RuntimeError, "changed"):
            observe([PR, runs(PENDING), dict(PR, head={"sha": TIP})], signals=["pr"])
        result = observe([PR, runs(PENDING), PR, runs(RUN), jobs(JOB), PR],
                         signals=["disconnected"])
        self.assertIn(HEAD, result)

    def test_fallback_finds_a_superseded_head_when_old_run_loses_its_pr(self):
        api = ci.GitHub(None)
        api.get = Mock(side_effect=[PR, runs(PENDING), runs(dict(PENDING, pull_requests=[])),
                                    dict(PR, head={"sha": TIP})])
        with patch.object(ci, "time", Clock()), self.assertRaisesRegex(RuntimeError, "changed"):
            ci.wait(api, 5, [HEAD], 120)

    def test_pr_can_change_without_an_actions_update_or_event(self):
        for stream in [False, True]:
            clock = Clock()
            api = ci.GitHub("gh" if stream else None)

            def quiet(number, end):
                yield "attach"
                while clock.now < end:
                    clock.sleep(300)
                    yield "silence"

            def github(path, conditional=False):
                if path == "pulls/5":
                    return PR if not clock.now else dict(PR, mergeable=False)
                return runs(PENDING) if not clock.now else None  # HTTP 304

            api.get = github
            api.listen = quiet
            with self.subTest(stream=stream), patch.object(ci, "time", clock):
                with self.assertRaisesRegex(RuntimeError, "conflicting"):
                    ci.wait(api, 5, [HEAD], 1800)
                self.assertLessEqual(clock.now, 300)

    def test_interruption_and_resume_read_current_state(self):
        api = ci.GitHub(None)
        api.get = Mock(side_effect=[PR, runs(PENDING)])
        with patch.object(ci.time, "sleep", side_effect=KeyboardInterrupt):
            with self.assertRaises(KeyboardInterrupt):
                ci.wait(api, 5, [HEAD], 60)
        self.assertIn(HEAD, observe([PR, runs(RUN), jobs(JOB), PR]))
        with self.assertRaisesRegex(RuntimeError, MERGE):
            observe([dict(PR, state="closed", merged=True, merge_commit_sha=MERGE)])

    def test_cancelled_push_is_replaced_by_proven_covering_push(self):
        # The ref moved before the replacement appeared in Actions. Two merges
        # share one successful push. Each needs its own containment evidence.
        ref = {"object": {"sha": TIP}}
        evidence = [{"object": {"sha": MERGE}},
                    runs(dict(PUSH, id=70, head_sha=MERGE, conclusion="cancelled")), ref,
                    runs(), runs(dict(PUSH, status="queued", conclusion=None)), runs(PUSH), ref,
                    {"status": "ahead", "merge_base_commit": {"sha": HEAD}},
                    {"status": "ahead", "merge_base_commit": {"sha": MERGE}}]
        with patch.object(ci.sys, "stderr", io.StringIO()) as trace:
            result = observe([*evidence, jobs(dict(JOB, head_sha=TIP))], None, [HEAD, MERGE],
                             ["timer"] * 3)
        self.assertIn(f"Required passed on {TIP}", result)
        self.assertIn(f"Covers main {HEAD} {MERGE}", result)
        self.assertNotIn("/runs/70/", result)
        self.assertIn(f"{MERGE} cancelled", trace.getvalue())
        self.assertIn("/runs/70/attempts/2", trace.getvalue())
        self.assertIn(TIP, trace.getvalue())
        self.assertEqual(len(trace.getvalue().splitlines()), 1)
        with self.assertRaisesRegex(RuntimeError, "contains"):
            observe([ref, runs(PUSH), ref, {"status": "diverged"}], None, [MERGE, TIP])
        with self.assertRaisesRegex(RuntimeError, "contains"):
            observe([runs(dict(PUSH, head_sha=MERGE)), ref, {"status": "diverged"}],
                    None, [MERGE])

    def test_success_between_samples_survives_a_new_pending_push(self):
        # On Dec 16 only 18 seconds separated CI success on #1326 from
        # the next push. Both the tested commit and the new tip matter.
        api = ci.GitHub(None)
        clock = Clock()
        covered = dict(PUSH, head_sha=MERGE)
        pending = dict(PUSH, status="in_progress", conclusion=None)

        def github(path, conditional=False):
            if path == "git/ref/heads/main":
                return {"object": {"sha": TIP if clock.now else MERGE}}
            if path.startswith("actions/workflows/"):
                if not clock.now:
                    return runs(dict(pending, head_sha=MERGE))
                return runs(covered if f"head_sha={MERGE}" in path else pending)
            if path.startswith(f"compare/{MERGE}...{TIP}"):
                return {"status": "ahead", "merge_base_commit": {"sha": MERGE}}
            if "/jobs" in path:
                return jobs(dict(JOB, head_sha=MERGE))
            self.fail(path)

        api.get = github
        with patch.object(ci, "time", clock):
            self.assertIn(MERGE, ci.wait(api, None, [MERGE], 1800))

    def test_no_green_from_other_pushes_manual_runs_or_failed_work(self):
        ref = {"object": {"sha": TIP}}
        for run in (dict(PUSH, event="workflow_dispatch"), dict(PUSH, head_sha=MERGE),
                    dict(PUSH, head_branch="other"),
                    dict(PUSH, path="other.yml"), dict(PUSH, conclusion="cancelled"),
                    dict(PUSH, conclusion="failure"), dict(PUSH, conclusion="skipped")):
            with self.subTest(run=run), self.assertRaises(RuntimeError):
                observe([runs(run), ref, jobs(dict(JOB, head_sha=TIP))], None, [TIP])

    def test_missing_push_can_be_overtaken_but_never_passes_by_itself(self):
        ref = {"object": {"sha": TIP}}
        with self.assertRaisesRegex(RuntimeError, "Missing push"):
            observe([runs(), runs(), ref], None, [TIP], ["timer"])
        with patch.object(ci.sys, "stderr", io.StringIO()) as trace:
            result = observe([runs(), runs(), ref, runs(PUSH), ref,
                              {"status": "ahead", "merge_base_commit": {"sha": MERGE}},
                              jobs(dict(JOB, head_sha=TIP))], None, [MERGE], ["timer"] * 2)
        self.assertIn(f"Required passed on {TIP}", result)
        self.assertIn(f"Covers main {MERGE}", result)
        self.assertIn(f"{MERGE} no push run listed", trace.getvalue())
        self.assertNotIn("cancelled", trace.getvalue())

    def test_replacement_read_failure_keeps_trace_without_claiming_coverage(self):
        ref = {"object": {"sha": TIP}}
        cancelled = dict(PUSH, head_sha=MERGE, conclusion="cancelled")
        with patch.object(ci.sys, "stderr", io.StringIO()) as trace:
            with self.assertRaisesRegex(RuntimeError, "unavailable"):
                observe([runs(cancelled), ref, RuntimeError("unavailable")],
                        None, [MERGE], ["timer"])
        self.assertIn(f"{MERGE} cancelled", trace.getvalue())
        self.assertIn(TIP, trace.getvalue())
        self.assertNotIn("Covers", trace.getvalue())

    def test_deadline_with_no_run_stops_without_an_extra_request(self):
        api = ci.GitHub(None)
        api.get = Mock(return_value=runs())

        clock = Clock()
        with patch.object(ci, "time", clock), self.assertRaisesRegex(RuntimeError, "Timed out"):
            ci.wait(api, None, [MERGE], 3)
        self.assertEqual(clock.now, 3)
        api.get.assert_called_once()


class Transport(unittest.TestCase):
    def test_interrupted_command_identifies_the_unfinished_candidate(self):
        with patch.object(ci.sys, "argv", ["wait_for_ci.py", "--pr", "5", HEAD]), \
                patch.object(ci, "wait", side_effect=KeyboardInterrupt), \
                patch.object(ci.sys, "stderr", io.StringIO()) as error:
            self.assertNotEqual(ci.main(), 0)
        self.assertIn("Interrupted", error.getvalue())
        self.assertIn("/pull/5", error.getvalue())
        self.assertIn(HEAD, error.getvalue())

    def test_disabled_preview_falls_back_and_uses_conditional_reads(self):
        api = ci.GitHub("gh")
        results = [
            (0, 'HTTP/2 200 OK\nETag: "one"\n\n{}'),
            (1, "HTTP/2 403 Forbidden\n\n"),
            (1, "HTTP/2 304 Not Modified\n\n"),
            (1, "HTTP/2 429 Too Many Requests\n\n"),
        ]
        api.command = Mock(side_effect=[subprocess.CompletedProcess([], *r) for r in results])
        with patch.object(ci.subprocess, "run", return_value=Mock(returncode=0)), \
                patch.object(ci.time, "sleep") as pause:
            wake = api.wakeups(5, ci.time.monotonic() + 60)
            next(wake)
            api.get("actions/runs", conditional=True)
            next(wake)
            pause.assert_called_once()
            self.assertIsNone(api.get("actions/runs", conditional=True))
            self.assertIn('If-None-Match: "one"', api.command.call_args.args)
            with self.assertRaisesRegex(RuntimeError, "429"):
                api.get("actions/runs", conditional=True)

    def test_attach_gap_reconnect_and_close_only_owned_subscription(self):
        for status in [200, 201]:
            api = ci.GitHub("gh")
            api.command = Mock(return_value=subprocess.CompletedProcess(
                [], 0, f"HTTP/2 {status} OK\n\nsub_example\n"))
            process = MagicMock()
            process.stdout = io.StringIO(
                "Listening for events.\ncom.github.pull_request.check_suite.status.changed.v1\n"
                "Listening for events.\n")
            with patch.object(ci.subprocess, "run", return_value=Mock(returncode=0)), \
                    patch.object(ci.subprocess, "Popen") as launch:
                launch.return_value.__enter__.return_value = process
                self.assertEqual(list(api.listen(5, ci.time.monotonic() + 30)),
                                 ["attach", "check", "attach"])
            process.terminate.assert_called_once()
            deletes = [a for a in api.command.call_args_list if "DELETE" in a.args]
            self.assertEqual(len(deletes), int(status == 201))


if __name__ == "__main__":
    unittest.main()
