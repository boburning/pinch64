// SPDX-License-Identifier: GPL-3.0-or-later

//! Optional diagnostics for submitted commands, independent of rasterization.

/// Draw commands grouped by effective color image in first-draw order.
#[derive(Default)]
pub struct RdpDraws {
    /// Up to 16 distinct image descriptions since the last drain.
    pub targets: Vec<DrawTarget>,
    /// Draws before a known Set Color Image.
    pub unassigned: u64,
    /// Draws for additional targets beyond the bound.
    pub omitted: u64,
    /// Host publications: each is one RDRAM sync, readback and wait.
    pub publications: u64,
}

/// Submitted primitives, including those clipped or otherwise discarded.
pub struct DrawTarget {
    /// Pixel-aligned base address before RDRAM wrapping.
    pub physical: u32,
    /// Color image width in pixels.
    pub width: usize,
    /// Renderer storage stride per pixel.
    pub bytes_per_pixel: usize,
    /// Triangle commands of all variants.
    pub triangles: u64,
    /// Texture rectangle commands, including flipped rectangles.
    pub texture_rectangles: u64,
    /// Fill rectangle commands.
    pub fill_rectangles: u64,
}

impl RdpDraws {
    pub(crate) fn observe(&mut self, opcode: u32, color: Option<(usize, usize, usize)>) {
        if !matches!(opcode, 0x08..=0x0f | 0x24 | 0x25 | 0x36) {
            return;
        }
        let Some((address, width, bytes_per_pixel)) = color else {
            self.unassigned += 1;
            return;
        };
        let physical = address as u32;
        let target = if let Some(entry) = self.targets.iter_mut().find(|t| {
            (t.physical, t.width, t.bytes_per_pixel) == (physical, width, bytes_per_pixel)
        }) {
            entry
        } else {
            if self.targets.len() >= 16 {
                self.omitted += 1;
                return;
            }
            self.targets.push(DrawTarget {
                physical,
                width,
                bytes_per_pixel,
                triangles: 0,
                texture_rectangles: 0,
                fill_rectangles: 0,
            });
            self.targets.last_mut().unwrap()
        };
        match opcode {
            0x36 => target.fill_rectangles += 1,
            0x24 | 0x25 => target.texture_rectangles += 1,
            _ => target.triangles += 1,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overflow_keeps_counting_known_images_and_excludes_state_commands() {
        let mut draws = RdpDraws::default();
        draws.observe(0x3f, None);
        draws.observe(0x36, None);
        for width in 1..=17 {
            draws.observe(0x08, Some((0, width, 2)));
        }
        for opcode in [0x0f, 0x24, 0x25, 0x36, 0x29] {
            draws.observe(opcode, Some((0, 1, 2)));
        }
        draws.observe(0x36, Some((0, 1, 4)));
        assert_eq!(
            (draws.targets.len(), draws.unassigned, draws.omitted),
            (16, 1, 2)
        );
        let first = &draws.targets[0];
        assert_eq!(
            (
                first.triangles,
                first.texture_rectangles,
                first.fill_rectangles
            ),
            (2, 2, 1)
        );
    }
}
