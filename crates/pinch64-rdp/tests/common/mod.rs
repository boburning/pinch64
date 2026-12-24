// SPDX-License-Identifier: GPL-3.0-or-later

//! RDP command encoders and renderer setup shared by the fixtures.
//!
//! Field positions follow the N64brew "Reality Display Processor/Commands" page,
//! revision 5947 (<https://n64brew.dev/wiki/Reality_Display_Processor/Commands?oldid=5947>).
//! A command doubleword's bits 63:32 are the first word; the opcode is bits 61:56.
//! Coordinates are unsigned 10.2 fixed point.

#![allow(dead_code)]

use pinch64_core::{Machine, RdpCommand, RdpHiddenWrite, RdpWrite};
use pinch64_rdp::{RDRAM_BASE_BYTES, Rdp};

pub const FORMAT_RGBA: u32 = 0;
pub const FORMAT_CI: u32 = 2;
pub const FORMAT_IA: u32 = 3;
pub const FORMAT_I: u32 = 4;
pub const SIZE_4: u32 = 0;
pub const SIZE_8: u32 = 1;
pub const SIZE_16: u32 = 2;
pub const CYCLE_COPY: u32 = 2;
pub const CYCLE_FILL: u32 = 3;

/// Whole pixels to u10.2.
pub const fn px(value: u32) -> u32 {
    value << 2
}

fn op(opcode: u32) -> u32 {
    opcode << 24
}

/// Set Color Image (0x3F): format 55:53, size 52:51, width-1 41:32, address 23:0.
pub fn set_color_image(format: u32, size: u32, width: u32, address: u32) -> [u32; 2] {
    [
        op(0x3f) | format << 21 | size << 19 | (width - 1),
        address & 0x00ff_ffff,
    ]
}

/// Set Scissor (0x2D): upper-left x 55:44, y 43:32; lower-right x 23:12, y 11:0.
pub fn set_scissor(ulx: u32, uly: u32, lrx: u32, lry: u32) -> [u32; 2] {
    [op(0x2d) | ulx << 12 | uly, lrx << 12 | lry]
}

/// Set Other Modes (0x2F) with only the cycle type (53:52) set.
pub fn set_other_modes_cycle(cycle_type: u32) -> [u32; 2] {
    [op(0x2f) | cycle_type << 20, 0]
}

/// Set Fill Color (0x37): the 32-bit value in bits 31:0.
pub fn set_fill_color(color: u32) -> [u32; 2] {
    [op(0x37), color]
}

/// Fill Rectangle (0x36): lower-right x 55:44, y 43:32; upper-left x 23:12, y 11:0.
pub fn fill_rectangle(ulx: u32, uly: u32, lrx: u32, lry: u32) -> [u32; 2] {
    [op(0x36) | lrx << 12 | lry, ulx << 12 | uly]
}

/// Set Texture Image (0x3D): format 55:53, size 52:51, width-1 41:32, address 23:0.
pub fn set_texture_image(format: u32, size: u32, width: u32, address: u32) -> [u32; 2] {
    [
        op(0x3d) | format << 21 | size << 19 | (width - 1),
        address & 0x00ff_ffff,
    ]
}

/// Set Tile (0x35): format 55:53, size 52:51, line 49:41 and TMEM address 40:32 in
/// 64-bit TMEM words, tile index 26:24; palette, clamp, mirror, mask and shift zero.
pub fn set_tile(format: u32, size: u32, line: u32, tmem_word: u32, tile: u32) -> [u32; 2] {
    [
        op(0x35) | format << 21 | size << 19 | line << 9 | tmem_word,
        tile << 24,
    ]
}

/// Load Tile (0x34): upper-left s 55:44, t 43:32; tile 26:24; lower-right s 23:12,
/// t 11:0, all u10.2.
pub fn load_tile(tile: u32, uls: u32, ult: u32, lrs: u32, lrt: u32) -> [u32; 2] {
    [op(0x34) | uls << 12 | ult, tile << 24 | lrs << 12 | lrt]
}

/// Set Tile Size (0x32): the same fields as Load Tile.
pub fn set_tile_size(tile: u32, uls: u32, ult: u32, lrs: u32, lrt: u32) -> [u32; 2] {
    [op(0x32) | uls << 12 | ult, tile << 24 | lrs << 12 | lrt]
}

/// Load TLUT (0x30): the same fields as Load Tile; s indexes palette entries.
pub fn load_tlut(tile: u32, uls: u32, ult: u32, lrs: u32, lrt: u32) -> [u32; 2] {
    [op(0x30) | uls << 12 | ult, tile << 24 | lrs << 12 | lrt]
}

