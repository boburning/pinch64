// SPDX-License-Identifier: GPL-3.0-or-later

//! Texture coordinate clamp, wrap, mirror and shift from the tile descriptor,
//! drawn through 1-cycle texture rectangles and executed by paraLLEl-RDP on a
//! real Vulkan device.
//!
//! Every fixture samples one 8x2 RGBA 16-bit texture at one texel per pixel
//! along S, from S = 0 to 15, so S runs past the tile and each mode's mapping
//! shows; T stays inside the tile.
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
//!
//! Point sampling, no perspective and no LOD, so each pixel samples the texel
//! its whole S selects. Negative coordinates, clamping in T, mirror in T,
//! masks above 10 and filtering are not covered.

mod common;

use common::*;

const FB: u32 = 0x0010_0000;
const FB_WIDTH: u32 = 32;
const FB_ROWS: u32 = 32;
const TEX: u32 = 0x0012_0000;
const TEX_WIDTH: u32 = 8;
const TEX_HEIGHT: u32 = 2;
/// Pixels, and texels in S, per rectangle row.
const SPAN: u32 = 16;
const X: u32 = 8;
const SENTINEL: u16 = 0x5a5a;

/// A distinct opaque texel for every (`s`, `t`).
fn texel(s: u32, t: u32) -> u16 {
    rgb5((s * 4 + 1) as u16, (t * 20 + 3) as u16, (31 - s) as u16) | 1
}

/// Set Tile low-word fields for S: clamp (9), mirror (8), mask (7:4) and shift
/// (3:0).
fn s_mode(clamp: bool, mirror: bool, mask: u32, shift: u32) -> u32 {
    u32::from(clamp) << 9 | u32::from(mirror) << 8 | mask << 4 | shift
}

struct Case {
    name: &'static str,
    /// Set Tile low-word S bits.
    mode: u32,
    /// The tile's lower-right S, in texels.
    sh: u32,
    /// The texel S that sample S selects.
    expected: fn(u32) -> u32,
}

#[test]
fn tile_clamp_wrap_mirror_and_shift_map_s() {
    let cases = [
        Case {
            name: "clamp",
            mode: s_mode(true, false, 0, 0),
            sh: 5,
            expected: |s| s.min(5),
        },
        Case {
            name: "mask 0 clamps",
            mode: s_mode(false, false, 0, 0),
            sh: 5,
            expected: |s| s.min(5),
        },
        Case {
            name: "wrap at mask 2",
            mode: s_mode(false, false, 2, 0),
            sh: 7,
            expected: |s| s & 3,
        },
        Case {
            name: "mirror at mask 2",
            mode: s_mode(false, true, 2, 0),
            sh: 7,
            expected: |s| if s & 4 != 0 { !s & 3 } else { s & 3 },
        },
        Case {
            name: "clamp then wrap",
            mode: s_mode(true, false, 2, 0),
            sh: 5,
            expected: |s| s.min(5) & 3,
        },
        Case {
            name: "shift right 1, wrap at mask 3",
            mode: s_mode(false, false, 3, 1),
            sh: 7,
            expected: |s| (s >> 1) & 7,
        },
        Case {
            name: "shift 15 (left 1), wrap at mask 3",
            mode: s_mode(false, false, 3, 15),
            sh: 7,
            expected: |s| (s << 1) & 7,
        },
        Case {
            name: "shift right 1, then clamp",
            mode: s_mode(true, false, 0, 1),
            sh: 5,
            expected: |s| (s >> 1).min(5),
        },
    ];
    // Eight tiles (the tile index is 3 bits; tile 7 is reused after the
    // load) and eight 4-row bands fill the 32-row image.
    assert!(cases.len() <= 8);
    let y = |i: usize| 1 + 4 * i as u32;

    let mut rdp = renderer();
    let bytes: Vec<u8> = (0..TEX_HEIGHT)
        .flat_map(|t| (0..TEX_WIDTH).flat_map(move |s| texel(s, t).to_be_bytes()))
        .collect();
    rdp.rdram().unwrap().write(TEX as usize, &bytes).unwrap();
    let sentinel: Vec<u8> =
        std::iter::repeat_n(SENTINEL.to_be_bytes(), (FB_WIDTH * FB_ROWS) as usize)
            .flatten()
            .collect();
    rdp.rdram().unwrap().write(FB as usize, &sentinel).unwrap();

    let line = TEX_WIDTH * 2 / 8;
    let mut commands: Vec<Vec<u32>> = [
        set_color_image(FORMAT_RGBA, SIZE_16, FB_WIDTH, FB),
        set_scissor(0, 0, px(FB_WIDTH), px(FB_ROWS)),
        set_texture_image(FORMAT_RGBA, SIZE_16, TEX_WIDTH, TEX),
        set_tile(FORMAT_RGBA, SIZE_16, line, 0, 7),
        load_tile(7, 0, 0, px(TEX_WIDTH - 1), px(TEX_HEIGHT - 1)),
        sync_load(),
        combine_d(1),
        // RGB texture filtering in both cycles (bits 43 and 42), point
        // sampling (bit 45 clear), no perspective.
        [one_cycle(0)[0] | 3 << 10, 0],
    ]
    .iter()
    .map(|command| command.to_vec())
    .collect();
    for (i, case) in cases.iter().enumerate() {
        let tile = i as u32;
        let mut set = set_tile(FORMAT_RGBA, SIZE_16, line, 0, tile);
        set[1] |= case.mode;
        commands.push(set.to_vec());
        commands.push(set_tile_size(tile, 0, 0, px(case.sh), px(TEX_HEIGHT - 1)).to_vec());
        commands.push(
            texture_rectangle(
                tile,
                (px(X), px(y(i)), px(X + SPAN), px(y(i) + TEX_HEIGHT)),
                (0, 0, 1 << 10, 1 << 10),
            )
            .to_vec(),
        );
    }
    commands.push(sync_full().to_vec());
    let commands: Vec<&[u32]> = commands.iter().map(Vec::as_slice).collect();
    submit_words(&mut rdp, &commands);

    let mut mismatches = Vec::new();
    for (i, case) in cases.iter().enumerate() {
        for t in 0..TEX_HEIGHT {
            let py = y(i) + t;
            for s in 0..SPAN {
                let actual = pixel16(&mut rdp, FB, FB_WIDTH, X + s, py) & !1;
                let expected = texel((case.expected)(s), t) & !1;
                if actual != expected {
                    mismatches.push(format!(
                        "{} s {s} t {t}: {actual:#06x}, expected {expected:#06x}",
                        case.name
                    ));
                }
            }
            for x in [X - 1, X + SPAN] {
                let actual = pixel16(&mut rdp, FB, FB_WIDTH, x, py);
                if actual != SENTINEL {
                    mismatches.push(format!("{} outside ({x}, {py}): {actual:#06x}", case.name));
                }
            }
        }
        for py in [y(i) - 1, y(i) + TEX_HEIGHT] {
            let actual = pixel16(&mut rdp, FB, FB_WIDTH, X + SPAN / 2, py);
            if actual != SENTINEL {
                mismatches.push(format!("{} outside row {py}: {actual:#06x}", case.name));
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
