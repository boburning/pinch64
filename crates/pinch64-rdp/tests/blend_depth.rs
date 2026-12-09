// SPDX-License-Identifier: GPL-3.0-or-later

//! Rectangles through the color combiner (1- and 2-cycle), blender and Z
//! buffer, executed by paraLLEl-RDP on a real Vulkan device.
//!
//! Field positions come from N64brew "Reality Display Processor/Commands"
//! revision 5947 (see `common`): Set Other Modes (cycle type 53:52, 1 for
//! 2-cycle), Set Combine Mode (inputs A, B, C, D: 0 COMBINED, 3 PRIMITIVE,
//! 5 ENVIRONMENT; RGB A and B read zero for any of 8-15 and RGB C for any of
//! 16-31, so the fixtures use 15 and 31; RGB D and every alpha input read zero
//! at 7; alpha C 0 is the LOD fraction, not COMBINED, as in angrylion-rdp-plus
//! `set_suba_rgb_input`, `set_subb_rgb_input`, `set_mul_rgb_input`,
//! `set_add_rgb_input`, `set_sub_alpha_input` and `set_mul_alpha_input`),
//! Set Primitive Depth, Set Fog/Blend/Environment Color and the blender
//! selectors (P/M: 0 combined color, 1 framebuffer, 2 blend color, 3 fog
//! color; A: 0 combined alpha, 1 fog alpha; B: 0 one minus A, 3 zero). "No
//! dither" is value 3 of both dither selectors (libdragon
//! `SOM_RGBDITHER_NONE`, `SOM_ALPHADITHER_NONE`).
//!
//! Behavior comes from the Nintendo 64 Programming Manual, 15.5 "Blender"
//! (<https://ultra64.ca/files/documentation/online-manuals/man-v5-1/pro-man/pro15/15-05.htm>):
//! the blender computes `(p * a + m * b) / (a + b)`, and among its Z terms a
//! nearer pixel passes (`InFront = PixZ < MemZ`). The depth fixture relies only
//! on that order, with depths far apart; it does not separate `<` from `<=`.
//! The cleared Z value 0xfffc is libultra's farthest (`G_MAXFBZ` with zero
//! dz, `GPACK_ZDZ`).
//!
//! That a fully covered pixel without force blend is not blended, and so takes
//! P, is not in those pages: it is a cross-check against angrylion-rdp-plus
//! `blender_1cycle` (`!blend_en` writes the first P input). Rounding is not
//! documented either. Blended expectations therefore use `a` = fog alpha 0xff
//! with `b = 1 - a` and 8-bit channels `8k + 7` for `k` up to 27, which give
//! 5-bit channel `k` whether the blender divides by 31 or 32 and truncates,
//! with memory channels of at most 3 (5-bit) so that a small leak of M does
//! not carry. A `b` of one, rather than `1 - a`, would add all of that memory.
//! Or they use fog alpha 0, where `b` is whole and the result is exactly M.
//! Partial blends are bracketed instead: the pixel must lie within the 5-bit
//! results of the documented formula and of those 5-bit weights.
//!
//! 16-bit pixels are RGBA 5/5/5/1, and their low bit holds coverage, which is
//! not asserted. Rectangles stay away from the scissor's bounds, and only
//! pixels at least one pixel inside their edges are asserted, because the
//! page leaves edge inclusion in 1-cycle mode to the rasterizer.

mod common;

use common::*;
use pinch64_rdp::Rdp;

const FB: u32 = 0x0010_0000;
const ZB: u32 = 0x0012_0000;
const WIDTH: u32 = 32;
const HEIGHT: u32 = 32;

/// Blender selectors for both cycles: P 31:30, A 27:26, M 23:22, B 19:18.
fn blender(p: u32, a: u32, m: u32, b: u32) -> u32 {
    p << 30 | p << 28 | a << 26 | a << 24 | m << 22 | m << 20 | b << 18 | b << 16
}

