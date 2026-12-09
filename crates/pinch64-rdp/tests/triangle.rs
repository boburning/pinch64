// SPDX-License-Identifier: GPL-3.0-or-later

//! Flat 1-cycle triangles (Fill Triangle, 0x08) rasterized by paraLLEl-RDP on a
//! real Vulkan device.
//!
//! The command layout comes from N64brew "Reality Display Processor/Commands"
//! revision 5947 (see `common`): bit 55 `lft` (set when the major edge H is on
//! the left), YL 45:32, YM 29:16 and YH 13:0 as signed 11.2 scanlines, then
//! three doublewords, one per edge L, H and M, each holding the edge's X and
//! its X step per scanline (DxLDy, DxHDy, DxMDy) as signed 15.16. H runs from
//! the top vertex to the bottom one, M from the top vertex to the middle one,
//! and L from the middle vertex to the bottom one. XH and XM are the edges' X
//! at the whole scanline at or above YH (here YH itself, since every vertex
//! lies on a whole scanline), and XL is L's X at YM. angrylion-rdp-plus
//! `edgewalker_for_prims` decodes the same fields, and with `lft` set it
//! rejects a subscanline whose minor X is less than its major X.
//!
//! Which pixels along an edge a triangle writes depends on subpixel coverage,
//! which these fixtures do not model. So they assert only pixels whose square,
//! grown by one pixel on every side, lies wholly inside or wholly outside the
//! triangle's geometry: inside pixels take the primitive color and outside
//! pixels keep the background.

mod common;

use common::*;

const FB: u32 = 0x0010_0000;
const WIDTH: u32 = 32;
const HEIGHT: u32 = 32;

/// A vertex in whole pixels.
#[derive(Clone, Copy)]
struct Vertex {
    x: i32,
    y: i32,
}

/// A triangle given by its vertices, sorted by Y.
struct Triangle {
    top: Vertex,
    middle: Vertex,
    bottom: Vertex,
}

impl Triangle {
    /// The X of the edge from `a` to `b` at scanline `y`, which may lie
    /// beyond the edge's ends.
    fn edge_x(a: Vertex, b: Vertex, y: f64) -> f64 {
        f64::from(a.x) + f64::from(b.x - a.x) * (y - f64::from(a.y)) / f64::from(b.y - a.y)
    }

    /// The X of the major edge (top to bottom) and of the minor edges (top to
    /// middle, then middle to bottom) at `y`.
    fn edges(&self, y: f64) -> (f64, f64) {
        let major = Self::edge_x(self.top, self.bottom, y);
        // A flat bottom has no L edge to walk: M reaches the last scanline.
        let minor = if y < f64::from(self.middle.y) || self.middle.y == self.bottom.y {
            Self::edge_x(self.top, self.middle, y)
        } else {
            Self::edge_x(self.middle, self.bottom, y)
        };
        (major, minor)
    }

    /// Whether the major edge is on the left.
    fn left_major(&self) -> bool {
        let (major, minor) = self.edges(f64::from(self.middle.y));
        major < minor
    }

    /// The span's left and right X at `y`.
    fn span(&self, y: f64) -> (f64, f64) {
        let (major, minor) = self.edges(y);
        (major.min(minor), major.max(minor))
    }

    /// Fill Triangle (0x08) with tile 0 and level 0.
    fn command(&self) -> [u32; 8] {
        fn y(value: i32) -> u32 {
            (value << 2) as u32 & 0x3fff
        }
        fn x(value: i32) -> u32 {
            (value << 16) as u32
        }
        fn step(a: Vertex, b: Vertex) -> u32 {
            if a.y == b.y {
                0
            } else {
                (((b.x - a.x) << 16) / (b.y - a.y)) as u32
            }
        }
        let (top, middle, bottom) = (self.top, self.middle, self.bottom);
        let lft = u32::from(self.left_major()) << 23;
        [
            0x0800_0000 | lft | y(bottom.y),
            y(middle.y) << 16 | y(top.y),
            x(middle.x),
            step(middle, bottom),
            x(top.x),
            step(top, bottom),
            x(top.x),
            step(top, middle),
        ]
    }

