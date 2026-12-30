# SPDX-License-Identifier: GPL-3.0-or-later
import hashlib
import io
import json
import re
import subprocess
import sys
import tarfile
import tempfile
import unittest
import zipfile
from pathlib import Path
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parent))
import libretro
import release

A = "a" * 40
B = "b" * 40


class Plan(unittest.TestCase):
    def test_the_first_preview_is_one(self):
        self.assertEqual(release.plan("workflow_dispatch", "refs/heads/main", A, "0.1.0", {}), ("v0.1.0-preview.1", True))
        self.assertEqual(release.plan("schedule", "refs/heads/main", A, "0.1.0", {}), ("v0.1.0-preview.1", True))

    def test_numbers_follow_the_highest_preview_of_this_version(self):
        tags = {
            "v0.1.0-preview.1": B,
            "v0.1.0-preview.10": B,
            "v0.1.0-preview.2": B,
            "v0.2.0-preview.40": B,
            "v0.1.0-preview.03": B,
            "v0.1.0": B,
            "nightly": B,
        }
        self.assertEqual(release.plan("schedule", "refs/heads/main", A, "0.1.0", tags), ("v0.1.0-preview.11", True))

    @mock.patch.object(release, "contains", return_value=True)
    def test_serialized_recheck_after_two_empty_preflights(self, contains):
        tag = "v0.1.0-preview.2"
        tags = {tag: A}
        for event in ("schedule", "workflow_dispatch"):
            args = (event, "refs/heads/main", A, "0.1.0", tags)
            self.assertEqual(release.plan(*args), ("v0.1.0-preview.3", True))  # orphan
            shipped = [{"tag": tag, "source": A}]
            self.assertEqual(release.plan(*args, shipped), (tag, False))
            if event == "workflow_dispatch":
                self.assertEqual(release.plan(*args, shipped, rebuild=True), ("v0.1.0-preview.3", True))

    @mock.patch.object(release, "contains")
    def test_qualified_descendant_and_moving_tip(self, contains):
        contains.side_effect = lambda source, minimum: (source, minimum) in {
            ("main", A), ("main", B), (B, A), (A, A), (B, B)}
        args = ("workflow_dispatch", "refs/heads/main", B, "0.1.0", {})
        self.assertEqual(release.plan(*args, minimum=A), ("v0.1.0-preview.1", True))
        with self.assertRaisesRegex(release.Failure, "no qualified candidate"):
            release.plan(
                "workflow_dispatch", "refs/heads/main", A, "0.1.0", {}, minimum=B, rebuild=True)
        for bad in ("main", "c" * 40):
            with self.assertRaisesRegex(release.Failure, "on main"):
                release.plan(*args, minimum=bad)
        shipped = [{"source": A, "tag": "newer-number"}, {"source": B, "tag": "older-number"}]
        self.assertEqual(release.plan(*args, releases=shipped), ("older-number", False))
        with self.assertRaisesRegex(release.Failure, "regress"):
            release.plan("workflow_dispatch", "refs/heads/main", A, "0.1.0", {}, shipped, rebuild=True)

    @mock.patch.object(release, "contains")
    def test_detached_descendant_cannot_be_reused(self, contains):
        contains.side_effect = lambda source, minimum: (source, minimum) in {(B, A), ("main", A)}
        with self.assertRaisesRegex(release.Failure, "regress"):
            release.plan("schedule", "refs/heads/main", A, "0.1.0", {}, [{"source": B, "tag": "detached"}])

    def test_a_pushed_tag_names_itself_and_must_be_a_preview_of_this_version(self):
        self.assertEqual(release.plan("push", "refs/tags/v0.1.0-preview.7", A, "0.1.0", {}), ("v0.1.0-preview.7", True))
        for ref in (
            "refs/heads/main",
            "refs/tags/v0.1.0",
            "refs/tags/vtest",
            "refs/tags/v0.2.0-preview.1",
            "refs/tags/v0.1.0-preview.0",
            "refs/tags/v0.1.0-preview.01",
        ):
            with self.assertRaises(release.Failure, msg=ref):
                release.plan("push", ref, A, "0.1.0", {})

    def test_numbered_previews_come_only_from_main(self):
        for event in ("schedule", "workflow_dispatch"):
            with self.assertRaises(release.Failure):
                release.plan(event, "refs/heads/feature", A, "0.1.0", {})

    def test_ls_remote_prefers_the_peeled_commit(self):
        listing = f"{B}\trefs/tags/v0.1.0-preview.1\n{A}\trefs/tags/v0.1.0-preview.1^{{}}\n{B}\trefs/tags/v0.1.0-preview.2\n"
        self.assertEqual(release.remote_tags(listing), {"v0.1.0-preview.1": A, "v0.1.0-preview.2": B})
        listing = f"{A}\trefs/tags/v0.1.0-preview.1^{{}}\n{B}\trefs/tags/v0.1.0-preview.1\n"
        self.assertEqual(release.remote_tags(listing), {"v0.1.0-preview.1": A})

    def test_the_workspace_version_must_be_plain(self):
        self.assertEqual(release.workspace_version('[workspace.package]\nversion = "0.1.0"\n'), "0.1.0")
        for text in ('[workspace.package]\nversion = "0.1.0-rc.1"\n', "[package]\nversion = '1.0.0'\n"):
            with self.assertRaises(release.Failure):
                release.workspace_version(text)


