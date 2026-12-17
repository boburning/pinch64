# SPDX-License-Identifier: GPL-3.0-or-later
"""Reproduce the retail save-board table from its pinned ares source.

crates/pinch64-core/src/save_boards.rs copies the save chips from ares
mia/medium/nintendo-64.cpp at 99a40a48677075c4b6b120ef69c656fe48fbed98,
lines 292-749. This script reads a local copy of that file, checks its
digest, and compares it with the Rust table:

- every single-line `if(id == "XYZ") {...}` entry that sets a save chip
  must appear in BOARDS with the same chip, and BOARDS must have no others;
- the IDs that ares handles in a multi-line block or with an extra
  condition must match the explicit arms of `retail_save`. Their chips and
  conditions are reviewed by hand.

It needs no network access and prints the same result for the same inputs.
"""

import argparse
import hashlib
import re
import sys
from pathlib import Path

ARES_COMMIT = "99a40a48677075c4b6b120ef69c656fe48fbed98"
ARES_PATH = "mia/medium/nintendo-64.cpp"
ARES_SHA256 = "78dd779ccf6d7adcfc3fdcbf7dbf6016093b20b5390ce18c573f6773e8b73d4d"
ARES_LINES = (292, 749)
RUST_TABLE = Path(__file__).resolve().parents[2] / "crates/pinch64-core/src/save_boards.rs"

SINGLE = re.compile(r'\s*if\(id == "(\w{3})"\)\s*\{([^}]*)\}')
CONDITIONAL = re.compile(r'\s*if\(id == "(\w{3})"(\)\s*\{\s*$|\s*&&)')
BOARD = re.compile(r'\(\*b"(\w{3})", (\w+)\)')


def chip(body):
    """Return the Rust constant for the save chip an ares entry sets, or None."""
    chips = []
    if "eeprom = 512" in body:
        chips.append("E4")
    if "eeprom = 2_KiB" in body:
        chips.append("E16")
    if "sram = 32_KiB" in body:
        chips.append("S32")
    if "sram = 96_KiB" in body:
        chips.append("S96")
    if "flash = 128_KiB" in body:
        chips.append("MX" if 'flashModel = "MX29L1100"' in body else "F")
    if len(chips) > 1:
        raise ValueError(f"more than one save chip: {body.strip()}")
    return chips[0] if chips else None


def parse_ares(text):
    """Return (unconditional boards, conditional IDs) from the pinned lines."""
    first, last = ARES_LINES
    boards = {}
    conditional = set()
    for number, line in enumerate(text.splitlines()[first - 1 : last], first):
        if match := CONDITIONAL.match(line):
            conditional.add(match.group(1))
            continue
        if not (match := SINGLE.match(line)):
            if "id ==" in line:
                raise ValueError(f"line {number}: unrecognized entry: {line.strip()}")
            continue
        board, save = match.group(1), chip(match.group(2))
        if save is None:
            continue
        if boards.get(board, save) != save:
            raise ValueError(f"line {number}: {board} has two save chips")
        boards[board] = save
    return boards, conditional


def parse_rust(text):
    """Return (BOARDS, explicit retail_save arms) from save_boards.rs."""
    table = text.split("const BOARDS", 1)[1].split("];", 1)[0]
    pairs = BOARD.findall(table)
    declared = re.search(r"\); (\d+)\]", table)
    if not declared or int(declared.group(1)) != len(pairs) or table.count('*b"') != len(pairs):
        raise ValueError("BOARDS has entries in an unrecognized form")
    keys = [board for board, _ in pairs]
    if keys != sorted(set(keys)):
        raise ValueError("BOARDS keys are not strictly ordered")
    body = text.split("fn retail_save", 1)[1].split("_ =>", 1)[0]
    arms = set(re.findall(r'b"(\w{3})"', body))
    return dict(pairs), arms


def compare(ares, rust):
    """List the differences between the parsed ares and Rust tables."""
    (ares_boards, ares_conditional), (rust_boards, rust_arms) = ares, rust
    problems = []
    for board in sorted(ares_boards.keys() | rust_boards.keys()):
        expected, actual = ares_boards.get(board), rust_boards.get(board)
        if expected != actual:
            problems.append(f"{board}: ares {expected or 'absent'}, Rust {actual or 'absent'}")
    for board in sorted(ares_conditional ^ rust_arms):
        where = "ares" if board in ares_conditional else "Rust"
        problems.append(f"{board}: conditional only in {where}")
    for board in sorted(ares_conditional & rust_boards.keys()):
        problems.append(f"{board}: conditional in ares but unconditional in BOARDS")
    return problems


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("ares", type=Path, help=f"local copy of {ARES_PATH} at {ARES_COMMIT}")
    parser.add_argument("--rust", type=Path, default=RUST_TABLE, help="save_boards.rs to check")
    args = parser.parse_args(argv)

    data = args.ares.read_bytes()
    digest = hashlib.sha256(data).hexdigest()
    if digest != ARES_SHA256:
        print(f"{args.ares}: SHA-256 {digest}, expected {ARES_SHA256}", file=sys.stderr)
        return 2
    ares = parse_ares(data.decode("utf-8"))
    rust = parse_rust(args.rust.read_text(encoding="utf-8"))
    if problems := compare(ares, rust):
        print("\n".join(problems))
        return 1
    print(f"match: {len(rust[0])} unconditional boards, {len(rust[1])} conditional IDs")
    return 0


if __name__ == "__main__":
    sys.exit(main())
