// SPDX-License-Identifier: GPL-3.0-or-later

//! VI scanout fixtures executed by paraLLEl-RDP on a real Vulkan device.
//!
//! Register formats and values come from N64brew "Video Interface", revision 5791
//! (<https://n64brew.dev/wiki/Video_Interface?oldid=5791>): VI_CTRL TYPE 2 is 16-bit
//! 5/5/5/3 and AA_MODE 3 (REPLICATE) disables antialiasing and resampling;
//! H_VIDEO/V_VIDEO hold start in 25:16 and end in 9:0; X_SCALE/Y_SCALE are 2.10,
//! so 0x400 is one framebuffer pixel/line per output pixel/line. The fixtures use
//! the page's typical NTSC H_START 108 and its NTSC burst/total values, and keep
//! X_SCALE above the 0x200 REPLICATE erratum.
//!
//! The page does not document how 5-bit channels expand to 8 bits, so only the
//! upper five output bits are asserted. RGBA8888 in REPLICATE mode is
//! compared exactly, as upstream presents it. The output canvas is upstream's
//! presentation contract, not a guest observation: 640 pixels starting at
//! horizontal position 108 (`VI_H_OFFSET_NTSC`), and one output line per two
//! half-lines starting at half-line 34 (`VI_V_OFFSET_NTSC`) when not serrated.
//! The PAL fixture uses libdragon's PAL timing and upstream's 288-line PAL
//! canvas, described there.
//!
//! The page states that the screen "remains blanked for several pixels" after
//! H_START while the VI loads values for filtering, even in REPLICATE mode, but not
//! how many. Upstream blanks the first 8 and last 7 pixels of an active window inside
//! its canvas; the fixtures skip those columns rather than assert the counts. Upstream
//! also still draws the first TYPE 0 frame after a visible one, which the page does
//! not describe, so TYPE 0 is asserted only once it is the steady state.

mod common;

use common::*;
use pinch64_rdp::{Rdp, Scanout, ViRegister};

const FB: u32 = 0x0010_0000;
const FB_WIDTH: u32 = 640;
const CANVAS_H: u32 = 108;
const CANVAS_V: u32 = 34;
const H_START: u32 = 108;
const H_END: u32 = 748;
const V_START: u32 = 40; // half-lines; output row (40 - 34) / 2 = 3
const V_END: u32 = 440; // 400 half-lines: 200 active lines
const TYPE_16: u32 = 2;
const SERRATE: u32 = 1 << 6;
const AA_REPLICATE: u32 = 3 << 8;
/// Upstream's progressive output canvas: size, and the horizontal position
/// and half-line where it starts (`VI_H_OFFSET_*`, `VI_V_OFFSET_*`).
struct Canvas {
    width: u32,
    height: u32,
    h_offset: u32,
    v_offset: u32,
}
const NTSC: Canvas = Canvas {
    width: 640,
    height: 240,
    h_offset: CANVAS_H,
    v_offset: CANVAS_V,
};
// Undocumented upstream edge blanking inside an unclamped active window.
const LEFT_EDGE: u32 = 8;
const RIGHT_EDGE: u32 = 7;

fn rgba5551(r: u16, g: u16, b: u16) -> u16 {
    r << 11 | g << 6 | b << 1 | 1
}

/// A pattern whose channels identify the framebuffer column and row.
fn pattern(x: u32, y: u32) -> u16 {
    rgba5551(
        (x % 32) as u16,
        (y % 32) as u16,
        ((x / 32 + y / 32) % 32) as u16,
    )
}

fn program_vi(rdp: &mut Rdp, control: u32) {
    for (register, value) in [
        (ViRegister::Control, control),
        (ViRegister::Origin, FB),
        (ViRegister::Width, FB_WIDTH),
        (ViRegister::Burst, 0x03e5_2239),
        (ViRegister::VTotal, 525),
        (ViRegister::HTotal, 3093),
        (ViRegister::HVideo, H_START << 16 | H_END),
        (ViRegister::VVideo, V_START << 16 | V_END),
        (ViRegister::VBurst, 0x000e << 16 | 0x0204),
        (ViRegister::XScale, 0x400),
        (ViRegister::YScale, 0x400),
    ] {
        rdp.set_vi_register(register, value).unwrap();
    }
}

