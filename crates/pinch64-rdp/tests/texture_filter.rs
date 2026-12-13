// SPDX-License-Identifier: GPL-3.0-or-later

//! Bilinear and median texture filtering in 1-cycle texture rectangles,
//! executed by paraLLEl-RDP on a real Vulkan device.
//!
//! A 4x4 RGBA 16-bit texture with unrelated channel values wraps in S and T
//! (mask 2). Each rectangle samples one texel per pixel from a start whose
//! fraction is the same for every pixel, so every pixel filters the same
//! way between its own 2x2 texels.
//!
//! Sources:
//! - Nintendo 64 Programming Manual 13.7.5.3, "Bilinear Filtering and Point
//!   Sampling"
//!   (<https://ultra64.ca/files/documentation/online-manuals/man-v5-1/pro-man/pro13/13-07.htm>):
//!   in BILERP mode a texel is a 1x1 square "with the sample point at the
//!   center", and wrapping lets BILERP use the texel from the opposite edge.
//! - libdragon `39d0d6096130836a65710da6730290701d060272` (Unlicense),
//!   `include/rdpq_macros.h` lines 582–584: Set Other Modes bits 45:44 are
//!   point sampling (0), bilinear (2) and "mid-texel average" (3).
//! - The filter itself is not in those sources, so it comes from
//!   angrylion-rdp-plus `9c8b9ed3e7d7f00dff8bc872ccdd3fba1a3673fc` (MIT),
//!   another emulator, so this is comparison evidence rather than hardware
//!   evidence: `src/core/n64video/rdp/` `tex.c` `texture_pipeline_cycle`
//!   (lines 160–485, the filter at 238–313) interpolates between three of
//!   the four texels, not all four.
//!   With S and T fractions `sf` and `tf` in 32nds, when `sf + tf < 32` it
//!   takes `t0 + ((sf * (t1 - t0) + tf * (t2 - t0) + 16) >> 5)` and
//!   otherwise `t3 + (((32 - sf) * (t2 - t3) + (32 - tf) * (t1 - t3) + 16)
//!   >> 5)`, where t0 is the texel at (s, t), t1 at (s + 1, t), t2 at (s,
//!   t + 1) and t3 at (s + 1, t + 1) (`tmem.c` `fetch_texel_quadro`, its
//!   RGBA16 case at lines 533–573). On the diagonal, `sf + tf == 32`, both
//!   formulas give the same value. In median mode, when both fractions are
//!   exactly one half it averages the four texels instead, and otherwise
//!   filters as bilinear.
//!   The texels' 5-bit channels widen to 8 bits as `c << 3 | c >> 2`
//!   (`tmem.c` line 2063, `replicated_rgba`).
//!
//! The combiner passes TEXEL0 and the image is RGBA 5/5/5/1 without dither,
//! so a pixel keeps the top 5 bits of each filtered 8-bit channel. Alpha is
//! 1 everywhere. Not covered: filtering at tile edges with clamp, YUV, the
//! TLUT and other formats, 2-cycle filtering, triangles, and fractions that
//! vary across the primitive.

mod common;

use common::*;

const FB: u32 = 0x0010_0000;
const FB_WIDTH: u32 = 32;
const FB_ROWS: u32 = 32;
const TEX: u32 = 0x0012_0000;
const SIDE: u32 = 4;
const SENTINEL: u16 = 0x5a5a;

/// Unrelated 5-bit red, green and blue for texel (`s`, `t`).
fn channels(s: u32, t: u32) -> [i32; 3] {
    let i = (t * SIDE + s) as i32;
    [
        (i * 7 + 3) % 32,
        (i * 13 + 20) % 32,
        (31 - i * 5).rem_euclid(32),
    ]
}

fn texel(s: u32, t: u32) -> u16 {
    let [r, g, b] = channels(s, t);
    rgb5(r as u16, g as u16, b as u16) | 1
}

/// A 5-bit channel widened to 8 bits.
fn widen(c: i32) -> i32 {
    c << 3 | c >> 2
}

#[derive(Clone, Copy, PartialEq)]
enum Filter {
    Bilinear,
    Median,
}

/// The filtered 8-bit channel `c` for the 2x2 texels from (`s`, `t`), with
/// fractions `sf` and `tf` in 32nds.
fn filtered(filter: Filter, s: u32, t: u32, sf: i32, tf: i32, c: usize) -> i32 {
    let at = |ds: u32, dt: u32| widen(channels((s + ds) % SIDE, (t + dt) % SIDE)[c]);
    let (t0, t1, t2, t3) = (at(0, 0), at(1, 0), at(0, 1), at(1, 1));
    if filter == Filter::Median && sf == 16 && tf == 16 {
        t3 + ((((t1 + t2) << 6) - (t3 << 7) + ((!t3 + t0) << 6) + 0xc0) >> 8)
    } else if sf + tf < 32 {
        t0 + ((sf * (t1 - t0) + tf * (t2 - t0) + 16) >> 5)
    } else {
        t3 + (((32 - sf) * (t2 - t3) + (32 - tf) * (t1 - t3) + 16) >> 5)
    }
}

/// Four-texel bilinear for the same inputs. Each bilinear case with both
/// fractions nonzero must differ from it somewhere, so it shows the
/// three-texel filter.
fn four_texel(s: u32, t: u32, sf: i32, tf: i32, c: usize) -> i32 {
    let at = |ds: u32, dt: u32| widen(channels((s + ds) % SIDE, (t + dt) % SIDE)[c]);
    let (t0, t1, t2, t3) = (at(0, 0), at(1, 0), at(0, 1), at(1, 1));
    let top = t0 * (32 - sf) + t1 * sf;
    let bottom = t2 * (32 - sf) + t3 * sf;
    (top * (32 - tf) + bottom * tf + 512) >> 10
}

