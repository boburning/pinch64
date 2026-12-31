// SPDX-License-Identifier: GPL-3.0-or-later

//! Mirrored RDRAM uploads only what the host stored.
//!
//! `PARALLEL_RDP_ALLOW_EXTERNAL_HOST=0` selects mirrored RDRAM; CI runs both
//! modes. Expected bytes come from a plain array that the test fills itself.
//! Imported RDRAM must give the same bytes and never uploads.

mod common;

use common::*;
use pinch64_rdp::{Rdp, TMEM_BYTES};

const BASE: u32 = 0x0010_0000;
const WIDTH: u32 = 32;
const PAGE: u32 = 0x400;

fn store(rdp: &mut Rdp, address: u32, bytes: &[u8]) {
    let mut rdram = rdp.rdram().unwrap();
    rdram.write(address as usize, bytes).unwrap();
    rdram.finish().unwrap();
}

fn load(rdp: &mut Rdp, address: u32, len: usize) -> Vec<u8> {
    let mut bytes = vec![0; len];
    let rdram = rdp.rdram().unwrap();
    rdram.read(address as usize, &mut bytes).unwrap();
    rdram.finish().unwrap();
    bytes
}

/// Fill pixels `x.0..=x.1` of rows `y.0..=y.1` in a 32-pixel RGBA16 image.
fn fill(image: u32, x: (u32, u32), y: (u32, u32), color: u16) -> [[u32; 2]; 6] {
    [
        set_color_image(FORMAT_RGBA, SIZE_16, WIDTH, image),
        set_scissor(0, 0, px(WIDTH), px(16)),
        set_other_modes_cycle(3),
        set_fill_color(u32::from(color) << 16 | u32::from(color)),
        fill_rectangle(px(x.0), px(y.0), px(x.1), px(y.1)),
        sync_pipe(),
    ]
}

#[test]
fn unchanged_pages_are_not_uploaded_again() {
    let mut rdp = renderer();
    let mirrored = !rdp.device().rdram_imported;
    // One 1 KiB page, 16 rows of 64 bytes.
    store(&mut rdp, BASE, &[0x11; PAGE as usize]);
    submit(&mut rdp, &fill(BASE, (0, 3), (0, 0), 0xf801));
    let mut expected = vec![0x11; PAGE as usize];
    expected[..8].copy_from_slice(&[0xf8, 1].repeat(4));
    assert_eq!(load(&mut rdp, BASE, expected.len()), expected);

    // The page now holds the renderer's own pixels. Neither they nor passes
    // that are still pending need an upload.
    let uploaded = rdp.mirror_uploads().unwrap();
    assert_eq!(uploaded > 0, mirrored);
    for row in 1..4 {
        submit(&mut rdp, &fill(BASE, (0, 3), (row, row), 0x07c1));
        rdp.flush_commands().unwrap();
        expected[64 * row as usize..][..8].copy_from_slice(&[7, 0xc1].repeat(4));
    }
    assert_eq!(load(&mut rdp, BASE, expected.len()), expected);
    assert_eq!(rdp.mirror_uploads().unwrap(), uploaded);

    // A store over drawn and undrawn bytes sends its page once, and later
    // drawing in that page keeps it.
    store(&mut rdp, BASE + 4, &[0x22; 8]);
    expected[4..12].fill(0x22);
    submit(&mut rdp, &fill(BASE, (0, 3), (5, 5), 0x003f));
    submit(&mut rdp, &fill(BASE, (0, 3), (6, 6), 0x003f));
    expected[5 * 64..][..8].copy_from_slice(&[0, 0x3f].repeat(4));
    expected[6 * 64..][..8].copy_from_slice(&[0, 0x3f].repeat(4));
    assert_eq!(load(&mut rdp, BASE, expected.len()), expected);
    assert_eq!(
        rdp.mirror_uploads().unwrap(),
        uploaded + u64::from(mirrored)
    );

    // A store that ends in the next page marks both. That page is uploaded
    // first, because every page counts as stored at the start.
    submit(&mut rdp, &fill(BASE + PAGE, (31, 31), (15, 15), 1));
    rdp.tmem().unwrap();
    store(&mut rdp, BASE + PAGE - 1, &[0x33, 0x44]);
    submit(
        &mut rdp,
        &[
            set_texture_image(FORMAT_RGBA, SIZE_16, 4, BASE + PAGE - 4),
            set_tile(FORMAT_RGBA, SIZE_16, 1, 0, 0),
            load_tile(0, 0, 0, px(3), 0),
            sync_load(),
        ],
    );
    let tmem = rdp.tmem().unwrap();
    assert_eq!(tmem[..8], [0x11, 0x11, 0x11, 0x33, 0x44, 0, 0, 0]);
}

#[test]
fn random_stores_draws_and_loads_match_a_plain_array() {
    const BYTES: u32 = 0x4000;
    let mut state = 0x9e37_79b9_7f4a_7c15u64;
    let mut below = move |limit: u32| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state >> 20) as u32 % limit
    };
    let mut rdp = renderer();
    let mut expected = vec![0; BYTES as usize];
    store(&mut rdp, BASE, &expected);
    for step in 0..3000 {
        match below(8) {
            0..4 => {
                let image = below((BYTES - PAGE) / 8 + 1) * 8;
                let (left, top) = (below(WIDTH), below(16));
                let x = (left, left + below(WIDTH - left));
                let y = (top, top + below(16 - top));
                let color = below(0x1_0000) as u16;
                submit(&mut rdp, &fill(BASE + image, x, y, color));
                for row in y.0..=y.1 {
                    for column in x.0..=x.1 {
                        let at = (image + 2 * (row * WIDTH + column)) as usize;
                        expected[at..at + 2].copy_from_slice(&color.to_be_bytes());
                    }
                }
            }
            4 => rdp.flush_commands().unwrap(),
            5 => {
                let len = 1 + below(40);
                let at = below(BYTES - len) as usize;
                let bytes: Vec<u8> = (0..len).map(|_| below(256) as u8).collect();
                store(&mut rdp, BASE + at as u32, &bytes);
                expected[at..at + bytes.len()].copy_from_slice(&bytes);
            }
            6 => {
                // All of TMEM, from a doubleword. As in games, another color
                // image ends the pass that drew the source.
                let at = below((BYTES - TMEM_BYTES as u32) / 8 + 1) * 8;
                submit(
                    &mut rdp,
                    &[
                        set_color_image(FORMAT_RGBA, SIZE_16, WIDTH, BASE - PAGE),
                        set_texture_image(FORMAT_RGBA, SIZE_16, 1, BASE + at),
                        set_tile(FORMAT_RGBA, SIZE_16, 0, 0, 0),
                        [0x3300_0000, 0x007f_f000],
                        sync_load(),
                    ],
                );
                let source = &expected[at as usize..][..TMEM_BYTES];
                assert!(rdp.tmem().unwrap() == source, "step {step}: texture");
            }
            _ => {
                let actual = load(&mut rdp, BASE, expected.len());
                assert!(actual == expected, "step {step}: RDRAM");
            }
        }
    }
}
