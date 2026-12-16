// SPDX-License-Identifier: GPL-3.0-or-later

//! VI resampling, gamma and dither filter fixtures executed by paraLLEl-RDP on
//! a real Vulkan device, against arithmetic from a separately written software
//! renderer.
//!
//! Registers follow N64brew "Video Interface", revision 5791
//! (<https://n64brew.dev/wiki/Video_Interface?oldid=5791>): VI_CTRL TYPE 3 is
//! 32-bit 8/8/8/8 and TYPE 2 16-bit 5/5/5/3, GAMMA_ENABLE is bit 3,
//! DITHER_FILTER_ENABLE is bit 16 and AA_MODE in bits 9:8 is 2 for
//! "resample only" and 3 for REPLICATE. X_SCALE and Y_SCALE hold a 2.10 step
//! in bits 11:0 and a 2.10 starting offset in bits 27:16. Modes 2 and 3 treat
//! every pixel as fully covered. The resampling and dither fixtures alternate
//! partial and full coverage by column, so an antialiasing filter, which
//! blends a partly covered pixel with fully covered neighbors, would change
//! their output.
//!
//! The page describes the resampler as bilinear without giving its rounding,
//! and gamma as a square-root curve without giving its table. The arithmetic
//! below follows angrylion-rdp-plus 9c8b9ed (`src/core/n64video/vi.c`,
//! `vi/lerp.c`, `vi/gamma.c`), a separately written software renderer: each
//! output pixel samples at `offset + index * step`. The integer part selects
//! the source pixel and line. The fraction's upper five bits weight the
//! neighbor as `a + (((b - a) * frac + 16) >> 5)`, first down the two lines,
//! then across. Gamma maps a channel `c` to `2 * isqrt(c << 6)`. A 16-bit
//! channel widens to 8 bits by a 3-bit shift (`RGBA16_R` in `n64video.c`).
//! The dither filter (`vi/restore.c`) adds to the widened channel the sign of
//! each of its eight neighbors' 5-bit difference from it.
//!
//! paraLLEl-RDP's VI was written against angrylion and upstream's
//! vi-conformance compares the two, so a match here shows Pinch64's build,
//! register path and both RDRAM modes agree with that comparator. It is not
//! independent confirmation of the rounding or the gamma table; only the
//! bilinear sampling, step and offset layout and the square-root shape rest
//! on N64brew. Angrylion's fetch quirk changes the lower neighbors that the
//! dither and AA filters read when fetching the next source line for a lerp,
//! on the second of two output lines that share a source line, when the next
//! output line moves on. The resampling fixtures run neither filter, and
//! replicate mode never uses the next line, so the quirk is not observed here.
//!
//! The canvas and its blanked edge columns follow `vi_scanout.rs`.

mod common;

use common::*;
use pinch64_rdp::{Rdp, Scanout, ViRegister};

const FB: u32 = 0x0010_0000;
const CANVAS_H: u32 = 108;
const CANVAS_V: u32 = 34;
const H_START: u32 = 108;
const H_END: u32 = 748;
const V_START: u32 = 40;
const V_END: u32 = 440;
const TYPE_32: u32 = 3;
const GAMMA: u32 = 1 << 3;
const AA_RESAMPLE: u32 = 2 << 8;
const AA_REPLICATE: u32 = 3 << 8;
const LEFT_EDGE: u32 = 8;
const RIGHT_EDGE: u32 = 7;
// More lines than any fixture reads: at most line 201, the line below the
// dither filter fixture's last line.
const LINES: u32 = 240;

fn program_vi(rdp: &mut Rdp, control: u32, width: u32, x_scale: u32, y_scale: u32) {
    for (register, value) in [
        (ViRegister::Control, control),
        (ViRegister::Origin, FB),
        (ViRegister::Width, width),
        (ViRegister::Burst, 0x03e5_2239),
        (ViRegister::VTotal, 525),
        (ViRegister::HTotal, 3093),
        (ViRegister::HVideo, H_START << 16 | H_END),
        (ViRegister::VVideo, V_START << 16 | V_END),
        (ViRegister::VBurst, 0x000e << 16 | 0x0204),
        (ViRegister::XScale, x_scale),
        (ViRegister::YScale, y_scale),
    ] {
        rdp.set_vi_register(register, value).unwrap();
    }
}

