// SPDX-License-Identifier: GPL-3.0-or-later

//! Normal cartridge boot through the shared machine.
//!
//! The core authenticates the image, selects its destination and save board,
//! and runs the guest's own IPL3. This session asks it for one VI field at a
//! time, delivers controller input, drains guest PCM and exposes the committed
//! save bytes, and those of each port's Controller Pak, for the adapter to
//! persist. With the `rdp` feature a [`Renderer`] renders guest RDP submissions
//! and scans out each field; without one, a guest that draws through the RDP
//! stops with the core's explicit unsupported exit.

use std::sync::Arc;

use sha2::{Digest, Sha256};

use crate::cheats::Cheats;

use pinch64_core::{
    AudioBatch, BootTelevision, CONTROLLER_PAK_BYTES, CartridgeClock, CartridgeImage,
    CartridgeImageError, ConsoleChoices, ControllerState, DiskDriveIpl, DiskImage, EepromMode,
    ExceptionRegisters, ExecutionExit, ExpansionPakError, FlashModel, GameBoyCartridge,
    Ipl3BootError, IsViewerAttachError, IsViewerOutput, Machine, SaveBoard, SaveChip, SaveDevice,
    SaveSource, Sc64AttachError, SdCardImage, Snapshot, SnapshotBuild, SnapshotError, TvChoice,
};

/// The memory of one Controller Pak.
pub type ControllerPak = Box<[u8; CONTROLLER_PAK_BYTES]>;

/// An accessory in the Pak slot of a controller.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Accessory {
    /// A Controller Pak with these committed contents.
    ControllerPak(ControllerPak),
    /// A Rumble Pak, its motor stopped at power-on.
    RumblePak,
    /// A Transfer Pak, unpowered, with this Game Boy cartridge or none. The
    /// cartridge keeps its battery-backed RAM; its mapper starts at power-on
    /// and an MBC3 clock counts on from the insertion. A cartridge copied
    /// out of a session needs `GameBoyCartridge::settle_clock` at that
    /// session's time first, or its clock loses the time since its last
    /// update; resets do this themselves.
    TransferPak(Option<GameBoyCartridge>),
    /// A Bio Sensor beating this many times a minute of guest time from its
    /// insertion; zero never beats.
    BioSensor { beats_per_minute: u16 },
    /// A Pokémon Snap Station's console link at this print step with this
    /// many photos shown; a new one is at step 0 with none. Resets keep its
    /// step, as the kiosk keeps its own state when it resets the console.
    SnapStation { step: u8, photos_shown: u32 },
}

impl From<Accessory> for pinch64_core::Accessory {
    fn from(accessory: Accessory) -> Self {
        match accessory {
            Accessory::ControllerPak(pak) => Self::ControllerPak(pak),
            Accessory::RumblePak => Self::RumblePak,
            Accessory::TransferPak(game_boy) => Self::TransferPak(game_boy),
            Accessory::BioSensor { beats_per_minute } => Self::BioSensor { beats_per_minute },
            Accessory::SnapStation { step, photos_shown } => {
                Self::SnapStation { step, photos_shown }
            }
        }
    }
}

#[cfg(feature = "rdp")]
use crate::render::{RenderError, Renderer};
#[cfg(feature = "rdp")]
use pinch64_core::RdpStateRecord;
#[cfg(feature = "rdp")]
use pinch64_rdp::{Continuation, PendingScanout, RdpDevice, Scanout, ScanoutImage};

#[cfg(all(test, feature = "rdp"))]
mod frontend_tests;
#[cfg(all(test, feature = "rdp"))]
mod restore_tests;

/// Nominal guest ticks per second: one tick per cycle of the nominal
/// 93.75 MHz CPU clock. A retirement takes one tick and a CPU stall adds
/// more. Adapters pace host output by it.
pub const GUEST_TICKS_PER_SECOND: u64 = pinch64_core::GUEST_TICKS_PER_SECOND;

/// Retirement limit for one field request. It exceeds the longest standard
/// field (PAL, about 1.89 million nominal ticks), and a field never holds
/// more retirements than ticks, so an active VI always reaches its next field
/// first. A blank VI ends the request here instead.
pub const CARTRIDGE_FIELD_BUDGET: u64 = 2_000_000;

/// Why a cartridge did not start.
#[derive(Debug)]
pub enum CartridgeLoadError {
    Image(CartridgeImageError),
    Boot(Ipl3BootError),
    ExpansionPak(ExpansionPakError),
    IsViewer(IsViewerAttachError),
}

impl std::fmt::Display for CartridgeLoadError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Image(error) => write!(formatter, "cartridge image: {error}"),
            Self::Boot(error) => write!(formatter, "cartridge boot: {error}"),
            Self::ExpansionPak(error) => write!(formatter, "Expansion Pak: {error}"),
            Self::IsViewer(error) => write!(formatter, "IS-Viewer: {error}"),
        }
    }
}

/// Console hardware chosen at launch, beyond what the cartridge declares.
/// A reset keeps the same choices.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct LaunchHardware {
    pub console: ConsoleChoices,
    /// Four 2 MiB RDRAM devices (8 MiB) instead of two.
    pub expansion_pak: bool,
    /// An IS-Viewer 64 development board whose text the host drains.
    pub is_viewer: bool,
    /// Programming behavior for a declared cartridge EEPROM.
    pub eeprom_mode: EepromMode,
}

impl LaunchHardware {
    /// Resolve player preferences before opening writable media. The
    /// homebrew setting applies only to an explicitly declared EEPROM.
    /// The plan describes normal boot even if authentication later fails.
    pub fn for_play(
        image: &CartridgeImage,
        expansion_pak: Option<bool>,
        buffer_homebrew_eeprom: bool,
    ) -> LaunchPlan {
        let usage = ExpansionPakUse::for_image(image);
        let hardware = Self {
            console: image.console(),
            expansion_pak: usage.resolve(expansion_pak),
            eeprom_mode: if buffer_homebrew_eeprom && image.supports_buffered_eeprom() {
                EepromMode::Buffered
            } else {
                EepromMode::Timed
            },
            ..Self::default()
        };
        LaunchPlan {
            hardware,
            requested_expansion: expansion_pak,
            expansion_use: usage,
            television: image.boot_television(),
            save_board: image.save_board(),
            joybus_clock: image.has_joybus_clock(),
        }
    }
}

/// Player choices and their evidence, before opening progress. Pass only
/// `hardware` to the session with the same image. The core applies the
/// image-derived settings itself. No field here grants save ownership.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LaunchPlan {
    pub hardware: LaunchHardware,
    /// None means Auto. Keep an override separate from the image's needs.
    pub requested_expansion: Option<bool>,
    pub expansion_use: ExpansionPakUse,
    pub television: BootTelevision,
    pub save_board: Option<SaveBoard>,
    pub joybus_clock: bool,
}

impl LaunchPlan {
    /// Keep the request, evidence and resulting RDRAM size visible together.
    pub fn memory_description(self) -> String {
        let selection = match self.requested_expansion {
            None => "auto",
            Some(true) => "explicitly enabled",
            Some(false) => "explicitly disabled",
        };
        let evidence = match self.expansion_use {
            ExpansionPakUse::Unspecified => "unspecified",
            ExpansionPakUse::Unused => "declared unused",
            ExpansionPakUse::Recommended => "declared recommended",
            ExpansionPakUse::Required => "declared required",
            ExpansionPakUse::VerifiedRequired => "required by exact revision",
        };
        let mib = if self.hardware.expansion_pak { 8 } else { 4 };
        format!("Expansion Pak {selection}, {evidence}, {mib} MiB RDRAM")
    }

    pub fn television_description(self) -> &'static str {
        match self.television {
            BootTelevision::Manual(tv) => tv.label(),
            BootTelevision::MpalDestination => "PAL-M (header destination)",
            BootTelevision::PalDestination => "PAL (header destination)",
            BootTelevision::NtscRegionFree => "NTSC (region-free ED declaration)",
            BootTelevision::NtscDefault => "NTSC (default)",
        }
    }

    pub fn save_board_description(self) -> String {
        let Some(board) = self.save_board else {
            return "unresolved".to_owned();
        };
        let source = match board.source {
            SaveSource::Manual => "manual selection",
            SaveSource::Homebrew => "homebrew declaration",
            SaveSource::HeaderHint => "header hint",
        };
        let (device, detail) = match board.device {
            SaveDevice::Eeprom => (
                "EEPROM",
                match self.hardware.eeprom_mode {
                    EepromMode::Timed => ", timed writes",
                    EepromMode::Buffered => ", buffered writes",
                },
            ),
            SaveDevice::Sram => ("SRAM", ""),
            SaveDevice::FlashRam(FlashModel::Matsushita) => ("FlashRAM", ", Matsushita fallback"),
            SaveDevice::FlashRam(FlashModel::Mx29l1100) => ("FlashRAM", ", MX29L1100"),
        };
        format!("{device}, {} bytes ({source}){detail}", board.bytes)
    }
}

// VoidStrider64 v0.6a.
const VOIDSTRIDER64_V06A: [u8; 32] = [
    0x1b, 0xe3, 0x5d, 0xc8, 0xd2, 0x7e, 0xbd, 0x80, 0x3c, 0xfe, 0xcb, 0x78, 0xe0, 0x5f, 0x17, 0xc4,
    0xd8, 0xec, 0xb2, 0x75, 0x42, 0x93, 0x10, 0x70, 0xac, 0xb6, 0x91, 0x7f, 0x03, 0x5e, 0xad, 0x9b,
];

// Offline memory requirements v1. Each key is the full normalized
// SHA-256 of one revision. No aliases or other hardware facts implied.
// Provenance, rights and reproducer: HARDWARE_RESEARCH.md, "Expansion Pak requirements".
const REQUIRED_MEMORY_V1: &[[u8; 32]] = &[
    VOIDSTRIDER64_V06A,
    // Legend of Blob 64 v0.0.1a, normal boot.
    [
        0xe5, 0xb7, 0x5e, 0xae, 0xfa, 0xe0, 0x5c, 0x4f, 0x9c, 0x9e, 0x51, 0x59, 0x61, 0x5c, 0xc5,
        0x90, 0x91, 0x6a, 0x46, 0x26, 0x53, 0x58, 0xca, 0xf4, 0x02, 0x09, 0xe1, 0x31, 0x57, 0x0e,
        0x45, 0x00,
    ],
    // Majora's Mask, US retail (NZSE revision 0), normal boot.
    [
        0xef, 0xb1, 0x36, 0x5b, 0x3a, 0xe3, 0x62, 0x60, 0x45, 0x14, 0xc0, 0xf9, 0xa1, 0xa2, 0xd1,
        0x1f, 0x5d, 0xc8, 0x68, 0x8b, 0xa5, 0xbe, 0x66, 0x0a, 0x37, 0xde, 0xbf, 0x5e, 0x3b, 0xe4,
        0x3f, 0x2b,
    ],
];

/// Expansion Pak evidence for this normalized image. Retail revision
/// bits have no meaning here.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ExpansionPakUse {
    Unspecified,
    Unused,
    Recommended,
    Required,
    VerifiedRequired,
}

impl ExpansionPakUse {
    pub fn for_image(image: &CartridgeImage) -> Self {
        Self::lookup(image, REQUIRED_MEMORY_V1)
    }

    fn lookup(image: &CartridgeImage, required: &[[u8; 32]]) -> Self {
        let declared = Self::declared_by(image);
        if declared == Self::Unspecified && required.contains(&image.sha256()) {
            Self::VerifiedRequired
        } else {
            declared
        }
    }

    pub fn required(self) -> bool {
        matches!(self, Self::Required | Self::VerifiedRequired)
    }

    /// N64brew ROM Header revision 5943, offset 0x3f bits 2–3.
    fn declared_by(image: &CartridgeImage) -> Self {
        let header = image.header();
        if header.game_code[1..3] != *b"ED" {
            return Self::Unspecified;
        }
        match (header.version >> 2) & 3 {
            1 => Self::Unused,
            2 => Self::Recommended,
            3 => Self::Required,
            _ => Self::Unspecified,
        }
    }

    /// Resolve a manual selection or Auto (None) before boot. Auto installs
    /// the backward-compatible Pak unless the software declares it unused,
    /// matching the ares and Mupen64Plus defaults. Many images, ROM hacks
    /// included, need 8 MiB without declaring it. Preserve an explicit base
    /// console even when the software declares a requirement.
    pub fn resolve(self, requested: Option<bool>) -> bool {
        requested.unwrap_or(self != Self::Unused)
    }
}

/// Header IDs (0x3b) of games that have a small cartridge save, yet say with
/// an empty slot or a Rumble Pak that they can't save a game. Observations:
/// HARDWARE_RESEARCH.md, "Games with a cartridge save".
const PROGRESS_ON_PAK: [[u8; 3]; 16] = [
    *b"NCG", *b"NCR", *b"NDQ", *b"NFG", *b"NFY", *b"NGC", *b"NGL", *b"NGT", *b"NKA", *b"NMG",
    *b"NMR", *b"NP2", *b"NP4", *b"NRA", *b"NS3", *b"NWQ",
];

/// Header IDs (0x3b) of games that keep their progress on the cartridge, can
/// use a Controller Pak as well (ares), and still offered the progress on
/// their cartridge with one in the slot. Observations:
/// HARDWARE_RESEARCH.md, "Games with a cartridge save".
const EXTRAS_ON_PAK: [[u8; 3]; 7] = [
    *b"NB6", *b"NBM", *b"NCU", *b"NDA", *b"NKT", *b"NSI", *b"NWR",
];

/// What Auto needs to know about a game to choose its Paks.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct AutoPakGame {
    pub sha256: [u8; 32],
    /// The game keeps its progress on the cartridge or a disk.
    pub has_save: bool,
    /// The game is known to use a Rumble Pak.
    pub uses_rumble: bool,
    /// The game is known to keep extras, such as ghosts, on a Controller Pak.
    pub pak_extras: bool,
}

impl From<&CartridgeImage> for AutoPakGame {
    fn from(image: &CartridgeImage) -> Self {
        Self::for_chip(image, image.console().save)
    }
}

impl AutoPakGame {
    /// Include the save chip planned for the next launch in Pak previews.
    pub fn for_chip(image: &CartridgeImage, chip: SaveChip) -> Self {
        let header = image.header();
        let region = header.game_code[3];
        let id = image.board_id();
        Self {
            sha256: image.sha256(),
            has_save: image.save_board_for(chip).is_some() && !PROGRESS_ON_PAK.contains(&id),
            uses_rumble: crate::rumble_games::uses_rumble(id, region, header.version),
            pak_extras: EXTRAS_ON_PAK.contains(&id),
        }
    }
}

/// Cartridge recommendation for an unassigned controller slot set to Auto.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AutoPak {
    /// Leave the slot empty.
    Empty,
    /// Saving progress needs a Controller Pak. Requires a safely bound card.
    ControllerSave,
    /// The game keeps no progress on the cartridge, so it uses a Controller
    /// Pak if it keeps any, or is known to keep extras on one. Nothing is
    /// known about this exact image.
    PossibleSave,
    /// The game can use a Rumble Pak in this slot as an optional feature.
    OptionalRumble,
}

/// Structural requirement for restoring a checkpoint under Auto.
/// The adapter still checks progress conflicts and note collisions.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PakStateCheck {
    Allow,
    /// An unfinished write is only safe to resume when the recording
    /// session itself checked the card at insertion.
    RequireCheckedMount,
    Refuse,
}

// Free64Doom v0.23, FREEDOOM.z64, single-player Save Game.
const FREE64DOOM_V023: [u8; 32] = [
    0x0c, 0x80, 0x36, 0xb2, 0x17, 0x62, 0x28, 0xe8, 0xa9, 0xfd, 0xfc, 0xed, 0x91, 0x87, 0x99, 0xb0,
    0x73, 0xc7, 0x55, 0xab, 0x5a, 0xa7, 0x6b, 0x93, 0xdd, 0x05, 0x62, 0x45, 0xc1, 0xc3, 0x6f, 0xbe,
];

// The WAD stem in the Controller Pak character set. Free64Doom matches
// just this prefix before deleting a note, but writes the full metadata.
const FREEDOOM: [u8; 8] = [0x1f, 0x2b, 0x1e, 0x1e, 0x1d, 0x28, 0x28, 0x26];

fn freedoom_note(entry: &[u8; 32]) -> bool {
    &entry[..6] == b"\0\0\0AE5"
        && entry[0x0c] == 0
        && entry[0x10..].starts_with(&FREEDOOM)
        && entry[0x10 + FREEDOOM.len()] == 0
}

// Doom 64, US revision 0 (NDME), single-player game note.
const DOOM_64_US_REV0: [u8; 32] = [
    0xd3, 0x40, 0x4a, 0x7e, 0x8c, 0xa9, 0xd2, 0x0b, 0xa0, 0x34, 0x65, 0x19, 0x32, 0xe6, 0x7a, 0xa9,
    0x0c, 0x6c, 0x47, 0x5c, 0x5f, 0x47, 0x38, 0xf2, 0x22, 0xcd, 0x1e, 0x30, 0x56, 0xdf, 0x93, 0x5f,
];

const PORT_ONE_SAVE: [AutoPak; 4] = [
    AutoPak::ControllerSave,
    AutoPak::Empty,
    AutoPak::Empty,
    AutoPak::Empty,
];

const PORT_ONE_RUMBLE: [AutoPak; 4] = [
    AutoPak::OptionalRumble,
    AutoPak::Empty,
    AutoPak::Empty,
    AutoPak::Empty,
];

// Offline controller accessory recommendations v1. Provenance, rights and
// reproduction: HARDWARE_RESEARCH.md, "Controller accessory recommendations".
const AUTO_PAKS_V1: &[([u8; 32], [AutoPak; 4])] = &[
    (FREE64DOOM_V023, PORT_ONE_SAVE),
    (VOIDSTRIDER64_V06A, PORT_ONE_RUMBLE),
    (
        // Star Fox 64, US revision 1, single-player Corneria.
        [
            0x38, 0x5b, 0xcf, 0x19, 0x01, 0xed, 0x12, 0xfb, 0x11, 0x52, 0xf3, 0xc2, 0x27, 0xd1,
            0x96, 0x8c, 0xc5, 0x4a, 0xe4, 0x1e, 0x85, 0x66, 0xda, 0x66, 0x69, 0x5d, 0xf7, 0x1a,
            0xf4, 0x0a, 0x57, 0x3f,
        ],
        PORT_ONE_RUMBLE,
    ),
    (
        // Driving Strikers 64 1.03 (release_103), Quick Match menus.
        [
            0xb1, 0xb8, 0x47, 0x5b, 0x0b, 0x3d, 0x7e, 0xe0, 0xf9, 0xf5, 0x54, 0xf1, 0x81, 0x83,
            0x05, 0xd3, 0x47, 0xeb, 0xb0, 0xe5, 0x45, 0x39, 0x18, 0xc0, 0x80, 0x1d, 0x77, 0x88,
            0xbf, 0x7b, 0x11, 0x85,
        ],
        [AutoPak::OptionalRumble; 4],
    ),
    (DOOM_64_US_REV0, PORT_ONE_SAVE),
    (
        // Super Mario 64, Japan revision 3 (Shindou Edition), title and
        // file select. The original Japan release has no rumble.
        [
            0xf8, 0x80, 0x7b, 0x5e, 0x28, 0xf1, 0xb1, 0xa3, 0x1c, 0x5d, 0x36, 0x75, 0xd2, 0x3e,
            0xce, 0x73, 0xf9, 0x49, 0xcc, 0xb5, 0x53, 0xdc, 0xbb, 0x07, 0x97, 0x26, 0x66, 0xa1,
            0xe7, 0x6a, 0xdf, 0xa2,
        ],
        PORT_ONE_RUMBLE,
    ),
];

