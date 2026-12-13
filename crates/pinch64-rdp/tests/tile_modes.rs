// SPDX-License-Identifier: GPL-3.0-or-later

//! Texture coordinate clamp, wrap, mirror and shift from the tile descriptor,
//! drawn through 1-cycle texture rectangles and executed by paraLLEl-RDP on a
//! real Vulkan device.
//!
//! Every fixture samples one 8x8 RGBA 16-bit texture at one texel per pixel.
//! Each test steps one axis across 16 texels so the coordinate runs past the
//! tile (and, from a negative start, before it) and each mode's mapping
//! shows; the other axis stays inside the tile:
//! - S from 0 to 15;
//! - T from -4 to 11, with the T fields of Set Tile and some tiles whose
//!   upper-left T is not 0;
//! - S from -6 to 9, with some tiles whose upper-left S is not 0.
//!
//! Sources:
//! - N64brew "Reality Display Processor/Commands" revision 5947 (see
//!   `common`): Set Tile's low word holds clamp T (19), mirror T (18), mask T
//!   (17:14), shift T (13:10), clamp S (9), mirror S (8), mask S (7:4) and
//!   shift S (3:0).
//! - N64 Functions Reference, `gDPSetTile`
//!   (<https://ultra64.ca/files/documentation/online-manuals/man-v5-1/n64man/gdp/gDPSetTile.htm>):
//!   a clamped texture "repeats the edge texel color" and clamping "is
//!   performed at the boundary of the texture tile"; with mask n "the
//!   low-order n bits of the s,t texel coordinates are used", and mask 0 is
//!   "set to 0 to perform clamping"; shifts 0–10 shift right and 11–15 shift
//!   left, 11 by 5 down to 15 by 1.
//! - What mirroring does, and the order of the steps, is not on that page, so
//!   they come from angrylion-rdp-plus
//!   `9c8b9ed3e7d7f00dff8bc872ccdd3fba1a3673fc` (MIT),
//!   `src/core/n64video/rdp/`: `tcoord.c` `tcshift_cycle` (lines 83–126)
//!   shifts first and, on this point-sampled path, `tcclamp_cycle_light`
//!   (lines 173–199; `tcclamp_cycle`, lines 128–170, on the filtered path)
//!   then clamps to the
//!   tile's lower-right texel when clamping is enabled, which `tex.c`
//!   `calculate_tile_derivs` (lines 109–112) sets for clamp or mask 0;
//!   `tex.c` `tcmask` (lines 3–31) then, with a mask, inverts the coordinate
//!   when the bit above the mask is set (mirror) and keeps the low mask bits.
//!   The coordinate is made relative to the tile's upper-left texel after the
//!   shift (`tex.c` `texture_pipeline_cycle`, lines 175–178; `TRELATIVE` in
//!   `src/core/n64video.c` line 21), while the clamp's lower-right test
//!   compares the shifted coordinate with the tile's absolute lower-right;
//!   clamping sends a negative relative coordinate to texel 0 and one at or
//!   past the tile's lower-right to lower-right minus upper-left (`tex.c`
//!   `calculate_clamp_diffs`, lines 102–106); the shifts, the clamp and the
//!   mask act on two's complement values, so a negative coordinate shifts
//!   with sign, wrapping keeps the low bits of its two's complement, and its
//!   mirror bit above the mask is set for -1 down to -(2^mask) (-1 mirrors
//!   to 0).
//!
//! Point sampling, no perspective and no LOD, so each pixel samples the texel
//! its whole coordinate selects. Masks above 10, tile coordinates with
//! fractional bits and filtering are not covered.

mod common;

use common::*;

const FB: u32 = 0x0010_0000;
const FB_WIDTH: u32 = 56;
const FB_ROWS: u32 = 44;
const TEX: u32 = 0x0012_0000;
const TEX_SIDE: u32 = 8;
/// Texels the stepped axis covers per rectangle.
const SPAN: u32 = 16;
/// Texels the other axis covers per rectangle.
const ACROSS: u32 = 2;
const SENTINEL: u16 = 0x5a5a;

