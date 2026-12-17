// SPDX-License-Identifier: GPL-3.0-or-later

use super::{
    Access, DelaySlot, ExecutionExit, GuestTime, LOOP_PC, Machine, NativeCpu, PhysicalAddress,
    RunRequest, VirtualAddress, boot_payload_at, budget, copy,
};

fn at(offset: u64) -> VirtualAddress {
    VirtualAddress(LOOP_PC.0 + offset)
}

// A six-word prefix can stand on its own. The next two words and
// backedge become useful together if the fallthrough also warms up.
fn row_loop(branch: u32, slot: u32, sum: u32, per_row: u64) -> (Machine, NativeCpu) {
    let mut machine = boot_payload_at(
        &[
            0x2408_0000, // addiu t0, zero, 0
            0x240b_0000, // addiu t3, zero, 0
            0x240c_0000, // addiu t4, zero, 0
            0x240d_0000, // addiu t5, zero, 0
            0,
            0,
            0,
            0,
            0x2508_0001, // addiu t0, t0, 1
            0x3109_000f, // andi t1, t0, 15
            0x0108_5021, // addu t2, t0, t0
            0x254a_ffff, // addiu t2, t2, -1
            branch,      // skip the sum or both the sum and its count
            slot,
            sum,
            0x258c_0001, // addiu t4, t4, 1
            0x1000_fff7, // b loop
            0x25ad_0001, // addiu t5, t5, 1
        ],
        LOOP_PC,
    );
    machine.cop0.as_mut().unwrap().status = CU1 | (1 << 26);
    assert!(!machine.cop1.write_fcsr(0));
    machine.cop1.write_doubleword(0, true, 0);
    let mut engine = NativeCpu::default();
    let count = per_row * 512;
    assert_eq!(
        machine.run_native(budget(count), &mut engine).retired,
        count
    );
    assert_eq!(machine.cpu.pc, LOOP_PC);
    assert_eq!(machine.cpu.gpr[8], 8192);
    assert_eq!(machine.cpu.gpr[13], 8192);
    machine.device_deadlines = machine.next_device_deadlines();
    (machine, engine)
}

const SUM: u32 = 0x016a_5821; // addu t3, t3, t2
const SKIP_LAST: u32 = 0x1120_0003; // beq t1, zero, loop+32
const CLEAR: u32 = 0x2409_0000; // addiu t1, zero, 0 (overwrite the tested value)
const CU1: u32 = 1 << 29;

#[test]
fn native_fallthrough_prices_only_the_cop1_work_inside_the_joined_prefix() {
    let (hot, mut engine) = row_loop(SKIP_LAST, CLEAR, 0x4600_0000, 15 * 10 + 8); // add.s f0, f0, f0
    for (disabled, count) in [(false, 6), (true, 4), (true, 6)] {
        let mut machine = copy(&hot);
        machine.device_deadlines = machine.next_device_deadlines();
        if disabled {
            machine.cop0.as_mut().unwrap().status &= !CU1;
        }
        let mut reference = copy(&machine);
        let start = machine.cpu.time.ticks();
        let request = RunRequest {
            event_at: (!disabled).then_some(GuestTime::from_ticks(start + 7)),
            ..budget(if count == 4 { 4 } else { 100 })
        };
        let edge = (count == 6).then_some(DelaySlot {
            branch_pc: at(16),
            resume_pc: at(24),
        });
        assert_eq!(
            machine.run_native_block(&request, 0, &mut engine),
            Some((count, edge))
        );
        assert_eq!(machine.cpu.time.ticks() - start, count);
        assert_eq!(reference.run(budget(count)).retired, count);
        assert_eq!(machine.state_digest(), reference.state_digest());
        if disabled && count == 6 {
            // The unavailable ADD.S must still trap on ordinary continuation.
            let report = machine.run_native(budget(1), &mut engine);
            assert_eq!(report.retired, 0);
            assert_eq!(report.exit, ExecutionExit::Cop1UnusableDelivered);
            assert_eq!(report, reference.run(budget(1)));
            assert_eq!(machine.state_digest(), reference.state_digest());
        }
    }
}

#[test]
fn native_fallthrough_stops_before_a_disabled_cop1_slot_even_without_a_wait() {
    let (mut machine, mut engine) = row_loop(SKIP_LAST, 0x4409_0000, SUM, 15 * 10 + 8); // mfc1 t1, f0
    machine.cop0.as_mut().unwrap().status &= !CU1;
    let mut reference = copy(&machine);
    assert_eq!(
        machine.run_native_block(&budget(100), 0, &mut engine),
        Some((4, None))
    );
    assert_eq!(reference.run(budget(4)).retired, 4);
    assert_eq!(machine.state_digest(), reference.state_digest());
    let report = machine.run_native(budget(2), &mut engine);
    assert_eq!(report.retired, 1);
    assert_eq!(report.exit, ExecutionExit::Cop1UnusableDelivered);
    let registers = machine.exception_registers().unwrap();
    assert_eq!(registers.epc, at(16));
    assert_ne!(registers.cause & 0x8000_0000, 0);
    assert_eq!(report, reference.run(budget(2)));
    assert_eq!(machine.state_digest(), reference.state_digest());
}

