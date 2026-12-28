// SPDX-License-Identifier: GPL-3.0-or-later

use pinch64_core::{
    CartridgeHeader, CartridgeImage, CartridgeImageError, SaveBoard, SaveDevice, SaveSource,
};
use proptest::prelude::*;
use proptest::test_runner::{
    Config, RngAlgorithm, RngSeed, TestCaseError, TestCaseResult, TestRunner,
};
use sha2::{Digest, Sha256};

const BOOT_BYTES: usize = 0x1000;

#[test]
fn cartridge_layout_matches_the_shared_catalog_vectors() {
    // tools/bench/test_cartridge_layout.py consumes these same synthetic dumps.
    for line in include_str!("../fixtures/cartridge-layout.txt").lines() {
        if line.starts_with('#') {
            continue;
        }
        let mut fields = line.split_whitespace();
        let word = |s| u32::from_str_radix(s, 16).unwrap().to_be_bytes();
        let signature = word(fields.next().unwrap());
        let len = fields.next().unwrap().parse::<usize>().unwrap();
        let tail = word(fields.next().unwrap());
        let expected = fields.next().unwrap();
        assert!(fields.next().is_none());
        if expected == "invalid" {
            assert!(
                CartridgeImage::check_layout(signature, len).is_err(),
                "{line}"
            );
            continue;
        }
        let mut dump = vec![0; len];
        dump[..4].copy_from_slice(&signature);
        dump[len - 4..].copy_from_slice(&tail);
        let image = CartridgeImage::from_bytes(dump).unwrap();
        let digest: [u8; 32] =
            std::array::from_fn(|i| u8::from_str_radix(&expected[2 * i..2 * i + 2], 16).unwrap());
        assert_eq!(image.sha256(), digest, "{line}");
    }
}

#[test]
fn dump_order_preserves_every_byte_and_the_canonical_identity() {
    let mut runner = TestRunner::new(Config {
        cases: 64,
        failure_persistence: None,
        rng_algorithm: RngAlgorithm::ChaCha,
        rng_seed: RngSeed::Fixed(0x8037_1240),
        ..Config::default()
    });
    let inputs = (
        any::<u32>(),
        any::<[u8; 4]>(),
        any::<u8>(),
        prop::collection::vec(any::<u32>(), 2..=32),
    );
    // Shrinking a simulated early-stop regression reduced it to these two
    // payload words. Keep the case even if the generated sequence changes.
    check_dump_orders(0, [0; 4], 0, &[0, 1]).unwrap();
    runner
        .run(&inputs, |(entry_word, game_code, version, payload)| {
            check_dump_orders(entry_word, game_code, version, &payload)
        })
        .unwrap();
}

fn check_dump_orders(
    entry_word: u32,
    game_code: [u8; 4],
    version: u8,
    payload: &[u32],
) -> TestCaseResult {
    // Header field offsets follow the N64brew ROM Header table.
    let mut canonical = vec![0; BOOT_BYTES];
    canonical[..4].copy_from_slice(&0x8037_1240u32.to_be_bytes());
    canonical[8..12].copy_from_slice(&entry_word.to_be_bytes());
    canonical[0x3b..0x3f].copy_from_slice(&game_code);
    canonical[0x3f] = version;
    canonical.extend(payload.iter().copied().flat_map(u32::to_be_bytes));
    let header = CartridgeHeader {
        entry_word,
        game_code,
        version,
    };

    // Encode the independently authored guest bytes as the dumper
    // would. The file-format reference at n64dev.org/romformats.html
    // specifies little-endian halfwords for v64 and words for n64.
    let v64: Vec<_> = canonical
        .as_chunks::<2>()
        .0
        .iter()
        .flat_map(|unit| u16::from_be_bytes(*unit).to_le_bytes())
        .collect();
    let n64: Vec<_> = canonical
        .as_chunks::<4>()
        .0
        .iter()
        .flat_map(|unit| u32::from_be_bytes(*unit).to_le_bytes())
        .collect();
    let identity: [u8; 32] = Sha256::digest(&canonical).into();
    for (format, dump) in [("z64", canonical.clone()), ("v64", v64), ("n64", n64)] {
        let image = CartridgeImage::from_bytes(dump)
            .map_err(|error| TestCaseError::fail(format!("{format} rejected: {error}")))?;
        prop_assert_eq!(image.header(), header, "header in {}", format);
        prop_assert!(image.bytes() == canonical, "byte mismatch in {}", format);
        prop_assert_eq!(image.sha256(), identity, "identity in {}", format);
    }
    Ok(())
}

