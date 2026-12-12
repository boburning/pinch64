// SPDX-License-Identifier: GPL-3.0-or-later

//! Color-indexed (with Load TLUT), intensity and intensity-alpha texels drawn
//! through 1-cycle texture rectangles, executed by paraLLEl-RDP on a real
//! Vulkan device.
//!
//! Every fixture draws one 8x8 texture at one texel per pixel and checks every
//! pixel of a 32x16 RGBA 16-bit framebuffer: the rectangle's pixels must hold
//! the texel's color and the rest the sentinel the framebuffer started with.
//!
//! Sources:
//! - N64brew "Reality Display Processor/Commands" revision 5947 (see `common`)
//!   for the command fields: Set Tile's format (2 CI, 3 IA, 4 I), size (0 4-bit,
//!   1 8-bit, 2 16-bit) and palette (bits 23:20), Set Tile Size and Load TLUT
//!   with Load Tile's fields, and Texture Rectangle's lower-right corner, which
//!   is exclusive outside COPY and FILL mode.
//! - libdragon `39d0d6096130836a65710da6730290701d060272` (Unlicense):
//!   `rdpq_macros.h` lines 577–578 put the TLUT enable and type in Set Other
//!   Modes bits 47:46 (`SOM_TLUT_RGBA16` 2, `SOM_TLUT_IA16` 3) and lines
//!   588–590 the RGB texture filter bits 43 and 42; `rdpq.h` line 629
//!   (`rdpq_load_tlut_raw`) encodes Load TLUT's s range as the first and last
//!   palette entry, both inclusive, times 4, and lines 602–606 split the
//!   palette into 16 palettes of 16 entries for CI4; `src/rdpq/rdpq_tex.c`
//!   loads palettes at TMEM byte 0x800 (line 33, `TMEM_PALETTE_ADDR`) through
//!   a 4-bit tile (line 711, `FMT_I4`), and loads
//!   4-bit textures through an 8-bit I tile at half the width
//!   (`texload_tile_4bpp`, lines 273–290). The palette load here uses the same
//!   4-bit tile: with a 16-bit one, paraLLEl-RDP's lookups read zero. Which
//!   load-tile sizes hardware accepts for Load TLUT is not asserted.
//! - angrylion-rdp-plus `9c8b9ed3e7d7f00dff8bc872ccdd3fba1a3673fc` (MIT),
//!   `src/core/n64video/rdp/tmem.c`: `fetch_texel` gives a CI4 texel as
//!   `palette << 4 | index`, the high nibble first (lines 260–273; the TLUT
//!   path, `fetch_texel_entlut_quadro_nearest`, computes the same index in
//!   its case 0), IA8 as
//!   intensity `i << 4 | i` from the high nibble and alpha from the low one
//!   (lines 323–337) and I8 as the byte in every channel (lines 384–395);
//!   `fetch_texel_entlut_quadro_nearest` (lines 1678–1863) looks the index up
//!   in the palette at TMEM byte 0x800, reading an RGBA 5/5/5/1 entry with TLUT
//!   type 0 and an IA 8/8 entry (intensity in the high byte) with type 1. A CI8
//!   index ignores the palette number.
//!
//! The combiner passes TEXEL0 (`combine_d(1)`) with no dither, so a 5-bit
//! channel widened to 8 bits returns unchanged and an 8-bit intensity `i`
//! becomes `i >> 3`. Bit 0 of each framebuffer pixel holds coverage, not the
//! texel's alpha, so it is not compared inside the rectangle. Filtering,
//! 4-bit I and IA, 16-bit IA and CI textures, TLUT lookups of I and IA
//! textures and palette loads that start past entry 0 are not covered.

mod common;

use common::*;
use pinch64_rdp::Rdp;

const FB: u32 = 0x0010_0000;
const FB_WIDTH: u32 = 32;
const FB_ROWS: u32 = 16;
const TEX: u32 = 0x0012_0000;
const PALETTE: u32 = 0x0013_0000;
const SIZE: u32 = 8;
const X: u32 = 8;
const Y: u32 = 4;
const SENTINEL: u16 = 0x5a5a;
/// The palette tile and TMEM word (byte 0x800).
const PALETTE_TILE: u32 = 7;
const PALETTE_WORD: u32 = 256;
/// The 8-bit tile that loads texels.
const LOAD_TILE: u32 = 6;