#[test]
fn native_fallthrough_attributes_overflow_on_either_side_of_the_slot() {
    // ADDI t3, t3, 1. The same live overflow can be the slot of a
    // taken or untaken branch, or the first step after a completed pair.
    const INC: u32 = 0x216b_0001;
    for (slot, sum, input, resume) in [
        (INC, SUM, 8192, Some(at(24))),
        (INC, SUM, 8191, Some(at(32))),
        (CLEAR, INC, 8192, None),
    ] {
        let (mut machine, mut engine) = row_loop(SKIP_LAST, slot, sum, 15 * 10 + 8);
        machine.cpu.gpr[8] = input;
        machine.cpu.gpr[11] = 0x7fff_ffff;
        let mut reference = copy(&machine);
        let pending = resume.map(|resume_pc| DelaySlot {
            branch_pc: at(16),
            resume_pc,
        });
        let completed = pending.is_none().then_some(DelaySlot {
            branch_pc: at(16),
            resume_pc: at(24),
        });
        let n = if pending.is_some() { 5 } else { 6 };
        assert_eq!(
            machine.run_native_block(&budget(100), 0, &mut engine),
            Some((n, completed))
        );
        assert_eq!(machine.cpu.delay_slot, pending);
        assert_eq!(machine.cpu.gpr[11], 0x7fff_ffff);
        assert_eq!(reference.run(budget(n)).retired, n);
        assert_eq!(machine.state_digest(), reference.state_digest());
        let report = machine.run_native(budget(1), &mut engine);
        assert_eq!(report.exit, ExecutionExit::ArithmeticOverflowDelivered);
        assert_eq!(report.retired, 0);
        let exception = machine.exception_registers().unwrap();
        assert_eq!(
            exception.epc,
            if pending.is_some() { at(16) } else { at(24) }
        );
        assert_eq!(
            exception.cause & 0x8000_007c,
            if pending.is_some() { 0x8000_0030 } else { 0x30 }
        );
        assert_eq!(machine.cpu.gpr[11], 0x7fff_ffff);
        assert_eq!(report, reference.run(budget(1)));
        assert_eq!(machine.state_digest(), reference.state_digest());
    }
}

#[test]
fn native_fallthrough_keeps_both_prefixes_of_a_joined_decision() {
    let (hot, mut engine) = row_loop(SKIP_LAST, CLEAR, SUM, 15 * 10 + 8);
    let start = hot.cpu.time.ticks();
    for (request, count) in [
        (budget(4), 4),
        (budget(5), 4),
        (budget(6), 6),
        (budget(7), 6),
        (budget(8), 8),
        (
            RunRequest {
                stop_at: Some(at(20)),
                ..budget(100)
            },
            4,
        ),
        (
            RunRequest {
                stop_at: Some(at(24)),
                ..budget(100)
            },
            6,
        ),
        (
            RunRequest {
                event_at: Some(GuestTime::from_ticks(start + 7)),
                ..budget(100)
            },
            6,
        ),
    ] {
        let mut machine = copy(&hot);
        machine.device_deadlines = machine.next_device_deadlines();
        let mut reference = copy(&hot);
        let edge = (count == 6).then_some(DelaySlot {
            branch_pc: at(16),
            resume_pc: at(24),
        });
        assert_eq!(
            machine.run_native_block(&request, 0, &mut engine),
            Some((count, edge))
        );
        assert_eq!(machine.cpu.pc, at(count * 4));
        assert_eq!(machine.cpu.time.ticks() - start, count);
        assert_eq!(reference.run(budget(count)).retired, count);
        assert_eq!(reference.state_digest(), machine.state_digest());
    }
}

#[test]
fn native_fallthrough_uses_the_remaining_budget_with_a_stop_outside_the_body() {
    let (hot, mut engine) = row_loop(SKIP_LAST, CLEAR, SUM, 15 * 10 + 8);
    for stop in [VirtualAddress(LOOP_PC.0 - 4), at(40)] {
        let mut machine = copy(&hot);
        machine.device_deadlines = machine.next_device_deadlines();
        let request = RunRequest {
            stop_at: Some(stop),
            ..budget(40)
        };
        // Ten steps already retired in this request. Each complete
        // pass goes back to the start, so neither stop is on the path.
        assert_eq!(
            machine.run_native_block(&request, 10, &mut engine),
            Some((
                30,
                Some(DelaySlot {
                    branch_pc: at(32),
                    resume_pc: LOOP_PC
                })
            ))
        );
        let mut reference = copy(&hot);
        assert_eq!(reference.run(budget(30)).retired, 30);
        assert_eq!(machine.state_digest(), reference.state_digest());
    }
}

