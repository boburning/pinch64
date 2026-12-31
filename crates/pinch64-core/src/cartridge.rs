// SPDX-License-Identifier: GPL-3.0-or-later

use crate::flash::Model;
use sha2::{Digest, Sha256};
use std::fmt;

/// Size of the standard physical cartridge ROM aperture, 0x10000000–0x1FBFFFFF.
pub const CARTRIDGE_ROM_MAX_BYTES: usize = 0x0fc0_0000;
/// The minimum image holds a cartridge header and IPL3.
pub const CARTRIDGE_ROM_MIN_BYTES: usize = 0x1000;
pub(crate) const CARTRIDGE_ROM_BASE: u32 = 0x1000_0000;
pub(crate) const CARTRIDGE_ROM_END: u32 = CARTRIDGE_ROM_BASE + CARTRIDGE_ROM_MAX_BYTES as u32;
pub(crate) const EEPROM_4K_BYTES: usize = 512;
pub(crate) const EEPROM_16K_BYTES: usize = 2048;
pub(crate) const SRAM_BYTES: usize = 32 * 1024;
pub(crate) const BANKED_SRAM_BYTES: usize = 3 * SRAM_BYTES;
pub(crate) const LINEAR_SRAM_BYTES: usize = 128 * 1024;

/// Television profile for normal cartridge boot, including the reason.
/// The NTSC default also covers absent and unrecognized destination codes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BootTelevision {
    PalDestination,
    MpalDestination,
    NtscDefault,
    NtscRegionFree,
}

/// Effective console, independent of the reason for choosing it.
/// Discriminants are the IPL2 s4 values (OS_TV_*).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Television {
    Pal = 0,
    Ntsc = 1,
    Mpal = 2,
}

impl Television {
    pub fn label(self) -> &'static str {
        match self {
            Self::Pal => "PAL",
            Self::Ntsc => "NTSC",
            Self::Mpal => "PAL-M",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Pal => "pal",
            Self::Ntsc => "ntsc",
            Self::Mpal => "mpal",
        }
    }

    pub fn clock_hz(self) -> u32 {
        match self {
            Self::Pal => crate::m1::PAL_VIDEO_HZ,
            Self::Ntsc => crate::m1::NTSC_VIDEO_HZ as u32,
            Self::Mpal => 48_628_316,
        }
    }
}

impl BootTelevision {
    pub fn console(self) -> Television {
        match self {
            Self::PalDestination => Television::Pal,
            Self::MpalDestination => Television::Mpal,
            Self::NtscDefault | Self::NtscRegionFree => Television::Ntsc,
        }
    }

    pub fn is_pal(self) -> bool {
        self == Self::PalDestination
    }
}

/// Cartridge progress storage selected for boot, independent of the
/// frontend's file layout and any controller accessories.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SaveBoard {
    pub device: SaveDevice,
    pub bytes: usize,
    pub source: SaveSource,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SaveDevice {
    Eeprom,
    Sram,
    /// The effective chip model. An ED declaration only selects FlashRAM.
    /// Both that case and unknown retail models use the Matsushita fallback.
    FlashRam(Model),
}