fn write_pattern(rdp: &mut Rdp, lines: u32) {
    let mut bytes = Vec::with_capacity((FB_WIDTH * lines * 2) as usize);
    for y in 0..lines {
        for x in 0..FB_WIDTH {
            bytes.extend(pattern(x, y).to_be_bytes());
        }
    }
    rdp.rdram().unwrap().write(FB as usize, &bytes).unwrap();
}

fn channels5(pixel: [u8; 4]) -> [u8; 3] {
    [pixel[0] >> 3, pixel[1] >> 3, pixel[2] >> 3]
}

fn expected5(color: u16) -> [u8; 3] {
    [
        (color >> 11 & 31) as u8,
        (color >> 6 & 31) as u8,
        (color >> 1 & 31) as u8,
    ]
}

/// Compares the active window, less the unasserted edge columns, against
/// `source(x, y)` and the canvas outside the window against black.
#[track_caller]
fn assert_scanout(scanout: &Scanout, source: impl Fn(u32, u32) -> u16) {
    assert_window(
        scanout,
        &NTSC,
        [H_START, H_END, V_START, V_END],
        3,
        |x, y| expected5(source(x, y)),
    );
}

/// Compares a progressive `canvas`: the active window given as
/// `[h_start, h_end, v_start, v_end]`, less its unasserted edge columns,
/// against `expected(x, y)`, and everything outside it against black. Output
/// channels are shifted right by `shift` before comparing.
#[track_caller]
fn assert_window(
    scanout: &Scanout,
    canvas: &Canvas,
    [h_start, h_end, v_start, v_end]: [u32; 4],
    shift: u8,
    expected: impl Fn(u32, u32) -> [u8; 3],
) {
    assert_eq!(
        (scanout.width, scanout.height),
        (canvas.width, canvas.height),
        "upstream progressive canvas"
    );
    assert_eq!(scanout.rgba.len(), (canvas.width * canvas.height) as usize);
    let first_row = (v_start - canvas.v_offset) / 2;
    let rows = (v_end - v_start) / 2;
    let first_column = h_start - canvas.h_offset;
    let last_column = first_column + (h_end - h_start);
    let mut mismatches = Vec::new();
    for y in 0..scanout.height {
        for x in 0..scanout.width {
            let pixel = scanout.pixel(x, y);
            let actual = [pixel[0] >> shift, pixel[1] >> shift, pixel[2] >> shift];
            let in_rows = (first_row..first_row + rows).contains(&y);
            if in_rows
                && ((first_column..first_column + LEFT_EDGE).contains(&x)
                    || (last_column - RIGHT_EDGE..last_column).contains(&x))
            {
                continue;
            }
            let active = in_rows && (first_column..last_column).contains(&x);
            let expected = if active {
                expected(x - first_column, y - first_row)
            } else {
                [0; 3]
            };
            if actual != expected {
                mismatches.push(format!("({x}, {y}): {actual:?}, expected {expected:?}"));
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
fn replicate_mode_scans_rgba5551_one_to_one() {
    let mut rdp = renderer();
    write_pattern(&mut rdp, 240);
    program_vi(&mut rdp, TYPE_16 | AA_REPLICATE);
    let scanout = rdp.scanout().unwrap();
    let sample = scanout.pixel(H_START - CANVAS_H + 33, (V_START - CANVAS_V) / 2 + 2);
    eprintln!("sample pixel (33, 2) RGBA8: {sample:?}");
    assert_scanout(&scanout, pattern);
}

/// A renderer created at 2x scans a progressive framebuffer the CPU wrote
/// out at twice the native size, each native pixel covering a 2x2 block of
/// the native scanout's color. A serrated field doubles only in width, since
/// upstream's deinterlacing doubles lines only at native scale. The renderer
/// keeps its scale through a rebuild, and a repeated scanout returns the
/// same 2x image.
#[test]
#[cfg_attr(
    pinch64_storage32,
    ignore = "The Android storage32 bank only accepts 1×"
)]
fn double_scale_doubles_cpu_written_scanout_and_survives_rebuild() {
    use pinch64_rdp::{RDRAM_BASE_BYTES, RdpDevice, RenderScale};

    let mut native = renderer();
    write_pattern(&mut native, 240);
    program_vi(&mut native, TYPE_16 | AA_REPLICATE);
    let expected = native.scanout().unwrap();
    program_vi(&mut native, TYPE_16 | AA_REPLICATE | SERRATE);
    let serrated = native.scanout().unwrap();
    assert_eq!(serrated.height, 2 * expected.height);

    let mut rdp = Rdp::scaled(RDRAM_BASE_BYTES, &RdpDevice::Own, RenderScale::Double).unwrap();
    for pass in 0..2 {
        assert_eq!(rdp.scale(), RenderScale::Double);
        write_pattern(&mut rdp, 240);
        program_vi(&mut rdp, TYPE_16 | AA_REPLICATE);
        let scanout = rdp.scanout().unwrap();
        assert_eq!(
            (scanout.width, scanout.height),
            (2 * expected.width, 2 * expected.height),
            "pass {pass}"
        );
        let mut mismatches = 0;
        for y in 0..expected.height {
            for x in 0..expected.width {
                let want = expected.pixel(x, y);
                for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                    mismatches += usize::from(scanout.pixel(2 * x + dx, 2 * y + dy) != want);
                }
            }
        }
        assert_eq!(mismatches, 0, "pass {pass}");
        assert!(rdp.repeat_scanout().unwrap() == scanout, "pass {pass}");
        program_vi(&mut rdp, TYPE_16 | AA_REPLICATE | SERRATE);
        let field = rdp.scanout().unwrap();
        assert_eq!(
            (field.width, field.height),
            (2 * serrated.width, serrated.height),
            "pass {pass}"
        );
        rdp = rdp.rebuild().unwrap();
    }
}

/// With anti-aliasing on, the VI reads coverage from hidden RDRAM. At 2x,
/// upstream copies native hidden values into its scaled samples only where
/// a color or depth word changed. A host change to hidden RDRAM alone must
/// still reach the 2x scanout: it matches the scanout of a renderer that
/// reached the same memory through upstream's own refresh, by rewriting
/// every color word after setting the same hidden values.
#[test]
#[cfg_attr(
    pinch64_storage32,
    ignore = "The Android storage32 bank only accepts 1×"
)]
fn double_scale_scanout_follows_hidden_only_changes() {
    use pinch64_rdp::{RDRAM_BASE_BYTES, RdpDevice, RenderScale};

    // VI_CONTROL AA mode 0: anti-alias and resample, fetching extra lines.
    const AA_RESAMPLE_FETCH: u32 = 0;
    let double = || Rdp::scaled(RDRAM_BASE_BYTES, &RdpDevice::Own, RenderScale::Double).unwrap();
    let mut rdp = double();
    let len = rdp.hidden_rdram_len();
    // No coverage bits in every other column.
    let partial: Vec<u8> = (0..len)
        .map(|i| if i % 2 == 0 { 0 } else { 0b11 })
        .collect();

    let mut reference = double();
    program_vi(&mut reference, TYPE_16 | AA_RESAMPLE_FETCH);
    reference.set_hidden_rdram(&partial).unwrap();
    let inverted: Vec<u8> = (0..240 * FB_WIDTH)
        .flat_map(|pixel| (!pattern(pixel % FB_WIDTH, pixel / FB_WIDTH)).to_be_bytes())
        .collect();
    reference
        .rdram()
        .unwrap()
        .write(FB as usize, &inverted)
        .unwrap();
    reference.scanout().unwrap();
    write_pattern(&mut reference, 240);
    let expected = reference.scanout().unwrap();

    write_pattern(&mut rdp, 240);
    program_vi(&mut rdp, TYPE_16 | AA_RESAMPLE_FETCH);
    rdp.set_hidden_rdram(&vec![0b11; len]).unwrap();
    let full = rdp.scanout().unwrap();
    // The coverage must change the picture, or this proves nothing.
    assert_ne!(full.rgba, expected.rgba);
    rdp.set_hidden_rdram(&partial).unwrap();
    let scanout = rdp.scanout().unwrap();
    assert_eq!(
        (scanout.width, scanout.height),
        (expected.width, expected.height)
    );
    let mismatches = (scanout.rgba.iter())
        .zip(&expected.rgba)
        .filter(|(a, b)| a != b)
        .count();
    assert_eq!(mismatches, 0);

    // Several ranges in one write, and another write right behind it, with
    // values that are wrong until the second one.
    rdp.set_hidden_rdram(&vec![0b11; len]).unwrap();
    let (start, half) = (FB as usize / 2, len / 2);
    let mut processor = rdp.processor().unwrap();
    processor
        .write_hidden_spans([
            (0, &partial[..start]),
            (start, &vec![0b11; 64][..]),
            (start + 64, &partial[start + 64..half]),
            (half, &partial[half..]),
        ])
        .unwrap();
    processor
        .write_hidden_rdram(start, &partial[start..start + 64])
        .unwrap();
    drop(processor);
    assert!(rdp.scanout().unwrap() == expected);

    // The first host write to a new renderer must follow its initial fill
    // of the scaled hidden copy (all 3s) rather than be overwritten by it.
    let mut first = double();
    write_pattern(&mut first, 240);
    program_vi(&mut first, TYPE_16 | AA_RESAMPLE_FETCH);
    first.set_hidden_rdram(&partial).unwrap();
    assert_eq!(first.scanout().unwrap().rgba, expected.rgba);
}

