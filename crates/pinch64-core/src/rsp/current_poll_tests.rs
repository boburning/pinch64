// SPDX-License-Identifier: GPL-3.0-or-later

//! Local windows that skip repeated DPC_CURRENT poll laps, against the
//! RSP clocked one CPU tick at a time.

use super::{Blocks, CurrentDpc, Rsp, SKIPPED_POLL_LAPS};
use crate::dp::{CurrentView, Dpc};
use crate::{GuestTime, PhysicalAddress};
use sha2::{Digest, Sha256};

const READ: u32 = 0x4008_5000; // mfc0 t0, DPC_CURRENT
const NOP: u32 = 0;
const JUMP_POLL: u32 = 0x0800_0002; // j poll

/// Words after a preamble that puts 0x100 in v2[0], so that vector work
/// leaves a trace that no scalar register shows.
fn rsp(poll: &[u32], dmem: u32) -> Rsp {
    let mut words = vec![
        0x340b_0100, // ori t3, zero, 0x100
        0x488b_1000, // mtc2 t3, v2[0]
    ];
    words.extend_from_slice(poll);
    let mut rsp = Rsp::default();
    for (index, word) in words.into_iter().enumerate() {
        assert!(rsp.write_local_word(PhysicalAddress(0x0400_1000 + 4 * index as u32), word));
    }
    assert!(rsp.write_local_word(PhysicalAddress(0x0400_0040), dmem));
    rsp.enable_cpu_clock();
    assert!(rsp.write_reg(Rsp::SP_STATUS, 1));
    rsp
}

fn digest(rsp: &Rsp) -> [u8; 32] {
    let mut hash = Sha256::new();
    rsp.hash_state(&mut hash);
    hash.finalize().into()
}

/// CURRENT holds 0x100, steps through ten doublewords from tick 200, jumps
/// to a new transfer at 1000, steps again from 1500, begins a transfer at
/// the address it already shows at 2000 and steps again from 4000.
fn schedule() -> Dpc {
    Dpc::with_intakes(
        0x100,
        &[
            (200, 0x100, 10),
            (1_000, 0x1000, 0),
            (1_500, 0x1000, 30),
            (2_000, 0x10f0, 0),
            (4_000, 0x10f0, 3),
        ],
    )
}

/// Run windows of `window` ticks to `end` and compare each boundary with
/// the RSP clocked tick by tick. Return the laps skipped.
fn compare(name: &str, poll: &[u32], dmem: u32, window: u64, end: u64) -> u64 {
    let dp = schedule();
    let mut view = CurrentView::default();
    dp.current_view(&mut view, u64::MAX);
    let mut local = CurrentView::default();
    let mut control = rsp(poll, dmem);
    let mut candidate = control.clone();
    let mut blocks: Blocks = Default::default();
    #[cfg(feature = "native-rsp")]
    blocks.enable_issue_stats();
    let mut words = 0;
    SKIPPED_POLL_LAPS.with(|skipped| skipped.set(0));
    let mut now = 0;
    while now < end {
        let limit = window.min(end - now);
        dp.current_view(&mut local, now + limit);
        let (elapsed, exit) = candidate.run_local_clocks_with_current(
            GuestTime::from_ticks(now),
            limit,
            &mut blocks,
            &local,
        );
        assert_eq!((elapsed, exit), (limit, None), "{name} at {now}");
        for tick in now + 1..=now + limit {
            if Rsp::cpu_clock_phase(GuestTime::from_ticks(tick)) {
                words += control
                    .cpu_clock_tick(&mut CurrentDpc { view: &view, tick })
                    .unwrap();
            }
        }
        now += limit;
        assert_eq!(digest(&candidate), digest(&control), "{name} at {now}");
    }
    #[cfg(feature = "native-rsp")]
    {
        let issued = blocks.issue_stats().unwrap();
        let candidate = issued.generated + issued.helpers + issued.jumps + issued.outside;
        assert_eq!(candidate, words, "{name}: issued words");
    }
    #[cfg(not(feature = "native-rsp"))]
    let _ = words;
    SKIPPED_POLL_LAPS.with(|skipped| skipped.get())
}

