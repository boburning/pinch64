// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;

type Card = [u8; CONTROLLER_PAK_BYTES];

const ID_OFFSETS: [usize; 4] = [0x20, 0x60, 0x80, 0xc0];
// A synthetic serial word (0x1234), device word 1 and bank/version word 0x01ff.
// Their sum is 0x1434, with inverse checksum 0xfff2 - 0x1434 = 0xebbe.
const ID: [u8; 32] = [
    0x12, 0x34, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 0xff,
    0x14, 0x34, 0xeb, 0xbe,
];

fn empty_formatted() -> Card {
    let mut card = [0; CONTROLLER_PAK_BYTES];
    for offset in ID_OFFSETS {
        card[offset..offset + ID.len()].copy_from_slice(&ID);
    }
    for page in 5..128 {
        card[0x101 + 2 * page] = 3;
    }
    // 123 free allocation entries, each 0x0003. The checksum is 369 mod 256.
    card[0x101] = 113;
    card.copy_within(0x100..0x200, 0x200);
    card
}

fn entry(card: &mut Card, slot: usize) -> &mut [u8] {
    let offset = 0x300 + 32 * slot;
    &mut card[offset..offset + 32]
}

fn note(card: &mut Card, slot: usize, pages: &[u8]) {
    let entry = entry(card, slot);
    entry[..6].copy_from_slice(b"NPQEP6");
    entry[7] = pages[0];
    entry[8] = 2;
    entry[9] = 3;
    entry[16] = 0x29; // Pak filename character 'P'.
    for (index, &page) in pages.iter().enumerate() {
        link(card, page, pages.get(index + 1).copied().unwrap_or(1));
    }
}

fn link(card: &mut Card, page: u8, target: u8) {
    let offset = 0x101 + 2 * usize::from(page);
    card[0x101] = card[0x101].wrapping_sub(card[offset]).wrapping_add(target);
    card[offset] = target;
}

#[test]
fn distinguishes_blank_formatted_and_unrecognized_images() {
    let mut raw = [0; CONTROLLER_PAK_BYTES];
    assert_eq!(pak_space(&raw), PakSpace::Blank);
    raw[CONTROLLER_PAK_BYTES - 1] = 1;
    assert_eq!(pak_space(&raw), PakSpace::Unknown);
    assert_eq!(
        pak_space(&empty_formatted()),
        PakSpace::Formatted {
            free_pages: 123,
            free_notes: 16,
        }
    );
}

#[test]
fn counts_fragmented_chains_and_a_full_card() {
    let mut card = empty_formatted();
    note(&mut card, 2, &[127, 8, 91]);
    note(&mut card, 13, &[42, 5]);
    card.copy_within(0x100..0x200, 0x200);
    assert_eq!(
        pak_space(&card),
        PakSpace::Formatted {
            free_pages: 118,
            free_notes: 14,
        }
    );

    let remaining: Vec<_> = (5..128)
        .filter(|page| ![5, 8, 42, 91, 127].contains(page))
        .collect();
    note(&mut card, 15, &remaining);
    card.copy_within(0x100..0x200, 0x200);
    assert_eq!(
        pak_space(&card),
        PakSpace::Formatted {
            free_pages: 0,
            free_notes: 13,
        }
    );
}

#[test]
fn counts_a_full_directory_with_space_remaining() {
    let mut card = empty_formatted();
    for (slot, page) in (5..21).enumerate() {
        note(&mut card, slot, &[page]);
    }
    card.copy_within(0x100..0x200, 0x200);
    assert_eq!(
        pak_space(&card),
        PakSpace::Formatted {
            free_pages: 107,
            free_notes: 0,
        }
    );
}

#[test]
fn rejects_cycles_orphans_and_links_outside_note_data() {
    for (case, page, target) in [
        ("cycle", 6, 5),
        ("orphan", 7, 1),
        ("free", 6, 3),
        ("reserved", 6, 4),
        ("out of range", 6, 128),
    ] {
        let mut card = empty_formatted();
        note(&mut card, 0, &[5, 6]);
        link(&mut card, page, target);
        card.copy_within(0x100..0x200, 0x200);
        assert_eq!(pak_space(&card), PakSpace::Unknown, "{case}");
    }
}

#[test]
fn rejects_overlapping_chains() {
    let mut card = empty_formatted();
    note(&mut card, 0, &[5, 7]);
    note(&mut card, 1, &[6, 7]);
    card.copy_within(0x100..0x200, 0x200);
    assert_eq!(pak_space(&card), PakSpace::Unknown);
}

#[test]
fn a_deleted_note_can_retain_the_reserved_byte() {
    let mut card = empty_formatted();
    entry(&mut card, 0)[9] = 3;
    assert_eq!(
        pak_space(&card),
        PakSpace::Formatted {
            free_pages: 123,
            free_notes: 16
        }
    );
    entry(&mut card, 0)[10] = 1;
    assert_eq!(pak_space(&card), PakSpace::Unknown);
}

#[test]
fn rejects_malformed_nonempty_directory_entries() {
    for (case, fields) in [
        ("game ID", 0..4),
        ("company ID", 4..6),
        ("start page", 6..8),
        ("status", 8..9),
    ] {
        let mut card = empty_formatted();
        note(&mut card, 0, &[5]);
        card.copy_within(0x100..0x200, 0x200);
        entry(&mut card, 0)[fields].fill(0);
        assert_eq!(pak_space(&card), PakSpace::Unknown, "{case}");
    }
    let mut card = empty_formatted();
    entry(&mut card, 15)[31] = 0x5a;
    assert_eq!(pak_space(&card), PakSpace::Unknown);
}

#[test]
fn rejects_bad_or_disagreeing_id_records() {
    for field in [28, 30] {
        let mut card = empty_formatted();
        for offset in ID_OFFSETS {
            card[offset + field] ^= 1;
        }
        assert_eq!(pak_space(&card), PakSpace::Unknown, "checksum byte {field}");
    }

    let mut card = empty_formatted();
    // Adjust both checksums for a different serial word in one replica.
    card[0xc1] = 0x35;
    card[0xdd] = 0x35;
    card[0xdf] = 0xbd;
    assert_eq!(pak_space(&card), PakSpace::Unknown);

    let mut card = empty_formatted();
    // Clear the memory device bit and correct both checksums.
    for offset in ID_OFFSETS {
        card[offset + 25] = 0;
        card[offset + 29] = 0x33;
        card[offset + 31] = 0xbf;
    }
    assert_eq!(pak_space(&card), PakSpace::Unknown);

    let mut card = empty_formatted();
    // Two-bank ID with consistent replicas and corrected checksums.
    for offset in ID_OFFSETS {
        card[offset + 26] = 2;
        card[offset + 28] = 0x15;
        card[offset + 30] = 0xea;
    }
    assert_eq!(pak_space(&card), PakSpace::Unknown);
}

#[test]
fn rejects_bad_or_disagreeing_allocation_tables() {
    let mut card = empty_formatted();
    card[0x101] ^= 1;
    card.copy_within(0x100..0x200, 0x200);
    assert_eq!(pak_space(&card), PakSpace::Unknown);

    let mut card = empty_formatted();
    // The second table still describes the empty card with a valid checksum.
    note(&mut card, 0, &[5]);
    assert_eq!(pak_space(&card), PakSpace::Unknown);
}