impl AutoPak {
    /// Offline release label for an already verified dedicated card binding.
    /// A label never establishes ownership or selects an accessory.
    pub fn game_card_title(sha256: [u8; 32]) -> Option<&'static str> {
        match sha256 {
            FREE64DOOM_V023 => Some("Free64Doom v0.23"),
            DOOM_64_US_REV0 => Some("Doom 64 (US revision 0)"),
            _ => None,
        }
    }

    /// What Auto puts in guest ports 1–4 of present controllers: the listed
    /// recommendation, or else a Pak in port 1. A game with no save of its
    /// own gets a Controller Pak, and goes on without it if it can't use one.
    /// A game that has a save gets a Rumble Pak, or else a Controller Pak for
    /// extras, only if it is known to use one. Some others stop at a Pak
    /// they don't know, or no longer offer the save on the cartridge. If
    /// port 1 gets a Rumble Pak in a game known to use one, so do the others.
    pub fn at_launch(game: AutoPakGame) -> [Self; 4] {
        let listed = Self::for_cartridge(game.sha256);
        let first = match game {
            _ if listed != [Self::Empty; 4] => listed[0],
            AutoPakGame {
                has_save: false, ..
            } => Self::PossibleSave,
            AutoPakGame {
                uses_rumble: true, ..
            } => Self::OptionalRumble,
            AutoPakGame {
                pak_extras: true, ..
            } => Self::PossibleSave,
            _ => Self::Empty,
        };
        if game.uses_rumble && first == Self::OptionalRumble {
            return [Self::OptionalRumble; 4];
        }
        [first, listed[1], listed[2], listed[3]]
    }

    /// Look up the verified recommendation for guest ports 1–4 by whole
    /// normalized image SHA-256.
    pub fn for_cartridge(sha256: [u8; 32]) -> [Self; 4] {
        Self::lookup(sha256, AUTO_PAKS_V1)
    }

    /// Check the card structure for this game at boot or insertion. The adapter
    /// must also check ownership and shared-card note collisions.
    ///
    /// The listed games can lose saves on a card that is only partly valid.
    /// For any other game, an intact ID and one checksummed allocation table
    /// are enough, because a game can repair the other table from it. An
    /// interrupted write can leave less than that.
    pub fn can_mount_card(sha256: [u8; 32], card: &[u8; CONTROLLER_PAK_BYTES]) -> bool {
        match sha256 {
            DOOM_64_US_REV0 => doom_64_card(card, false),
            FREE64DOOM_V023 => crate::pak_space::mount_directory(card).is_some(),
            _ => crate::pak_space::resumable_card(card),
        }
    }

    /// Check the card being displaced during explicit whole-card recovery.
    /// Doom 64 can leave a fully allocated note with its written flag clear.
    /// Keep that image in history. The selected copy must independently pass
    /// [Self::can_mount_card] and the adapter must verify both bindings. This
    /// is for listed games. The player lets any other game's card make way.
    pub fn can_displace_card(sha256: [u8; 32], card: &[u8; CONTROLLER_PAK_BYTES]) -> bool {
        if sha256 == DOOM_64_US_REV0 {
            return crate::pak_space::matching_tables(card) && doom_64_card(card, true);
        }
        Self::can_mount_card(sha256, card)
    }

    /// A pending note can represent either a save in progress or a cold
    /// launch with a previously interrupted card. See HARDWARE_RESEARCH.md.
    pub fn check_state_card(sha256: [u8; 32], card: &[u8; CONTROLLER_PAK_BYTES]) -> PakStateCheck {
        use PakStateCheck::{Allow, Refuse, RequireCheckedMount};
        match sha256 {
            FREE64DOOM_V023 if !crate::pak_space::resumable_card(card) => Refuse,
            DOOM_64_US_REV0 if !doom_64_card(card, false) => {
                if doom_64_card(card, true) {
                    RequireCheckedMount
                } else {
                    Refuse
                }
            }
            _ => Allow,
        }
    }

    /// Check for a different note the game could mistake for its own save.
    /// This checks directory bytes alone, even in a mid-save checkpoint.
    /// Before mounting at boot, also check [Self::can_mount_card].
    pub fn has_save_note_collision(sha256: [u8; 32], card: &[u8; CONTROLLER_PAK_BYTES]) -> bool {
        // Free64Doom compares only the WAD stem before deleting the first
        // match. See HARDWARE_RESEARCH.md, Free64Doom v0.23. Check every
        // potential match without assuming which notes the guest can read.
        sha256 == FREE64DOOM_V023
            && crate::pak_space::directory_entries(card)
                .iter()
                .any(|entry| entry[0x10..].starts_with(&FREEDOOM) && !freedoom_note(entry))
    }

    fn lookup(sha256: [u8; 32], catalog: &[([u8; 32], [Self; 4])]) -> [Self; 4] {
        for (digest, recommendations) in catalog {
            if *digest == sha256 {
                return *recommendations;
            }
        }
        [Self::Empty; 4]
    }
}

/// Activity on a Controller Pak where an unfinished save can look like
/// an ordinary empty card. Track the same mounted card through each request.
pub struct PakActivity {
    previous: ControllerPak,
    still: u32,
}

impl PakActivity {
    /// Unchanged requests before a room treats a Pak as settled. The
    /// restart decision must agree between peers, so keep this interval
    /// in the sources identified by the session's host build.
    pub const SETTLED_REQUESTS: u32 = 300;

    /// Start with the actual card at admission. Only Free64Doom v0.23 has
    /// this measured sequence (see HARDWARE_RESEARCH.md).
    pub fn start(sha256: [u8; 32], card: &[u8; CONTROLLER_PAK_BYTES]) -> Option<Self> {
        (sha256 == FREE64DOOM_V023).then(|| Self {
            previous: Box::new(*card),
            still: u32::MAX,
        })
    }

    /// Call once after each guest request, before deciding on a restart.
    pub fn follow(&mut self, card: &[u8; CONTROLLER_PAK_BYTES]) {
        if *self.previous == *card {
            self.still = self.still.saturating_add(1);
        } else {
            self.previous.copy_from_slice(card);
            self.still = 0;
        }
    }

    /// Free64Doom removes the old note, writes the new data into free
    /// pages and adds its directory entry last. Allow an actual deletion
    /// to settle. The caller must also check [AutoPak::can_mount_card].
    pub fn awaiting_note(&self) -> bool {
        self.still < Self::SETTLED_REQUESTS
            && !crate::pak_space::directory_entries(&self.previous)
                .iter()
                .any(freedoom_note)
    }
}

// The game looks up the complete note key and uses the allocation it finds,
// even if it is short or duplicated. Keep unrelated notes available. See
// HARDWARE_RESEARCH.md for the observed key and two-page save.
fn doom_64_card(card: &[u8; CONTROLLER_PAK_BYTES], resuming: bool) -> bool {
    const NAME: [u8; 16] = [
        0x1d, 0x28, 0x28, 0x26, 0x0f, 0x16, 0x14, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    ];
    let mut slots = crate::pak_space::directory_entries(card)
        .iter()
        .enumerate()
        .filter(|(_, entry)| {
            &entry[..6] == b"NDME5D" && entry[12..16] == [0; 4] && entry[16..] == NAME
        });
    let slot = slots.next().map(|(index, _)| index);
    if slots.next().is_some() {
        return false;
    }
    let directory = if resuming {
        crate::pak_space::resume_directory(card, slot)
    } else {
        crate::pak_space::mount_directory(card)
    };
    directory.is_some_and(|notes| slot.is_none_or(|index| notes[index].blocks == 2))
}

impl std::error::Error for CartridgeLoadError {}

/// How one field request ended.
#[derive(Debug, Eq, PartialEq)]
pub enum CartridgeField {
    /// A VI field started. RDRAM and the VI registers are as its scanout reads them.
    Field,
    /// The request's budget ended without a field start, as while the VI is blank.
    NoField,
    /// The guest stopped. The session stays halted until reset.
    Halted(Halt),
}

/// Why a session stopped.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Halt {
    /// The machine stopped at something the guest cannot handle, such as an
    /// unsupported instruction or device access.
    Machine(ExecutionExit),
    /// The guest took this exception again without retiring an instruction,
    /// leaving guest time and machine state unchanged. Repeating the
    /// same delivery cannot make progress.
    Stalled(ExecutionExit),
    /// The renderer could not produce a submission's effects or a field's image.
    #[cfg(feature = "rdp")]
    Render(RenderError),
}

/// In-memory state of one cartridge session, taken at a finished tick
/// between field requests. It restores only into a session of the same
/// cartridge and launch hardware with the same renderer configuration.
#[derive(Clone)]
pub struct CartridgeSnapshot {
    cartridge_sha256: [u8; 32],
    header: SnapshotHeader,
    machine: Snapshot,
}

#[derive(Clone)]
struct SnapshotHeader {
    hardware: LaunchHardware,
    /// [`Cheats::sha256`] of the session's active cheats, if any.
    cheats: Option<[u8; 32]>,
    /// Whether this boot's codes have started ([`CartridgeSession::apply_cheats`]).
    cheats_started: bool,
    #[cfg(feature = "rdp")]
    renderer: Option<Continuation>,
}

/// Tag of [`CartridgeSnapshot::to_bytes`]: then a hardware byte (bit 0
/// Expansion Pak, bit 1 IS-Viewer, bit 2 buffered EEPROM, bits 3–5 save chip, bits 6–7 TV), a renderer byte (0 none, 1 three
/// little-endian continuation words follow), a cheats byte (bit 0: the
/// SHA-256 of the active cheats follows; bit 1: this boot's codes have
/// started, so boot-time codes were due), the length of the core's
/// snapshot bytes as a little-endian u64, SHA-256 of this header and the
/// core snapshot's 4-byte CRC-32 trailer, then the core bytes including that
/// trailer.
const SNAPSHOT_TAG: &[u8; 30] = b"pinch64/cartridge-snapshot/v5\0";

// Bind the continuation to the same checkpoint without hashing RDRAM
// twice. The core validates the trailer against its own body on decode.
fn header_digest(header: &[u8], machine: &[u8]) -> Option<[u8; 32]> {
    let trailer = machine.last_chunk::<4>()?;
    Some(
        Sha256::new()
            .chain_update(header)
            .chain_update(trailer)
            .finalize()
            .into(),
    )
}

impl SnapshotHeader {
    fn hardware(byte: u8) -> Option<LaunchHardware> {
        Some(LaunchHardware {
            console: ConsoleChoices {
                save: *SaveChip::ALL.get(usize::from((byte >> 3) & 7))?,
                tv: *TvChoice::ALL.get(usize::from(byte >> 6))?,
            },
            expansion_pak: byte & 1 != 0,
            is_viewer: byte & 2 != 0,
            eeprom_mode: if byte & 4 != 0 {
                EepromMode::Buffered
            } else {
                EepromMode::Timed
            },
        })
    }

    fn encode(&self, machine: &[u8]) -> Vec<u8> {
        let mut bytes = SNAPSHOT_TAG.to_vec();
        bytes.push(
            u8::from(self.hardware.expansion_pak)
                | u8::from(self.hardware.is_viewer) << 1
                | u8::from(self.hardware.eeprom_mode == EepromMode::Buffered) << 2
                | (self.hardware.console.save as u8) << 3
                | (self.hardware.console.tv as u8) << 6,
        );
        #[cfg(feature = "rdp")]
        let renderer = self.renderer.map(Continuation::to_words);
        #[cfg(not(feature = "rdp"))]
        let renderer: Option<[u32; 3]> = None;
        bytes.push(u8::from(renderer.is_some()));
        for word in renderer.into_iter().flatten() {
            bytes.extend_from_slice(&word.to_le_bytes());
        }
        bytes.push(u8::from(self.cheats.is_some()) | u8::from(self.cheats_started) << 1);
        bytes.extend_from_slice(self.cheats.as_ref().map_or(&[][..], |digest| &digest[..]));
        bytes.extend_from_slice(&(machine.len() as u64).to_le_bytes());
        let digest = header_digest(&bytes, machine).expect("core snapshots carry a CRC-32 trailer");
        bytes.extend_from_slice(&digest);
        bytes
    }
}

impl CartridgeSnapshot {
    /// Persistent bytes for this checkpoint. They name the cartridge image,
    /// PIF ROM and Game Boy ROMs by digest. Change its tag when this envelope or
    /// the meaning of the renderer continuation changes.
    pub fn to_bytes(&self) -> Vec<u8> {
        let machine = self.machine.to_bytes();
        let mut header = self.header.encode(&machine);
        header.extend_from_slice(&machine);
        header
    }

    /// Decode [`Self::to_bytes`], optionally followed by zero padding (as
    /// libretro's fixed-size buffers need), for `session`, which must run the
    /// same cartridge image, PIF ROM, Game Boy ROMs and launch hardware. Paks
    /// and the renderer are checked by [`CartridgeSession::restore`]. Values
    /// inside the machine state are trusted to come from this build's encoder
    /// (see [`Snapshot::from_bytes`]).
    pub fn from_bytes(bytes: &[u8], session: &CartridgeSession) -> Result<Self, RestoreError> {
        Self::decode(bytes, session, Snapshot::from_bytes)
    }

    /// Like [`Self::from_bytes`], but also accept a core build whose
    /// snapshots have the same layout ([`Snapshot::from_any_build`]).
    pub fn from_any_build(
        bytes: &[u8],
        session: &CartridgeSession,
    ) -> Result<(Self, SnapshotBuild), RestoreError> {
        let mut build = SnapshotBuild::This;
        let snapshot = Self::decode(bytes, session, |machine, live| {
            let (snapshot, by) = Snapshot::from_any_build(machine, live)?;
            build = by;
            Ok(snapshot)
        })?;
        Ok((snapshot, build))
    }

    /// The most bytes that [`Self::written_by`] needs.
    pub const HEAD_BYTES: usize =
        SNAPSHOT_TAG.len() + 2 + 3 * 4 + 1 + 32 + 8 + 32 + Snapshot::HEAD_BYTES;

    /// Which core build wrote a checkpoint whose bytes start like these, and
    /// for which hardware, if this build can read its layout.
    /// [`Self::from_any_build`] checks everything else.
    pub fn written_by(head: &[u8]) -> Option<(SnapshotBuild, LaunchHardware)> {
        let rest = head.strip_prefix(SNAPSHOT_TAG)?;
        let (&[hardware, rendered], rest) = rest.split_first_chunk::<2>()?;
        let hardware = SnapshotHeader::hardware(hardware)?;
        let rest = rest.get(if rendered == 0 { 0 } else { 3 * 4 }..)?;
        let (&cheats, rest) = rest.split_first()?;
        let digest = if cheats & 1 == 0 { 0 } else { 32 };
        // Then the length and the digest of this header.
        let build = Snapshot::build(rest.get(digest + 8 + 32..)?).ok()?;
        Some((build, hardware))
    }

    fn decode(
        bytes: &[u8],
        session: &CartridgeSession,
        machine_from: impl FnOnce(&[u8], &Machine) -> Result<Snapshot, SnapshotError>,
    ) -> Result<Self, RestoreError> {
        let rest = bytes
            .strip_prefix(SNAPSHOT_TAG)
            .ok_or(RestoreError::State(SnapshotError::Incompatible))?;
        let (&[hardware, rendered], rest) = rest
            .split_first_chunk::<2>()
            .ok_or(RestoreError::State(SnapshotError::InvalidState))?;
        let hardware = SnapshotHeader::hardware(hardware)
            .ok_or(RestoreError::State(SnapshotError::InvalidState))?;
        // Before the core's bytes, whose RDRAM size would also differ.
        if hardware != session.hardware {
            return Err(RestoreError::OtherHardware);
        }
        let (renderer, rest) = match rendered {
            0 => (None, rest),
            1 => {
                let mut words = [0; 3];
                let mut rest = rest;
                for word in &mut words {
                    let (bytes, tail) = rest
                        .split_first_chunk::<4>()
                        .ok_or(RestoreError::State(SnapshotError::InvalidState))?;
                    *word = u32::from_le_bytes(*bytes);
                    rest = tail;
                }
                (Some(words), rest)
            }
            _ => return Err(RestoreError::State(SnapshotError::InvalidState)),
        };
        let (&cheats_byte, rest) = rest
            .split_first()
            .ok_or(RestoreError::State(SnapshotError::InvalidState))?;
        if cheats_byte > 0b11 {
            return Err(RestoreError::State(SnapshotError::InvalidState));
        }
        let (cheats, rest) = if cheats_byte & 1 != 0 {
            let (digest, rest) = rest
                .split_first_chunk::<32>()
                .ok_or(RestoreError::State(SnapshotError::InvalidState))?;
            (Some(*digest), rest)
        } else {
            (None, rest)
        };
        let cheats_started = cheats_byte & 2 != 0;
        let (length, rest) = rest
            .split_first_chunk::<8>()
            .ok_or(RestoreError::State(SnapshotError::InvalidState))?;
        let header = &bytes[..bytes.len() - rest.len()];
        let (digest, rest) = rest
            .split_first_chunk::<32>()
            .ok_or(RestoreError::State(SnapshotError::InvalidState))?;
        let (machine, padding) = usize::try_from(u64::from_le_bytes(*length))
            .ok()
            .and_then(|length| rest.split_at_checked(length))
            .ok_or(RestoreError::State(SnapshotError::InvalidState))?;
        if header_digest(header, machine).as_ref() != Some(digest)
            || padding.iter().any(|&byte| byte != 0)
        {
            return Err(RestoreError::State(SnapshotError::InvalidState));
        }
        let machine = machine_from(machine, &session.machine).map_err(RestoreError::State)?;
        if renderer.is_some() && machine.rdp_state().is_none() {
            // A renderer continues only from output that was published.
            return Err(RestoreError::State(SnapshotError::InvalidState));
        }
        #[cfg(feature = "rdp")]
        let renderer = renderer.map(pinch64_rdp::Continuation::from_words);
        #[cfg(not(feature = "rdp"))]
        if renderer.is_some() {
            // This build cannot continue a rendered session.
            return Err(RestoreError::State(SnapshotError::Incompatible));
        }
        Ok(Self {
            cartridge_sha256: session.cartridge_sha256(),
            header: SnapshotHeader {
                hardware,
                cheats,
                cheats_started,
                #[cfg(feature = "rdp")]
                renderer,
            },
            machine,
        })
    }

