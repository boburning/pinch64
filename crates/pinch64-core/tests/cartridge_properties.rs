// SPDX-License-Identifier: GPL-3.0-or-later

use pinch64_core::{CartridgeHeader, CartridgeImage, CartridgeImageError};
use proptest::prelude::*;
use proptest::test_runner::{
    Config, RngAlgorithm, RngSeed, TestCaseError, TestCaseResult, TestRunner,
};
use sha2::{Digest, Sha256};

const BOOT_BYTES: usize = 0x1000;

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
