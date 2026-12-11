// SPDX-License-Identifier: GPL-3.0-or-later

//! The signed edge start in the Fill Triangle command can lie left of the
//! entire scissor. The edges must still walk into it at the encoded X step per
//! scanline. See [N64brew, Reality Display Processor/Commands rev. 5947] for the
//! command's signed edge fields.
//!
//! [N64brew, Reality Display Processor/Commands rev. 5947]:
//! https://n64brew.dev/wiki/Reality_Display_Processor/Commands?oldid=5947

mod common;

use common::*;

const FB: u32 = 0x0010_0000;
const WIDTH: u32 = 320;
const HEIGHT: u32 = 240;
const STRIPS: i32 = 48;
const X_LEFT: i32 = -14;
const X_RIGHT: i32 = -4;
const BACKGROUND: u16 = rgb5(1, 1, 1);
const PRIMITIVE_COLOR: u32 = 0xffc0_40ff;
const FOREGROUND: u16 = rgb5(31, 24, 8);

fn draw_strips(flush_each: bool) -> Vec<u16> {
    let mut rdp = renderer();
    let mut bytes: Vec<_> =
        std::iter::repeat_n((BACKGROUND | 1).to_be_bytes(), (WIDTH * HEIGHT) as usize)
            .flatten()
            .collect();
    rdp.rdram().unwrap().write(FB as usize, &bytes).unwrap();
    submit(
        &mut rdp,
        &[
            set_color_image(FORMAT_RGBA, SIZE_16, WIDTH, FB),
            set_scissor(0, 0, px(WIDTH), px(HEIGHT)),
            one_cycle(0),
            combine_primitive(),
            set_primitive_color(PRIMITIVE_COLOR),
        ],
    );
    for step in 1..=STRIPS {
        // Both edges advance by step/32 pixels each scanline. The major edge
        // is on the right and M=L, so each strip has constant width.
        let left = (X_LEFT << 16) as u32;
        let right = (X_RIGHT << 16) as u32;
        let dx = (step as u32) << 11;
        let command = [0x0800_0000 | px(HEIGHT), 0, left, dx, right, dx, left, dx];
        submit_words(&mut rdp, &[&command]);
        if flush_each {
            submit(&mut rdp, &[sync_full()]);
        }
    }
    submit(&mut rdp, &[sync_full()]);
    rdp.rdram().unwrap().read(FB as usize, &mut bytes).unwrap();
    bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&pixel| u16::from_be_bytes(pixel) & !1)
        .collect()
}

#[test]
fn negative_start_x_preserves_opaque_strips_in_one_pass() {
    // A fan of narrow strips stresses a pass that bins each strip across the
    // full width. Separating opaque draws with Sync Full cannot change their
    // final RGB. Check the whole image and compare interiors and exteriors to
    // the geometry so matching empty or incorrectly clipped images fail.
    let serial = draw_strips(true);
    let batched = draw_strips(false);
    let mut differing_pixels = 0;
    let mut lost_serial_pixels = 0;
    let mut lost_batched_pixels = 0;
    let mut interior_pixels = 0;
    let mut exterior_pixels = 0;
    for (index, (&a, &b)) in serial.iter().zip(&batched).enumerate() {
        let x = (index % WIDTH as usize) as i32;
        let y = (index / WIDTH as usize) as i32;
        differing_pixels += usize::from(a != b);

        // Compare in units of 1/32 pixel. Bound the whole pixel square with
        // a margin of one pixel to stay clear of subpixel coverage rules.
        let inside = y >= 1
            && y + 2 <= HEIGHT as i32
            && (1..=STRIPS).any(|step| {
                (x - 1) * 32 >= X_LEFT * 32 + (y + 2) * step
                    && (x + 2) * 32 <= X_RIGHT * 32 + (y - 1) * step
            });
        let outside = (1..=STRIPS).all(|step| {
            (x + 2) * 32 <= X_LEFT * 32 + (y - 1) * step
                || (x - 1) * 32 >= X_RIGHT * 32 + (y + 2) * step
        });
        if inside {
            interior_pixels += 1;
            lost_serial_pixels += usize::from(a != FOREGROUND);
            lost_batched_pixels += usize::from(b != FOREGROUND);
        } else if outside {
            exterior_pixels += 1;
            assert_eq!(a, BACKGROUND, "outside the strips at ({x}, {y})");
        }
    }
    assert!(interior_pixels > 0 && exterior_pixels > 0);
    assert_eq!(lost_serial_pixels, 0, "opaque interiors in separate passes");
    assert_eq!(
        (lost_batched_pixels, differing_pixels),
        (0, 0),
        "lost opaque interiors, changed RGB pixels",
    );
}
