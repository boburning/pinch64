// SPDX-License-Identifier: GPL-3.0-or-later

use super::{LOOP_PC, Machine, NativeCpu, VirtualAddress, boot_payload_at, budget, copy};

fn boot(slot: u32) -> Machine {
    boot_words(
        0x0140_5821, // addu t3, t2, zero
        0x1120_0003, // beq t1, zero, even
        slot,
        0x1000_fff7, // odd path branches to dispatch
    )
}

fn boot_words(last: u32, branch: u32, slot: u32, fallthrough: u32) -> Machine {
    boot_sides(
        [last, branch, slot, fallthrough],
        [0x258c_0001, 0x25ad_0001], // addiu t4, t4, 1; addiu t5, t5, 1
        |_| {},
    )
}

// `head` holds the last body word, the branch, its slot and the odd
// path; `tail` the word before the even path's backedge and its slot.
fn boot_sides(head: [u32; 4], tail: [u32; 2], setup: impl FnOnce(&mut Machine)) -> Machine {
    let [last, branch, slot, fallthrough] = head;
    let payload = [
        0x240d_0000, // addiu t5, zero, 0
        0x3c02_8000, // lui v0, 0x8000
        0x8c40_2800, // lw zero, 0x2800(v0)
        0x2408_0000, // addiu t0, zero, 0
        0x240a_0000, // addiu t2, zero, 0
        0x240c_0000, // addiu t4, zero, 0
        0x1000_0001, // dispatch forward to the loop, outside a loop template
        0,
        0x2508_0001, // addiu t0, t0, 1
        0x3109_0001, // andi t1, t0, 1
        0x254a_0001, // addiu t2, t2, 1
        last,
        branch,
        slot,
        fallthrough,
        tail[0],
        0x1000_fff5, // even: b dispatch
        tail[1],
    ];
    let mut m = boot_payload_at(&payload, VirtualAddress(LOOP_PC.0 - 32));
    setup(&mut m);
    for i in 0..4 {
        m.record_test_write(super::PhysicalAddress(0x2800 + i), 0)
            .unwrap();
    }
    assert_eq!(m.run(budget(8)).retired, 8);
    assert_eq!(m.cpu.pc, LOOP_PC);
    m
}

#[test]
fn native_hot_branch_selects_the_successor_before_the_slot_rewrites_its_input() {
    let mut machine = boot(0x3929_0001); // xori t1, t1, 1
    let mut reference = copy(&machine);
    let mut engine = NativeCpu::default();
    let request = budget(10 * 8192);
    let result = machine.run_native(request, &mut engine);
    assert_eq!(result.retired, 10 * 8192);
    assert_eq!(result, reference.run_integer_ir(request).run);
    assert_eq!(machine.cpu.pc, LOOP_PC);
    assert_eq!(machine.cpu.gpr[8], 8192);
    assert_eq!(machine.cpu.gpr[9], 1);
    assert_eq!(&machine.cpu.gpr[12..14], &[4096, 4096]);
    assert_eq!(machine.state_digest(), reference.state_digest());
    assert!(engine.stats().retired >= 6, "{:?}", engine.stats());
}

fn warm(slot: u32) -> (Machine, NativeCpu) {
    let mut machine = boot(slot);
    let mut engine = NativeCpu::default();
    assert_eq!(
        machine.run_native(budget(10 * 8192), &mut engine).retired,
        10 * 8192
    );
    assert_eq!(machine.cpu.pc, LOOP_PC);
    assert!(engine.stats().retired >= 6);
    (machine, engine)
}

