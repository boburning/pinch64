// SPDX-License-Identifier: GPL-3.0-or-later

//! VI resampling, gamma, dither, antialiasing and divot filter fixtures
//! executed by paraLLEl-RDP on a real Vulkan device, against arithmetic from a
//! separately written software renderer.
//!
//! Registers follow N64brew "Video Interface", revision 5791
//! (<https://n64brew.dev/wiki/Video_Interface?oldid=5791>): VI_CTRL TYPE 3 is
//! 32-bit 8/8/8/8 and TYPE 2 16-bit 5/5/5/3, GAMMA_ENABLE is bit 3 (gamma
//! dither, bit 2, follows libdragon), DITHER_FILTER_ENABLE is bit 16 and
//! AA_MODE in bits 9:8 is 2 for "resample only" and 3 for REPLICATE. X_SCALE
//! and Y_SCALE hold a 2.10 step in bits 11:0 and a 2.10 starting offset in bits
//! 27:16. Modes 2 and 3 treat every pixel as fully covered. The resampling and
//! dither fixtures alternate partial and full coverage by column, so an
//! antialiasing filter, which blends a partly covered pixel with fully covered
//! neighbors, would change their output.
//!
//! The page describes the resampler as bilinear without giving its rounding,
//! and gamma as a square-root curve without giving its table. The arithmetic
//! below follows angrylion-rdp-plus 9c8b9ed (`src/core/n64video/vi.c`,
//! `vi/lerp.c`, `vi/gamma.c`), a separately written software renderer: each
//! output pixel samples at `offset + index * step`. The integer part selects
//! the source pixel and line. The fraction's upper five bits weight the
//! neighbor as `a + (((b - a) * frac + 16) >> 5)`, first down the two lines,
//! then across. Gamma maps a channel `c` to `2 * isqrt(c << 6)`; gamma dither
//! is pseudo-random and renderer-specific, so only its possible outputs and
//! rate are checked. A 16-bit channel widens to 8 bits by a 3-bit shift
//! (`RGBA16_R` in `n64video.c`). The dither filter (`vi/restore.c`) adds to the
//! widened channel the sign of each of its eight neighbors' 5-bit difference
//! from it.
//!
//! In AA modes 0 and 1 a pixel's coverage is its coverage bit (bit 0) over
//! its two hidden bits. The antialiasing filter (`vi/video.c`,
//! `video_filter16`) leaves full coverage (7) alone. Otherwise it takes the
//! fully covered pixels among the upper-left, upper-right, two-left,
//! two-right, lower-left and lower-right neighbors, adds the center, and finds
//! the runner-up maximum and minimum with `video_max_optimized`. That scan
//! starts at the center, so when the center is the extreme the runner-up is
//! the center itself. The channel becomes
//! `c + (((min + max - 2c) * (7 - coverage) + 4) >> 3)`. With 16-bit
//! channels the spread is a multiple of 8, so only the 32-bit fixture
//! observes the `+ 4` rounding (`video_filter32`, coverage in alpha bits
//! 7:5). AA modes 0 and 1 differ only in fetch policy, and both renderers
//! decode them alike, so the 16-bit fixture runs both but cannot tell them
//! apart. The divot filter (`vi/divot.c`, VI_CTRL bit 4) then replaces each
//! channel of an antialiased pixel with the median of it and its antialiased
//! left and right neighbors, unless all three are fully covered.
//!
//! paraLLEl-RDP's VI was written against angrylion and upstream's
//! vi-conformance compares the two, so a match here shows Pinch64's build,
//! register path and both RDRAM modes agree with that comparator. It is not
//! independent confirmation of the rounding or the gamma table; only the
//! bilinear sampling, step and offset layout and the square-root shape rest
//! on N64brew. Angrylion's fetch quirk changes the lower neighbors that the
//! dither and AA filters read when fetching the next source line for a lerp,
//! on the second of two output lines that share a source line, when the next
//! output line moves on. The 32-bit antialiasing fixture observes it at
//! 0.5, 0.75 and about 0.33 line steps, where the next source line is
//! filtered with the quirk and lerped in. This models angrylion with one
//! worker; with several, each worker carries the quirk state from its own
//! previous line. The other fixtures do not: the resampling fixtures
//! run neither filter, replicate mode never uses the next line, and the
//! 16-bit antialiasing and divot fixtures step whole lines.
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
// N64brew's "resample and AA, always fetch extra lines" and "... fetch extra
// lines if needed".
const AA_RESAMPLE_EXTRA_ALWAYS: u32 = 0;
const AA_RESAMPLE_EXTRA: u32 = 1 << 8;
const AA_RESAMPLE: u32 = 2 << 8;
const AA_REPLICATE: u32 = 3 << 8;
const LEFT_EDGE: u32 = 8;
const RIGHT_EDGE: u32 = 7;
// More lines than any fixture reads: at most line 201, the line below the
// dither and antialiasing fixtures' last line.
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

