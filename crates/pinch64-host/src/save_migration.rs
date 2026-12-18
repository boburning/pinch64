// SPDX-License-Identifier: GPL-3.0-or-later

//! Ordinary progress from other N64 emulators ([M6-18]): identify a save
//! file's source profile, preview it, convert its cartridge save to
//! Pinch64's cartridge byte order for a selected image's board, list its
//! Controller Paks, and write progress back into a copy of the source file.
//!
//! Supported profiles, read from their sources rather than inferred:
//!
//! | Profile | File | Bytes | Contents |
//! | --- | --- | --- | --- |
//! | Mupen64Plus core | `.eep` | `0x200` or `0x800` | EEPROM, cartridge byte order |
//! | | `.sra` | `0x8000` | 32 KiB SRAM, each 32-bit word byte-reversed |
//! | | `.fla` | `0x20000` | FlashRAM, each 32-bit word byte-reversed |
//! | | `.mpk` | `4 × 0x8000` | Controller Paks for controllers 1–4 |
//! | Project64 | `.eep` | up to `0x800` | EEPROM, cartridge byte order |
//! | | `.sra` | up to `0x2_0000` | SRAM banks, each 32-bit word byte-reversed |
//! | | `.fla` | up to `0x2_0000` | FlashRAM, each 32-bit word byte-reversed |
//! | | `.mpk` | `0x8000` | One Controller Pak |
//! | Combined | `.srm` | `0x48800` or more | See [`combined`] |
//!
//! The Mupen64Plus files are those of `mupen64plus-core`
//! `src/main/main.c` at `eb403312` (`open_eep_file` and its siblings).
//! It reads and writes `.eep` and `.mpk` bytewise, and SRAM and FlashRAM as
//! host-order words (`^S8`, `osal/preproc.h`), so a file written on a
//! little-endian host holds each word's bytes reversed. A 4 Kbit game's
//! `.eep` is `0x200` bytes when that core created it and `0x800` otherwise.
//! Frontends built on the core, such as RMG, write the same files.
//!
//! The Project64 files are those of `Project64-core` at `0cb25d11`
//! (`SaveType/Eeprom.cpp`, `Sram.cpp`, `FlashRam.cpp` and
//! `Mips/Mempak.cpp`). SRAM and FlashRAM use the same word order as
//! Mupen64Plus, and a banked SRAM board's banks follow each other. Project64
//! creates an empty file and writes only what the game writes, so its files
//! can end early. Its EEPROM and FlashRAM read missing bytes as erased, and
//! the conversion pads every short file with erased bytes. Each controller
//! has its own one-card `.mpk`, named `<game>_Cont_<N>.mpk` (older releases
//! drop the suffix), stored bytewise.
//!
//! Nothing here guesses a profile from a length alone. Other emulators use
//! the same extensions with other byte orders, so the caller names the
//! profile and the extension must agree with it. A source never changes.
//!
//! [M6-18]: https://github.com/boburning/pinch64/issues/418

use std::borrow::Cow;
use std::fmt;
use std::ops::Range;

use pinch64_core::{CONTROLLER_PAK_BYTES, SaveBoard, SaveDevice};

use crate::pak_space::{PakSpace, pak_directory};

pub mod combined;

/// Controller Paks a source can hold, one per controller port.
pub const PAKS: usize = 4;

/// The largest source: the combined layout with a 128 KiB SRAM board.
pub const MAX_SOURCE_BYTES: usize = combined::BYTES + 0x2_0000;

const EEPROM_4K: usize = 0x200;
const EEPROM_16K: usize = 0x800;
const SRAM_32K: usize = 0x8000;
const FLASHRAM: usize = 0x2_0000;
/// Erased EEPROM, SRAM and FlashRAM as these sources create them.
const ERASED: u8 = 0xff;

