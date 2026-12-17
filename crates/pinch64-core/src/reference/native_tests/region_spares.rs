// SPDX-License-Identifier: GPL-3.0-or-later

//! Loop plans that share one primary region slot. Each new compiled loop
//! displaces the previous one into the spares, newest first. Once every
//! spare holds a ready plan, the next displacement drops the last spare:
//! that loop must compile again on its next visit, while surviving spares
//! are reused. A spare hit trades places with the primary plan.

use super::{
    ExecutionExit, LOOP_PC, Machine, NativeCpu, RunReport, RunRequest, VirtualAddress,
    boot_payload, budget, check_prefix, copy,
};

// This stride maps every loop to the same primary slot.
const STRIDE: usize = super::super::REGION_SLOTS;

const COMPILED: [u32; 3] = [
    0x256b_0003, // addiu t3, t3, 3
    0x1520_fffe, // bne t1, zero, loop
    0x2529_ffff, // addiu t1, t1, -1 (branch slot)
];

/// Each loop in `loops` at its own head, all sharing one primary slot.
fn shared_slot(loops: &[[u32; 3]]) -> (Machine, Machine, NativeCpu) {
    let mut payload = vec![0; 8 + loops.len() * STRIDE];
    for (i, words) in loops.iter().enumerate() {
        let index = 8 + i * STRIDE;
        payload[index..index + 3].copy_from_slice(words);
    }
    let machine = boot_payload(&payload);
    let reference = copy(&machine);
    (machine, reference, NativeCpu::default())
}

fn head(i: usize) -> VirtualAddress {
    VirtualAddress(LOOP_PC.0 + (4 * i * STRIDE) as u64)
}

/// Run loop `i` for five iterations natively and on the reference path.
/// `compiles` is whether native execution must compile a new plan, or
/// `None` for a declined loop that runs no native code.
fn visit(
    (machine, reference, native): &mut (Machine, Machine, NativeCpu),
    i: usize,
    word: u32,
    compiles: Option<bool>,
) {
    let pc = head(i);
    for state in [&mut *machine, &mut *reference] {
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
    assert_eq!(machine.run_native(request, native), expected);
    assert_eq!(reference.run(request), expected);
    check_prefix(machine, finish, u64::MAX, word);
    assert_eq!(machine.state_digest(), reference.state_digest());
    let stats = native.stats();
    assert_eq!(
        stats.retired > before.retired,
        compiles.is_some(),
        "loop {i}: {stats:?}"
    );
    assert_eq!(
        stats.compiled_regions - before.compiled_regions,
        u64::from(compiles == Some(true)),
        "loop {i}: {stats:?}"
    );
}

#[test]
fn a_full_set_of_ready_spares_drops_the_last_spare() {
    let spares = NativeCpu::default().displaced.len();
    // One loop in the primary slot, one per spare, and one more.
    let loops = spares + 2;
    let mut state = shared_slot(&vec![COMPILED; loops]);
    // Visit every loop once, which drops loop 0. Loop 1 then trades places
    // with loop 13, so loop 13 must still be a spare. Loop 0 compiles again.
    let visits = (0..loops)
        .map(|i| (i, true))
        .chain([(1, false), (loops - 1, false), (0, true)]);
    for (i, compiles) in visits {
        visit(&mut state, i, 15, Some(compiles));
    }
}

#[test]
fn a_declined_plan_never_takes_a_spare() {
    let spares = NativeCpu::default().displaced.len();
    let mut declined = COMPILED;
    declined[0] = 0x216b_0005; // addi t3, t3, 5 (checked arithmetic falls back)
    // Ready plans that fill the primary slot and every spare, a declined
    // loop and one more ready plan.
    let mut loops = vec![COMPILED; spares + 2];
    loops[spares] = declined;
    let mut state = shared_slot(&loops);
    for i in 0..spares {
        visit(&mut state, i, 15, Some(true));
    }
    // The declined plan takes the primary slot and its ready plan fills
    // the last free spare. The next compiled loop replaces the declined
    // plan without displacing it into a spare, so loop 0 survives.
    visit(&mut state, spares, 25, None);
    let slot = ((head(spares).0 >> 2) as usize) % STRIDE;
    assert!(
        state.2.regions[slot]
            .as_ref()
            .is_some_and(|cached| !matches!(cached.plan, super::super::Plan::Ready(_))),
        "the declined plan must be cached in the primary slot"
    );
    visit(&mut state, spares + 1, 15, Some(true));
    visit(&mut state, 0, 15, Some(false));
}
