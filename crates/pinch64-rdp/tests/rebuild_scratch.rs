// SPDX-License-Identifier: GPL-3.0-or-later

//! A rebuilt command processor takes over the retired processor's renderer
//! scratch buffers (binning, work lists, shaded tiles, TMEM instances and
//! span setups), its primitive buffers and the constant blender divider
//! table. The renderer writes the scratch and primitive buffers in each
//! pass before it reads them, so what an earlier, different scene left in
//! them must not change a later scene. The scenes texture from a TMEM load
//! and depth-test, which uses the shaded color, depth, coverage and alpha
//! tiles. At 2x the framebuffer is wide enough for upstream's upscaled pass,
//! whose result only the scanout shows. Command encodings follow the sources
//! cited in `common`.

mod common;

use common::*;
use pinch64_rdp::{RDRAM_BASE_BYTES, Rdp, RdpDevice, RenderScale, ViRegister};

#[cfg(pinch64_storage32)]
const SCALES: [RenderScale; 1] = [RenderScale::Native];
#[cfg(not(pinch64_storage32))]
const SCALES: [RenderScale; 2] = [RenderScale::Native, RenderScale::Double];

const FB: u32 = 0x0010_0000;
const ZB: u32 = 0x0012_0000;
const TEX: u32 = 0x0020_0000;
const WIDTH: u32 = 320;
const HEIGHT: u32 = 240;
const TEXELS: u32 = 32;

struct Scene {
    seed: u32,
    origin: (u32, u32),
    depth: u16,
    color: u32,
}

/// Draws a textured, depth-tested rectangle and a primitive-color rectangle
/// over part of it, and returns the color and Z buffers and the scanout.
fn draw(rdp: &mut Rdp, scene: &Scene) -> (Vec<u8>, Vec<u8>, Vec<[u8; 4]>) {
    let texels: Vec<u8> = (0..TEXELS * TEXELS)
        .flat_map(|i| ((i.wrapping_mul(0x9e37) ^ scene.seed) as u16 | 1).to_be_bytes())
        .collect();
    let background = rgb5(3, 5, 7) | 1;
    let pixels = (WIDTH * HEIGHT) as usize;
    {
        let mut ram = rdp.rdram().unwrap();
        ram.write(TEX as usize, &texels).unwrap();
        ram.write(FB as usize, &background.to_be_bytes().repeat(pixels))
            .unwrap();
        ram.finish().unwrap();
    }
    clear_z(rdp, ZB, WIDTH * HEIGHT);
    let z = Z_SOURCE_PRIMITIVE | Z_COMPARE | Z_UPDATE;
    let (x, y) = scene.origin;
    let textured = texture_rectangle(
        0,
        (px(x), px(y), px(x + TEXELS), px(y + TEXELS)),
        (0, 0, 1 << 10, 1 << 10),
    );
    submit(
        rdp,
        &[
            set_color_image(FORMAT_RGBA, SIZE_16, WIDTH, FB),
            set_z_image(ZB),
            set_scissor(0, 0, px(WIDTH), px(HEIGHT)),
            set_texture_image(FORMAT_RGBA, SIZE_16, TEXELS, TEX),
            set_tile(FORMAT_RGBA, SIZE_16, TEXELS * 2 / 8, 0, 0),
            load_tile(0, 0, 0, px(TEXELS - 1), px(TEXELS - 1)),
            sync_load(),
            one_cycle(z),
            combine_d(1), // TEXEL0
            set_primitive_depth(scene.depth, 1),
        ],
    );
    submit_words(rdp, &[&textured]);
    submit(
        rdp,
        &[
            sync_pipe(),
            combine_primitive(),
            set_primitive_color(scene.color),
            set_primitive_depth(scene.depth.wrapping_add(0x0800), 1),
            fill_rectangle(px(x + 8), px(y + 8), px(x + 48), px(y + 24)),
            sync_full(),
        ],
    );
    // As in the renderer's own rebuild test: 16-bit, 320 wide, NTSC timing.
    for (register, value) in [
        (ViRegister::Control, 2 | 3 << 8),
        (ViRegister::Origin, FB),
        (ViRegister::Width, WIDTH),
        (ViRegister::Burst, 0x03e5_2239),
        (ViRegister::VTotal, 525),
        (ViRegister::HTotal, 3093),
        (ViRegister::HVideo, 108 << 16 | 748),
        (ViRegister::VVideo, 37 << 16 | 511),
        (ViRegister::VBurst, 0x000e << 16 | 0x0204),
        (ViRegister::XScale, 0x200),
        (ViRegister::YScale, 0x400),
    ] {
        rdp.set_vi_register(register, value).unwrap();
    }
    let scanout = rdp.scanout().unwrap().rgba;
    let mut color = vec![0; pixels * 2];
    let mut depth = vec![0; pixels * 2];
    let ram = rdp.rdram().unwrap();
    ram.read(FB as usize, &mut color).unwrap();
    ram.read(ZB as usize, &mut depth).unwrap();
    (color, depth, scanout)
}