/// The emulator family whose files the player selected.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Profile {
    /// One file per medium from `mupen64plus-core` and its frontends.
    Mupen64Plus,
    /// One file per medium, and one per Controller Pak, from Project64.
    Project64,
    /// The libretro combined save of Mupen64Plus-Next, ParaLLEl-N64 and
    /// Pinch64.
    Combined,
}

impl Profile {
    pub fn name(self) -> &'static str {
        match self {
            Self::Mupen64Plus => "mupen64plus",
            Self::Project64 => "project64",
            Self::Combined => "combined",
        }
    }
}

/// What one source file holds.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SourceFile {
    /// `.eep`
    Eeprom,
    /// `.sra`
    Sram,
    /// `.fla`
    FlashRam,
    /// `.mpk`: four Controller Paks.
    Paks,
    /// A Project64 `.eep`, `.sra` or `.fla`, which may end early.
    Project64(Medium),
    /// A Project64 `.mpk`: one Controller Pak.
    Project64Pak,
    /// `.srm`, with `appended` bytes after the combined layout.
    Combined { appended: usize },
}

impl SourceFile {
    pub fn profile(self) -> Profile {
        match self {
            Self::Combined { .. } => Profile::Combined,
            Self::Project64(_) | Self::Project64Pak => Profile::Project64,
            Self::Eeprom | Self::Sram | Self::FlashRam | Self::Paks => Profile::Mupen64Plus,
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            Self::Eeprom | Self::Project64(Medium::Eeprom) => "eep",
            Self::Sram | Self::Project64(Medium::Sram) => "sra",
            Self::FlashRam | Self::Project64(Medium::FlashRam) => "fla",
            Self::Paks | Self::Project64Pak => "mpk",
            Self::Combined { .. } => "srm",
        }
    }

    /// Where the source's Controller Paks start, and how many it holds.
    fn paks(self) -> Option<(usize, usize)> {
        match self {
            Self::Paks => Some((0, PAKS)),
            Self::Project64Pak => Some((0, 1)),
            Self::Combined { .. } => Some((combined::PAKS.start, PAKS)),
            _ => None,
        }
    }

    /// Whether the source may end before the board does, the rest erased.
    fn may_end_early(self) -> bool {
        matches!(self, Self::Project64(_))
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum IdentifyError {
    /// The extension is not one this profile writes.
    Extension { profile: Profile, extension: String },
    /// The length is not one the profile writes for that extension.
    Length { file: SourceFile, len: usize },
}

impl fmt::Display for IdentifyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Extension { profile, extension } => write!(
                f,
                "a {} save is not named .{extension}; expected {}",
                profile.name(),
                match profile {
                    Profile::Mupen64Plus | Profile::Project64 => ".eep, .sra, .fla or .mpk",
                    Profile::Combined => ".srm",
                }
            ),
            Self::Length { file, len } => write!(
                f,
                "a {} .{} file is never {len} bytes long",
                file.profile().name(),
                file.extension()
            ),
        }
    }
}

