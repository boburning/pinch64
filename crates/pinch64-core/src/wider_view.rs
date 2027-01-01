// SPDX-License-Identifier: GPL-3.0-or-later

//! A wider view of a game's 3D scenes, without knowing the game.
//!
//! A game gives its microcode a matrix that turns a place in the scene into
//! one on the screen. The RSP loads it into DMEM as a 64-byte block. When a
//! block is such a matrix with perspective, [`widen`] narrows its horizontal
//! column to 3/4. A picture of the same size then shows 4/3 as much of the
//! scene from side to side, for a host that shows it 4/3 as wide.
//!
//! The load changes only DMEM, and RDRAM keeps the game's own matrix. A
//! microcode that stores such a matrix and loads it again, as on a matrix
//! stack, has it narrowed again: nothing marks a matrix as done. Usually only
//! matrices without perspective go there. Pictures and flat drawings keep
//! their size and look too wide.

/// The size of a matrix in the microcodes' format: sixteen big-endian
/// integer halves, then the sixteen fractions.
pub(crate) const BYTES: usize = 64;

/// The element in units of 1/65536.
fn element(block: &[u8; BYTES], row: usize, column: usize) -> i32 {
    let at = 2 * (4 * row + column);
    i32::from_be_bytes([block[at], block[at + 1], block[at + 32], block[at + 33]])
}

fn set_element(block: &mut [u8; BYTES], row: usize, column: usize, value: i32) {
    let at = 2 * (4 * row + column);
    let [a, b, c, d] = value.to_be_bytes();
    [block[at], block[at + 1]] = [a, b];
    [block[at + 32], block[at + 33]] = [c, d];
}

/// Four vertices in the usual microcodes' format are 64 bytes too, and an
/// untextured rectangle often looks like a camera. Their unused halves, which
/// are usually zero, are where a camera along the second axis has zeros.
/// Beside them are two colors, where such a camera has 1 or -1 and a depth
/// slightly larger than that. For vertices, this takes a green or an alpha
/// just off its end. A camera whose matrix also scales is missed there.
fn may_be_vertices(block: &[u8; BYTES]) -> bool {
    let (depth, sight) = (element(block, 1, 2), element(block, 1, 3));
    let (deep, unit) = (depth.unsigned_abs(), sight.unsigned_abs());
    let camera = (depth < 0) == (sight < 0)
        && (0xfffe..=0x1_0002).contains(&unit)
        && deep > unit
        && deep < unit + unit / 2;
    element(block, 0, 3) == 0 && element(block, 2, 3) == 0 && !camera
}

