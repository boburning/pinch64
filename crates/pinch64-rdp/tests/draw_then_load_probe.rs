// SPDX-License-Identifier: GPL-3.0-or-later

//! Disposable Vulkan experiment for batching a draw followed by a TMEM load.
//!
//! All routes execute the same guest command stream. The serial route requests
//! host visibility after FILL. The flush route drains backend work into GPU
//! submissions before enqueueing the load, with a host visibility wait after
//! both commands. The grouped route uses only the final wait. The fixtures
//! derive FILL color/edges from N64brew RDP/Commands rev. 5947 as in `fill.rs`,
//! the seventh tile's TLUT word placement from `texel_formats.rs` and its cited
//! libdragon/angrylion, and FILL hidden-bit behavior from the repeater64 hardware
//! case documented in `guest_submission.rs`. All tested tile rows are 8-byte
//! aligned, even-numbered, and fully covered.

#![cfg(feature = "probe-host-flush")]

mod common;

use common::*;
use pinch64_rdp::{Rdp, TMEM_BYTES};

const FRAMEBUFFER: u32 = 0x0010_0000;
const TEXTURE: u32 = 0x0020_0000;
const WIDTH: u32 = 32;
const FILL_EVEN: u16 = 0xf801;
const FILL_ODD: u16 = 0x07c0;
const FILLED: [u16; 4] = [FILL_EVEN, FILL_ODD, FILL_EVEN, FILL_ODD];
const DISJOINT: [u16; 4] = [0x021f, 0xfffe, 0x1157, 0xafc0];
const SENTINEL: u16 = 0x5a5a;
const GUARD_START: usize = (FRAMEBUFFER - WIDTH * 2) as usize;
const GUARDED_BYTES: usize = 3 * WIDTH as usize * 2;
const PALETTE_OFFSET: usize = 0x800;

#[derive(Clone, Copy)]
enum Scenario {
    DisjointTile,
    FramebufferTile,
    FramebufferPalette,
    FramebufferOffsetTile,
}

impl Scenario {
    fn commands(self) -> [[u32; 2]; 4] {
        let (base, width, start) = match self {
            Self::DisjointTile => (TEXTURE, 4, 0),
            Self::FramebufferTile | Self::FramebufferPalette => (FRAMEBUFFER, WIDTH, 0),
            // An image addressing four leading texels before the framebuffer.
            // Loading source s=4..7 reads the four pixels at the framebuffer base.
            Self::FramebufferOffsetTile => (FRAMEBUFFER - 8, WIDTH, 4),
        };
        let (tile, load) = if matches!(self, Self::FramebufferPalette) {
            (
                set_tile(FORMAT_I, SIZE_4, 0, (PALETTE_OFFSET / 8) as u32, 7),
                load_tlut(7, 0, 0, px(3), 0),
            )
        } else {
            (
                set_tile(FORMAT_RGBA, SIZE_16, 1, 0, 0),
                load_tile(0, px(start), 0, px(start + 3), 0),
            )
        };
        [
            sync_pipe(),
            set_texture_image(FORMAT_RGBA, SIZE_16, width, base),
            tile,
            load,
        ]
    }

    fn expected_words(self) -> [u16; 4] {
        match self {
            Self::DisjointTile => DISJOINT,
            _ => FILLED,
        }
    }

    fn load_words(self, tmem: &[u8]) -> [u16; 4] {
        std::array::from_fn(|index| {
            let at = if matches!(self, Self::FramebufferPalette) {
                PALETTE_OFFSET + index * 8
            } else {
                index * 2
            };
            u16::from_be_bytes([tmem[at], tmem[at + 1]])
        })
    }
}

#[derive(Debug, PartialEq, Eq)]
struct Readback {
    tmem: Vec<u8>,
    color: Vec<u8>,
    hidden: Vec<u8>,
}

fn initial_rdram(rdp: &mut Rdp) {
    let wallpaper: Vec<_> = SENTINEL.to_be_bytes().repeat(GUARDED_BYTES / 2);
    let source: Vec<_> = DISJOINT.into_iter().flat_map(u16::to_be_bytes).collect();
    {
        let mut access = rdp.rdram().unwrap();
        access.write(GUARD_START, &wallpaper).unwrap();
        access.write(TEXTURE as usize, &source).unwrap();
    }
    rdp.write_hidden_rdram(GUARD_START / 2, &vec![0b01; GUARDED_BYTES / 2])
        .unwrap();
}

#[derive(Clone, Copy)]
enum Boundary {
    WaitAfterDraw,
    FlushAfterDraw,
    Group,
}