const FORCE_BLEND: u32 = 1 << 14;
const IMAGE_READ: u32 = 1 << 6;
const Z_SOURCE_PRIMITIVE: u32 = 1 << 2;

fn set_fog_color(rgba: u32) -> [u32; 2] {
    [0x3800_0000, rgba]
}

fn set_blend_color(rgba: u32) -> [u32; 2] {
    [0x3900_0000, rgba]
}

/// Set Primitive Depth: z 31:16, dz 15:0.
fn set_primitive_depth(z: u16, dz: u16) -> [u32; 2] {
    [0x2e00_0000, u32::from(z) << 16 | u32::from(dz)]
}

/// Fills the color image with `color` and sets the image, scissor and combiner.
fn setup(rdp: &mut Rdp, color: u16) {
    let bytes: Vec<u8> = std::iter::repeat_n(color.to_be_bytes(), (WIDTH * HEIGHT) as usize)
        .flatten()
        .collect();
    rdp.rdram().unwrap().write(FB as usize, &bytes).unwrap();
    submit(
        rdp,
        &[
            set_color_image(FORMAT_RGBA, SIZE_16, WIDTH, FB),
            set_scissor(0, 0, px(WIDTH), px(HEIGHT)),
            combine_primitive(),
        ],
    );
}

/// The 1-cycle rectangle from (`x`, `y`) to (`x` + 8, `y` + 8).
fn rectangle(x: u32, y: u32) -> [u32; 2] {
    fill_rectangle(px(x), px(y), px(x + 8), px(y + 8))
}

/// The pixel at (`x`, `y`) without its coverage bit, after all work retires.
fn color(rdp: &mut Rdp, x: u32, y: u32) -> u16 {
    pixel16(rdp, FB, WIDTH, x, y) & !1
}

/// Every pixel at least one pixel inside the rectangle at (`x`, `y`) has
/// `inside`, and pixels two outside it keep `outside`.
fn assert_rectangle(rdp: &mut Rdp, (x, y): (u32, u32), inside: u16, outside: u16) {
    for py in y + 1..y + 7 {
        for px in x + 1..x + 7 {
            assert_eq!(color(rdp, px, py), inside, "({px}, {py})");
        }
    }
    for (px, py) in [
        (x - 2, y + 4),
        (x + 10, y + 4),
        (x + 4, y - 2),
        (x + 4, y + 10),
    ] {
        assert_eq!(color(rdp, px, py), outside & !1, "({px}, {py})");
    }
}

#[test]
fn without_force_blend_a_covered_pixel_takes_p_unblended() {
    // P combined color, A fog alpha 0, M blend color, B 1 - A: blended, the
    // pixel would be exactly M (the green blend color).
    let mut rdp = renderer();
    let background = rgb5(1, 2, 3) | 1;
    setup(&mut rdp, background);
    submit(
        &mut rdp,
        &[
            one_cycle(blender(0, 1, 2, 0)),
            set_primitive_color(0x8040_c0ff),
            set_fog_color(0),
            set_blend_color(0x00f8_00ff),
            rectangle(8, 8),
            sync_full(),
        ],
    );
    assert_rectangle(&mut rdp, (8, 8), rgb5(16, 8, 24), background);
}

#[test]
fn a_forced_blend_at_full_fog_alpha_writes_p() {
    let mut rdp = renderer();
    // Gray memory 3: how much of M a B of 1 - 0xff still lets through is not
    // documented, but it stays below one step (see the module notes), while a
    // B of one would add 3 to each channel.
    let background = rgb5(3, 3, 3) | 1;
    setup(&mut rdp, background);
    submit(
        &mut rdp,
        &[
            // P fog color, A fog alpha, M framebuffer, B 1 - A.
            one_cycle(blender(3, 1, 1, 0) | FORCE_BLEND | IMAGE_READ),
            set_primitive_color(0x0000_00ff),
            set_blend_color(0xf800_00ff),
            set_fog_color(0x8747_c7ff),
            rectangle(8, 8),
            sync_full(),
        ],
    );
    assert_rectangle(&mut rdp, (8, 8), rgb5(16, 8, 24), background);
}

