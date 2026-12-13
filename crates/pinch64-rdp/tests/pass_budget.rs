// SPDX-License-Identifier: GPL-3.0-or-later

//! The render-pass budget: after a set number of submitted passes, the
//! renderer rotates the native frame context, which recycles the descriptor
//! sets those passes allocated. It rotates right after a pass, so no pass
//! boundary moves and guest-visible output does not change.
//!
//! Each change of color image starts a pass in paraLLEl-RDP
//! (`set_color_framebuffer` flushes the queued work), so fills that
//! alternate between two images submit one pass per fill.

mod common;

use common::*;

const A: u32 = 0x0010_0000;
const B: u32 = 0x0011_0000;
const WIDTH: u32 = 16;
const ROWS: u32 = 16;

fn row_color(row: u32) -> u16 {
    rgb5((row * 2 + 1) as u16, (31 - row) as u16, (row + 7) as u16) | 1
}

/// Draws each row of A and B with its own color, alternating images every
/// fill, under `budget` (or the default), and returns the pixels and the
/// renderer's pass statistics.
fn draw(budget: Option<u64>) -> (Vec<u16>, u64, u64) {
    let mut rdp = renderer();
    if let Some(budget) = budget {
        rdp.set_render_pass_budget(budget).unwrap();
    }
    submit(
        &mut rdp,
        &[
            set_scissor(0, 0, px(WIDTH), px(ROWS)),
            set_other_modes_cycle(CYCLE_FILL),
        ],
    );
    for row in 0..ROWS {
        for image in [A, B] {
            let color = u32::from(row_color(row) ^ if image == B { 0x0840 } else { 0 });
            submit(
                &mut rdp,
                &[
                    set_color_image(FORMAT_RGBA, SIZE_16, WIDTH, image),
                    set_fill_color(color << 16 | color),
                    fill_rectangle(0, px(row), px(WIDTH - 1), px(row)),
                ],
            );
        }
    }
    submit(&mut rdp, &[sync_full()]);
    let mut pixels = Vec::new();
    for image in [A, B] {
        for y in 0..ROWS {
            for x in 0..WIDTH {
                pixels.push(pixel16(&mut rdp, image, WIDTH, x, y));
            }
        }
    }
    let (passes, rotations) = rdp.render_pass_stats().unwrap();
    (pixels, passes, rotations)
}

#[test]
fn rotating_on_the_pass_budget_keeps_output() {
    let expected: Vec<u16> = [A, B]
        .iter()
        .flat_map(|&image| {
            (0..ROWS).flat_map(move |y| {
                let color = row_color(y) ^ if image == B { 0x0840 } else { 0 };
                std::iter::repeat_n(color, WIDTH as usize)
            })
        })
        .collect();

    let (pixels, passes, rotations) = draw(None);
    assert_eq!(pixels, expected);
    // One pass per fill; the default budget is far above that.
    assert!(passes >= u64::from(2 * ROWS), "{passes} passes");
    assert_eq!(rotations, 0);

    // Nothing else rotates the frame context here, so the renderer rotates
    // after every `budget` passes, whatever the worker's timing.
    for budget in [1, 2, 5] {
        let (pixels, passes, rotations) = draw(Some(budget));
        assert_eq!(pixels, expected, "budget {budget}");
        assert!(passes >= u64::from(2 * ROWS), "{passes} passes");
        assert_eq!(
            rotations,
            passes / budget,
            "budget {budget}, {passes} passes"
        );
    }
}

const COLOR: u32 = 0x0010_0000;
const SIDE: u32 = 32;

/// A fill, then a Z-tested blue rectangle in the same pass, over a depth
/// image that wraps onto the color image in 4 MiB of RDRAM. In one pass the
/// test reads the depth the renderer keeps for the fill; after a pass
/// boundary it reloads depth from the filled color, so the output depends on
/// where passes end. A pass on another image comes first, so a budget of 1
/// is reached before the aliased pass starts. Returns the pixel at (10, 10).
fn aliased_pass(budget: Option<u64>, split: bool, pause: bool) -> u16 {
    let mut rdp = renderer();
    if let Some(budget) = budget {
        rdp.set_render_pass_budget(budget).unwrap();
    }
    submit(
        &mut rdp,
        &[
            set_scissor(0, 0, px(SIDE), px(SIDE)),
            set_other_modes_cycle(CYCLE_FILL),
            set_color_image(FORMAT_RGBA, SIZE_16, WIDTH, B),
            set_fill_color(0x0001_0001),
            fill_rectangle(0, 0, px(WIDTH - 1), px(1)),
        ],
    );
    submit(
        &mut rdp,
        &[
            set_color_image(FORMAT_RGBA, SIZE_16, SIDE, COLOR),
            [0x3e00_0000, COLOR + 0x0040_0000], // depth image
            [0x2f30_0000, 0],                   // fill cycle
            [0x3700_0000, 0xfffc_fffc],         // far depth when read as Z
            [0x3cff_ffff, 0xfffd_f6fb],         // primitive color and alpha
            [0x3607_c07c, 0],                   // whole image
        ],
    );
    if pause {
        // Bring the open pass to 32 primitives, the upstream idle-flush
        // threshold. Repeating the same fill leaves both images unchanged.
        submit(&mut rdp, &[[0x3607_c07c, 0]; 31]);
    }
    // With the ring drained, a rotation decided outside the renderer from
    // a current pass count would land inside the pass that follows.
    rdp.continuation().unwrap();
    if pause {
        // Allow the old 500 us timeout to fire. No timing assumption is
        // needed for the expected output: the pass must stay open.
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
    if split {
        rdp.rotate_frame_context().unwrap();
    }
    submit(
        &mut rdp,
        &[
            [0x2700_0000, 0],           // SyncPipe
            [0x3cff_ffff, 0xfffd_f6fb], // primitive color and alpha
            [0x2f00_00f0, 0x000f_0034], // 1-cycle, primitive Z, compare and update
            [0x2e00_0000, 0x4000_0000], // primitive depth
            [0x3a00_0000, 0x0000_ffff], // blue
            [0x3604_0040, 0x0002_0020], // interior
            sync_full(),
        ],
    );
    pixel16(&mut rdp, COLOR, SIDE, 10, 10)
}

#[test]
fn budget_rotation_moves_no_pass_boundary() {
    let merged = aliased_pass(None, false, false);
    // The case depends on the boundary: a forced rotation, which seals the
    // open pass, changes the pixel.
    assert_ne!(aliased_pass(None, true, false), merged);
    assert_eq!(aliased_pass(Some(1), false, false), merged);
}

#[test]
fn host_delay_does_not_split_a_pass() {
    let merged = aliased_pass(None, false, false);
    assert_ne!(aliased_pass(None, true, true), merged);
    assert_eq!(aliased_pass(None, false, true), merged);
}
