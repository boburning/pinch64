// SPDX-License-Identifier: GPL-3.0-or-later

//! A host code patch in RDRAM, such as a cheat store that no D-cache
//! line holds, reaches running code only when the program next fills
//! the instruction-cache line.

use super::*;

/// The second word of the loop.
const PATCH_ADDRESS: VirtualAddress = VirtualAddress(LOOP_PC.0 + 4);
const ADD_TWO: u32 = 0x254a_0002; // addiu t2, t2, 2

/// Run both machines over the same instructions, then to the loop head so
/// that t1 and t2 count whole passes. Return the passes and t2's change.
fn run(guest: &mut Machine, stepped: &mut Machine) -> (u64, u64) {
    let (t1, t2) = (guest.cpu.gpr[9], guest.cpu.gpr[10]);
    let head = RunRequest {
        stop_at: Some(LOOP_PC),
        ..budget(64)
    };
    let (body, end) = (guest.run(budget(800)), guest.run(head));
    assert_eq!(body.exit, ExecutionExit::BudgetExhausted);
    assert_eq!(end.exit, ExecutionExit::ReachedPc);
    assert_eq!(stepped.run_integer_ir(budget(800)).run, body);
    assert_eq!(stepped.run_integer_ir(head).run, end);
    assert_eq!(guest.state_digest(), stepped.state_digest());
    (
        guest.cpu.gpr[9].wrapping_sub(t1),
        guest.cpu.gpr[10].wrapping_sub(t2),
    )
}

#[test]
fn a_host_code_patch_waits_for_the_line_to_refill() {
    let mut words = vec![0; 8]; // Warm the line before the loop.
    words.extend([
        0x2529_0001, // loop: addiu t1, t1, 1
        0x254a_0001, // addiu t2, t2, 1, patched to add 2
        0x1700_0003, // bnez t8, refill
        0,
        0x1000_fffb, // b loop
        0,
        // refill:
        0xbdf0_0000, // cache Hit_Invalidate_I, 0(t7)
        0x0000_c025, // or t8, zero, zero
        0x1000_fff7, // b loop
        0,
    ]);
    let mut guest = boot_payload_at(&words, LOOP_PC);
    guest.cpu.gpr[24] = 0; // The loop skips the refill.
    let mut stepped = copy(&guest);
    let (passes, added) = run(&mut guest, &mut stepped);
    assert!(passes > 100, "{passes}");
    assert_eq!(added, passes);

    let patch = PATCH_ADDRESS.direct_physical(true).unwrap();
    for machine in [&mut guest, &mut stepped] {
        machine
            .store_for_host(patch, &ADD_TWO.to_be_bytes(), true)
            .unwrap();
        // No D-cache line holds code, so RDRAM takes the patch.
        let at = patch.0 as usize;
        assert_eq!(machine.ram[at..at + 4], ADD_TWO.to_be_bytes());
    }
    let (passes, added) = run(&mut guest, &mut stepped);
    assert_eq!(added, passes, "the resident line changed");

    // One pass through the refill path invalidates the line. The next
    // fill fetches the patched word.
    for machine in [&mut guest, &mut stepped] {
        machine.cpu.gpr[15] = PATCH_ADDRESS.0;
        machine.cpu.gpr[24] = 1;
    }
    run(&mut guest, &mut stepped);
    let (passes, added) = run(&mut guest, &mut stepped);
    assert_eq!(added, 2 * passes);
}
