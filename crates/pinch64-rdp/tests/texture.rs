// SPDX-License-Identifier: GPL-3.0-or-later

//! Texture loading (TMEM) and COPY-mode texture rectangle fixtures executed by
//! paraLLEl-RDP on a real Vulkan device.
//!
//! Sources:
//! - N64brew "Reality Display Processor/Commands", revision 5947
//!   (<https://n64brew.dev/wiki/Reality_Display_Processor/Commands?oldid=5947>):
//!   Load Tile maps the upper-left texel to the tile's TMEM word address; each row
//!   occupies the tile's `line` 64-bit TMEM words, padded to a whole word. Texture
//!   Rectangle's lower-right corner is inclusive in COPY mode; COPY mode needs
//!   `dsdx` = 4.0 because four 16-bit texels are written per cycle, and the
//!   scissor's upper-left x = 0 and lower-right x a multiple of 4 minus 1. With
//!   `alpha_compare_en` clear, no texel is withheld for its alpha.
//! - *Inferred, not stated:* the odd-line swap under Load Tile. The page's Load
//!   Block section says "for texture sampling reasons odd lines must have their
//!   32-bit words swapped when loaded from RDRAM, this is done automatically by the
//!   loading hardware"; its Load Tile section only says Load Tile has "no issues
//!   with word-swapping". Sampling does not depend on which load filled TMEM, so the
//!   fixture expects the same swap for Load Tile. No source found addresses Load
//!   Tile directly.
//! - N64brew "Reality Display Processor/Pipeline", revision 5674
//!   (<https://n64brew.dev/wiki/Reality_Display_Processor/Pipeline?oldid=5674>):
//!   a load followed by a primitive "must be separated by synchronization", hence
//!   the Sync Load between Load Tile and the rectangle.
//! - libdragon `98154dafd5ac50e74ee09a5de1035d24a53f54f0` (Unlicense), `rdpq.h`
//!   lines 550–557 and 636–657: Load Tile and Set Tile Size encode their
//!   lower-right API coordinate as `s1 - 4`/`t1 - 4`; Set Tile Size documents that
//!   coordinate as exclusive, and `src/rdpq/rdpq_tex.c` `texload_tile`
//!   (lines 289–304) passes the same `s1` to both. The command's lower-right texel
//!   is therefore inclusive (the page does not say). `rdpq_rect.h` line 380 encodes
//!   rectangle s/t as 10.5 (`* 32`) and dsdx/dtdy as 5.10 (`* 1024`), resolving the
//!   page's conflicting 10.5 note in its COPY text.
//!
//! Load Tile padding bytes are not asserted: the page says rows are padded but not
//! with what. TMEM outside the load is checked against a snapshot taken after an
//! earlier full-TMEM pattern load, so stray writes of any value are detected.

mod common;

use common::*;
use pinch64_rdp::{Rdp, TMEM_BYTES};

const TEX: u32 = 0x0020_0000;
const FB: u32 = 0x0010_0000;
const FB_WIDTH: u32 = 64;
const SENTINEL: u16 = 0x5a5a;

/// Distinct texels: the high byte names the texel, the low byte alternates bit 0
/// (the RGBA5551 alpha bit) so COPY must not drop alpha-0 texels.
fn texel(x: u32, y: u32) -> u16 {
    ((0x40 | y << 3 | x) as u16) << 8 | 0xa6 | (x & 1) as u16
}

fn write_texture(rdp: &mut Rdp, width: u32, height: u32) {
    let bytes: Vec<u8> = (0..height)
        .flat_map(|y| (0..width).flat_map(move |x| texel(x, y).to_be_bytes()))
        .collect();
    rdp.rdram().unwrap().write(TEX as usize, &bytes).unwrap();
}

/// A 32-bit Load Tile splits each RGBA word across the two 2 KiB
/// TMEM banks, RG below and BA above (N64 Programming Manual,
/// figure 14-15). Exercise every in-word start, including the case
/// where three bytes must come from the next word. Unaligned addresses
/// here test parity with the original bank, not console behavior.
#[test]
fn rgba32_uploads_split_both_halves_at_every_source_alignment() {
    const SIZE_32: u32 = 3;
    let mut rdp = renderer();
    for offset in 0..4 {
        let bytes: Vec<u8> = (1..=32).map(|v| v + offset as u8 * 40).collect();
        let address = TEX + offset;
        rdp.rdram()
            .unwrap()
            .write(address as usize, &bytes)
            .unwrap();
        let mut expected = rdp.tmem().unwrap();
        for (i, rgba) in bytes.as_chunks::<4>().0.iter().enumerate() {
            let index = 2 * i;
            expected[index..index + 2].copy_from_slice(&rgba[..2]);
            let upper = TMEM_BYTES / 2 + index;
            expected[upper..upper + 2].copy_from_slice(&rgba[2..]);
        }
        submit(
            &mut rdp,
            &[
                set_texture_image(FORMAT_RGBA, SIZE_32, 8, address),
                set_tile(FORMAT_RGBA, SIZE_32, 2, 0, 0),
                load_tile(0, 0, 0, px(7), 0),
                sync_full(),
            ],
        );
        let actual = rdp.tmem().unwrap();
        for (i, (got, want)) in actual.iter().zip(expected.iter()).enumerate() {
            assert_eq!(got, want, "offset {offset}, TMEM byte {i:#x}");
        }
    }
}

