// SPDX-License-Identifier: GPL-3.0-or-later

//! Coverage values the RDP writes with a 16-bit color image, executed by
//! paraLLEl-RDP on a real Vulkan device.
//!
//! Sources:
//! - Nintendo 64 Programming Manual, 15.7.9, the untitled RenderMode
//!   arguments table
//!   (<https://ultra64.ca/files/documentation/online-manuals/man-v5-1/pro-man/pro15/15-07.htm>):
//!   `CVG_DST` is "clamp if blend_en, new if blend_en" (sic: angrylion below
//!   writes the new coverage when blending is off, and the fixtures follow
//!   it), "always wrap", "zap (force to full cvg)" or "save (do not
//!   overwrite memory cvg)"; `IM_RD` enables the "color/cvg
//!   read/modify/write memory access"; `FORCE_BL` is "force blend enable"
//!   and `AA_EN` "if no FORCE_BL set, allow blend enable", so with neither
//!   set, as here, blending is off.
//! - libdragon `39d0d6096130836a65710da6730290701d060272` (Unlicense),
//!   `include/rdpq_macros.h` lines 655 and 658–661: image read is Set Other
//!   Modes bit 6 and the coverage destination bits 9:8 (0 clamp, 1 wrap, 2 zap,
//!   3 save).
//! - The manual gives neither the stored width nor its place, so both come
//!   from angrylion-rdp-plus `9c8b9ed3e7d7f00dff8bc872ccdd3fba1a3673fc` (MIT),
//!   `src/core/n64video/rdp/`: coverage is stored as a 3-bit value, one less
//!   than the covered samples (full coverage, 8 samples, is 7), with its top
//!   bit in bit 0 of the RGBA 5/5/5/1 pixel and its low two bits as the
//!   halfword's hidden bits (`fbuffer.c` `fbwrite_16`, lines 66–100); with image
//!   read the memory coverage is read back the same way, and without it reads
//!   as 7 (`fbread_16`, lines 206–239); `coverage.c` `finalize_spanalpha`
//!   (lines 161–201) writes the new coverage minus one (clamp without blending),
//!   new plus memory coverage clamped to 7 (clamp with blending), their sum
//!   modulo 8 (wrap), 7 (zap) or the memory coverage (save).
//!
//! The fixtures assert only pixels at least one pixel inside each rectangle,
//! which are fully covered; how many samples an edge pixel covers is not
//! documented. Coverage is the only difference between the cases: every
//! rectangle draws the primitive color with the blender passing it through
//! unblended. At full coverage clamp and zap both store 7, and wrap and save
//! both store the memory coverage (8 plus it, modulo 8), so those pairs are
//! not told apart; clamp with blending would also store 7, so the blending-off
//! premise is not checked either. Partial coverage, coverage
//! times alpha, alpha from coverage, color on coverage overflow, blended
//! clamping and 32-bit color images are not covered.

mod common;

use common::*;
use pinch64_rdp::Rdp;

const FB: u32 = 0x0010_0000;
const WIDTH: u32 = 64;
const HEIGHT: u32 = 16;
const IMAGE_READ: u32 = 1 << 6;
const CLAMP: u32 = 0;
const WRAP: u32 = 1;
const ZAP: u32 = 2;
const SAVE: u32 = 3;
/// Memory coverage under the left rectangles: 2, pixel bit 0 clear and
/// hidden bits 2.
const LEFT_COVERAGE: u16 = 2;
/// Memory coverage from `SPLIT` on: 6, pixel bit 0 set and hidden bits 2,
/// the left side's hidden bits with the other bit 0, so no function of the
/// hidden bits gives bit 0.
const RIGHT_COVERAGE: u16 = 6;
const SPLIT: u32 = 31;
const BACKGROUND: u16 = rgb5(4, 8, 12);
const PRIMITIVE: u16 = rgb5(31, 16, 2);

/// The memory coverage the background holds at column `x`.
fn memory_coverage(x: u32) -> u16 {
    if x < SPLIT {
        LEFT_COVERAGE
    } else {
        RIGHT_COVERAGE
    }
}

