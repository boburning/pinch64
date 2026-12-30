// SPDX-License-Identifier: GPL-3.0-or-later

use super::{Reason, require, ui::Bounds};
use anyhow::{Context, Result};
use moxcms::{ColorProfile, Layout, TransformOptions};
use std::io::Cursor;

type Samples = [[u8; 3]; 4];
const EXPECTED: Samples = [[0, 0, 0], [255, 0, 0], [0, 255, 0], [0, 0, 255]];

pub fn matches(colors: Samples) -> bool {
    colors
        .into_iter()
        .flatten()
        .zip(EXPECTED.into_iter().flatten())
        .all(|(a, b)| a.abs_diff(b) <= 4)
}

pub fn sample(data: &[u8], surface: Bounds) -> Result<Samples> {
    let mut decoder = png::Decoder::new(Cursor::new(data));
    decoder.set_transformations(png::Transformations::EXPAND);
    let mut frame = decoder.read_info().map_err(|_| Reason("invalid PNG"))?;
    let size = frame
        .output_buffer_size()
        .filter(|&n| n <= 128 * 1024 * 1024)
        .context(Reason("unsupported screenshot size"))?;
    let mut bytes = vec![0; size];
    let desc = frame
        .next_frame(&mut bytes)
        .map_err(|_| Reason("invalid screenshot"))?;
    frame.finish()?;
    let [x, y, right, bottom] = surface;
    require(
        x < right && y < bottom && right <= desc.width && bottom <= desc.height,
        "screen changed during capture",
    )?;
    require(
        desc.bit_depth == png::BitDepth::Eight
            && matches!(desc.color_type, png::ColorType::Rgb | png::ColorType::Rgba),
        "unsupported color layout",
    )?;
    let scale = (f64::from(right - x) / 4.).min(f64::from(bottom - y) / 3.);
    let (cx, cy) = (f64::from(x + right) / 2., f64::from(y + bottom) / 2.);
    let mut colors = [[0; 3]; 4];
    for (i, pixel) in colors.iter_mut().enumerate() {
        let u = (cx + if i % 2 == 0 { -scale } else { scale }) as usize;
        let v = (cy + if i < 2 { -0.75 * scale } else { 0.75 * scale }) as usize;
        let start = v * desc.line_size + u * desc.color_type.samples();
        pixel.copy_from_slice(&bytes[start..start + 3]);
    }
    if let Some(icc) = frame.info().icc_profile.as_deref() {
        let profile =
            ColorProfile::new_from_slice(icc).map_err(|_| Reason("unsupported ICC profile"))?;
        let convert = profile
            .create_transform_8bit(
                Layout::Rgb,
                &ColorProfile::new_srgb(),
                Layout::Rgb,
                TransformOptions::default(),
            )
            .map_err(|_| Reason("unsupported color transform"))?;
        let mut converted = [[0; 3]; 4];
        convert
            .transform(colors.as_flattened(), converted.as_flattened_mut())
            .map_err(|_| Reason("color conversion failed"))?;
        return Ok(converted);
    }
    Ok(colors)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn embedded_srgb_and_neutral_quadrants_with_letterboxing() -> Result<()> {
        for (w, h) in [(200, 160), (96, 200), (224, 96)] {
            for profile in [
                None,
                Some(ColorProfile::new_srgb().encode().unwrap()),
                Some(vec![0; 256]),
            ] {
                let mut data = Vec::new();
                let mut info = png::Info::with_size(w, h + 50);
                info.color_type = png::ColorType::Rgb;
                info.icc_profile = profile.as_deref().map(Into::into);
                let mut pixels = Vec::new();
                for v in 0..(h + 50) {
                    for u in 0..w {
                        let inside = v >= 25
                            && v < h + 25
                            && u32::abs_diff(u, w / 2) < (h * 2 / 3)
                            && u32::abs_diff(v, h / 2 + 25) < (w * 3 / 8);
                        let index = usize::from(u >= w / 2) + 2 * usize::from(v >= h / 2 + 25);
                        pixels.extend(if inside { EXPECTED[index] } else { [255; 3] });
                    }
                }
                png::Encoder::with_info(&mut data, info)?
                    .write_header()?
                    .write_image_data(&pixels)?;
                let colors = sample(&data, [0, 25, w, h + 25]);
                if profile.as_ref().is_some_and(|p| p.iter().all(|&b| b == 0)) {
                    assert!(colors.is_err());
                } else {
                    assert!(matches(colors?));
                }
                assert!(sample(&data, [0, 0, w + 1, h]).is_err());
            }
        }
        let mut changed = EXPECTED;
        changed[1][0] = 251;
        assert!(matches(changed));
        changed[1][0] = 250;
        assert!(!matches(changed));
        Ok(())
    }
}
