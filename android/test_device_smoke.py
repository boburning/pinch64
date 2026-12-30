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

from PIL import Image, ImageCms, ImageDraw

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
    def assert_imaging_unavailable(self, run):
        self.assertEqual(smoke.main("a" * 40, 5037), 2)
        result = self.result()
        self.assertEqual(result["outcome"], "unavailable")
        self.assertIn("Pillow", result["reason"])
        self.assertIn("LittleCMS", result["reason"])
        self.assertNotIn("private", result["reason"])
        run.assert_not_called()

    def test_missing_pillow_before_device_or_build(self):
        with patch.dict("sys.modules", {"PIL": None}):
            self.assert_imaging_unavailable()

    def test_missing_littlecms_before_device_or_build(self):
        with patch.object(ImageCms, "createProfile", side_effect=ImportError("private")):
            self.assert_imaging_unavailable()

    def test_unsupported_profile_before_device_or_build(self):
        with patch.object(ImageCms, "createProfile", side_effect=ImageCms.PyCMSError("private")):
            self.assert_imaging_unavailable()

    def test_profile_conversion_keeps_only_the_error_type(self):
        profile = ImageCms.ImageCmsProfile(ImageCms.createProfile("sRGB")).tobytes()
        buf = io.BytesIO()
        Image.new("RGB", (4, 3)).save(buf, "PNG", icc_profile=profile)
        self.assertEqual(smoke.colors(buf.getvalue(), (0, 0, 4, 3)), [(0, 0, 0)] * 4)
        with patch.object(ImageCms, "profileToProfile", side_effect=ImageCms.PyCMSError("private")):
            with self.assertRaisesRegex(smoke.Unavailable, "^PyCMSError$"):
                smoke.colors(buf.getvalue(), (0, 0, 4, 3))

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

    def prepared_phone(self, cleanup=None):
        phone = smoke.Phone(5037)
        phone.adb = Mock(return_value=b"Success")
        phone.shell = Mock(side_effect=["package:" + smoke.APP, "package:/data/app/test/base.apk",
                                        "apk  file", "",
                                        "bin  file", "1234567890.000", "", "", cleanup])
        return phone

    def test_replacement_requires_digest_check(self):
        phone = smoke.Phone(5037)
        phone.install = Mock()
        phone.installed = Mock(side_effect=[False, False])
        with self.assertRaisesRegex(smoke.Unavailable, "installed APK mismatch"):
            phone.exercise({"apk_sha256": "apk"}, self.home)
        phone.install.assert_called_once()
        self.assertEqual(phone.installed.call_count, 2)

    def test_bounded_upload_checks_bytes_and_removes_its_own_apk(self):
        apk = self.home / "diagnostic.apk"
        data = bytes(range(256)) * 300
        apk.write_bytes(data)
        for checksum in ("correct", "wrong"):
            phone = smoke.Phone(5037)
            phone.shell = Mock(side_effect=["", checksum + "  staged.apk", ""])
            phone.adb = Mock(return_value=b"Success")
            result = dict(apk_sha256="correct")
            with patch.object(smoke, "APK", apk):
                if checksum == "correct":
                    phone.install(result, self.home)
                    self.assertEqual(phone.adb.call_args.args,
                                     ("shell", "pm", "install", "-r", result["staged_apk"]))
                else:
                    with self.assertRaisesRegex(smoke.Unavailable, "staged APK mismatch"):
                        phone.install(result, self.home)
                    self.assertEqual(phone.adb.call_count, 2)
            chunks = [c.kwargs["data"] for c in phone.adb.call_args_list[:2]]
            self.assertEqual(b"".join(chunks), data)
            self.assertLessEqual(max(map(len, chunks)), 48 * 1024)
            self.assertEqual(phone.shell.call_args.args, ("rm", "-f", result["staged_apk"]))
            self.assertEqual(result["apk_cleanup"], "complete")

    def test_downloads_drawer_ignores_matching_toolbar_and_breadcrumb(self):
        phone = smoke.Phone(5037)
        node = dict(enabled="true", text="Downloads", package=smoke.PICKERS[0])
        phone.nodes = Mock(return_value=[
            {**node, "resource-id": resource, "content-desc": "", "bounds": "[10,20][30,40]"}
            for resource in ("", "picker:id/breadcrumb_text", "android:id/title")
        ])
        phone.focused = Mock(return_value=True)
        phone.shell = Mock()
        phone.tap(smoke.PICKERS, "Downloads", title=True)
        phone.shell.assert_called_once_with("input", "tap", "20", "30")

    def test_picker_failure_cleans_only_the_staged_file(self):
        phone = self.prepared_phone()
        phone.tap = Mock(side_effect=smoke.Unavailable("wrong UI"))
        with self.assertRaises(smoke.Unavailable):
            result = dict(apk_sha256="apk", program_sha256="bin")
            phone.exercise(result, self.home)
        self.assertEqual(result["cleanup"], "complete")
        remote = phone.adb.call_args.args[-1]
        self.assertRegex(remote, r"^/sdcard/Download/m1-[0-9a-f]{12}\.bin$")
        self.assertEqual(phone.shell.call_args.args, ("rm", "-f", remote))

    @patch.object(smoke.time, "sleep")
    def test_interrupted_cleanup_cannot_pass_or_hide_a_failure(self, sleep):
        for failure, expected in [(None, "unavailable"), ("guest stopped", "fail")]:
            phone = self.prepared_phone(KeyboardInterrupt())
            phone.tap = Mock()
            phone.observe = Mock(return_value=failure)
            result = dict(outcome="unavailable", apk_sha256="apk", program_sha256="bin")
            with self.assertRaises(KeyboardInterrupt):
                phone.exercise(result, self.home)
            self.assertEqual(result["outcome"], expected)
            record = json.loads((self.home / "result.json").read_text())
            self.assertEqual(record["cleanup"], "pending")
            self.assertEqual(record["staged_file"], result["staged_file"])

    def test_observed_contradictions_are_failures(self):
        phone = smoke.Phone(5037)
        for abi, label, reason in [
            ("x86_64", "", "unexpected ABI"),
            ("arm64-v8a", "The guest stopped: halt", "guest stopped"),
            ("arm64-v8a", "The scanout is outside the diagnostic subset", "scanout rejected"),
        ]:
            log = f"Load base.apk!/lib/{abi}/libpinch64_android.so using loader: ok"
            phone.shell = Mock(side_effect=["42", log])
            phone.nodes = Mock(return_value=[{"text": label}])
            self.assertEqual(phone.observe({}, self.home, "1234567890.000"), reason)

    def test_abi_requires_positive_load_evidence(self):
        phone = smoke.Phone(5037)
        phone.shell = Mock(side_effect=["42", "Load base.apk!/lib/arm64-v8a/libpinch64_android.so failed"])
        with self.assertRaisesRegex(smoke.Unavailable, "native load"):
            phone.observe({}, self.home, "1234567890.000")


if __name__ == "__main__":
    unittest.main()