#[test]
fn native_hot_branch_stops_at_the_observed_prefix_or_the_selected_successor() {
    let (hot, mut engine) = warm(0x3929_0001);
    for (input, successor, after_slot) in [(0, 24, 0), (1, 32, 1)] {
        let branch = super::DelaySlot {
            branch_pc: super::BRANCH_PC,
            resume_pc: VirtualAddress(LOOP_PC.0 + successor),
        };
        for (request, count, edge) in [
            (budget(4), 4, None),
            (budget(5), 4, None),
            (
                super::RunRequest {
                    stop_at: Some(super::SLOT_PC),
                    ..budget(8)
                },
                4,
                None,
            ),
            (
                super::RunRequest {
                    stop_at: Some(branch.resume_pc),
                    ..budget(8)
                },
                6,
                Some(branch),
            ),
        ] {
            let mut machine = entry_copy(&hot);
            machine.cpu.gpr[8] = input;
            let mut reference = copy(&machine);
            let start = machine.cpu.time.ticks();
            assert_eq!(
                machine.run_native_block(&request, 0, &mut engine),
                Some((count, edge))
            );
            assert_eq!(machine.cpu.time.ticks() - start, count);
            assert_eq!(
                machine.cpu.pc,
                if count == 6 {
                    branch.resume_pc
                } else {
                    super::BRANCH_PC
                }
            );
            assert_eq!(
                machine.cpu.gpr[9],
                if count == 6 {
                    after_slot
                } else {
                    after_slot ^ 1
                }
            );
            assert_eq!(machine.cpu.delay_slot, None);
            assert_eq!(reference.run(budget(count)).retired, count);
            assert_eq!(machine.state_digest(), reference.state_digest());
        }
    }
}

#[test]
fn native_hot_branch_publishes_the_exact_slot_on_a_refused_store() {
    super::refuse_fills();
    let (hot, mut engine) = warm(0xac4b_2800); // sw t3, 0x2800(v0)
    for (input, successor) in [(0, 24), (1, 32)] {
        for watched in [false, true] {
            let mut machine = entry_copy(&hot);
            machine.cpu.gpr[8] = input;
            if watched {
                let cop0 = machine.cop0.as_mut().unwrap();
                cop0.status &= !7;
                cop0.watch_lo = 0x2801;
            } else {
                machine.cpu.gpr[2] += 32; // cold line
            }
            let mut reference = copy(&machine);
            let before = engine.stats();
            let start = machine.cpu.time.ticks();
            assert_eq!(
                machine.run_native_block(&budget(8), 0, &mut engine),
                Some((5, None))
            );
            assert_eq!(machine.cpu.time.ticks() - start, 5);
            assert_eq!(machine.cpu.pc, super::SLOT_PC);
            assert_eq!(
                machine.cpu.delay_slot,
                Some(super::DelaySlot {
                    branch_pc: super::BRANCH_PC,
                    resume_pc: VirtualAddress(LOOP_PC.0 + successor),
                })
            );
            assert_eq!(engine.stats().writes, before.writes);
            assert_eq!(engine.stats().data_guard, before.data_guard + 1);
            assert_eq!(reference.run(budget(5)).retired, 5);
            assert_eq!(machine.state_digest(), reference.state_digest());
            let mut restored = copy(&machine);
            let result = machine.run_native(budget(1), &mut engine);
            assert_eq!(result, restored.run(budget(1)));
            assert_eq!(result, reference.run(budget(1)));
            if watched {
                assert_eq!(result.retired, 0);
                assert_eq!(
                    result.exit,
                    super::ExecutionExit::WatchpointDelivered {
                        address: VirtualAddress(0xffff_ffff_8000_2800),
                        access: super::Access::Store,
                    }
                );
                let exception = machine.exception_registers().unwrap();
                assert_eq!(exception.epc, super::BRANCH_PC);
                assert_eq!(exception.cause & 0x8000_007c, 0x8000_005c);
            } else {
                assert_eq!(result.retired, 1);
                assert_eq!(machine.cpu.pc, VirtualAddress(LOOP_PC.0 + successor));
                super::check_dirty_cache_bytes(&mut machine, 0x2820, &8193_u32.to_be_bytes());
            }
            assert_eq!(machine.state_digest(), reference.state_digest());
            assert_eq!(restored.state_digest(), reference.state_digest());
        }
    }
}