/// Identify a file from the profile the player named, its extension and
/// its length. Extensions compare without case.
pub fn identify(
    profile: Profile,
    extension: &str,
    len: usize,
) -> Result<SourceFile, IdentifyError> {
    let lower = extension.to_ascii_lowercase();
    let file = match (profile, lower.as_str()) {
        (Profile::Mupen64Plus, "eep") => SourceFile::Eeprom,
        (Profile::Mupen64Plus, "sra") => SourceFile::Sram,
        (Profile::Mupen64Plus, "fla") => SourceFile::FlashRam,
        (Profile::Mupen64Plus, "mpk") => SourceFile::Paks,
        (Profile::Project64, "eep") => SourceFile::Project64(Medium::Eeprom),
        (Profile::Project64, "sra") => SourceFile::Project64(Medium::Sram),
        (Profile::Project64, "fla") => SourceFile::Project64(Medium::FlashRam),
        (Profile::Project64, "mpk") => SourceFile::Project64Pak,
        (Profile::Combined, "srm") => SourceFile::Combined {
            appended: len.saturating_sub(combined::BYTES),
        },
        _ => {
            return Err(IdentifyError::Extension {
                profile,
                extension: extension.to_owned(),
            });
        }
    };
    let valid = match file {
        SourceFile::Eeprom => len == EEPROM_4K || len == EEPROM_16K,
        SourceFile::Sram => len == SRAM_32K,
        SourceFile::FlashRam => len == FLASHRAM,
        SourceFile::Paks => len == PAKS * CONTROLLER_PAK_BYTES,
        // An empty file is one Project64 created before the game saved.
        SourceFile::Project64(medium) => len <= medium.project64_bytes(),
        SourceFile::Project64Pak => len == CONTROLLER_PAK_BYTES,
        // Only Pinch64 appends, and only a banked SRAM board.
        SourceFile::Combined { appended } => {
            len >= combined::BYTES && matches!(appended, 0 | 0x1_8000 | 0x2_0000)
        }
    };
    if valid {
        Ok(file)
    } else {
        Err(IdentifyError::Length { file, len })
    }
}

/// A cartridge medium a source can hold.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Medium {
    Eeprom,
    Sram,
    FlashRam,
}

impl Medium {
    pub fn name(self) -> &'static str {
        match self {
            Self::Eeprom => "EEPROM",
            Self::Sram => "SRAM",
            Self::FlashRam => "FlashRAM",
        }
    }

    /// The longest Project64 file of this medium: `m_EEPROM[0x800]`, four
    /// SRAM banks or one FlashRAM chip.
    pub fn project64_bytes(self) -> usize {
        match self {
            Self::Eeprom => EEPROM_16K,
            Self::Sram => 4 * SRAM_32K,
            Self::FlashRam => FLASHRAM,
        }
    }

    pub fn of(device: SaveDevice) -> Self {
        match device {
            SaveDevice::Eeprom => Self::Eeprom,
            SaveDevice::Sram => Self::Sram,
            SaveDevice::FlashRam(_) => Self::FlashRam,
        }
    }
}

/// What a region of the source holds, without judging its meaning.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Content {
    /// Every byte is `0xFF`, as these sources create unused media.
    Erased,
    /// Every byte is zero.
    Zero,
    Data,
}

impl Content {
    fn of(bytes: &[u8]) -> Self {
        if bytes.iter().all(|&b| b == ERASED) {
            Self::Erased
        } else if bytes.iter().all(|&b| b == 0) {
            Self::Zero
        } else {
            Self::Data
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Erased => "erased",
            Self::Zero => "zero",
            Self::Data => "data",
        }
    }
}

/// One cartridge medium in a source.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CartridgeRegion {
    pub medium: Medium,
    /// Bytes in the source, which may exceed the board that uses them.
    pub len: usize,
    /// Whether the source stores each 32-bit word byte-reversed.
    pub words_reversed: bool,
    pub content: Content,
}

/// One Controller Pak in a source.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PakRegion {
    /// Zero-based controller port.
    pub port: usize,
    pub space: PakSpace,
    /// Directory entries in use, when the directory is valid.
    pub notes: usize,
}

/// Facts a player should see before importing, independent of any game.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Preview {
    pub file: SourceFile,
    pub cartridge: Vec<CartridgeRegion>,
    pub paks: Vec<PakRegion>,
}

