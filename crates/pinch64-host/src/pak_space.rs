// SPDX-License-Identifier: GPL-3.0-or-later

use crate::CONTROLLER_PAK_BYTES;

/// Allocation information only. A consistent directory says nothing about
/// the contents of the game saves or whether they have reached storage.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PakSpace {
    /// The all-zero image used for a new virtual card.
    Blank,
    /// Unsupported, inconsistent or in the middle of a guest update.
    Unknown,
    Formatted {
        free_pages: u8,
        free_notes: u8,
    },
}

/// Raw directory fields for a note in a standard one-bank Controller Pak.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
#[repr(C)]
pub struct PakNote {
    /// Four-byte game code in on-card byte order.
    pub game: [u8; 4],
    /// Name in the Controller Pak character set.
    pub name: [u8; 16],
    /// Extension in the Controller Pak character set.
    pub extension: [u8; 4],
    /// Number of 256-byte blocks in the note, or zero for an empty slot.
    pub blocks: u8,
}

const FIRST_DATA: usize = 5;
const PAGES: usize = 128;
const END: u16 = 1;
const FREE: u16 = 3;
/// Set in a note's status byte once it holds data. Retail games leave the
/// other bits as they found them, so they carry no meaning.
const WRITTEN: u8 = 2;

fn id_checksum(id: &[u8]) -> u16 {
    id[..28].as_chunks::<2>().0.iter().fold(0u16, |sum, &pair| {
        sum.wrapping_add(u16::from_be_bytes(pair))
    })
}

/// Make a new empty, formatted one-bank Controller Pak. The caller supplies
/// a fresh serial at media creation. Never regenerate it on mount or reset.
/// See [`pak_directory`] for format references.
pub fn new_controller_pak(serial: u64) -> crate::ControllerPak {
    let mut card = Box::new([0; CONTROLLER_PAK_BYTES]);
    let mut id = [0; 32];
    id[8..16].copy_from_slice(&serial.to_be_bytes());
    id[25] = 1; // memory device
    id[26] = 1; // one bank
    // libdragon checks the inverse in widened arithmetic. Keep the sum
    // below 0xfff3 even for serials where a 16-bit subtraction would wrap.
    if id_checksum(&id) > 0xfff2 {
        id[7] = 16;
    }
    let sum = id_checksum(&id);
    id[28..30].copy_from_slice(&sum.to_be_bytes());
    id[30..].copy_from_slice(&(0xfff2 - sum).to_be_bytes());
    for offset in [0x20, 0x60, 0x80, 0xc0] {
        card[offset..offset + 32].copy_from_slice(&id);
    }
    for page in FIRST_DATA..PAGES {
        let offset = 0x100 + 2 * page;
        card[offset..offset + 2].copy_from_slice(&FREE.to_be_bytes());
        card[0x101] = card[0x101].wrapping_add(FREE as u8);
    }
    card.copy_within(0x100..0x200, 0x200);
    card
}

pub(crate) fn mount_directory(card: &[u8; CONTROLLER_PAK_BYTES]) -> Option<[PakNote; 16]> {
    // libdragon verifies the ID inverse in widened arithmetic. Some standard
    // IDs pass the wrapping check but would be reformatted by Free64Doom.
    let checksum = u16::from_be_bytes([card[0x3c], card[0x3d]]);
    let (space, notes) = pak_directory(card);
    (checksum <= 0xfff2 && plain_status(card) && matches!(space, PakSpace::Formatted { .. }))
        .then_some(notes)
}

// The checks for listed games were measured on cards with no other status bits.
fn plain_status(card: &[u8; CONTROLLER_PAK_BYTES]) -> bool {
    directory_entries(card)
        .iter()
        .all(|entry| entry[8] & !WRITTEN == 0)
}

fn valid_id(card: &[u8; CONTROLLER_PAK_BYTES]) -> bool {
    let id = &card[0x20..0x40];
    let sum = id_checksum(id);
    // osPfsInitPak requires the memory device bit even on a checksummed ID.
    id[25] & 1 != 0
        && id[26] == 1
        && id[28..30] == sum.to_be_bytes()
        && id[30..] == 0xfff2u16.wrapping_sub(sum).to_be_bytes()
        && [0x60, 0x80, 0xc0]
            .iter()
            .all(|&offset| &card[offset..offset + 32] == id)
}

fn valid_table_checksum(table: &[u8]) -> bool {
    let checksum = table[2 * FIRST_DATA..]
        .as_chunks::<2>()
        .0
        .iter()
        .fold(0u8, |sum, pair| sum.wrapping_add(pair[1]));
    table[1] == checksum
}

// libdragon writes the alternate allocation table before updating the
// previous copy. Either checksum can be temporarily invalid, and the
// directory need not yet reflect the new allocation. See HARDWARE_RESEARCH.
pub(crate) fn resumable_card(card: &[u8; CONTROLLER_PAK_BYTES]) -> bool {
    valid_id(card)
        && u16::from_be_bytes([card[0x3c], card[0x3d]]) <= 0xfff2
        && (valid_table_checksum(&card[0x100..0x200]) || valid_table_checksum(&card[0x200..0x300]))
}

pub(crate) fn directory_entries(card: &[u8; CONTROLLER_PAK_BYTES]) -> &[[u8; 32]] {
    card[0x300..0x500].as_chunks::<32>().0
}

