// SPDX-License-Identifier: GPL-3.0-or-later

use std::ops::Range;

use super::PIF_BYTES;

const CHANNELS: usize = 5;
pub(super) const EEPROM_CHANNEL: usize = CHANNELS - 1;
/// Controller ports 1–4 use Joybus channels 0–3.
pub(super) const PORTS: usize = EEPROM_CHANNEL;
const TX_SKIP: u8 = 0x80;
pub(super) const RX_TIMEOUT: u8 = 0x40;
pub(super) const RESET_INFO: u8 = 0xff;
/// Real-time clock status, block read and block write. Only a cartridge
/// with a clock answers them.
pub(super) const RTC_STATUS: u8 = 0x06;
pub(super) const RTC_READ: u8 = 0x07;
pub(super) const RTC_WRITE: u8 = 0x08;
/// PixelFX N64 Game ID. A video mod listens for it on the wire. Nothing
/// answers it.
pub(super) const GAME_ID: u8 = 0x1d;
const TX_RESET: u8 = 0x40;
const LENGTH: u8 = 0x3f;
#[derive(Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub(super) enum Channel {
    Skip,
    LineReset,
    Packet(Range<usize>),
}

pub(super) type PacketLayout = [Channel; CHANNELS];

/// The device in one controller port.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum PortDevice {
    #[default]
    Empty,
    Controller,
    Voice,
    Mouse,
}

/// The devices on the cartridge's Joybus channel.
#[derive(Clone, Copy, Default)]
pub(super) struct CartridgeDevices {
    pub eeprom: bool,
    pub clock: bool,
}

/// Parse PIF handshakes using the low six bits of both packet lengths.
///
/// `ports` says which device each controller port has.
pub(super) fn packets(
    frame: &[u8; PIF_BYTES],
    ports: [PortDevice; PORTS],
    cartridge: CartridgeDevices,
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
        // Both flags keep the counted window for later header edits.
        // Neither sends a command unless the flag is cleared before RD64B.
        if tx_header & (TX_SKIP | TX_RESET) == 0 {
            if tx == 0 {
                return None;
            }
            let command = *bytes.get(start + 2)?;
            let data = &bytes[start + 3..start + 2 + usize::from(tx)];
            if !supported(channel, tx, rx, command, data, ports, cartridge) {
                return None;
            }
        }
        *prepared = Channel::Packet(start..end);
        start = end;
    }
    Some(channels)
}

/// Whether the cartridge profile models a handshake on `channel`.
fn supported(
    channel: usize,
    tx: u8,
    rx: u8,
    command: u8,
    data: &[u8],
    ports: [PortDevice; PORTS],
    cartridge: CartridgeDevices,
) -> bool {
    match channel {
        port if port < PORTS && ports[port] == PortDevice::Controller => match command {
            0 | RESET_INFO => tx == 1 && rx != 0,
            // Read has no arguments. The PIF sends the whole counted
            // request before receiving the controller's four-byte reply.
            1 => rx != 0,
            2 => tx == 3 && rx != 0,
            3 => (4..=35).contains(&tx) && rx != 0,
            // No modeled controller operation. Only Game ID has a
            // qualified no-answer result when a reply is requested.
            _ => rx == 0 || (tx, rx, command) == (11, 1, GAME_ID),
        },
        // A mouse answers Info, reset and reads. It gives Pak commands no
        // answer.
        port if port < PORTS && ports[port] == PortDevice::Mouse => matches!(
            (tx, rx, command),
            (1, 1.., 0 | 1 | RESET_INFO) | (3, 1.., 2) | (35, 1.., 3)
        ),
        port if port < PORTS && ports[port] == PortDevice::Voice => {
            super::voice::supported(tx, rx, command, data)
        }
        // A send-only packet on an empty port has no device effects.
        port if port < PORTS && ports[port] == PortDevice::Empty => true,
        EEPROM_CHANNEL if cartridge.eeprom => {
            clock_command(tx, rx, command)
                || matches!(
                    (tx, rx, command),
                    (1, 1.., 0 | RESET_INFO) | (2, 1.., 4) | (10, 1.., 5)
                )
        }
        // Other commands get no answer on a clock-only channel, as with no
        // device. Clock commands with other lengths stay unqualified.
        EEPROM_CHANNEL if cartridge.clock => {
            clock_command(tx, rx, command)
                || !matches!(command, RTC_STATUS | RTC_READ | RTC_WRITE) && rx != 0
        }
        _ => rx != 0, // An absent device cannot supply any requested reply.
    }
}

/// The clock commands with the lengths the comparators answer. Other
/// lengths stay unqualified. `tx` and `rx` may carry the header flags.
pub(super) fn clock_command(tx: u8, rx: u8, command: u8) -> bool {
    matches!(
        (tx & LENGTH, rx & LENGTH, command),
        (1, 3, RTC_STATUS) | (2, 9, RTC_READ) | (10, 1, RTC_WRITE)
    )
}

