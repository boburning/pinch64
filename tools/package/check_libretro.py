#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Verify and load the libretro core from a locally built Pinch64 archive.

With --symbols, also check that the symbols archive belongs to the core and
that it locates `retro_run`: GDB reads its source line on Linux, and on
Windows the linker map gives the address that llvm-readobj finds exported.
"""

import argparse
import hashlib
import json
import os
import re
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


def output(cmd):
    return subprocess.run(
        cmd, check=True, text=True, stdout=subprocess.PIPE, env={**os.environ, "LC_ALL": "C"}
    ).stdout


def retro_run_line(core, debug):
    """Where the symbols put `retro_run`: GDB's source line on Linux, with
    the debug files under `debug`; on Windows the map's entry at the address
    the DLL exports, with the map at `debug`."""
    if core.suffix == ".so":
        line = output([
            "gdb", "-batch", "-nx", "-iex", f"set debug-file-directory {debug}",
            "-ex", "info line retro_run", str(core),
        ])
        if "frontend.rs" not in line:
            raise ValueError(f"no source line for retro_run: {line.strip()!r}")
        return line.strip().splitlines()[-1]
    headers = output(["llvm-readobj", "--file-headers", str(core)])
    exports = output(["llvm-readobj", "--coff-exports", str(core)])
    base = re.search(r"ImageBase: (0x[0-9A-Fa-f]+)", headers)
    rva = re.search(r"Name: retro_run\s+RVA: (0x[0-9A-Fa-f]+)", exports)
    if not base or not rva:
        raise ValueError("could not find retro_run in the DLL's exports")
    address = int(base[1], 16) + int(rva[1], 16)
    for line in debug.read_text(encoding="utf-8").splitlines():
        fields = line.split()
        if len(fields) >= 3 and fields[1] == "retro_run" and int(fields[2], 16) == address:
            return line.strip()
    raise ValueError(f"the map has no retro_run at {address:#x}")


def symbols_key(core):
    """The build ID the symbols archive must be filed under, read from the
    core with the toolchain's tools: the ELF build ID note on Linux; on
    Windows the symbol server key, the header time stamp as 8 uppercase hex
    digits followed by the image size in lowercase hex."""
    if core.suffix == ".so":
        found = re.search(r"Build ID: ([0-9a-f]+)", output(["readelf", "-n", str(core)]))
        if not found:
            raise ValueError("the core has no build ID")
        return found[1]
    headers = output(["llvm-readobj", "--file-headers", str(core)])
    stamp = re.search(r"TimeDateStamp: .*\((0x[0-9A-Fa-f]+)\)", headers)
    size = re.search(r"SizeOfImage: (\d+)", headers)
    if not stamp or not size:
        raise ValueError("could not read the DLL's time stamp and image size")
    return "%08X%x" % (int(stamp[1], 16), int(size[1]))


def debug_path(core, build_id):
    """Where the symbols archive keeps the core's symbols."""
    if core.endswith(".so"):
        return f".build-id/{build_id[:2]}/{build_id[2:]}.debug"
    return f"{core}/{build_id}/{Path(core).stem}.map"


def check_symbols(package, symbols):
    with zipfile.ZipFile(package) as archive:
        manifest = json.loads(archive.read("MANIFEST.json"))
        core = CORES[manifest["target"]]
        core_data = archive.read(core)
    with tempfile.TemporaryDirectory(prefix="pinch64-libretro-symbols-") as tmp:
        directory = Path(tmp).resolve()
        (directory / core).write_bytes(core_data)
        build_id = symbols_key(directory / core)
        with zipfile.ZipFile(symbols) as archive:
            record = json.loads(archive.read("SYMBOLS.json"))
            path = debug_path(core, build_id)
            debug = archive.read(path)
        expected = {
            "format": "pinch64-libretro-symbols/v1",
            "core": core,
            "target": manifest["target"],
            "commit": manifest["commit"],
            "core_sha256": hashlib.sha256(core_data).hexdigest(),
            "build_id": build_id,
            "debug_file": path,
            "debug_sha256": hashlib.sha256(debug).hexdigest(),
        }
        if manifest.get("build_id") != build_id:
            raise ValueError("the package's build_id does not match its core")
        for key, value in expected.items():
            if record.get(key) != value:
                raise ValueError(f"the symbols archive's {key} does not match the package")
        debug_file = directory / "debug" / path
        debug_file.parent.mkdir(parents=True)
        debug_file.write_bytes(debug)
        found = retro_run_line(
            directory / core, debug_file if core.endswith(".dll") else directory / "debug"
        )
    print(f"symbols {record['build_id']} match {core}: {found}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("archive", type=Path, help="locally built libretro ZIP archive")
    parser.add_argument("--symbols", type=Path, help="the package's symbols archive")
    args = parser.parse_args()
    try:
        check(args.archive)
        if args.symbols:
            check_symbols(args.archive, args.symbols)
    except (
        KeyError, OSError, TypeError, ValueError, zipfile.BadZipFile,
        subprocess.CalledProcessError,
    ) as error:
        sys.exit(f"error: {error}")


if __name__ == "__main__":
    main()
