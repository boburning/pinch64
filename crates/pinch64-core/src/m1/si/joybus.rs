// SPDX-License-Identifier: GPL-3.0-or-later

use std::ops::Range;

use super::PIF_BYTES;

const CHANNELS: usize = 5;
pub(super) const EEPROM_CHANNEL: usize = CHANNELS - 1;
pub(super) type PacketLayout = [Option<Range<usize>>; CHANNELS];

/// Parse standard PIF handshakes. The two top RX bits are reply flags.
pub(super) fn packets(frame: &[u8; PIF_BYTES]) -> Option<PacketLayout> {
    let bytes = &frame[..PIF_BYTES - 1];
    let mut channels = [const { None }; CHANNELS];
    let mut start = 0;
    for (channel, packet) in channels.iter_mut().enumerate() {
        while bytes.get(start) == Some(&0xff) {
            start += 1;
        }
        let Some(&tx) = bytes.get(start) else { break };
        match tx {
            0 => {
                start += 1;
                continue;
            }
            0xfe => break,
            _ => {}
        }

        let rx = *bytes.get(start + 1)? & 0x3f;
        let command = *bytes.get(start + 2)?;
        let supported = if channel == EEPROM_CHANNEL {
            matches!((tx, rx, command), (1, 3, 0 | 0xff) | (2, 8, 4) | (10, 1, 5))
        } else {
            matches!((tx, rx, command), (1, 3, 0) | (1, 4, 1))
        };
        if !supported {
            return None;
        }
        let end = start + 2 + usize::from(tx) + usize::from(rx);
        bytes.get(start..end)?;
        *packet = Some(start..end);
        start = end;
    }
    Some(channels)
}
