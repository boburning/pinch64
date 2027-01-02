// SPDX-License-Identifier: GPL-3.0-or-later

//! Service of triangles and of rectangles outside fill cycle, in guest CPU
//! clocks. Like [`fill`](super::fill), only the completion estimate uses it.

/// A row's cost in sixteenths of a guest CPU tick: fixed, then per pixel.
type Row = (u64, u64);

/// N64Research ac4def44 rdp_timing_005, NTSC, VI off, RDRAM lists: the
/// `rect` cases less case 0's empty list and the command's issue, at widths
/// 8 to 320. Each pair is the line with the least squared relative error,
/// which stays within 12% of all of them. The depth pairs use `zpass`
/// cases, so each test passes. Indexed by
/// `[two-cycle][32-bit][depth][image read]`.
const ROWS: [[[[Row; 2]; 2]; 2]; 2] = [
    [
        [[(322, 24), (686, 47)], [(860, 65), (1_283, 83)]],
        [[(330, 42), (957, 110)], [(681, 102), (1_431, 187)]],
    ],
    [
        [[(167, 50), (782, 49)], [(930, 63), (1_369, 80)]],
        [[(408, 48), (636, 95)], [(674, 100), (1_062, 152)]],
    ],
];

/// The `copy` cases in the same way, at 16 bits. Within 18%.
const COPY: Row = (320, 13);

/// What a line with pixels costs a triangle over [`ROWS`] when it uses depth
/// or reads a 16-bit image, in sixteenths of a tick. Indexed by
/// `[two-cycle][no depth, compare alone, update][image read]`. The rectangles
/// behind `ROWS` lie on top of each other, which costs the console less.
///
/// Whole RCP clocks (24 sixteenths), chosen for N64Research ac4def44's game
/// triangles in their own lists (task_timing v89 two-cycle, v107 one-cycle)
/// and its strips (v107), and for parts of game lists (v51). The smallest
/// game triangles leave no room for a fixed cost beside it. 32-bit color was
/// not measured. Compare alone has its own cost only where it was: in two
/// cycles with image read. There 8 and 0 favor triangles that pass the depth
/// test. All the v51 parts, failing ones included, would fit 0 to -2 and -6 to -7.
const TRIANGLE_LINE: [[[u64; 2]; 3]; 2] = [
    [[0, 12 * 24], [12 * 24, 6 * 24], [12 * 24, 6 * 24]],
    [[0, 12 * 24], [8 * 24, 0], [8 * 24, 8 * 24]],
];

/// Sixteenths of a tick in an RCP clock.
const RCP_CLOCK: u64 = 24;

/// RCP clocks for a triangle's line wholly beside the scissor, at any width.
/// N64Research ac4def44 `hw/v48_ntsc_001.txt`: 10.95 to 11.12.
const HIDDEN_LINE: u64 = 11;

/// RCP clocks for each line of a triangle above the scissor, at any width.
/// N64Research ac4def44 `hw/v50_ntsc_001.txt`: 9.0. Lines below are free.
const LINE_ABOVE: u64 = 9;

/// RCP clocks that the start of a triangle's first line saves of the lines
/// above. Indexed by `[depth][image read]`, from the same file. Depth without
/// image read was not measured.
const ABOVE_OVERLAP: [[u64; 2]; 2] = [[7, 36], [45, 45]];

/// What the start of a line saves of the pixels it walks in front of the
/// scissor, in pixels. Indexed the same way. The values are the study's. In
/// N64Research ac4def44 `hw/v47_ntsc_001.txt` and `hw/v48_ntsc_001.txt` the
/// saving against lines without a hidden part depends on where the line lies:
/// -2 to 17 for the first, 14 to 47
/// for the second and up to 34 for the last, in two cycles. Depth without
/// image read was not measured.
const WALK_OVERLAP: [[u64; 2]; 2] = [[0, 15], [6, 21]];

/// Whether a triangle loses less than other draws while the VI reads the
/// picture: in two cycles without depth. The 25 such triangles of a game's
/// list, most of them large and opaque, take 69,468 ticks alone and 73,060 with
/// the VI on (N64Research ac4def44, `hw/task_timing_v88_ntsc_001.txt`). In one
/// cycle, small triangles without depth lose 5 to 16% (`hw/v45_ntsc_001.txt`).
pub(super) fn light_triangle(modes: [u32; 2]) -> bool {
    modes[0] >> 20 & 3 == 1 && modes[1] & 0x30 == 0
}

/// Whether a triangle only writes the color image: a [`light_triangle`]
/// without image read.
pub(super) fn plain_triangle(modes: [u32; 2]) -> bool {
    light_triangle(modes) && modes[1] & 0x40 == 0
}

