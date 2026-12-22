// SPDX-License-Identifier: GPL-3.0-or-later

//! RSP loops that wait for DPC_CURRENT, with steady laps passed, against the
//! same words run one at a time.

use pinch64_core::flat::{CurrentProbe, RspProbe};

const READ: u32 = 0x4008_5000; // mfc0 t0, DPC_CURRENT
const BACK_2: u32 = 0x1109_fffe; // beq t0, t1, two words back
const BACK_3: u32 = 0x1109_fffd; // beq t0, t1, three words back
const BACK_2_SWAPPED: u32 = 0x1128_fffe; // beq t1, t0, two words back
const RELOAD: u32 = 0x8c09_0040; // lw t1, 0x40(zero)
const KEEP: u32 = 0x0100_4825; // or t1, t0, zero
const STORE: u32 = 0xac08_0040; // sw t0, 0x40(zero)
const COUNT: u32 = 0x254a_0001; // addiu t2, t2, 1
const RECORD: u32 = 0xac0a_0044; // sw t2, 0x44(zero)
const AGAIN: u32 = 0x0800_0000; // j 0
const NOP: u32 = 0;

/// An RSP at the first of `words`, with `t1` holding `compared`.
fn probe(words: &[u32], compared: u32) -> RspProbe {
    let mut memory = [0; 0x2000];
    for (index, word) in words.iter().enumerate() {
        memory[0x1000 + 4 * index..][..4].copy_from_slice(&word.to_be_bytes());
    }
    let mut probe = RspProbe::new(&memory);
    probe.view(0).registers[9] = compared;
    probe
}

/// CURRENT holds 0x100, steps through ten doublewords from tick 200, jumps
/// to a new transfer at 1000, steps again from 1500, begins a transfer at
/// the address it already shows at 2000 and steps again from 4000.
fn current() -> CurrentProbe {
    CurrentProbe::new(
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

/// Run both ways in windows of `window` half ticks to tick 5,000 and compare
/// at the end of each. Returns the laps passed.
fn compare(name: &str, words: &[u32], cost: u64, window: u64) -> u64 {
    let current = current();
    let mut each = probe(words, 0);
    let mut passing = each.clone();
    let (mut time, mut passed) = (0, 0);
    let mut target = 0;
    while target < 10_000 {
        target += window;
        let (reached, none) = each.run_polling(&current, time, target, cost, false);
        let (also, laps) = passing.run_polling(&current, time, target, cost, true);
        let context = format!("{name}, {cost} half ticks a word, to {target}");
        assert_eq!(none, 0, "{context}");
        assert_eq!(also, reached, "{context}");
        assert!(passing.digest() == each.digest(), "{context}");
        time = reached;
        passed += laps;
    }
    passed
}

#[test]
fn passed_laps_leave_what_running_them_leaves() {
    // Each program and whether its wait has laps to pass.
    let programs: [(&str, &[u32], bool); 7] = [
        (
            "read and compare",
            &[READ, BACK_2, NOP, KEEP, COUNT, RECORD, AGAIN, NOP],
            true,
        ),
        (
            "compare in the other order",
            &[READ, BACK_2_SWAPPED, NOP, KEEP, COUNT, RECORD, AGAIN, NOP],
            true,
        ),
        (
            "reload the compared value",
            &[READ, RELOAD, BACK_3, NOP, STORE, COUNT, AGAIN, NOP],
            true,
        ),
        (
            // The shape in shipped microcode: the wait is entered through
            // the slot of a branch that falls through.
            "read in the slot of a branch not taken",
            &[
                0x1400_0001, // bne zero, zero, anywhere
                READ,
                RELOAD,
                BACK_3,
                NOP,
                STORE,
                COUNT,
                AGAIN,
                NOP,
            ],
            true,
        ),
        (
            // The words after the read look like a wait, but the branch
            // before it leaves them every time.
            "read in the slot of a taken branch",
            &[
                0x1000_0005, // beq zero, zero, to COUNT
                READ,
                BACK_2,
                NOP,
                NOP,
                NOP,
                COUNT,
                KEEP,
                AGAIN,
                NOP,
            ],
            false,
        ),
        (
            "a lap that counts",
            &[READ, BACK_2, COUNT, KEEP, AGAIN, NOP],
            false,
        ),
        (
            // The registers are equal after the read, but the reload brings
            // back a zero that ends the wait.
            "a reload that changes the compared value",
            &[READ, RELOAD, BACK_3, NOP, KEEP, COUNT, AGAIN, NOP],
            false,
        ),
    ];
    for (name, words, waits) in programs {
        for cost in [1, 2, 3, 4, 7] {
            for window in [7, 9, 13, 100, 6_144, 10_000] {
                let passed = compare(name, words, cost, window);
                // A lap is at most 28 half ticks, so it fits in the longer
                // windows whatever a word costs.
                if window >= 100 {
                    assert_eq!(passed != 0, waits, "{name}, {cost}, {window}");
                }
            }
        }
    }
}

#[test]
fn laps_pass_while_the_value_holds_and_the_slice_has_room() {
    // A wait of three words at 1.5 ticks each: a lap is nine half ticks.
    // CURRENT first changes at tick 200, so the last read that sees the
    // value it started with is the one at or before half tick 399.
    let words = [READ, BACK_2, NOP, 0x0800_0003, NOP];
    let transfer = CurrentProbe::new(0x100, &[(200, 0x100, 10)]);

    // The first read is at 0 and reads at 9, 18 up to 396 see the same.
    let mut whole = probe(&words, 0x100);
    assert_eq!(whole.run_polling(&transfer, 0, 400, 3, true), (399, 44));

    // With room to spare, the value alone ends the passing: 44 laps again.
    // The wait is then left at the read at 405, and words run to 999.
    let mut far = probe(&words, 0x100);
    assert_eq!(far.run_polling(&transfer, 0, 1000, 3, true), (999, 44));

    // A slice that ends at 100 has room for ten laps after the read's own
    // three half ticks. The two words left of the lap then run. The next
    // slice's read is at 99, with room for 33 more before the value changes.
    let mut sliced = probe(&words, 0x100);
    assert_eq!(sliced.run_polling(&transfer, 0, 100, 3, true), (99, 10));
    assert_eq!(sliced.run_polling(&transfer, 99, 400, 3, true), (399, 33));
    assert!(sliced.digest() == whole.digest());

    // The read at 405 is in tick 202, after two doublewords have arrived,
    // so the wait is over and both leave it the same way.
    let mut each = probe(&words, 0x100);
    assert_eq!(each.run_polling(&transfer, 0, 420, 3, false), (420, 0));
    assert_eq!(whole.run_polling(&transfer, 399, 420, 3, true), (420, 0));
    assert!(whole.digest() == each.digest());
    assert_eq!(whole.view(0).registers[8], 0x110);
}
