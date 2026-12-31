// SPDX-License-Identifier: GPL-3.0-or-later AND ISC
//
// The save-board facts below are taken from ares,
// mia/medium/nintendo-64.cpp at commit
// 99a40a48677075c4b6b120ef69c656fe48fbed98, lines 292-749:
//
//   Copyright (c) 2004-2025 ares team, Near et al
//
//   Permission to use, copy, modify, and/or distribute this software for any
//   purpose with or without fee is hereby granted, provided that the above
//   copyright notice and this permission notice appear in all copies.
//
//   THE SOFTWARE IS PROVIDED "AS IS" AND THE AUTHOR DISCLAIMS ALL WARRANTIES
//   WITH REGARD TO THIS SOFTWARE INCLUDING ALL IMPLIED WARRANTIES OF
//   MERCHANTABILITY AND FITNESS. IN NO EVENT SHALL THE AUTHOR BE LIABLE FOR
//   ANY SPECIAL, DIRECT, INDIRECT, OR CONSEQUENTIAL DAMAGES OR ANY DAMAGES
//   WHATSOEVER RESULTING FROM LOSS OF USE, DATA OR PROFITS, WHETHER IN AN
//   ACTION OF CONTRACT, NEGLIGENCE OR OTHER TORTIOUS ACTION, ARISING OUT OF
//   OR IN CONNECTION WITH THE USE OR PERFORMANCE OF THIS SOFTWARE.

//! Save hardware on retail cartridge boards, keyed by the header's
//! three-character game ID at 0x3b. Retail headers do not declare their
//! save chip, so the board must be recognized.
//!
//! `cargo xtask catalog save-boards` reproduces `BOARDS` and the conditional
//! IDs from a local copy of the pinned ares file.

use crate::cartridge::{
    BANKED_SRAM_BYTES, EEPROM_4K_BYTES, EEPROM_16K_BYTES, SRAM_BYTES, SaveConfiguration,
};
use crate::flash::Model;

const E4: SaveConfiguration = SaveConfiguration::Eeprom(EEPROM_4K_BYTES);
const E16: SaveConfiguration = SaveConfiguration::Eeprom(EEPROM_16K_BYTES);
const S32: SaveConfiguration = SaveConfiguration::Sram(SRAM_BYTES);
const S96: SaveConfiguration = SaveConfiguration::Sram(BANKED_SRAM_BYTES);
// Keep the Matsushita behavior for boards with an unknown flash model.
const F: SaveConfiguration = SaveConfiguration::Flash(Model::Matsushita);
const MX: SaveConfiguration = SaveConfiguration::Flash(Model::Mx29l1100);

/// Boards whose save chip does not depend on region or revision, sorted by ID.
#[rustfmt::skip]
const BOARDS: [([u8; 3], SaveConfiguration); 176] = [
    (*b"CDZ", S96), (*b"CFZ", S32), (*b"CLB", E4), (*b"CP2", F), (*b"CPS", S32), (*b"CZL", S32),
    (*b"N3D", E16), (*b"NA2", S32), (*b"NAB", E4), (*b"NAD", E4), (*b"NAF", MX), (*b"NAG", E4),
    (*b"NAL", S32), (*b"NB5", S32), (*b"NB6", E4), (*b"NB7", E16), (*b"NBC", E4), (*b"NBD", E4),
    (*b"NBH", E4), (*b"NBK", E4), (*b"NBM", E4), (*b"NBN", E4), (*b"NBV", E4), (*b"NCC", MX),
    (*b"NCG", E4), (*b"NCH", E4), (*b"NCK", MX), (*b"NCR", E4), (*b"NCT", E4), (*b"NCU", E4),
    (*b"NCV", F), (*b"NCW", E16), (*b"NCX", E4), (*b"NCZ", E16), (*b"ND2", E16), (*b"ND6", E16),
    (*b"NDA", F), (*b"NDO", E16), (*b"NDP", F), (*b"NDQ", E4), (*b"NDR", E4), (*b"NDU", E4),
    (*b"NDY", E4), (*b"NEA", E4), (*b"NEP", E16), (*b"NER", E4), (*b"NEV", E16), (*b"NF2", E4),
    (*b"NFG", E4), (*b"NFH", E4), (*b"NFU", E16), (*b"NFW", E4), (*b"NFX", E4), (*b"NFY", E4),
    (*b"NFZ", S32), (*b"NG6", S32), (*b"NGC", E16), (*b"NGE", E4), (*b"NGL", E4), (*b"NGP", S32),
    (*b"NGT", E16), (*b"NGU", E4), (*b"NGV", E4), (*b"NHA", E4), (*b"NHF", E4), (*b"NHP", E4),
    (*b"NHY", S32), (*b"NIB", S32), (*b"NIC", E4), (*b"NIJ", E4), (*b"NIM", E16), (*b"NIR", E4),
    (*b"NJ5", S32), (*b"NJF", MX), (*b"NJG", S32), (*b"NJK", E4), (*b"NJM", E4), (*b"NK2", E4),
    (*b"NKA", E4), (*b"NKG", S32), (*b"NKI", E4), (*b"NKJ", F), (*b"NKT", E4), (*b"NLB", E4),
    (*b"NLL", E4), (*b"NLR", E4), (*b"NM6", MX), (*b"NM8", E16), (*b"NMF", S32), (*b"NMG", E4),
    (*b"NMI", E4), (*b"NML", E4), (*b"NMO", E4), (*b"NMQ", F), (*b"NMR", E4), (*b"NMS", E4),
    (*b"NMU", E4), (*b"NMV", E16), (*b"NMW", E4), (*b"NMX", E16), (*b"NMZ", E4), (*b"NN6", E4),
    (*b"NNA", E4), (*b"NNB", E16), (*b"NOB", S32), (*b"NOS", E4), (*b"NP2", E4), (*b"NP3", F),
    (*b"NP4", S32), (*b"NP6", S32), (*b"NPA", S32), (*b"NPD", E16), (*b"NPE", S32), (*b"NPF", MX),
    (*b"NPG", E4), (*b"NPM", S32), (*b"NPN", MX), (*b"NPO", F), (*b"NPP", E16), (*b"NPS", S32),
    (*b"NPT", E4), (*b"NPW", E4), (*b"NPY", E4), (*b"NR7", E16), (*b"NRA", E4), (*b"NRC", E4),
    (*b"NRE", S32), (*b"NRH", F), (*b"NRI", S32), (*b"NRS", E4), (*b"NRZ", E16), (*b"NS3", E4),
    (*b"NS4", S32), (*b"NS6", E4), (*b"NSA", E4), (*b"NSC", E4), (*b"NSI", S32), (*b"NSN", E4),
    (*b"NSQ", F), (*b"NSS", E4), (*b"NSU", E4), (*b"NSV", E4), (*b"NSW", E4), (*b"NT3", S32),
    (*b"NT6", E4), (*b"NT9", F), (*b"NTB", E4), (*b"NTC", E4), (*b"NTE", S32), (*b"NTJ", E4),
    (*b"NTM", E4), (*b"NTN", E4), (*b"NTP", E4), (*b"NTR", E4), (*b"NTW", E4), (*b"NTX", E4),
    (*b"NUB", E16), (*b"NUM", S32), (*b"NUT", S32), (*b"NVB", S32), (*b"NVL", E4), (*b"NVP", S32),
    (*b"NVY", E4), (*b"NW2", S32), (*b"NW4", F), (*b"NWC", E4), (*b"NWL", S32), (*b"NWQ", E4),
    (*b"NWU", E4), (*b"NWX", S32), (*b"NXO", E4), (*b"NYK", E4), (*b"NYS", E16), (*b"NYW", S32),
    (*b"NZL", S32), (*b"NZS", MX),
];