// The hot side of the branch is the main span. It jumps back to the
// entry through dispatch, so the block follows both jumps and repeats.
// A repeating block keeps no alternate: the cold taken side leaves after
// the guard's slot, in the first pass or a later one.
#[test]
fn native_hot_branch_follows_the_hot_side_through_dispatch_and_repeats() {
    use crate::reference::native::ALTERNATE_EXITS;
    use std::cell::Cell;

    let (hot, mut engine) = warm(0x3929_0001);
    let cold = super::DelaySlot {
        branch_pc: super::BRANCH_PC,
        resume_pc: VirtualAddress(LOOP_PC.0 + 32),
    };
    // An odd counter takes the hot side once, then the next pass leaves.
    for (input, side, retired) in [(0, 24, 16), (1, 32, 6)] {
        let mut machine = entry_copy(&hot);
        machine.cpu.gpr[8] = input;
        let mut reference = copy(&machine);
        let start = machine.cpu.time.ticks();
        let before = ALTERNATE_EXITS.with(Cell::get);
        assert_eq!(
            machine.run_native_block(&budget(100), 0, &mut engine),
            Some((retired, Some(cold)))
        );
        assert_eq!(ALTERNATE_EXITS.with(Cell::get), before);
        assert_eq!(machine.cpu.time.ticks() - start, retired);
        assert_eq!(machine.cpu.pc, cold.resume_pc);
        assert_eq!(reference.run(budget(retired)).retired, retired);
        assert_eq!(machine.state_digest(), reference.state_digest());

        // Without room for the longer side, the block stops after the
        // guard's slot, at whichever side the input selects.
        let mut machine = entry_copy(&hot);
        machine.cpu.gpr[8] = input;
        let mut reference = copy(&machine);
        let before = ALTERNATE_EXITS.with(Cell::get);
        let guard = super::DelaySlot {
            branch_pc: super::BRANCH_PC,
            resume_pc: VirtualAddress(LOOP_PC.0 + side),
        };
        assert_eq!(
            machine.run_native_block(&budget(7), 0, &mut engine),
            Some((6, Some(guard)))
        );
        assert_eq!(ALTERNATE_EXITS.with(Cell::get), before);
        assert_eq!(machine.cpu.pc, guard.resume_pc);
        assert_eq!(reference.run(budget(6)).retired, 6);
        assert_eq!(machine.state_digest(), reference.state_digest());
    }
}

// A COP1 result in the guard's slot feeds the cold side's first word
// directly, and the cold side ends on a computation whose remaining
// clocks are still owed at the exit. Stepping charges the interlock and
// leaves the wait due; an alternate span must do the same.
#[test]
fn native_alternate_keeps_cop1_waits_across_the_guard_and_at_its_exit() {
    use crate::reference::native::ALTERNATE_EXITS;
    use std::cell::Cell;

    const MUL: u32 = 0x4600_0182; // mul.s f6, f0, f0
    let hot = boot_sides(
        [
            0x0140_5821, // addu t3, t2, zero
            0x1120_0002, // beq t1, zero, even (the multiply)
            0x4602_1000, // add.s f0, f2, f2
            // The odd path returns to dispatch, the multiply in its slot.
            // A jump there would be followed back into a repeating block.
            // The return stays outside the block, whose guard then ends
            // the main path and still continues into the even side.
            0x03e0_0008, // jr ra
        ],
        [MUL, 0x4606_3200], // add.s f8, f6, f6 in the even backedge slot
        |m| {
            m.cpu.gpr[31] = LOOP_PC.0 - 8;
            m.cop0.as_mut().unwrap().status |= 1 << 29 | 1 << 26; // CU1, FR
            assert!(!m.cop1.write_fcsr(0));
            m.cop1.write_word(2, true, 0x3f80_0000); // 1.0
        },
    );
    let mut hot = hot;
    let mut engine = NativeCpu::default();
    assert_eq!(
        hot.run_native(budget(10 * 8192), &mut engine).retired,
        10 * 8192
    );
    let request = super::RunRequest {
        stop_at: Some(LOOP_PC),
        ..budget(20)
    };
    hot.run(request);
    assert_eq!(hot.cpu.pc, LOOP_PC);
    for (input, count) in [(0, 6), (1, 9)] {
        let mut machine = entry_copy(&hot);
        machine.cpu.gpr[8] = input;
        let mut reference = copy(&machine);
        let before = ALTERNATE_EXITS.with(Cell::get);
        let (retired, _) = machine
            .run_native_block(&budget(100), 0, &mut engine)
            .unwrap();
        assert_eq!(retired, count);
        assert_eq!(
            ALTERNATE_EXITS.with(Cell::get) - before,
            u64::from(input == 1)
        );
        assert_eq!(reference.run(budget(count)).retired, count);
        assert_eq!(machine.cpu.time, reference.cpu.time);
        assert_eq!(machine.cpu_stall, reference.cpu_stall);
        assert_eq!(machine.state_digest(), reference.state_digest());
        // The next issue still pays the owed wait.
        assert_eq!(machine.run(budget(4)), reference.run(budget(4)));
        assert_eq!(machine.state_digest(), reference.state_digest());
    }
}

