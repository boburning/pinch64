# SPDX-License-Identifier: GPL-3.0-or-later
"""Look up RustSec advisories for both Cargo graphs and keep one alert issue.

check   Run cargo-deny's advisories check, which includes yanked crates, and
        compare the patched crates with the same database. Exit 0 when nothing
        applies and 1 on a finding. Both write --report. Exit 2 means the
        lookup did not complete, which decides nothing and writes no report.
alert   Mirror a report in one issue. Never set owner priority labels.
"""

import argparse
import json
import os
import re
import subprocess
import sys
import urllib.parse
from pathlib import Path

# The workflows invoke this file with python3 -I.
if __name__ == "__main__":
    sys.path.insert(0, str(Path(__file__).resolve().parent))

import local_patches
import project_status

ROOT = Path(__file__).resolve().parents[2]
RESEARCH = "research/pinch64-hybrid/Cargo.toml"
# Every error the advisories check can raise against a locked package.
KINDS = ("vulnerability", "unsound", "unmaintained", "notice", "yanked")
BOT = "github-actions[bot]"
MARKER = "<!-- pinch64:advisory-alert:v1 -->"
FOUND = ("<!-- pinch64:advisory-findings -->", "<!-- /pinch64:advisory-findings -->")
# `release-blocker` stops previews. The owner alone sets priority and urgency.
LABELS = ["dependencies", "release-blocker"]
GUIDE = "https://github.com/boburning/pinch64/blob/main/docs/DEPENDENCIES.md"


class Incomplete(RuntimeError):
    """The lookup could not decide. Never a pass, and no reason to file an alert."""


def package(krate):
    return f"{krate['name']} {krate['version']}"


def findings(status, output):
    """Read cargo-deny's JSON diagnostics. Only a consistent run decides."""
    found, summaries = [], []
    for line in output.splitlines():
        try:
            record = json.loads(line)
            kind, fields = record["type"], record["fields"]
        except (ValueError, KeyError, TypeError):
            # Cargo's own progress and errors are plain text.
            print(line)
            continue
        if kind == "summary":
            summaries.append(fields["advisories"]["errors"])
        elif kind == "log":
            print(f"{fields.get('level')}: {fields.get('message')}")
        elif kind == "diagnostic" and fields["severity"] == "error":
            advisory = fields.get("advisory") or {}
            graph = fields["graphs"][0]
            if fields.get("code") not in KINDS:
                raise Incomplete(f"unrecognized cargo-deny error {fields.get('code')!r}")
            found.append({
                "kind": fields["code"],
                "id": advisory.get("id"),
                "package": package(graph["Krate"]),
                "title": fields["message"],
                "used_by": [package(parent["Krate"]) for parent in graph.get("parents", ())],
                "fix": next((note for note in fields.get("notes", ())
                             if note.startswith("Solution: ")), None),
            })
    if summaries != [len(found)] or (status == 0) != (not found):
        raise Incomplete(f"cargo-deny exited {status} without a consistent advisory summary")
    return found


def lookup(root, run=subprocess.run, databases=None):
    """Both graphs, as Required checks their other policy."""
    root = root.resolve()
    found = []
    for graph in ((), ("--config", str(root / "deny.toml"),
                       "--manifest-path", str(root / RESEARCH), "--workspace")):
        try:
            result = run(
                ["cargo-deny", "--format", "json", "--locked", *graph, "check", "advisories"],
                cwd=root, capture_output=True, text=True, encoding="utf-8",
            )
        except OSError as error:
            raise Incomplete(f"could not run cargo-deny: {error}") from error
        try:
            new = findings(result.returncode, result.stderr)
        except (KeyError, TypeError, IndexError) as error:
            raise Incomplete(f"unexpected cargo-deny output: {error!r}") from error
        found.extend(f for f in new if f not in found)
    try:
        changed = local_patches.changed_advisories(databases or local_patches.advisory_databases())
    except (local_patches.Failure, OSError) as error:
        raise Incomplete(str(error)) from error
    for (name, version), entries in changed.items():
        found.append({
            "kind": "patched crate", "id": None, "package": f"{name} {version}",
            "title": f"RustSec entries differ from the reviewed patch: {', '.join(entries) or 'none'}",
            "used_by": [], "fix": "Solution: reassess the patch, then update tools/ci/local_patches.py",
        })
    return found


def check(root, report):
    if report.exists():
        raise Incomplete(f"{report} already exists")
    try:
        commit = subprocess.run(
            ["git", "rev-parse", "--verify", "HEAD^{commit}"], cwd=root, check=True,
            capture_output=True, text=True,
        ).stdout.strip()
    except (OSError, subprocess.CalledProcessError) as error:
        raise Incomplete(f"could not read the checked commit: {error}") from error
    found = lookup(root)
    report.write_text(json.dumps({"commit": commit, "findings": found}), encoding="utf-8")
    for finding in found:
        print(f"::error::{line(finding)}")
    print(f"{len(found)} advisory finding(s) for {commit}.")
    return 1 if found else 0


def plain(text, limit=300):
    """Advisory text is third-party content. Show it only inside a code span."""
    text = " ".join(re.sub(r"[^A-Za-z0-9 .,:;()+/_=<>^~'*-]", " ", str(text)).split())
    return f"`{text[:limit]}`" if text else "`unknown`"


