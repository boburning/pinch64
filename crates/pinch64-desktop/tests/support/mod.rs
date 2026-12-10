// SPDX-License-Identifier: GPL-3.0-or-later

//! Hand-assembled cartridge images for the desktop's integration tests.

#![allow(dead_code, reason = "each test binary uses its own subset")]

pub const COMPAT_IPL3: &[u8; 4096] =
    include_bytes!("../../../pinch64-core/tests/fixtures/libdragon-ipl3-compat.z64");

/// `lui`/`ori` of `value` into t1, then `sw t1, offset(t0)`.
pub fn store(offset: u32, value: u32) -> [u32; 3] {
    [
        0x3c09_0000 | value >> 16,
        0x3529_0000 | value & 0xffff,
        0xad09_0000 | offset,
    ]
}

/// Start the VI on a 640-pixel 16-bit framebuffer at `fb`.
pub fn vi_ntsc(fb: u32) -> Vec<u32> {
    let mut code = Vec::new();
    // libdragon `vi_ntsc_p` (src/vi.h at e356bf3f), 16-bit output.
    code.push(0x3c08_a440); // lui t0, VI
    for (offset, value) in [
        (0x04, fb),
        (0x08, 640),
        (0x14, 0x03e5_2239),
        (0x18, 0x0000_020d),
        (0x1c, 0x0000_0c15),
        (0x20, 0x0c15_0c15),
        (0x24, 0x006c_02ec),
        (0x28, 0x0025_01ff),
        (0x2c, 0x000e_0204),
        (0x30, 0x400),
        (0x34, 0x400),
        (0x00, 0x3302),
    ] {
        code.extend(store(offset, value));
    }
    code
}

/// An RDP command list that fills a 640x240 16-bit framebuffer at `fb` with
/// red. N64brew "Reality Display Processor/Commands" rev. 5947 encodings.
pub fn fill_list(fb: u32) -> [u32; 12] {
    [
        0x3f10_027f, // SET_COLOR_IMAGE RGBA 16-bit, width 640
        fb,
        0x2d00_0000, // SET_SCISSOR (0, 0) to (639.0, 240.0)
        0x009f_c3c0,
        0x2f30_0000, // SET_OTHER_MODES, FILL cycle
        0,
        0x3700_0000, // SET_FILL_COLOR, RGBA 5/5/5/1 red twice
        0xf801_f801,
        0x369f_c3bc, // FILL_RECTANGLE (0, 0) to (639, 239)
        0,
        0x2900_0000, // SYNC_FULL
        0,
    ]
}

fn pi_wait() -> [u32; 6] {
    [
        0x8d0c_0010, // poll PI_STATUS.DMA_BUSY
        0x318c_0001,
        0x1580_fffd,
        0,
        0x340c_0002,
        0xad0c_0010, // clear the PI interrupt
    ]
}

/// Increment the guest's first SRAM word using PI DMA through `buffer`.
pub fn count_sram(buffer: u32) -> Vec<u32> {
    let mut code = vec![
        0x3c08_a460,          // lui t0, PI
        0x3c09_0800,          // t1 = SRAM, PI address 0x0800_0000
        0x340a_0000 | buffer, // t2 = RDRAM buffer
        0x340b_0003,          // t3 = four bytes minus one
        0xad0a_0000,          // PI_DRAM_ADDR
        0xad09_0004,          // PI_CART_ADDR
        0xad0b_000c,          // PI_WR_LEN copies SRAM to RDRAM
    ];
    code.extend(pi_wait());
    code.extend([
        0x3c0d_a000,          // t5 = uncached RDRAM
        0x8dae_0000 | buffer, // lw t6, buffer
        0x25ce_0001,          // addiu t6, t6, 1
        0xadae_0000 | buffer, // sw t6, buffer
        0xad0a_0000,          // PI_DRAM_ADDR
        0xad09_0004,          // PI_CART_ADDR
        0xad0b_0008,          // PI_RD_LEN copies RDRAM to SRAM
    ]);
    code.extend(pi_wait());
    code
}

/// Exchange the PIF frame at RDRAM `frame` and store the PIF's reply at
/// RDRAM `reply`.
pub fn pif_exchange(frame: u32, reply: u32) -> Vec<u32> {
    let wait = [
        0x8d0b_0018, // poll SI_STATUS busy bits
        0x316b_0003,
        0x1560_fffd,
        0,
        0xad00_0018, // acknowledge SI
    ];
    let mut code = vec![
        0x3c08_a480, // lui t0, SI
        0x3c0a_1fc0, // t2 = PIF RAM
        0x354a_07c0,
        0x3409_0000 | frame, // t1 = frame
        0xad09_0000,         // SI_DRAM_ADDR
        0xad0a_0010,         // SI_PIF_ADDR_WR64B
    ];
    code.extend(wait);
    code.extend([
        0x3409_0000 | reply,
        0xad09_0000, // SI_DRAM_ADDR
        0xad0a_0004, // SI_PIF_ADDR_RD64B
    ]);
    code.extend(wait);
    code
}

/// A cartridge image: libdragon's compatibility IPL3, then `code` loaded at
/// RDRAM 0x400, with a 32 KiB SRAM header.
pub fn rom(code: Vec<u32>) -> Vec<u8> {
    let mut rom = COMPAT_IPL3.to_vec();
    rom[0x10..0x14].copy_from_slice(&(4 * code.len() as u32).to_be_bytes());
    // Libdragon's header extension: 32 KiB SRAM.
    rom[0x3c..0x40].copy_from_slice(b"EDE\x30");
    rom.extend(code.into_iter().flat_map(u32::to_be_bytes));
    rom
}

/// A screenshot pixel, from a top-down or bottom-up 24/32-bit BMP.
pub fn bmp_pixel(bytes: &[u8], x: usize, y: usize) -> (usize, usize, [u8; 3]) {
    let u32_at = |at: usize| u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap());
    let i32_at = |at: usize| i32::from_le_bytes(bytes[at..at + 4].try_into().unwrap());
    assert_eq!(&bytes[..2], b"BM");
    let (offset, width, height) = (u32_at(10) as usize, i32_at(18) as usize, i32_at(22));
    let step = usize::from(u16::from_le_bytes([bytes[28], bytes[29]]) / 8);
    let rows = height.unsigned_abs() as usize;
    let row = if height > 0 { rows - 1 - y } else { y };
    let at = offset + row * (width * step).div_ceil(4) * 4 + x * step;
    (width, rows, [bytes[at + 2], bytes[at + 1], bytes[at]])
}
