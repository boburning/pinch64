// SPDX-License-Identifier: GPL-3.0-or-later

//! FILL-mode command fixtures executed by paraLLEl-RDP on a real Vulkan device.
//!
//! Expected values come from N64brew "Reality Display Processor/Commands",
//! revision 5947:
//! - Fill Rectangle: in FILL mode the right and lower edges are inclusive and the
//!   fractional bits are ignored; the color comes only from the fill color register.
//! - Set Fill Color, 16-bit images: even pixels take bits 31:16, odd pixels 15:0.
//!   The page does not name the axis; with a framebuffer base and width that are
//!   multiples of four pixels, x parity and pixel-address parity coincide.
//! - Set Scissor: the upper-left bound is inclusive. FILL needs the upper-left x
//!   on a multiple of 4 and the lower-right x on a multiple of 4 minus 1.
//!
//! The scissor's lower-right x follows that hazard (a multiple of 4 minus 1). These
//! fixtures keep the scissor's lower and right bounds away from rendered pixels,
//! because the page states conflicting lower-edge rules for scissor and Fill
//! Rectangle in FILL mode. Hidden ("9th bit") RDRAM is not asserted: the page
//! does not document what FILL writes there.

mod common;

use common::*;

const FB: u32 = 0x0010_0000;
const WIDTH: u32 = 64;
const HEIGHT: u32 = 32;
const EVEN: u16 = 0xf801; // red, alpha 1
const ODD: u16 = 0x07c1; // green, alpha 1
const SENTINEL: u16 = 0x5a5a;

fn framebuffer_setup(scissor: [u32; 2]) -> Vec<[u32; 2]> {
    vec![
        set_color_image(FORMAT_RGBA, SIZE_16, WIDTH, FB),
        scissor,
        set_other_modes_cycle(CYCLE_FILL),
        set_fill_color(u32::from(EVEN) << 16 | u32::from(ODD)),
    ]
}

/// Fills the framebuffer plus one guard row above and below with `SENTINEL`.
fn paint_sentinel(rdp: &mut pinch64_rdp::Rdp) {
    let start = (FB - WIDTH * 2) as usize;
    let bytes: Vec<u8> =
        std::iter::repeat_n(SENTINEL.to_be_bytes(), (WIDTH * (HEIGHT + 2)) as usize)
            .flatten()
            .collect();
    rdp.rdram().unwrap().write(start, &bytes).unwrap();
}

/// Checks every pixel, plus both guard rows, against an independently stated region.
fn assert_region(rdp: &mut pinch64_rdp::Rdp, filled: impl Fn(u32, u32) -> bool) {
    let rdram = rdp.rdram().unwrap();
    let mut mismatches = Vec::new();
    for y in 0..HEIGHT + 2 {
        for x in 0..WIDTH {
            let address = (FB - WIDTH * 2 + (y * WIDTH + x) * 2) as usize;
            let actual = rdram.read_u16(address).unwrap();
            let inside = (1..=HEIGHT).contains(&y) && filled(x, y - 1);
            let expected = match (inside, x % 2) {
                (true, 0) => EVEN,
                (true, _) => ODD,
                (false, _) => SENTINEL,
            };
            if actual != expected {
                mismatches.push(format!(
                    "row {} x {x}: {actual:#06x}, expected {expected:#06x}",
                    y as i32 - 1
                ));
            }
        }
    }
    assert!(
        mismatches.is_empty(),
        "{} mismatches:\n{}",
        mismatches.len(),
        mismatches[..mismatches.len().min(16)].join("\n")
    );
}

#[test]
fn fill_rectangle_has_inclusive_edges_and_alternating_halves() {
    let mut rdp = renderer();
    paint_sentinel(&mut rdp);
    let mut commands = framebuffer_setup(set_scissor(0, 0, px(WIDTH - 1), px(HEIGHT)));
    commands.extend([fill_rectangle(px(8), px(4), px(23), px(9)), sync_full()]);
    submit(&mut rdp, &commands);
    assert_region(&mut rdp, |x, y| {
        (8..=23).contains(&x) && (4..=9).contains(&y)
    });
}

/// Preserve the full fill word in byte-sized framebuffer slots. The
/// programming manual's gDPSetFillColor describes repeating one word
/// twice per 64-bit write. The four-byte pattern here checks parity
/// with the default renderer, without claiming an I8 hardware capture.
#[test]
fn byte_fills_keep_all_four_lanes_and_neighboring_words() {
    let mut rdp = renderer();
    let color = 0x1280_ef47_u32;
    let mut bytes = [0x5a; (WIDTH * HEIGHT) as usize];
    rdp.rdram().unwrap().write(FB as usize, &bytes).unwrap();
    submit(
        &mut rdp,
        &[
            set_color_image(FORMAT_I, SIZE_8, WIDTH, FB),
            set_scissor(0, 0, px(WIDTH - 1), px(HEIGHT)),
            set_other_modes_cycle(CYCLE_FILL),
            set_fill_color(color),
            fill_rectangle(px(8), px(4), px(55), px(23)),
            sync_full(),
        ],
    );
    rdp.rdram().unwrap().read(FB as usize, &mut bytes).unwrap();
    for (i, word) in bytes.as_chunks::<4>().0.iter().enumerate() {
        let x = i * 4 % WIDTH as usize;
        let y = i * 4 / WIDTH as usize;
        let expected = if (8..56).contains(&x) && (4..24).contains(&y) {
            color.to_be_bytes()
        } else {
            [0x5a; 4]
        };
        assert_eq!(*word, expected, "x={x}, y={y}");
    }
}

