// SPDX-License-Identifier: GPL-3.0-or-later

//! Loop plans that share one primary region slot. Each new compiled loop
//! displaces the previous one into the spares, newest first. Once every
//! spare holds a ready plan, the next displacement drops the last spare:
//! that loop must compile again on its next visit, while surviving spares
//! are reused. A spare hit trades places with the primary plan.

use super::{
    ExecutionExit, LOOP_PC, NativeCpu, RunReport, RunRequest, VirtualAddress, boot_payload, budget,
    check_prefix, copy,
};

// This stride maps every loop to the same primary slot.
const STRIDE: usize = super::super::REGION_SLOTS;

#[test]
fn a_full_set_of_ready_spares_drops_the_last_spare() {
    let spares = NativeCpu::default().displaced.len();
    // One loop in the primary slot, one per spare, and one more.
    let loops = spares + 2;
    let mut payload = vec![0; 8 + loops * STRIDE];
    for i in 0..loops {
        let index = 8 + i * STRIDE;
        payload[index..index + 3].copy_from_slice(&[
            0x256b_0003, // addiu t3, t3, 3
            0x1520_fffe, // bne t1, zero, loop
            0x2529_ffff, // addiu t1, t1, -1 (branch slot)
        ]);
    }
    let mut machine = boot_payload(&payload);
    let mut reference = copy(&machine);
    let mut native = NativeCpu::default();
    let head = |i: usize| VirtualAddress(LOOP_PC.0 + (4 * i * STRIDE) as u64);

    // Visit every loop once, which drops loop 0. Loop 1 then trades places
    // with loop 13, so loop 13 must still be a spare. Loop 0 compiles again.
    let visits = (0..loops)
        .map(|i| (i, true))
        .chain([(1, false), (loops - 1, false), (0, true)]);
    for (i, compiles) in visits {
        let pc = head(i);
        for state in [&mut machine, &mut reference] {
            state.cpu.pc = pc;
            state.cpu.gpr[9] = 4;
            state.cpu.gpr[11] = 0;
        }
        let finish = VirtualAddress(pc.0 + 12);
        let request = RunRequest {
            stop_at: Some(finish),
            ..budget(40)
        };
        let expected = RunReport {
            exit: ExecutionExit::ReachedPc,
            retired: 15, // five iterations, including the final untaken branch and slot
        };
        let before = native.stats();
        assert_eq!(machine.run_native(request, &mut native), expected);
        assert_eq!(reference.run(request), expected);
        check_prefix(&machine, finish, u64::MAX, 15);
        assert_eq!(machine.state_digest(), reference.state_digest());
        let stats = native.stats();
        assert!(stats.retired > before.retired, "loop {i}: {stats:?}");
        assert_eq!(
            stats.compiled_regions - before.compiled_regions,
            u64::from(compiles),
            "loop {i}: {stats:?}"
        );
    }
}
