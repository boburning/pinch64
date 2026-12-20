// SPDX-License-Identifier: GPL-3.0-or-later

use pinch64_player::Frame;
use slint::{Rgba8Pixel, SharedPixelBuffer};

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

#[cfg(test)]
mod tests {
    use super::*;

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