#[test]
fn native_fallthrough_joins_a_frequent_successor_and_repeats_to_the_next_exit() {
    let (mut machine, mut engine) = row_loop(SKIP_LAST, CLEAR, SUM, 15 * 10 + 8);
    let mut reference = copy(&machine);
    let before = engine.stats();
    let sum = machine.cpu.gpr[11];
    // Fifteen complete passes, then only the prefix and its slot.
    assert_eq!(
        machine.run_native_block(&budget(160), 0, &mut engine),
        Some((
            156,
            Some(DelaySlot {
                branch_pc: at(16),
                resume_pc: at(32)
            })
        ))
    );
    assert_eq!(engine.stats().entries, before.entries + 1);
    assert_eq!(engine.stats().iterations, before.iterations + 15);
    assert_eq!(machine.cpu.gpr[11], sum + 15 * (2 * 8200 - 1));
    assert_eq!(&machine.cpu.gpr[12..14], &[513 * 15, 8207]);
    assert_eq!(reference.run(budget(156)).retired, 156);
    assert_eq!(reference.state_digest(), machine.state_digest());
}

#[test]
fn native_fallthrough_leaves_cold_or_unusable_successors_to_dispatch() {
    for (branch, sum, per_row, start) in [
        // Take the skip fifteen times out of sixteen, then force a fallthrough.
        (0x1520_0003, SUM, 15 * 8 + 10, 8191),
        // MFC0 Count is frequent but supported only at block entry.
        (SKIP_LAST, 0x400b_4800, 15 * 10 + 8, 8192),
    ] {
        let (mut machine, mut engine) = row_loop(branch, CLEAR, sum, per_row);
        machine.cpu.gpr[8] = start;
        let mut reference = copy(&machine);
        assert_eq!(engine.stats().compile_failure, 0);
        assert_eq!(
            machine.run_native_block(&budget(160), 0, &mut engine),
            Some((
                6,
                Some(DelaySlot {
                    branch_pc: at(16),
                    resume_pc: at(24)
                })
            ))
        );
        assert_eq!(reference.run(budget(6)).retired, 6);
        assert_eq!(reference.state_digest(), machine.state_digest());
    }
}

#[test]
fn native_taken_path_leaves_a_longer_detour_to_dispatch() {
    // BNE skips only the sum on fifteen of sixteen rows. The warm
    // destination starts with ADDIU, one word before the backedge.
    let (mut machine, mut engine) = row_loop(0x1520_0002, CLEAR, SUM, 15 * 9 + 10);
    let mut reference = copy(&machine);
    assert_eq!(
        machine.run_native_block(&budget(160), 0, &mut engine),
        Some((
            6,
            Some(DelaySlot {
                branch_pc: at(16),
                resume_pc: at(28),
            })
        ))
    );
    assert_eq!(machine.cpu.pc, at(28));
    assert_eq!(machine.cpu.gpr[12], 8192);
    assert_eq!(reference.run(budget(6)).retired, 6);
    assert_eq!(reference.state_digest(), machine.state_digest());
}

#[test]
fn native_taken_path_stops_in_the_gap_only_after_the_rare_fallthrough() {
    // BNE skips the sum on fifteen of sixteen rows. The slot clears
    // the tested register, so each decision must use the pre-slot value.
    let (mut machine, mut engine) = row_loop(0x1520_0003, CLEAR, SUM, 15 * 8 + 10);
    let mut reference = copy(&machine);
    let sum = machine.cpu.gpr[11];
    let before = engine.stats();
    let request = RunRequest {
        stop_at: Some(at(24)),
        ..budget(160)
    };
    // Fifteen eight-word passes, then six words through the common slot.
    let edge = DelaySlot {
        branch_pc: at(16),
        resume_pc: at(24),
    };
    assert_eq!(
        machine.run_native_block(&request, 0, &mut engine),
        Some((126, Some(edge)))
    );
    assert_eq!(engine.stats().iterations, before.iterations + 15);
    assert_eq!(engine.stats().data_guard, before.data_guard);
    assert_eq!(machine.cpu.pc, at(24));
    assert_eq!(&machine.cpu.gpr[8..14], &[8208, 0, 16415, sum, 512, 8207]);
    let report = reference.run_integer_ir(request).run;
    assert_eq!(report.exit, ExecutionExit::ReachedPc);
    assert_eq!(report.retired, 126);
    assert_eq!(machine.state_digest(), reference.state_digest());

    assert_eq!(
        machine.run_native(budget(4), &mut engine),
        reference.run(budget(4))
    );
    assert_eq!(&machine.cpu.gpr[11..14], &[sum + 16415, 513, 8208]);
    assert_eq!(machine.state_digest(), reference.state_digest());
}