    /// Whether the checkpoint was saved with `session`'s active cheats,
    /// which [`CartridgeSession::restore`] also requires.
    pub fn check_cheats(&self, session: &CartridgeSession) -> Result<(), RestoreError> {
        let active = session.cheats.as_ref().map(Cheats::sha256);
        if self.header.cheats == active {
            return Ok(());
        }
        Err(RestoreError::OtherCheats {
            saved_with: self.header.cheats.is_some(),
            active: active.is_some(),
        })
    }

    /// Ordinary cartridge save bytes included in the checkpoint.
    pub fn save(&self) -> Option<&[u8]> {
        self.machine.cartridge_save_bytes()
    }

    /// Whether loading would preserve committed cartridge bytes and any
    /// programming or erase operation accepted by the save device. Image,
    /// hardware and accessory compatibility are separate restore checks.
    pub fn matches_save(&self, session: &CartridgeSession) -> bool {
        self.machine.matches_cartridge_save(&session.machine)
    }

    /// Whether the mounted Controller Pak bytes match on all four ports.
    /// Other accessories and cartridge saves are checked separately.
    pub fn matches_controller_paks(&self, session: &CartridgeSession) -> bool {
        self.controller_pak() == session.controller_pak()
            && (1..4)
                .all(|port| self.extra_controller_pak(port) == session.extra_controller_pak(port))
    }

    /// Insert or remove Rumble Paks in ports 2–4 so that the same of them
    /// hold one as in `session`, because a restore needs the same Paks in
    /// every port. The game sees the change as one made during play. Port 1
    /// and every other accessory stay as they are.
    pub fn match_rumble_paks(&mut self, session: &CartridgeSession) {
        self.machine.match_rumble_paks(&session.machine);
    }

    /// Compare all Transfer Pak battery RAM. Timers also require identical
    /// clock state at the same tick. Restore checks mounted ROMs separately.
    pub fn matches_transfer_pak_saves(&self, session: &CartridgeSession) -> bool {
        self.machine.matches_transfer_pak_saves(&session.machine)
    }

    /// The cartridge clock state included in the checkpoint, or `None`
    /// without one.
    pub fn cartridge_clock(&self) -> Option<CartridgeClock> {
        self.machine.cartridge_clock()
    }

    /// Whether the cartridge clock matches: both without one, or the same
    /// state at the same tick.
    pub fn matches_cartridge_clock(&self, session: &CartridgeSession) -> bool {
        self.machine.matches_cartridge_clock(&session.machine)
    }

    /// Whether the checkpoint's 64DD disk writes match the session's.
    pub fn matches_disk_writes(&self, session: &CartridgeSession) -> bool {
        self.machine.matches_disk_writes(&session.machine)
    }

    /// Whether the checkpoint holds the SD card sectors the guest wrote in
    /// `session`, so restoring it keeps the card's progress.
    pub fn matches_sd_card_writes(&self, session: &CartridgeSession) -> bool {
        self.machine.matches_sd_card_writes(&session.machine)
    }

    /// Controller 1's memory Pak contents included in the checkpoint.
    pub fn controller_pak(&self) -> Option<&[u8; CONTROLLER_PAK_BYTES]> {
        self.machine.cartridge_controller_pak()
    }

    /// Committed bytes of the Controller Pak in port 2, 3 or 4 (`port` 1–3)
    /// included in the checkpoint, or `None` without one.
    pub fn extra_controller_pak(&self, port: usize) -> Option<&[u8; CONTROLLER_PAK_BYTES]> {
        self.machine.extra_controller_pak(port)
    }

    fn rendered(&self) -> bool {
        #[cfg(feature = "rdp")]
        {
            self.header.renderer.is_some()
        }
        #[cfg(not(feature = "rdp"))]
        {
            false
        }
    }
}

/// Why a snapshot was not restored, or its bytes were not decoded
/// ([`CartridgeSnapshot::from_bytes`]). The confirmed guest machine remains intact.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RestoreError {
    /// The snapshot belongs to another cartridge image.
    OtherCartridge,
    /// The snapshot was taken with other launch hardware, including another
    /// SummerCart64 board or SD card image.
    OtherHardware,
    /// A Pak type or inserted Game Boy ROM differs on at least one port.
    OtherAccessories,
    /// The snapshot and session differ in whether a renderer is configured.
    OtherRenderer,
    /// The state was saved with other active cheats than the session's
    /// ([`CartridgeSession::set_cheats`]). It holds what those cheats
    /// wrote, and a replay or rewind from it would apply other codes.
    OtherCheats {
        /// Whether the state was saved with any cheats active.
        saved_with: bool,
        /// Whether the session has any cheats active.
        active: bool,
    },
    /// A renderer is configured but detached, waiting for a device: nothing
    /// was changed, and the state can be restored once a device returns.
    #[cfg(feature = "rdp")]
    NoRenderDevice,
    /// The bytes are not a state this build can restore in this session
    /// ([`CartridgeSnapshot::from_bytes`]).
    State(SnapshotError),
    /// The current renderer could not provide its continuation for recovery.
    #[cfg(feature = "rdp")]
    RendererContinuation(RenderError),
    /// Rebuilding the requested renderer failed after the current one was retired.
    #[cfg(feature = "rdp")]
    Renderer {
        /// Why the requested restore stopped.
        error: RenderError,
        /// Why rebuilding the current renderer failed, if it was attempted.
        recovery_error: Option<RenderError>,
    },
}

impl std::fmt::Debug for CartridgeSnapshot {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Machine state is large and has no Debug form; the cartridge names it.
        formatter
            .debug_struct("CartridgeSnapshot")
            .field("cartridge_sha256", &self.cartridge_sha256)
            .field("hardware", &self.header.hardware)
            .field("rendered", &self.rendered())
            .finish_non_exhaustive()
    }
}

impl std::fmt::Display for RestoreError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::OtherCartridge => formatter.write_str("the state belongs to another cartridge"),
            Self::OtherHardware => {
                formatter.write_str("the state was saved with other console hardware")
            }
            Self::OtherAccessories => formatter.write_str(
                "the state requires the same Paks and Game Boy cartridges on each port",
            ),
            Self::OtherRenderer => formatter.write_str(
                "the state was saved with the RDP renderer attached in one session and not the other",
            ),
            Self::OtherCheats { saved_with, active } => formatter.write_str(match (saved_with, active) {
                (true, true) => "the state was saved with other cheats; apply the cheats it was saved with",
                (true, false) => "the state was saved with cheats; apply the cheats it was saved with",
                _ => "the state was saved without cheats; turn every cheat off to load it",
            }),
            #[cfg(feature = "rdp")]
            Self::NoRenderDevice => formatter.write_str(
                "no video device to rebuild the renderer on; load the state once the video context returns",
            ),
            Self::State(SnapshotError::Incompatible) => formatter.write_str(
                "the state is from another Pinch64 build, or names a cartridge, PIF ROM or Game Boy ROM this session does not hold",
            ),
            Self::State(SnapshotError::InvalidState) => {
                formatter.write_str("the state is damaged or does not fit this session")
            }
            Self::State(SnapshotError::OtherTiming) => formatter.write_str(
                "the state was saved on another version of the fast engine; this one can't go on from it",
            ),
            #[cfg(feature = "rdp")]
            Self::RendererContinuation(error) => {
                write!(formatter, "could not capture the current renderer state ({error})")
            }
            #[cfg(feature = "rdp")]
            Self::Renderer {
                error,
                recovery_error,
            } => {
                write!(formatter, "renderer rebuild failed ({error})")?;
                if let Some(error) = recovery_error {
                    write!(formatter, ". The current renderer also failed to restart ({error})")?;
                }
                Ok(())
            }
        }
    }
}

impl std::error::Error for RestoreError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::State(error) => Some(error),
            _ => None,
        }
    }
}

/// The configured renderer is absent. Keep the last frame on the CPU and
/// enough information to rebuild the unchanged machine's renderer, if it
/// was healthy at the start of the restore.
#[cfg(feature = "rdp")]
#[derive(Default)]
struct RendererRecovery {
    continuation: Option<Continuation>,
    frame: Option<Scanout>,
    halt: Option<Halt>,
    /// The machine was cold-booted while detached; the next device gets a
    /// fresh renderer.
    cold: bool,
}

/// How a cartridge's IPL3 starts.
#[derive(Clone, Copy)]
enum Boot {
    /// Only once a supported CIC accepts it.
    Authenticated,
    /// Also when none does.
    Any,
}

/// What a session cold-boots from.
enum BootMedia {
    /// A cartridge, with a 64DD attached beside it if any.
    Cartridge(Arc<CartridgeImage>, Option<DriveMedia>),
    /// A 64DD and an empty cartridge slot.
    DiskDrive(DriveMedia),
}

/// An attached 64DD's IPL and the disk inserted in it, if any.
struct DriveMedia {
    ipl: DiskDriveIpl,
    disk: Option<DiskImage>,
}

fn insert_fresh_disk(machine: &mut Machine, disk: Option<DiskImage>) {
    if let Some(disk) = disk {
        assert!(machine.insert_disk(disk), "a fresh drive is empty");
    }
}

/// Whether the fast engine compiles busy CPU functions in this build.
pub const COMPILES_CPU: bool = cfg!(feature = "compiled-cpu");

/// One booted cartridge, with or without a 64DD, or 64DD with no cartridge,
/// and its instance-owned machine.
pub struct CartridgeSession {
    hardware: LaunchHardware,
    machine: Machine,
    halted: Option<Halt>,
    #[cfg(feature = "rdp")]
    renderer: Option<Renderer>,
    #[cfg(feature = "rdp")]
    renderer_recovery: Option<RendererRecovery>,
    /// Where the attached renderer runs, so replacements run there too;
    /// `None` while detached from a frontend's device.
    #[cfg(feature = "rdp")]
    render_device: Option<RdpDevice>,
    // Fixed by the first attached renderer. Every replacement keeps it.
    #[cfg(feature = "rdp")]
    render_scale: pinch64_rdp::RenderScale,
    // Display policy of the attached renderer, which every replacement
    // keeps. No snapshot holds it.
    #[cfg(feature = "rdp")]
    vi_gamma_dither: bool,
    /// A replaced renderer on a frontend's device, kept until an image of
    /// its replacement is delivered: until then the frontend may draw the
    /// replaced renderer's last image again. A healthy renderer is rebuilt
    /// in place instead, keeping that image; if that rebuild fails, only
    /// images taken with [`Self::retain_delivered_image`] stay valid.
    #[cfg(feature = "rdp")]
    retired_renderer: Option<Renderer>,
    /// Host policy: whether local RSP windows run compiled blocks.
    native_rsp: bool,
    /// Host policy: whether the fast engine compiles busy CPU functions.
    #[cfg(feature = "compiled-cpu")]
    cpu_compilation: pinch64_core::CpuCompilation,
    /// Host policy: what should run the guest.
    engine: pinch64_core::Engine,
    /// Host policy: whether 3D scenes show more from side to side.
    wider_view: bool,
    flat_shape: bool,
    /// Host policy: whether field starts produce pictures.
    #[cfg(feature = "rdp")]
    pictures: bool,
    #[cfg(feature = "rdp")]
    pending_pictures: bool,
    #[cfg(feature = "rdp")]
    prepared_pipelines: bool,
    /// Diagnostic: RDP submissions complete without drawing anything.
    #[cfg(feature = "rdp")]
    discard_draws: bool,
    /// The player's active cheats, never empty.
    cheats: Option<Cheats>,
    /// Whether codes have started in this boot: whether a request boundary
    /// since the last cold boot or reset found the VI enabled, with or
    /// without cheats. Boot-time codes apply only at the first.
    cheats_started: bool,
    /// Host input: whether the GameShark button is held for the next
    /// [`Self::apply_cheats`]. Not machine state, as controller input is not.
    gameshark_button: bool,
}

impl CartridgeSession {
    /// Authenticate and cold-boot `image`. `save` restores committed bytes for the
    /// save board the image declares, and must match its capacity exactly.
    pub fn boot(image: Vec<u8>, save: Option<Box<[u8]>>) -> Result<Self, CartridgeLoadError> {
        Self::launch(image, save, LaunchHardware::default(), None)
    }

    /// [`Self::boot`] with additional console hardware.
    pub fn boot_with_hardware(
        image: Vec<u8>,
        save: Option<Box<[u8]>>,
        hardware: LaunchHardware,
    ) -> Result<Self, CartridgeLoadError> {
        Self::launch(image, save, hardware, None)
    }

    /// [`Self::boot_with_hardware`] with a Controller Pak holding `pak` in
    /// port 1's controller. Its insertion is reported on the guest's first
    /// status request, and it stays inserted across resets.
    pub fn boot_with_controller_pak(
        image: Vec<u8>,
        save: Option<Box<[u8]>>,
        hardware: LaunchHardware,
        pak: ControllerPak,
    ) -> Result<Self, CartridgeLoadError> {
        Self::launch(image, save, hardware, Some(Accessory::ControllerPak(pak)))
    }

    /// [`Self::boot_with_hardware`] with `accessory`, if any, in port 1's
    /// controller. Its insertion is reported on the guest's first status
    /// request, and it stays inserted across resets.
    pub fn boot_with_accessory(
        image: Vec<u8>,
        save: Option<Box<[u8]>>,
        hardware: LaunchHardware,
        accessory: Option<Accessory>,
    ) -> Result<Self, CartridgeLoadError> {
        Self::launch(image, save, hardware, accessory)
    }

    fn launch(
        image: Vec<u8>,
        save: Option<Box<[u8]>>,
        hardware: LaunchHardware,
        accessory: Option<Accessory>,
    ) -> Result<Self, CartridgeLoadError> {
        let cartridge = CartridgeImage::from_bytes(image).map_err(CartridgeLoadError::Image)?;
        Self::boot_image(cartridge, save, hardware, accessory)
    }

    /// Boot an already normalized image, for callers that resolve progress by
    /// canonical image identity before starting the session.
    pub fn boot_image(
        mut cartridge: CartridgeImage,
        save: Option<Box<[u8]>>,
        hardware: LaunchHardware,
        accessory: Option<Accessory>,
    ) -> Result<Self, CartridgeLoadError> {
        cartridge.set_console(hardware.console);
        let machine = Self::start(
            BootMedia::Cartridge(Arc::new(cartridge), None),
            save,
            hardware,
            accessory,
            Boot::Authenticated,
        )?;
        Ok(Self::with_machine(hardware, machine))
    }

    /// [`Self::boot_image`] for the standalone player, which also plays games
    /// whose boot code was changed. See
    /// [`Machine::start_shared_cartridge_with_any_ipl3`].
    pub fn boot_image_to_play(
        mut cartridge: CartridgeImage,
        save: Option<Box<[u8]>>,
        hardware: LaunchHardware,
        accessory: Option<Accessory>,
    ) -> Result<Self, CartridgeLoadError> {
        cartridge.set_console(hardware.console);
        let machine = Self::start(
            BootMedia::Cartridge(Arc::new(cartridge), None),
            save,
            hardware,
            accessory,
            Boot::Any,
        )?;
        Ok(Self::with_machine(hardware, machine))
    }

    /// Whether no supported CIC accepts the cartridge's boot code, so that a
    /// console would not start it.
    pub fn has_changed_boot_code(&self) -> bool {
        self.machine
            .cartridge_image()
            .is_some_and(|image| pinch64_core::CartridgeCic::identify(image).is_none())
    }

    /// Whether the image can be the start of a longer one. Cartridges hold
    /// whole MiB. Homebrew need not, and plays at any size.
    pub fn may_be_cut_off(&self) -> bool {
        self.machine
            .cartridge_image()
            .is_some_and(|image| !image.bytes().len().is_multiple_of(1 << 20))
    }

    /// Authenticate a 64DD IPL and cold-boot a console with the drive
    /// attached, `disk` inserted if any, and an empty cartridge slot. The
    /// session has no save, and resets boot the same IPL and disk again.
    pub fn boot_disk_drive(
        ipl: DiskDriveIpl,
        disk: Option<DiskImage>,
        hardware: LaunchHardware,
        accessory: Option<Accessory>,
    ) -> Result<Self, CartridgeLoadError> {
        let machine = Self::start(
            BootMedia::DiskDrive(DriveMedia { ipl, disk }),
            None,
            hardware,
            accessory,
            Boot::Authenticated,
        )?;
        Ok(Self::with_machine(hardware, machine))
    }

    /// [`Self::boot_image`] with a 64DD holding `ipl` attached and `disk`
    /// inserted, if any: the console boots the cartridge, which finds the
    /// drive. The IPL is not authenticated, since nothing boots it. Resets
    /// keep the drive, its disk and what the guest wrote to it.
    pub fn boot_image_with_disk_drive(
        mut cartridge: CartridgeImage,
        save: Option<Box<[u8]>>,
        hardware: LaunchHardware,
        accessory: Option<Accessory>,
        ipl: DiskDriveIpl,
        disk: Option<DiskImage>,
    ) -> Result<Self, CartridgeLoadError> {
        cartridge.set_console(hardware.console);
        let machine = Self::start(
            BootMedia::Cartridge(Arc::new(cartridge), Some(DriveMedia { ipl, disk })),
            save,
            hardware,
            accessory,
            Boot::Authenticated,
        )?;
        Ok(Self::with_machine(hardware, machine))
    }

    fn with_machine(hardware: LaunchHardware, machine: Machine) -> Self {
        Self {
            hardware,
            machine,
            halted: None,
            #[cfg(feature = "rdp")]
            renderer: None,
            #[cfg(feature = "rdp")]
            renderer_recovery: None,
            #[cfg(feature = "rdp")]
            render_device: Some(RdpDevice::Own),
            #[cfg(feature = "rdp")]
            render_scale: pinch64_rdp::RenderScale::Native,
            #[cfg(feature = "rdp")]
            vi_gamma_dither: true,
            #[cfg(feature = "rdp")]
            retired_renderer: None,
            native_rsp: native_rsp_default(),
            #[cfg(feature = "compiled-cpu")]
            cpu_compilation: pinch64_core::CpuCompilation::On,
            engine: pinch64_core::Engine::Exact,
            wider_view: false,
            flat_shape: false,
            #[cfg(feature = "rdp")]
            pictures: true,
            #[cfg(feature = "rdp")]
            pending_pictures: false,
            #[cfg(feature = "rdp")]
            prepared_pipelines: false,
            #[cfg(feature = "rdp")]
            discard_draws: false,
            cheats: None,
            cheats_started: false,
            gameshark_button: false,
        }
    }

