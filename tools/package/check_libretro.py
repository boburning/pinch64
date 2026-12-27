#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Verify and load the libretro core from a locally built Pinch64 archive.

With --symbols, also check that the symbols archive belongs to the core and
that it locates `retro_run`: GDB reads its source line on Linux, and on
Windows the linker map gives the address that llvm-readobj finds exported.

With --boot, also boot a small public guest in the extracted core, as a frontend
without a hardware renderer would: libdragon's compatibility IPL3 followed by
code that writes a word to its 32 KiB SRAM through PI DMA, paints the
framebuffer through the CPU and starts the VI. The check requires the word in
the save memory the core shares with the frontend. `--boot picture` also
requires the guest's red picture in the delivered frames, which needs a Vulkan
device on the host: without one the core shows no VI picture.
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
IPL3 = (
    Path(__file__).resolve().parents[2]
    / "crates/pinch64-core/tests/fixtures/libdragon-ipl3-compat.z64"
)
FRAMEBUFFER = 0x0010_0000
# The word the guest saves, from RDRAM 0xC00 to the start of SRAM.
SAVED = 0x5036_3421
SAVED_AT = 0xC00
# Mupen64Plus-Next's save memory layout, as the core shares it: SRAM after
# EEPROM and four Controller Paks, in little-endian host words.
SRAM_OFFSET = 0x800 + 4 * 0x8000
# Two red RGBA5551 pixels (alpha set).
RED = 0xF801_F801
# Libdragon `vi_ntsc_p` (src/vi.h at e356bf3f), 640 pixels of 16 bits.
VI_NTSC = [
    (0x04, FRAMEBUFFER),
    (0x08, 640),
    (0x14, 0x03E5_2239),
    (0x18, 0x0000_020D),
    (0x1C, 0x0000_0C15),
    (0x20, 0x0C15_0C15),
    (0x24, 0x006C_02EC),
    (0x28, 0x0025_01FF),
    (0x2C, 0x000E_0204),
    (0x30, 0x400),
    (0x34, 0x400),
    (0x00, 0x3302),
]


def store(offset, value):
    """`lui`/`ori` of `value` into t1, then `sw t1, offset(t0)`."""
    return [0x3C09_0000 | value >> 16, 0x3529_0000 | value & 0xFFFF, 0xAD09_0000 | offset]


def boot_image(ipl3):
    """The boot guest: `ipl3` followed by MIPS code that saves SAVED to SRAM,
    fills 640x240 16-bit pixels at FRAMEBUFFER with RED, programs the VI and
    idles. The header declares 32 KiB SRAM."""
    words = 640 * 240 // 2
    code = [0x3C08_A000]  # lui t0, uncached RDRAM
    code += store(SAVED_AT, SAVED)
    code += [0x3C08_A460]  # lui t0, PI
    code += store(0x00, SAVED_AT)  # PI_DRAM_ADDR
    code += store(0x04, 0x0800_0000)  # PI_CART_ADDR: SRAM
    code += store(0x08, 3)  # PI_RD_LEN: 4 bytes from RDRAM
    code += [
        0x8D0C_0010,  # wait: lw t4, PI_STATUS(t0)
        0x318C_0001,  # andi t4, DMA_BUSY
        0x1580_FFFD,  # bnez t4, wait
        0x0000_0000,  # nop
        0x340C_0002,  # ori t4, zero, 2
        0xAD0C_0010,  # sw t4, PI_STATUS(t0): clear the interrupt
    ]
    code += [
        0x3C08_A000 | FRAMEBUFFER >> 16,  # lui t0, uncached framebuffer
        0x3C09_0000 | RED >> 16,  # lui t1
        0x3529_0000 | RED & 0xFFFF,  # ori t1
        0x3C0A_0000 | words >> 16,  # lui t2
        0x354A_0000 | words & 0xFFFF,  # ori t2
        0xAD09_0000,  # loop: sw t1, 0(t0)
        0x2508_0004,  # addiu t0, t0, 4
        0x254A_FFFF,  # addiu t2, t2, -1
        0x1540_FFFC,  # bnez t2, loop
        0x0000_0000,  # nop
        0x3C08_A440,  # lui t0, VI
    ]
    for offset, value in VI_NTSC:
        code += store(offset, value)
    code += [0x1000_FFFF, 0x0000_0000]  # idle: b idle; nop
    image = bytearray(ipl3)
    image[0x10:0x14] = (4 * len(code)).to_bytes(4, "big")
    # Libdragon's header extension: 32 KiB SRAM.
    image[0x3C:0x40] = b"EDE\x30"
    for word in code:
        image += word.to_bytes(4, "big")
    return bytes(image)


