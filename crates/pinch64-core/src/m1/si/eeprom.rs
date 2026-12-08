// SPDX-License-Identifier: GPL-3.0-or-later

use crate::GuestTime;
use std::ops::Range;

use super::PIF_BYTES;

const BLOCK_BYTES: usize = 8;
const BLOCKS: u8 = 64;
const WRITE_TICKS: u64 = (crate::m1::CPU_HZ * 6 / 1_000) as u64;

#[derive(Clone)]
struct Write {
    due: GuestTime,
    block: u8,
    bytes: [u8; BLOCK_BYTES],
}

#[derive(Clone)]
pub(super) struct Eeprom {
    bytes: [u8; 512],
    pending: Option<Write>,
}

impl Eeprom {
    pub(super) fn new(bytes: [u8; 512]) -> Self {
        Self {
            bytes,
            pending: None,
        }
    }

    pub(super) fn contents(&self) -> &[u8; 512] {
        &self.bytes
    }

    /// A frame with skipped controller ports and one standard EEPROM command.
    pub(super) fn packet(frame: &[u8; PIF_BYTES]) -> Option<Range<usize>> {
        let bytes = &frame[..PIF_BYTES - 1];
        let mut channel = 0;
        let start = bytes.iter().position(|&byte| match byte {
            0 if channel < 4 => {
                channel += 1;
                false
            }
            0xff => false,
            _ => true,
        })?;
        if channel != 4 {
            return None;
        }
        let command = bytes.get(start..start + 3)?;
        match command {
            [1, 3, 0x00 | 0xff] | [2, 8, 0x04] | [10, 1, 0x05] => {
                let end = start + 2 + usize::from(command[0]) + usize::from(command[1]);
                bytes.get(start..end)?;
                Some(start..end)
            }
            _ => None,
        }
    }

    pub(super) fn exchange(&mut self, packet: &mut [u8], time: GuestTime) -> bool {
        let busy = if self.pending.is_some() { 0x80 } else { 0 };
        match packet[2] {
            0x00 | 0xff => packet[3..6].copy_from_slice(&[0x00, 0x80, busy]),
            0x04 => {
                let block = packet[3] % BLOCKS;
                if busy == 0 {
                    packet[4..].copy_from_slice(&self.bytes[Self::range(block)]);
                } else {
                    packet[4..].fill(0xff);
                }
            }
            0x05 => {
                if busy == 0 {
                    let Some(due) = time.retired().checked_add(WRITE_TICKS) else {
                        return false;
                    };
                    self.pending = Some(Write {
                        due: GuestTime::from_retired(due),
                        block: packet[3] % BLOCKS,
                        bytes: packet[4..12].try_into().expect("EEPROM write block"),
                    });
                }
                packet[12] = busy;
            }
            _ => unreachable!("validated EEPROM command"),
        }
        true
    }

    pub(super) fn advance(&mut self, time: GuestTime) {
        if self.pending.as_ref().is_some_and(|write| write.due <= time) {
            let write = self.pending.take().expect("due EEPROM write");
            self.bytes[Self::range(write.block)].copy_from_slice(&write.bytes);
        }
    }

    pub(super) fn encode(&self, output: &mut Vec<u8>) {
        output.extend(self.bytes);
        output.push(u8::from(self.pending.is_some()));
        if let Some(write) = &self.pending {
            output.extend(write.due.retired().to_be_bytes());
            output.push(write.block);
            output.extend(write.bytes);
        }
    }

    fn range(block: u8) -> Range<usize> {
        let start = usize::from(block) * BLOCK_BYTES;
        start..start + BLOCK_BYTES
    }
}