#[test]
fn wide_scanout_refreshes_every_page_even_when_the_range_wraps() {
    use pinch64_rdp::{RDRAM_BASE_BYTES, RDRAM_EXPANDED_BYTES};

    // RGBA8888 in replicate mode. Hold (8, 32) at the same physical
    // address and change its color so a previous upload cannot pass.
    const PIXEL: u32 = 0x0020_0020;
    for (size, pitch, rows, step) in [
        (RDRAM_BASE_BYTES, 4014, 128, 2),
        (RDRAM_EXPANDED_BYTES, 3978, 174, 3),
    ] {
        let mut rdp = Rdp::new(size).unwrap();
        eprintln!("paraLLEl-RDP device: {}", rdp.device());
        program_vi(&mut rdp, 3 | AA_REPLICATE);
        let origin = PIXEL - (32 * step * pitch + 8) * 4;
        rdp.set_vi_register(ViRegister::Origin, origin).unwrap();
        rdp.set_vi_register(ViRegister::Width, pitch).unwrap();
        rdp.set_vi_register(ViRegister::YScale, step << 10).unwrap();
        // At 'rows', the pinned VI's padded fetch covers exactly all
        // 1024-byte pages once rounded, despite being shorter than RAM.
        // One row either way gives a partial wrap and more than a lap.
        // Past the end of RAM no chip answers, so the fetch reads zero
        // there rather than the low bytes the range wraps onto.
        for (height, red) in [(rows - 1, 17), (rows, 85), (rows + 1, 153)] {
            let y = height - 4;
            let after_wrap = origin + (y * step * pitch + 9) * 4 - size as u32;
            let mut map = rdp.rdram().unwrap();
            map.write(PIXEL as usize, &[red, 0, 0, 255]).unwrap();
            map.write(after_wrap as usize, &[0, red, 0, 255]).unwrap();
            map.finish().unwrap();
            let window = CANVAS_V << 16 | (CANVAS_V + 2 * height);
            rdp.set_vi_register(ViRegister::VVideo, window).unwrap();
            let scanout = rdp.scanout().unwrap();
            assert_eq!(scanout.pixel(8, 32), [red, 0, 0, 255], "{size}, {height}");
            assert_eq!(scanout.pixel(9, y), [0, 0, 0, 255], "{size}, {height}");
        }
    }
}

