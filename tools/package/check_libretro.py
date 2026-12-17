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
    the DLL exports, with the map at `debug`. On Windows every export must sit
    in the map at its address, and the map's load address must be the DLL's."""
    if core.suffix == ".so":
        sections = output(["readelf", "-S", str(core)])
        if ".debug_info" in sections or ".debug_line" in sections:
            raise ValueError("the packaged core still has debug information")
        line = output([
            "gdb", "-batch", "-nx", "-iex", "set debuginfod enabled off",
            "-iex", f"set debug-file-directory {debug}",
            "-ex", "info line retro_run", str(core),
        ])
        if "frontend.rs" not in line:
            raise ValueError(f"no source line for retro_run: {line.strip()!r}")
        return line.strip().splitlines()[-1]
    headers = output(["llvm-readobj", "--file-headers", str(core)])
    exports = re.findall(
        r"Name: (\S+)\s+RVA: (0x[0-9A-Fa-f]+)",
        output(["llvm-readobj", "--coff-exports", str(core)]),
    )
    base = re.search(r"ImageBase: (0x[0-9A-Fa-f]+)", headers)
    if not base or "retro_run" not in dict(exports):
        raise ValueError("could not find retro_run in the DLL's exports")
    base = int(base[1], 16)
    text = debug.read_text(encoding="utf-8")
    load = re.search(r"Preferred load address is ([0-9A-Fa-f]+)", text)
    if not load or int(load[1], 16) != base:
        raise ValueError("the map's load address is not the DLL's image base")
    symbols = {}
    for line in text.splitlines():
        fields = line.split()
        # Symbol lines; the section table's lines have a length and a name
        # where symbols have a name and a 64-bit address.
        if (
            len(fields) >= 3
            and re.fullmatch(r"[0-9a-fA-F]{4}:[0-9a-fA-F]{8}", fields[0])
            and re.fullmatch(r"[0-9a-fA-F]{16}", fields[2])
        ):
            symbols.setdefault(fields[1], {})[int(fields[2], 16)] = line.strip()
    for name, rva in exports:
        if base + int(rva, 16) not in symbols.get(name, {}):
            raise ValueError(f"the map has no {name} at {base + int(rva, 16):#x}")
    return symbols["retro_run"][base + int(dict(exports)["retro_run"], 16)]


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
        if manifest.get("build_id") != build_id:
            raise ValueError("the package's build_id does not match its core")
        path = debug_path(core, build_id)
        with zipfile.ZipFile(symbols) as archive:
            record = json.loads(archive.read("SYMBOLS.json"))
            if path not in archive.namelist():
                raise ValueError(f"the symbols archive has no {path} for this core")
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