// A restored machine normally refreshes deadlines on the way through
// dispatch. Do the same before probing the block directly.
fn entry_copy(machine: &Machine) -> Machine {
    let mut other = copy(machine);
    other.device_deadlines = other.next_device_deadlines();
    other
}

#[test]
fn native_hot_branch_accounts_for_a_load_into_the_branch_and_out_of_its_slot() {
    let mut machine = boot_words(
        0x8c49_2800, // lw t1, 0x2800(v0) reads zero
        0x1520_0003, // bne t1, zero, even (untaken)
        0x8c4e_2800, // lw t6, 0x2800(v0)
        0x11c0_fff7, // beq t6, zero, dispatch
    );
    let mut engine = NativeCpu::default();
    let count = 10 * 8192;
    assert_eq!(
        machine.run_native(budget(count), &mut engine).retired,
        count
    );
    assert_eq!(machine.cpu.pc, LOOP_PC);
    let start = machine.cpu.time.ticks();
    let resume = VirtualAddress(LOOP_PC.0 + 24);
    let event = super::RunRequest {
        event_at: Some(super::GuestTime::from_ticks(start + 6)),
        ..budget(6)
    };
    let mut before = entry_copy(&machine);
    let mut reference = copy(&machine);
    assert_eq!(
        before.run_native_block(&event, 0, &mut engine),
        Some((4, None))
    );
    assert_eq!(before.cpu.time.ticks(), start + 4);
    assert_eq!(before.cpu_stall.unwrap().pending, 1);
    assert_eq!(before.run(budget(1)).retired, 1);
    assert_eq!(before.cpu.time.ticks(), start + 6);
    assert_eq!(before.cpu.pc, super::SLOT_PC);
    assert_eq!(reference.run(event).retired, 5);
    assert_eq!(before.state_digest(), reference.state_digest());

    let slot = super::DelaySlot {
        branch_pc: super::BRANCH_PC,
        resume_pc: resume,
    };
    let prior = engine.stats();
    assert_eq!(
        machine.run_native_block(&budget(6), 0, &mut engine),
        Some((6, Some(slot)))
    );
    assert_eq!(engine.stats().reads - prior.reads, 2);
    assert_eq!(machine.cpu.time.ticks(), start + 7);
    assert_eq!(machine.cpu_stall.unwrap().pending, 1);
    assert_eq!(machine.cpu.pc, resume);
    assert_eq!(reference.run(budget(1)).retired, 1);
    assert_eq!(machine.state_digest(), reference.state_digest());

    assert_eq!(
        machine.run_native(budget(1), &mut engine),
        reference.run(budget(1))
    );
    assert_eq!(machine.cpu.time.ticks(), start + 9);
    assert_eq!(machine.state_digest(), reference.state_digest());
}

