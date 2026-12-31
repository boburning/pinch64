// SPDX-License-Identifier: GPL-3.0-or-later

//! A Game Boy or Game Boy Color cartridge as a Transfer Pak sees it: its
//! 16-bit cartridge bus, memory bank controller (MBC) and external RAM.
//!
//! Mapper behavior follows Pan Docs (gbdev.io/pandocs: The Cartridge Header,
//! No MBC, MBC1, MBC2, MBC3, MBC5 and Game Boy Camera). Values that Pan Docs
//! calls undefined or open bus are a modeling choice here and are documented
//! where they are made.

use std::sync::Arc;

use sha2::{Digest, Sha256};

use super::game_boy_clock::{GameBoyClock, Rtc};
use crate::GuestTime;

const HEADER_END: usize = 0x150;
const CARTRIDGE_TYPE: usize = 0x147;
const ROM_SIZE: usize = 0x148;
const RAM_SIZE: usize = 0x149;
const ROM_BANK_BYTES: usize = 0x4000;
const RAM_BANK_BYTES: usize = 0x2000;
/// MBC2 holds 512 four-bit cells inside the controller.
const MBC2_RAM_CELLS: usize = 512;
/// MBC3 register-select values 08–0C map RTC registers instead of RAM.
const MBC3_RTC_SELECT: u8 = 0x08;
/// Reads that no device drives return this value. Pan Docs calls disabled
/// external RAM "open bus values (often $FF, but not guaranteed)".
const OPEN_BUS: u8 = 0xff;

/// The memory bank controller that a cartridge header declares.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
#[derive(serde::Serialize, serde::Deserialize)]
pub enum GameBoyMapper {
    /// No MBC: 32 KiB of ROM and up to 8 KiB of RAM.
    RomOnly,
    Mbc1,
    /// MBC2 with its built-in 512 × 4-bit RAM.
    Mbc2,
    /// MBC3, with or without the real-time clock.
    Mbc3,
    Mbc5,
    /// The Game Boy Camera (Pocket Camera) controller: its ROM, its RAM of
    /// saved photos and its register interface. Live capture is not
    /// modeled: a capture the guest starts never finishes (see
    /// [`GameBoyCartridge::camera_capturing`]).
    PocketCamera,
}

/// Why a Game Boy cartridge image cannot be mounted.
#[derive(Clone, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum GameBoyCartridgeError {
    /// The image ends before the cartridge header does.
    TooShort { bytes: usize },
    /// The header's cartridge type byte (0x147) names hardware that is not
    /// modeled, such as HuC or MBC7.
    UnsupportedType { code: u8 },
    /// The header's ROM size byte (0x148) is not a supported size.
    UnsupportedRomSize { code: u8 },
    /// The image is not as long as its header's ROM size.
    RomSizeMismatch { header: usize, actual: usize },
    /// The header's RAM size byte (0x149) is not a supported size.
    UnsupportedRamSize { code: u8 },
    /// Save contents were given for a cartridge without battery-backed RAM.
    UnexpectedSave,
    /// The save is not as long as the cartridge's battery-backed RAM.
    SaveSizeMismatch { expected: usize, actual: usize },
    /// A clock was given for a cartridge without the MBC3 timer.
    NoClock,
    /// A clock field does not fit its register, or the subsecond is a
    /// second or more.
    InvalidClock,
}

impl std::fmt::Display for GameBoyCartridgeError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::TooShort { bytes } => {
                write!(formatter, "{bytes} bytes end before the cartridge header")
            }
            Self::UnsupportedType { code } => {
                write!(formatter, "cartridge type {code:#04x} is not supported")
            }
            Self::UnsupportedRomSize { code } => {
                write!(formatter, "ROM size code {code:#04x} is not supported")
            }
            Self::RomSizeMismatch { header, actual } => write!(
                formatter,
                "the header declares {header} ROM bytes but the image has {actual}"
            ),
            Self::UnsupportedRamSize { code } => {
                write!(formatter, "RAM size code {code:#04x} is not supported")
            }
            Self::UnexpectedSave => write!(formatter, "the cartridge has no battery-backed RAM"),
            Self::SaveSizeMismatch { expected, actual } => write!(
                formatter,
                "the cartridge saves {expected} bytes but the save has {actual}"
            ),
            Self::NoClock => write!(formatter, "the cartridge has no clock"),
            Self::InvalidClock => write!(
                formatter,
                "a clock field does not fit its register, or the subsecond is a second or more"
            ),
        }
    }
}

impl std::error::Error for GameBoyCartridgeError {}

/// Mapper registers, kept as written (masked to the bits the MBC stores,
/// except MBC3's select) and translated where they are used.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
struct Registers {
    ram_enabled: bool,
    /// The ROM bank register for 4000–7FFF.
    rom_bank: u16,
    /// MBC1's second bank register, MBC3's RAM bank or RTC select as
    /// written, or MBC5's RAM bank register.
    secondary: u8,
    /// MBC1 banking mode 1.
    advanced: bool,
    /// The Game Boy Camera's A000 register, which keeps its low three bits.
    /// Bit 0 is set while a capture runs.
    camera_trigger: u8,
}

impl Registers {
    fn power_on(mapper: GameBoyMapper) -> Self {
        Self {
            // MBC1, MBC2 and MBC3 store 0 and read bank 1 through their
            // 00→01 translation. Pan Docs gives no MBC5 power-on bank; MBC5
            // starts at bank 1 here so that every MBC maps bank 1 at power
            // on, as Mupen64Plus's `gb_cart.c` also does. Unqualified.
            // The camera maps bank 1 at power on (Pan Docs).
            rom_bank: u16::from(matches!(
                mapper,
                GameBoyMapper::Mbc5 | GameBoyMapper::PocketCamera
            )),
            ..Self::default()
        }
    }
}

struct RomHeader {
    mapper: GameBoyMapper,
    battery: bool,
    rumble: bool,
    has_clock: bool,
    ram_bytes: usize,
}

