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
    let (mut machine, mut engine) = warm();
    let cop0 = machine.cop0.as_mut().unwrap();
    cop0.status &= !7;
    cop0.watch_lo = BASE | 1; // second store, in the lower eight bytes
    let mut reference = copy(&machine);
    let start = machine.cpu.time.ticks();
    let prior = engine.stats();
    assert_eq!(
        machine.run_native_block(&budget(80), 0, &mut engine),
        Some((14, None))
    );
    assert_eq!(machine.cpu.time.ticks(), start + 20);
    assert_eq!(machine.cpu.pc, VirtualAddress(LOOP_PC.0 + 16));
    assert_eq!(machine.cpu.gpr[14], 4096 * 4097 + 4097);
    check_dirty_cache_bytes(&mut machine, BASE + 4, &4096_u32.to_be_bytes());
    check_dirty_cache_bytes(&mut machine, BASE + 12, &4097_u32.to_be_bytes());
    assert_eq!(engine.stats().reads - prior.reads, 5);
    assert_eq!(engine.stats().writes - prior.writes, 1);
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
        machine.run_native_block(&budget(80), 0, &mut engine),
        Some((10, Some(slot)))
    );
    assert_eq!(machine.cpu.time.ticks(), start + 14);
    assert_eq!(machine.cpu_stall.unwrap().pending, 1);
    assert_eq!(reference.run(budget(10)).retired, 10);
    assert_eq!(machine.state_digest(), reference.state_digest());
}
