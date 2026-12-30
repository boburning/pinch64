# SPDX-License-Identifier: GPL-3.0-or-later
"""PR workflow discovery must not silently lose a path or a platform gate."""

from pathlib import Path
import re
import tempfile
import unittest
from unittest.mock import Mock

import pr_workflows as pr


class Workflows(unittest.TestCase):
    def test_complete_diff_includes_old_names_and_final_page(self):
        api = Mock()
        rows = [dict(filename=f"docs/{i}.md", status="added") for i in range(300)]
        last = dict(filename="lib.txt", previous_filename="tools/package/player.py", status="renamed")
        api.get.side_effect = [rows[:100], rows[100:200], rows[200:], [last]]
        names = pr.changed_paths(api, 5, 301)
        self.assertEqual(len(names), 302)
        self.assertIn(last["previous_filename"], names)
        self.assertIn(last["filename"], names)
        api.get.assert_called_with("pulls/5/files?per_page=100&page=4")

    def test_missing_or_duplicate_paths_cannot_decide_the_scope(self):
        row = dict(filename="README.md", status="modified")
        for count, rows in [(1, []), (0, []), (3001, []), (True, [row]),
                            (2, [row, row]), (1, [dict(row, status="renamed")])]:
            with self.subTest(count=count, rows=rows), self.assertRaises((RuntimeError, KeyError)):
                api = Mock()
                api.get.return_value = rows
                pr.changed_paths(api, 5, count)

    def test_workflow_is_authoritative_for_patterns_and_budget(self):
        with tempfile.TemporaryDirectory() as tmp:
            folder = Path(tmp)
            path = folder / "platform.yml"
            trigger = '''on:
  push:
    paths:
      - "main-only"
  pull_request:
    paths:
      - "tools/package/*.py"
  # An outdented comment does not end the list.
      - "crates/*/Cargo.toml"
# Nor does one without indentation.
      - "third_party/**"
      - ".gitmodules"
  workflow_dispatch:
jobs:
  verify:
    timeout-minutes: 90
'''
            path.write_text(trigger)
            for name in ("tools/package/player.py", "crates/example/Cargo.toml",
                         "third_party/sub/module", ".gitmodules"):
                self.assertEqual(pr.selected([name], folder), {".github/workflows/platform.yml": 90})
            self.assertEqual(pr.selected(["main-only", "tools/package/sub/tool.py",
                                          "tools/package/playerXpy", "third_party-name"], folder), {})
            for invalid in (trigger.replace("paths:", "paths-ignore:"),
                            trigger.replace("third_party/**", "!third_party/private"),
                            trigger.replace("90", "unknown")):
                path.write_text(invalid)
                with self.assertRaises(RuntimeError):
                    pr.selected([".gitmodules"], folder)

    def test_expected_commands_follow_the_checked_in_workflow(self):
        with tempfile.TemporaryDirectory() as tmp:
            folder = Path(tmp)
            path = folder / "platform.yml"
            trigger = """jobs:
  stage:
    steps:
      - name: Exercise the guest
        run: tests
      - name: X11 controls
        if: env.CANDIDATE != 'true'
        run: controls
      - name: Compare artifacts
        if: env.CANDIDATE == 'true'
        run: compare
"""
            path.write_text(trigger)
            self.assertEqual(pr.commands(".github/workflows/platform.yml", folder),
                             {"Exercise the guest", "X11 controls"})
            path.write_text("jobs: {}")
            with self.assertRaises(RuntimeError):
                pr.commands(".github/workflows/platform.yml", folder)
            with self.assertRaises(RuntimeError):
                pr.commands(".github/workflows/../../platform.yml", folder)

    def test_windows_session_is_additive_and_keeps_candidate_qualification(self):
        session = ".github/workflows/windows-session.yml"
        service = ".github/workflows/windows-service.yml"
        player = ".github/workflows/windows-player.yml"
        for name in ("crates/pinch64-host/src/storage.rs", "crates/pinch64-desktop/src/cartridge.rs",
                     "crates/pinch64-player/src/progress.rs"):
            with self.subTest(name=name):
                selected = pr.selected([name])
                self.assertEqual(selected[session], 30)
                self.assertEqual(selected[service], 30)
                self.assertNotIn(player, selected)
        for name in (session, service):
            with self.subTest(name=name):
                selected = pr.selected([name])
                self.assertEqual((selected[session], selected[service]), (30, 30))
                self.assertNotIn(player, selected)
        self.assertNotIn(session, pr.selected(["site/style.css", "crates/pinch64-slint/ui/gamepad-panel.slint"]))
        # A storage change with a manifest exercises both routes.
        mixed = pr.selected(["crates/pinch64-host/src/storage.rs", "crates/pinch64-slint/Cargo.toml"])
        self.assertTrue({session, player} <= mixed.keys())
        self.assertIn("Exercise SDL control, cartridge replay and save recovery", pr.commands(session))
        self.assertIn("Check standalone controllers, saves and recovery without Slint", pr.commands(service))

    def test_windows_service_runs_whenever_the_session_does(self):
        paths = []
        for name in ("windows-session.yml", "windows-service.yml"):
            paths.append(re.findall(r'^      - "(.*)"$', (pr.WORKFLOWS / name).read_text(), re.M))
        self.assertTrue(paths[0])
        self.assertEqual(*paths)

    def test_windows_player_pr_check_requires_every_step_but_the_profile(self):
        path = ".github/workflows/windows-player.yml"
        self.assertEqual(pr.commands(path), {
            "Install the pinned Rust toolchain",
            "Fetch locked crates for the source archive",
            "Test the controls and rebuild the Windows player from offline source",
            "Verify the archive and open and close Home outside the build tree",
            "Verify that a wrong shortcut is explained in a window",
        })

    def test_live_player_triggers_include_package_checks(self):
        selected = pr.selected(["tools/package/check_player.py"])
        self.assertIn(".github/workflows/ci.yml", selected)
        self.assertIn(".github/workflows/windows-player.yml", selected)
        self.assertIn(".github/workflows/windows-libretro.yml", selected)
        self.assertIn(".github/workflows/player.yml", selected)
        for path in pr.selected(["tools/package/check_player.py", ".github/workflows/windows-session.yml"]):
            if path != ".github/workflows/ci.yml":
                with self.subTest(path=path):
                    self.assertTrue(pr.commands(path))
