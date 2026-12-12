// SPDX-License-Identifier: GPL-3.0-or-later

//! `RETRO_MEMORY_SAVE_RAM` for cartridges: the frontend's save file, and
//! [`FrontendMemory`], the raw buffer it and the Game Boy save memory use.
//!
//! A frontend can share one save file between N64 cores and load only
//! the bytes that fit. For compatibility with ordinary cartridge saves,
//! save memory uses Mupen64Plus-Next's combined layout
//! (`libretro/libretro_memory.h` at `8623e490`), which ParaLLEl-N64 shares:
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
//! bytes reversed; EEPROM is copied bytewise. Regions the cartridge does not
//! use are kept as the frontend loaded them, so another core's data survives.
//!
//! The layout always has four Controller Pak regions, so every cartridge has
//! save memory, with or without a save board. Controller *n*'s Controller Pak
//! is kept bytewise in the *n*th region. By default only controller 1 holds
//! one, as in Mupen64Plus-Next; a region whose controller holds no Controller
//! Pak is kept as loaded. A new Pak (no file loaded) is all zeros:
//! unformatted, where Mupen64Plus-Next writes a formatted file system.
//! Pinch64 does not invent file-system contents; most games offer to
//! initialize such a Pak, and a file another core formatted keeps its
//! formatted Paks.
//!
//! The banked 96 KiB and linear 128 KiB SRAM boards do not fit that layout.
//! Their bytes follow it, at `0x48800` in cartridge byte order, so a file of
//! another N64 core still loads into its own place and is kept: Pinch64 starts
//! such a board erased rather than misreading that core's data, and the file
//! only grows, though a core that saves only the combined layout drops
//! these bytes.

use std::ops::Range;

use pinch64_core::{CONTROLLER_PAK_BYTES, Machine};

const EEPROM: Range<usize> = 0x0_0000..0x0_0800;
/// Controller Pak 1, the one in controller 1; Paks 2–4 follow it.
const PAK: Range<usize> = 0x0_0800..0x0_8800;
/// Controller Paks in save memory, one per controller port.
pub(crate) const PAKS: usize = 4;
const SRAM: Range<usize> = 0x2_0800..0x2_8800;
const FLASHRAM: Range<usize> = 0x2_8800..0x4_8800;
/// Size of the combined layout.
pub const COMBINED_BYTES: usize = 0x4_8800;

/// Where a cartridge's save board lives in save memory.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Layout {
    /// No save board: save memory holds only the Controller Paks.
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
    /// The layout for the machine's declared save board.
    pub fn of(machine: &Machine) -> Self {
        if let Some(eeprom) = machine.cartridge_eeprom_bytes() {
            assert!(eeprom.len() <= EEPROM.len(), "EEPROM is 4 or 16 Kbit");
            Self::Combined {
                offset: EEPROM.start,
                len: eeprom.len(),
                swapped: false,
            }
        } else if let Some(sram) = machine.cartridge_sram_bytes() {
            if sram.len() == SRAM.len() {
                Self::Combined {
                    offset: SRAM.start,
                    len: SRAM.len(),
                    swapped: true,
                }
            } else {
                Self::Appended { len: sram.len() }
            }
        } else if let Some(flash) = machine.cartridge_flashram() {
            assert_eq!(flash.len(), FLASHRAM.len());
            Self::Combined {
                offset: FLASHRAM.start,
                len: FLASHRAM.len(),
                swapped: true,
            }
        } else {
            Self::None
        }
    }

    /// Size of save memory.
    pub fn size(self) -> usize {
        match self {
            Self::None | Self::Combined { .. } => COMBINED_BYTES,
            Self::Appended { len } => COMBINED_BYTES + len,
        }
    }

    /// Where the board's bytes sit in save memory, and whether its words are
    /// byte-reversed there.
    fn region(self) -> Option<(Range<usize>, bool)> {
        match self {
            Self::None => None,
            Self::Combined {
                offset,
                len,
                swapped,
            } => Some((offset..offset + len, swapped)),
            Self::Appended { len } => Some((COMBINED_BYTES..COMBINED_BYTES + len, false)),
        }
    }
}

/// Frontend-persisted memory with a fixed address until dropped.
///
/// The frontend keeps the address from `retro_get_memory_data` and reads and
/// writes the bytes itself (RetroArch's autosave thread reads them between
/// runs). Rust code therefore never borrows them as a slice: it reads and
/// writes only through the raw pointer, while holding the frontend lock.
pub struct FrontendMemory {
    data: *mut u8,
    len: usize,
}

// SAFETY: the memory is owned, like a `Box<[u8]>`; the raw pointer is only
// dereferenced by the methods below, which the frontend lock serializes.
unsafe impl Send for FrontendMemory {}