/// The VI fetch address is 24 bits wide, and no chip answers above the
/// installed RDRAM, so those pixels read zero (N64brew "RDRAM Interface",
/// revision 5302, "Accesses outside of mapped RDRAM chips";
/// angrylion-rdp-plus `rdram_read_idx16`). A frame that runs off the end
/// turns black there instead of showing the start of RAM, and one that
/// starts above the end is black throughout.
#[test]
fn scanout_above_installed_rdram_reads_zero() {
    use pinch64_rdp::{RDRAM_BASE_BYTES, RDRAM_EXPANDED_BYTES};

    const LINES: u32 = 200;
    const KEPT: u32 = 120;
    let line_bytes = FB_WIDTH * 2;
    for size in [RDRAM_BASE_BYTES, RDRAM_EXPANDED_BYTES] {
        let end = size as u32;
        let mut rdp = Rdp::new(size).unwrap();
        // Fill all of RAM so any mirrored fetch would show color.
        let at = |pixel: u32| pattern(pixel % FB_WIDTH, pixel / FB_WIDTH % 240);
        let bytes: Vec<u8> = (0..end / 2)
            .flat_map(|pixel| at(pixel).to_be_bytes())
            .collect();
        rdp.rdram().unwrap().write(0, &bytes).unwrap();
        program_vi(&mut rdp, TYPE_16 | AA_REPLICATE);

        let straddle = end - KEPT * line_bytes;
        rdp.set_vi_register(ViRegister::Origin, straddle).unwrap();
        assert_scanout(&rdp.scanout().unwrap(), |x, y| {
            if y < KEPT {
                at(straddle / 2 + y * FB_WIDTH + x)
            } else {
                0
            }
        });

        // A whole frame above the end, and a 24-bit origin whose low bits
        // name installed memory, both read nothing.
        for origin in [end + 0x1_0000, 0x00ff_0000 - LINES * line_bytes] {
            rdp.set_vi_register(ViRegister::Origin, origin).unwrap();
            assert_scanout(&rdp.scanout().unwrap(), |_, _| 0);
        }
    }
}

