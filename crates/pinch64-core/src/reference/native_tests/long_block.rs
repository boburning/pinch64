// SPDX-License-Identifier: GPL-3.0-or-later

use super::{
    DelaySlot, ExecutionExit, GuestTime, LOOP_PC, Machine, NativeCpu, PhysicalAddress, RunRequest,
    VirtualAddress, boot_payload, budget, copy,
};

const BRANCH: VirtualAddress = VirtualAddress(LOOP_PC.0 + 116);
const LAST: VirtualAddress = VirtualAddress(LOOP_PC.0 + 124);

fn warm() -> (Machine, NativeCpu) {
    let mut words = vec![
        0x2408_0000, // addiu t0, zero, 0
        0x2409_0000, // addiu t1, zero, 0
        0x240a_0000, // addiu t2, zero, 0
        0,
        0,
        0,
        0,
        0,
    ];
    words.extend([0x2508_0001; 29]); // addiu t0, t0, 1
    words.extend([
        0x1520_0004, // bne t1, zero, skip the addition
        0x2409_0000, // clear the tested value in the slot
        0x254a_0003, // addiu t2, t2, 3
        // Six words from the addition through the backedge slot make
        // the fallthrough a productive entry before the loop head warms.
        0,
        0,
        0,
        0x1000_ffdc, // b loop
        0,
    ]);
    let mut machine = boot_payload(&words);
    let mut engine = NativeCpu::default();
    let count = 37 * 8192;
    assert_eq!(
        machine.run_native(budget(count), &mut engine).retired,
        count
    );
    assert_eq!(machine.cpu.pc, LOOP_PC);
    assert_eq!(machine.cpu.gpr[8], 29 * 8192);
    assert_eq!(machine.cpu.gpr[10], 3 * 8192);
    (machine, engine)
}

#[test]
fn native_long_block_observes_the_guard_before_its_last_word() {
    let (warm, mut engine) = warm();
    // The event tick itself belongs to stepping. Cut before the branch
    // when its slot would reach that tick, or after the slot when the
    // final addition would reach it. The latter needs guard boundary 31.
    // A full run follows the cold taken side to its own backedge.
    for (taken, deadline, count) in [
        (false, None, 32),
        (true, None, 34),
        (false, Some(31), 29),
        (false, Some(32), 31),
    ] {
        let mut machine = copy(&warm);
        machine.device_deadlines = machine.next_device_deadlines();
        machine.cpu.gpr[9] = u64::from(taken);
        let mut reference = copy(&machine);
        let start = machine.cpu.time.ticks();
        let request = RunRequest {
            event_at: deadline.map(|n| GuestTime::from_ticks(start + n)),
            ..budget(64)
        };
        let edge = match count {
            31 => Some(DelaySlot {
                branch_pc: BRANCH,
                resume_pc: LAST,
            }),
            34 => Some(DelaySlot {
                branch_pc: VirtualAddress(LOOP_PC.0 + 140),
                resume_pc: LOOP_PC,
            }),
            _ => None,
        };
        assert_eq!(
            machine.run_native_block(&request, 0, &mut engine),
            Some((count, edge))
        );
        assert_eq!(machine.cpu.time.ticks(), start + count);
        assert_eq!(machine.cpu.gpr[8], 29 * 8193);
        assert_eq!(machine.cpu.gpr[9], 0);
        assert_eq!(
            machine.cpu.gpr[10],
            if count == 32 { 3 * 8193 } else { 3 * 8192 }
        );
        assert_eq!(reference.run(budget(count)).retired, count);
        assert_eq!(machine.state_digest(), reference.state_digest());
        if let Some(at) = request.event_at {
            let report = machine.run_native(request, &mut engine);
            assert_eq!(report.exit, ExecutionExit::EventDue { at });
            assert_eq!(report.retired, at.ticks() - start - count);
            assert_eq!(report, reference.run(request));
            assert_eq!(machine.state_digest(), reference.state_digest());
        }
    }
}

#[test]
fn native_long_block_rechecks_the_last_word_after_a_short_entry() {
    let (mut machine, mut engine) = warm();
    let cache = machine.icache.as_mut().unwrap();
    let line = VirtualAddress(LOOP_PC.0 + 96);
    let physical = PhysicalAddress(0x480);
    let mut bytes = *cache.line_bytes(line, physical).unwrap();
    bytes[28..].copy_from_slice(&0x254a_0007u32.to_be_bytes()); // addiu t2, t2, 7
    cache.fill(line, physical, bytes);
    let request = RunRequest {
        stop_at: Some(LAST),
        ..budget(32)
    };
    let mut reference = copy(&machine);
    assert_eq!(
        machine.run_native_block(&request, 0, &mut engine),
        Some((
            31,
            Some(DelaySlot {
                branch_pc: BRANCH,
                resume_pc: LAST
            })
        ))
    );
    assert_eq!(reference.run(request).exit, ExecutionExit::ReachedPc);
    assert_eq!(machine.state_digest(), reference.state_digest());
    assert_eq!(machine.run(budget(6)).retired, 6);
    assert_eq!(machine.cpu.gpr[10], 3 * 8192 + 7);
    assert_eq!(machine.cpu.pc, LOOP_PC);
    let before = machine.state_digest();
    let prior = engine.stats();
    // Enough budget for the longer, taken side: a full run.
    assert_eq!(machine.run_native_block(&budget(34), 0, &mut engine), None);
    assert_eq!(engine.stats().changed_code, prior.changed_code + 1);
    assert_eq!(machine.state_digest(), before);
}