#[test]
fn native_taken_path_checks_the_target_only_for_prefixes_that_reach_it() {
    let (mut machine, mut engine) = row_loop(0x1520_0003, CLEAR, SUM, 15 * 8 + 10);
    let before = engine.stats();
    let physical = PhysicalAddress(0x420);
    let cache = machine.icache.as_mut().unwrap();
    let mut line = *cache.line_bytes(LOOP_PC, physical).unwrap();
    // A change to a skipped word cannot change a pass along the taken path.
    line[24..28].copy_from_slice(&0x240b_ffffu32.to_be_bytes());
    cache.fill(LOOP_PC, physical, line);
    let mut reference = copy(&machine);
    let back = DelaySlot {
        branch_pc: at(32),
        resume_pc: LOOP_PC,
    };
    assert_eq!(
        machine.run_native_block(&budget(8), 0, &mut engine),
        Some((8, Some(back)))
    );
    assert_eq!(reference.run(budget(8)).retired, 8);
    assert_eq!(machine.state_digest(), reference.state_digest());

    // Change the backedge slot on the second line. A stop at that
    // branch still permits the prefix, but cannot validate the next pass.
    let cache = machine.icache.as_mut().unwrap();
    let physical = PhysicalAddress(0x440);
    let mut target = *cache.line_bytes(at(32), physical).unwrap();
    target[4..8].copy_from_slice(&0x25ad_0002u32.to_be_bytes());
    cache.fill(at(32), physical, target);
    let mut reference = copy(&machine);
    let request = RunRequest {
        stop_at: Some(at(32)),
        ..budget(80)
    };
    let edge = DelaySlot {
        branch_pc: at(16),
        resume_pc: at(32),
    };
    assert_eq!(
        machine.run_native_block(&request, 0, &mut engine),
        Some((6, Some(edge)))
    );
    assert_eq!(machine.cpu.pc, at(32));
    assert_eq!(reference.run(request).exit, ExecutionExit::ReachedPc);
    assert_eq!(machine.state_digest(), reference.state_digest());
    assert_eq!(engine.stats().changed_code, before.changed_code);
    assert_eq!(machine.run(budget(2)).retired, 2);
    assert_eq!(machine.cpu.gpr[13], 8195);
    assert_eq!(machine.cpu.pc, LOOP_PC);
    let digest = machine.state_digest();
    assert_eq!(machine.run_native_block(&budget(8), 0, &mut engine), None);
    assert_eq!(engine.stats().changed_code, before.changed_code + 1);
    assert_eq!(machine.state_digest(), digest);
}

// Run the three-word tail on a different edge before the main loop.
// It gets enough visits for discovery but cannot form a block alone.
fn shared_tail(branch: u32, extra: u64) -> (Machine, NativeCpu) {
    let mut machine = boot_payload_at(
        &[
            0x2408_0000, // addiu t0, zero, 0
            0x240a_0000, // addiu t2, zero, 0
            0x240b_0000, // addiu t3, zero, 0
            0x240c_0000, // addiu t4, zero, 0
            0x240d_2000, // addiu t5, zero, 8192
            0,
            0x1000_0005, // b tail
            0,
            0x3109_000f, // loop: andi t1, t0, 15
            branch,      // skip one increment
            0x2508_ffff, // addiu t0, t0, -1
            0x254a_0001, // addiu t2, t2, 1
            0x0168_5821, // tail: addu t3, t3, t0
            0x1500_fffa, // bne t0, zero, loop
            0x258c_0001, // addiu t4, t4, 1
            0x25ad_ffff, // addiu t5, t5, -1
            0x15a0_fffb, // bne t5, zero, tail
            0,
            0x3c08_0001, // lui t0, 1
            0x1000_fff4, // b loop
            0x240c_0000, // addiu t4, zero, 0
        ],
        at(16),
    );
    let mut engine = NativeCpu::default();
    let warm = 8192 * 6 + 3;
    assert_eq!(machine.run_native(budget(warm), &mut engine).retired, warm);
    assert_eq!(machine.cpu.pc, LOOP_PC);
    let passes = 8192 * 6 + extra;
    assert_eq!(
        machine.run_native(budget(passes), &mut engine).retired,
        passes
    );
    assert_eq!(machine.cpu.pc, LOOP_PC);
    assert_eq!(machine.cpu.gpr[8], 57344);
    assert_eq!(machine.cpu.gpr[10], extra);
    assert_eq!(machine.cpu.gpr[12], 8192);
    machine.device_deadlines = machine.next_device_deadlines();
    (machine, engine)
}