/// A Game Boy or Game Boy Color cartridge: its read-only ROM, its external
/// RAM and its mapper's register state.
#[derive(Clone, Eq)]
pub struct GameBoyCartridge {
    rom: Arc<[u8]>,
    rom_sha256: [u8; 32],
    mapper: GameBoyMapper,
    battery: bool,
    /// MBC5 rumble cartridges wire RAM bank bit 3 to the motor.
    rumble: bool,
    /// The MBC3 timer.
    clock: Option<Rtc>,
    /// External RAM, or MBC2's cells one per byte in the low four bits.
    ram: Box<[u8]>,
    registers: Registers,
}

/// The persisted form of [`GameBoyCartridge`], crate-private like the
/// snapshot's. The ROM is named by its digest and supplied again by the
/// restoring machine ([`GameBoyCartridge::adopt_rom`]).
#[derive(serde::Serialize, serde::Deserialize)]
#[serde(remote = "GameBoyCartridge")]
struct Persisted {
    #[serde(skip, default = "no_rom")]
    rom: Arc<[u8]>,
    rom_sha256: [u8; 32],
    mapper: GameBoyMapper,
    battery: bool,
    rumble: bool,
    clock: Option<Rtc>,
    ram: Box<[u8]>,
    registers: Registers,
}

fn no_rom() -> Arc<[u8]> {
    Arc::from([])
}

/// Serde adapter for an optional inserted cartridge (see [`Persisted`]).
pub(super) mod persisted {
    use super::{GameBoyCartridge, Persisted};
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    struct Borrowed<'a>(&'a GameBoyCartridge);

    impl Serialize for Borrowed<'_> {
        fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
            Persisted::serialize(self.0, serializer)
        }
    }

    #[derive(Deserialize)]
    #[serde(transparent)]
    struct Owned(#[serde(with = "Persisted")] GameBoyCartridge);

    pub(in crate::m1::si) fn serialize<S: Serializer>(
        value: &Option<GameBoyCartridge>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        value.as_ref().map(Borrowed).serialize(serializer)
    }

    pub(in crate::m1::si) fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Option<GameBoyCartridge>, D::Error> {
        Ok(Option::<Owned>::deserialize(deserializer)?.map(|Owned(cartridge)| cartridge))
    }
}

impl PartialEq for GameBoyCartridge {
    /// Cartridges are equal when their ROM digests and all other state are:
    /// comparing whole ROMs would read up to 8 MiB.
    fn eq(&self, other: &Self) -> bool {
        self.rom_sha256 == other.rom_sha256
            && self.rom.len() == other.rom.len()
            && self.mapper == other.mapper
            && self.battery == other.battery
            && self.rumble == other.rumble
            && self.clock == other.clock
            && self.ram == other.ram
            && self.registers == other.registers
    }
}

impl std::fmt::Debug for GameBoyCartridge {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("GameBoyCartridge")
            .field("rom_bytes", &self.rom.len())
            .field("mapper", &self.mapper)
            .field("battery", &self.battery)
            .field("ram_bytes", &self.ram.len())
            .field("rumble", &self.rumble)
            .field("clock", &self.clock)
            .field("registers", &self.registers)
            .finish_non_exhaustive()
    }
}

impl GameBoyCartridge {
    /// Take the ROM of `live`, the same cartridge mounted in the restoring
    /// machine, into decoded state that names it by digest. Refuses another
    /// ROM, and state whose mapper or RAM does not fit this ROM's header.
    pub(super) fn adopt_rom(&mut self, live: &Self) -> bool {
        let Ok(header) = Self::parse_rom_header(&live.rom) else {
            return false;
        };
        let fits = self.rom_sha256 == live.rom_sha256
            && self.mapper == header.mapper
            && self.battery == header.battery
            && self.rumble == header.rumble
            && self.clock.is_some() == header.has_clock
            && self.ram.len() == header.ram_bytes;
        if fits {
            self.rom = live.rom.clone();
        }
        fits
    }

    /// Validate a borrowed ROM image's header and length before mounting it.
    pub fn check_rom(rom: &[u8]) -> Result<(), GameBoyCartridgeError> {
        Self::parse_rom_header(rom).map(|_| ())
    }

    fn parse_rom_header(rom: &[u8]) -> Result<RomHeader, GameBoyCartridgeError> {
        if rom.len() < HEADER_END {
            return Err(GameBoyCartridgeError::TooShort { bytes: rom.len() });
        }
        let code = rom[CARTRIDGE_TYPE];
        // Pan Docs, The Cartridge Header, 0147.
        let (mapper, has_ram, battery) = match code {
            0x00 => (GameBoyMapper::RomOnly, false, false),
            0x08 => (GameBoyMapper::RomOnly, true, false),
            0x09 => (GameBoyMapper::RomOnly, true, true),
            0x01 => (GameBoyMapper::Mbc1, false, false),
            0x02 => (GameBoyMapper::Mbc1, true, false),
            0x03 => (GameBoyMapper::Mbc1, true, true),
            0x05 => (GameBoyMapper::Mbc2, true, false),
            0x06 => (GameBoyMapper::Mbc2, true, true),
            0x0f => (GameBoyMapper::Mbc3, false, true),
            0x10 => (GameBoyMapper::Mbc3, true, true),
            0x11 => (GameBoyMapper::Mbc3, false, false),
            0x12 => (GameBoyMapper::Mbc3, true, false),
            0x13 => (GameBoyMapper::Mbc3, true, true),
            0x19 | 0x1c => (GameBoyMapper::Mbc5, false, false),
            0x1a | 0x1d => (GameBoyMapper::Mbc5, true, false),
            0x1b | 0x1e => (GameBoyMapper::Mbc5, true, true),
            0xfc => (GameBoyMapper::PocketCamera, true, true),
            code => return Err(GameBoyCartridgeError::UnsupportedType { code }),
        };
        let rom_code = rom[ROM_SIZE];
        if rom_code > 8 {
            return Err(GameBoyCartridgeError::UnsupportedRomSize { code: rom_code });
        }
        let rom_bytes = 0x8000 << rom_code;
        if rom.len() != rom_bytes {
            return Err(GameBoyCartridgeError::RomSizeMismatch {
                header: rom_bytes,
                actual: rom.len(),
            });
        }
        let ram_bytes = if mapper == GameBoyMapper::Mbc2 {
            MBC2_RAM_CELLS
        } else if has_ram {
            match rom[RAM_SIZE] {
                0 => 0,
                // Pan Docs lists $01 as unused; other references give it
                // 2 KiB, which this follows.
                1 => 0x800,
                2 => 0x2000,
                3 => 0x8000,
                4 => 0x2_0000,
                5 => 0x1_0000,
                code => return Err(GameBoyCartridgeError::UnsupportedRamSize { code }),
            }
        } else {
            0
        };
        Ok(RomHeader {
            mapper,
            battery: battery && ram_bytes != 0,
            rumble: (0x1c..=0x1e).contains(&code),
            has_clock: matches!(code, 0x0f | 0x10),
            ram_bytes,
        })
    }

