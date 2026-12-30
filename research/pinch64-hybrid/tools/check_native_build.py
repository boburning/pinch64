#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Check a Linux x86-64 pinch64-hybrid executable without loading its output."""
import hashlib
import json
import os
from pathlib import Path
import runpy
import subprocess
import sys
import tempfile
import unittest

HERE = Path(__file__).resolve().parent


def digest(data):
    return hashlib.sha256(data).hexdigest()


class NativeBuild(unittest.TestCase):
    def setUp(self):
        work = tempfile.TemporaryDirectory()
        self.addCleanup(work.cleanup)
        self.root = Path(work.name)
        self.plan = self.root / "plan"
        self.output = self.root / "private build"

    def build(self, *, fails=False, path=None):
        env = os.environ.copy()
        if path is not None:
            env["PATH"] = str(path)
        result = subprocess.run(
            [BINARY, "cartridge", "native-build", self.plan, self.output],
            capture_output=True, text=True, env=env, check=False)
        if fails:
            self.assertEqual(result.returncode, 1, result)
            self.assertFalse(result.stdout)
            return result.stderr
        self.assertEqual(result.returncode, 0, result.stderr)
        return json.loads(result.stdout)

    def test_compile_the_planners_output_and_keep_both_variants(self):
        # Reuse the planner's authored image and map. No captured code.
        data = runpy.run_path(str(HERE / "test_native_plan.py"))
        image, symbols = self.root / "image", self.root / "map"
        image.write_bytes(data["IMAGE"])
        symbols.write_text(data["MAP"])
        subprocess.run([sys.executable, "-I", HERE / "native_plan.py",
                        symbols, image, self.plan], check=True, capture_output=True)
        original = self.plan.read_bytes()
        self.assertEqual(self.build(), {"functions": 3, "words": 7,
                                        "mapped_functions": 0, "left_out": 0, "libraries": 1})
        self.assertEqual(self.plan.read_bytes(), original)
        self.assertEqual(self.output.stat().st_mode & 0o077, 0)

        version, = self.output.iterdir()
        self.assertRegex(version.name, r"^[0-9a-f]{64}$")
        self.assertEqual((version / "profile").read_bytes(), b"fast 4\n")
        plan_hash, stem = (version / "index").read_text().splitlines()
        self.assertEqual(plan_hash, digest(original))
        manifest = version.name.encode() + b"\n" + original
        self.assertEqual(stem, digest(manifest))
        library = version / (stem + ".so")
        self.assertEqual((version / (stem + ".functions")).read_bytes(),
                         manifest + digest(library.read_bytes()).encode() + b"\n")
        symbols = subprocess.check_output(["readelf", "-W", "--dyn-syms", library], text=True)
        exports = [fields[-1] for line in symbols.splitlines() if (fields := line.split())
                   and fields[3:6] == ["FUNC", "GLOBAL", "DEFAULT"] and fields[6] != "UND"]
        self.assertCountEqual(exports, ["F0", "F1", "F2"])

        # Even a complete directory made by this compiler cannot be reused.
        before = {p: p.read_bytes() for p in self.output.rglob("*") if p.is_file()}
        self.build(fails=True)
        self.assertEqual(before, {p: p.read_bytes() for p in self.output.rglob("*") if p.is_file()})

    def test_shared_parts_of_long_variants_are_compiled_once(self):
        # Two distinct functions in a plan can split into identical batches.
        # These two share fourteen parts and differ only in a relocation.
        prefix = "80001000 " + "00000000x," * (14 * 1024)
        self.plan.write_text(prefix + "24020001\n" + prefix + "24020001h\n")
        self.assertEqual(self.build(), {"functions": 2, "words": 28674,
                                        "mapped_functions": 0, "left_out": 0, "libraries": 2})
        version, = self.output.iterdir()
        _, first, second = (version / "index").read_text().splitlines()
        self.assertNotEqual(first, second)
        parts = []
        for stem in (first, second):
            self.assertTrue((version / (stem + ".so")).is_file())
            manifest = (version / (stem + ".functions")).read_text().splitlines()
            parts.extend(manifest[1:-1])
        words = ",".join(["00000000x"] * 1024)
        expected = [f"{pc:08x} {words}" for pc in range(0x80001000, 0x8000f000, 0x1000)]
        self.assertCountEqual(parts, expected + ["8000f000 24020001", "8000f000 24020001h"])

    def test_compile_whole_cached_or_mapped_functions(self):
        # A function over two mapped pages, one straddling KSEG1, then a
        # branch and slot.
        self.plan.write_text("00002ffc 24020001,03e00008,00000000\n"
                             "9ffffffc 00000000,00000000\n"
                             "80010000 24020001,1440fffe,24420001\n")
        self.assertEqual(self.build(), {"functions": 2, "words": 6,
                                        "mapped_functions": 1, "left_out": 1,
                                        "libraries": 1})
        manifest, = self.output.rglob("*.functions")
        self.assertEqual(manifest.read_text().splitlines()[1:-1],
                         ["00002ffc 24020001", "00003000 03e00008,00000000",
                          "80010000 24020001,1440fffe,24420001"])

    def test_refuse_bad_input_before_building(self):
        for text in ("", "a0000000 00000000", "80000002 00000000",
                     "8000000 00000000", "80000000 +0000000", "80000000 0000000x",
                     "fffffffc 00000000,00000000", "80000000 08000000h",
                     "80000000 00000000\n80000004 24020001j"):
            with self.subTest(text=text):
                self.plan.write_text(text)
                self.build(fails=True)
                self.assertFalse(self.output.exists())

    def test_refuse_an_existing_output_or_link(self):
        self.plan.write_text("80000000 00000000\n")
        self.output.mkdir()
        self.build(fails=True)
        self.assertEqual(list(self.output.iterdir()), [])
        self.output.rmdir()
        self.output.symlink_to(self.plan)
        self.build(fails=True)
        self.assertTrue(self.output.is_symlink())
        self.assertEqual(self.plan.read_text(), "80000000 00000000\n")

    def test_failed_compile_cannot_publish_an_index(self):
        self.plan.write_text("80000000 00000000\n")
        clang = self.root / "clang"
        clang.write_text('#!/bin/sh\nif [ "$1" = "--version" ]; then echo mock; exit 0; fi\n'
                         'exit 17\n')
        clang.chmod(0o700)
        self.assertIn("17", self.build(fails=True, path=self.root))
        self.assertTrue(self.output.is_dir())
        self.assertEqual(list(self.output.rglob("index")), [])

    def test_a_failure_starts_no_further_compiler(self):
        # Eight batches of 8,000 words for two processors at most.
        self.plan.write_text("".join(
            f"{0x80000000 + 0x8000 * i:08x} {','.join(['00000000'] * 1000)}\n"
            for i in range(64)))
        starts = self.root / "starts"
        clang = self.root / "clang"
        clang.write_text('#!/bin/sh\nif [ "$1" = "--version" ]; then echo mock; exit 0; fi\n'
                         f'echo x >> "{starts}"\nexit 17\n')
        clang.chmod(0o700)
        allowed = os.sched_getaffinity(0)
        self.addCleanup(os.sched_setaffinity, 0, allowed)
        os.sched_setaffinity(0, sorted(allowed)[:2])
        self.assertIn("17", self.build(fails=True, path=self.root))
        self.assertIn(len(starts.read_text().split()), (1, 2))
        self.assertEqual(list(self.output.rglob("index")), [])


if __name__ == "__main__":
    BINARY = Path(sys.argv.pop(1)).resolve()
    unittest.main()
