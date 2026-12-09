// SPDX-License-Identifier: GPL-3.0-or-later

use std::ops::Range;

use super::PIF_BYTES;

const CHANNELS: usize = 5;
pub(super) const EEPROM_CHANNEL: usize = CHANNELS - 1;
/// Controller ports 1–4 use Joybus channels 0–3.
pub(super) const PORTS: usize = EEPROM_CHANNEL;
pub(super) const TX_SKIP: u8 = 0x80;
pub(super) const RX_TIMEOUT: u8 = 0x40;
pub(super) const RESET_INFO: u8 = 0xff;
const TX_RESET: u8 = 0x40;
const LENGTH: u8 = 0x3f;
#[derive(Clone, PartialEq)]
pub(super) enum Channel {
    Skip,
    LineReset,
    Packet(Range<usize>),
}

pub(super) type PacketLayout = [Channel; CHANNELS];

/// Parse PIF handshakes using the low six bits of both packet lengths.
///
/// `controllers` says which ports have a standard controller.
pub(super) fn packets(
    frame: &[u8; PIF_BYTES],
    controllers: [bool; PORTS],
    has_eeprom: bool,
) -> Option<PacketLayout> {
    let bytes = &frame[..PIF_BYTES - 1];
    let mut channels = [const { Channel::Skip }; CHANNELS];
    let mut start = 0;
    for (channel, prepared) in channels.iter_mut().enumerate() {
        while bytes.get(start) == Some(&0xff) {
            start += 1;
        }
        let Some(&tx_header) = bytes.get(start) else {
            break;
        };
        match tx_header {
            0 => {
                start += 1;
                continue;
            }
            0xfd => {
                *prepared = Channel::LineReset;
                start += 1;
                continue;
            }
            0xfe => break,
            _ => {}
        }

        let tx = tx_header & LENGTH;
        let Some(&rx_header) = bytes.get(start + 1) else {
            break;
        };
        let rx = rx_header & LENGTH;
        let end = start + 2 + usize::from(tx) + usize::from(rx);
        if end > bytes.len() {
            // SM5 drops this channel and ends parsing when its cursor
            // reaches the end of PIF RAM. Earlier channels stay prepared.
            break;
        }
        if tx_header & TX_SKIP == 0 {
            if tx == 0 || tx_header & TX_RESET != 0 {
                return None;
            }
            let command = *bytes.get(start + 2)?;
            let supported = match channel {
                port if port < PORTS && controllers[port] => matches!(
                    (tx, rx, command),
                    (1, 3, 0 | RESET_INFO) | (1, 1..=4, 1) | (3, 1..=33, 2) | (35, 1, 3)
                ),
                EEPROM_CHANNEL if has_eeprom => {
                    matches!(
                        (tx, rx, command),
                        (1, 3, 0 | RESET_INFO) | (2, 8.., 4) | (10, 1, 5)
                    )
                }
                _ => rx != 0, // An absent device cannot supply any requested reply.
            };
            if !supported {
                return None;
            }
        }
        *prepared = Channel::Packet(start..end);
        start = end;
    }
    Some(channels)
}