/// A distinct opaque texel for every (`s`, `t`).
fn texel(s: u32, t: u32) -> u16 {
    rgb5((s * 4 + 1) as u16, (t * 4 + 1) as u16, (31 - s) as u16) | 1
}

/// Set Tile low-word fields for S: clamp (9), mirror (8), mask (7:4) and shift
/// (3:0).
fn s_mode(clamp: bool, mirror: bool, mask: u32, shift: u32) -> u32 {
    u32::from(clamp) << 9 | u32::from(mirror) << 8 | mask << 4 | shift
}

/// The same fields for T, ten bits higher: clamp (19), mirror (18), mask
/// (17:14) and shift (13:10).
fn t_mode(clamp: bool, mirror: bool, mask: u32, shift: u32) -> u32 {
    s_mode(clamp, mirror, mask, shift) << 10
}

/// Mirror at `mask` bits: invert when the bit above the mask is set, then
/// keep the low `mask` bits (two's complement for negative coordinates).
fn mirror(c: i32, mask: u32) -> u32 {
    let low = (1 << mask) - 1;
    (if c & (1 << mask) != 0 {
        !c & low
    } else {
        c & low
    }) as u32
}

#[derive(Clone, Copy)]
enum Axis {
    S,
    T,
}

struct Case {
    name: &'static str,
    /// Set Tile low-word bits for the stepped axis.
    mode: u32,
    /// The tile's upper-left and lower-right on the stepped axis, in texels.
    bounds: (u32, u32),
    /// The texel that coordinate `c` selects on the stepped axis.
    expected: fn(i32) -> u32,
}

