// SPDX-License-Identifier: GPL-3.0-or-later

//! Host access to RDRAM and hidden RDRAM.
//!
//! Upstream keeps RDRAM as little-endian 32-bit words, so `RdramAccess` swaps
//! bytes within each word. Copies that cover whole words take a faster path
//! than single bytes. Every alignment and length must place each byte where a
//! one-byte copy places it, and must leave the neighboring bytes unchanged.

mod common;

use common::*;
use pinch64_rdp::RdpError;

const BASE: usize = 0x2000;

#[test]
fn copies_of_any_alignment_and_length_match_single_byte_copies() {
    let mut rdp = renderer();
    let window = 24;
    for start in 0..8 {
        for len in 0..=13 {
            let bytes: Vec<u8> = (0..len).map(|i| 0x40 + (start * 16 + i) as u8).collect();
            let mut access = rdp.rdram().unwrap();
            access.write(BASE, &[0xee; 24]).unwrap();
            access.write(BASE + start, &bytes).unwrap();
            // Expected: the background with each byte stored on its own.
            let mut expected = [0; 24];
            for (offset, slot) in expected.iter_mut().enumerate() {
                access.write(BASE + 0x100 + offset, &[0xee]).unwrap();
                *slot = 0xee;
            }
            for (offset, &byte) in bytes.iter().enumerate() {
                access
                    .write(BASE + 0x100 + start + offset, &[byte])
                    .unwrap();
                expected[start + offset] = byte;
            }
            let mut actual = [0; 24];
            let mut single = [0; 24];
            for (offset, slot) in single.iter_mut().enumerate() {
                let mut byte = [0];
                access.read(BASE + 0x100 + offset, &mut byte).unwrap();
                *slot = byte[0];
            }
            access.read(BASE, &mut actual[..window]).unwrap();
            assert_eq!(
                single, expected,
                "single-byte copies at {start}, length {len}"
            );
            assert_eq!(actual, expected, "write at {start}, length {len}");
            // Reads of every alignment and length agree with single-byte reads.
            for read_start in 0..8 {
                for read_len in 0..=13 {
                    let mut out = vec![0; read_len];
                    access.read(BASE + read_start, &mut out).unwrap();
                    assert_eq!(out, expected[read_start..read_start + read_len]);
                }
            }
        }
    }
}

#[test]
fn whole_word_copies_keep_guest_byte_order() {
    // A guest halfword is big-endian (`read_u16`), whatever the copy path.
    let mut rdp = renderer();
    let mut access = rdp.rdram().unwrap();
    access
        .write(BASE, &[0x12, 0x34, 0x56, 0x78, 0x9a, 0xbc])
        .unwrap();
    assert_eq!(access.read_u16(BASE), Some(0x1234));
    assert_eq!(access.read_u16(BASE + 2), Some(0x5678));
    assert_eq!(access.read_u16(BASE + 4), Some(0x9abc));
    assert!(access.write(access.len() - 3, &[0; 4]).is_none());
    assert!(access.read(access.len() - 3, &mut [0; 4]).is_none());
}

#[test]
fn hidden_rdram_ranges_read_and_write_in_place() {
    let mut rdp = renderer();
    let len = rdp.hidden_rdram_len();
    assert_eq!(len, pinch64_rdp::RDRAM_BASE_BYTES / 2);
    // The native processor clears each logical entry to 3, including
    // both ends of a widened device allocation.
    assert!(rdp.hidden_rdram().unwrap().iter().all(|&byte| byte == 3));
    rdp.set_hidden_rdram(&vec![0b11; len]).unwrap();
    rdp.write_hidden_rdram(5, &[0, 1, 2]).unwrap();
    let mut part = [9; 5];
    rdp.read_hidden_rdram(4, &mut part).unwrap();
    assert_eq!(part, [0b11, 0, 1, 2, 0b11]);
    let whole = rdp.hidden_rdram().unwrap();
    assert_eq!(&whole[3..9], &[0b11, 0b11, 0, 1, 2, 0b11]);
    rdp.read_hidden_rdram(len, &mut []).unwrap();
    rdp.write_hidden_rdram(len - 1, &[1]).unwrap();
    assert_eq!(
        rdp.read_hidden_rdram(len - 1, &mut [0; 2]),
        Err(RdpError::InvalidArgument)
    );
    assert_eq!(
        rdp.write_hidden_rdram(usize::MAX, &[0]),
        Err(RdpError::InvalidArgument)
    );
    assert_eq!(rdp.hidden_rdram().unwrap()[len - 1], 1);

    // Several ranges are written together, or none if one is out of range.
    let mut processor = rdp.processor().unwrap();
    processor
        .write_hidden_spans([(20, &[0, 1][..]), (30, &[]), (40, &[2])])
        .unwrap();
    assert_eq!(
        processor.write_hidden_spans([(20, &[2][..]), (len, &[0])]),
        Err(RdpError::InvalidArgument)
    );
    processor.write_hidden_spans([]).unwrap();
    drop(processor);
    let whole = rdp.hidden_rdram().unwrap();
    assert_eq!(&whole[19..23], &[0b11, 0, 1, 0b11]);
    assert_eq!(&whole[39..42], &[0b11, 2, 0b11]);
}
