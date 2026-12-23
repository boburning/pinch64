// SPDX-License-Identifier: GPL-3.0-or-later

//! Service of triangles and of rectangles outside fill cycle, in guest CPU
//! clocks. Like [`fill`](super::fill), only the completion estimate uses it.

/// A row's cost in sixteenths of a guest CPU tick: fixed, then per pixel.
type Row = (u64, u64);

/// N64Research ac4def44 rdp_timing_005, NTSC, VI off, RDRAM lists: the
/// `rect` cases less case 0's empty list, at widths 8, 32, 64, 128 and 320.
/// Each pair is the line with the least squared relative error, which stays
/// within 12% of every one of those cases. `zpass` cases, so each depth
/// test passes. Indexed by `[two-cycle][32-bit][depth][image read]`.
const ROWS: [[[[Row; 2]; 2]; 2]; 2] = [
    [
        [[(328, 24), (693, 47)], [(867, 65), (1_290, 83)]],
        [[(341, 42), (965, 110)], [(689, 102), (1_438, 187)]],
    ],
    [
        [[(173, 50), (789, 49)], [(936, 63), (1_376, 80)]],
        [[(397, 48), (644, 95)], [(682, 100), (1_067, 152)]],
    ],
];

/// Cases 16 to 22 in the same way, for copy cycle at 16 bits. Within 18%.
const COPY: Row = (325, 13);

/// Time after issue for a triangle or rectangle. `edges` holds a triangle's
/// first four doublewords and only the first is used for a rectangle.
pub(super) fn extra_ticks(
    edges: &[[u32; 2]; 4],
    color: [u32; 2],
    modes: [u32; 2],
    scissor: [u32; 2],
) -> u64 {
    let depth = usize::from(modes[1] & 0x30 != 0);
    let read = usize::from(modes[1] & 0x40 != 0);
    // Smaller color images were not measured. Charge them as 16-bit.
    let wide = usize::from(color[0] >> 19 & 3 == 3);
    let cost = match modes[0] >> 20 & 3 {
        cycle @ 0..=1 => ROWS[cycle as usize][wide][depth][read],
        2 => COPY,
        _ => return 0,
    };
    let clip = Clip::new(scissor);
    let (rows, pixels) = if edges[0][0] >> 24 & 0x30 == 0 {
        triangle(edges, &clip)
    } else {
        rectangle(edges[0], modes[0] >> 20 & 3 == 2, &clip)
    };
    (rows * cost.0 + pixels * cost.1 + 8) / 16
}

/// The scissor in whole pixels, ends exclusive.
struct Clip {
    x: [i64; 2],
    y: [i64; 2],
    /// With interlace, the parity of the lines that are drawn.
    parity: Option<i64>,
}

impl Clip {
    fn new([start, end]: [u32; 2]) -> Self {
        let first = |shift: u32| i64::from(start >> shift & 0xfff) >> 2;
        let limit = |shift: u32| (i64::from(end >> shift & 0xfff) + 3) >> 2;
        Self {
            x: [first(12), limit(12)],
            y: [first(0), limit(0)],
            parity: (end & 1 << 25 != 0).then_some(i64::from(end >> 24 & 1)),
        }
    }

    fn rows(&self, first: i64, limit: i64) -> impl Iterator<Item = i64> {
        let parity = self.parity;
        (first.max(self.y[0])..limit.min(self.y[1]))
            .filter(move |row| parity.is_none_or(|parity| row & 1 == parity))
    }
}

/// Rows drawn and the pixels in them.
fn rectangle([far, near]: [u32; 2], inclusive: bool, clip: &Clip) -> (u64, u64) {
    let first = |shift: u32| i64::from(near >> shift & 0xfff) >> 2;
    // Copy cycle includes the far edge, as fill does.
    let limit = |shift: u32| {
        let edge = i64::from(far >> shift & 0xfff);
        if inclusive {
            (edge >> 2) + 1
        } else {
            (edge + 3) >> 2
        }
    };
    let width = limit(12).min(clip.x[1]) - first(12).max(clip.x[0]);
    if width <= 0 {
        return (0, 0);
    }
    let rows = clip.rows(first(0), limit(0)).count() as u64;
    (rows, rows * width as u64)
}

