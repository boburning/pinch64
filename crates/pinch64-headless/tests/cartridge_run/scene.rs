// SPDX-License-Identifier: GPL-3.0-or-later

//! An authored scene that combines depth, texture, blending and coverage, run
//! through `pinch64 cartridge run --render`: the guest CPU submits one RDP
//! list over DPC, waits for the DP interrupt, reads pixels and Z values back
//! from RDRAM, and starts the VI. The wait shows that SYNC_FULL raises the
//! interrupt for the guest; it does not order the reads, because the machine
//! publishes the renderer's RDRAM effects within the DPC_END store. The test
//! checks the guest's readback and the scanout. Together they show that the
//! rendering path ran end to end (renderer, machine RDRAM, CPU loads and VI),
//! not only that it was configured.
//!
//! Expectations come from the sources the focused `pinch64-rdp` fixtures
//! cite, not from a Pinch64 run:
//! - Command fields: N64brew "Reality Display Processor/Commands" rev. 5947
//!   and libdragon `39d0d60` `include/rdpq_macros.h`, as in
//!   `pinch64-rdp/tests/common`.
//! - Depth (`blend_depth.rs`, `stored_z.rs`): a nearer primitive-depth pixel
//!   passes (Programming Manual 15.5, `PixZ < MemZ`). A cleared buffer holds
//!   0xfffc. Primitive Z `z` is stored as the manual's 14-bit float of
//!   `z << 3`, with DeltaZ 1 encoded as 0.
//! - Texture (`texture.rs`, `texture_filter.rs`): a point-sampled 1-cycle
//!   Texture Rectangle with S and T starting at 0 and stepping 1/16 texel
//!   per pixel shows texel (x / 16, y / 16), relative to the rectangle. Pixels
//!   sit 8 pixels inside each texel, away from any rounding at the texel
//!   edges. RGBA16 channels pass through unchanged.
//! - Blending (`blend_depth.rs`): a forced blend of the fog color over memory
//!   at fog alpha 0x40 lies within the bracket of the manual's
//!   `(p * a + m * b) / (a + b)` and the 5-bit weights.
//! - Coverage (`coverage.rs`, from angrylion-rdp-plus `fbwrite_16` and
//!   `finalize_spanalpha`): a fully covered pixel stores coverage 7 under
//!   clamp, with or without blending, so pixel bit 0 is set. The CPU's
//!   background leaves bit 0 clear. For a blended pixel the guest keeps only
//!   bit 0, since its color is bracketed.
//! - VI: the `vi_ntsc_p` placement in `rendered_fields_report_memory_and_scanout_digests`.
//!   Framebuffer line `y` appears on scanout line `y + 1` at column `x`. That
//!   is paraLLEl-RDP's reference VI behavior, not hardware evidence.
//!
//! Every sampled pixel lies at least 8 pixels inside its rectangle, so edge
//! inclusion does not matter. Not covered: partial coverage at edges, Z from
//! triangles, filtering, and any comparison with hardware output. The scene is
//! authored, so it shows that the integrated path carries these effects to
//! the guest and the VI. Their accuracy rests on the focused fixtures.

use super::*;

/// The scene's list, after the code in the payload.
const LIST: u32 = 0x1000;
/// The 4x4 RGBA16 texture, in the payload.
const TEXTURE: u32 = 0x1800;
const SCENE_END: u32 = 0x1820;
/// The Z buffer, 640 x 240 halfwords, above the framebuffer.
const ZB: u32 = 0x0018_0000;
/// Where the guest stores what it reads back.
const RESULTS: u32 = 0x0030_0000;

