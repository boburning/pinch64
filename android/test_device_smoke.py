# SPDX-License-Identifier: GPL-3.0-or-later
"""Offline checks. Never contact a device."""

import fcntl
import io
import json
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import Mock, patch

from PIL import Image, ImageDraw

import device_smoke as smoke


class SmokeTest(unittest.TestCase):
    def test_readme_scene_with_letterboxing_and_surface_offset(self):
        for width, height in [(100, 200), (200, 90)]:
            image = Image.new("RGB", (width, height + 50), "white")
            rect = ImageDraw.Draw(image)
            x, y = width // 2, 50 + height // 2
            w = min(width // 2, height * 2 // 3)
            h = w * 3 // 4
            rect.rectangle((x - w, y - h, x, y), "black")
            rect.rectangle((x, y - h, x + w, y), "red")
            rect.rectangle((x - w, y, x, y + h), "lime")
            rect.rectangle((x, y, x + w, y + h), "blue")
            buf = io.BytesIO()
            image.save(buf, "PNG")
            samples = smoke.colors(buf.getvalue(), (0, 50, width, height + 50))
            self.assertTrue(smoke.matches(samples))
            self.assertFalse(smoke.matches(samples[::-1]))
            samples[0] = (5, 0, 0)
            self.assertFalse(smoke.matches(samples))

    def setUp(self):
        home = tempfile.TemporaryDirectory()
        self.addCleanup(home.cleanup)
        self.home = Path(home.name)
        mock = patch.object(Path, "home", return_value=self.home)
        mock.start()
        self.addCleanup(mock.stop)
        self.state = self.home / ".local/state/pinch64"
        serial = self.home / ".config/pinch64/android-serial"
        serial.parent.mkdir(parents=True)
        serial.write_text("only-this-usb")

    def result(self):
        return json.loads(next(self.state.glob("android-m1-*/result.json")).read_text())

    @patch.object(smoke, "run")
    def test_busy_lease_never_calls_adb_or_build(self, run):
        self.state.mkdir(parents=True)
        with (self.state / "android-device.lock").open("a") as lock:
            fcntl.flock(lock, fcntl.LOCK_EX)
            self.assertEqual(smoke.main("a" * 40, 5037), 2)
            self.assertEqual(self.result()["outcome"], "unavailable")
            run.assert_not_called()

    @patch.object(smoke, "run")
    def test_timeout_is_private_and_never_retried(self, run):
        rev = "a" * 40
        run.side_effect = [rev.encode(), b"", subprocess.TimeoutExpired("only-this-usb", 20)]
        self.assertEqual(smoke.main(rev, 5038), 2)
        self.assertEqual(run.call_count, 3)
        self.assertEqual(run.call_args.args[-4:], ("5038", "-s", "only-this-usb", "get-state"))
        self.assertNotIn("only-this-usb", str(self.result()))

    def test_picker_failure_cleans_only_the_staged_file(self):
        phone = smoke.Phone(5037)
        phone.adb = Mock(return_value=b"Success")
        phone.shell = Mock(side_effect=["package:/data/app/test/base.apk", "apk  file", "",
                                        "bin  file", "1234567890.000", "", "", ""])
        phone.tap = Mock(side_effect=smoke.Unavailable("wrong UI"))
        with self.assertRaises(smoke.Unavailable):
            phone.exercise(dict(apk_sha256="apk", program_sha256="bin"), self.home)
        remote = phone.adb.call_args.args[-1]
        self.assertRegex(remote, r"^/sdcard/Download/m1-[0-9a-f]{12}\.bin$")
        self.assertEqual(phone.shell.call_args.args, ("rm", "-f", remote))

    def test_abi_requires_positive_load_evidence(self):
        phone = smoke.Phone(5037)
        phone.shell = Mock(side_effect=["42", "Load base.apk!/lib/arm64-v8a/libpinch64_android.so failed"])
        with self.assertRaisesRegex(smoke.Unavailable, "native load"):
            phone.observe({}, self.home, "1234567890.000")


if __name__ == "__main__":
    unittest.main()
