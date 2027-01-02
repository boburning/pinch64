// SPDX-License-Identifier: GPL-3.0-or-later

/// Bytes of Controller Pak memory: 32 KiB of battery-backed SRAM.
pub const CONTROLLER_PAK_BYTES: usize = 32 * 1024;
const BLOCK_BYTES: usize = 32;
const ADDRESS_MASK: u16 = !0x1f;
const DATA_START: usize = 5;
const CRC_OFFSET: usize = DATA_START + BLOCK_BYTES;
/// Rumble Pak blocks that answer reads with its identifier. Guest libraries
/// read only 0x8000; ares and Mupen64Plus both answer 0x8000 through 0x8fff.
const RUMBLE_PROBE: std::ops::Range<usize> = 0x8000..0x9000;
/// libdragon `JOYBUS_ACCESSORY_PROBE_RUMBLE_PAK`; libultra `osMotorInit`
/// checks the same value.
const RUMBLE_IDENTIFIER: u8 = 0x80;
/// The first Rumble Pak block that drives the motor.
const RUMBLE_MOTOR: usize = 0xc000;
/// The first Bio Sensor block that reports the pulse. Raphnet measured
/// Tetris 64 reading only 0xc000; ares answers every block from it up.
const BIO_SENSOR_PULSE: usize = 0xc000;
/// Raphnet's measured Bio Sensor bytes: every byte 0x00 during a pulse and
/// 0x03 between pulses.
const BIO_SENSOR_BEAT: u8 = 0x00;
const BIO_SENSOR_REST: u8 = 0x03;
/// How long each synthetic pulse lasts, in guest ticks: 200 ms, as ares
/// chooses. No measurement gives the real width.
const BIO_SENSOR_PULSE_TICKS: u64 = crate::GUEST_TICKS_PER_SECOND / 5;

use super::{game_boy::GameBoyCartridge, snap_station::SnapStation, transfer_pak::TransferPak};
use crate::GuestTime;

/// What an accessory in the controller's Pak slot holds.
#[derive(Clone, serde::Serialize, serde::Deserialize)]
enum Kind {
    Memory(#[serde(with = "crate::snapshot::bytes")] Box<[u8; CONTROLLER_PAK_BYTES]>),
    Rumble { motor: bool },
    Transfer(Box<TransferPak>),
    Bio(BioSensor),
    SnapStation(SnapStation),
}

/// A Bio Sensor's synthetic pulse train: a beat every `60 /
/// beats_per_minute` seconds of guest time from `anchor`, its insertion.
#[derive(Clone, Copy, serde::Serialize, serde::Deserialize)]
struct BioSensor {
    beats_per_minute: u16,
    anchor: GuestTime,
}

impl BioSensor {
    /// Whether a beat is under way at guest `time`. Each beat starts a
    /// period and lasts 200 ms or half the period, whichever is shorter.
    /// Zero beats per minute never beats.
    fn beating(self, time: GuestTime) -> bool {
        if self.beats_per_minute == 0 {
            return false;
        }
        let period = 60 * crate::GUEST_TICKS_PER_SECOND / u64::from(self.beats_per_minute);
        let phase = time.ticks().saturating_sub(self.anchor.ticks()) % period;
        phase < BIO_SENSOR_PULSE_TICKS.min(period / 2)
    }
}

/// An accessory in the controller's Pak slot: a Controller Pak, a Rumble
/// Pak, a Transfer Pak, a Bio Sensor or a Snap Station. (The name predates
/// the others.)
#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub(super) struct ControllerPak {
    kind: Kind,
    inserted: bool,
}

impl ControllerPak {
    pub(super) fn new(bytes: Box<[u8; CONTROLLER_PAK_BYTES]>) -> Self {
        Self {
            kind: Kind::Memory(bytes),
            inserted: true,
        }
    }

    /// A Rumble Pak with its motor stopped.
    pub(super) fn rumble() -> Self {
        Self {
            kind: Kind::Rumble { motor: false },
            inserted: true,
        }
    }

    /// A Transfer Pak inserted at guest `time`, unpowered, holding this
    /// Game Boy cartridge if any.
    pub(super) fn transfer(cartridge: Option<GameBoyCartridge>, time: GuestTime) -> Self {
        Self {
            kind: Kind::Transfer(Box::new(TransferPak::new(cartridge, time))),
            inserted: true,
        }
    }

    /// A Bio Sensor inserted at guest `time`, its first beat starting then.
    pub(super) fn bio_sensor(beats_per_minute: u16, time: GuestTime) -> Self {
        Self {
            kind: Kind::Bio(BioSensor {
                beats_per_minute,
                anchor: time,
            }),
            inserted: true,
        }
    }

