// SPDX-License-Identifier: GPL-3.0-or-later

use crate::PhysicalAddress;

#[derive(Clone, Copy)]
enum CurrentControl {
    Unloaded,
    Manual(u8),
    Automatic,
}

/// Digital RDRAM-interface controls in the cold cartridge profile.
#[derive(Clone, Copy)]
pub(crate) struct RdramInterface {
    mode: u8,
    config: u8,
    select: u8,
    current: CurrentControl,
    broadcast_delay: Option<u32>,
}

impl Default for RdramInterface {
    fn default() -> Self {
        Self {
            mode: 0x0c, // STOP_R and STOP_T are enabled at power-on.
            config: 0,
            select: 0,
            current: CurrentControl::Unloaded,
            broadcast_delay: None,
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
            // Reset after programming Delay requires the device reset timing.
            0x0470_0000 if self.broadcast_delay.is_none() || value & 3 != 0 => {
                self.mode = value as u8 & 0x0f;
            }
            0x0470_0004 => self.config = value as u8 & 0x7f,
            0x0470_0008 => {
                // The store strobes the configured RAC input regardless of its data.
                self.current = if self.config & 0x40 == 0 {
                    CurrentControl::Manual(self.config & 0x3f)
                } else {
                    CurrentControl::Automatic
                };
            }
            0x0470_000c => self.select = value as u8,
            _ => return false,
        }
        true
    }

    pub(crate) fn write_broadcast_delay(
        &mut self,
        physical: PhysicalAddress,
        word: u32,
        repeat_length: Option<u32>,
    ) -> bool {
        // Broadcast register space mirrors each 16-word group below Row space.
        if physical.0 & 0xfff8_023f != 0x03f8_0008
            || self.mode & 3 != 2
            || self.select != 0x14
            || matches!(self.current, CurrentControl::Unloaded)
        {
            return false;
        }
        let sampled = if self.broadcast_delay.is_none() {
            if repeat_length.is_none_or(|length| length < 16) {
                return false;
            }
            // At reset the chips sample across repeated 32-bit words.
            word.rotate_left(16)
        } else {
            word
        };
        // The modeled steady bus phase requires WriteDelay = 1.
        if sampled & 0x38 != 0x08 {
            return false;
        }
        self.broadcast_delay = Some(sampled & 0x3838_1838);
        true
    }

    pub(crate) fn state_bytes(&self) -> [u8; 8] {
        let current = match self.current {
            CurrentControl::Unloaded => 0x80,
            CurrentControl::Manual(value) => value,
            CurrentControl::Automatic => 0x40,
        };
        let mut state = [self.mode, self.config, self.select, current, 0, 0, 0, 0];
        state[4..].copy_from_slice(&self.broadcast_delay.unwrap_or_default().to_be_bytes());
        state
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn broadcast_delay_samples_the_rotated_word_and_keeps_only_programmable_fields() {
        let mut ri = RdramInterface::default();
        let delay = PhysicalAddress(0x03f8_0008);
        assert!(ri.write_word(PhysicalAddress(0x0470_0004), 0x40));
        assert!(ri.write_word(PhysicalAddress(0x0470_0008), 0));
        assert!(ri.write_word(PhysicalAddress(0x0470_000c), 0x14));
        assert!(ri.write_word(PhysicalAddress(0x0470_0000), 0x0e));

        assert!(ri.write_broadcast_delay(delay, 0x1808_2838, Some(16)));
        assert_eq!(ri.broadcast_delay, Some(0x2838_1808));
        // Once programmed, the sample is the first word with read-only bits removed.
        assert!(ri.write_broadcast_delay(delay, 0xc1c7_e7cf, None));
        assert_eq!(ri.broadcast_delay, Some(0x0000_0008));
        assert!(!ri.write_word(PhysicalAddress(0x0470_0000), 0));
        assert_eq!(ri.broadcast_delay, Some(0x0000_0008));
    }
}