/// Programming behavior of an EEPROM selected at cold boot. This never
/// supplies a save device or changes its capacity.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum EepromMode {
    /// The chip remains busy while it programs the accepted block.
    #[default]
    Timed,
    /// Homebrew board that commits a whole block with the SI read reply.
    Buffered,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SaveSource {
    /// An ED declaration in the normalized cartridge header.
    Homebrew,
    /// The legacy game code and revision lookup, not exact image identity.
    HeaderHint,
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub(crate) enum ParallelSave {
    Sram(Box<[u8]>),
    Flash(Box<crate::flash::Flash>),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum SaveConfiguration {
    Eeprom(usize),
    Sram(usize),
    Flash(Model),
}

impl SaveConfiguration {
    pub(crate) fn byte_count(&self) -> usize {
        match *self {
            Self::Eeprom(bytes) | Self::Sram(bytes) => bytes,
            Self::Flash(_) => crate::flash::FLASH_BYTES,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CartridgeImageError {
    TruncatedBootArea,
    OutsideRomAperture,
    UnknownSignature,
    PartialSwapUnit,
}

impl fmt::Display for CartridgeImageError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::TruncatedBootArea => "incomplete cartridge header or IPL3",
            Self::OutsideRomAperture => "image exceeds the cartridge ROM aperture",
            Self::UnknownSignature => "unrecognized cartridge signature",
            Self::PartialSwapUnit => "incomplete byte-order unit",
        })
    }
}

impl std::error::Error for CartridgeImageError {}

/// Raw image metadata. Boot code may adjust the entry word before jumping.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CartridgeHeader {
    pub entry_word: u32,
    pub game_code: [u8; 4],
    pub version: u8,
}

/// Raw cartridge contents in guest byte order, with identity over the whole image.
pub struct CartridgeImage {
    bytes: Vec<u8>,
    sha256: [u8; 32],
}

impl CartridgeImage {
    /// PI timing word of a dump already in canonical byte order.
    pub const Z64_SIGNATURE: [u8; 4] = [0x80, 0x37, 0x12, 0x40];

    /// Recognize the standard PI timing word in a raw z64, v64 or n64 dump
    /// and normalize the bytes in place. Images with other PI timing words
    /// fall outside automatic detection. IPL3 and the game have not been run.
    pub fn from_bytes(mut bytes: Vec<u8>) -> Result<Self, CartridgeImageError> {
        let signature = bytes.first_chunk::<4>().copied().unwrap_or_default();
        let unit = Self::layout(signature, bytes.len())?;
        if unit > 1 {
            for group in bytes.chunks_exact_mut(unit) {
                group.reverse();
            }
        }

        Ok(Self {
            sha256: Sha256::digest(&bytes).into(),
            bytes,
        })
    }

    /// Check raw image length and byte order before buffering a cartridge.
    /// The caller still has to read and verify the entire image.
    pub fn check_layout(signature: [u8; 4], len: usize) -> Result<(), CartridgeImageError> {
        Self::layout(signature, len).map(|_| ())
    }

    fn layout(signature: [u8; 4], len: usize) -> Result<usize, CartridgeImageError> {
        if len < CARTRIDGE_ROM_MIN_BYTES {
            return Err(CartridgeImageError::TruncatedBootArea);
        }
        if len > CARTRIDGE_ROM_MAX_BYTES {
            return Err(CartridgeImageError::OutsideRomAperture);
        }
        let unit = match signature {
            Self::Z64_SIGNATURE => 1,
            [0x37, 0x80, 0x40, 0x12] => 2,
            [0x40, 0x12, 0x37, 0x80] => 4,
            _ => return Err(CartridgeImageError::UnknownSignature),
        };
        if !len.is_multiple_of(unit) {
            return Err(CartridgeImageError::PartialSwapUnit);
        }
        Ok(unit)
    }

    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    pub(crate) fn read_word(&self, address: crate::PhysicalAddress) -> Option<u32> {
        Some(u32::from_be_bytes(
            self.read_bytes(address, 4)?.try_into().ok()?,
        ))
    }

    pub(crate) fn in_rom_aperture(address: crate::PhysicalAddress) -> bool {
        (CARTRIDGE_ROM_BASE..CARTRIDGE_ROM_END).contains(&address.0)
    }

    pub(crate) fn read_bytes(
        &self,
        address: crate::PhysicalAddress,
        length: usize,
    ) -> Option<&[u8]> {
        let start = usize::try_from(address.0.checked_sub(CARTRIDGE_ROM_BASE)?).ok()?;
        self.bytes.get(start..start.checked_add(length)?)
    }

    pub fn sha256(&self) -> [u8; 32] {
        self.sha256
    }