/// The CPU's background: green with pixel bit 0 (coverage) clear.
const BACKGROUND: u16 = 0x07c0;
const CLEARED_Z: u16 = 0xfffc;
const NEAR_Z: u16 = 0x1000;
const FAR_Z: u16 = 0x4000;
/// RGBA 8888 primitive colors whose 8-bit channels are 5-bit values << 3.
const BLUE: u32 = 0x0000_f8ff;
const YELLOW: u32 = 0xf8f8_00ff;
/// Fog color 8-bit channels and alpha for the blend.
const FOG: [u32; 3] = [30 * 8 + 4, 2 * 8 + 4, 4];
/// Unequal weights, so swapping P and M would show.
const FOG_ALPHA: u32 = 0x40;

/// Rectangles as (left, top, right, bottom), right and bottom exclusive.
const NEAR: (u32, u32, u32, u32) = (64, 32, 192, 96);
const FAR: (u32, u32, u32, u32) = (128, 64, 256, 128);
const TEXTURED: (u32, u32, u32, u32) = (320, 32, 384, 96);
const BLENDED: (u32, u32, u32, u32) = (448, 32, 576, 96);

const fn rgb5(r: u16, g: u16, b: u16) -> u16 {
    r << 11 | g << 6 | b << 1
}

/// Texel (s, t): every texel differs, alpha bit set.
fn texel(s: u16, t: u16) -> u16 {
    rgb5(s * 8 + 3, t * 8 + 3, 31 - (s + t) * 3) | 1
}

/// The 5-bit channels of a 16-bit pixel.
fn channels(pixel: u16) -> [u8; 3] {
    [pixel >> 11, pixel >> 6 & 31, pixel >> 1 & 31].map(|c| c as u8)
}

/// The manual's 14-bit float of primitive Z `z` (`z << 3` as 15.3, exponent
/// 0 or 1 here) with DeltaZ 1, whose encoding is 0.
fn stored_z(z: u16) -> u16 {
    let z = u32::from(z) << 3;
    let (exponent, shift, offset) = if z < 0x20000 {
        (0, 6, 0)
    } else {
        assert!(z < 0x30000);
        (1, 5, 0x20000)
    };
    (exponent << 13 | ((z - offset) >> shift) << 2) as u16
}

/// The 5-bit results one channel of the forced blend may give, as in
/// `pinch64-rdp/tests/blend_depth.rs` `partial_blend_range`.
fn blend_range(p: u32, m5: u32, alpha: u32) -> std::ops::RangeInclusive<u8> {
    let documented = |m: u32| (f64::from(p * alpha) + f64::from(m * (255 - alpha))) / 255.0;
    let weighted = |m: u32| f64::from((p * (alpha >> 3) + m * (((255 - alpha) >> 3) + 1)) >> 5);
    let results: Vec<u8> = [m5 << 3, m5 << 3 | m5 >> 2]
        .iter()
        .flat_map(|&m| [documented(m), weighted(m)])
        .map(|value| (value / 8.0).floor() as u8)
        .collect();
    *results.iter().min().unwrap()..=*results.iter().max().unwrap()
}

fn op(opcode: u32) -> u32 {
    opcode << 24
}

/// u10.2 of whole pixels.
const fn px(value: u32) -> u32 {
    value << 2
}

/// Fill Rectangle (0x36), which 1-cycle mode also draws, from whole pixels.
fn rectangle((left, top, right, bottom): (u32, u32, u32, u32)) -> [u32; 2] {
    [
        op(0x36) | px(right) << 12 | px(bottom),
        px(left) << 12 | px(top),
    ]
}

/// Set Other Modes, 1-cycle with no RGB or alpha dither, RGB texture
/// filtering bits 43:42 set (else the texture unit converts YUV), point
/// sampling, and `low` as bits 31:0.
fn one_cycle(low: u32) -> [u32; 2] {
    [op(0x2f) | 3 << 10 | 3 << 6 | 3 << 4, low]
}