    /// Mount a cartridge from its ROM image and, for a cartridge with
    /// battery-backed RAM, its save. Without a save the RAM starts at zero.
    /// The mapper starts in its power-on state, and an MBC3 timer at day 0,
    /// 00:00:00; [`Self::with_clock`] sets it.
    pub fn new(rom: Arc<[u8]>, save: Option<Box<[u8]>>) -> Result<Self, GameBoyCartridgeError> {
        let RomHeader {
            mapper,
            battery,
            rumble,
            has_clock,
            ram_bytes,
        } = Self::parse_rom_header(&rom)?;
        let ram = match save {
            None => vec![0; ram_bytes].into_boxed_slice(),
            Some(_) if !battery => return Err(GameBoyCartridgeError::UnexpectedSave),
            Some(save) if save.len() != ram_bytes => {
                return Err(GameBoyCartridgeError::SaveSizeMismatch {
                    expected: ram_bytes,
                    actual: save.len(),
                });
            }
            Some(mut save) => {
                if mapper == GameBoyMapper::Mbc2 {
                    save.iter_mut().for_each(|cell| *cell &= 0x0f);
                }
                save
            }
        };
        Ok(Self {
            rom_sha256: Sha256::digest(&rom).into(),
            rom,
            mapper,
            battery,
            rumble,
            clock: has_clock.then(|| Rtc::new(GameBoyClock::default())),
            ram,
            registers: Registers::power_on(mapper),
        })
    }

    /// Set the MBC3 timer's running counters. Its latched copy takes them
    /// too, and it counts from the guest time at which the cartridge is
    /// inserted.
    pub fn with_clock(mut self, clock: GameBoyClock) -> Result<Self, GameBoyCartridgeError> {
        if self.clock.is_none() {
            return Err(GameBoyCartridgeError::NoClock);
        }
        if !clock.is_representable() {
            return Err(GameBoyCartridgeError::InvalidClock);
        }
        self.clock = Some(Rtc::new(clock));
        Ok(self)
    }

    /// The MBC3 timer's running counters at guest `time`, or `None` without
    /// a timer. For a cartridge in a machine, `time` is the machine's. A new
    /// cartridge counts from tick 0 and a copy from its last update; for an
    /// earlier `time` this returns the counters as of that update. An adapter persists the
    /// clock through this, since [`Self::save`] holds only RAM (a type 0x0F
    /// cartridge has a timer and no RAM).
    pub fn clock_at(&self, time: GuestTime) -> Option<GameBoyClock> {
        Some(self.clock.as_ref()?.at(time))
    }

    /// Count the timer up to `time`, the machine's guest time, before the
    /// cartridge leaves that machine, so that it keeps the time it counted.
    /// Inserting a cartridge counts on from the insertion without counting
    /// the gap, so a copy taken from a machine and inserted again needs
    /// this first. The anchor is part of equality and the state digest.
    pub fn settle_clock(&mut self, time: GuestTime) {
        if let Some(clock) = &mut self.clock {
            clock.advance(time);
        }
    }

    /// The cartridge entered a machine at `time`: its timer counts from there.
    pub(super) fn insert(&mut self, time: GuestTime) {
        self.reset();
        if let Some(clock) = &mut self.clock {
            clock.rebase(time);
        }
    }

    pub fn mapper(&self) -> GameBoyMapper {
        self.mapper
    }

    /// SHA-256 of the ROM image, which identifies the mounted cartridge.
    pub fn rom_sha256(&self) -> &[u8; 32] {
        &self.rom_sha256
    }

    /// Share only the immutable image when booting an isolated replay.
    pub fn rom(&self) -> Arc<[u8]> {
        self.rom.clone()
    }

    /// A reset preserves even unbacked RAM, unlike a cold mount.
    pub fn volatile_ram(&self) -> Option<&[u8]> {
        (!self.battery && !self.ram.is_empty()).then_some(&self.ram)
    }

    /// Supply the retained RAM to a fresh cartridge for a recorded reset.
    pub fn with_volatile_ram(mut self, ram: &[u8]) -> Option<Self> {
        if self.volatile_ram()?.len() != ram.len()
            || (self.mapper == GameBoyMapper::Mbc2 && ram.iter().any(|b| *b > 15))
        {
            return None;
        }
        self.ram.copy_from_slice(ram);
        Some(self)
    }

    /// A reset clears the latch command but keeps its last reading.
    pub fn latched_clock(&self) -> Option<[u8; 5]> {
        self.clock.as_ref().map(Rtc::latched)
    }

    /// Restore that reading independently of the running counters.
    pub fn with_latched_clock(mut self, registers: [u8; 5]) -> Option<Self> {
        self.clock.as_mut()?.set_latched(registers).then_some(self)
    }

    /// Committed battery-backed RAM, or `None` for a cartridge without it.
    /// MBC2 RAM has one byte per four-bit cell.
    pub fn save(&self) -> Option<&[u8]> {
        self.battery.then_some(&*self.ram)
    }