#[test]
fn native_short_loop_joins_a_shared_tail_only_for_a_cold_fallthrough() {
    for (branch, extra, first, stride, increments, resume) in [
        (0x1520_0002, 512, 7, 6, 513, at(12)), // BNE skips fifteen increments in sixteen
        (0x1120_0002, 7680, 6, 7, 7695, at(16)), // BEQ skips only one
    ] {
        let (mut machine, mut engine) = shared_tail(branch, extra);
        // Consume the multiple of sixteen. Then fifteen passes and the
        // next decision including its slot should fit in a single entry.
        assert_eq!(
            machine.run_native(budget(first), &mut engine).retired,
            first
        );
        assert_eq!(machine.cpu.pc, LOOP_PC);
        let mut reference = copy(&machine);
        let before = engine.stats();
        let start = machine.cpu.time.ticks();
        let count = 15 * stride + 3;
        assert_eq!(
            machine.run_native_block(&budget(128), 0, &mut engine),
            Some((
                count,
                Some(DelaySlot {
                    branch_pc: at(4),
                    resume_pc: resume,
                })
            ))
        );
        assert_eq!(engine.stats().iterations, before.iterations + 15);
        assert_eq!(machine.cpu.time.ticks(), start + count);
        assert_eq!(machine.cpu.pc, resume);
        assert_eq!(machine.cpu.gpr[8], 57327);
        assert_eq!(machine.cpu.gpr[10], increments);
        // The tail added 8,208 consecutive terms before this exit.
        assert_eq!(machine.cpu.gpr[11], (57328 + 65535) * 4104);
        assert_eq!(machine.cpu.gpr[12], 8208);
        assert_eq!(reference.run(budget(count)).retired, count);
        assert_eq!(machine.state_digest(), reference.state_digest());
    }
}

#[test]
fn native_shared_tail_rechecks_the_backedge_slot_before_entry() {
    let (mut machine, mut engine) = shared_tail(0x1520_0002, 512);
    assert_eq!(machine.run_native(budget(7), &mut engine).retired, 7);
    assert_eq!(machine.cpu.pc, LOOP_PC);
    let physical = PhysicalAddress(0x420);
    let cache = machine.icache.as_mut().unwrap();
    let mut line = *cache.line_bytes(LOOP_PC, physical).unwrap();
    line[24..28].copy_from_slice(&0x258c_0002u32.to_be_bytes()); // addiu t4, t4, 2
    cache.fill(LOOP_PC, physical, line);
    let mut reference = copy(&machine);
    let before = engine.stats();
    assert_eq!(machine.run_native_block(&budget(6), 0, &mut engine), None);
    assert_eq!(engine.stats().changed_code, before.changed_code + 1);
    assert_eq!(engine.stats().instruction_view, before.instruction_view);
    assert_eq!(engine.stats().entries, before.entries);
    assert_eq!(machine.state_digest(), reference.state_digest());
    assert_eq!(
        machine.run_native(budget(6), &mut engine),
        reference.run(budget(6))
    );
    assert_eq!(machine.cpu.gpr[12], 8195);
    assert_eq!(machine.state_digest(), reference.state_digest());
}

fn short_taken_loop(slot: u32, target: u32) -> (Machine, NativeCpu) {
    let mut hot = boot_payload_at(
        &[
            0x3c02_8000, // lui v0, 0x8000
            0x8c40_2800, // lw zero, 0x2800(v0)
            0x2409_0000, // addiu t1, zero, 0
            0x240a_0000, // addiu t2, zero, 0
            0x240b_0000, // addiu t3, zero, 0
            0x240c_0000, // addiu t4, zero, 0
            0,
            0,
            0x1000_0007, // b loop+32
            slot,
            0x0000_000d, // BREAK in the skipped span
            0,
            0,
            0,
            0,
            0,
            target,
            0x216b_0001, // addi t3, t3, 1
            0x1000_fff5, // b loop
            0x218c_0001, // addi t4, t4, 1
        ],
        VirtualAddress(LOOP_PC.0 - 32),
    );
    for offset in 0..4 {
        hot.record_test_write(PhysicalAddress(0x2800 + offset), 0)
            .unwrap();
    }
    assert_eq!(hot.run(budget(8)).retired, 8);
    let mut engine = NativeCpu::default();
    assert_eq!(
        hot.run_native(budget(6 * 8192), &mut engine).retired,
        6 * 8192
    );
    assert_eq!(hot.cpu.pc, LOOP_PC);
    assert_eq!(&hot.cpu.gpr[11..13], &[8192; 2]);
    (hot, engine)
}

#[test]
fn native_taken_path_prices_a_slot_load_against_the_first_target_word() {
    let (hot, mut engine) = short_taken_loop(
        0x8c49_2800, // lw t1, 0x2800(v0)
        0x252a_0001, // addiu t2, t1, 1
    );
    // Each six-word pass takes seven clocks. Leave the event tick to
    // stepping even when it coincides with the final slot.
    let start = hot.cpu.time.ticks();
    for (delta, retired, elapsed) in [(7, 4, 5), (8, 6, 7), (14, 6, 7), (15, 12, 14)] {
        let mut machine = copy(&hot);
        machine.device_deadlines = machine.next_device_deadlines();
        let mut reference = copy(&hot);
        let request = RunRequest {
            event_at: Some(GuestTime::from_ticks(start + delta)),
            ..budget(24)
        };
        let edge = (retired != 4).then_some(DelaySlot {
            branch_pc: at(40),
            resume_pc: LOOP_PC,
        });
        assert_eq!(
            machine.run_native_block(&request, 0, &mut engine),
            Some((retired, edge))
        );
        assert_eq!(machine.cpu.time.ticks(), start + elapsed);
        assert_eq!(machine.cpu.pc, if retired == 4 { at(40) } else { LOOP_PC });
        assert_eq!(machine.cpu.gpr[10], 1);
        assert_eq!(reference.run(budget(retired)).retired, retired);
        assert_eq!(machine.state_digest(), reference.state_digest());
        assert_eq!(
            machine.run_native(request, &mut engine),
            reference.run_integer_ir(request).run
        );
        assert_eq!(machine.state_digest(), reference.state_digest());
    }
}