/// Write a 32-bit image. With `partial`, even columns have partial coverage
/// (alpha 0x80, bits 7:5 = 4) and odd columns full coverage.
fn write_image(rdp: &mut Rdp, width: u32, partial: bool, source: impl Fn(u32, u32) -> [u8; 3]) {
    let mut bytes = Vec::with_capacity((width * LINES * 4) as usize);
    for y in 0..LINES {
        for x in 0..width {
            let [r, g, b] = source(x, y);
            let alpha = if partial && x % 2 == 0 { 0x80 } else { 0xff };
            bytes.extend([r, g, b, alpha]);
        }
    }
    rdp.rdram().unwrap().write(FB as usize, &bytes).unwrap();
}

/// Channels that change by different, partly wrapping steps along each axis,
/// so neighbors differ in both directions and in sign.
fn pattern(x: u32, y: u32) -> [u8; 3] {
    [
        ((x * 37 + y * 11) % 256) as u8,
        ((x * 91 + y * 3) % 256) as u8,
        ((y * 53 + x) % 256) as u8,
    ]
}

fn lerp(a: [u8; 3], b: [u8; 3], frac: i32) -> [u8; 3] {
    std::array::from_fn(|i| {
        let (a, b) = (i32::from(a[i]), i32::from(b[i]));
        ((((b - a) * frac + 16) >> 5) + a) as u8
    })
}

