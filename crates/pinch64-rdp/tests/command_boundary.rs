// SPDX-License-Identifier: GPL-3.0-or-later

//! Command-boundary fixtures.
//!
//! N64brew "Reality Display Processor/Commands" revision 5947 lists opcodes
//! 0x00–0x07, 0x10–0x23 and 0x31 as No Operation. Upstream's dispatch table uses
//! 0x01–0x04 for host meta-operations (signal timeline, flush, idle, set quirks). A
//! guest NOP must therefore have no effect: it must not forge completion, stop the
//! timeline worker, or change renderer state.

mod common;

use common::*;
use pinch64_rdp::{CommandError, CommandLengthError, is_documented_nop};
use std::{sync::mpsc, thread, time::Duration};

const FB: u32 = 0x0010_0000;
const WIDTH: u32 = 64;
const HEIGHT: u32 = 32;
const COLOR: u16 = 0x07c1;

/// Runs `body` on its own thread and fails if it does not finish: a deadlocked
/// timeline would otherwise hang the test binary.
fn bounded(name: &str, body: impl FnOnce() + Send + 'static) {
    let (done, finished) = mpsc::channel();
    let worker = thread::spawn(move || {
        body();
        let _ = done.send(());
    });
    match finished.recv_timeout(Duration::from_secs(120)) {
        Ok(()) => worker.join().unwrap(),
        Err(mpsc::RecvTimeoutError::Disconnected) => {
            if let Err(panic) = worker.join() {
                std::panic::resume_unwind(panic);
            }
        }
        Err(mpsc::RecvTimeoutError::Timeout) => panic!("{name}: no completion within 120 s"),
    }
}

/// Submits `nop`, then fills the whole framebuffer many times, and checks that host
/// access only begins after every fill is final.
fn nop_then_fill(nop: [u32; 2]) {
    let mut rdp = renderer();
    // Upstream's MetaSignalTimeline would take its value from the NOP's second word
    // and a stale third word left by an earlier, longer command. The two operand
    // patterns cover both observed failures when NOPs were forwarded: a zero value
    // stopped the timeline worker, and a large one forged completion.
    rdp.command(&nop).expect("documented NOP is accepted");
    let mut commands = vec![
        set_color_image(FORMAT_RGBA, SIZE_16, WIDTH, FB),
        set_scissor(0, 0, px(WIDTH - 1), px(HEIGHT)),
        set_other_modes_cycle(CYCLE_FILL),
    ];
    for pass in 0..200u32 {
        let color = if pass == 199 { COLOR } else { pass as u16 };
        commands.push(sync_pipe());
        commands.push(set_fill_color(u32::from(color) << 16 | u32::from(color)));
        commands.push(fill_rectangle(0, 0, px(WIDTH - 1), px(HEIGHT - 1)));
    }
    commands.push(sync_full());
    submit(&mut rdp, &commands);
    let rdram = rdp.rdram().unwrap();
    let stale = (0..WIDTH * HEIGHT)
        .filter(|i| rdram.read_u16((FB + i * 2) as usize) != Some(COLOR))
        .count();
    assert_eq!(
        stale, 0,
        "pixels not final at host access after NOP {nop:08x?}"
    );
}

#[test]
fn documented_nops_never_reach_upstream_meta_operations() {
    for opcode in 0x00..=0x07u32 {
        for low in [0, 0xffff_ffff] {
            let nop = [opcode << 24 | 0x00ff_ffff, low];
            bounded(&format!("NOP {opcode:#04x}"), move || nop_then_fill(nop));
        }
    }
}

#[test]
fn other_documented_nops_are_accepted_without_effect() {
    for opcode in (0x10..=0x23).chain([0x31]) {
        assert!(is_documented_nop(opcode));
    }
    bounded("NOP 0x10/0x31", || {
        nop_then_fill([0x10 << 24, 0]);
        nop_then_fill([0x31 << 24, 0xffff_ffff]);
    });
}

