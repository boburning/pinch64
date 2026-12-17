# SPDX-License-Identifier: GPL-3.0-or-later
"""Check the save-board reproducer on authored excerpts and the real Rust table."""

import contextlib
import hashlib
import importlib.util
import io
from pathlib import Path
import tempfile
import unittest
from unittest import mock

SPEC = importlib.util.spec_from_file_location(
    "save_boards", Path(__file__).with_name("save_boards.py")
)
save_boards = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(save_boards)

# Authored in the pinned file's shape. Line 1 is padding so the entries fall
# inside a test range that starts at line 2.
ARES = """\
  if(id == "ZZZ") {eeprom = 512;}  //outside the range
  if(id == "AAA") {eeprom = 512; cpak = true;}
  if(id == "BBB") {sram = 32_KiB;}
  if(id == "CCC") {flash = 128_KiB; flashModel = "MX29L1100"; rpak = true;}
  if(id == "DDD") {flash = 128_KiB; flashModel = "Unknown";}
  if(id == "EEE") {rpak = true;}
  if(id == "AAA") {cpak = true;}
  if(id == "FFF") {
    if(region_code == 'J') {sram = 32_KiB;}
    eeprom = 2_KiB;
  }
  if(id == "GGG" && region_code == 'J') {eeprom = 512;}
"""

RUST = """\
const BOARDS: [([u8; 3], SaveConfiguration); 4] = [
    (*b"AAA", E4), (*b"BBB", S32), (*b"CCC", MX), (*b"DDD", F),
];
pub(crate) fn retail_save(id: [u8; 3], region: u8, revision: u8) -> Option<SaveConfiguration> {
    match &id {
        b"FFF" if japan => Some(S32),
        b"FFF" => Some(E16),
        b"GGG" if japan => Some(E4),
        _ => BOARDS.binary_search_by_key(&id, |&(board, _)| board).ok().map(|i| BOARDS[i].1),
    }
}
"""


def parsed(ares=ARES, rust=RUST):
    with mock.patch.object(save_boards, "ARES_LINES", (2, 12)):
        return save_boards.parse_ares(ares), save_boards.parse_rust(rust)


class SaveBoards(unittest.TestCase):
    def test_authored_excerpt_matches(self):
        ares, rust = parsed()
        self.assertEqual(ares[0], {"AAA": "E4", "BBB": "S32", "CCC": "MX", "DDD": "F"})
        self.assertEqual(ares[1], {"FFF", "GGG"})
        self.assertEqual(rust[1], {"FFF", "GGG"})
        self.assertEqual(save_boards.compare(ares, rust), [])

    def test_reports_changed_missing_and_extra_boards(self):
        rust = RUST.replace('(*b"CCC", MX)', '(*b"CCC", F)').replace(
            '(*b"AAA", E4), ', ""
        ).replace('(*b"DDD", F)', '(*b"DDD", F), (*b"HHH", E4)')
        self.assertEqual(
            save_boards.compare(*parsed(rust=rust)),
            ["AAA: ares E4, Rust absent", "CCC: ares MX, Rust F", "HHH: ares absent, Rust E4"],
        )

    def test_reports_conditional_differences(self):
        rust = RUST.replace('        b"GGG" if japan => Some(E4),\n', "").replace(
            '(*b"DDD", F)', '(*b"DDD", F), (*b"GGG", E4)'
        ).replace("; 4]", "; 5]")
        self.assertEqual(
            save_boards.compare(*parsed(rust=rust)),
            [
                "GGG: ares absent, Rust E4",
                "GGG: conditional only in ares",
                "GGG: conditional in ares but unconditional in BOARDS",
            ],
        )

    def test_rejects_two_chips_for_one_board(self):
        with self.assertRaisesRegex(ValueError, "two save chips"):
            parsed(ares=ARES.replace('{cpak = true;}', '{sram = 32_KiB;}'))

    def test_reports_a_guarded_rust_arm_for_a_board(self):
        rust = RUST.replace('        b"GGG" if japan', '        b"AAA" if revision == 1 => Some(S32),\n        b"GGG" if japan')
        self.assertIn("AAA: conditional only in Rust", save_boards.compare(*parsed(rust=rust)))

    def test_rejects_unrecognized_entries(self):
        with self.assertRaisesRegex(ValueError, "unrecognized entry"):
            parsed(ares=ARES.replace('if(id == "BBB")', 'if(id == "BBB" || id == "HHH")'))
        rust = RUST.replace("; 4]", "; 5]").replace(
            '(*b"DDD", F)', '(*b"DDD", F), (*b"HHH", SaveConfiguration::Sram(SRAM_BYTES))'
        )
        with self.assertRaisesRegex(ValueError, "unrecognized form"):
            parsed(rust=rust)

    def test_rejects_unordered_rust_keys(self):
        rust = RUST.replace('(*b"AAA", E4), (*b"BBB", S32)', '(*b"BBB", S32), (*b"AAA", E4)')
        with self.assertRaisesRegex(ValueError, "strictly ordered"):
            parsed(rust=rust)

    def test_refuses_an_unpinned_source(self):
        with tempfile.TemporaryDirectory() as scratch:
            path = Path(scratch, "nintendo-64.cpp")
            path.write_text(ARES)
            stderr = io.StringIO()
            with contextlib.redirect_stderr(stderr):
                self.assertEqual(save_boards.main([str(path)]), 2)
            self.assertIn(hashlib.sha256(ARES.encode()).hexdigest(), stderr.getvalue())

    def test_checked_in_table_parses(self):
        boards, arms = save_boards.parse_rust(save_boards.RUST_TABLE.read_text(encoding="utf-8"))
        self.assertEqual(len(boards), 176)
        self.assertEqual(arms, {"NSM", "NWR", "NK4", "N3H", "ND3", "ND4", "NDK", "NWT"})
        self.assertEqual(set(boards.values()), {"E4", "E16", "S32", "S96", "F", "MX"})


if __name__ == "__main__":
    unittest.main()
