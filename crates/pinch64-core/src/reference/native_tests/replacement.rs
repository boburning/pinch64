// SPDX-License-Identifier: GPL-3.0-or-later

use super::{
    LOOP_PC, Machine, NativeCpu, PhysicalAddress, VirtualAddress, budget, copy, hot_block::warm,
};

// The two flipped bits cancel in the cache's folded word index.
const ALIAS: VirtualAddress = VirtualAddress(LOOP_PC.0 ^ 0x8004);
const CYCLE: usize = 1 << 16;

fn replace_slot(machine: &mut Machine, word: u32) {
    let mut line = [0; 32];
    line[..4].copy_from_slice(&word.to_be_bytes());
    machine.icache.as_mut().unwrap().fill(
        VirtualAddress(LOOP_PC.0 + 32),
        PhysicalAddress(0x440),
        line,
    );
}

fn miss(machine: &mut Machine, engine: &mut NativeCpu, visits: usize) {
    for _ in 0..visits {
        assert_eq!(machine.run_native_block(&budget(9), 0, engine), None);
    }
}

fn execute(machine: &mut Machine, engine: &mut NativeCpu, stepped: &mut Machine) {
    let (retired, _) = machine.run_native_block(&budget(9), 0, engine).unwrap();
    assert_eq!(retired, 9);
    assert_eq!(stepped.run_integer_ir(budget(9)).run.retired, 9);
    assert_eq!(machine.state_digest(), stepped.state_digest());
}

#[test]
fn changed_slots_can_warm_again_after_one_full_cycle_of_pressure() {
    let (mut machine, mut engine) = warm();
    assert_eq!(engine.blocks.exhaust_compilation_budget(), 1);
    let full = engine.blocks.exhaust_compilation_budget();
    // Change the visible slot from nop to addiu t1, zero, 7 and back.
    // The discarded block is the only reusable capacity.
    for (slot, expected) in [(0x2409_0007, 7), (0, 4)] {
        replace_slot(&mut machine, slot);
        let mut stepped = copy(&machine);
        let before = engine.stats();
        // Reject the stale slot before the first load or store.
        miss(&mut machine, &mut engine, 1);
        assert_eq!(engine.stats().changed_code, before.changed_code + 1);
        miss(&mut machine, &mut engine, CYCLE - 1);
        assert_eq!(engine.blocks.exhaust_compilation_budget(), full);
        miss(&mut machine, &mut engine, 1);
        assert_eq!(
            engine.stats().compilation_attempts,
            before.compilation_attempts
        );
        assert_eq!(machine.state_digest(), stepped.state_digest());

        // The next entry still has to earn all 4,096 visits. The first
        // successful compilation doesn't execute the new code itself.
        miss(&mut machine, &mut engine, 4095);
        assert_eq!(
            engine.stats().compilation_attempts,
            before.compilation_attempts
        );
        miss(&mut machine, &mut engine, 1);
        assert_eq!(engine.stats().compiled_regions, before.compiled_regions + 1);
        assert_eq!(machine.state_digest(), stepped.state_digest());
        execute(&mut machine, &mut engine, &mut stepped);
        assert_eq!(machine.cpu.gpr[9], expected);
        assert_eq!(engine.blocks.exhaust_compilation_budget(), full);
    }
}

#[test]
fn an_occupied_index_can_cool_even_with_unused_capacity() {
    let (mut machine, mut engine) = warm();
    let mut alias = copy(&machine);
    alias.cpu.pc = ALIAS;
    let before = engine.stats();
    miss(&mut alias, &mut engine, CYCLE);
    // The first inspection honored recent work. A hit protects the
    // block again, but the competing PC cannot keep it hot.
    let mut stepped = copy(&machine);
    execute(&mut machine, &mut engine, &mut stepped);
    miss(&mut alias, &mut engine, CYCLE * 2);
    miss(&mut machine, &mut engine, 1);
    assert_eq!(machine.state_digest(), stepped.state_digest());
    assert_eq!(engine.stats().entries, before.entries + 1);
    assert_eq!(
        engine.stats().compilation_attempts,
        before.compilation_attempts
    );
    assert_eq!(engine.blocks.exhaust_compilation_budget(), 0);
}