    /// Whether local RSP windows run compiled blocks. Guest behavior is the
    /// same either way. Starts at the host default: on for x86-64 builds with
    /// `native-rsp`; `PINCH64_NATIVE_RSP` set to exactly `0` or `1` overrides
    /// that. Retail runs measured blocks on Windows x86-64; other x86-64 hosts
    /// rely on the differential and session tests.
    pub fn native_rsp(&self) -> bool {
        self.native_rsp
    }

    /// Whether later field starts produce a picture, as they do unless
    /// turned off. Turn pictures off for fields nobody sees, such as those a
    /// rollback replays. The renderer then still publishes every RDP result
    /// the guest can observe and submits each field's scanout, so pictures
    /// after them continue exactly, but nothing waits for the scanout, and
    /// [`Self::frame`] and the frontend's image stay empty until the next
    /// picture. Builds without `rdp` have no pictures and ignore this.
    pub fn set_pictures(&mut self, on: bool) {
        #[cfg(feature = "rdp")]
        {
            self.pictures = on;
        }
        #[cfg(not(feature = "rdp"))]
        let _ = on;
    }

    /// Choose interpreted (`false`) or compiled RSP blocks for later fields.
    /// Builds without `native-rsp` always interpret: there `true` is ignored.
    pub fn set_native_rsp(&mut self, enabled: bool) {
        self.native_rsp = enabled && cfg!(feature = "native-rsp");
    }

    /// Choose whether the fast engine compiles busy CPU functions in later
    /// fields, as it does at first. The guest does the same either way.
    #[cfg(feature = "compiled-cpu")]
    pub fn set_cpu_compilation(&mut self, mode: pinch64_core::CpuCompilation) {
        self.cpu_compilation = mode;
    }

    /// Interpret every CPU instruction in later fields, in any build.
    pub fn interpret_cpu(&mut self) {
        #[cfg(feature = "compiled-cpu")]
        self.set_cpu_compilation(pinch64_core::CpuCompilation::Off);
    }

    /// Choose what runs the guest in later fields: the exact engine, as at
    /// first, or the fast one, whose coarser timing changes what the guest
    /// does. Reset and restore keep the choice. The change comes within those
    /// fields, at a place that allows it, so ask [`Self::engine`] after one.
    pub fn set_engine(&mut self, engine: pinch64_core::Engine) {
        self.engine = engine;
    }

    /// Choose whether 3D scenes in later fields show 4/3 as much from side to
    /// side, for a picture shown 4/3 as wide. It changes what the guest draws
    /// and when. Reset and restore keep the choice, and snapshots don't name
    /// it. See [`Machine::set_wider_view`].
    pub fn set_wider_view(&mut self, wider: bool) {
        self.wider_view = wider;
    }

    /// Keep scores and menus in shape while Wider 3D view is active.
    pub fn set_flat_shape(&mut self, enabled: bool) {
        self.flat_shape = enabled;
    }

    /// The engine asked for with [`Self::set_engine`].
    pub fn requested_engine(&self) -> pinch64_core::Engine {
        self.engine
    }

    /// The engine that runs the guest now. A snapshot carries it, and either
    /// choice can go on from the snapshot of the other.
    pub fn engine(&self) -> pinch64_core::Engine {
        self.machine.engine()
    }

    fn start(
        media: BootMedia,
        save: Option<Box<[u8]>>,
        hardware: LaunchHardware,
        accessory: Option<Accessory>,
        boot: Boot,
    ) -> Result<Machine, CartridgeLoadError> {
        let accessory = accessory.map(Into::into);
        let start_cartridge = match boot {
            Boot::Authenticated => Machine::start_shared_cartridge_ipl3,
            Boot::Any => Machine::start_shared_cartridge_with_any_ipl3,
        };
        let mut machine = match media {
            BootMedia::Cartridge(cartridge, drive) => {
                start_cartridge(cartridge, save, accessory, hardware.eeprom_mode).map(
                    |mut machine| {
                        if let Some(DriveMedia { ipl, disk }) = drive {
                            assert!(
                                machine.attach_disk_drive(ipl),
                                "a fresh cartridge console takes a drive"
                            );
                            insert_fresh_disk(&mut machine, disk);
                        }
                        machine
                    },
                )
            }
            // No cartridge, so no save board to take the bytes.
            BootMedia::DiskDrive(..) if save.is_some() => Err(Ipl3BootError::SaveNotDeclared),
            BootMedia::DiskDrive(DriveMedia { ipl, disk }) => {
                Machine::start_disk_drive_ipl3(ipl, accessory).map(|mut machine| {
                    insert_fresh_disk(&mut machine, disk);
                    machine
                })
            }
        }
        .map_err(CartridgeLoadError::Boot)?;
        if hardware.expansion_pak {
            machine
                .install_expansion_pak()
                .map_err(CartridgeLoadError::ExpansionPak)?;
        }
        if hardware.is_viewer {
            machine
                .attach_is_viewer()
                .map_err(CartridgeLoadError::IsViewer)?;
        }
        Ok(machine)
    }

    /// Cold-boot the same image again, keeping the committed save bytes, as a console
    /// reset keeps the cartridge's save, and each port's accessory: a Controller Pak with
    /// its contents, a Rumble Pak with its motor stopped, or an unpowered Transfer Pak
    /// with its Game Boy cartridge and that cartridge's RAM. A rendered session
    /// retires its old renderer and starts with fresh RDP state and no frame.
    /// If the new renderer cannot be created, the session halts until the next reset.
    pub fn reset(&mut self) {
        let pak = self.pak_copy();
        // The image booted once with this save layout, so it boots again.
        self.reset_with_media(None, pak)
            .expect("a booted image boots again");
    }

    /// Cold-boot the same image with `save` as the committed save bytes, as inserting
    /// the cartridge with another save would; reset otherwise, so a Controller Pak
    /// keeps its contents. A `save` the declared board does not accept (another size,
    /// or none declared) is refused and leaves the session unchanged.
    pub fn reset_with_save(&mut self, save: Box<[u8]>) -> Result<(), CartridgeLoadError> {
        let pak = self.pak_copy();
        self.reset_with_media(Some(save), pak)
    }

    /// Cold-boot the same image with the committed save and `accessory`, if
    /// any, in port 1, as changing the Pak before power-on would. A Rumble
    /// Pak's motor starts stopped. An accessory replaces a mouse in port 1
    /// with a controller.
    pub fn reset_with_accessory(&mut self, accessory: Option<Accessory>) {
        // The image booted once with this save layout, and a Pak never
        // changes whether it boots.
        self.reset_with_media(None, accessory)
            .expect("a booted image boots again");
    }

    /// Apply player cheats at the boundary between requests. Call it before
    /// every request. Codes apply only while the game has the VI enabled
    /// (`VI_CTRL` selects a pixel type), which can start while the screen
    /// is still black: boot code runs with the VI off, and a write then can
    /// stop a game from starting. A game that turns the VI off pauses them.
    /// The rule reads guest state, and snapshots record whether this boot's
    /// codes have started, so a restored snapshot or a replayed run applies
    /// codes at the same requests. Boot-time `F0`/`F1` codes apply once, at
    /// the first boundary after a cold boot or reset that finds the VI
    /// enabled, before the other codes; set later, they wait for a reset.
    /// A halted session, which may have stopped inside an unfinished tick,
    /// applies nothing.
    pub fn apply_cheats(&mut self) -> crate::cheats::Applied {
        let displaying = self
            .machine
            .video_registers()
            .is_some_and(|registers| registers[0] & 3 != 0);
        if self.halted.is_some() || !displaying {
            return crate::cheats::Applied::default();
        }
        let first = !std::mem::replace(&mut self.cheats_started, true);
        if self.cheats.is_none() {
            return crate::cheats::Applied::default();
        }
        // The cheats read and write RDRAM.
        #[cfg(feature = "rdp")]
        self.finish_drawing();
        if self.halted.is_some() {
            return crate::cheats::Applied::default();
        }
        let Some(cheats) = &self.cheats else {
            return crate::cheats::Applied::default();
        };
        let mut applied = if first {
            cheats.apply_boot(&mut self.machine)
        } else {
            crate::cheats::Applied::default()
        };
        let later = cheats.apply(&mut self.machine, self.gameshark_button);
        applied.stores += later.stores;
        applied.skipped += later.skipped;
        applied
    }

    /// Set the player's active cheats, which [`Self::apply_cheats`] applies
    /// and snapshots record. Codes already written stay: turning cheats off
    /// does not undo them. Empty cheats count as none. Check codes against
    /// this session's installed RDRAM; a store beyond it is skipped.
    pub fn set_cheats(&mut self, cheats: Option<Cheats>) {
        self.cheats = cheats.filter(|cheats| !cheats.is_empty());
    }

    /// Hold or release the GameShark button: while held, [`Self::apply_cheats`]
    /// also makes the button codes (`88`/`89`/`A8`/`A9`). Adapters set it
    /// before every request from their input, as they set the controllers.
    pub fn set_gameshark_button(&mut self, held: bool) {
        self.gameshark_button = held;
    }

    /// The active cheats set by [`Self::set_cheats`].
    pub fn cheats(&self) -> Option<&Cheats> {
        self.cheats.as_ref()
    }

    /// Remove or insert a standard Pak on port 0–3 between guest requests.
    /// Remove first, then let the guest poll the empty slot before inserting
    /// to observe both transitions. Busy SI work must finish before retrying.
    /// An adapter owns durable storage and haptics. Preserve a removed card's
    /// returned bytes and stop the host motor on successful removal.
    pub fn change_pak(
        &mut self,
        port: usize,
        change: crate::PakChange<'_>,
    ) -> Result<Option<ControllerPak>, crate::PakChangeError> {
        if self.halted.is_some() {
            return Err(crate::PakChangeError::Unavailable);
        }
        self.machine.change_pak(port, change)
    }

    /// Take the disk out of the attached 64DD between requests, as pressing
    /// its eject button would, even while the guest is using it. Returns the
    /// disk as an NDD dump with what the guest wrote to it in place, and the
    /// number of blocks the guest wrote: an adapter that keeps the disk
    /// keeps these bytes, since the session forgets them. Returns `None`
    /// without a drive or a disk, or after a halt. A console booted from the
    /// drive alone then names its IPL in [`Self::cartridge_sha256`].
    pub fn eject_disk(&mut self) -> Option<(Vec<u8>, usize)> {
        if self.halted.is_some() {
            return None;
        }
        self.machine.eject_disk()
    }

    /// Insert `disk` into the attached 64DD's empty slot between requests.
    /// The drive reports a disk present and changed, and the disk stays
    /// across resets. Returns `false`, changing nothing, without a drive,
    /// while it holds a disk, or after a halt. A console booted from the
    /// drive alone then names this disk in [`Self::cartridge_sha256`].
    pub fn insert_disk(&mut self, disk: DiskImage) -> bool {
        self.halted.is_none() && self.machine.insert_disk(disk)
    }

    /// Take the disk out as [`Self::eject_disk`] does, returning the
    /// inserted image unchanged and the guest's writes beside it, so
    /// [`Self::insert_disk_with_writes`] can put it back as the same disk.
    /// Returns `None` without a disk or after a halt.
    pub fn take_disk(&mut self) -> Option<(DiskImage, pinch64_core::DiskWrites)> {
        if self.halted.is_some() {
            return None;
        }
        self.machine.take_disk()
    }

    /// Insert `disk` as [`Self::insert_disk`] does, with `writes` as what
    /// the guest wrote to it before. Returns `false`, changing nothing,
    /// also when `writes` does not fit `disk`.
    pub fn insert_disk_with_writes(
        &mut self,
        disk: DiskImage,
        writes: pinch64_core::DiskWrites,
    ) -> bool {
        self.halted.is_none() && self.machine.insert_disk_with_writes(disk, writes)
    }

    /// Put back what the guest wrote to the inserted disk in an earlier
    /// session, in place of its writes so far. Call it before the console
    /// runs: later, the disk would change under the guest. Returns `false`,
    /// changing nothing, without a disk, after a halt, or when `writes` does
    /// not fit the disk.
    pub fn resume_disk_writes(&mut self, writes: pinch64_core::DiskWrites) -> bool {
        self.halted.is_none() && self.machine.set_disk_writes(writes)
    }

    /// Put back what the guest wrote to the SD card in an earlier session,
    /// in place of its writes so far, as [`Self::resume_disk_writes`] does
    /// for a disk. Returns `false`, changing nothing, without a card, once
    /// the console has run, after a halt, or when `writes` does not fit
    /// the card.
    pub fn resume_sd_card_writes(&mut self, writes: pinch64_core::SdCardWrites) -> bool {
        self.halted.is_none() && self.machine.set_sd_card_writes(writes)
    }

    /// Insert, replace or remove the accessory in the Pak slot of port 2, 3
    /// or 4 (`port` 1–3, as `Machine::set_extra_controller` numbers them),
    /// at the boundary between requests, as plugging a Pak into that
    /// controller would. The slot keeps its accessory while the port is
    /// empty and across resets; the accessory answers only through a
    /// connected controller, and reports its insertion on the next status
    /// request, and again after its controller is plugged in or out, which
    /// also stops a Rumble Pak's motor. Returns `false`, changing nothing,
    /// for another port or while a halted session's machine stopped inside
    /// an unfinished tick.
    pub fn set_extra_accessory(&mut self, port: usize, accessory: Option<Accessory>) -> bool {
        self.machine.set_extra_pak(port, accessory.map(Into::into))
    }

    /// Plug a Voice Recognition Unit into port 2, 3 or 4 (`port` 1–3) at
    /// the boundary between requests. It stays plugged in across resets,
    /// powering up with an empty dictionary. Every later request must leave
    /// that port's controller input `None`. Returns `false`, changing
    /// nothing, under the conditions `Machine::attach_voice_unit` names or
    /// after a halt.
    ///
    /// # Panics
    ///
    /// A later request panics if it gives that port controller input.
    pub fn attach_voice_unit(&mut self, port: usize) -> bool {
        self.halted.is_none() && self.machine.attach_voice_unit(port)
    }

    /// Plug an N64 Mouse into `port` (0–3) at the boundary between
    /// requests, in place of its controller and with no Pak. It stays
    /// plugged in across resets, with no motion, except a reset that puts
    /// an accessory in port 1 takes a mouse there out, since only a
    /// controller holds a Pak. Every later request must
    /// leave that port's controller input `None`; [`Self::move_mouse`]
    /// drives the mouse instead. Returns `false`, changing nothing, under
    /// the conditions `Machine::attach_mouse` names or after a halt.
    ///
    /// # Panics
    ///
    /// A later request panics if it gives that port controller input.
    pub fn attach_mouse(&mut self, port: usize) -> bool {
        self.halted.is_none() && self.machine.attach_mouse(port)
    }

    /// Hold the mouse's buttons and add its motion, between requests. See
    /// `Machine::move_mouse`.
    pub fn move_mouse(&mut self, input: crate::MouseInput) -> bool {
        self.halted.is_none() && self.machine.move_mouse(input)
    }

    /// Tell the Voice Recognition Unit what the player said, between
    /// requests. See `Machine::say`.
    pub fn say(&mut self, utterance: crate::Utterance) -> bool {
        self.halted.is_none() && self.machine.say(utterance)
    }

    /// Committed bytes of the Controller Pak in port 2, 3 or 4 (`port` 1–3),
    /// for the adapter to store. `None` without one.
    pub fn extra_controller_pak(&self, port: usize) -> Option<&[u8; CONTROLLER_PAK_BYTES]> {
        self.machine.extra_controller_pak(port)
    }

    /// Whether the Rumble Pak in port 2, 3 or 4 (`port` 1–3) runs its motor,
    /// or `None` without one there. An adapter mirrors it as [`Self::rumble`].
    pub fn extra_rumble(&self, port: usize) -> Option<bool> {
        self.machine.extra_rumble_motor(port)
    }

    /// The accessories of ports 2–4, with their current contents.
    fn extra_copies(&self) -> [Option<Accessory>; 3] {
        std::array::from_fn(|index| {
            let port = index + 1;
            if let Some(pak) = self.extra_controller_pak(port) {
                return Some(Accessory::ControllerPak(Box::new(*pak)));
            }
            if let Some(game_boy) = self.extra_transfer_pak(port) {
                return Some(Accessory::TransferPak(self.settled(game_boy)));
            }
            if let Some(beats_per_minute) = self.machine.bio_sensor(port) {
                return Some(Accessory::BioSensor { beats_per_minute });
            }
            if let Some(station) = self.machine.snap_station(port) {
                return Some(Accessory::SnapStation {
                    step: station.step,
                    photos_shown: station.photos_shown,
                });
            }
            self.extra_rumble(port).map(|_| Accessory::RumblePak)
        })
    }

    /// The Transfer Pak in port 2, 3 or 4 (`port` 1–3): `Some(None)` when
    /// empty, `Some(Some(cartridge))` with its Game Boy cartridge, and `None`
    /// without one. The adapter stores the cartridge's
    /// [`GameBoyCartridge::save`] and, for an MBC3 timer, its
    /// [`GameBoyCartridge::clock_at`] the machine's current time. Settle a copy's clock before inserting it
    /// again (see [`Accessory::TransferPak`]).
    pub fn extra_transfer_pak(&self, port: usize) -> Option<Option<&GameBoyCartridge>> {
        self.machine.extra_transfer_pak(port)
    }

    /// The Game Boy save file of the cartridge in controller `index + 1`'s
    /// Transfer Pak (`index` 0–3), with its clock as of the machine's
    /// current time, written at Unix time `written_at`; see
    /// [`crate::game_boy_save`]. `None` without a Transfer Pak, with an
    /// empty one, or for a cartridge that keeps no save.
    pub fn game_boy_save_file(&self, index: usize, written_at: u64) -> Option<Vec<u8>> {
        let cartridge = match index {
            0 => self.transfer_pak(),
            _ => self.extra_transfer_pak(index),
        }??;
        crate::game_boy_save::file(cartridge, self.machine.observe_cpu().time, written_at)
    }

