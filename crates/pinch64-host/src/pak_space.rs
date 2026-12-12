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

const FIRST_DATA: usize = 5;
const PAGES: usize = 128;
const END: u16 = 1;
const FREE: u16 = 3;

/// Inspect the standard one-bank Controller Pak layout without mounting or
/// repairing it. See docs/PERIPHERALS.md (NUS-004) and libdragon mempak.c
/// at 98154dafd5ac50e74ee09a5de1035d24a53f54f0 for the on-card format.
pub fn pak_space(card: &[u8; CONTROLLER_PAK_BYTES]) -> PakSpace {
    if card.iter().all(|byte| *byte == 0) {
        return PakSpace::Blank;
    }
    let id = &card[0x20..0x40];
    let sum = id[..28].as_chunks::<2>().0.iter().fold(0u16, |sum, &pair| {
        sum.wrapping_add(u16::from_be_bytes(pair))
    });
    // osPfsInitPak requires the memory device bit even on a checksummed ID.
    if id[25] & 1 == 0
        || id[26] != 1
        || id[28..30] != sum.to_be_bytes()
        || id[30..] != 0xfff2u16.wrapping_sub(sum).to_be_bytes()
        || [0x60, 0x80, 0xc0]
            .iter()
            .any(|&offset| &card[offset..offset + 32] != id)
    {
        return PakSpace::Unknown;
    }

    let table = &card[0x100..0x200];
    let checksum = table[2 * FIRST_DATA..]
        .as_chunks::<2>()
        .0
        .iter()
        .fold(0u8, |sum, pair| sum.wrapping_add(pair[1]));
    if table[1] != checksum || table != &card[0x200..0x300] {
        return PakSpace::Unknown;
    }

    // Each data page must be either free or reachable from exactly one
    // directory entry. This also bounds the walk on arbitrary imported data.
    let next = |page: usize| u16::from_be_bytes([table[2 * page], table[2 * page + 1]]);
    let mut used = [false; PAGES];
    let mut free_notes = 0;
    for note in card[0x300..0x500].as_chunks::<32>().0 {
        // libreultra osPfsDeleteFile clears the directory fields but
        // leaves reserved byte 9 alone (libdragon sets it to 3).
        if note[..9] == [0; 9] && note[10..] == [0; 22] {
            free_notes += 1;
            continue;
        }
        if note[..4] == [0; 4] || note[4..6] == [0; 2] || note[8] != 2 {
            return PakSpace::Unknown;
        }
        let mut page = usize::from(u16::from_be_bytes([note[6], note[7]]));
        loop {
            if !(FIRST_DATA..PAGES).contains(&page) || used[page] {
                return PakSpace::Unknown;
            }
            used[page] = true;
            match next(page) {
                END => break,
                other => page = usize::from(other),
            }
        }
    }

    let mut free_pages = 0;
    for (page, &allocated) in used.iter().enumerate().skip(FIRST_DATA) {
        if !allocated {
            if next(page) != FREE {
                return PakSpace::Unknown;
            }
            free_pages += 1;
        }
    }
    PakSpace::Formatted {
        free_pages,
        free_notes,
    }
}

#[cfg(test)]
mod tests;
