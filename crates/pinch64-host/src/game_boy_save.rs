// SPDX-License-Identifier: GPL-3.0-or-later

//! Game Boy save files for a Transfer Pak's cartridge.
//!
//! A file holds the cartridge's battery-backed RAM as the guest sees it (one
//! byte per four-bit cell for MBC2). For a cartridge with an MBC3 timer it
//! then holds a 48-byte clock footer in the layout BGB, VBA-M and SameBoy
//! use, so a save moves between those emulators and Pinch64:
//!
//! | Offset | Size | Contents |
//! |---|---|---|
//! | 0 | 20 | Running seconds, minutes, hours, day low and day high registers, one per little-endian 32-bit word |
//! | 20 | 20 | The latched copy of the same five registers |
//! | 40 | 8 | Little-endian Unix time of the write |
//!
//! A 44-byte footer with a 32-bit time, from older VBA versions, is also
//! read, and so is a file of RAM alone for a cartridge with a timer, as cart
//! readers and emulators that do not keep the clock write: its timer starts
//! at day 0, 00:00:00, as for a missing file. Either is written back in the
//! 48-byte form. The day high register holds bit 8 of the day counter in bit 0, the
//! halt flag in bit 6 and the day carry in bit 7.
//!
//! Pinch64 choices: reading ignores the latched copy (the guest latches again
//! before it reads), the subsecond (the footer has none) and the write time.
//! The clock counts guest time only, so the wall time that passes between
//! sessions does not advance it and a replay sees the same clock. Other
//! emulators add that time when they read a Pinch64 file; Pinch64 writes the
//! latched copy equal to the running counters. A movie [restart] instead
//! preserves the original latch in the copy and names the fractional
//! second separately. Only [mount_recorded] restores both.

use crate::script::Pak;
use pinch64_core::{GameBoyCartridge, GameBoyCartridgeError, GameBoyClock, GuestTime};
use std::fmt;
use std::sync::Arc;

/// Bytes of the clock footer that Pinch64 writes.
pub const CLOCK_FOOTER_BYTES: usize = 48;
/// Bytes of the older footer with a 32-bit time, which Pinch64 reads.
const SHORT_CLOCK_FOOTER_BYTES: usize = 44;
const REGISTERS: usize = 5;
const HALT: u8 = 0x40;
const DAY_CARRY: u8 = 0x80;

/// Why a Game Boy ROM and save file did not make a cartridge.
#[derive(Debug, PartialEq, Eq)]
pub enum GameBoySaveError {
    /// The ROM or the RAM part of the save was refused.
    Cartridge(GameBoyCartridgeError),
    /// The cartridge keeps neither RAM nor a clock, so it has no save file.
    NoSave,
    /// The file's length is neither the RAM's nor the RAM's with a clock
    /// footer.
    Length {
        ram: usize,
        clock: bool,
        actual: usize,
    },
}

impl fmt::Display for GameBoySaveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Cartridge(e) => e.fmt(f),
            Self::NoSave => f.write_str("this Game Boy cartridge keeps no save"),
            Self::Length {
                ram: 0,
                clock: true,
                actual,
            } => write!(
                f,
                "a save for this Game Boy cartridge holds a {CLOCK_FOOTER_BYTES}- or \
                 {SHORT_CLOCK_FOOTER_BYTES}-byte clock, not {actual} bytes"
            ),
            Self::Length {
                ram,
                clock: true,
                actual,
            } => write!(
                f,
                "a save for this Game Boy cartridge holds {ram} bytes of RAM, optionally \
                 followed by a {CLOCK_FOOTER_BYTES}- or {SHORT_CLOCK_FOOTER_BYTES}-byte clock, \
                 not {actual} bytes"
            ),
            Self::Length { ram, actual, .. } => write!(
                f,
                "a save for this Game Boy cartridge holds {ram} bytes, not {actual}"
            ),
        }
    }
}

impl std::error::Error for GameBoySaveError {}

impl From<GameBoyCartridgeError> for GameBoySaveError {
    fn from(e: GameBoyCartridgeError) -> Self {
        Self::Cartridge(e)
    }
}

