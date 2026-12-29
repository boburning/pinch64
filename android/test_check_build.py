# SPDX-License-Identifier: GPL-3.0-or-later
"""Offline checks for qualification evidence. No SDK or hardware required."""

from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch
import xml.etree.ElementTree as ET
import zipfile

import check_build as check


class Reports(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.build = Path(temp.name)
        self.xml = self.build / "test-results/testDebugUnitTest"
        self.xml.mkdir(parents=True)
        for suite in ("ControllerInputTest", "DiagnosticViewModelTest", "StorageTest"):
            self.suite(suite, check.REQUIRED_TESTS[suite])
        self.jni = self.suite("NativeLibraryTest", (
            "theFixturePresentsItsReadmePictures", "aRestoredStateContinuesWithTheSameTrace",
            "rejectionsThrowAndLeaveTheSessionUsable",
        ))
        self.lint = self.build / "reports/lint-results-debug.xml"
        self.lint.parent.mkdir()
        self.lint.write_text('<issues><issue severity="Warning"/></issues>')

    def suite(self, name, methods):
        full = "io.github.boburning.pinch64." + name
        path = self.xml / f"TEST-{full}.xml"
        suite = ET.Element("testsuite", name=full, tests=str(len(methods)),
                           skipped="0", errors="0", failures="0")
        for method in methods:
            ET.SubElement(suite, "testcase", name=method, classname=full)
        ET.ElementTree(suite).write(path)
        return path

    def test_separate_configurations(self):
        result = check.reports(self.build, False)
        self.assertEqual((result["jvm_passed"], len(result["jni_passed"]), result["lint_warnings"]),
                         (26, 3, 1))
        with self.assertRaisesRegex(ValueError, "AudioFocus"):
            check.reports(self.build, True)
        for suite in ("DocumentChoiceTest", "AudioFocusTest"):
            self.suite(suite, check.REQUIRED_TESTS[suite])
        self.assertEqual(check.reports(self.build, True)["jvm_passed"], 30)
        with self.assertRaisesRegex(ValueError, "AudioFocus"):
            check.reports(self.build, False)

    def test_gradle_success_with_skipped_jni_is_not_a_pass(self):
        tree = ET.parse(self.jni)
        for case in tree.findall("testcase"):
            ET.SubElement(case, "skipped", message="pinch64.hostLibrary is not set")
        for count in ("3", "0"):
            tree.getroot().set("skipped", count)
            tree.write(self.jni)
            with self.assertRaises(ValueError):
                check.reports(self.build, False)

    def test_filtered_storage_case_with_consistent_counts(self):
        # Three genuine successes but no aCanceledReadStopsBetweenChunks.
        self.suite("StorageTest", ("aDocumentUpToTheLimitIsReadWhole", "aLargerDocumentIsRefused",
                                   "aStalledProviderCannotSpinOnAnEmptyRead"))
        with self.assertRaisesRegex(ValueError, "aCanceledReadStopsBetweenChunks"):
            check.reports(self.build, False)

    def test_jni_names_matter_even_when_the_total_matches(self):
        self.suite("NativeLibraryTest", ("unrelated", "tests", "passed"))
        with self.assertRaisesRegex(ValueError, "missing NativeLibraryTest"):
            check.reports(self.build, False)
        self.jni.unlink()
        with self.assertRaisesRegex(ValueError, "missing NativeLibraryTest"):
            check.reports(self.build, False)

    def test_stale_outputs_are_ignored_if_tasks_produce_nothing(self):
        with patch.object(check, "BUILD", self.build), patch.object(check, "run") as run:
            with self.assertRaisesRegex(ValueError, "missing ControllerInputTest"):
                check.configuration(self.build, self.build / "host.so", False)
        self.assertIn("--no-build-cache", run.call_args.args)
        self.assertIn("--dependency-verification=strict", run.call_args.args)
        self.assertIn(":app:assembleRelease", run.call_args.args)
        self.assertTrue(self.jni.is_file())

    def test_lint_errors_and_absent_reports(self):
        self.lint.write_text('<issues><issue severity="Error"/></issues>')
        with self.assertRaisesRegex(ValueError, "lint"):
            check.reports(self.build, False)
        self.lint.unlink()
        with self.assertRaises(FileNotFoundError):
            check.reports(self.build, False)


class Packages(unittest.TestCase):
    def setUp(self):
        self.info = "Class: ELF64\nType: DYN (Shared object file)\nMachine: AArch64\n LOAD 0 0x4000\n"
        for method in check.JNI_METHODS:
            self.info += f" 1: 0 4 FUNC GLOBAL DEFAULT 13 Java_io_github_boburning_pinch64_Native_{method}\n"
        self.game = self.info + " 2: 0 4 FUNC GLOBAL DEFAULT 13 ANativeActivity_onCreate\n"

    def test_machine_alignment_exports_and_configuration(self):
        check.check_elf(self.info, "arm64-v8a", False)
        check.check_elf(self.game, "arm64-v8a", True)
        with self.assertRaisesRegex(ValueError, "library type"):
            check.check_elf(self.info, "x86_64", False)
        for bad in (self.info.replace("0x4000", "0x1000"),
                    self.info.replace("DEFAULT 13", "DEFAULT UND"),
                    self.info.replace("Native_copyFrame", "Native_copy"),
                    self.game):
            with self.assertRaises(ValueError):
                check.check_elf(bad, "arm64-v8a", False)
        with self.assertRaisesRegex(ValueError, "activity"):
            check.check_elf(self.info, "arm64-v8a", True)

    def test_both_libraries_and_the_right_launchers_are_required(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            apk = root / "app-debug.apk"
            with zipfile.ZipFile(apk, "w") as archive:
                archive.writestr("lib/arm64-v8a/libpinch64_android.so", b"")
            main = "launchable-activity: name='io.github.boburning.pinch64.MainActivity'\n"
            with patch.object(check, "read", return_value=main):
                with self.assertRaisesRegex(ValueError, "native libraries"):
                    check.check_apk(apk, root, False, root)
                with self.assertRaisesRegex(ValueError, "launchers"):
                    check.check_apk(apk, root, True, root)


if __name__ == "__main__":
    unittest.main()