    /// A copy of a mounted Game Boy cartridge whose timer has counted up
    /// to now, so a reset keeps the time it counted.
    fn settled(&self, game_boy: Option<&GameBoyCartridge>) -> Option<GameBoyCartridge> {
        let mut game_boy = game_boy?.clone();
        game_boy.settle_clock(self.machine.observe_cpu().time);
        Some(game_boy)
    }

    /// The accessory in port 1, with its current contents, for a reset.
    fn pak_copy(&self) -> Option<Accessory> {
        if let Some(pak) = self.controller_pak() {
            return Some(Accessory::ControllerPak(Box::new(*pak)));
        }
        if let Some(game_boy) = self.transfer_pak() {
            return Some(Accessory::TransferPak(self.settled(game_boy)));
        }
        if let Some(beats_per_minute) = self.machine.bio_sensor(0) {
            return Some(Accessory::BioSensor { beats_per_minute });
        }
        if let Some(station) = self.machine.snap_station(0) {
            return Some(Accessory::SnapStation {
                step: station.step,
                photos_shown: station.photos_shown,
            });
        }
        self.rumble().map(|_| Accessory::RumblePak)
    }

    /// Cold-boot once with controller 1's selected accessory and an optional
    /// replacement cartridge save. Omitting the save keeps committed bytes.
    /// Ports 2–4 keep their accessories as in [`Self::reset`]. A mouse stays
    /// plugged in, except that an accessory for port 1 replaces a mouse
    /// there with a controller. A rejected save
    /// leaves all media and the running session unchanged. Renderer failure
    /// after a successful boot halts the new session as in [`Self::reset`].
    pub fn reset_with_media(
        &mut self,
        save: Option<Box<[u8]>>,
        accessory: Option<Accessory>,
    ) -> Result<(), CartridgeLoadError> {
        let save = save.or_else(|| self.save().map(Box::from));
        let extras = self.extra_copies();
        let voice = self.machine.voice_unit_port();
        // Only a controller holds port 1's accessory, so it replaces a mouse.
        let mouse = self
            .machine
            .mouse_port()
            .filter(|&port| port != 0 || accessory.is_none());
        // The battery-backed clock keeps counting across a reset.
        let clock = self.machine.cartridge_clock();
        // What booted once boots again, also with changed boot code.
        let mut machine = Self::start(self.media(), save, self.hardware, accessory, Boot::Any)?;
        // The SD card keeps what the guest wrote to it.
        machine
            .carry_sc64_from(&self.machine)
            .expect("a fresh machine with a cartridge takes the board");
        // So do the 64DD's battery-backed clock and what the guest wrote to its disk.
        machine.carry_disk_drive_from(&self.machine);
        self.machine = machine;
        self.cheats_started = false;
        if let Some(clock) = clock {
            let accepted = self.machine.set_cartridge_clock(clock);
            assert!(
                accepted,
                "a fresh machine with the same image accepts its clock"
            );
        }
        // Ports 2–4 keep their accessories, freshly inserted as at power-on.
        for (port, accessory) in (1..).zip(extras) {
            if accessory.is_some() {
                assert!(self.set_extra_accessory(port, accessory));
            }
        }
        // A Voice Recognition Unit stays plugged in and powers up empty.
        if let Some(port) = voice {
            assert!(self.machine.attach_voice_unit(port));
        }
        // So does a mouse, with no motion.
        if let Some(port) = mouse {
            assert!(self.machine.attach_mouse(port));
        }
        self.halted = None;
        #[cfg(feature = "rdp")]
        if self.discard_draws {
            assert!(self.machine.set_rdp_output(pinch64_core::RdpOutput::Host));
        }
        #[cfg(feature = "rdp")]
        if self.renderer_attached() {
            assert!(self.machine.set_rdp_output(pinch64_core::RdpOutput::Host));
            // Cold boot discards the previous frame and continuation. Destroy
            // its Vulkan instance before creation can change the loader's dispatch.
            self.discard_renderer();
            let Some(device) = self.render_device.clone() else {
                // Detached: the next device builds a fresh renderer.
                self.renderer_recovery = Some(RendererRecovery {
                    cold: true,
                    ..RendererRecovery::default()
                });
                return Ok(());
            };
            self.renderer_recovery = Some(RendererRecovery::default());
            match Renderer::on_device_with_rdram_bytes(
                device,
                self.renderer_rdram_bytes(),
                self.render_scale,
            ) {
                Ok(renderer) => {
                    self.install_renderer(renderer);
                    self.renderer_recovery = None;
                }
                Err(error) => self.halted = Some(Halt::Render(RenderError::Renderer(error))),
            }
        }
        Ok(())
    }

    #[cfg(test)]
    fn image(&self) -> &Arc<CartridgeImage> {
        self.machine.cartridge_image().expect("a booted image")
    }

    fn media(&self) -> BootMedia {
        let drive = self.machine.disk_drive_ipl().map(|ipl| DriveMedia {
            ipl: ipl.clone(),
            disk: self.machine.disk_image().cloned(),
        });
        match (self.machine.cartridge_image(), drive) {
            (Some(cartridge), drive) => BootMedia::Cartridge(Arc::clone(cartridge), drive),
            (None, Some(drive)) => BootMedia::DiskDrive(drive),
            (None, None) => unreachable!("a session boots a cartridge or a 64DD IPL"),
        }
    }

    /// Canonical SHA-256 of the cartridge, independent of the dump's byte
    /// order, also with a 64DD attached. A console booted from a 64DD with no
    /// cartridge reports its disk's SHA-256, or its IPL's with no disk: the
    /// session's identity for snapshots and per-game settings.
    pub fn cartridge_sha256(&self) -> [u8; 32] {
        match self.media() {
            BootMedia::Cartridge(cartridge, _) => cartridge.sha256(),
            BootMedia::DiskDrive(DriveMedia {
                disk: Some(disk), ..
            }) => disk.sha256(),
            BootMedia::DiskDrive(DriveMedia { ipl, disk: None }) => ipl.sha256(),
        }
    }

    /// Hold `input` on controller port 1, leave ports 2–4 empty, and run to
    /// the next VI field start. Emptying a port unplugs its controller, so a
    /// caller that alternates this with [`Self::run_field_with_controllers`]
    /// power-cycles, each time, the Paks of the ports that call connects:
    /// they report insertion again, and a Rumble Pak's motor stops.
    ///
    /// Exceptions the guest handles and RDP submissions are serviced inside the
    /// request; any other stop halts the session.
    pub fn run_field(&mut self, input: ControllerState) -> CartridgeField {
        self.run_field_with_controllers(input, [None; 3])
    }

    /// Hold `input` on controller port 1 and `others` on ports 2–4, where
    /// `None` is an empty port, and run to the next VI field start as
    /// [`Self::run_field`] does. A controller plugged into an empty port
    /// starts with a centered origin; one that stays keeps its origin. A
    /// controller plugged in under a guest frame that sends its port a
    /// command a controller does not accept can halt the session, as
    /// `Machine::set_extra_controller` describes.
    pub fn run_field_with_controllers(
        &mut self,
        input: ControllerState,
        others: [Option<ControllerState>; 3],
    ) -> CartridgeField {
        self.run_field_with_ports([Some(input), others[0], others[1], others[2]])
    }

    /// Run a field with explicit occupancy on all four cartridge ports.
    /// Paks stay with their logical ports through a disconnect.
    pub fn run_field_with_ports(&mut self, ports: [Option<ControllerState>; 4]) -> CartridgeField {
        self.run_field_observing_exceptions(ports, None)
    }

    /// Like [Self::run_field_with_ports], optionally reporting each synchronous
    /// CPU exception after delivery, before executing the guest handler.
    pub fn run_field_observing_exceptions(
        &mut self,
        ports: [Option<ControllerState>; 4],
        mut observe: Option<&mut dyn FnMut(ExceptionRegisters)>,
    ) -> CartridgeField {
        if let Some(halt) = &self.halted {
            return CartridgeField::Halted(halt.clone());
        }
        // Every request ends at a finished tick, where input is accepted.
        if let Some(port) = self.machine.voice_unit_port() {
            assert!(
                ports[port].is_none(),
                "controller input for port {}, which holds the Voice Recognition Unit",
                port + 1
            );
        }
        if let Some(port) = self.machine.mouse_port() {
            assert!(
                ports[port].is_none(),
                "controller input for port {}, which holds the mouse",
                port + 1
            );
        }
        for (port, input) in ports.into_iter().enumerate() {
            assert!(self.machine.set_cartridge_controller(port, input));
        }
        let mut remaining = CARTRIDGE_FIELD_BUDGET;
        // Compare repeated exception deliveries only when neither
        // retirement nor guest time has advanced.
        let mut retired_since_delivery = false;
        let mut unretired_at = None;
        let mut stalled_at = None;
        let mut carried = 0;
        #[cfg(feature = "rdp")]
        let mut rendered = false;
        #[cfg(feature = "rdp")]
        let defer = self.discard_draws || self.renderer.as_ref().is_some_and(Renderer::defers);
        #[cfg(feature = "rdp")]
        self.machine.set_rdp_deferral(defer);
        #[cfg(feature = "native-rsp")]
        self.machine.set_native_rsp(self.native_rsp);
        #[cfg(feature = "compiled-cpu")]
        self.machine.set_cpu_compilation(match self.engine {
            pinch64_core::Engine::Fast => self.cpu_compilation,
            // It needs no compiler and no memory for its code.
            pinch64_core::Engine::Exact => pinch64_core::CpuCompilation::Off,
        });
        self.machine.set_engine(self.engine);
        self.machine.set_wider_view(self.wider_view);
        self.machine.set_flat_shape(self.flat_shape);
        loop {
            let report = self
                .machine
                .run_to_field(remaining - carried)
                .expect("the cartridge profile has a VI");
            let retired = report.retired + std::mem::take(&mut carried);
            remaining = remaining.saturating_sub(retired);
            if retired > 0 {
                retired_since_delivery = true;
                unretired_at = None;
                stalled_at = None;
            }
            match report.exit {
                ExecutionExit::EventDue { .. } => return self.present(),
                // The guest's own exception handler runs next.
                ExecutionExit::InterruptDelivered
                | ExecutionExit::AddressErrorDelivered { .. }
                | ExecutionExit::WatchpointDelivered { .. }
                | ExecutionExit::ArithmeticOverflowDelivered
                | ExecutionExit::Cop0UnusableDelivered
                | ExecutionExit::Cop1UnusableDelivered
                | ExecutionExit::Cop2UnusableDelivered
                | ExecutionExit::FloatingPointExceptionDelivered
                | ExecutionExit::SoftwareExceptionDelivered { .. }
                | ExecutionExit::ReservedInstructionDelivered { .. }
                | ExecutionExit::TlbFaultDelivered { .. } => {
                    if !matches!(report.exit, ExecutionExit::InterruptDelivered)
                        && let Some(observer) = &mut observe
                    {
                        observer(
                            self.machine
                                .exception_registers()
                                .expect("cartridge has CP0"),
                        );
                    }
                    if std::mem::take(&mut retired_since_delivery) {
                        continue;
                    }
                    // A delivery without intervening retirement still costs
                    // a slot. Host publication can split execution without
                    // changing the next guest delivery's charge.
                    remaining = remaining.saturating_sub(1);
                    // An interrupt at the start of a request, or a fault on a
                    // handler's first instruction, is ordinary. Only from the
                    // second in a row is the state compared: an unchanged
                    // state at unchanged time repeats forever.
                    let now = self.machine.observe_cpu().time;
                    if unretired_at.replace(now) == Some(now) {
                        let digest = self.machine.state_digest();
                        if stalled_at == Some(digest) {
                            #[cfg(feature = "rdp")]
                            if let Err(halted) = self.publish_deferred() {
                                return halted;
                            }
                            return self.halt(Halt::Stalled(report.exit));
                        }
                        stalled_at = Some(digest);
                    } else {
                        stalled_at = None;
                    }
                }
                ExecutionExit::BudgetExhausted => {
                    #[cfg(feature = "rdp")]
                    match self.publish_deferred() {
                        Ok(published) => rendered |= published,
                        Err(halted) => return halted,
                    }
                    #[cfg(feature = "rdp")]
                    if rendered
                        && let Some(renderer) = &mut self.renderer
                        && let Err(error) = renderer.rotate_frame_context()
                    {
                        return self.halt(Halt::Render(error));
                    }
                    return CartridgeField::NoField;
                }
                #[cfg(feature = "rdp")]
                ExecutionExit::RdpOutputPending if self.discard_draws => {
                    if let Err(halted) = self.discard_pending() {
                        return halted;
                    }
                }
                #[cfg(feature = "rdp")]
                ExecutionExit::RdpOutputPending => {
                    let renderer = self
                        .renderer
                        .as_mut()
                        .expect("only an attached renderer selects host RDP output");
                    let progress =
                        match renderer.complete(&mut self.machine, (!defer).then_some(remaining)) {
                            Ok(progress) => progress,
                            Err(error) => return self.halt(Halt::Render(error)),
                        };
                    rendered = true;
                    if progress.joined {
                        remaining = remaining.saturating_sub(progress.retired);
                        if progress.retired > 0 {
                            retired_since_delivery = true;
                            unretired_at = None;
                            stalled_at = None;
                        }
                    } else {
                        // Include these retirements in the next ordinary run's
                        // report and avoid charging a split exit twice.
                        carried = progress.retired;
                    }
                }
                exit => {
                    #[cfg(feature = "rdp")]
                    if let Err(halted) = self.publish_deferred() {
                        return halted;
                    }
                    return self.halt(Halt::Machine(exit));
                }
            }
        }
    }

    /// Wait until the machine's RDRAM holds everything drawn so far. Only
    /// needed after a request with [`Self::set_pending_pictures`] or on a
    /// frontend's device, before the host looks at the machine's RDRAM or
    /// digest. [`Self::snapshot`] and
    /// [`Self::apply_cheats`] do it themselves.
    /// If the renderer fails, the session halts.
    #[cfg(feature = "rdp")]
    pub fn finish_drawing(&mut self) {
        // The halt is recorded.
        let _ = self.publish_deferred();
    }

    /// Publish RDP output the machine deferred, before the host observes the
    /// machine or the request ends. Returns whether there was any.
    #[cfg(feature = "rdp")]
    fn publish_deferred(&mut self) -> Result<bool, CartridgeField> {
        // A renderer that failed or is gone draws no more.
        if matches!(self.halted, Some(Halt::Render(_))) {
            return Ok(false);
        }
        if !self.machine.publish_rdp_output() {
            return Ok(false);
        }
        if self.discard_draws {
            return self.discard_pending().map(|()| true);
        }
        let renderer = self
            .renderer
            .as_mut()
            .expect("only an attached renderer defers RDP output");
        match renderer.complete(&mut self.machine, None) {
            Ok(_) => Ok(true),
            Err(error) => Err(self.halt(Halt::Render(error))),
        }
    }

    /// Complete the pending submission as if it had drawn nothing.
    #[cfg(feature = "rdp")]
    fn discard_pending(&mut self) -> Result<(), CartridgeField> {
        let capture = self
            .machine
            .take_rdp_commands()
            .expect("only a profile with a DPC submits RDP output");
        if capture.incomplete {
            return Err(self.halt(Halt::Render(RenderError::IncompleteCapture)));
        }
        self.machine
            .complete_rdp(&[])
            .expect("the submission is pending");
        Ok(())
    }

    fn present(&mut self) -> CartridgeField {
        #[cfg(feature = "rdp")]
        if self.pictures
            && !self.discard_draws
            && let Some(renderer) = self.renderer.as_mut()
            && renderer.sends_fields()
        {
            // The renderer draws what is left while the guest goes on.
            if let Err(error) = renderer.publish_sent(&mut self.machine) {
                return self.halt(Halt::Render(error));
            }
        } else if let Err(halted) = self.publish_deferred() {
            return halted;
        }
        #[cfg(feature = "rdp")]
        if let Some(renderer) = self.renderer.as_mut()
            && let Err(error) = renderer.scan_out(&mut self.machine, self.pictures)
        {
            return self.halt(Halt::Render(error));
        }
        if self.flat_shape {
            self.machine.note_scanout();
        }
        CartridgeField::Field
    }

    fn halt(&mut self, halt: Halt) -> CartridgeField {
        self.halted = Some(halt.clone());
        CartridgeField::Halted(halt)
    }

    /// Drain the guest PCM produced so far, oldest first: one batch per
    /// contiguous AI rate, so a game that changes its rate within a field
    /// yields two. Empty when the guest produced none. Guest state is
    /// unchanged.
    pub fn take_audio(&mut self) -> Vec<AudioBatch> {
        std::iter::from_fn(|| self.machine.take_audio()).collect()
    }

    /// Drain the IS-Viewer text sent so far. Empty without the board.
    pub fn take_is_viewer_output(&mut self) -> IsViewerOutput {
        self.machine.take_is_viewer_output()
    }

    /// Drain the USB packets sent through the SummerCart64 board so far,
    /// including ones sent before a reset. Empty without the board.
    pub fn take_sc64_usb_output(&mut self) -> pinch64_core::Sc64UsbOutput {
        self.machine.take_sc64_usb_output()
    }

    /// Attach a SummerCart64 board with `card`, or an empty SD slot, before
    /// the first field; a session takes one board. The board and the card's
    /// written sectors stay across resets. Snapshots name the card by its
    /// image digest, so they restore only into a session with a board and the
    /// same card image ([`RestoreError::OtherHardware`] otherwise; an encoded
    /// state with another card does not decode).
    pub fn attach_sd_card(&mut self, card: Option<SdCardImage>) -> Result<(), Sc64AttachError> {
        self.machine.attach_sc64(card)
    }

    /// The console hardware chosen at boot.
    pub fn hardware(&self) -> LaunchHardware {
        self.hardware
    }

    /// Committed bytes of the cartridge's save board, for the adapter to store.
    /// `None` when the image declares no supported save.
    pub fn save(&self) -> Option<&[u8]> {
        self.machine.cartridge_save_bytes()
    }

    /// Committed bytes of the Controller Pak in port 1, for the adapter to
    /// store. `None` when the session has none.
    pub fn controller_pak(&self) -> Option<&[u8; CONTROLLER_PAK_BYTES]> {
        self.machine.cartridge_controller_pak()
    }

    /// Whether port 1's Rumble Pak motor runs, or `None` without a Rumble Pak.
    /// The guest sets it; an adapter mirrors it to the player's device and
    /// stops that device itself when play pauses or the session ends.
    pub fn rumble(&self) -> Option<bool> {
        self.machine.cartridge_rumble_motor()
    }

    /// The Transfer Pak in port 1, as [`Self::extra_transfer_pak`] reports
    /// one in ports 2–4.
    pub fn transfer_pak(&self) -> Option<Option<&GameBoyCartridge>> {
        self.machine.cartridge_transfer_pak()
    }