fn has_clock(cartridge: &GameBoyCartridge) -> bool {
    cartridge.clock_at(GuestTime::default()).is_some()
}

/// Mount a Game Boy cartridge from its ROM and, if one exists, its save file.
/// Without a file, RAM starts at zero and a timer at day 0, 00:00:00.
pub fn mount(rom: Arc<[u8]>, file: Option<&[u8]>) -> Result<GameBoyCartridge, GameBoySaveError> {
    let blank = GameBoyCartridge::new(rom.clone(), None)?;
    let Some(file) = file else {
        return Ok(blank);
    };
    let ram = blank.save().map_or(0, <[u8]>::len);
    let clock = has_clock(&blank);
    if blank.save().is_none() && !clock {
        return Err(GameBoySaveError::NoSave);
    }
    // A clock cartridge without RAM needs the footer: an empty file says
    // nothing.
    let footer = file.len().checked_sub(ram).filter(|footer| {
        *footer == 0 && ram != 0
            || clock && [CLOCK_FOOTER_BYTES, SHORT_CLOCK_FOOTER_BYTES].contains(footer)
    });
    let Some(footer) = footer else {
        return Err(GameBoySaveError::Length {
            ram,
            clock,
            actual: file.len(),
        });
    };
    let (ram_bytes, footer_bytes) = file.split_at(ram);
    let cartridge = GameBoyCartridge::new(rom, (blank.save().is_some()).then(|| ram_bytes.into()))?;
    if footer == 0 {
        return Ok(cartridge);
    }
    // The low byte of each running register's word.
    let register = |index: usize| footer_bytes[index * 4];
    let high = register(4);
    let clock = GameBoyClock {
        seconds: register(0),
        minutes: register(1),
        hours: register(2),
        days: u16::from(register(3)) | u16::from(high & 1) << 8,
        halted: high & HALT != 0,
        day_carry: high & DAY_CARRY != 0,
        subsecond_ticks: 0,
    };
    // Bits a register does not hold read back as zero on hardware.
    let clock = GameBoyClock {
        seconds: clock.seconds & 0x3f,
        minutes: clock.minutes & 0x3f,
        hours: clock.hours & 0x1f,
        ..clock
    };
    Ok(cartridge.with_clock(clock)?)
}

/// The save file for `cartridge` at guest `time` (the machine's time for a
/// mounted cartridge), written at Unix time `written_at`, or `None` for a
/// cartridge that keeps neither RAM nor a clock.
pub fn file(cartridge: &GameBoyCartridge, time: GuestTime, written_at: u64) -> Option<Vec<u8>> {
    let clock = cartridge.clock_at(time);
    if cartridge.save().is_none() && clock.is_none() {
        return None;
    }
    let mut bytes = cartridge.save().unwrap_or_default().to_vec();
    if let Some(clock) = clock {
        let high = (clock.days >> 8) as u8 & 1
            | if clock.halted { HALT } else { 0 }
            | if clock.day_carry { DAY_CARRY } else { 0 };
        let registers: [u8; REGISTERS] = [
            clock.seconds,
            clock.minutes,
            clock.hours,
            clock.days as u8,
            high,
        ];
        for _copy in 0..2 {
            for register in registers {
                bytes.extend_from_slice(&u32::from(register).to_le_bytes());
            }
        }
        bytes.extend_from_slice(&written_at.to_le_bytes());
    }
    Some(bytes)
}

/// Largest supported mapper RAM plus the timer footer.
pub const MAX_SAVE_BYTES: usize = (128 << 10) + CLOCK_FOOTER_BYTES;

