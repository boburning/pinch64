// SPDX-License-Identifier: GPL-3.0-or-later

use crate::PhysicalAddress;

/// Digital RDRAM-interface controls in the cold cartridge profile.
#[derive(Clone, Copy)]
pub(crate) struct RdramInterface {
    mode: u8,
    config: u8,
    select: u8,
}

impl Default for RdramInterface {
    fn default() -> Self {
        Self {
            mode: 0x0c, // STOP_R and STOP_T are enabled at power-on.
            config: 0,
            select: 0,
        }
    }
}

impl RdramInterface {
    pub(crate) fn read_word(&self, physical: PhysicalAddress) -> Option<u32> {
        let value = match physical.0 & 0xfff0_001f {
            0x0470_0000 => self.mode,
            0x0470_0004 => self.config,
            0x0470_000c => self.select,
            _ => return None,
        };
        Some(u32::from(value))
    }

    pub(crate) fn write_word(&mut self, physical: PhysicalAddress, value: u32) -> bool {
        match physical.0 & 0xfff0_001f {
            0x0470_0000 => self.mode = value as u8 & 0x0f,
            0x0470_0004 => self.config = value as u8 & 0x7f,
            0x0470_000c => self.select = value as u8,
            _ => return false,
        }
        true
    }

    pub(crate) fn state_bytes(&self) -> [u8; 3] {
        [self.mode, self.config, self.select]
    }
}
