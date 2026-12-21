# SPDX-License-Identifier: GPL-3.0-or-later
"""Failure-path checks for the skill drift/provenance gate and its scoped writer."""
import hashlib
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

    def test_active_adaptation_requires_its_pinned_license(self):
        notice = b"Example notice\n"
        path = self.source.with_name("LICENSE.txt")
        path.write_bytes(notice)
        with self.assertRaisesRegex(ValueError, "provenance"):
            module.maintain(self.root, True)
        self.record.write_text(json.dumps({"version": 1, "adaptations": [{
            "skill": "example", "revision": "a" * 40, "source_sha256": "b" * 64,
            "license_sha256": hashlib.sha256(notice).hexdigest()}]}))
        self.assertEqual(module.maintain(self.root, True), (1, 2))
        self.assertEqual(module.maintain(self.root), (1, 0))
        path.write_bytes(notice + b"changed")
        with self.assertRaisesRegex(ValueError, "license"):
            module.maintain(self.root, True)
        mirror = self.root / ".claude/skills/example/LICENSE.txt"
        self.assertEqual(mirror.read_bytes(), notice)

    def test_local_headings_and_tools_before_refresh(self):
        guide = self.root / "guide.md"
        guide.write_text("## Run: A/B\n## Run: A/B\n~~~sh\n# Example only\n~~~\n")
        tool = self.root / "tool.py"
        tool.write_text("raise AssertionError()")
        body = self.source.read_text() + (
            "[self](#example) [guide](../../../guide.md#run-ab-1) "
            "[tool](../../../tool.py) [external](https://example.org/#other)\n")
        self.source.write_text(body)
        module.maintain(self.root, True)
        for wrong in ("example-only", "renamed"):
            self.source.write_text(body.replace("run-ab-1", wrong))
            with self.assertRaisesRegex(ValueError, "missing local heading"):
                module.maintain(self.root, True)
        self.source.write_text(body)
        tool.unlink()
        with self.assertRaisesRegex(ValueError, "missing or external"):
            module.maintain(self.root, True)
        self.assertEqual((self.root / ".claude/skills/example/SKILL.md").read_text(), body)


class EvaluationFixtureTests(unittest.TestCase):
    def test_retired_workflow_keeps_its_record_and_license(self):
        folder = Path(__file__).with_name("evals") / "retired-qml"
        record = (folder / "provenance.json").read_bytes()
        self.assertEqual(hashlib.sha256(record).hexdigest(),
                         "4f2abc857db5455c492a21d5ef827efa09f014e752c5549bf6d0b818ee86482d")
        adaptation, = json.loads(record)["adaptations"]
        notice = (folder / "LICENSE.txt").read_bytes()
        self.assertEqual(hashlib.sha256(notice).hexdigest(), adaptation["license_sha256"])

    def test_recorded_tasks_have_prompts_and_criteria(self):
        folder = Path(__file__).with_name("evals")
        tasks = json.loads((folder / "tasks.json").read_text(encoding="utf-8"))
        results = json.loads((folder / "results.json").read_text(encoding="utf-8"))
        rubric = (folder / "criteria.md").read_text(encoding="utf-8").lower().splitlines()
        ids = set()
        for task in tasks:
            key = task["id"]
            self.assertTrue(key.strip())
            self.assertNotIn(key, ids)
            self.assertTrue(task["prompt"].strip(), key)
            self.assertTrue(any(line.startswith(f"- {key.lower()}: ") for line in rubric), key)
            ids.add(key)
        recorded = {key for group in results["groups"] for key in group["tasks"]}
        self.assertTrue(recorded)
        self.assertEqual(recorded, set(results["criteria"]))
        self.assertEqual(recorded, set(results["selections"]))
        self.assertFalse(recorded - ids, "missing historical evaluation prompts")


if __name__ == "__main__":
    unittest.main()
