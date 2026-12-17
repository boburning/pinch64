// SPDX-License-Identifier: GPL-3.0-or-later

//! The pinned libdragon scene (`tests/fixtures/libdragon-rdp-scene`) through
//! `pinch64 cartridge run --render`. libdragon's `rdpq` builds the triangles
//! in its RSP microcode and sends them over DPC. The guest CPU then reads
//! pixels and Z values back and prints them on IS-Viewer.
//!
//! The fixture README derives each expectation from the scene's geometry and
//! the Programming Manual's rules: interpolated depth and its crossing,
//! coverage 4 under a top edge on a half pixel, and bilinear filtering that is
//! linear in S. No expected value comes from a renderer's output, except
//! the VI placement: the scanout checks use the placement measured on this
//! ROM's 320x240 mode in Pinch64, twice as wide and one line lower, and
//! compare it with the pixels the guest read back.

use super::*;

const ROM: &[u8] = include_bytes!("../fixtures/libdragon-rdp-scene/rdpscene.z64");
const WIDTH: usize = 320;
const BACKGROUND: u32 = 0x1010_1000;
const RED: u32 = 0xff00_00e0;
const GREEN: u32 = 0x00ff_00e0;
const BLUE: u32 = 0x0000_ffe0;
const CLEARED_Z: u32 = 0xfffc;

/// What the guest printed: framebuffer rows and the Z row, each with its
/// first x.
struct Readback {
    rows: Vec<(usize, usize, Vec<u32>)>,
    z: (usize, Vec<u32>),
}

impl Readback {
    fn parse(text: &str) -> Self {
        let mut rows = Vec::new();
        let mut z = None;
        for line in text.lines() {
            let mut words = line.split_whitespace();
            let tag = words.next();
            if !matches!(tag, Some("ROW" | "ZROW")) {
                continue;
            }
            let mut number = || words.next().unwrap().parse::<usize>().unwrap();
            let (y, x0) = (number(), number());
            let values = words.map(|word| u32::from_str_radix(word, 16).unwrap());
            if tag == Some("ROW") {
                rows.push((y, x0, values.collect()));
            } else {
                assert_eq!(y, 40);
                z = Some((x0, values.collect()));
            }
        }
        Self {
            rows,
            z: z.expect("no ZROW line"),
        }
    }

    fn pixel(&self, x: usize, y: usize) -> u32 {
        let (_, x0, values) = self.rows.iter().find(|row| row.0 == y).unwrap();
        values[x - x0]
    }

    fn z(&self, x: usize) -> u32 {
        self.z.1[x - self.z.0]
    }
}

/// The 15-bit depth a stored Z halfword decodes to, through the manual's
/// 14-bit float of `z << 3`.
fn decoded_z(stored: u32) -> f64 {
    let float = stored >> 2;
    let (exponent, mantissa) = ((float >> 11) as usize, float & 0x7ff);
    const BASE: [u32; 8] = [
        0, 0x20000, 0x30000, 0x38000, 0x3c000, 0x3e000, 0x3f000, 0x3f800,
    ];
    const SHIFT: [u32; 8] = [6, 5, 4, 3, 2, 1, 0, 0];
    f64::from(BASE[exponent] + (mantissa << SHIFT[exponent])) / 8.0
}

fn channel(pixel: u32, shift: u32) -> u32 {
    (pixel >> shift) & 0xff
}

fn coverage(pixel: u32) -> u32 {
    (pixel & 0xff) >> 5
}

fn check_depth(readback: &Readback, mismatches: &mut Vec<String>) {
    // The crossing at x = 80 lies about 29 pixels from where the quads'
    // diagonal seams cross row 40. The two planes tie there, so either
    // color may win.
    for x in 19..=140 {
        let pixel = readback.pixel(x, 40);
        let allowed: &[u32] = match x {
            20..=79 => &[RED],
            80 => &[RED, GREEN],
            81..=139 => &[GREEN],
            _ => &[BACKGROUND],
        };
        if !allowed.contains(&pixel) {
            mismatches.push(format!(
                "depth ({x}, 40): {pixel:#010x}, expected one of {allowed:#010x?}"
            ));
        }
    }
    for x in [19, 140] {
        if readback.z(x) != CLEARED_Z {
            mismatches.push(format!(
                "Z at {x}: {:#06x}, expected cleared",
                readback.z(x)
            ));
        }
    }
    for x in 20..140 {
        let along = (x - 20) as f64 / 120.0;
        let nearest = (0.1 + 0.8 * along).min(0.9 - 0.8 * along) * f64::from(0x7fff);
        let difference = decoded_z(readback.z(x)) - nearest;
        // Decoding floors by up to one float step (8 at exponent 0),
        // libdragon truncates each vertex Z to an integer (up to 1), and the
        // RDP's fixed-point setup and stepping can add about 1 either way.
        if !(-10.0..=1.0).contains(&difference) {
            mismatches.push(format!(
                "Z at {x}: {:#06x} decodes {difference:+.2} from {nearest:.2}",
                readback.z(x)
            ));
        }
    }
}