/// Set Combine Mode: RGB and alpha D input `d` in both cycles, A, B and C zero.
fn combine_d(d: u32) -> [u32; 2] {
    let high = op(0x3c) | 15 << 20 | 31 << 15 | 7 << 12 | 7 << 9 | 15 << 5 | 31;
    let low =
        15 << 28 | 15 << 24 | 7 << 21 | 7 << 18 | d << 15 | 7 << 12 | d << 9 | d << 6 | 7 << 3 | d;
    [high, low]
}

/// Blender selectors P, A, M and B for both cycles.
fn blender(p: u32, a: u32, m: u32, b: u32) -> u32 {
    p << 30 | p << 28 | a << 26 | a << 24 | m << 22 | m << 20 | b << 18 | b << 16
}

const Z_SOURCE_PRIMITIVE: u32 = 1 << 2;
const Z_COMPARE: u32 = 1 << 4;
const Z_UPDATE: u32 = 1 << 5;
const IMAGE_READ: u32 = 1 << 6;
const FORCE_BLEND: u32 = 1 << 14;

fn scene_list() -> Vec<u32> {
    let sync_pipe = [op(0x27), 0];
    let color_image = |address: u32| [op(0x3f) | 0x10 << 16 | (WIDTH - 1), address];
    let primitive_depth = |z: u16| [op(0x2e), u32::from(z) << 16 | 1];
    let primitive_color = |rgba: u32| [op(0x3a), rgba];
    let commands: Vec<[u32; 2]> = vec![
        // Clear the Z buffer in FILL mode.
        color_image(ZB),
        [op(0x2d), px(WIDTH) << 12 | px(HEIGHT)],
        [op(0x2f) | 3 << 20, 0],
        [op(0x37), u32::from(CLEARED_Z) << 16 | u32::from(CLEARED_Z)],
        [op(0x36) | px(WIDTH - 1) << 12 | px(HEIGHT - 1), 0],
        sync_pipe,
        color_image(FB),
        [op(0x3e), ZB],
        // The nearer blue rectangle, then the farther yellow one over it.
        one_cycle(Z_SOURCE_PRIMITIVE | Z_COMPARE | Z_UPDATE),
        combine_d(3),
        primitive_depth(NEAR_Z),
        primitive_color(BLUE),
        rectangle(NEAR),
        sync_pipe,
        primitive_depth(FAR_Z),
        primitive_color(YELLOW),
        rectangle(FAR),
        // Load the texture: Set Texture Image RGBA16 width 4, load through
        // tile 7, then tile 0 reads it, one TMEM word per row.
        sync_pipe,
        [op(0x3d) | 0x10 << 16 | 3, TEXTURE],
        [op(0x35) | 0x10 << 16 | 1 << 9, 7 << 24],
        [op(0x34), 7 << 24 | px(3) << 12 | px(3)],
        [op(0x26), 0],
        [op(0x35) | 0x10 << 16 | 1 << 9, 0],
        [op(0x32), px(3) << 12 | px(3)],
        one_cycle(0),
        combine_d(1),
    ];
    let mut words: Vec<u32> = commands.into_iter().flatten().collect();
    // Texture Rectangle on tile 0: S and T from 0, 1/16 texel per pixel (s5.10).
    let (left, top, right, bottom) = TEXTURED;
    words.extend([
        op(0x24) | px(right) << 12 | px(bottom),
        px(left) << 12 | px(top),
        0,
        0x40 << 16 | 0x40,
    ]);
    let fog = FOG[0] << 24 | FOG[1] << 16 | FOG[2] << 8 | FOG_ALPHA;
    for command in [
        sync_pipe,
        // P fog color, A fog alpha, M framebuffer, B 1 - A.
        one_cycle(blender(3, 1, 1, 0) | FORCE_BLEND | IMAGE_READ),
        combine_d(3),
        [op(0x38), fog],
        rectangle(BLENDED),
        [op(0x29), 0],
    ] {
        words.extend(command);
    }
    words
}

/// A halfword the guest reads back: its address, the bits it keeps and their
/// expected value.
#[derive(Clone, Copy, Debug)]
struct Probe {
    address: u32,
    mask: u16,
    expected: u16,
}