#[test]
fn native_hot_branch_revalidates_the_slot_before_sampling_the_condition() {
    let (mut machine, mut engine) = warm(0x3929_0001);
    let physical = super::PhysicalAddress(0x420);
    let cache = machine.icache.as_mut().unwrap();
    let mut line = *cache.line_bytes(LOOP_PC, physical).unwrap();
    line[20..24].copy_from_slice(&0x2529_0006_u32.to_be_bytes()); // addiu t1, t1, 6
    cache.fill(LOOP_PC, physical, line);
    let mut reference = copy(&machine);
    let digest = machine.state_digest();
    let before = engine.stats();
    assert_eq!(machine.run_native_block(&budget(6), 0, &mut engine), None);
    assert_eq!(machine.state_digest(), digest);
    assert_eq!(engine.stats().changed_code, before.changed_code + 1);
    assert_eq!(
        machine.run_native(budget(6), &mut engine),
        reference.run(budget(6))
    );
    assert_eq!(machine.cpu.gpr[9], 7);
    assert_eq!(machine.cpu.pc, VirtualAddress(LOOP_PC.0 + 24));
    assert_eq!(machine.state_digest(), reference.state_digest());
}

#[test]
fn native_hot_return_uses_the_live_link_even_on_a_refused_slot() {
    super::refuse_fills();
    for (slot, guarded) in [(0x03e0_4825, false), (0xac5f_2800, true)] {
        let mut hot = boot_words(
            0x01e0_f825, // or ra, t7, zero
            0x03e0_0008, // jr ra
            slot,        // or t1, ra, zero or sw ra, 0x2800(v0)
            0x1000_fff7,
        );
        hot.cpu.gpr[15] = LOOP_PC.0 + 32;
        let mut engine = NativeCpu::default();
        let count = 10 * 8192;
        assert_eq!(hot.run_native(budget(count), &mut engine).retired, count);
        assert_eq!(hot.cpu.pc, LOOP_PC);
        for offset in [24, 32, 35] {
            let mut machine = entry_copy(&hot);
            let resume_pc = VirtualAddress(LOOP_PC.0 + offset);
            machine.cpu.gpr[15] = resume_pc.0;
            machine.cpu.gpr[31] = 0;
            if guarded {
                machine.cpu.gpr[2] += 32; // cold line
            }
            let mut reference = copy(&machine);
            let edge = super::DelaySlot {
                branch_pc: super::BRANCH_PC,
                resume_pc,
            };
            let retired = if guarded { 5 } else { 6 };
            assert_eq!(
                machine.run_native_block(&budget(8), 0, &mut engine),
                Some((retired, (!guarded).then_some(edge)))
            );
            assert_eq!(machine.cpu.gpr[31], resume_pc.0);
            assert_eq!(
                reference.run_integer_ir(budget(retired)).run.retired,
                retired
            );
            assert_eq!(machine.state_digest(), reference.state_digest());
            if guarded {
                assert_eq!(machine.cpu.delay_slot, Some(edge));
                assert_eq!(
                    machine.run_native(budget(1), &mut engine),
                    reference.run_integer_ir(budget(1)).run
                );
                assert_eq!(machine.state_digest(), reference.state_digest());
            } else {
                assert_eq!(machine.cpu.gpr[9], resume_pc.0);
            }
            assert_eq!(machine.cpu.pc, resume_pc);
        }
    }
}

#[test]
fn native_hot_return_leaves_a_link_overwrite_to_ordinary_execution() {
    let mut machine = boot_words(
        0x01e0_f825, // or ra, t7, zero
        0x03e0_0008, // jr ra
        0x67ff_0004, // daddiu ra, ra, 4
        0x1000_fff7,
    );
    machine.cpu.gpr[15] = LOOP_PC.0 + 32;
    let mut engine = NativeCpu::default();
    let count = 10 * 8192;
    assert_eq!(
        machine.run_native(budget(count), &mut engine).retired,
        count
    );
    assert_eq!(machine.cpu.pc, LOOP_PC);
    assert_eq!(machine.cpu.gpr[31], LOOP_PC.0 + 36);
    assert_eq!(machine.run_native_block(&budget(8), 0, &mut engine), None);
}