impl FrontendMemory {
    /// Memory that starts as `bytes`.
    pub fn new(bytes: Box<[u8]>) -> Self {
        let len = bytes.len();
        let data: *mut [u8] = Box::into_raw(bytes);
        Self {
            data: data.cast::<u8>(),
            len,
        }
    }

    /// The address the frontend uses.
    pub fn as_ptr(&mut self) -> *mut u8 {
        self.data
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// A copy of the bytes in `range`, as the frontend left them.
    pub fn read(&self, range: Range<usize>) -> Vec<u8> {
        assert!(range.start <= range.end && range.end <= self.len);
        let mut bytes = vec![0; range.len()];
        // SAFETY: `range` lies within the `len` bytes this owns.
        unsafe {
            core::ptr::copy_nonoverlapping(
                self.data.add(range.start),
                bytes.as_mut_ptr(),
                range.len(),
            );
        }
        bytes
    }

    /// Store `bytes` at `offset`.
    pub fn write(&mut self, offset: usize, bytes: &[u8]) {
        assert!(
            offset
                .checked_add(bytes.len())
                .is_some_and(|end| end <= self.len)
        );
        // SAFETY: the range lies within the `len` bytes this owns.
        unsafe {
            core::ptr::copy_nonoverlapping(bytes.as_ptr(), self.data.add(offset), bytes.len());
        }
    }
}

impl Drop for FrontendMemory {
    fn drop(&mut self) {
        // SAFETY: `data` and `len` came from `Box::into_raw` in `new`.
        drop(unsafe { Box::from_raw(core::ptr::slice_from_raw_parts_mut(self.data, self.len)) });
    }
}

/// Save memory: [`FrontendMemory`] in the combined layout.
pub struct SaveMemory {
    memory: FrontendMemory,
    layout: Layout,
}

impl SaveMemory {
    /// Erased memory (all ones, as erased EEPROM, SRAM and FlashRAM read) of
    /// the layout's size.
    pub fn new(layout: Layout) -> Self {
        Self {
            memory: FrontendMemory::new(vec![0xff; layout.size()].into_boxed_slice()),
            layout,
        }
    }

    /// The address the frontend uses.
    pub fn as_ptr(&mut self) -> *mut u8 {
        self.memory.as_ptr()
    }

    pub fn len(&self) -> usize {
        self.memory.len()
    }

    /// Other cores may discard everything after the combined layout.
    pub fn has_extended_sram(&self) -> bool {
        matches!(self.layout, Layout::Appended { .. })
    }

    /// The board's bytes, in cartridge byte order, as the frontend left them.
    pub fn board(&self) -> Option<Vec<u8>> {
        let (range, swapped) = self.layout.region()?;
        let mut bytes = self.memory.read(range);
        if swapped {
            reverse_words(&mut bytes);
        }
        Some(bytes)
    }

    /// The bytes of the Controller Pak of controller `port + 1`, as the
    /// frontend left them.
    pub fn pak(&self, port: usize) -> Box<[u8; CONTROLLER_PAK_BYTES]> {
        self.memory
            .read(pak_region(port))
            .into_boxed_slice()
            .try_into()
            .expect("a Pak region holds one Pak")
    }

    /// Store the committed bytes of the Controller Pak of controller
    /// `port + 1`.
    pub fn publish_pak(&mut self, port: usize, pak: &[u8; CONTROLLER_PAK_BYTES]) {
        self.memory.write(pak_region(port).start, pak);
    }