BOOT = """
import ctypes
import sys

ENVIRONMENT = ctypes.CFUNCTYPE(ctypes.c_bool, ctypes.c_uint, ctypes.c_void_p)
VIDEO = ctypes.CFUNCTYPE(None, ctypes.c_void_p, ctypes.c_uint, ctypes.c_uint, ctypes.c_size_t)
AUDIO = ctypes.CFUNCTYPE(ctypes.c_size_t, ctypes.c_void_p, ctypes.c_size_t)
POLL = ctypes.CFUNCTYPE(None)
INPUT = ctypes.CFUNCTYPE(ctypes.c_int16, ctypes.c_uint, ctypes.c_uint, ctypes.c_uint, ctypes.c_uint)
SET_PIXEL_FORMAT = 10

class GameInfo(ctypes.Structure):
    _fields_ = [
        ("path", ctypes.c_char_p),
        ("data", ctypes.c_void_p),
        ("size", ctypes.c_size_t),
        ("meta", ctypes.c_char_p),
    ]

state = {"format": 0, "frames": 0, "last": None}

@ENVIRONMENT
def environment(command, data):
    # A frontend without a hardware renderer, options or a log interface.
    if command == SET_PIXEL_FORMAT:
        state["format"] = ctypes.cast(data, ctypes.POINTER(ctypes.c_int)).contents.value
        return True
    return False

@VIDEO
def video(data, width, height, pitch):
    if data:
        state["frames"] += 1
        state["last"] = (ctypes.string_at(data, pitch * height), width, height, pitch)

@AUDIO
def audio(data, frames):
    return frames

@POLL
def poll():
    pass

@INPUT
def state_of(port, device, index, id):
    return 0

core = ctypes.CDLL(sys.argv[1])
core.retro_set_environment(environment)
core.retro_set_video_refresh(video)
core.retro_set_audio_sample_batch(audio)
core.retro_set_input_poll(poll)
core.retro_set_input_state(state_of)
core.retro_init()
image = open(sys.argv[2], "rb").read()
buffer = ctypes.create_string_buffer(image, len(image))
game = GameInfo(sys.argv[2].encode(), ctypes.cast(buffer, ctypes.c_void_p), len(image), None)
core.retro_load_game.restype = ctypes.c_bool
if not core.retro_load_game(ctypes.byref(game)):
    sys.exit("the core did not load the boot guest")
for _ in range(120):
    core.retro_run()
core.retro_get_memory_data.restype = ctypes.c_void_p
core.retro_get_memory_size.restype = ctypes.c_size_t
save_size = core.retro_get_memory_size(0)
save = ctypes.string_at(core.retro_get_memory_data(0), save_size) if save_size else b""
core.retro_unload_game()
core.retro_deinit()
sram, saved, picture = int(sys.argv[3]), bytes.fromhex(sys.argv[4]), sys.argv[5] == "picture"
if save[sram:sram + 4] != saved:
    sys.exit(f"expected the guest's saved word {saved.hex()}, found {save[sram:sram + 4].hex()}")
if not state["last"]:
    sys.exit("the core delivered no frame")
if not picture:
    print(f"booted: saved word found, {state['frames']} frames (picture not checked)")
    sys.exit(0)
data, width, height, pitch = state["last"]
x, y = width // 2, height // 2
if state["format"] == 1:  # XRGB8888
    pixel = int.from_bytes(data[y * pitch + 4 * x:][:4], "little")
    rgb = (pixel >> 16 & 0xFF, pixel >> 8 & 0xFF, pixel & 0xFF)
elif state["format"] == 2:  # RGB565
    pixel = int.from_bytes(data[y * pitch + 2 * x:][:2], "little")
    rgb = ((pixel >> 11) << 3, (pixel >> 5 & 0x3F) << 2, (pixel & 0x1F) << 3)
else:
    sys.exit(f"unexpected pixel format {state['format']}")
if not (rgb[0] >= 0xF0 and rgb[1] <= 0x10 and rgb[2] <= 0x10):
    sys.exit(f"expected the red guest picture, found {rgb} at {x},{y} of {width}x{height}")
print(f"booted: {state['frames']} frames, {width}x{height}, red at the centre")
"""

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
# The core also accepts diagnostic bin files that the frontend's .info omits.
extensions = b"z64|n64|v64|bin|ndd|d64|m3u"
if info.library_name != b"Pinch64" or info.valid_extensions != extensions:
    sys.exit(f"unexpected libretro system info: {info.library_name!r}, "
             f"{info.valid_extensions!r}")
