# SPDX-License-Identifier: GPL-3.0-or-later
"""Hand-built images and dumps for derived_image.py."""
import hashlib
import json
import os
from pathlib import Path
import runpy
import subprocess
import sys
import tempfile
import unittest

SCRIPT = Path(__file__).with_name("derived_image.py")
tool = runpy.run_path(str(SCRIPT))
Refusal, derive = tool["Refusal"], tool["derive"]

IMAGE = bytes.fromhex("80371240") + bytes(range(12))
FIRST, SECOND = bytes(range(100, 108)), bytes(range(200, 204))


def digest(data):
    return hashlib.sha256(data).hexdigest()


class Derive(unittest.TestCase):
    def test_the_parts_follow_the_cartridge_without_padding(self):
        whole, layout = derive(IMAGE, [FIRST, SECOND])
        self.assertEqual(whole, IMAGE + FIRST + SECOND)
        self.assertEqual(layout, {
            "format": "pinch64-derived-image", "version": 1,
            "cartridge": {"offset": 0, "bytes": 16, "sha256": digest(IMAGE)},
            "parts": [{"offset": 16, "bytes": 8, "sha256": digest(FIRST)},
                      {"offset": 24, "bytes": 4, "sha256": digest(SECOND)}],
            "bytes": 28, "sha256": digest(IMAGE + FIRST + SECOND)})
        # The order of the dumps is part of the image.
        self.assertNotEqual(derive(IMAGE, [SECOND, FIRST])[1]["sha256"], layout["sha256"])

    def test_refusals(self):
        for image, dumps, message in (
                (bytes.fromhex("37804012") + IMAGE[4:], [FIRST], "z64 byte order"),
                (IMAGE[:-1], [FIRST], "not whole words"),
                (b"", [FIRST], "empty"),
                (IMAGE, [], "no memory dump"),
                (IMAGE, [FIRST, b""], "dump is empty"),
                (IMAGE, [FIRST[:-2]], "dump is empty or not whole words"),
                (IMAGE, [bytes(tool["routes"]["LIMIT"])], "larger than the readers accept")):
            with self.assertRaisesRegex(Refusal, message):
                derive(image, dumps)


class CommandLine(unittest.TestCase):
    def run_tool(self, *arguments):
        return subprocess.run([sys.executable, "-I", "-B", str(SCRIPT), *map(str, arguments)],
                              capture_output=True, text=True, check=False)

    def test_writes_a_new_image_and_names_no_path(self):
        with tempfile.TemporaryDirectory() as folder:
            folder = Path(folder)
            (folder / "private-game.z64").write_bytes(IMAGE)
            (folder / "private-ram.bin").write_bytes(FIRST)
            out = folder / "private-derived.z64"
            done = self.run_tool("--out", out, folder / "private-game.z64",
                                 folder / "private-ram.bin")
            self.assertEqual((done.returncode, done.stderr), (0, ""))
            self.assertEqual(out.read_bytes(), IMAGE + FIRST)
            if os.name == "posix":
                self.assertEqual(out.stat().st_mode & 0o077, 0)
            self.assertEqual(json.loads(done.stdout)["sha256"], digest(IMAGE + FIRST))
            self.assertNotIn("private", done.stdout)
            again = self.run_tool("--out", out, folder / "private-game.z64",
                                  folder / "private-ram.bin")
            self.assertEqual((again.returncode, again.stdout), (2, ""))
            self.assertIn("could not create the derived image", again.stderr)
            missing = self.run_tool("--out", folder / "other.z64", folder / "private-game.z64",
                                    folder / "private-absent.bin")
            self.assertEqual((missing.returncode, missing.stdout), (2, ""))
            self.assertTrue(missing.stderr.startswith("dump: "))
            self.assertNotIn("private", missing.stderr)
            self.assertFalse((folder / "other.z64").exists())


class WriteNew(unittest.TestCase):
    @unittest.skipUnless(os.name == "posix" and Path("/dev/full").exists(), "needs /dev/full")
    def test_a_failed_write_leaves_no_file(self):
        with tempfile.TemporaryDirectory() as folder:
            out = Path(folder) / "derived.z64"
            real_open = os.open

            def full(path, flags, mode=0o777):
                # Create the file as asked, then hand back a device that
                # takes no byte.
                os.close(real_open(path, flags, mode))
                return real_open("/dev/full", os.O_WRONLY)

            os.open = full
            try:
                with self.assertRaisesRegex(Refusal, "could not write the derived image"):
                    tool["write_new"](out, IMAGE)
            finally:
                os.open = real_open
            self.assertFalse(out.exists())


if __name__ == "__main__":
    unittest.main()