/// Copy a device reply into a validated live packet. Both counts precede
/// the transmitted bytes. A short receive takes only the requested prefix.
/// A timeout leaves the unwritten tail and the device operation intact.
pub(super) fn receive(packet: &mut [u8], reply: &[u8]) -> usize {
    let start = 2 + usize::from(packet[0] & LENGTH);
    let requested = packet.len() - start;
    let received = requested.min(reply.len());
    packet[start..start + received].copy_from_slice(&reply[..received]);
    if received < requested {
        packet[1] |= RX_TIMEOUT;
    }
    received
}

/// The handshakes a read runs, given the channel offsets that the last
/// configure prepared.
///
/// The SM5 PIF keeps each channel's start offset and skip or reset status
/// from the configure. At each read it takes the TX and RX lengths again
/// from the bytes now at that offset. A `00 00` header sends and receives
/// nothing. Pinch64 models TX skip and line reset, the idle header and
/// complete supported packets that do not overlap. It returns `None`
/// for a receive without a command or a packet that would reach
/// the control byte or wrap past PIF RAM.
pub(super) fn prepared_packets(
    frame: &[u8; PIF_BYTES],
    prepared: &PacketLayout,
    ports: [PortDevice; PORTS],
    cartridge: CartridgeDevices,
) -> Option<PacketLayout> {
    let bytes = &frame[..PIF_BYTES - 1];
    let mut channels = prepared.clone();
    let mut claimed = [false; PIF_BYTES - 1];
    for (channel, current) in channels.iter_mut().enumerate() {
        let Channel::Packet(window) = current else {
            continue;
        };
        let start = window.start;
        let tx_header = bytes[start];
        if tx_header & TX_SKIP != 0 {
            *current = Channel::Skip;
            continue;
        }
        if tx_header & TX_RESET != 0 {
            // SM5 joybusCopySendCount resets the line before copying the
            // receive count or clearing its flags. Only this read resets.
            *current = Channel::LineReset;
            continue;
        }
        let tx = tx_header & LENGTH;
        let rx = *bytes.get(start + 1)? & LENGTH;
        let end = start + 2 + usize::from(tx) + usize::from(rx);
        if end > bytes.len() || tx == 0 && rx != 0 {
            return None;
        }
        if tx != 0 {
            let data = &bytes[start + 3..start + 2 + usize::from(tx)];
            if !supported(channel, tx, rx, bytes[start + 2], data, ports, cartridge) {
                return None;
            }
        }
        let span = &mut claimed[start..end];
        if span.iter().any(|&taken| taken) {
            return None;
        }
        span.fill(true);
        *current = Channel::Packet(start..end);
    }
    Some(channels)
}

pub(super) struct EepromTiming {
    pub preparation: u64,
    pub service: u64,
}

/// Nominal preparation after WR64B and settled RD64B service, from
/// ARCHITECTURE.md. Only classify live, validated packets after TX flags.
pub(super) fn eeprom_timing(
    frame: &[u8; PIF_BYTES],
    layout: &PacketLayout,
) -> Option<EepromTiming> {
    let [
        Channel::Skip,
        Channel::Skip,
        Channel::Skip,
        Channel::Skip,
        Channel::Packet(window),
    ] = layout
    else {
        return None;
    };
    let packet = &frame[window.clone()];
    let padded = window.start == 5 && frame[..5] == [0, 0, 0, 0, 0xff];
    let (prepare, service) = match (packet[0], packet[1] & LENGTH, *packet.get(2)?) {
        // The measured STATUS and READ with an FF after the four skips
        // take longer than the unpadded control at short gaps.
        (1, 3, 0) if padded => (13_050, 17_750),
        (1, 3, 0) => (12_525, 17_750),
        (2, 8, 4) if padded => (13_050, 27_050),
        (2, 8, 4) => (12_525, 27_250),
        (10, 1, 5) => (12_525, 28_550),
        _ => return None,
    };
    Some(EepromTiming {
        preparation: 2 * prepare,
        service: 2 * service,
    })
}

pub(super) struct PollRequest {
    ports: usize,
    command: Option<u8>,
}

/// Consecutive, identical standard polls or a terminated no-wire packet.
/// Use the live layout for RD64B as direct PIF writes can edit a packet.
pub(super) fn poll(frame: &[u8; PIF_BYTES], layout: &PacketLayout) -> Option<PollRequest> {
    let mut command = None;
    let mut ports = 0;
    for channel in &layout[..PORTS] {
        let Channel::Packet(window) = channel else {
            break;
        };
        let opcode = match frame[window.clone()] {
            [1, rx, 1, _, _, _, _] if rx & LENGTH == 4 => 1,
            [1, rx, op @ (0 | RESET_INFO), _, _, _] if rx & LENGTH == 3 => op,
            _ => return None,
        };
        if command.replace(opcode).is_some_and(|prior| prior != opcode) {
            return None;
        }
        ports += 1;
    }
    if !layout[ports..].iter().all(|c| matches!(c, Channel::Skip)) {
        return None;
    }
    if ports == 0 {
        // Distinguish an explicit empty list from discarded windows,
        // skipped TX handshakes and all-padding buffers.
        let terminator = frame[..PIF_BYTES - 1]
            .iter()
            .copied()
            .filter(|&b| b != 0xff)
            .take(CHANNELS)
            .find(|&b| b != 0);
        if terminator != Some(0xfe) {
            return None;
        }
    }
    Some(PollRequest { ports, command })
}

