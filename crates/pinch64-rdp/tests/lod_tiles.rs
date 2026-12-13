// SPDX-License-Identifier: GPL-3.0-or-later

//! Texture LOD tile selection in 2-cycle mode: which tile a Texture Triangle
//! (0x0A) samples as its level of detail changes, executed by paraLLEl-RDP on
//! a real Vulkan device.
//!
//! Eight 4x4 RGBA 16-bit textures, each one solid color, sit in TMEM behind
//! tiles 0 to 7, so the color a pixel shows names the tile it sampled. Each
//! case draws one flat-bottomed triangle. In most, S and T each change by
//! `k` texels per pixel in X and per scanline in Y, so the LOD is `k`; in
//! four, one of DsDx, DtDx, DsDy and DtDy is 4 and the rest a quarter, so
//! the LOD comes from that derivative alone.
//!
//! Sources:
//! - Nintendo 64 Programming Manual 13.7, "Tile Selection"
//!   (<https://ultra64.ca/files/documentation/online-manuals/man-v5-1/pro-man/pro13/13-07.htm>):
//!   LOD is "computed as a function of the difference between perspective
//!   corrected texture coordinates of adjacent pixels";
//!   `l_tile=log2((int)lod_clamp)` (an LOD of 7.5 gives 2), which "is
//!   clamped to max_level and then added to the prim_tile"; max_level is the
//!   number of MIP maps minus one, given with the primitive. With LOD
//!   disabled, cycle 0 samples prim_tile (Table 13-4).
//! - libdragon `39d0d6096130836a65710da6730290701d060272` (Unlicense):
//!   `include/rdpq_macros.h` `SOM_TEXTURE_LOD` is Set Other Modes bit 48
//!   (line 573); `src/rdpq/rdpq_tri.c` line 137 puts the mipmap count minus
//!   one in triangle bits 53:51 and the tile in bits 50:48.
//! - angrylion-rdp-plus `9c8b9ed3e7d7f00dff8bc872ccdd3fba1a3673fc` (MIT),
//!   `src/core/n64video/rdp/tcoord.c`: `tclod_4x17_to_15` (lines 236–254),
//!   called once for the next pixel and once for the next scanline, keeps
//!   the largest S or T difference; `lodfrac_lodtile_signals` (lines
//!   309–392) gives tile step 0 below one texel per pixel (magnification)
//!   and `log2table[lod >> 5]` at or above it, and marks the pixel distant
//!   once that step reaches max_level (or when max_level is 0, or the LOD
//!   saturates). With this combiner, which never reads TEXEL1, angrylion
//!   takes `tclod_2cycle_notexel1` (lines 558–603), which, like
//!   `tclod_2cycle` (lines 394–469) without detail or sharpen, samples
//!   TEXEL0 from `prim_tile + max_level` when distant and
//!   `prim_tile + l_tile` otherwise. Through TEXEL0 the distant flag looks
//!   the same as clamping the step at max_level; it differs only in TEXEL1's
//!   tile and the LOD fraction.
//!
//! The first cycle passes TEXEL0 and the second the combined color, as in
//! `two_cycle_texture.rs`. Point sampling, no perspective. Not covered: the
//! LOD fraction, min_level, detail and sharpen modes, 1-cycle LOD, TEXEL1's
//! tile with LOD, perspective, and LOD from coordinates far enough apart to
//! clamp.

mod common;

use common::*;

const FB: u32 = 0x0010_0000;
const FB_WIDTH: u32 = 64;
const FB_ROWS: u32 = 48;
const TEX: u32 = 0x0012_0000;
/// Texels per side of each texture.
const SIDE: u32 = 4;
/// Triangle legs, in pixels.
const LEG: i32 = 12;
const BACKGROUND: u16 = rgb5(1, 2, 3) | 1;

/// The solid opaque color of the texture behind `tile`. Opaque matters: the
/// first cycle always blends (see `two_cycle_texture.rs`).
fn tile_color(tile: u32) -> u16 {
    rgb5(
        (tile * 4 + 2) as u16,
        (29 - tile * 3) as u16,
        (tile * 2 + 9) as u16,
    ) | 1
}

/// Set Combine Mode with RGB and alpha D inputs `first` in the first cycle and
/// `second` in the second, A, B and C zero.
fn combine_d2(first: u32, second: u32) -> [u32; 2] {
    let [high, _] = combine_d(0);
    let low = 15 << 28
        | 15 << 24
        | 7 << 21
        | 7 << 18
        | first << 15
        | 7 << 12
        | first << 9
        | second << 6
        | 7 << 3
        | second;
    [high, low]
}