/// The halfwords the guest reads back, in order.
fn readback() -> Vec<Probe> {
    let fb = |x: u32, y: u32| FB + 2 * (y * WIDTH + x);
    let zb = |x: u32, y: u32| ZB + 2 * (y * WIDTH + x);
    let blue = rgb5(0, 0, 31) | 1;
    let yellow = rgb5(31, 31, 0) | 1;
    let mut probes = vec![
        // Nearer only, overlap (the farther pixel fails the Z test), farther only.
        (fb(96, 48), blue),
        (zb(96, 48), stored_z(NEAR_Z)),
        (fb(160, 80), blue),
        (zb(160, 80), stored_z(NEAR_Z)),
        (fb(224, 112), yellow),
        (zb(224, 112), stored_z(FAR_Z)),
        // Untouched: the CPU's background and the cleared Z.
        (fb(32, 16), BACKGROUND),
        (zb(32, 16), CLEARED_Z),
        (fb(300, 200), BACKGROUND),
        (zb(300, 200), CLEARED_Z),
    ];
    let (left, top, ..) = TEXTURED;
    for t in 0..4 {
        for s in 0..4 {
            let (x, y) = (left + 8 + 16 * u32::from(s), top + 8 + 16 * u32::from(t));
            probes.push((fb(x, y), texel(s, t)));
        }
    }
    let mut probes: Vec<Probe> = probes
        .into_iter()
        .map(|(address, expected)| Probe {
            address,
            mask: 0xffff,
            expected,
        })
        .collect();
    // A blended pixel's coverage bit: clamp with blending stores 7 as well.
    let (left, top, right, bottom) = BLENDED;
    probes.push(Probe {
        address: fb((left + right) / 2, (top + bottom) / 2),
        mask: 1,
        expected: 1,
    });
    probes
}

/// lui/ori of `value` into `rt`.
fn load_immediate(rt: u32, value: u32) -> [u32; 2] {
    [
        0x3c00_0000 | rt << 16 | value >> 16,
        0x3400_0000 | rt << 21 | rt << 16 | value & 0xffff,
    ]
}

fn scene_code() -> Vec<u32> {
    let mut code = vec![];
    // Background: the CPU fills the framebuffer with BACKGROUND.
    code.extend(load_immediate(9, 0xa000_0000 | FB));
    code.extend(load_immediate(10, 0xa000_0000 | (FB + 2 * WIDTH * HEIGHT)));
    code.extend(load_immediate(
        11,
        u32::from(BACKGROUND) << 16 | u32::from(BACKGROUND),
    ));
    code.extend([
        0xad2b_0000, // loop: sw t3, 0(t1)
        0x2529_0004, // addiu t1, t1, 4
        0x152a_fffd, // bne t1, t2, loop
        0,
    ]);
    // Submit the list.
    let list = scene_list();
    code.push(0x3c08_a410); // lui t0, DPC
    code.extend(load_immediate(9, LIST));
    code.push(0xad09_0000); // sw t1, DPC_START
    code.extend(load_immediate(9, LIST + 4 * list.len() as u32));
    code.push(0xad09_0004); // sw t1, DPC_END
    // Wait for SYNC_FULL's DP interrupt in MI_INTR (bit 5).
    code.extend([
        0x3c0c_a430, // lui t4, MI
        0x8d8a_0008, // wait: lw t2, MI_INTR(t4)
        0x314a_0020, // andi t2, t2, DP
        0x1140_fffd, // beq t2, zero, wait
        0,
    ]);
    // Read back each probed halfword through KSEG1 and store it in order.
    code.extend(load_immediate(13, 0xa000_0000 | RESULTS));
    for (index, probe) in readback().into_iter().enumerate() {
        let uncached = 0xa000_0000 | probe.address;
        code.push(0x3c0e_0000 | uncached.wrapping_add(0x8000) >> 16); // lui t6, hi
        code.push(0x95ca_0000 | uncached & 0xffff); // lhu t2, lo(t6)
        if probe.mask != 0xffff {
            code.push(0x314a_0000 | u32::from(probe.mask)); // andi t2, t2, mask
        }
        code.push(0xa5aa_0000 | (2 * index as u32)); // sh t2, 2i(t5)
    }
    code.extend(video());
    code.extend(IDLE);
    code
}

