# SPDX-License-Identifier: GPL-3.0-or-later
"""A finding fails the lookup, has one alert and stops publication."""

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
from unittest.mock import patch

import advisories
import local_patches
import select_checks

WORKFLOWS = advisories.ROOT / ".github/workflows"
SHA = "a" * 40
RUN = "https://github.com/boburning/pinch64/actions/runs/7"


def diagnostic(code="vulnerability", number="0740", severity="error", name="zbus"):
    return {"type": "diagnostic", "fields": {
        "severity": severity, "code": code, "message": "A `title` @someone #1",
        "advisory": {"id": f"RUSTSEC-2026-{number}"} if number else None,
        "notes": ["ID: x", "Solution: Upgrade to >=5.19.2"],
        "graphs": [{"Krate": {"name": name, "version": "5.19.1"},
                    "parents": [{"Krate": {"name": "slint", "version": "1.0.0"}}]}]}}


def output(*records, errors=None):
    count = sum(r["fields"]["severity"] == "error" for r in records) if errors is None else errors
    return "\n".join(map(json.dumps, [
        *records, {"type": "summary", "fields": {"advisories": {"errors": count}}}]))


def quiet(call, *args, **kwargs):
    with contextlib.redirect_stdout(io.StringIO()):
        return call(*args, **kwargs)


class Lookup(unittest.TestCase):
    def test_every_error_is_a_finding_and_a_clean_run_has_none(self):
        self.assertEqual(advisories.findings(0, output(diagnostic(severity="note"))), [])
        for kind in advisories.KINDS:
            found, = advisories.findings(1, output(diagnostic(kind)))
            self.assertEqual((found["kind"], found["id"], found["package"], found["used_by"]),
                             (kind, "RUSTSEC-2026-0740", "zbus 5.19.1", ["slint 1.0.0"]))
        self.assertIsNone(advisories.findings(1, output(diagnostic("yanked", None)))[0]["id"])

    def test_an_inconsistent_run_never_reads_as_a_pass(self):
        log = json.dumps({"type": "log", "fields": {"level": "ERROR", "message": "no network"}})
        for status, text in ((0, ""), (1, ""), (1, log), (1, output()), (0, output(diagnostic())),
                             (1, output(diagnostic(), errors=2)), (0, output(errors=1)),
                             (0, output() + "\n" + output()), (1, output(diagnostic("new-kind")))):
            with self.subTest(status=status, text=text), self.assertRaises(advisories.Incomplete):
                quiet(advisories.findings, status, text)

    def lookup(self, *texts, changed=None):
        results = [subprocess.CompletedProcess([], 1 if '"error"' in t else 0, "", t) for t in texts]
        calls = []

        def run(args, **_):
            calls.append(args)
            return results[len(calls) - 1]
        with patch.object(local_patches, "changed_advisories", return_value=changed or {}):
            return advisories.lookup(Path("."), run=run), calls

    def test_both_graphs_and_the_patched_crates_count(self):
        found, calls = self.lookup(output(), output())
        self.assertEqual(found, [])
        self.assertEqual(len(calls), 2)
        self.assertTrue(all(c[-2:] == ["check", "advisories"] and "--locked" in c for c in calls))
        self.assertTrue(any(a.endswith(advisories.RESEARCH) for a in calls[1]))
        self.assertEqual(len(self.lookup(output(), output(diagnostic()))[0]), 1)
        self.assertEqual(len(self.lookup(output(diagnostic()), output(diagnostic()))[0]), 1)
        found, _ = self.lookup(output(), output(), changed={("rfd", "0.18.0"): ["new.md"]})
        self.assertEqual(found[0]["package"], "rfd 0.18.0")

    def test_exit_status_and_report(self):
        with tempfile.TemporaryDirectory() as temp:
            for name, effect, status in (
                ("clean", [[]], 0),
                ("found", [advisories.findings(1, output(diagnostic()))], 1),
                ("broken", advisories.Incomplete("no database"), 2),
            ):
                report = Path(temp) / name
                with self.subTest(name), patch.object(advisories, "lookup", side_effect=effect), \
                        patch("sys.argv", ["advisories.py", "check", "--report", str(report)]):
                    self.assertEqual(quiet(advisories.main), status)
                    self.assertEqual(report.exists(), status != 2)


