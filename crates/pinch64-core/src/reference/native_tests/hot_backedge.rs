// SPDX-License-Identifier: GPL-3.0-or-later

use super::{
    DelaySlot, LOOP_PC, Machine, NativeCpu, PhysicalAddress, VirtualAddress, boot_payload_at,
    budget, check_dirty_cache_bytes, copy,
};

const BASE: u32 = 0x2800;
const BRANCH: VirtualAddress = VirtualAddress(LOOP_PC.0 + 32);

fn warm() -> (Machine, NativeCpu) {
    warm_with_slot(0x014d_5021) // addu t2, t2, t5
}

fn warm_with_slot(slot: u32) -> (Machine, NativeCpu) {
    warm_loop(0x1580_fff7, slot) // bne t4, zero, loop
}

fn warm_loop(branch: u32, slot: u32) -> (Machine, NativeCpu) {
    // Two nodes share a cache line. Follow the first word as an offset,
    // increment the other node's counter and add the reloaded value.
    let mut machine = boot_payload_at(
        &[
            0x3c02_8000, // lui v0, 0x8000
            0x3442_0000 | BASE,
            0x0040_5021, // addu t2, v0, zero
            0x8c40_0000, // lw zero, 0(v0)
            0x240c_2005, // addiu t4, zero, 8197
            0x240e_0000, // addiu t6, zero, 0
            0x240d_0000, // addiu t5, zero, 0
            0,
            0x8d48_0000, // lw t0, 0(t2)
            0x0048_5021, // addu t2, v0, t0
            0x8d49_0004, // lw t1, 4(t2)
            0x2529_0001, // addiu t1, t1, 1
            0xad49_0004, // sw t1, 4(t2)
            0x8d4b_0004, // lw t3, 4(t2)
            0x01cb_7021, // addu t6, t6, t3
            0x258c_ffff, // addiu t4, t4, -1
            branch,
            slot,
        ],
        VirtualAddress(LOOP_PC.0 - 32),
    );
    for offset in 0..16 {
        let value = if offset == 3 { 8 } else { 0 };
        machine
            .record_test_write(PhysicalAddress(BASE + offset), value)
            .unwrap();
    }
    assert_eq!(machine.run(budget(8)).retired, 8);
    let mut engine = NativeCpu::default();
    assert_eq!(
        machine.run_native(budget(10 * 8192), &mut engine).retired,
        10 * 8192
    );
    assert_eq!(machine.cpu.pc, LOOP_PC);
    assert_eq!(machine.cpu.gpr[12], 5);
    assert_eq!(machine.cpu.gpr[14], 4096 * 4097);
    assert!(engine.stats().retired > 0);
    (machine, engine)
}

#[test]
fn native_hot_folded_backedge_repeats_past_zero_but_respects_the_budget() {
    let (mut machine, mut engine) = warm_loop(
        0x1000_fff7, // beq zero, zero, loop
        0x014d_5021, // addu t2, t2, t5
    );
    let mut reference = copy(&machine);
    let start = machine.cpu.time.ticks();
    let slot = DelaySlot {
        branch_pc: BRANCH,
        resume_pc: LOOP_PC,
    };
    // Unlike the BNE loop below, the fifth pass does not exit. Eight
    // passes fit, each with three load waits and a store-to-load wait.
    assert_eq!(
        machine.run_native_block(&budget(89), 0, &mut engine),
        Some((80, Some(slot)))
    );
    assert_eq!(machine.cpu.time.ticks(), start + 112);
    assert_eq!(machine.cpu.gpr[12], (-3_i64) as u64);
    assert_eq!(reference.run(budget(80)).retired, 80);
    assert_eq!(machine.state_digest(), reference.state_digest());
}