    /// A running timer can differ by less than a second even when the save
    /// files match. Require the full timer at the same guest tick, including
    /// its anchor and latch state. Mapper selection is guest execution state.
    pub(crate) fn same_progress(&self, other: &Self, same_tick: bool) -> bool {
        self.save() == other.save()
            && self.clock == other.clock
            && (self.clock.is_none() || same_tick)
    }

    /// The cartridge lost power or its reset line was asserted: the mapper
    /// registers return to their power-on values. RAM keeps its contents.
    pub(super) fn reset(&mut self) {
        self.registers = Registers::power_on(self.mapper);
        if let Some(clock) = &mut self.clock {
            clock.reset();
        }
    }

    /// The RTC register at A000–BFFF, when RAM and timer access is enabled
    /// and the MBC3 select names one.
    fn rtc_select(&self) -> Option<u8> {
        let select = self.registers.secondary;
        (self.clock.is_some()
            && self.registers.ram_enabled
            && (MBC3_RTC_SELECT..=0x0c).contains(&select))
        .then_some(select)
    }

    fn rom_byte(&self, bank: usize, address: u16) -> u8 {
        // ROM sizes are powers of two, so masking wraps a bank number to
        // the banks present, as Pan Docs describes for unused bank bits.
        let offset = bank * ROM_BANK_BYTES + usize::from(address) % ROM_BANK_BYTES;
        self.rom[offset & (self.rom.len() - 1)]
    }

    fn ram_offset(&self, bank: usize, address: u16) -> Option<usize> {
        if !self.ram_accessible() || self.ram.is_empty() {
            return None;
        }
        let offset = bank * RAM_BANK_BYTES + usize::from(address) % RAM_BANK_BYTES;
        Some(offset & (self.ram.len() - 1))
    }

    fn ram_accessible(&self) -> bool {
        // A cartridge without an MBC wires its RAM straight to the bus.
        self.mapper == GameBoyMapper::RomOnly || self.registers.ram_enabled
    }

    /// The Game Boy Camera is capturing: the guest wrote bit 0 of A000 and
    /// has not cleared it. RAM reads zero meanwhile, as Pan Docs describes
    /// for a running capture. Real hardware finishes after Pan Docs' cycle
    /// count and writes the image into battery-backed RAM bank 0; finishing
    /// here would invent that image in the user's save, so this lasts until
    /// the guest stops it or the cartridge is reset.
    pub fn camera_capturing(&self) -> bool {
        self.mapper == GameBoyMapper::PocketCamera && self.registers.camera_trigger & 1 != 0
    }

    /// The camera's A000–BFFF window: a register, when bit 4 of the bank
    /// register selects them, else the offset of the RAM byte. Pan Docs:
    /// RAM reads are always enabled, and the registers repeat every 0x80
    /// bytes.
    fn camera_window(&self, address: u16) -> Result<usize, u16> {
        let select = self.registers.secondary;
        if select & 0x10 != 0 {
            return Err(address & 0x7f);
        }
        let offset =
            usize::from(select & 0x0f) * RAM_BANK_BYTES + usize::from(address) % RAM_BANK_BYTES;
        // RAM sizes are powers of two; an image without RAM has no bytes.
        Ok(offset & self.ram.len().saturating_sub(1))
    }

    /// The RAM bank mapped at A000–BFFF, or `None` when MBC3 maps an RTC
    /// register there instead.
    fn ram_bank(&self) -> Option<usize> {
        let registers = self.registers;
        match self.mapper {
            GameBoyMapper::RomOnly | GameBoyMapper::Mbc2 => Some(0),
            GameBoyMapper::Mbc1 => Some(if registers.advanced {
                usize::from(registers.secondary)
            } else {
                0
            }),
            // Values from 0x0D select neither RAM nor an RTC register, as in
            // Mupen64Plus's `gb_cart.c`; Pan Docs lists only 00–07 and 08–0C.
            // Reading open bus there is Pinch64's choice.
            GameBoyMapper::Mbc3 => {
                (registers.secondary < MBC3_RTC_SELECT).then_some(usize::from(registers.secondary))
            }
            // Pan Docs: a rumble cartridge wires bit 3 to the motor instead.
            GameBoyMapper::Mbc5 if self.rumble => Some(usize::from(registers.secondary & 7)),
            GameBoyMapper::Mbc5 => Some(usize::from(registers.secondary)),
            GameBoyMapper::PocketCamera => unreachable!("the camera maps RAM in camera_window"),
        }
    }

    fn rom_bank(&self, address: u16) -> usize {
        let registers = self.registers;
        let low_half = address < ROM_BANK_BYTES as u16;
        match self.mapper {
            GameBoyMapper::RomOnly => usize::from(!low_half),
            GameBoyMapper::Mbc1 => {
                // The 00→01 translation looks at the 5-bit register alone.
                let upper = usize::from(registers.secondary) << 5;
                if low_half {
                    if registers.advanced { upper } else { 0 }
                } else {
                    upper | usize::from(registers.rom_bank.max(1))
                }
            }
            GameBoyMapper::Mbc2 | GameBoyMapper::Mbc3 => {
                if low_half {
                    0
                } else {
                    usize::from(registers.rom_bank.max(1))
                }
            }
            // Pan Docs: 4000–7FFF can map any bank, bank 0 included.
            GameBoyMapper::Mbc5 | GameBoyMapper::PocketCamera => {
                if low_half {
                    0
                } else {
                    usize::from(registers.rom_bank)
                }
            }
        }
    }