    /// Whether the pixel at (`x`, `y`), grown by one pixel on every side,
    /// lies wholly inside (`Some(true)`) or wholly outside (`Some(false)`).
    fn classify(&self, x: u32, y: u32) -> Option<bool> {
        let (x, y) = (f64::from(x), f64::from(y));
        let (low, high) = (x - 1.0, x + 2.0);
        let (top, bottom) = (y - 1.0, y + 2.0);
        let (first, last) = (f64::from(self.top.y), f64::from(self.bottom.y));
        // The spans are linear between vertex rows, so their extremes over
        // the rows lie at the rows' ends or at the middle vertex.
        let rows = |from: f64, to: f64| {
            let middle = f64::from(self.middle.y);
            let mut rows = vec![from, to];
            if from < middle && middle < to {
                rows.push(middle);
            }
            rows
        };
        if top >= first && bottom <= last {
            let inside = rows(top, bottom).into_iter().all(|row| {
                let (left, right) = self.span(row);
                low >= left && high <= right
            });
            if inside {
                return Some(true);
            }
        }
        if bottom <= first || top >= last {
            return Some(false);
        }
        let spans: Vec<_> = rows(top.max(first), bottom.min(last))
            .into_iter()
            .map(|row| self.span(row))
            .collect();
        let outside = spans.iter().all(|&(left, _)| high <= left)
            || spans.iter().all(|&(_, right)| low >= right);
        outside.then_some(false)
    }
}

/// Fills the color image with `background`, draws `triangle` in the 1-cycle
/// primitive color `rgba`, and checks every pixel it can classify.
fn assert_triangle(triangle: &Triangle, rgba: u32, inside: u16) {
    let mut rdp = renderer();
    let background = rgb5(1, 2, 3) | 1;
    let bytes: Vec<u8> = std::iter::repeat_n(background.to_be_bytes(), (WIDTH * HEIGHT) as usize)
        .flatten()
        .collect();
    rdp.rdram().unwrap().write(FB as usize, &bytes).unwrap();
    submit(
        &mut rdp,
        &[
            set_color_image(FORMAT_RGBA, SIZE_16, WIDTH, FB),
            set_scissor(0, 0, px(WIDTH), px(HEIGHT)),
            combine_primitive(),
            one_cycle(0),
            set_primitive_color(rgba),
        ],
    );
    submit_words(&mut rdp, &[&triangle.command()]);
    submit(&mut rdp, &[sync_full()]);

    let (mut inner, mut outer) = (0, 0);
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            let Some(covered) = triangle.classify(x, y) else {
                continue;
            };
            let pixel = pixel16(&mut rdp, FB, WIDTH, x, y) & !1;
            if covered {
                inner += 1;
                assert_eq!(pixel, inside, "inside ({x}, {y})");
            } else {
                outer += 1;
                assert_eq!(pixel, background & !1, "outside ({x}, {y})");
            }
        }
    }
    // Enough pixels inside and outside that the fixture cannot pass by
    // drawing nothing or everything.
    assert!(
        inner >= 60 && outer >= 500,
        "{inner} inside, {outer} outside"
    );
}

/// The major edge runs straight down the left side, and the minor edges bend
/// at a middle vertex on the right: M steps 2 pixels per scanline and L steps
/// back by 1.
#[test]
fn a_left_major_triangle_fills_between_its_edges() {
    let triangle = Triangle {
        top: Vertex { x: 8, y: 4 },
        middle: Vertex { x: 24, y: 12 },
        bottom: Vertex { x: 8, y: 28 },
    };
    assert!(triangle.left_major());
    assert_triangle(&triangle, 0x8747_c7ff, rgb5(16, 8, 24));
}

/// The mirror image: the major edge on the right and `lft` clear.
#[test]
fn a_right_major_triangle_fills_between_its_edges() {
    let triangle = Triangle {
        top: Vertex { x: 24, y: 4 },
        middle: Vertex { x: 8, y: 12 },
        bottom: Vertex { x: 24, y: 28 },
    };
    assert!(!triangle.left_major());
    assert_triangle(&triangle, 0x0787_47ff, rgb5(0, 16, 8));
}

/// A slanted major edge and a middle vertex near the bottom: every edge has
/// a nonzero step, and the L edge covers only the last scanlines.
#[test]
fn a_triangle_with_three_slanted_edges_fills_between_them() {
    let triangle = Triangle {
        top: Vertex { x: 12, y: 2 },
        middle: Vertex { x: 29, y: 22 },
        bottom: Vertex { x: 3, y: 30 },
    };
    assert!(triangle.left_major());
    assert_triangle(&triangle, 0xc787_07ff, rgb5(24, 16, 0));
}

/// A flat bottom (YM equal to YL, so L has no height) and the major edge on
/// the right: full-width rows just above the bottom edge catch a triangle
/// that stops scanlines early.
#[test]
fn a_flat_bottomed_triangle_fills_down_to_its_bottom_edge() {
    let triangle = Triangle {
        top: Vertex { x: 16, y: 3 },
        middle: Vertex { x: 4, y: 26 },
        bottom: Vertex { x: 28, y: 26 },
    };
    assert!(!triangle.left_major());
    assert_triangle(&triangle, 0x4787_c7ff, rgb5(8, 16, 24));
}
