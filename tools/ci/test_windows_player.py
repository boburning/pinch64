# SPDX-License-Identifier: GPL-3.0-or-later
"""Windows selection and completion checks without a Windows host."""

import contextlib
import io
import os
import re
import subprocess
import sys
import tempfile
import textwrap
import unittest
from pathlib import Path
from unittest.mock import patch

import windows_player as windows

ROOT = Path(__file__).resolve().parents[2]
UI = "crates/pinch64-slint/ui/app-window.slint"
HOST = "crates/pinch64-host/src/storage.rs"


def workflow(job):
    return (ROOT / f".github/workflows/windows-{job}.yml").read_text(encoding="utf-8")


def step(job, name):
    section = workflow(job).split(f"name: {name}\n")[1]
    return textwrap.dedent(section.split("run: |\n")[1].split("\n      - name:")[0])


def changed(*names):
    return b"".join(b":100644 100644 1111111 2222222 M\0" + path.encode() + b"\0" for path in names)


def bash(script, **kwargs):
    return subprocess.run(["bash", "-eo", "pipefail", "-c", script], capture_output=True,
                          env=dict(os.environ, **kwargs))


class WindowsChecks(unittest.TestCase):
    def test_endpoints_and_shared_inputs(self):
        docs = changed("docs/DEVELOPMENT.md", "tools/site/build.py", "site/catalog/a.dat")
        self.assertEqual(windows.select(docs), ("none", "none"))
        for name in (UI, "crates/pinch64-slint/src/awake/windows.rs", "crates/pinch64-player/src/player.rs",
                     "crates/pinch64-sdl/src/recent.rs", "crates/pinch64-room/src/ledger.rs"):
            self.assertEqual(windows.select(docs + changed(name)), ("development", "none"), name)
        for name in (HOST, "crates/pinch64-core/src/vi.rs", "crates/pinch64-native/src/rsp.rs",
                     "crates/pinch64-headless/src/run/cpu_interval.rs",
                     "crates/pinch64-headless/tests/cartridge_run/route.rs",
                     "tools/bench/map_build.py", "tools/bench/map_share.py", "tools/bench/route_compare.py",
                     "crates/pinch64-desktop/tests/control.rs", "crates/pinch64-desktop/src/main.rs",
                     "crates/pinch64-libretro/src/frontend/save_file.rs", "crates/pinch64-libretro/src/sys.rs"):
            self.assertEqual(windows.select(docs + changed(name)), ("none", "session"), name)
        for name in ("crates/pinch64-sdl/src/sound.rs", "crates/pinch64-desktop/tests/support/mod.rs",
                     "crates/pinch64-headless/tests/fixtures/libdragon-overlay/overlay.z64",
                     "crates/pinch64-headless/tests/fixtures/libdragon-overlay/patched.bps",
                     "crates/pinch64-headless/tests/fixtures/libdragon-overlay/flips.bps",
                     "crates/pinch64-headless/tests/fixtures/libdragon-crash/crash.z64"):
            self.assertEqual(windows.select(changed(name)), ("development", "session"), name)
        self.assertEqual(windows.select(changed("tools/quic-trial/Cargo.toml", "tools/quic-trial/Cargo.lock")),
                         ("none", "none"))
        # The rendered-only route tools and offline code report have no session consumer.
        self.assertEqual(windows.select(changed("crates/pinch64-headless/src/run/room.rs",
                                                "tools/bench/code_origin.py", "tools/bench/route_audio.py")),
                         ("none", "none"))
        self.assertEqual(windows.select(changed(UI, "tools/bench/route_compare.py")), ("development", "session"))

    def test_complete_diff_including_workspace_manifests_and_native_brand(self):
        many = changed(*(f"docs/{index}.md" for index in range(310)))
        self.assertEqual(windows.select(many + changed(UI, HOST)), ("development", "session"))
        # #1826, #1979 and #1985 must keep the full profile, even when
        # a package version is unchanged or a feature is Linux-only.
        slint = "crates/pinch64-slint/Cargo.toml"
        for name in (slint, "Cargo.lock", "rust-toolchain.toml", "Cargo.toml", "crates/pinch64-room/Cargo.toml",
                     "crates/pinch64-slint/build.rs", "crates/pinch64-slint/build/icon.rc",
                     "crates/pinch64-slint/ui/brand/pinch64-256.png", "crates/pinch64-headless/src/run.rs",
                     ".gitmodules", ".gitattributes", "COPYING.md", "crates/pinch64-rdp/generated/slangmosh.hpp",
                     "crates/pinch64-core/tests/fixtures/libdragon-ipl3-compat.z64",
                     "crates/pinch64-core/src/rsp_divider.rs", "unknown"):
            self.assertEqual(windows.select(many + changed(name, UI)), ("qualification", "session"), name)
        self.assertEqual(windows.select(changed(slint, "Cargo.lock", UI)), ("qualification", "session"))
        # The ZIP verifier imports appimage even on Windows.
        for name in ("tools/package/check_player.py", "tools/package/appimage.py",
                     "tools/package/package_inputs.py", "tools/bench/roms.py"):
            self.assertEqual(windows.select(changed(name)), ("qualification", "none"), name)
            self.assertEqual(windows.select(changed(UI, name)), ("qualification", "none"))
            self.assertEqual(windows.select(changed(name, HOST)), ("qualification", "session"))

    def test_pilot_is_paired_and_uses_the_production_development_command(self):
        for path in (".github/workflows/windows-player.yml", ".github/workflows/windows-session.yml",
                     "tools/ci/windows_player.py", "tools/package/player.py", "tools/ci/windows_development.cmd",
                     "tools/ci/windows_installed.ps1", "tools/ci/windows_shortcut.ps1"):
            self.assertEqual(windows.select(changed("Cargo.lock", path, UI)), ("qualification", "pilot"))
        for job in ("session", "player"):
            self.assertIn(r"call tools\ci\windows_development.cmd", workflow(job))
            for script in ("windows_installed.ps1", "windows_shortcut.ps1"):
                self.assertIn(r"\tools\ci" + "\\" + script, workflow(job))
                self.assertIn("tools/ci/" + script, workflow("player"))
        helper = (ROOT / "tools/ci/windows_development.cmd").read_text(encoding="utf-8")
        self.assertIn("player.py --revision HEAD --tests --out", helper)
        self.assertIn("--tests --source --verify --pgo", workflow("player"))

    def test_uncertainty_deletions_types_and_submodules_expand_both(self):
        for raw in (b"", changed(UI)[:-1], b":100644 100644 aaa bbb R100\0old\0docs/x.md\0"):
            self.assertEqual(windows.select(raw), ("qualification", "pilot"))
        for raw in (b":100644 000000 aaa 000 D\0docs/x.md\0" + changed(UI),
                    changed(UI) + b":100644 120000 aaa bbb T\0README.md\0",
                    b":160000 160000 aaa bbb M\0third_party/parallel-rdp-standalone\0",
                    b":100644 100644 aaa bbb M\0docs/\xff.md\0"):
            self.assertEqual(windows.select(raw), ("qualification", "session"))
        with patch.object(windows.subprocess, "run", side_effect=OSError()), contextlib.redirect_stderr(io.StringIO()):
            self.assertEqual(windows.selection(), ("qualification", "pilot"))

    def test_only_the_expected_merge_can_run_the_accepted_selector(self):
        stub = r"""
python() { "$PYTHON" "$@"; }
git() {
  case "$*" in
    "rev-parse HEAD") echo "$CHECKOUT" ;;
    "rev-list --parents -1 HEAD") echo "$PARENTS" ;;
    "cat-file blob base:tools/ci/windows_player.py") [[ -n "$POLICY" ]] && echo "$POLICY" ;;
    *) return 1 ;;
  esac
}
"""
        env = dict(PYTHON=sys.executable, GITHUB_EVENT_NAME="pull_request", GITHUB_BASE_REF="main",
                   GITHUB_SHA="merge", CHECKOUT="merge", COMMIT="", ARTIFACT="", BASE="base",
                   PR_HEAD="pr", PARENTS="merge base pr",
                   POLICY="import sys; print({'player':'development','session':'none'}[sys.argv[1]])")
        for override, player, session in (
            ({}, "development", "none"), ({"POLICY": ""}, "qualification", "pilot"),
            ({"POLICY": "print('invalid')"}, None, None), ({"POLICY": "print('')"}, None, None),
            ({"CHECKOUT": "elsewhere"}, None, None), ({"GITHUB_BASE_REF": "other"}, "qualification", "pilot"),
            ({"PARENTS": "merge base"}, "qualification", "pilot"),
            ({"PARENTS": "merge pr base"}, "qualification", "pilot"),
            ({"GITHUB_EVENT_NAME": "workflow_dispatch"}, "qualification", "session"),
            ({"GITHUB_EVENT_NAME": "push"}, "qualification", "session"),
            ({"COMMIT": "source", "ARTIFACT": "release", "CHECKOUT": "source"}, "qualification", None),
        ):
            for job, expected in (("player", player), ("session", session)):
                with self.subTest(job=job, override=override), tempfile.TemporaryDirectory() as tmp:
                    output = Path(tmp) / "outputs"
                    script = stub + step(job, f"Select Windows {job} verification")
                    result = bash(script, **(env | override), RUNNER_TEMP=tmp, GITHUB_OUTPUT=str(output))
                    if expected is None:
                        self.assertNotEqual(result.returncode, 0)
                    else:
                        self.assertEqual(result.returncode, 0, result.stderr)
                        self.assertEqual(output.read_text().strip(), f"mode={expected}")

    def test_completion_checks_every_selected_step(self):
        for job in ("player", "session"):
            body = workflow(job)
            for ident in re.findall(r"^        id: (\w+)$", body, re.M):
                if ident != "scope":
                    self.assertIn(f"steps.{ident}.outcome", body.split("name: Require selected")[1])
        gate = step("player", "Require selected Windows checks")
        for event, mode, common, deep, development, passes in (
            ("pull_request", "none", "skipped:skipped:skipped:skipped", "skipped:skipped", "skipped", True),
            ("pull_request", "development", "success:success:success:success", "skipped:skipped", "success", True),
            ("pull_request", "qualification", "success:success:success:success", "success:success", "skipped", True),
            ("pull_request", "", "success:success:success:success", "success:success", "skipped", False),
            ("pull_request", "development", "success:success:skipped:success", "skipped:skipped", "success", False),
            ("pull_request", "qualification", "success:success:success:success", "success:cancelled", "skipped", False),
            ("pull_request", "development", "success:success:success:skipped", "skipped:skipped", "success", False),
            ("push", "development", "success:success:success:success", "skipped:skipped", "success", False),
            ("schedule", "qualification", "success:success:success:success", "success:success", "skipped", True),
        ):
            result = bash(gate, GITHUB_EVENT_NAME=event, MODE=mode, COMMON=common, DEEP=deep, DEVELOPMENT=development)
            self.assertEqual(result.returncode, 0 if passes else 1)
        gate = step("session", "Require selected Windows session checks")
        for event, mode, session, pilot, passes in (
            ("pull_request", "none", "incomplete", "skipped:skipped:skipped", True),
            ("pull_request", "session", "passed", "skipped:skipped:skipped", True),
            ("pull_request", "pilot", "passed", "success:success:success", True),
            ("pull_request", "pilot", "passed", "success:skipped:success", False),
            ("pull_request", "pilot", "passed", "success:success:skipped", False),
            ("pull_request", "pilot", "incomplete", "success:success:success", False),
            ("pull_request", "session", "incomplete", "skipped:skipped:skipped", False),
            ("workflow_dispatch", "session", "passed", "skipped:skipped:skipped", True),
            ("workflow_dispatch", "pilot", "passed", "success:success:success", False),
        ):
            result = bash(gate, GITHUB_EVENT_NAME=event, MODE=mode, SESSION=session, PILOT=pilot)
            self.assertEqual(result.returncode, 0 if passes else 1)


if __name__ == "__main__":
    unittest.main()