#[test]
fn native_hot_backedge_stops_on_the_first_untaken_branch() {
    let (mut machine, mut engine) = warm();
    let mut reference = copy(&machine);
    let start = machine.cpu.time.ticks();
    let prior = engine.stats();
    let exit = DelaySlot {
        branch_pc: BRANCH,
        resume_pc: VirtualAddress(LOOP_PC.0 + 40),
    };
    assert_eq!(
        machine.run_native_block(&budget(80), 0, &mut engine),
        Some((50, Some(exit)))
    );
    // Three load consumers and a store followed by a load add four clocks per pass.
    assert_eq!(machine.cpu.time.ticks(), start + 70);
    assert_eq!(machine.cpu.pc, exit.resume_pc);
    assert_eq!(machine.cpu.gpr[12], 0);
    assert_eq!(machine.cpu.gpr[14], 4096 * 4097 + 2 * (4097 + 4098) + 4099);
    check_dirty_cache_bytes(&mut machine, BASE + 4, &4098_u32.to_be_bytes());
    check_dirty_cache_bytes(&mut machine, BASE + 12, &4099_u32.to_be_bytes());
    assert_eq!(engine.stats().retired - prior.retired, 50);
    assert_eq!(engine.stats().entries - prior.entries, 1);
    assert_eq!(engine.stats().iterations - prior.iterations, 5);
    assert_eq!(engine.stats().reads - prior.reads, 15);
    assert_eq!(engine.stats().writes - prior.writes, 5);
    assert_eq!(reference.run(budget(50)).retired, 50);
    assert_eq!(machine.state_digest(), reference.state_digest());
}

#[test]
fn native_hot_backedge_keeps_the_first_pass_when_the_next_store_is_watched() {
    // A second store in the slot adds a wait on the first access of
    // the next pass, even though the later store cannot retire.
    for (slot, extra) in [(0x014d_5021, 0), (0xad49_0004, 1)] {
        let (mut machine, mut engine) = warm_with_slot(slot);
        if extra != 0 {
            super::finish_backedge_wait(&mut machine, 1);
        }
        let cop0 = machine.cop0.as_mut().unwrap();
        cop0.status &= !7;
        cop0.watch_lo = BASE | 1; // next node, in the lower eight bytes
        let mut reference = copy(&machine);
        let start = machine.cpu.time.ticks();
        let prior = engine.stats();
        assert_eq!(
            machine.run_native_block(&budget(80), 0, &mut engine),
            Some((14, None))
        );
        assert_eq!(machine.cpu.time.ticks(), start + 20 + extra);
        assert_eq!(machine.cpu.pc, VirtualAddress(LOOP_PC.0 + 16));
        assert_eq!(machine.cpu.gpr[14], 4096 * 4097 + 4097);
        check_dirty_cache_bytes(&mut machine, BASE + 4, &4096_u32.to_be_bytes());
        check_dirty_cache_bytes(&mut machine, BASE + 12, &4097_u32.to_be_bytes());
        assert_eq!(engine.stats().reads - prior.reads, 5);
        assert_eq!(engine.stats().writes - prior.writes, 1 + extra);
        assert_eq!(reference.run(budget(14)).retired, 14);
        assert_eq!(machine.state_digest(), reference.state_digest());

        let report = machine.run_native(budget(1), &mut engine);
        assert_eq!(
            report.exit,
            super::ExecutionExit::WatchpointDelivered {
                address: VirtualAddress(0xffff_ffff_8000_2804),
                access: super::Access::Store
            }
        );
        let registers = machine.exception_registers().unwrap();
        assert_eq!(registers.epc, VirtualAddress(LOOP_PC.0 + 16));
        assert_eq!(registers.cause & 0x8000_007c, 0x5c);
        assert_eq!(report, reference.run(budget(1)));
        assert_eq!(machine.state_digest(), reference.state_digest());
    }
}