// libdragon e356bf3 `vi.h` `VI_GAMMA_DITHER_ENABLE`.
const GAMMA_DITHER: u32 = 1 << 2;

#[test]
fn gamma_dither_adds_noise_within_its_bounds() {
    // angrylion `vi/gamma.c` draws pseudo-random bits per pixel, as paraLLEl
    // does from its own hash. Without gamma, each channel below 255 gains 0
    // or 1. With gamma, six noise bits d fill the low bits under `c << 6`
    // before the square root, so a channel becomes `2 * isqrt((c << 6) | d)`
    // for some d in 0..64 (blue's d is noise bits 12-14 over red's bits
    // 0-2). Each pixel must be one of those values, and each channel's
    // count of raised pixels must lie within eight binomial standard
    // deviations of what uniform noise gives, so the check needs only that
    // the noise is uniform per channel, not either renderer's generator.
    let width = 640;
    let ramp = |x: u32, y: u32| {
        let code = |shift: u32| ((x + y * 7 + shift) % 256) as u8;
        [code(0), code(85), code(170)]
    };
    // Per code: the possible outputs, and the share of noise that raises it.
    let dither: Vec<(Vec<u32>, f64)> = (0..256)
        .map(|c| match c {
            255 => (vec![255], 0.0),
            _ => (vec![c, c + 1], 0.5),
        })
        .collect();
    let gamma_dither: Vec<(Vec<u32>, f64)> = (0..256)
        .map(|c| {
            let outputs: Vec<u32> = (0..64).map(|d| 2 * isqrt(c << 6 | d)).collect();
            let raised = outputs.iter().filter(|&&v| v > outputs[0]).count();
            (outputs, raised as f64 / 64.0)
        })
        .collect();
    for (control, name, table) in [
        (GAMMA_DITHER, "dither", &dither),
        (GAMMA | GAMMA_DITHER, "gamma dither", &gamma_dither),
    ] {
        let mut rdp = renderer();
        write_image(&mut rdp, width, false, ramp);
        program_vi(
            &mut rdp,
            TYPE_32 | AA_REPLICATE | control,
            width,
            0x400,
            0x400,
        );
        let scanout = rdp.scanout().unwrap();
        let first_row = (V_START - CANVAS_V) / 2;
        let first_column = H_START - CANVAS_H;
        let mut impossible = Vec::new();
        let mut raised = [0u32; 3];
        let mut mean = [0f64; 3];
        let mut variance = [0f64; 3];
        for line in 0..(V_END - V_START) / 2 {
            for column in LEFT_EDGE..(H_END - H_START) - RIGHT_EDGE {
                let pixel = scanout.pixel(first_column + column, first_row + line);
                for (channel, c) in ramp(column, line).into_iter().enumerate() {
                    let (outputs, share) = &table[usize::from(c)];
                    let actual = u32::from(pixel[channel]);
                    if !outputs.contains(&actual) {
                        impossible.push(format!(
                            "({column}, {line}) channel {channel}: {actual} for {c}"
                        ));
                    }
                    raised[channel] += u32::from(actual > outputs[0]);
                    mean[channel] += share;
                    variance[channel] += share * (1.0 - share);
                }
            }
        }
        assert!(
            impossible.is_empty(),
            "{name}: {} impossible channel values:\n{}",
            impossible.len(),
            impossible[..impossible.len().min(16)].join("\n")
        );
        for channel in 0..3 {
            let deviation = (f64::from(raised[channel]) - mean[channel]).abs();
            eprintln!(
                "{name} channel {channel}: {} raised, {:.0} expected, {:.1} sigma",
                raised[channel],
                mean[channel],
                deviation / variance[channel].sqrt()
            );
            assert!(
                deviation <= 8.0 * variance[channel].sqrt(),
                "{name} channel {channel}: {} raised against {:.0} for uniform noise",
                raised[channel],
                mean[channel]
            );
        }
    }
}