    /// Count connected Joybus polls from here until the next reset of
    /// this observation. Read replies with [`Machine::cartridge_polls`].
    pub fn begin_controller_polls(&mut self) {
        self.machine.begin_cartridge_polls();
    }

    /// Record the words of address-independent RSP plans compiled from here.
    #[cfg(feature = "native-rsp")]
    pub fn record_rsp_spans(&mut self) {
        self.machine.record_rsp_spans();
    }

    /// Compile RSP plans for these block word sequences before they are needed.
    #[cfg(feature = "native-rsp")]
    pub fn prepare_rsp_spans(&mut self, spans: impl IntoIterator<Item = Box<[u32]>>) {
        self.machine.prepare_rsp_spans(spans);
    }

    /// See [`Machine::compile_rsp_in_place`]. Holds until the next reset.
    #[cfg(feature = "native-rsp")]
    pub fn compile_rsp_in_place(&mut self) {
        self.machine.compile_rsp_in_place();
    }

    /// See [`Machine::finish_rsp_compilations`].
    #[cfg(feature = "native-rsp")]
    pub fn finish_rsp_compilations(&mut self) {
        self.machine.finish_rsp_compilations();
    }

    /// Track successful RSP issues across subsequent requests and restores.
    #[cfg(feature = "native-rsp")]
    pub fn enable_rsp_issue_stats(&mut self) {
        self.machine.enable_rsp_issue_stats();
    }

    /// Compare backing RAM at AI submission with samples read during play.
    pub fn enable_ai_activity(&mut self) {
        self.machine.enable_ai_activity();
    }

    /// Drain cartridge AI observations for the previous interval.
    pub fn take_ai_activity(&mut self) -> Option<pinch64_core::AiActivity> {
        self.machine.take_ai_activity()
    }

    /// Record fetched code lines and cartridge loads from now on.
    pub fn enable_code_record(&mut self) {
        self.machine.enable_code_record();
    }

    /// Record as [`Self::enable_code_record`] does, and also name the CPU
    /// store behind each fetched word. Execution stays on the stepped path.
    pub fn enable_code_store_record(&mut self) {
        self.machine.enable_code_store_record();
    }

    /// Also capture execution in `range` of low 32-bit PCs for
    /// [`Self::replay_code_capture`] (see `pinch64_core::CodeReplay`).
    pub fn enable_code_capture(&mut self, range: std::ops::Range<u32>) {
        self.machine.enable_code_capture(range);
    }

    /// Replay the capture from [`Self::enable_code_capture`] on a bare
    /// machine. Call it before draining the code record.
    pub fn replay_code_capture(&self) -> Option<pinch64_core::CodeReplay> {
        self.machine.replay_code_capture()
    }

    /// Drain the code record started by [`Self::enable_code_record`] or
    /// [`Self::enable_code_store_record`].
    pub fn take_code_record(&mut self) -> Option<pinch64_core::CodeRecord> {
        self.machine.take_code_record()
    }

    /// Count each retirement by PC and word, and the targets of calls,
    /// from now on (see `pinch64_core::RetireRecord`). Idle laps that the
    /// machine passes at once are counted apart. Other code stays on the
    /// stepped path until the record is taken.
    pub fn enable_retire_record(&mut self) {
        self.machine.enable_retire_record();
    }

    /// Stop the count started by [`Self::enable_retire_record`] and return it.
    pub fn take_retire_record(&mut self) -> Option<pinch64_core::RetireRecord> {
        self.machine.take_retire_record()
    }

    pub fn machine(&self) -> &Machine {
        &self.machine
    }

    /// Whether the cartridge's boot code has refused the game. A retail IPL3
    /// compares the game's first MiB with the checksum in its header, from
    /// its own copy at the bottom of RDRAM. When they differ, it branches to
    /// itself with `bal`, before the game's first instruction. Meaningful
    /// only until the first VI field.
    pub fn boot_refused(&self) -> bool {
        const HALT: u32 = 0x0411_ffff; // bgezal zero, .
        const BOOT_CODE: std::ops::Range<u32> = 0..0x400;
        let cpu = self.machine.observe_cpu();
        let branch = cpu.delay_slot.map_or(cpu.pc, |slot| slot.branch_pc);
        // KSEG0 and KSEG1 both map the bottom of RDRAM directly.
        let pc = branch.0 as u32;
        let address = pc & 0x1fff_ffff;
        (0x8000_0000..0xc000_0000).contains(&pc)
            && BOOT_CODE.contains(&address)
            && self
                .machine
                .observe_word(pinch64_core::PhysicalAddress(address))
                == Some(HALT)
    }

    /// The cartridge's Joybus clock now, or `None` without one.
    pub fn cartridge_clock(&self) -> Option<CartridgeClock> {
        self.machine.cartridge_clock()
    }

    /// Replace the cartridge clock's state, for example with one that
    /// [`cartridge_clock::mount`](crate::cartridge_clock::mount) read
    /// before the first field. Returns `false`, changing nothing, as
    /// [`Machine::set_cartridge_clock`] does.
    pub fn set_cartridge_clock(&mut self, state: CartridgeClock) -> bool {
        self.machine.set_cartridge_clock(state)
    }

    /// The cartridge clock file now, written at Unix time `written_at`, or
    /// `None` without a clock.
    pub fn cartridge_clock_file(
        &self,
        written_at: u64,
    ) -> Option<[u8; crate::cartridge_clock::CLOCK_FILE_BYTES]> {
        self.cartridge_clock()
            .map(|clock| crate::cartridge_clock::file(&clock, written_at))
    }

    /// The current session halt, if requests cannot advance the guest.
    pub fn halted(&self) -> Option<&Halt> {
        self.halted.as_ref()
    }

    /// Whether a renderer is attached, including one being rebuilt after a
    /// failed restore or a detach.
    pub fn renderer_attached(&self) -> bool {
        #[cfg(feature = "rdp")]
        {
            self.renderer.is_some() || self.renderer_recovery.is_some()
        }
        #[cfg(not(feature = "rdp"))]
        {
            false
        }
    }

    /// In-memory state for this session. `None` while RDP output is pending,
    /// after a render halt, or if the renderer cannot supply its continuation.
    /// Finishes the drawing of a field first, as [`Self::finish_drawing`] does.
    /// While the renderer is detached, the continuation kept for its rebuild
    /// stands in for it.
    pub fn snapshot(&mut self) -> Option<CartridgeSnapshot> {
        let header = self.snapshot_header()?;
        Some(CartridgeSnapshot {
            cartridge_sha256: self.cartridge_sha256(),
            header,
            machine: self.machine.snapshot(),
        })
    }

    /// Encode the current checkpoint as two consecutive chunks for a caller
    /// with its own destination buffer. Together they match
    /// [`CartridgeSnapshot::to_bytes`] for the same checkpoint. Refuses at
    /// the same boundaries as [`Self::snapshot`].
    pub fn encoded_snapshot_parts(&mut self) -> Option<(Vec<u8>, Vec<u8>)> {
        let header = self.snapshot_header()?;
        let machine = self.machine.snapshot_bytes();
        Some((header.encode(&machine), machine))
    }

    fn snapshot_header(&mut self) -> Option<SnapshotHeader> {
        #[cfg(feature = "rdp")]
        if self.machine.rdp_output_sent() {
            self.finish_drawing();
        }
        if self.machine.rdp_output_pending() || self.machine.rdp_output_deferred() {
            return None;
        }
        #[cfg(feature = "rdp")]
        if self.discard_draws || matches!(self.halted, Some(Halt::Render(_))) {
            // No renderer can supply a confirmed continuation.
            return None;
        }
        #[cfg(feature = "rdp")]
        let renderer = match (&self.renderer, &self.renderer_recovery) {
            (Some(renderer), _) => Some(renderer.rdp().continuation().ok()?),
            // A cold boot while detached rebuilds a fresh renderer.
            (None, Some(recovery)) => Some(
                recovery
                    .continuation
                    .or_else(|| recovery.cold.then(Continuation::default))?,
            ),
            (None, None) => None,
        };
        Some(SnapshotHeader {
            hardware: self.hardware,
            cheats: self.cheats.as_ref().map(Cheats::sha256),
            cheats_started: self.cheats_started,
            #[cfg(feature = "rdp")]
            renderer,
        })
    }

    /// Restore a [`Self::snapshot`] of a session of the same cartridge and
    /// launch hardware, Pak types and Game Boy ROMs, clearing a halt.
    /// Adapters must also check their own storage bindings before restore.
    /// An attached renderer is rebuilt from the machine's RDP state and
    /// the saved continuation. The rebuilt
    /// renderer produces its next frame at the next field start. On failure
    /// the current machine, media and last frame are retained. If the
    /// current renderer also cannot be rebuilt, guest execution halts.
    pub fn restore(&mut self, snapshot: &CartridgeSnapshot) -> Result<(), RestoreError> {
        self.restore_recorded(snapshot, None)
    }

    /// Restore a player checkpoint. Only an Auto-owned, media-free device
    /// may differ from the live session. Check the actual snapshot against
    /// the requested alternative before touching the live machine.
    pub fn restore_recorded(
        &mut self,
        snapshot: &CartridgeSnapshot,
        change: Option<(usize, crate::SpecialDevice)>,
    ) -> Result<(), RestoreError> {
        self.prepare_restore(snapshot, change)?;
        self.machine.restore(&snapshot.machine);
        self.cheats_started = snapshot.header.cheats_started;
        Ok(())
    }

    /// Apply the same checks and recovery as [`Self::restore`], consuming a
    /// one-use checkpoint so its RAM can become the machine's RAM directly.
    pub fn restore_owned(&mut self, snapshot: CartridgeSnapshot) -> Result<(), RestoreError> {
        self.prepare_restore(&snapshot, None)?;
        self.cheats_started = snapshot.header.cheats_started;
        self.machine.restore_owned(snapshot.machine);
        Ok(())
    }

    // Reconstruct only the proposed hardware, using the shared cartridge
    // and copies of the existing accessories. No renderer or writable files.
    fn matches_alternate(
        &self,
        snapshot: &CartridgeSnapshot,
        port: usize,
        device: crate::SpecialDevice,
    ) -> bool {
        use crate::SpecialDevice::*;
        let mut first = self.pak_copy();
        let extras = self.extra_copies();
        let mut voice = self.machine.voice_unit_port();
        let mut mouse = self.machine.mouse_port();
        let toggle = |current: Option<usize>| match current {
            Some(p) if p == port => Some(None),
            None => Some(Some(port)),
            _ => None,
        };
        match device {
            EmptyTransfer if port == 0 && mouse != Some(0) => {
                first = match first {
                    None => Some(Accessory::TransferPak(None)),
                    Some(Accessory::TransferPak(None)) => None,
                    _ => return false,
                }
            }
            RequiredVoice | OptionalMouse
                if (1..4).contains(&port) && extras[port - 1].is_none() =>
            {
                let slot = if device == RequiredVoice {
                    &mut voice
                } else {
                    &mut mouse
                };
                let Some(next) = toggle(*slot) else {
                    return false;
                };
                *slot = next;
            }
            _ => return false,
        }
        let Ok(mut probe) = Self::start(self.media(), None, self.hardware, first, Boot::Any) else {
            return false;
        };
        for (index, pak) in (1..).zip(extras) {
            if pak.is_some() && !probe.set_extra_pak(index, pak.map(Into::into)) {
                return false;
            }
        }
        voice.is_none_or(|p| probe.attach_voice_unit(p))
            && mouse.is_none_or(|p| probe.attach_mouse(p))
            && snapshot.machine.matches_cartridge_paks(&probe)
    }

    // Finish all fallible work, including replacing the renderer. On success
    // the caller must immediately install the corresponding machine state.
    fn prepare_restore(
        &mut self,
        snapshot: &CartridgeSnapshot,
        change: Option<(usize, crate::SpecialDevice)>,
    ) -> Result<(), RestoreError> {
        #[cfg(feature = "rdp")]
        let device = self.render_device.clone();
        #[cfg(feature = "rdp")]
        let scale = self.render_scale;
        // Detached, there is nothing to rebuild on: refuse before retiring
        // anything, so the session and its recovery stay as they are.
        // Name another identity before a wait that would not help.
        snapshot.check_cheats(self)?;
        #[cfg(feature = "rdp")]
        if snapshot.rendered() && device.is_none() {
            return Err(RestoreError::NoRenderDevice);
        }
        self.prepare_restore_with(
            snapshot,
            change,
            #[cfg(feature = "rdp")]
            |retired, bytes, state, continuation| {
                let device = device.as_ref().ok_or(RenderError::Detached)?;
                Renderer::rebuild_after(retired, device, bytes, scale, state, continuation)
            },
        )
    }

    pub(crate) fn prepare_restore_with(
        &mut self,
        snapshot: &CartridgeSnapshot,
        change: Option<(usize, crate::SpecialDevice)>,
        #[cfg(feature = "rdp")] mut rebuild: impl FnMut(
            Option<Renderer>,
            usize,
            RdpStateRecord<'_>,
            Continuation,
        ) -> Result<Renderer, RenderError>,
    ) -> Result<(), RestoreError> {
        if snapshot.cartridge_sha256 != self.cartridge_sha256() {
            return Err(RestoreError::OtherCartridge);
        }
        // The SummerCart64 board and its card image are launch media too,
        // as are a 64DD beside the cartridge, its IPL and its disk.
        if snapshot.header.hardware != self.hardware
            || !snapshot.machine.matches_sd_card(&self.machine)
            || !snapshot.machine.matches_disk_drive(&self.machine)
        {
            return Err(RestoreError::OtherHardware);
        }
        let matches = match change {
            Some((port, device)) => self.matches_alternate(snapshot, port, device),
            None => snapshot.machine.matches_cartridge_paks(&self.machine),
        };
        if !matches {
            return Err(RestoreError::OtherAccessories);
        }
        snapshot.check_cheats(self)?;
        #[cfg(feature = "rdp")]
        if self.discard_draws {
            return Err(RestoreError::OtherRenderer);
        }
        if snapshot.rendered() != self.renderer_attached() {
            return Err(RestoreError::OtherRenderer);
        }
        #[cfg(feature = "rdp")]
        if let Some(continuation) = snapshot.header.renderer {
            let state = snapshot
                .machine
                .rdp_state()
                .ok_or(RestoreError::State(SnapshotError::InvalidState))?;
            // The current machine goes on with another renderer if this fails.
            self.finish_drawing();
            let retired = self.retire_renderer()?;
            match rebuild(retired, self.renderer_rdram_bytes(), state, continuation) {
                Ok(renderer) => {
                    self.install_renderer(renderer);
                    self.renderer_recovery = None;
                }
                Err(error) => {
                    let recovery_error = self
                        .recover_renderer_with(|bytes, state, continuation| {
                            rebuild(None, bytes, state, continuation)
                        })
                        .err();
                    if self.renderer.is_none() {
                        self.halted = Some(Halt::Render(
                            recovery_error.as_ref().unwrap_or(&error).clone(),
                        ));
                    }
                    return Err(RestoreError::Renderer {
                        error,
                        recovery_error,
                    });
                }
            }
        }
        self.halted = None;
        Ok(())
    }
}

#[cfg(feature = "rdp")]
impl CartridgeSession {
    fn renderer_rdram_bytes(&self) -> usize {
        if self.hardware.expansion_pak {
            pinch64_rdp::RDRAM_EXPANDED_BYTES
        } else {
            pinch64_rdp::RDRAM_BASE_BYTES
        }
    }

    fn retire_renderer(&mut self) -> Result<Option<Renderer>, RestoreError> {
        let Some(renderer) = self.renderer.as_ref() else {
            return Ok(None);
        };
        let continuation =
            if self.machine.rdp_output_pending() || matches!(self.halted, Some(Halt::Render(_))) {
                // The old renderer cannot supply confirmed state to rebuild.
                None
            } else {
                Some(renderer.rdp().continuation().map_err(|error| {
                    RestoreError::RendererContinuation(RenderError::Renderer(error))
                })?)
            };
        let frame = self.renderer.as_mut().and_then(Renderer::take_frame);
        self.renderer_recovery = Some(RendererRecovery {
            continuation,
            frame,
            halt: self.halted.take(),
            cold: false,
        });
        // A healthy renderer keeps its device, and its compiled pipelines,
        // for a restore's rebuild (a detach drops it). On a frontend's device
        // the rebuild also keeps the images the frontend may still draw.
        if continuation.is_some() {
            return Ok(self.renderer.take());
        }
        self.discard_renderer();
        Ok(None)
    }

    /// Retire every old command and destroy the instance before a new
    /// instance can replace the Vulkan loader's dispatch functions. A
    /// frontend's device has no such instance, and the frontend may still
    /// draw the renderer's delivered image, so that renderer waits for the
    /// next request instead.
    fn discard_renderer(&mut self) {
        let renderer = self.renderer.take();
        if self
            .render_device
            .as_ref()
            .is_none_or(RdpDevice::is_frontend)
        {
            // Keep the renderer whose image the frontend received last.
            if renderer.as_ref().is_some_and(Renderer::delivered) || self.retired_renderer.is_none()
            {
                self.retired_renderer = renderer;
            }
        } else {
            drop(renderer);
        }
    }

    /// A frontend replaced its device without warning. Even destroying
    /// these renderers could wait on a dead queue. Leak only those resources
    /// and stop the guest: pending output cannot safely be recovered.
    /// Reattach to select a new device, then cold reset to restart.
    pub fn abandon_frontend_renderer(&mut self) {
        if !self
            .render_device
            .as_ref()
            .is_some_and(RdpDevice::is_frontend)
        {
            return;
        }
        self.render_device = None;
        for renderer in [self.renderer.take(), self.retired_renderer.take()]
            .into_iter()
            .flatten()
        {
            renderer.abandon();
        }
        self.renderer_recovery = Some(RendererRecovery::default());
        self.halted = Some(Halt::Render(RenderError::Detached));
    }

    /// Stop rendering on the attached renderer's device, as before losing a
    /// frontend's Vulkan context. Deferred output is published first, and
    /// the renderer is destroyed with every replaced one. Returns whether
    /// [`Self::reattach_renderer`] can rebuild it; otherwise the session
    /// halts and needs a reset. Requests must not run until reattached.
    pub fn detach_renderer(&mut self) -> bool {
        if self.renderer.is_some() {
            // A failed publication halts the session, and then the renderer
            // keeps no continuation.
            let _ = self.publish_deferred();
            if self.retire_renderer().is_err() {
                self.renderer_recovery = Some(RendererRecovery {
                    halt: self.halted.take(),
                    ..RendererRecovery::default()
                });
            }
        }
        drop(self.renderer.take());
        drop(self.retired_renderer.take());
        // Nothing may keep the old device's context alive past its frontend.
        self.render_device = None;
        let rebuildable = self.renderer_recovery_pending();
        if !rebuildable && let Some(recovery) = self.renderer_recovery.as_mut() {
            let halt = recovery.halt.take();
            self.halted = self
                .halted
                .take()
                .or(halt)
                .or(Some(Halt::Render(RenderError::Detached)));
        }
        rebuildable
    }