#[test]
fn deinterlaced_rows_round_halves_up() {
    // RGBA8888 rows with arbitrary codes, so neighboring rows have odd sums.
    // A linear sampler leaves that tie to the driver; the deinterlace pass
    // must write the mean rounded up wherever it runs. llvmpipe rounded ties
    // up before the rounding patch too, so only a driver that rounds them
    // down tells the patched and unpatched banks apart.
    let mut rdp = renderer();
    let lines = 240;
    let mut bytes = Vec::with_capacity((FB_WIDTH * lines * 4) as usize);
    for y in 0..lines {
        for x in 0..FB_WIDTH {
            bytes.extend([
                (x * 7 + y * 13) as u8,
                (x * 3 + y * 101) as u8,
                (x * 29 + y * 5) as u8,
                255,
            ]);
        }
    }
    rdp.rdram().unwrap().write(FB as usize, &bytes).unwrap();
    program_vi(&mut rdp, 3 | AA_REPLICATE | SERRATE);
    for (field, interpolated_parity) in [(0, 0), (1, 1)] {
        rdp.set_vi_register(ViRegister::VCurrent, field).unwrap();
        let scanout = rdp.scanout().unwrap();
        assert_eq!((scanout.width, scanout.height), (640, 480));
        let mut ties = 0;
        for row in (100..400).filter(|row| row % 2 == interpolated_parity) {
            for column in 0..scanout.width {
                let above = scanout.pixel(column, row - 1);
                let below = scanout.pixel(column, row + 1);
                let expected: [u8; 4] = std::array::from_fn(|channel| {
                    let sum = u16::from(above[channel]) + u16::from(below[channel]);
                    ties += usize::from(sum % 2 == 1);
                    sum.div_ceil(2) as u8
                });
                assert_eq!(
                    scanout.pixel(column, row),
                    expected,
                    "interpolated pixel ({column}, {row}) with V_CURRENT={field}"
                );
            }
        }
        assert!(ties > 10_000, "{ties} rounding ties with V_CURRENT={field}");
    }
}

#[test]
fn serrated_scanout_doubles_ntsc_height_and_tracks_field_phase() {
    let mut rdp = renderer();
    write_pattern(&mut rdp, 240);
    let progressive = TYPE_16 | AA_REPLICATE;
    program_vi(&mut rdp, progressive | SERRATE);

    // Source rows 31 and 32 have green values 31 and 0. They land on
    // field canvas rows 34 and 35. The quarter-texel offsets in the
    // deinterlace pass put their centers on odd output rows for V_CURRENT
    // bit 0 clear and even output rows for it set.
    let x = 33;
    for (field, first_row) in [(0, 69), (1, 68)] {
        rdp.set_vi_register(ViRegister::VCurrent, field).unwrap();
        let scanout = rdp.scanout().unwrap();
        assert_eq!(
            (scanout.width, scanout.height),
            (640, 480),
            "native serrated NTSC canvas with V_CURRENT={field}"
        );
        assert_eq!(
            [
                channels5(scanout.pixel(x, first_row)),
                channels5(scanout.pixel(x, first_row + 2)),
            ],
            [expected5(pattern(x, 31)), expected5(pattern(x, 32))],
            "source row centers with V_CURRENT={field}"
        );
        // Upstream expands green 31 to 248 (`extract_vram.comp` shifts left
        // by 3), so the mean of 248 and 0 is exact and keeps 15 in the upper
        // five bits.
        assert_eq!(channels5(scanout.pixel(x, first_row + 1))[1], 15);
    }

    rdp.set_vi_register(ViRegister::Control, progressive)
        .unwrap();
    assert_scanout(&rdp.scanout().unwrap(), pattern);
}

/// An RGBA8888 pattern whose bytes vary by column (repeating every 256)
/// and row.
fn pattern32(x: u32, y: u32) -> [u8; 3] {
    [
        (x * 7 + y * 13) as u8,
        (x * 3 + y * 101) as u8,
        (x * 29 + y * 5) as u8,
    ]
}

