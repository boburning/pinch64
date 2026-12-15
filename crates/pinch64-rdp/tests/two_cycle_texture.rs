// SPDX-License-Identifier: GPL-3.0-or-later

//! Texturing in 2-cycle mode: which tile each combiner input samples, drawn
//! through texture rectangles and executed by paraLLEl-RDP on a real Vulkan
//! device.
//!
//! Two distinct 8x8 RGBA 16-bit textures sit in TMEM behind tiles 2 and 3.
//! Each rectangle names tile 2, samples one texel per pixel and passes one
//! combiner input through to the framebuffer as D, with A, B and C zero.
//!
//! Sources:
//! - libdragon `39d0d6096130836a65710da6730290701d060272` (Unlicense),
//!   `include/rdpq_macros.h`: `TEX1` is "texel of the second texture being
//!   drawn" (line 367); the first combiner pass encodes `TEX0` as input 1 and
//!   `TEX1` as 2 (`_RDPQ_COMB2A_RGB_ADD_TEX1`, line 165), and the second pass
//!   encodes `TEX1` as 1 (`_RDPQ_COMB2B_RGB_ADD_TEX1`, line 175), noting that
//!   "TEX0 not available in 2nd cycle (pipelined)" (line 205, on the alpha
//!   macro `_RDPQ_COMB2B_ALPHA_ADDSUB_TEX1`).
//! - angrylion-rdp-plus `9c8b9ed3e7d7f00dff8bc872ccdd3fba1a3673fc` (MIT),
//!   `src/core/n64video/rdp/`: without LOD, `rasterizer.c`
//!   `render_spans_2cycle_complete` samples TEXEL0 from the primitive's tile
//!   and TEXEL1 from the next tile (`tile1 = tilenum`, `tile2 = (tilenum + 1)
//!   & 7`, lines 916–917), and `combiner.c` `combiner_2cycle_cycle1` (line
//!   349) moves TEXEL1 into the TEXEL0 input before the second cycle, which is
//!   why input 1 there reads the second texture.
//!
//! Field positions follow `common` and `blend_depth.rs`: cycle type 1 is
//! 2-cycle, and the blender passes the combined color through both cycles
//! (`blender(0, 0, 0, 3)`). Point sampling, no LOD and RGB texture filtering
//! (bits 43 and 42). In the second cycle input 2 reads the next pixel's
//! TEXEL0: angrylion-rdp-plus `rasterizer.c` steps the coordinate on and
//! samples `nexttexel_color` (lines 1062–1092) before
//! `combiner_2cycle_cycle1` runs (line 1096), and promotes it to TEXEL0 only
//! afterwards (lines 1130–1131); `combiner.c` maps second-cycle TEXEL1 to
//! `nexttexel_color` (line 355). At a span's end the coordinate still steps
//! along the same line; only the LOD tile comes from the next span
//! (`tclod_2cycle_next`). Paraphrased from ata4's angrylion-rdp-plus; the
//! fork pinned by paraLLEl-RDP reads the same pixel's TEXEL0 instead
//! (Themaister/angrylion-rdp-plus 31cb215, an ad-hoc testing change). LOD,
//! detail and sharpen tile selection, and filtering are not covered.

mod common;

use common::*;

const FB: u32 = 0x0010_0000;
const FB_WIDTH: u32 = 32;
const FB_ROWS: u32 = 48;
const TEX: u32 = 0x0012_0000;
const SIZE: u32 = 8;
const X: u32 = 8;
const SENTINEL: u16 = 0x5a5a;
/// The rectangles' tile; the second texture is behind `TILE + 1`.
const TILE: u32 = 2;
/// TMEM words per texture: 8 rows of 8 16-bit texels.
const TEXTURE_WORDS: u32 = SIZE * SIZE * 2 / 8;