/// Draws one rectangle per case, each on its own tile, stepping `axis` from
/// `start` across `SPAN` texels, and checks every pixel and a ring of probes
/// around each rectangle.
fn check(axis: Axis, start: i32, cases: &[Case]) {
    // Ten bands or columns fill the image. The tile index is 3 bits, so the
    // ninth and tenth cases reuse tiles 0 and 1 (and tile 7 is reused after
    // the load); each rectangle follows its own Set Tile and Set Tile Size.
    assert!(cases.len() <= 10);
    let (width, height) = match axis {
        Axis::S => (SPAN, ACROSS),
        Axis::T => (ACROSS, SPAN),
    };
    let origin = |i: usize| match axis {
        Axis::S => (8, 1 + 4 * i as u32),
        Axis::T => (1 + 5 * i as u32, 1),
    };

    let mut rdp = renderer();
    let bytes: Vec<u8> = (0..TEX_SIDE)
        .flat_map(|t| (0..TEX_SIDE).flat_map(move |s| texel(s, t).to_be_bytes()))
        .collect();
    rdp.rdram().unwrap().write(TEX as usize, &bytes).unwrap();
    let sentinel: Vec<u8> =
        std::iter::repeat_n(SENTINEL.to_be_bytes(), (FB_WIDTH * FB_ROWS) as usize)
            .flatten()
            .collect();
    rdp.rdram().unwrap().write(FB as usize, &sentinel).unwrap();

    let line = TEX_SIDE * 2 / 8;
    let mut commands: Vec<Vec<u32>> = [
        set_color_image(FORMAT_RGBA, SIZE_16, FB_WIDTH, FB),
        set_scissor(0, 0, px(FB_WIDTH), px(FB_ROWS)),
        set_texture_image(FORMAT_RGBA, SIZE_16, TEX_SIDE, TEX),
        set_tile(FORMAT_RGBA, SIZE_16, line, 0, 7),
        load_tile(7, 0, 0, px(TEX_SIDE - 1), px(TEX_SIDE - 1)),
        sync_load(),
        combine_d(1),
        // RGB texture filtering in both cycles (bits 43 and 42), point
        // sampling (bit 45 clear), no perspective.
        [one_cycle(0)[0] | 3 << 10, 0],
    ]
    .iter()
    .map(|command| command.to_vec())
    .collect();
    // s10.5, so one texel is 32.
    let start_s10_5 = (start * 32) as i16 as u16;
    for (i, case) in cases.iter().enumerate() {
        let tile = i as u32 % 8;
        let mut set = set_tile(FORMAT_RGBA, SIZE_16, line, 0, tile);
        set[1] |= case.mode;
        commands.push(set.to_vec());
        let (lo, hi) = (px(case.bounds.0), px(case.bounds.1));
        let other = px(TEX_SIDE - 1);
        commands.push(
            match axis {
                Axis::S => set_tile_size(tile, lo, 0, hi, other),
                Axis::T => set_tile_size(tile, 0, lo, other, hi),
            }
            .to_vec(),
        );
        let (x, y) = origin(i);
        let (s, t) = match axis {
            Axis::S => (start_s10_5, 0),
            Axis::T => (0, start_s10_5),
        };
        commands.push(
            texture_rectangle(
                tile,
                (px(x), px(y), px(x + width), px(y + height)),
                (s, t, 1 << 10, 1 << 10),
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
        for dy in 0..height {
            for dx in 0..width {
                let (s, t) = match axis {
                    Axis::S => ((case.expected)(start + dx as i32), dy),
                    Axis::T => (dx, (case.expected)(start + dy as i32)),
                };
                let actual = pixel16(&mut rdp, FB, FB_WIDTH, x0 + dx, y0 + dy) & !1;
                let expected = texel(s, t) & !1;
                if actual != expected {
                    mismatches.push(format!(
                        "{} at ({dx}, {dy}): {actual:#06x}, expected {expected:#06x}",
                        case.name
                    ));
                }
            }
        }
        let ring = (0..height).flat_map(|dy| [(x0 - 1, y0 + dy), (x0 + width, y0 + dy)]);
        let ring =
            ring.chain((0..width).flat_map(|dx| [(x0 + dx, y0 - 1), (x0 + dx, y0 + height)]));
        for (x, y) in ring {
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

#[test]
fn tile_clamp_wrap_mirror_and_shift_map_s() {
    check(
        Axis::S,
        0,
        &[
            Case {
                name: "clamp",
                mode: s_mode(true, false, 0, 0),
                bounds: (0, 5),
                expected: |s| s.min(5) as u32,
            },
            Case {
                name: "mask 0 clamps",
                mode: s_mode(false, false, 0, 0),
                bounds: (0, 5),
                expected: |s| s.min(5) as u32,
            },
            Case {
                name: "wrap at mask 2",
                mode: s_mode(false, false, 2, 0),
                bounds: (0, 7),
                expected: |s| (s & 3) as u32,
            },
            Case {
                name: "mirror at mask 2",
                mode: s_mode(false, true, 2, 0),
                bounds: (0, 7),
                expected: |s| mirror(s, 2),
            },
            Case {
                name: "clamp then wrap",
                mode: s_mode(true, false, 2, 0),
                bounds: (0, 5),
                expected: |s| (s.min(5) & 3) as u32,
            },
            Case {
                name: "shift right 1, wrap at mask 3",
                mode: s_mode(false, false, 3, 1),
                bounds: (0, 7),
                expected: |s| ((s >> 1) & 7) as u32,
            },
            Case {
                name: "shift 15 (left 1), wrap at mask 3",
                mode: s_mode(false, false, 3, 15),
                bounds: (0, 7),
                expected: |s| ((s << 1) & 7) as u32,
            },
            Case {
                name: "shift right 1, then clamp",
                mode: s_mode(true, false, 0, 1),
                bounds: (0, 5),
                expected: |s| (s >> 1).min(5) as u32,
            },
        ],
    );
}

#[test]
fn tile_t_fields_map_t_from_a_negative_start() {
    check(
        Axis::T,
        -4,
        &[
            Case {
                name: "clamp T",
                mode: t_mode(true, false, 0, 0),
                bounds: (0, 5),
                expected: |t| t.clamp(0, 5) as u32,
            },
            Case {
                name: "mask T 0 clamps",
                mode: t_mode(false, false, 0, 0),
                bounds: (0, 5),
                expected: |t| t.clamp(0, 5) as u32,
            },
            Case {
                name: "wrap T at mask 2",
                mode: t_mode(false, false, 2, 0),
                bounds: (0, 7),
                expected: |t| (t & 3) as u32,
            },
            Case {
                name: "mirror T at mask 2",
                mode: t_mode(false, true, 2, 0),
                bounds: (0, 7),
                expected: |t| mirror(t, 2),
            },
            Case {
                name: "clamp T then wrap",
                mode: t_mode(true, false, 2, 0),
                bounds: (0, 5),
                expected: |t| (t.clamp(0, 5) & 3) as u32,
            },
            Case {
                name: "shift T right 1, wrap at mask 3",
                mode: t_mode(false, false, 3, 1),
                bounds: (0, 7),
                expected: |t| ((t >> 1) & 7) as u32,
            },
            Case {
                name: "shift T right 1, then clamp",
                mode: t_mode(true, false, 0, 1),
                bounds: (0, 5),
                expected: |t| (t >> 1).clamp(0, 5) as u32,
            },
            Case {
                name: "upper-left T 2, clamp",
                mode: t_mode(true, false, 0, 0),
                bounds: (2, 7),
                expected: |t| (t - 2).clamp(0, 5) as u32,
            },
            Case {
                name: "upper-left T 2, wrap at mask 2",
                mode: t_mode(false, false, 2, 0),
                bounds: (2, 7),
                expected: |t| ((t - 2) & 3) as u32,
            },
        ],
    );
}

#[test]
fn negative_and_offset_s_clamp_wrap_and_mirror() {
    check(
        Axis::S,
        -6,
        &[
            Case {
                name: "clamp",
                mode: s_mode(true, false, 0, 0),
                bounds: (0, 5),
                expected: |s| s.clamp(0, 5) as u32,
            },
            Case {
                name: "wrap at mask 2",
                mode: s_mode(false, false, 2, 0),
                bounds: (0, 7),
                expected: |s| (s & 3) as u32,
            },
            Case {
                name: "mirror at mask 2",
                mode: s_mode(false, true, 2, 0),
                bounds: (0, 7),
                expected: |s| mirror(s, 2),
            },
            Case {
                name: "mirror at mask 3",
                mode: s_mode(false, true, 3, 0),
                bounds: (0, 7),
                expected: |s| mirror(s, 3),
            },
            Case {
                name: "shift 15 (left 1), wrap at mask 3",
                mode: s_mode(false, false, 3, 15),
                bounds: (0, 7),
                expected: |s| ((s << 1) & 7) as u32,
            },
            Case {
                name: "upper-left S 2, clamp",
                mode: s_mode(true, false, 0, 0),
                bounds: (2, 7),
                expected: |s| (s - 2).clamp(0, 5) as u32,
            },
            Case {
                name: "upper-left S 2, wrap at mask 2",
                mode: s_mode(false, false, 2, 0),
                bounds: (2, 7),
                expected: |s| ((s - 2) & 3) as u32,
            },
            Case {
                name: "upper-left S 2, mirror at mask 2",
                mode: s_mode(false, true, 2, 0),
                bounds: (2, 7),
                expected: |s| mirror(s - 2, 2),
            },
            Case {
                name: "upper-left S 2, shift right 1, then clamp",
                mode: s_mode(true, false, 0, 1),
                bounds: (2, 7),
                expected: |s| ((s >> 1) - 2).clamp(0, 5) as u32,
            },
            Case {
                // The lower-right test compares the shifted coordinate before
                // it is made relative, with the absolute lower-right 3: from
                // 3 on it clamps to 3 - 2 = 1, where comparing the relative
                // coordinate with 3 would still give 1 and then 2.
                name: "upper-left S 2, lower-right 3, shift right 1, then clamp",
                mode: s_mode(true, false, 0, 1),
                bounds: (2, 3),
                expected: |s| ((s >> 1).clamp(2, 3) - 2) as u32,
            },
        ],
    );
}
