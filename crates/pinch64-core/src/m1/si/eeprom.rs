// SPDX-License-Identifier: GPL-3.0-or-later

use crate::{
    EepromMode, GuestTime,
    cartridge::{EEPROM_4K_BYTES, EEPROM_16K_BYTES},
};
use std::ops::Range;

use super::joybus;

/// The receive-length flag for a channel whose device sent no reply.
const NO_RESPONSE: u8 = 0x80;

const BLOCK_BYTES: usize = 8;
const WRITE_TICKS: u64 = (crate::m1::CPU_HZ * 6 / 1_000) as u64;

#[derive(Clone, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
struct Write {
    due: GuestTime,
    block: u8,
    bytes: [u8; BLOCK_BYTES],
}

#[derive(Clone, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
pub(super) struct Eeprom {
    pub(super) mode: EepromMode,
    bytes: Box<[u8]>,
    pending: Option<Write>,
}

impl Eeprom {
    pub(super) fn new(bytes: Box<[u8]>) -> Self {
        debug_assert!(matches!(bytes.len(), EEPROM_4K_BYTES | EEPROM_16K_BYTES));
        Self {
            mode: EepromMode::Timed,
            bytes,
            pending: None,
        }
    }

    pub(super) fn contents(&self) -> &[u8] {
        &self.bytes
    }

    pub(super) fn exchange(
        &mut self,
        packet: &mut [u8],
        time: GuestTime,
        reply_due: GuestTime,
        activity: &mut crate::EepromActivity,
    ) -> bool {
        let busy = if self.pending.is_some() { 0x80 } else { 0 };
        match packet[2] {
            0x00 | 0xff => {
                let id = if self.bytes.len() == EEPROM_16K_BYTES {
                    0xc0
                } else {
                    0x80
                };
                joybus::receive(packet, &[0x00, id, busy]);
            }
            0x04 => {
                let block = self.block(packet[3]);
                let reply = if busy == 0 {
                    &self.bytes[Self::range(block)]
                } else {
                    activity.reads_busy = activity.reads_busy.saturating_add(1);
                    &[0xff; BLOCK_BYTES]
                };
                joybus::receive(packet, reply);
            }
            0x05 => {
                if busy == 0 {
                    let due = match self.mode {
                        EepromMode::Timed => {
                            let Some(end) = time.ticks().checked_add(WRITE_TICKS) else {
                                return false;
                            };
                            GuestTime::from_ticks(end)
                        }
                        EepromMode::Buffered => reply_due,
                    };
                    self.pending = Some(Write {
                        due,
                        block: self.block(packet[3]),
                        bytes: packet[4..12].try_into().expect("EEPROM write block"),
                    });
                    activity.writes_accepted = activity.writes_accepted.saturating_add(1);
                } else {
                    activity.writes_busy = activity.writes_busy.saturating_add(1);
                }
                joybus::receive(packet, &[busy]);
            }
            joybus::RTC_STATUS | joybus::RTC_READ | joybus::RTC_WRITE => {
                // The EEPROM does not decode clock commands, and the board has
                // no clock, so nothing answers: the PIF flags no response and
                // leaves the receive bytes as they were (pinned ares
                // `Cartridge::joybusComm` and `PIF::joyRun`).
                packet[1] |= NO_RESPONSE;
            }
            _ => unreachable!("validated EEPROM command"),
        }
        true
    }

    /// Whether `advance` at `time` would commit the pending write.
    pub(super) fn due(&self, time: GuestTime) -> bool {
        self.pending.as_ref().is_some_and(|write| write.due <= time)
    }

    /// The earliest tick at which [`Self::due`] becomes true, if any.
    pub(super) fn next_due(&self) -> Option<u64> {
        self.pending.as_ref().map(|write| write.due.ticks())
    }

    pub(super) fn advance(&mut self, time: GuestTime) {
        if let Some(write) = self.pending.take_if(|write| write.due <= time) {
            self.bytes[Self::range(write.block)].copy_from_slice(&write.bytes);
        }
    }

    pub(super) fn encode(&self, output: &mut Vec<u8>) {
        // Keep timed fingerprints at capacity tags 0 and 1.
        output.push(
            u8::from(self.bytes.len() == EEPROM_16K_BYTES)
                | u8::from(self.mode == EepromMode::Buffered) << 1,
        );
        output.extend_from_slice(&self.bytes);
        output.push(u8::from(self.pending.is_some()));
        if let Some(write) = &self.pending {
            output.extend(write.due.ticks().to_be_bytes());
            output.push(write.block);
            output.extend(write.bytes);
        }
    }

    fn block(&self, address: u8) -> u8 {
        let address_mask = (self.bytes.len() / BLOCK_BYTES - 1) as u8;
        address & address_mask
    }

    fn range(block: u8) -> Range<usize> {
        let start = usize::from(block) * BLOCK_BYTES;
        start..start + BLOCK_BYTES
    }
}