    /// Read one byte at a Game Boy cartridge-bus address.
    pub(super) fn read(&self, address: u16) -> u8 {
        match address {
            0x0000..0x8000 => self.rom_byte(self.rom_bank(address), address),
            0xa000..0xc000 if self.mapper == GameBoyMapper::PocketCamera => {
                match self.camera_window(address) {
                    // Only A000 reads back; the others read zero (Pan Docs).
                    Err(0) => self.registers.camera_trigger,
                    Err(_) => 0,
                    Ok(_) if self.camera_capturing() => 0,
                    Ok(offset) => self.ram.get(offset).copied().unwrap_or(OPEN_BUS),
                }
            }
            0xa000..0xc000 => {
                if let Some(select) = self.rtc_select() {
                    return self.clock.as_ref().expect("a timer").read(select);
                }
                let Some(offset) = self
                    .ram_bank()
                    .and_then(|bank| self.ram_offset(bank, address))
                else {
                    // Disabled or absent RAM, or an MBC3 RTC register on a
                    // cartridge without the timer.
                    return OPEN_BUS;
                };
                if self.mapper == GameBoyMapper::Mbc2 {
                    // Pan Docs leaves the upper four bits undefined.
                    OPEN_BUS & 0xf0 | self.ram[offset]
                } else {
                    self.ram[offset]
                }
            }
            // The console decodes 8000–9FFF (VRAM) and C000–FFFF itself, so
            // no cartridge device drives these addresses.
            _ => OPEN_BUS,
        }
    }

    /// Write one byte at a Game Boy cartridge-bus address at guest `time`.
    pub(super) fn write(&mut self, address: u16, value: u8, time: GuestTime) {
        match address {
            0x0000..0x8000 => self.write_register(address, value, time),
            0xa000..0xc000 if self.mapper == GameBoyMapper::PocketCamera => {
                match self.camera_window(address) {
                    // A001–A035 configure the sensor and the dithering
                    // matrix for a capture, which is not modeled.
                    Err(0) => self.registers.camera_trigger = value & 7,
                    Err(_) => {}
                    Ok(_) if self.camera_capturing() || !self.registers.ram_enabled => {}
                    Ok(offset) => {
                        if let Some(byte) = self.ram.get_mut(offset) {
                            *byte = value;
                        }
                    }
                }
            }
            0xa000..0xc000 => {
                if let Some(select) = self.rtc_select() {
                    let clock = self.clock.as_mut().expect("a timer");
                    clock.write(select, value, time);
                    return;
                }
                let Some(offset) = self
                    .ram_bank()
                    .and_then(|bank| self.ram_offset(bank, address))
                else {
                    return;
                };
                self.ram[offset] = if self.mapper == GameBoyMapper::Mbc2 {
                    value & 0x0f
                } else {
                    value
                };
            }
            _ => {}
        }
    }

    fn write_register(&mut self, address: u16, value: u8, time: GuestTime) {
        let registers = &mut self.registers;
        // Every MBC enables RAM for a value whose low four bits are A.
        let ram_enable = value & 0x0f == 0x0a;
        match (self.mapper, address >> 13) {
            (GameBoyMapper::RomOnly, _) => {}
            (GameBoyMapper::Mbc2, 0 | 1) => {
                // Address bit 8 chooses the register.
                if address & 0x100 == 0 {
                    registers.ram_enabled = ram_enable;
                } else {
                    registers.rom_bank = u16::from(value & 0x0f);
                }
            }
            (GameBoyMapper::Mbc2, _) => {}
            (_, 0) => registers.ram_enabled = ram_enable,
            (GameBoyMapper::Mbc1, 1) => registers.rom_bank = u16::from(value & 0x1f),
            (GameBoyMapper::Mbc1, 2) => registers.secondary = value & 3,
            (GameBoyMapper::Mbc1, _) => registers.advanced = value & 1 != 0,
            (GameBoyMapper::Mbc3, 1) => registers.rom_bank = u16::from(value & 0x7f),
            (GameBoyMapper::Mbc3, 2) => registers.secondary = value,
            // Latching the clock has no effect without the timer.
            (GameBoyMapper::Mbc3, _) => {
                if let Some(clock) = &mut self.clock {
                    clock.latch(value, time);
                }
            }
            (GameBoyMapper::Mbc5, 1) => {
                registers.rom_bank = if address < 0x3000 {
                    registers.rom_bank & 0x100 | u16::from(value)
                } else {
                    registers.rom_bank & 0xff | u16::from(value & 1) << 8
                };
            }
            (GameBoyMapper::Mbc5, 2) => registers.secondary = value & 0x0f,
            (GameBoyMapper::Mbc5, _) => {}
            // Pan Docs defines bank values 00-3F and selects with bit 4;
            // dropping the other bits (so 0x20-0x2F map RAM) is Pinch64's
            // choice. RAM writes are accepted after 0x0A, although Pan Docs
            // gates them on the cartridge's PHI pin, which the Transfer Pak
            // may not drive (unqualified).
            (GameBoyMapper::PocketCamera, 1) => registers.rom_bank = u16::from(value & 0x3f),
            (GameBoyMapper::PocketCamera, 2) => registers.secondary = value & 0x1f,
            (GameBoyMapper::PocketCamera, _) => {}
        }
    }

