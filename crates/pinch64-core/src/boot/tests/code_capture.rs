// SPDX-License-Identifier: GPL-3.0-or-later

//! The code capture's log of PI ROM copies, through the real PI.

use super::*;

#[test]
fn a_rom_copy_past_the_image_keeps_the_bytes_the_pi_left_there() {
    // Copy 0x20 bytes from 4 bytes before the end of the 4 KiB image.
    let program = [
        0x3c08_a460, // lui t0, 0xa460 (PI)
        0x3409_2000, // ori t1, zero, 0x2000
        0xad09_0000, // sw t1, PI_DRAM_ADDR(t0)
        0x3c09_1000, // lui t1, 0x1000
        0x3529_0ffc, // ori t1, t1, 0x0ffc
        0xad09_0004, // sw t1, PI_CART_ADDR(t0)
        0x3409_001f, // ori t1, zero, 0x1f
        0xad09_000c, // sw t1, PI_WR_LEN(t0)
    ];
    let mut m = stall_probe(UNCACHED_CODE, &program);
    let image = m.cartridge.as_deref().unwrap().bytes().to_vec();
    assert_eq!(image.len(), 0x1000);
    m.enable_code_capture(0x8000_0000..0x8000_0020);
    run_probe(&mut m, 4_000);
    let capture = m
        .code_observer
        .as_ref()
        .unwrap()
        .capture
        .as_deref()
        .unwrap();
    let copies = capture.copies();
    assert!(copies.iter().any(|(_, _, past)| !past.is_empty()));
    let mut copied = 0;
    for (ram, cartridge, past) in copies {
        let offset = (cartridge - 0x1000_0000) as usize;
        let within = image.len().saturating_sub(offset).min(ram.len());
        let written = &m.ram[ram.clone()];
        assert_eq!(written[..within], image[offset..offset + within]);
        assert_eq!(&written[within..], past);
        copied += ram.len();
    }
    assert_eq!(copied, 0x20);
}
