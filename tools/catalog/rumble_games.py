# SPDX-License-Identifier: GPL-3.0-or-later
"""Reproduce the Rumble Pak game table from its pinned ares source.

crates/pinch64-host/src/rumble_games.rs lists the retail games that ares
mia/medium/nintendo-64.cpp at v134 marks with both a save chip and a Rumble
Pak. This script reads a local copy of that file, checks its digest, and
compares it with the Rust table:

- every single-line `if(id == "XYZ") {...}` entry with both must appear in
  GAMES, and GAMES must have no others;
- the IDs whose multi-line block sets a Rumble Pak must match the explicit
  arms of `uses_rumble`. Their conditions are reviewed by hand.

It needs no network access and prints the same result for the same inputs.
"""

import argparse
import hashlib
import re
import sys
from pathlib import Path

ARES_TAG = "v134"
ARES_PATH = "mia/medium/nintendo-64.cpp"
ARES_SHA256 = "37bd9096162e25f22ea6a88f8300cec57cd7cceb738c7d54b8dee7a370bab9f5"
RUST_TABLE = Path(__file__).resolve().parents[2] / "crates/pinch64-host/src/rumble_games.rs"

SINGLE = re.compile(r'^\s*if\(id == "(\w{3})"\)\s*\{([^}\n]*)\}', re.MULTILINE)
# A block opens at the end of its line and closes at the same indentation.
BLOCK = re.compile(r'^( *)if\(id == "(\w{3})"\) \{ *\n(.*?)^\1\}', re.MULTILINE | re.DOTALL)
SAVE = re.compile(r"\b(?:eeprom|sram|flash) = ")
RUMBLE = "rpak = true"
GAME = re.compile(r'\*b"(\w{3})"')


def parse_ares(text):
    """Return (unconditional games, conditional IDs)."""
    games = {
        game for game, body in SINGLE.findall(text) if RUMBLE in body and SAVE.search(body)
    }
    conditional = {game for _, game, body in BLOCK.findall(text) if RUMBLE in body}
    return games, conditional


def parse_rust(text):
    """Return (GAMES, explicit uses_rumble arms) from rumble_games.rs."""
    table = text.split("const GAMES", 1)[1].split("\n];", 1)[0]
    games = GAME.findall(table)
    declared = re.search(r"\]; (\d+)\]", table)
    if not declared or int(declared.group(1)) != len(games) or table.count('b"') != len(games):
        raise ValueError("GAMES has entries in an unrecognized form")
    if games != sorted(set(games)):
        raise ValueError("GAMES is not strictly ordered")
    body = text.split("fn uses_rumble", 1)[1].split("_ =>", 1)[0]
    return set(games), set(re.findall(r'b"(\w{3})"', body))


def compare(ares, rust):
    """List the differences between the parsed ares and Rust tables."""
    problems = []
    for kind, expected, actual in zip(("game", "conditional ID"), ares, rust):
        problems += [f"{game}: {kind} only in ares" for game in sorted(expected - actual)]
        problems += [f"{game}: {kind} only in Rust" for game in sorted(actual - expected)]
    return problems


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("ares", type=Path, help=f"local copy of {ARES_PATH} at {ARES_TAG}")
    parser.add_argument("--rust", type=Path, default=RUST_TABLE, help="rumble_games.rs to check")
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
    print(f"match: {len(rust[0])} games, {len(rust[1])} conditional IDs")
    return 0


if __name__ == "__main__":
    sys.exit(main())