#[test]
fn shared_pressure_returns_one_discarded_charge_then_one_cold_block() {
    let (mut machine, mut engine) = warm();
    replace_slot(&mut machine, 0x2409_0007);
    miss(&mut machine, &mut engine, 1);
    assert_eq!(
        machine.run_native(budget(9 * 8192), &mut engine).retired,
        9 * 8192
    );
    assert_eq!(machine.cpu.gpr[9], 7);
    assert_eq!(engine.blocks.exhaust_compilation_budget(), 2);
    let full = engine.blocks.exhaust_compilation_budget();

    // The final denial always collides with the replacement if still present.
    // First return the discarded charge and give the resident its chance.
    // Then reclaim the cold resident. Remaining charges model failed plans,
    // including each capacity refill by the test itself.
    let before = engine.stats();
    for expected in [full - 1, full - 1, full] {
        machine.cpu.pc = VirtualAddress(LOOP_PC.0 + 0x1000);
        miss(&mut machine, &mut engine, CYCLE - 1);
        machine.cpu.pc = ALIAS;
        miss(&mut machine, &mut engine, 1);
        assert_eq!(engine.blocks.exhaust_compilation_budget(), expected);
    }
    assert_eq!(
        engine.stats().compilation_attempts,
        before.compilation_attempts
    );
}

#[test]
fn discarded_charges_do_not_cross_a_restart() {
    let (mut machine, mut engine) = warm();
    replace_slot(&mut machine, 0x2409_0007);
    miss(&mut machine, &mut engine, 1);
    assert_eq!(engine.stats().changed_code, 1);
    assert_eq!(engine.blocks.exhaust_compilation_budget(), 1);
    engine.restart();
    // The new timeline has only failed charges. Nothing can be reclaimed.
    assert_eq!(engine.blocks.exhaust_compilation_budget(), 0);
    let full = engine.blocks.exhaust_compilation_budget();
    miss(&mut machine, &mut engine, CYCLE);
    assert_eq!(engine.blocks.exhaust_compilation_budget(), full);
    assert_eq!(engine.stats().compilation_attempts, 0);
}

#[test]
fn alternating_aliases_cannot_hide_a_cold_resident() {
    let (mut hot, mut engine) = warm();
    // Retire work in two more copies of the position-independent loop.
    // The untouched one comes before the cold competitor in scan order.
    let mut install = |offset: usize| {
        let mut resident = copy(&hot);
        resident.ram.copy_within(0x420..0x460, 0x420 + offset);
        resident.cpu.pc = VirtualAddress(LOOP_PC.0 + offset as u64);
        let mut reference = copy(&resident);
        let request = budget(9 * 8192);
        let before = engine.stats();
        assert_eq!(
            resident.run_native(request, &mut engine),
            reference.run_integer_ir(request).run
        );
        assert_eq!(resident.state_digest(), reference.state_digest());
        assert_eq!(engine.stats().compiled_regions, before.compiled_regions + 1);
        assert!(engine.stats().retired > before.retired);
        (resident, reference)
    };
    let (mut cold, reference) = install(0x1000);
    let (mut untouched, mut control) = install(0x800);

    let mut other = copy(&hot);
    let mut stepped = copy(&hot);
    for _ in 0..2 {
        // The final denial in every cycle is at the hot block. Inspecting
        // only that index would prevent the other one from cooling.
        for _ in 0..CYCLE / 2 {
            other.cpu.pc = VirtualAddress(cold.cpu.pc.0 ^ 0x8004);
            miss(&mut other, &mut engine, 1);
            other.cpu.pc = ALIAS;
            miss(&mut other, &mut engine, 1);
        }
        execute(&mut hot, &mut engine, &mut stepped);
    }
    miss(&mut cold, &mut engine, 1);
    assert_eq!(cold.state_digest(), reference.state_digest());
    execute(&mut untouched, &mut engine, &mut control);
    assert_eq!(engine.blocks.exhaust_compilation_budget(), 2);
}
