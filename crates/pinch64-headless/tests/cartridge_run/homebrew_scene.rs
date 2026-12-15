// SPDX-License-Identifier: GPL-3.0-or-later

//! The pinned libdragon scene (`tests/fixtures/libdragon-rdp-scene`) through
//! `pinch64 cartridge run --render`. libdragon's `rdpq` builds the triangles
//! in its RSP microcode and sends them over DPC. The guest CPU then reads
//! pixels and Z values back and prints them on IS-Viewer.
//!
//! The fixture README derives each expectation from the scene's geometry and
//! the Programming Manual's rules: interpolated depth and its crossing,
//! coverage 4 under a top edge on a half pixel, and bilinear filtering that is
//! linear in S. No expected value comes from a renderer's output. The VI
//! checks use the placement measured on this ROM's 320x240 mode: twice as
//! wide, and one line lower.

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
                assert_eq!(y, 60);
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
    for x in 19..=140 {
        let expected = match x {
            20..=80 => RED,
            81..=139 => GREEN,
            _ => BACKGROUND,
        };
        let pixel = readback.pixel(x, 60);
        if pixel != expected {
            mismatches.push(format!(
                "depth ({x}, 60): {pixel:#010x}, expected {expected:#010x}"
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
        if !(-8.5..=0.5).contains(&difference) {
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
            if (f64::from(value) - 33.0 * s).abs() > 1.5 || !solid || coverage(pixel) != 7 {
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

    // One field request submits the whole scene: the color clear and the
    // seven triangles into the RGBA32 image, and the Z clear.
    let drawing: Vec<_> = json["fields"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|field| field["rdp_draws"]["targets"] != serde_json::json!([]))
        .collect();
    assert_eq!(drawing.len(), 1, "{json}");
    // The allocator places both images, so only their shapes are compared.
    let mut targets = drawing[0]["rdp_draws"]["targets"].clone();
    for target in targets.as_array_mut().unwrap() {
        target.as_object_mut().unwrap().remove("physical").unwrap();
    }
    let target = |bytes: u32, fills: u32, triangles: u32| {
        serde_json::json!({
            "width": WIDTH,
            "bytes_per_pixel": bytes,
            "triangles": triangles,
            "texture_rectangles": 0,
            "fill_rectangles": fills,
        })
    };
    assert_eq!(
        targets,
        serde_json::json!([target(4, 1, 7), target(2, 1, 0)])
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