#[test]
fn native_hot_backedge_reserves_each_pass_before_an_event_or_budget() {
    for event in [false, true] {
        let (mut machine, mut engine) = warm();
        let mut reference = copy(&machine);
        let start = machine.cpu.time.ticks();
        let at = super::GuestTime::from_ticks(start + 29);
        let request = super::RunRequest {
            event_at: event.then_some(at),
            ..budget(if event { 80 } else { 35 })
        };
        let slot = DelaySlot {
            branch_pc: BRANCH,
            resume_pc: LOOP_PC,
        };
        assert_eq!(
            machine.run_native_block(&request, 6, &mut engine),
            Some((20, Some(slot)))
        );
        assert_eq!(machine.cpu.time.ticks(), start + 28);
        assert_eq!(machine.cpu.pc, LOOP_PC);
        assert_eq!(reference.run(budget(20)).retired, 20);
        assert_eq!(machine.state_digest(), reference.state_digest());
        if event {
            let report = machine.run_native(request, &mut engine);
            assert_eq!(report.retired, 1);
            assert_eq!(report.exit, super::ExecutionExit::EventDue { at });
            assert_eq!(report, reference.run(request));
            assert_eq!(machine.state_digest(), reference.state_digest());
        }
    }
}

#[test]
fn native_hot_backedge_retries_a_cold_first_access_after_a_productive_pass() {
    super::refuse_fills();
    let (mut machine, mut engine) = warm();
    machine.cpu.gpr[13] = 32; // the next slot redirects the pointer to a cold line
    let mut reference = copy(&machine);
    let prior = engine.stats();
    let start = machine.cpu.time.ticks();
    assert_eq!(
        machine.run_native_block(&budget(80), 0, &mut engine),
        Some((10, None))
    );
    assert_eq!(machine.cpu.pc, LOOP_PC);
    assert_eq!(machine.cpu.gpr[10], 0xffff_ffff_8000_2828);
    assert_eq!(machine.cpu.time.ticks(), start + 14);
    assert_eq!(
        engine.stats().zero_retirement_entries - prior.zero_retirement_entries,
        0
    );
    assert_eq!(engine.stats().side_exits - prior.side_exits, 1);
    assert_eq!(engine.stats().writes - prior.writes, 1);
    assert_eq!(reference.run(budget(10)).retired, 10);
    assert_eq!(machine.state_digest(), reference.state_digest());
    assert_eq!(
        machine.run_native(budget(1), &mut engine),
        reference.run(budget(1))
    );
    assert_eq!(machine.cpu.pc, VirtualAddress(LOOP_PC.0 + 4));
    assert!(machine.cpu_stall.unwrap().pending > 0);
    assert_eq!(machine.state_digest(), reference.state_digest());
}

#[test]
fn native_hot_backedge_leaves_a_store_slot_interlock_for_the_next_pass() {
    // The extra store repeats the value just written to the current node.
    let (mut machine, mut engine) = warm_with_slot(0xad49_0004);
    assert_eq!(machine.cpu_stall.unwrap().pending, 1);
    let at = super::GuestTime::from_ticks(machine.cpu.time.ticks() + 1);
    let report = machine.run(super::RunRequest {
        event_at: Some(at),
        ..budget(1)
    });
    assert_eq!(report.exit, super::ExecutionExit::EventDue { at });
    assert_eq!(report.retired, 0);
    assert_eq!(machine.cpu_stall.unwrap().pending, 0);
    let mut reference = copy(&machine);
    let start = machine.cpu.time.ticks();
    let slot = DelaySlot {
        branch_pc: BRANCH,
        resume_pc: LOOP_PC,
    };
    assert_eq!(
        machine.run_native_block(&budget(10), 0, &mut engine),
        Some((10, Some(slot)))
    );
    assert_eq!(machine.cpu.time.ticks(), start + 14);
    assert_eq!(machine.cpu_stall.unwrap().pending, 1);
    assert_eq!(reference.run(budget(10)).retired, 10);
    assert_eq!(machine.state_digest(), reference.state_digest());
}