#[test]
fn a_forced_blend_at_zero_fog_alpha_writes_m() {
    // P fog color (red), A fog alpha 0, M blend color, B 1 - A: exactly M.
    let mut rdp = renderer();
    let background = rgb5(31, 31, 31) | 1;
    setup(&mut rdp, background);
    submit(
        &mut rdp,
        &[
            one_cycle(blender(3, 1, 2, 0) | FORCE_BLEND),
            set_primitive_color(0x00f8_00ff),
            set_fog_color(0xf800_0000),
            set_blend_color(0x8040_c0ff),
            rectangle(8, 8),
            sync_full(),
        ],
    );
    assert_rectangle(&mut rdp, (8, 8), rgb5(16, 8, 24), background);
}

/// The host clears the Z buffer to its farthest value; then primitive-depth
/// rectangles overlap: red, a farther green, a nearer blue without Z update,
/// and white overlapping blue's right half at a depth between blue's and the
/// cleared value.
#[test]
fn primitive_depth_passes_only_nearer_pixels_and_updates_only_when_enabled() {
    let mut rdp = renderer();
    let background = rgb5(0, 0, 0) | 1;
    setup(&mut rdp, background);
    clear_z(&mut rdp, ZB, WIDTH * HEIGHT);
    let z = Z_SOURCE_PRIMITIVE | Z_COMPARE;
    let draw = |depth: u16, modes: u32, rgba: u32, x: u32| {
        [
            sync_pipe(),
            one_cycle(modes),
            set_primitive_depth(depth, 1),
            set_primitive_color(rgba),
            rectangle(x, 8),
        ]
    };
    let red = 0xf800_00ff;
    let green = 0x00f8_00ff;
    let blue = 0x0000_f8ff;
    let white = 0xf8f8_f8ff;
    let mut commands = vec![set_z_image(ZB)];
    commands.extend(draw(0x2000, z | Z_UPDATE, red, 8)); // x 8..16: passes the cleared buffer
    commands.extend(draw(0x6000, z | Z_UPDATE, green, 8)); // farther: rejected
    commands.extend(draw(0x1000, z, blue, 12)); // x 12..20: nearer than red, no update
    commands.extend(draw(0x1800, z | Z_UPDATE, white, 16)); // x 16..24: over blue's right half
    commands.push(sync_full());
    submit(&mut rdp, &commands);

    // Red from x 9 to 11, blue over red from 13 to 15, and white from 17
    // to 22: over blue from 17 to 19, where blue left the cleared Z.
    for y in 9..15 {
        for x in 9..12 {
            assert_eq!(color(&mut rdp, x, y), rgb5(31, 0, 0), "red ({x}, {y})");
        }
        for x in 13..16 {
            assert_eq!(color(&mut rdp, x, y), rgb5(0, 0, 31), "blue ({x}, {y})");
        }
        for x in 17..23 {
            assert_eq!(color(&mut rdp, x, y), rgb5(31, 31, 31), "white ({x}, {y})");
        }
    }
    assert_eq!(color(&mut rdp, 4, 12), 0, "outside");
}

/// The 5-bit results a partial blend may give for one channel: the
/// Programming Manual's `(p * a + m * b) / (a + b)` with `b = 1 - a` over
/// 8-bit weights, and the 5-bit weights with one added to B that
/// angrylion-rdp-plus and paraLLEl-RDP use (`(p * a0 + m * (b0 + 1)) >> 5`),
/// with 5-bit memory widened either as `m << 3` or by repeating its top bits.
fn partial_blend_range(p: u32, m5: u32, alpha: u32) -> (u16, u16) {
    let documented = |m: u32| (f64::from(p * alpha) + f64::from(m * (255 - alpha))) / 255.0;
    let weighted = |m: u32| f64::from((p * (alpha >> 3) + m * (((255 - alpha) >> 3) + 1)) >> 5);
    let memory = [m5 << 3, m5 << 3 | m5 >> 2];
    let results: Vec<u16> = memory
        .iter()
        .flat_map(|&m| [documented(m), weighted(m)])
        .map(|value| (value / 8.0).floor() as u16)
        .collect();
    (
        *results.iter().min().unwrap(),
        *results.iter().max().unwrap(),
    )
}

