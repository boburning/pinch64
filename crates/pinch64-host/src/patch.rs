// SPDX-License-Identifier: GPL-3.0-or-later

//! Exact-base BPS patches for cartridge images.
//!
//! A BPS patch (byuu's public-domain format) holds the CRC-32 of the source
//! it was made from, of the target it makes and of itself. [`Patches::apply`]
//! applies patches in the order given, each to the exact bytes the previous
//! step produced, and refuses a patch whose source checksum matches neither
//! those bytes as given nor their canonical big-endian (z64) order: a patch
//! made for another revision or byte order never runs on a near miss. The
//! result is bounded by the cartridge ROM aperture, every copy is bounds
//! checked, and the inputs are never changed. The effective image's identity
//! is its canonical SHA-256 ([`pinch64_core::CartridgeImage::sha256`]), not a
//! CRC.
//!
//! The format's actions, with `length` taken from the action number:
//!
//! | Action | Writes `length` bytes from |
//! | --- | --- |
//! | SourceRead | the source, at the current output offset |
//! | TargetRead | the patch itself |
//! | SourceCopy | the source, at a relative offset that moves |
//! | TargetCopy | the output written so far, at a relative offset that moves |
//!
//! Format: <https://github.com/Sir-Walrus/Flips/blob/ff216a75df0987047a67d7923567dc4482ce07ac/bps_spec.md>.
//! The decoder is written for this crate from that specification; the Rust
//! crates evaluated in docs/DEPENDENCIES.md were not adopted.

use pinch64_core::{CARTRIDGE_ROM_MAX_BYTES, CartridgeImage};

/// The format's magic number.
const MAGIC: &[u8; 4] = b"BPS1";

/// Source, target and patch CRC-32s.
const FOOTER: usize = 12;

/// The largest patch read: a patch that copies a whole image literally,
/// plus 1 KiB for its header, metadata and footer.
pub const PATCH_READ_LIMIT: u64 = CARTRIDGE_ROM_MAX_BYTES as u64 + 1024;

/// A checked BPS patch, ready to apply.
#[derive(Clone, Debug)]
pub struct Bps {
    bytes: Vec<u8>,
    source_size: usize,
    target_size: usize,
    /// Where the actions start, after the metadata.
    actions: usize,
    source_crc: u32,
    target_crc: u32,
}

/// Which view of the source bytes a patch matched.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SourceView {
    /// The bytes as given: the file, or the previous patch's output.
    AsGiven,
    /// The canonical big-endian (z64) order of the bytes as given.
    Canonical,
}

impl Bps {
    /// Check the header, sizes and patch checksum, or say what is wrong.
    pub fn parse(bytes: Vec<u8>) -> Result<Self, String> {
        if bytes.len() < MAGIC.len() + 3 + FOOTER || !bytes.starts_with(MAGIC) {
            return Err("not a BPS patch (no `BPS1` header)".to_owned());
        }
        let body = bytes.len() - FOOTER;
        let word = |at: usize| u32::from_le_bytes(bytes[at..at + 4].try_into().expect("4 bytes"));
        let (source_crc, target_crc, patch_crc) = (word(body), word(body + 4), word(body + 8));
        if crc32fast::hash(&bytes[..body + 8]) != patch_crc {
            return Err("the patch checksum does not match: the file is damaged".to_owned());
        }
        let mut at = MAGIC.len();
        let mut number = || decode(&bytes[..body], &mut at);
        let source_size = number()?;
        let target_size = number()?;
        let metadata = number()?;
        let limit = CARTRIDGE_ROM_MAX_BYTES as u64;
        if source_size > limit || target_size > limit {
            return Err(format!(
                "the patch's source or target is over the {} MiB cartridge limit",
                CARTRIDGE_ROM_MAX_BYTES >> 20
            ));
        }
        let actions = usize::try_from(metadata)
            .ok()
            .and_then(|metadata| at.checked_add(metadata))
            .filter(|&end| end <= body)
            .ok_or_else(|| "the patch's metadata runs past its end".to_owned())?;
        Ok(Self {
            source_size: source_size as usize,
            target_size: target_size as usize,
            actions,
            source_crc,
            target_crc,
            bytes,
        })
    }

    /// The CRC-32 the patch's source must have.
    pub fn source_crc(&self) -> u32 {
        self.source_crc
    }

