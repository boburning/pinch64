// SPDX-License-Identifier: GPL-3.0-or-later

//! The values the RDP stores in the Z buffer, executed by paraLLEl-RDP on a
//! real Vulkan device.
//!
//! Sources:
//! - Nintendo 64 Programming Manual, 15.5.9 "Z Image Format"
//!   (<https://ultra64.ca/files/documentation/online-manuals/man-v5-1/pro-man/pro15/15-05.htm>):
//!   Z is an 18-bit 15.3 fixed-point number, stored as a 14-bit float with a
//!   3-bit exponent and an 11-bit mantissa; its decoding table gives each
//!   exponent's shift and offset (0: 6, 0x00000; 1: 5, 0x20000; 2: 4, 0x30000;
//!   3: 3, 0x38000; 4: 2, 0x3c000; 5: 1, 0x3e000; 6: 0, 0x3f000; 7: 0,
//!   0x3f800), and "some precision may be lost" encoding. DeltaZ is stored as
//!   the 4-bit `log2(DeltaZpix)` (Equation 15-10, "a priority encoding"), and
//!   hidden bits "are logically positioned as the LSBs of every 16-bit word".
//! - The manual's bit layout is a figure only, so the layout comes from
//!   angrylion-rdp-plus `9c8b9ed3e7d7f00dff8bc872ccdd3fba1a3673fc` (MIT),
//!   `src/core/n64video/rdp/zbuffer.c`: `z_store` (lines 191–197) writes the
//!   exponent in bits 15:13, the mantissa in 12:2 and the top two bits of
//!   DeltaZ in 1:0 of the halfword, and DeltaZ's low two bits as the
//!   halfword's hidden bits; `z_build_com_table` encodes with the largest
//!   exponent whose offset does not exceed Z and truncates the mantissa, the
//!   inverse of the manual's table; `dz_compress` (lines 205–217) returns the
//!   highest set bit for a power of two (other values OR the bit positions of
//!   all their set bits). `rasterizer.c` `rdp_set_prim_depth` (lines 2771–2777)
//!   keeps Set Primitive Depth's 15-bit z, which becomes `z << 3` as a fully
//!   covered pixel's 15.3 Z (`sz = (z >> 10)`, line 482, then `>> 3` in
//!   `z_correct`, line 167).
//!
//! The fixtures read the hidden bits through [`pinch64_rdp::Rdp::hidden_rdram`],
//! one byte per halfword. DeltaZ is a power of two, as libdragon
//! `39d0d6096130836a65710da6730290701d060272` `rdpq_set_prim_depth_raw`
//! requires (`include/rdpq.h` lines 509–510): angrylion-rdp-plus and the
//! manual's "priority encoding" disagree for other values, and paraLLEl-RDP
//! follows angrylion there. Z from triangles, partially covered pixels, DeltaZ
//! of zero, other than a power of two or with bit 15 set, and Z compare against
//! stored values are not covered here.

mod common;

use common::*;

const FB: u32 = 0x0010_0000;
const ZB: u32 = 0x0012_0000;
const WIDTH: u32 = 64;
const HEIGHT: u32 = 32;
const CLEARED: u16 = 0xfffc;

/// Encodes an 18-bit Z with the manual's decoding table read backwards: the
/// largest exponent whose offset is at most `z`, and the mantissa truncated.
fn encode_z(z: u32) -> u16 {
    const FORMAT: [(u32, u32); 8] = [
        (6, 0x00000),
        (5, 0x20000),
        (4, 0x30000),
        (3, 0x38000),
        (2, 0x3c000),
        (1, 0x3e000),
        (0, 0x3f000),
        (0, 0x3f800),
    ];
    let exponent = FORMAT.iter().rposition(|&(_, add)| add <= z).unwrap();
    let (shift, add) = FORMAT[exponent];
    let mantissa = (z - add) >> shift;
    assert!(mantissa < 1 << 11, "{z:#x}");
    (exponent as u16) << 13 | (mantissa as u16) << 2
}

/// `log2(dz)`: the 4-bit encoding of a power-of-two DeltaZ.
fn encode_dz(dz: u16) -> u16 {
    assert!(dz.is_power_of_two());
    15 - dz.leading_zeros() as u16
}