/// Fills the color image with `BACKGROUND` holding `memory_coverage`.
fn fill_background(rdp: &mut Rdp) {
    let mut bytes = Vec::new();
    let mut hidden = rdp.hidden_rdram().unwrap();
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            let coverage = memory_coverage(x);
            bytes.extend((BACKGROUND | coverage >> 2).to_be_bytes());
            hidden[((FB + (y * WIDTH + x) * 2) / 2) as usize] = (coverage & 3) as u8;
        }
    }
    rdp.rdram().unwrap().write(FB as usize, &bytes).unwrap();
    rdp.set_hidden_rdram(&hidden).unwrap();
}

/// The color and 3-bit coverage stored at (`x`, `y`).
fn pixel(rdp: &mut Rdp, hidden: &[u8], x: u32, y: u32) -> (u16, u16) {
    let value = pixel16(rdp, FB, WIDTH, x, y);
    let low = hidden[((FB + (y * WIDTH + x) * 2) / 2) as usize];
    (value & !1, (value & 1) << 2 | u16::from(low))
}

/// Six rectangles differ only in coverage destination, image read and the
/// memory coverage beneath them; each fully covered pixel must hold the
/// primitive color and the coverage that mode computes from 8 covered samples
/// and the memory coverage (2 or 6 with image read, 7 without), and the
/// pixels just outside each rectangle keep the background and its coverage.
/// Fill Rectangle's lower-right corner is exclusive, as libdragon
/// `39d0d6096130836a65710da6730290701d060272` `include/rdpq_rect.h` line 206
/// defines its API ("exclusive bottom-right bounds"), which these 1-cycle
/// commands match without libdragon's fill- and copy-mode fixups; that is
/// libdragon's rule, not a hardware document, and pixels on the rectangle's own edges are
/// not asserted.
#[test]
fn coverage_destination_modes_store_full_coverage() {
    // (modes, expected coverage)
    let cases = [
        (CLAMP << 8 | IMAGE_READ, 7),
        (WRAP << 8 | IMAGE_READ, LEFT_COVERAGE),
        (WRAP << 8, 7),
        (ZAP << 8 | IMAGE_READ, 7),
        (SAVE << 8 | IMAGE_READ, RIGHT_COVERAGE),
        (WRAP << 8 | IMAGE_READ, RIGHT_COVERAGE),
    ];
    let x = |i: usize| 2 + 10 * i as u32;
    const Y: u32 = 4;

    let mut rdp = renderer();
    fill_background(&mut rdp);
    let mut commands = vec![
        set_color_image(FORMAT_RGBA, SIZE_16, WIDTH, FB),
        set_scissor(0, 0, px(WIDTH), px(HEIGHT)),
        combine_primitive(),
        set_primitive_color(0xf880_10ff),
    ];
    for (i, &(modes, _)) in cases.iter().enumerate() {
        commands.push(sync_pipe());
        commands.push(one_cycle(modes));
        commands.push(fill_rectangle(px(x(i)), px(Y), px(x(i) + 8), px(Y + 8)));
    }
    commands.push(sync_full());
    submit(&mut rdp, &commands);

    let hidden = rdp.hidden_rdram().unwrap();
    let mut mismatches = Vec::new();
    for (i, &(modes, coverage)) in cases.iter().enumerate() {
        let x = x(i);
        for py in Y + 1..Y + 7 {
            for px in x + 1..x + 7 {
                let actual = pixel(&mut rdp, &hidden, px, py);
                if actual != (PRIMITIVE, coverage) {
                    mismatches.push(format!(
                        "modes {modes:#x} ({px}, {py}): {actual:x?}, expected \
                         ({PRIMITIVE:#x}, {coverage})"
                    ));
                }
            }
        }
        for (px, py) in [
            (x - 1, Y + 4),
            (x + 8, Y + 4),
            (x + 4, Y - 1),
            (x + 4, Y + 8),
        ] {
            let actual = pixel(&mut rdp, &hidden, px, py);
            if actual != (BACKGROUND, memory_coverage(px)) {
                mismatches.push(format!("outside ({px}, {py}): {actual:x?}"));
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
