// SPDX-License-Identifier: GPL-3.0-or-later

//! Indirect calls through a table, as games dispatch callbacks. A driver
//! calls whichever function the table names with `jalr t9`, alternating
//! between two entries, often enough for the block engine to compile both
//! functions. Then the guest points the second entry at a function that has
//! never run. Neither native engine compiles a register-indirect call, so
//! the `jalr` itself always runs on the reference path; the test checks that
//! the unknown target is reached from live data, later compiles and runs
//! natively, and that the final state matches the reference.

use super::{ExecutionExit, NativeCpu, VirtualAddress, boot_payload_at, budget, copy};
use crate::RunRequest;

const MAIN: VirtualAddress = VirtualAddress(0xffff_ffff_8000_0480);
const FINISH: VirtualAddress = VirtualAddress(0xffff_ffff_8000_04c0);
/// Calls per phase, even so that each table entry is called `CALLS / 2`
/// times, and large enough that each function's own visits pass the block
/// engine's 4,096-visit threshold within a phase.
const CALLS: u64 = 10_000;
const _: () = assert!(CALLS <= 0xffff && CALLS & 1 == 0);

/// `t3 += step` on the cached word at `t0`, then return; one line.
const fn function(step: u32) -> [u32; 8] {
    [
        0x8d0b_0000,        // lw t3, 0(t0)
        0x256b_0000 | step, // addiu t3, t3, step
        0xad0b_0000,        // sw t3, 0(t0)
        0x03e0_0008,        // jr ra
        0,
        0,
        0,
        0,
    ]
}

fn payload() -> Vec<u32> {
    let mut words = vec![0x0800_0120, 0, 0, 0, 0, 0, 0, 0]; // j main
    words.extend(function(3)); // 0x420
    words.extend(function(5)); // 0x440
    words.extend(function(7)); // 0x460: not called until the second phase
    words.extend([
        0x3c08_8000, // main: lui t0, $8000
        0x3508_2000, // ori t0, t0, $2000
        0xad00_0000, // sw zero, 0(t0)
        0x3c09_8000, // lui t1, $8000
        0x3529_0420, // ori t1, t1, $0420
        0xad09_0100, // sw t1, $100(t0): table[0] = the +3 function
        0x3c09_8000, // lui t1, $8000
        0x3529_0440, // ori t1, t1, $0440
        0xad09_0104, // sw t1, $104(t0): table[1] = the +5 function
        0x0c00_0132, // jal drive
        0,
        0x3c09_8000, // lui t1, $8000
        0x3529_0460, // ori t1, t1, $0460
        0xad09_0104, // sw t1, $104(t0): table[1] = the +7 function
        0x0c00_0132, // jal drive
        0,
        0x1000_ffff, // finish: b finish
        0,
        0x03e0_8825,                // drive: or s1, ra, zero
        0x3410_0000 | CALLS as u32, // ori s0, zero, CALLS
        0x320a_0001,                // next: andi t2, s0, 1
        0x000a_5080,                // sll t2, t2, 2
        0x0148_5021,                // addu t2, t2, t0
        0x8d59_0100,                // lw t9, $100(t2)
        0x0320_f809,                // jalr t9
        0,
        0x2610_ffff, // addiu s0, s0, -1
        0x1600_fff8, // bne s0, zero, next
        0,
        0x0220_0008, // jr s1
        0,
    ]);
    assert_eq!(words.len() * 4, 0xfc);
    words
}

#[test]
fn an_indirect_call_follows_the_table_to_a_function_that_never_ran() {
    let mut machine = boot_payload_at(&payload(), MAIN);
    let mut reference = copy(&machine);
    let mut native = NativeCpu::default();
    let request = RunRequest {
        stop_at: Some(FINISH),
        ..budget(1_000_000)
    };
    let report = machine.run_native(request, &mut native);
    assert_eq!(report.exit, ExecutionExit::ReachedPc);
    assert_eq!(report, reference.run(request));
    assert_eq!(machine.cpu.gpr[11], reference.cpu.gpr[11]);
    assert_eq!(machine.state_digest(), reference.state_digest());
    // Half the calls in each phase go to each entry: +3 and +5, then +3
    // and the new +7.
    assert_eq!(machine.cpu.gpr[11], CALLS / 2 * (3 + 5 + 3 + 7));
    // Each function compiles once it has had enough visits of its own
    // (block::HOT), the new target included. Exactly 3 regions: the
    // driver does not compile, because no engine compiles `jalr`; update this
    // pin if that changes. The table store is data, not changed code.
    let stats = native.stats();
    let hot = u64::from(super::super::block::HOT);
    assert!(hot < CALLS / 2, "each function must get hot in one phase");
    assert_eq!(stats.compiled_regions, 3, "{stats:?}");
    assert_eq!(stats.changed_code, 0, "{stats:?}");
    // Every native function run is one load. The +3 function has CALLS
    // calls and the +5 function CALLS / 2, each minus HOT warm-up visits,
    // so more reads than that bound prove the +7 function ran natively.
    assert!(stats.reads > (CALLS - hot) + (CALLS / 2 - hot), "{stats:?}");
}