def line(finding):
    name = finding["id"] or finding["kind"]
    return f"{name} in {finding['package']}: {finding['title']}"


def listed(found):
    rows = []
    for finding in found:
        identifier = finding["id"]
        if isinstance(identifier, str) and re.fullmatch(r"RUSTSEC-[0-9]{4}-[0-9]{4}", identifier):
            name = f"[{identifier}](https://rustsec.org/advisories/{identifier})"
        else:
            name = plain(finding["kind"])
        row = f"- {name} ({plain(finding['kind'])}) in {plain(finding['package'])}: {plain(finding['title'])}"
        if finding["used_by"]:
            row += f"\n  - Used by {plain(', '.join(finding['used_by']), 600)}"
        if finding["fix"]:
            row += f"\n  - {plain(finding['fix'])}"
        rows.append(row)
    return "\n".join(rows)


def title(found):
    names = list(dict.fromkeys(plain(f["id"] or f["package"])[1:-1] for f in found))
    more = f" and {len(names) - 3} more" if len(names) > 3 else ""
    return f"Advisory lookup fails on main: {', '.join(names[:3])}{more}"


def body(report, run):
    return "\n".join((
        MARKER,
        f"The [advisory lookup]({run}) fails for `main` at `{report['commit']}`.",
        "",
        FOUND[0],
        listed(report["findings"]),
        FOUND[1],
        "",
        "**One owner.** Read the comments here and the open pull requests for a claim before "
        f"starting a repair, then [claim it here]({GUIDE}#triage-and-ownership). "
        "An exception needs a reviewed entry in `deny.toml`.",
        "",
        "**What waits.** No preview is published while this issue is open with "
        "`release-blocker`, or from a commit that the lookup rejects. `Required` fails on a "
        "pull request that changes a Cargo manifest, a lockfile or `deny.toml`. "
        "Other pull requests and `main` pushes are unaffected.",
        "",
        "**Lifecycle.** The Advisories workflow rewrites this description on each failing run "
        "and closes the issue when the lookup passes on `main`. It runs daily and when `main` "
        "changes a dependency input. To check a repair at once, run "
        "`gh workflow run advisories.yml --ref main`.",
    ))


def recorded(text):
    return (text or "").partition(FOUND[0])[2].partition(FOUND[1])[0].strip()


def alert(api, repo, report, run):
    """Create, update or close the single alert. Return what happened."""
    if (not isinstance(report.get("findings"), list)
            or not re.fullmatch(r"[0-9a-f]{40,64}", str(report.get("commit")))
            or not re.fullmatch(r"https://github\.com/[\w./-]+", run)):
        raise ValueError("unexpected advisory report or run link")
    issues = f"repos/{repo}/issues"
    # Only the workflow's own issues count, whatever their labels are now.
    alerts = sorted(
        (issue for issue in api.paginate(
            f"{issues}?state=open&creator={urllib.parse.quote(BOT)}&per_page=100")
         if "pull_request" not in issue and issue["user"]["login"] == BOT
         and MARKER in (issue["body"] or "")),
        key=lambda issue: issue["number"],
    )
    found = report["findings"]
    if not found:
        for issue in alerts:
            api.rest(f"{issues}/{issue['number']}/comments", "POST", {
                "body": f"The [advisory lookup]({run}) passes for `main` at `{report['commit']}`."})
            api.rest(f"{issues}/{issue['number']}", "PATCH",
                     {"state": "closed", "state_reason": "completed"})
        return [f"closed #{issue['number']}" for issue in alerts] or ["no alert is open"]
    text = body(report, run)
    if not alerts:
        created = api.rest(issues, "POST", {"title": title(found), "body": text, "labels": LABELS})
        return [f"opened #{created['number']}"]
    # Labels stay as people left them. Extra alerts keep their own history.
    issue, *extra = alerts
    changed = recorded(issue["body"]) != recorded(text)
    api.rest(f"{issues}/{issue['number']}", "PATCH", {"title": title(found), "body": text})
    actions = [f"updated #{issue['number']}"]
    if changed:
        api.rest(f"{issues}/{issue['number']}/comments", "POST", {
            "body": f"The findings changed in the [latest lookup]({run}):\n\n{listed(found)}"})
        actions.append("reported changed findings")
    actions.extend(f"left the additional alert #{other['number']} open" for other in extra)
    return actions


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    commands = parser.add_subparsers(dest="command", required=True)
    checker = commands.add_parser("check")
    checker.add_argument("--root", type=Path, default=ROOT, help="checkout to look up")
    checker.add_argument("--report", type=Path, required=True, help="new JSON result file")
    alerter = commands.add_parser("alert")
    alerter.add_argument("--report", type=Path, required=True)
    args = parser.parse_args()
    if args.command == "check":
        try:
            return check(args.root, args.report)
        except Incomplete as error:
            print(f"::error::The advisory lookup did not complete: {error}")
            return 2
    if not args.report.exists():
        print("The lookup wrote no report. Leaving any alert as it is.")
        return 0
    report = json.loads(args.report.read_text(encoding="utf-8"))
    run = "{GITHUB_SERVER_URL}/{GITHUB_REPOSITORY}/actions/runs/{GITHUB_RUN_ID}".format_map(os.environ)
    for action in alert(project_status.GitHub(), os.environ["GITHUB_REPOSITORY"], report, run):
        print(action)
    return 0


if __name__ == "__main__":
    sys.exit(main())
