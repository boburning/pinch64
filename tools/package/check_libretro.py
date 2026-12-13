#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Verify and load the libretro core from a locally built Pinch64 archive."""

import argparse
import hashlib
import json
import os
import subprocess
import sys
import tempfile
import zipfile
from pathlib import Path

CORES = {
    "x86_64-unknown-linux-gnu": "pinch64_libretro.so",
    "x86_64-pc-windows-msvc": "pinch64_libretro.dll",
}
INFO = "pinch64_libretro.info"

PROBE = """
import ctypes
import sys

class SystemInfo(ctypes.Structure):
    _fields_ = [
        ("library_name", ctypes.c_char_p),
        ("library_version", ctypes.c_char_p),
        ("valid_extensions", ctypes.c_char_p),
        ("need_fullpath", ctypes.c_bool),
        ("block_extract", ctypes.c_bool),
    ]

core = ctypes.CDLL(sys.argv[1])
core.retro_api_version.argtypes = []
core.retro_api_version.restype = ctypes.c_uint
version = core.retro_api_version()
if version != 1:
    sys.exit(f"unexpected libretro API version {version}")

core.retro_get_system_info.argtypes = [ctypes.POINTER(SystemInfo)]
core.retro_get_system_info.restype = None
info = SystemInfo()
core.retro_get_system_info(ctypes.byref(info))
if info.library_name != b"Pinch64" or info.valid_extensions != b"z64|n64|v64|bin":
    sys.exit(f"unexpected libretro system info: {info.library_name!r}, "
             f"{info.valid_extensions!r}")
"""


def check(package):
    with tempfile.TemporaryDirectory(prefix="pinch64-libretro-check-") as tmp:
        directory = Path(tmp).resolve()
        with zipfile.ZipFile(package) as archive:
            manifest = json.loads(archive.read("MANIFEST.json"))
            if manifest["format"] != "pinch64-libretro-package/v1":
                raise ValueError("unsupported package manifest format")
            target = manifest["target"]
            if target not in CORES:
                raise ValueError(f"unsupported libretro package target {target!r}")
            core = CORES[target]
            for name in (core, INFO):
                data = archive.read(name)
                if hashlib.sha256(data).hexdigest() != manifest["files"][name]:
                    raise ValueError(f"SHA-256 mismatch for {name}")
                (directory / name).write_bytes(data)

        env = os.environ.copy()
        for name in ("LD_LIBRARY_PATH", "LD_PRELOAD", "LD_AUDIT"):
            env.pop(name, None)
        # Exiting the child releases the DLL before the extracted files are removed.
        result = subprocess.run(
            [sys.executable, "-I", "-c", PROBE, str(directory / core)],
            cwd=directory,
            env=env,
        )
        if result.returncode:
            raise ValueError(f"libretro load check exited with status {result.returncode}")
    print(f"verified and loaded {core} ({target})")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("archive", type=Path, help="locally built libretro ZIP archive")
    args = parser.parse_args()
    try:
        check(args.archive)
    except (KeyError, OSError, TypeError, ValueError, zipfile.BadZipFile) as error:
        sys.exit(f"error: {error}")


if __name__ == "__main__":
    main()