    /// Encode the media identity and every guest-visible state.
    pub(super) fn encode(&self, output: &mut Vec<u8>) {
        output.extend(self.rom_sha256);
        output.push(match self.mapper {
            GameBoyMapper::RomOnly => 0,
            GameBoyMapper::Mbc1 => 1,
            GameBoyMapper::Mbc2 => 2,
            GameBoyMapper::Mbc3 => 3,
            GameBoyMapper::Mbc5 => 5,
            GameBoyMapper::PocketCamera => 0xfc,
        });
        output.push(u8::from(self.battery));
        output.push(u8::from(self.rumble));
        let registers = self.registers;
        output.push(u8::from(registers.ram_enabled));
        output.extend(registers.rom_bank.to_be_bytes());
        output.push(registers.secondary);
        output.push(u8::from(registers.advanced));
        output.push(registers.camera_trigger);
        output.extend((self.ram.len() as u32).to_be_bytes());
        output.extend(&self.ram);
        output.push(u8::from(self.clock.is_some()));
        if let Some(clock) = &self.clock {
            clock.encode(output);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{GameBoyCartridge, GameBoyCartridgeError, GameBoyMapper};
    use crate::GuestTime;

    const T: GuestTime = GuestTime::from_ticks(0);

    /// A ROM whose every byte names its 16 KiB bank, with a header.
    fn rom(cartridge_type: u8, rom_code: u8, ram_code: u8) -> std::sync::Arc<[u8]> {
        let banks = 2 << rom_code;
        let mut bytes: Vec<u8> = (0..banks)
            .flat_map(|bank| std::iter::repeat_n(bank as u8, 0x4000))
            .collect();
        bytes[0x147] = cartridge_type;
        bytes[0x148] = rom_code;
        bytes[0x149] = ram_code;
        bytes.into()
    }

    #[test]
    fn the_header_selects_the_mapper_and_save_size() {
        let cartridge = GameBoyCartridge::new(rom(0x13, 6, 3), None).unwrap();
        assert_eq!(cartridge.mapper(), GameBoyMapper::Mbc3);
        assert_eq!(cartridge.save().map(<[u8]>::len), Some(0x8000));
        let cartridge = GameBoyCartridge::new(rom(0x06, 3, 0), None).unwrap();
        assert_eq!(cartridge.save().map(<[u8]>::len), Some(512));
        let cartridge = GameBoyCartridge::new(rom(0x12, 1, 2), None).unwrap();
        assert_eq!(
            cartridge.save(),
            None,
            "RAM without a battery is not a save"
        );
    }

    #[test]
    fn unsupported_or_inconsistent_images_are_refused() {
        assert_eq!(
            GameBoyCartridge::new(vec![0; 0x100].into(), None),
            Err(GameBoyCartridgeError::TooShort { bytes: 0x100 })
        );
        assert_eq!(
            GameBoyCartridge::new(rom(0xfe, 6, 3), None),
            Err(GameBoyCartridgeError::UnsupportedType { code: 0xfe })
        );
        let mut short = rom(0x01, 2, 0).to_vec();
        short.truncate(0x8000);
        assert_eq!(
            GameBoyCartridge::new(short.into(), None),
            Err(GameBoyCartridgeError::RomSizeMismatch {
                header: 0x2_0000,
                actual: 0x8000
            })
        );
        assert_eq!(
            GameBoyCartridge::new(rom(0x03, 2, 2), Some(vec![0; 0x2001].into())),
            Err(GameBoyCartridgeError::SaveSizeMismatch {
                expected: 0x2000,
                actual: 0x2001
            })
        );
        assert_eq!(
            GameBoyCartridge::new(rom(0x02, 2, 2), Some(vec![0; 0x2000].into())),
            Err(GameBoyCartridgeError::UnexpectedSave)
        );
    }

    /// A Game Boy Camera: 1 MiB of ROM and 128 KiB of RAM, as the cartridge
    /// header declares, with each RAM bank's bytes naming the bank.
    fn camera() -> GameBoyCartridge {
        let save: Vec<u8> = (0..16u8)
            .flat_map(|bank| std::iter::repeat_n(0x80 | bank, 0x2000))
            .collect();
        GameBoyCartridge::new(rom(0xfc, 5, 4), Some(save.into())).unwrap()
    }

    #[test]
    fn the_camera_banks_rom_and_its_saved_photos() {
        let mut cartridge = camera();
        assert_eq!(cartridge.mapper(), GameBoyMapper::PocketCamera);
        assert_eq!(cartridge.save().map(<[u8]>::len), Some(0x2_0000));
        // Bank 1 at power on, and any bank, 0 included, after a write.
        assert_eq!(cartridge.read(0x4000), 1);
        cartridge.write(0x2000, 0x3f, T);
        assert_eq!(cartridge.read(0x7fff), 0x3f);
        cartridge.write(0x2000, 0, T);
        assert_eq!(cartridge.read(0x4000), 0);
        assert_eq!(cartridge.read(0x0000), 0);
        // RAM reads need no enable; bank 0 is mapped at power on.
        assert_eq!(cartridge.read(0xa000), 0x80);
        cartridge.write(0x4000, 0x0f, T);
        assert_eq!(cartridge.read(0xbfff), 0x8f);
        // Writes need 0x0A.
        cartridge.write(0xa123, 0x55, T);
        assert_eq!(cartridge.read(0xa123), 0x8f);
        cartridge.write(0x0000, 0x0a, T);
        cartridge.write(0xa123, 0x55, T);
        assert_eq!(cartridge.read(0xa123), 0x55);
        assert_eq!(cartridge.save().unwrap()[15 * 0x2000 + 0x123], 0x55);
    }

    #[test]
    fn camera_registers_take_writes_without_ram_enable_and_count_in_the_digest() {
        let mut cartridge = camera();
        cartridge.write(0x4000, 0x10, T);
        let mut idle = Vec::new();
        cartridge.encode(&mut idle);
        cartridge.write(0xa000, 1, T);
        assert!(cartridge.camera_capturing());
        assert_eq!(cartridge.read(0xa000), 1);
        let mut capturing = Vec::new();
        cartridge.encode(&mut capturing);
        assert_ne!(idle, capturing);
        cartridge.write(0xa000, 0, T);
        let mut stopped = Vec::new();
        cartridge.encode(&mut stopped);
        assert_eq!(idle, stopped);
        // A disable after an enable stops RAM writes again.
        cartridge.write(0x4000, 0, T);
        cartridge.write(0x0000, 0x0a, T);
        cartridge.write(0x0000, 0x00, T);
        cartridge.write(0xa000, 0x55, T);
        assert_eq!(cartridge.read(0xa000), 0x80);
        // A camera image without RAM reads open bus and ignores writes.
        let mut bare = GameBoyCartridge::new(rom(0xfc, 5, 0), None).unwrap();
        assert_eq!(bare.save(), None);
        bare.write(0x0000, 0x0a, T);
        bare.write(0xa000, 0x12, T);
        assert_eq!(bare.read(0xa000), 0xff);
    }

    #[test]
    fn the_camera_registers_read_back_only_a000_and_a_capture_never_finishes() {
        let mut cartridge = camera();
        cartridge.write(0x0000, 0x0a, T);
        // Bit 4 selects the registers, repeated every 0x80 bytes.
        cartridge.write(0x4000, 0x10, T);
        assert_eq!(cartridge.read(0xa000), 0);
        cartridge.write(0xa080, 0xfe, T);
        assert_eq!(cartridge.read(0xa000), 6, "A000 keeps its low three bits");
        cartridge.write(0xa001, 0xff, T);
        assert_eq!(cartridge.read(0xa001), 0, "A001-A035 are write-only");
        assert!(!cartridge.camera_capturing());
        // Starting a capture: A000 bit 0 stays set, and RAM reads zero and
        // ignores writes until the guest stops it.
        let before = cartridge.save().unwrap().to_vec();
        cartridge.write(0xa000, 0x01, T);
        assert!(cartridge.camera_capturing());
        assert_eq!(cartridge.read(0xb000), 1);
        cartridge.write(0x4000, 0x02, T);
        assert_eq!(cartridge.read(0xa000), 0);
        cartridge.write(0xa000, 0x33, T);
        cartridge.write(0x4000, 0x13, T);
        assert_eq!(cartridge.read(0xa000) & 1, 1);
        cartridge.write(0xa000, 0, T);
        cartridge.write(0x4000, 0x02, T);
        assert_eq!(cartridge.read(0xa000), 0x82);
        assert_eq!(cartridge.save().unwrap(), before.as_slice());
        // A reset stops a capture too.
        cartridge.write(0x4000, 0x10, T);
        cartridge.write(0xa000, 1, T);
        cartridge.reset();
        assert!(!cartridge.camera_capturing());
        assert_eq!(cartridge.read(0xa000), 0x80, "bank 0 after reset");
    }

    #[test]
    fn borrowed_rom_check_reports_header_errors_in_order() {
        use GameBoyCartridgeError::{
            RomSizeMismatch, TooShort, UnsupportedRamSize, UnsupportedRomSize, UnsupportedType,
        };

        let mut image = vec![0; 0x8000];
        image[0x147..=0x149].copy_from_slice(&[0xfe, 9, 6]);
        assert_eq!(
            GameBoyCartridge::check_rom(&image[..0x14f]),
            Err(TooShort { bytes: 0x14f })
        );
        assert_eq!(
            GameBoyCartridge::check_rom(&image),
            Err(UnsupportedType { code: 0xfe })
        );
        image[0x147] = 0x03;
        assert_eq!(
            GameBoyCartridge::check_rom(&image),
            Err(UnsupportedRomSize { code: 9 })
        );
        image[0x148] = 1;
        assert_eq!(
            GameBoyCartridge::check_rom(&image),
            Err(RomSizeMismatch {
                header: 0x1_0000,
                actual: 0x8000,
            })
        );
        image[0x148] = 0;
        assert_eq!(
            GameBoyCartridge::check_rom(&image),
            Err(UnsupportedRamSize { code: 6 })
        );
        image[0x147] = 0x06;
        assert_eq!(GameBoyCartridge::check_rom(&image), Ok(()));
    }

    #[test]
    fn mbc1_translates_bank_zero_and_uses_the_upper_bits_by_mode() {
        // 2 MiB: 128 banks, so the second register extends the ROM bank.
        let mut cartridge = GameBoyCartridge::new(rom(0x01, 6, 0), None).unwrap();
        assert_eq!(cartridge.read(0x4000), 1);
        cartridge.write(0x2000, 0xe0, T); // the five low bits are 0
        assert_eq!(cartridge.read(0x4000), 1);
        cartridge.write(0x4000, 1, T);
        // Pan Docs: bank $20 reads as $21 in 4000–7FFF.
        assert_eq!(cartridge.read(0x4000), 0x21);
        assert_eq!(cartridge.read(0x0000), 0, "mode 0 keeps bank 0 low");
        cartridge.write(0x6000, 1, T);
        assert_eq!(cartridge.read(0x0000), 0x20);
        // A 256 KiB cart masks the register, so bank $10 maps bank 0.
        let mut small = GameBoyCartridge::new(rom(0x01, 3, 0), None).unwrap();
        small.write(0x2000, 0x10, T);
        assert_eq!(small.read(0x4000), 0);
    }

    #[test]
    fn mbc1_ram_needs_enable_and_banks_only_in_mode_1() {
        let mut cartridge = GameBoyCartridge::new(rom(0x03, 2, 3), None).unwrap();
        cartridge.write(0xa000, 0x55, T);
        assert_eq!(cartridge.read(0xa000), 0xff);
        cartridge.write(0x0000, 0x1a, T); // only the low nibble counts
        cartridge.write(0x4000, 2, T);
        cartridge.write(0xa000, 0x55, T);
        assert_eq!(cartridge.save().unwrap()[0], 0x55, "mode 0 maps bank 0");
        cartridge.write(0x6000, 1, T);
        cartridge.write(0xa001, 0x66, T);
        assert_eq!(cartridge.save().unwrap()[0x4001], 0x66);
        cartridge.write(0x0000, 0x00, T);
        assert_eq!(cartridge.read(0xa001), 0xff);
    }

    #[test]
    fn mbc2_decodes_address_bit_8_and_stores_nibbles() {
        let mut cartridge = GameBoyCartridge::new(rom(0x06, 3, 0), None).unwrap();
        cartridge.write(0x2000, 0x0a, T); // bit 8 clear: RAM enable
        assert_eq!(cartridge.read(0x4000), 1);
        cartridge.write(0x2100, 0x05, T);
        assert_eq!(cartridge.read(0x4000), 5);
        cartridge.write(0x0100, 0x00, T);
        assert_eq!(cartridge.read(0x4000), 1, "bank 0 reads as bank 1");
        cartridge.write(0xa003, 0xab, T);
        // Cells repeat every 512 bytes; the upper nibble is undefined.
        assert_eq!(cartridge.read(0xa203), 0xfb);
        assert_eq!(cartridge.save().unwrap()[3], 0x0b);
    }

    #[test]
    fn mbc3_maps_seven_bit_rom_banks_and_four_ram_banks() {
        let mut cartridge = GameBoyCartridge::new(rom(0x13, 6, 3), None).unwrap();
        cartridge.write(0x2000, 0x20, T);
        assert_eq!(cartridge.read(0x7fff), 0x20, "MBC3 reaches bank $20");
        cartridge.write(0x2000, 0, T);
        assert_eq!(cartridge.read(0x4000), 1);
        cartridge.write(0x0000, 0x0a, T);
        cartridge.write(0x4000, 3, T);
        cartridge.write(0xbfff, 0x77, T);
        assert_eq!(cartridge.save().unwrap()[0x7fff], 0x77);
        // RTC select without the timer, or a value from 0x10, reads open
        // bus and keeps RAM intact.
        for select in [0x08, 0x13] {
            cartridge.write(0x4000, select, T);
            cartridge.write(0xbfff, 0x11, T);
            assert_eq!(cartridge.read(0xbfff), 0xff);
        }
        assert_eq!(cartridge.save().unwrap()[0x7fff], 0x77);
    }

    #[test]
    fn mbc5_has_a_nine_bit_rom_bank_and_a_real_bank_zero() {
        let mut cartridge = GameBoyCartridge::new(rom(0x1b, 8, 4), None).unwrap();
        assert_eq!(cartridge.read(0x4000), 1);
        cartridge.write(0x2000, 0, T);
        assert_eq!(cartridge.read(0x4000), 0);
        cartridge.write(0x2000, 0x34, T);
        cartridge.write(0x3000, 0xff, T); // only bit 0 counts
        assert_eq!(cartridge.read(0x4000), 0x34, "bank $134 holds byte $34");
        cartridge.write(0x0000, 0x0a, T);
        cartridge.write(0x4000, 0x0f, T);
        cartridge.write(0xa000, 0x99, T);
        assert_eq!(cartridge.save().unwrap()[0xf * 0x2000], 0x99);
    }

    #[test]
    fn mbc5_rumble_cartridges_drop_ram_bank_bit_3() {
        let mut cartridge = GameBoyCartridge::new(rom(0x1e, 1, 4), None).unwrap();
        cartridge.write(0x0000, 0x0a, T);
        cartridge.write(0x4000, 0x0b, T); // motor on, RAM bank 3
        cartridge.write(0xa000, 0x42, T);
        assert_eq!(cartridge.save().unwrap()[3 * 0x2000], 0x42);
        assert_eq!(cartridge.save().unwrap()[0xb * 0x2000], 0);
    }

    #[test]
    fn mbc3_timer_types_mount_with_a_clock_hidden_while_ram_is_disabled() {
        use super::super::game_boy_clock::GameBoyClock;
        let timer = GameBoyCartridge::new(rom(0x0f, 6, 0), None).unwrap();
        assert_eq!(timer.mapper(), GameBoyMapper::Mbc3);
        assert_eq!(timer.save(), None, "0x0F has a timer and no RAM");
        assert!(timer.clock_at(T).is_some());
        let with_ram = GameBoyCartridge::new(rom(0x10, 6, 3), None).unwrap();
        assert_eq!(with_ram.save().map(<[u8]>::len), Some(0x8000));
        assert_eq!(
            GameBoyCartridge::new(rom(0x13, 6, 3), None)
                .unwrap()
                .with_clock(GameBoyClock::default()),
            Err(GameBoyCartridgeError::NoClock)
        );
        let late = GameBoyClock {
            subsecond_ticks: super::super::game_boy_clock::GUEST_TICKS_PER_SECOND,
            ..GameBoyClock::default()
        };
        assert_eq!(
            timer.clone().with_clock(late),
            Err(GameBoyCartridgeError::InvalidClock)
        );
        let hours = GameBoyClock {
            hours: 32,
            ..GameBoyClock::default()
        };
        assert_eq!(
            timer.clone().with_clock(hours),
            Err(GameBoyCartridgeError::InvalidClock)
        );
        let mut cartridge = timer
            .with_clock(GameBoyClock {
                seconds: 12,
                ..GameBoyClock::default()
            })
            .unwrap();
        cartridge.write(0x4000, 0x08, T);
        // Pan Docs: 0x0A enables RAM "and the RTC Registers".
        assert_eq!(cartridge.read(0xa000), 0xff);
        cartridge.write(0xa000, 40, T);
        assert_eq!(cartridge.clock_at(T).unwrap().seconds, 12);
        cartridge.write(0x0000, 0x0a, T);
        assert_eq!(cartridge.read(0xa000), 12);
    }

    #[test]
    fn the_digest_tells_clocks_apart() {
        use super::super::game_boy_clock::GameBoyClock;
        let encode = |cartridge: &GameBoyCartridge| {
            let mut bytes = Vec::new();
            cartridge.encode(&mut bytes);
            bytes
        };
        let timer = GameBoyCartridge::new(rom(0x0f, 6, 0), None).unwrap();
        let later = timer
            .clone()
            .with_clock(GameBoyClock {
                subsecond_ticks: 1,
                ..GameBoyClock::default()
            })
            .unwrap();
        assert_ne!(encode(&timer), encode(&later));
    }

    #[test]
    fn reset_restores_power_on_registers_and_keeps_ram() {
        let mut cartridge =
            GameBoyCartridge::new(rom(0x03, 2, 2), Some(vec![7; 0x2000].into())).unwrap();
        cartridge.write(0x0000, 0x0a, T);
        cartridge.write(0x2000, 3, T);
        cartridge.write(0xa000, 9, T);
        cartridge.reset();
        assert_eq!(cartridge.read(0x4000), 1);
        assert_eq!(cartridge.read(0xa000), 0xff);
        assert_eq!(&cartridge.save().unwrap()[..2], [9, 7]);
    }
}
