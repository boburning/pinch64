// SPDX-License-Identifier: GPL-3.0-or-later

//! Texture LOD in 2-cycle and 1-cycle mode: which tiles a Texture Triangle (0x0A)
//! samples as its level of detail changes, and the LOD fraction the combiner
//! reads, executed by paraLLEl-RDP on a real Vulkan device.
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
//!   saturates). A combiner that reads TEXEL0 or the LOD fraction but
//!   neither TEXEL1 nor, in its second cycle, TEXEL0 (`textureuselevel1` 2,
//!   `rdp.c` lines 545–548), such as the TEXEL0 and LOD fraction cases
//!   here, takes `tclod_2cycle_notexel1` (lines 558–603), which, like
//!   `tclod_2cycle` (lines 394–469) without detail or sharpen, samples
//!   TEXEL0 from `prim_tile + max_level` when distant and
//!   `prim_tile + l_tile` otherwise. Through TEXEL0 the distant flag looks
//!   the same as clamping the step at max_level; it differs only in TEXEL1's
//!   tile and the LOD fraction.
//! - A combiner reading TEXEL1 in its first cycle takes `tclod_2cycle`
//!   (through `render_spans_2cycle_notexelnext`), which picks TEXEL1's tile
//!   (lines 441–466): the next tile, except the same one when distant or
//!   when magnified without sharpen. Detail mode moves both tiles one later,
//!   except TEXEL0 when magnified, and TEXEL1 stays one past TEXEL0 unless
//!   distant above one texel per pixel.
//! - The LOD fraction is `lf` in `lodfrac_lodtile_signals`. Below one texel
//!   per pixel it is 0, or with detail or sharpen the LOD (or min_level,
//!   when the LOD is below it, Set Primitive Color bits 44:40, combiner.c
//!   line 506) times 8, with sharpen adding bit 8, which the combiner's
//!   9-bit signed multiply (combiner.c lines 117–130) makes negative. At or
//!   above one texel it is the 8-bit fraction `(lod << 3) >> l_tile`. When
//!   distant without detail or sharpen it is 0xff, and a max_level of 0 makes
//!   every pixel distant. `rdp.c` line 568 computes it whenever the combiner
//!   reads it (`lodfracused`), even with LOD disabled. PRIM_LOD_FRAC is Set
//!   Primitive Color bits 39:32 (combiner.c line 507). Inputs 13 and 14 of
//!   RGB multiplier C select them (libdragon `rdpq_macros.h` lines 113–114).
//!
//! The second cycle passes the combined color, as in `two_cycle_texture.rs`.
//! The first passes TEXEL0 or TEXEL1, or puts ONE times a fraction on every
//! RGB channel, which the 16-bit framebuffer keeps as its top five bits.
//! In 1-cycle mode the case's selection goes in both combiner cycles. Point
//! sampling, no perspective. 1-cycle LOD follows angrylion's next-pixel rules
//! through Pinch64's `one-cycle-lod.patch` (#1214), span ends included. Not
//! covered: 1-cycle LOD with TEXEL1 (`render_spans_1cycle_complete`), the
//! detail and sharpen blends themselves, perspective, and LOD from
//! coordinates far enough apart to clamp.

mod common;

use common::*;
use pinch64_rdp::Rdp;

const FB: u32 = 0x0010_0000;
const FB_WIDTH: u32 = 64;
const FB_ROWS: u32 = 80;
const TEX: u32 = 0x0012_0000;
/// Texels per side of each texture.
const SIDE: u32 = 4;
/// Triangle legs, in pixels.
const LEG: i32 = 12;
const BACKGROUND: u16 = rgb5(1, 2, 3) | 1;

/// Set Other Modes high-word bits: LOD (48), sharpen (49) and detail (50).
const LOD: u32 = 1 << 16;
const SHARPEN: u32 = 1 << 17;
const DETAIL: u32 = 1 << 18;

/// The solid opaque color of the texture behind `tile`. Opaque matters: the
/// first cycle always blends (see `two_cycle_texture.rs`).
fn tile_color(tile: u32) -> u16 {
    rgb5(
        (tile * 4 + 2) as u16,
        (29 - tile * 3) as u16,
        (tile * 2 + 9) as u16,
    ) | 1
}