/// The same for a triangle, from its edges at the middle of each line.
/// XH and XM hold at the top of YH's line, XL at YM (Commands rev. 5947).
fn triangle(edges: &[[u32; 2]; 4], clip: &Clip) -> (u64, u64) {
    // S11.2 lines, S15.16 columns and their change per line.
    let line = |word: u32| i64::from((word << 18) as i32 >> 18);
    let (low, middle, high) = (
        line(edges[0][0]),
        line(edges[0][1] >> 16),
        line(edges[0][1]),
    );
    let at = |[x, slope]: [u32; 2], origin: i64, y: i64| {
        i64::from(x as i32) + (i64::from(slope as i32) * (y - origin) >> 2)
    };
    let top = high & !3;
    let bounds = [clip.x[0] << 16, clip.x[1] << 16];
    let mut total = (0, 0);
    for row in clip.rows(high >> 2, (low + 3) >> 2) {
        let y = row * 4 + 2;
        if y < high || y >= low {
            continue;
        }
        let major = at(edges[2], top, y);
        let minor = if y < middle {
            at(edges[3], top, y)
        } else {
            at(edges[1], middle, y)
        };
        let (left, right) = if edges[0][0] & 1 << 23 != 0 {
            (major, minor)
        } else {
            (minor, major)
        };
        let (left, right) = (left.max(bounds[0]), right.min(bounds[1]));
        if left < right {
            total.0 += 1;
            total.1 += ((right - left + 0x8000) >> 16).max(1) as u64;
        }
    }
    total
}

#[cfg(test)]
mod tests {
    use super::extra_ticks;
    use crate::dp::{Dpc, GuestTime, OutputStage, RdpOutput, Submitter};

    const RGBA16: [u32; 2] = [0xff10_013f, 0];
    const SCREEN: [u32; 2] = [0xed00_0000, 0x0050_03c0];
    const OPAQUE: [u32; 2] = [0xef00_0000, 0];
    const COPY: [u32; 2] = [0xef20_0000, 0];
    const DEPTH: [u32; 2] = [0xef00_0000, 0x30];

    /// N64Research's right triangle: legs of `size` pixels from the origin.
    fn right_triangle(size: u32) -> [[u32; 2]; 4] {
        [
            [0x0880_0000 | size * 4, 0],
            [size << 16, 0xffff_0000],
            [0, 0],
            [size << 16, 0],
        ]
    }

    fn rectangle(x: [u32; 2], y: [u32; 2]) -> [[u32; 2]; 4] {
        let point = |x: u32, y: u32| x << 14 | y << 2;
        let far = 0xf600_0000 | point(x[1], y[1]);
        [[far, point(x[0], y[0])], [0; 2], [0; 2], [0; 2]]
    }

    fn within(ticks: u64, measured: u64, percent: u64) {
        assert!(
            ticks.abs_diff(measured) * 100 <= measured * percent,
            "{ticks} ticks is over {percent}% from {measured}"
        );
    }

    #[test]
    fn rectangle_rates_carry_over_to_console_triangles() {
        // N64Research rdp_timing_005 cases 366-369 and 378-381, none of
        // them used for the rates. Median clocks less case 0, for `k` draws.
        for (modes, size, k, clocks) in [
            (OPAQUE, 8, 32, 4_909 - 97),
            (OPAQUE, 32, 32, 26_785 - 97),
            (OPAQUE, 128, 7, 63_601 - 97),
            (OPAQUE, 240, 2, 60_961 - 97),
            (DEPTH, 8, 32, 15_505 - 97),
            (DEPTH, 32, 32, 78_181 - 97),
            (DEPTH, 128, 7, 182_269 - 97),
            (DEPTH, 240, 2, 174_265 - 97),
        ] {
            let ticks = extra_ticks(&right_triangle(size), RGBA16, modes, SCREEN);
            within(ticks, clocks * 3 / 2 / k, 20);
        }
    }

    #[test]
    fn blended_depth_triangles_are_near_a_second_console_source() {
        // Accu64 101949ce #1131 and #1132: 64 shaded, textured triangles,
        // each nearer than the last, 64 pixels wide at the top. The
        // contrasts in Count remove the clears and the rest of the list.
        let draws = |rows: u32, modes: u32| {
            let triangle = [
                [
                    0x0f80_0000 | (16 + rows) * 4,
                    (16 + rows) * 4 << 16 | 16 * 4,
                ],
                [8 << 16, 0],
                [8 << 16, 0],
                [72 << 16, 0u32.wrapping_sub((64 << 16) / rows)],
            ];
            let scissor = [0xed00_0000, 0x0040_01c0];
            64 * extra_ticks(&triangle, RGBA16, [0xef88_2c3f, modes], scissor)
        };
        let tall = draws(16, 0x0055_2078);
        within(tall - draws(4, 0x0055_2078), 2 * 122_649, 25);
        within(tall - draws(16, 0x0055_2038), 2 * 42_843, 26);
    }