class Cli(unittest.TestCase):
    def test_plan_reads_the_given_version_and_reserves_the_unpublished_tag(self):
        with tempfile.TemporaryDirectory() as temp:
            tags, cargo = Path(temp) / "tags", Path(temp) / "Cargo.toml"
            pages = tags.with_name("pages")
            pages.write_text("[[]]")
            tags.write_text(f"{B}\trefs/tags/v0.2.0-preview.1\n{A}\trefs/tags/v0.1.0-preview.4\n")
            cargo.write_text('[workspace.package]\nversion = "0.2.0"\n')
            out = subprocess.run(
                [sys.executable, "-I", "-B", release.__file__, "plan", "--event", "schedule",
                 "--ref", "refs/heads/main", "--commit", A, "--tags", tags, "--releases", pages, "--cargo-toml", cargo],
                check=True, capture_output=True, text=True,
            ).stdout
        self.assertEqual(out.splitlines(), ["tag=v0.2.0-preview.2", "build=true", "latest="])

    def selected_tools_plan(self, event, source):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            cargo, tags, script = root / "Cargo.toml", root / "tags", root / "release.py"
            cargo.write_text('[workspace.package]\nversion = "0.1.0"\n')
            pages = tags.with_name("pages")
            pages.write_text("[[]]")
            tags.write_text(f"{B}\trefs/tags/v0.1.0-preview.3\n")
            script.write_text(source)
            return subprocess.run(
                [sys.executable, "-I", "-B", release.__file__, "plan", "--event", event,
                 "--ref", "refs/heads/main", "--commit", A, "--tags", tags, "--releases", pages, "--cargo-toml", cargo,
                 "--release-tools", script], capture_output=True, text=True,
            )

    def test_schedule_skips_an_older_selected_tool_revision_before_building(self):
        # Older releases provided plan/assemble but no workflow contract or new
        # commands. The source is inspected rather than imported or executed.
        legacy = 'import argparse\nraise RuntimeError("must not execute selected tools")\n'
        result = self.selected_tools_plan("schedule", legacy)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stdout.splitlines(), [
            "tag=v0.1.0-preview.4", "build=false", "latest=", "reason=release-tools",
        ])

    def test_manual_run_explains_an_older_selected_revision_without_building(self):
        result = self.selected_tools_plan("workflow_dispatch", "# legacy tools without a contract\n")
        self.assertEqual(result.returncode, 1)
        self.assertIn("selected commit lacks release-tool contract", result.stderr)
        self.assertIn("wait for Required on a compatible main commit", result.stderr)
        self.assertNotIn("build=true", result.stdout)

    def test_a_selected_revision_before_profile_guided_cores_is_deferred(self):
        # v3 tools predate libretro.py --pgo. The current workflows must not
        # build or assemble with them.
        before = 'RELEASE_CONTRACT = "pinch64-release/v3"\n'
        result = self.selected_tools_plan("schedule", before)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stdout.splitlines(), [
            "tag=v0.1.0-preview.4", "build=false", "latest=", "reason=release-tools",
        ])
        result = self.selected_tools_plan("workflow_dispatch", before)
        self.assertEqual(result.returncode, 1)
        self.assertIn("lacks release-tool contract pinch64-release/v4", result.stderr)
        self.assertNotIn("build=true", result.stdout)

    def test_compatible_selected_revision_keeps_scheduled_and_manual_builds(self):
        for event in ("schedule", "workflow_dispatch"):
            result = self.selected_tools_plan(event, Path(release.__file__).read_text())
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(result.stdout.splitlines(), ["tag=v0.1.0-preview.4", "build=true", "latest="])

    def test_contract_requires_one_literal_declaration_not_a_comment_or_dynamic_value(self):
        for source in ('# RELEASE_CONTRACT = "pinch64-release/v4"\n',
                       'RELEASE_CONTRACT = "pinch64-release/future"\n',
                       'RELEASE_CONTRACT = get_contract()\n',
                       'RELEASE_CONTRACT = "pinch64-release/v4"\n' * 2,
                       'this is not valid Python !'):
            with self.subTest(source=source):
                self.assertFalse(release.compatible_tools(source))


TAG = "v0.1.0-preview.4"
RUNTIME_SOURCES = [
    "type2-runtime-fedfad51acc2.tar.gz",
    "fuse-3.15.0.tar.xz",
    "squashfuse-0.5.2.tar.gz",
    "zstd-1.5.7.tar.gz",
    "musl-1.2.5.tar.gz",
    "alpine-musl-1.2.5-r12.tar.gz",
]
PUBLIC = [
    "Pinch64-0.1.0-preview.4-Windows-x64.zip",
    "Pinch64-0.1.0-preview.4-Linux-x64.tar.gz",
    "Pinch64-RetroArch-core-0.1.0-preview.4-Windows-x64.zip",
    "Pinch64-RetroArch-core-0.1.0-preview.4-Linux-x64.zip",
    "Pinch64-0.1.0-preview.4-source.tar.gz",
    "Pinch64-0.1.0-preview.4-Linux-x64.AppImage",
    "Pinch64-0.1.0-preview.4-AppImage-runtime-source.tar.gz",
    "Pinch64-0.1.0-preview.4-debug-symbols.zip",
    "SHA256SUMS",
]
STAMP = (2026, 12, 18, 12, 3, 48)
CHANGES = {
    "format": "pinch64-release-changes/v1", "tag": TAG, "commit": A,
    "previous": "v0.1.0-preview.3", "previous_commit": B,
    "commits": [{"sha": A, "message": "Simplify release downloads\n\nRelease-note: Find the player and Linux fallback more easily."}],
}