/// Whether the block is a matrix that shows a scene in perspective. The
/// distance must depend on the place, and the screen's horizontal axis must
/// be at a right angle to the vertical axis and to the line of sight, which
/// other data seldom meets by chance. The vertical axis may be tilted against
/// the line of sight.
///
/// It is not so for vertices: see [`may_be_vertices`].
fn has_perspective(block: &[u8; BYTES]) -> bool {
    let axis = |column| [0, 1, 2].map(|row| f64::from(element(block, row, column)) / 65536.0);
    let dot = |a: [f64; 3], b: [f64; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let (across, up, sight) = (axis(0), axis(1), axis(3));
    let [a, u, s] = [across, up, sight].map(|axis| dot(axis, axis).sqrt());
    !may_be_vertices(block)
        && (1e-3..=256.0).contains(&a)
        && (1e-3..=256.0).contains(&u)
        && (1e-3..4.0).contains(&s)
        && (0.2..8.0).contains(&(u / a))
        && dot(across, up).abs() < 0.03 * a * u
        && dot(across, sight).abs() < 0.03 * a * s
}

/// Whether the camera shows a flat panel, such as a score: it is not turned,
/// and at some distance the panel's own (0, 0) is a corner of the screen.
/// The other pieces of such a panel are often drawn without a matrix, so
/// this one must stay in step with them.
fn shows_panel(block: &[u8; BYTES]) -> bool {
    let at = |row, column| f64::from(element(block, row, column)).abs();
    let none = |row, column, beside: f64| at(row, column) <= beside * 0.002 + 2.0;
    let (x, y) = (at(3, 0), at(3, 1));
    none(0, 1, at(0, 0))
        && none(0, 3, at(0, 0))
        && none(1, 0, at(1, 1))
        && none(1, 3, at(1, 1))
        && none(2, 0, at(2, 3))
        && none(2, 1, at(2, 3))
        && x > 0.01 * 65536.0
        && (x - y).abs() <= x * 0.005
}

/// Narrow the block's horizontal column to 3/4 if it is the matrix of a 3D
/// scene.
pub(crate) fn widen(block: &mut [u8; BYTES]) -> bool {
    if !has_perspective(block) || shows_panel(block) {
        return false;
    }
    for row in 0..4 {
        let value = i64::from(element(block, row, 0)) * 3 / 4;
        set_element(block, row, 0, value as i32);
    }
    true
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::f64::consts::FRAC_PI_2;

    type Matrix = [[f64; 4]; 4];

    pub(crate) fn encode(matrix: &Matrix) -> [u8; BYTES] {
        let mut block = [0; BYTES];
        for (row, values) in matrix.iter().enumerate() {
            for (column, value) in values.iter().enumerate() {
                set_element(&mut block, row, column, (value * 65536.0).round() as i32);
            }
        }
        block
    }

    fn times(a: &Matrix, b: &Matrix) -> Matrix {
        std::array::from_fn(|row| {
            std::array::from_fn(|column| (0..4).map(|n| a[row][n] * b[n][column]).sum())
        })
    }

    /// The usual projection: a vertical angle, 4:3, and near and far planes.
    pub(crate) fn projection() -> Matrix {
        let cot = 1.0 / (30f64.to_radians()).tan();
        let (near, far) = (10.0, 5000.0);
        [
            [cot * 0.75, 0.0, 0.0, 0.0],
            [0.0, cot, 0.0, 0.0],
            [0.0, 0.0, (near + far) / (near - far), -1.0],
            [0.0, 0.0, 2.0 * near * far / (near - far), 0.0],
        ]
    }

    /// A camera turned by `yaw`, then `pitch`, and moved away.
    fn camera(yaw: f64, pitch: f64, moved: [f64; 3]) -> Matrix {
        let (sy, cy, sp, cp) = (yaw.sin(), yaw.cos(), pitch.sin(), pitch.cos());
        [
            [cy, sy * sp, -sy * cp, 0.0],
            [0.0, cp, sp, 0.0],
            [sy, -cy * sp, cy * cp, 0.0],
            [moved[0], moved[1], moved[2], 1.0],
        ]
    }

    /// Where the matrix shows a place, from -1 to 1 across and up.
    fn shown(block: &[u8; BYTES], place: [f64; 3]) -> [f64; 2] {
        let place = [place[0], place[1], place[2], 1.0];
        let sum = |column| -> f64 {
            (0..4)
                .map(|row| place[row] * f64::from(element(block, row, column)))
                .sum()
        };
        [sum(0) / sum(3), sum(1) / sum(3)]
    }

    #[test]
    fn a_scene_moves_to_three_quarters_across_and_keeps_its_height() {
        let turned = times(&camera(0.7, -0.4, [20.0, -35.0, -400.0]), &projection());
        // The scene's second axis points away from the eye.
        let along = times(&camera(0.0, -FRAC_PI_2, [0.0, 0.0, -50.0]), &projection());
        for matrix in [projection(), turned, along] {
            let before = encode(&matrix);
            let mut after = before;
            widen(&mut after);
            for place in [
                [30.0, 40.0, -300.0],
                [-90.0, 10.0, -150.0],
                [5.0, -60.0, -800.0],
            ] {
                let ([x, y], [wide, same]) = (shown(&before, place), shown(&after, place));
                assert!(x.abs() > 1e-3, "{x}");
                assert!((wide - x * 0.75).abs() < 1e-3, "{x} {wide}");
                assert_eq!(same, y);
            }
        }
    }

    /// What a block must not be for the test: a flat drawing, a model's
    /// place in the scene, a sheared camera and data that is no matrix.
    #[test]
    fn other_blocks_stay_as_they_are() {
        let flat = [
            [2.0 / 320.0, 0.0, 0.0, 0.0],
            [0.0, -2.0 / 240.0, 0.0, 0.0],
            [0.0, 0.0, -1.0, 0.0],
            [-1.0, 1.0, 0.0, 1.0],
        ];
        let model = camera(1.1, 0.3, [100.0, 20.0, -50.0]);
        let mut sheared = projection();
        sheared[1][0] = 0.5;
        // Its horizontal axis points partly along the line of sight.
        let mut slanted = projection();
        slanted[2][0] = 0.5;
        let mut bytes = [0; BYTES];
        for (at, byte) in bytes.iter_mut().enumerate() {
            *byte = (at * 73 + 19) as u8;
        }
        for block in [
            encode(&flat),
            encode(&model),
            encode(&sheared),
            encode(&slanted),
            bytes,
            [0; BYTES],
            [0xff; BYTES],
        ] {
            let mut after = block;
            widen(&mut after);
            assert_eq!(after, block);
        }
    }

    /// The choice is the host's: a snapshot neither carries it nor differs
    /// by it, and a restore keeps it.
    #[test]
    fn a_restore_keeps_the_choice_and_the_digest_ignores_it() {
        let mut machine = crate::Machine::with_ram(crate::VirtualAddress(0), 0x1000);
        machine.set_wider_view(true);
        assert!(!machine.wider_view(), "there is no RSP");
        machine.rsp = Some(crate::rsp::Rsp::default());
        machine.dp = Some(crate::dp::Dpc::default());
        let (plain, digest) = (machine.snapshot(), machine.state_digest());
        machine.set_wider_view(true);
        machine.set_flat_shape(true);
        assert!(machine.flat_shape());
        assert_eq!(machine.state_digest(), digest);
        let wide = machine.snapshot();
        machine.restore(&plain);
        assert!(machine.wider_view());
        assert!(machine.flat_shape());
        machine.set_wider_view(false);
        machine.restore(&wide);
        assert!(!machine.wider_view());
        assert!(!machine.flat_shape());
    }

    /// Four vertices: a place, an unused half, a place in the texture, a color.
    fn vertices(places: [[i16; 3]; 4], colors: [u32; 4]) -> [u8; BYTES] {
        let mut block = [0; BYTES];
        for (vertex, (place, color)) in block.chunks_mut(16).zip(places.into_iter().zip(colors)) {
            for (half, value) in vertex.chunks_mut(2).zip(place) {
                half.copy_from_slice(&value.to_be_bytes());
            }
            vertex[12..].copy_from_slice(&color.to_be_bytes());
        }
        block
    }

    #[test]
    fn rectangles_that_fade_between_two_colors_are_no_camera() {
        let ends = [
            [0, 0xffff_ffff],
            [0xffff_ffff, 0x0000_00ff],
            [0x0000_ffff, 0xff80_00ff],
            [0x0000_0000, 0x0000_00ff],
            [0x0000_01ff, 0x0000_0000],
            [0xffff_ffff, 0xffff_0000],
        ];
        for [w, h] in [[50, 50], [160, 20], [3, 7]] {
            for z in [0, 30] {
                let corners = [[-w, h, z], [w, h, z], [w, -h, z], [-w, -h, z]];
                let crossed = [corners[0], corners[1], corners[3], corners[2]];
                for places in [corners, crossed] {
                    for [a, b] in ends {
                        for colors in [[a, a, b, b], [a, b, b, a], [b, b, a, a]] {
                            let block = vertices(places, colors);
                            let mut after = block;
                            widen(&mut after);
                            assert_eq!(after, block);
                        }
                    }
                }
            }
        }
    }

    /// A panel in pixels from the top left corner, seen from in front.
    #[test]
    fn a_panel_placed_from_a_corner_stays_with_its_other_pieces() {
        let distance = 290.0;
        let cot = distance / 120.0;
        let panel = |x: f64, y: f64| {
            encode(&[
                [cot * 0.75, 0.0, 0.0, 0.0],
                [0.0, -cot, 0.0, 0.0],
                [0.0, 0.0, -1.004, -1.0],
                [x, y, distance - 0.8, distance],
            ])
        };
        let block = panel(-distance, distance);
        let [left, top] = shown(&block, [0.0; 3]);
        assert!((left + 1.0).abs() < 1e-3 && (top - 1.0).abs() < 1e-3);
        let mut after = block;
        widen(&mut after);
        assert_eq!(after, block);
        // A camera that is turned shows a scene, wherever it stands.
        let mut turned = times(&camera(0.0, 0.4, [0.0; 3]), &projection());
        [turned[3][0], turned[3][1]] = [300.0, -300.0];
        let mut after = encode(&turned);
        widen(&mut after);
        assert_ne!(after, encode(&turned));
        // So does the first one elsewhere.
        for block in [panel(0.0, 0.0), panel(-distance, 0.5 * distance)] {
            let mut after = block;
            widen(&mut after);
            assert_ne!(after, block);
        }
    }
}
