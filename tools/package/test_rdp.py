# SPDX-License-Identifier: GPL-3.0-or-later
"""Driver package selection and Cargo output checks, without a Vulkan device."""

import json
import unittest
from pathlib import Path
from unittest.mock import patch

import rdp


class DriverPackage(unittest.TestCase):
    def test_exact_selection_is_bounded_and_unique(self):
        cases = rdp.selection(rdp.player.REPO)
        self.assertEqual(len(cases), 10)
        self.assertEqual({case["binary"] for case in cases}, {
            "texture", "blend_depth", "coverage", "guest_submission", "vi_scanout", "vi_filters",
        })
        for case in cases:
            src = rdp.player.REPO / f"crates/pinch64-rdp/tests/{case['binary']}.rs"
            self.assertIn(f"fn {case['test']}()", src.read_text(encoding="utf-8"))
        for invalid in ([], cases + cases, [dict(cases[0], binary="../other")]):
            with patch.object(Path, "read_bytes", return_value=json.dumps(invalid).encode()):
                with self.assertRaises(rdp.Failure):
                    rdp.selection(rdp.player.REPO)

    def test_ignore_and_missing_are_errors(self):
        fixtures = [{"binary": "texture", "test": "tile"}]
        for listed, ignored in [("", ""), ("tile: test\n", "tile: test\n"),
                                ("tile_other: test\n", ""), ("tile: test\ntile: test\n", "")]:
            with patch.object(rdp, "run", side_effect=[listed, ignored]):
                with self.assertRaises(rdp.Failure):
                    rdp.check_fixtures(Path("stage"), fixtures)
        with patch.object(rdp, "run", side_effect=["tile: test\n", ""]):
            rdp.check_fixtures(Path("stage"), fixtures)

    def test_only_named_test_artifacts_with_both_source_digests(self):
        build = json.dumps({
            "reason": "build-script-executed",
            "env": [["PINCH64_RDP_SOURCE", "a" * 64], ["PINCH64_RDP_SHADER_BANK", "b" * 64]],
        })
        test = json.dumps({
            "reason": "compiler-artifact", "executable": "/tmp/build/hash/texture-hash",
            "target": {"kind": ["test"], "name": "texture"}, "profile": {"test": True},
        })
        output = f"{build}\n{test}"
        files, _ = rdp.artifacts(output, "test", {"texture"})
        self.assertEqual(files["texture"].name, "texture-hash")
        for invalid in (test, build, output + "\n" + test, output.replace("texture", "coverage"),
                        output.replace('["test"]', '["example"]')):
            with self.assertRaises(rdp.Failure):
                rdp.artifacts(invalid, "test", {"texture"})
