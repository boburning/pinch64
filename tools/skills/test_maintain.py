# SPDX-License-Identifier: GPL-3.0-or-later
"""Failure-path checks for the skill drift/provenance gate and its scoped writer."""
import importlib.util
import json
from pathlib import Path
import tempfile
import unittest

spec = importlib.util.spec_from_file_location("maintain", Path(__file__).with_name("maintain.py"))
module = importlib.util.module_from_spec(spec)
spec.loader.exec_module(module)


class SkillGateTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        self.source = self.root / ".agents/skills/example/SKILL.md"
        self.source.parent.mkdir(parents=True)
        self.source.write_text('---\nname: example\ndescription: "A focused example."\n---\n\n# Example\n\nObserve the case.\n')
        self.record = self.root / "tools/skills/provenance.json"
        self.record.parent.mkdir(parents=True)
        self.record.write_text('{"version":1,"adaptations":[]}')

    def test_missing_drift_and_idempotent_refresh(self):
        with self.assertRaisesRegex(ValueError, "drift"):
            module.maintain(self.root)
        self.assertEqual(module.maintain(self.root, True), (1, 1))
        self.assertEqual(module.maintain(self.root), (1, 0))
        self.source.write_text(self.source.read_text().replace("Observe", "Inspect"))
        with self.assertRaisesRegex(ValueError, "drift"):
            module.maintain(self.root)
        self.assertEqual(module.maintain(self.root, True), (1, 1))

    def test_unknown_mirror_is_preserved(self):
        module.maintain(self.root, True)
        extra = self.root / ".claude/skills/unknown/SKILL.md"
        extra.parent.mkdir()
        extra.write_text("preserve this work")
        with self.assertRaisesRegex(ValueError, "unexpected mirror"):
            module.maintain(self.root, True)
        self.assertEqual(extra.read_text(), "preserve this work")

    def test_symlink_cannot_redirect_write(self):
        outside = self.root / "unrelated"
        outside.mkdir()
        try:
            (self.root / ".claude").symlink_to(outside, target_is_directory=True)
        except OSError:
            self.skipTest("host cannot create a symlink")
        with self.assertRaisesRegex(ValueError, "symlink"):
            module.maintain(self.root, True)
        self.assertEqual(list(outside.iterdir()), [])

    def test_executable_or_provider_permissions_are_rejected(self):
        script = self.source.with_name("install.sh")
        script.write_text("exit 0\n")
        with self.assertRaisesRegex(ValueError, "unexpected skill component"):
            module.maintain(self.root, True)
        script.unlink()
        self.source.write_text(self.source.read_text().replace('\n---\n\n', '\nallowed-tools: Bash\n---\n\n'))
        with self.assertRaisesRegex(ValueError, "frontmatter"):
            module.maintain(self.root, True)
        self.assertFalse((self.root / ".claude").exists())

    def test_invalid_description_link_and_license_fail_before_writes(self):
        original = self.source.read_text()
        for body in (original.replace('"A focused example."', '""'),
                     original + '\n[missing](../../../absent.md)\n',
                     original + '\n!`unreviewed-command`\n'):
            self.source.write_text(body)
            with self.assertRaises(ValueError):
                module.maintain(self.root, True)
        self.source.write_text(original)
        self.record.write_text(json.dumps({"version": 1, "adaptations": [{
            "skill": "example", "revision": "a" * 40,
            "source_sha256": "b" * 64, "license_sha256": "c" * 64}]}))
        with self.assertRaisesRegex(ValueError, "license"):
            module.maintain(self.root, True)
        self.assertFalse((self.root / ".claude").exists())


if __name__ == "__main__":
    unittest.main()