fn draw_then_load(scenario: Scenario, boundary: Boundary) -> Readback {
    let mut rdp = renderer();
    initial_rdram(&mut rdp);
    submit(
        &mut rdp,
        &[
            set_color_image(FORMAT_RGBA, SIZE_16, WIDTH, FRAMEBUFFER),
            set_scissor(0, 0, px(WIDTH - 1), px(2)),
            set_other_modes_cycle(CYCLE_FILL),
            set_fill_color(u32::from(FILL_EVEN) << 16 | u32::from(FILL_ODD)),
            fill_rectangle(0, 0, px(3), 0),
        ],
    );
    match boundary {
        Boundary::WaitAfterDraw => {
            assert_eq!(pixel16(&mut rdp, FRAMEBUFFER, WIDTH, 0, 0), FILL_EVEN);
        }
        Boundary::FlushAfterDraw => rdp.probe_flush().unwrap(),
        Boundary::Group => {}
    }
    submit(&mut rdp, &scenario.commands());
    readback(&mut rdp, FILLED)
}

fn readback(rdp: &mut Rdp, fill: [u16; 4]) -> Readback {
    let tmem = rdp.tmem().unwrap();
    let mut color = vec![0; GUARDED_BYTES];
    let mut source = [0; 8];
    {
        let access = rdp.rdram().unwrap();
        access.read(GUARD_START, &mut color).unwrap();
        access.read(TEXTURE as usize, &mut source).unwrap();
    }
    assert_eq!(source, DISJOINT.map(u16::to_be_bytes).concat().as_slice());
    let mut hidden = vec![0; GUARDED_BYTES / 2];
    rdp.read_hidden_rdram(GUARD_START / 2, &mut hidden).unwrap();
    assert_eq!(tmem.len(), TMEM_BYTES);
    let expected_color = (0..GUARDED_BYTES / 2)
        .flat_map(|index| {
            let expected = if (WIDTH as usize..WIDTH as usize + 4).contains(&index) {
                fill[index - WIDTH as usize]
            } else {
                SENTINEL
            };
            expected.to_be_bytes()
        })
        .collect::<Vec<_>>();
    let mut expected_hidden = vec![0b01; GUARDED_BYTES / 2];
    let fill_hidden = fill.map(|word| (word & 1) as u8 * 3);
    expected_hidden[WIDTH as usize..WIDTH as usize + 4].copy_from_slice(&fill_hidden);
    assert_eq!(color, expected_color, "fill and its guard pixels");
    assert_eq!(hidden, expected_hidden, "fill and its guard hidden values");
    Readback {
        tmem,
        color,
        hidden,
    }
}

fn same_batch(scenario: Scenario) {
    let serial = draw_then_load(scenario, Boundary::WaitAfterDraw);
    let flushed = draw_then_load(scenario, Boundary::FlushAfterDraw);
    let grouped = draw_then_load(scenario, Boundary::Group);
    assert_eq!(scenario.load_words(&serial.tmem), scenario.expected_words());
    assert_eq!(
        scenario.load_words(&grouped.tmem),
        scenario.expected_words()
    );
    assert_eq!(
        scenario.load_words(&flushed.tmem),
        scenario.expected_words()
    );
    assert_eq!(serial, grouped);
    assert_eq!(serial, flushed);
}

#[test]
fn draw_then_disjoint_texture_load() {
    same_batch(Scenario::DisjointTile);
}

#[test]
fn draw_then_direct_framebuffer_texture_load() {
    same_batch(Scenario::FramebufferTile);
}

#[test]
fn draw_then_direct_framebuffer_palette_load() {
    same_batch(Scenario::FramebufferPalette);
}

#[test]
fn grouping_exposes_stale_tmem_for_offset_framebuffer_feedback() {
    let scenario = Scenario::FramebufferOffsetTile;
    let serial = draw_then_load(scenario, Boundary::WaitAfterDraw);
    let flushed = draw_then_load(scenario, Boundary::FlushAfterDraw);
    let grouped = draw_then_load(scenario, Boundary::Group);
    let correct = scenario.load_words(&serial.tmem);
    let stale = scenario.load_words(&grouped.tmem);
    assert_eq!(correct, scenario.expected_words());
    assert_eq!(
        scenario.load_words(&flushed.tmem),
        scenario.expected_words()
    );
    assert_eq!(serial, flushed, "explicit nonblocking backend flush");
    assert_eq!(
        stale, [SENTINEL; 4],
        "pinned backend reads old framebuffer data"
    );
    assert_eq!(serial.color, grouped.color);
    assert_eq!(serial.hidden, grouped.hidden);
    assert_eq!(serial.tmem[8..], grouped.tmem[8..]);
    eprintln!(
        "offset framebuffer feedback: serial {correct:04x?}, flushed {:04x?}, grouped {stale:04x?}",
        scenario.load_words(&flushed.tmem)
    );
}

