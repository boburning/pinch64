# SPDX-License-Identifier: GPL-3.0-or-later

"""Check the exact nested and ordinary control words in both linked ROM inputs."""
from argparse import ArgumentParser
from hashlib import sha256
from pathlib import Path
import re
import subprocess
from tempfile import TemporaryDirectory

ROOT = Path(__file__).resolve().parent


def output(tool, *args):
    return subprocess.check_output([tool, *args], text=True)


def verify_rom(binary, sdk, elf):
    rom = ROOT / f"{binary}.z64"
    data = rom.read_bytes()
    if data[:4] != bytes.fromhex("80371240"):
        raise ValueError(f"{rom.name} does not have a big-endian N64 header")
    title = data[0x20:0x34].rstrip(b"\0 ")
    expected_title = f"VR4300 Slot {binary.removeprefix('slot-').upper()}".encode()
    if title != expected_title:
        raise ValueError(f"{rom.name} has title {title!r}, expected {expected_title!r}")

    # The libdragon IPL3 loads the first aligned ELF it finds after its header.
    elf_offsets = range(0x1000, len(data), 0x100)
    offset = next((n for n in elf_offsets if data[n:n + 4] == b"\x7fELF"), None)
    if offset is None:
        raise ValueError(f"{rom.name} does not contain an aligned ELF")
    with TemporaryDirectory() as directory:
        packed = Path(directory) / elf.name
        output(sdk / "bin/mips64-elf-strip", "-s", "-o", packed, elf)
        output(sdk / "bin/n64elfcompress", "-c", "1", "-o", directory, packed)
        expected = packed.read_bytes()
    if data[offset:offset + len(expected)] != expected:
        raise ValueError(f"{rom.name} does not contain the checked ELF payload")
    print(sha256(data).hexdigest(), rom.name)


def inspect(binary, sdk):
    elf = ROOT/"build"/f"{binary}.elf"
    symbols = {}
    for line in output(sdk/"bin/mips64-elf-nm", "-n", "--defined-only", elf).splitlines():
        match = re.fullmatch(r"([0-9a-f]+) [A-Za-z] (\w+)", line)
        if match:
            symbols[match[2]] = int(match[1], 16)
    words = {}
    for line in output(sdk/"bin/mips64-elf-objdump", "-d", elf).splitlines():
        match = re.match(r"^\s*([0-9a-f]+):\s+([0-9a-f]{8})\b", line)
        if match:
            words[int(match[1], 16)] = int(match[2], 16)
    for op, branch_word, argument in (("beq", 0x10800008, 0x24040001),
                                      ("bgezal", 0x04910008, 0x2404ffff)):
        for nested in (False, True):
            stem = f"{'nested' if nested else 'ordinary'}_{op}"
            branch = symbols[f"{stem}_branch"]
            outer = symbols[f"{stem}_outer"]
            capture = symbols[f"{stem}_capture"]
            capture_jump = 0x08000000 | ((capture >> 2) & 0x03ffffff)
            expected = {
                branch: branch_word,
                branch + 4: 0x25080001,
                branch + 8: 0x25290001,
                branch + 36: 0x254a0001,
                outer: 0x256b0001,
                outer + 4: 0x258c0001,
                outer + 8: capture_jump,
                outer + 32: 0x25ad0001,
                outer + 36: 0x25ce0001,
                outer + 40: capture_jump,
                capture: 0xaf080000,
                branch - (8 if nested else 4): argument,
            }
            if nested:
                expected[branch - 4] = 0x08000000 | ((outer >> 2) & 0x03ffffff)
            for address, word in expected.items():
                actual = words.get(address)
                if actual != word:
                    found = "missing" if actual is None else f"0x{actual:08x}"
                    raise ValueError(
                        f"{binary} {stem} at 0x{address:08x}, expected 0x{word:08x}, found {found}"
                    )
            print(binary, stem, f"branch {branch:08x} word {branch_word:08x} outer {outer:08x}")
    verify_rom(binary, sdk, elf)


if __name__ == "__main__":
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("sdk", type=Path, help="installed libdragon SDK directory")
    sdk = parser.parse_args().sdk
    for name in ("slot-beq", "slot-bgezal"):
        inspect(name, sdk)
