// SPDX-License-Identifier: GPL-3.0-or-later

use pinch64_player::Frame;
use slint::{Image, Rgba8Pixel, SharedPixelBuffer};
use std::f64::consts::TAU;

use crate::TelevisionLines;

/// Scanout is tightly packed RGBA8. The player displays an opaque 4:3
/// picture, even if the VI delivered only one field or zeroed alpha.
pub fn convert(frame: Frame) -> Option<SharedPixelBuffer<Rgba8Pixel>> {
    let Frame {
        width,
        height,
        pixels,
    } = frame;
    let stride = (width as usize).checked_mul(4)?;
    let size = stride.checked_mul(height as usize)?;
    if size == 0 || size > isize::MAX as usize || size != size_of_val(pixels.as_slice()) {
        return None;
    }
    let mut buffer = SharedPixelBuffer::<Rgba8Pixel>::new(width, height);
    for (dst, [r, g, b, _]) in buffer.make_mut_slice().iter_mut().zip(pixels) {
        *dst = Rgba8Pixel::new(r, g, b, 255);
    }
    Some(buffer)
}

/// The dark gaps between the lines of a television picture, to draw over a
/// picture of `lines` lines that is `height` screen pixels tall. One column
/// serves the whole width. Empty if a line gets fewer than two pixels, where
/// gaps would only show as wide bands.
pub fn line_gaps(height: i32, lines: i32, strength: TelevisionLines) -> Image {
    let darkness = match strength {
        TelevisionLines::Off => return Image::default(),
        TelevisionLines::Light => 0.3,
        TelevisionLines::Strong => 0.6,
    };
    if lines <= 0 || height / 2 < lines || height > 16_384 {
        return Image::default();
    }
    let mut gaps = SharedPixelBuffer::<Rgba8Pixel>::new(1, height as u32);
    // The darkness follows a cosine that peaks between two lines. Each pixel
    // takes its average, so lines that aren't whole pixels tall stay even.
    let step = f64::from(lines) / f64::from(height);
    let integral = |pixel: usize| (TAU * step * pixel as f64).sin() / (TAU * step);
    for (at, pixel) in gaps.make_mut_slice().iter_mut().enumerate() {
        let gap = (1. + integral(at + 1) - integral(at)) / 2.;
        pixel.a = (255. * darkness * gap).round() as u8;
    }
    Image::from_rgba8(gaps)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn line_gaps_are_dark_between_the_lines_and_even_at_any_height() {
        use TelevisionLines::{Light, Off, Strong};
        let gaps = |height, lines, strength| -> Vec<u8> {
            let Some(column) = line_gaps(height, lines, strength).to_rgba8() else {
                return Vec::new();
            };
            assert_eq!((column.width(), column.height()), (1, height as u32));
            let black = |pixel: &Rgba8Pixel| (pixel.r, pixel.g, pixel.b) == (0, 0, 0);
            assert!(column.as_slice().iter().all(black));
            column.as_slice().iter().map(|pixel| pixel.a).collect()
        };
        // Four pixels for each line: the middle two stay brighter.
        let strong = gaps(960, 240, Strong);
        assert!(strong.chunks(4).all(|line| line == &strong[..4]));
        assert!(strong[0] == strong[3] && strong[1] == strong[2]);
        assert!(strong[0] > 120 && strong[1] < 40, "{:?}", &strong[..4]);
        let light = gaps(960, 240, Light);
        assert!(light[0] > light[1] && light[0] < strong[0]);
        // Any height darkens every stretch of ten lines by the same amount.
        for (height, lines) in [(480, 240), (690, 240), (1080, 220), (2160, 288)] {
            let gaps = gaps(height, lines, Strong);
            let part = height as usize * 10 / lines as usize;
            for part in gaps.chunks_exact(part) {
                let sum: u32 = part.iter().map(|&a| u32::from(a)).sum();
                let mean = f64::from(sum) / part.len() as f64;
                assert!((mean - 76.5).abs() < 4., "{height} {lines} {mean}");
            }
        }
        for (height, lines, strength) in [
            (960, 240, Off),
            (479, 240, Strong),
            (0, 0, Strong),
            (0, 240, Strong),
            (960, 0, Strong),
            (-960, 240, Strong),
            (i32::MAX, 240, Strong),
        ] {
            assert!(gaps(height, lines, strength).is_empty(), "{height} {lines}");
        }
    }

    #[test]
    fn colors_and_rows_are_preserved_and_guest_alpha_does_not_mask_the_picture() {
        let frame = Frame {
            width: 2,
            height: 2,
            pixels: vec![
                [254, 0, 7, 0],
                [0, 128, 6, 1],
                [1, 2, 255, 128],
                [0, 0, 0, 255],
            ],
        };
        let image = convert(frame).unwrap();
        assert_eq!(
            image.as_bytes(),
            [254, 0, 7, 255, 0, 128, 6, 255, 1, 2, 255, 255, 0, 0, 0, 255]
        );
    }

    #[test]
    fn rejects_malformed_geometry_before_allocating() {
        for (width, height, len) in [
            (0, 1, 0),
            (1, 0, 0),
            (1, 1, 2),
            (2, 1, 1),
            (u32::MAX, u32::MAX, 1),
        ] {
            assert!(
                convert(Frame {
                    width,
                    height,
                    pixels: vec![[0; 4]; len]
                })
                .is_none()
            );
        }
    }
}
