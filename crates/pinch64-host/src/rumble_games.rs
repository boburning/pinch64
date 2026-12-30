// SPDX-License-Identifier: GPL-3.0-or-later AND ISC
//
// The Rumble Pak facts below are taken from ares v134,
// mia/medium/nintendo-64.cpp:
//
//   Copyright (c) 2004-2021 ares team, Near et al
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

//! Retail games that have a save on the cartridge and use a Rumble Pak, by
//! the header's three-character game ID at 0x3b. A header does not declare
//! accessories, and some games refuse to start with a Pak they don't know.
//!
//! `cargo xtask catalog rumble-games` reproduces `GAMES` and the conditional
//! IDs from a local copy of the pinned ares file.

/// Sorted for the lookup.
const GAMES: [[u8; 3]; 114] = [
    *b"CDZ", *b"CFZ", *b"CLB", *b"CZL", *b"N3D", *b"NA2", *b"NAB", *b"NAL", *b"NB5", *b"NB7",
    *b"NBD", *b"NBH", *b"NBK", *b"NBV", *b"NCC", *b"NCG", *b"NCH", *b"NCK", *b"NCT", *b"NCW",
    *b"NCZ", *b"ND2", *b"ND6", *b"NDO", *b"NDU", *b"NDY", *b"NEP", *b"NER", *b"NEV", *b"NF2",
    *b"NFG", *b"NFH", *b"NFU", *b"NFW", *b"NFX", *b"NFY", *b"NFZ", *b"NG6", *b"NGC", *b"NGE",
    *b"NGL", *b"NGT", *b"NGU", *b"NHY", *b"NIB", *b"NIC", *b"NIJ", *b"NIR", *b"NJF", *b"NJG",
    *b"NK2", *b"NKA", *b"NKG", *b"NKJ", *b"NLB", *b"NLL", *b"NLR", *b"NM6", *b"NM8", *b"NMF",
    *b"NMG", *b"NMI", *b"NML", *b"NMQ", *b"NMR", *b"NMU", *b"NMV", *b"NMW", *b"NMX", *b"NNA",
    *b"NNB", *b"NOS", *b"NP2", *b"NPD", *b"NPG", *b"NPS", *b"NPT", *b"NPY", *b"NRA", *b"NRC",
    *b"NRE", *b"NRH", *b"NRS", *b"NRZ", *b"NS6", *b"NSA", *b"NSN", *b"NSQ", *b"NSS", *b"NSU",
    *b"NSV", *b"NTB", *b"NTC", *b"NTE", *b"NTJ", *b"NTR", *b"NTX", *b"NUM", *b"NUT", *b"NVB",
    *b"NVL", *b"NVP", *b"NVY", *b"NW2", *b"NW4", *b"NWC", *b"NWL", *b"NWQ", *b"NWX", *b"NXO",
    *b"NYK", *b"NYS", *b"NZL", *b"NZS",
];

/// Whether the game with this header ID, region code (0x3e) and revision
/// (0x3f) is known to use a Rumble Pak beside its cartridge save.
pub(crate) fn uses_rumble(id: [u8; 3], region: u8, revision: u8) -> bool {
    let japan = region == b'J';
    match &id {
        b"NK4" => true,
        // Releases elsewhere have no save on the cartridge.
        b"N3H" | b"ND3" | b"ND4" => japan,
        // Only the Shindou Editions.
        b"NSM" => japan && revision == 3,
        b"NWR" => japan && revision == 2,
        _ => GAMES.binary_search(&id).is_ok(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn games_are_sorted_and_distinct_from_the_conditional_ids() {
        assert!(GAMES.windows(2).all(|pair| pair[0] < pair[1]));
        for id in [b"NK4", b"N3H", b"ND3", b"ND4", b"NSM", b"NWR"] {
            assert!(!GAMES.contains(id));
        }
    }

    #[test]
    fn rumble_can_depend_on_the_release() {
        assert!(uses_rumble(*b"CZL", b'E', 0));
        assert!(!uses_rumble(*b"NSM", b'J', 0));
        assert!(!uses_rumble(*b"NSM", b'E', 3));
        assert!(uses_rumble(*b"NSM", b'J', 3));
        assert!(uses_rumble(*b"NWR", b'J', 2));
        assert!(!uses_rumble(*b"NWR", b'E', 0));
        assert!(uses_rumble(*b"ND3", b'J', 0));
        assert!(!uses_rumble(*b"ND3", b'E', 0));
        // Both refuse to go on with a Rumble Pak in the slot.
        assert!(!uses_rumble(*b"NBC", b'E', 0));
        assert!(!uses_rumble(*b"NCU", b'E', 0));
        assert!(!uses_rumble(*b"XXX", b'E', 0));
    }
}