/// A ramp with every code in each channel, in a different order per channel.
fn ramp(x: u32, y: u32) -> [u8; 3] {
    let code = |shift: u32| ((x + y * 7 + shift) % 256) as u8;
    [code(0), code(85), code(170)]
}

#[test]
fn a_still_scans_out_the_same_every_time_only_without_gamma_dither() {
    // The noise is drawn again for every scanout, so a still picture under
    // gamma dither never gives the same pixels twice in a row. The host can
    // switch the noise off. The scanout is then what the same registers
    // give with bit 2 clear: the source itself, or its square root under
    // gamma (`gamma_takes_the_square_root_of_each_channel`).
    let width = 640;
    let gamma = |c: u8| (2 * isqrt(u32::from(c) << 6)) as u8;
    for (control, name, curve) in [
        (GAMMA_DITHER, "dither", &(|c| c) as &dyn Fn(u8) -> u8),
        (GAMMA | GAMMA_DITHER, "gamma dither", &gamma),
    ] {
        let mut rdp = renderer();
        assert!(rdp.vi_gamma_dither(), "{name}: on by default");
        write_image(&mut rdp, width, false, ramp);
        program_vi(
            &mut rdp,
            TYPE_32 | AA_REPLICATE | control,
            width,
            0x400,
            0x400,
        );
        let first = rdp.scanout().unwrap();
        let second = rdp.scanout().unwrap();
        assert!(first != second, "{name}: a still repeated under dither");

        rdp.set_vi_gamma_dither(false);
        assert!(!rdp.vi_gamma_dither());
        let third = rdp.scanout().unwrap();
        let fourth = rdp.scanout().unwrap();
        assert!(third == fourth, "{name}: a still changed without dither");
        assert_window(&third, |column, line| ramp(column, line).map(curve));

        // Switched on again, the noise is back.
        rdp.set_vi_gamma_dither(true);
        let fifth = rdp.scanout().unwrap();
        assert!(fifth != fourth, "{name}: no noise after switching it on");
        assert!(fifth != rdp.scanout().unwrap(), "{name}: a still repeated");
    }
}