/// Nominal service after preparation. See the Accu64 timing cohorts
/// and extrapolations in ARCHITECTURE.md. Count advances every two ticks.
pub(super) fn poll_ticks(poll: PollRequest, connected: [bool; PORTS]) -> Option<u64> {
    let responders = connected[..poll.ports]
        .iter()
        .filter(|&&present| present)
        .count();
    let count = match (poll.command, poll.ports, responders) {
        (None, 0, 0) => 7_300,
        (Some(1), 1, n) => [17_100, 19_500][n],
        (Some(1), 2, 2) => 31_700,
        (Some(1), 3, 3) => 43_800,
        // No cohort covers two or three addressed ports with an absent pad.
        // The READ rows above (fresh cohorts minus the preparation estimate)
        // fit 7,200 Count plus 9,900 per absent and 12,200 per responding
        // addressed port within 100 Count, so these use that fit.
        (Some(1), ports @ (2 | 3), n) if n < ports => {
            let absent = (ports - n) as u64;
            7_200 + 9_900 * absent + 12_200 * n as u64
        }
        (Some(1), 4, n) => [46_800, 49_000, 51_400, 53_600, 56_000][n],
        (Some(0), 1, n) => [18_100, 19_000][n],
        (Some(0), 4, n) => [50_400, 51_100, 51_800, 52_700, 53_400][n],
        (Some(RESET_INFO), 1, n) => [17_900, 18_700][n],
        (Some(RESET_INFO), 4, n) => [50_400, 50_900, 51_500, 51_900, 52_500][n],
        // libultra's osContSetCh can select two or three ports, so
        // osContStartQuery and osContReset send INFO and reset there. No
        // cohort covers them; the one- and four-port rows above fit these
        // within 100 (INFO) and 150 (reset) Count.
        (Some(0), ports @ (2 | 3), n) => {
            let absent = (ports - n) as u64;
            7_400 + 10_750 * absent + 11_500 * n as u64
        }
        (Some(RESET_INFO), ports @ (2 | 3), n) => {
            let absent = (ports - n) as u64;
            7_200 + 10_800 * absent + 11_350 * n as u64
        }
        _ => return None,
    };
    Some(count * 2)
}

/// Accessory read (02, three bytes out, 33 back) and write (03, 35 out, one
/// back) each move 36 bytes, 31 more than a one-port READ poll.
const PAK_BLOCK: [(u8, u8, u8); 2] = [(2, 3, 33), (3, 35, 1)];

/// Count for a lone transfer of `bytes` bytes on the wire: the settled
/// one-port READ service, which moves five, plus 1,500 Count, eight bits at
/// the nominal four microseconds per bit, for each further byte.
fn lone_transfer_count(bytes: u8) -> u64 {
    12_000 + 1_500 * u64::from(bytes)
}

/// The one active channel, its port and its live packet, when every other
/// channel is skipped.
fn lone_packet<'a>(frame: &'a [u8; PIF_BYTES], layout: &PacketLayout) -> Option<(usize, &'a [u8])> {
    let mut active = layout
        .iter()
        .enumerate()
        .filter(|(_, channel)| !matches!(channel, Channel::Skip));
    let (port, Channel::Packet(window)) = active.next()? else {
        return None;
    };
    if active.next().is_some() || port >= PORTS || window.len() < 3 {
        return None;
    }
    Some((port, &frame[window.clone()]))
}

/// Nominal service for one Controller, Rumble or Transfer Pak block read or
/// write to a connected controller, with every other channel skipped. The
/// settled one-port READ service plus 31 bytes at the nominal four
/// microseconds per bit gives 19,500 + 46,500 Count. See ARCHITECTURE.md.
pub(super) fn pak_ticks(
    frame: &[u8; PIF_BYTES],
    layout: &PacketLayout,
    connected: [bool; PORTS],
) -> Option<u64> {
    let (port, packet) = lone_packet(frame, layout)?;
    let shape = (packet[2], packet[0] & LENGTH, packet[1] & LENGTH);
    (connected[port] && PAK_BLOCK.contains(&shape)).then_some(2 * lone_transfer_count(36))
}

/// Nominal service for one Voice Recognition Unit transfer, with every
/// other channel skipped, priced as [`pak_ticks`] prices a Pak block.
pub(super) fn voice_ticks(
    frame: &[u8; PIF_BYTES],
    layout: &PacketLayout,
    ports: [PortDevice; PORTS],
) -> Option<u64> {
    let (port, packet) = lone_packet(frame, layout)?;
    let bytes = (packet[0] & LENGTH) + (packet[1] & LENGTH);
    (ports[port] == PortDevice::Voice && super::voice::is_voice_transfer(packet[2]))
        .then_some(2 * lone_transfer_count(bytes))
}