    /// Make the target from `source`, which must match the patch's source
    /// size and checksum. The output is checked against the target checksum.
    fn apply(&self, source: &[u8]) -> Result<Vec<u8>, String> {
        if source.len() != self.source_size || crc32fast::hash(source) != self.source_crc {
            return Err("the source does not match".to_owned());
        }
        let body = self.bytes.len() - FOOTER;
        let patch = &self.bytes[..body];
        let mut target = Vec::with_capacity(self.target_size);
        let mut at = self.actions;
        let (mut source_offset, mut target_offset) = (0_u64, 0_u64);
        let damaged = |what: &str| format!("the patch is malformed: {what}");
        while at < body {
            let data = decode(patch, &mut at)?;
            let length = usize::try_from((data >> 2) + 1)
                .ok()
                .filter(|&length| length <= self.target_size - target.len())
                .ok_or_else(|| damaged("an action writes past the target size"))?;
            match data & 3 {
                0 => {
                    let start = target.len();
                    let read = source
                        .get(start..start + length)
                        .ok_or_else(|| damaged("a source read is outside the source"))?;
                    target.extend_from_slice(read);
                }
                1 => {
                    let read = patch
                        .get(at..at + length)
                        .ok_or_else(|| damaged("a target read runs past the patch"))?;
                    target.extend_from_slice(read);
                    at += length;
                }
                2 => {
                    source_offset = moved(source_offset, decode(patch, &mut at)?)
                        .ok_or_else(|| damaged("a source copy moves outside the source"))?;
                    let start = usize::try_from(source_offset)
                        .map_err(|_| damaged("a source copy is outside the source"))?;
                    let read = start
                        .checked_add(length)
                        .and_then(|end| source.get(start..end))
                        .ok_or_else(|| damaged("a source copy is outside the source"))?;
                    target.extend_from_slice(read);
                    source_offset += length as u64;
                }
                _ => {
                    target_offset = moved(target_offset, decode(patch, &mut at)?)
                        .filter(|&offset| offset < target.len() as u64)
                        .ok_or_else(|| damaged("a target copy reads output not yet written"))?;
                    // Below the output length, so it fits a `usize`. The copy
                    // can overlap what it writes, so go byte by byte.
                    let mut from = target_offset as usize;
                    for _ in 0..length {
                        let byte = target[from];
                        target.push(byte);
                        from += 1;
                    }
                    target_offset = from as u64;
                }
            }
        }
        if target.len() != self.target_size {
            return Err(damaged("the actions end before the target size"));
        }
        if crc32fast::hash(&target) != self.target_crc {
            return Err("the result does not match the patch's target checksum".to_owned());
        }
        Ok(target)
    }
}

/// Decode one variable-length number, refusing one past `bytes` or over
/// 64 bits.
fn decode(bytes: &[u8], at: &mut usize) -> Result<u64, String> {
    let (mut data, mut shift) = (0_u64, 1_u64);
    loop {
        let byte = *bytes
            .get(*at)
            .ok_or_else(|| "the patch is malformed: a number runs past its end".to_owned())?;
        *at += 1;
        let overflow = || "the patch is malformed: a number is too large".to_owned();
        data = u64::from(byte & 0x7f)
            .checked_mul(shift)
            .and_then(|part| data.checked_add(part))
            .ok_or_else(overflow)?;
        if byte & 0x80 != 0 {
            return Ok(data);
        }
        shift = shift.checked_mul(0x80).ok_or_else(overflow)?;
        data = data.checked_add(shift).ok_or_else(overflow)?;
    }
}

/// Move a relative offset by an encoded signed amount.
fn moved(offset: u64, data: u64) -> Option<u64> {
    let amount = data >> 1;
    if data & 1 != 0 {
        offset.checked_sub(amount)
    } else {
        offset.checked_add(amount)
    }
}

/// The canonical big-endian order of a raw image, if its first word is a
/// recognized cartridge signature.
/// `None` for bytes already in that order, which the caller tried as given.
fn canonical(bytes: &[u8]) -> Option<Vec<u8>> {
    let signature = bytes.first_chunk::<4>().copied()?;
    CartridgeImage::check_layout(signature, bytes.len()).ok()?;
    let unit = match signature {
        CartridgeImage::Z64_SIGNATURE => return None,
        [0x37, 0x80, 0x40, 0x12] => 2,
        _ => 4,
    };
    let mut canonical = bytes.to_vec();
    for group in canonical.chunks_exact_mut(unit) {
        group.reverse();
    }
    Some(canonical)
}