fn scene_image() -> Vec<u8> {
    let code = scene_code();
    let list = scene_list();
    let mut payload = code;
    assert!(SEGMENT + 4 * payload.len() as u32 <= LIST);
    payload.resize(((LIST - SEGMENT) / 4) as usize, 0);
    payload.extend(&list);
    assert!(LIST + 4 * list.len() as u32 <= TEXTURE);
    payload.resize(((TEXTURE - SEGMENT) / 4) as usize, 0);
    for t in 0..4 {
        payload.push(u32::from(texel(0, t)) << 16 | u32::from(texel(1, t)));
        payload.push(u32::from(texel(2, t)) << 16 | u32::from(texel(3, t)));
    }
    assert_eq!(SEGMENT + 4 * payload.len() as u32, SCENE_END);
    let mut rom = COMPAT_IPL3.to_vec();
    rom[0x10..0x14].copy_from_slice(&(4 * payload.len() as u32).to_be_bytes());
    rom.extend(payload.into_iter().flat_map(u32::to_be_bytes));
    rom
}

#[test]
fn an_authored_scene_reaches_guest_readback_and_scanout() {
    let scratch = Scratch::new("scene");
    let rom = scratch.file("scene.z64", &scene_image());
    let picture = scratch.0.join("scene.ppm");
    let probes = readback();
    let results = format!("{RESULTS:#x}:{}", 2 * probes.len());
    let args = [
        "--fields",
        "3",
        "--render",
        "--rdp-draws",
        "--memory",
        &results,
        "--scanout",
        picture.to_str().unwrap(),
    ];
    let (output, json) = run_json(&rom, &args);
    assert!(output.status.success(), "{json}");
    eprintln!("renderer: {}", json["renderer"]);
    assert!(json["renderer"].is_string());
    assert_eq!(json["halt"], Value::Null);

    // The renderer drew into both images in the first field request: the Z
    // clear, then two depth rectangles, the texture rectangle and the blend.
    let fields = json["fields"].as_array().unwrap();
    assert_eq!(fields.len(), 3);
    let target = |physical: &str, fills: u32, textures: u32| {
        serde_json::json!({
            "physical": physical,
            "width": WIDTH,
            "bytes_per_pixel": 2,
            "triangles": 0,
            "texture_rectangles": textures,
            "fill_rectangles": fills,
        })
    };
    for (index, field) in fields.iter().enumerate() {
        assert_eq!(field["outcome"], "field");
        let (targets, publications) = if index == 0 {
            (
                serde_json::json!([target("0x00180000", 1, 0), target("0x00100000", 3, 1)]),
                1,
            )
        } else {
            (serde_json::json!([]), 0)
        };
        assert_eq!(
            field["rdp_draws"],
            serde_json::json!({
                "targets": targets,
                "unassigned": 0,
                "omitted": 0,
                "publications": publications,
            }),
            "field {}",
            index + 1
        );
    }

    // The scanout, one line lower than the framebuffer.
    let bytes = std::fs::read(&picture).unwrap();
    let (width, height, rgb) = super::rendered::ppm(&bytes);
    assert_eq!((width, height), (WIDTH, HEIGHT));
    let shown = |x: u32, y: u32| {
        let at = 3 * ((y + 1) * WIDTH + x) as usize;
        [rgb[at] >> 3, rgb[at + 1] >> 3, rgb[at + 2] >> 3]
    };
    let mut mismatches = Vec::new();
    for probe in probes.iter().filter(|probe| probe.mask == 0xffff) {
        let (offset, value) = (probe.address - FB, probe.expected);
        if offset >= 2 * WIDTH * HEIGHT {
            continue;
        }
        let (x, y) = (offset / 2 % WIDTH, offset / 2 / WIDTH);
        if shown(x, y) != channels(value) {
            mismatches.push(format!(
                "({x}, {y}): {:?}, expected {:?}",
                shown(x, y),
                channels(value)
            ));
        }
    }
    let memory = channels(BACKGROUND);
    let ranges: Vec<_> = (0..3)
        .map(|c| blend_range(FOG[c], u32::from(memory[c]), FOG_ALPHA))
        .collect();
    let (left, top, right, bottom) = BLENDED;
    for (x, y) in [
        (left + 8, top + 8),
        ((left + right) / 2, (top + bottom) / 2),
        (right - 9, bottom - 9),
    ] {
        let pixel = shown(x, y);
        if !(0..3).all(|c| ranges[c].contains(&pixel[c])) {
            mismatches.push(format!(
                "blend ({x}, {y}): {pixel:?}, expected within {ranges:?}"
            ));
        }
    }
    // Red and green start far apart, so the blend lies strictly between.
    let p5 = FOG.map(|c| (c >> 3) as u8);
    for c in 0..2 {
        let (low, high) = (p5[c].min(memory[c]), p5[c].max(memory[c]));
        assert!(
            low < *ranges[c].start() && *ranges[c].end() < high,
            "{ranges:?}"
        );
    }
    assert!(mismatches.is_empty(), "{}", mismatches.join("\n"));

    // The guest's own loads after the DP interrupt, including the Z buffer and
    // coverage bits the scanout does not show.
    let expected: Vec<u8> = probes
        .iter()
        .flat_map(|probe| probe.expected.to_be_bytes())
        .collect();
    assert_eq!(
        json["memory"][0]["sha256"],
        sha256_hex(&expected),
        "guest readback differs from {probes:#x?}"
    );

    // A restore after the first field request replays the same fields and memory.
    let (output, mut again) = run_json(
        &rom,
        &[
            "--fields",
            "3",
            "--render",
            "--rdp-draws",
            "--roundtrip-after",
            "1",
            "--memory",
            &results,
        ],
    );
    assert!(output.status.success(), "{again}");
    assert_restored_roundtrip(&mut again, 1);
    assert_eq!(again["fields"], json["fields"]);
    assert_eq!(again["memory"], json["memory"]);
    assert_eq!(again["state_digest"], json["state_digest"]);
}