/// What the first combiner cycle shows.
#[derive(Clone, Copy)]
enum Show {
    Texel0,
    Texel1,
    /// ONE times the LOD fraction.
    LodFraction,
    /// ONE times the LOD fraction, plus ONE: a negative (sharpen) fraction
    /// reads back below 0xff instead of clamping to zero.
    LodFractionPlusOne,
    /// ONE times PRIM_LOD_FRAC.
    PrimLodFraction,
}

/// The color a triangle shows.
#[derive(Clone, Copy)]
enum Expect {
    /// The solid color of this tile's texture.
    Tile(u32),
    /// An 8-bit fraction on every channel.
    Fraction(u16),
}

#[derive(Clone, Copy)]
struct Case {
    name: &'static str,
    /// Change of S and T, in texels, per pixel in X.
    per_x: [f64; 2],
    /// Change of S and T, in texels, per scanline in Y.
    per_y: [f64; 2],
    prim_tile: u32,
    max_level: u32,
    /// LOD, SHARPEN and DETAIL bits.
    modes: u32,
    /// Set Primitive Color min_level (bits 44:40) and PRIM_LOD_FRAC (39:32).
    min_level: u32,
    prim_lod_frac: u32,
    show: Show,
    /// 1-cycle instead of 2-cycle mode.
    one_cycle: bool,
    expected: Expect,
}

/// A case whose S and T both change by `k` texels per pixel and per
/// scanline, so its LOD is `k`.
const fn iso(name: &'static str, k: f64, show: Show, expected: Expect) -> Case {
    Case {
        name,
        per_x: [k, k],
        per_y: [k, k],
        prim_tile: 0,
        max_level: 5,
        modes: LOD,
        min_level: 0,
        prim_lod_frac: 0,
        show,
        one_cycle: false,
        expected,
    }
}

/// Set Combine Mode for `show` in the first cycle, with alpha ONE, and the
/// combined color and alpha in the second, or `show` in both when
/// `one_cycle` (1-cycle mode uses the second cycle's inputs). Field layout as
/// in `common::combine_d`; RGB A input 6 is ONE, B 8 and C 31 zero, C 13 the
/// LOD fraction and 14 PRIM_LOD_FRAC; alpha 6 is ONE and 7 zero.
fn combine(show: Show, one_cycle: bool) -> [u32; 2] {
    let (a, c, d) = match show {
        Show::Texel0 => (8, 31, 1),
        Show::Texel1 => (8, 31, 2),
        Show::LodFraction => (6, 13, 7),
        Show::LodFractionPlusOne => (6, 13, 6),
        Show::PrimLodFraction => (6, 14, 7),
    };
    // Only the opcode byte of `combine_d`'s first word.
    let [op, _] = combine_d(0);
    let (a1, b1, c1, d1, alpha_d1) = if one_cycle {
        (a, 8, c, d, 6)
    } else {
        (15, 15, 31, 0, 0)
    };
    let high = op & 0xff00_0000 | a << 20 | c << 15 | 7 << 12 | 7 << 9 | a1 << 5 | c1;
    let low = 8 << 28
        | b1 << 24
        | 7 << 21
        | 7 << 18
        | d << 15
        | 7 << 12
        | 6 << 9
        | d1 << 6
        | 7 << 3
        | alpha_d1;
    [high, low]
}

/// Texture Triangle (0x0A) with its upper-left corner at (`x0`, `y0`): the
/// vertical major edge H on the left from (x0, y0) to (x0, y0 + LEG), the
/// minor edge M down to (x0 + LEG, y0 + LEG) and a flat bottom. Edge layout
/// as in `triangle.rs`; the coefficients follow the shade layout with S, T,
/// W and a zero fourth channel, S and T as 10.5 texels in signed 15.16, all
/// zero at the top vertex. The major edge is vertical, so DxDe equals DxDy.
fn texture_triangle(case: &Case, x0: i32, y0: i32) -> Vec<u32> {
    texture_shape(case, x0, y0, None)
}

/// A rectangle of `LEG` lines from column 0 of its cell to a right edge a
/// quarter pixel into column `last`, as in `two_cycle_texture.rs`, so that
/// column is covered and ends or starts the span.
#[derive(Clone, Copy)]
struct Rect {
    /// Major edge H on the left, spans walking right (angrylion's flip), or
    /// on the right, walking left.
    left_major: bool,
    last: i32,
}