#[test]
fn switching_gamma_dither_off_changes_nothing_else() {
    let width = 640;
    // Without bit 2 in the guest's control there is no noise to remove.
    for control in [0, GAMMA] {
        let scan = |dither: bool| {
            let mut rdp = renderer();
            rdp.set_vi_gamma_dither(dither);
            write_image(&mut rdp, width, false, ramp);
            program_vi(
                &mut rdp,
                TYPE_32 | AA_REPLICATE | control,
                width,
                0x400,
                0x400,
            );
            [rdp.scanout().unwrap(), rdp.scanout().unwrap()]
        };
        let with = scan(true);
        assert!(with == scan(false), "control {control:#x}");
        assert!(with[0] == with[1], "control {control:#x}: a still changed");
    }

    // The continuation advances the same way with the noise on or off, over
    // visible and blank fields, read back or not. So after the same number
    // of scanouts both renderers draw the same noise, and a third that was
    // rebuilt from the continuation of the one without noise draws it too.
    let dithered = TYPE_32 | AA_REPLICATE | GAMMA_DITHER;
    let start = |dither: bool| {
        let mut rdp = renderer();
        rdp.set_vi_gamma_dither(dither);
        write_image(&mut rdp, width, false, ramp);
        program_vi(&mut rdp, dithered, width, 0x400, 0x400);
        rdp
    };
    let mut on = start(true);
    let mut off = start(false);
    let words = |rdp: &Rdp| rdp.continuation().unwrap().to_words();
    assert_eq!(words(&on), words(&off));
    // Type 0 blanks the VI: the second blank field in a row gives no image.
    for control in [dithered, dithered, AA_REPLICATE, AA_REPLICATE, dithered] {
        for rdp in [&mut on, &mut off] {
            rdp.set_vi_register(ViRegister::Control, control).unwrap();
        }
        let (shown, plain) = (on.scanout().unwrap(), off.scanout().unwrap());
        assert_eq!(
            (shown.width, shown.height),
            (plain.width, plain.height),
            "control {control:#x}"
        );
        assert_eq!(words(&on), words(&off), "control {control:#x}");
    }
    for rdp in [&mut on, &mut off] {
        rdp.skip_scanout().unwrap();
        rdp.scanout_image().unwrap().expect("a visible field");
    }
    let continuation = off.continuation().unwrap();
    assert_eq!(words(&on), continuation.to_words());
    assert_ne!(continuation.to_words(), words(&start(false)));

    let mut rebuilt = start(true);
    rebuilt.set_continuation(continuation).unwrap();
    off.set_vi_gamma_dither(true);
    let expected = on.scanout().unwrap();
    assert!(
        off.scanout().unwrap() == expected,
        "noise after switching on"
    );
    assert!(
        rebuilt.scanout().unwrap() == expected,
        "noise after a rebuild"
    );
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

/// Small hashed values for independent neighbor positions.
fn hash(x: u32, y: u32, seed: u32) -> u32 {
    let h = x.wrapping_mul(0x9e37_79b1) ^ y.wrapping_mul(0x85eb_ca6b) ^ seed;
    h.wrapping_mul(0xc2b2_ae35) >> 16
}

/// angrylion `video_max_optimized`: the runner-up maximum and minimum of
/// `values`, scanned from the first, which is the center pixel.
fn penultimate(values: &[u32]) -> (u32, u32) {
    let (mut pos_max, mut pos_min) = (0, 0);
    let (mut pen_max, mut pen_min) = (values[0], values[0]);
    for i in 1..values.len() {
        if values[i] > values[pos_max] {
            pen_max = values[pos_max];
            pos_max = i;
        } else if values[i] < values[pos_min] {
            pen_min = values[pos_min];
            pos_min = i;
        }
    }
    if pen_max != values[pos_max] {
        for &v in &values[pos_max + 1..] {
            pen_max = pen_max.max(v);
        }
    }
    if pen_min != values[pos_min] {
        for &v in &values[pos_min + 1..] {
            pen_min = pen_min.min(v);
        }
    }
    (pen_min, pen_max)
}

#[test]
fn antialiasing_blends_partial_coverage_toward_full_neighbors() {
    let width = 640;
    let colour = |x: u32, y: u32| [0, 1, 2].map(|s| (hash(x, y, s) % 32) as u8);
    // Mostly full coverage, so most pixels have several full neighbors.
    let coverage = |x: u32, y: u32| {
        let h = hash(x, y, 7) % 16;
        if h < 9 { 7 } else { h - 9 }
    };
    for aa in [AA_RESAMPLE_EXTRA_ALWAYS, AA_RESAMPLE_EXTRA] {
        let mut rdp = renderer();
        let mut bytes = Vec::with_capacity((width * LINES * 2) as usize);
        let mut hidden = Vec::with_capacity((width * LINES) as usize);
        for y in 0..LINES {
            for x in 0..width {
                let [r, g, b] = colour(x, y).map(u16::from);
                let cvg = coverage(x, y);
                bytes.extend((r << 11 | g << 6 | b << 1 | (cvg >> 2) as u16).to_be_bytes());
                hidden.push((cvg & 3) as u8);
            }
        }
        rdp.rdram().unwrap().write(FB as usize, &bytes).unwrap();
        rdp.write_hidden_rdram(FB as usize / 2, &hidden).unwrap();
        program_vi(&mut rdp, TYPE_16 | aa, width, 0x400, 0x400);
        // Start one line in, so the line above the first is known.
        rdp.set_vi_register(ViRegister::Origin, FB + width * 2)
            .unwrap();
        let scanout = rdp.scanout().unwrap();
        assert_window(&scanout, |x, line| {
            let y = line + 1;
            let centre = colour(x, y).map(|c| u32::from(c) << 3);
            let cvg = coverage(x, y);
            if cvg == 7 {
                return centre.map(|c| c as u8);
            }
            let neighbors = [
                (x - 1, y - 1),
                (x + 1, y - 1),
                (x - 2, y),
                (x + 2, y),
                (x - 1, y + 1),
                (x + 1, y + 1),
            ];
            let full: Vec<_> = neighbors
                .iter()
                .filter(|&&(nx, ny)| coverage(nx, ny) == 7)
                .map(|&(nx, ny)| colour(nx, ny))
                .collect();
            std::array::from_fn(|i| {
                let mut values = vec![centre[i]];
                values.extend(full.iter().map(|c| u32::from(c[i]) << 3));
                let (pen_min, pen_max) = penultimate(&values);
                let c = i64::from(centre[i]);
                let spread = i64::from(pen_min) + i64::from(pen_max) - 2 * c;
                (((spread * i64::from(7 - cvg) + 4) >> 3) + c) as u8
            })
        });
    }
}

/// Fetches past the top of RDRAM read zero, with zero coverage, rather than
/// the start of RAM (angrylion `rdram_read_idx16` and `rdram_read_pair16`
/// above the installed size). Below a frame that ends there, the dither
/// filter counts a lower neighbor below every channel and the antialiasing
/// filter finds no full lower neighbor. A frame that runs two lines past
/// the end shows its zero coverage directly: those pixels blend fully
/// toward their full upper neighbors, where the mirrored hidden bits would
/// give coverage 3.
#[test]
fn filters_read_zero_below_a_frame_that_ends_at_the_top_of_rdram() {
    use pinch64_rdp::RDRAM_BASE_BYTES;

    let width = 640;
    let rows = (V_END - V_START) / 2 + 1; // the line above the window, then the window
    let end = RDRAM_BASE_BYTES as u32;
    let base = end - rows * width * 2;
    let colour = |x: u32, y: u32| [0, 1, 2].map(|s| (hash(x, y, s) % 30 + 1) as u8);
    let written = |x: u32, y: u32| {
        let h = hash(x, y, 7) % 16;
        if h < 9 { 7 } else { h - 9 }
    };
    // Below the frame nothing answers.
    let stored = |x: u32, y: u32| (y < rows).then(|| (colour(x, y), written(x, y)));
    let channels = |x, y| stored(x, y).map_or([0; 3], |(c, _)| c);
    let coverage = |x, y| stored(x, y).map_or(0, |(_, cvg)| cvg);
    let full = |x, y| coverage(x, y) == 7;

    for (control, past) in [
        (AA_REPLICATE | DITHER_FILTER, 0),
        (AA_RESAMPLE_EXTRA, 0),
        (AA_RESAMPLE_EXTRA, 2),
    ] {
        let mut rdp = renderer();
        let mut bytes = Vec::with_capacity((width * rows * 2) as usize);
        let mut hidden = Vec::with_capacity((width * rows) as usize);
        for y in 0..rows {
            for x in 0..width {
                let [r, g, b] = colour(x, y).map(u16::from);
                let cvg = written(x, y);
                bytes.extend((r << 11 | g << 6 | b << 1 | (cvg >> 2) as u16).to_be_bytes());
                hidden.push((cvg & 3) as u8);
            }
        }
        rdp.rdram().unwrap().write(base as usize, &bytes).unwrap();
        rdp.write_hidden_rdram(base as usize / 2, &hidden).unwrap();
        // Fully covered white at the start of RAM, where a masked fetch
        // would wrap to.
        let white = vec![0xff; (width * 4) as usize];
        rdp.rdram().unwrap().write(0, &white).unwrap();
        rdp.write_hidden_rdram(0, &vec![3; (width * 2) as usize])
            .unwrap();
        program_vi(&mut rdp, TYPE_16 | control, width, 0x400, 0x400);
        let origin = base + (1 + past) * width * 2;
        rdp.set_vi_register(ViRegister::Origin, origin).unwrap();
        let scanout = rdp.scanout().unwrap();
        assert_window(&scanout, |x, line| {
            let y = line + 1 + past;
            let centre = channels(x, y);
            if control & DITHER_FILTER != 0 {
                // Replicate mode treats every pixel as fully covered.
                return std::array::from_fn(|i| {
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
                        let near = channels(x + dx - 1, y + dy - 1)[i];
                        sum += (i32::from(near) - i32::from(centre[i])).signum();
                    }
                    sum as u8
                });
            }
            let centre = centre.map(|c| u32::from(c) << 3);
            let cvg = coverage(x, y);
            if cvg == 7 {
                return centre.map(|c| c as u8);
            }
            let neighbors = [
                (x - 1, y - 1),
                (x + 1, y - 1),
                (x - 2, y),
                (x + 2, y),
                (x - 1, y + 1),
                (x + 1, y + 1),
            ];
            let covered: Vec<_> = neighbors
                .iter()
                .filter(|&&(nx, ny)| full(nx, ny))
                .map(|&(nx, ny)| channels(nx, ny))
                .collect();
            std::array::from_fn(|i| {
                let mut values = vec![centre[i]];
                values.extend(covered.iter().map(|c| u32::from(c[i]) << 3));
                let (pen_min, pen_max) = penultimate(&values);
                let c = i64::from(centre[i]);
                let spread = i64::from(pen_min) + i64::from(pen_max) - 2 * c;
                (((spread * i64::from(7 - cvg) + 4) >> 3) + c) as u8
            })
        });
    }
}

