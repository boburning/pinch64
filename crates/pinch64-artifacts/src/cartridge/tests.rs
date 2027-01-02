// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;
use crate::digest;
use std::io::{Seek, SeekFrom, Write};

#[test]
fn shared_layout_vectors_bind_identity_to_the_emulator() {
    let mut file = tempfile::NamedTempFile::new().unwrap();
    assert!(identify(&file.path().join("missing")).is_err());
    for line in include_str!("../../../pinch64-core/tests/fixtures/cartridge-layout.txt").lines() {
        if line.starts_with('#') {
            continue;
        }
        let mut fields = line.split_whitespace();
        let word = |s| u32::from_str_radix(s, 16).unwrap().to_be_bytes();
        let head = word(fields.next().unwrap());
        let size = fields.next().unwrap().parse::<u64>().unwrap();
        let tail = word(fields.next().unwrap());
        let expected = fields.next().unwrap();
        assert!(fields.next().is_none());
        // Keep the too-long negative control sparse.
        file.as_file().set_len(0).unwrap();
        file.rewind().unwrap();
        file.write_all(&head).unwrap();
        file.seek(SeekFrom::Start(size - 4)).unwrap();
        file.write_all(&tail).unwrap();
        if expected == "invalid" {
            assert!(read(file.path()).is_err(), "{line}");
            assert!(identity(file.path()).is_err(), "{line}");
            assert!(identify(file.path()).unwrap().is_none());
            continue;
        }
        let mut data = std::fs::read(file.path()).unwrap();
        let raw = digest(&data);
        let result = read(file.path()).unwrap();
        assert_eq!(result.raw, raw, "{line}");
        assert_eq!(
            identify(file.path()).unwrap(),
            Some((raw.clone(), expected.into()))
        );
        assert_eq!(result.digest, expected, "{line}");
        assert_eq!(identity(file.path()).unwrap(), (raw, expected.into()));
        normalize(&mut data).unwrap();
        assert_eq!(result.bytes, data);
        assert_eq!(digest(&data), expected, "{line}");
    }
}

#[test]
fn complete_swap_units_across_blocks() {
    let canonical: Vec<u8> = SIGNATURE
        .into_iter()
        .chain((0..=255).cycle().take(1 << 20))
        .chain([0x01, 0x23, 0x45, 0x67])
        .collect();
    for width in [2, 4] {
        let raw: Vec<_> = canonical
            .chunks(width)
            .flat_map(|part| part.iter().copied().rev())
            .collect();
        let mut bytes = Vec::new();
        assert_eq!(
            stream(&raw[..], raw.len() as u64, Some(&mut bytes)).unwrap(),
            (digest(&raw), digest(&canonical))
        );
        assert_eq!(bytes, canonical);
    }
}

#[test]
fn reject_bad_open_sizes_before_reading_and_changes_during_the_read() {
    struct Unreadable;
    impl Read for Unreadable {
        fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
            Err(std::io::Error::other("read attempted"))
        }
    }
    for size in [4095, 264_241_153, u64::MAX] {
        assert_eq!(
            stream(Unreadable, size, None).unwrap_err().to_string(),
            "invalid cartridge length"
        );
    }
    assert_eq!(
        stream(Unreadable, 4096, None).unwrap_err().to_string(),
        "read attempted"
    );
    for actual in [4095, 4097] {
        let mut data = SIGNATURE.to_vec();
        data.resize(actual, 0);
        assert!(stream(&data[..], 4096, None).is_err());
    }
}

#[test]
fn exact_upper_bound_includes_every_byte() {
    let image = SIGNATURE
        .as_slice()
        .chain(std::io::repeat(0).take(264_241_152 - 4));
    // Generated independently from the signature followed by 252 MiB minus 4 zeros.
    let expected = "68a1e96b4aa345e6b8d75c113909d6e0ed44818965363ac4c60d46a32aaaa062";
    assert_eq!(
        stream(image, 264_241_152, None).unwrap(),
        (expected.into(), expected.into())
    );
}

#[test]
fn seeded_reader_cut_dumps_respect_swap_units() {
    let file = tempfile::NamedTempFile::new().unwrap();
    let mut canonical = SIGNATURE.to_vec();
    canonical.extend((0..=255).cycle().take(MIN_BYTES + 28));
    for unit in [1, 2, 4] {
        let raw: Vec<_> = canonical
            .chunks(unit)
            .flat_map(|w| w.iter().rev().copied())
            .collect();
        for sample in crate::reader_cases::samples() {
            let len = MIN_BYTES - 8 + sample % 41;
            std::fs::write(file.path(), &raw[..len]).unwrap();
            if len >= MIN_BYTES && len.is_multiple_of(unit) {
                let image = read(file.path()).unwrap();
                assert_eq!(image.bytes, canonical[..len]);
                assert_eq!(image.digest, digest(&canonical[..len]));
            } else {
                assert!(read(file.path()).is_err());
                assert!(identify(file.path()).unwrap().is_none());
            }
            assert_eq!(std::fs::read(file.path()).unwrap(), raw[..len]);
        }
    }
}