/// Forced blends of a fog color over memory at fog alpha 0x80 and 0x40 land
/// where the documented formula and the 5-bit weights agree. For red and
/// green, which start far apart, that is strictly between P and M; blue
/// starts equal in both and must stay put.
///
/// Here the 5-bit-weight model, which is the arithmetic of paraLLEl-RDP
/// `blender.h` and angrylion-rdp-plus, never widens the bracket the
/// documented formula gives, so the expectation does not rest on the
/// backend's own arithmetic. paraLLEl-RDP reads memory color without image
/// read, so this fixture cannot catch a missing IMAGE_READ.
#[test]
fn a_forced_blend_at_partial_fog_alpha_mixes_p_and_memory() {
    let memory = [2, 30, 16];
    let fog = [30 * 8 + 4, 2 * 8 + 4, 16 * 8 + 4];
    for alpha in [0x80, 0x40] {
        let mut rdp = renderer();
        let background = rgb5(memory[0], memory[1], memory[2]) | 1;
        setup(&mut rdp, background);
        submit(
            &mut rdp,
            &[
                // P fog color, A fog alpha, M framebuffer, B 1 - A.
                one_cycle(blender(3, 1, 1, 0) | FORCE_BLEND | IMAGE_READ),
                set_primitive_color(0x0000_00ff),
                set_fog_color(fog[0] << 24 | fog[1] << 16 | fog[2] << 8 | alpha),
                rectangle(8, 8),
                sync_full(),
            ],
        );
        let ranges: Vec<(u16, u16)> = (0..3)
            .map(|c| partial_blend_range(fog[c], u32::from(memory[c]), alpha))
            .collect();
        for (c, &(low, high)) in ranges.iter().enumerate().take(2) {
            // Red and green start far apart, so a blend lies strictly
            // between them.
            let (p5, m5) = ((fog[c] >> 3) as u16, memory[c]);
            assert!(
                p5.min(m5) < low && high < p5.max(m5),
                "alpha {alpha:#x} channel {c}: {low}..={high} not between P and M"
            );
        }
        for y in 9..15 {
            for x in 9..15 {
                let pixel = color(&mut rdp, x, y);
                let channels = [pixel >> 11, pixel >> 6 & 31, pixel >> 1 & 31];
                for (c, &(low, high)) in ranges.iter().enumerate() {
                    assert!(
                        (low..=high).contains(&channels[c]),
                        "alpha {alpha:#x} ({x}, {y}) channel {c}: {} not in {low}..={high}",
                        channels[c]
                    );
                }
            }
        }
        assert_eq!(color(&mut rdp, 4, 12), background & !1, "outside");
    }
}

/// One combiner cycle, `(a - b) * c + d` for RGB and for alpha, as Set
/// Combine Mode's input numbers.
struct Cycle {
    rgb: [u32; 4],
    alpha: [u32; 4],
}