#[test]
fn native_hot_likely_branch_annuls_or_retires_the_slot_and_replays_a_cold_store() {
    super::refuse_fills();
    for (branch, taken_input) in [(0x5120_0003, 1), (0x5520_0003, 0)] {
        // BEQL and BNEL both select the same successor when taken.
        let mut hot = boot_words(0x0140_5821, branch, 0xac4b_2800, 0x1000_fff7);
        let mut engine = NativeCpu::default();
        // Each pair takes the branch once and annuls the slot once.
        let count = 19 * 4096;
        assert_eq!(hot.run_native(budget(count), &mut engine).retired, count);
        assert_eq!(hot.cpu.pc, LOOP_PC);
        let edge = super::DelaySlot {
            branch_pc: super::BRANCH_PC,
            resume_pc: VirtualAddress(LOOP_PC.0 + 32),
        };
        // An annulled slot does not end the block: the fallthrough jump
        // to dispatch runs too, with the discarded slot's clock.
        let dispatch = super::DelaySlot {
            branch_pc: VirtualAddress(super::BRANCH_PC.0 + 8),
            resume_pc: VirtualAddress(LOOP_PC.0 - 8),
        };
        for (taken, cold, retired, ticks, completed_slot) in [
            (true, false, 6, 6, Some(edge)),
            (false, true, 7, 8, Some(dispatch)),
            (true, true, 5, 5, None),
        ] {
            let mut machine = entry_copy(&hot);
            machine.cpu.gpr[8] = if taken { taken_input } else { taken_input ^ 1 };
            if cold {
                machine.cpu.gpr[2] += 32;
            }
            let mut reference = copy(&machine);
            let before = engine.stats();
            let start = machine.cpu.time.ticks();
            assert_eq!(
                machine.run_native_block(&budget(8), 0, &mut engine),
                Some((retired, completed_slot))
            );
            let pc = completed_slot.map_or(super::SLOT_PC, |slot| slot.resume_pc);
            assert_eq!(machine.cpu.pc, pc);
            assert_eq!(machine.cpu.time.ticks() - start, ticks);
            assert_eq!(machine.cpu_stall.unwrap().pending, 0);
            assert_eq!(machine.cpu.delay_slot, (taken && cold).then_some(edge));
            assert_eq!(engine.stats().retired - before.retired, retired);
            assert_eq!(
                engine.stats().data_guard - before.data_guard,
                u64::from(taken && cold)
            );
            assert_eq!(
                engine.stats().writes - before.writes,
                u64::from(taken && !cold)
            );
            assert_eq!(reference.run(budget(retired)).retired, retired);
            assert_eq!(machine.cpu_stall, reference.cpu_stall);
            assert_eq!(machine.state_digest(), reference.state_digest());
            if taken && cold {
                let result = machine.run_native(budget(1), &mut engine);
                assert_eq!(result.retired, 1);
                assert_eq!(result, reference.run(budget(1)));
                assert_eq!(machine.cpu.pc, edge.resume_pc);
                super::check_dirty_cache_bytes(&mut machine, 0x2820, &8193_u32.to_be_bytes());
                assert_eq!(machine.state_digest(), reference.state_digest());
            }
        }

        let mut stopped = entry_copy(&hot);
        stopped.cpu.gpr[8] = taken_input;
        let mut reference = copy(&stopped);
        let stop = super::RunRequest {
            stop_at: Some(super::SLOT_PC),
            ..budget(8)
        };
        assert_eq!(
            stopped.run_native_block(&stop, 0, &mut engine),
            Some((4, None))
        );
        assert_eq!(stopped.cpu.pc, super::BRANCH_PC);
        assert_eq!(reference.run(budget(4)).retired, 4);
        assert_eq!(stopped.state_digest(), reference.state_digest());
        let report = stopped.run_native(stop, &mut engine);
        assert_eq!(report.exit, super::ExecutionExit::ReachedPc);
        assert_eq!(report.retired, 1);
        assert_eq!(report, reference.run(stop));
        assert_eq!(stopped.cpu.delay_slot, Some(edge));
        assert_eq!(stopped.state_digest(), reference.state_digest());
    }
}