    /// The same header rule used for the IPL3 handoff and video clock.
    pub fn boot_television(&self) -> BootTelevision {
        let header = self.header();
        if header.game_code[1..3] == *b"ED" && header.version & 2 != 0 {
            return BootTelevision::NtscRegionFree;
        }
        match header.game_code[3] {
            b'B' => BootTelevision::MpalDestination,
            b'D' | b'F' | b'H' | b'I' | b'L' | b'P' | b'S' | b'U' | b'W' | b'X' | b'Y' | b'Z' => {
                BootTelevision::PalDestination
            }
            _ => BootTelevision::NtscDefault,
        }
    }

    /// Report the save hardware selected for normal boot.
    /// This does not authenticate the boot code or validate existing media.
    pub fn save_board(&self) -> Option<SaveBoard> {
        self.resolve_save().map(|(config, source)| SaveBoard {
            device: match config {
                SaveConfiguration::Eeprom(_) => SaveDevice::Eeprom,
                SaveConfiguration::Sram(_) => SaveDevice::Sram,
                SaveConfiguration::Flash(model) => SaveDevice::FlashRam(model),
            },
            bytes: config.byte_count(),
            source,
        })
    }

    /// Capacity of the supported save board selected for this image.
    pub fn save_capacity(&self) -> Option<usize> {
        self.save_board().map(|board| board.bytes)
    }

    /// Only a homebrew EEPROM declaration permits an explicit buffered
    /// launch. Neither the declaration nor a header hint opts into it.
    pub fn supports_buffered_eeprom(&self) -> bool {
        matches!(
            self.resolve_save(),
            Some((SaveConfiguration::Eeprom(_), SaveSource::Homebrew))
        )
    }

    /// Whether the cartridge has a Joybus real-time clock: an ED homebrew
    /// header with bit 0 of byte `0x3F` set, as libdragon's
    /// `ed64romconfig --rtc` writes it, or the retail board of game ID
    /// `NAF` (Dōbutsu no Mori), the one clock board in ares's
    /// [retail table](https://github.com/ares-emulator/ares/blob/99a40a48677075c4b6b120ef69c656fe48fbed98/mia/medium/nintendo-64.cpp#L460).
    pub fn has_joybus_clock(&self) -> bool {
        if self.bytes[0x3c..0x3e] == *b"ED" {
            return self.bytes[0x3f] & 1 != 0;
        }
        self.header().game_code[..3] == *b"NAF"
    }

    pub(crate) fn configured_save(&self) -> Option<SaveConfiguration> {
        self.resolve_save().map(|(config, _)| config)
    }

    fn resolve_save(&self) -> Option<(SaveConfiguration, SaveSource)> {
        if self.bytes[0x3c..0x3e] == *b"ED" {
            return match self.bytes[0x3f] >> 4 {
                1 => Some(SaveConfiguration::Eeprom(EEPROM_4K_BYTES)),
                2 => Some(SaveConfiguration::Eeprom(EEPROM_16K_BYTES)),
                3 => Some(SaveConfiguration::Sram(SRAM_BYTES)),
                4 => Some(SaveConfiguration::Sram(BANKED_SRAM_BYTES)),
                5 => Some(SaveConfiguration::Flash(Model::Matsushita)),
                6 => Some(SaveConfiguration::Sram(LINEAR_SRAM_BYTES)),
                _ => None,
            }
            .map(|config| (config, SaveSource::Homebrew));
        }

        let header = self.header();
        let [id @ .., region] = header.game_code;
        crate::save_boards::retail_save(id, region, header.version)
            .map(|config| (config, SaveSource::HeaderHint))
    }

    /// The six-byte checksum IPL2 computes over the canonical IPL3 bootcode
    /// using the CIC's IPL2 seed.
    pub fn ipl2_checksum(&self, seed: u8) -> [u8; 6] {
        let ipl3 = self.bytes[0x40..CARTRIDGE_ROM_MIN_BYTES]
            .try_into()
            .expect("validated IPL3");
        crate::ipl2_checksum::checksum(ipl3, seed)
    }

