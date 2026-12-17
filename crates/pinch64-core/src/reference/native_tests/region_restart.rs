// SPDX-License-Identifier: GPL-3.0-or-later

//! A restart retires loop-engine plans before a restored timeline runs.
//! The restored state was saved as bytes with a different loop immediate
//! and its loop line invalidated, so the next fetch sees the new word. The
//! engine must compile a fresh plan from the restored words instead of
//! finding and replacing the old one, and the run must match the reference.

use super::{FINISH_PC, LOOP_PC, NativeCpu, boot_loop, budget, check_finish, copy};
use crate::{PhysicalAddress, RunRequest, Snapshot};

#[test]
fn a_restart_retires_loop_plans_before_a_serialized_restore() {
    let mut machine = boot_loop();
    // The same loop head, but its ADDIU adds 11 instead of 3.
    let mut changed = copy(&machine);
    changed
        .record_test_write(PhysicalAddress(0x427), 11)
        .unwrap();
    changed
        .icache
        .as_mut()
        .unwrap()
        .hit_invalidate(LOOP_PC, PhysicalAddress(0x420));
    let bytes = changed.snapshot_bytes();

    let finish = RunRequest {
        stop_at: Some(FINISH_PC),
        ..budget(400)
    };
    let mut engine = NativeCpu::default();
    let mut reference = copy(&machine);
    assert_eq!(
        machine.run_native(finish, &mut engine),
        reference.run(finish)
    );
    // One update of +3 before the loop head, then 23 more.
    check_finish(&machine, 0x8000_0040);
    let warm = engine.stats();
    assert_eq!(warm.compiled_regions, 1, "{warm:?}");
    assert!(warm.retired > 0, "{warm:?}");

    engine.restart();
    machine.restore_owned(Snapshot::from_bytes(&bytes, &machine).unwrap());
    let mut reference = copy(&machine);
    assert_eq!(
        machine.run_native(finish, &mut engine),
        reference.run(finish)
    );
    // One update of +3 before the loop head, then 23 updates of +11.
    check_finish(&machine, 0x8000_00f8);
    assert_eq!(machine.state_digest(), reference.state_digest());
    // A retained plan would be found at the same head and replaced as
    // changed code. After the restart there is none to find, and exactly
    // one fresh plan compiles with no recompile.
    let fresh = engine.stats();
    assert_eq!(fresh.changed_code, 0, "{fresh:?}");
    assert_eq!(fresh.compiled_regions, 1, "{fresh:?}");
    assert!(fresh.retired > 0, "{fresh:?}");
}