#[test]
fn native_taken_path_recovers_both_slots_and_a_refused_target() {
    let (hot, mut engine) = short_taken_loop(
        0x2129_0001, // addi t1, t1, 1
        0x214a_0001, // addi t2, t2, 1
    );
    assert_eq!(&hot.cpu.gpr[9..11], &[8192; 2]);
    let first = DelaySlot {
        branch_pc: LOOP_PC,
        resume_pc: at(32),
    };
    let last = DelaySlot {
        branch_pc: at(40),
        resume_pc: LOOP_PC,
    };
    for (reg, count, pc, pending, completed) in [
        (9, 1, at(4), Some(first), None),
        (10, 2, at(32), None, Some(first)),
        (11, 3, at(36), None, None),
        (12, 5, at(44), Some(last), None),
    ] {
        let mut machine = copy(&hot);
        machine.device_deadlines = machine.next_device_deadlines();
        machine.cpu.gpr[reg] = 0x7fff_ffff;
        let mut reference = copy(&machine);
        let before = engine.stats();
        assert_eq!(
            machine.run_native_block(&budget(12), 0, &mut engine),
            Some((count, completed))
        );
        assert_eq!(engine.stats().data_guard, before.data_guard + 1);
        assert_eq!(machine.cpu.pc, pc);
        assert_eq!(machine.cpu.delay_slot, pending);
        assert_eq!(reference.run(budget(count)).retired, count);
        assert_eq!(machine.state_digest(), reference.state_digest());
        let report = machine.run_native(budget(1), &mut engine);
        assert_eq!(report.exit, ExecutionExit::ArithmeticOverflowDelivered);
        assert_eq!(report.retired, 0);
        let trap = machine.exception_registers().unwrap();
        assert_eq!(trap.epc, pending.map_or(pc, |slot| slot.branch_pc));
        assert_eq!(
            trap.cause & 0x8000_007c,
            if pending.is_some() { 0x8000_0030 } else { 0x30 }
        );
        assert_eq!(report, reference.run(budget(1)));
        assert_eq!(machine.state_digest(), reference.state_digest());
    }
}

fn warm() -> (Machine, NativeCpu) {
    let mut machine = boot_payload_at(
        &[
            0x3c02_8000, // lui v0, 0x8000
            0x8c40_2800, // lw zero, 0x2800(v0)
            0x2408_0000, // addiu t0, zero, 0
            0x2409_0000, // addiu t1, zero, 0
            0x240a_0000, // addiu t2, zero, 0
            0x240c_2005, // addiu t4, zero, 8197
            0x1000_0001, // b loop
            0,
            0x254a_0001, // addiu t2, t2, 1
            0x1500_0007, // bne t0, zero, loop+36
            0x2508_0001, // addiu t0, t0, 1
            0x112a_0003, // beq t1, t2, loop+28
            0xac4a_2800, // sw t2, 0x2800(v0)
            0x8c4b_2800, // lw t3, 0x2800(v0)
            0x156c_fff9, // bne t3, t4, loop
            0x0000_4021, // addu t0, zero, zero
        ],
        VirtualAddress(LOOP_PC.0 - 32),
    );
    for offset in 0..4 {
        machine
            .record_test_write(PhysicalAddress(0x2800 + offset), 0)
            .unwrap();
    }
    assert_eq!(machine.run(budget(8)).retired, 8);
    let mut engine = NativeCpu::default();
    assert_eq!(
        machine.run_native(budget(8 * 8192), &mut engine).retired,
        8 * 8192
    );
    assert_eq!(machine.cpu.pc, LOOP_PC);
    assert_eq!(&machine.cpu.gpr[8..13], &[0, 0, 8192, 8192, 8197]);
    (machine, engine)
}

#[test]
fn native_fallthrough_samples_each_decision_before_its_slot() {
    let (hot, mut engine) = warm();
    for (t0, t1, count, branch, next, ticks, result, stores) in [
        (1, 8193, 3, 4, 36, 3, 2, 0),
        (0, 8193, 5, 12, 28, 5, 1, 1),
        // Each full pass pays store-to-load and load-to-branch waits.
        (0, 8196, 29, 12, 28, 35, 1, 4),
        (0, 0, 40, 24, 32, 50, 0, 5),
    ] {
        let mut machine = copy(&hot);
        machine.device_deadlines = machine.next_device_deadlines();
        machine.cpu.gpr[8] = t0;
        machine.cpu.gpr[9] = t1;
        let mut reference = copy(&machine);
        let before = engine.stats();
        let start = machine.cpu.time.ticks();
        assert_eq!(
            machine.run_native_block(&budget(80), 0, &mut engine),
            Some((
                count,
                Some(DelaySlot {
                    branch_pc: at(branch),
                    resume_pc: at(next)
                })
            ))
        );
        assert_eq!(machine.cpu.gpr[8], result);
        assert_eq!(machine.cpu.pc, at(next));
        assert_eq!(machine.cpu.time.ticks() - start, ticks);
        assert_eq!(engine.stats().entries, before.entries + 1);
        assert_eq!(engine.stats().iterations, before.iterations + count / 8);
        assert_eq!(engine.stats().writes, before.writes + stores);
        assert_eq!(engine.stats().data_guard, before.data_guard);
        assert_eq!(reference.run(budget(count)).retired, count);
        assert_eq!(reference.state_digest(), machine.state_digest());
    }
}