/// Describe a source identified by [`identify`].
pub fn preview(file: SourceFile, bytes: &[u8]) -> Preview {
    let region = |medium, range: Range<usize>, words_reversed| CartridgeRegion {
        medium,
        len: range.len(),
        words_reversed,
        content: Content::of(&bytes[range]),
    };
    let (cartridge, paks) = match file {
        SourceFile::Eeprom => (vec![region(Medium::Eeprom, 0..bytes.len(), false)], None),
        SourceFile::Sram => (vec![region(Medium::Sram, 0..bytes.len(), true)], None),
        SourceFile::FlashRam => (vec![region(Medium::FlashRam, 0..bytes.len(), true)], None),
        SourceFile::Project64(medium) => (
            vec![region(medium, 0..bytes.len(), medium != Medium::Eeprom)],
            None,
        ),
        SourceFile::Paks | SourceFile::Project64Pak => (Vec::new(), Some(0)),
        SourceFile::Combined { appended } => {
            let mut media = vec![
                region(Medium::Eeprom, combined::EEPROM, false),
                region(Medium::Sram, combined::SRAM, true),
                region(Medium::FlashRam, combined::FLASHRAM, true),
            ];
            if appended != 0 {
                media.push(region(Medium::Sram, combined::BYTES..bytes.len(), false));
            }
            (media, Some(combined::PAKS.start))
        }
    };
    let cards = file.paks().map_or(0, |(_, cards)| cards);
    let paks = paks.map_or_else(Vec::new, |start| {
        (0..cards)
            .map(|port| {
                let card = pak(bytes, start, port);
                let (space, notes) = pak_directory(card);
                PakRegion {
                    port,
                    space,
                    notes: notes.iter().filter(|note| note.blocks != 0).count(),
                }
            })
            .collect()
    });
    Preview {
        file,
        cartridge,
        paks,
    }
}

fn pak(bytes: &[u8], start: usize, port: usize) -> &[u8; CONTROLLER_PAK_BYTES] {
    let offset = start + port * CONTROLLER_PAK_BYTES;
    bytes[offset..offset + CONTROLLER_PAK_BYTES]
        .try_into()
        .expect("a Pak region holds one Pak")
}

/// The Controller Paks of a source in port order, or none. A Project64
/// `.mpk` holds one card, whatever controller its name gives.
pub fn controller_paks(file: SourceFile, bytes: &[u8]) -> Vec<&[u8; CONTROLLER_PAK_BYTES]> {
    let Some((start, cards)) = file.paks() else {
        return Vec::new();
    };
    (0..cards).map(|port| pak(bytes, start, port)).collect()
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Mismatch {
    /// The image has no recognized save board.
    NoBoard,
    /// The source holds Controller Paks only.
    NoCartridgeSave,
    /// The source holds no Controller Pak for the port.
    NoPaks,
    /// The source holds another medium than the board uses.
    Medium { source: Medium, board: Medium },
    /// The source's region is smaller than the board, or a 16 Kbit
    /// region holds data past a 4 Kbit board's end.
    Size { source: usize, board: usize },
    /// The combined layout has no place for a banked SRAM board and the
    /// file carries no appended board.
    NoRegion { board: usize },
}

impl fmt::Display for Mismatch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoBoard => f.write_str("the image has no recognized save board"),
            Self::NoCartridgeSave => f.write_str("the file holds Controller Paks only"),
            Self::NoPaks => f.write_str("the file holds no Controller Pak for that port"),
            Self::Medium { source, board } => write!(
                f,
                "the file holds {} but the game saves to {}",
                source.name(),
                board.name()
            ),
            Self::Size { source, board } => write!(
                f,
                "the file's {source}-byte save does not fit the game's {board}-byte board"
            ),
            Self::NoRegion { board } => write!(
                f,
                "the combined layout has no place for a {board}-byte SRAM board, and the file carries none after it"
            ),
        }
    }
}

/// Convert a source's cartridge save for `board`, in cartridge byte order.
/// A combined file names every medium, so the board selects one.
pub fn cartridge_save(
    file: SourceFile,
    bytes: &[u8],
    board: Option<&SaveBoard>,
) -> Result<Vec<u8>, Mismatch> {
    let board = board.ok_or(Mismatch::NoBoard)?;
    let bytes = filled(file, bytes, board);
    let (range, reversed) = board_region(file, bytes.len(), board)?;
    // A 4 Kbit game's `.eep` can be 16 Kbit long, and a Project64 file can
    // be longer than a smaller board. Drop only an erased rest.
    if matches!(file, SourceFile::Eeprom | SourceFile::Project64(_))
        && Content::of(&bytes[range.end..]) != Content::Erased
    {
        return Err(Mismatch::Size {
            source: bytes.len(),
            board: board.bytes,
        });
    }
    let mut save = bytes[range].to_vec();
    if reversed {
        combined::reverse_words(&mut save);
    }
    Ok(save)
}