/// A movie restart keeps the last latch even when the running counters
/// have advanced. Ordinary save files deliberately ignore that distinction.
pub fn restart(cartridge: &GameBoyCartridge, time: GuestTime) -> (Pak, Option<Vec<u8>>) {
    let rom = crate::hex(cartridge.rom_sha256());
    let mut bytes = file(cartridge, time, 0);
    let pak = if let Some(ram) = cartridge.volatile_ram() {
        bytes = Some(ram.to_vec());
        Pak::TransferRestart {
            rom: rom.into(),
            save: crate::sha256_hex(ram).into(),
            ticks: None,
        }
    } else if let Some(clock) = cartridge.clock_at(time) {
        let file = bytes.as_mut().expect("timer footer");
        let offset = ram_len(cartridge) + 20;
        for (i, value) in cartridge
            .latched_clock()
            .expect("timer")
            .into_iter()
            .enumerate()
        {
            file[offset + 4 * i] = value;
        }
        Pak::TransferRestart {
            rom: rom.into(),
            save: crate::sha256_hex(file).into(),
            ticks: Some(
                clock
                    .subsecond_ticks
                    .try_into()
                    .expect("one guest second fits u32"),
            ),
        }
    } else {
        Pak::Transfer {
            rom,
            save: bytes.as_deref().map(crate::sha256_hex),
        }
    };
    (pak, bytes)
}

/// Mount independent media and check both hashes. Only a declared restart
/// can supply volatile RAM or override the usual cold-boot latch policy.
pub fn mount_recorded(
    rom: Arc<[u8]>,
    bytes: Option<&[u8]>,
    pak: &Pak,
) -> Result<GameBoyCartridge, String> {
    let (id, save) = match pak {
        Pak::Transfer { rom, save } => (rom.as_str(), save.as_deref()),
        Pak::TransferRestart { rom, save, .. } => (rom.as_ref(), Some(save.as_ref())),
        _ => return Err("expected a Transfer Pak with a Game Boy cartridge".into()),
    };
    if crate::sha256_hex(&rom) != id {
        return Err("Game Boy ROM differs from the recording".into());
    }
    if bytes.map(crate::sha256_hex).as_deref() != save {
        return Err("Game Boy save missing, unexpected or changed".into());
    }
    let Pak::TransferRestart { ticks, .. } = pak else {
        return mount(rom, bytes).map_err(|e| e.to_string());
    };
    let bytes = bytes.expect("checked required save");
    let Some(ticks) = ticks else {
        return mount(rom, None)
            .map_err(|e| e.to_string())?
            .with_volatile_ram(bytes)
            .ok_or_else(|| "invalid volatile Game Boy RAM".into());
    };
    let cartridge = mount(rom, Some(bytes)).map_err(|e| e.to_string())?;
    let mut clock = cartridge
        .clock_at(GuestTime::default())
        .ok_or("Game Boy cartridge has no timer")?;
    let footer = &bytes[ram_len(&cartridge)..];
    if footer.len() != CLOCK_FOOTER_BYTES {
        return Err("Game Boy restart needs a 48-byte clock footer".into());
    }
    clock.subsecond_ticks = u64::from(*ticks);
    cartridge
        .with_clock(clock)
        .map_err(|e| e.to_string())?
        .with_latched_clock(std::array::from_fn(|i| footer[20 + 4 * i]))
        .ok_or_else(|| "invalid latched Game Boy clock".into())
}

