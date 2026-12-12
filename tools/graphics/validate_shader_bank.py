#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later

"""Pass each embedded paraLLEl-RDP module to Khronos spirv-val."""

import argparse
from pathlib import Path
import re
import shutil
import struct
import subprocess
import sys


BANK = re.compile(r"static const uint32_t spirv_bank\[\]\s*=\s*\{([^}]+)\};")
WORD = r"0x[0-9a-fA-F]{1,8}"
WORDS = re.compile(rf"(?:\s*{WORD}u?\s*,)+\s*")
REQUEST = re.compile(
    r"this->([\w\[\]]+)\s*=\s*device\.request_(?:program|shader)"
    r"\(spirv_bank\s*\+\s*(\d+)\s*,\s*(\d+)\s*,\s*&layout\);"
)
DEFAULT_BANK = (
    Path(__file__).resolve().parents[2] / "crates/pinch64-rdp/generated/slangmosh.hpp"
)


def read_modules(bank):
    source = bank.read_text(encoding="utf-8")
    section = BANK.search(source)
    if not section or not WORDS.fullmatch(section[1]):
        raise ValueError("expected an embedded slangmosh word array")
    words = [int(word, 16) for word in re.findall(WORD, section[1])]
    requests = REQUEST.findall(source)
    if not requests or len(requests) + 1 != len(re.findall(r"\bspirv_bank\b", source)):
        raise ValueError("expected every shader request to identify a bank range")

    ranges = {}
    for name, offset, size in requests:
        ranges.setdefault((int(offset), int(size)), set()).add(name)

    end = 0
    modules = []
    for (offset, size), names in sorted(ranges.items()):
        if offset != end or size < 20 or size % 4 or offset + size // 4 > len(words):
            raise ValueError(f"invalid or noncontiguous module range at word {offset}")
        end = offset + size // 4
        module = struct.pack(f"<{size // 4}I", *words[offset:end])
        modules.append((", ".join(sorted(names)), offset, module))
    if end != len(words):
        raise ValueError("shader requests do not cover the whole bank")
    return modules


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("bank", type=Path, nargs="?", default=DEFAULT_BANK)
    args = parser.parse_args()
    validator = shutil.which("spirv-val")
    if validator is None:
        parser.error("spirv-val is required on PATH (Khronos SPIRV-Tools or Vulkan SDK)")

    try:
        modules = read_modules(args.bank)
        failed = 0
        for name, offset, module in modules:
            result = subprocess.run(
                [validator, "--target-env", "vulkan1.1", "-"],
                input=module,
                stdout=subprocess.PIPE,
                stderr=subprocess.STDOUT,
                check=False,
            )
            if result.returncode:
                failed += 1
                detail = result.stdout.decode(errors="replace").strip()
                print(
                    f"{name} at word {offset} (exit {result.returncode})\n{detail}",
                    file=sys.stderr,
                )
    except (OSError, ValueError) as exc:
        parser.exit(1, f"{args.bank}: {exc}\n")

    print(f"Vulkan 1.1 SPIR-V validation: {len(modules)} modules, {failed} failed")
    return int(failed != 0)


if __name__ == "__main__":
    sys.exit(main())