    #[test]
    fn only_lines_and_pixels_inside_the_scissor_cost_time() {
        let clip = [0xed00_0000 | 32 << 14 | 16 << 2, 64 << 14 | 48 << 2];
        let cost = |edges, modes, scissor| extra_ticks(&edges, RGBA16, modes, scissor);
        let whole = rectangle([0, 320], [0, 240]);
        let inside = rectangle([32, 64], [16, 48]);
        let expected = cost(inside, OPAQUE, SCREEN);
        assert!(expected > 0);
        assert_eq!(cost(whole, OPAQUE, clip), expected);
        // Copy cycle includes the last column and line.
        let copied = rectangle([32, 63], [16, 47]);
        assert_eq!(cost(whole, COPY, clip), cost(copied, COPY, SCREEN));
        // This triangle covers the clip rectangle completely.
        assert_eq!(cost(right_triangle(240), OPAQUE, clip), expected);
        // Interlace draws every other line.
        for odd in 0..2 {
            let field = [clip[0], clip[1] | 1 << 25 | odd << 24];
            assert_eq!(cost(whole, OPAQUE, field) * 2, expected);
        }
        for outside in [
            rectangle([64, 90], [16, 48]),
            rectangle([32, 64], [48, 60]),
            rectangle([40, 32], [16, 48]),
            right_triangle(30),
        ] {
            assert_eq!(cost(outside, OPAQUE, clip), 0);
        }
    }

    #[test]
    fn mirrored_and_split_edges_cover_the_same_pixels() {
        let cost = |edges| extra_ticks(&edges, RGBA16, OPAQUE, SCREEN);
        // Major edge on the right, its other side widening to the left.
        let right_major = [
            [0x0800_0000 | 64 * 4, 64 * 4 << 16],
            [0, 0],
            [100 << 16, 0],
            [100 << 16, 0xffff_0000],
        ];
        // The same picture mirrored, with the same slope below YM = 32.
        let left_major = [
            [0x0880_0000 | 64 * 4, 32 * 4 << 16],
            [132 << 16, 0x0001_0000],
            [100 << 16, 0],
            [100 << 16, 0x0001_0000],
        ];
        assert!(cost(right_major) > 0);
        assert_eq!(cost(right_major), cost(left_major));
        // With the direction bit reversed no span is open.
        let mut closed = left_major;
        closed[0][0] ^= 1 << 23;
        assert_eq!(cost(closed), 0);
    }

    #[test]
    fn a_triangle_split_between_transfers_costs_the_same() {
        let modes = [OPAQUE, SCREEN, RGBA16];
        let list: Vec<[u32; 2]> = modes
            .into_iter()
            .chain(right_triangle(240))
            .chain([[0xe900_0000, 0]])
            .collect();
        let finish = |cuts: &[usize]| {
            let mut dp = Dpc {
                output: RdpOutput::Host,
                ..Dpc::default()
            };
            let mut write = |register, value, tick| {
                let fetch = |at: u32, _| {
                    let [high, low] = list[at as usize / 8];
                    Some((u64::from(high) << 32 | u64::from(low)).to_be_bytes())
                };
                let time = GuestTime::from_ticks(tick);
                let from = Submitter::Cpu.into();
                assert!(dp.write(register, value, time, fetch, from, None));
                dp.stage = OutputStage::Idle;
                dp.advance(time);
            };
            write(0, 0, 0);
            for (i, &cut) in cuts.iter().chain([&list.len()]).enumerate() {
                write(4, cut as u32 * 8, 1 + 1_000 * i as u64);
            }
            dp.next_due().unwrap() - 1_000 * cuts.len() as u64
        };
        let whole = finish(&[]);
        assert!(whole > 45_000);
        for cut in 4..7 {
            // Only when the last words arrive can differ.
            assert!(finish(&[cut]).abs_diff(whole) < 100, "cut at {cut}");
        }
    }
}