/// Apply one patch to the raw image `bytes`: as given, or in their
/// canonical z64 order if only that matches the patch's source. Returns the
/// result and the view that matched, or says why the patch does not fit.
pub fn apply(bytes: Vec<u8>, patch: &Bps) -> Result<(Vec<u8>, SourceView), String> {
    let fits = |source: &[u8]| {
        source.len() == patch.source_size && crc32fast::hash(source) == patch.source_crc
    };
    let (view, source) = if fits(&bytes) {
        (SourceView::AsGiven, bytes)
    } else if let Some(canonical) = canonical(&bytes).filter(|bytes| fits(bytes)) {
        drop(bytes);
        (SourceView::Canonical, canonical)
    } else {
        return Err(format!(
            "it was made for another image: it needs {} bytes with CRC-32 {:08x}, but its input has {} bytes with CRC-32 {:08x}",
            patch.source_size,
            patch.source_crc,
            bytes.len(),
            crc32fast::hash(&bytes)
        ));
    };
    Ok((patch.apply(&source)?, view))
}

/// Why a patch did not make a game.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// It was made for another image.
    OtherImage,
    /// It fits, but its own contents are wrong.
    Damaged(String),
}

/// Apply one patch to a game whose file order is no longer known. The patch
/// can be made for any of the three byte orders, and its output is in that
/// order too. Only one of them can have the patch's size and checksum, short
/// of a CRC-32 collision, and the output's checksum rules that out.
pub fn apply_to_image(image: &CartridgeImage, patch: &Bps) -> Result<Vec<u8>, Refusal> {
    if image.bytes().len() != patch.source_size {
        return Err(Refusal::OtherImage);
    }
    for unit in [1, 2, 4] {
        let mut source = Vec::new();
        let source = if unit == 1 {
            image.bytes()
        } else {
            source.extend_from_slice(image.bytes());
            for group in source.chunks_exact_mut(unit) {
                group.reverse();
            }
            &source
        };
        if crc32fast::hash(source) == patch.source_crc {
            return patch.apply(source).map_err(Refusal::Damaged);
        }
    }
    Err(Refusal::OtherImage)
}

