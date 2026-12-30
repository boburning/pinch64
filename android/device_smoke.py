# SPDX-License-Identifier: GPL-3.0-or-later
"""Opt-in M1 neutral picture check on a dedicated USB Android test device."""

import argparse
import fcntl
import hashlib
import io
import json
import os
from pathlib import Path
import re
import secrets
import subprocess
import tempfile
import time
import xml.etree.ElementTree as ET

ANDROID = Path(__file__).resolve().parent
APK = ANDROID / "app/build/outputs/apk/debug/app-debug.apk"
PROGRAM = ANDROID.parent / "cases/m1-input-video-audio/program.bin"
APP = "io.github.boburning.pinch64"
PICKERS = ("com.android.documentsui", "com.google.android.documentsui")
EXPECTED = [(0, 0, 0), (255, 0, 0), (0, 255, 0), (0, 0, 255)]


class Unavailable(Exception):
    """The prerequisites or evidence for this check are missing."""


def require(condition, reason):
    if not condition:
        raise Unavailable(reason)


def run(*args, timeout=20, cwd=ANDROID, data=None):
    return subprocess.run(args, cwd=cwd, input=data, capture_output=True, check=True, timeout=timeout).stdout


def check_revision(revision):
    require(run("git", "rev-parse", "HEAD").decode().strip() == revision, "wrong revision")
    require(not run("git", "status", "--porcelain", "-uall"), "dirty checkout")


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def bounds(node):
    return tuple(map(int, re.findall(r"-?\d+", node["bounds"])))


def check_imaging():
    reason = "USB check requires Pillow with LittleCMS support"
    try:
        from PIL import ImageCms
    except ImportError:
        raise Unavailable(reason) from None
    # Pillow can defer a missing LittleCMS error until the first conversion.
    try:
        ImageCms.createProfile("sRGB")
    except (ImportError, ImageCms.PyCMSError) as error:
        raise Unavailable(reason) from error


def colors(png, surface):
    """Sample the centers of the README quadrants in the 4:3 letterbox."""
    from PIL import Image, ImageCms

    image = Image.open(io.BytesIO(png))
    x, y, right, bottom = surface
    require(0 <= x < right <= image.width and 0 <= y < bottom <= image.height,
            "screen changed during capture")
    scale = min((right - x) / 4, (bottom - y) / 3)
    cx, cy = (x + right) / 2, (y + bottom) / 2
    patch = Image.new("RGB", (4, 1))
    patch.putdata([image.getpixel((int(cx + dx * scale), int(cy + dy * scale * .75)))[:3]
                   for dy in (-1, 1) for dx in (-1, 1)])
    if "icc_profile" in image.info:
        try:
            profile = ImageCms.ImageCmsProfile(io.BytesIO(image.info["icc_profile"]))
            patch = ImageCms.profileToProfile(patch, profile, ImageCms.createProfile("sRGB"))
        except ImageCms.PyCMSError as error:
            raise Unavailable(type(error).__name__) from error
    return [patch.getpixel((i, 0)) for i in range(4)]


def matches(samples):
    return len(samples) == 4 and all(
        abs(a - b) <= 4 for rgb, expected in zip(samples, EXPECTED)
        for a, b in zip(rgb, expected)
    )