/// At the launch-only 2x scale, guest memory and the final state match a
/// native run, and the scanout shows each sampled native pixel as a 2x2
/// block one doubled line lower. A restore rebuilds the renderer at the same
/// scale, so the replayed fields keep the same 2x scanout digests.
#[test]
fn the_scene_at_double_scale_keeps_guest_results_and_doubles_the_scanout() {
    let scratch = Scratch::new("scene-2x");
    let rom = scratch.file("scene.z64", &scene_image());
    let picture = scratch.0.join("scene.ppm");
    let probes = readback();
    let results = format!("{RESULTS:#x}:{}", 2 * probes.len());
    let run = |scale: &str, extra: &[&str]| {
        let mut args = vec!["--fields", "3", "--render", "--render-scale", scale];
        args.extend(["--memory", &results]);
        args.extend(extra);
        let (output, json) = run_json(&rom, &args);
        assert!(output.status.success(), "{json}");
        assert_eq!(json["halt"], Value::Null);
        json
    };
    let native = run("1", &[]);
    assert_eq!(native.get("render_scale"), None);
    let double = run("2", &["--scanout", picture.to_str().unwrap()]);
    assert_eq!(double["render_scale"], 2);
    assert_eq!(double["memory"], native["memory"]);
    assert_eq!(double["state_digest"], native["state_digest"]);

    let bytes = std::fs::read(&picture).unwrap();
    let (width, height, rgb) = super::rendered::ppm(&bytes);
    assert_eq!((width, height), (2 * WIDTH, 2 * HEIGHT));
    let shown = |x: u32, y: u32| {
        let at = 3 * (y * width + x) as usize;
        [rgb[at] >> 3, rgb[at + 1] >> 3, rgb[at + 2] >> 3]
    };
    let mut mismatches = Vec::new();
    for probe in probes.iter().filter(|probe| probe.mask == 0xffff) {
        let (offset, value) = (probe.address - FB, probe.expected);
        if offset >= 2 * WIDTH * HEIGHT {
            continue;
        }
        let (x, y) = (offset / 2 % WIDTH, offset / 2 / WIDTH);
        for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
            let (sx, sy) = (2 * x + dx, 2 * (y + 1) + dy);
            if shown(sx, sy) != channels(value) {
                mismatches.push(format!(
                    "({sx}, {sy}) for native ({x}, {y}): {:?}, expected {:?}",
                    shown(sx, sy),
                    channels(value)
                ));
            }
        }
    }
    assert!(mismatches.is_empty(), "{}", mismatches.join("\n"));

    let mut again = run("2", &["--roundtrip-after", "1"]);
    assert_restored_roundtrip(&mut again, 1);
    assert_eq!(again["fields"], double["fields"]);
    assert_eq!(again["memory"], double["memory"]);
    assert_eq!(again["state_digest"], double["state_digest"]);
}