/// The page says both that FILL ignores fractional bits and that the lower-right
/// corner is rounded up; those disagree for a fractional lower-right corner, so
/// only the upper-left case, where both statements round down, is asserted.
#[test]
fn fill_rectangle_rounds_fractional_upper_left_down() {
    let mut rdp = renderer();
    paint_sentinel(&mut rdp);
    let mut commands = framebuffer_setup(set_scissor(0, 0, px(WIDTH - 1), px(HEIGHT)));
    commands.extend([
        fill_rectangle(px(8) + 3, px(4) + 3, px(23), px(9)),
        sync_full(),
    ]);
    submit(&mut rdp, &commands);
    assert_region(&mut rdp, |x, y| {
        (8..=23).contains(&x) && (4..=9).contains(&y)
    });
}

#[test]
fn scissor_upper_left_bound_clips_fill() {
    let mut rdp = renderer();
    paint_sentinel(&mut rdp);
    let mut commands = framebuffer_setup(set_scissor(px(16), px(6), px(WIDTH - 1), px(HEIGHT)));
    commands.extend([fill_rectangle(px(8), px(4), px(23), px(9)), sync_full()]);
    submit(&mut rdp, &commands);
    assert_region(&mut rdp, |x, y| {
        (16..=23).contains(&x) && (6..=9).contains(&y)
    });
}

#[test]
fn a_new_fill_after_host_access_is_visible_without_sync_full() {
    let mut rdp = renderer();
    paint_sentinel(&mut rdp);
    let mut first = framebuffer_setup(set_scissor(0, 0, px(WIDTH - 1), px(HEIGHT)));
    first.push(fill_rectangle(px(8), px(4), px(11), px(4)));
    submit(&mut rdp, &first);
    assert_eq!(pixel16(&mut rdp, FB, WIDTH, 8, 4), EVEN);
    assert_eq!(pixel16(&mut rdp, FB, WIDTH, 12, 4), SENTINEL);

    // The first host access synchronized the processor. Only the second
    // fill produces new work, and it is still batched until the next access.
    submit(&mut rdp, &[fill_rectangle(px(12), px(4), px(15), px(4))]);
    assert_eq!(pixel16(&mut rdp, FB, WIDTH, 12, 4), EVEN);
    assert_eq!(pixel16(&mut rdp, FB, WIDTH, 13, 4), ODD);
    assert_eq!(pixel16(&mut rdp, FB, WIDTH, 8, 4), EVEN);
    assert_eq!(pixel16(&mut rdp, FB, WIDTH, 16, 4), SENTINEL);
}

#[test]
fn host_writes_between_commands_are_ordered_with_rendering() {
    let mut rdp = renderer();
    paint_sentinel(&mut rdp);
    let mut first = framebuffer_setup(set_scissor(0, 0, px(WIDTH - 1), px(HEIGHT)));
    first.extend([fill_rectangle(px(8), px(4), px(23), px(9)), sync_full()]);
    submit(&mut rdp, &first);

    // The host observes the completed fill, then restores part of it.
    assert_eq!(pixel16(&mut rdp, FB, WIDTH, 8, 4), EVEN);
    {
        let mut rdram = rdp.rdram().unwrap();
        for y in 4..=9 {
            let row: Vec<u8> = std::iter::repeat_n(SENTINEL.to_be_bytes(), 8)
                .flatten()
                .collect();
            rdram
                .write((FB + (y * WIDTH + 8) * 2) as usize, &row)
                .unwrap();
        }
    }

    // A later fill elsewhere must not resurrect the overwritten pixels from a
    // stale renderer copy, and must observe the host-written surroundings.
    submit(
        &mut rdp,
        &[
            sync_pipe(),
            fill_rectangle(px(32), px(20), px(39), px(21)),
            sync_full(),
        ],
    );
    assert_region(&mut rdp, |x, y| {
        ((16..=23).contains(&x) && (4..=9).contains(&y))
            || ((32..=39).contains(&x) && (20..=21).contains(&y))
    });
}

/// Upstream dispatches on the opcode and reads that command's full length, so a
/// truncated command must be rejected before it crosses the boundary.
#[test]
fn malformed_command_length_is_rejected_before_submission() {
    use pinch64_rdp::{CommandError, CommandLengthError};
    let mut rdp = renderer();
    // Texture Rectangle (0x24) needs two doublewords; Shade Triangle (0x0C) needs 12.
    for (words, opcode, expected, actual) in [
        (&[0x2400_0000u32, 0][..], 0x24, 2, 2),
        (&[0x0c00_0000, 0, 0, 0], 0x0c, 12, 4),
    ] {
        assert_eq!(
            rdp.command(words),
            Err(CommandError::Length(CommandLengthError {
                opcode,
                expected_doublewords: expected,
                actual_words: actual,
            }))
        );
    }
    // The renderer still accepts well-formed work afterwards.
    paint_sentinel(&mut rdp);
    let mut commands = framebuffer_setup(set_scissor(0, 0, px(WIDTH - 1), px(HEIGHT)));
    commands.extend([fill_rectangle(px(8), px(4), px(23), px(9)), sync_full()]);
    submit(&mut rdp, &commands);
    assert_region(&mut rdp, |x, y| {
        (8..=23).contains(&x) && (4..=9).contains(&y)
    });
}