/// Blender selectors for both cycles: P 31:30, A 27:26, M 23:22, B 19:18.
fn blender(p: u32, a: u32, m: u32, b: u32) -> u32 {
    p << 30 | p << 28 | a << 26 | a << 24 | m << 22 | m << 20 | b << 18 | b << 16
}

struct Case {
    name: &'static str,
    /// Change of S and T, in texels, per pixel in X.
    per_x: [f64; 2],
    /// Change of S and T, in texels, per scanline in Y.
    per_y: [f64; 2],
    prim_tile: u32,
    max_level: u32,
    lod: bool,
    /// The tile whose color the triangle shows.
    expected: u32,
}

/// A case whose S and T both change by `k` texels per pixel and per
/// scanline, so its LOD is `k`.
const fn iso(
    name: &'static str,
    k: f64,
    prim_tile: u32,
    max_level: u32,
    lod: bool,
    expected: u32,
) -> Case {
    Case {
        name,
        per_x: [k, k],
        per_y: [k, k],
        prim_tile,
        max_level,
        lod,
        expected,
    }
}

/// Texture Triangle (0x0A) with its upper-left corner at (`x0`, `y0`): the
/// vertical major edge H on the left from (x0, y0) to (x0, y0 + LEG), the
/// minor edge M down to (x0 + LEG, y0 + LEG) and a flat bottom. Edge layout
/// as in `triangle.rs`; the coefficients follow the shade layout with S, T,
/// W and a zero fourth channel, S and T as 10.5 texels in signed 15.16, all
/// zero at the top vertex. The major edge is vertical, so DxDe equals DxDy.
fn texture_triangle(case: &Case, x0: i32, y0: i32) -> Vec<u32> {
    let y = |v: i32| (v << 2) as u32 & 0x3fff;
    let x = |v: i32| (v << 16) as u32;
    let bottom = y0 + LEG;
    let mut words = vec![
        0x0a << 24 | 1 << 23 | case.max_level << 19 | case.prim_tile << 16 | y(bottom),
        y(bottom) << 16 | y(y0),
        x(x0 + LEG),
        0,
        x(x0),
        0,
        x(x0),
        1 << 16,
    ];
    let fixed = |texels: f64| (texels * 32.0 * 65536.0) as i32 as u32;
    let value = [0; 4];
    let per_x = [fixed(case.per_x[0]), fixed(case.per_x[1]), 0, 0];
    let per_y = [fixed(case.per_y[0]), fixed(case.per_y[1]), 0, 0];
    let integer = |v: [u32; 4]| {
        [
            v[0] & 0xffff_0000 | v[1] >> 16,
            v[2] & 0xffff_0000 | v[3] >> 16,
        ]
    };
    let fraction = |v: [u32; 4]| [v[0] << 16 | v[1] & 0xffff, v[2] << 16 | v[3] & 0xffff];
    for pair in [
        integer(value),
        integer(per_x),
        fraction(value),
        fraction(per_x),
        integer(per_y),
        integer(per_y),
        fraction(per_y),
        fraction(per_y),
    ] {
        words.extend(pair);
    }
    words
}

