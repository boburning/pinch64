# SPDX-License-Identifier: GPL-3.0-or-later
"""Check preview eligibility with recorded shapes and no GitHub access."""

import unittest
from unittest.mock import Mock, call

import preview_ci


SHA = "a" * 40
RUN = dict(id=61, run_attempt=2, path=".github/workflows/ci.yml", event="push",
           head_branch="main", head_sha=SHA, status="completed", conclusion="success")
JOB = dict(id=92, run_id=61, run_attempt=2, name="Required", head_sha=SHA,
           status="completed", conclusion="success", completed_at="2026-12-16T12:00:00Z")


def status(*runs, jobs=()):
    api = Mock()
    api.get.side_effect = [
        {"total_count": len(runs), "workflow_runs": list(runs)},
        {"total_count": len(jobs), "jobs": list(jobs)},
    ]
    return preview_ci.required_state(api, SHA)


class PreviewCI(unittest.TestCase):
    def test_success_requires_the_job_for_this_attempt(self):
        api = Mock()
        api.get.side_effect = [
            {"total_count": 1, "workflow_runs": [RUN]},
            {"total_count": 2, "jobs": [dict(JOB, id=91, name="Tests"), JOB]},
        ]
        self.assertEqual(preview_ci.required_state(api, SHA), "success")
        self.assertEqual(api.get.call_args_list, [
            call(f"actions/workflows/ci.yml/runs?event=push&branch=main&head_sha={SHA}"),
            call("actions/runs/61/jobs?filter=latest"),
        ])

    def test_never_uses_another_success_on_the_same_branch_or_commit(self):
        for field, other in (("event", "workflow_dispatch"), ("event", "schedule"),
                             ("event", "pull_request"), ("head_branch", "another"),
                             ("head_sha", "b" * 40), ("path", ".github/workflows/other.yml")):
            with self.subTest(field=field, other=other), self.assertRaises(RuntimeError):
                status(dict(RUN, **{field: other}), jobs=[JOB])

    def test_missing_and_unfinished_pushes_can_only_extend_the_wait(self):
        self.assertEqual(status(), "missing")
        for state in ("queued", "in_progress"):
            self.assertEqual(status(dict(RUN, status=state, conclusion=None)), "running")

    def test_superseded_push_cannot_follow_a_newer_commit(self):
        for conclusion in ("cancelled", "failure", "skipped"):
            self.assertEqual(status(dict(RUN, conclusion=conclusion), jobs=[JOB]), "failed")

    def test_rejects_stale_missing_and_ambiguous_results(self):
        with self.assertRaises(RuntimeError):
            status(RUN, dict(RUN, id=62), jobs=[JOB])
        for jobs in ([], [JOB, dict(JOB, id=93)], [dict(JOB, run_attempt=1)],
                     [dict(JOB, run_id=62)], [dict(JOB, head_sha="b" * 40)],
                     [dict(JOB, conclusion="skipped")], [dict(JOB, status="in_progress")]):
            with self.subTest(jobs=jobs), self.assertRaises(RuntimeError):
                status(RUN, jobs=jobs)

    def test_lookup_errors_do_not_select_an_older_candidate(self):
        api = Mock()
        api.get.side_effect = OSError("unavailable")
        with self.assertRaises(OSError):
            preview_ci.required_state(api, SHA)