struct Case {
    name: &'static str,
    filter: Filter,
    /// The S and T fraction of every sample, in 32nds of a texel.
    sf: i32,
    tf: i32,
}

#[test]
fn bilinear_and_median_filter_between_three_or_four_texels() {
    let cases = [
        Case {
            name: "bilinear on texel corners",
            filter: Filter::Bilinear,
            sf: 0,
            tf: 0,
        },
        Case {
            name: "bilinear lower triangle",
            filter: Filter::Bilinear,
            sf: 8,
            tf: 8,
        },
        Case {
            name: "bilinear lower, S only",
            filter: Filter::Bilinear,
            sf: 24,
            tf: 0,
        },
        Case {
            name: "bilinear upper triangle",
            filter: Filter::Bilinear,
            sf: 24,
            tf: 16,
        },
        Case {
            name: "bilinear on the diagonal",
            filter: Filter::Bilinear,
            sf: 16,
            tf: 16,
        },
        Case {
            name: "median at the texel center",
            filter: Filter::Median,
            sf: 16,
            tf: 16,
        },
        Case {
            name: "median off center",
            filter: Filter::Median,
            sf: 8,
            tf: 20,
        },
    ];
    let origin = |i: usize| (2 + 7 * (i as u32 % 4), 2 + 7 * (i as u32 / 4));

    let mut rdp = renderer();
    let bytes: Vec<u8> = (0..SIDE)
        .flat_map(|t| (0..SIDE).flat_map(move |s| texel(s, t).to_be_bytes()))
        .collect();
    rdp.rdram().unwrap().write(TEX as usize, &bytes).unwrap();
    let sentinel: Vec<u8> =
        std::iter::repeat_n(SENTINEL.to_be_bytes(), (FB_WIDTH * FB_ROWS) as usize)
            .flatten()
            .collect();
    rdp.rdram().unwrap().write(FB as usize, &sentinel).unwrap();

    let line = SIDE * 2 / 8;
    let mut set = set_tile(FORMAT_RGBA, SIZE_16, line, 0, 0);
    // Wrap S and T at mask 2 (mask S 7:4, mask T 17:14).
    set[1] |= 2 << 14 | 2 << 4;
    let mut commands: Vec<Vec<u32>> = [
        set_color_image(FORMAT_RGBA, SIZE_16, FB_WIDTH, FB),
        set_scissor(0, 0, px(FB_WIDTH), px(FB_ROWS)),
        set_texture_image(FORMAT_RGBA, SIZE_16, SIDE, TEX),
        set_tile(FORMAT_RGBA, SIZE_16, line, 0, 7),
        load_tile(7, 0, 0, px(SIDE - 1), px(SIDE - 1)),
        sync_load(),
        set,
        set_tile_size(0, 0, 0, px(SIDE - 1), px(SIDE - 1)),
        combine_d(1),
    ]
    .iter()
    .map(|command| command.to_vec())
    .collect();
    for (i, case) in cases.iter().enumerate() {
        // RGB texture filtering in both cycles (bits 43 and 42), sampling
        // mode in bits 45:44, no perspective, no dither.
        let sample = match case.filter {
            Filter::Bilinear => 2,
            Filter::Median => 3,
        };
        let mut modes = one_cycle(0);
        modes[0] |= 3 << 10 | sample << 12;
        commands.push(sync_pipe().to_vec());
        commands.push(modes.to_vec());
        let (x, y) = origin(i);
        commands.push(
            texture_rectangle(
                0,
                (px(x), px(y), px(x + SIDE), px(y + SIDE)),
                (case.sf as u16, case.tf as u16, 1 << 10, 1 << 10),
            )
            .to_vec(),
        );
    }
    commands.push(sync_full().to_vec());
    let commands: Vec<&[u32]> = commands.iter().map(Vec::as_slice).collect();
    submit_words(&mut rdp, &commands);

    let mut mismatches = Vec::new();
    for (i, case) in cases.iter().enumerate() {
        let (x0, y0) = origin(i);
        let mut differs_from_four = false;
        for t in 0..SIDE {
            for s in 0..SIDE {
                let channel = |c| filtered(case.filter, s, t, case.sf, case.tf, c);
                let [r, g, b] = [0, 1, 2].map(|c| (channel(c) >> 3) as u16);
                let expected = rgb5(r, g, b);
                differs_from_four |= [0, 1, 2]
                    .iter()
                    .any(|&c| channel(c) >> 3 != four_texel(s, t, case.sf, case.tf, c) >> 3);
                let actual = pixel16(&mut rdp, FB, FB_WIDTH, x0 + s, y0 + t) & !1;
                if actual != expected {
                    mismatches.push(format!(
                        "{} texel ({s}, {t}): {actual:#06x}, expected {expected:#06x}",
                        case.name
                    ));
                }
            }
        }
        // Where both fractions are nonzero and the texels are not averaged,
        // three texels and four give different pixels.
        if case.sf != 0 && case.tf != 0 && case.filter == Filter::Bilinear {
            assert!(
                differs_from_four,
                "{} cannot tell three texels from four",
                case.name
            );
        }
        for (x, y) in [
            (x0 - 1, y0 + 1),
            (x0 + SIDE, y0 + 2),
            (x0 + 1, y0 - 1),
            (x0 + 2, y0 + SIDE),
        ] {
            let actual = pixel16(&mut rdp, FB, FB_WIDTH, x, y);
            if actual != SENTINEL {
                mismatches.push(format!("{} outside ({x}, {y}): {actual:#06x}", case.name));
            }
        }
    }
    assert!(
        mismatches.is_empty(),
        "{} mismatches:\n{}",
        mismatches.len(),
        mismatches[..mismatches.len().min(24)].join("\n")
    );
}
