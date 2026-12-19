// SPDX-License-Identifier: GPL-3.0-or-later

//! A block follows a direct call into its callee and, while the live link
//! still names the caller, back from the return.

use super::{
    GuestTime, Machine, NativeCpu, RunRequest, VirtualAddress, boot_payload_at, budget, copy,
};

// The loop at 0x420 calls a leaf at 0x460 that returns to 0x430.
fn warm(callee: [u32; 3]) -> (Machine, NativeCpu) {
    let mut payload = vec![
        0x2408_0000, // addiu t0, zero, 0
        0x1000_0006, // b loop
        0,
        0,
        0,
        0,
        0,
        0,
        0x2508_0001, // loop: addiu t0, t0, 1
        0x3109_0007, // andi t1, t0, 7
        0x0c00_0118, // jal callee
        0x0149_5021, // addu t2, t2, t1
        0x0162_5821, // addu t3, t3, v0
        0x1000_fffa, // b loop
        0,
    ];
    payload.resize(24, 0);
    payload.extend(callee);
    let mut machine = boot_payload_at(&payload, VirtualAddress(0xffff_ffff_8000_0400));
    let mut engine = NativeCpu::default();
    let count = 7 * 8192 * 4;
    assert_eq!(
        machine.run_native(budget(count), &mut engine).retired,
        count
    );
    (machine, engine)
}

// Compare requests ending at every word of two passes, and cuts at each
// tick, with stepping.
fn compare(callee: [u32; 3]) -> crate::NativeCpuStats {
    let (mut native, mut engine) = warm(callee);
    let mut reference = copy(&native);
    let before = engine.stats();
    for count in (1..=24).chain([4000, 3]) {
        let ran = native.run_native(budget(count), &mut engine);
        assert_eq!(reference.run(budget(count)), ran, "{count}");
        assert_eq!(native.cpu.time, reference.cpu.time, "{count}");
        assert_eq!(native.state_digest(), reference.state_digest(), "{count}");
    }
    for ticks in 1..=24 {
        let request = RunRequest {
            event_at: Some(GuestTime::from_ticks(native.cpu.time.ticks() + ticks)),
            ..budget(100)
        };
        let ran = native.run_native(request, &mut engine);
        assert_eq!(reference.run(request), ran, "event {ticks}");
        assert_eq!(
            native.state_digest(),
            reference.state_digest(),
            "event {ticks}"
        );
    }
    let after = engine.stats();
    crate::NativeCpuStats {
        entries: after.entries - before.entries,
        retired: after.retired - before.retired,
        data_guard: after.data_guard - before.data_guard,
        ..after
    }
}

#[test]
fn a_block_returns_from_its_callee_into_the_caller() {
    let stats = compare([
        0x0009_1040, // callee: sll v0, t1, 1
        0x03e0_0008, // jr ra
        0x2442_0003, // addiu v0, v0, 3
    ]);
    // Each entry runs the caller, the callee and the rest of the caller.
    assert!(stats.retired >= 9 * stats.entries, "{stats:?}");
}

#[test]
fn a_changed_link_leaves_at_the_return() {
    // The callee returns one word later, past the caller's addition.
    let stats = compare([
        0x27ff_0004, // callee: addiu ra, ra, 4
        0x03e0_0008, // jr ra
        0x0009_1040, // sll v0, t1, 1
    ]);
    assert!(stats.entries > 0, "{stats:?}");
    // A changed link is a control decision, not a refused access.
    assert_eq!(stats.data_guard, 0, "{stats:?}");
}