/// Texture Rectangle (0x24): lower-right x 55:44, y 43:32; tile 26:24; upper-left
/// x 23:12, y 11:0 (u10.2); then s 63:48 and t 47:32 (s10.5), dsdx 31:16 and
/// dtdy 15:0 (s5.10, as in the page's field table and libdragon `98154da`).
pub fn texture_rectangle(
    tile: u32,
    (ulx, uly, lrx, lry): (u32, u32, u32, u32),
    (s, t, dsdx, dtdy): (u16, u16, u16, u16),
) -> [u32; 4] {
    [
        op(0x24) | lrx << 12 | lry,
        tile << 24 | ulx << 12 | uly,
        u32::from(s) << 16 | u32::from(t),
        u32::from(dsdx) << 16 | u32::from(dtdy),
    ]
}

pub fn sync_load() -> [u32; 2] {
    [op(0x26), 0]
}

pub fn sync_pipe() -> [u32; 2] {
    [op(0x27), 0]
}

pub fn sync_full() -> [u32; 2] {
    [op(0x29), 0]
}

/// Set Other Modes, 1-cycle with no RGB or alpha dither (value 3 of both
/// selectors, libdragon `SOM_RGBDITHER_NONE` and `SOM_ALPHADITHER_NONE`), and
/// `low` as bits 31:0.
pub fn one_cycle(low: u32) -> [u32; 2] {
    [op(0x2f) | 3 << 6 | 3 << 4, low]
}

/// Set Combine Mode (0x3C): RGB and alpha are input `d` in both cycles, with
/// A, B and C fixed zero. The D inputs share their numbers: 3 PRIMITIVE,
/// 4 SHADE.
pub fn combine_d(d: u32) -> [u32; 2] {
    let high = op(0x3c) | 15 << 20 | 31 << 15 | 7 << 12 | 7 << 9 | 15 << 5 | 31;
    let low =
        15 << 28 | 15 << 24 | 7 << 21 | 7 << 18 | d << 15 | 7 << 12 | d << 9 | d << 6 | 7 << 3 | d;
    [high, low]
}

/// Set Combine Mode with RGB and alpha D inputs `first` in the first cycle and
/// `second` in the second (cycle 0 D at 17:15 and 11:9, cycle 1 D at 8:6 and
/// 2:0), A, B and C zero (A and B 15, C 31, alpha 7).
pub fn combine_d2(first: u32, second: u32) -> [u32; 2] {
    let [high, _] = combine_d(0);
    let low = 15 << 28
        | 15 << 24
        | 7 << 21
        | 7 << 18
        | first << 15
        | 7 << 12
        | first << 9
        | second << 6
        | 7 << 3
        | second;
    [high, low]
}

/// Set Other Modes blender selectors for both cycles: P 31:30, A 27:26, M
/// 23:22, B 19:18 (cycle 0), and the same 2 bits lower for cycle 1.
pub fn blender(p: u32, a: u32, m: u32, b: u32) -> u32 {
    p << 30 | p << 28 | a << 26 | a << 24 | m << 22 | m << 20 | b << 18 | b << 16
}

/// Set Combine Mode: RGB and alpha are D = PRIMITIVE in both cycles.
pub fn combine_primitive() -> [u32; 2] {
    combine_d(3)
}

/// Set Primitive Color (0x3A): RGBA 31:0.
pub fn set_primitive_color(rgba: u32) -> [u32; 2] {
    [op(0x3a), rgba]
}

/// Set Other Modes low-word bits: Z update (5) and Z compare (4), as in
/// libdragon `SOM_Z_WRITE` and `SOM_Z_COMPARE`.
pub const Z_UPDATE: u32 = 1 << 5;
pub const Z_COMPARE: u32 = 1 << 4;

/// Set Other Modes low-word bit 2: Z from Set Primitive Depth (libdragon
/// `SOM_ZSOURCE_PRIM`).
pub const Z_SOURCE_PRIMITIVE: u32 = 1 << 2;

/// Set Primitive Depth (0x2E): z 31:16, dz 15:0.
pub fn set_primitive_depth(z: u16, dz: u16) -> [u32; 2] {
    [op(0x2e), u32::from(z) << 16 | u32::from(dz)]
}

/// Set Mask (Z) Image (0x3E): address 23:0.
pub fn set_z_image(address: u32) -> [u32; 2] {
    [op(0x3e), address & 0x00ff_ffff]
}

/// Fills `pixels` Z-buffer halfwords at `address` with libultra's farthest
/// value, 0xfffc (`G_MAXFBZ` with zero dz, `GPACK_ZDZ`).
pub fn clear_z(rdp: &mut Rdp, address: u32, pixels: u32) {
    let bytes: Vec<u8> = std::iter::repeat_n(0xfffc_u16.to_be_bytes(), pixels as usize)
        .flatten()
        .collect();
    rdp.rdram()
        .unwrap()
        .write(address as usize, &bytes)
        .unwrap();
}