/// A source that may end early, completed with erased bytes to `board`.
fn filled<'a>(file: SourceFile, bytes: &'a [u8], board: &SaveBoard) -> Cow<'a, [u8]> {
    if file.may_end_early() && bytes.len() < board.bytes {
        let mut full = bytes.to_vec();
        full.resize(board.bytes, ERASED);
        Cow::Owned(full)
    } else {
        Cow::Borrowed(bytes)
    }
}

/// Where `board`'s bytes are in a source of `len` bytes, and whether its
/// words are reversed there. A 4 Kbit board in a 16 Kbit `.eep` uses its
/// first `0x200` bytes when the rest is erased.
fn board_region(
    file: SourceFile,
    len: usize,
    board: &SaveBoard,
) -> Result<(Range<usize>, bool), Mismatch> {
    let wanted = Medium::of(board.device);
    let (medium, range, reversed) = match file {
        SourceFile::Paks | SourceFile::Project64Pak => return Err(Mismatch::NoCartridgeSave),
        SourceFile::Project64(medium) => (medium, 0..len, medium != Medium::Eeprom),
        SourceFile::Eeprom => (Medium::Eeprom, 0..len, false),
        SourceFile::Sram => (Medium::Sram, 0..len, true),
        SourceFile::FlashRam => (Medium::FlashRam, 0..len, true),
        SourceFile::Combined { appended } => {
            let layout = combined::Layout::for_board(Some(board));
            match layout.region() {
                Some((range, reversed)) if range.end <= len => (wanted, range, reversed),
                _ => {
                    debug_assert_eq!(appended, len - combined::BYTES);
                    return Err(Mismatch::NoRegion { board: board.bytes });
                }
            }
        }
    };
    if medium != wanted {
        return Err(Mismatch::Medium {
            source: medium,
            board: wanted,
        });
    }
    if range.len() < board.bytes {
        return Err(Mismatch::Size {
            source: range.len(),
            board: board.bytes,
        });
    }
    Ok((range.start..range.start + board.bytes, reversed))
}

/// Write `save` (cartridge byte order) and any `paks` into a copy of the
/// source `bytes`, leaving every other byte as it was. With the bytes
/// [`cartridge_save`] and [`controller_paks`] returned, the copy equals
/// the source, except that a source which ended early now fills the board.
pub fn write_back(
    file: SourceFile,
    bytes: &[u8],
    board: Option<&SaveBoard>,
    save: Option<&[u8]>,
    paks: &[Option<&[u8; CONTROLLER_PAK_BYTES]>; PAKS],
) -> Result<Vec<u8>, Mismatch> {
    let mut copy = bytes.to_vec();
    if let Some(save) = save {
        let board = board.ok_or(Mismatch::NoBoard)?;
        assert_eq!(save.len(), board.bytes, "a save fills its board");
        copy = filled(file, bytes, board).into_owned();
        let (range, reversed) = board_region(file, copy.len(), board)?;
        let mut stored = save.to_vec();
        if reversed {
            combined::reverse_words(&mut stored);
        }
        copy[range].copy_from_slice(&stored);
    }
    for (port, card) in paks.iter().enumerate() {
        if let Some(card) = card {
            let start = match file.paks() {
                Some((start, cards)) if port < cards => start,
                _ => return Err(Mismatch::NoPaks),
            };
            let offset = start + port * CONTROLLER_PAK_BYTES;
            copy[offset..offset + CONTROLLER_PAK_BYTES].copy_from_slice(*card);
        }
    }
    Ok(copy)
}