pub(crate) fn matching_tables(card: &[u8; CONTROLLER_PAK_BYTES]) -> bool {
    card[0x100..0x200] == card[0x200..0x300]
}

// A game can checkpoint between writing the two tables or after allocating
// its note but before marking it written. Only that slot may still be pending.
pub(crate) fn resume_directory(
    card: &[u8; CONTROLLER_PAK_BYTES],
    pending: Option<usize>,
) -> Option<[PakNote; 16]> {
    if !resumable_card(card) || !plain_status(card) {
        return None;
    }
    // An interrupted table write can leave one checksum invalid. With
    // two valid but different allocations we cannot infer which is safe.
    let first = &card[0x100..0x200];
    let other = &card[0x200..0x300];
    // The SDK sums both bytes of each link. Only on a one-bank card
    // with zero bank bytes does the page checksum agree. Check even
    // the copy we might discard. See HARDWARE_RESEARCH.md, Doom 64.
    if [first, other].iter().any(|table| {
        table[2 * FIRST_DATA..]
            .iter()
            .step_by(2)
            .any(|&bank| bank != 0)
    }) {
        return None;
    }
    let table = if valid_table_checksum(first) {
        if first != other && valid_table_checksum(other) {
            return None;
        }
        first
    } else {
        other
    };
    let (space, notes) = inspect_directory(card, table, pending);
    matches!(space, PakSpace::Formatted { .. }).then_some(notes)
}

/// Inspect the standard one-bank Controller Pak layout without mounting or
/// repairing it. The notes are in physical slot order. Every slot is empty
/// when the image is blank or the allocation cannot be validated.
/// A libdragon note without a game code can be displayed after validation,
/// but space stays unknown because other readers may treat it as unused.
///
/// See docs/PERIPHERALS.md (NUS-004), libdragon src/joybus/mempak.c at
/// 98154dafd5ac50e74ee09a5de1035d24a53f54f0 and libreultra src/io/controller.h
/// at 1aca5c13ca041cef86f8dc194b727361dad9c09b for the on-card format.
pub fn pak_directory(card: &[u8; CONTROLLER_PAK_BYTES]) -> (PakSpace, [PakNote; 16]) {
    let empty_notes = [PakNote::default(); 16];
    if card.iter().all(|byte| *byte == 0) {
        return (PakSpace::Blank, empty_notes);
    }
    let table = &card[0x100..0x200];
    if !valid_id(card) || !valid_table_checksum(table) || !matching_tables(card) {
        return (PakSpace::Unknown, empty_notes);
    }
    inspect_directory(card, table, None)
}

fn inspect_directory(
    card: &[u8; CONTROLLER_PAK_BYTES],
    table: &[u8],
    pending: Option<usize>,
) -> (PakSpace, [PakNote; 16]) {
    let empty_notes = [PakNote::default(); 16];
    // Each data page must be either free or reachable from exactly one
    // directory entry. This also bounds the walk on arbitrary imported data.
    let next = |page: usize| u16::from_be_bytes([table[2 * page], table[2 * page + 1]]);
    let mut used = [false; PAGES];
    let mut free_notes = 0;
    let mut missing_game_code = false;
    let mut notes = empty_notes;
    let entries = directory_entries(card);
    for (index, (note, entry)) in notes.iter_mut().zip(entries).enumerate() {
        // libreultra osPfsDeleteFile clears the directory fields but
        // leaves reserved byte 9 alone (libdragon sets it to 3).
        if entry[..9] == [0; 9] && entry[10..] == [0; 22] {
            free_notes += 1;
            continue;
        }
        let creating = pending == Some(index) && entry[8] == 0;
        if entry[4..6] == [0; 2] || (entry[8] & WRITTEN == 0 && !creating) {
            return (PakSpace::Unknown, empty_notes);
        }
        if entry[..4] == [0; 4] {
            // libdragon write_mempak_entry_data clears the vendor and sets
            // E5. With a zero region this leaves the whole game code blank.
            // Require its completed note layout and a name before showing it.
            if &entry[4..6] != b"E5" || entry[9..12] != [3, 0, 0] || entry[16] == 0 {
                return (PakSpace::Unknown, empty_notes);
            }
            missing_game_code = true;
        }
        let mut page = usize::from(u16::from_be_bytes([entry[6], entry[7]]));
        loop {
            if !(FIRST_DATA..PAGES).contains(&page) || used[page] {
                return (PakSpace::Unknown, empty_notes);
            }
            used[page] = true;
            note.blocks += 1;
            match next(page) {
                END => break,
                other => page = usize::from(other),
            }
        }
        note.game.copy_from_slice(&entry[..4]);
        note.name.copy_from_slice(&entry[0x10..]);
        note.extension.copy_from_slice(&entry[0x0c..0x10]);
    }

    let mut free_pages = 0;
    for (page, &allocated) in used.iter().enumerate().skip(FIRST_DATA) {
        if !allocated {
            if next(page) != FREE {
                return (PakSpace::Unknown, empty_notes);
            }
            free_pages += 1;
        }
    }
    if missing_game_code {
        return (PakSpace::Unknown, notes);
    }
    (
        PakSpace::Formatted {
            free_pages,
            free_notes,
        },
        notes,
    )
}

#[cfg(test)]
mod tests;