/// `texture_triangle`, or the rectangle `rect`. Its edges are vertical; the
/// major edge, where the coefficients apply, is H.
fn texture_shape(case: &Case, x0: i32, y0: i32, rect: Option<Rect>) -> Vec<u32> {
    let y = |v: i32| (v << 2) as u32 & 0x3fff;
    let x = |v: i32| (v << 16) as u32;
    let bottom = y0 + LEG;
    let (left_major, xl, xh, xm, dxmdy) = match rect {
        Some(Rect { left_major, last }) => {
            let left = x(x0);
            let right = x(x0 + last) | 0x4000;
            if left_major {
                (true, right, left, right, 0)
            } else {
                (false, left, right, left, 0)
            }
        }
        None => (true, x(x0 + LEG), x(x0), x(x0), 1 << 16),
    };
    let mut words = vec![
        0x0a << 24
            | u32::from(left_major) << 23
            | case.max_level << 19
            | case.prim_tile << 16
            | y(bottom),
        y(bottom) << 16 | y(y0),
        xl,
        0,
        xh,
        0,
        xm,
        dxmdy,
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

/// The upper-left corner of case `i`'s cell in a 4-wide grid.
fn origin(i: usize) -> (i32, i32) {
    (2 + 15 * (i as i32 % 4), 2 + 15 * (i as i32 / 4))
}

/// Draws each case with `shape` in its own cell of a 4-wide grid.
fn draw(cases: &[Case], shape: impl Fn(&Case, i32, i32) -> Vec<u32>) -> Rdp {
    assert!(cases.len() <= 20, "{} cases do not fit", cases.len());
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
    for (i, case) in cases.iter().enumerate() {
        // 2-cycle (bit 52) unless the case is 1-cycle, RGB texture filtering in both cycles (bits 43
        // and 42), the case's LOD, sharpen and detail bits, point sampling,
        // no perspective; the blender passes the combined color.
        let mut modes = one_cycle(blender(0, 0, 0, 3));
        let cycle = if case.one_cycle { 0 } else { 1 << 20 };
        modes[0] |= cycle | 3 << 10 | case.modes;
        let [prim, _] = set_primitive_color(0);
        commands.push(sync_pipe().to_vec());
        commands.push(modes.to_vec());
        commands.push(combine(case.show, case.one_cycle).to_vec());
        commands.push(vec![prim | case.min_level << 8 | case.prim_lod_frac, 0]);
        let (x0, y0) = origin(i);
        commands.push(shape(case, x0, y0));
    }
    commands.push(sync_full().to_vec());
    let commands: Vec<&[u32]> = commands.iter().map(Vec::as_slice).collect();
    submit_words(&mut rdp, &commands);
    rdp
}

/// The framebuffer color of `expected`, without the coverage bit.
fn color(expected: Expect) -> u16 {
    match expected {
        Expect::Tile(tile) => tile_color(tile) & !1,
        Expect::Fraction(value) => rgb5(value >> 3, value >> 3, value >> 3),
    }
}

/// Draws each case as a triangle and checks the pixels inside and around it.
fn check(cases: &[Case]) {
    let mut rdp = draw(cases, texture_triangle);
    let mut mismatches = Vec::new();
    for (i, case) in cases.iter().enumerate() {
        let (x0, y0) = origin(i);
        let expected = color(case.expected);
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
                        "{} ({x}, {y}): {actual:#06x}, expected {expected:#06x}",
                        case.name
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

/// A TEXEL0 case: LOD `k`, prim_tile, max_level and LOD enable.
const fn texel0(
    name: &'static str,
    k: f64,
    prim_tile: u32,
    max_level: u32,
    lod: bool,
    tile: u32,
) -> Case {
    Case {
        prim_tile,
        max_level,
        modes: if lod { LOD } else { 0 },
        ..iso(name, k, Show::Texel0, Expect::Tile(tile))
    }
}

#[test]
fn lod_selects_prim_tile_plus_log2_texels_per_pixel() {
    let along = |name, per_x, per_y| Case {
        per_x,
        per_y,
        ..texel0(name, 0.0, 0, 5, true, 2)
    };
    check(&[
        texel0("one texel per pixel", 1.0, 0, 5, true, 0),
        texel0("two texels per pixel", 2.0, 0, 5, true, 1),
        texel0("three texels per pixel", 3.0, 0, 5, true, 1),
        texel0("four texels per pixel", 4.0, 0, 5, true, 2),
        texel0("magnified", 0.5, 0, 5, true, 0),
        texel0("clamped to max_level", 8.0, 0, 2, true, 2),
        // max_level 3 is below prim_tile + l_tile = 5, so this tells clamping
        // the step apart from clamping the tile index.
        texel0("from prim_tile 3", 4.0, 3, 3, true, 5),
        texel0("LOD disabled", 4.0, 3, 5, false, 3),
        // One large derivative and the others a quarter texel, so the LOD
        // (and the tile) comes from that derivative alone.
        along("S along X", [4.0, 0.25], [0.25, 0.25]),
        along("T along X", [0.25, 4.0], [0.25, 0.25]),
        along("S along Y", [0.25, 0.25], [4.0, 0.25]),
        along("T along Y", [0.25, 0.25], [0.25, 4.0]),
    ]);
}

#[test]
fn texel1_takes_the_next_tile_unless_distant_or_magnified() {
    let tile1 = |name, k, tile| iso(name, k, Show::Texel1, Expect::Tile(tile));
    check(&[
        tile1("one texel per pixel", 1.0, 1),
        tile1("four texels per pixel", 4.0, 3),
        tile1("magnified", 0.5, 0),
        Case {
            modes: LOD | SHARPEN,
            ..tile1("magnified, sharpen", 0.5, 1)
        },
        Case {
            max_level: 2,
            ..tile1("distant", 8.0, 2)
        },
        Case {
            prim_tile: 3,
            max_level: 3,
            ..tile1("from prim_tile 3", 4.0, 6)
        },
    ]);
}

#[test]
fn detail_moves_both_lod_tiles_one_later() {
    let detail = |name, k, show, tile| Case {
        modes: LOD | DETAIL,
        ..iso(name, k, show, Expect::Tile(tile))
    };
    check(&[
        detail("TEXEL0, four texels per pixel", 4.0, Show::Texel0, 3),
        detail("TEXEL1, four texels per pixel", 4.0, Show::Texel1, 4),
        detail("TEXEL0, magnified", 0.5, Show::Texel0, 0),
        detail("TEXEL1, magnified", 0.5, Show::Texel1, 1),
        Case {
            max_level: 2,
            ..detail("TEXEL0, distant", 8.0, Show::Texel0, 3)
        },
        Case {
            max_level: 2,
            ..detail("TEXEL1, distant", 8.0, Show::Texel1, 3)
        },
    ]);
}

#[test]
fn lod_fractions_follow_level_min_level_and_modes() {
    let lf = |name, k, value| iso(name, k, Show::LodFraction, Expect::Fraction(value));
    check(&[
        lf("one texel per pixel", 1.0, 0),
        lf("1.5 texels per pixel", 1.5, 128),
        lf("2.5 texels per pixel", 2.5, 64),
        lf("three texels per pixel", 3.0, 128),
        lf("3.5 texels per pixel", 3.5, 192),
        lf("six texels per pixel", 6.0, 128),
        lf("magnified", 0.5, 0),
        Case {
            modes: LOD | DETAIL,
            ..lf("magnified, detail", 0.5, 128)
        },
        // Sharpen sets bit 8, so the 9-bit multiplier is 128 - 256 and ONE
        // (0x100) plus it gives 128. Without bit 8, ONE plus 128 is 0x180,
        // which the 9-bit combiner reads as negative, so it clamps to 0; a
        // fraction of 0 would leave ONE, 0xff.
        Case {
            modes: LOD | SHARPEN,
            show: Show::LodFractionPlusOne,
            ..lf("magnified, sharpen", 0.5, 128)
        },
        Case {
            max_level: 2,
            ..lf("distant", 8.0, 0xff)
        },
        // Three texels per pixel reach l_tile 1 = max_level, so distant,
        // and the fraction is nonzero.
        Case {
            max_level: 1,
            ..lf("distant at max_level", 3.0, 0xff)
        },
        Case {
            max_level: 1,
            modes: LOD | DETAIL,
            ..lf("distant at max_level, detail", 3.0, 128)
        },
        Case {
            max_level: 0,
            ..lf("max_level 0", 1.5, 0xff)
        },
        Case {
            max_level: 0,
            ..lf("max_level 0, magnified", 0.5, 0xff)
        },
        Case {
            min_level: 24,
            modes: LOD | DETAIL,
            ..lf("below min_level, detail", 0.25, 192)
        },
        Case {
            min_level: 24,
            ..lf("below min_level", 0.25, 0)
        },
        Case {
            min_level: 24,
            modes: LOD | DETAIL,
            ..lf("above min_level, detail", 0.875, 224)
        },
        Case {
            modes: 0,
            ..lf("LOD disabled", 1.5, 128)
        },
        Case {
            prim_lod_frac: 0x58,
            show: Show::PrimLodFraction,
            ..lf("PRIM_LOD_FRAC", 1.5, 0x58)
        },
    ]);
}

/// A 1-cycle case with the given derivatives.
fn one(name: &'static str, per_x: [f64; 2], per_y: [f64; 2], show: Show, expected: Expect) -> Case {
    Case {
        per_x,
        per_y,
        one_cycle: true,
        ..iso(name, 0.0, show, expected)
    }
}

const QUARTER: [f64; 2] = [0.25, 0.25];

#[test]
fn one_cycle_lod_selects_tiles_like_two_cycle_where_x_leads() {
    let tile = |name, k: f64, level| one(name, [k, k], [k, k], Show::Texel0, Expect::Tile(level));
    check(&[
        tile("four texels per pixel", 4.0, 2),
        tile("two texels per pixel", 2.0, 1),
        tile("magnified", 0.5, 0),
        Case {
            max_level: 2,
            ..tile("clamped to max_level", 8.0, 2)
        },
        Case {
            modes: LOD | DETAIL,
            ..tile("detail", 4.0, 3)
        },
        Case {
            modes: LOD | DETAIL,
            ..tile("detail, magnified", 0.5, 0)
        },
        Case {
            modes: 0,
            prim_tile: 3,
            ..tile("LOD disabled", 4.0, 3)
        },
        one(
            "S along X",
            [4.0, 0.25],
            QUARTER,
            Show::Texel0,
            Expect::Tile(2),
        ),
        one(
            "T along X",
            [0.25, 4.0],
            QUARTER,
            Show::Texel0,
            Expect::Tile(2),
        ),
        one(
            "fraction",
            [1.5, 1.5],
            [1.5, 1.5],
            Show::LodFraction,
            Expect::Fraction(128),
        ),
    ]);
}

/// Away from a span's end, angrylion's 1-cycle LOD compares the next pixel
/// with the one after it on the same line, so Y derivatives do not count.
/// These combiners read TEXEL0 or the LOD fraction but not TEXEL1
/// (`textureuselevel0` 1, rdp.c lines 536–541), which selects
/// `render_spans_1cycle_notexel1` (rasterizer.c lines 2520–2524) and so
/// `tclod_1cycle_current_simple` (tcoord.c lines 688–762) for every pixel.
/// Upstream paraLLEl-RDP uses its 2-cycle LOD in both modes and fails these.
#[test]
fn one_cycle_lod_ignores_y_away_from_span_ends() {
    check(&[
        one(
            "S along Y",
            QUARTER,
            [4.0, 0.25],
            Show::Texel0,
            Expect::Tile(0),
        ),
        one(
            "T along Y",
            QUARTER,
            [0.25, 4.0],
            Show::Texel0,
            Expect::Tile(0),
        ),
        // 2-cycle would take LOD 3 from Y and give 128.
        Case {
            modes: LOD | DETAIL,
            ..one(
                "fraction along X only, detail",
                QUARTER,
                [3.0, 3.0],
                Show::LodFraction,
                Expect::Fraction(64),
            )
        },
    ]);
}

/// Draws `case` as each of `rects` and checks every covered pixel against
/// `tile(rect, row, column)`, and the column right of the rectangle.
fn check_rects(case: Case, rects: &[Rect], tile: impl Fn(Rect, i32, i32) -> u32) {
    let cases = vec![case; rects.len()];
    let mut rdp = draw(&cases, |case, x0, y0| {
        let i = (0..rects.len()).find(|&i| origin(i) == (x0, y0)).unwrap();
        texture_shape(case, x0, y0, Some(rects[i]))
    });
    let mut mismatches = Vec::new();
    for (i, &rect) in rects.iter().enumerate() {
        let (x0, y0) = origin(i);
        let side = if rect.left_major { "left" } else { "right" };
        for row in 0..LEG {
            for column in 0..=rect.last {
                let expected = color(Expect::Tile(tile(rect, row, column)));
                let (x, y) = ((x0 + column) as u32, (y0 + row) as u32);
                let actual = pixel16(&mut rdp, FB, FB_WIDTH, x, y) & !1;
                if actual != expected {
                    mismatches.push(format!(
                        "{side} major, last column {} ({column}, {row}): {actual:#06x}, \
                         expected {expected:#06x}",
                        rect.last
                    ));
                }
            }
            let (x, y) = ((x0 + rect.last + 1) as u32, (y0 + row) as u32);
            let actual = pixel16(&mut rdp, FB, FB_WIDTH, x, y);
            if actual != BACKGROUND {
                mismatches.push(format!(
                    "{side} major, last column {} outside ({x}, {y}): {actual:#06x}",
                    rect.last
                ));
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

/// Near a span's end angrylion's 1-cycle LOD stops looking two pixels ahead
/// (tcoord.c lines 700–740, the same rules as `tclod_1cycle_next` for drawn
/// pixels). Only when a next line exists, the second-to-last pixel of a long
/// span (`lodlength` over 7) and the last pixel of a 7-long span compare the
/// next pixel with the previous one, two steps apart, so the LOD doubles.
///
/// Spans walk from the major edge (angrylion `rx`) to the other (`lx`), so a
/// left-major span ends at its right column and a right-major span at
/// column 0. `lodlength` is the last column: 11, 8, 7 or 6. S changes by 3
/// texels per pixel along X only, which is LOD tile 1; two steps apart it is
/// 6, tile 2. A negative difference reads one less (`tclod_4x17_to_15`),
/// which 3 tolerates and 2 would not. Upstream paraLLEl-RDP's 2-cycle LOD
/// gives tile 1 everywhere.
#[test]
fn one_cycle_lod_steps_back_near_a_span_end() {
    let case = one(
        "span end",
        [3.0, 0.0],
        [0.0, 0.0],
        Show::Texel0,
        Expect::Tile(1),
    );
    let rects: Vec<Rect> = [true, false]
        .into_iter()
        .flat_map(|left_major| [11, 8, 7, 6].map(|last| Rect { left_major, last }))
        .collect();
    check_rects(case, &rects, |rect, row, column| {
        let length = rect.last;
        // The pixel's place along the span's walk.
        let j = if rect.left_major {
            column
        } else {
            length - column
        };
        let doubled = match length {
            8.. => j == length - 1,
            7 => j == length,
            _ => false,
        };
        if row < LEG - 1 && doubled { 2 } else { 1 }
    });
}

/// At a long span's last pixel, when a next line exists, angrylion's 1-cycle
/// LOD compares the next line's first pixel with the one after it. Without
/// perspective this still differs from looking ahead: coordinates truncate to
/// whole 1/32 texels (`>> 16`), so a difference depends on where the sum
/// falls. S changes by 63.5/32 texels per pixel and 0.5/32 per line, so
/// lines alternate between differences of 63 (tile 0) and 64 (tile 1). The
/// expectation models `tclod_1cycle_current_simple` for a left-major span
/// whose coefficients start at 0 on column 0.
#[test]
fn one_cycle_lod_takes_a_long_span_end_from_the_next_line() {
    let case = one(
        "next line",
        [63.5 / 32.0, 0.0],
        [0.5 / 32.0, 0.0],
        Show::Texel0,
        Expect::Tile(0),
    );
    let rect = Rect {
        left_major: true,
        last: 11,
    };
    // S in 1/32 texels with 16 fraction bits, at a line and column.
    let ds = (63.5 * 65536.0) as i32;
    let ds_line = (0.5 * 65536.0) as i32;
    let s = |row: i32, column: i32| row * ds_line + column * ds;
    check_rects(case, &[rect], |rect, row, column| {
        let length = rect.last;
        let next_line = row < LEG - 1;
        let (next, far) = if next_line && column == length {
            (s(row + 1, 0), s(row + 1, 1))
        } else if next_line && column == length - 1 {
            (s(row, column + 1), s(row, column - 1))
        } else {
            (s(row, column + 1), s(row, column + 2))
        };
        let difference = (far >> 16) - (next >> 16);
        let lod = if difference < 0 {
            -difference - 1
        } else {
            difference
        };
        if lod < 32 {
            0
        } else {
            (lod >> 5).ilog2() as u32
        }
    });
}