/// Apply `patches` in order to the raw image `bytes`, each to the exact
/// output of the one before (see [`apply`]). On a refusal, says which patch
/// (counted from 1) and why.
pub fn apply_all(bytes: Vec<u8>, patches: &[Bps]) -> Result<(Vec<u8>, Vec<SourceView>), String> {
    let mut current = bytes;
    let mut views = Vec::with_capacity(patches.len());
    for (index, patch) in patches.iter().enumerate() {
        let (result, view) =
            apply(current, patch).map_err(|error| format!("patch {}: {error}", index + 1))?;
        current = result;
        views.push(view);
    }
    Ok((current, views))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn number(mut value: u64, out: &mut Vec<u8>) {
        loop {
            let low = (value & 0x7f) as u8;
            value >>= 7;
            if value == 0 {
                out.push(0x80 | low);
                return;
            }
            out.push(low);
            value -= 1;
        }
    }

    /// Build a patch from its actions, with correct checksums.
    fn patch(source: &[u8], target: &[u8], actions: &[u8], metadata: &[u8]) -> Vec<u8> {
        let mut bytes = MAGIC.to_vec();
        number(source.len() as u64, &mut bytes);
        number(target.len() as u64, &mut bytes);
        number(metadata.len() as u64, &mut bytes);
        bytes.extend_from_slice(metadata);
        bytes.extend_from_slice(actions);
        bytes.extend_from_slice(&crc32fast::hash(source).to_le_bytes());
        bytes.extend_from_slice(&crc32fast::hash(target).to_le_bytes());
        let crc = crc32fast::hash(&bytes);
        bytes.extend_from_slice(&crc.to_le_bytes());
        bytes
    }

    fn action(kind: u64, length: u64, out: &mut Vec<u8>) {
        number(((length - 1) << 2) | kind, out);
    }

    #[test]
    fn a_hand_assembled_patch_decodes_to_its_known_answer() {
        // Assembled by hand from the specification: sizes 4, 4 and 0;
        // SourceRead 2, TargetRead 1 (`x`), SourceCopy 1 from offset +3.
        // The three little-endian CRC-32s came from Python's zlib.crc32,
        // not from this crate.
        let patch = [
            0x42, 0x50, 0x53, 0x31, 0x84, 0x84, 0x80, 0x84, 0x81, 0x78, 0x82, 0x86, 0xa5, 0x20,
            0x17, 0xdb, 0x9d, 0xcf, 0xa5, 0xe7, 0x8f, 0xd4, 0xdf, 0x7c,
        ];
        let bps = Bps::parse(patch.to_vec()).unwrap();
        assert_eq!(
            apply(b"ABCD".to_vec(), &bps),
            Ok((b"ABxD".to_vec(), SourceView::AsGiven))
        );
        // Literal numbers: 0x80 ends at once; 0x00 0x80 is 128 by the
        // `+shift` step; 0x7f 0x80 is 255.
        for (bytes, value) in [(&[0x80][..], 0), (&[0x00, 0x80], 128), (&[0x7f, 0x80], 255)] {
            assert_eq!(decode(bytes, &mut 0), Ok(value));
        }
    }

    #[test]
    fn numbers_decode_as_the_specification_encodes_them() {
        for value in [
            0,
            1,
            0x7f,
            0x80,
            0x407f,
            0x4080,
            u64::from(u32::MAX),
            u64::MAX >> 1,
        ] {
            let mut bytes = Vec::new();
            number(value, &mut bytes);
            let mut at = 0;
            assert_eq!(decode(&bytes, &mut at), Ok(value), "{value:x}");
            assert_eq!(at, bytes.len());
        }
        // Ten continuation bytes overflow 64 bits; a missing last byte runs
        // past the end.
        assert!(decode(&[0; 10], &mut 0).unwrap_err().contains("too large"));
        assert!(
            decode(&[0, 0], &mut 0)
                .unwrap_err()
                .contains("past its end")
        );
    }

    #[test]
    fn every_action_reaches_the_target_and_checksums_guard_both_ends() {
        let source = b"ABCDEFGH".to_vec();
        let target = b"ABxyzEFGHGHGHAB".to_vec();
        let mut actions = Vec::new();
        action(0, 2, &mut actions); // SourceRead "AB"
        action(1, 3, &mut actions); // TargetRead "xyz"
        actions.extend_from_slice(b"xyz");
        action(2, 4, &mut actions); // SourceCopy +4 "EFGH"
        number(4 << 1, &mut actions);
        action(3, 4, &mut actions); // TargetCopy from 7, overlapping: "GHGH"
        number(7 << 1, &mut actions);
        action(2, 2, &mut actions); // SourceCopy back 8: "AB"
        number((8 << 1) | 1, &mut actions);
        let bytes = patch(&source, &target, &actions, b"<meta/>");
        let bps = Bps::parse(bytes.clone()).unwrap();
        assert_eq!(
            apply_all(source.clone(), std::slice::from_ref(&bps)),
            Ok((target.clone(), vec![SourceView::AsGiven]))
        );
        // Two patches chain: the second applies to the first's output.
        let back = Bps::parse(patch(
            &target,
            &source,
            &{
                let mut actions = Vec::new();
                action(1, 8, &mut actions);
                actions.extend_from_slice(&source);
                actions
            },
            b"",
        ))
        .unwrap();
        assert_eq!(
            apply_all(source.clone(), &[bps.clone(), back.clone()])
                .unwrap()
                .0,
            source
        );
        // In the other order the first patch's source does not match.
        let error = apply_all(source.clone(), &[back, bps]).unwrap_err();
        assert!(
            error.starts_with("patch 1: it was made for another image"),
            "{error}"
        );
        // A damaged patch and a wrong result are refused.
        let mut damaged = bytes.clone();
        damaged[10] ^= 1;
        assert!(Bps::parse(damaged).unwrap_err().contains("damaged"));
        let wrong = patch(&source, b"ABxyzEFGHGHGHAC", &actions, b"<meta/>");
        let error = apply_all(source.clone(), &[Bps::parse(wrong).unwrap()]).unwrap_err();
        assert!(error.contains("target checksum"), "{error}");
    }

    #[test]
    fn malformed_actions_are_refused_before_any_out_of_bounds_access() {
        let source = b"ABCD".to_vec();
        let cases: [(&[u8], Vec<u8>, &str); 5] = [
            (
                b"ABCDE",
                {
                    let mut a = Vec::new();
                    action(0, 5, &mut a);
                    a
                },
                "outside the source",
            ),
            (
                b"AB",
                {
                    let mut a = Vec::new();
                    action(3, 2, &mut a);
                    number(0, &mut a);
                    a
                },
                "not yet written",
            ),
            (
                b"ABCD",
                {
                    let mut a = Vec::new();
                    action(2, 4, &mut a);
                    number(1 << 1 | 1, &mut a);
                    a
                },
                "moves outside",
            ),
            (
                b"ABCD",
                {
                    let mut a = Vec::new();
                    action(0, 2, &mut a);
                    a
                },
                "before the target size",
            ),
            (
                b"AB",
                {
                    let mut a = Vec::new();
                    action(0, 4, &mut a);
                    a
                },
                "past the target size",
            ),
        ];
        for (target, actions, reason) in cases {
            let bps = Bps::parse(patch(&source, target, &actions, b"")).unwrap();
            let error = apply_all(source.clone(), &[bps]).unwrap_err();
            assert!(error.contains(reason), "{reason}: {error}");
        }
        // A target read past the patch's end, and metadata past it.
        let mut actions = Vec::new();
        action(1, 4, &mut actions);
        actions.extend_from_slice(b"AB");
        let bps = Bps::parse(patch(&source, b"ABCD", &actions, b"")).unwrap();
        assert!(
            apply_all(source.clone(), &[bps])
                .unwrap_err()
                .contains("past the patch")
        );
        let mut bytes = MAGIC.to_vec();
        for size in [4, 4, 100] {
            number(size, &mut bytes);
        }
        bytes.extend_from_slice(&[0; 8]);
        let crc = crc32fast::hash(&bytes);
        bytes.extend_from_slice(&crc.to_le_bytes());
        assert!(Bps::parse(bytes).unwrap_err().contains("metadata"));
        assert!(
            Bps::parse(b"IPS1....".to_vec())
                .unwrap_err()
                .contains("BPS1")
        );
        // A target over the cartridge limit is refused before any work.
        let mut bytes = MAGIC.to_vec();
        number(4, &mut bytes);
        number(CARTRIDGE_ROM_MAX_BYTES as u64 + 1, &mut bytes);
        number(0, &mut bytes);
        bytes.extend_from_slice(&[0; 8]);
        let crc = crc32fast::hash(&bytes);
        bytes.extend_from_slice(&crc.to_le_bytes());
        assert!(Bps::parse(bytes).unwrap_err().contains("cartridge limit"));
    }

    #[test]
    fn a_patch_for_the_canonical_order_applies_to_a_byte_swapped_dump() {
        let mut z64 = vec![0; pinch64_core::CARTRIDGE_ROM_MIN_BYTES];
        z64[..4].copy_from_slice(&CartridgeImage::Z64_SIGNATURE);
        z64[0x20..0x24].copy_from_slice(b"TEST");
        let mut target = z64.clone();
        target[0x20..0x24].copy_from_slice(b"BEST");
        let mut actions = Vec::new();
        action(0, 0x20, &mut actions);
        action(1, 1, &mut actions);
        actions.push(b'B');
        action(2, z64.len() as u64 - 0x21, &mut actions);
        number(0x21 << 1, &mut actions);
        let bps = Bps::parse(patch(&z64, &target, &actions, b"")).unwrap();
        let mut v64 = z64.clone();
        for pair in v64.as_chunks_mut::<2>().0 {
            pair.swap(0, 1);
        }
        let (result, views) = apply_all(v64.clone(), &[bps]).unwrap();
        assert_eq!(views, [SourceView::Canonical]);
        assert_eq!(result, target);
        // The input is untouched.
        assert_eq!(&v64[..4], &[0x37, 0x80, 0x40, 0x12]);
    }

    #[test]
    fn a_patch_for_any_byte_order_makes_the_same_game() {
        let mut game = vec![0; 0x1000];
        game[..4].copy_from_slice(&CartridgeImage::Z64_SIGNATURE);
        game[0x20..0x24].copy_from_slice(b"Name");
        let mut changed = game.clone();
        changed[0x20..0x24].copy_from_slice(b"Nome");
        let image = CartridgeImage::from_bytes(game.clone()).unwrap();
        let order = |bytes: &[u8], unit: usize| -> Vec<u8> {
            let groups = bytes.chunks_exact(unit);
            groups
                .flat_map(|group| group.iter().rev().copied())
                .collect()
        };
        let make = |source: &[u8], target: &[u8]| {
            // The whole target, taken from the patch.
            let mut actions = Vec::new();
            number(((target.len() as u64 - 1) << 2) | 1, &mut actions);
            actions.extend(target);
            Bps::parse(patch(source, target, &actions, b"")).unwrap()
        };
        for unit in [1, 2, 4] {
            let patch = make(&order(&game, unit), &order(&changed, unit));
            let result = apply_to_image(&image, &patch).unwrap();
            assert_eq!(result, order(&changed, unit));
            let result = CartridgeImage::from_bytes(result).unwrap();
            assert_eq!(result.bytes(), changed);
            // It fits the original only, not its own result.
            assert_eq!(apply_to_image(&result, &patch), Err(Refusal::OtherImage));
        }
        let mut wrong = make(&game, &changed);
        wrong.target_crc ^= 1;
        assert!(matches!(
            apply_to_image(&image, &wrong),
            Err(Refusal::Damaged(_))
        ));
    }
}