#[derive(Clone, Copy)]
enum MeasuredBoundary {
    Serial,
    Flush,
}

const ALTERNATE: [u16; 4] = [0x003e, 0xffc1, 0x003e, 0xffc1];

fn authored_draws(count: usize) -> Vec<[[u32; 2]; 2]> {
    (0..count)
        .map(|index| {
            let color = if index % 2 == 0 { ALTERNATE } else { FILLED };
            [
                set_fill_color(u32::from(color[0]) << 16 | u32::from(color[1])),
                fill_rectangle(0, 0, px(3), 0),
            ]
        })
        .collect()
}

fn repeat_offset_feedback(
    rdp: &mut Rdp,
    boundary: MeasuredBoundary,
    draws: &[[[u32; 2]; 2]],
) -> (std::time::Duration, Readback) {
    use std::time::Instant;

    let scenario = Scenario::FramebufferOffsetTile;
    let load = scenario.commands();
    initial_rdram(rdp);
    submit(
        rdp,
        &[
            set_color_image(FORMAT_RGBA, SIZE_16, WIDTH, FRAMEBUFFER),
            set_scissor(0, 0, px(WIDTH - 1), px(2)),
            set_other_modes_cycle(CYCLE_FILL),
        ],
    );
    rdp.probe_wait().unwrap();

    let start = Instant::now();
    for draw in draws {
        submit(rdp, draw);
        match boundary {
            MeasuredBoundary::Serial => rdp.probe_wait().unwrap(),
            MeasuredBoundary::Flush => rdp.probe_flush().unwrap(),
        }
        submit(rdp, &load);
        rdp.probe_wait().unwrap();
    }
    let elapsed = start.elapsed();

    let last_fill = if draws.len().is_multiple_of(2) {
        FILLED
    } else {
        ALTERNATE
    };
    let output = readback(rdp, last_fill);
    assert_eq!(scenario.load_words(&output.tmem), last_fill);
    (elapsed, output)
}

fn median_range(values: &[f64]) -> (f64, f64, f64) {
    let mut sorted = values.to_vec();
    sorted.sort_by(f64::total_cmp);
    let middle = sorted.len() / 2;
    let median = (sorted[middle] + sorted[(sorted.len() - 1) / 2]) / 2.0;
    (median, sorted[0], sorted[sorted.len() - 1])
}

#[test]
#[ignore = "run explicitly for scratch wall timings"]
fn offset_feedback_host_wait_microbenchmark() {
    const DRAWS: usize = 384;
    const ROUNDS: usize = 6;

    let mut rdp = renderer();
    let warm_draws = authored_draws(48);
    let (_, warm_serial) = repeat_offset_feedback(&mut rdp, MeasuredBoundary::Serial, &warm_draws);
    let (_, warm_flushed) = repeat_offset_feedback(&mut rdp, MeasuredBoundary::Flush, &warm_draws);
    assert_eq!(warm_serial, warm_flushed);

    let draws = authored_draws(DRAWS);
    let mut serial_ms = Vec::new();
    let mut flush_ms = Vec::new();
    let mut deltas_ms = Vec::new();
    for round in 0..ROUNDS {
        let (serial, flush) = if round % 2 == 0 {
            let serial = repeat_offset_feedback(&mut rdp, MeasuredBoundary::Serial, &draws);
            let flush = repeat_offset_feedback(&mut rdp, MeasuredBoundary::Flush, &draws);
            (serial, flush)
        } else {
            let flush = repeat_offset_feedback(&mut rdp, MeasuredBoundary::Flush, &draws);
            let serial = repeat_offset_feedback(&mut rdp, MeasuredBoundary::Serial, &draws);
            (serial, flush)
        };
        assert_eq!(serial.1, flush.1, "complete readback after round {round}");
        let serial = serial.0.as_secs_f64() * 1000.0;
        let flush = flush.0.as_secs_f64() * 1000.0;
        serial_ms.push(serial);
        flush_ms.push(flush);
        deltas_ms.push(serial - flush);
        eprintln!(
            "wait_probe round={} draws={DRAWS} serial_ms={serial:.3} flush_ms={flush:.3} saved_ms={:.3}",
            round + 1,
            serial - flush,
        );
    }
    for (mode, local_ms) in [
        ("serial", serial_ms),
        ("flush", flush_ms),
        ("paired_saved", deltas_ms),
    ] {
        let (median, minimum, maximum) = median_range(&local_ms);
        eprintln!(
            "wait_probe mode={mode} rounds={ROUNDS} draw_load_pairs={DRAWS} median_ms={median:.3} range_ms={minimum:.3}..{maximum:.3}"
        );
    }
}
