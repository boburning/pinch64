# SPDX-License-Identifier: GPL-3.0-or-later
"""Small independent timelines. No GitHub access, logs or local CI runs."""

import unittest
from unittest.mock import Mock, patch

import ci_metrics as metrics


HEAD, SQUASH, TIP, OTHER = ("1" * 40, "2" * 40, "3" * 40, "4" * 40)
RUN = dict(id=42, run_attempt=1, event="push", path=".github/workflows/ci.yml",
           head_branch="main", head_repository={"node_id": "R_1"}, head_sha=TIP, created_at="2026-12-24T00:10:00Z",
           status="completed", conclusion="success", pull_requests=[])
PULL = dict(RUN, event="pull_request", head_branch="work")
MERGE = dict(number=7, createdAt="2026-12-24T00:00:00Z", mergedAt="2026-12-24T00:09:00Z",
             headRefName="work", headRefOid=HEAD, headRepository={"id": "R_1"}, mergeCommit={"oid": SQUASH})
CLOSED = dict(number=7, created_at="2026-12-24T00:00:00Z", merged_at="2026-12-24T00:09:00Z",
              updated_at="2026-12-24T00:09:05Z", merge_commit_sha=SQUASH,
              head=dict(ref="work", sha=HEAD, repo={"node_id": "R_1"}))
CLOSED_PAGE = "pulls?state=closed&base=main&sort=updated&direction=desc&per_page=100&page="
WINDOW = "2026-12-24T00:00:00Z..2026-12-24T00:59:59Z"
CONTRACT = ({"Select": {"Select native checks"}, "Native": {"Compare"}, "Required": {"Require"}},
            {"Native"})


def job(number, name, end, step):
    return dict(id=number, name=name, run_id=42, run_attempt=1, head_sha=TIP,
                status="completed", conclusion="success", created_at="2026-12-24T00:10:06Z",
                started_at="2026-12-24T00:10:08Z", completed_at=end,
                steps=[dict(name=step, conclusion="success", completed_at=end)])


SELECT = job(1, "Select", "2026-12-24T00:10:10Z", "Select native checks")
NATIVE = job(2, "Native", "2026-12-24T00:10:40Z", "Compare")
REQUIRED = dict(job(3, "Required", "2026-12-24T00:11:00Z", "Require"),
                created_at="2026-12-24T00:10:40Z", started_at="2026-12-24T00:10:44Z")
JOBS = [SELECT, NATIVE, REQUIRED]


