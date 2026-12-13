// SPDX-License-Identifier: GPL-3.0-or-later

//! A host pause inside a pass must not end the pass. When the command ring
//! stays empty for 500 µs, upstream paraLLEl-RDP's worker sends itself
//! `MetaIdle` (`command_ring.cpp`). With 32 primitives or 2 passes pending,
//! `Renderer::maintain_queues_idle` ended the open pass. Where a pass ends can
//! change output, so a pause changed pixels. `idle-open-pass.patch` keeps the
//! open pass and submits only recorded passes.

mod common;

use common::*;

use std::time::Duration;

const COLOR: u32 = 0x0010_0000;
const SIDE: u32 = 32;

enum Gap {
    None,
    /// The worker takes every queued command, then stays idle.
    Pause(Duration),
    /// An explicit pass boundary.
    Flush,
}

/// A fill, then a Z-tested blue rectangle in the same pass, over a depth
/// image that wraps onto the color image in 4 MiB of RDRAM. In one pass the
/// test reads the depth the renderer keeps for the fill; after a pass
/// boundary it reloads depth from the filled color. Forty repeated fills
/// pass the idle threshold of 32 primitives. Returns the pixel at (10, 10)
/// after `gap` between the two halves.
fn aliased_pass(gap: Gap) -> u16 {
    let mut rdp = renderer();
    submit(
        &mut rdp,
        &[
            set_scissor(0, 0, px(SIDE), px(SIDE)),
            set_color_image(FORMAT_RGBA, SIZE_16, SIDE, COLOR),
            [0x3e00_0000, COLOR + 0x0040_0000], // depth image
            [0x2f30_0000, 0],                   // fill cycle
            [0x3700_0000, 0xfffc_fffc],         // far depth when read as Z
            [0x3cff_ffff, 0xfffd_f6fb],         // primitive color and alpha
        ],
    );
    for _ in 0..40 {
        submit(&mut rdp, &[[0x3607_c07c, 0]]); // whole image
    }
    match gap {
        Gap::None => {}
        Gap::Pause(pause) => {
            rdp.continuation().unwrap();
            std::thread::sleep(pause);
        }
        Gap::Flush => rdp.flush_commands().unwrap(),
    }
    submit(
        &mut rdp,
        &[
            [0x2700_0000, 0],           // SyncPipe
            [0x2f00_00f0, 0x000f_0034], // 1-cycle, primitive Z, compare and update
            [0x2e00_0000, 0x4000_0000], // primitive depth
            [0x3a00_0000, 0x0000_ffff], // blue
            [0x3604_0040, 0x0002_0020], // interior
            sync_full(),
        ],
    );
    pixel16(&mut rdp, COLOR, SIDE, 10, 10)
}

#[test]
fn a_host_pause_keeps_the_open_pass() {
    let merged = aliased_pass(Gap::None);
    // The case depends on the boundary: an explicit one changes the pixel.
    assert_ne!(aliased_pass(Gap::Flush), merged);
    // 20 ms is 40 idle periods.
    assert_eq!(aliased_pass(Gap::Pause(Duration::from_millis(20))), merged);
}
