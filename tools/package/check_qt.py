#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Check a built Qt player package for release, and optionally boot a guest.

The check reads the archive's MANIFEST.json and requires the license notices,
the SBOM and, on Windows, the Microsoft Visual C++ runtime DLLs beside the
player, with no missing license text. For a Linux AppImage it also requires
the AppImage entry point, desktop entry and the runtime's notices and SBOM.
`--boot` (Linux, in an X session with a Vulkan device)
extracts the package, or runs the AppImage itself, opens the boot guest of
check_libretro.py in the packaged player with a fresh profile, and requires
the guest's saved word in the player's save file and its red picture on
screen. The player then must close cleanly. See README.md.

Usage: check_qt.py PACKAGE [--boot]
"""

import argparse
import json
import os
import shutil
import struct
import subprocess
import sys
import tarfile
import tempfile
import time
import zipfile
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from check_libretro import IPL3, SAVED, boot_image  # noqa: E402
from appimage import RECORDS, RUNTIME_LIMIT, SOURCES, Failure as AppImageFailure, elf_size  # noqa: E402

REQUIRED = ("LICENSE", "THIRD_PARTY.md", "SBOM.cdx.json", "licenses/Qt/NOTICES.md")
# The Visual C++ runtime DLLs the Windows player loads from its own folder.
WINDOWS_RUNTIME = ("vcruntime140.dll", "vcruntime140_1.dll", "msvcp140.dll")
# Files an AppImage adds to the player's tree, outside MANIFEST.json.
APPIMAGE_FILES = (
    "AppRun", ".DirIcon", "pinch64.desktop", "pinch64.svg",
    *(f"licenses/AppImage-runtime/{name}" for name in (
        "README.md", "RUNTIME.cdx.json", "type2-runtime.LICENSE", *RECORDS,
        *(f"{component}.{text}" for _, _, component, _, _, text in SOURCES.values()),
    )),
)


class Failure(Exception):
    pass


def image_offset(package):
    with package.open("rb") as f:
        try:
            return elf_size(f.read(RUNTIME_LIMIT))
        except AppImageFailure as error:
            raise Failure(str(error)) from None


def unsquashfs(package, *args, name=()):
    """Read an AppImage's image without running the AppImage."""
    command = ["unsquashfs", "-q", "-no-progress", "-o", str(image_offset(package)), *args, package, *name]
    return subprocess.run(command, check=True, capture_output=True).stdout


def manifest_of(package):
    if package.name.endswith(".AppImage"):
        names = {
            line.partition("/")[2] for line in unsquashfs(package, "-l").decode().splitlines()
        }
        missing = [name for name in APPIMAGE_FILES if name not in names]
        if missing:
            raise Failure("AppImage lacks " + ", ".join(missing))
        return json.loads(unsquashfs(package, "-cat", name=["MANIFEST.json"]))
    if package.name.endswith(".zip"):
        with zipfile.ZipFile(package) as archive:
            return json.loads(archive.read("MANIFEST.json"))
    with tarfile.open(package) as archive:
        return json.load(archive.extractfile("MANIFEST.json"))


def check(manifest, windows):
    files = manifest.get("files", {})
    required = REQUIRED + (WINDOWS_RUNTIME if windows else ())
    missing = [name for name in required if name not in files]
    if missing:
        raise Failure("package lacks " + ", ".join(missing))
    if manifest.get("missing_license_texts"):
        raise Failure("missing license texts: " + ", ".join(manifest["missing_license_texts"]))


def xwd_red_fraction(data):
    """The share of pixels in an X window dump whose colour is the guest's red."""
    header = struct.unpack(">25I", data[:100])
    size, depth, width, height = header[0], header[3], header[4], header[5]
    byte_order, bits, line, ncolors = header[7], header[11], header[12], header[19]
    if depth != 24 or bits not in (24, 32):
        raise Failure(f"unsupported screen dump: depth {depth}, {bits} bits per pixel")
    pixels = data[size + 12 * ncolors:]
    step = bits // 8
    # An LSBFirst dump stores blue, green, red; MSBFirst the reverse.
    r_at, g_at, b_at = (2, 1, 0) if byte_order == 0 else (step - 3, step - 2, step - 1)
    red = 0
    for y in range(0, height, 4):
        row = pixels[y * line:y * line + width * step]
        for x in range(0, len(row), step):
            r, g, b = row[x + r_at], row[x + g_at], row[x + b_at]
            red += r >= 0xE0 and g <= 0x20 and b <= 0x20
    return red / (width * ((height + 3) // 4))


def boot(package, timeout=120):
    """Open the boot guest in the packaged player and check its save and picture."""
    with tempfile.TemporaryDirectory() as temp:
        temp = Path(temp)
        if package.name.endswith(".AppImage"):
            # Run the AppImage as a player would: its runtime mounts the image.
            command = [temp / package.name]
            shutil.copyfile(package, command[0])
            command[0].chmod(0o755)
        else:
            with tarfile.open(package) as archive:
                archive.extractall(temp / "player", filter="tar")
            command = [temp / "player/bin/pinch64"]
        rom = temp / "boot.z64"
        rom.write_bytes(boot_image(IPL3.read_bytes()))
        profile = temp / "profile"
        env = {k: v for k, v in os.environ.items() if not k.startswith(("QT_", "QML", "LD_"))}
        env["QT_QPA_PLATFORM"] = "xcb"
        log = (temp / "player.log").open("wb")
        player = subprocess.Popen(
            [*command, "--profile", profile, rom],
            stdout=log, stderr=subprocess.STDOUT, env=env,
        )
        try:
            deadline = time.monotonic() + timeout
            saved, picture = False, 0.0
            while time.monotonic() < deadline:
                if player.poll() is not None:
                    raise Failure(f"the player exited early with {player.returncode}")
                saves = list((profile / "saves").glob("*.sav")) if (profile / "saves").is_dir() else []
                if any(save.read_bytes()[:4] == SAVED.to_bytes(4, "big") for save in saves):
                    saved = True
                    dump = subprocess.run(
                        ["xwd", "-root", "-silent"], check=True, capture_output=True, timeout=30
                    ).stdout
                    picture = xwd_red_fraction(dump)
                    if picture > 0.2:
                        break
                time.sleep(1)
            if not saved:
                raise Failure(f"no saved word in the player's save file after {timeout} s")
            if picture <= 0.2:
                raise Failure(f"no guest picture on screen ({picture:.0%} red)")
            player.terminate()
            code = player.wait(30)
            if code != 0:
                raise Failure(f"the player closed with {code}")
        except BaseException:
            if player.poll() is None:
                player.kill()
                player.wait()
            log.close()
            sys.stderr.write((temp / "player.log").read_text(errors="replace")[-4000:])
            raise
        log.close()
        return picture


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("package", type=Path)
    parser.add_argument("--boot", action="store_true", help="open a guest in the packaged Linux player")
    args = parser.parse_args()
    windows = args.package.name.endswith(".zip")
    try:
        check(manifest_of(args.package), windows)
        print(f"checked {args.package.name}: notices, SBOM" + (", Visual C++ runtime" if windows else ""))
        if args.boot:
            if windows or not shutil.which("xwd"):
                raise Failure("--boot needs the Linux package and xwd")
            picture = boot(args.package)
            print(f"booted: saved word found, {picture:.0%} of the screen red, closed cleanly")
    except (Failure, OSError, KeyError, ValueError, subprocess.SubprocessError) as error:
        print(f"check_qt: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
