// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;

type Card = [u8; CONTROLLER_PAK_BYTES];

fn pak_space(card: &Card) -> PakSpace {
    pak_directory(card).0
}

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
    let empty = [PakNote::default(); 16];
    assert_eq!(pak_directory(&raw), (PakSpace::Blank, empty));
    raw[CONTROLLER_PAK_BYTES - 1] = 1;
    assert_eq!(pak_directory(&raw), (PakSpace::Unknown, empty));
    assert_eq!(
        pak_directory(&empty_formatted()),
        (
            PakSpace::Formatted {
                free_pages: 123,
                free_notes: 16,
            },
            empty,
        )
    );
}

#[test]
fn reads_raw_note_fields_and_counts_fragmented_chains_in_slot_order() {
    let mut card = empty_formatted();
    note(&mut card, 2, &[127, 8, 91]);
    note(&mut card, 13, &[42, 5]);
    // Slot 2 uses the __OSDir offsets from libreultra's pinned controller.h.
    // Give reserved bytes and all bytes of the extension distinct values.
    card[0x340..0x360].copy_from_slice(&[
        0x01, 0x4b, 0x80, 0x45, 0x50, 0x36, 0, 127, 2, 3, 0x55, 0xaa, 0x10, 0x00, 0x4e, 0xee, 0x1a,
        0x29, 0x00, 0x42, 0xff, 0x0f, 0x55, 0x44, 0x9f, 0x20, 0x11, 0x00, 0x22, 0x33, 0x00, 0xf0,
    ]);
    card.copy_within(0x100..0x200, 0x200);
    let mut expected = [PakNote::default(); 16];
    expected[2] = PakNote {
        game: [0x01, 0x4b, 0x80, 0x45],
        name: [
            0x1a, 0x29, 0x00, 0x42, 0xff, 0x0f, 0x55, 0x44, 0x9f, 0x20, 0x11, 0x00, 0x22, 0x33,
            0x00, 0xf0,
        ],
        extension: [0x10, 0x00, 0x4e, 0xee],
        blocks: 3,
    };
    expected[13] = PakNote {
        game: *b"NPQE",
        name: [0x29, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
        extension: [0; 4],
        blocks: 2,
    };
    assert_eq!(
        pak_directory(&card),
        (
            PakSpace::Formatted {
                free_pages: 118,
                free_notes: 14,
            },
            expected,
        )
    );
}

#[test]
fn counts_the_last_slot_and_all_123_blocks() {
    let mut card = empty_formatted();
    let pages: Vec<_> = (5..128).collect();
    note(&mut card, 15, &pages);
    card.copy_within(0x100..0x200, 0x200);
    let (space, notes) = pak_directory(&card);
    assert_eq!(
        space,
        PakSpace::Formatted {
            free_pages: 0,
            free_notes: 15,
        }
    );
    assert_eq!(notes[15].blocks, 123);
    assert_eq!(notes[..15], [PakNote::default(); 15]);
}

#[test]
fn withholds_valid_notes_if_a_later_entry_or_page_is_invalid() {
    let mut card = empty_formatted();
    note(&mut card, 0, &[5]);
    note(&mut card, 15, &[6]);
    card.copy_within(0x100..0x200, 0x200);
    let empty = [PakNote::default(); 16];
    assert_eq!(pak_directory(&card).1[0].blocks, 1);

    entry(&mut card, 15)[8] = 0;
    assert_eq!(pak_directory(&card), (PakSpace::Unknown, empty));

    entry(&mut card, 15)[8] = 2;
    link(&mut card, 127, 1);
    card.copy_within(0x100..0x200, 0x200);
    assert_eq!(pak_directory(&card), (PakSpace::Unknown, empty));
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
fn libdragon_zero_code_notes_are_visible_without_claiming_free_space() {
    let mut card = empty_formatted();
    note(&mut card, 0, &[5]);
    note(&mut card, 4, &[7, 6]);
    card.copy_within(0x100..0x200, 0x200);
    // The libdragon writer can leave vendor and region zero, set E5,
    // and mark a completed entry with status 2 and reserved byte 3.
    entry(&mut card, 0)[..6].copy_from_slice(b"\0\0\0\0E5");
    let (space, notes) = pak_directory(&card);
    assert_eq!(space, PakSpace::Unknown);
    assert_eq!(notes[0].game, [0; 4]);
    assert_eq!(notes[0].blocks, 1);
    assert_eq!(notes[0].name[0], 0x29);
    assert_eq!(notes[4].game, *b"NPQE");
    assert_eq!(notes[4].blocks, 2);

    let hidden = (PakSpace::Unknown, [PakNote::default(); 16]);
    for byte in [4, 5, 8, 9, 16] {
        let mut partial = card;
        entry(&mut partial, 0)[byte] = 0;
        assert_eq!(pak_directory(&partial), hidden, "byte {byte}");
    }
    // Even a plausible writer signature cannot excuse a cross-linked page.
    entry(&mut card, 4)[7] = 5;
    assert_eq!(pak_directory(&card), hidden);
}

// Retail games set bit 1 of the status once a note holds data and leave the
// rest of the byte as they found it, so 0x82, 0x3f and 0x0a are all written.
#[test]
fn a_written_note_can_have_other_status_bits() {
    use crate::AutoPak;
    let hex = "0c8036b2176228e8a9fdfced918799b073c755ab5aa76b93dd056245c1c36fbe";
    let listed = std::array::from_fn(|i| u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).unwrap());
    let mut card = empty_formatted();
    note(&mut card, 0, &[5]);
    card.copy_within(0x100..0x200, 0x200);
    for status in [2, 0x82, 0x3f, 0x0a, 0xbf] {
        entry(&mut card, 0)[8] = status;
        let (space, notes) = pak_directory(&card);
        assert_eq!(
            space,
            PakSpace::Formatted {
                free_pages: 122,
                free_notes: 15
            },
            "{status:#x}"
        );
        assert_eq!(notes[0].blocks, 1);
        assert!(AutoPak::can_mount_card([0; 32], &card));
        // The guards for listed games keep what they were measured with.
        assert_eq!(AutoPak::can_mount_card(listed, &card), status == 2);
    }
    entry(&mut card, 0)[8] = 0x81;
    assert_eq!(pak_space(&card), PakSpace::Unknown);
}

#[test]
fn an_unlisted_game_keeps_a_card_that_an_interrupted_write_left() {
    use crate::AutoPak;
    let mount = |card: &Card| AutoPak::can_mount_card([0; 32], card);
    let mut card = empty_formatted();
    // The first table has a new note and the backup does not.
    note(&mut card, 0, &[5]);
    assert_eq!(pak_space(&card), PakSpace::Unknown);
    assert!(mount(&card));
    card[0x101] ^= 1;
    assert!(mount(&card));
    // With no table left, or a damaged ID, a game could format the card.
    card[0x201] ^= 1;
    assert!(!mount(&card));
    let mut card = empty_formatted();
    card[0x3c] ^= 1;
    assert!(!mount(&card));
    assert!(!mount(&[0; crate::CONTROLLER_PAK_BYTES]));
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

#[test]
fn doom_64_checks_the_entire_note_key_and_allocation() {
    use crate::AutoPak;
    let hex = "d3404a7e8ca9d20ba034651932e67aa90c6c475c5f4738f222cd1e3056df935f";
    let digest = std::array::from_fn(|i| u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).unwrap());
    let mount = |card: &Card| AutoPak::can_mount_card(digest, card);
    use crate::PakStateCheck::{Allow, Refuse, RequireCheckedMount};
    let check = |card: &Card| AutoPak::check_state_card(digest, card);
    let resume = |card: &Card| check(card) != Refuse;
    let displace = |card: &Card| AutoPak::can_displace_card(digest, card);
    let add = |card: &mut Card, slot, pages: &[u8]| {
        note(card, slot, pages);
        let dir = entry(card, slot);
        dir[..6].copy_from_slice(b"NDME5D");
        dir[9] = 0;
        dir[16..23].copy_from_slice(&[0x1d, 0x28, 0x28, 0x26, 0x0f, 0x16, 0x14]);
        card.copy_within(0x100..0x200, 0x200);
    };
    let mut card = empty_formatted();
    assert!(mount(&card));
    add(&mut card, 15, &[127, 5]);
    assert!(mount(&card) && check(&card) == Allow);
    let original = card;

    // During creation the game marks the note written one field later.
    entry(&mut card, 15)[8] = 0;
    assert!(!mount(&card) && check(&card) == RequireCheckedMount && displace(&card));
    entry(&mut card, 15)[5] ^= 1;
    assert!(!resume(&card) && !displace(&card));
    entry(&mut card, 15)[5] ^= 1;
    card[0x101] ^= 1;
    assert!(!mount(&card) && check(&card) == RequireCheckedMount && !displace(&card));
    // The backup can cover an interrupted checksum, but a one-bank card
    // has no bank 1 on either copy. Check this even in a pending entry.
    card[0x100 + 2 * 127] = 1;
    assert!(!resume(&card));
    card[0x100 + 2 * 127] = 0;
    card[0x201] ^= 1;
    assert!(!resume(&card));
    card[0x101] ^= 1;
    card[0x200 + 2 * 127] = 1;
    assert!(!resume(&card));

    // A manual checkpoint can carry two checksummed tables that disagree
    // on the size of this note. Swapping which one is primary cannot make
    // that ambiguous card safe to restore automatically.
    card = original;
    link(&mut card, 127, 1);
    link(&mut card, 5, 3);
    assert!(!resume(&card));
    for i in 0x100..0x200 {
        card.swap(i, i + 0x100);
    }
    assert!(!resume(&card));

    for pages in [&[45][..], &[45, 46, 47]] {
        let mut wrong_size = empty_formatted();
        add(&mut wrong_size, 1, pages);
        assert!(matches!(pak_space(&wrong_size), PakSpace::Formatted { .. }));
        assert!(!mount(&wrong_size) && !resume(&wrong_size));
        entry(&mut wrong_size, 1)[..4].fill(0);
        assert!(!mount(&wrong_size) && !resume(&wrong_size));
    }
    card = original;
    add(&mut card, 0, &[6, 7]);
    assert!(!mount(&card) && !resume(&card));
    // A different game, company, extension or name is a separate note.
    for index in [3, 5, 12, 23] {
        entry(&mut card, 0)[index] ^= 1;
        assert!(mount(&card) && resume(&card));
        entry(&mut card, 0)[index] ^= 1;
    }
    card = original;
    card[0x20] ^= 1;
    assert!(!mount(&card) && !resume(&card));
}

#[test]
fn auto_mount_requires_a_formatted_card_with_a_nonwrapping_inverse() {
    assert!(mount_directory(&[0; CONTROLLER_PAK_BYTES]).is_none());

    let mut card = empty_formatted();
    // The device and bank/version words contribute 0x0200 to the sum.
    for (serial_word, stored_checksums, can_mount) in [
        ([0xfd, 0xf2], [0xff, 0xf2, 0, 0], true),
        ([0xfd, 0xf3], [0xff, 0xf3, 0xff, 0xff], false),
    ] {
        for offset in ID_OFFSETS {
            card[offset..offset + 2].copy_from_slice(&serial_word);
            card[offset + 28..offset + 32].copy_from_slice(&stored_checksums);
        }
        assert!(matches!(pak_space(&card), PakSpace::Formatted { .. }));
        assert_eq!(mount_directory(&card).is_some(), can_mount);
        assert_eq!(resumable_card(&card), can_mount);
    }

    let mut card = empty_formatted();
    card[0x101] ^= 1;
    card.copy_within(0x100..0x200, 0x200);
    assert!(mount_directory(&card).is_none());
}

#[test]
fn checkpoint_needs_a_stable_id_and_either_allocation_table() {
    let mut card = empty_formatted();
    assert!(resumable_card(&card));
    for offset in ID_OFFSETS {
        card[offset] ^= 1;
        assert!(!resumable_card(&card));
        card[offset] ^= 1;
    }
    for offset in [0x101, 0x201] {
        card[offset] ^= 1;
        assert!(resumable_card(&card));
        assert!(mount_directory(&card).is_none());
        card[offset] ^= 1;
    }
    card[0x101] ^= 1;
    card[0x201] ^= 1;
    assert!(!resumable_card(&card));
}

#[test]
fn newly_created_cards_have_redundant_ids_and_all_pages_free() {
    // Include 0xfef2 + 0x0101 = 0xfff3, where widened inverse
    // subtraction by a guest would otherwise reject a wrapping checksum.
    for (serial, checksum, inverse) in [
        (0x1234_u64, 0x1335_u16, 0xecbd_u16),
        (0xfef2, 3, 0xffef),
        (u64::MAX, 0xfd, 0xfef5),
    ] {
        let card = new_controller_pak(serial);
        for offset in ID_OFFSETS {
            let id = &card[offset..offset + 32];
            assert_eq!(id[8..16], serial.to_be_bytes());
            assert_eq!(id[24..28], [0, 1, 1, 0]);
            assert_eq!(id[28..30], checksum.to_be_bytes());
            assert_eq!(id[30..], inverse.to_be_bytes());
        }
        assert_eq!(card[0x100..], empty_formatted()[0x100..]);
        assert_eq!(
            pak_space(&card),
            PakSpace::Formatted {
                free_pages: 123,
                free_notes: 16
            }
        );
    }
}