/// Set Combine Mode (0x3C) with separate cycles. High word: RGB A0 23:20,
/// RGB C0 19:15, alpha A0 14:12, alpha C0 11:9, RGB A1 8:5, RGB C1 4:0. Low
/// word: RGB B0 31:28, RGB B1 27:24, alpha A1 23:21, alpha C1 20:18, RGB D0
/// 17:15, alpha B0 14:12, alpha D0 11:9, RGB D1 8:6, alpha B1 5:3, alpha D1
/// 2:0 (as `combine_d` in `common`).
fn combine(first: &Cycle, second: &Cycle) -> [u32; 2] {
    let ([a0, b0, c0, d0], [aa0, ab0, ac0, ad0]) = (first.rgb, first.alpha);
    let ([a1, b1, c1, d1], [aa1, ab1, ac1, ad1]) = (second.rgb, second.alpha);
    [
        0x3c00_0000 | a0 << 20 | c0 << 15 | aa0 << 12 | ac0 << 9 | a1 << 5 | c1,
        b0 << 28
            | b1 << 24
            | aa1 << 21
            | ac1 << 18
            | d0 << 15
            | ab0 << 12
            | ad0 << 9
            | d1 << 6
            | ab1 << 3
            | ad1,
    ]
}

/// Set Environment Color (0x3B): RGBA 31:0.
fn set_env_color(rgba: u32) -> [u32; 2] {
    [0x3b00_0000, rgba]
}

/// Set Other Modes with cycle type 1 (2-cycle, bits 53:52), no dither, and
/// `low` as bits 31:0.
fn two_cycle(low: u32) -> [u32; 2] {
    [one_cycle(low)[0] | 1 << 20, low]
}

/// In 2-cycle mode the second combiner cycle takes the first cycle's result
/// as COMBINED. The first cycle passes the primitive color; the second
/// multiplies COMBINED by the environment color: `(A - B) * C + D` with A
/// COMBINED, B and D zero and C ENVIRONMENT (N64brew "Reality Display
/// Processor/Commands", Set Combine Mode; libdragon `rdpq_macros.h` and
/// angrylion-rdp-plus `rdp_set_combine` agree on the inputs).
///
/// Each product is chosen so that `p * e / 256` is a whole number that also
/// survives `/ 255` and rounding (`+ 0x80 >> 8` in paraLLEl-RDP and
/// angrylion-rdp-plus) within the same 5-bit step. The blender passes the
/// combined color unchanged through both cycles: P and M are the combined
/// color (cycle 0) or the first cycle's blend (cycle 1), A is combined alpha
/// (0xff from the primitive) and B is zero, so `(p * a + m * b) / (a + b)`
/// is P, and without force blend the second cycle writes P.
#[test]
fn two_cycle_mode_feeds_the_first_combiner_cycle_into_the_second() {
    const COMBINED: u32 = 0;
    const PRIMITIVE: u32 = 3;
    const ENVIRONMENT: u32 = 5;
    const ZERO_A: u32 = 15;
    const ZERO_B: u32 = 15;
    const ZERO_C: u32 = 31;
    const ZERO_D: u32 = 7;
    const ZERO_ALPHA: u32 = 7;
    let mut rdp = renderer();
    let background = 1;
    setup(&mut rdp, background);
    let first = Cycle {
        rgb: [ZERO_A, ZERO_B, ZERO_C, PRIMITIVE],
        alpha: [ZERO_ALPHA, ZERO_ALPHA, ZERO_ALPHA, PRIMITIVE],
    };
    let second = Cycle {
        rgb: [COMBINED, ZERO_B, ENVIRONMENT, ZERO_D],
        alpha: [ZERO_ALPHA, ZERO_ALPHA, ZERO_ALPHA, COMBINED],
    };
    // Primitive 200, 64, 248 times environment 128, 192, 64 over 256:
    // 100, 48 and 62, 5-bit 12, 6 and 7. Unmultiplied, the primitive would
    // give 25, 8 and 31.
    submit(
        &mut rdp,
        &[
            two_cycle(blender(0, 0, 0, 3)),
            combine(&first, &second),
            set_primitive_color(0xc840_f8ff),
            set_env_color(0x80c0_40ff),
            rectangle(8, 8),
            sync_full(),
        ],
    );
    assert_rectangle(&mut rdp, (8, 8), rgb5(12, 6, 7), background);
}