class Api:
    """The issue list and writes of one repository."""

    def __init__(self, *issues):
        self.issues = list(issues)
        self.writes = []

    def paginate(self, path):
        assert "state=open" in path and "creator=github-actions%5Bbot%5D" in path, path
        return [i for i in self.issues if i["state"] == "open"]

    def rest(self, path, method="GET", payload=None):
        self.writes.append((method, path.partition("/issues")[2], payload))
        if method == "POST" and path.endswith("/issues"):
            issue = dict(payload, number=len(self.issues) + 1, state="open",
                         user={"login": advisories.BOT})
            self.issues.append(issue)
            return issue
        if method == "PATCH":
            self.issues[int(path.rpartition("/")[2]) - 1].update(payload)
        return {}


class Alert(unittest.TestCase):
    def run_alert(self, api, *found):
        report = {"commit": SHA, "findings": advisories.findings(1, output(*found)) if found else []}
        return advisories.alert(api, "boburning/pinch64", report, RUN)

    def test_repeated_failures_keep_one_issue_until_a_pass_closes_it(self):
        api = Api()
        self.assertEqual(self.run_alert(api), ["no alert is open"])
        self.assertEqual(api.writes, [])
        self.assertEqual(self.run_alert(api, diagnostic()), ["opened #1"])
        issue = api.issues[0]
        self.assertEqual(issue["labels"], ["dependencies", "release-blocker"])
        self.assertIn("RUSTSEC-2026-0740", issue["title"])
        self.assertIn("zbus 5.19.1", issue["body"])
        self.assertEqual(self.run_alert(api, diagnostic()), ["updated #1"])
        self.assertEqual(self.run_alert(api, diagnostic(), diagnostic(number="0741", name="zvariant")),
                         ["updated #1", "reported changed findings"])
        self.assertIn("RUSTSEC-2026-0741", issue["title"])
        self.assertEqual(self.run_alert(api), ["closed #1"])
        self.assertEqual((len(api.issues), issue["state"]), (1, "closed"))
        self.assertEqual(self.run_alert(api, diagnostic()), ["opened #2"])

    def test_only_creation_sets_labels(self):
        api = Api()
        self.run_alert(api, diagnostic())
        self.run_alert(api, diagnostic())
        self.assertEqual([("labels" in p) for _, _, p in api.writes], [True, False])
        self.assertFalse(any(re.match("priority:|work:|status:", label) for label in advisories.LABELS))

    def test_other_issues_are_never_edited(self):
        body = advisories.MARKER
        bot = {"login": advisories.BOT}
        api = Api(dict(number=1, state="open", user={"login": "someone"}, body=body),
                  dict(number=2, state="open", user=bot, body=None),
                  dict(number=3, state="open", user=bot, body=body, pull_request={}))
        self.assertEqual(self.run_alert(api), ["no alert is open"])
        self.assertEqual(self.run_alert(api, diagnostic()), ["opened #4"])

    def test_advisory_text_cannot_mention_link_or_leave_its_code_span(self):
        text = advisories.plain("a`b @user #12 <!-- x --> [l](http://e)\n## h")
        self.assertEqual(text.count("`"), 2)
        self.assertFalse(set("@#![]\n") & set(text))
        for value in (dict(commit="x", findings=[]), dict(commit=SHA)):
            with self.assertRaises(ValueError):
                advisories.alert(Api(), "boburning/pinch64", value, RUN)

    def test_a_missing_report_changes_nothing(self):
        with patch("sys.argv", ["advisories.py", "alert", "--report", "/missing/report"]), \
                patch.object(advisories, "alert") as alert:
            self.assertEqual(quiet(advisories.main), 0)
            alert.assert_not_called()


def script(text, name):
    body = text.split(f"      - name: {name}\n", 1)[1].split("        run: |\n", 1)[1]
    return textwrap.dedent(re.match(r"(?:          .*\n|\n)+", body)[0])


