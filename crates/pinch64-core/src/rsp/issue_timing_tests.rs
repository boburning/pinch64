// SPDX-License-Identifier: GPL-3.0-or-later

//! RSP issue timing against Accu64 RVI1 console captures.
//!
//! The worker and the twelve 16-word loop bodies follow
//! [`fixture_rsp_vector_issue.S`](https://github.com/rcombs/Accu64/blob/2546d50423723e879ed77f3d6879a3136830b1e9/src/fixture_rsp_vector_issue.S)
//! (MIT). Each body runs 512 times between the release at IMEM 0x520
//! and the SIG0 write at 0x5ac. The console intervals are the signed
//! SIG0 differences in [the RVI1 qualification](https://github.com/rcombs/Accu64/blob/2546d50423723e879ed77f3d6879a3136830b1e9/docs/qualification/rsp-execution.md#resident-vector-issue-and-local-dependencies),
//! in CP0 Count. One Count is two 93.75 MHz PClocks, or 4/3 of a
//! 62.5 MHz RSP clock.

use super::{Blocks, NoLocalDpc, Rsp};
use crate::{GuestTime, PhysicalAddress};
use sha2::{Digest, Sha256};

const ENTRY: u16 = 0x520;
const SIG0_WRITE: u16 = 0x5ac;
const INPUT: u32 = 0x080;
const STORE: u32 = 0x0d0;

fn vector(function: u32, vd: u32, vs: u32, vt: u32) -> u32 {
    0x4a00_0000 | vt << 16 | vs << 11 | vd << 6 | function
}

fn quad(base: u32, vt: u32, offset: u32) -> u32 {
    base | vt << 16 | 4 << 11 | ((offset >> 4) & 127)
}

const ADDIU_4: u32 = 0x2484_0001; // addiu $4, $4, 1
const LW_6: u32 = 0x8c06_0000 | INPUT; // lw $6, INPUT($zero)

fn vxor(vd: u32, vs: u32, vt: u32) -> u32 {
    vector(0x2c, vd, vs, vt)
}

