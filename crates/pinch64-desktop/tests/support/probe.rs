// SPDX-License-Identifier: GPL-3.0-or-later

//! Controller probe cartridges for desktop tests and the four-port example.

use super::{fill_list, rom, store, vi_ntsc};

pub use super::pif_exchange;

pub const FB: u32 = 0x0010_0000;
const RDP_LIST: u32 = 0xd00;
pub const FRAMES: u32 = 0xe00;
pub const REPLY: u32 = 0xf00;
/// The Rumble Pak status and motor frames, after the controller read frame.
const STATUS_FRAME: u32 = FRAMES + 0x40;
const MOTOR_FRAME: u32 = FRAMES + 0x80;
const STOP_FRAME: u32 = FRAMES + 0xc0;

/// One PIF frame: `packets` back to back, each `(bytes, reply length)` with
/// its reply bytes set to 0xff, then the end marker and the configure bit.
pub fn frame(packets: &[(&[u8], usize)]) -> Vec<u32> {
    let mut bytes = Vec::new();
    for (packet, reply) in packets {
        bytes.extend_from_slice(packet);
        bytes.extend(std::iter::repeat_n(0xff, *reply));
    }
    bytes.push(0xfe);
    bytes.resize(64, 0);
    bytes[63] = 1;
    bytes
        .chunks(4)
        .map(|word| u32::from_be_bytes(word.try_into().unwrap()))
        .collect()
}

/// A guest that starts the VI, optionally draws through the RDP or runs a
/// Rumble Pak's motor, then reads controllers 1–4 forever. A + Start
/// on that port stops the motor without ending the input loop.
pub fn probe(fill: bool, rumble: bool) -> Vec<u8> {
    probe_on(fill, rumble, 0)
}

/// `probe`, with the Rumble Pak frames addressed to controller `channel + 1`.
pub fn probe_on(fill: bool, rumble: bool, channel: usize) -> Vec<u8> {
    probe_with_prefix(Vec::new(), fill, rumble, channel)
}

pub fn probe_with_prefix(mut code: Vec<u32>, fill: bool, rumble: bool, channel: usize) -> Vec<u8> {
    code.extend(vi_ntsc(FB));
    if fill {
        code.push(0x3c08_a410); // lui t0, DPC
        code.extend(store(0x00, RDP_LIST));
        code.extend(store(0x04, RDP_LIST + 4 * 12));
    }
    if rumble {
        code.extend(pif_exchange(STATUS_FRAME, REPLY));
        assert!(channel < 4);
        code.extend(pif_exchange(MOTOR_FRAME, REPLY));
        // Each controller packet has three command bytes and four reply
        // bytes. Read the high button byte uncached after the SI transfer.
        let poll = code.len();
        code.extend(pif_exchange(FRAMES, REPLY));
        code.extend([
            0x3c08_a000,                                    // lui t0, KSEG1
            0x9109_0000 | (REPLY + 7 * channel as u32 + 3), // lbu t1, buttons(t0)
            0x3929_0090, // xori t1, t1, A | Start (an absent pad reads 0xff)
        ]);
        let back = poll as i32 - code.len() as i32 - 1;
        code.extend([0x1520_0000 | (back as u32 & 0xffff), 0]); // bnez t1, poll
        code.extend(pif_exchange(STOP_FRAME, REPLY));
    }
    let start = code.len();
    code.extend(pif_exchange(FRAMES, REPLY));
    let back = start as i32 - code.len() as i32 - 1;
    code.extend([0x1000_0000 | (back as u32 & 0xffff), 0]); // b start
    assert!(0x400 + 4 * code.len() as u32 <= RDP_LIST);
    code.resize(((RDP_LIST - 0x400) / 4) as usize, 0);
    code.extend(fill_list(FB));
    code.resize(((FRAMES - 0x400) / 4) as usize, 0);
    // Controller read (command 1, four reply bytes) on channels 0 to 3.
    let read: &[u8] = &[1, 4, 1];
    code.extend(frame(&[(read, 4); 4]));
    // A zero byte skips a channel.
    let skips = vec![(&[0u8][..], 0); channel];
    code.extend(frame(&[&skips[..], &[(&[1, 3, 0], 3)]].concat())); // controller status
    let mut motor = [1; 37];
    motor[..5].copy_from_slice(&[35, 1, 3, 0xc0, 0x1b]); // write ones to 0xc000
    code.extend(frame(&[&skips[..], &[(&motor[..], 1)]].concat()));
    if rumble {
        motor[5..].fill(0);
        code.extend(frame(&[&skips[..], &[(&motor[..], 1)]].concat()));
    }
    code.resize(((REPLY + 0x40 - 0x400) / 4) as usize, 0);
    rom(code)
}