class Metrics(unittest.TestCase):
    def test_linear_interpolation_and_censored_samples(self):
        self.assertEqual(metrics.distribution([None]), {"n": 0})
        self.assertEqual(metrics.distribution([None, 7]), {"n": 1, "p50": 7, "max": 7})
        self.assertEqual(metrics.distribution(range(20)),
                         {"n": 20, "p50": 9.5, "p90": 17.1, "p95": 18.05, "max": 19})
        self.assertNotIn("p95", metrics.distribution(range(19)))

    def test_trusted_workflow_is_readable(self):
        expected, native = metrics.ci_jobs()
        self.assertIn("Required", expected.keys() - native)
        self.assertIn("Select native checks", expected.keys() - native)
        self.assertTrue(native)

    def test_main_uses_commands_in_force_at_the_time(self):
        workflow = (metrics.ROOT / metrics.ci.CI).read_text(encoding="utf-8")
        old = workflow.replace("End a room on a full disk", "Earlier persistence check")
        with patch.object(metrics.subprocess, "check_output", return_value=old) as read:
            commands, _ = metrics.ci_jobs(TIP)
        self.assertEqual(read.call_args.args[0][-1], TIP + ":" + metrics.ci.CI)
        self.assertIn("Earlier persistence check", commands["Tests"])
        self.assertIn("End a room on a full disk", metrics.ci_jobs()[0]["Tests"])

    def test_separate_queue_work_and_required_completion(self):
        row = metrics.observe(RUN, JOBS, CONTRACT)
        report = metrics.summary([row], [MERGE], [TIP, SQUASH])
        data = report["workflows"]["push .github/workflows/ci.yml"]
        self.assertEqual(data["queue_seconds"], {"n": 3, "p50": 2, "max": 4})
        self.assertEqual(data["runner_seconds"], 50)
        self.assertEqual(data["success_seconds"]["full"]["p50"], 60)
        self.assertEqual(data["success_runner_seconds"]["full"]["p50"], 50)
        self.assertEqual(report["merges"][0]["delay"], 120)

    def test_only_reduced_successes_need_scope_inspection(self):
        full = metrics.observe(PULL, JOBS, CONTRACT)
        self.assertEqual(full["scope"], "full")
        self.assertEqual(metrics.summary([full], [], [TIP])["inspect"], [])
        skipped = dict(NATIVE, conclusion="skipped", steps=[])
        for run in (RUN, PULL):
            row = metrics.observe(run, [SELECT, skipped, REQUIRED], CONTRACT)
            self.assertEqual(row["scope"], "reduced")
            self.assertEqual(row["completed_at"], REQUIRED["completed_at"])
            self.assertEqual(row["work"], 18)
            record, = metrics.summary([row], [], [TIP])["inspect"]
            self.assertEqual(record["jobs"]["Native"], "skipped")

    def test_partial_skips_or_missing_selection_cannot_count_as_success(self):
        commands, native = CONTRACT
        contract = (dict(commands, Render={"Draw"}), native | {"Render"})
        render = job(4, "Render", NATIVE["completed_at"], "Draw")
        skipped = dict(NATIVE, conclusion="skipped", steps=[])
        for jobs in ([SELECT, skipped, render, REQUIRED],
                     [dict(SELECT, conclusion="skipped", steps=[]), NATIVE, render, REQUIRED],
                     [dict(SELECT, steps=[]), skipped, dict(render, conclusion="skipped", steps=[]), REQUIRED]):
            row = metrics.observe(PULL, jobs, contract)
            self.assertIn("limit", row)
            self.assertIsNone(row["completed_at"])
            self.assertFalse(next(metrics.workflows([row]))[1]["success_seconds"])

    def test_partial_or_malformed_observations_never_cover_a_merge(self):
        for jobs in ([], JOBS[:2], JOBS + [dict(NATIVE, id=4)], [SELECT, REQUIRED],
                     [SELECT, dict(NATIVE, steps=[]), REQUIRED],
                     [SELECT, dict(NATIVE, completed_at="2026-12-24T01:00:00Z"), REQUIRED],
                     [SELECT, NATIVE, dict(REQUIRED, steps=[
                         dict(name="Set up job", conclusion="success"),
                         dict(name="Require", conclusion="skipped")])],
                     [SELECT, dict(NATIVE, conclusion="failure"), REQUIRED],
                     [SELECT, NATIVE, dict(REQUIRED, status="queued")],
                     [SELECT, NATIVE, dict(REQUIRED, conclusion="skipped")],
                     [SELECT, NATIVE, dict(REQUIRED, completed_at=None)]):
            with self.subTest(jobs=jobs):
                row = metrics.observe(RUN, jobs, CONTRACT)
                self.assertIn("limit", row)
                self.assertEqual(next(metrics.deliveries([row], [MERGE], [TIP, SQUASH]))["coverage"],
                                 "pending")
        for wrong in (dict(run_id=43), dict(run_attempt=2), dict(head_sha=OTHER)):
            with self.assertRaises(ValueError):
                metrics.observe(RUN, [SELECT, NATIVE, dict(REQUIRED, **wrong)], CONTRACT)

    def test_failed_step_precedes_required_but_cancelled_work_is_distinct(self):
        # Elapsed times from 51653991056 and 51658357453, shifted to this fixture.
        for stamp, end, expected, gap in (
            ("2026-12-24T00:10:35Z", "2026-12-24T00:24:29Z", 35, 834),
            ("2026-12-24T00:11:14Z", "2026-12-24T00:25:24Z", 74, 850),
        ):
            failed = dict(NATIVE, conclusion="failure", completed_at=stamp, steps=[
                dict(name="Lint", conclusion="failure", completed_at=stamp)])
            last = dict(REQUIRED, conclusion="failure", completed_at=end)
            row = metrics.observe(dict(RUN, conclusion="failure"), [SELECT, failed, last], CONTRACT)
            self.assertEqual(row["first_failure"],
                             dict(job=2, step="Lint", seconds=expected, to_last_job=gap))
            self.assertIsNone(row["completed_at"])
        stopped = metrics.observe(dict(RUN, conclusion="cancelled"), JOBS, CONTRACT)
        self.assertNotIn("first_failure", stopped)
        self.assertIsNone(stopped["completed_at"])
        self.assertEqual(next(metrics.workflows([stopped]))[1]["cancelled_run_seconds"], 50)

    def test_cancellation_keeps_an_earlier_failed_step_in_its_own_series(self):
        # Run 51719249872 failed lint at +117 s. Required failed later.
        lint = "2026-12-24T00:11:57Z"
        end = "2026-12-24T00:24:23Z"
        failed = dict(NATIVE, conclusion="failure", completed_at=lint, steps=[
            dict(name="Lint the workspace", conclusion="failure", completed_at=lint)])
        last = dict(REQUIRED, conclusion="failure", completed_at=end, steps=[
            dict(name="Require", conclusion="failure", completed_at=end)])
        row = metrics.observe(dict(RUN, conclusion="cancelled"), [SELECT, last, failed], CONTRACT)
        report = metrics.summary([row], [MERGE], [TIP, SQUASH])
        data = report["workflows"]["push .github/workflows/ci.yml"]
        self.assertEqual(data["outcomes"], {"cancelled": 1})
        self.assertEqual(data["cancelled_run_seconds"], data["runner_seconds"])
        self.assertEqual(data["first_failed_step_seconds"], {"n": 0})
        self.assertEqual(data["cancelled_first_failed_step_seconds"], {"n": 1, "p50": 117, "max": 117})
        self.assertEqual(report["inspect"][0]["first_failure"],
                         dict(job=2, step="Lint the workspace", seconds=117, to_last_job=746))
        self.assertEqual(report["main_coverage"], {"pending": 1})
        untimed = dict(REQUIRED, conclusion="cancelled", completed_at=None, steps=[])
        partial = metrics.observe(dict(RUN, conclusion="cancelled"), [SELECT, failed, untimed], CONTRACT)
        self.assertEqual(partial["first_failure"]["seconds"], 117)
        self.assertIsNone(partial["first_failure"]["to_last_job"])

    def test_cancelled_step_and_rerun_do_not_supply_failure_times(self):
        run = dict(RUN, conclusion="cancelled")
        step = dict(NATIVE["steps"][0], conclusion="cancelled")
        cancelled = dict(NATIVE, conclusion="cancelled", steps=[step])
        failed = dict(NATIVE, conclusion="failure", steps=[dict(step, conclusion="failure")])
        for source, jobs in ((run, [SELECT, cancelled, REQUIRED]),
                             (dict(run, run_attempt=2), [SELECT, failed, dict(REQUIRED, run_attempt=2)])):
            row = metrics.observe(source, jobs, CONTRACT)
            self.assertNotIn("first_failure", row)
            self.assertIsNone(row["completed_at"])

    def test_cancellation_alone_makes_the_aggregate_gate_fail(self):
        run = dict(RUN, conclusion="cancelled")
        stopped = dict(NATIVE, conclusion="cancelled", steps=[])
        gate = dict(REQUIRED, conclusion="failure", steps=[
            dict(REQUIRED["steps"][0], conclusion="failure")])
        jobs = [SELECT, stopped, gate]
        row = metrics.observe(run, jobs, CONTRACT)
        self.assertNotIn("first_failure", row)
        self.assertEqual(next(metrics.workflows([row]))[1]["cancelled_first_failed_step_seconds"], {"n": 0})
        # The same job name need not be an aggregate in another workflow.
        platform = metrics.observe(dict(run, path=".github/workflows/player.yml"), jobs, CONTRACT)
        self.assertEqual(platform["first_failure"]["job"], gate["id"])
        red = metrics.observe(dict(run, conclusion="failure"), jobs, CONTRACT)
        self.assertEqual(red["first_failure"]["job"], gate["id"])

    def test_rerun_execution_counts_without_a_misleading_first_attempt_time(self):
        row = metrics.observe(dict(RUN, run_attempt=2),
                              JOBS + [dict(REQUIRED, id=4, run_attempt=2)], CONTRACT)
        self.assertEqual(row["work"], 66)
        self.assertIsNone(row["completed_at"])
        self.assertEqual(row["limit"], "rerun")

    def test_windows_development_session_has_its_own_timing(self):
        run = dict(PULL, path=".github/workflows/windows-session.yml")
        launch = dict(name="Open and close the Windows development player and reject a bad shortcut",
                      conclusion="success")
        paired = dict(name="Exercise the Windows development player alongside qualification",
                      conclusion="success")
        interface = dict(name="Test the generated Slint UI and real control callbacks", conclusion="success")
        rows = [metrics.observe(run, [dict(NATIVE, steps=NATIVE["steps"] + extra)], CONTRACT)
                for extra in ([], [interface], [paired], [launch], [launch, launch],
                              [dict(launch, conclusion="skipped")])]
        data = next(metrics.workflows(rows))[1]
        self.assertEqual({k: v["n"] for k, v in data["success_seconds"].items()},
                         {"session without the interface": 1, "session": 1,
                          "session with development comparison": 1, "development session": 1})
        self.assertEqual(data["limits"]["incomplete or ambiguous Windows launch"], 2)

    def test_windows_candidate_is_not_a_development_or_no_work_sample(self):
        run = dict(RUN, path=".github/workflows/windows-player.yml", event="pull_request")
        candidate = job(1, "Stage", REQUIRED["completed_at"],
                        "Test the controls and rebuild the profile-guided Windows player from offline source")
        check = job(4, "Stage", REQUIRED["completed_at"],
                    "Test the controls and rebuild the Windows player from offline source")
        dev = job(2, "Stage", NATIVE["completed_at"], "Build and test the Windows development player")
        no_work = job(3, "Stage", SELECT["completed_at"], "No Windows player changes")
        rows = [metrics.observe(run, jobs, CONTRACT)
                for jobs in ([candidate], [check], [dev], [no_work], [dev, candidate], [NATIVE])]
        data = next(metrics.workflows(rows))[1]
        self.assertEqual({k: v["p50"] for k, v in data["success_seconds"].items()},
                         {"candidate": 60, "package check": 60, "development": 40, "no player work": 10})
        self.assertEqual(data["limits"]["unclear Windows player mode"], 2)

    def test_ancestry_and_first_completion_are_independent_of_queue_order(self):
        green = metrics.observe(RUN, JOBS, CONTRACT)
        older = dict(green, head_sha=OTHER, completed_at="2026-12-24T00:10:00Z")
        exact = dict(green, head_sha=SQUASH, completed_at="2026-12-24T00:12:00Z")
        for rows in ([older, exact, green], [green, older, exact]):
            d = next(metrics.deliveries(rows, [MERGE], [TIP, SQUASH, OTHER]))
            self.assertEqual((d["coverage"], d["tested"], d["delay"]), ("descendant", TIP, 120))
        d = next(metrics.deliveries([exact], [MERGE], [TIP, SQUASH]))
        self.assertEqual((d["coverage"], d["delay"]), ("exact", 180))
        for rows in ([older], [green, green], [dict(green, event="pull_request")],
                     [dict(green, head_branch="other")], [dict(green, completed_at=None)]):
            d = next(metrics.deliveries(rows, [MERGE], [TIP, SQUASH]))
            self.assertEqual(d["coverage"], "pending")
            self.assertNotIn("delay", d)

    def test_pr_wait_and_residual_require_a_unique_success_before_merge(self):
        row = dict(metrics.observe(RUN, JOBS, CONTRACT), event="pull_request", head_sha=HEAD,
                   head_branch="work", created_at="2026-12-24T00:01:00Z",
                   completed_at="2026-12-24T00:03:00Z")
        platform = dict(row, path="player.yml", completed_at="2026-12-24T00:08:00Z")
        d = next(metrics.deliveries([platform, row], [MERGE], [TIP]))
        self.assertEqual((d["lead"], d["observed"], d["residual"]), (540, 420, 60))
        self.assertFalse(d["linked"])
        for rows in ([row, row], [platform], [row, dict(platform, completed_at=None)],
                     [dict(row, head_repo="R_fork")], [dict(row, head_repo=None)],
                     [row, dict(platform, completed_at="2026-12-24T00:10:00Z")],
                     [dict(row, same_head_prs=[(8, "main")])], [dict(row, head_sha=OTHER)]):
            self.assertNotIn("residual", next(metrics.deliveries(rows, [MERGE], [TIP])))

    def test_changed_or_truncated_pagination_aborts(self):
        page = dict(total_count=2, workflow_runs=[dict(id=1)])
        api = Mock()
        for second in (page, dict(page, total_count=3), dict(page, workflow_runs=[])):
            api.get.side_effect = [page, second]
            with self.assertRaises((RuntimeError, ValueError)):
                metrics.read_runs(api, "pull_request", "range")
        api.get.side_effect = [dict(page, total_count=1000)]
        with self.assertRaises(ValueError):
            metrics.read_runs(api, "pull_request", "range")

    def test_merges_come_from_the_closed_list_within_the_window(self):
        def closed(number, merged, updated="2026-12-24T02:00:00Z"):
            return dict(CLOSED, number=number, merged_at=merged, updated_at=updated)
        first = [closed(1, None), closed(2, "2026-12-23T23:59:59Z"), closed(3, "2026-12-24T01:00:00Z"),
                 closed(4, "2026-12-24T00:00:00Z"), closed(5, "2026-12-24T00:59:59Z"),
                 dict(CLOSED, number=6, head=dict(CLOSED["head"], repo=None)),
                 *(closed(n, None) for n in range(100, 194))]
        api = Mock()
        # A full page ending inside the window needs the next one. A full page
        # ending before it does not.
        last = [CLOSED, *(closed(n, None, "2026-12-23T00:00:00Z") for n in range(200, 299))]
        api.get.side_effect = [first, last]
        merges = metrics.read_merges(api, WINDOW)
        self.assertEqual([m["number"] for m in merges], [4, 5, 6, 7])
        self.assertIsNone(merges[2]["headRepository"])
        self.assertEqual(merges[3], MERGE)
        self.assertEqual([c.args[0] for c in api.get.call_args_list], [CLOSED_PAGE + "1", CLOSED_PAGE + "2"])
        # A PR updated between reads pushes one already seen onto the next page.
        api.get.side_effect = [first, [first[-1], CLOSED]]
        with self.assertRaisesRegex(ValueError, "changed"):
            metrics.read_merges(api, WINDOW)

    def test_read_only_main_window_uses_the_resolved_tip(self):
        api = Mock()
        api.get.side_effect = [
            {"object": {"sha": TIP}},
            [CLOSED],
            dict(total_count=1, workflow_runs=[dict(RUN, repository={"full_name": "boburning/pinch64"})]),
            dict(total_count=len(JOBS), jobs=JOBS),
        ]
        with patch.object(metrics, "ci_jobs", return_value=CONTRACT) as contract, patch.object(
            metrics.subprocess, "check_output", return_value=TIP + "\n" + SQUASH + "\n",
        ) as command:
            result = metrics.collect(api, WINDOW, main_only=True)
        self.assertEqual(result["main_tip"], TIP)
        contract.assert_called_with(TIP)
        command.assert_called_once()
        self.assertEqual(command.call_args.args[0][-2:], ["--first-parent", TIP])
        self.assertEqual([(m["pr"], m["squash"], m["lead"]) for m in result["merges"]], [(7, SQUASH, 540)])
        self.assertEqual([call.args[0] for call in api.get.call_args_list], [
            "git/ref/heads/main", CLOSED_PAGE + "1",
            f"actions/runs?event=push&branch=main&created={WINDOW}&per_page=100&page=1",
            "actions/runs/42/jobs?filter=all&per_page=100",
        ])


if __name__ == "__main__":
    unittest.main()