#[test]
fn native_hot_backedge_reserves_the_wait_before_a_second_pass() {
    let (mut machine, mut engine) = warm_with_slot(0xad49_0004);
    super::finish_backedge_wait(&mut machine, 1);
    let mut control = copy(&machine);
    let start = machine.cpu.time.ticks();
    // Only 28 clocks are available. Two 14-clock passes would fit
    // without the store-to-load wait between them.
    let request = super::RunRequest {
        event_at: Some(super::GuestTime::from_ticks(start + 29)),
        ..budget(80)
    };
    let (count, slot) = machine.run_native_block(&request, 0, &mut engine).unwrap();
    assert_eq!(count, 10);
    assert_eq!(slot.unwrap().resume_pc, LOOP_PC);
    assert_eq!(machine.cpu.time.ticks(), start + 14);
    assert_eq!(machine.cpu_stall.unwrap().pending, 1);
    assert_eq!(control.run_integer_ir(budget(10)).run.retired, 10);
    assert_eq!(machine.state_digest(), control.state_digest());
}

#[test]
fn native_hot_backedge_crosses_only_the_store_waits_it_can_pay() {
    let (mut machine, mut engine) = warm_with_slot(0xad49_0004);
    super::finish_backedge_wait(&mut machine, 1);
    let mut control = copy(&machine);
    let before = engine.stats();
    let start = machine.cpu.time.ticks();
    // Each pass takes 14 ticks. One intervening store-to-load wait
    // fits before the event. The second slot still owes that wait.
    let request = super::RunRequest {
        event_at: Some(super::GuestTime::from_ticks(start + 30)),
        ..budget(80)
    };
    let slot = DelaySlot {
        branch_pc: BRANCH,
        resume_pc: LOOP_PC,
    };
    assert_eq!(
        machine.run_native_block(&request, 0, &mut engine),
        Some((20, Some(slot)))
    );
    assert_eq!(engine.stats().entries - before.entries, 1);
    assert_eq!(machine.cpu.time.ticks(), start + 29);
    assert_eq!(machine.cpu_stall.unwrap().pending, 1);
    assert_eq!(control.run_integer_ir(budget(20)).run.retired, 20);
    assert_eq!(machine.state_digest(), control.state_digest());
    let mut restored = copy(&machine);
    let report = restored.run_native(request, &mut engine);
    assert_eq!(report, control.run_integer_ir(request).run);
    assert_eq!(report.retired, 0);
    assert_eq!(restored.cpu.time.ticks(), start + 30);
    assert_eq!(restored.state_digest(), control.state_digest());

    // Two more internal waits. The last branch is untaken, so its
    // store has a NOP successor and leaves no pending interlock.
    let finish = VirtualAddress(LOOP_PC.0 + 40);
    assert_eq!(
        restored.run_native_block(&budget(80), 0, &mut engine),
        Some((
            30,
            Some(DelaySlot {
                resume_pc: finish,
                ..slot
            })
        ))
    );
    assert_eq!(restored.cpu.time.ticks(), start + 74);
    assert_eq!(restored.cpu_stall.unwrap().pending, 0);
    assert_eq!(engine.stats().iterations - before.iterations, 5);
    assert_eq!(engine.stats().writes - before.writes, 10);
    assert_eq!(control.run_integer_ir(budget(30)).run.retired, 30);
    assert_eq!(restored.state_digest(), control.state_digest());
}

fn warm_six(body: [u32; 6], data: [u32; 4]) -> (Machine, NativeCpu) {
    let mut program = vec![0; 8];
    program.extend(body);
    let mut machine = super::boot_payload(&program);
    for (i, byte) in data.into_iter().flat_map(u32::to_be_bytes).enumerate() {
        machine
            .record_test_write(PhysicalAddress(BASE + i as u32), byte)
            .unwrap();
    }
    machine.cpu.gpr[2] = 0xffff_ffff_8000_2800;
    machine.cpu.gpr[10] = machine.cpu.gpr[2];
    machine.cpu.gpr[11] = 0;
    machine.cpu.gpr[12] = 8197;
    machine.cpu.gpr[13] = 0;
    let mut engine = NativeCpu::default();
    let count = 6 * 8192;
    assert_eq!(
        machine.run_native(budget(count), &mut engine).retired,
        count
    );
    assert_eq!(machine.cpu.pc, LOOP_PC);
    super::finish_backedge_wait(&mut machine, 1);
    (machine, engine)
}