/// Time after issue for a triangle or rectangle: what it draws, and what the
/// scissor hides of a triangle. The hidden part does not use RDRAM. `edges`
/// holds a triangle's first four doublewords and only the first is used for a
/// rectangle.
pub(super) fn extra_ticks(
    edges: &[[u32; 2]; 4],
    color: [u32; 2],
    modes: [u32; 2],
    scissor: [u32; 2],
) -> (u64, u64) {
    let depth = usize::from(modes[1] & 0x30 != 0);
    let read = usize::from(modes[1] & 0x40 != 0);
    // Smaller color images were not measured. Charge them as 16-bit.
    let wide = usize::from(color[0] >> 19 & 3 == 3);
    let cycle = (modes[0] >> 20 & 3) as usize;
    let cost = match cycle {
        0..=1 => ROWS[cycle][wide][depth][read],
        2 => COPY,
        _ => return (0, 0),
    };
    let clip = Clip::new(scissor);
    if edges[0][0] >> 24 & 0x30 != 0 {
        let (rows, pixels) = rectangle(edges[0], cycle == 2, &clip);
        return ((rows * cost.0 + pixels * cost.1 + 8) / 16, 0);
    }
    let line = if cycle < 2 && wide == 0 {
        let depth = match modes[1] >> 4 & 3 {
            0 => 0,
            1 => 1,
            _ => 2,
        };
        TRIANGLE_LINE[cycle][depth][read]
    } else {
        0
    };
    // The pipeline takes a pixel in each RCP clock, or in two in two cycles.
    // Copy cycle takes the half of N64Research's model. It was not measured.
    let (rate, overlap) = match cycle {
        0 => (RCP_CLOCK, WALK_OVERLAP[depth][read]),
        1 => (2 * RCP_CLOCK, WALK_OVERLAP[depth][read]),
        _ => (RCP_CLOCK / 2, 0),
    };
    let drawn = triangle(edges, &clip, overlap);
    let above = if drawn.rows > 0 {
        (drawn.above * LINE_ABOVE).saturating_sub(ABOVE_OVERLAP[depth][read])
    } else {
        drawn.above * LINE_ABOVE
    };
    let hidden = drawn.walked * rate + (drawn.hidden * HIDDEN_LINE + above) * RCP_CLOCK;
    let shown = drawn.rows * cost.0 + drawn.pixels * cost.1 + drawn.covered * line;
    ((shown + 8) / 16, (hidden + 8) / 16)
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

/// Where a triangle's time goes.
#[derive(Default)]
struct Triangle {
    /// Lines drawn, those of them with pixels, and the pixels.
    rows: u64,
    covered: u64,
    pixels: u64,
    /// Pixels walked in front of the scissor, less what the lines' start saves.
    walked: u64,
    /// Lines wholly beside the scissor.
    hidden: u64,
    /// Lines above the scissor.
    above: u64,
}

/// The RDP walks the edges on every quarter line and draws from the leftmost
/// to the rightmost place they reach in a line. It starts at the major edge,
/// also when that is outside the scissor, and stops at the scissor's far side.
/// XH and XM hold at the top of YH's line, XL at YM (Commands rev. 5947).
fn triangle(edges: &[[u32; 2]; 4], clip: &Clip, overlap: u64) -> Triangle {
    // Signed fields: 14-bit lines in quarters, 28-bit columns with 16
    // fraction bits and 30-bit changes of those per line.
    let line = |word: u32| i64::from((word << 18) as i32 >> 18);
    let (low, middle, high) = (
        line(edges[0][0]),
        line(edges[0][1] >> 16),
        line(edges[0][1]),
    );
    let slope = |edge: [u32; 2]| (edge[1] << 2) as i32 >> 2;
    let at = |edge: [u32; 2], origin: i64, y: i64| {
        let x = (edge[0] << 4) as i32 >> 4;
        i64::from(x) + ((i64::from(slope(edge)) * (y - origin)) >> 2)
    };
    let top = high & !3;
    let from_left = edges[0][0] & 1 << 23 != 0;
    // The quarter line on which the major edge is farthest out.
    let outer = if from_left == (slope(edges[2]) < 0) {
        3
    } else {
        0
    };
    let bounds = [clip.x[0] << 16, clip.x[1] << 16];
    let mut total = Triangle::default();
    if high >= low || clip.x[0] >= clip.x[1] {
        return total;
    }
    let (first, limit) = (high >> 2, (low + 3) >> 2);
    total.above = (limit.min(clip.y[0]) - first).max(0) as u64;
    // Of the quarter lines from `line` on, `step` apart: where the drawn ones
    // reach, how many are drawn, and whether the edges leave the scissor on the
    // same side on all of them, those above YH and below YL included.
    let reach = |line: i64, step: usize| {
        let mut span: Option<[i64; 2]> = None;
        let mut drawn = 0;
        let [mut before, mut after] = [true; 2];
        for y in (line..line + 4).step_by(step) {
            let major = at(edges[2], top, y);
            let minor = if y < middle {
                at(edges[3], top, y)
            } else {
                at(edges[1], middle, y)
            };
            before &= major.max(minor) < bounds[0];
            after &= major.min(minor) >= bounds[1];
            let (left, right) = if from_left {
                (major, minor)
            } else {
                (minor, major)
            };
            // Accu64 101949ce ZWE1: a line whose edges coincide still takes
            // the cost of a line. Edges that cross were not measured and take
            // none. As in paraLLEl-RDP, edges compare in whole quarter pixels.
            if (high..low).contains(&y) && left >> 14 <= right >> 14 {
                let [first, last] = span.unwrap_or([left, right]);
                span = Some([first.min(left), last.max(right)]);
                drawn += 1;
            }
        }
        (span, before || after, drawn)
    };
    for row in clip.rows(first, limit) {
        let line = row * 4;
        // An edge moves one way between two corners. If the outer quarter
        // lines are drawn there, they reach as far as all four.
        let (span, beside, _) = (line + 4 <= middle || middle <= line)
            .then(|| reach(line, 3))
            .filter(|&(_, _, drawn)| drawn == 2)
            .unwrap_or_else(|| reach(line, 1));
        let Some(span) = span else { continue };
        if beside {
            total.hidden += 1;
            continue;
        }
        let [left, right] = span.map(|x| x.clamp(bounds[0], bounds[1]));
        let pixels = ((right - left + 0x8000) >> 16) as u64;
        let start = at(edges[2], top, row * 4 + outer);
        let [first, last, start] = [left, right, start].map(|x| x >> 16);
        let length = if from_left {
            last - start
        } else {
            start - first
        };
        // The RDP counts these pixels in 12 bits. Where the edges cross just
        // outside the scissor, a line can end behind its start, and the count
        // goes all the way round. N64Research ac4def44 found it so
        // (`REPORT_en.md`, `hw/task_timing_v48_ntsc_001.txt`): 9 lines among
        // 1,634 triangles take 8,106 to 8,289 RCP clocks more in two cycles.
        let walk = length.rem_euclid(1 << 12) as u64;
        total.rows += 1;
        total.pixels += pixels;
        total.covered += u64::from(pixels > 0);
        total.walked += walk.saturating_sub((last - first) as u64 + overlap);
    }
    total
}

#[cfg(test)]
mod tests {
    use crate::dp::texture::COMMAND_TICKS;
    use crate::dp::{Dpc, GuestTime, OutputStage, RdpOutput, Submitter};

    const RGBA16: [u32; 2] = [0xff10_013f, 0];
    const SCREEN: [u32; 2] = [0xed00_0000, 0x0050_03c0];
    const OPAQUE: [u32; 2] = [0xef00_0000, 0];
    const COPY: [u32; 2] = [0xef20_0000, 0];
    const DEPTH: [u32; 2] = [0xef00_0000, 0x30];

    fn extra_ticks(
        edges: &[[u32; 2]; 4],
        color: [u32; 2],
        modes: [u32; 2],
        scissor: [u32; 2],
    ) -> u64 {
        let (drawn, hidden) = super::extra_ticks(edges, color, modes, scissor);
        drawn + hidden
    }

    /// N64Research's right triangle: legs of `size` pixels from the origin.
    fn right_triangle(size: u32) -> [[u32; 2]; 4] {
        [
            [0x0880_0000 | (size * 4), 0],
            [size << 16, 0xffff_0000],
            [0, 0],
            [size << 16, 0],
        ]
    }

    fn rectangle(x: [u32; 2], y: [u32; 2]) -> [[u32; 2]; 4] {
        let point = |x: u32, y: u32| (x << 14) | (y << 2);
        let far = 0xf600_0000 | point(x[1], y[1]);
        [[far, point(x[0], y[0])], [0; 2], [0; 2], [0; 2]]
    }

    /// The walk takes two quarter lines where it can. Here each line of random
    /// triangles, cut to itself, must be what its four quarter lines make it.
    #[test]
    fn a_line_reaches_as_far_as_its_four_quarter_lines() {
        let mut seed = 0x2545_f491_u64;
        let mut below = |bound: i64| {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            (seed >> 33) as i64 % bound
        };
        let (mut whole, mut cut) = (0, 0);
        for _ in 0..40_000 {
            let high = below(40);
            let middle = high + below(24);
            let low = middle + below(24);
            // Edges that start close together and turn by up to a few pixels a
            // line meet and cross in the middle of lines.
            let mut edge = || {
                let steep = 1 << (12 + below(8));
                [(20 << 16) + below(1 << 17), below(2 * steep) - steep]
            };
            let [lower, major, upper] = [edge(), edge(), edge()];
            let from_left = below(2) == 1;
            let command = [
                [
                    0x0800_0000 | u32::from(from_left) << 23 | low as u32,
                    (middle << 16 | high) as u32,
                ],
                lower.map(|word| word as u32),
                major.map(|word| word as u32),
                upper.map(|word| word as u32),
            ];
            let x = 14 + below(10);
            let x = [x, x + 1 + below(8)];
            for row in high >> 2..(low + 3) >> 2 {
                let walk = (row * 4..row * 4 + 4).map(|y| {
                    let at = |[x, slope]: [i64; 2], origin| x + ((slope * (y - origin)) >> 2);
                    let major = at(major, high & !3);
                    let minor = if y < middle {
                        at(upper, high & !3)
                    } else {
                        at(lower, middle)
                    };
                    let [left, right] = if from_left {
                        [major, minor]
                    } else {
                        [minor, major]
                    };
                    let drawn = high <= y && y < low && left >> 14 <= right >> 14;
                    (major, minor, drawn.then_some((left, right)))
                });
                let walk: Vec<_> = walk.collect();
                let drawn: Vec<_> = walk.iter().filter_map(|quarter| quarter.2).collect();
                let edges = || walk.iter().flat_map(|quarter| [quarter.0, quarter.1]);
                let beside =
                    edges().all(|at| at < x[0] << 16) || edges().all(|at| at >= x[1] << 16);
                let clip = super::Clip {
                    x,
                    y: [row, row + 1],
                    parity: None,
                };
                let found = super::triangle(&command, &clip, 0);
                let (mut rows, mut pixels) = (0, 0);
                if !drawn.is_empty() && !beside {
                    let clip = |at: i64| at.clamp(x[0] << 16, x[1] << 16);
                    let left = clip(drawn.iter().map(|span| span.0).min().unwrap());
                    let right = clip(drawn.iter().map(|span| span.1).max().unwrap());
                    (rows, pixels) = (1, ((right - left + 0x8000) >> 16) as u64);
                }
                let hidden = u64::from(!drawn.is_empty() && beside);
                assert_eq!(
                    (found.rows, found.pixels, found.hidden),
                    (rows, pixels, hidden),
                    "line {row} of {command:x?} in {x:?}"
                );
                whole += usize::from(drawn.len() == 4);
                cut += usize::from((1..4).contains(&drawn.len()));
            }
        }
        assert!(whole > 10_000 && cut > 10_000, "{whole} {cut}");
    }

    /// Compares a measurement that includes the command's issue.
    fn within(service: u64, measured: u64, percent: u64) {
        let ticks = service + COMMAND_TICKS;
        assert!(
            ticks.abs_diff(measured) * 100 <= measured * percent,
            "{ticks} ticks is over {percent}% from {measured}"
        );
    }

    /// When `list` ends if its transfer is extended at each of `cuts`,
    /// less the time those extensions wait.
    fn finish(list: &[[u32; 2]], cuts: &[usize]) -> u64 {
        let mut dp = Dpc {
            output: RdpOutput::Host,
            ..Dpc::default()
        };
        let mut write = |register, value, tick| {
            let fetch = |at: u32, _| {
                let [high, low] = list[at as usize / 8];
                Some(((u64::from(high) << 32) | u64::from(low)).to_be_bytes())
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
    }

    #[test]
    fn each_rate_is_near_its_console_rectangles() {
        // Ticks for the 32x32 and 320x240 cases of every mode: (median
        // clocks less case 0) * 3 / 2 / draws.
        for (two_cycle, wide, other, square, screen) in [
            (0_u32, 0_u32, 0x00_u32, 2_128, 120_114),
            (0, 0, 0x40, 4_367, 242_352),
            (0, 0, 0x30, 5_729, 345_654),
            (0, 0, 0x70, 7_750, 442_872),
            (0, 1, 0x00, 3_168, 207_342),
            (0, 1, 0x40, 8_974, 539_586),
            (0, 1, 0x30, 8_028, 540_936),
            (0, 1, 0x70, 14_506, 1_020_564),
            (1, 0, 0x00, 3_691, 236_394),
            (1, 0, 0x40, 5_296, 242_406),
            (1, 0, 0x30, 6_689, 329_688),
            (1, 0, 0x70, 8_684, 424_764),
            (1, 1, 0x00, 3_710, 237_402),
            (1, 1, 0x40, 7_477, 469_260),
            (1, 1, 0x30, 7_684, 538_866),
            (1, 1, 0x70, 11_791, 818_226),
        ] {
            let color = [RGBA16[0] | wide << 19, 0];
            let modes = [OPAQUE[0] | two_cycle << 20, other];
            let cost = |x, y| extra_ticks(&rectangle([0, x], [0, y]), color, modes, SCREEN);
            within(cost(32, 32), square, 12);
            within(cost(320, 240), screen, 12);
        }
        let copy =
            |x: u32, y: u32| extra_ticks(&rectangle([0, x - 1], [0, y - 1]), RGBA16, COPY, SCREEN);
        within(copy(32, 32), 1_272, 18);
        within(copy(320, 240), 73_584, 18);
        // Cases 447 and 450, not used for the rates: two-cycle, image read.
        let read = [OPAQUE[0] | 1 << 20, 0x40];
        let span = |x| extra_ticks(&rectangle([0, x], [0, 16]), RGBA16, read, SCREEN);
        within(span(320), 16_182, 3);
        within(span(280), 14_130, 3);
    }

    #[test]
    fn rectangle_rates_carry_over_to_console_triangles() {
        // N64Research rdp_timing_005 cases 366-369 and 378-381, none of
        // them used for the rates. Median clocks less case 0, for `k` draws.
        // All lie at one place, where depth costs the console less than at
        // the places behind `TRIANGLE_LINE`: the model is up to 21% long there.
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
            within(ticks, clocks * 3 / 2 / k, 22);
        }
    }

    /// A triangle `rows` lines high, `top` pixels wide on the first line and
    /// wider by `growth` on each next one.
    fn upright(rows: u32, top: u32, growth: u32) -> [[u32; 2]; 4] {
        let end = (16 + rows) * 4;
        let first = [0x0f80_0000 | end, (end << 16) | (16 * 4)];
        let left = [40 << 16, 0];
        [first, left, left, [(40 + top) << 16, growth << 16]]
    }

    #[test]
    fn triangle_strips_are_near_the_console() {
        // N64Research task_timing v107, one-cycle, VI off: RCP clocks for
        // strips of 30 and 8 lines, 1 and 8 pixels wide. They were measured
        // against No_Ops in the strips' place, so the 20 or 22 No_Ops of
        // 2.67 clocks each are added back.
        for (other, narrow, wide, short_narrow, short_wide) in [
            (0x40, 1_313 + 53, 1_732 + 53, 324 + 53, 441 + 53),
            (0x70, 1_960 + 59, 2_596 + 59, 493 + 59, 669 + 59),
            (0x30, 1_689 + 59, 2_282 + 59, 431 + 59, 593 + 59),
        ] {
            for (rows, width, clocks) in [
                (30, 1, narrow),
                (30, 8, wide),
                (8, 1, short_narrow),
                (8, 8, short_wide),
            ] {
                let modes = [OPAQUE[0], other];
                let ticks = extra_ticks(&upright(rows, width, 0), RGBA16, modes, SCREEN);
                within(ticks, clocks * 3 / 2, 18);
            }
        }
    }

    /// Both edges of [`upright`] moved by `slope` pixels a line.
    fn sheared(rows: u32, width: u32, slope: u32) -> [[u32; 2]; 4] {
        let mut edges = upright(rows, width, slope);
        edges[2][1] = slope << 16;
        edges
    }

    #[test]
    fn a_slanted_line_reaches_as_far_as_its_quarter_lines() {
        // Eight pixels a line are six between the first and last quarter.
        let modes = [OPAQUE[0] | 1 << 20, 0x70];
        let cost = |edges| extra_ticks(&edges, RGBA16, modes, SCREEN);
        for width in [4, 13, 32, 64] {
            assert_eq!(cost(sheared(8, width, 8)), cost(upright(8, width + 6, 0)));
        }
        // N64Research rdp_timing v36, `bar_shear8` less `bar_base`: RCP
        // clocks a triangle of that shape, 4 and 13 pixels wide. At 32 and
        // 64 pixels the console charges a third less than the model.
        for (width, clocks) in [(4, 843.7 - 708.9), (13, 1_057.7 - 932.7)] {
            let added = cost(sheared(8, width, 8)) - cost(upright(8, width, 0));
            let measured = clocks * 1.5;
            assert!((added as f64 / measured - 1.0).abs() < 0.3, "{added}");
        }
        // `sheared` starts at x = 40 on line 16: its first line reaches 50,
        // and the scissor cuts that to five pixels.
        let cut = [
            0xed00_0000 | (45 << 14) | (16 << 2),
            (320 << 14) | (17 << 2),
        ];
        let part = |edges, scissor| extra_ticks(&edges, RGBA16, modes, scissor);
        let line = |width| extra_ticks(&upright(1, width, 0), RGBA16, modes, SCREEN);
        assert_eq!(part(sheared(8, 4, 8), cut), line(5));
        for parity in 0..2 {
            let field = [SCREEN[0], SCREEN[1] | (1 << 25) | (parity << 24)];
            let half = part(sheared(8, 4, 8), field);
            // Rounding can take half a tick from each.
            assert!((half * 2).abs_diff(cost(sheared(8, 4, 8))) <= 1);
        }
    }

    #[test]
    fn a_line_is_as_wide_as_the_quarter_lines_that_are_open() {
        let modes = [OPAQUE[0] | 1 << 20, 0x70];
        let cost = |edges| extra_ticks(&edges, RGBA16, modes, SCREEN);
        // Left edge at x = 40. The right one is at 48, and after `middle`
        // quarters at `below`, both upright. One line, quarters high to low.
        let line = |high: u32, middle: u32, low: u32, below: u32| {
            let at = |quarter: u32| 16 * 4 + quarter;
            let first = [0x0f80_0000 | at(low), (at(middle) << 16) | at(high)];
            cost([first, [below << 16, 0], [40 << 16, 0], [48 << 16, 0]])
        };
        let whole = |width| cost(upright(1, width, 0));
        // The middle vertex inside the line: the wider part counts.
        assert_eq!(line(0, 2, 4, 60), whole(20));
        assert_eq!(line(0, 2, 4, 44), whole(8));
        // Closed after the middle: the open quarters count.
        assert_eq!(line(0, 1, 4, 30), whole(8));
        assert_eq!(line(0, 0, 4, 30), 0);
        // A partial line reaches only as far as its own quarters: eight
        // pixels a line are two between neighboring quarters.
        let slanted = |high: u32, low: u32| {
            let at = |quarter: u32| 16 * 4 + quarter;
            let first = [0x0f80_0000 | at(low), (at(low) << 16) | at(high)];
            cost([first, [0; 2], [40 << 16, 0], [48 << 16, 8 << 16]])
        };
        assert_eq!(slanted(0, 2), whole(10));
        assert_eq!(slanted(2, 4), whole(14));
    }

    #[test]
    fn runs_of_game_triangles_are_near_the_console_for_each_depth_access() {
        // N64Research rdp_timing v51: a game's two-cycle triangles, 24 to 75
        // from one place of its list, less the list with No_Ops in place of
        // all its triangles, whose 2.67 clocks are added back. RCP clocks a
        // triangle, and the means of its lines and pixels a line. These data
        // helped choose the rates. Of the 17 parts with one depth access
        // these are different shapes within 11%. The first of a list, 56
        // pixels wide, is 10% short. Five of small triangles are 22 to 33%
        // too long, and the last case here is one of those.
        for (other, rows, width, clocks, percent) in [
            (0x70, 22, 9, 2_285, 11),
            (0x70, 14, 3, 1_098, 11),
            (0x70, 11, 5, 960, 11),
            (0x30, 4, 2, 230, 11),
            (0x30, 5, 2, 291, 11),
            (0x50, 6, 2, 362, 11),
            (0x50, 5, 2, 298, 11),
            (0x70, 4, 1, 222, 25),
        ] {
            let modes = [OPAQUE[0] | 1 << 20, other];
            let ticks = extra_ticks(&upright(rows, width, 0), RGBA16, modes, SCREEN);
            within(ticks, clocks * 3 / 2, percent);
        }
    }

    #[test]
    fn small_triangles_at_random_places_stay_undercharged() {
        // N64Research v23, not used for the rates: RCP clocks per two-cycle
        // blended depth triangle, 8 lines high.
        let two_cycle = [OPAQUE[0] | 1 << 20, 0x70];
        for (top, growth, clocks) in [
            (4, 0, 719),  // upright
            (12, 0, 935), // the same
            (0, 1, 692),  // with an apex
            (0, 3, 901),  // the same
        ] {
            let ticks = extra_ticks(&upright(8, top, growth), RGBA16, two_cycle, SCREEN);
            within(ticks, clocks * 3 / 2, 18);
            assert!(ticks < clocks * 3 / 2);
        }
        // v22: three lines high and 8 wide, with only image read or depth.
        for (other, clocks, percent) in [(0x40, 190, 3), (0x30, 255, 23)] {
            let modes = [two_cycle[0], other];
            let ticks = extra_ticks(&upright(3, 8, 0), RGBA16, modes, SCREEN);
            within(ticks, clocks * 3 / 2, percent);
        }
        // v22: blended with depth in one cycle, one line high.
        let flat = extra_ticks(&upright(1, 4, 0), RGBA16, [OPAQUE[0], 0x70], SCREEN);
        within(flat, 134 * 3 / 2, 45);
        assert!(flat < 134 * 3 / 2);
    }

    #[test]
    fn opaque_and_32_bit_triangles_cost_what_a_rectangle_does() {
        let block = rectangle([40, 48], [16, 24]);
        let rgba32 = [RGBA16[0] | 1 << 19, 0];
        for (color, other) in [(RGBA16, 0), (rgba32, 0x40), (rgba32, 0x70)] {
            let cost = |edges| extra_ticks(edges, color, [OPAQUE[0], other], SCREEN);
            assert_eq!(cost(&upright(8, 8, 0)), cost(&block));
        }
    }

    #[test]
    fn blended_depth_triangles_are_near_a_second_console_source() {
        // Accu64 101949ce #1131 and #1132: 64 shaded, textured triangles,
        // each nearer than the last, 64 pixels wide at the top. The
        // contrasts in Count remove the clears and the rest of the list.
        let draws = |rows: u32, modes: u32| {
            let end = (16 + rows) * 4;
            let triangle = [
                [0x0f80_0000 | end, (end << 16) | (16 * 4)],
                [8 << 16, 0],
                [8 << 16, 0],
                [72 << 16, 0u32.wrapping_sub((64 << 16) / rows)],
            ];
            let scissor = [0xed00_0000, 0x0040_01c0];
            64 * extra_ticks(&triangle, RGBA16, [0xef88_2c3f, modes], scissor)
        };
        let tall = draws(16, 0x0055_2078);
        within(tall - draws(4, 0x0055_2078), 2 * 122_649, 21);
        // `TRIANGLE_LINE` is larger without the image read, so this
        // difference is further off than the total.
        within(tall - draws(16, 0x0055_2038), 2 * 42_843, 37);
    }

    #[test]
    fn a_line_with_coincident_edges_takes_the_cost_of_a_line() {
        // Accu64 101949ce ZWE1, VI closed: raw MI.DP for 24 triangles of 64
        // lines less the same with 16, blended with depth compare.
        let cost = |rows: u32| {
            let end = (8 + rows) * 4;
            let edge = [40 << 16, 0];
            let first = [0x0f80_0000 | end, (end << 16) | (8 * 4)];
            24 * extra_ticks(
                &[first, edge, edge, edge],
                RGBA16,
                [OPAQUE[0], 0x50],
                SCREEN,
            )
        };
        within(cost(64) - cost(16), 2 * 44_740, 5);
    }

    #[test]
    fn only_lines_and_pixels_inside_the_scissor_cost_time() {
        let clip = [0xed00_0000 | (32 << 14) | (16 << 2), (64 << 14) | (48 << 2)];
        let cost = |edges, modes, scissor| extra_ticks(&edges, RGBA16, modes, scissor);
        let whole = rectangle([0, 320], [0, 240]);
        let inside = rectangle([32, 64], [16, 48]);
        let expected = cost(inside, OPAQUE, SCREEN);
        assert!(expected > 0);
        assert_eq!(cost(whole, OPAQUE, clip), expected);
        // Copy cycle includes the last column and line.
        let copied = rectangle([32, 63], [16, 47]);
        assert_eq!(cost(whole, COPY, clip), cost(copied, COPY, SCREEN));
        let empty = [0xed00_0000 | (32 << 14), (32 << 14) | (48 << 2)];
        assert_eq!(cost(right_triangle(240), OPAQUE, empty), 0);
        // Interlace draws every other line.
        for odd in 0..2 {
            let field = [clip[0], clip[1] | (1 << 25) | (odd << 24)];
            assert_eq!(cost(whole, OPAQUE, field) * 2, expected);
        }
        for outside in [
            rectangle([64, 90], [16, 48]),
            rectangle([32, 64], [48, 60]),
            rectangle([40, 32], [16, 48]),
        ] {
            assert_eq!(cost(outside, OPAQUE, clip), 0);
        }
    }

    /// Eight lines from line 64 on between two edges that move `slope` pixels
    /// a line, with the major edge on the left or on the right.
    fn parts(
        [left, right, slope]: [i32; 3],
        from_left: bool,
        scissor: [u32; 2],
        modes: [u32; 2],
    ) -> (u64, u64) {
        let first = [
            0x0800_0000 | u32::from(from_left) << 23 | (72 * 4),
            ((72 * 4) << 16) | (64 * 4),
        ];
        let [left, right] = [left, right].map(|x| [(x << 16) as u32, (slope << 16) as u32]);
        let (major, minor) = if from_left {
            (left, right)
        } else {
            (right, left)
        };
        let color = [0xff10_027f, 0];
        super::extra_ticks(&[first, minor, major, minor], color, modes, scissor)
    }

    fn block(edges: [i32; 3], from_left: bool, scissor: [u32; 2], modes: [u32; 2]) -> u64 {
        let (drawn, hidden) = parts(edges, from_left, scissor, modes);
        drawn + hidden
    }

    const BLENDED: [u32; 2] = [OPAQUE[0], 0x40];
    const TWO_CYCLE_DEPTH: [u32; 2] = [OPAQUE[0] | 1 << 20, 0x70];

    #[test]
    fn pixels_beside_the_scissor_take_console_time_from_the_major_edge() {
        // N64Research rdp_timing v48, VI off, scissor from 128 to 512: RCP
        // clocks for 4,096 lines that show 16 pixels.
        let scissor = [0xed00_0000 | (128 << 14), (512 << 14) | (480 << 2)];
        for (modes, percent, near, far) in [
            (OPAQUE, 12, [396_963, 343_215], [1_183_155, 1_129_647]),
            (BLENDED, 28, [465_063, 390_603], [1_251_579, 1_175_235]),
            (
                TWO_CYCLE_DEPTH,
                11,
                [871_899, 813_639],
                [2_447_367, 2_381_499],
            ),
        ] {
            let cost = |left, right, from_left| block([left, right, 0], from_left, scissor, modes);
            for (hidden, clocks) in [(64, near), (256, far)] {
                // Hidden in front of the scissor.
                let service = cost(128 - hidden, 144, true);
                assert_eq!(cost(496, 512 + hidden, false), service);
                for clocks in clocks {
                    within(service, clocks * 3 / 2 / 512, percent);
                }
                // Behind it, where nothing is walked.
                assert_eq!(cost(128 - hidden, 144, false), cost(128, 144, false));
                assert_eq!(cost(496, 512 + hidden, true), cost(496, 512, true));
                // Nothing shows: 44,859 to 45,567 clocks on either side.
                for [left, right] in [[96 - hidden, 96], [544, 544 + hidden]] {
                    for from_left in [false, true] {
                        within(cost(left, right, from_left), 45_213 * 3 / 2 / 512, 4);
                    }
                }
            }
        }
    }

    #[test]
    fn edges_on_the_scissor_and_slanted_ones_take_console_time() {
        // The same log. Its cases outleft64_touch and outright64_touch, then
        // slant_cutleft64, slantneg_cutleft64 and slant_cutright64: RCP clocks
        // with the major edge on the left and on the right. The wide limits are
        // for what is drawn: with nothing walked, blended slanted lines are up
        // to 29% too long here and two-cycle ones with depth up to 38%.
        let scissor = [0xed00_0000 | (128 << 14), (512 << 14) | (480 << 2)];
        for (modes, percent, clocks) in [
            (
                OPAQUE,
                18,
                [
                    [277_671, 48_423],
                    [44_871, 44_871],
                    [368_331, 125_715],
                    [374_811, 123_543],
                    [146_523, 364_143],
                ],
            ),
            (
                BLENDED,
                30,
                [
                    [308_595, 122_727],
                    [44_907, 44_895],
                    [444_843, 235_899],
                    [436_275, 246_315],
                    [329_331, 418_215],
                ],
            ),
            (
                TWO_CYCLE_DEPTH,
                40,
                [
                    [678_063, 238_611],
                    [45_471, 45_507],
                    [861_831, 361_311],
                    [869_991, 368_512],
                    [507_531, 852_327],
                ],
            ),
        ] {
            for (edges, clocks) in [
                [64, 128, 0],
                [512, 576, 0],
                [56, 136, 2],
                [72, 152, -2],
                [488, 568, 2],
            ]
            .into_iter()
            .zip(clocks)
            {
                for (from_left, clocks) in [true, false].into_iter().zip(clocks) {
                    let service = block(edges, from_left, scissor, modes);
                    within(service, clocks * 3 / 2 / 512, percent);
                }
            }
        }
        // The column that holds the edge counts whole.
        let from = |left: i32| {
            let edges = [
                [0x0880_0000 | (72 * 4), ((72 * 4) << 16) | (64 * 4)],
                [0; 2],
                [left as u32, 0],
                [144 << 16, 0],
            ];
            super::extra_ticks(&edges, RGBA16, OPAQUE, scissor).1
        };
        assert_eq!(from((128 << 16) + 0xe000), 0);
        assert_eq!(from((127 << 16) + 0xe000), 12);
        assert_eq!(from((126 << 16) + 0x2000), 24);
        // The start of a line is the outer end of the major edge. With 8 pixels
        // a line that is 6 beyond its first quarter line, or on it.
        for ([left, right, slope], pixels) in [
            // 228 pixels in front of the scissor in the first line.
            ([-100, 200, 8], 8 * 228 - 8 * 28),
            // 128 + 36 + 6 there.
            ([-36, 264, -8], 8 * 170 + 8 * 28),
        ] {
            let mirrored = [640 - right, 640 - left, -slope];
            for (edges, from_left) in [([left, right, slope], true), (mirrored, false)] {
                let (_, hidden) = parts(edges, from_left, scissor, OPAQUE);
                assert_eq!(hidden, pixels * 3 / 2, "{edges:?}");
            }
        }
    }

    #[test]
    fn lines_above_the_scissor_take_console_time() {
        // N64Research rdp_timing v50, VI off: RCP clocks for 256 triangles of
        // 16 pixels a line, 8 lines of them inside and 0, 16 or 64 above.
        for (modes, percent, clocks) in [
            (OPAQUE, 13, [68_812, 104_055, 213_948]),
            (BLENDED, 13, [155_535, 178_212, 286_684]),
            (TWO_CYCLE_DEPTH, 20, [228_099, 251_956, 358_236]),
        ] {
            let cost = |rows, top: u32| {
                let scissor = [0xed00_0000 | (top << 2), SCREEN[1]];
                extra_ticks(&upright(rows, 16, 0), RGBA16, modes, scissor)
            };
            for (above, clocks) in [0, 16, 64].into_iter().zip(clocks) {
                within(cost(8 + above, 16 + above), clocks * 3 / 2 / 256, percent);
            }
            // None inside.
            for (above, clocks) in [(16, 40_875), (64, 151_467)] {
                within(cost(above, 200), clocks * 3 / 2 / 256, 9);
            }
        }
        // Lines below cost nothing.
        let scissor = [SCREEN[0], (320 << 14) | (24 << 2)];
        let cost = |rows, scissor| extra_ticks(&upright(rows, 16, 0), RGBA16, OPAQUE, scissor);
        assert_eq!(cost(64, scissor), cost(8, SCREEN));
    }

    #[test]
    fn a_line_that_ends_behind_its_start_is_walked_all_the_way_round() {
        // One quarter line is open, just right of the scissor. The other edge
        // moves back inside on the next ones, where the edges have crossed.
        // Such lines take 8,106 to 8,289 RCP clocks in N64Research's
        // task_timing v48, beyond the model of that time.
        let sliver = |slope: i32| {
            let end = 64 * 4 + 1;
            let edges = [
                [0x0880_0000 | end, ((68 * 4) << 16) | (64 * 4)],
                [0; 2],
                [321 << 16, 0],
                [322 << 16, (slope << 16) as u32],
            ];
            extra_ticks(&edges, RGBA16, TWO_CYCLE_DEPTH, SCREEN) * 2 / 3
        };
        assert!((8_106..=8_289).contains(&sliver(-8)), "{}", sliver(-8));
        // Beside the scissor on all four quarter lines, it is not drawn.
        assert_eq!(sliver(0), 11);
        // The same at the left limit, from the right.
        let scissor = [0xed00_0000 | (16 << 14), SCREEN[1]];
        let mirrored = [
            [0x0800_0000 | (64 * 4 + 1), ((68 * 4) << 16) | (64 * 4)],
            [0; 2],
            [(15 << 16) - 1, 0],
            [(14 << 16) - 1, 8 << 16],
        ];
        let clocks = extra_ticks(&mirrored, RGBA16, TWO_CYCLE_DEPTH, scissor) * 2 / 3;
        assert!((8_106..=8_289).contains(&clocks), "{clocks}");
    }

    #[test]
    fn mirrored_and_split_edges_cover_the_same_pixels() {
        let cost = |edges| extra_ticks(&edges, RGBA16, OPAQUE, SCREEN);
        // Major edge on the right, its other side widening to the left.
        let right_major = [
            [0x0800_0000 | (64 * 4), (64 * 4) << 16],
            [0, 0],
            [100 << 16, 0],
            [100 << 16, 0xffff_0000],
        ];
        // The same picture mirrored, with the same slope below YM = 32.
        let left_major = [
            [0x0880_0000 | (64 * 4), (32 * 4) << 16],
            [132 << 16, 0x0001_0000],
            [100 << 16, 0],
            [100 << 16, 0x0001_0000],
        ];
        assert!(cost(right_major) > 0);
        assert_eq!(cost(right_major), cost(left_major));
        // Unused high bits of the edge words are ignored.
        let mut marked = left_major;
        for edge in &mut marked[1..] {
            edge[0] ^= 0xf000_0000;
            edge[1] ^= 0xc000_0000;
        }
        assert_eq!(cost(marked), cost(left_major));
        // Partial first and last lines count as lines.
        let bar = |high: i32, low: i32| {
            let word = |y: i32| y as u32 & 0x3fff;
            let first = [0x0880_0000 | word(low), (word(low) << 16) | word(high)];
            cost([first, [0; 2], [0; 2], [320 << 16, 0]])
        };
        // Ten lines above the screen take 90 RCP clocks, less the 7 saved.
        assert!((bar(-40, 40) - bar(0, 40)).abs_diff(83 * 3 / 2) <= 1);
        assert_eq!(bar(40, 42), bar(40, 44));
        assert_eq!(bar(43, 46), bar(40, 48));
        assert_eq!(bar(44, 40), 0);
        // Edges may cross by a fraction of a quarter pixel, as at an apex.
        let crossed = |by: u32| {
            let first = [0x0880_0000 | (64 * 4), (64 * 4) << 16];
            cost([first, [0; 2], [(100 << 16) + by, 0], [100 << 16, 0]])
        };
        assert!(crossed(0) > 0);
        assert_eq!(crossed(1), crossed(0));
        assert_eq!(crossed(0x4000), 0);
        // With the direction bit reversed no span is open.
        // The edges start a pixel apart, as a line where they meet has a cost.
        let mut closed = left_major;
        closed[0][0] ^= 1 << 23;
        closed[3][0] += 1 << 16;
        assert_eq!(cost(closed), 0);
    }

    #[test]
    fn texture_rectangles_take_their_drawing_time() {
        let finish = |draw: &[[u32; 2]], modes| {
            let mut list = vec![modes, SCREEN, RGBA16];
            list.extend(draw);
            list.push([0xe900_0000, 0]);
            finish(&list, &[])
        };
        let [far, near] = rectangle([10, 74], [20, 52])[0];
        for modes in [OPAQUE, COPY] {
            let time = extra_ticks(
                &[[far, near], [0; 2], [0; 2], [0; 2]],
                RGBA16,
                modes,
                SCREEN,
            );
            assert!(time > 1_000);
            let empty = finish(&[[0; 2]], modes);
            for opcode in [0x24, 0x25] {
                let draw = [[(opcode << 24) | (far & 0xff_ffff), near], [0, 0x0400_0400]];
                assert_eq!(finish(&draw, modes), empty + time);
            }
        }
    }

    #[test]
    fn a_triangle_split_between_transfers_costs_the_same() {
        let modes = [OPAQUE, SCREEN, RGBA16];
        let list: Vec<[u32; 2]> = modes
            .into_iter()
            .chain(right_triangle(240))
            .chain([[0xe900_0000, 0]])
            .collect();
        let whole = finish(&list, &[]);
        assert!(whole > 45_000);
        for cut in 4..7 {
            // Only when the last words arrive can differ.
            assert!(finish(&list, &[cut]).abs_diff(whole) < 100, "cut at {cut}");
        }
    }
}