class Phone:
    def __init__(self, port):
        serial = (Path.home() / ".config/pinch64/android-serial").read_text().strip()
        require(re.fullmatch(r"[A-Za-z0-9._-]+", serial), "invalid serial configuration")
        self.command = ["adb", "-H", "localhost", "-P", str(port), "-s", serial]

    def adb(self, *args, timeout=20, data=None):
        return run(*self.command, *args, timeout=timeout, data=data)

    def shell(self, *args):
        return self.adb("shell", *args).decode().strip()

    def inspect(self, result):
        require(self.adb("get-state").strip() == b"device" and
                self.adb("get-devpath").startswith(b"usb:"), "authorized USB required")
        require("showing=false" in self.shell("dumpsys window | grep showing="),
                "unlock the phone")
        result["properties"] = {key: self.shell("getprop", key) for key in (
            "ro.product.model", "ro.product.device", "ro.build.fingerprint",
            "ro.lineage.version", "ro.build.version.release", "ro.build.version.sdk")}
        result["page_size"] = int(self.shell("getconf", "PAGE_SIZE"))
        result["power"] = self.shell("dumpsys battery | grep -E 'powered:|level:|temperature:|status:'")

    def focused(self, package):
        return f" {package}/" in self.shell("dumpsys window | grep mCurrentFocus")

    def nodes(self, packages):
        xml = self.adb("exec-out", "uiautomator", "dump", "/dev/tty")
        require(b"</hierarchy>" in xml, "UI unavailable")
        root = ET.fromstring(xml[xml.index(b"<hierarchy"):xml.index(b"</hierarchy>") + 12])
        return [n.attrib for n in root.iter("node") if n.get("package") in packages]

    def tap(self, packages, label, *, title=False):
        nodes = [n for n in self.nodes(packages) if n["enabled"] == "true"
                 and (not title or n["resource-id"] == "android:id/title")
                 and label in (n["text"], n["content-desc"])]
        require(len(nodes) == 1 and self.focused(nodes[0]["package"]), "unexpected picker or UI")
        x, y, right, bottom = bounds(nodes[0])
        self.shell("input", "tap", str((x + right) // 2), str((y + bottom) // 2))

    def observe(self, result, output, since):
        pid = self.shell("pidof", APP)
        require(pid.isdecimal(), "missing app process")
        logs = self.shell("logcat", "-d", "--pid", pid, "-T", since, "-s", "nativeloader:D")
        match = re.search(r"Load [^\n]*!/lib/([\w-]+)/libpinch64_android\.so .*: ok$", logs, re.M)
        require(match, "native load unconfirmed")
        result["loaded_abi"] = match[1]
        (output / "loader.log").write_text(match[0] + "\n")
        if match[1] != "arm64-v8a":
            return "unexpected ABI"
        nodes = self.nodes((APP,))
        for node in nodes:
            if node["text"].startswith("The guest stopped:"):
                return "guest stopped"
            if node["text"].startswith("The scanout is outside the diagnostic subset"):
                return "scanout rejected"
        require(any(n["text"] == "Running" for n in nodes), "no running diagnostic")
        surfaces = [bounds(n) for n in nodes if n["class"] == "android.view.SurfaceView"]
        require(len(surfaces) == 1 and self.focused(APP), "missing app surface")
        png = self.adb("exec-out", "screencap", "-p")
        require(self.focused(APP) and self.shell("pidof", APP) == pid, "app changed")
        (output / "neutral.png").write_bytes(png)
        result["srgb"] = colors(png, surfaces[0])
        return None if matches(result["srgb"]) else "unexpected picture"

    def installed(self, digest):
        packages = self.shell("pm", "list", "packages", APP)
        if "package:" + APP not in packages.splitlines():
            return False
        base = self.shell("pm", "path", APP).removeprefix("package:")
        require(re.fullmatch(r"/data/app/[\w./=+~-]+/base\.apk", base), "unexpected package path")
        return self.shell("sha256sum", base).startswith(digest + " ")

    def install(self, result, output):
        # Large ADB streams can stall over forwarded USB. Bound both each
        # transfer and the full upload, then check the assembled bytes.
        remote = "/data/local/tmp/pinch64-" + secrets.token_hex(8) + ".apk"
        self.shell("test", "!", "-e", remote)
        result.update(staged_apk=remote, apk_cleanup="pending")
        write_result(output, result)
        try:
            deadline = time.monotonic() + 120
            with APK.open("rb") as apk:
                while chunk := apk.read(48 * 1024):
                    require(time.monotonic() < deadline, "APK upload timed out")
                    self.adb("shell", "-T", "cat >> " + remote, data=chunk)
            require(self.shell("sha256sum", remote).startswith(result["apk_sha256"] + " "),
                    "staged APK mismatch")
            require(self.adb("shell", "pm", "install", "-r", remote, timeout=60).strip() == b"Success",
                    "install failed")
        finally:
            self.shell("rm", "-f", remote)
            result["apk_cleanup"] = "complete"

    def exercise(self, result, output, reinstall=False):
        result["stage"] = "verify or install APK"
        result["reused_apk"] = not reinstall and self.installed(result["apk_sha256"])
        if not result["reused_apk"]:
            self.install(result, output)
            require(self.installed(result["apk_sha256"]), "installed APK mismatch")
        name = "m1-" + secrets.token_hex(6) + ".bin"
        remote = "/sdcard/Download/" + name
        self.shell("test", "!", "-e", remote)
        result.update(stage="copy fixture", staged_file=name, cleanup="pending")
        write_result(output, result)
        try:
            self.adb("push", PROGRAM, remote)
            require(self.shell("sha256sum", remote).startswith(result["program_sha256"] + " "),
                    "fixture mismatch")
            since = self.shell("date", "+%s.%3N")
            require(re.fullmatch(r"\d+\.\d+", since), "device time unavailable")
            result["stage"] = "launch and select document"
            self.shell("am", "start", "-S", "-W", "-n", APP + "/.MainActivity")
            self.tap((APP,), "OPEN")
            self.tap(PICKERS, "Show roots")
            self.tap(PICKERS, "Downloads", title=True)
            result["stage"] = "select fixture"
            self.tap(PICKERS, name, title=True)
            time.sleep(1)
            result["stage"] = "native load and picture"
            failure = self.observe(result, output, since)
            if failure:
                result.update(outcome="fail", failure=failure)
        finally:
            try:
                self.shell("am", "force-stop", APP)
            finally:
                self.shell("rm", "-f", remote)
            result["cleanup"] = "complete"
        result["stage"] = "finished"
        if not failure:
            result["outcome"] = "pass"


def write_result(output, result):
    path = output / "pending.json"
    path.write_text(json.dumps(result, indent=2) + "\n")
    path.replace(output / "result.json")


def main(revision, port, reinstall=False):
    os.umask(0o077)
    state = Path.home() / ".local/state/pinch64"
    state.mkdir(parents=True, exist_ok=True)
    output = Path(tempfile.mkdtemp(prefix="android-m1-", dir=state))
    result = dict(outcome="unavailable", test="m1-input-video-audio/neutral",
                  revision=revision, stage="lease and prerequisites",
                  build="assembleDebug / cargo-ndk release", started_utc=time.time())
    with (state / "android-device.lock").open("a") as lease:
        try:
            fcntl.flock(lease, fcntl.LOCK_EX | fcntl.LOCK_NB)
            check_imaging()
            check_revision(revision)
            phone = Phone(port)
            phone.inspect(result)
            result["stage"] = "assembleDebug"
            run("./gradlew", "--offline", "--no-daemon", "--dependency-verification=strict",
                "assembleDebug", timeout=900)
            check_revision(revision)
            result["stage"] = "device readiness"
            result.update(apk_sha256=digest(APK), program_sha256=digest(PROGRAM))
            phone.inspect(result)
            phone.exercise(result, output, reinstall)
        except (Unavailable, OSError, ValueError, ET.ParseError, subprocess.SubprocessError) as error:
            # Never publish command lines, UI dumps, device identifiers or local paths.
            result["reason"] = str(error) if isinstance(error, Unavailable) else type(error).__name__
        finally:
            write_result(output, result)
    print(output.name, result["outcome"], result.get("failure", ""), result.get("reason", ""))
    return {"pass": 0, "fail": 1, "unavailable": 2}[result["outcome"]]


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("revision", help="full commit ID of a trusted clean checkout")
    parser.add_argument("--port", type=int, default=5037)
    parser.add_argument("--reinstall", action="store_true", help="also install a matching APK")
    args = parser.parse_args()
    raise SystemExit(main(args.revision, args.port, args.reinstall))