#[test]
fn native_hot_backedge_checks_the_live_address_on_a_refused_head() {
    super::refuse_fills();
    let (warm, mut engine) = warm_six(
        [
            0x8d48_0000, // lw t0, 0(t2)
            0x0048_5021, // addu t2, v0, t0
            0x014d_5021, // addu t2, t2, t5
            0x258c_ffff, // addiu t4, t4, -1
            0x1580_fffb, // bne t4, zero, loop
            0xac4c_0004, // sw t4, 4(v0)
        ],
        [0; 4],
    );
    for (offset, pending) in [
        (16, 1),          // cold but cached
        (1, 0),           // unaligned
        (8, 0),           // watched
        (0x2000_0000, 0), // KSEG1
    ] {
        let mut machine = copy(&warm);
        machine.device_deadlines = machine.next_device_deadlines();
        machine.cpu.gpr[13] = offset;
        machine.cop0.as_mut().unwrap().watch_lo = (BASE + 8) | 2;
        let mut control = copy(&machine);
        let before = engine.stats();
        let start = machine.cpu.time.ticks();
        // The first load consumes its one dependent-use tick. The next
        // pass transfers nothing. Its address decides the store's debt.
        assert_eq!(
            machine.run_native_block(&budget(30), 0, &mut engine),
            Some((6, None))
        );
        assert_eq!(machine.cpu.pc, LOOP_PC);
        assert_eq!(machine.cpu.gpr[10], 0xffff_ffff_8000_2800 + offset);
        assert_eq!(machine.cpu.time.ticks(), start + 7);
        assert_eq!(machine.cpu_stall.unwrap().pending, pending);
        assert_eq!(engine.stats().reads - before.reads, 1);
        assert_eq!(engine.stats().writes - before.writes, 1);
        assert_eq!(engine.stats().iterations - before.iterations, 1);
        assert_eq!(engine.stats().side_exits - before.side_exits, 1);
        assert_eq!(control.run_integer_ir(budget(6)).run.retired, 6);
        assert_eq!(machine.state_digest(), control.state_digest());
        assert_eq!(
            machine.run_native(budget(1), &mut engine),
            control.run_integer_ir(budget(1)).run
        );
        assert_eq!(machine.state_digest(), control.state_digest());
    }
}

#[test]
fn native_hot_backedge_forwards_a_load_slot_into_a_dependent_head() {
    // Each slot changes the offset for the next visit. Alternate
    // values 1 and 2, starting with node zero.
    let (mut machine, mut engine) = warm_six(
        [
            0x004d_5021, // addu t2, v0, t5
            0x8d49_0004, // lw t1, 4(t2)
            0x012b_5821, // addu t3, t1, t3
            0x258c_ffff, // addiu t4, t4, -1
            0x1580_fffb, // bne t4, zero, loop
            0x8d4d_0000, // lw t5, 0(t2)
        ],
        [8, 1, 0, 2],
    );
    assert_eq!(machine.cpu.gpr[11], 3 * 4096);
    let mut control = copy(&machine);
    let before = engine.stats();
    let start = machine.cpu.time.ticks();
    let (count, slot) = machine
        .run_native_block(&budget(30), 0, &mut engine)
        .unwrap();
    assert_eq!(count, 30);
    assert_eq!(slot.unwrap().resume_pc, VirtualAddress(LOOP_PC.0 + 24));
    assert_eq!(machine.cpu.gpr[11], 3 * 4096 + 7);
    assert_eq!(machine.cpu.gpr[13], 8);
    assert_eq!(machine.cpu.time.ticks(), start + 39); // five internal waits and four crossed
    assert_eq!(machine.cpu_stall.unwrap().pending, 0);
    assert_eq!(engine.stats().entries - before.entries, 1);
    assert_eq!(engine.stats().reads - before.reads, 10);
    assert_eq!(control.run_integer_ir(budget(count)).run.retired, count);
    assert_eq!(machine.state_digest(), control.state_digest());
}
