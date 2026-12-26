# SPDX-License-Identifier: GPL-3.0-or-later
"""Check the Rumble Pak table reproducer on authored excerpts and the real table."""

import contextlib
import hashlib
import importlib.util
import io
from pathlib import Path
import tempfile
import unittest

SPEC = importlib.util.spec_from_file_location(
    "rumble_games", Path(__file__).with_name("rumble_games.py")
)
rumble_games = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(rumble_games)

# Authored in the pinned file's shape.
ARES = """\
  if(id == "AAA") {eeprom = 512; rpak = true;}
  if(id == "BBB") {sram = 32_KiB; cpak = true;}
  if(id == "CCC") {cpak = true; rpak = true;}
  if(id == "DDD") {flash = 128_KiB; cpak = true; rpak = true;}
  if(id == "EEE") {
    if(region_code == 'J') {eeprom = 2_KiB; rpak = true;}
    else {cpak = true;}
  }
  if(id == "FFF") {
    eeprom = 512;
  }
"""

RUST = """\
const GAMES: [[u8; 3]; 2] = [
    *b"AAA", *b"DDD",
];
pub(crate) fn uses_rumble(id: [u8; 3], region: u8, revision: u8) -> bool {
    match &id {
        b"EEE" => region == b'J',
        _ => GAMES.binary_search(&id).is_ok(),
    }
}
"""


def problems(ares=ARES, rust=RUST):
    return rumble_games.compare(rumble_games.parse_ares(ares), rumble_games.parse_rust(rust))


class RumbleGames(unittest.TestCase):
    def test_authored_excerpt_matches(self):
        self.assertEqual(rumble_games.parse_ares(ARES), ({"AAA", "DDD"}, {"EEE"}))
        self.assertEqual(problems(), [])

    def test_reports_each_difference(self):
        rust = RUST.replace('*b"AAA"', '*b"BBB"').replace('b"EEE"', 'b"FFF"')
        self.assertEqual(
            problems(rust=rust),
            [
                "AAA: game only in ares",
                "BBB: game only in Rust",
                "EEE: conditional ID only in ares",
                "FFF: conditional ID only in Rust",
            ],
        )

    def test_rejects_malformed_tables(self):
        with self.assertRaisesRegex(ValueError, "unrecognized form"):
            problems(rust=RUST.replace("; 2]", "; 3]"))
        with self.assertRaisesRegex(ValueError, "strictly ordered"):
            problems(rust=RUST.replace('*b"AAA", *b"DDD"', '*b"DDD", *b"AAA"'))

    def test_refuses_an_unpinned_source(self):
        with tempfile.TemporaryDirectory() as scratch:
            path = Path(scratch, "nintendo-64.cpp")
            path.write_text(ARES)
            stderr = io.StringIO()
            with contextlib.redirect_stderr(stderr):
                self.assertEqual(rumble_games.main([str(path)]), 2)
            self.assertIn(hashlib.sha256(ARES.encode()).hexdigest(), stderr.getvalue())

    def test_checked_in_table_parses(self):
        games, arms = rumble_games.parse_rust(rumble_games.RUST_TABLE.read_text(encoding="utf-8"))
        self.assertEqual(len(games), 114)
        self.assertEqual(arms, {"NK4", "N3H", "ND3", "ND4", "NSM", "NWR"})


if __name__ == "__main__":
    unittest.main()