/// New files that `profile` reads, holding `save` (cartridge byte order,
/// for `board`) and the `paks` by controller port. Media without progress
/// are erased; a missing Pak is blank, as a new, unformatted card.
///
/// | Profile | Files |
/// | --- | --- |
/// | Mupen64Plus | the board's `.eep`, `.sra` or `.fla`, and a four-card `.mpk` |
/// | Project64 | the board's `.eep`, `.sra` or `.fla`, and one `.mpk` per Pak |
/// | Combined | one `.srm` |
///
/// Each file comes with the controller port it belongs to, for Project64
/// card names. Mupen64Plus has no place for a banked SRAM board.
pub fn export(
    profile: Profile,
    board: Option<&SaveBoard>,
    save: Option<&[u8]>,
    paks: &[Option<&[u8; CONTROLLER_PAK_BYTES]>; PAKS],
) -> Result<Vec<Export>, Mismatch> {
    let save = save.map(|save| board.ok_or(Mismatch::NoBoard).map(|board| (board, save)));
    let save = save.transpose()?;
    let mut files = Vec::new();
    let mut add = |file, len, port, save: Option<(&SaveBoard, &[u8])>, paks: &[_; PAKS]| {
        let template = vec![
            if matches!(file, SourceFile::Paks | SourceFile::Project64Pak) {
                0
            } else {
                ERASED
            };
            len
        ];
        let (board, save) = save.unzip();
        let bytes = write_back(file, &template, board, save, paks)?;
        files.push(Export { file, port, bytes });
        Ok::<_, Mismatch>(())
    };
    let none = [None; PAKS];
    match profile {
        Profile::Combined => {
            let appended = match combined::Layout::for_board(save.map(|(board, _)| board)) {
                combined::Layout::Appended { len } => len,
                _ => 0,
            };
            let file = SourceFile::Combined { appended };
            let mut template = vec![ERASED; combined::BYTES + appended];
            template[combined::PAKS].fill(0);
            let (board, save) = save.unzip();
            let bytes = write_back(file, &template, board, save, paks)?;
            files.push(Export {
                file,
                port: None,
                bytes,
            });
        }
        Profile::Mupen64Plus | Profile::Project64 => {
            if let Some((board, bytes)) = save {
                let medium = Medium::of(board.device);
                let file = match (profile, medium) {
                    (Profile::Project64, medium) => SourceFile::Project64(medium),
                    (_, Medium::Eeprom) => SourceFile::Eeprom,
                    (_, Medium::Sram) if board.bytes == SRAM_32K => SourceFile::Sram,
                    (_, Medium::Sram) => {
                        return Err(Mismatch::Size {
                            source: SRAM_32K,
                            board: board.bytes,
                        });
                    }
                    (_, Medium::FlashRam) => SourceFile::FlashRam,
                };
                add(file, board.bytes, None, Some((board, bytes)), &none)?;
            }
            if profile == Profile::Mupen64Plus {
                if paks.iter().any(Option::is_some) {
                    add(
                        SourceFile::Paks,
                        PAKS * CONTROLLER_PAK_BYTES,
                        None,
                        None,
                        paks,
                    )?;
                }
            } else {
                for (port, card) in paks.iter().enumerate() {
                    if let Some(card) = card {
                        let mut one = [None; PAKS];
                        one[0] = Some(*card);
                        add(
                            SourceFile::Project64Pak,
                            CONTROLLER_PAK_BYTES,
                            Some(port),
                            None,
                            &one,
                        )?;
                    }
                }
            }
        }
    }
    Ok(files)
}

/// One file from [`export`].
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Export {
    pub file: SourceFile,
    /// The controller port of a Project64 card.
    pub port: Option<usize>,
    pub bytes: Vec<u8>,
}

#[cfg(test)]
mod tests;