/// Set Other Modes high-word bits: TLUT enable (47) and type IA 16 (46).
const TLUT_RGBA16: u32 = 1 << 15;
const TLUT_IA16: u32 = 1 << 15 | 1 << 14;

/// A distinct RGBA 5/5/5/1 palette entry for every index: red is the index's
/// low five bits and green its high five, so no two entries share a color.
/// The alpha bit stays clear: framebuffer bit 0 holds coverage instead.
fn palette_entry(index: u32) -> u16 {
    rgb5(
        (index & 31) as u16,
        (index >> 3) as u16,
        (31 - (index & 31)) as u16,
    )
}

/// Writes all 256 palette entries and loads them into TMEM's upper half.
fn load_palette(rdp: &mut Rdp) -> Vec<[u32; 2]> {
    let bytes: Vec<u8> = (0..256)
        .flat_map(|i| palette_entry(i).to_be_bytes())
        .collect();
    rdp.rdram()
        .unwrap()
        .write(PALETTE as usize, &bytes)
        .unwrap();
    vec![
        set_texture_image(FORMAT_RGBA, SIZE_16, 256, PALETTE),
        set_tile(FORMAT_I, SIZE_4, 0, PALETTE_WORD, PALETTE_TILE),
        load_tlut(PALETTE_TILE, 0, 0, px(255), 0),
        sync_load(),
    ]
}

/// Writes `bytes` (rows of `row_bytes`) at `TEX` and loads them as 8-bit texels
/// into TMEM word 0 through `LOAD_TILE`, one TMEM word per row.
fn load_bytes(rdp: &mut Rdp, format: u32, row_bytes: u32, bytes: &[u8]) -> Vec<[u32; 2]> {
    rdp.rdram().unwrap().write(TEX as usize, bytes).unwrap();
    vec![
        set_texture_image(format, SIZE_8, row_bytes, TEX),
        set_tile(format, SIZE_8, 1, 0, LOAD_TILE),
        load_tile(LOAD_TILE, 0, 0, px(row_bytes - 1), px(SIZE - 1)),
        sync_load(),
    ]
}