#[test]
fn native_hot_folded_branches_keep_the_load_interlock_and_slot() {
    // All branches test a value against itself. The decoder can fold
    // the decision, but the branch still consumes the preceding load.
    for (branch, successor, annul) in [
        (0x116b_0003, 32, false), // beq t3, t3, even
        (0x156b_0003, 24, false), // bne t3, t3, even
        (0x516b_0003, 32, false), // beql t3, t3, even
        (0x556b_0003, 24, true),  // bnel t3, t3, even
    ] {
        let mut hot = boot_words(
            0x8c4b_2800, // lw t3, 0x2800(v0)
            branch,
            0xac48_2800, // sw t0, 0x2800(v0)
            0x1000_fff7, // b dispatch
        );
        let mut engine = NativeCpu::default();
        let rounds = 8192;
        let count = rounds * if annul { 9 } else { 10 };
        assert_eq!(hot.run_native(budget(count), &mut engine).retired, count);
        assert_eq!(hot.cpu.pc, LOOP_PC);
        let mut machine = entry_copy(&hot);
        let mut reference = copy(&hot);
        let start = machine.cpu.time.ticks();
        let retired = if annul { 5 } else { 6 };
        let pc = VirtualAddress(LOOP_PC.0 + successor);
        let slot = super::DelaySlot {
            branch_pc: super::BRANCH_PC,
            resume_pc: pc,
        };
        let before = engine.stats();
        assert_eq!(
            machine.run_native_block(&budget(6), 0, &mut engine),
            Some((retired, (!annul).then_some(slot)))
        );
        assert_eq!(machine.cpu.pc, pc);
        assert_eq!(machine.cpu.time.ticks() - start, retired + 1);
        assert_eq!(machine.cpu.gpr[11], if annul { 0 } else { rounds });
        assert_eq!(engine.stats().writes - before.writes, u64::from(!annul));
        assert_eq!(reference.run(budget(retired)).retired, retired);
        assert_eq!(machine.state_digest(), reference.state_digest());
    }
}

#[test]
fn native_hot_folded_backedge_retries_a_refused_slot() {
    let mut hot = boot_words(
        0x016a_5821, // addu t3, t3, t2
        0x0401_fff9, // bgez zero, dispatch
        0x8c4b_2800, // lw t3, 0x2800(v0)
        0,
    );
    let mut engine = NativeCpu::default();
    // Re-enter through dispatch so the direct loop template cannot
    // consume the entire warmup before the block sees a hot entry.
    let dispatch = VirtualAddress(LOOP_PC.0 - 8);
    let count = 8 * 8192;
    assert_eq!(hot.run_native(budget(count), &mut engine).retired, count);
    assert_eq!(hot.cpu.pc, LOOP_PC);
    let mut machine = entry_copy(&hot);
    machine.cpu.gpr[2] += 32;
    let mut reference = copy(&machine);
    assert_eq!(
        machine.run_native_block(&budget(6), 0, &mut engine),
        Some((5, None))
    );
    assert_eq!(machine.cpu.pc, super::SLOT_PC);
    assert_eq!(machine.cpu.delay_slot.unwrap().resume_pc, dispatch);
    assert_eq!(reference.run(budget(5)).retired, 5);
    assert_eq!(machine.state_digest(), reference.state_digest());
    assert_eq!(
        machine.run_native(budget(1), &mut engine),
        reference.run(budget(1))
    );
    assert_eq!(machine.cpu.pc, dispatch);
    assert_eq!(machine.state_digest(), reference.state_digest());
}