#[test]
fn native_fallthrough_preserves_a_refused_middle_slot_and_its_exception() {
    let (hot, mut engine) = warm();
    for (t1, next) in [(8193, 28), (0, 20)] {
        let mut machine = copy(&hot);
        machine.device_deadlines = machine.next_device_deadlines();
        machine.cpu.gpr[9] = t1;
        let cop0 = machine.cop0.as_mut().unwrap();
        cop0.status &= !7;
        cop0.watch_lo = 0x2801;
        let mut reference = copy(&machine);
        let before = engine.stats();
        assert_eq!(
            machine.run_native_block(&budget(16), 0, &mut engine),
            Some((4, None))
        );
        assert_eq!(machine.cpu.pc, at(16));
        assert_eq!(
            machine.cpu.delay_slot,
            Some(DelaySlot {
                branch_pc: at(12),
                resume_pc: at(next)
            })
        );
        assert_eq!(engine.stats().writes, before.writes);
        assert_eq!(engine.stats().data_guard, before.data_guard + 1);
        assert_eq!(reference.run(budget(4)).retired, 4);
        assert_eq!(machine.state_digest(), reference.state_digest());
        let mut restored = copy(&machine);
        let report = restored.run_native(budget(1), &mut engine);
        assert_eq!(
            report.exit,
            ExecutionExit::WatchpointDelivered {
                address: VirtualAddress(0xffff_ffff_8000_2800),
                access: Access::Store
            }
        );
        let registers = restored.exception_registers().unwrap();
        assert_eq!(registers.epc, at(12));
        assert_eq!(registers.cause & 0x8000_007c, 0x8000_005c);
        assert_eq!(report, reference.run(budget(1)));
        assert_eq!(restored.state_digest(), reference.state_digest());
    }
}

#[test]
fn native_fallthrough_leaves_a_refused_successor_outside_the_slot() {
    let (mut machine, mut engine) = warm();
    machine.device_deadlines = machine.next_device_deadlines();
    let cop0 = machine.cop0.as_mut().unwrap();
    cop0.status &= !7;
    cop0.watch_lo = 0x2802; // Permit the slot's store, watch the following load.
    let mut reference = copy(&machine);
    let before = engine.stats();
    assert_eq!(
        machine.run_native_block(&budget(16), 0, &mut engine),
        Some((
            5,
            Some(DelaySlot {
                branch_pc: at(12),
                resume_pc: at(20)
            })
        ))
    );
    assert_eq!(machine.cpu.pc, at(20));
    assert!(machine.cpu.delay_slot.is_none());
    assert_eq!(engine.stats().writes, before.writes + 1);
    assert_eq!(engine.stats().data_guard, before.data_guard + 1);
    assert_eq!(reference.run(budget(5)).retired, 5);
    assert_eq!(machine.state_digest(), reference.state_digest());

    let mut restored = copy(&machine);
    let trap = restored.run_native(budget(1), &mut engine);
    assert_eq!(
        trap.exit,
        ExecutionExit::WatchpointDelivered {
            address: VirtualAddress(0xffff_ffff_8000_2800),
            access: Access::Load
        }
    );
    let registers = restored.exception_registers().unwrap();
    assert_eq!(registers.epc, at(20));
    assert_eq!(registers.cause & 0x8000_007c, 0x5c);
    assert_eq!(trap, reference.run(budget(1)));
    assert_eq!(restored.state_digest(), reference.state_digest());
}