def write_archive(path, entries):
    if path.suffix == ".zip":
        with zipfile.ZipFile(path, "w") as archive:
            for name, data in entries:
                archive.writestr(zipfile.ZipInfo(name, STAMP), data)
    else:
        with tarfile.open(path, "w:gz") as archive:
            for name, data in entries:
                member = tarfile.TarInfo(name)
                member.size = len(data)
                archive.addfile(member, io.BytesIO(data))


def publication(tag, legacy=False, source=B):
    version = tag[1:]
    player = "Pinch64-" + version
    core = "Pinch64-RetroArch-core-" + version
    names = [player + "-Windows-x64.zip", player + "-Linux-x64.tar.gz",
             core + "-Windows-x64.zip", core + "-Linux-x64.zip", player + "-source.tar.gz"]
    link = f"[{source[:12]}](https://github.com/boburning/pinch64/commit/{source})"
    if legacy:
        body = f"- Commit: {link}. Release tag: `{tag}`."
    else:
        names += [player + "-Linux-x64.AppImage", player + "-AppImage-runtime-source.tar.gz"]
        body = f"- Built from {link}.\n\nPublisher: https://github.com/boburning/pinch64/actions/runs/52/attempts/1\n"
    names.append(player + "-debug-symbols.zip")
    data = "".join("f" * 64 + "  " + name + "\n" for name in names)
    assets = [dict(name=name, size=10, state="uploaded", digest="sha256:" + "f" * 64) for name in names]
    assets.append(dict(name="SHA256SUMS", size=len(data), state="uploaded",
                       digest="sha256:" + hashlib.sha256(data.encode()).hexdigest()))
    return dict(tag_name=tag, target_commitish="main", draft=False, prerelease=True, body=body,
                published_at="2026-12-01T00:00:00Z", assets=assets, html_url="https://example.org/" + tag)


class Discovery(unittest.TestCase):
    def test_notes_with_similar_change_text_still_match_exactly_one_source(self):
        item = publication(TAG, source=A)
        changes = dict(CHANGES, commits=[{"sha": A, "message": "Built from a fresh checkout"}])
        item["body"] = release.notes(TAG, A, "1.0.0", changes)
        self.assertEqual(next(release.published([[item]], {TAG: A}))["source"], A)
        item["body"] += f"\n- Built from [{B[:12]}]({release.REPOSITORY}/commit/{B})."
        self.assertEqual(list(release.published([[item]], {TAG: A})), [])

    def test_paged_numeric_previews_and_contracts(self):
        items = [publication(f"v1.2.0-preview.{number}", legacy=number == 9) for number in range(9, 19)]
        items[2]["draft"] = True
        items[3]["prerelease"] = False
        items[4]["published_at"] = None
        items[5]["assets"] = []
        items[9]["tag_name"] = "qt-sources-1"
        items[6]["assets"].pop(-3)
        items[7]["assets"][0]["state"] = "starter"
        items[8]["assets"][0]["digest"] = "sha256:" + "a" * 64
        tags = {item["tag_name"]: B for item in items}
        found = list(release.published([items[:1], items[1:]], tags))
        self.assertEqual([item["tag"] for item in found], ["v1.2.0-preview.10", "v1.2.0-preview.9"])
        self.assertEqual(found[0]["publisher"], "https://github.com/boburning/pinch64/actions/runs/52/attempts/1")
        self.assertIsNone(found[1]["publisher"])
        self.assertEqual(list(release.published([items], {found[0]["tag"]: A})), [])


