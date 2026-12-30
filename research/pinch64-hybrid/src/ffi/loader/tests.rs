// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;
use crate::ffi::with_context;
use crate::{Access, Burst, Exit, Interpreter, Page};
use std::os::unix::fs::FileExt;

const PC: u64 = 0xffff_ffff_8000_0000;

// All these authored entries add an immediate into v0 and then stop at
// BREAK. Check the actual resolved symbol and the part paired with it.
fn check(module: &Module, index: usize, immediate: u16) {
    let (function, entry) = &module.entries[index];
    assert_eq!(
        function.to_line(),
        format!("80000000 2402{immediate:04x},0000000d")
    );
    let mut ram = [0; 4096];
    ram[..4].copy_from_slice(&(0x2402_0000 | u32::from(immediate)).to_be_bytes());
    ram[7] = 13;
    let mut cpu = Interpreter::new(ram.len());
    let mut b = Burst {
        gpr: &mut [0; 32],
        fpr: &mut [0; 32],
        hi: &mut 0,
        lo: &mut 0,
        fcsr: &mut 0,
        interrupts: None,
        cop1: false,
        full_fpr: true,
        inexact_missing: false,
        pc: PC,
        slot: None,
        ram: &mut ram,
        hidden: &mut [0; 2048],
        written: &mut [0],
        fill: &mut |_| {
            Some(Page {
                physical: 0,
                read: Access::Ready,
                write: Access::Ready,
            })
        },
        clear: &|_, _| true,
        fetched: &mut [0; 512],
        data: &mut [0; 512],
        unwritten: &mut [[0; 16]; 512],
        cached_segment: 4,
        posted: &mut [0; 128],
        posted_old: &mut [[0; 16]; 128],
        posts: &mut 0,
        rsp_runs: false,
        fill_cost: 44,
        data_fill_cost: 44,
        budget: 46,
        single: false,
    };
    let result = with_context(&mut cpu, &mut b, |c, _| {
        // SAFETY: This is the checked entry above, with both authored words
        // present on the one direct, readable RAM page. The module and the
        // complete context live for the call. No store or branch is possible.
        unsafe { entry(c) }
    });
    assert_eq!(result.exit, Exit::Step);
    assert_eq!((result.left, result.fills, b.pc), (1, 1, PC + 4));
    assert_eq!(b.gpr[2], immediate as i16 as i64 as u64);
}

#[test]
fn fresh_libraries_keep_their_own_symbols_and_code() {
    let a = "80000000 24020007,0000000d";
    let b = "80000000 2402fffd,0000000d";
    let c = "80000000 2402002a,0000000d";
    // Fill out exactly 8,000 words, then force another F0. Repeating the
    // first variant must not give it a second slot.
    let filler = "00000000x,".repeat(7995);
    let first =
        Prepared::compile(&format!("{a}\n{b}\n{a}\n80001000 {filler}00000000x\n{c}")).unwrap();
    assert_eq!((first.modules.len(), first.parts()), (2, 11));
    check(&first.modules[0], 0, 7);
    check(&first.modules[0], 1, 0xfffd);
    check(&first.modules[1], 0, 42);
    for module in &first.modules {
        assert!(module._image.write_at(&[0], 0).is_err());
        assert!(module._image.set_len(0).is_err());
    }
    // Exercise a second live build and then fd reuse after the first drops.
    let second = Prepared::compile(b).unwrap();
    check(&first.modules[0], 0, 7);
    check(&second.modules[0], 0, 0xfffd);
    // Later code goes in front, and both stay loaded on their own.
    let both = second.before(&first);
    assert_eq!((both.modules.len(), both.parts()), (3, 12));
    check(&both.modules[0], 0, 0xfffd);
    check(&both.modules[1], 0, 7);
    drop(both);
    check(&second.modules[0], 0, 0xfffd);
    // Keep both handles resident after releasing their descriptor numbers.
    let resident: Vec<_> = first
        .modules
        .into_iter()
        .map(|m| Arc::into_inner(m).unwrap()._library)
        .collect();
    let third = Prepared::compile(c).unwrap();
    check(&third.modules[0], 0, 42);
    check(&second.modules[0], 0, 0xfffd);
    drop(resident);
}