#[test]
fn nop_framing_is_still_checked() {
    let mut rdp = renderer();
    assert_eq!(
        rdp.command(&[0x0100_0000]),
        Err(CommandError::Length(CommandLengthError {
            opcode: 1,
            expected_doublewords: 1,
            actual_words: 1,
        }))
    );
}

/// More fills than one batch or the worker's queue holds, with a NOP between
/// them, leave what the same commands leave one by one.
#[test]
fn a_batch_draws_what_its_commands_draw_one_by_one() {
    let mut commands = vec![
        set_color_image(FORMAT_RGBA, SIZE_16, WIDTH, FB),
        set_scissor(0, 0, px(WIDTH - 1), px(HEIGHT)),
        set_other_modes_cycle(CYCLE_FILL),
    ];
    for at in 0..WIDTH * HEIGHT * 2 {
        let (x, y) = (at % WIDTH, at / WIDTH % HEIGHT);
        let color = (at * 7 + 1) & 0xffff;
        commands.extend([
            [0x0200_0000, 0xffff_ffff],
            sync_pipe(),
            set_fill_color(color << 16 | color),
            fill_rectangle(px(x), px(y), px(WIDTH - 1), px(y)),
        ]);
    }
    commands.push(sync_full());
    bounded("batch", move || {
        let picture = |batch: bool| {
            let mut rdp = renderer();
            if batch {
                rdp.commands(commands.iter().map(|command| &command[..]))
                    .unwrap();
            } else {
                submit(&mut rdp, &commands);
            }
            let rdram = rdp.rdram().unwrap();
            (0..WIDTH * HEIGHT)
                .map(|at| rdram.read_u16((FB + at * 2) as usize).unwrap())
                .collect::<Vec<_>>()
        };
        let one_by_one = picture(false);
        assert!(one_by_one.iter().any(|&pixel| pixel != one_by_one[0]));
        assert_eq!(picture(true), one_by_one);
    });
}

#[test]
fn a_batch_submits_what_comes_before_a_malformed_command() {
    let mut rdp = renderer();
    let commands = [
        set_color_image(FORMAT_RGBA, SIZE_16, WIDTH, FB),
        set_scissor(0, 0, px(WIDTH - 1), px(HEIGHT)),
        set_other_modes_cycle(CYCLE_FILL),
        set_fill_color(u32::from(COLOR) << 16 | u32::from(COLOR)),
        fill_rectangle(0, 0, px(WIDTH - 1), px(HEIGHT - 1)),
    ];
    let after = [sync_pipe(), fill_rectangle(0, 0, 0, 0)];
    let list = commands.iter().map(|command| &command[..]);
    let result = rdp.commands(
        list.chain([&[0x3600_0000][..]])
            .chain(after.iter().map(|command| &command[..])),
    );
    assert_eq!(
        result,
        Err(CommandError::Length(CommandLengthError {
            opcode: 0x36,
            expected_doublewords: 1,
            actual_words: 1,
        }))
    );
    let rdram = rdp.rdram().unwrap();
    assert_eq!(rdram.read_u16(FB as usize), Some(COLOR));
}

/// `PARALLEL_RDP_ALLOW_EXTERNAL_HOST=0` forces upstream's mirrored RDRAM path; CI runs
/// every fixture both ways. The reported mode must reflect upstream's actual choice.
/// Without the override the mode depends on the device and import success, so the
/// default run deliberately asserts nothing and only prints the mode.
#[test]
fn reported_rdram_mode_follows_upstream_choice() {
    let rdp = renderer();
    let forced_mirror = std::env::var("PARALLEL_RDP_ALLOW_EXTERNAL_HOST")
        .ok()
        .and_then(|v| v.parse::<i64>().ok())
        .is_some_and(|v| v <= 0);
    if forced_mirror {
        assert!(!rdp.device().rdram_imported);
    }
}