#[test]
fn native_fallthrough_guards_the_suffix_and_stops_before_a_later_branch() {
    let (mut machine, mut engine) = warm();
    let start = machine.cpu.time.ticks();
    let digest = machine.state_digest();
    for request in [
        budget(5),
        RunRequest {
            stop_at: Some(at(16)),
            ..budget(16)
        },
        RunRequest {
            event_at: Some(GuestTime::from_ticks(start + 7)),
            ..budget(16)
        },
    ] {
        assert_eq!(machine.run_native_block(&request, 0, &mut engine), None);
        assert_eq!(machine.state_digest(), digest);
    }
    let mut reference = copy(&machine);
    let request = RunRequest {
        stop_at: Some(at(28)),
        ..budget(16)
    };
    assert_eq!(
        machine.run_native_block(&request, 0, &mut engine),
        Some((6, None))
    );
    assert_eq!(machine.cpu.pc, at(24));
    assert_eq!(machine.cpu.time.ticks() - start, 7);
    assert_eq!(machine.cpu_stall.unwrap().pending, 1);
    assert_eq!(reference.run(budget(6)).retired, 6);
    assert_eq!(machine.state_digest(), reference.state_digest());

    assert_eq!(machine.run(budget(2)).retired, 2);
    assert_eq!(machine.cpu.pc, LOOP_PC);
    let physical = PhysicalAddress(0x420);
    let cache = machine.icache.as_mut().unwrap();
    let mut code = *cache.line_bytes(LOOP_PC, physical).unwrap();
    // Only the load beyond both early decisions changed.
    code[20..24].copy_from_slice(&0x240b_0005_u32.to_be_bytes());
    cache.fill(LOOP_PC, physical, code);
    let before = engine.stats();
    let digest = machine.state_digest();
    assert_eq!(machine.run_native_block(&budget(16), 0, &mut engine), None);
    assert_eq!(machine.state_digest(), digest);
    assert_eq!(engine.stats().changed_code, before.changed_code + 1);
}

#[test]
fn a_saved_native_block_stop_finishes_the_same_in_every_engine() {
    const REST: u64 = 9 * 40;
    let completed = |resume| {
        Some(DelaySlot {
            branch_pc: at(16),
            resume_pc: at(resume),
        })
    };
    // Fifteen passes, then a guard side exit to the taken target inside
    // the block. Four words of budget are left over.
    check_saved_stop(160, None, 156, completed(32), 32, REST);
    // The budget cuts the first pass after the untaken branch's slot.
    check_saved_stop(6, None, 6, completed(24), 24, REST);
    // Event deadlines cut the first pass too. Each word costs one tick
    // and the deadline leaves one tick less than its offset. Four or five
    // ticks stop before the branch; six or seven after the untaken slot,
    // a guard boundary like the budget cut; eight the whole pass but the
    // backedge and its slot.
    check_saved_stop(1000, Some(5), 4, None, 16, REST);
    check_saved_stop(1000, Some(6), 4, None, 16, REST);
    check_saved_stop(1000, Some(8), 6, completed(24), 24, REST);
    check_saved_stop(1000, Some(9), 8, None, 32, REST);
}

/// One native block entry stops inside the block. The state saved there
/// as bytes finishes identically on the reference path, integer IR, a
/// fresh engine and the original engine, matching one unsplit run.
fn check_saved_stop(
    limit: u64,
    event_after: Option<u64>,
    count: u64,
    slot: Option<DelaySlot>,
    pc: u64,
    rest: u64,
) {
    let (mut machine, mut engine) = row_loop(SKIP_LAST, CLEAR, SUM, 15 * 10 + 8);
    let mut stepped = copy(&machine);
    let mut unsplit = copy(&machine);
    assert_eq!(unsplit.run(budget(count + rest)).retired, count + rest);
    let before = engine.stats();
    let request = RunRequest {
        event_at: event_after.map(|t| GuestTime::from_ticks(machine.cpu.time.ticks() + t)),
        ..budget(limit)
    };
    assert_eq!(
        machine.run_native_block(&request, 0, &mut engine),
        Some((count, slot))
    );
    let stopped = engine.stats();
    assert_eq!(stopped.retired - before.retired, count, "{stopped:?}");
    assert_eq!(stopped.side_exits, before.side_exits + 1, "{stopped:?}");
    assert_eq!(machine.cpu.pc, at(pc));
    assert_eq!(machine.observe_cpu().delay_slot, None);
    // Every register at the stop, dead ones included, matches stepping.
    assert_eq!(stepped.run(budget(count)).retired, count);
    assert_eq!(machine.state_digest(), stepped.state_digest());

    let bytes = machine.snapshot_bytes();
    let restore = || {
        let mut state = copy(&machine);
        state.restore_owned(crate::Snapshot::from_bytes(&bytes, &machine).unwrap());
        assert_eq!(state.cpu.pc, at(pc));
        state
    };
    let mut reference = restore();
    let finished = reference.run(budget(rest));
    assert_eq!(finished.retired, rest);
    assert_eq!(reference.state_digest(), unsplit.state_digest());

    let mut ir = restore();
    assert_eq!(ir.run_integer_ir(budget(rest)).run, finished);
    assert_eq!(ir.state_digest(), unsplit.state_digest());

    // A fresh engine starts without generated code and warms up again.
    let mut native = restore();
    let mut fresh = NativeCpu::default();
    assert_eq!(native.run_native(budget(rest), &mut fresh), finished);
    assert_eq!(native.state_digest(), unsplit.state_digest());

    // The engine that stopped keeps its block and finishes the same way.
    assert_eq!(machine.run_native(budget(rest), &mut engine), finished);
    assert_eq!(machine.state_digest(), unsplit.state_digest());
}