class Workflows(unittest.TestCase):
    def test_the_monitor_is_separate_and_watches_the_selector_inputs(self):
        text = (WORKFLOWS / "advisories.yml").read_text(encoding="utf-8")
        trigger = text.split("\non:\n")[1].split("\npermissions:")[0]
        self.assertNotIn("pull_request", trigger)
        self.assertNotIn("continue-on-error", text)
        self.assertRegex(trigger, r'cron: "\d+ \d+ \* \* \*"')
        patterns = re.findall(r'^      - "(.+)"$', trigger, re.M)
        for pattern in patterns:
            if pattern == ".github/workflows/advisories.yml":
                continue
            for path in {pattern.replace("**/", "").replace("**", "x"), pattern.replace("**", "x/y")}:
                diff = b":100644 100644 abc1234 def5678 M\0" + path.encode() + b"\0"
                self.assertTrue(select_checks.dependency_inputs(diff), path)
        self.assertEqual(len(patterns), 8)

    def test_a_failed_lookup_still_reaches_the_alert_but_only_for_the_main_tip(self):
        text = (WORKFLOWS / "advisories.yml").read_text(encoding="utf-8")
        alert = text.split("      - name: Record the result in the alert issue\n")[1]
        self.assertIn("        if: ${{ !cancelled() && github.ref == 'refs/heads/main' }}\n", alert)
        self.assertIn("advisories.py alert", alert)
        self.assertIn("          ref: ${{ github.ref }}\n", text)

    @unittest.skipUnless(os.name == "posix" and shutil.which("bash"), "requires bash")
    def test_planning_refuses_a_rejected_commit_or_open_blocker(self):
        plan = script((WORKFLOWS / "release.yml").read_text(encoding="utf-8"),
                      "Choose the tag and check the gates")
        stubs = {
            "gh": 'case "$2" in *commits*) echo "$SHA";; *compare*) echo identical;; *issues*) echo "$BLOCKERS";; esac',
            "git": "true",
            "rustup": "true",
            "python3": 'case "$*" in *preview_ci.py*) echo success;; *"release.py plan"*)'
                       ' printf "tag=v1-preview.1\\nbuild=true\\nlatest=\\n";;'
                       ' *"advisories.py check --root $RUNNER_TEMP/candidate"*) exit "$LOOKUP";; *) exit 9;; esac',
        }
        for lookup, blockers, passes in (("0", "", True), ("1", "", False), ("2", "", False),
                                         ("0", "#5 Advisory", False), ("2", "#5 Advisory", False)):
            with self.subTest(lookup=lookup, blockers=blockers), tempfile.TemporaryDirectory() as temp:
                root = Path(temp)
                (root / "candidate").mkdir()
                (root / "bin").mkdir()
                for name, text in stubs.items():
                    (root / "bin" / name).write_text(f"#!/bin/sh\n{text}\n")
                    (root / "bin" / name).chmod(0o755)
                env = dict(PATH=f"{root / 'bin'}:{os.environ['PATH']}", RUNNER_TEMP=temp, SHA=SHA,
                           LOOKUP=lookup, BLOCKERS=blockers, EVENT="schedule", REF="refs/heads/main",
                           REPOSITORY="boburning/pinch64", MINIMUM="", REBUILD="",
                           GITHUB_OUTPUT=str(root / "out"), GITHUB_STEP_SUMMARY=str(root / "summary"))
                result = subprocess.run(["bash", "-e", "-c", plan], env=env, capture_output=True, text=True)
                self.assertEqual(result.returncode == 0, passes, result.stdout + result.stderr)
                written = (root / "out").read_text()
                self.assertEqual("build=true" in written, passes)
                # An unfinished lookup asks for a retry, not a repair.
                self.assertEqual("blocked=true" in written, not passes and (lookup != "2" or bool(blockers)))

    def test_publication_repeats_the_lookup_before_the_release(self):
        text = (WORKFLOWS / "release.yml").read_text(encoding="utf-8")
        publish = text.split("\n  publish:\n")[1]
        gate = publish.split("      - name: Refuse to publish while an advisory applies\n")[1]
        step, _, rest = gate.partition("      - name: ")
        self.assertIn("python3 -I -B advisory-gate/tools/ci/advisories.py check\n", step)
        # The release commit is judged, by the workflow revision's own tool.
        self.assertIn('--root "$GITHUB_WORKSPACE" --report', step)
        tool = publish.split("      - name: Check out the advisory lookup\n")[1].split("      - name: ")[0]
        self.assertIn("          ref: ${{ github.sha }}\n          path: advisory-gate\n", tool)
        self.assertNotIn("if:", step)
        self.assertTrue(rest.startswith("Create the release for the tag\n"))
        self.assertNotIn("continue-on-error", text)
        self.assertNotIn("always()", publish)


if __name__ == "__main__":
    unittest.main()