/// angrylion `vi_fetch_filter32` with the dither filter off, which applies
/// `video_filter32` below full coverage: the channels of the 32-bit pixel
/// at (`x`, `y`) with the given coverage. `fetch_quirk` replaces the lower
/// neighbors with the two-left and two-right ones.
fn antialias32(
    colour: impl Fn(u32, u32) -> [u8; 3],
    coverage: impl Fn(u32, u32) -> u32,
    x: u32,
    y: u32,
    fetch_quirk: bool,
) -> [u8; 3] {
    let centre = colour(x, y);
    let cvg = coverage(x, y);
    if cvg == 7 {
        return centre;
    }
    let (left, right) = ((x - 2, y), (x + 2, y));
    let (down_left, down_right) = if fetch_quirk {
        (left, right)
    } else {
        ((x - 1, y + 1), (x + 1, y + 1))
    };
    let neighbors = [
        (x - 1, y - 1),
        (x + 1, y - 1),
        left,
        right,
        down_left,
        down_right,
    ];
    let full: Vec<_> = neighbors
        .iter()
        .filter(|&&(nx, ny)| coverage(nx, ny) == 7)
        .map(|&(nx, ny)| colour(nx, ny))
        .collect();
    std::array::from_fn(|i| {
        let mut values = vec![u32::from(centre[i])];
        values.extend(full.iter().map(|c| u32::from(c[i])));
        let (pen_min, pen_max) = penultimate(&values);
        let c = i64::from(centre[i]);
        let spread = i64::from(pen_min) + i64::from(pen_max) - 2 * c;
        (((spread * i64::from(7 - cvg) + 4) >> 3) + c) as u8
    })
}