/// The save chip of the retail board with this header ID, region code
/// (0x3e) and revision (0x3f), or `None` for unknown IDs and boards without one.
pub(crate) fn retail_save(id: [u8; 3], region: u8, revision: u8) -> Option<SaveConfiguration> {
    let japan = region == b'J';
    match &id {
        b"NSM" | b"NWR" => Some(E4),
        b"NK4" if japan && revision < 2 => Some(S32),
        b"NK4" => Some(E16),
        b"N3H" if japan => Some(S32),
        b"ND3" | b"ND4" if japan => Some(E16),
        b"NDK" | b"NWT" if japan => Some(E4),
        _ => BOARDS
            .binary_search_by_key(&id, |&(board, _)| board)
            .ok()
            .map(|index| BOARDS[index].1),
    }
}

/// The game ID that names the board of a cartridge with this header ID.
///
/// The first character is the medium: `N` for a cartridge and `C` for one that
/// a 64DD disk can expand. Some patches change a game's `N` to `C`, and the
/// game still expects its own board. So a `C` ID without a board of its own
/// stands for the `N` ID, if that one has a board. This is Pinch64's own rule:
/// ares gives such an ID no save.
pub(crate) fn board_id(id: [u8; 3], region: u8, revision: u8) -> [u8; 3] {
    let [medium, title @ ..] = id;
    let cartridge = [b'N', title[0], title[1]];
    if medium == b'C'
        && retail_save(id, region, revision).is_none()
        && retail_save(cartridge, region, revision).is_some()
    {
        cartridge
    } else {
        id
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn boards_are_sorted_and_distinct_from_the_conditional_ids() {
        assert!(BOARDS.windows(2).all(|pair| pair[0].0 < pair[1].0));
        for id in [
            b"NSM", b"NWR", b"NK4", b"N3H", b"ND3", b"ND4", b"NDK", b"NWT",
        ] {
            assert!(BOARDS.iter().all(|(board, _)| board != id));
        }
    }

    #[test]
    fn mx29l1100_assignments_match_the_explicit_ares_board_ids() {
        let boards: Vec<_> = BOARDS
            .iter()
            .filter_map(|(id, save)| {
                (*save == SaveConfiguration::Flash(Model::Mx29l1100)).then_some(id)
            })
            .collect();
        assert_eq!(
            boards,
            [
                b"NAF", b"NCC", b"NCK", b"NJF", b"NM6", b"NPF", b"NPN", b"NZS"
            ]
        );
    }

    #[test]
    fn an_unlisted_expandable_cartridge_stands_for_its_cartridge() {
        for (id, region, expected) in [
            (b"CPY", b'E', b"NPY"),
            (b"CD6", b'Z', b"ND6"),
            (b"CK4", b'J', b"NK4"),
            // Only the Japanese release has a save.
            (b"C3H", b'J', b"N3H"),
            (b"C3H", b'E', b"C3H"),
            // Listed. NP2 and NPS are other games.
            (b"CP2", b'J', b"CP2"),
            (b"CPS", b'J', b"CPS"),
            // The Randnet modem has no save under either medium.
            (b"CMD", b'J', b"CMD"),
            (b"C00", b'E', b"C00"),
            // Another medium.
            (b"DPY", b'E', b"DPY"),
            (b"NPY", b'E', b"NPY"),
        ] {
            assert_eq!(board_id(*id, region, 0), *expected, "{id:?}");
        }
    }
}