#[test]
fn each_scanout_follows_the_vi_mode_programmed_for_it() {
    // Each scanout reads only the registers set before it: after a change of
    // pixel size, framebuffer width, origin, active window or scale, the
    // asserted canvas (all but each window's edge columns, upper five bits of
    // 16-bit channels) shows only the new mode. Progressive REPLICATE modes
    // only, with timing unchanged; the scale steps are whole, so no
    // resampling filter applies.
    const FB32: u32 = 0x0020_0000;
    // Wider than the window, and a byte stride (1408) unlike the 16-bit
    // modes' (1280).
    const WIDTH32: u32 = 352;
    let mut rdp = renderer();
    write_pattern(&mut rdp, 400);
    let mut bytes = Vec::new();
    for y in 0..120 {
        for x in 0..WIDTH32 {
            bytes.extend(pattern32(x, y));
            bytes.push(255);
        }
    }
    rdp.rdram().unwrap().write(FB32 as usize, &bytes).unwrap();
    let full = [H_START, H_END, V_START, V_END];
    let shifted = 8 * FB_WIDTH * 2;

    program_vi(&mut rdp, TYPE_16 | AA_REPLICATE);
    assert_window(&rdp.scanout().unwrap(), &NTSC, full, 3, |x, y| {
        expected5(pattern(x, y))
    });

    // 32-bit, half the width, a narrower and shorter window elsewhere.
    let narrow = [H_START + 100, H_START + 420, 60, 300];
    for (register, value) in [
        (ViRegister::Control, 3 | AA_REPLICATE),
        (ViRegister::Origin, FB32),
        (ViRegister::Width, WIDTH32),
        (ViRegister::HVideo, narrow[0] << 16 | narrow[1]),
        (ViRegister::VVideo, narrow[2] << 16 | narrow[3]),
    ] {
        rdp.set_vi_register(register, value).unwrap();
    }
    assert_window(&rdp.scanout().unwrap(), &NTSC, narrow, 0, pattern32);

    // Back to 16-bit with an inset window, then the full window from an
    // origin eight lines further on.
    let inset = [H_START + 40, H_END - 40, 100, 400];
    for (register, value) in [
        (ViRegister::Control, TYPE_16 | AA_REPLICATE),
        (ViRegister::Origin, FB),
        (ViRegister::Width, FB_WIDTH),
        (ViRegister::HVideo, inset[0] << 16 | inset[1]),
        (ViRegister::VVideo, inset[2] << 16 | inset[3]),
    ] {
        rdp.set_vi_register(register, value).unwrap();
    }
    assert_window(&rdp.scanout().unwrap(), &NTSC, inset, 3, |x, y| {
        expected5(pattern(x, y))
    });

    program_vi(&mut rdp, TYPE_16 | AA_REPLICATE);
    rdp.set_vi_register(ViRegister::Origin, FB + shifted)
        .unwrap();
    assert_window(&rdp.scanout().unwrap(), &NTSC, full, 3, |x, y| {
        expected5(pattern(x, y + 8))
    });

    // Double X_SCALE and Y_SCALE to 2.0: output pixel (x, y) samples framebuffer
    // pixel 2x of line 2y without filtering in REPLICATE, running on into
    // the following line past column 319. Then restore one-to-one.
    rdp.set_vi_register(ViRegister::Origin, FB).unwrap();
    rdp.set_vi_register(ViRegister::XScale, 0x800).unwrap();
    rdp.set_vi_register(ViRegister::YScale, 0x800).unwrap();
    assert_window(&rdp.scanout().unwrap(), &NTSC, full, 3, |x, y| {
        let index = 2 * y * FB_WIDTH + 2 * x;
        expected5(pattern(index % FB_WIDTH, index / FB_WIDTH))
    });
    rdp.set_vi_register(ViRegister::XScale, 0x400).unwrap();
    rdp.set_vi_register(ViRegister::YScale, 0x400).unwrap();
    assert_window(&rdp.scanout().unwrap(), &NTSC, full, 3, |x, y| {
        expected5(pattern(x, y))
    });
}