    pub fn header(&self) -> CartridgeHeader {
        CartridgeHeader {
            entry_word: u32::from_be_bytes(self.bytes[8..12].try_into().expect("validated header")),
            game_code: self.bytes[0x3b..0x3f].try_into().expect("validated header"),
            version: self.bytes[0x3f],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn declared_board_follows_the_normalized_image_not_just_capacity() {
        for (code, device, capacity) in [
            (1, SaveDevice::Eeprom, 512),
            (2, SaveDevice::Eeprom, 2048),
            (3, SaveDevice::Sram, 32768),
            (4, SaveDevice::Sram, 98304),
            (5, SaveDevice::FlashRam(Model::Matsushita), 131072),
            (6, SaveDevice::Sram, 131072),
        ] {
            for unit in [1, 2, 4] {
                let mut bytes = vec![0; CARTRIDGE_ROM_MIN_BYTES];
                bytes[..4].copy_from_slice(&CartridgeImage::Z64_SIGNATURE);
                bytes[0x3c..0x40].copy_from_slice(&[b'E', b'D', b'E', (code << 4) | 12]);
                for chunk in bytes.chunks_exact_mut(unit) {
                    chunk.reverse();
                }
                let image = CartridgeImage::from_bytes(bytes).unwrap();
                assert_eq!(
                    image.save_board(),
                    Some(SaveBoard {
                        device,
                        bytes: capacity,
                        source: SaveSource::Homebrew,
                    })
                );
            }
        }
    }

    #[test]
    fn flash_boards_select_a_model_and_keep_the_same_save_capacity() {
        for (game_code, version, model) in [
            (b"NEDJ", 0x50, Model::Matsushita),
            (b"NMQE", 0, Model::Matsushita),
            (b"NZSE", 0, Model::Mx29l1100),
        ] {
            let mut bytes = vec![0; CARTRIDGE_ROM_MIN_BYTES];
            bytes[..4].copy_from_slice(&CartridgeImage::Z64_SIGNATURE);
            bytes[0x3b..0x3f].copy_from_slice(game_code);
            bytes[0x3f] = version;
            let cartridge = CartridgeImage::from_bytes(bytes).unwrap();

            assert_eq!(
                cartridge.configured_save(),
                Some(SaveConfiguration::Flash(model))
            );
            assert_eq!(cartridge.save_capacity(), Some(128 * 1024));
            assert_eq!(
                cartridge.save_board(),
                Some(SaveBoard {
                    device: SaveDevice::FlashRam(model),
                    bytes: 128 * 1024,
                    source: if game_code == b"NEDJ" {
                        SaveSource::Homebrew
                    } else {
                        SaveSource::HeaderHint
                    },
                })
            );
        }
    }

    #[test]
    fn the_naf_board_and_ed_clock_flag_declare_a_joybus_clock() {
        let image = |game_code: &[u8; 4], config: u8| {
            let mut bytes = vec![0; CARTRIDGE_ROM_MIN_BYTES];
            bytes[..4].copy_from_slice(&CartridgeImage::Z64_SIGNATURE);
            bytes[0x3b..0x3f].copy_from_slice(game_code);
            bytes[0x3f] = config;
            CartridgeImage::from_bytes(bytes).unwrap()
        };
        let forest = image(b"NAFJ", 0);
        assert!(forest.has_joybus_clock());
        assert_eq!(
            forest.configured_save(),
            Some(SaveConfiguration::Flash(Model::Mx29l1100)),
            "the clock board keeps its FlashRAM"
        );
        assert!(!image(b"NSME", 0).has_joybus_clock());
        // An ED header decides by its own flag.
        assert!(image(b"NEDJ", 0x51).has_joybus_clock());
        assert!(!image(b"NEDJ", 0x50).has_joybus_clock());
    }
}
