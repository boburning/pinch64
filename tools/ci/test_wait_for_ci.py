# SPDX-License-Identifier: GPL-3.0-or-later
"""Exercise the delivery contract without contacting GitHub or sleeping."""

import io
import json
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import MagicMock, Mock, patch

import wait_for_ci as ci


HEAD, MERGE, TIP = "1" * 40, "2" * 40, "3" * 40
PR = {"number": 5, "changed_files": 1, "state": "open", "merged": False, "mergeable": True,
      "title": "Keep newer saves when restoring a slot", "body": "Refs #36", "draft": False,
      "head": {"sha": HEAD}, "base": {"ref": "main", "repo": {"full_name": ci.REPO}}}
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


def delivery_api(responses):
    api = ci.GitHub(None)
    reads = Mock(side_effect=responses)

    def get(path, conditional=False):
        if path == "pulls/5/files?per_page=100&page=1":
            return [{"filename": "README.md", "status": "modified"}]
        if "/attempts/" in path:
            return jobs()
        if "/jobs?filter=latest&" in path:
            return jobs(dict(JOB, run_id=72, name="Linux x64 Slint player",
                             steps=[dict(name="Test controls", conclusion="success")]))
        return reads(path)
    api.get = get
    return api


def observe(responses, number=5, commits=(HEAD,), signals=()):
    api = delivery_api(responses)
    api.wakeups = lambda *_: (s for s in ("initial", *signals))
    return ci.wait(api, number, commits, 120)


class Clock:
    now = 0

    def monotonic(self):
        return self.now

    def sleep(self, seconds):
        self.now += seconds


class SquashMessages(unittest.TestCase):
    def test_descriptive_titles_need_no_type_scope_or_grammar_classifier(self):
        titles = [
            "Keep newer saves when restoring a slot",
            "RDP: Check device requirements before creating the renderer",
            "Measure native runtime dispatch overhead",
            "Clarify the native runtime adoption criteria",
            "Update Rust crate libc to v0.2.192",
            "Update dependency androidx.activity:activity-ktx to v1.13.1",
            "Update GitHub Actions minor and patch updates",
            "Lock file maintenance",
            "Fix unsafe archive extraction",
            'Revert "Keep newer saves when restoring a slot"',
            "Fix CPU, RSP and headless tracing across snapshot restoration",
            "Handle Pokémon filenames containing spaces and punctuation",
            "Preserve the user's existing controller assignments when restoring a session after disconnecting and reconnecting a device",
        ]
        for title in titles:
            with self.subTest(title=title):
                self.assertEqual(ci.squash_message(dict(PR, title=title)), {
                    "sha": HEAD, "merge_method": "squash", "commit_title": f"{title} (#5)",
                    "commit_message": "Refs #36",
                })

    def test_rejects_unusable_subjects_without_normalizing_them(self):
        for title in (None, 42, "", " ", " Fix saves", "Fix saves ", "Fix\nsaves",
                      "Fix\rsaves", "Fix\tsaves", "Fix\x00saves", "Fix\x1bsaves",
                      "Fix\x7fsaves", "Fix\u0085saves", "Fix\u2028saves", "Fix\u2029saves"):
            with self.subTest(title=title), self.assertRaisesRegex(RuntimeError, "PR title"):
                ci.squash_message(dict(PR, title=title))

    def test_retains_body_metadata_for_one_or_many_branch_commits(self):
        body = ('Keep the newer save.\n\nRefs #36\n\n'
                'Release-note: Restore a slot without losing newer progress.\n'
                'Breaking change: Explain the affected format and recovery.\n\n'
                'Co-authored-by: Example <example@example.org>\n')
        for count in (1, 4):
            with self.subTest(commits=count):
                request = ci.squash_message(dict(PR, body=body, commits=count))
                self.assertEqual(request["commit_message"], body)
                self.assertEqual(json.loads(json.dumps(request)), request)
        self.assertEqual(ci.squash_message(dict(PR, body=None))["commit_message"], "")

    def test_draft_or_invalid_metadata_cannot_make_a_request(self):
        for fields in ({"draft": True}, {"body": 4}, {"number": True}, {"number": 0},
                       {"head": {"sha": "short"}}):
            with self.subTest(fields=fields), self.assertRaises(RuntimeError):
                ci.squash_message(dict(PR, **fields))