#[test]
fn a_rebuilt_processor_draws_what_a_fresh_one_draws_with_the_retired_buffers() {
    let before = Scene {
        seed: 0x5a5a,
        origin: (2, 3),
        depth: 0x2000,
        color: 0xf800_00ff,
    };
    let after = Scene {
        seed: 0x0f0f,
        origin: (17, 21),
        depth: 0x3000,
        color: 0x00f8_80ff,
    };
    for scale in SCALES {
        let fresh = draw(
            &mut Rdp::scaled(RDRAM_BASE_BYTES, &RdpDevice::Own, scale).unwrap(),
            &after,
        );
        let mut rdp = Rdp::scaled(RDRAM_BASE_BYTES, &RdpDevice::Own, scale).unwrap();
        assert_eq!(rdp.reused_scratch_buffers().unwrap(), 0);
        let earlier = draw(&mut rdp, &before);
        assert!(earlier.0 != fresh.0, "the scenes must differ");
        let mut rdp = rdp.rebuild().unwrap();
        // All ten scratch buffers (init_buffers runs before init_caps reads
        // the ubershader override), the divider table and the ten device
        // primitive buffers of each of the 32 sync states. Up to ten host
        // staging buffers each are separate, one for each device buffer
        // that Granite could not place in host-visible memory.
        let reused = rdp.reused_scratch_buffers().unwrap();
        assert!(
            (10 + 1 + 32 * 10..=10 + 1 + 32 * 20).contains(&reused),
            "{scale:?}: {reused}"
        );
        assert!(draw(&mut rdp, &after) == fresh, "{scale:?}");
        // Later rebuilds draw from the pools and memory the earlier
        // processors left on the device.
        for _ in 0..3 {
            let mut rebuilt = rdp.rebuild().unwrap();
            draw(&mut rebuilt, &before);
            rdp = rebuilt.rebuild().unwrap();
            assert!(draw(&mut rdp, &after) == fresh, "{scale:?}");
        }
    }
}

#[test]
fn a_renderer_with_prepared_pipelines_draws_the_same() {
    let scene = Scene {
        seed: 0x0f0f,
        origin: (17, 21),
        depth: 0x3000,
        color: 0x00f8_80ff,
    };
    for scale in SCALES {
        let create = || Rdp::scaled(RDRAM_BASE_BYTES, &RdpDevice::Own, scale).unwrap();
        let expected = draw(&mut create(), &scene);
        let mut prepared = create();
        prepared.prepare_pipelines().unwrap();
        assert!(draw(&mut prepared, &scene) == expected, "{scale:?}");
        // A rebuilt processor has its own compiler worker.
        let mut rebuilt = prepared.rebuild().unwrap();
        rebuilt.prepare_pipelines().unwrap();
        assert!(draw(&mut rebuilt, &scene) == expected, "{scale:?}");
        // A game can end before the worker is done, or before it starts.
        let mut unused = create();
        unused.prepare_pipelines().unwrap();
        drop(unused);
    }
}
