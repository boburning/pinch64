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


def interface(bank):
    """Compare the resolver and reflection per request, including aliased modules."""
    source = bank.read_text(encoding="utf-8")
    reflection = re.compile(r"static const uint8_t reflection_bank\[\]\s*=\s*\{([^}]+)\};")
    section = reflection.search(source)
    if not section:
        raise ValueError("missing reflection bank")
    data = bytes(int(value, 16) for value in re.findall(WORD, section[1]))
    records = []

    def expand(match):
        offset, size = map(int, match.groups())
        if not size or offset + size > len(data):
            raise ValueError("invalid reflection range")
        records.append(data[offset:offset + size])
        return "reflection_record"

    shape = reflection.sub("", BANK.sub("", source))
    shape = re.sub(r"reflection_bank \+ (\d+), (\d+)", expand, shape)
    if len(records) != len(REQUEST.findall(source)):
        raise ValueError("expected reflection for each request")
    return re.sub(r"spirv_bank \+ \d+, \d+,", "module_range,", shape), records


def subgroup_only(bank):
    """An aliased module must be safe for the least demanding request."""
    source = bank.read_text(encoding="utf-8")
    fixed, subgroup = set(), set()
    previous = 0
    for request in REQUEST.finditer(source):
        condition = f'resolver("{request[1]}", "SUBGROUP") == 1'
        offsets = subgroup if condition in source[previous:request.start()] else fixed
        offsets.add(int(request[2]))
        previous = request.end()
    return subgroup - fixed


def check_storage32(disassembler, name, module, subgroup):
    report = subprocess.run(
        [disassembler, "--raw-id", "-"], input=module, capture_output=True, check=True
    ).stdout.decode()
    allowed = {"Shader", "ImageQuery", "SampledBuffer"}
    if subgroup:
        allowed.update({
            "GroupNonUniform", "GroupNonUniformVote",
            "GroupNonUniformBallot", "GroupNonUniformArithmetic",
        })
    unexpected = set(re.findall(r"OpCapability (\w+)", report)) - allowed
    widths = set(re.findall(r"OpType(?:Int|Float) (\d+)", report)) - {"32"}
    if unexpected or widths:
        raise ValueError(
            f"{name}: unexpected capabilities {sorted(unexpected)} or widths {sorted(widths)}"
        )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("bank", type=Path, nargs="?", default=DEFAULT_BANK)
    parser.add_argument(
        "--storage32", action="store_true",
        help="also check 32-bit types, capabilities and reflection against the default bank",
    )
    args = parser.parse_args()
    disassembler = shutil.which("spirv-dis")
    if args.storage32 and disassembler is None:
        parser.error("the storage32 audit requires spirv-dis on PATH")
    validator = shutil.which("spirv-val")
    if validator is None:
        parser.error("spirv-val is required on PATH (Khronos SPIRV-Tools or Vulkan SDK)")

    try:
        modules = read_modules(args.bank)
        if args.storage32 and interface(DEFAULT_BANK) != interface(args.bank):
            raise ValueError("storage32 changed the default shader interface")
        optional = subgroup_only(args.bank) if args.storage32 else set()
        failed = 0
        for name, offset, module in modules:
            result = subprocess.run(
                [validator, "--target-env", "vulkan1.1", "-"],
                input=module,
                stdout=subprocess.PIPE,
                stderr=subprocess.STDOUT,
                check=False,
            )
            if args.storage32 and not result.returncode:
                check_storage32(disassembler, name, module, offset in optional)
            if result.returncode:
                failed += 1
                detail = result.stdout.decode(errors="replace").strip()
                print(
                    f"{name} at word {offset} (exit {result.returncode})\n{detail}",
                    file=sys.stderr,
                )
    except (OSError, ValueError, subprocess.CalledProcessError) as exc:
        parser.exit(1, f"{args.bank}: {exc}\n")

    print(f"Vulkan 1.1 SPIR-V validation: {len(modules)} modules, {failed} failed")
    return int(failed != 0)


if __name__ == "__main__":
    sys.exit(main())