class Delivery(unittest.TestCase):
    def setUp(self):
        # These transport cases exercise CI in isolation. Real trigger discovery
        # has its own cases, including multiple simultaneously selected workflows.
        selected = patch.object(ci.pr_workflows, "selected", return_value={ci.CI: 20})
        commands = patch.object(ci.pr_workflows, "commands", return_value={"Test controls"})
        commands.start()
        self.addCleanup(commands.stop)
        selected.start()
        self.addCleanup(selected.stop)
        log = patch.object(ci.sys, "stderr", io.StringIO())
        log.start()
        self.addCleanup(log.stop)

    def test_ready_before_start_or_while_attaching(self):
        for before in ([], [runs(PENDING), PR]):
            result = observe([PR, *before, runs(RUN), jobs(JOB), PR], signals=["attach"])
            self.assertIn(HEAD, result)
            self.assertIn("/runs/71/attempts/2", result)
            self.assertIn("https://github.com/boburning/pinch64/actions/runs/71/job/531", result)
            self.assertNotIn("Covers", result)

    def test_optional_message_uses_final_metadata_without_an_extra_read(self):
        edited = dict(PR, title="Keep newer saves after a metadata edit",
                      body="Refs #36\n\nRelease-note: Keep newer progress.\n")
        with tempfile.TemporaryDirectory() as directory:
            message = Path(directory) / "merge.json"
            # An extra final metadata read would exhaust this sequence and fail.
            api = delivery_api([PR, runs(RUN), jobs(JOB), edited])
            api.wakeups = lambda *_: (reason for reason in ["initial"])
            result = ci.wait(api, 5, [HEAD], 120, message)
            self.assertIn("Required passed", result)
            self.assertIn("no merge performed", result)
            self.assertEqual(json.loads(message.read_text()), ci.squash_message(edited))

    def test_optional_message_is_not_written_on_failure_or_stale_head(self):
        for final in (dict(PR, head={"sha": TIP}), dict(PR, title="Bad\ntitle"),
                      dict(PR, draft=True)):
            with self.subTest(final=final), tempfile.TemporaryDirectory() as directory:
                message = Path(directory) / "merge.json"
                api = delivery_api([PR, runs(RUN), jobs(JOB), final])
                api.wakeups = lambda *_: (reason for reason in ["initial"])
                with self.assertRaises(RuntimeError):
                    ci.wait(api, 5, [HEAD], 120, message)
                self.assertFalse(message.exists())
        with tempfile.TemporaryDirectory() as directory:
            message = Path(directory) / "merge.json"
            api = delivery_api([PR, runs(dict(RUN, conclusion="failure"))])
            api.wakeups = lambda *_: (reason for reason in ["initial"])
            with self.assertRaises(RuntimeError):
                ci.wait(api, 5, [HEAD], 120, message)
            self.assertFalse(message.exists())

    def test_existing_message_is_never_overwritten(self):
        with tempfile.TemporaryDirectory() as directory:
            message = Path(directory) / "merge.json"
            message.write_text("earlier request\n")
            api = delivery_api([PR, runs(RUN), jobs(JOB), PR])
            api.wakeups = lambda *_: (reason for reason in ["initial"])
            with self.assertRaises(FileExistsError):
                ci.wait(api, 5, [HEAD], 120, message)
            self.assertEqual(message.read_text(), "earlier request\n")

    def test_main_cannot_capture_a_pr_message(self):
        with self.assertRaisesRegex(ValueError, "requires a PR"):
            ci.wait(Mock(), None, [HEAD], 120, "unused.json")

    def test_other_suite_and_duplicate_wakes_do_not_decide_ci(self):
        player = dict(RUN, path=".github/workflows/player.yml", id=72)
        result = observe([PR, runs(player), runs(player, PENDING), None, runs(player, RUN), jobs(JOB), PR],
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
        for pr in (dict(PR, head={"sha": TIP}), dict(PR, base=dict(PR["base"], ref="release")),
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
        api = delivery_api([PR, runs(PENDING), runs(dict(PENDING, pull_requests=[])),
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
                if path.startswith("pulls/5/files?"):
                    return [{"filename": "README.md", "status": "modified"}]
                if "/attempts/" in path:
                    return jobs()
                return runs(PENDING) if not clock.now else None  # HTTP 304

            api.get = github
            api.listen = quiet
            with self.subTest(stream=stream), patch.object(ci, "time", clock):
                with self.assertRaisesRegex(RuntimeError, "conflicting"):
                    ci.wait(api, 5, [HEAD], 1800)
                self.assertLessEqual(clock.now, 300)

    def test_interruption_and_resume_read_current_state(self):
        api = delivery_api([PR, runs(PENDING)])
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
        stopped = runs(dict(PUSH, id=70, head_sha=MERGE, conclusion="cancelled"))
        evidence = [{"object": {"sha": MERGE}}, stopped, ref, runs(),
                    runs(), runs(), stopped,
                    runs(dict(PUSH, status="queued", conclusion=None)), runs(), None,
                    runs(PUSH), ref,
                    {"status": "ahead", "merge_base_commit": {"sha": HEAD}},
                    {"status": "ahead", "merge_base_commit": {"sha": MERGE}}, runs(), stopped]
        with patch.object(ci.sys, "stderr", io.StringIO()) as trace:
            result = observe([*evidence, jobs(dict(JOB, head_sha=TIP))], None, [HEAD, MERGE],
                             ["timer"] * 3)
        self.assertIn(f"Required passed on {TIP}", result)
        self.assertIn(f"Covers main {HEAD} {MERGE}", result)
        self.assertNotIn("/runs/70/", result)
        self.assertIn(f"{MERGE} cancelled", trace.getvalue())
        self.assertIn("/runs/70/attempts/2", trace.getvalue())
        self.assertIn(TIP, trace.getvalue())
        self.assertEqual(trace.getvalue().count(" following "), 1)
        self.assertIn("Pending: .github/workflows/ci.yml", trace.getvalue())
        with self.assertRaisesRegex(RuntimeError, "contains"):
            observe([ref, runs(PUSH), ref, {"status": "diverged"}], None, [MERGE, TIP])
        with self.assertRaisesRegex(RuntimeError, "contains"):
            observe([runs(dict(PUSH, head_sha=MERGE)), ref, {"status": "diverged"}],
                    None, [MERGE])

    def test_group_observes_an_earlier_failure_even_when_the_tip_passes(self):
        # Two supplied main pushes. The older one can still be active on attach.
        older = dict(PUSH, id=70, head_sha=MERGE, status="in_progress", conclusion=None)
        failed = dict(JOB, run_id=70, name="Tests", head_sha=MERGE, status="in_progress",
                      conclusion=None, steps=[dict(name="Test saves", number=2, conclusion="failure")])
        for tip in (PUSH, dict(PUSH, status="queued", conclusion=None)):
            with self.subTest(status=tip["status"]):
                api = ci.GitHub(None)
                api.wakeups = lambda *_: (s for s in ["initial"])

                def read(path, conditional=False):
                    if path == "git/ref/heads/main":
                        return {"object": {"sha": TIP}}
                    if path.endswith("head_sha=" + MERGE):
                        return runs(older)
                    if path.endswith("head_sha=" + TIP):
                        return runs(tip)
                    if path.startswith(f"compare/{MERGE}...{TIP}"):
                        return {"status": "ahead", "merge_base_commit": {"sha": MERGE}}
                    if path == "actions/runs/70/attempts/2/jobs?per_page=100":
                        return jobs(failed)
                    if path == "actions/runs/70":
                        return older
                    if path == "actions/runs/71/jobs?filter=latest":
                        return jobs(dict(JOB, head_sha=TIP))
                    self.fail(path)

                api.get = read
                with self.assertRaisesRegex(RuntimeError, "Test saves") as result:
                    ci.wait(api, None, [MERGE, TIP], 120)
                self.assertIn(MERGE, str(result.exception))
                self.assertIn("/runs/70/attempts/2", str(result.exception))

    def test_group_reconciles_earlier_pushes_and_rechecks_the_tip(self):
        ref = {"object": {"sha": TIP}}
        proof = {"status": "ahead", "merge_base_commit": {"sha": MERGE}}
        earlier = dict(PUSH, id=70, head_sha=MERGE)
        active = runs(dict(earlier, status="queued", conclusion=None))
        cancelled = runs(dict(earlier, conclusion="cancelled"))
        tip = [runs(PUSH), ref, proof]
        final = jobs(dict(JOB, head_sha=TIP))
        # Earlier cancellation supplies no success. The current tip must still pass.
        result = observe([ref, *tip, active, *tip, cancelled, final], None, [MERGE, TIP], ["timer"])
        self.assertIn("Required passed on " + TIP, result)
        self.assertIn(f"Covers main {MERGE} {TIP}", result)
        with self.assertRaisesRegex(RuntimeError, "Missing"):
            observe([ref, *tip, active, *tip, runs(), final], None, [MERGE, TIP], ["timer"])
        with self.assertRaisesRegex(RuntimeError, "failure"):
            observe([ref, *tip, runs(dict(earlier, conclusion="failure")), final], None, [MERGE, TIP])
        with self.assertRaisesRegex(RuntimeError, "Unexpected main"):
            observe([ref, *tip, runs(PUSH), final], None, [MERGE, TIP])

        # No run was ever listed. Only the descendant can supply the proof.
        result = observe([ref, *tip, runs(), final], None, [MERGE, TIP])
        self.assertIn("Required passed on " + TIP, result)
        # A green earlier run can be retried before the current tip passes.
        queued = runs(dict(PUSH, status="queued", conclusion=None))
        retry = runs(dict(earlier, run_attempt=3, conclusion="failure"))
        with self.assertRaisesRegex(RuntimeError, MERGE + ".*failure.*attempts/3"):
            observe([ref, queued, runs(earlier), *tip, retry, final], None, [MERGE, TIP], ["timer"])
        for bad in (dict(earlier, id=73), dict(earlier, run_attempt=1)):
            with self.subTest(bad=bad), self.assertRaisesRegex(RuntimeError, "stale workflow"):
                observe([ref, queued, runs(earlier), *tip, runs(bad)], None, [MERGE, TIP], ["timer"])
        with self.assertRaisesRegex(RuntimeError, "Timed out.*runs/70/attempts/2"):
            observe([ref, *tip, active], None, [MERGE, TIP])

    def test_group_keeps_named_identities_across_tip_switches(self):
        old = {"object": {"sha": MERGE}}
        new = {"object": {"sha": TIP}}
        named = dict(PUSH, id=70, head_sha=MERGE)
        active = runs(dict(named, status="in_progress", conclusion=None))
        stopped = runs(dict(named, conclusion="cancelled"))
        cover = [runs(PUSH), new, {"status": "ahead", "merge_base_commit": {"sha": HEAD}},
                 {"status": "ahead", "merge_base_commit": {"sha": MERGE}}, runs()]
        final = jobs(dict(JOB, head_sha=TIP))
        with self.assertRaisesRegex(RuntimeError, "Missing"):
            observe([old, active, runs(), runs(), new, runs(), *cover, runs(), final],
                    None, [HEAD, MERGE], ["timer", "timer"])
        with self.assertRaisesRegex(RuntimeError, "stale"):
            observe([old, stopped, new, runs(), *cover, runs(dict(named, run_attempt=1)), final],
                    None, [HEAD, MERGE], ["timer"])
        with self.assertRaisesRegex(RuntimeError, "identity"):
            observe([new, *cover, runs(dict(named, id=PUSH["id"])), final], None, [HEAD, MERGE])

    def test_group_timeout_names_only_the_remaining_work(self):
        ref = {"object": {"sha": TIP}}
        tip = runs(dict(PUSH, status="queued", conclusion=None))
        older = runs(dict(PUSH, id=70, head_sha=MERGE, status="queued", conclusion=None))
        proof = {"status": "ahead", "merge_base_commit": {"sha": MERGE}}
        with self.assertRaisesRegex(RuntimeError, "Timed out.*runs/70") as error:
            observe([ref, tip, older, runs(PUSH), ref, proof, older], None, [MERGE, TIP], ["timer"])
        self.assertNotIn("runs/71", str(error.exception))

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
            if "/attempts/" in path:
                return jobs()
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


class EarlyEvidence(unittest.TestCase):
    def setUp(self):
        self.api = ci.GitHub(None)
        self.clock = Clock()
        clock = patch.object(ci, "time", self.clock)
        clock.start()
        self.addCleanup(clock.stop)
        self.stderr = io.StringIO()
        err = patch.object(ci.sys, "stderr", self.stderr)
        err.start()
        self.addCleanup(err.stop)
        self.files = [dict(filename="README.md", status="modified")]
        # Test transport against a stable synthetic workflow set. The discovery
        # tests separately exercise the production definitions.
        def triggers(paths):
            selected = {ci.CI: 20}
            if "crates/pinch64-slint/Cargo.toml" in paths:
                selected[".github/workflows/player.yml"] = 90
                selected[".github/workflows/windows-player.yml"] = 90
            return selected

        for name, kwargs in (("selected", {"side_effect": triggers}),
                             ("commands", {"return_value": {"Test controls"}})):
            mock = patch.object(ci.pr_workflows, name, **kwargs)
            mock.start()
            self.addCleanup(mock.stop)

    def test_failed_step_wakes_owner_even_with_unchanged_workflow_and_running_job(self):
        # Failure offsets from 51653991056 and 51658357453. Neither Required
        # nor the whole job has to be complete, including on HTTP 304.
        for second, name in ((35, "Check offline development hooks"),
                             (74, "Lint the GitHub Actions workflows")):
            self.clock.now = 0

            def get(path, conditional=False):
                if path == "pulls/5":
                    return PR
                if path.startswith("pulls/5/files?"):
                    return self.files
                if path.startswith("actions/runs?"):
                    return None if self.clock.now else runs(PENDING)
                if path == "actions/runs/71":
                    return PENDING
                self.assertEqual(path, "actions/runs/71/attempts/2/jobs?per_page=100")
                self.assertTrue(conditional)
                step = dict(number=13, name=name, conclusion="failure")
                if self.clock.now < second:
                    return None if self.clock.now else jobs()
                return jobs(dict(JOB, name="Repository checks", status="in_progress",
                                 conclusion=None, steps=[step]))

            self.api.get = get
            with self.assertRaisesRegex(RuntimeError, "Observed failure") as caught:
                ci.wait(self.api, 5, [HEAD], 1800)
            message = str(caught.exception)
            for expected in (HEAD, "71/attempts/2", "71/job/531", "Repository checks", "step 13", name):
                self.assertIn(expected, message)
            self.assertNotIn("Required passed", message)
            self.assertLessEqual(self.clock.now - second, 60)

    def test_recheck_attempt_and_pr_before_attributing_failure(self):
        failure = jobs(dict(JOB, name="Tests", conclusion="failure"))
        for field, value in (("id", 0), ("head_sha", TIP), ("run_id", 72), ("run_attempt", 1)):
            self.api.get = Mock(side_effect=[PR, self.files, runs(PENDING),
                                             jobs(dict(JOB, **{field: value}))])
            with self.assertRaisesRegex(RuntimeError, "unrelated job|Invalid or duplicate ID"):
                ci.wait(self.api, 5, [HEAD], 1800)
        self.api.get = Mock(side_effect=[PR, self.files, runs(PENDING), failure, PENDING,
                                         dict(PR, head={"sha": TIP})])
        with self.assertRaisesRegex(RuntimeError, "PR head"):
            ci.wait(self.api, 5, [HEAD], 1800)
        self.api.get = Mock(side_effect=[PR, self.files, runs(PENDING), failure,
                                         dict(PENDING, run_attempt=3), runs(dict(RUN, run_attempt=3)),
                                         jobs(dict(JOB, run_attempt=3)), PR])
        self.assertIn("71/attempts/3", ci.wait(self.api, 5, [HEAD], 1800))

    def test_completed_failure_superseded_during_inspection_invalidates_whole_snapshot(self):
        for number, run in ((5, RUN), (None, PUSH)):
            sha = run["head_sha"]
            prefix = [PR, self.files] if number else []
            case = dict(JOB, head_sha=sha)
            replaced = dict(run, run_attempt=3)
            self.api.get = Mock(side_effect=[
                *prefix, runs(dict(run, conclusion="failure")),
                jobs(dict(case, name="Tests", conclusion="failure")),
                dict(replaced, status="in_progress", conclusion=None), runs(replaced),
                *([] if number else [{"object": {"sha": sha}}]),
                jobs(dict(case, run_attempt=3)), *([PR] if number else []),
            ])
            self.assertIn("71/attempts/3", ci.wait(self.api, number, [sha], 1800))

    def test_retry_observed_during_failure_inspection_cannot_go_backwards(self):
        ref = {"object": {"sha": TIP}}
        cover = [runs(PUSH), ref, {"status": "ahead", "merge_base_commit": {"sha": MERGE}}]
        earlier = dict(PUSH, id=70, head_sha=MERGE, status="in_progress", conclusion=None)
        failed = jobs(dict(JOB, run_id=70, name="Tests", head_sha=MERGE, conclusion="failure"))
        latest = dict(earlier, run_attempt=3, status="completed", conclusion="failure")
        stale = dict(earlier, status="completed", conclusion="cancelled")
        self.api.get = Mock(side_effect=[
            ref, *cover, runs(earlier), failed, latest, *cover, runs(stale), jobs(dict(JOB, head_sha=TIP)),
        ])
        with self.assertRaisesRegex(RuntimeError, "stale|attempts/3"):
            ci.wait(self.api, None, [MERGE, TIP], 120)
        # The same race can occur on the PR's only workflow.
        self.api.get = Mock(side_effect=[
            PR, self.files, runs(PENDING), jobs(dict(JOB, name="Tests", conclusion="failure")),
            dict(PENDING, run_attempt=3), runs(RUN), jobs(JOB), PR,
        ])
        with self.assertRaisesRegex(RuntimeError, "stale"):
            ci.wait(self.api, 5, [HEAD], 120)

    def test_deadline_includes_pagination_and_final_reads(self):
        # One second for each real transport call. No new reads or positive
        # result at the deadline, even if all returned results are successful.
        responses = [PR, self.files, runs(RUN), jobs(JOB), PR]
        for budget in (2, 3, 5, 6):
            self.clock.now = 0
            self.api.gh = "gh"
            remaining = iter(responses)

            def fetch(*args, timeout):
                self.assertEqual(timeout, budget - self.clock.now)
                self.clock.sleep(1)
                return subprocess.CompletedProcess(args, 0, "HTTP/2 200 OK\n\n" + json.dumps(next(remaining)))

            self.api.command = fetch
            if budget <= len(responses):
                with self.assertRaisesRegex((TimeoutError, RuntimeError), "deadline|Timed out"):
                    ci.wait(self.api, 5, [HEAD], budget)
                self.assertEqual(budget, self.clock.now)
            else:
                self.assertIn("Required passed", ci.wait(self.api, 5, [HEAD], budget))

    def test_pending_changes_only_when_the_evidence_changes(self):
        # The same two pending workflows can arrive in either order.
        watch = ci.Progress(self.api, 5, ())
        player = dict(PENDING, path=".github/workflows/player.yml", id=72)
        with patch("sys.stderr", new_callable=io.StringIO) as output:
            watch.runs = [player, PENDING]
            watch.pending(())
            watch.runs.reverse()
            watch.pending(())
            watch.runs = [PENDING, dict(player, run_attempt=3)]
            watch.pending(())
        lines = output.getvalue().splitlines()
        self.assertEqual(len(lines), 2)
        first, second = lines
        self.assertIn("runs/72/attempts/2", first)
        self.assertIn("runs/72/attempts/3", second)

    def test_expected_or_observed_platform_cannot_be_absent_skipped_or_empty(self):
        # #1826 had a failing Windows control even though Required passed.
        player = dict(RUN, path=".github/workflows/windows-player.yml", id=72)
        linux = dict(RUN, path=".github/workflows/player.yml", id=73)
        files = [dict(filename="crates/pinch64-slint/Cargo.toml", status="modified")]
        self.api.get = Mock(side_effect=[PR, files, runs(RUN, linux), runs(RUN, linux),
                                         runs(RUN, linux), PR])
        with self.assertRaisesRegex(RuntimeError, "Missing CI.*windows-player.yml"):
            ci.wait(self.api, 5, [HEAD], 1800)
        self.assertIn("windows-player.yml (not listed)", self.stderr.getvalue())
        self.api.get = Mock(side_effect=[PR, self.files, runs(RUN, dict(player, status="queued",
                                         conclusion=None)), runs(RUN), runs(RUN), PR])
        with self.assertRaisesRegex(RuntimeError, "Missing CI.*windows-player.yml"):
            ci.wait(self.api, 5, [HEAD], 1800)
        valid = dict(JOB, run_id=72, name="Windows", steps=[dict(name="Test controls", conclusion="success")])
        for bad in (jobs(), jobs(dict(valid, conclusion="skipped")), jobs(dict(valid, steps=[])),
                    jobs(dict(valid, run_attempt=1)), jobs(dict(valid, status="in_progress")),
                    jobs(dict(valid, steps=[dict(name="Set up job", conclusion="success"),
                                            dict(name="Test controls", conclusion="skipped")])),
                    jobs(dict(valid, steps=valid["steps"] * 2))):
            self.api.get = Mock(side_effect=[PR, files, runs(RUN, player, linux), jobs(JOB), bad])
            with self.assertRaises(RuntimeError):
                ci.wait(self.api, 5, [HEAD], 1800)
        self.api.get = Mock(side_effect=[PR, files, runs(RUN, player, linux), jobs(JOB),
                                         jobs(valid), jobs(dict(valid, run_id=73)), PR])
        result = ci.wait(self.api, 5, [HEAD], 1800)
        self.assertIn("windows-player.yml passed", result)
        self.assertIn("73/attempts/2", result)

    def test_selected_windows_failure_before_ci_and_default_budget(self):
        player = dict(PENDING, path=".github/workflows/windows-player.yml", id=72)
        case = dict(JOB, run_id=72, name="Windows player", conclusion="failure",
                    steps=[dict(name="Test the controls", number=6, conclusion="failure")])
        files = [dict(filename="crates/pinch64-slint/Cargo.toml", status="modified")]
        self.api.get = Mock(side_effect=[PR, files, runs(PENDING, player), jobs(), jobs(case), player, PR])
        with self.assertRaisesRegex(RuntimeError, "Test the controls.*72/job/531"):
            ci.wait(self.api, 5, [HEAD], None)
        for budget, expected in ((None, 6000), (25, 25)):
            self.api.get = Mock(side_effect=[PR, files, runs(RUN, player), jobs()])
            self.api.wakeups = Mock(return_value=(s for s in ["initial"]))
            with self.assertRaisesRegex(RuntimeError, f"after {expected}s.*windows-player.yml"):
                ci.wait(self.api, 5, [HEAD], budget)
            self.api.wakeups.assert_called_with(5, self.clock.now + expected)

    def test_cancelled_main_does_not_turn_aggregate_failure_into_an_incident(self):
        active = dict(PUSH, id=70, head_sha=MERGE, status="in_progress", conclusion=None)
        aggregate = dict(JOB, run_id=70, head_sha=MERGE, conclusion="failure")
        ref = {"object": {"sha": TIP}}
        self.api.get = Mock(side_effect=[
            runs(active), jobs(aggregate),
            runs(dict(active, status="completed", conclusion="cancelled")), ref,
            runs(PUSH), ref, {"status": "ahead", "merge_base_commit": {"sha": MERGE}},
            jobs(dict(JOB, head_sha=TIP)),
        ])
        result = ci.wait(self.api, None, [MERGE], 1800)
        self.assertIn(f"Covers main {MERGE}", result)
        self.assertIn("cancelled", self.stderr.getvalue())


class Transport(unittest.TestCase):
    def test_interrupted_command_identifies_the_unfinished_candidate(self):
        with patch.object(ci.sys, "argv", ["wait_for_ci.py", "--pr", "5", HEAD]), \
                patch.object(ci, "wait", side_effect=KeyboardInterrupt), \
                patch.object(ci.sys, "stderr", io.StringIO()) as error:
            self.assertNotEqual(ci.main(), 0)
        self.assertIn("Interrupted", error.getvalue())
        self.assertIn("/pull/5", error.getvalue())
        self.assertIn(HEAD, error.getvalue())

    def test_export_recovery_preserves_options_and_arbitrary_path_as_data(self):
        for failure in (KeyboardInterrupt(), RuntimeError("CI failed"), OSError("write failed")):
            with self.subTest(failure=failure), tempfile.TemporaryDirectory() as directory:
                path = Path(directory) / 'a spaced \'quoted\' "message" Pokémon.json'
                argv = ["wait_for_ci.py", "--pr", "5", HEAD, "--public", "--timeout", "42",
                        "--merge-message", str(path)]

                def fail(*_):
                    if isinstance(failure, OSError):
                        path.write_text("partial output")
                    raise failure

                with patch.object(ci.sys, "argv", argv), patch.object(ci, "wait", side_effect=fail), \
                        patch.object(ci.sys, "stderr", io.StringIO()) as error:
                    self.assertEqual(ci.main(), 1)
                prefix = "Resume after reconciling: argument vector (JSON): "
                line = next(s for s in error.getvalue().splitlines() if s.startswith(prefix))
                self.assertEqual(json.loads(line[len(prefix):]),
                                 ["python3", "-I", "tools/ci/wait_for_ci.py", *argv[1:]])
                self.assertIn("No message export is confirmed", error.getvalue())
                self.assertIn("choose a new path", error.getvalue())
                self.assertEqual(path.exists(), isinstance(failure, OSError))

    def test_cli_refuses_existing_export_or_main_before_network_access(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "merge.json"
            path.write_text("earlier request")
            for scope in (["--pr", "5"], ["--main"]):
                argv = ["wait_for_ci.py", *scope, HEAD, "--merge-message", str(path)]
                with self.subTest(scope=scope), patch.object(ci.sys, "argv", argv), \
                        patch.object(ci, "wait") as waiter, patch.object(ci.sys, "stderr", io.StringIO()), \
                        self.assertRaises(SystemExit) as error:
                    ci.main()
                self.assertEqual(error.exception.code, 2)
                waiter.assert_not_called()
            self.assertEqual(path.read_text(), "earlier request")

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

    def test_workflow_and_job_etags_are_independent(self):
        api = ci.GitHub("gh")
        api.command = Mock(side_effect=[
            subprocess.CompletedProcess([], 0, f'HTTP/2 200 OK\nETag: "{tag}"\n\n{{}}')
            for tag in ("run", "job", "new-attempt", "latest", "new-job")
        ])
        for path in ("runs", "jobs/1", "jobs/2", "runs", "jobs/1"):
            api.get(path, conditional=True)
        calls = api.command.call_args_list
        self.assertEqual(calls[2].args, (f"repos/{ci.REPO}/jobs/2",))
        self.assertIn('If-None-Match: "run"', calls[3].args)
        self.assertIn('If-None-Match: "job"', calls[4].args)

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