/// The renderer publishes the final image at submission. Command intake
/// can finish before even the first field, while the guest still has to
/// wait for the DP interrupt. Restore during that wait on a fresh renderer.
/// The first VI boundary is a checkpoint for this authored program.
#[test]
fn restore_between_terminal_current_and_the_fill_interrupt() {
    let mut list = vec![
        op(0x3f) | 0x10 << 16 | (WIDTH - 1),
        FB,
        op(0x2d),
        px(WIDTH) << 12 | px(HEIGHT),
        op(0x2f) | 3 << 20,
        0,
    ];
    // Four 640x240 RGBA16 fills span the first VI image start. The last
    // changes the whole target from green to red.
    for ink in [GREEN, RED, GREEN, RED] {
        list.extend([op(0x37), u32::from(ink) * 0x10001]);
        list.extend(rectangle((0, 0, WIDTH - 1, HEIGHT - 1)));
        list.extend([op(0x27), 0]);
    }
    list.extend([op(0x29), 0]);

    let mut code = video();
    code.extend(submit(list.len() as u32)); // t0 = DPC, t1 = END address
    code.extend(load_immediate(13, 0xa000_0000 | RESULTS));
    code.extend([
        0xada0_0000, // sw zero, 0(t5)
        0x8d0a_0008, // intake: lw t2, DPC_CURRENT(t0)
        0x1549_fffe, // bne t2, t1, intake
        0,
        0x8d0a_000c, // lw t2, DPC_STATUS(t0)
        0x314a_0020, // andi t2, t2, PIPE_BUSY
        0xa1aa_0000, // sb t2, 0(t5)
        0x3c0c_a430, // lui t4, MI
        0x8d8a_0008, // lw t2, MI_INTR(t4)
        0x314a_0020, // andi t2, t2, DP
        0xa1aa_0001, // sb t2, 1(t5)
        // Run a block the native engine can enter while waiting. A tight
        // loop around the device read alone would always fall back.
        0x240f_0000, // addiu t7, zero, 0
        0x240b_0040, // wait: addiu t3, zero, 64
        0x256b_ffff, // count: addiu t3, t3, -1
        0x1560_fffe, // bne t3, zero, count
        0x25ef_0001, // addiu t7, t7, 1
        0x8d8a_0008, // lw t2, MI_INTR(t4)
        0x314a_0020,
        0x1140_fff9, // beq t2, zero, wait
        0,
        0x8d0e_0010, // retain DPC_CLOCK at detection in the final CPU state
        0xa1aa_0002, // sb t2, 2(t5)
        0x8d0a_000c, // PIPE_BUSY after SyncFull
        0x314a_0020,
        0xa1aa_0003,
    ]);
    code.extend(IDLE);
    let scratch = Scratch::new("fill-interrupt");
    let rom = scratch.file("fills.z64", &image(&code, &list));
    let results = format!("{RESULTS:#x}:4");
    let run = |fields: &str, extra: &[&str]| {
        let mut args = vec![
            "--fields",
            fields,
            "--render",
            "--memory",
            results.as_str(),
            "--memory",
            FRAMEBUFFER,
        ];
        args.extend_from_slice(extra);
        let (output, report) = run_json(&rom, &args);
        assert!(output.status.success(), "{report}");
        assert_eq!(report["halt"], Value::Null);
        assert_eq!(report["fields"][0]["outcome"], "field");
        assert_eq!(
            report["memory"][1]["sha256"],
            sha256_hex(&RED.to_be_bytes().repeat((WIDTH * HEIGHT) as usize))
        );
        report
    };
    let first = run("1", &[]);
    assert_eq!(first["memory"][0]["sha256"], sha256_hex(&[32, 0, 0, 0]));
    let uninterrupted = run("2", &[]);
    assert_eq!(
        uninterrupted["memory"][0]["sha256"],
        sha256_hex(&[32, 0, 32, 0])
    );
    let check = |mut restored: Value| {
        assert_restored_roundtrip(&mut restored, 1);
        assert_eq!(restored, uninterrupted);
    };
    let restore = ["--roundtrip-after", "1"];
    check(run("2", &restore));
    #[cfg(feature = "native-cpu")]
    {
        let options = ["--engine", "native", "--require-native-retirement"];
        let mut native = run("2", &[restore.as_slice(), &options].concat());
        let execution = native.as_object_mut().unwrap().remove("execution").unwrap();
        assert!(execution["native_retired"].as_u64().unwrap() > 0);
        check(native);
    }
}

