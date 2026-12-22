// SPDX-License-Identifier: GPL-3.0-or-later

use std::path::Path;

use image::{ImageBuffer, Rgba, imageops};
use slint::{Image, SharedPixelBuffer};

use crate::AppWindow;

pub(crate) fn connect(ui: &AppWindow, brand: Option<&Path>) {
    // Install before the first Home render. Changing the callback alone
    // doesn't invalidate an already evaluated image binding.
    ui.on_fit_mascot(fit_mascot);
    if let Some(dir) = brand {
        // A partial or unreadable preview keeps the bundled defaults.
        let image = |name: &str| Image::load_from_path(&dir.join(name));
        if let Ok(icon) = image("icons/pinch64-256.png") {
            ui.set_app_icon(icon);
        }
        if let Ok(mark) = image("wordmarks/pinch64-flat.svg") {
            ui.set_light_wordmark(mark);
        }
        if let Ok(mark) = image("wordmarks/pinch64-flat-dark.svg") {
            ui.set_dark_wordmark(mark);
        }
        if let Ok(mascot) = image("illustrations/mascot-384.png") {
            ui.set_mascot(mascot);
        }
    }
}

// Slint's software renderer samples a single texel per output pixel. Filter
// the illustration in physical pixels, with alpha premultiplied to keep
// transparent pixels from tinting the edges on light or dark backgrounds.
fn fit_mascot(original: Image, width: i32) -> Image {
    let size = original.size();
    // Keep the work bounded to twice the production width. Let Slint fit
    // other preview shapes and extreme scales as it does for the wordmark.
    if !(1..=768).contains(&width) || size.width != 384 || size.height != 480 || width == 384 {
        return original;
    }
    let Some(pixels) = original.to_rgba8_premultiplied() else {
        return original;
    };
    let Some(src) =
        ImageBuffer::<Rgba<u8>, _>::from_raw(size.width, size.height, pixels.as_bytes())
    else {
        return original;
    };
    let width = width as u32;
    let height = (width * 5 + 2) / 4;
    let dst = imageops::resize(&src, width, height, imageops::FilterType::Triangle);
    Image::from_rgba8_premultiplied(SharedPixelBuffer::clone_from_slice(
        dst.as_raw(),
        width,
        height,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transparent_colors_do_not_bleed_into_the_mascot() {
        // Alternating opaque red and transparent blue should become
        // half-opaque red in the interior at half size.
        let stripes = [255u8, 0, 0, 255, 0, 0, 255, 0].repeat(192 * 480);
        let original = Image::from_rgba8(SharedPixelBuffer::clone_from_slice(&stripes, 384, 480));
        let half = fit_mascot(original.clone(), 192)
            .to_rgba8_premultiplied()
            .unwrap();
        assert_eq!((half.width(), half.height()), (192, 240));
        let pixel = half.as_slice()[120 * 192 + 96];
        assert_eq!((pixel.g, pixel.b), (0, 0));
        assert_eq!(pixel.r, pixel.a);
        assert!((127..=128).contains(&pixel.a));
        for width in [0, 384, 10000] {
            assert_eq!(fit_mascot(original.clone(), width), original);
        }
    }
}