#[test]
fn antialiasing_32_bit_rounds_and_follows_the_fetch_quirk_between_lines() {
    let width = 640;
    let colour = |x: u32, y: u32| [0, 1, 2].map(|s| (hash(x, y, s) % 256) as u8);
    let coverage = |x: u32, y: u32| {
        let h = hash(x, y, 7) % 16;
        if h < 9 { 7 } else { h - 9 }
    };
    let mut bytes = Vec::with_capacity((width * LINES * 4) as usize);
    for y in 0..LINES {
        for x in 0..width {
            let [r, g, b] = colour(x, y);
            // Coverage in alpha bits 7:5, arbitrary low bits.
            let alpha = (coverage(x, y) << 5) as u8 | (hash(x, y, 9) % 32) as u8;
            bytes.extend([r, g, b, alpha]);
        }
    }
    // Whole lines; two output lines per source line, where the second of
    // each pair fetches the next source line with the quirk and lerps it in
    // by half; a 0.75 step, where only some fractional lines share their
    // source line with the line before; and a step of about a third, where
    // three output lines can share one source line and only the last of
    // them takes the quirk.
    for y_step in [0x400, 0x200, 0x300, 0x155] {
        let mut rdp = renderer();
        rdp.rdram().unwrap().write(FB as usize, &bytes).unwrap();
        program_vi(&mut rdp, TYPE_32 | AA_RESAMPLE_EXTRA, width, 0x400, y_step);
        rdp.set_vi_register(ViRegister::Origin, FB + width * 4)
            .unwrap();
        let scanout = rdp.scanout().unwrap();
        assert_window(&scanout, |x, line| {
            let source = line * y_step;
            let (y, y_frac) = (source >> 10, (source >> 5 & 31) as i32);
            let y = y + 1;
            let here = antialias32(colour, coverage, x, y, false);
            if y_frac == 0 {
                return here;
            }
            // A line that shares its source line with the previous output
            // line and not with the next one.
            let next = line * y_step + y_step;
            let previous_shared = line > 0 && ((line - 1) * y_step) >> 10 == source >> 10;
            let quirk = previous_shared && next >> 10 != source >> 10;
            let below = antialias32(colour, coverage, x, y + 1, quirk);
            lerp(here, below, y_frac)
        });
    }
}

