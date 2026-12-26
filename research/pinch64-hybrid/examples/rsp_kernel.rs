// SPDX-License-Identifier: GPL-3.0-or-later

//! Time an authored RSP kernel, interpreted and prepared.

use pinch64_core::flat::{FlatEngine, RspProbe};
use pinch64_hybrid::{Hybrid, Options};
use std::time::Instant;

/// Four matrix rows times eight packed vertices, in a loop over DMEM.
fn kernel() -> Vec<u32> {
    let vector = |function: u32, e: u32, vt: u32, vs: u32, vd: u32| {
        0x4a00_0000 | e << 21 | vt << 16 | vs << 11 | vd << 6 | function
    };
    let load = |vt: u32, offset: u32| 0xc800_2000 | 1 << 21 | vt << 16 | offset;
    let store = |vt: u32, offset: u32| 0xe800_2000 | 2 << 21 | vt << 16 | offset;
    let mut words = vec![0x2401_0000, 0x2402_0800, 0x2403_0040];
    let head = words.len() as u32;
    words.extend((0..4).map(|index| load(1 + index, index)));
    for row in 0..4 {
        let to = 10 + row;
        words.extend([
            vector(0x06, 8 + row, 20, 1, to),
            vector(0x0f, 8 + row, 21, 2, to),
            vector(0x0e, 8 + row, 22, 3, to),
            vector(0x0f, 8 + row, 23, 4, to),
            vector(0x23, 0, to, to, 16 + row % 4),
            store(to, row),
        ]);
    }
    words.extend([0x2421_0040, 0x2442_0040, 0x2463_ffff]);
    let here = words.len() as u32;
    words.extend([0x1460_0000 | (head.wrapping_sub(here + 1) & 0xffff), 0]);
    words.extend([0x0800_0000, 0]);
    words
}

fn main() {
    let mut memory = [0; 0x2000];
    for (index, byte) in memory[..0x1000].iter_mut().enumerate() {
        *byte = (index * 37 >> 2) as u8;
    }
    for (index, word) in kernel().into_iter().enumerate() {
        memory[0x1000 + 4 * index..][..4].copy_from_slice(&word.to_be_bytes());
    }
    for prepare in [false, true] {
        let mut engine = Hybrid::new(Options {
            prepare,
            ..Options::default()
        });
        let mut probe = RspProbe::new(&memory);
        let mut run = |engine: &mut Hybrid| {
            let mut view = probe.view(1000);
            engine.rsp(&mut view);
            let (pc, resume, taken) = (view.pc, view.resume, view.taken);
            assert_eq!(view.left, 0);
            probe.set_position(pc, resume, taken);
        };
        for _ in 0..200 {
            run(&mut engine);
        }
        engine.finish();
        const RUNS: u32 = 100_000;
        let start = Instant::now();
        for _ in 0..RUNS {
            run(&mut engine);
        }
        let ns = start.elapsed().as_nanos() as f64 / f64::from(RUNS) / 1000.0;
        println!("prepared {prepare}: {ns:.2} ns per word in runs of 1,000");
    }
}