#[test]
fn a_rendered_scene_movie_verifies_only_with_the_same_rendering() {
    let scratch = Scratch::new("scene-movie");
    let rom = scratch.file("scene.z64", &scene_image());
    let movie = scratch.0.join("scene.movie");
    let movie = movie.to_str().unwrap();
    let (output, json) = run_json(
        &rom,
        &[
            "--fields",
            "3",
            "--render",
            "--replay-trace",
            "--movie-out",
            movie,
        ],
    );
    assert!(output.status.success(), "{json}");
    assert_eq!(json["movie_out"]["written"], true);
    let text = std::fs::read_to_string(movie).unwrap();
    assert!(text.contains("\nrender 1\n"), "{text}");
    // The recorded rows hold the rendered picture.
    let rows: Vec<&str> = text
        .lines()
        .skip_while(|line| *line != "trace")
        .skip(1)
        .collect();
    assert_eq!(rows.len(), 3);
    assert!(
        rows.iter().any(|row| row.split(' ').nth(2) != Some("-")),
        "{text}"
    );
    for (index, row) in rows.iter().enumerate() {
        assert_eq!(*row, json["fields"][index]["replay_trace"]);
    }

    let (output, json) = run_json(&rom, &["--movie", movie, "--render"]);
    assert!(output.status.success(), "{json}");
    assert_eq!(json["movie"]["result"], "complete");
    assert_eq!(json["movie"]["matched"], 3);

    // Another rendering is refused before boot.
    for args in [
        &["--movie", movie][..],
        &["--movie", movie, "--render", "--render-scale", "2"],
    ] {
        let (output, json) = run_json(&rom, args);
        assert_eq!(output.status.code(), Some(1), "{json}");
        assert_eq!(json["stage"], "input", "{json}");
    }
}