/// A load reads whole doublewords from each line's own start, so its last one
/// can begin before a page of mirrored RDRAM and end behind it. Imported
/// RDRAM has no upload to miss. CI and `PARALLEL_RDP_ALLOW_EXTERNAL_HOST=0`
/// select the mirrored path.
#[test]
fn loads_ending_across_a_mirror_page_read_current_bytes() {
    const PAGE: u32 = TEX + 0x400;
    let mut rdp = renderer();
    let bytes: Vec<u8> = (1..=32).collect();
    let write = |rdp: &mut Rdp, address: u32| {
        let mut rdram = rdp.rdram().unwrap();
        rdram.write(address as usize, &bytes).unwrap();
        rdram.finish().unwrap();
    };
    // Three texels from each of two lines of five. The second line starts at
    // byte 10, and its doubleword takes 2 bytes from the next page.
    let tile = PAGE - 16;
    write(&mut rdp, tile);
    submit(
        &mut rdp,
        &[
            set_texture_image(FORMAT_RGBA, SIZE_16, 5, tile),
            set_tile(FORMAT_RGBA, SIZE_16, 1, 0, 0),
            load_tile(0, 0, 0, px(2), px(1)),
            sync_load(),
        ],
    );
    // The odd line has its 32-bit halves swapped.
    let expected = [1, 2, 3, 4, 5, 6, 7, 8, 15, 16, 17, 18, 11, 12, 13, 14];
    assert_eq!(rdp.tmem().unwrap()[..16], expected);

    // At an odd address, the four copies of a palette entry come from 0, 2, 4
    // and 6 bytes behind it. Only the final byte lies in the next page. This
    // is upstream's parity rule, not a console observation.
    let palette = PAGE + 0x1000 - 13;
    write(&mut rdp, palette);
    submit(
        &mut rdp,
        &[
            set_texture_image(FORMAT_RGBA, SIZE_16, 4, palette),
            set_tile(FORMAT_RGBA, 0, 0, 0x100, 0),
            load_tlut(0, 0, 0, px(3), 0),
            sync_load(),
        ],
    );
    let copies = &rdp.tmem().unwrap()[0x818..0x820];
    let mut sorted = copies.to_vec();
    sorted.sort_unstable();
    assert_eq!(sorted, [7, 8, 9, 10, 11, 12, 13, 14], "{copies:?}");
}

