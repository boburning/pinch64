# SPDX-License-Identifier: GPL-3.0-or-later

"""Check the exact nested and ordinary control words in both linked ROM inputs."""
from argparse import ArgumentParser
from hashlib import file_digest
from pathlib import Path
import re
import subprocess

ROOT = Path(__file__).resolve().parent


def output(tool, *args):
    return subprocess.check_output([tool, *args], text=True)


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
            expected = {
                branch: branch_word,
                branch + 4: 0x25080001,
                branch + 8: 0x25290001,
                branch + 36: 0x254a0001,
                outer: 0x256b0001,
                outer + 4: 0x258c0001,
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
    rom = ROOT/f"{binary}.z64"
    with rom.open("rb") as stream:
        if stream.read(4) != bytes.fromhex("80371240"):
            raise ValueError(f"{rom.name} does not have a big-endian N64 header")
        stream.seek(0)
        print(file_digest(stream, "sha256").hexdigest(), rom.name)


if __name__ == "__main__":
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("sdk", type=Path, help="installed libdragon SDK directory")
    sdk = parser.parse_args().sdk
    for name in ("slot-beq", "slot-bgezal"):
        inspect(name, sdk)