const DIVOT: u32 = 1 << 4;

#[test]
fn divot_takes_the_median_of_three_unless_all_are_fully_covered() {
    let width = 640;
    let colour = |x: u32, y: u32| [0, 1, 2].map(|s| (hash(x, y, s + 20) % 256) as u8);
    // Mostly full coverage, so some runs of three are all full and the
    // antialiasing filter has full neighbors to blend with.
    let coverage = |x: u32, y: u32| {
        let h = hash(x, y, 27) % 16;
        if h < 11 { 7 } else { h - 11 }
    };
    let mut bytes = Vec::with_capacity((width * LINES * 4) as usize);
    for y in 0..LINES {
        for x in 0..width {
            let [r, g, b] = colour(x, y);
            bytes.extend([r, g, b, (coverage(x, y) << 5) as u8]);
        }
    }
    let mut rdp = renderer();
    rdp.rdram().unwrap().write(FB as usize, &bytes).unwrap();
    program_vi(
        &mut rdp,
        TYPE_32 | AA_RESAMPLE_EXTRA | DIVOT,
        width,
        0x400,
        0x400,
    );
    rdp.set_vi_register(ViRegister::Origin, FB + width * 4)
        .unwrap();
    let scanout = rdp.scanout().unwrap();
    assert_window(&scanout, |x, line| {
        let y = line + 1;
        let filtered = |x| antialias32(colour, coverage, x, y, false);
        let (left, centre, right) = (filtered(x - 1), filtered(x), filtered(x + 1));
        if [x - 1, x, x + 1].iter().all(|&x| coverage(x, y) == 7) {
            return centre;
        }
        std::array::from_fn(|i| {
            let mut three = [left[i], centre[i], right[i]];
            three.sort_unstable();
            three[1]
        })
    });
}