    /// Store the board's committed bytes, in cartridge byte order; the rest of
    /// save memory is unchanged.
    pub fn publish(&mut self, board: &[u8]) {
        let Some((range, swapped)) = self.layout.region() else {
            return;
        };
        assert_eq!(board.len(), range.len(), "the board keeps its size");
        let mut bytes = board.to_vec();
        if swapped {
            reverse_words(&mut bytes);
        }
        self.memory.write(range.start, &bytes);
    }
}

/// The region of the Controller Pak of controller `port + 1`: Mupen64Plus-Next's
/// `mempack[4]` array.
fn pak_region(port: usize) -> Range<usize> {
    assert!(port < PAKS, "four controller ports");
    let start = PAK.start + port * PAK.len();
    start..start + PAK.len()
}

fn reverse_words(bytes: &mut [u8]) {
    for word in bytes.as_chunks_mut::<4>().0 {
        word.reverse();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pinch64_core::{CartridgeImage, VirtualAddress};

    /// Cartridge ROM, past the header and IPL3, uncached.
    const ENTRY: VirtualAddress = VirtualAddress(0xffff_ffff_b000_1000);

    /// A header with the standard first word, then an idle loop at `ENTRY`.
    fn image() -> CartridgeImage {
        let mut bytes = vec![0; 0x1008];
        bytes[..4].copy_from_slice(&[0x80, 0x37, 0x12, 0x40]);
        bytes[0x1000..0x1004].copy_from_slice(&0x1000_ffff_u32.to_be_bytes());
        CartridgeImage::from_bytes(bytes).unwrap()
    }

    /// Publish the machine's board and return all of save memory.
    fn published(machine: &Machine) -> Vec<u8> {
        let layout = Layout::of(machine);
        let mut memory = SaveMemory::new(layout);
        let board = machine
            .cartridge_eeprom_bytes()
            .or_else(|| machine.cartridge_sram_bytes())
            .or_else(|| machine.cartridge_flashram().map(|flash| flash.as_slice()))
            .unwrap();
        memory.publish(board);
        assert_eq!(memory.board().unwrap(), board);
        // SAFETY: reads within the memory's length; nothing else uses it.
        unsafe { core::slice::from_raw_parts(memory.as_ptr(), memory.len()) }.to_vec()
    }

    /// Each board lands where Mupen64Plus-Next keeps it, in its byte order:
    /// EEPROM at 0 bytewise, SRAM at 0x20800 and FlashRAM at 0x28800 as
    /// little-endian words. Everything else stays erased.
    #[test]
    fn boards_land_where_mupen64plus_next_keeps_them() {
        let record = [0x10, 0x23, 0x45, 0x67, 0x89, 0xab, 0xcd, 0xef];
        let reversed = [0x67, 0x45, 0x23, 0x10, 0xef, 0xcd, 0xab, 0x89];
        let mut eeprom = [0xff; 512];
        eeprom[..8].copy_from_slice(&record);
        let mut eeprom_16k = [0xff; 2048];
        eeprom_16k[2040..].copy_from_slice(&record);
        let mut sram = Box::new([0xff; 0x8000]);
        sram[..8].copy_from_slice(&record);
        let mut flash = Box::new([0xff; 0x2_0000]);
        flash[0x1_fff8..].copy_from_slice(&record);
        let cases = [
            (
                Machine::load_cartridge_test_program_with_eeprom(image(), ENTRY, eeprom),
                0x0_0000,
                record,
            ),
            (
                Machine::load_cartridge_test_program_with_eeprom_16k(image(), ENTRY, eeprom_16k),
                0x0_07f8,
                record,
            ),
            (
                Machine::load_cartridge_test_program_with_sram(image(), ENTRY, sram),
                0x2_0800,
                reversed,
            ),
            (
                Machine::load_cartridge_test_program_with_flashram(image(), ENTRY, flash),
                0x2_8800 + 0x1_fff8,
                reversed,
            ),
        ];
        for (machine, at, expected) in cases {
            let all = published(&machine.unwrap());
            assert_eq!(all.len(), 0x4_8800);
            assert_eq!(all[at..at + 8], expected, "at {at:#x}");
            let others = all[..at].iter().chain(&all[at + 8..]);
            assert!(others.into_iter().all(|&byte| byte == 0xff), "at {at:#x}");
        }
    }

    /// The layout's sizes, from the Mupen64Plus-Next header's constants
    /// (EEPROM_MAX_SIZE 0x800, MEMPAK_SIZE 0x8000, SRAM_SIZE 0x8000,
    /// FLASHRAM_SIZE 0x20000).
    #[test]
    fn regions_follow_the_combined_struct() {
        assert_eq!(EEPROM.len(), 0x800);
        assert_eq!(SRAM.start, 0x800 + 4 * 0x8000);
        assert_eq!(pak_region(0), 0x800..0x8800);
        assert_eq!(pak_region(3), 0x1_8800..0x2_0800);
        assert_eq!(pak_region(3).end, SRAM.start);
        assert_eq!(SRAM.len(), 0x8000);
        assert_eq!(FLASHRAM.start, SRAM.end);
        assert_eq!(FLASHRAM.len(), 0x2_0000);
        assert_eq!(COMBINED_BYTES, FLASHRAM.end);
    }

    #[test]
    fn swapped_regions_store_each_word_reversed_and_keep_the_rest() {
        let layout = Layout::Combined {
            offset: SRAM.start,
            len: SRAM.len(),
            swapped: true,
        };
        let mut memory = SaveMemory::new(layout);
        let mut board = vec![0; SRAM.len()];
        board[..8].copy_from_slice(&[0x10, 0x23, 0x45, 0x67, 0x89, 0xab, 0xcd, 0xef]);
        memory.publish(&board);
        // SAFETY: the test reads within the memory's length.
        let all = unsafe { core::slice::from_raw_parts(memory.as_ptr(), memory.len()) };
        assert_eq!(
            all[SRAM.start..][..8],
            [0x67, 0x45, 0x23, 0x10, 0xef, 0xcd, 0xab, 0x89]
        );
        assert!(all[..SRAM.start].iter().all(|&byte| byte == 0xff));
        assert!(all[SRAM.end..].iter().all(|&byte| byte == 0xff));
        assert_eq!(memory.board().unwrap(), board);
    }
}