commit = info.library_version.decode().partition(" ")[2]
if commit != sys.argv[2][:12]:
    sys.exit(f"the core's version {info.library_version!r} does not name "
             f"the package's commit {sys.argv[2]}")
"""


def check(package, boot=None):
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
            # Every file is listed with its digest, and nothing else is packaged.
            files = manifest["files"]
            if sorted(archive.namelist()) != sorted([*files, "MANIFEST.json"]):
                raise ValueError("the archive's files differ from its manifest")
            for name, digest in files.items():
                if hashlib.sha256(archive.read(name)).hexdigest() != digest:
                    raise ValueError(f"SHA-256 mismatch for {name}")
            for name in ("SBOM.cdx.json", "THIRD_PARTY.md", core, INFO):
                if name not in files:
                    raise ValueError(f"the package has no {name}")
            if manifest.get("missing_license_texts"):
                raise ValueError(
                    "license texts are missing for "
                    + ", ".join(map(str, manifest["missing_license_texts"]))
                )
            for name in (core, INFO):
                (directory / name).write_bytes(archive.read(name))

        env = os.environ.copy()
        for name in ("LD_LIBRARY_PATH", "LD_PRELOAD", "LD_AUDIT"):
            env.pop(name, None)
        # Exiting the child releases the DLL before the extracted files are removed.
        result = subprocess.run(
            [
                sys.executable, "-I", "-c", PROBE, str(directory / core), manifest["commit"],
            ],
            cwd=directory,
            env=env,
        )
        if result.returncode:
            raise ValueError(f"libretro load check exited with status {result.returncode}")
        if boot:
            image = directory / "boot.z64"
            image.write_bytes(boot_image(IPL3.read_bytes()))
            result = subprocess.run(
                [
                    sys.executable, "-I", "-c", BOOT, str(directory / core), str(image),
                    str(SRAM_OFFSET), SAVED.to_bytes(4, "little").hex(), boot,
                ],
                cwd=directory,
                env=env,
                timeout=300,
            )
            if result.returncode:
                raise ValueError(f"libretro boot check exited with status {result.returncode}")
    print(f"verified and loaded {core} ({target})" + (", and booted a guest" if boot else ""))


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
    parser.add_argument(
        "--boot",
        choices=["save", "picture"],
        help="also boot a small guest and check its save, or its save and picture",
    )
    args = parser.parse_args()
    try:
        check(args.archive, args.boot)
        if args.symbols:
            check_symbols(args.archive, args.symbols)
    except (
        KeyError, OSError, TypeError, ValueError, zipfile.BadZipFile,
        subprocess.CalledProcessError, subprocess.TimeoutExpired,
    ) as error:
        sys.exit(f"error: {error}")


if __name__ == "__main__":
    main()
