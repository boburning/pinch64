// SPDX-License-Identifier: GPL-3.0-or-later
//! One public smoke cartridge for the libretro ABI probe and the desktop
//! window checks. No emulator crate constructs the probe or its expectations.

pub(crate) const SAVED: u32 = 0x5036_3421;
const IPL3: &[u8] = include_bytes!("../../pinch64-core/tests/fixtures/libdragon-ipl3-compat.z64");
const FRAMEBUFFER: u32 = 0x0010_0000;
const SAVED_AT: u32 = 0xC00;
const RED: u32 = 0xF801_F801;

// Libdragon vi_ntsc_p at e356bf3f, 640 pixels of 16 bits.
const VI_NTSC: &[(u32, u32)] = &[
    (0x04, FRAMEBUFFER),
    (0x08, 640),
    (0x14, 0x03E5_2239),
    (0x18, 0x0000_020D),
    (0x1C, 0x0000_0C15),
    (0x20, 0x0C15_0C15),
    (0x24, 0x006C_02EC),
    (0x28, 0x0025_01FF),
    (0x2C, 0x000E_0204),
    (0x30, 0x400),
    (0x34, 0x400),
    (0x00, 0x3302),
];

fn store(offset: u32, word: u32) -> [u32; 3] {
    // lui/ori t1, then sw t1,offset(t0)
    [
        0x3C09_0000 | word >> 16,
        0x3529_0000 | (word & 0xFFFF),
        0xAD09_0000 | offset,
    ]
}

pub(crate) fn image() -> Vec<u8> {
    let words = 640 * 240 / 2;
    let mut code = vec![0x3C08_A000]; // uncached RDRAM
    code.extend(store(SAVED_AT, SAVED));
    code.push(0x3C08_A460); // PI DMA to SRAM
    code.extend(store(0, SAVED_AT));
    code.extend(store(4, 0x0800_0000));
    code.extend(store(8, 3));
    code.extend([
        0x8D0C_0010,
        0x318C_0001,
        0x1580_FFFD,
        0, // wait for PI DMA
        0x340C_0002,
        0xAD0C_0010, // clear interrupt
        0x3C08_A000 | FRAMEBUFFER >> 16,
        0x3C09_0000 | RED >> 16,
        0x3529_0000 | (RED & 0xFFFF),
        0x3C0A_0000 | words >> 16,
        0x354A_0000 | (words & 0xFFFF),
        0xAD09_0000,
        0x2508_0004,
        0x254A_FFFF,
        0x1540_FFFC,
        0,           // fill 640x240
        0x3C08_A440, // VI
    ]);
    for &(offset, value) in VI_NTSC {
        code.extend(store(offset, value));
    }
    code.extend([0x1000_FFFF, 0]); // idle
    let mut image = IPL3.to_vec();
    image[0x10..0x14].copy_from_slice(&(4 * code.len() as u32).to_be_bytes());
    image[0x3C..0x40].copy_from_slice(b"EDE\x30"); // libdragon 32 KiB SRAM extension
    for word in code {
        image.extend(word.to_be_bytes());
    }
    image
}

#[test]
fn public_boot_guest_matches_the_installed_probe_fixture() {
    use crate::inputs::hex;
    use sha2::{Digest, Sha256};
    assert_eq!(
        hex(&Sha256::digest(image())),
        "cb2d6865cd5a13f001b6876dcd8c98ab90fff2b8ac1a8be4d5b8cb207d58adb2"
    );
}