#[test]
fn load_tile_places_padded_rows_with_odd_lines_swapped() {
    const WIDTH: u32 = 6; // 12 bytes per row: one and a half TMEM words
    const HEIGHT: u32 = 4;
    const LINE: u32 = (WIDTH * 16).div_ceil(64); // 2 TMEM words
    const TMEM_WORD: u32 = 0x40;

    let mut rdp = renderer();
    // Fill all of TMEM with a nonzero pattern first: 64×32 RGBA16 texels at 16
    // TMEM words per row is exactly 4 KiB.
    const FILL_TEX: u32 = TEX + 0x1_0000;
    let pattern: Vec<u8> = (0..64 * 32u32)
        .flat_map(|i| (0x0101u16.wrapping_mul(i as u16 % 251 + 1) | 0x8001).to_be_bytes())
        .collect();
    rdp.rdram()
        .unwrap()
        .write(FILL_TEX as usize, &pattern)
        .unwrap();
    submit(
        &mut rdp,
        &[
            set_texture_image(FORMAT_RGBA, SIZE_16, 64, FILL_TEX),
            set_tile(FORMAT_RGBA, SIZE_16, 16, 0, 1),
            load_tile(1, 0, 0, px(63), px(31)),
            sync_load(),
        ],
    );
    write_texture(&mut rdp, WIDTH, HEIGHT);
    let before = rdp.tmem().unwrap();
    assert!(
        before.iter().all(|&b| b != 0),
        "pattern load must leave no zero TMEM byte"
    );
    submit(
        &mut rdp,
        &[
            set_texture_image(FORMAT_RGBA, SIZE_16, WIDTH, TEX),
            set_tile(FORMAT_RGBA, SIZE_16, LINE, TMEM_WORD, 0),
            load_tile(0, 0, 0, px(WIDTH - 1), px(HEIGHT - 1)),
            sync_full(),
        ],
    );
    let after = rdp.tmem().unwrap();
    assert_eq!(after.len(), TMEM_BYTES);

    let start = (TMEM_WORD * 8) as usize;
    let row_bytes = (LINE * 8) as usize;
    let end = start + row_bytes * HEIGHT as usize;
    let mut mismatches = Vec::new();
    for y in 0..HEIGHT {
        let logical: Vec<u8> = (0..WIDTH).flat_map(|x| texel(x, y).to_be_bytes()).collect();
        for position in 0..row_bytes {
            // Odd lines exchange the two 32-bit halves of every 64-bit TMEM word.
            let source = if y % 2 == 1 { position ^ 4 } else { position };
            let Some(&expected) = logical.get(source) else {
                continue; // padding
            };
            let address = start + y as usize * row_bytes + position;
            if after[address] != expected {
                mismatches.push(format!(
                    "TMEM {address:#05x} (row {y}, byte {position}): {:#04x}, expected {expected:#04x}",
                    after[address]
                ));
            }
        }
    }
    for address in (0..start).chain(end..TMEM_BYTES) {
        if after[address] != before[address] {
            mismatches.push(format!(
                "TMEM {address:#05x} outside the load changed: {:#04x} -> {:#04x}",
                before[address], after[address]
            ));
        }
    }
    assert!(
        mismatches.is_empty(),
        "{} mismatches:\n{}",
        mismatches.len(),
        mismatches[..mismatches.len().min(16)].join("\n")
    );
}