#[test]
fn interlaced_fields_from_alternate_lines_weave_in_order() {
    // libdragon e356bf3 (`display.c`, `__display_callback`) drives 480-line
    // interlaced output this way: SERRATE, Y_SCALE 0x800 (`VI_Y_SCALE_SET(480)`
    // in `vi.h`), and each field's origin one framebuffer line further on
    // when V_CURRENT bit 0 reads clear. Its handler runs at V_INTR 2, before
    // V_START, so the bit it reads is the field it programs. Each field
    // fetches every other framebuffer line. If libdragon's 480i output is
    // right on hardware, the two fields together must put framebuffer row r
    // on serrated canvas row r + (V_START - 34) (V_START even) in both
    // fields, so the weave keeps the framebuffer's row order. angrylion
    // (`lowerfield`) also shows the bit-clear field lower; ares's software
    // fallback instead weaves without an origin shift. The rows between,
    // which the deinterlace pass interpolates, are left to
    // `deinterlaced_rows_round_halves_up`.
    let mut rdp = renderer();
    write_pattern(&mut rdp, 480);
    program_vi(&mut rdp, TYPE_16 | AA_REPLICATE | SERRATE);
    rdp.set_vi_register(ViRegister::YScale, 0x800).unwrap();
    let first_column = H_START - CANVAS_H;
    let columns = first_column + LEFT_EDGE..first_column + (H_END - H_START) - RIGHT_EDGE;
    // A serrated canvas row is one half-line, counted from VI_V_OFFSET_NTSC;
    // upstream rounds the start down to a whole line.
    let offset = 2 * ((V_START - CANVAS_V) / 2);
    // The active window holds (V_END - V_START) / 2 lines per field.
    let field_lines = (V_END - V_START) / 2;
    for field in [0, 1] {
        let parity = 1 - field;
        let origin = FB + parity * FB_WIDTH * 2;
        rdp.set_vi_register(ViRegister::Origin, origin).unwrap();
        rdp.set_vi_register(ViRegister::VCurrent, field).unwrap();
        let scanout = rdp.scanout().unwrap();
        assert_eq!((scanout.width, scanout.height), (640, 480));
        let mut mismatches = 0;
        for line in 0..field_lines {
            let source = 2 * line + parity;
            for x in columns.clone() {
                let expected = expected5(pattern(x - first_column, source));
                let actual = channels5(scanout.pixel(x, source + offset));
                mismatches += usize::from(actual != expected);
            }
        }
        assert_eq!(
            mismatches, 0,
            "field {field}: framebuffer row r must be canvas row r + {offset}"
        );
    }
}

#[test]
fn pal_timing_moves_the_canvas_and_ntsc_timing_restores_it() {
    // libdragon e356bf3 `vi_pal_p` (`vi.h`): BURST 0x0404233a, V_SYNC 625,
    // H_SYNC 0x150c69, LEAP 0x0c6f0c6e, H_VIDEO 128..768, V_VIDEO 95..569,
    // V_BURST 0x0009026b. Upstream reads only V_SYNC and the window of
    // these: it treats V_SYNC above 550 as PAL and then presents a 288-line
    // canvas starting at horizontal position 128 and half-line 44
    // (`VI_*_OFFSET_PAL`, `VI_V_RES_PAL`), rounding the odd V_START down to a
    // whole line. That canvas and rounding are its presentation contract;
    // the fixture checks that the PAL window lands inside it where the
    // registers and that contract place it, and that switching V_SYNC and
    // the window back restores the NTSC canvas.
    const PAL: Canvas = Canvas {
        width: 640,
        height: 288,
        h_offset: 128,
        v_offset: 44,
    };
    let mut rdp = renderer();
    write_pattern(&mut rdp, 248);
    program_vi(&mut rdp, TYPE_16 | AA_REPLICATE);
    assert_scanout(&rdp.scanout().unwrap(), pattern);

    let window = [128, 768, 95, 569];
    for (register, value) in [
        (ViRegister::Burst, 0x0404_233a),
        (ViRegister::VTotal, 625),
        (ViRegister::HTotal, 0x0015_0c69),
        (ViRegister::HTotalLeap, 0x0c6f_0c6e),
        (ViRegister::HVideo, window[0] << 16 | window[1]),
        (ViRegister::VVideo, window[2] << 16 | window[3]),
        (ViRegister::VBurst, 0x0009_026b),
    ] {
        rdp.set_vi_register(register, value).unwrap();
    }
    assert_window(&rdp.scanout().unwrap(), &PAL, window, 3, |x, y| {
        expected5(pattern(x, y))
    });

    program_vi(&mut rdp, TYPE_16 | AA_REPLICATE);
    assert_scanout(&rdp.scanout().unwrap(), pattern);
}

