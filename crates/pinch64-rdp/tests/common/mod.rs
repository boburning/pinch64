// SPDX-License-Identifier: GPL-3.0-or-later

//! RDP command encoders and renderer setup shared by the fixtures.
//!
//! Field positions follow the N64brew "Reality Display Processor/Commands" page,
//! revision 5947 (<https://n64brew.dev/wiki/Reality_Display_Processor/Commands?oldid=5947>).
//! A command doubleword's bits 63:32 are the first word; the opcode is bits 61:56.
//! Coordinates are unsigned 10.2 fixed point.

#![allow(dead_code)]

use pinch64_rdp::{RDRAM_BASE_BYTES, Rdp};

pub const FORMAT_RGBA: u32 = 0;
pub const SIZE_16: u32 = 2;
pub const CYCLE_FILL: u32 = 3;

/// Whole pixels to u10.2.
pub const fn px(value: u32) -> u32 {
    value << 2
}

fn op(opcode: u32) -> u32 {
    opcode << 24
}

/// Set Color Image (0x3F): format 55:53, size 52:51, width-1 41:32, address 23:0.
pub fn set_color_image(format: u32, size: u32, width: u32, address: u32) -> [u32; 2] {
    [
        op(0x3f) | format << 21 | size << 19 | (width - 1),
        address & 0x00ff_ffff,
    ]
}

/// Set Scissor (0x2D): upper-left x 55:44, y 43:32; lower-right x 23:12, y 11:0.
pub fn set_scissor(ulx: u32, uly: u32, lrx: u32, lry: u32) -> [u32; 2] {
    [op(0x2d) | ulx << 12 | uly, lrx << 12 | lry]
}

/// Set Other Modes (0x2F) with only the cycle type (53:52) set.
pub fn set_other_modes_cycle(cycle_type: u32) -> [u32; 2] {
    [op(0x2f) | cycle_type << 20, 0]
}

/// Set Fill Color (0x37): the 32-bit value in bits 31:0.
pub fn set_fill_color(color: u32) -> [u32; 2] {
    [op(0x37), color]
}

/// Fill Rectangle (0x36): lower-right x 55:44, y 43:32; upper-left x 23:12, y 11:0.
pub fn fill_rectangle(ulx: u32, uly: u32, lrx: u32, lry: u32) -> [u32; 2] {
    [op(0x36) | lrx << 12 | lry, ulx << 12 | uly]
}

pub fn sync_pipe() -> [u32; 2] {
    [op(0x27), 0]
}

pub fn sync_full() -> [u32; 2] {
    [op(0x29), 0]
}

/// Creates a renderer, failing loudly when no Vulkan device can run it: these
/// fixtures need real paraLLEl-RDP execution and have no fallback.
pub fn renderer() -> Rdp {
    match Rdp::new(RDRAM_BASE_BYTES) {
        Ok(rdp) => {
            eprintln!("paraLLEl-RDP device: {}", rdp.device());
            rdp
        }
        Err(error) => panic!(
            "paraLLEl-RDP fixtures need a Vulkan device ({error}); \
             install a Vulkan driver such as Mesa lavapipe"
        ),
    }
}

pub fn submit(rdp: &mut Rdp, commands: &[[u32; 2]]) {
    for command in commands {
        rdp.command(command).expect("well-formed command");
    }
}

/// Reads a 16-bit framebuffer pixel.
pub fn pixel16(rdp: &mut Rdp, base: u32, width: u32, x: u32, y: u32) -> u16 {
    let address = (base + (y * width + x) * 2) as usize;
    rdp.rdram()
        .expect("host access")
        .read_u16(address)
        .expect("in RDRAM")
}