#[test]
fn lod_selects_prim_tile_plus_log2_texels_per_pixel() {
    let cases = [
        iso("one texel per pixel", 1.0, 0, 5, true, 0),
        iso("two texels per pixel", 2.0, 0, 5, true, 1),
        iso("three texels per pixel", 3.0, 0, 5, true, 1),
        iso("four texels per pixel", 4.0, 0, 5, true, 2),
        iso("magnified", 0.5, 0, 5, true, 0),
        iso("clamped to max_level", 8.0, 0, 2, true, 2),
        // max_level 3 is below prim_tile + l_tile = 5, so this tells clamping
        // the step apart from clamping the tile index.
        iso("from prim_tile 3", 4.0, 3, 3, true, 5),
        iso("LOD disabled", 4.0, 3, 5, false, 3),
        // One large derivative and the others a quarter texel, so the LOD
        // (and the tile) comes from that derivative alone.
        Case {
            name: "S along X",
            per_x: [4.0, 0.25],
            per_y: [0.25, 0.25],
            ..iso("", 0.0, 0, 5, true, 2)
        },
        Case {
            name: "T along X",
            per_x: [0.25, 4.0],
            per_y: [0.25, 0.25],
            ..iso("", 0.0, 0, 5, true, 2)
        },
        Case {
            name: "S along Y",
            per_x: [0.25, 0.25],
            per_y: [4.0, 0.25],
            ..iso("", 0.0, 0, 5, true, 2)
        },
        Case {
            name: "T along Y",
            per_x: [0.25, 0.25],
            per_y: [0.25, 4.0],
            ..iso("", 0.0, 0, 5, true, 2)
        },
    ];
    let origin = |i: usize| (2 + 15 * (i as i32 % 4), 2 + 15 * (i as i32 / 4));

    let mut rdp = renderer();
    // Eight solid textures stacked into one 4-wide image, 4 rows each.
    let bytes: Vec<u8> = (0..8)
        .flat_map(|tile| {
            std::iter::repeat_n(tile_color(tile).to_be_bytes(), (SIDE * SIDE) as usize)
        })
        .flatten()
        .collect();
    rdp.rdram().unwrap().write(TEX as usize, &bytes).unwrap();
    let background: Vec<u8> =
        std::iter::repeat_n(BACKGROUND.to_be_bytes(), (FB_WIDTH * FB_ROWS) as usize)
            .flatten()
            .collect();
    rdp.rdram()
        .unwrap()
        .write(FB as usize, &background)
        .unwrap();

    // One TMEM word per 4-texel row; texture n starts at word 4n.
    let line = SIDE * 2 / 8;
    let mut commands: Vec<Vec<u32>> = vec![
        set_color_image(FORMAT_RGBA, SIZE_16, FB_WIDTH, FB).to_vec(),
        set_scissor(0, 0, px(FB_WIDTH), px(FB_ROWS)).to_vec(),
        set_texture_image(FORMAT_RGBA, SIZE_16, SIDE, TEX).to_vec(),
        set_tile(FORMAT_RGBA, SIZE_16, line, 0, 7).to_vec(),
        load_tile(7, 0, 0, px(SIDE - 1), px(8 * SIDE - 1)).to_vec(),
        sync_load().to_vec(),
    ];
    for tile in 0..8 {
        // Wrap S and T at mask 2 over the 4x4 texture.
        let mut set = set_tile(FORMAT_RGBA, SIZE_16, line, tile * SIDE * line, tile);
        set[1] |= 2 << 14 | 2 << 4;
        commands.push(set.to_vec());
        commands.push(set_tile_size(tile, 0, 0, px(SIDE - 1), px(SIDE - 1)).to_vec());
    }
    commands.push(combine_d2(1, 0).to_vec());
    for (i, case) in cases.iter().enumerate() {
        // 2-cycle (bit 52), RGB texture filtering in both cycles (bits 43
        // and 42), LOD (bit 48) where the case enables it, point sampling,
        // no perspective; the blender passes the combined color.
        let mut modes = one_cycle(blender(0, 0, 0, 3));
        modes[0] |= 1 << 20 | 3 << 10 | u32::from(case.lod) << 16;
        commands.push(sync_pipe().to_vec());
        commands.push(modes.to_vec());
        let (x0, y0) = origin(i);
        commands.push(texture_triangle(case, x0, y0));
    }
    commands.push(sync_full().to_vec());
    let commands: Vec<&[u32]> = commands.iter().map(Vec::as_slice).collect();
    submit_words(&mut rdp, &commands);

    let mut mismatches = Vec::new();
    for (i, case) in cases.iter().enumerate() {
        let (x0, y0) = origin(i);
        let expected = tile_color(case.expected) & !1;
        let mut inside = 0;
        // Pixels at least one pixel clear of every edge: left of the
        // diagonal x - x0 = y - y0 by more than two pixels.
        for dy in 1..LEG - 1 {
            for dx in 1..dy - 2 {
                let (x, y) = ((x0 + dx) as u32, (y0 + dy) as u32);
                let actual = pixel16(&mut rdp, FB, FB_WIDTH, x, y) & !1;
                inside += 1;
                if actual != expected {
                    mismatches.push(format!(
                        "{} ({x}, {y}): {actual:#06x}, expected tile {} {expected:#06x}",
                        case.name, case.expected
                    ));
                }
            }
        }
        assert!(inside >= 25, "{}: {inside} pixels", case.name);
        // Outside: left of the major edge, above the top, below the bottom,
        // and right of the diagonal.
        for (x, y) in [
            (x0 - 1, y0 + LEG / 2),
            (x0 + 2, y0 - 1),
            (x0 + LEG / 2, y0 + LEG + 1),
            (x0 + LEG - 1, y0 + 2),
            (x0 + LEG - 1, y0 + LEG - 3),
        ] {
            let actual = pixel16(&mut rdp, FB, FB_WIDTH, x as u32, y as u32);
            if actual != BACKGROUND {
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
