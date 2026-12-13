// SPDX-License-Identifier: GPL-3.0-or-later

//! The render-pass budget: after a set number of submitted passes, the next
//! command first rotates the native frame context, which recycles the
//! descriptor sets those passes allocated. Guest-visible output must not
//! change, whether a rotation lands between passes or not.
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
        // Passes are counted as the worker submits them. Draining the ring
        // here makes the count current before the next row's commands, so
        // where rotations land does not depend on worker timing.
        rdp.continuation().unwrap();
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
    assert!(passes >= u64::from(2 * ROWS) - 1, "{passes} passes");
    assert_eq!(rotations, 0);

    let (pixels, passes, rotations) = draw(Some(2));
    assert_eq!(pixels, expected);
    assert!(passes >= u64::from(2 * ROWS) - 1, "{passes} passes");
    assert!(rotations >= 4, "{rotations} rotations");
}