#[test]
fn a_final_partial_unit_is_accepted_only_in_formats_that_can_encode_it() {
    let length = BOOT_BYTES + 8;
    for (signature, allowed_tails) in [
        ([0x80, 0x37, 0x12, 0x40], &[1, 2, 3][..]),
        ([0x37, 0x80, 0x40, 0x12], &[2][..]),
        ([0x40, 0x12, 0x37, 0x80], &[][..]),
    ] {
        for tail in 1..=3 {
            let mut dump = vec![0; length + tail];
            dump[..4].copy_from_slice(&signature);
            dump[length..].copy_from_slice(&[0x34, 0x12, 0x56][..tail]);
            let actual = CartridgeImage::from_bytes(dump);
            if allowed_tails.contains(&tail) {
                let image = actual.unwrap();
                let expected = match signature {
                    [0x37, 0x80, 0x40, 0x12] => &[0x12, 0x34][..],
                    _ => &[0x34, 0x12, 0x56][..tail],
                };
                assert_eq!(&image.bytes()[length..], expected);
            } else {
                assert!(matches!(actual, Err(CartridgeImageError::PartialSwapUnit)));
            }
        }
    }
}

/// A canonical image with this header code, region, revision and ED bytes,
/// in all three dump orders. Every order must resolve the same way.
fn resolved(game_code: [u8; 4], revision: u8, payload: u8) -> Option<SaveBoard> {
    let mut canonical = vec![payload; BOOT_BYTES + 64];
    canonical[..4].copy_from_slice(&[0x80, 0x37, 0x12, 0x40]);
    canonical[0x3b..0x3f].copy_from_slice(&game_code);
    canonical[0x3f] = revision;
    let boards = [1, 2, 4].map(|unit| {
        let mut dump = canonical.clone();
        for chunk in dump.chunks_exact_mut(unit) {
            chunk.reverse();
        }
        let image = CartridgeImage::from_bytes(dump).unwrap();
        assert_eq!(image.bytes(), &canonical[..]);
        image.save_board()
    });
    assert!(
        boards.windows(2).all(|pair| pair[0] == pair[1]),
        "{boards:?}"
    );
    boards[0]
}

fn hint(device: SaveDevice, bytes: usize) -> Option<SaveBoard> {
    Some(SaveBoard {
        device,
        bytes,
        source: SaveSource::HeaderHint,
    })
}

#[test]
fn shared_header_ids_split_by_region_and_revision_in_every_dump_order() {
    // ares 99a40a4 mia/medium/nintendo-64.cpp L706-740, independent of
    // save_boards.rs: Kirby 64 (NK4) is 32 KiB SRAM in Japan before
    // revision 2 and 2 KiB EEPROM otherwise; N3H is 32 KiB SRAM only in
    // Japan; Castlevania (ND3) is 2 KiB EEPROM only in Japan.
    let (sram, eeprom_16k) = (
        hint(SaveDevice::Sram, 32 * 1024),
        hint(SaveDevice::Eeprom, 2048),
    );
    assert_eq!(resolved(*b"NK4J", 0, 0), sram);
    assert_eq!(resolved(*b"NK4J", 1, 0), sram);
    assert_eq!(resolved(*b"NK4J", 2, 0), eeprom_16k);
    assert_eq!(resolved(*b"NK4E", 0, 0), eeprom_16k);
    assert_eq!(resolved(*b"N3HJ", 0, 0), sram);
    assert_eq!(resolved(*b"N3HE", 0, 0), None);
    assert_eq!(resolved(*b"ND3J", 0, 0), eeprom_16k);
    assert_eq!(resolved(*b"ND3E", 0, 0), None);
    // Payload bytes never change a header hint into an exact identity.
    assert_eq!(resolved(*b"NK4J", 1, 0x5a), sram);
}

#[test]
fn missing_or_unknown_metadata_guesses_no_board() {
    // Unknown, blank and ED codes with an undefined save nibble resolve to
    // no board in every dump order, rather than a guessed retail board.
    // libdragon's ed64romconfig writes save types 1-6 in the high nibble
    // of 0x3f after "ED" at 0x3c; 0 is none and 7-15 are undefined.
    for (code, revision) in [
        (*b"ZZZE", 0),
        ([0; 4], 0),
        ([0xff; 4], 0xff),
        (*b"NEDE", 0x00),
        (*b"NEDE", 0x70),
        (*b"NEDE", 0xf0),
    ] {
        assert_eq!(resolved(code, revision, 0), None, "{code:?} {revision:#x}");
    }
    // ED at 0x3c..0x3e is a declaration, whatever the first ID byte.
    for code in [*b"NEDJ", *b"ZEDJ"] {
        assert_eq!(
            resolved(code, 0x30, 0),
            Some(SaveBoard {
                device: SaveDevice::Sram,
                bytes: 32 * 1024,
                source: SaveSource::Homebrew,
            })
        );
    }
}