#[test]
fn copy_mode_texture_rectangle_copies_texels_verbatim() {
    const WIDTH: u32 = 8;
    const HEIGHT: u32 = 4;
    const LINE: u32 = (WIDTH * 16).div_ceil(64);
    const X: u32 = 8;
    const Y: u32 = 4;
    const ROWS: u32 = 16;

    let mut rdp = renderer();
    write_texture(&mut rdp, WIDTH, HEIGHT);
    let sentinel: Vec<u8> = std::iter::repeat_n(SENTINEL.to_be_bytes(), (FB_WIDTH * ROWS) as usize)
        .flatten()
        .collect();
    rdp.rdram().unwrap().write(FB as usize, &sentinel).unwrap();

    let rectangle = texture_rectangle(
        0,
        (px(X), px(Y), px(X + WIDTH - 1), px(Y + HEIGHT - 1)),
        (0, 0, 4 << 10, 1 << 10),
    );
    submit_words(
        &mut rdp,
        &[
            &set_color_image(FORMAT_RGBA, SIZE_16, FB_WIDTH, FB),
            &set_scissor(0, 0, px(FB_WIDTH - 1), px(ROWS)),
            &set_other_modes_cycle(CYCLE_COPY),
            &set_texture_image(FORMAT_RGBA, SIZE_16, WIDTH, TEX),
            &set_tile(FORMAT_RGBA, SIZE_16, LINE, 0, 0),
            &load_tile(0, 0, 0, px(WIDTH - 1), px(HEIGHT - 1)),
            &sync_load(),
            &rectangle,
            &sync_full(),
        ],
    );

    let rdram = rdp.rdram().unwrap();
    let mut mismatches = Vec::new();
    for y in 0..ROWS {
        for x in 0..FB_WIDTH {
            let inside = (X..X + WIDTH).contains(&x) && (Y..Y + HEIGHT).contains(&y);
            let expected = if inside {
                texel(x - X, y - Y)
            } else {
                SENTINEL
            };
            let actual = rdram
                .read_u16((FB + (y * FB_WIDTH + x) * 2) as usize)
                .unwrap();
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

/// Replace one 64-bit TMEM word at a time. Each COPY must see both the
/// new texels and those left by earlier loads, including the initial row
/// from a previous pass. Do not read TMEM between these draws.
#[test]
fn copies_in_one_pass_see_each_intermediate_tmem_update() {
    const WIDTH: u32 = 8;
    const ROWS: u32 = 4;
    let mut rdp = renderer();
    write_texture(&mut rdp, WIDTH, ROWS);
    submit(
        &mut rdp,
        &[
            set_texture_image(FORMAT_RGBA, SIZE_16, WIDTH, TEX),
            set_tile(FORMAT_RGBA, SIZE_16, 2, 0, 0),
            load_tile(0, 0, 0, px(WIDTH - 1), 0),
            sync_load(),
        ],
    );
    // Force the initial upload to finish before submitting the four draws.
    let initial = rdp.tmem().unwrap();
    let (before, _) = rdp.render_pass_stats().unwrap();
    submit(
        &mut rdp,
        &[
            set_color_image(FORMAT_RGBA, SIZE_16, FB_WIDTH, FB),
            set_scissor(0, 0, px(FB_WIDTH - 1), px(ROWS)),
            set_other_modes_cycle(CYCLE_COPY),
        ],
    );
    for y in 0..ROWS {
        if y > 0 {
            let word = (y - 1) % 2;
            let source = TEX + 2 * (y * WIDTH + word * 4);
            submit(
                &mut rdp,
                &[
                    sync_pipe(),
                    set_texture_image(FORMAT_RGBA, SIZE_16, 4, source),
                    set_tile(FORMAT_RGBA, SIZE_16, 1, word, 7),
                    load_tile(7, 0, 0, px(3), 0),
                    sync_load(),
                ],
            );
        }
        let rect = texture_rectangle(0, (0, px(y), px(WIDTH - 1), px(y)), (0, 0, 4 << 10, 0));
        rdp.command(&rect).unwrap();
    }
    rdp.command(&sync_full()).unwrap();
    let final_tmem = rdp.tmem().unwrap();
    let (after, _) = rdp.render_pass_stats().unwrap();
    assert_eq!(after - before, 1, "the draws must share a render pass");

    // Source row of each word after zero, one, two and three replacements.
    let rows = [[0, 0], [1, 0], [1, 2], [3, 2]];
    let rdram = rdp.rdram().unwrap();
    for y in 0..ROWS {
        for x in 0..WIDTH {
            let expected = texel(x, rows[y as usize][(x / 4) as usize]);
            let address = FB + (y * FB_WIDTH + x) * 2;
            assert_eq!(
                rdram.read_u16(address as usize).unwrap(),
                expected,
                "({x}, {y})"
            );
            if y == ROWS - 1 {
                let offset = (2 * x) as usize;
                assert_eq!(final_tmem[offset..offset + 2], expected.to_be_bytes());
            }
        }
    }
    assert_eq!(final_tmem[16..], initial[16..]);
}

#[test]
fn standalone_uploads_between_draws_replace_only_the_source_texels() {
    const WIDTH: u32 = 8;
    const ROWS: u32 = 3;
    let mut rdp = Rdp::new_for_host_tile_probe(pinch64_rdp::RDRAM_BASE_BYTES, false).unwrap();
    write_texture(&mut rdp, WIDTH, ROWS);
    let guard = SENTINEL.to_be_bytes().repeat((FB_WIDTH * ROWS) as usize);
    rdp.rdram().unwrap().write(FB as usize, &guard).unwrap();
    submit(
        &mut rdp,
        &[
            set_color_image(FORMAT_RGBA, SIZE_16, FB_WIDTH, FB),
            set_scissor(0, 0, px(FB_WIDTH - 1), px(ROWS)),
            set_other_modes_cycle(CYCLE_COPY),
            set_tile(FORMAT_RGBA, SIZE_16, 2, 0, 0),
        ],
    );

    for y in 0..ROWS {
        let source = TEX + y * WIDTH * 2;
        submit(
            &mut rdp,
            &[
                set_texture_image(FORMAT_RGBA, SIZE_16, WIDTH, source),
                load_tile(0, 0, 0, px(WIDTH - 1), 0),
                sync_load(),
            ],
        );
        // Observe TMEM before drawing to force a separate upload-only pass.
        let tmem = rdp.tmem().unwrap();
        for x in 0..WIDTH {
            let offset = (2 * x) as usize;
            assert_eq!(tmem[offset..offset + 2], texel(x, y).to_be_bytes());
        }
        let rect = texture_rectangle(0, (0, px(y), px(WIDTH - 1), px(y)), (0, 0, 4 << 10, 0));
        submit_words(&mut rdp, &[&rect, &sync_full()]);
    }

    let rdram = rdp.rdram().unwrap();
    for y in 0..ROWS {
        for x in 0..FB_WIDTH {
            let expected = if x < WIDTH { texel(x, y) } else { SENTINEL };
            let address = FB + (y * FB_WIDTH + x) * 2;
            assert_eq!(
                rdram.read_u16(address as usize).unwrap(),
                expected,
                "({x}, {y})"
            );
        }
    }
}

/// Nintendo 64 Programming Manual §13.9 documents that texture loads set the
/// tile bounds. COPY uses texture-image coordinates relative to the tile's
/// origin (§13.3). The empty transfers leave the loaded texels in place.
#[test]
fn empty_texture_loads_set_the_copy_origin_without_changing_tmem() {
    const WIDTH: u32 = 8;
    const HEIGHT: u32 = 4;
    const LINE: u32 = (WIDTH * 16).div_ceil(64);
    const ORIGIN: u32 = 4; // one texel in 10.2 tile coordinates
    const SAMPLE: u16 = 1 << 5; // one texel in 10.5 rectangle coordinates

    let mut rdp = renderer();
    write_texture(&mut rdp, WIDTH, HEIGHT);
    submit(
        &mut rdp,
        &[
            set_color_image(FORMAT_RGBA, SIZE_16, FB_WIDTH, FB),
            set_scissor(0, 0, px(16), px(4)),
            set_other_modes_cycle(CYCLE_COPY),
            set_texture_image(FORMAT_RGBA, SIZE_16, WIDTH, TEX),
            set_tile(FORMAT_RGBA, SIZE_16, LINE, 0, 0),
            load_tile(0, 0, 0, px(WIDTH - 1), px(HEIGHT - 1)),
            sync_load(),
        ],
    );
    let texels = rdp.tmem().unwrap();
    let check_copy = |rdp: &mut Rdp, y, expected_x, expected_y| {
        let rectangle =
            texture_rectangle(0, (0, px(y), px(3), px(y)), (SAMPLE, SAMPLE, 4 << 10, 0));
        submit_words(rdp, &[&rectangle, &sync_full()]);
        let rdram = rdp.rdram().unwrap();
        for x in 0..4 {
            assert_eq!(
                rdram
                    .read_u16((FB + (y * FB_WIDTH + x) * 2) as usize)
                    .unwrap(),
                texel(expected_x + x, expected_y),
                "output row {y}, pixel {x}",
            );
        }
    };
    check_copy(&mut rdp, 0, 1, 1);

    for (index, load) in [
        load_tile(0, ORIGIN, ORIGIN, px(WIDTH - 1), 0), // final row precedes first
        load_tlut(0, ORIGIN, ORIGIN, px(WIDTH - 1), 0), // final row precedes first
        [0x3300_0000 | ORIGIN << 12 | ORIGIN, (ORIGIN - 1) << 12], // LOAD_BLOCK, zero S count
    ]
    .into_iter()
    .enumerate()
    {
        submit(
            &mut rdp,
            &[
                set_tile_size(0, 0, 0, px(WIDTH - 1), px(HEIGHT - 1)),
                load,
                sync_load(),
            ],
        );
        assert_eq!(rdp.tmem().unwrap(), texels, "empty load {load:08x?}");
        check_copy(&mut rdp, index as u32 + 1, 0, 0);
    }
}

#[test]
fn a_split_load_keeps_the_full_tiles_origin() {
    const WIDTH: u32 = 12;
    const FIRST_ROW: u32 = 1;
    const ROWS: u32 = 172;
    const LINE: u32 = (WIDTH * 16).div_ceil(64);
    const SAMPLE_T: u16 = (FIRST_ROW << 5) as u16;

    let source = |x, y| 0x1000_u16 + y as u16 * 32 + x as u16;
    let bytes: Vec<u8> = (0..=ROWS)
        .flat_map(|y| (0..WIDTH).flat_map(move |x| source(x, y).to_be_bytes()))
        .collect();
    let mut rdp = renderer();
    rdp.rdram().unwrap().write(TEX as usize, &bytes).unwrap();
    let rectangle = texture_rectangle(0, (0, 0, px(3), 0), (0, SAMPLE_T, 4 << 10, 0));
    submit_words(
        &mut rdp,
        &[
            &set_color_image(FORMAT_RGBA, SIZE_16, FB_WIDTH, FB),
            &set_scissor(0, 0, px(16), px(4)),
            &set_other_modes_cycle(CYCLE_COPY),
            &set_texture_image(FORMAT_RGBA, SIZE_16, WIDTH, TEX),
            &set_tile(FORMAT_RGBA, SIZE_16, LINE, 0, 0),
            &load_tile(0, 0, px(FIRST_ROW), px(WIDTH - 1), px(ROWS)),
            &sync_load(),
            &rectangle,
            &sync_full(),
        ],
    );
    let rdram = rdp.rdram().unwrap();
    // The 171st loaded row starts at byte 4080 in TMEM. Its last four
    // texels wrap into row 0, where sampling at the load's top T reads them.
    for x in 0..4 {
        assert_eq!(
            rdram.read_u16((FB + x * 2) as usize).unwrap(),
            source(8 + x, FIRST_ROW + 170),
        );
    }
}

/// A 16-bit Load Block of 2048 texels with `dxt` 0 copies 4 KiB of RDRAM into
/// TMEM unchanged: `t` never advances, so no line has its words swapped
/// (angrylion-rdp-plus `rdp_load_block`; Commands rev. 5947 for the fields).
/// The host relies on this to give a rebuilt renderer the machine's TMEM.
#[test]
fn a_16_bit_load_block_without_dxt_copies_rdram_to_tmem_unchanged() {
    let mut rdp = renderer();
    let mut state = 0x1234_5678u32;
    let pattern: Vec<u8> = (0..TMEM_BYTES)
        .map(|_| {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (state >> 24) as u8
        })
        .collect();
    rdp.rdram().unwrap().write(TEX as usize, &pattern).unwrap();
    submit(
        &mut rdp,
        &[
            set_texture_image(FORMAT_RGBA, SIZE_16, 1, TEX),
            set_tile(FORMAT_RGBA, SIZE_16, 0, 0, 5),
            [0x3300_0000, 5 << 24 | 0x7ff << 12], // LOAD_BLOCK tile 5, texels 0..=2047, dxt 0
            sync_load(),
        ],
    );
    assert_eq!(rdp.tmem().unwrap(), pattern);
}

#[test]
fn guarded_block_host_copy_matches_vulkan_and_preserves_other_tmem() {
    use pinch64_rdp::{RDRAM_BASE_BYTES, Rdp};

    const BLOCK: u32 = TEX + 0x1000;
    const OUTSIDE: u8 = 0xa5;
    const SOURCE: [u8; 16] = [
        0x10, 0x20, 0x30, 0x40, 0x50, 0x60, 0x70, 0x80, 0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77,
        0x88,
    ];
    const SWAPPED: [u8; 16] = [
        0x10, 0x20, 0x30, 0x40, 0x50, 0x60, 0x70, 0x80, 0x55, 0x66, 0x77, 0x88, 0x11, 0x22, 0x33,
        0x44,
    ];
    const SHIFTED_SWAPPED: [u8; 16] = [
        0x30, 0x40, 0x50, 0x60, 0x70, 0x80, 0x11, 0x22, 0x77, 0x88, 0x91, 0x92, 0x33, 0x44, 0x55,
        0x66,
    ];

    for enabled in [false, true] {
        let mut rdp = Rdp::new_for_host_block_probe(RDRAM_BASE_BYTES, enabled).unwrap();
        let (capable, copied) = rdp.host_block_probe_stats().unwrap();
        if enabled && std::env::var_os("PINCH64_RDP_HOST_BLOCK_TEST_REQUIRE_CAPABLE").is_some() {
            assert!(capable, "this device is expected to exercise the host copy");
        }
        assert!(!capable || (enabled && rdp.device().rdram_imported));
        assert_eq!(copied, 0);

        let mut expected = vec![OUTSIDE; TMEM_BYTES];
        {
            let mut rdram = rdp.rdram().unwrap();
            rdram.write(TEX as usize, &expected).unwrap();
            rdram.write(BLOCK as usize, &SOURCE).unwrap();
            rdram
                .write(BLOCK as usize + SOURCE.len(), &[0x91, 0x92])
                .unwrap();
        }
        // A full zero-DXT load supplies nonzero untouched bytes and retires
        // the first real GPU fence. It normalizes to Tile and stays on Vulkan.
        submit(
            &mut rdp,
            &[
                set_texture_image(FORMAT_RGBA, SIZE_16, 1, TEX),
                set_tile(FORMAT_RGBA, SIZE_16, 0, 0, 0),
                [0x3300_0000, 0x007f_f000],
                sync_load(),
            ],
        );
        assert_eq!(rdp.tmem().unwrap(), expected);
        assert_eq!(rdp.host_block_probe_stats().unwrap().1, 0);

        let load_eight = |rdp: &mut Rdp, source, tmem_word| {
            submit(
                rdp,
                &[
                    set_texture_image(FORMAT_RGBA, SIZE_16, 4, source),
                    set_tile(FORMAT_RGBA, SIZE_16, 0, tmem_word, 0),
                    [0x3300_0000, 0x0000_7800],
                    sync_load(),
                ],
            );
            rdp.flush_commands().unwrap();
        };
        // DXT 2048 swaps the second 64-bit word's two 32-bit halves.
        load_eight(&mut rdp, BLOCK, 4);
        expected[32..48].copy_from_slice(&SWAPPED);
        assert_eq!(rdp.tmem().unwrap(), expected);
        let copied = u64::from(capable);
        assert_eq!(rdp.host_block_probe_stats().unwrap().1, copied);

        // The same normalized Block at a halfword offset must use Vulkan.
        load_eight(&mut rdp, BLOCK + 2, 8);
        expected[64..80].copy_from_slice(&SHIFTED_SWAPPED);
        assert_eq!(rdp.tmem().unwrap(), expected);
        assert_eq!(rdp.host_block_probe_stats().unwrap().1, copied);

        // Scanout ends the retirement proof even when the next load qualifies.
        rdp.scanout().unwrap();
        load_eight(&mut rdp, BLOCK, 12);
        expected[96..112].copy_from_slice(&SWAPPED);
        assert_eq!(rdp.tmem().unwrap(), expected);
        assert_eq!(rdp.host_block_probe_stats().unwrap().1, copied);

        // Retiring that ordinary load reopens the path for a fresh Block.
        load_eight(&mut rdp, BLOCK, 16);
        expected[128..144].copy_from_slice(&SWAPPED);
        assert_eq!(rdp.tmem().unwrap(), expected);
        assert_eq!(rdp.host_block_probe_stats().unwrap().1, 2 * copied);

        // Restoring continuation closes the previous retirement interval too.
        rdp.set_continuation(rdp.continuation().unwrap()).unwrap();
        load_eight(&mut rdp, BLOCK, 20);
        expected[160..176].copy_from_slice(&SWAPPED);
        assert_eq!(rdp.tmem().unwrap(), expected);
        assert_eq!(rdp.host_block_probe_stats().unwrap().1, 2 * copied);
    }
}

#[test]
fn guarded_host_tile_copies_overlapping_source_rows_into_packed_tmem() {
    use pinch64_rdp::RDRAM_BASE_BYTES;

    const SOURCE: u32 = TEX + 0x1000;
    const OUTSIDE: u8 = 0x9c;
    const PIXELS: [u8; 40] = [
        0x10, 0x11, 0x12, 0x13, 0x14, 0x15, 0x16, 0x17, // qword A
        0x20, 0x21, 0x22, 0x23, 0x24, 0x25, 0x26, 0x27, // qword B
        0x30, 0x31, 0x32, 0x33, 0x34, 0x35, 0x36, 0x37, // qword C
        0x40, 0x41, 0x42, 0x43, 0x44, 0x45, 0x46, 0x47, // qword D
        0x50, 0x51, 0x52, 0x53, 0x54, 0x55, 0x56, 0x57, // extra for the unaligned case
    ];
    // The image pitch is four 16-bit texels and the load requests eight per
    // row. The six sequential TMEM qwords are A, B, swapped B, swapped C, C, D.
    const PACKED: [u8; 48] = [
        0x10, 0x11, 0x12, 0x13, 0x14, 0x15, 0x16, 0x17, 0x20, 0x21, 0x22, 0x23, 0x24, 0x25, 0x26,
        0x27, 0x24, 0x25, 0x26, 0x27, 0x20, 0x21, 0x22, 0x23, 0x34, 0x35, 0x36, 0x37, 0x30, 0x31,
        0x32, 0x33, 0x30, 0x31, 0x32, 0x33, 0x34, 0x35, 0x36, 0x37, 0x40, 0x41, 0x42, 0x43, 0x44,
        0x45, 0x46, 0x47,
    ];
    const SHIFTED: [u8; 48] = [
        0x12, 0x13, 0x14, 0x15, 0x16, 0x17, 0x20, 0x21, 0x22, 0x23, 0x24, 0x25, 0x26, 0x27, 0x30,
        0x31, 0x26, 0x27, 0x30, 0x31, 0x22, 0x23, 0x24, 0x25, 0x36, 0x37, 0x40, 0x41, 0x32, 0x33,
        0x34, 0x35, 0x32, 0x33, 0x34, 0x35, 0x36, 0x37, 0x40, 0x41, 0x42, 0x43, 0x44, 0x45, 0x46,
        0x47, 0x50, 0x51,
    ];

    for enabled in [false, true] {
        let mut rdp = Rdp::new_for_host_tile_probe(RDRAM_BASE_BYTES, enabled).unwrap();
        eprintln!("paraLLEl-RDP device: {}", rdp.device());
        let (capable, copied) = rdp.host_tile_probe_stats().unwrap();
        if enabled && std::env::var_os("PINCH64_RDP_HOST_TILE_TEST_REQUIRE_CAPABLE").is_some() {
            assert!(
                capable,
                "expected to exercise a host Tile copy on this device"
            );
        }
        if std::env::var_os("PINCH64_RDP_HOST_TILE_TEST_REQUIRE_MIRROR").is_some() {
            assert!(
                !rdp.device().rdram_imported,
                "expected actual mirrored RDRAM"
            );
            assert!(!capable);
        }
        assert!(!capable || (enabled && rdp.device().rdram_imported));
        assert_eq!(copied, 0);
        let (block_capable, block_copied) = rdp.host_block_probe_stats().unwrap();
        assert_eq!(block_copied, 0);

        let mut expected = vec![OUTSIDE; TMEM_BYTES];
        {
            let mut rdram = rdp.rdram().unwrap();
            rdram.write(TEX as usize, &expected).unwrap();
            rdram.write(SOURCE as usize, &PIXELS).unwrap();
        }
        // This load normalizes to a one-row Tile. It fills the sentinel and
        // supplies a successful, tracked Vulkan fence before the intended copy.
        submit(
            &mut rdp,
            &[
                set_texture_image(FORMAT_RGBA, SIZE_16, 1, TEX),
                set_tile(FORMAT_RGBA, SIZE_16, 0, 0, 0),
                [0x3300_0000, 0x007f_f000],
                sync_load(),
            ],
        );
        assert_eq!(rdp.tmem().unwrap(), expected);
        assert_eq!(rdp.host_tile_probe_stats().unwrap().1, 0);

        let load_rows = |rdp: &mut Rdp, source, line, offset: usize| {
            submit(
                rdp,
                &[
                    set_texture_image(FORMAT_RGBA, SIZE_16, 4, source),
                    set_tile(FORMAT_RGBA, SIZE_16, line, (offset / 8) as u32, 0),
                    load_tile(0, 0, 0, px(7), px(2)),
                    sync_load(),
                ],
            );
            rdp.flush_commands().unwrap();
        };

        load_rows(&mut rdp, SOURCE, 2, 32);
        expected[32..80].copy_from_slice(&PACKED);
        assert_eq!(rdp.tmem().unwrap(), expected);
        let copied = u64::from(capable);
        assert_eq!(rdp.host_tile_probe_stats().unwrap().1, copied);

        load_rows(&mut rdp, SOURCE + 2, 2, 96);
        expected[96..144].copy_from_slice(&SHIFTED);
        assert_eq!(rdp.tmem().unwrap(), expected);
        assert_eq!(rdp.host_tile_probe_stats().unwrap().1, copied);

        // Wider destination pitch leaves the two full interior guard qwords
        // untouched and must retain the GPU path.
        load_rows(&mut rdp, SOURCE, 3, 160);
        expected[160..176].copy_from_slice(&PACKED[..16]);
        expected[184..200].copy_from_slice(&PACKED[16..32]);
        expected[208..224].copy_from_slice(&PACKED[32..]);
        assert_eq!(rdp.tmem().unwrap(), expected);
        assert_eq!(rdp.host_tile_probe_stats().unwrap().1, copied);

        rdp.scanout().unwrap();
        load_rows(&mut rdp, SOURCE, 2, 240);
        expected[240..288].copy_from_slice(&PACKED);
        assert_eq!(rdp.tmem().unwrap(), expected);
        assert_eq!(rdp.host_tile_probe_stats().unwrap().1, copied);

        load_rows(&mut rdp, SOURCE, 2, 304);
        expected[304..352].copy_from_slice(&PACKED);
        assert_eq!(rdp.tmem().unwrap(), expected);
        assert_eq!(rdp.host_tile_probe_stats().unwrap().1, 2 * copied);

        // The existing counted Block stays selected in both Tile arms, even
        // after a successful host-only Tile completion in the same epoch.
        submit(
            &mut rdp,
            &[
                set_texture_image(FORMAT_RGBA, SIZE_16, 4, SOURCE),
                set_tile(FORMAT_RGBA, SIZE_16, 0, 48, 0),
                [0x3300_0000, 0x0000_7800],
                sync_load(),
            ],
        );
        expected[384..392].copy_from_slice(&PACKED[..8]);
        expected[392..400].copy_from_slice(&PACKED[16..24]);
        assert_eq!(rdp.tmem().unwrap(), expected);
        assert_eq!(
            rdp.host_block_probe_stats().unwrap().1,
            u64::from(block_capable)
        );
        assert_eq!(rdp.host_tile_probe_stats().unwrap().1, 2 * copied);

        rdp.set_continuation(rdp.continuation().unwrap()).unwrap();
        load_rows(&mut rdp, SOURCE, 2, 416);
        expected[416..464].copy_from_slice(&PACKED);
        assert_eq!(rdp.tmem().unwrap(), expected);
        assert_eq!(rdp.host_tile_probe_stats().unwrap().1, 2 * copied);
    }
}
