// SPDX-License-Identifier: GPL-3.0-or-later

//! 1-cycle triangles (Fill Triangle 0x08, with Z 0x09, Texture Triangle 0x0A
//! and Shade Triangle 0x0C) rasterized by paraLLEl-RDP on a real Vulkan
//! device.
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
//! triangle's geometry: inside pixels take the primitive color, follow the
//! shade plane, the depth order or the texel the S/T plane selects, and outside
//! pixels keep the background.

mod common;

use common::*;

const FB: u32 = 0x0010_0000;
/// The Z buffer, cleared to libultra's farthest value (`G_MAXFBZ` with zero
/// dz, as in `blend_depth.rs`) before each fixture.
const ZB: u32 = 0x0012_0000;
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

    /// The edge words of a triangle command: `opcode` 0x08 (Fill Triangle)
    /// or another triangle opcode whose coefficients follow, with tile 0 and
    /// level 0.
    fn command(&self, opcode: u32) -> [u32; 8] {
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
            opcode << 24 | lft | y(bottom.y),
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

/// Fills the color image with a background and the Z buffer with its farthest
/// value, writes each of `memory` to RDRAM, sends `setup`, draws `commands` in
/// order, and checks every pixel `triangle` can classify: outside pixels keep
/// the background, and `inside` checks each inside pixel.
fn check_triangle(
    triangle: &Triangle,
    memory: &[(u32, &[u8])],
    setup: &[[u32; 2]],
    commands: &[&[u32]],
    mut inside: impl FnMut(u32, u32, u16),
) {
    let mut rdp = renderer();
    let background = rgb5(1, 2, 3) | 1;
    let bytes: Vec<u8> = std::iter::repeat_n(background.to_be_bytes(), (WIDTH * HEIGHT) as usize)
        .flatten()
        .collect();
    rdp.rdram().unwrap().write(FB as usize, &bytes).unwrap();
    for &(address, bytes) in memory {
        rdp.rdram().unwrap().write(address as usize, bytes).unwrap();
    }
    submit(
        &mut rdp,
        &[
            set_color_image(FORMAT_RGBA, SIZE_16, WIDTH, FB),
            set_scissor(0, 0, px(WIDTH), px(HEIGHT)),
            one_cycle(0),
        ],
    );
    submit(&mut rdp, setup);
    clear_z(&mut rdp, ZB, WIDTH * HEIGHT);
    submit_words(&mut rdp, commands);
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
                inside(x, y, pixel);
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

/// Draws `triangle` in the 1-cycle primitive color `rgba` and checks that
/// every inside pixel is `inside`.
fn assert_triangle(triangle: &Triangle, rgba: u32, inside: u16) {
    check_triangle(
        triangle,
        &[],
        &[combine_primitive(), set_primitive_color(rgba)],
        &[&triangle.command(0x08)],
        |x, y, pixel| assert_eq!(pixel, inside, "inside ({x}, {y})"),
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
/// that stops two or more scanlines early.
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

/// Gouraud shade: each of R, G, B and A as a value at the triangle's top
/// vertex and its change per pixel in X and per scanline in Y, in 8-bit color
/// units.
struct Shade {
    top: [f64; 4],
    per_x: [f64; 4],
    per_y: [f64; 4],
}

impl Shade {
    /// The shade at (`x`, `y`) from the plane through the top vertex.
    fn at(&self, triangle: &Triangle, x: f64, y: f64) -> [f64; 4] {
        let (dx, dy) = (x - f64::from(triangle.top.x), y - f64::from(triangle.top.y));
        std::array::from_fn(|c| self.top[c] + self.per_x[c] * dx + self.per_y[c] * dy)
    }

    /// The shade coefficients that follow the edges of Shade Triangle (0x0C):
    /// R, G, B, A, then their DxDx, DxDe and DxDy, each as signed 15.16 split
    /// into integer and fraction halfword groups. DxDe is the change along
    /// the major edge per scanline, DxDy plus DxDx times the edge's step.
    fn coefficients(&self, triangle: &Triangle) -> [u32; 16] {
        let step = f64::from(triangle.bottom.x - triangle.top.x)
            / f64::from(triangle.bottom.y - triangle.top.y);
        let per_edge: [f64; 4] = std::array::from_fn(|c| self.per_y[c] + self.per_x[c] * step);
        let fixed = |values: [f64; 4]| values.map(|value| (value * 65536.0) as i32 as u32);
        let (value, per_x, per_edge, per_y) = (
            fixed(self.top),
            fixed(self.per_x),
            fixed(per_edge),
            fixed(self.per_y),
        );
        let integer = |v: [u32; 4]| {
            [
                v[0] & 0xffff_0000 | v[1] >> 16,
                v[2] & 0xffff_0000 | v[3] >> 16,
            ]
        };
        let fraction = |v: [u32; 4]| [v[0] << 16 | v[1] & 0xffff, v[2] << 16 | v[3] & 0xffff];
        let mut words = [0; 16];
        for (i, pair) in [
            integer(value),
            integer(per_x),
            fraction(value),
            fraction(per_x),
            integer(per_edge),
            integer(per_y),
            fraction(per_edge),
            fraction(per_y),
        ]
        .into_iter()
        .enumerate()
        {
            words[i * 2..i * 2 + 2].copy_from_slice(&pair);
        }
        words
    }
}

/// Draws `triangle` as Shade Triangle (0x0C) with the 1-cycle combiner on
/// SHADE, and checks every inside pixel's channels against the shade plane.
///
/// Where in a pixel the rasterizer samples shade is not documented, so each
/// channel may differ from the plane at the pixel's center by what the plane
/// changes over one pixel in X and one scanline in Y, plus one for rounding,
/// before RGBA 5/5/5/1 truncation. Within that slack the DxDy words are not
/// checked: angrylion-rdp-plus walks color down the major edge with DxDe and
/// uses DxDy only for subscanline and partial-coverage corrections.
fn assert_shaded_triangle(triangle: &Triangle, shade: &Shade) {
    let mut command = triangle.command(0x0c).to_vec();
    command.extend(shade.coefficients(triangle));
    let mut sampled = 0;
    check_triangle(
        triangle,
        &[],
        &[combine_d(4)],
        &[&command],
        |x, y, pixel| {
            let center = shade.at(triangle, f64::from(x) + 0.5, f64::from(y) + 0.5);
            let channels = [pixel >> 11, pixel >> 6 & 31, pixel >> 1 & 31];
            for c in 0..3 {
                let slack = shade.per_x[c].abs() + shade.per_y[c].abs() + 1.0;
                let low = ((center[c] - slack).max(0.0) / 8.0).floor() as u16;
                let high = ((center[c] + slack).min(255.0) / 8.0).floor() as u16;
                assert!(
                    (low..=high).contains(&channels[c]),
                    "({x}, {y}) channel {c}: {} not in {low}..={high} (plane {:.1})",
                    channels[c],
                    center[c]
                );
            }
            sampled += 1;
        },
    );
    assert!(sampled > 0);
}

/// Red rises by 8 per pixel to the right and green by 8 per scanline down,
/// from a left-major triangle with a vertical major edge, so DxDe equals DxDy.
#[test]
fn a_shaded_triangle_follows_its_shade_plane_in_x_and_y() {
    let triangle = Triangle {
        top: Vertex { x: 8, y: 4 },
        middle: Vertex { x: 24, y: 12 },
        bottom: Vertex { x: 8, y: 28 },
    };
    let shade = Shade {
        top: [4.0, 4.0, 131.0, 255.0],
        per_x: [8.0, 0.0, 0.0, 0.0],
        per_y: [0.0, 8.0, 0.0, 0.0],
    };
    assert_shaded_triangle(&triangle, &shade);
}

/// A slanted major edge, so DxDe differs from DxDy, and a gradient that
/// falls in X: blue drops by 6 per pixel and 2.5 per scanline, so blue's
/// DxDe (about -0.57) has a negative fraction, while red and green rise along
/// Y.
#[test]
fn a_shaded_triangle_walks_its_slanted_major_edge_with_dxde() {
    let triangle = Triangle {
        top: Vertex { x: 12, y: 2 },
        middle: Vertex { x: 29, y: 22 },
        bottom: Vertex { x: 3, y: 30 },
    };
    let shade = Shade {
        top: [20.0, 4.0, 200.0, 255.0],
        per_x: [0.0, 2.0, -6.0, 0.0],
        per_y: [6.0, 5.0, -2.5, 0.0],
    };
    assert_shaded_triangle(&triangle, &shade);
}

/// A depth plane for Z triangles: Z at the triangle's top vertex and its change
/// per pixel in X and per scanline in Y, in the units of the 16-bit integer
/// half of the command's signed 15.16 Z. libdragon scales depth 0 to 1 onto
/// 0 to 0x7fff; the fixtures keep every plane inside that range. They check
/// depth order, not the absolute scale.
struct Depth {
    top: f64,
    per_x: f64,
    per_y: f64,
}

impl Depth {
    fn at(&self, triangle: &Triangle, x: f64, y: f64) -> f64 {
        self.top
            + self.per_x * (x - f64::from(triangle.top.x))
            + self.per_y * (y - f64::from(triangle.top.y))
    }

    /// The Z coefficients that end a Z triangle command: Z, DzDx, DzDe and
    /// DzDy, each signed 15.16, with DzDe = DzDy + DzDx times the major
    /// edge's step.
    fn coefficients(&self, triangle: &Triangle) -> [u32; 4] {
        let step = f64::from(triangle.bottom.x - triangle.top.x)
            / f64::from(triangle.bottom.y - triangle.top.y);
        [
            self.top,
            self.per_x,
            self.per_y + self.per_x * step,
            self.per_y,
        ]
        .map(|value| (value * 65536.0) as i32 as u32)
    }
}

/// Draws `triangle` twice as Fill Triangle with Z (0x09), with Z compare and
/// update from pixel Z: red at constant depth `RED_Z`, then green at `green`.
/// Green must cover every inside pixel where its plane lies clearly nearer
/// than red's, and red must remain where it lies clearly farther.
///
/// Nearer passes (`InFront = PixZ < MemZ`, Programming Manual 15.5). In
/// angrylion-rdp-plus `z_compare`, opaque mode compares exactly that whenever
/// coverage overflows, and it always does here: inside pixels are fully
/// covered, and with image read off memory coverage reads as 7. It also
/// passes any pixel over the farthest stored Z, which here applies only to
/// red's draw over the cleared buffer. Where in a pixel Z is sampled, how
/// stored Z is compressed and how dz widens the nearer test are not modeled:
/// pixels whose plane at the center lies within twice the plane's change over
/// one pixel in X and one scanline in Y of `RED_Z` are skipped.
fn assert_depth_triangle(triangle: &Triangle, green: &Depth) {
    const RED_Z: f64 = 16384.0;
    let red = Depth {
        top: RED_Z,
        per_x: 0.0,
        per_y: 0.0,
    };
    let draw = |depth: &Depth| {
        let mut command = triangle.command(0x09).to_vec();
        command.extend(depth.coefficients(triangle));
        command
    };
    let (red_command, green_command) = (draw(&red), draw(green));
    let mut sampled = [0; 2];
    let slack = 2.0 * (green.per_x.abs() + green.per_y.abs());
    check_triangle(
        triangle,
        &[],
        &[
            set_z_image(ZB),
            one_cycle(Z_COMPARE | Z_UPDATE),
            combine_primitive(),
            set_primitive_color(0xf800_00ff),
        ],
        &[
            &red_command,
            &sync_pipe(),
            &set_primitive_color(0x00f8_00ff),
            &green_command,
        ],
        |x, y, pixel| {
            let z = green.at(triangle, f64::from(x) + 0.5, f64::from(y) + 0.5);
            if (z - RED_Z).abs() < slack {
                return;
            }
            let nearer = z < RED_Z;
            let expected = if nearer {
                rgb5(0, 31, 0)
            } else {
                rgb5(31, 0, 0)
            };
            assert_eq!(pixel, expected, "({x}, {y}) green Z {z:.0}");
            sampled[usize::from(nearer)] += 1;
        },
    );
    assert!(
        sampled.iter().all(|&count| count >= 20),
        "{} red, {} green",
        sampled[0],
        sampled[1]
    );
}

/// Green's depth rises left to right through red's: green wins on the left
/// half, red keeps the right. The major edge is vertical, so DzDe is DzDy.
#[test]
fn a_z_triangle_passes_only_where_its_plane_is_nearer() {
    let triangle = Triangle {
        top: Vertex { x: 8, y: 4 },
        middle: Vertex { x: 24, y: 12 },
        bottom: Vertex { x: 8, y: 28 },
    };
    let green = Depth {
        top: 16384.0 - 768.0 * 5.0,
        per_x: 768.0,
        per_y: 0.0,
    };
    assert_depth_triangle(&triangle, &green);
}

/// A slanted major edge and depth that changes in both X and Y, so the line
/// where green meets red's depth is slanted and DzDe differs from DzDy.
#[test]
fn a_z_triangle_walks_its_slanted_major_edge_with_dzde() {
    let triangle = Triangle {
        top: Vertex { x: 12, y: 2 },
        middle: Vertex { x: 29, y: 22 },
        bottom: Vertex { x: 3, y: 30 },
    };
    let green = Depth {
        top: 16384.0 - 512.0 * 4.0 - 384.0 * 14.0,
        per_x: 512.0,
        per_y: 384.0,
    };
    assert_depth_triangle(&triangle, &green);
}

/// The 8x8 RGBA 16-bit texture, in RDRAM past the color and Z images.
const TEX: u32 = 0x0014_0000;
const TEXTURE_SIZE: u32 = 8;
/// Pixels per texel along each axis.
const TEXEL_PIXELS: f64 = 8.0;

/// A distinct opaque texel for every (`s`, `t`).
fn texture_texel(s: u32, t: u32) -> u16 {
    rgb5((s * 4 + 1) as u16, (t * 4 + 2) as u16, (31 - s - t) as u16) | 1
}

/// Draws `triangle` as Texture Triangle (0x0A) with a 1-cycle TEXEL0 combiner,
/// RGB texture filtering, point sampling and perspective correction off, then
/// checks inside pixels against the texel the S/T plane selects.
///
/// The texture coefficients follow the shade layout with S, T, W and a zero
/// fourth channel in place of R, G, B and A (angrylion-rdp-plus
/// `rdp_tri_tex` copies them to the slots `edgewalker_for_prims` reads as S,
/// T and W; libdragon `rdpq_tri.c` writes S and T as 10.5 texels, that is
/// scaled by 32). `st` gives S and T in texels at the top vertex and their
/// change per pixel and per scanline; W stays zero, which perspective-off
/// sampling ignores.
///
/// Where in a pixel the rasterizer samples S and T is not documented, so a
/// pixel is asserted only when every point from half a pixel before to half
/// a pixel past it, in X and Y, selects the same texel. That window cannot
/// see a one-pixel (an eighth of a texel) shift, and the DsDy and DtDy words
/// are not checked: angrylion-rdp-plus uses them only for subscanline
/// corrections.
fn assert_textured_triangle(triangle: &Triangle, st: &Shade) {
    let mut texels = Vec::new();
    for t in 0..TEXTURE_SIZE {
        for s in 0..TEXTURE_SIZE {
            texels.extend(texture_texel(s, t).to_be_bytes());
        }
    }
    let scaled = Shade {
        top: st.top.map(|value| value * 32.0),
        per_x: st.per_x.map(|value| value * 32.0),
        per_y: st.per_y.map(|value| value * 32.0),
    };
    let mut command = triangle.command(0x0a).to_vec();
    command.extend(scaled.coefficients(triangle));
    let line = TEXTURE_SIZE * 2 / 8;
    let setup = [
        set_texture_image(FORMAT_RGBA, SIZE_16, TEXTURE_SIZE, TEX),
        set_tile(FORMAT_RGBA, SIZE_16, line, 0, 0),
        sync_load(),
        load_tile(0, 0, 0, px(TEXTURE_SIZE - 1), px(TEXTURE_SIZE - 1)),
        sync_pipe(),
        combine_d(1),
        // RGB texture filtering in both cycles (libdragon `SOM_TF0_RGB` bit 43
        // and `SOM_TF1_RGB` bit 42), not YUV conversion; point sampling (bit
        // 45 clear), no mid-texel (bit 44) and no perspective (bit 51).
        [one_cycle(0)[0] | 3 << 10, 0],
    ];
    let mut sampled = 0;
    check_triangle(
        triangle,
        &[(TEX, &texels)],
        &setup,
        &[&command],
        |x, y, pixel| {
            let texel = |px: f64, py: f64| {
                let [s, t, _, _] = st.at(triangle, px, py);
                (s.floor(), t.floor())
            };
            let (x, y) = (f64::from(x), f64::from(y));
            let corners = [
                texel(x - 0.5, y - 0.5),
                texel(x + 1.5, y - 0.5),
                texel(x - 0.5, y + 1.5),
                texel(x + 1.5, y + 1.5),
            ];
            let (s, t) = corners[0];
            let size = f64::from(TEXTURE_SIZE);
            if corners.iter().any(|&corner| corner != (s, t))
                || !(0.0..size).contains(&s)
                || !(0.0..size).contains(&t)
            {
                return;
            }
            let expected = texture_texel(s as u32, t as u32) & !1;
            assert_eq!(pixel, expected, "({x}, {y}) texel ({s}, {t})");
            sampled += 1;
        },
    );
    assert!(sampled >= 40, "{sampled} pixels sampled");
}

/// S grows by an eighth of a texel per pixel in X and T per scanline in Y,
/// from a triangle with a vertical major edge, so each texel covers 8x8
/// pixels.
#[test]
fn a_textured_triangle_maps_texels_along_x_and_y() {
    let triangle = Triangle {
        top: Vertex { x: 8, y: 4 },
        middle: Vertex { x: 24, y: 12 },
        bottom: Vertex { x: 8, y: 28 },
    };
    let step = 1.0 / TEXEL_PIXELS;
    let st = Shade {
        top: [8.0 * step, 4.0 * step, 0.0, 0.0],
        per_x: [step, 0.0, 0.0, 0.0],
        per_y: [0.0, step, 0.0, 0.0],
    };
    assert_textured_triangle(&triangle, &st);
}

/// A slanted major edge, so DsDe and DtDe differ from DsDy and DtDy, and S
/// that also changes along Y: texel columns slant across the triangle.
#[test]
fn a_textured_triangle_walks_its_slanted_major_edge_with_dsde() {
    let triangle = Triangle {
        top: Vertex { x: 12, y: 2 },
        middle: Vertex { x: 29, y: 22 },
        bottom: Vertex { x: 3, y: 30 },
    };
    // S = x / 8 - y / 16 + 2 and T = y / 8, both within the texture.
    let step = 1.0 / TEXEL_PIXELS;
    let st = Shade {
        top: [12.0 * step - 2.0 / 16.0 + 2.0, 2.0 * step, 0.0, 0.0],
        per_x: [step, 0.0, 0.0, 0.0],
        per_y: [-1.0 / 16.0, step, 0.0, 0.0],
    };
    assert_textured_triangle(&triangle, &st);
}

/// One reciprocal unit moves the sample over a texel boundary. Use
/// constant S/T/W so the sample position and the derivatives do not
/// matter. Expected texels come from the pinned RDP table.
///
/// With W in [0x4000, 0x8000) the 10.5 coordinate is the product
/// shifted right 13, so a texel begins every 2^18 units.
/// * 127 * 0x2041 is just over 4 texels. 0x2040 falls short.
/// * 35 * 0x3a83 is just short of 2. Rounding the reciprocal of 70
///   to 0x3a84 instead would cross that boundary.
/// * At 0x4101 the slope -244/256 takes one unit off 0x3f04. If
///   truncated toward zero instead, 65 * 0x3f04 reaches texel 4.
#[test]
fn perspective_point_samples_straddle_texel_boundaries() {
    let triangle = Triangle {
        top: Vertex { x: 8, y: 4 },
        middle: Vertex { x: 24, y: 12 },
        bottom: Vertex { x: 8, y: 28 },
    };
    let texels: Vec<_> = (0..TEXTURE_SIZE)
        .flat_map(|t| (0..TEXTURE_SIZE).flat_map(move |s| texture_texel(s, t).to_be_bytes()))
        .collect();
    let edge = px(TEXTURE_SIZE - 1);
    let setup = [
        set_texture_image(FORMAT_RGBA, SIZE_16, TEXTURE_SIZE, TEX),
        set_tile(FORMAT_RGBA, SIZE_16, TEXTURE_SIZE * 2 / 8, 0, 0),
        sync_load(),
        load_tile(0, 0, 0, edge, edge),
        sync_pipe(),
        combine_d(1),
        // Perspective (bit 51), RGB point sampling as above.
        [one_cycle(0)[0] | 1 << 19 | 3 << 10, 0],
    ];
    for (s, t, w, sx, ty) in [
        (127, 32, 0x7f00, 4, 1),
        (35, 53, 0x4600, 1, 3),
        (32, 65, 0x4101, 1, 3),
    ] {
        let plane = Shade {
            top: [f64::from(s), f64::from(t), f64::from(w), 0.0],
            per_x: [0.0; 4],
            per_y: [0.0; 4],
        };
        let mut command = triangle.command(0x0a).to_vec();
        command.extend(plane.coefficients(&triangle));
        check_triangle(
            &triangle,
            &[(TEX, &texels)],
            &setup,
            &[&command],
            |x, y, pixel| {
                assert_eq!(
                    pixel,
                    texture_texel(sx, ty) & !1,
                    "({x},{y}) STW {s},{t},{w:#x}"
                );
            },
        );
    }
}