#[test]
fn steady_blank_type_outputs_no_image() {
    let mut rdp = renderer();
    write_pattern(&mut rdp, 240);
    program_vi(&mut rdp, TYPE_16 | AA_REPLICATE);
    let visible = rdp.scanout().unwrap();
    rdp.set_vi_register(ViRegister::Control, AA_REPLICATE)
        .unwrap();
    let _transition = rdp.scanout().unwrap();
    let continuation = rdp.continuation().unwrap();
    let scanout = rdp.scanout().unwrap();
    assert_scanout(&visible, pattern);
    // "Off" may surface as no image at all (upstream returns 0x0 here) or as a
    // black canvas; framebuffer content in either form is a failure.
    let no_image = scanout.width == 0 && scanout.height == 0 && scanout.rgba.is_empty();
    let black = !scanout.rgba.is_empty() && scanout.rgba.iter().all(|p| p[..3] == [0, 0, 0]);
    assert!(
        no_image || black,
        "TYPE 0 (off) showed a {}x{} image with framebuffer content",
        scanout.width,
        scanout.height
    );
    eprintln!(
        "steady TYPE 0 form: {}",
        if no_image {
            "no image (0x0)"
        } else {
            "black canvas"
        }
    );

    let mut rebuilt = renderer();
    write_pattern(&mut rebuilt, 240);
    program_vi(&mut rebuilt, AA_REPLICATE);
    rebuilt.set_continuation(continuation).unwrap();
    let restored = rebuilt.scanout().unwrap();
    assert_eq!(
        (restored.width, restored.height),
        (scanout.width, scanout.height)
    );
    assert!(restored.rgba == scanout.rgba, "steady blank after rebuild");
}

/// RDP output and VI scanout share RDRAM: a FILL rectangle drawn into the scanned
/// framebuffer appears in the next scanout with the fill color's channels.
#[test]
fn scanout_observes_rdp_fill() {
    const RED: u16 = 0xf801;
    let mut rdp = renderer();
    write_pattern(&mut rdp, 240);
    submit(
        &mut rdp,
        &[
            set_color_image(FORMAT_RGBA, SIZE_16, FB_WIDTH, FB),
            set_scissor(0, 0, px(FB_WIDTH - 1), px(240)),
            set_other_modes_cycle(CYCLE_FILL),
            set_fill_color(u32::from(RED) << 16 | u32::from(RED)),
            fill_rectangle(px(64), px(16), px(127), px(31)),
            sync_full(),
        ],
    );
    program_vi(&mut rdp, TYPE_16 | AA_REPLICATE);
    let scanout = rdp.scanout().unwrap();
    assert_scanout(&scanout, |x, y| {
        if (64..=127).contains(&x) && (16..=31).contains(&y) {
            RED
        } else {
            pattern(x, y)
        }
    });
}

#[test]
fn independent_vulkan_contexts_render_on_separate_threads_and_survive_early_retirement() {
    let mut first = renderer();
    write_pattern(&mut first, 240);
    program_vi(&mut first, TYPE_16 | AA_REPLICATE);
    assert_scanout(&first.scanout().unwrap(), pattern);

    let (child_ready, wait_for_child) = std::sync::mpsc::sync_channel(0);
    let (first_retired, wait_for_first_retirement) = std::sync::mpsc::sync_channel(0);
    let worker = std::thread::spawn(move || {
        const GREEN: u16 = 0x07c1;
        let pixels = GREEN.to_be_bytes().repeat((FB_WIDTH * 240) as usize);
        let mut second = renderer();
        second.rdram().unwrap().write(FB as usize, &pixels).unwrap();
        program_vi(&mut second, TYPE_16 | AA_REPLICATE);
        child_ready.send(()).unwrap();
        assert_scanout(&second.scanout().unwrap(), |_, _| GREEN);
        wait_for_first_retirement.recv().unwrap();
        assert_scanout(&second.scanout().unwrap(), |_, _| GREEN);
    });
    wait_for_child.recv().unwrap();
    assert_scanout(&first.scanout().unwrap(), pattern);
    drop(first);
    first_retired.send(()).unwrap();
    worker.join().unwrap();
}

#[test]
fn independent_vulkan_contexts_can_drop_the_first_while_the_second_is_live() {
    let first = renderer();
    let second = renderer();
    drop(first);
    drop(second);
}