fn check_coverage(readback: &Readback, mismatches: &mut Vec<String>) {
    for x in 176..304 {
        if readback.pixel(x, 19) != BACKGROUND {
            mismatches.push(format!(
                "({x}, 19): {:#010x}, expected background",
                readback.pixel(x, 19)
            ));
        }
    }
    for y in [20, 21] {
        for x in (176..180).chain(300..304) {
            if readback.pixel(x, y) != BACKGROUND {
                mismatches.push(format!(
                    "({x}, {y}): {:#010x}, expected background",
                    readback.pixel(x, y)
                ));
            }
        }
    }
    for x in 182..=297 {
        // Half covered: coverage 4, and a color strictly between the
        // background and blue in each channel.
        let pixel = readback.pixel(x, 20);
        let between = [24, 16, 8].iter().all(|&shift| {
            let (low, high) = (
                channel(BACKGROUND, shift).min(channel(BLUE, shift)),
                channel(BACKGROUND, shift).max(channel(BLUE, shift)),
            );
            (low + 1..high).contains(&channel(pixel, shift))
        });
        if coverage(pixel) != 4 || !between {
            mismatches.push(format!(
                "edge ({x}, 20): {pixel:#010x}, expected coverage 4 between"
            ));
        }
        if readback.pixel(x, 21) != BLUE {
            mismatches.push(format!(
                "({x}, 21): {:#010x}, expected {BLUE:#010x}",
                readback.pixel(x, 21)
            ));
        }
    }
}

fn check_filter(readback: &Readback, mismatches: &mut Vec<String>) {
    for y in [149, 150] {
        let mut previous = None;
        for x in 22..=138 {
            let s = 0.5 + (x - 20) as f64 * 0.05;
            let pixel = readback.pixel(x, y);
            let value = channel(pixel, 24);
            let solid = [16, 8].iter().all(|&shift| channel(pixel, shift) == value);
            // The 5-bit S fraction floors by up to 33/32 and the filter
            // rounds by up to 1/2. The setup and edge walk can be one
            // fraction step (33/32) off either way.
            let error = f64::from(value) - 33.0 * s;
            if !(-2.6..=1.6).contains(&error) || !solid || coverage(pixel) != 7 {
                mismatches.push(format!(
                    "filter ({x}, {y}): {pixel:#010x}, expected {:.2}",
                    33.0 * s
                ));
            }
            if previous.is_some_and(|previous| value <= previous) {
                mismatches.push(format!("filter ({x}, {y}): {value} does not increase"));
            }
            previous = Some(value);
        }
    }
}

#[test]
fn a_pinned_libdragon_scene_matches_independent_expectations() {
    let scratch = Scratch::new("homebrew-scene");
    let rom = scratch.file("rdpscene.z64", ROM);
    let picture = scratch.0.join("scene.ppm");
    let args = [
        "--fields",
        "60",
        "--render",
        "--rdp-draws",
        "--is-viewer",
        "--until-output",
        "SCENE DONE",
        "--scanout",
        picture.to_str().unwrap(),
    ];
    let (output, json) = run_json(&rom, &args);
    assert!(output.status.success(), "{json}");
    eprintln!("renderer: {}", json["renderer"]);
    assert!(json["renderer"].is_string());
    assert_eq!(json["halt"], Value::Null);
    assert_eq!(json["is_viewer"]["dropped"], 0);

    // The scene submits the color clear and the seven triangles into the
    // RGBA32 image, and the Z clear. Field requests may split the work, so
    // the counts are summed per image shape; the allocator places both
    // images, so their addresses are not compared.
    let mut totals = std::collections::BTreeMap::new();
    for field in json["fields"].as_array().unwrap() {
        for target in field["rdp_draws"]["targets"].as_array().unwrap() {
            let key = (
                target["width"].as_u64().unwrap(),
                target["bytes_per_pixel"].as_u64().unwrap(),
            );
            let total: &mut [u64; 3] = totals.entry(key).or_default();
            for (sum, name) in
                total
                    .iter_mut()
                    .zip(["fill_rectangles", "triangles", "texture_rectangles"])
            {
                *sum += target[name].as_u64().unwrap();
            }
        }
    }
    let width = WIDTH as u64;
    assert_eq!(
        totals,
        [((width, 2), [1, 0, 0]), ((width, 4), [1, 7, 0])].into(),
        "{json}"
    );

    let readback = Readback::parse(json["is_viewer"]["output"].as_str().unwrap());
    let mut mismatches = Vec::new();
    check_depth(&readback, &mut mismatches);
    check_coverage(&readback, &mut mismatches);
    check_filter(&readback, &mut mismatches);

    // The VI shows the same pixels: each framebuffer pixel covers two
    // scanout columns, one line lower.
    let bytes = std::fs::read(&picture).unwrap();
    let (width, height, rgb) = super::rendered::ppm(&bytes);
    assert_eq!((width, height), (640, 240));
    let ramp = |x| (x, 150, readback.pixel(x, 150));
    let probes = [
        (50, 60, RED),
        (110, 60, GREEN),
        (240, 50, BLUE),
        (5, 5, BACKGROUND),
        ramp(30),
        ramp(100),
        ramp(130),
    ];
    for (x, y, expected) in probes {
        for column in [2 * x, 2 * x + 1] {
            let at = 3 * ((y + 1) * width as usize + column);
            let shown = [rgb[at], rgb[at + 1], rgb[at + 2]].map(u32::from);
            let wanted = [24, 16, 8].map(|shift| channel(expected, shift));
            if shown != wanted {
                mismatches.push(format!(
                    "scanout ({column}, {}): {shown:?}, expected {wanted:?}",
                    y + 1
                ));
            }
        }
    }
    assert!(mismatches.is_empty(), "{}", mismatches.join("\n"));
}