/// Compare the active window, less the blanked edge columns, with
/// `expected(column, line)` in window coordinates.
fn assert_window(scanout: &Scanout, expected: impl Fn(u32, u32) -> [u8; 3]) {
    assert_eq!((scanout.width, scanout.height), (640, 240));
    let first_row = (V_START - CANVAS_V) / 2;
    let first_column = H_START - CANVAS_H;
    let columns = H_END - H_START;
    let mut mismatches = Vec::new();
    for line in 0..(V_END - V_START) / 2 {
        for column in LEFT_EDGE..columns - RIGHT_EDGE {
            let pixel = scanout.pixel(first_column + column, first_row + line);
            let want = expected(column, line);
            if pixel[..3] != want {
                mismatches.push(format!("({column}, {line}): {pixel:?}, expected {want:?}"));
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
fn resampling_interpolates_lines_then_pixels() {
    let mut rdp = renderer();
    // Steps and offsets with every fraction bit set somewhere, so a
    // different weight split or rounding moves some channel; the last
    // offsets are past one whole pixel and line.
    for (width, x_step, x_offset, y_step, y_offset) in [
        (320, 0x200, 0, 0x200, 0),
        (320, 0x200, 0x100, 0x200, 0x0c0),
        (400, 0x27b, 0x41f, 0x1c7, 0x6e3),
    ] {
        write_image(&mut rdp, width, true, pattern);
        program_vi(
            &mut rdp,
            TYPE_32 | AA_RESAMPLE,
            width,
            x_offset << 16 | x_step,
            y_offset << 16 | y_step,
        );
        let scanout = rdp.scanout().unwrap();
        assert_window(&scanout, |column, line| {
            let x = x_offset + column * x_step;
            let y = y_offset + line * y_step;
            let (x_frac, y_frac) = ((x >> 5 & 31) as i32, (y >> 5 & 31) as i32);
            let (x, y) = (x >> 10, y >> 10);
            let here = lerp(pattern(x, y), pattern(x, y + 1), y_frac);
            let next = lerp(pattern(x + 1, y), pattern(x + 1, y + 1), y_frac);
            lerp(here, next, x_frac)
        });
    }
}

fn isqrt(value: u32) -> u32 {
    let mut root = 0;
    while (root + 1) * (root + 1) <= value {
        root += 1;
    }
    root
}

#[test]
fn gamma_takes_the_square_root_of_each_channel() {
    let mut rdp = renderer();
    let width = 640;
    // Every code in each channel, in a different order per channel.
    let ramp = |x: u32, y: u32| {
        let code = |shift: u32| ((x + y * 7 + shift) % 256) as u8;
        [code(0), code(85), code(170)]
    };
    write_image(&mut rdp, width, false, ramp);
    program_vi(
        &mut rdp,
        TYPE_32 | AA_REPLICATE | GAMMA,
        width,
        0x400,
        0x400,
    );
    let scanout = rdp.scanout().unwrap();
    assert_window(&scanout, |column, line| {
        ramp(column, line).map(|c| (2 * isqrt(u32::from(c) << 6)) as u8)
    });
}

const TYPE_16: u32 = 2;
const DITHER_FILTER: u32 = 1 << 16;

fn write_image16(rdp: &mut Rdp, width: u32, source: impl Fn(u32, u32) -> [u8; 3]) {
    let mut bytes = Vec::with_capacity((width * LINES * 2) as usize);
    for y in 0..LINES {
        for x in 0..width {
            let [r, g, b] = source(x, y).map(u16::from);
            // Coverage bit clear on even columns (coverage 3 with the
            // power-on hidden bits), set on odd columns (coverage 7).
            bytes.extend((r << 11 | g << 6 | b << 1 | (x & 1) as u16).to_be_bytes());
        }
    }
    rdp.rdram().unwrap().write(FB as usize, &bytes).unwrap();
}

/// Five-bit channels from the 32-bit pattern.
fn pattern5(x: u32, y: u32) -> [u8; 3] {
    pattern(x, y).map(|c| c >> 3)
}

#[test]
fn resampling_widens_16_bit_channels_by_shifting() {
    let mut rdp = renderer();
    let width = 320;
    write_image16(&mut rdp, width, pattern5);
    program_vi(&mut rdp, TYPE_16 | AA_RESAMPLE, width, 0x200, 0x200);
    let scanout = rdp.scanout().unwrap();
    let wide = |x, y| pattern5(x, y).map(|c| c << 3);
    assert_window(&scanout, |column, line| {
        let (x, y) = (column * 0x200, line * 0x200);
        let (x_frac, y_frac) = ((x >> 5 & 31) as i32, (y >> 5 & 31) as i32);
        let (x, y) = (x >> 10, y >> 10);
        let here = lerp(wide(x, y), wide(x, y + 1), y_frac);
        let next = lerp(wide(x + 1, y), wide(x + 1, y + 1), y_frac);
        lerp(here, next, x_frac)
    });
}

#[test]
fn the_dither_filter_moves_each_channel_toward_its_neighbors() {
    let mut rdp = renderer();
    let width = 640;
    // Small differences between neighbors, as left by dithering, in both
    // directions and with ties. A hash keeps every neighbor position
    // independent; a linear pattern repeats along some direction.
    let noise = |x: u32, y: u32| {
        let wobble = |seed: u32| {
            let h = x.wrapping_mul(0x9e37_79b1) ^ y.wrapping_mul(0x85eb_ca6b) ^ seed;
            (h.wrapping_mul(0xc2b2_ae35) >> 29) as u8 % 3
        };
        [12 + wobble(5), 20 + wobble(7), 3 + wobble(11)]
    };
    write_image16(&mut rdp, width, noise);
    program_vi(
        &mut rdp,
        TYPE_16 | AA_REPLICATE | DITHER_FILTER,
        width,
        0x400,
        0x400,
    );
    // Start the image one line in, so the line above the first is known.
    rdp.set_vi_register(ViRegister::Origin, FB + width * 2)
        .unwrap();
    let scanout = rdp.scanout().unwrap();
    assert_window(&scanout, |x, line| {
        let y = line + 1;
        let centre = noise(x, y);
        std::array::from_fn(|i| {
            let mut sum = i32::from(centre[i]) << 3;
            for (dx, dy) in [
                (0, 0),
                (1, 0),
                (2, 0),
                (0, 1),
                (2, 1),
                (0, 2),
                (1, 2),
                (2, 2),
            ] {
                let near = noise(x + dx - 1, y + dy - 1)[i];
                sum += (i32::from(near) - i32::from(centre[i])).signum();
            }
            sum as u8
        })
    });
}