class Changes(unittest.TestCase):
    def setUp(self):
        self.tags = {}
        self.enterContext(mock.patch.object(release, "published_tags", return_value=self.tags))

    def published(self, tag, source=B, **overrides):
        self.tags[tag] = source
        return {**publication(tag, source=source), **overrides}

    @staticmethod
    def comparison(rows, status="ahead", base=B, total=None):
        return {"status": status, "base_commit": {"sha": base},
                "total_commits": len(rows) if total is None else total,
                "commits": [{"sha": sha, "commit": {"message": message}} for sha, message in rows]}

    def test_previous_preview_excludes_drafts_stable_source_only_and_current_release(self):
        previous = "v0.1.0-preview.3"
        publications = [self.published(TAG), self.published("v0.1.0-preview.9", draft=True),
                        self.published("v0.1.0", prerelease=False),
                        self.published("qt-sources-6.12.1"),
                        self.published("v0.1.0-preview.8", assets=[]),
                        self.published(previous)]
        with mock.patch.object(release, "gh_pages", side_effect=[
            [publications[:3], publications[3:]],
            [self.comparison([("c" * 40, "First change")], total=2),
             self.comparison([(A, "Second change")], total=2)],
        ]) as api:
            result = release.collect_changes(TAG, A)
        self.assertEqual(result["previous"], previous)
        self.assertEqual([row["sha"] for row in result["commits"]], ["c" * 40, A])
        self.assertEqual(api.call_args_list, [mock.call("releases?per_page=100"),
                         mock.call(f"compare/{B}...{A}?per_page=100")])

    def test_a_newer_or_divergent_preview_does_not_become_an_older_tags_baseline(self):
        releases = [self.published("v0.1.0-preview.7", published_at="2026-12-20T00:00:00Z"),
                    self.published("v0.1.0-preview.6", published_at="2026-12-19T00:00:00Z"),
                    self.published("v0.1.0-preview.3")]
        with mock.patch.object(release, "gh_pages", side_effect=[
            [releases], [self.comparison([], "behind")], [self.comparison([], "diverged")],
            [self.comparison([(A, "Correct interval")])],
        ]):
            result = release.collect_changes(TAG, A)
        self.assertEqual(result["previous"], "v0.1.0-preview.3")

    def test_first_preview_identifies_only_the_exact_commit(self):
        with mock.patch.object(release, "gh_pages", side_effect=[
            [[]], [{"sha": A, "commit": {"message": "Initial application preview"}}],
        ]):
            result = release.collect_changes(TAG, A)
        summary, expanded = release.change_notes(result)
        self.assertIsNone(result["previous"])
        self.assertIn("First application preview", summary)
        self.assertIn("Initial application preview", summary)
        self.assertIn(A[:12], expanded)

    def test_identical_commit_has_no_invented_changes(self):
        with mock.patch.object(release, "gh_pages", side_effect=[
            [[self.published("v0.1.0-preview.3", source=A)]], [self.comparison([], "identical", base=A)],
        ]):
            result = release.collect_changes(TAG, A)
        self.assertEqual(result["commits"], [])
        self.assertIn("No source changes", release.change_notes(result)[0])

    def test_truncated_or_changed_comparison_pages_fail(self):
        correct = self.comparison([(A, "Candidate")])
        bad_pages = [[], [{**correct, "total_commits": 2}],
                     [self.comparison([("c" * 40, "First")], total=2),
                      self.comparison([(A, "Second")], base="d" * 40, total=2)],
                     [self.comparison([(A, "Duplicate"), (A, "Duplicate")])]]
        for pages in bad_pages:
            with self.subTest(pages=pages), mock.patch.object(release, "gh_pages", side_effect=[
                [[self.published("v0.1.0-preview.3")]], pages,
            ]), self.assertRaises(release.Failure):
                release.collect_changes(TAG, A)

    def test_notes_use_reviewed_release_lines_and_escape_commit_markup(self):
        changes = {**CHANGES, "commits": [
            {"sha": "c" * 40, "message": "Routine dependency maintenance"},
            {"sha": A, "message": "Fix launch\n\nRelease-note: Open <games> without [guessing](https://example.org)."},
        ]}
        summary, expanded = release.change_notes(changes)
        self.assertNotIn("Routine dependency", summary)
        self.assertIn("Routine dependency", expanded)
        self.assertIn("Open &lt;games&gt; without \\[guessing\\]", summary)
        self.assertNotIn("[guessing](https", summary)
        self.assertIn(f"/compare/{B}...{A}", summary)

    def test_every_reviewed_line_is_shown_whole(self):
        commits = [{"sha": f"{number:040x}", "message": f"Change\n\nRelease-note: Note {number}."}
                   for number in range(1, 12)]
        commits[0]["message"] = "Change\n\nRelease-note: Old states\ncannot load.\nRelease-note: Next.\n\nRefs #1"
        summary, _ = release.change_notes({**CHANGES, "commits": commits})
        self.assertIn("- Old states cannot load. (", summary)
        self.assertIn("- Next. (", summary)
        self.assertNotIn("Refs", summary)
        self.assertEqual(sum(line.startswith("- ") for line in summary.splitlines()), 12)
        self.assertNotIn("more entries", summary)

    def test_ordinary_commit_subjects_are_a_concrete_fallback(self):
        changes = {**CHANGES, "commits": [{"sha": A, "message": "Correct the AppImage filename example\n\nDetails."}]}
        summary, _ = release.change_notes(changes)
        self.assertIn("Correct the AppImage filename example", summary)
        self.assertNotIn("Details.", summary)

    def test_upgrade_warning_does_not_depend_on_change_notes(self):
        cases = [CHANGES,
                 {**CHANGES, "previous_commit": A, "commits": []},
                 {**CHANGES, "previous": None, "previous_commit": None}]
        for changes in cases:
            with self.subTest(changes=changes):
                text = release.notes(TAG, A, "1.19.1", changes)
                intro = text.split("### What changed", 1)[0]
                for advice in ("Save in the game before updating",
                               "Save states from other previews, including the immediately preceding one, may not load",
                               "ordinary in-game saves",
                               "emulator stopped", "old player or core",
                               "entire profile", "RetroArch save and state folders",
                               "try the update on a copy"):
                    self.assertIn(advice, intro)
                self.assertNotIn("cannot load", intro)
        cutoff = {**CHANGES, "commits": [{"sha": A, "message":
                  "Document the cutoff\n\nRelease-note: Save states from Preview 17 and earlier cannot load."}]}
        self.assertIn("Save states from Preview 17 and earlier cannot load.",
                      release.notes(TAG, A, "1.19.1", cutoff))

    def test_missing_duplicate_or_wrong_revision_changes_fail(self):
        for changes in ({**CHANGES, "commits": []},
                        {**CHANGES, "commits": CHANGES["commits"] * 2},
                        {**CHANGES, "commits": [{"sha": B, "message": "Wrong build"}]},
                        {**CHANGES, "previous": "qt-sources-6.12.1"},
                        {**CHANGES, "commit": B}):
            with self.subTest(changes=changes), self.assertRaises(release.Failure):
                release.notes(TAG, A, "1.19.1", changes)

    def test_inventory_command_reports_the_exact_public_contract(self):
        result = subprocess.run([sys.executable, "-I", "-B", release.__file__, "inventory", "--tag", TAG],
                                check=True, capture_output=True, text=True)
        self.assertEqual(result.stdout.splitlines(), PUBLIC)