#[test]
fn skipped_current_poll_laps_match_ticked_issue() {
    // Each program, its DMEM word at 0x40 and whether laps repeat.
    let programs: [(&str, Vec<u32>, u32, bool); 9] = [
        (
            "read and compare",
            vec![
                READ,
                0x1109_fffe, // beq t0, t1, poll
                NOP,
                0x0100_4825, // or t1, t0, zero
                0x254a_0001, // addiu t2, t2, 1
                0xac0a_0044, // sw t2, 0x44(zero)
                JUMP_POLL,
                NOP,
            ],
            0,
            true,
        ),
        (
            "compare in the other order",
            vec![
                READ,
                0x1128_fffe, // beq t1, t0, poll
                NOP,
                0x0100_4825, // or t1, t0, zero
                0x254a_0001, // addiu t2, t2, 1
                JUMP_POLL,
                NOP,
            ],
            0,
            true,
        ),
        (
            "read, load and compare",
            vec![
                READ,
                0x8c09_0040, // lw t1, 0x40(zero)
                0x1109_fffd, // beq t0, t1, poll
                NOP,
                0xac08_0040, // sw t0, 0x40(zero)
                0x254a_0001, // addiu t2, t2, 1
                0xac0a_0044, // sw t2, 0x44(zero)
                JUMP_POLL,
                NOP,
            ],
            0,
            true,
        ),
        (
            // The first lap waits for the load in the jump's slot, so its
            // read starts from another pipeline than later ones.
            "a load-use wait before the first lap",
            vec![
                READ,
                0x1109_fffe, // beq t0, t1, poll
                NOP,
                0x0100_4825, // or t1, t0, zero
                0xac09_0048, // sw t1, 0x48(zero)
                0x254a_0001, // addiu t2, t2, 1
                JUMP_POLL,
                0x8c09_0048, // lw t1, 0x48(zero)
            ],
            0,
            true,
        ),
        (
            // The read follows the load of the LW's base without a taken
            // idle, so the first lap waits once more than later ones.
            "a load-use wait for the base",
            vec![
                0x8c0c_004c, // lw t4, 0x4c(zero)
                READ,
                0x8d89_0040, // lw t1, 0x40(t4)
                0x1109_fffd, // beq t0, t1, poll
                NOP,
                0xad88_0040, // sw t0, 0x40(t4)
                0x0100_4825, // or t1, t0, zero
                0x0800_0002, // j 8
                NOP,
            ],
            0,
            true,
        ),
        (
            // Each entry reads once in the slot of a branch to the read.
            "a read in a delay slot",
            vec![
                0x1000_0000, // b poll
                READ,        // poll
                0x1109_fffe, // beq t0, t1, poll
                NOP,
                0x0100_4825, // or t1, t0, zero
                JUMP_POLL,
                NOP,
            ],
            0,
            true,
        ),
        (
            // Every read is in the slot of a jump that skips the compare.
            "reads only in a slot",
            vec![
                0x4009_5000, // mfc0 t1, DPC_CURRENT
                0x0800_0003, // j .
                READ,
                0x1109_fffe, // beq t0, t1, -2
                NOP,
            ],
            0,
            false,
        ),
        (
            // Every lap leaves, with the same registers after each read.
            "a compare that never matches",
            vec![
                READ,
                0x1109_fffe, // beq t0, t1, poll
                NOP,
                0x4a02_10c8, // vmacf v3, v2, v2
                JUMP_POLL,
                NOP,
            ],
            0,
            false,
        ),
        (
            // Every lap leaves through the loaded word, then restores the
            // registers it had after the read and accumulates in the VU.
            "a load that never matches",
            vec![
                READ,
                0x8c09_0040, // lw t1, 0x40(zero)
                0x1109_fffd, // beq t0, t1, poll
                NOP,
                0x0100_4825, // or t1, t0, zero
                0x4a02_10c8, // vmacf v3, v2, v2
                JUMP_POLL,
                NOP,
            ],
            0xdead_beef,
            false,
        ),
    ];
    for (name, poll, dmem, repeats) in programs {
        let skips = [4_096, 397, 61, 3].map(|window| compare(name, &poll, dmem, window, 6_000));
        if repeats {
            assert!(skips[0] > 200, "{name}: {skips:?} laps skipped");
        } else {
            assert_eq!(skips, [0; 4], "{name}");
        }
    }
}