/// The length of the RAM at the start of a save file, which only the guest
/// changes. The clock footer after it changes as guest time passes.
pub fn ram_len(cartridge: &GameBoyCartridge) -> usize {
    cartridge.save().map_or(0, <[u8]>::len)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 32 KiB ROM with this cartridge type and RAM size code.
    fn rom(kind: u8, ram: u8) -> Arc<[u8]> {
        let mut rom = vec![0; 0x8000];
        rom[0x147] = kind;
        rom[0x148] = 0;
        rom[0x149] = ram;
        rom.into()
    }

    fn footer(registers: [u8; 5], time: u64) -> Vec<u8> {
        let mut bytes = Vec::new();
        for _ in 0..2 {
            for register in registers {
                bytes.extend_from_slice(&u32::from(register).to_le_bytes());
            }
        }
        bytes.extend_from_slice(&time.to_le_bytes());
        bytes
    }

    #[test]
    fn restart_crosses_the_second_without_advancing_the_latch() {
        use pinch64_core::GUEST_TICKS_PER_SECOND as SECOND;
        let image = rom(0x0f, 0);
        let cart = mount(image.clone(), None).unwrap();
        let (pak, bytes) = restart(&cart, GuestTime::from_ticks(2 * SECOND - 1));
        let bytes = bytes.unwrap();
        assert_eq!((bytes[0], bytes[20]), (1, 0));
        let replay = mount_recorded(image.clone(), Some(&bytes), &pak).unwrap();
        let clock = replay.clock_at(GuestTime::from_ticks(1)).unwrap();
        assert_eq!((clock.seconds, clock.subsecond_ticks), (2, 0));
        assert_eq!(replay.latched_clock(), Some([0; 5]));
        assert_eq!(
            mount(image.clone(), Some(&bytes))
                .unwrap()
                .latched_clock()
                .unwrap()[0],
            1
        );
        assert!(mount_recorded(image.clone(), None, &pak).is_err());
        assert!(mount_recorded(rom(0x10, 2), Some(&bytes), &pak).is_err());
        let mut changed = bytes;
        changed[20] = 1;
        assert!(mount_recorded(image, Some(&changed), &pak).is_err());
    }

    #[test]
    fn unbacked_ram_survives_restart_without_becoming_a_battery_save() {
        let image = rom(0x12, 2);
        let cart = mount(image.clone(), None)
            .unwrap()
            .with_volatile_ram(&[7; 8192])
            .unwrap();
        let (pak, bytes) = restart(&cart, GuestTime::default());
        let replay = mount_recorded(image, bytes.as_deref(), &pak).unwrap();
        assert_eq!(replay, cart);
        assert!(file(&replay, GuestTime::default(), 0).is_none());
    }

    #[test]
    fn ram_only_saves_round_trip() {
        let rom = rom(0x03, 2);
        let save: Vec<u8> = (0..0x2000).map(|i| i as u8).collect();
        let cartridge = mount(rom.clone(), Some(&save)).unwrap();
        assert_eq!(ram_len(&cartridge), 0x2000);
        assert_eq!(
            file(&cartridge, GuestTime::default(), 7).as_deref(),
            Some(&save[..])
        );
        let blank = mount(rom, None).unwrap();
        assert_eq!(blank.save(), Some(&[0; 0x2000][..]));
    }

    #[test]
    fn cartridges_without_ram_or_clock_have_no_file() {
        let rom = rom(0x01, 0);
        let cartridge = mount(rom.clone(), None).unwrap();
        assert_eq!(file(&cartridge, GuestTime::default(), 0), None);
        assert_eq!(mount(rom, Some(&[])), Err(GameBoySaveError::NoSave));
    }

    #[test]
    fn the_clock_footer_matches_the_shared_layout() {
        let rom = rom(0x10, 3);
        let mut save = vec![0x5a; 0x8000];
        // Day 0x1ab, halted, carried, at 12:34:56.
        save.extend(footer(
            [56, 34, 12, 0xab, 0x01 | HALT | DAY_CARRY],
            1_700_000_000,
        ));
        let cartridge = mount(rom.clone(), Some(&save)).unwrap();
        let clock = cartridge.clock_at(GuestTime::default()).unwrap();
        assert_eq!(
            clock,
            GameBoyClock {
                seconds: 56,
                minutes: 34,
                hours: 12,
                days: 0x1ab,
                halted: true,
                day_carry: true,
                subsecond_ticks: 0,
            }
        );
        let written = file(&cartridge, GuestTime::default(), 1_700_000_000).unwrap();
        assert_eq!(written, save);
        assert_eq!(written.len(), 0x8000 + CLOCK_FOOTER_BYTES);
    }

    #[test]
    fn older_footers_and_clock_only_cartridges_are_read() {
        // MBC3 with a timer and no RAM: the file is the footer alone.
        let rom = rom(0x0f, 0);
        let mut short = footer([1, 2, 3, 4, 0], 0);
        short.truncate(SHORT_CLOCK_FOOTER_BYTES);
        let cartridge = mount(rom.clone(), Some(&short)).unwrap();
        let clock = cartridge.clock_at(GuestTime::default()).unwrap();
        assert_eq!(
            (clock.seconds, clock.minutes, clock.hours, clock.days),
            (1, 2, 3, 4)
        );
        assert_eq!(
            file(&cartridge, GuestTime::default(), 9).unwrap(),
            footer([1, 2, 3, 4, 0], 9)
        );
        // Without a footer the timer starts at zero; RAM-less files must
        // carry one.
        assert!(matches!(
            mount(rom, Some(&[])),
            Err(GameBoySaveError::Length {
                ram: 0,
                clock: true,
                actual: 0
            })
        ));
    }

    #[test]
    fn the_clock_counts_guest_time_only() {
        let rom = rom(0x10, 2);
        let cartridge = mount(rom, None).unwrap();
        let time = GuestTime::from_ticks(pinch64_core::GUEST_TICKS_PER_SECOND * 61);
        let written = file(&cartridge, time, 0).unwrap();
        assert_eq!(&written[0x2000..0x2000 + 8], &[1, 0, 0, 0, 1, 0, 0, 0]);
    }

    #[test]
    fn wrong_lengths_are_refused() {
        assert_eq!(
            mount(rom(0x03, 2), Some(&[0; 0x2001])),
            Err(GameBoySaveError::Length {
                ram: 0x2000,
                clock: false,
                actual: 0x2001
            })
        );
        assert!(mount(rom(0x10, 2), Some(&[0; 0x2000 + 40])).is_err());
        assert_eq!(
            mount(rom(0x10, 2), Some(&[0; 0x2001]))
                .unwrap_err()
                .to_string(),
            "a save for this Game Boy cartridge holds 8192 bytes of RAM, optionally followed \
             by a 48- or 44-byte clock, not 8193 bytes"
        );
    }

    #[test]
    fn ram_alone_mounts_a_timer_cartridge_at_day_0() {
        let save = vec![0x33; 0x2000];
        let cartridge = mount(rom(0x10, 2), Some(&save)).unwrap();
        assert_eq!(cartridge.save(), Some(&save[..]));
        assert_eq!(
            cartridge.clock_at(GuestTime::default()),
            Some(GameBoyClock::default())
        );
        let mut written = save.clone();
        written.extend(footer([0; 5], 3));
        assert_eq!(file(&cartridge, GuestTime::default(), 3), Some(written));
    }

    #[test]
    fn mbc2_saves_keep_one_cell_per_byte() {
        // MBC2 holds 512 four-bit cells; the high nibbles read back as zero.
        let save: Vec<u8> = (0..512).map(|i| i as u8).collect();
        let cartridge = mount(rom(0x06, 0), Some(&save)).unwrap();
        let expected: Vec<u8> = save.iter().map(|cell| cell & 0x0f).collect();
        assert_eq!(file(&cartridge, GuestTime::default(), 0), Some(expected));
        assert!(mount(rom(0x06, 0), Some(&[0; 0x2000])).is_err());
    }

    #[test]
    fn a_footer_matches_a_hand_written_vector() {
        // 23:59:58 on day 0x1ff, running, carried, latched the same, written
        // at Unix time 0x6553_f100 (November 2023).
        let vector: [u8; 48] = [
            58, 0, 0, 0, 59, 0, 0, 0, 23, 0, 0, 0, 0xff, 0, 0, 0, 0x81, 0, 0, 0, //
            58, 0, 0, 0, 59, 0, 0, 0, 23, 0, 0, 0, 0xff, 0, 0, 0, 0x81, 0, 0, 0, //
            0x00, 0xf1, 0x53, 0x65, 0, 0, 0, 0,
        ];
        let cartridge = mount(rom(0x0f, 0), Some(&vector)).unwrap();
        let clock = cartridge.clock_at(GuestTime::default()).unwrap();
        assert_eq!(
            (clock.hours, clock.minutes, clock.seconds, clock.days),
            (23, 59, 58, 0x1ff)
        );
        assert!(clock.day_carry && !clock.halted);
        assert_eq!(
            file(&cartridge, GuestTime::default(), 0x6553_f100).as_deref(),
            Some(&vector[..])
        );
    }
}