/// An RGBA 5/5/5/1 pixel without its coverage bit.
pub const fn rgb5(r: u16, g: u16, b: u16) -> u16 {
    r << 11 | g << 6 | b << 1
}

/// Creates a renderer, failing loudly when no Vulkan device can run it: these
/// fixtures need real paraLLEl-RDP execution and have no fallback.
pub fn renderer() -> Rdp {
    let result = Rdp::new(RDRAM_BASE_BYTES);
    // The packaged runner asks for one observation per actual renderer,
    // including both sides of fixtures that reconstruct a fresh instance.
    if std::env::var_os("PINCH64_FIXTURE_REPORT").is_some() {
        use pinch64_rdp::RdpError;
        use serde_json::json;
        let observation = match &result {
            Ok(rdp) => {
                let d = rdp.device();
                json!({
                    "device_name": d.device_name, "vendor_id": d.vendor_id,
                    "device_id": d.device_id, "device_type": d.device_type,
                    "api_version": d.api_version, "driver_id": d.driver_id,
                    "driver_version": d.driver_version, "driver_name": d.driver_name,
                    "driver_info": d.driver_info, "profile": d.profile,
                })
            }
            Err(error) => json!({
                "error": error.to_string(),
                "unsupported": matches!(error, RdpError::LoaderUnavailable | RdpError::NoDevice
                    | RdpError::DeviceUnsupported | RdpError::Capability(_)),
            }),
        };
        println!("\nPINCH64_FIXTURE {observation}");
    }
    match result {
        Ok(rdp) => {
            eprintln!("paraLLEl-RDP device: {}", rdp.device());
            eprintln!("paraLLEl-RDP profile: {}", rdp.device().profile);
            rdp
        }
        Err(error) => panic!(
            "paraLLEl-RDP fixtures need a Vulkan device ({error}); \
             install a Vulkan driver such as Mesa lavapipe"
        ),
    }
}

pub fn submit(rdp: &mut Rdp, commands: &[[u32; 2]]) {
    for command in commands {
        rdp.command(command).expect("well-formed command");
    }
}

/// Submits commands of any length.
pub fn submit_words(rdp: &mut Rdp, commands: &[&[u32]]) {
    for command in commands {
        rdp.command(command).expect("well-formed command");
    }
}

/// Reads a 16-bit framebuffer pixel.
pub fn pixel16(rdp: &mut Rdp, base: u32, width: u32, x: u32, y: u32) -> u16 {
    let address = (base + (y * width + x) * 2) as usize;
    rdp.rdram()
        .expect("host access")
        .read_u16(address)
        .expect("in RDRAM")
}

/// The index ranges where `after` differs from `before`, in order.
fn changed_runs(before: &[u8], after: &[u8]) -> Vec<std::ops::Range<usize>> {
    let mut runs = Vec::new();
    let mut index = 0;
    while index < after.len() {
        if before[index] == after[index] {
            index += 1;
            continue;
        }
        let start = index;
        while index < after.len() && before[index] != after[index] {
            index += 1;
        }
        runs.push(start..index);
    }
    runs
}

/// The host side of a submission: renders `commands` over a mirror of the
/// machine's RDRAM and hidden RDRAM and returns every changed byte run and
/// hidden value run as the completion.
pub fn render_and_complete(machine: &mut Machine, rdp: &mut Rdp, commands: &[RdpCommand]) {
    let mut before = vec![0; RDRAM_BASE_BYTES];
    assert!(machine.read_rdram_for_rdp(0, &mut before));
    rdp.rdram().unwrap().write(0, &before).unwrap();
    let mut hidden_before = vec![0; RDRAM_BASE_BYTES / 2];
    assert!(machine.read_hidden_rdram_for_rdp(0, &mut hidden_before));
    rdp.set_hidden_rdram(&hidden_before).unwrap();
    for command in commands {
        rdp.command(command).expect("well-formed command");
    }
    let mut after = vec![0; RDRAM_BASE_BYTES];
    rdp.rdram().unwrap().read(0, &mut after).unwrap();
    let hidden_after = rdp.hidden_rdram().unwrap();
    let writes: Vec<_> = changed_runs(&before, &after)
        .into_iter()
        .map(|range| RdpWrite {
            address: range.start as u32,
            bytes: &after[range],
        })
        .collect();
    let hidden: Vec<_> = changed_runs(&hidden_before, &hidden_after)
        .into_iter()
        .map(|range| RdpHiddenWrite {
            address: 2 * range.start as u32,
            values: &hidden_after[range],
        })
        .collect();
    machine
        .complete_rdp_with_hidden(&writes, &hidden)
        .expect("writes inside RDRAM");
}
