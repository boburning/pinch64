// SPDX-License-Identifier: GPL-3.0-or-later

//! The renderer's compiler thread. A binary of its own, because the test
//! lists the threads of the process.
#![cfg(target_os = "linux")]

mod common;

use common::*;
use std::{
    collections::BTreeSet,
    ffi::OsString,
    time::{Duration, Instant},
};

const FB: u32 = 0x0010_0000;

/// The threads of this process, once none starts or ends for a while.
fn settled_threads() -> BTreeSet<OsString> {
    let list = || -> BTreeSet<_> {
        let tasks = std::fs::read_dir("/proc/self/task").unwrap();
        tasks.map(|task| task.unwrap().file_name()).collect()
    };
    let mut threads = list();
    let mut since = Instant::now();
    while since.elapsed() < Duration::from_millis(300) {
        std::thread::sleep(Duration::from_millis(10));
        let now = list();
        if now != threads {
            threads = now;
            since = Instant::now();
        }
    }
    threads
}

/// A frontend that replaces its device leaves a renderer that can only be
/// leaked, and may then unload the core, so its thread has to end first.
#[test]
fn stopping_the_compiler_ends_its_thread_and_rendering_goes_on() {
    let mut rdp = renderer();
    let before = settled_threads();
    rdp.stop_compiler();
    let after = settled_threads();
    assert!(after.is_subset(&before));
    assert_eq!(after.len(), before.len() - 1);
    rdp.stop_compiler();
    // Without the thread this does nothing, and draws compile what they need.
    rdp.prepare_pipelines().unwrap();
    assert_eq!(settled_threads(), after);
    let color = rgb5(9, 18, 27) | 1;
    submit(
        &mut rdp,
        &[
            set_color_image(FORMAT_RGBA, SIZE_16, 64, FB),
            set_scissor(0, 0, px(64), px(32)),
            one_cycle(0),
            combine_primitive(),
            set_primitive_color(0x4894_d8ff),
            fill_rectangle(px(8), px(8), px(24), px(24)),
            sync_full(),
        ],
    );
    assert_eq!(pixel16(&mut rdp, FB, 64, 12, 12), color);
}