/// A distinct opaque texel for every (`s`, `t`) of texture `which` (0 or 1).
/// Opaque matters: the first cycle always blends (angrylion-rdp-plus
/// `blender_2cycle_cycle0`, line 317, in `blender.c`), weighting P by the
/// combined alpha with B zero and M (the same color) weighted by B + 1, that
/// is 1/32, so an opaque texel (31/32 + 1/32) passes through exactly and an
/// alpha of 0 gives P/32, black in 5 bits.
fn texel(which: u32, s: u32, t: u32) -> u16 {
    if which == 0 {
        rgb5((s * 4 + 1) as u16, (t * 4 + 2) as u16, 3) | 1
    } else {
        rgb5(28, (s * 3 + 4) as u16, (t * 3 + 5) as u16) | 1
    }
}

#[test]
fn two_cycle_inputs_sample_the_rectangle_tile_and_the_next() {
    const COMBINED: u32 = 0;
    const TEXEL0: u32 = 1;
    const TEXEL1: u32 = 2;
    // (name, first-cycle D, second-cycle D, texture the pixel shows, and
    // the texel column offset it shows)
    let cases = [
        ("cycle 0 TEXEL0", TEXEL0, COMBINED, 0, 0),
        ("cycle 0 TEXEL1", TEXEL1, COMBINED, 1, 0),
        ("cycle 1 input 1", COMBINED, TEXEL0, 1, 0),
        ("cycle 1 input 2", COMBINED, TEXEL1, 0, 1),
    ];
    let y = |i: usize| 1 + 10 * i as u32;

    let mut rdp = renderer();
    let bytes: Vec<u8> = (0..2)
        .flat_map(|which| {
            (0..SIZE)
                .flat_map(move |t| (0..SIZE).flat_map(move |s| texel(which, s, t).to_be_bytes()))
        })
        .collect();
    rdp.rdram().unwrap().write(TEX as usize, &bytes).unwrap();
    let sentinel: Vec<u8> =
        std::iter::repeat_n(SENTINEL.to_be_bytes(), (FB_WIDTH * FB_ROWS) as usize)
            .flatten()
            .collect();
    rdp.rdram().unwrap().write(FB as usize, &sentinel).unwrap();

    let line = SIZE * 2 / 8;
    let mut commands: Vec<Vec<u32>> = vec![
        set_color_image(FORMAT_RGBA, SIZE_16, FB_WIDTH, FB).to_vec(),
        set_scissor(0, 0, px(FB_WIDTH), px(FB_ROWS)).to_vec(),
    ];
    // Load both textures through tile 7, one after the other in RDRAM and
    // TMEM, then point tiles 2 and 3 at them.
    for which in 0..2 {
        let tmem = which * TEXTURE_WORDS;
        let address = TEX + which * SIZE * SIZE * 2;
        commands.push(set_texture_image(FORMAT_RGBA, SIZE_16, SIZE, address).to_vec());
        commands.push(set_tile(FORMAT_RGBA, SIZE_16, line, tmem, 7).to_vec());
        commands.push(load_tile(7, 0, 0, px(SIZE - 1), px(SIZE - 1)).to_vec());
        commands.push(sync_load().to_vec());
        commands.push(set_tile(FORMAT_RGBA, SIZE_16, line, tmem, TILE + which).to_vec());
        commands.push(set_tile_size(TILE + which, 0, 0, px(SIZE - 1), px(SIZE - 1)).to_vec());
    }
    // 2-cycle, no dither, RGB texture filtering in both cycles, point
    // sampling, no LOD; the blender passes the combined color.
    let mut modes = one_cycle(blender(0, 0, 0, 3));
    modes[0] |= 1 << 20 | 3 << 10;
    for (i, &(_, first, second, _, _)) in cases.iter().enumerate() {
        commands.push(sync_pipe().to_vec());
        commands.push(modes.to_vec());
        commands.push(combine_d2(first, second).to_vec());
        commands.push(
            texture_rectangle(
                TILE,
                (px(X), px(y(i)), px(X + SIZE), px(y(i) + SIZE)),
                (0, 0, 1 << 10, 1 << 10),
            )
            .to_vec(),
        );
    }
    commands.push(sync_full().to_vec());
    let commands: Vec<&[u32]> = commands.iter().map(Vec::as_slice).collect();
    submit_words(&mut rdp, &commands);

    let mut mismatches = Vec::new();
    for (i, &(name, _, _, which, ds)) in cases.iter().enumerate() {
        for t in 0..SIZE {
            // The last pixel's next texel is outside this unclamped tile.
            for s in 0..SIZE - ds {
                let actual = pixel16(&mut rdp, FB, FB_WIDTH, X + s, y(i) + t) & !1;
                let expected = texel(which, s + ds, t) & !1;
                if actual != expected {
                    mismatches.push(format!(
                        "{name} s {s} t {t}: {actual:#06x}, expected {expected:#06x}"
                    ));
                }
            }
        }
        for (x, py) in [
            (X - 1, y(i) + 4),
            (X + SIZE, y(i) + 4),
            (X + 4, y(i) - 1),
            (X + 4, y(i) + SIZE),
        ] {
            let actual = pixel16(&mut rdp, FB, FB_WIDTH, x, py);
            if actual != SENTINEL {
                mismatches.push(format!("{name} outside ({x}, {py}): {actual:#06x}"));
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
fn second_cycle_texel1_steps_along_the_line_at_a_span_end() {
    // At a span's end angrylion-rdp-plus keeps stepping along the same line
    // in two-cycle mode; only the LOD tile comes from the next span. A
    // rectangle whose right edge ends a quarter pixel into column 11 makes
    // that column a covered span end, 12 pixels long, with a next line
    // below. S wraps every 8 texels (mask 3), so every pixel, the last
    // column included, shows the texel one column on, wrapped. Reading the
    // same pixel's texel, or the next line's first texel as paraLLEl-RDP
    // does in one-cycle mode, gives a different texel there.
    const WIDTH: u32 = 12;
    const Y: u32 = 4;
    let mut rdp = renderer();
    let bytes: Vec<u8> = (0..SIZE)
        .flat_map(|t| (0..SIZE).flat_map(move |s| texel(0, s, t).to_be_bytes()))
        .collect();
    rdp.rdram().unwrap().write(TEX as usize, &bytes).unwrap();
    let line = SIZE * 2 / 8;
    let mut wrapped = set_tile(FORMAT_RGBA, SIZE_16, line, 0, TILE);
    wrapped[1] |= 3 << 4; // mask S: wrap every 8 texels
    let mut modes = one_cycle(blender(0, 0, 0, 3));
    modes[0] |= 1 << 20 | 3 << 10;
    let commands: Vec<Vec<u32>> = vec![
        set_color_image(FORMAT_RGBA, SIZE_16, FB_WIDTH, FB).to_vec(),
        set_scissor(0, 0, px(FB_WIDTH), px(FB_ROWS)).to_vec(),
        set_texture_image(FORMAT_RGBA, SIZE_16, SIZE, TEX).to_vec(),
        set_tile(FORMAT_RGBA, SIZE_16, line, 0, 7).to_vec(),
        load_tile(7, 0, 0, px(SIZE - 1), px(SIZE - 1)).to_vec(),
        sync_load().to_vec(),
        wrapped.to_vec(),
        set_tile_size(TILE, 0, 0, px(SIZE - 1), px(SIZE - 1)).to_vec(),
        sync_pipe().to_vec(),
        modes.to_vec(),
        combine_d2(0, 2).to_vec(),
        texture_rectangle(
            TILE,
            (px(X), px(Y), px(X + WIDTH - 1) + 1, px(Y + SIZE)),
            (0, 0, 1 << 10, 1 << 10),
        )
        .to_vec(),
        sync_full().to_vec(),
    ];
    let commands: Vec<&[u32]> = commands.iter().map(Vec::as_slice).collect();
    submit_words(&mut rdp, &commands);

    let mut mismatches = Vec::new();
    // The last row has no next line, so every rule steps along it.
    for t in 0..SIZE - 1 {
        for s in 0..WIDTH {
            let actual = pixel16(&mut rdp, FB, FB_WIDTH, X + s, Y + t) & !1;
            let expected = texel(0, (s + 1) % SIZE, t) & !1;
            if actual != expected {
                mismatches.push(format!(
                    "s {s} t {t}: {actual:#06x}, expected {expected:#06x}"
                ));
            }
        }
    }
    assert!(mismatches.is_empty(), "{}", mismatches.join("\n"));
}