class Assemble(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        root = Path(temp.name)
        self.out = root / "out"
        self.changes = root / "changes.json"
        self.changes.write_text(json.dumps(CHANGES))
        self.inputs = []
        self.players = {}
        self.cores = {}
        self.symbols = {}
        self.records = {}
        for host, target, ext, binary, key in (
            ("linux", "x86_64-unknown-linux-gnu", ".tar.gz", "bin/pinch64", "9" * 40),
            ("windows", "x86_64-pc-windows-msvc", ".zip", "pinch64.exe", "76ACE822af000"),
        ):
            core_dir, player_dir = root / f"release-{host}", root / f"release-player-{host}"
            core_dir.mkdir()
            player_dir.mkdir()
            self.inputs.extend((core_dir, player_dir))
            self.players[host] = player_dir / f"pinch64-player-{A[:12]}-{target}{ext}"
            self.cores[host] = core_dir / f"pinch64_libretro-{A[:12]}-{host}-x86_64.zip"
            self.symbols[host] = core_dir / f"pinch64_libretro-{A[:12]}-{host}-x86_64-symbols.zip"
            identity = {"target": target, "commit": A}
            manifest = {**identity, "parallel_rdp_export": B, "missing_license_texts": [],
                        "profile_guided": {"inputs": ["cpu.z64"],
                                           "profile_text_sha256": "a" * 64}}
            self.records[self.players[host]] = {
                **manifest, "format": "pinch64-player-candidate/v1", "slint": "1.19.1",
                "license": "GPL-3.0-only", "cpu": "reference", "native_rsp_default": True,
                "player": binary,
            }
            self.records[self.cores[host]] = {
                **manifest, "format": "pinch64-libretro-package/v1", "build_id": key,
            }
            self.records[self.symbols[host]] = {
                **identity, "format": "pinch64-libretro-symbols/v1", "build_id": key,
            }
        for path, record in self.records.items():
            self.write_record(path, record)
        self.source = self.inputs[0] / f"pinch64-{A[:12]}-source.tar.gz"
        self.write_source(A, B)
        # Calculate the expected digest independently of the release reader.
        inputs = hashlib.sha256()
        for path, content in sorted(self.entries.items()):
            inputs.update(path.encode() + b"\0")
            inputs.update(hashlib.sha256(content).digest())
        for package in self.players.values():
            receipt = package.with_name(package.name + ".source-sha256")
            binary = hashlib.sha256(package.read_bytes()).hexdigest()
            receipt.write_bytes(f"{binary} {inputs.hexdigest()}\n".encode())
        player = self.players["linux"]
        self.image = player.with_name(f"pinch64-player-{A[:12]}-x86_64-unknown-linux-gnu.AppImage")
        self.image.write_bytes(b"packed player")
        self.sources = [player.with_name(name) for name in RUNTIME_SOURCES]
        for path in self.sources:
            path.write_bytes(path.name.encode())
        self.image_receipt = self.image.with_name(self.image.name + ".inputs.json")
        self.proof = {
            "player": hashlib.sha256(player.read_bytes()).hexdigest(),
            "image": hashlib.sha256(self.image.read_bytes()).hexdigest(),
            "sources": {path.name: hashlib.sha256(path.read_bytes()).hexdigest() for path in self.sources},
        }
        self.image_receipt.write_bytes((json.dumps(self.proof, sort_keys=True) + "\n").encode())
        # Never publish a different source archive from a different job.
        (self.inputs[2] / self.source.name).write_bytes(b"second source")

    def write_source(self, commit, renderer):
        self.entries = {
            ".cargo/config.toml": b"vendored", "Cargo.toml": b"root", "Cargo.lock": b"lock",
            "SOURCE.md": libretro.source_note(commit, renderer),
            "crates/pinch64-libretro/Cargo.toml": b"core",
            "crates/pinch64-player/Cargo.toml": b"player",
            "crates/pinch64-slint/Cargo.toml": b"slint",
            "third_party/parallel-rdp-standalone/input": b"renderer",
            "third_party/rfd-0.18.0/src/lib.rs": b"patched dialog",
            "vendor/log-1/lib.rs": b"crate",
        }
        self.pack()

    def pack(self):
        write_archive(self.source, [
            (f"pinch64-{A[:12]}/{path}", data) for path, data in sorted(self.entries.items())
        ])

    def write_record(self, path, record):
        data = json.dumps(record).encode()
        if path in self.symbols.values():
            write_archive(path, [("SYMBOLS.json", data), ("key/core.debug", path.name.encode())])
        else:
            write_archive(path, [("MANIFEST.json", data), ("payload", path.name.encode())])

    def assemble(self):
        return release.assemble(A, TAG, self.out, self.inputs, CHANGES)

    def test_only_the_nine_public_files_and_notes_are_staged(self):
        published = self.assemble()
        folder = self.out / "release"
        self.assertEqual(list(self.out.iterdir()), [folder])
        self.assertEqual(published, [folder / name for name in PUBLIC])
        self.assertCountEqual(folder.iterdir(), [*published, folder / "NOTES.md"])
        inputs = [self.players["windows"], self.players["linux"],
                  self.cores["windows"], self.cores["linux"], self.source, self.image]
        for path, original in zip(published, inputs):
            self.assertEqual(path.read_bytes(), original.read_bytes())
        self.assertEqual(published[-1].read_text().splitlines(), [
            f"{hashlib.sha256(path.read_bytes()).hexdigest()}  {path.name}" for path in published[:-1]
        ])
        text = (folder / "NOTES.md").read_text(encoding="utf-8")
        self.assertIn(f"/commit/{A}", text)
        self.assertIn(f"/blob/{A}/tools/package/PLAYER.md", text)
        self.assertIn(f"/blob/{A}/tools/package/PLAYER.md#if-windows-warns-you", text)
        self.assertIn("\n## If Windows warns you\n",
                      (Path(__file__).parent / "PLAYER.md").read_text(encoding="utf-8"))
        self.assertIn("Get Pinch64", text)
        for name in PUBLIC:
            self.assertIn(f"[`{name}`](https://github.com/boburning/pinch64/releases/download/{TAG}/{name})", text)
        for detail in ("Slint 1.19.1", "GPL-3.0-only", "GPL-3.0-or-later", "SOURCE.md",
                       "pinch64.exe", "./bin/pinch64", "--profile", "chmod +x", "FUSE"):
            self.assertIn(detail, text)
        for obsolete in ("Qt", "ICU", "qt-sources", "Pinch64 package:"):
            self.assertNotIn(obsolete, text)
        # Public checksums cover the eight uploaded payloads, never old
        # component names that are now nested in the runtime-source bundle.
        self.assertEqual(len(published), 9)
        for name in RUNTIME_SOURCES:
            self.assertNotIn(name, published[-1].read_text())
            self.assertNotIn(f"/download/{TAG}/{name}", text)
        with tarfile.open(published[-3]) as bundle:
            root = "Pinch64-0.1.0-preview.4-AppImage-runtime-source/"
            for original in self.sources:
                self.assertEqual(bundle.extractfile(root + original.name).read(), original.read_bytes())
            self.assertEqual(bundle.extractfile(root + "type2-runtime.commit").read().decode().strip(),
                             "fedfad51acc2860b2916a1eef32ba4a500ff31ef")
            self.assertEqual(bundle.extractfile(root + "aports.commit").read().decode().strip(),
                             "5245849e14d213abe18d589b4b80d65793327940")

    def test_download_hierarchy_and_changes_are_version_bound(self):
        self.assemble()
        text = (self.out / "release/NOTES.md").read_text()
        self.assertLess(text.index("**Before upgrading:**"), text.index("### What changed"))
        self.assertLess(text.index("### What changed"), text.index("### Get Pinch64"))
        primary = text.split("| To play on | Download |", 1)[1].split("\n\n", 1)[0]
        self.assertEqual(primary.count("/releases/download/"), 2)
        self.assertIn("Find the player and Linux fallback more easily.", text)
        self.assertIn(f"/compare/{B}...{A}", text)
        self.assertIn("Linux without FUSE", text)
        self.assertIn("### Using RetroArch", text)
        self.assertLess(text.index("### Source and download verification"), text.index("<details>"))
        self.assertNotIn("/latest", text)
        self.assertNotIn("/blob/main/", text)

    def test_runtime_bundle_is_reproducible_and_keeps_the_verified_source_bytes(self):
        first = self.assemble()
        self.out = self.out.parent / "second"
        second = self.assemble()
        self.assertEqual(first[-3].read_bytes(), second[-3].read_bytes())
        release.appimage.check_source_bundle(first[-3], {path.name: path for path in self.sources}, TAG, A)

    def test_stale_output_is_not_reused_for_a_different_asset_inventory(self):
        (self.out / "release").mkdir(parents=True)
        stale = self.out / "release/old-source.tar.gz"
        stale.write_bytes(b"previous attempt")
        with self.assertRaises(FileExistsError):
            self.assemble()
        self.assertEqual(list(stale.parent.iterdir()), [stale])

    def test_changes_must_describe_this_exact_release_before_staging(self):
        for changes in ({**CHANGES, "commit": B}, {**CHANGES, "tag": "v0.1.0-preview.3"}):
            with self.assertRaisesRegex(release.Failure, "release changes"):
                release.assemble(A, TAG, self.out, self.inputs, changes)
        self.assertFalse(self.out.exists())

    def test_the_symbols_merge_into_one_reproducible_archive(self):
        first = self.assemble()
        self.out = self.out.parent / "second"
        second = self.assemble()
        self.assertEqual(first[-2].read_bytes(), second[-2].read_bytes())
        with zipfile.ZipFile(first[-2]) as merged:
            self.assertEqual(merged.namelist(), [
                "linux-x64/SYMBOLS.json", "linux-x64/key/core.debug",
                "windows-x64/SYMBOLS.json", "windows-x64/key/core.debug",
            ])
            for host, path in self.symbols.items():
                self.assertEqual(json.loads(merged.read(f"{host}-x64/SYMBOLS.json")), self.records[path])
                debug = f"{host}-x64/key/core.debug"
                self.assertEqual(merged.read(debug), path.name.encode())
                self.assertEqual(merged.getinfo(debug).date_time, STAMP)

    def test_the_command_line_prints_only_release_asset_paths(self):
        out = subprocess.run(
            [sys.executable, "-I", "-B", release.__file__, "assemble",
             "--commit", A, "--tag", TAG, "--changes", self.changes, "--out", self.out, *self.inputs],
            check=True, capture_output=True, text=True,
        ).stdout.splitlines()
        self.assertEqual(out, ["release/" + name for name in PUBLIC])

    def test_the_source_must_come_from_the_linux_core_job(self):
        with self.assertRaisesRegex(release.Failure, "missing release assets: .*linux-x86_64.zip"):
            release.assemble(A, TAG, self.out, self.inputs[2:] + self.inputs[:2], CHANGES)
        self.source.unlink()
        with self.assertRaisesRegex(release.Failure, "missing release assets: .*source.tar.gz"):
            self.assemble()

    def test_the_source_must_match_both_commits(self):
        for commit, renderer in ((A[:12] + "c" * 28, B), (A, A), (B, A)):
            self.write_source(commit, renderer)
            with self.assertRaisesRegex(release.Failure, "SOURCE.md"):
                self.assemble()

    def test_valid_note_does_not_cover_missing_or_replaced_build_inputs(self):
        for name in ("vendor/log-1/lib.rs", "third_party/parallel-rdp-standalone/input",
                     "Cargo.lock", "crates/pinch64-player/Cargo.toml"):
            with self.subTest(name):
                saved = self.entries.pop(name)
                self.pack()
                with self.assertRaisesRegex(release.Failure, "missing source inputs"):
                    self.assemble()
                self.entries[name] = b"changed"
                self.pack()
                with self.assertRaisesRegex(release.Failure, "offline rebuild"):
                    self.assemble()
                self.entries[name] = saved

    def test_player_receipts_bind_the_patched_crate_as_well_as_vendor(self):
        self.entries["third_party/rfd-0.18.0/src/lib.rs"] = b"changed"
        self.pack()
        with self.assertRaisesRegex(release.Failure, "offline rebuild"):
            self.assemble()

    def test_duplicate_source_names_cannot_hide_a_replacement(self):
        root = f"pinch64-{A[:12]}"
        write_archive(self.source, [(f"{root}/Cargo.lock", value)
                                    for value in (b"lock", b"replacement")])
        with self.assertRaisesRegex(release.Failure, "unexpected source entry"):
            self.assemble()

    def test_both_player_archives_need_their_own_rebuild_receipt(self):
        for path in self.players.values():
            receipt = path.with_name(path.name + ".source-sha256")
            saved = receipt.read_bytes()
            receipt.unlink()
            with self.assertRaisesRegex(release.Failure, "offline rebuild"):
                self.assemble()
            receipt.write_bytes(saved)
            self.write_record(path, {**self.records[path], "new": True})
            with self.assertRaisesRegex(release.Failure, "offline rebuild"):
                self.assemble()
            self.write_record(path, self.records[path])

    def test_image_and_all_six_sources_must_travel_with_the_verified_player(self):
        for path in [self.image, *self.sources, self.image_receipt]:
            with self.subTest(path=path.name):
                other = path.rename(self.inputs[2] / path.name)
                with self.assertRaisesRegex(release.Failure, "AppImage"):
                    self.assemble()
                path.write_bytes(b"changed after the build")
                with self.assertRaisesRegex(release.Failure, "AppImage"):
                    self.assemble()
                other.replace(path)
        self.assertFalse(self.out.exists())

    def test_image_must_come_from_the_exact_linux_player_archive(self):
        proof = {**self.proof, "player": hashlib.sha256(b"other archive").hexdigest()}
        self.image_receipt.write_bytes((json.dumps(proof, sort_keys=True) + "\n").encode())
        with self.assertRaisesRegex(release.Failure, "AppImage"):
            self.assemble()
        self.assertFalse(self.out.exists())

    def test_missing_players_cores_or_symbols_stop_assembly(self):
        for path in self.records:
            with self.subTest(path=path.name):
                path.unlink()
                with self.assertRaisesRegex(release.Failure, "missing release assets"):
                    self.assemble()
                self.write_record(path, self.records[path])

    def test_records_bind_the_full_commit_and_target_even_when_filenames_match(self):
        for path, record in self.records.items():
            for changes in ({"commit": A[:12] + "c" * 28}, {"commit": None}, {"target": "other"}):
                with self.subTest(path=path.name, changes=changes):
                    self.write_record(path, {**record, **changes})
                    with self.assertRaisesRegex(release.Failure, "commit .* and target"):
                        self.assemble()
            self.write_record(path, record)
        self.assertFalse(self.out.exists())

    def test_player_manifest_must_be_present_and_unambiguous(self):
        for path in self.players.values():
            write_archive(path, [("bin/MANIFEST.json", b"{}")])
            with self.assertRaisesRegex(release.Failure, "exactly one MANIFEST.json"):
                self.assemble()
            write_archive(path, [("MANIFEST.json", b"malformed")])
            with self.assertRaisesRegex(release.Failure, "invalid MANIFEST.json"):
                self.assemble()
            self.write_record(path, self.records[path])
        path = self.players["linux"]
        write_archive(path, [("MANIFEST.json", json.dumps(self.records[path]).encode())] * 2)
        with self.assertRaisesRegex(release.Failure, "exactly one MANIFEST.json"):
            self.assemble()

    def test_checks_the_manifests_before_copying_anything(self):
        for path, changes, error in (
            (self.players["linux"], {"format": "unsupported"}, "format"),
            (self.players["windows"], {"license": "GPL-3.0-or-later"}, "player license"),
            (self.players["linux"], {"slint": "1.19.2"}, "different Slint versions"),
            (self.players["windows"], {"slint": None}, "valid Slint version"),
            (self.players["windows"], {"missing_license_texts": ["slint"]}, "license texts"),
            (self.players["linux"], {"profile_guided": None}, "profile-guided"),
            (self.cores["windows"], {"profile_guided": None}, "profile-guided"),
            (self.players["windows"], {"profile_guided": {"inputs": []}}, "profile-guided"),
            (self.players["linux"], {"profile_guided": {"inputs": ["cpu.z64"],
                                                     "profile_text_sha256": "A" * 64}}, "profile-guided"),
            (self.players["windows"], {"profile_guided": {"profile_text_sha256": "a" * 64}},
             "profile-guided"),
            (self.cores["linux"], {"parallel_rdp_export": "c" * 40}, "renderer commit"),
            (self.symbols["windows"], {"build_id": "another"}, "match its core"),
        ):
            with self.subTest(path=path.name, changes=changes):
                self.write_record(path, {**self.records[path], **changes})
                with self.assertRaisesRegex(release.Failure, error):
                    self.assemble()
                self.write_record(path, self.records[path])
        self.assertFalse(self.out.exists())

    def test_requires_a_full_revision_and_preview_tag(self):
        for commit, tag in ((A[:12], TAG), (A, "v0.1.0")):
            with self.assertRaises(release.Failure):
                release.assemble(commit, tag, self.out, self.inputs, CHANGES)


class ReleaseWorkflow(unittest.TestCase):
    def test_the_two_players_feed_the_same_preview_as_the_cores(self):
        workflow = (release.ROOT / ".github/workflows/release.yml").read_text(encoding="utf-8")
        planning = workflow.split("\n  plan:\n")[1].split("\n  reserve:\n")[0]
        self.assertIn('git show "$commit:tools/package/release.py" > "$RUNNER_TEMP/selected-release.py"', planning)
        self.assertIn('--release-tools "$RUNNER_TEMP/selected-release.py"', planning)
        self.assertIn('if [[ $reason == release-tools ]]', planning)
        self.assertIn('no packages were built', planning)
        for job, filename in (("player-linux", "player.yml"), ("player-windows", "windows-player.yml")):
            block = workflow.split(f"\n  {job}:\n")[1].split("\n\n")[0]
            self.assertIn("if: needs.plan.outputs.build == 'true'", block)
            self.assertIn(f"uses: ./.github/workflows/{filename}", block)
            self.assertIn("commit: ${{ needs.plan.outputs.commit }}", block)
            self.assertIn(f"artifact: release-{job}", block)
            player = (release.ROOT / ".github/workflows" / filename).read_text(encoding="utf-8")
            self.assertIn(".source-sha256", player)
            if job == "player-linux":
                self.assertIn("appimage.py pack --verify", player)
                self.assertIn("pinch64-player-*.AppImage.inputs.json", player)
                self.assertIn("appimage.py published", player)
            else:
                # Only a pull request may skip the profile and the rebuild, never a release.
                self.assertIn("CANDIDATE: ${{ github.event_name != 'pull_request' }}", player)
                self.assertIn("RELEASE_CHECKS: ${{ env.CANDIDATE == 'true' && '--source --verify --pgo' || '' }}", player)
                self.assertEqual(re.findall(r"player\.py (--revision .*) --out", player),
                                 ['--revision "%COMMIT%" --tests %RELEASE_CHECKS%'])
                notice = player.split("- name: Report a failed candidate\n")[1]
                self.assertIn("if: (failure() || cancelled()) && env.CANDIDATE == 'true'", notice)
                self.assertIn("::error title=", notice)
        linux = workflow.split("\n  linux:\n")[1].split("\n  windows:\n")[0]
        self.assertIn("--source --verify --pgo", linux)
        windows = (release.ROOT / ".github/workflows/windows-libretro.yml").read_text(encoding="utf-8")
        self.assertIn("PROFILE: ${{ github.event_name != 'pull_request' && '--pgo' || '' }}", windows)
        self.assertEqual(windows.count("--source --verify %PROFILE%"), 2)
        publish = workflow.split("\n  publish:\n")[1]
        self.assertIn("needs: [plan, reserve, linux, windows, player-linux, player-windows]", publish)
        self.assertIn('ref: ${{ needs.plan.outputs.commit }}', publish)
        self.assertIn('--out "$RUNNER_TEMP/release" "$RUNNER_TEMP/built/release-linux"', publish)
        for job in ("player-linux", "windows", "player-windows"):
            self.assertIn(f'"$RUNNER_TEMP/built/release-{job}"', publish)
        self.assertIn('release.py inventory --tag "$TAG"', publish)
        self.assertIn('diff -u "$RUNNER_TEMP/expected-assets.txt" "$RUNNER_TEMP/publish-assets.txt"', publish)
        self.assertIn('release.py changes --commit "$COMMIT" --tag "$TAG"', publish)
        self.assertIn('--changes "$RUNNER_TEMP/changes.json"', publish)
        self.assertIn("sha256sum -c SHA256SUMS", publish)
        self.assertIn("labels=release-blocker", publish)
        self.assertIn("--verify-tag", publish)
        self.assertEqual(publish.count("gh release create "), 1)
        self.assertNotIn("gh release edit", publish)
        self.assertNotIn("qt-sources", workflow)

    def test_the_tag_is_created_before_the_builds(self):
        workflow = (release.ROOT / ".github/workflows/release.yml").read_text(encoding="utf-8")
        reserve = workflow.split("\n  reserve:\n")[1].split("\n  linux:\n")[0]
        create = 'gh api "repos/$REPOSITORY/git/refs" -f ref="refs/tags/$TAG" -f sha="$COMMIT"'
        self.assertIn(create, reserve)
        self.assertIn("if: github.event_name != 'push'", reserve)
        self.assertIn("if: needs.plan.outputs.build == 'true'", reserve)
        self.assertIn("contents: write", reserve)
        attempt = 'if [[ $PLAN_ATTEMPT != "$GITHUB_RUN_ATTEMPT" ]]'
        self.assertLess(reserve.index(attempt), reserve.index(create))
        self.assertEqual(workflow.count(create), 1)
        for job in ("linux", "windows", "player-linux", "player-windows"):
            block = workflow.split(f"\n  {job}:\n")[1].split("\n\n")[0]
            self.assertIn("needs: [plan, reserve]", block)
        before, after = workflow.split("\n  publish:\n")[1].split("gh release create ")
        for part in (before, after):
            self.assertIn('if [[ $tagged != "$COMMIT" ]]', part)


if __name__ == "__main__":
    unittest.main()