fn bodies() -> [(&'static str, Vec<u32>); 12] {
    let repeat = |words: &[u32], times| words.repeat(times);
    let lqv_9 = quad(0xc800_0000, 9, INPUT);
    let sqv_1 = quad(0xe800_0000, 1, STORE);
    [
        ("scalar", repeat(&[ADDIU_4], 16)),
        ("vector", repeat(&[vxor(5, 1, 2)], 16)),
        ("scalar/vector", repeat(&[ADDIU_4, vxor(5, 1, 2)], 8)),
        ("vector/scalar", repeat(&[vxor(5, 1, 2), ADDIU_4], 8)),
        (
            "independent MAC",
            repeat(&[vector(0x0e, 5, 1, 2), vector(0x0f, 6, 3, 4)], 8),
        ),
        (
            "dependent MAC",
            repeat(&[vector(0x0e, 5, 1, 2), vector(0x0f, 6, 5, 4)], 8),
        ),
        (
            "immediate LQV use",
            repeat(&[lqv_9, vxor(5, 9, 2), vxor(6, 3, 4), vxor(0, 3, 4)], 4),
        ),
        (
            "spaced LQV use",
            repeat(&[lqv_9, vxor(6, 3, 4), vxor(5, 9, 2), vxor(0, 3, 4)], 4),
        ),
        ("LW/vector", repeat(&[LW_6, vxor(5, 1, 2)], 8)),
        ("vector/LW", repeat(&[vxor(5, 1, 2), LW_6], 8)),
        ("ALU/SQV", repeat(&[ADDIU_4, sqv_1], 8)),
        ("SQV/ALU", repeat(&[sqv_1, ADDIU_4], 8)),
    ]
}

/// The RVI1 worker with `body` installed, released at its entry.
fn worker(body: &[u32]) -> Rsp {
    assert_eq!(body.len(), 16);
    let mut words = vec![
        0x3401_0200, // ori $1, $zero, 512
        0x0000_1025, // or $2, $zero, $zero
        0x3403_0400, // ori $3, $zero, 0x400 (set SIG0)
        0x0000_2025, // or $4, $zero, $zero
        0x0000_3025, // or $6, $zero, $zero
    ];
    for (register, offset) in [64, 0, 16, 32, 48, 64, 64].into_iter().enumerate() {
        words.push(quad(0xc800_0000, register as u32, INPUT + offset));
    }
    words.push(vector(0x04, 0, 0, 0)); // vmudl clears the accumulator
    words.push(0); // alignment of the body at 0x558
    words.extend_from_slice(body);
    words.extend([
        0x2421_ffff, // addiu $1, $1, -1
        0x1420_ffee, // bnez $1, body
        0x2442_0001, // addiu $2, $2, 1 (slot)
        0x1060_0005, // beqz $3, results
        0,           // nop
        0x4083_2000, // 0x5ac: mtc0 $3, SP_STATUS
        0x0000_1825, // or $3, $zero, $zero
        0x1000_ffe8, // b body
        0x3401_0200, // ori $1, $zero, 512 (slot)
        0x0000_000d, // results: break
    ]);
    let mut rsp = Rsp::default();
    for (index, word) in words.into_iter().enumerate() {
        let address = PhysicalAddress(0x0400_1000 + u32::from(ENTRY) + 4 * index as u32);
        assert!(rsp.write_local_word(address, word));
    }
    assert_eq!(rsp.memory.instruction(SIG0_WRITE), 0x4083_2000);
    assert!(rsp.write_reg(Rsp::SP_PC, u32::from(ENTRY)));
    rsp.enable_cpu_clock();
    assert!(rsp.write_reg(Rsp::SP_STATUS, 1));
    rsp
}

fn digest(rsp: &Rsp) -> [u8; 32] {
    let mut hash = Sha256::new();
    rsp.hash_state(&mut hash);
    hash.finalize().into()
}

/// RSP clocks from release through the SIG0 write, and the state at
/// the clock before it.
fn clocks_to_sig0(body: &[u32]) -> (u64, [u8; 32]) {
    let mut rsp = worker(body);
    let mut before = rsp.clone();
    for clock in 1.. {
        before.clone_from(&rsp);
        rsp.cpu_clock_tick(&mut NoLocalDpc).unwrap();
        if rsp.signals & 1 != 0 {
            assert_eq!(rsp.pc, SIG0_WRITE + 4);
            return (clock, digest(&before));
        }
    }
    unreachable!()
}

#[test]
fn rvi1_bodies_take_the_console_clocks() {
    let mut clocks = std::collections::HashMap::new();
    for (name, body) in bodies() {
        let (sig0, before) = clocks_to_sig0(&body);
        // A local window with blocks reaches the same state, then leaves
        // the status write to the real clock. From tick zero the RSP
        // clocks fall at ticks 2, 3, 5, 6, ...
        let tick = |clock: u64| 3 * ((clock - 1) / 2) + 2 + (clock - 1) % 2;
        let mut local = worker(&body);
        let mut blocks: Blocks = Default::default();
        let mut now = 0;
        while now < tick(sig0) - 1 {
            let (elapsed, exit) =
                local.run_local_clocks(GuestTime::from_ticks(now), 4096, &mut blocks);
            assert_eq!(exit, None, "{name}");
            if elapsed == 0 {
                break;
            }
            now += elapsed;
        }
        assert_eq!(now, tick(sig0) - 1, "{name}");
        assert_eq!(digest(&local), before, "{name}");
        clocks.insert(name, sig0);
    }

    // Signed console Count intervals: 4/3 RSP clocks each.
    let within = |later: &str, earlier: &str, low: i64, high: i64| {
        let difference = clocks[later] as i64 - clocks[earlier] as i64;
        assert!(
            (4 * low..=4 * high).contains(&(3 * difference)),
            "{later} minus {earlier}: {difference} clocks, console {low}..={high} Count"
        );
        difference
    };
    // Each vector body also pairs its first word with the preamble's
    // NOP, one clock in all.
    assert_eq!(within("vector", "scalar", -419, -353), -513);
    assert_eq!(within("scalar/vector", "scalar", -3098, -3044), -4096);
    assert_eq!(within("vector/scalar", "scalar", -3098, -3044), -4096);
    assert_eq!(
        within("dependent MAC", "independent MAC", 9188, 9256),
        12288
    );
    assert_eq!(
        within("immediate LQV use", "spaced LQV use", 1515, 1582),
        2048
    );
    // The reversed orders span zero on the console. Only the first SQV
    // differs: it waits once for the preamble's last LQV.
    for (one, other, difference) in [
        ("scalar/vector", "vector/scalar", 0),
        ("LW/vector", "vector/LW", 0),
        ("SQV/ALU", "ALU/SQV", 1),
    ] {
        assert_eq!(
            clocks[one] - clocks[other],
            difference,
            "{one} against {other}"
        );
    }
}