    /// A Snap Station that has taken the game through these print steps.
    pub(super) fn snap_station(station: SnapStation) -> Self {
        Self {
            kind: Kind::SnapStation(station),
            inserted: true,
        }
    }

    /// Supply decoded state's Game Boy ROM from `live`, the restoring
    /// machine's accessory in the same slot.
    pub(super) fn adopt_game_boy_rom(&mut self, live: Option<&Self>) -> bool {
        let Kind::Transfer(pak) = &mut self.kind else {
            return true;
        };
        let live = live.and_then(|live| match &live.kind {
            Kind::Transfer(live) => Some(&**live),
            _ => None,
        });
        pak.adopt_rom(live)
    }

    // A restore can rewind mutable memory and protocol state. It cannot
    // insert a different device or replace a Transfer Pak's cartridge.
    pub(super) fn same_hardware(&self, other: &Self) -> bool {
        match (&self.kind, &other.kind) {
            (Kind::Memory(_), Kind::Memory(_)) | (Kind::Rumble { .. }, Kind::Rumble { .. }) => true,
            (Kind::Bio(a), Kind::Bio(b)) => a.beats_per_minute == b.beats_per_minute,
            (Kind::SnapStation(_), Kind::SnapStation(_)) => true,
            (Kind::Transfer(a), Kind::Transfer(b)) => {
                a.cartridge().map(GameBoyCartridge::rom_sha256)
                    == b.cartridge().map(GameBoyCartridge::rom_sha256)
            }
            _ => false,
        }
    }

    /// Its controller lost or gained power: the accessory reports its
    /// insertion again, a Rumble Pak's motor stops and a Transfer Pak
    /// powers down.
    pub(super) fn power_cycle(&mut self) {
        self.inserted = true;
        match &mut self.kind {
            Kind::Memory(_) | Kind::Bio(_) | Kind::SnapStation(_) => {}
            Kind::Rumble { motor } => *motor = false,
            Kind::Transfer(pak) => pak.power_cycle(),
        }
    }

    pub(super) fn into_contents(self) -> Option<Box<[u8; CONTROLLER_PAK_BYTES]>> {
        match self.kind {
            Kind::Memory(bytes) => Some(bytes),
            Kind::Rumble { .. } | Kind::Bio(_) | Kind::SnapStation(_) => None,
            Kind::Transfer(_) => unreachable!("Transfer Paks require separate media handling"),
        }
    }

    pub(super) fn contents(&self) -> Option<&[u8; CONTROLLER_PAK_BYTES]> {
        match &self.kind {
            Kind::Memory(bytes) => Some(bytes),
            Kind::Rumble { .. } | Kind::Transfer(_) | Kind::Bio(_) | Kind::SnapStation(_) => None,
        }
    }

    /// Whether a Rumble Pak's motor runs, or `None` for another accessory.
    pub(super) fn motor(&self) -> Option<bool> {
        match self.kind {
            Kind::Rumble { motor } => Some(motor),
            Kind::Memory(_) | Kind::Transfer(_) | Kind::Bio(_) | Kind::SnapStation(_) => None,
        }
    }

    /// A Bio Sensor's beats per minute, or `None` for another accessory.
    pub(super) fn beats_per_minute(&self) -> Option<u16> {
        match self.kind {
            Kind::Bio(sensor) => Some(sensor.beats_per_minute),
            _ => None,
        }
    }

    /// A Snap Station's state, or `None` for another accessory.
    pub(super) fn station(&self) -> Option<&SnapStation> {
        match &self.kind {
            Kind::SnapStation(station) => Some(station),
            _ => None,
        }
    }

    /// A Transfer Pak's Game Boy cartridge, or `None` for another accessory
    /// or an empty Transfer Pak.
    pub(super) fn game_boy_cartridge(&self) -> Option<&GameBoyCartridge> {
        match &self.kind {
            Kind::Transfer(pak) => pak.cartridge(),
            Kind::Memory(_) | Kind::Rumble { .. } | Kind::Bio(_) | Kind::SnapStation(_) => None,
        }
    }

    pub(super) fn is_transfer_pak(&self) -> bool {
        matches!(self.kind, Kind::Transfer(_))
    }

    pub(super) fn status(&mut self) -> u8 {
        if std::mem::take(&mut self.inserted) {
            3
        } else {
            1
        }
    }