/// Eight primitive-depth rectangles, one 15.3 Z in each exponent's range and
/// power-of-two DeltaZ values whose encodings (0, 1, 2, 3, 4, 8, 11 and 14)
/// use all four values of both halves, write Z
/// without comparing; every pixel at least one pixel inside each rectangle
/// must hold the encoded Z and DeltaZ, and pixels two outside keep the
/// cleared value.
#[test]
fn primitive_depth_stores_floating_point_z_and_delta_z() {
    const CASES: [(u16, u16); 8] = [
        (0x0123, 0x0001),
        (0x4567, 0x0002),
        (0x6123, 0x0004),
        (0x7123, 0x0008),
        (0x7923, 0x0010),
        (0x7c23, 0x0100),
        (0x7e23, 0x0800),
        (0x7f23, 0x4000),
    ];
    let origin = |i: usize| (4 + 14 * (i as u32 % 4), 4 + 14 * (i as u32 / 4));

    let mut rdp = renderer();
    clear_z(&mut rdp, ZB, WIDTH * HEIGHT);
    let mut commands = vec![
        set_color_image(FORMAT_RGBA, SIZE_16, WIDTH, FB),
        set_z_image(ZB),
        set_scissor(0, 0, px(WIDTH), px(HEIGHT)),
        combine_primitive(),
        set_primitive_color(0xf8f8_f8ff),
        one_cycle(Z_SOURCE_PRIMITIVE | Z_UPDATE),
    ];
    for (i, &(z, dz)) in CASES.iter().enumerate() {
        let (x, y) = origin(i);
        commands.push(set_primitive_depth(z, dz));
        commands.push(fill_rectangle(px(x), px(y), px(x + 8), px(y + 8)));
    }
    commands.push(sync_full());
    submit(&mut rdp, &commands);

    let hidden = rdp.hidden_rdram().unwrap();
    let mut mismatches = Vec::new();
    for (i, &(z, dz)) in CASES.iter().enumerate() {
        let (x, y) = origin(i);
        let dz = encode_dz(dz);
        let word = encode_z(u32::from(z) << 3) | dz >> 2;
        for py in y + 1..y + 7 {
            for px in x + 1..x + 7 {
                let actual = pixel16(&mut rdp, ZB, WIDTH, px, py);
                let low = hidden[((ZB + (py * WIDTH + px) * 2) / 2) as usize];
                if (actual, u16::from(low)) != (word, dz & 3) {
                    mismatches.push(format!(
                        "z {z:#06x} ({px}, {py}): {actual:#06x} hidden {low}, \
                         expected {word:#06x} hidden {}",
                        dz & 3
                    ));
                }
            }
        }
        for (px, py) in [
            (x - 2, y + 4),
            (x + 10, y + 4),
            (x + 4, y - 2),
            (x + 4, y + 10),
        ] {
            let actual = pixel16(&mut rdp, ZB, WIDTH, px, py);
            if actual != CLEARED {
                mismatches.push(format!("outside ({px}, {py}): {actual:#06x}"));
            }
        }
    }
    assert!(
        mismatches.is_empty(),
        "{} mismatches:\n{}",
        mismatches.len(),
        mismatches[..mismatches.len().min(16)].join("\n")
    );
}

/// The encoder follows the manual's table: each exponent's smallest Z
/// encodes as mantissa 0, and decoding an encoded Z returns it with the
/// shifted-out bits cleared.
#[test]
fn the_z_encoder_inverts_the_manuals_decoding_table() {
    for (exponent, add) in [
        0x00000, 0x20000, 0x30000, 0x38000, 0x3c000, 0x3e000, 0x3f000, 0x3f800,
    ]
    .into_iter()
    .enumerate()
    {
        assert_eq!(encode_z(add), (exponent as u16) << 13);
    }
    assert_eq!(encode_z(0x3ffff), 7 << 13 | 0x7ff << 2);
    assert_eq!(encode_z(0x22b38), 1 << 13 | (0x2b38 >> 5) << 2);
}
