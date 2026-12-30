# SPDX-License-Identifier: GPL-3.0-or-later
"""Keep missing or ambiguous CI selection on the full verification path."""

import contextlib
import io
import json
import os
import re
import shutil
import subprocess
import tempfile
import textwrap
import unittest
from pathlib import Path
from unittest.mock import Mock, patch

import select_checks


WORKFLOW = (Path(__file__).resolve().parents[2] / ".github/workflows/ci.yml").read_text()


def workflow_script(name):
    """Exercise the actual Bash bodies in CI without a YAML dependency."""
    step = WORKFLOW.split(f"      - name: {name}\n", 1)[1]
    body = step.split("        run: |\n", 1)[1]
    return textwrap.dedent(re.match(r"(?:          .*\n|\n)+", body)[0])


class Selection(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        self.change = 0
        self.git("init", "-q")
        self.git("config", "user.email", "test@example.invalid")
        self.git("config", "user.name", "CI selection test")
        self.git("config", "commit.gpgsign", "false")
        for name in ("docs/TESTING.md", "README.md", "crates/core.rs"):
            self.write(name, "initial\n")
        self.commit()

    def git(self, *args):
        return subprocess.run(
            ["git", *args], cwd=self.root, check=True, capture_output=True,
        )

    def write(self, name, content):
        path = self.root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(content, encoding="utf-8")

    def commit(self):
        parent = subprocess.run(
            ["git", "rev-parse", "--verify", "HEAD"], cwd=self.root,
            capture_output=True,
        )
        if parent.returncode == 0:
            base = self.git("symbolic-ref", "--short", "HEAD").stdout.decode().strip()
            self.change += 1
            branch = f"change-{self.change}"
            self.git("checkout", "-qb", branch)
        self.git("add", ".")
        self.git("commit", "-qm", "fixture")
        if parent.returncode == 0:
            self.git("checkout", "-q", base)
            self.git("merge", "--no-ff", "-qm", "tested merge", branch)

    def native(self, event="pull_request"):
        with contextlib.chdir(self.root):
            return select_checks.needs_native(event)

    def test_site_and_tool_changes_require_native_checks(self):
        for category, files in (
            ("site", ("site/style.css", "tools/site/test_build.py", "tools/site/build.py")),
            ("tool", ("tools/bench/code_origin.py", "tools/bench/test_code_origin.py",
                      "tools/bench/README.md")),
        ):
            with self.subTest(category=category):
                for path in files:
                    self.write(path, "initial")
                self.commit()
                self.assertTrue(self.native())  # additions
                for path in files:
                    self.write(path, "edited")
                self.commit()
                self.assertTrue(self.native())
                self.write(files[1], "test only")
                self.commit()
                self.assertTrue(self.native())

    def test_shared_tools_and_mixed_or_structural_changes_stay_full(self):
        site = b":100644 100644 abc1234 def5678 M\0site/index.html\0"
        self.assertFalse(select_checks.documentation_only(site))
        for path in (
            "tools/bench/map_share.py", "tools/bench/route_audio.py", "tools/bench/roms.py",
            "tools/site/catalog.py", "site/catalog/manifest.json", "tools/ci/select_checks.py",
            "crates/pinch64-core/src/vi.rs", "crates/pinch64-rdp/build.rs", "Cargo.lock",
            "rust-toolchain.toml", "docs/TESTING.md", "tools/bench/code_origin.py",
            "crates/pinch64-core/tests/fixtures/cartridge-layout.txt",
            ".github/workflows/ci.yml", "Cargo.toml", ".gitmodules",
        ):
            record = b":100644 100644 abc1234 def5678 M\0" + path.encode() + b"\0"
            with self.subTest(path=path):
                self.assertFalse(select_checks.documentation_only(site + record))
        for header in (b":100644 000000 abc1234 0000000 D", b":100644 120000 abc1234 def5678 T",
                       b":100644 100644 abc1234 def5678 R100", b":160000 160000 abc1234 def5678 M"):
            with self.subTest(header=header):
                self.assertFalse(select_checks.documentation_only(header + b"\0README.md\0"))

    @unittest.skipUnless(os.name == "posix" and shutil.which("bash"), "requires bash")
    def test_pr_cannot_supply_its_own_selector_or_mismatched_parents(self):
        def scope(**overrides):
            sha, base, head = self.git("rev-list", "-1", "--parents", "HEAD").stdout.decode().split()
            with tempfile.TemporaryDirectory() as temp:
                output = Path(temp) / "out"
                env = dict(os.environ, GITHUB_EVENT_NAME="pull_request", GITHUB_SHA=sha,
                           GITHUB_BASE_REF="main", PR_BASE=base, PR_HEAD=head,
                           RUNNER_TEMP=temp, GITHUB_OUTPUT=str(output))
                env.update(overrides)
                subprocess.run(
                    ["bash", "-eo", "pipefail", "-c", workflow_script("Select native checks")],
                    env=env, cwd=self.root, capture_output=True, check=True,
                )
                return output.read_text().splitlines()

        selector = "tools/ci/select_checks.py"
        self.write(selector, Path(select_checks.__file__).read_text())
        self.write("site/index.html", "template")
        self.commit()
        self.assertEqual(scope(), ["native=true", "advisories=true"])  # no base selector
        self.write("README.md", "prose")
        self.commit()
        self.assertEqual(scope(), ["native=false", "advisories=false"])
        self.assertEqual(scope(GITHUB_BASE_REF="other"), ["native=true", "advisories=true"])
        for key in ("GITHUB_SHA", "PR_BASE", "PR_HEAD"):
            with self.subTest(key=key):
                self.assertEqual(scope(**{key: "a" * 40}), ["native=true", "advisories=true"])
        self.write("site/index.html", "edited template")
        self.commit()
        self.assertEqual(scope(), ["native=true", "advisories=false"])
        self.write(selector, 'raise AssertionError("candidate ran its own selector")')
        self.commit()
        self.assertEqual(scope(), ["native=true", "advisories=false"])

    @unittest.skipUnless(os.name == "posix" and shutil.which("bash") and shutil.which("jq"),
                         "requires bash and jq")
    def test_required_refuses_missing_or_failed_native_work(self):
        jobs = set(re.findall(r"^  ([\w-]+):$", WORKFLOW.split("\njobs:\n")[1], re.MULTILINE))
        jobs.remove("required")
        results = {job: {"result": "success"} for job in jobs}

        def passes(needs, native="true"):
            env = dict(os.environ, NEEDS=json.dumps(needs), NATIVE=native)
            return subprocess.run(
                ["bash", "-eo", "pipefail", "-c", workflow_script("Require every check")],
                env=env, capture_output=True,
            ).returncode == 0

        self.assertTrue(passes(results))
        self.assertFalse(passes({}))
        for state in ("failure", "cancelled", "skipped", ""):
            with self.subTest(state=state):
                self.assertFalse(passes(dict(results, tests={"result": state})))
        # Only an explicit selection excuses the native jobs, and only skips.
        native = set(re.findall(r"^  ([\w-]+):\n(?:    .*\n)*?    if: needs\.scope\.outputs\.native != 'false'$",
                                WORKFLOW, re.MULTILINE))
        self.assertIn("windows", native)
        reduced = dict(results, **{job: {"result": "skipped"} for job in native})
        self.assertTrue(passes(reduced, "false"))
        self.assertFalse(passes(reduced, ""))
        for job in sorted(jobs):
            with self.subTest(job=job):
                self.assertFalse(passes(dict(reduced, **{job: {"result": "failure"}}), "false"))
                self.assertFalse(passes(dict(results, **{job: {"result": "skipped"}})))
                if job not in native:
                    self.assertFalse(passes(dict(reduced, **{job: {"result": "skipped"}}), "false"))
        del results["tests"]
        self.assertFalse(passes(results))

    def test_regular_prose_additions_and_edits_skip_native_checks(self):
        self.write("docs/TESTING.md", "revised\n")
        self.write("docs/audits/name with spaces\nand newline.md", "new\n")
        self.write("CONTRIBUTING.md", "new\n")
        self.commit()
        self.assertFalse(self.native())

    def test_only_a_standalone_inventory_edit_skips_native_checks(self):
        inventory = "docs/compatibility.json"
        self.write(inventory, "initial\n")
        self.commit()
        self.assertTrue(self.native())
        self.write(inventory, "updated\n")
        self.commit()
        self.assertFalse(self.native())
        for event in ("push", "schedule", "workflow_dispatch"):
            self.assertTrue(self.native(event))
        for other in ("README.md", "docs/extra.md", "crates/core.rs"):
            with self.subTest(other=other):
                self.write(inventory, other + "\n")
                self.write(other, "mixed\n")
                self.commit()
                self.assertTrue(self.native())

    def test_inventory_replacements_require_native_checks(self):
        for diff in (
            b":100644 100755 abc1234 def5678 M\0docs/compatibility.json\0",
            b":120000 120000 abc1234 def5678 M\0docs/compatibility.json\0",
            b":100644 000000 abc1234 0000000 D\0docs/compatibility.json\0",
            b":100644 100644 abc1234 def5678 R100\0other.json\0docs/compatibility.json\0",
            b":100644 100644 abc1234 def5678 M\0docs/compatibility.json\0"
            b":100644 100644 abc1234 def5678 M\0docs/z.md\0",
        ):
            with self.subTest(diff=diff):
                self.assertFalse(select_checks.documentation_only(diff))

    def test_source_and_unknown_inputs_require_native_checks(self):
        for name in (
            "crates/core.rs", "Cargo.toml", "Cargo.lock", ".gitmodules",
            ".github/workflows/ci.yml", "tools/ci/select_checks.py",
            ".agents/skills/example/SKILL.md", "AGENTS.md", "CLAUDE.md",
            "docs/compatibility.json", "docs/generated.bin", "new.md",
            "tools/package/PLAYER.md", "docs/other/compatibility.json",
        ):
            with self.subTest(path=name):
                self.write(name, "changed\n")
                self.write("docs/TESTING.md", name + "\n")
                self.commit()
                self.assertTrue(self.native())

    def advisories(self, event="pull_request"):
        with contextlib.chdir(self.root):
            return select_checks.needs_advisories(event)

    def test_a_pr_that_changes_a_dependency_input_runs_the_lookup(self):
        for name in ("Cargo.lock", "Cargo.toml", "deny.toml", "crates/new/Cargo.toml",
                     "research/pinch64-hybrid/Cargo.lock", ".cargo/config.toml",
                     ".github/actions/cargo-deny/action.yml", "tools/ci/advisories.py",
                     "tools/ci/local_patches.py"):
            for state in ("added\n", "edited\n", None):
                with self.subTest(path=name, state=state):
                    if state:
                        self.write(name, state)
                    else:
                        (self.root / name).unlink()
                    self.write("docs/TESTING.md", f"{name} {state}\n")
                    self.commit()
                    self.assertTrue(self.advisories())
                    # The merge itself must not fail on the date of a notice.
                    self.assertFalse(self.advisories("push"))
        self.write("Cargo.lock", "locked\n")
        self.commit()
        self.git("mv", "Cargo.lock", "old.txt")
        self.commit()
        self.assertTrue(self.advisories())

    def test_unrelated_prs_and_main_pushes_do_not_run_the_lookup(self):
        for name in ("crates/core.rs", "README.md", ".github/workflows/ci.yml",
                     "docs/Cargo.lock.md", "crates/deny.toml.rs", "tools/deny.toml"):
            with self.subTest(path=name):
                self.write(name, "changed\n")
                self.commit()
                self.assertFalse(self.advisories())
        for name in ("crates/core.rs", "Cargo.lock"):
            self.write(name, "pushed\n")
            self.git("add", ".")
            self.git("commit", "-qm", "squash")
            self.assertFalse(self.advisories("push"))

    def test_an_undecided_pr_and_manual_runs_run_the_lookup(self):
        for event in ("schedule", "workflow_dispatch", "", "unknown"):
            self.assertTrue(self.advisories(event))
        self.write("README.md", "head only\n")
        self.git("commit", "-qam", "not a merge")
        self.assertTrue(self.advisories())
        self.assertFalse(self.advisories("push"))
        for diff in (b"", b"README.md\0", b":100644 100644 bad-id def5678 M\0README.md\0"):
            self.assertTrue(select_checks.dependency_inputs(diff))
        with patch.object(select_checks.subprocess, "run", side_effect=OSError), \
                contextlib.redirect_stdout(io.StringIO()):
            self.assertTrue(self.advisories())

    def test_ci_runs_the_lookup_unless_the_selection_excludes_it(self):
        checks = WORKFLOW.split("\n  checks:\n")[1].split("\n  lint:\n")[0]
        self.assertIn("\n    needs: scope\n", checks)
        policy, lookup = checks.split("      - name: Look up RustSec advisories for changed dependency inputs\n")
        self.assertIn("        if: needs.scope.outputs.advisories != 'false'\n", lookup)
        self.assertIn("tools/ci/advisories.py check", lookup)
        self.assertEqual(re.findall(r"cargo-deny .*check(.*)|--workspace check(.*)", policy),
                         [(" bans licenses sources", ""), ("", " bans licenses sources")])
        self.assertNotIn("continue-on-error", WORKFLOW)

    def test_deletions_and_renames_require_native_checks(self):
        self.git("mv", "crates/core.rs", "docs/renamed.md")
        self.commit()
        self.assertTrue(self.native())
        (self.root / "docs/TESTING.md").unlink()
        self.commit()
        self.assertTrue(self.native())

    def test_scheduled_manual_and_unknown_events_never_use_path_selection(self):
        self.write("docs/TESTING.md", "changed\n")
        self.commit()
        for event in ("schedule", "workflow_dispatch", "", "unknown"):
            with self.subTest(event=event), patch.object(select_checks.subprocess, "run") as run:
                self.assertTrue(self.native(event))
                run.assert_not_called()

    def push(self, *, before=None, event_changes=None, env_changes=None, api=None):
        head, parent, *_ = self.git("rev-list", "--parents", "-1", "HEAD").stdout.decode().split()
        event = dict(ref="refs/heads/main", before=before or parent, after=head, forced=False)
        event.update(event_changes or {})
        path = self.root / ".git" / "push.json"
        path.write_text(json.dumps(event), encoding="utf-8")
        env = dict(GITHUB_REPOSITORY="boburning/pinch64", GITHUB_REF="refs/heads/main",
                   GITHUB_SHA=head, GITHUB_EVENT_PATH=str(path))
        env.update(env_changes or {})
        with patch.dict(os.environ, env), patch(
            "wait_for_ci.GitHub", return_value=api,
        ) as client, contextlib.redirect_stdout(io.StringIO()):
            result = self.native("push")
        if api is None:
            client.assert_not_called()
        return result

    def test_main_prose_requires_the_successful_parent_push_and_job(self):
        self.write("docs/TESTING.md", "new prose")
        self.git("commit", "-qam", "prose")
        parent = self.git("rev-parse", "HEAD^").stdout.decode().strip()
        run = dict(id=15, run_attempt=2, path=".github/workflows/ci.yml", event="push",
                   head_branch="main", head_sha=parent, status="completed", conclusion="success")
        job = dict(id=16, name="Required", run_id=15, run_attempt=2, head_sha=parent,
                   status="completed", conclusion="success", completed_at="2026-12-16T12:00:00Z")
        for runs, jobs, native in (
            ([run], [job], False),
            ([], [], True),
            ([dict(run, status="in_progress", conclusion=None)], [], True),
            ([dict(run, conclusion="cancelled")], [], True),
            ([dict(run, conclusion="failure")], [], True),
            ([dict(run, head_sha="a" * 40)], [job], True),
            ([run], [], True),
            ([run], [dict(job, run_attempt=1)], True),
            ([run], [dict(job, conclusion="failure")], True),
        ):
            with self.subTest(runs=runs, jobs=jobs):
                api = Mock()
                api.get.side_effect = [dict(total_count=len(runs), workflow_runs=runs),
                                       dict(total_count=len(jobs), jobs=jobs)]
                self.assertEqual(self.push(api=api), native)
                self.assertIn(f"head_sha={parent}", api.get.call_args_list[0].args[0])
        for error in (OSError(), subprocess.TimeoutExpired("gh", 20), ValueError(), KeyError()):
            api = Mock()
            api.get.side_effect = error
            self.assertTrue(self.push(api=api))

    def test_ineligible_pushes_do_not_look_up_ci(self):
        self.write("docs/TESTING.md", "merged")
        self.commit()
        self.assertTrue(self.push())  # merge, not a single-parent squash
        self.write("docs/TESTING.md", "squashed")
        self.git("commit", "-qam", "prose")
        for key, value in (("GITHUB_REPOSITORY", "other/fork"), ("GITHUB_SHA", "a" * 40),
                           ("GITHUB_REF", "refs/heads/topic"), ("GITHUB_EVENT_PATH", "missing")):
            with self.subTest(key=key):
                self.assertTrue(self.push(env_changes={key: value}))
        for change in (dict(forced=True), dict(ref="refs/heads/topic"), dict(after="a" * 40)):
            self.assertTrue(self.push(event_changes=change))
        self.git("commit", "--allow-empty", "-qm", "empty")
        self.assertTrue(self.push())
        for name, content in (("docs/compatibility.json", "added"),
                              ("docs/compatibility.json", "updated"),
                              ("crates/core.rs", "code")):
            self.write(name, content)
            self.git("add", ".")
            self.git("commit", "-qm", "non-prose")
            self.assertTrue(self.push())

    def test_code_followed_by_prose_in_one_push_cannot_hide_the_code(self):
        before = self.git("rev-parse", "HEAD").stdout.decode().strip()
        self.write("crates/core.rs", "untested")
        self.git("commit", "-qam", "code")
        self.write("README.md", "new prose")
        self.git("commit", "-qam", "prose")
        self.assertTrue(self.push(before=before))

    def test_missing_or_single_parent_and_empty_diff_require_native_checks(self):
        with contextlib.redirect_stdout(io.StringIO()):
            self.assertTrue(self.native())
        self.write("docs/TESTING.md", "head-only documentation change\n")
        self.git("commit", "-qam", "head only")
        self.assertTrue(self.native())
        self.git("checkout", "-qb", "empty")
        self.git("commit", "--allow-empty", "-qm", "empty")
        self.git("checkout", "-")
        self.git("merge", "--no-ff", "-qm", "empty merge", "empty")
        self.assertTrue(self.native())

    def test_only_the_merge_parent_diff_selects_the_pr(self):
        self.git("branch", "base")
        self.git("checkout", "-qb", "docs")
        self.write("docs/TESTING.md", "PR prose\n")
        self.commit()
        self.git("checkout", "-q", "base")
        self.write("crates/core.rs", "unrelated base advance\n")
        self.commit()
        self.git("merge", "--no-ff", "-qm", "tested merge", "docs")
        self.assertFalse(self.native())

    def test_malformed_or_nonregular_diff_requires_native_checks(self):
        for diff in (
            b"", b":100644 100644 abc1234 def5678 M\0docs/a.md", b"docs/a.md\0",
            b":100644 100644 bad-id def5678 M\0docs/a.md\0",
            b":100644 100644 abc1234 def5678 M\0README.md\0" * 2,
            b":100644 100755 abc1234 def5678 M\0docs/a.md\0",
            b":120000 120000 abc1234 def5678 M\0docs/a.md\0",
            b":100644 100644 abc1234 def5678 R100\0README.md\0docs/a.md\0",
        ):
            with self.subTest(diff=diff):
                self.assertFalse(select_checks.documentation_only(diff))

    def test_git_failure_selects_the_full_path(self):
        for error in (OSError("unavailable"), subprocess.CalledProcessError(1, "git")):
            with self.subTest(error=error), patch.object(
                select_checks.subprocess, "run", side_effect=error,
            ), contextlib.redirect_stdout(io.StringIO()):
                self.assertTrue(self.native())

    def test_cli_writes_an_explicit_result(self):
        self.write("docs/TESTING.md", "changed\n")
        self.commit()
        output = self.root / "output"
        with contextlib.chdir(self.root), patch.dict(os.environ, {
            "GITHUB_EVENT_NAME": "pull_request", "GITHUB_OUTPUT": str(output),
        }), contextlib.redirect_stdout(io.StringIO()) as printed:
            select_checks.main()
        self.assertEqual(output.read_text(), "native=false\nadvisories=false\n")
        self.assertEqual(printed.getvalue(), output.read_text())


if __name__ == "__main__":
    unittest.main()