    /// Run a read or write at guest `time`. Return whether the controller
    /// received a bad address checksum.
    pub(super) fn exchange(pak: Option<&mut Self>, packet: &mut [u8], time: GuestTime) -> bool {
        let read = packet[2] == 2;
        let address = u16::from_be_bytes([packet[3], packet[4]]);
        let bad_address_crc = !valid_address_crc(address);
        let ready = pak.filter(|pak| !pak.inserted && !bad_address_crc);
        let absent = ready.is_none();
        let offset = usize::from(address & ADDRESS_MASK);
        // Reads return a block. Writes reply immediately after the TX
        // bytes, even when the controller received less than a block.
        let reply = if read {
            CRC_OFFSET
        } else {
            2 + usize::from(packet[0])
        };
        let has_reply = packet.len() > reply;
        let end = packet.len().min(reply);
        let data = &mut packet[DATA_START..end];
        match ready.map(|pak| &mut pak.kind) {
            Some(Kind::Memory(bytes)) => {
                let block = bytes.get_mut(offset..offset + BLOCK_BYTES);
                if read {
                    if let Some(block) = block {
                        data.copy_from_slice(&block[..data.len()]);
                    } else {
                        data.fill(0);
                    }
                } else if let Some(block) = block {
                    block[..data.len()].copy_from_slice(data);
                }
            }
            // The Rumble Pak has no memory. Reads from the probe blocks return
            // its identifier and others 0; writes below the motor blocks are
            // ignored. Guests write 32 equal bytes to the motor, and bit 0 of
            // the first one sets it.
            Some(Kind::Rumble { motor }) => {
                if read {
                    data.fill(if RUMBLE_PROBE.contains(&offset) {
                        RUMBLE_IDENTIFIER
                    } else {
                        0
                    });
                } else if offset >= RUMBLE_MOTOR
                    && let Some(&first) = data.first()
                {
                    *motor = first & 1 != 0;
                }
            }
            // The Bio Sensor has no memory. Reads from the pulse blocks
            // report the beat and others 0; writes are ignored. A block
            // reads at one instant, so it never mixes the two values; what
            // hardware returns across an edge is unmeasured.
            Some(Kind::Bio(sensor)) => {
                if read {
                    data.fill(if offset < BIO_SENSOR_PULSE {
                        0
                    } else if sensor.beating(time) {
                        BIO_SENSOR_BEAT
                    } else {
                        BIO_SENSOR_REST
                    });
                }
            }
            Some(Kind::SnapStation(station)) => {
                if read {
                    station.read(offset, data, time);
                } else {
                    station.write(offset, data, time);
                }
            }
            Some(Kind::Transfer(pak)) => {
                let address = offset as u16;
                if read {
                    pak.read(address, data);
                } else {
                    pak.write(address, data, time);
                }
            }
            None => {
                if read {
                    data.fill(0);
                }
            }
        }
        if has_reply {
            // ares returns zero for a short write, complemented as usual
            // when the accessory did not accept it.
            let crc = if data.len() == BLOCK_BYTES {
                data_crc(data)
            } else {
                0
            };
            packet[reply] = if absent { !crc } else { crc };
            // A further receive times out after the accessory operation.
            if packet.len() > reply + 1 {
                packet[1] |= super::joybus::RX_TIMEOUT;
            }
        }
        bad_address_crc
    }

    /// Encode a Controller Pak as before Rumble Paks existed, and a Rumble,
    /// Transfer Pak, Bio Sensor or Snap Station as a tagged extension, so states without one keep their encoding.
    pub(super) fn encode(&self, output: &mut Vec<u8>) {
        match &self.kind {
            Kind::Memory(bytes) => {
                output.push(u8::from(self.inserted));
                output.extend(bytes.as_slice());
            }
            Kind::Rumble { motor } => {
                output.extend(b"JRMB\0");
                output.extend([u8::from(self.inserted), u8::from(*motor)]);
            }
            Kind::Bio(sensor) => {
                output.extend(b"JBIO\0");
                output.push(u8::from(self.inserted));
                output.extend(sensor.beats_per_minute.to_le_bytes());
                output.extend(sensor.anchor.ticks().to_le_bytes());
            }
            Kind::SnapStation(station) => {
                output.extend(b"JSNP\0");
                output.push(u8::from(self.inserted));
                station.encode(output);
            }
            Kind::Transfer(pak) => {
                output.extend(b"JTPK\0");
                output.push(u8::from(self.inserted));
                pak.encode(output);
            }
        }
    }
}

// The aligned address and its five-bit suffix form one polynomial codeword.
pub(super) fn valid_address_crc(mut codeword: u16) -> bool {
    for shift in (0..11).rev() {
        if codeword & (0x20 << shift) != 0 {
            codeword ^= 0x35 << shift;
        }
    }
    codeword == 0
}

pub(super) fn data_crc(bytes: &[u8]) -> u8 {
    let mut crc = 0;
    for byte in bytes {
        crc ^= byte;
        for _ in 0..8 {
            let high_bit = crc & 0x80 != 0;
            crc <<= 1;
            if high_bit {
                crc ^= 0x85;
            }
        }
    }
    crc
}