/// Draws tile 0 (`format`, `size`, `palette`) as an 8x8 rectangle at (`X`, `Y`)
/// with one texel per pixel, after `loads`, and checks the framebuffer against
/// `expected(s, t)`.
fn draw_and_check(
    rdp: &mut Rdp,
    loads: &[[u32; 2]],
    (format, size, palette): (u32, u32, u32),
    tlut: u32,
    expected: impl Fn(u32, u32) -> u16,
) {
    let sentinel: Vec<u8> =
        std::iter::repeat_n(SENTINEL.to_be_bytes(), (FB_WIDTH * FB_ROWS) as usize)
            .flatten()
            .collect();
    rdp.rdram().unwrap().write(FB as usize, &sentinel).unwrap();
    let mut tile = set_tile(format, size, 1, 0, 0);
    tile[1] |= palette << 20;
    let mut commands: Vec<Vec<u32>> = vec![
        set_color_image(FORMAT_RGBA, SIZE_16, FB_WIDTH, FB).to_vec(),
        set_scissor(0, 0, px(FB_WIDTH), px(FB_ROWS)).to_vec(),
    ];
    commands.extend(loads.iter().map(|c| c.to_vec()));
    commands.extend(
        [
            tile,
            set_tile_size(0, 0, 0, px(SIZE - 1), px(SIZE - 1)),
            combine_d(1),
            // RGB texture filtering in both cycles (bits 43 and 42), point
            // sampling (bit 45 clear), no perspective; the TLUT bits from `tlut`.
            [one_cycle(0)[0] | 3 << 10 | tlut, 0],
        ]
        .map(|c| c.to_vec()),
    );
    commands.push(
        texture_rectangle(
            0,
            (px(X), px(Y), px(X + SIZE), px(Y + SIZE)),
            (0, 0, 1 << 10, 1 << 10),
        )
        .to_vec(),
    );
    commands.push(sync_full().to_vec());
    let commands: Vec<&[u32]> = commands.iter().map(Vec::as_slice).collect();
    submit_words(rdp, &commands);

    let mut mismatches = Vec::new();
    for y in 0..FB_ROWS {
        for x in 0..FB_WIDTH {
            let actual = pixel16(rdp, FB, FB_WIDTH, x, y);
            let inside = (X..X + SIZE).contains(&x) && (Y..Y + SIZE).contains(&y);
            let (actual, expected) = if inside {
                (actual & !1, expected(x - X, y - Y) & !1)
            } else {
                (actual, SENTINEL)
            };
            if actual != expected {
                mismatches.push(format!(
                    "({x}, {y}): {actual:#06x}, expected {expected:#06x}"
                ));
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

/// An 8-bit index for every texel, spread over the whole palette.
fn ci8_index(s: u32, t: u32) -> u32 {
    (t * SIZE + s) * 4 + 3
}

fn ci8_texels() -> Vec<u8> {
    (0..SIZE)
        .flat_map(|t| (0..SIZE).map(move |s| ci8_index(s, t) as u8))
        .collect()
}

/// A CI8 texel indexes a 256-entry RGBA 16-bit palette loaded by Load TLUT;
/// the tile's palette number is ignored.
#[test]
fn ci8_texels_look_up_an_rgba16_palette() {
    let mut rdp = renderer();
    let mut loads = load_palette(&mut rdp);
    loads.extend(load_bytes(&mut rdp, FORMAT_CI, SIZE, &ci8_texels()));
    draw_and_check(
        &mut rdp,
        &loads,
        (FORMAT_CI, SIZE_8, 5),
        TLUT_RGBA16,
        |s, t| palette_entry(ci8_index(s, t)),
    );
}

#[test]
fn guarded_host_tlut_feeds_later_ci8_draws() {
    use pinch64_rdp::RDRAM_BASE_BYTES;

    for enabled in [false, true] {
        let mut rdp = Rdp::new_for_host_tlut_probe(RDRAM_BASE_BYTES, enabled).unwrap();
        eprintln!("paraLLEl-RDP device: {}", rdp.device());
        let capable = rdp.host_tlut_probe_stats().unwrap().capable;
        if enabled && std::env::var_os("PINCH64_RDP_HOST_TLUT_TEST_REQUIRE_CAPABLE").is_some() {
            assert_eq!(capable, 1, "expected the host palette path to be available");
        }
        if std::env::var_os("PINCH64_RDP_HOST_TLUT_TEST_REQUIRE_MIRROR").is_some() {
            assert!(!rdp.device().rdram_imported, "expected mirrored RDRAM");
            assert_eq!(capable, 0);
        }
        assert!(capable == 0 || (enabled && rdp.device().rdram_imported));

        let palette = load_palette(&mut rdp);
        let texels = ci8_texels();
        let loads = load_bytes(&mut rdp, FORMAT_CI, SIZE, &texels);

        // First retire an ordinary shader upload to seed the host-copy proof.
        submit(&mut rdp, &loads);
        rdp.flush_commands().unwrap();
        drop(rdp.tmem().unwrap());

        let before = rdp.host_tlut_probe_stats().unwrap().copied;
        assert_eq!(before, 0);
        submit(&mut rdp, &palette);
        rdp.flush_commands().unwrap();
        drop(rdp.tmem().unwrap());
        let after = rdp.host_tlut_probe_stats().unwrap().copied;
        assert_eq!(after, before + capable, "isolated palette upload");

        // With no upload in the draw pass, the GPU binds ordinary TMEM.
        draw_and_check(
            &mut rdp,
            &[],
            (FORMAT_CI, SIZE_8, 5),
            TLUT_RGBA16,
            |s, t| palette_entry(ci8_index(s, t)),
        );
        assert_eq!(rdp.host_tlut_probe_stats().unwrap().copied, after);

        // A later index upload takes the transient TMEM instance path. Its
        // new indices select different entries from the same upper palette.
        let changed: Vec<u8> = texels.into_iter().map(|index| index ^ 0x80).collect();
        let loads = load_bytes(&mut rdp, FORMAT_CI, SIZE, &changed);
        draw_and_check(
            &mut rdp,
            &loads,
            (FORMAT_CI, SIZE_8, 5),
            TLUT_RGBA16,
            |s, t| palette_entry(ci8_index(s, t) ^ 0x80),
        );
        assert_eq!(rdp.host_tlut_probe_stats().unwrap().copied, after);
    }
}

/// With TLUT type IA 16 the same entries read as intensity (high byte) and
/// alpha, so every RGB channel shows the entry's high byte.
#[test]
fn ci8_texels_with_an_ia16_palette_show_its_intensity() {
    let mut rdp = renderer();
    let mut loads = load_palette(&mut rdp);
    loads.extend(load_bytes(&mut rdp, FORMAT_CI, SIZE, &ci8_texels()));
    draw_and_check(
        &mut rdp,
        &loads,
        (FORMAT_CI, SIZE_8, 0),
        TLUT_IA16,
        |s, t| {
            let i = palette_entry(ci8_index(s, t)) >> 11;
            rgb5(i, i, i)
        },
    );
}

/// A CI4 texel indexes the tile's 16-entry palette: entry `palette * 16 +
/// index`. Palette 2 tells it from palette 0 and from a CI8 reading.
#[test]
fn ci4_texels_look_up_the_tiles_palette() {
    const PALETTE_NUMBER: u32 = 2;
    let index = |s: u32, t: u32| (s + 3 * t) & 15;
    let bytes: Vec<u8> = (0..SIZE)
        .flat_map(|t| {
            (0..SIZE / 2).map(move |s| (index(2 * s, t) << 4 | index(2 * s + 1, t)) as u8)
        })
        .collect();
    let mut rdp = renderer();
    let mut loads = load_palette(&mut rdp);
    loads.extend(load_bytes(&mut rdp, FORMAT_I, SIZE / 2, &bytes));
    draw_and_check(
        &mut rdp,
        &loads,
        (FORMAT_CI, SIZE_4, PALETTE_NUMBER),
        TLUT_RGBA16,
        |s, t| palette_entry(PALETTE_NUMBER << 4 | index(s, t)),
    );
}

/// An I8 texel puts its byte in every channel.
#[test]
fn i8_texels_are_gray() {
    let value = |s: u32, t: u32| ((t * SIZE + s) * 4 + 1) as u8;
    let bytes: Vec<u8> = (0..SIZE)
        .flat_map(|t| (0..SIZE).map(move |s| value(s, t)))
        .collect();
    let mut rdp = renderer();
    let loads = load_bytes(&mut rdp, FORMAT_I, SIZE, &bytes);
    draw_and_check(&mut rdp, &loads, (FORMAT_I, SIZE_8, 0), 0, |s, t| {
        let i = u16::from(value(s, t) >> 3);
        rgb5(i, i, i)
    });
}

/// An IA8 texel's high nibble is its intensity, widened to `i << 4 | i`; the
/// low nibble (alpha) does not reach RGB.
#[test]
fn ia8_texels_take_intensity_from_the_high_nibble() {
    let value = |s: u32, t: u32| (((s + 2 * t) & 15) << 4 | (15 - s)) as u8;
    let bytes: Vec<u8> = (0..SIZE)
        .flat_map(|t| (0..SIZE).map(move |s| value(s, t)))
        .collect();
    let mut rdp = renderer();
    let loads = load_bytes(&mut rdp, FORMAT_IA, SIZE, &bytes);
    draw_and_check(&mut rdp, &loads, (FORMAT_IA, SIZE_8, 0), 0, |s, t| {
        let nibble = u16::from(value(s, t) >> 4);
        let i = (nibble << 4 | nibble) >> 3;
        rgb5(i, i, i)
    });
}