    /// Rebuild a renderer detached by [`Self::detach_renderer`] on `device`,
    /// from the machine's RDP state and the detached renderer's
    /// continuation. Later replacements also run on `device`. The rebuilt
    /// renderer produces its next frame or image at the next field start.
    pub fn reattach_renderer(&mut self, device: RdpDevice) -> Result<bool, RenderError> {
        let target = device.clone();
        let scale = self.render_scale;
        self.reattach_renderer_with(device, |bytes, rebuild| match rebuild {
            None => Renderer::on_device_with_rdram_bytes(target.clone(), bytes, scale)
                .map_err(RenderError::Renderer),
            Some((state, continuation)) => {
                Renderer::rebuild(&target, bytes, scale, state, continuation)
            }
        })
    }

    /// As [`Self::reattach_renderer`], creating the renderer with `create`:
    /// fresh after a reset while detached, otherwise rebuilt from the
    /// machine's RDP state and continuation. A failure halts the session,
    /// which a later reattachment or reset retries.
    fn reattach_renderer_with(
        &mut self,
        device: RdpDevice,
        mut create: impl FnMut(
            usize,
            Option<(RdpStateRecord<'_>, Continuation)>,
        ) -> Result<Renderer, RenderError>,
    ) -> Result<bool, RenderError> {
        if self.renderer.is_some() {
            return Ok(false);
        }
        self.render_device = Some(device);
        let result = if self
            .renderer_recovery
            .as_ref()
            .is_some_and(|recovery| recovery.cold)
        {
            // A reset while detached: the cold-booted machine has not run.
            create(self.renderer_rdram_bytes(), None).map(|renderer| {
                let recovery = self.renderer_recovery.take().expect("cold recovery");
                self.install_renderer(renderer);
                self.halted = recovery.halt;
                true
            })
        } else {
            self.recover_renderer_with(|bytes, state, continuation| {
                create(bytes, Some((state, continuation)))
            })
        };
        if let Err(error) = &result {
            // The machine still selects host RDP output, so it must not run
            // without a renderer.
            self.halted = Some(Halt::Render(error.clone()));
        }
        result
    }

    /// The device renderers are created on, if any; none while detached.
    pub fn rendering_device(&self) -> Option<&RdpDevice> {
        self.render_device.as_ref()
    }

    /// The latest field start's image on a frontend's device, if not yet
    /// delivered.
    pub fn undelivered_image(&self) -> Option<ScanoutImage> {
        self.renderer.as_ref()?.undelivered_image()
    }

    #[cfg(test)]
    pub(crate) fn renderer(&self) -> Option<&Renderer> {
        self.renderer.as_ref()
    }

    /// Hand the latest field start's image to the frontend. It stays valid,
    /// for the frontend to draw again, until the next delivery or a detach,
    /// or until a failed restore: an adapter that may draw it after one
    /// keeps it with [`Self::retain_delivered_image`].
    /// Delivery releases a renderer this one replaced, with its last image.
    pub fn deliver_image(&mut self) -> Option<ScanoutImage> {
        let image = self.renderer.as_mut()?.deliver_image()?;
        drop(self.retired_renderer.take());
        Some(image)
    }

    /// Keep the active renderer's last delivery alive across subsequent
    /// deliveries and renderer replacement, for a deferred frontend.
    pub fn retain_delivered_image(&self) -> Option<pinch64_rdp::RetainedImage> {
        self.renderer.as_ref()?.rdp().retain_delivered_image()
    }

    /// Retry restoration of the renderer for the current game after a failed
    /// snapshot load. Returns whether the renderer was recovered. This does
    /// not load a snapshot, change guest time, or clear a previous guest halt.
    pub fn recover_renderer(&mut self) -> Result<bool, RenderError> {
        let Some(device) = self.render_device.clone() else {
            return Ok(false);
        };
        let scale = self.render_scale;
        self.recover_renderer_with(|bytes, state, continuation| {
            Renderer::rebuild(&device, bytes, scale, state, continuation)
        })
    }

    /// Start fresh draw counts on the attached renderer. Enable again
    /// after a snapshot restore, which builds a new renderer.
    pub fn enable_rdp_draws(&mut self) {
        if let Some(renderer) = &mut self.renderer {
            renderer.enable_draw_counts();
        }
    }

    /// Drain successful command submissions since enabling counts or the
    /// previous drain. Returns None without a live counting renderer.
    pub fn take_rdp_draws(&mut self) -> Option<crate::RdpDraws> {
        self.renderer.as_mut()?.take_draw_counts()
    }

    /// The device attached to the live renderer. A retained recovery frame
    /// does not imply an attached device while a renderer rebuild is pending.
    pub fn renderer_device(&self) -> Option<&pinch64_rdp::DeviceInfo> {
        self.renderer
            .as_ref()
            .map(|renderer| renderer.rdp().device())
    }

    /// The rendering scale of the live renderer.
    pub fn render_scale(&self) -> Option<pinch64_rdp::RenderScale> {
        self.renderer
            .as_ref()
            .map(|renderer| renderer.rdp().scale())
    }

    /// Whether the live renderer adds the VI's gamma dither noise
    /// ([`Renderer::set_vi_gamma_dither`]).
    pub fn vi_gamma_dither(&self) -> Option<bool> {
        self.renderer
            .as_ref()
            .map(|renderer| renderer.rdp().vi_gamma_dither())
    }

    /// Whether a failed snapshot load is waiting for an explicit renderer retry.
    pub fn renderer_recovery_pending(&self) -> bool {
        self.renderer_recovery
            .as_ref()
            .is_some_and(|recovery| recovery.continuation.is_some() || recovery.cold)
    }

    fn recover_renderer_with(
        &mut self,
        mut rebuild: impl FnMut(
            usize,
            RdpStateRecord<'_>,
            Continuation,
        ) -> Result<Renderer, RenderError>,
    ) -> Result<bool, RenderError> {
        let Some(continuation) = self
            .renderer_recovery
            .as_ref()
            .and_then(|recovery| recovery.continuation)
        else {
            return Ok(false);
        };
        let state = self
            .machine
            .rdp_state()
            .expect("recovery retains a finished machine");
        let mut renderer = rebuild(self.renderer_rdram_bytes(), state, continuation)?;
        let recovery = self.renderer_recovery.take().expect("renderer recovery");
        renderer.retain_frame(recovery.frame);
        self.install_renderer(renderer);
        self.halted = recovery.halt;
        Ok(true)
    }

    /// Attach a renderer before the guest first uses the RDP. Submissions then
    /// wait for its RDRAM effects, and each field start is scanned out. Returns
    /// `false`, dropping the renderer, if one is attached, the RDP is in use, or
    /// its RDRAM size does not match the session's Expansion Pak choice.
    pub fn attach_renderer(&mut self, mut renderer: Renderer) -> bool {
        if self.renderer_attached()
            || self.discard_draws
            || renderer.rdram_bytes() != self.renderer_rdram_bytes()
            || !self.machine.set_rdp_output(pinch64_core::RdpOutput::Host)
        {
            return false;
        }
        self.render_device = Some(renderer.device().clone());
        self.render_scale = renderer.rdp().scale();
        self.vi_gamma_dither = renderer.rdp().vi_gamma_dither();
        renderer.set_pending_pictures(self.pending_pictures);
        if self.prepared_pipelines {
            renderer.prepare_pipelines();
        }
        self.renderer = Some(renderer);
        true
    }

    /// Diagnostic: complete every RDP submission without drawing, so that a
    /// host without a graphics device runs the guest and the RDP's timing.
    /// Color, depth and TMEM keep their old contents, so a guest that reads
    /// them back sees the wrong values, and there are no pictures. Call it
    /// where [`Self::attach_renderer`] could be called instead. Returns
    /// `false` if a renderer is attached or the RDP is in use.
    pub fn discard_draws(&mut self) -> bool {
        if self.renderer_attached() || !self.machine.set_rdp_output(pinch64_core::RdpOutput::Host) {
            return false;
        }
        self.discard_draws = true;
        true
    }

    /// Take a renderer built in place of the attached one, under the display
    /// policy the attached one had.
    fn install_renderer(&mut self, mut renderer: Renderer) {
        renderer.set_vi_gamma_dither(self.vi_gamma_dither);
        renderer.set_pending_pictures(self.pending_pictures);
        if self.prepared_pipelines {
            renderer.prepare_pipelines();
        }
        self.renderer = Some(renderer);
    }

    /// Whether later field starts return before the GPU has finished their
    /// picture. Off by default. [`Self::take_pending_frame`] then hands the
    /// picture to a thread that can wait for it, [`Self::take_frame`] waits
    /// for it, and [`Self::frame`] stays empty. The guest and the pixels are
    /// the same either way.
    ///
    /// The guest then also runs on while the renderer draws the field's last
    /// commands. Between requests RDRAM can lack them until
    /// [`Self::finish_drawing`]. A frontend's device always runs on like
    /// this, and [`Self::deliver_image`] hands over its picture.
    pub fn set_pending_pictures(&mut self, on: bool) {
        self.pending_pictures = on;
        if let Some(renderer) = self.renderer.as_mut() {
            renderer.set_pending_pictures(on);
        }
    }

    /// Start to compile the pipelines that games usually need in the
    /// background, on this session's renderer and every later one. For a host
    /// that shows the game in real time, whose first picture otherwise waits
    /// for them. The guest and the pixels are the same either way.
    pub fn prepare_pipelines(&mut self) {
        self.prepared_pipelines = true;
        if let Some(renderer) = self.renderer.as_mut() {
            renderer.prepare_pipelines();
        }
    }

    /// The renderer's image of the latest field start, if any.
    pub fn frame(&self) -> Option<&Scanout> {
        if let Some(renderer) = self.renderer.as_ref() {
            renderer.frame()
        } else {
            self.renderer_recovery.as_ref()?.frame.as_ref()
        }
    }

    /// Move out the latest scanout for an adapter that retains the frame itself.
    /// The next successful scanout publishes a new frame.
    pub fn take_frame(&mut self) -> Option<Scanout> {
        if let Some(renderer) = self.renderer.as_mut() {
            renderer.take_frame()
        } else {
            self.renderer_recovery.as_mut()?.frame.take()
        }
    }

    /// Move out the latest scanout without waiting for its pixels. Finished,
    /// it is empty if the VI showed nothing.
    pub fn take_pending_frame(&mut self) -> Option<PendingScanout> {
        if let Some(renderer) = self.renderer.as_mut() {
            renderer.take_pending_frame()
        } else {
            let frame = self.renderer_recovery.as_mut()?.frame.take()?;
            Some(frame.into())
        }
    }
}

/// The default for [`CartridgeSession::native_rsp`]. Exactly `0` or `1` in
/// `PINCH64_NATIVE_RSP` chooses; otherwise compiled blocks run on x86-64, the
/// architecture with retail evidence.
fn native_rsp_default() -> bool {
    static DEFAULT: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *DEFAULT.get_or_init(|| {
        let requested = std::env::var_os("PINCH64_NATIVE_RSP");
        let enabled = match requested.as_ref().and_then(|value| value.to_str()) {
            Some("0") => false,
            Some("1") => true,
            _ => {
                if let Some(value) = &requested {
                    eprintln!("pinch64: ignoring PINCH64_NATIVE_RSP={value:?}; use 0 or 1");
                }
                cfg!(target_arch = "x86_64")
            }
        };
        enabled && cfg!(feature = "native-rsp")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn homebrew_buffering_and_memory_choices_are_independent_across_dump_orders() {
        let mut raw =
            include_bytes!("../../pinch64-core/tests/fixtures/libdragon-ipl3-compat.z64").to_vec();
        // 4 Kbit EEPROM, Expansion Pak unused.
        raw[0x3c..0x40].copy_from_slice(b"EDE\x14");
        for unit in [1, 2, 4] {
            let mut bytes = raw.clone();
            for chunk in bytes.chunks_exact_mut(unit) {
                chunk.reverse();
            }
            let image = CartridgeImage::from_bytes(bytes).unwrap();
            let buffered = LaunchHardware::for_play(&image, None, true);
            assert_eq!(buffered.expansion_use, ExpansionPakUse::Unused);
            assert_eq!(buffered.requested_expansion, None);
            assert!(!buffered.hardware.expansion_pak);
            assert_eq!(buffered.hardware.eeprom_mode, EepromMode::Buffered);
            let timed = LaunchHardware::for_play(&image, Some(true), false);
            assert_eq!(timed.expansion_use, ExpansionPakUse::Unused);
            assert_eq!(timed.requested_expansion, Some(true));
            assert!(timed.hardware.expansion_pak);
            assert_eq!(timed.hardware.eeprom_mode, EepromMode::Timed);
            assert_eq!(
                timed.memory_description(),
                "Expansion Pak explicitly enabled, declared unused, 8 MiB RDRAM"
            );
        }
    }

    #[test]
    fn only_a_halt_in_the_boot_codes_place_refuses_the_game() {
        const BAL_SELF: u32 = 0x0411_ffff;
        // Copy the loop to `target` through KSEG1 and run it from KSEG0.
        let copied = |halt: u32, target: u32| {
            [
                0x3c08_a000, // lui t0, KSEG1
                0x3c09_0000 | halt >> 16,
                0x3529_0000 | halt & 0xffff,
                0xad09_0000 | target,       // sw t1, target(t0)
                0xad00_0000 | (target + 4), // its delay slot
                0x3c08_8000,                // lui t0, KSEG0
                0x3508_0000 | target,
                0x0100_0008, // jr t0
                0,
            ]
        };
        for (halt, target, refused) in [
            (BAL_SELF, 0x198, true),
            (BAL_SELF, 0x248, true),
            // An ordinary idle loop there is not the boot code's.
            (0x1000_ffff, 0x1c8, false),
            // The game's own code starts at 0x400 or later.
            (BAL_SELF, 0x600, false),
        ] {
            let mut rom =
                include_bytes!("../../pinch64-core/tests/fixtures/libdragon-ipl3-compat.z64")
                    .to_vec();
            let code = copied(halt, target);
            rom[0x10..0x14].copy_from_slice(&(4 * code.len() as u32).to_be_bytes());
            rom.extend(code.into_iter().flat_map(u32::to_be_bytes));
            let mut session = CartridgeSession::boot(rom, None).unwrap();
            assert!(!session.boot_refused(), "before it runs");
            // A request can end in the branch or its delay slot.
            for _ in 0..2 {
                assert_eq!(
                    session.run_field(ControllerState::default()),
                    CartridgeField::NoField
                );
                assert_eq!(session.boot_refused(), refused, "{halt:#x} at {target:#x}");
            }
        }
    }

    #[test]
    fn auto_installs_the_expansion_pak_unless_declared_unused() {
        use ExpansionPakUse::{Recommended, Required, Unspecified, Unused, VerifiedRequired};
        for (usage, auto) in [
            (Unspecified, true),
            (Unused, false),
            (Recommended, true),
            (Required, true),
            (VerifiedRequired, true),
        ] {
            assert_eq!(usage.resolve(None), auto, "{usage:?}");
            assert!(usage.resolve(Some(true)), "{usage:?}");
            assert!(!usage.resolve(Some(false)), "{usage:?}");
        }
    }

    #[test]
    fn memory_requirements_follow_exact_normalized_images_only() {
        let mut raw =
            include_bytes!("../../pinch64-core/tests/fixtures/libdragon-ipl3-compat.z64").to_vec();
        raw[0x3c..0x3e].copy_from_slice(b"ED");
        raw[0x3f] = 0x10;
        let image = CartridgeImage::from_bytes(raw.clone()).unwrap();
        let required = [image.sha256()];
        assert_eq!(
            ExpansionPakUse::for_image(&image),
            ExpansionPakUse::Unspecified
        );
        for unit in [1, 2, 4] {
            let mut bytes = raw.clone();
            for chunk in bytes.chunks_exact_mut(unit) {
                chunk.reverse();
            }
            let image = CartridgeImage::from_bytes(bytes).unwrap();
            let usage = ExpansionPakUse::lookup(&image, &required);
            assert_eq!(usage, ExpansionPakUse::VerifiedRequired);
            assert!(usage.required());
            assert!(usage.resolve(None));
            assert!(!usage.resolve(Some(false)));
        }

        *raw.last_mut().unwrap() ^= 1;
        let modified = CartridgeImage::from_bytes(raw.clone()).unwrap();
        let usage = ExpansionPakUse::lookup(&modified, &required);
        assert_eq!(usage, ExpansionPakUse::Unspecified);
        assert!(!usage.required());
        // Auto installs the Pak without a requirement too.
        assert!(usage.resolve(None));
        assert!(!usage.resolve(Some(false)));

        // Even a conflicting fact cannot override an explicit header.
        raw[0x3f] = 0x14;
        let unused = CartridgeImage::from_bytes(raw).unwrap();
        assert_eq!(
            ExpansionPakUse::lookup(&unused, &[unused.sha256()]),
            ExpansionPakUse::Unused
        );
    }

    #[test]
    fn save_note_prefix_is_specific_to_the_verified_release() {
        let mut card = crate::new_controller_pak(42);
        let collides = |card: &[u8; CONTROLLER_PAK_BYTES]| {
            assert!(AutoPak::can_mount_card(FREE64DOOM_V023, card));
            AutoPak::has_save_note_collision(FREE64DOOM_V023, card)
        };
        assert!(!collides(&card));
        for table in [0x100, 0x200] {
            card[table + 0x81] = 1;
            card[table + 1] = card[table + 1].wrapping_sub(2);
        }
        // One block, last directory slot, ordinary FREEDOOM metadata.
        card[0x4e0..0x4ea].copy_from_slice(b"\0\0\0AE5\0@\x02\x03");
        card[0x4f0..0x4f8].copy_from_slice(&[0x1f, 0x2b, 0x1e, 0x1e, 0x1d, 0x28, 0x28, 0x26]);
        assert!(!collides(&card));
        card[0x4f8] = 0x31; // FREEDOOMX
        assert!(collides(&card));
        assert!(!AutoPak::has_save_note_collision([0; 32], &card));
        card[0x4f7] += 1; // FREEDOONX
        assert!(!collides(&card));
        card[0x4f7] -= 1;
        card[0x4f8] = 0;
        for index in [0x4ec, 0x4e0, 0x4e4] {
            // Extension, game and company.
            card[index] ^= 1;
            assert!(collides(&card));
            card[index] ^= 1;
        }
    }

    #[test]
    fn memory_catalog_has_unique_ordered_revision_keys() {
        assert!(REQUIRED_MEMORY_V1.windows(2).all(|pair| pair[0] < pair[1]));
    }

    fn pak_digest(digest: &str) -> [u8; 32] {
        assert_eq!(digest.len(), 64);
        std::array::from_fn(|index| {
            u8::from_str_radix(&digest[index * 2..index * 2 + 2], 16).unwrap()
        })
    }

    #[test]
    fn voidstrider_v06a_requires_expansion_and_offers_rumble_only_on_port_one() {
        let digest = "1be35dc8d27ebd803cfecb78e05f17c4d8ecb27542931070acb6917f035ead9b";
        let mut sha256 = pak_digest(digest);
        assert!(REQUIRED_MEMORY_V1.contains(&sha256));
        assert_eq!(
            AutoPak::for_cartridge(sha256),
            [
                AutoPak::OptionalRumble,
                AutoPak::Empty,
                AutoPak::Empty,
                AutoPak::Empty,
            ]
        );
        sha256[31] ^= 1;
        assert_eq!(AutoPak::for_cartridge(sha256), [AutoPak::Empty; 4]);
    }

    #[test]
    fn an_unlisted_game_gets_a_pak_by_its_save_and_known_rumble() {
        use AutoPak::{ControllerSave, Empty, OptionalRumble, PossibleSave};
        let first = |sha256, has_save, uses_rumble| {
            let [first, rest @ ..] = AutoPak::at_launch(AutoPakGame {
                sha256,
                has_save,
                uses_rumble,
                pak_extras: false,
            });
            // The other players get what the first one gets only if that is
            // a Rumble Pak in a game known to use one.
            let others = uses_rumble && first == OptionalRumble;
            assert_eq!(rest, [if others { OptionalRumble } else { Empty }; 3]);
            first
        };
        let unlisted = [0; 32];
        assert_eq!(first(unlisted, true, true), OptionalRumble);
        assert_eq!(first(unlisted, true, false), Empty);
        // Without a save, a place to keep progress comes before vibration.
        assert_eq!(first(unlisted, false, false), PossibleSave);
        assert_eq!(first(unlisted, false, true), PossibleSave);
        // Vibration comes before extras, which change nothing else.
        for (has_save, uses_rumble, paks) in [
            (true, false, [PossibleSave, Empty, Empty, Empty]),
            (true, true, [OptionalRumble; 4]),
            (false, true, [PossibleSave, Empty, Empty, Empty]),
        ] {
            let choices = AutoPak::at_launch(AutoPakGame {
                sha256: unlisted,
                has_save,
                uses_rumble,
                pak_extras: true,
            });
            assert_eq!(choices, paks);
        }
        // These stay apart from what has been verified for an exact image.
        assert_eq!(AutoPak::for_cartridge(unlisted), [Empty; 4]);
        for (has_save, uses_rumble) in [(false, false), (true, false), (true, true)] {
            assert_eq!(
                first(FREE64DOOM_V023, has_save, uses_rumble),
                ControllerSave
            );
            assert_eq!(
                first(VOIDSTRIDER64_V06A, has_save, uses_rumble),
                OptionalRumble
            );
        }
    }

    #[test]
    fn auto_reads_a_retail_header_for_its_save_and_rumble() {
        use AutoPak::{Empty, OptionalRumble, PossibleSave};
        let image = |[a, b, c]: [u8; 3]| {
            let mut rom =
                include_bytes!("../../pinch64-core/tests/fixtures/libdragon-ipl3-compat.z64")
                    .to_vec();
            rom[0x3b..0x40].copy_from_slice(&[a, b, c, b'E', 0]);
            CartridgeImage::from_bytes(rom).unwrap()
        };
        let first = |image: &CartridgeImage| AutoPak::at_launch(AutoPakGame::from(image))[0];
        assert_eq!(first(&image(*b"CZL")), OptionalRumble);
        // A patch that changed the medium of NPY and NRA to C. CPS is another
        // game than NPS, and no rumble is known for it.
        assert_eq!(first(&image(*b"CPY")), OptionalRumble);
        assert_eq!(first(&image(*b"CRA")), PossibleSave);
        assert_eq!(first(&image(*b"CPS")), Empty);
        // A save, but no known rumble.
        assert_eq!(first(&image(*b"NBC")), Empty);
        // An ID with no known save.
        assert_eq!(first(&image(*b"NXX")), PossibleSave);
        // A small cartridge save, with the progress on a Pak.
        for id in PROGRESS_ON_PAK {
            let image = image(id);
            assert!(image.save_capacity().is_some());
            assert_eq!(first(&image), PossibleSave);
        }
        // Progress on the cartridge, with extras on a Pak.
        for id in EXTRAS_ON_PAK {
            let image = image(id);
            assert!(AutoPakGame::from(&image).has_save);
            assert_eq!(first(&image), PossibleSave);
        }
    }

    #[test]
    fn fighter_progress_needs_a_card_even_with_eeprom_and_rumble() {
        for code in [b"NKAE", b"NFGE", b"NFYJ"] {
            let mut rom =
                include_bytes!("../../pinch64-core/tests/fixtures/libdragon-ipl3-compat.z64")
                    .to_vec();
            rom[0x3b..0x3f].copy_from_slice(code);
            rom[0x3f] = 0;
            let image = CartridgeImage::from_bytes(rom).unwrap();
            assert_eq!(image.save_capacity(), Some(512));
            let game = AutoPakGame::from(&image);
            assert!(game.uses_rumble);
            assert_eq!(AutoPak::at_launch(game)[0], AutoPak::PossibleSave);
        }
    }

    #[test]
    fn a_reissue_with_rumble_gets_no_pak_for_extras() {
        let first = |region, version| {
            let mut rom =
                include_bytes!("../../pinch64-core/tests/fixtures/libdragon-ipl3-compat.z64")
                    .to_vec();
            rom[0x3b..0x40].copy_from_slice(&[b'N', b'W', b'R', region, version]);
            AutoPak::at_launch(AutoPakGame::from(&CartridgeImage::from_bytes(rom).unwrap()))[0]
        };
        assert_eq!(first(b'E', 0), AutoPak::PossibleSave);
        assert_eq!(first(b'J', 1), AutoPak::PossibleSave);
        // The Shindou Edition.
        assert_eq!(first(b'J', 2), AutoPak::OptionalRumble);
    }

    #[test]
    fn star_fox_64_us_revision_one_offers_rumble_only_on_port_one() {
        let mut sha256 =
            pak_digest("385bcf1901ed12fb1152f3c227d1968cc54ae41e8566da66695df71af40a573f");
        assert_eq!(
            AutoPak::for_cartridge(sha256),
            [
                AutoPak::OptionalRumble,
                AutoPak::Empty,
                AutoPak::Empty,
                AutoPak::Empty,
            ]
        );
        sha256[31] ^= 1;
        assert_eq!(AutoPak::for_cartridge(sha256), [AutoPak::Empty; 4]);
    }

    #[test]
    fn the_shindou_reissue_of_super_mario_64_offers_rumble_and_the_original_does_not() {
        let shindou =
            pak_digest("f8807b5e28f1b1a31c5d3675d23ece73f949ccb553dcbb07972666a1e76adfa2");
        assert_eq!(AutoPak::for_cartridge(shindou), PORT_ONE_RUMBLE);
        // The original Japan release of the same game code.
        let original =
            pak_digest("9cf7a80db321b07a8d461fe536c02c87b7412433953891cdec9191bfad2db317");
        assert_eq!(AutoPak::for_cartridge(original), [AutoPak::Empty; 4]);
    }

    #[test]
    fn auto_pak_recommends_rumble_for_driving_strikers_103() {
        let digest = "b1b8475b0b3d7ee0f9f554f1818305d347ebb0e5453918c0801d7788bf7b1185";
        let sha256 = pak_digest(digest);
        assert_eq!(AutoPak::for_cartridge(sha256), [AutoPak::OptionalRumble; 4]);
    }

    #[test]
    fn doom_64_us_revision_zero_saves_on_controller_one() {
        let mut sha256 =
            pak_digest("d3404a7e8ca9d20ba034651932e67aa90c6c475c5f4738f222cd1e3056df935f");
        assert_eq!(
            AutoPak::for_cartridge(sha256),
            [
                AutoPak::ControllerSave,
                AutoPak::Empty,
                AutoPak::Empty,
                AutoPak::Empty,
            ]
        );
        sha256[31] ^= 1;
        assert_eq!(AutoPak::for_cartridge(sha256), [AutoPak::Empty; 4]);
    }

    #[test]
    fn auto_pak_catalog_has_unique_ordered_revision_keys() {
        assert!(AUTO_PAKS_V1.windows(2).all(|pair| pair[0].0 < pair[1].0));
    }

    #[test]
    fn auto_pak_catalog_uses_normalized_bytes_and_rejects_changed_payloads() {
        let mut raw =
            include_bytes!("../../pinch64-core/tests/fixtures/libdragon-ipl3-compat.z64").to_vec();
        let recommendations = [
            AutoPak::OptionalRumble,
            AutoPak::Empty,
            AutoPak::OptionalRumble,
            AutoPak::Empty,
        ];
        let catalog = [(Sha256::digest(&raw).into(), recommendations)];
        for unit in [1, 2, 4] {
            let mut bytes = raw.clone();
            for chunk in bytes.chunks_exact_mut(unit) {
                chunk.reverse();
            }
            let image = CartridgeImage::from_bytes(bytes).unwrap();
            assert_eq!(AutoPak::lookup(image.sha256(), &catalog), recommendations);
            assert_eq!(AutoPak::for_cartridge(image.sha256()), [AutoPak::Empty; 4]);
        }

        *raw.last_mut().unwrap() ^= 1;
        let modified = CartridgeImage::from_bytes(raw).unwrap();
        assert_eq!(
            AutoPak::lookup(modified.sha256(), &catalog),
            [AutoPak::Empty; 4]
        );
    }

    /// A retail NDD dump with only its system blocks: disk type 0, no defects.
    fn blank_disk() -> DiskImage {
        blank_disk_with(0)
    }

    /// A blank type 0 disk whose last byte is `last`.
    fn blank_disk_with(last: u8) -> DiskImage {
        const BLOCK: usize = 232 * 85;
        let mut record = [0u8; 0xe8];
        record[..4].copy_from_slice(&0xe848_d316u32.to_be_bytes());
        record[4] = 0x10;
        record[5] = 0x10;
        record[0x18..0x1c].fill(0xff);
        record[0x1c] = 0x80;
        let mut bytes = vec![0; pinch64_core::DISK_IMAGE_BYTES];
        for lba in [0, 1, 8, 9] {
            for sector in bytes[lba * BLOCK..(lba + 1) * BLOCK]
                .as_chunks_mut::<0xe8>()
                .0
            {
                *sector = record;
            }
        }
        *bytes.last_mut().unwrap() = last;
        DiskImage::new(bytes.into()).unwrap()
    }

    #[test]
    fn a_cartridge_with_a_disk_drive_keeps_both_across_a_reset() {
        let raw = include_bytes!("../../pinch64-core/tests/fixtures/libdragon-ipl3-compat.z64");
        let cartridge = CartridgeImage::from_bytes(raw.to_vec()).unwrap();
        let sha256 = cartridge.sha256();
        // No drive CIC authenticates this IPL, and none needs to.
        let mut ipl = vec![0; pinch64_core::DISK_DRIVE_IPL_BYTES];
        ipl[..4].copy_from_slice(&0x8027_0740u32.to_be_bytes());
        let ipl = DiskDriveIpl::new(ipl.into()).unwrap();
        let disk = blank_disk();
        let mut session = CartridgeSession::boot_image_with_disk_drive(
            cartridge,
            None,
            LaunchHardware::default(),
            None,
            ipl.clone(),
            Some(disk.clone()),
        )
        .unwrap();
        // IPL2 booted the cartridge: s3 names it, not the drive.
        assert_eq!(session.machine.observe_cpu().register(19), Some(0));
        for _ in 0..2 {
            assert_eq!(session.cartridge_sha256(), sha256);
            assert!(session.machine.cartridge_image().is_some());
            assert_eq!(
                session.machine.disk_drive_ipl().unwrap().sha256(),
                ipl.sha256()
            );
            assert_eq!(
                session.machine.disk_image().unwrap().sha256(),
                disk.sha256()
            );
            session.run_field(ControllerState::default());
            session.reset();
        }
    }

    #[test]
    fn a_swapped_disk_stays_across_a_reset_and_a_restore_needs_it() {
        let mut ipl = vec![0; pinch64_core::DISK_DRIVE_IPL_BYTES];
        ipl[..4].copy_from_slice(&0x8027_0740u32.to_be_bytes());
        let ipl = DiskDriveIpl::new(ipl.into()).unwrap();
        let raw = include_bytes!("../../pinch64-core/tests/fixtures/libdragon-ipl3-compat.z64");
        let mut session = CartridgeSession::boot_image_with_disk_drive(
            CartridgeImage::from_bytes(raw.to_vec()).unwrap(),
            None,
            LaunchHardware::default(),
            None,
            ipl,
            Some(blank_disk()),
        )
        .unwrap();
        let first = session.snapshot().unwrap();
        let other = blank_disk_with(1);
        assert!(!session.insert_disk(other.clone()), "the drive is full");
        let (ejected, written) = session.eject_disk().unwrap();
        assert_eq!(written, 0);
        assert_eq!(
            DiskImage::new(ejected.into()).unwrap().sha256(),
            blank_disk().sha256()
        );
        assert!(session.eject_disk().is_none());
        assert!(session.insert_disk(other.clone()));
        session.run_field(ControllerState::default());
        session.reset();
        assert_eq!(
            session.machine.disk_image().unwrap().sha256(),
            other.sha256()
        );
        assert!(matches!(
            session.restore(&first),
            Err(RestoreError::OtherHardware)
        ));
        assert!(session.eject_disk().is_some());
        assert!(session.insert_disk(blank_disk()));
        session.restore(&first).unwrap();
    }

    #[test]
    fn a_restore_needs_the_same_drive_beside_the_cartridge() {
        let raw = include_bytes!("../../pinch64-core/tests/fixtures/libdragon-ipl3-compat.z64");
        let image = || CartridgeImage::from_bytes(raw.to_vec()).unwrap();
        let ipl = |marker: u8| {
            let mut bytes = vec![0; pinch64_core::DISK_DRIVE_IPL_BYTES];
            bytes[..4].copy_from_slice(&0x8027_0740u32.to_be_bytes());
            bytes[4] = marker;
            DiskDriveIpl::new(bytes.into()).unwrap()
        };
        let with_drive = |ipl: DiskDriveIpl, disk: Option<DiskImage>| {
            CartridgeSession::boot_image_with_disk_drive(
                image(),
                None,
                LaunchHardware::default(),
                None,
                ipl,
                disk,
            )
            .unwrap()
        };
        let mut alone =
            CartridgeSession::boot_image(image(), None, LaunchHardware::default(), None).unwrap();
        let mut beside = with_drive(ipl(0), Some(blank_disk()));
        let alone_snapshot = alone.snapshot().unwrap();
        let beside_snapshot = beside.snapshot().unwrap();
        assert!(matches!(
            beside.restore(&alone_snapshot),
            Err(RestoreError::OtherHardware)
        ));
        assert!(matches!(
            alone.restore(&beside_snapshot),
            Err(RestoreError::OtherHardware)
        ));
        assert!(alone.machine.disk_drive_ipl().is_none());
        assert!(beside.machine.disk_image().is_some());
        for mut other in [
            with_drive(ipl(1), Some(blank_disk())),
            with_drive(ipl(0), None),
        ] {
            assert!(matches!(
                other.restore(&beside_snapshot),
                Err(RestoreError::OtherHardware)
            ));
        }
        let mut same = with_drive(ipl(0), Some(blank_disk()));
        same.restore(&beside_snapshot).unwrap();
        assert!(same.machine.disk_image().is_some());
    }

    #[cfg(feature = "rdp")]
    #[test]
    fn discarded_draws_survive_a_reset_and_refuse_states() {
        let boot = || {
            let image = include_bytes!(
                "../../pinch64-headless/tests/fixtures/libdragon-rdp-scene/rdpscene.z64"
            );
            CartridgeSession::boot(image.to_vec(), None).unwrap()
        };
        let snapshot = boot().snapshot().unwrap();
        let mut session = boot();
        assert!(session.discard_draws());
        let run = |session: &mut CartridgeSession| {
            for _ in 0..12 {
                let field = session.run_field(ControllerState::default());
                assert!(!matches!(field, CartridgeField::Halted(_)), "{field:?}");
            }
            session.machine.state_digest()
        };
        let first = run(&mut session);
        // The scene has used the RDP, so its output can no longer change hands.
        assert!(!session.discard_draws());
        assert!(session.snapshot().is_none());
        assert!(matches!(
            session.restore(&snapshot),
            Err(RestoreError::OtherRenderer)
        ));
        session.reset();
        assert_eq!(run(&mut session), first);
    }

    #[test]
    fn native_rsp_choice_needs_the_feature_and_survives_reset_and_restore() {
        let raw = include_bytes!("../../pinch64-core/tests/fixtures/libdragon-ipl3-compat.z64");
        let mut session = CartridgeSession::boot(raw.to_vec(), None).unwrap();
        let snapshot = session.snapshot().unwrap();
        session.set_native_rsp(true);
        assert_eq!(session.native_rsp(), cfg!(feature = "native-rsp"));
        session.reset();
        session.restore(&snapshot).unwrap();
        assert_eq!(session.native_rsp(), cfg!(feature = "native-rsp"));
        session.set_native_rsp(false);
        session.reset();
        assert!(!session.native_rsp());
    }

    #[test]
    fn same_image_restore_drops_old_rom_and_reset_reuses_restored_rom() {
        let raw = include_bytes!("../../pinch64-core/tests/fixtures/libdragon-ipl3-compat.z64");
        let (pairs, tail) = raw.as_chunks::<2>();
        assert!(tail.is_empty());
        let swapped: Vec<_> = pairs.iter().flat_map(|&[high, low]| [low, high]).collect();
        let mut donor = CartridgeSession::boot(raw.to_vec(), None).unwrap();
        let mut target = CartridgeSession::boot(swapped, None).unwrap();
        let old_image = Arc::downgrade(target.image());
        let restored_image = Arc::downgrade(donor.image());

        target.restore(&donor.snapshot().unwrap()).unwrap();
        drop(donor);

        assert!(old_image.upgrade().is_none());
        target.reset();
        assert!(Arc::ptr_eq(
            target.image(),
            &restored_image.upgrade().unwrap()
        ));
    }
}
