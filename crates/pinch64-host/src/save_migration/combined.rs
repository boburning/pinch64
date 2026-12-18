// SPDX-License-Identifier: GPL-3.0-or-later

//! The combined save layout of Mupen64Plus-Next
//! (`libretro/libretro_memory.h` at `8623e490`), which ParaLLEl-N64 shares
//! and Pinch64's libretro core uses for `RETRO_MEMORY_SAVE_RAM`:
//!
//! | Offset | Bytes | Contents |
//! | --- | --- | --- |
//! | `0x00000` | `0x800` | EEPROM (4 Kbit boards use the first `0x200`), cartridge byte order |
//! | `0x00800` | `4 × 0x8000` | Controller Paks 1–4 |
//! | `0x20800` | `0x8000` | 32 KiB SRAM, each 32-bit word byte-reversed |
//! | `0x28800` | `0x20000` | FlashRAM, each 32-bit word byte-reversed |
//!
//! Mupen64Plus addresses SRAM and FlashRAM as host-order words (`^S8`, 3 on
//! little-endian hosts, `osal/preproc.h`), so its files hold each word's
//! bytes reversed; EEPROM is copied bytewise.
//!
//! The banked 96 KiB and linear 128 KiB SRAM boards do not fit that layout.
//! Pinch64 keeps their bytes after it, at `0x48800` in cartridge byte order,
//! so a file of another N64 core still loads into its own place.

use std::ops::Range;

use pinch64_core::SaveBoard;

use super::Medium;

pub const EEPROM: Range<usize> = 0x0_0000..0x0_0800;
/// Controller Pak 1, the one in controller 1; Paks 2–4 follow it.
pub const PAKS: Range<usize> = 0x0_0800..0x2_0800;
pub const SRAM: Range<usize> = 0x2_0800..0x2_8800;
pub const FLASHRAM: Range<usize> = 0x2_8800..0x4_8800;
/// Size of the combined layout.
pub const BYTES: usize = 0x4_8800;

/// Where a cartridge's save board lives in a combined file.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Layout {
    /// No save board: the file holds only the Controller Paks.
    None,
    /// In the combined layout at `offset`, `len` bytes, words byte-reversed
    /// when `swapped`.
    Combined {
        offset: usize,
        len: usize,
        swapped: bool,
    },
    /// After the combined layout, for boards it cannot hold.
    Appended { len: usize },
}

impl Layout {
    /// The layout for a save board, or for none.
    pub fn for_board(board: Option<&SaveBoard>) -> Self {
        Self::for_medium(board.map(|board| (Medium::of(board.device), board.bytes)))
    }

    /// The layout for a board of `bytes` on `medium`, or for none.
    pub fn for_medium(board: Option<(Medium, usize)>) -> Self {
        match board {
            None => Self::None,
            Some((Medium::Eeprom, len)) => {
                assert!(len <= EEPROM.len(), "EEPROM is 4 or 16 Kbit");
                Self::Combined {
                    offset: EEPROM.start,
                    len,
                    swapped: false,
                }
            }
            Some((Medium::Sram, len)) if len == SRAM.len() => Self::Combined {
                offset: SRAM.start,
                len,
                swapped: true,
            },
            Some((Medium::Sram, len)) => Self::Appended { len },
            Some((Medium::FlashRam, len)) => {
                assert_eq!(len, FLASHRAM.len(), "FlashRAM is 128 KiB");
                Self::Combined {
                    offset: FLASHRAM.start,
                    len,
                    swapped: true,
                }
            }
        }
    }

    /// Size of a file that holds this board.
    pub fn size(self) -> usize {
        match self {
            Self::None | Self::Combined { .. } => BYTES,
            Self::Appended { len } => BYTES + len,
        }
    }

    /// Where the board's bytes sit, and whether its words are byte-reversed
    /// there.
    pub fn region(self) -> Option<(Range<usize>, bool)> {
        match self {
            Self::None => None,
            Self::Combined {
                offset,
                len,
                swapped,
            } => Some((offset..offset + len, swapped)),
            Self::Appended { len } => Some((BYTES..BYTES + len, false)),
        }
    }
}

/// The bytes of Controller Pak `port` (zero-based) in a combined file.
pub fn pak_region(port: usize) -> Range<usize> {
    assert!(port < super::PAKS, "four controller ports");
    let len = PAKS.len() / super::PAKS;
    let start = PAKS.start + port * len;
    start..start + len
}

/// Reverse the bytes of each 32-bit word, as the sources store SRAM and
/// FlashRAM. A trailing partial word is left alone.
pub fn reverse_words(bytes: &mut [u8]) {
    for word in bytes.as_chunks_mut::<4>().0 {
        word.reverse();
    }
}
