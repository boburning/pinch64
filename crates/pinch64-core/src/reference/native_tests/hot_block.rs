// SPDX-License-Identifier: GPL-3.0-or-later

use super::{
    DelaySlot, GuestTime, LOOP_PC, Machine, NativeCpu, PhysicalAddress, RunRequest, VirtualAddress,
    boot_payload_at, budget, check_dirty_cache_bytes, copy,
};

const BASE: u32 = 0x2680;

fn boot() -> Machine {
    let payload = [
        0x3c02_8000, // lui v0, 0x8000
        0x3442_0000 | BASE,
        0x8c40_0000, // lw zero, 0(v0)
        0,
        0,
        0,
        0,
        0,
        0x8c48_0000, // lw t0, 0(v0)
        0x2508_0001, // addiu t0, t0, 1
        0x3109_000c, // andi t1, t0, 12
        0x0049_5021, // addu t2, v0, t1
        0xad48_0000, // sw t0, 0(t2)
        0x8c4b_0004, // lw t3, 4(v0)
        0x010b_6026, // xor t4, t0, t3
        0x1000_fff8, // b loop
        0,
    ];
    let mut machine = boot_payload_at(&payload, VirtualAddress(LOOP_PC.0 - 32));
    for (i, byte) in 0x8000_0003_u32.to_be_bytes().into_iter().enumerate() {
        machine
            .record_test_write(PhysicalAddress(BASE + i as u32), byte)
            .unwrap();
    }
    assert_eq!(machine.run(budget(8)).retired, 8);
    assert_eq!(machine.cpu.pc, LOOP_PC);
    machine
}

#[test]
fn native_hot_block_uses_a_loaded_index_and_observes_its_own_store() {
    let mut machine = boot();
    let mut oracle = copy(&machine);
    let mut engine = NativeCpu::default();
    let request = budget(9 * 8192);
    let native = machine.run_native(request, &mut engine);
    let stepped = oracle.run_integer_ir(request);
    assert_eq!(native.retired, 9 * 8192);
    assert_eq!(stepped.run, native);
    assert_eq!(machine.cpu.pc, LOOP_PC);
    assert_eq!(machine.cpu.gpr[8], 0xffff_ffff_8000_0004);
    assert_eq!(machine.cpu.gpr[10], 0xffff_ffff_8000_2684);
    assert_eq!(machine.cpu.gpr[11], 0xffff_ffff_8000_0004);
    assert_eq!(machine.cpu.gpr[12], 0);
    check_dirty_cache_bytes(&mut machine, BASE + 4, &[0x80, 0, 0, 4]);
    assert_eq!(machine.state_digest(), oracle.state_digest());
    let stats = engine.stats();
    assert!(stats.retired >= 7 && stats.writes > 0, "{stats:?}");
}

/// A request that ends too soon for a data-cache fill inside the block,
/// wherever the device deadlines happen to be.
fn without_fills(machine: &Machine, instructions: u64) -> RunRequest {
    RunRequest {
        event_at: Some(GuestTime::from_ticks(machine.cpu.time.ticks() + 64)),
        ..budget(instructions)
    }
}

pub(super) fn warm() -> (Machine, NativeCpu) {
    let mut machine = boot();
    let mut engine = NativeCpu::default();
    let run = machine.run_native(budget(9 * 8192), &mut engine);
    assert_eq!(run.retired, 9 * 8192);
    assert_eq!(machine.cpu.pc, LOOP_PC);
    assert!(engine.stats().retired > 0);
    (machine, engine)
}

#[test]
fn rejected_code_allows_new_plans_but_publication_failure_survives_restart() {
    use pinch64_native::{CompileError, block::CompiledBlock};

    let mut engine = NativeCpu::default();
    let rejected = engine
        .compilation
        .attempt(&mut engine.stats, || CompiledBlock::compile(&[]));
    assert!(rejected.is_none());
    assert_eq!(engine.publication_failure(), None);
    let mut machine = boot();
    let mut ordinary = copy(&machine);
    let request = budget(9 * 8192);
    assert_eq!(
        machine.run_native(request, &mut engine),
        ordinary.run(request)
    );
    assert!(engine.stats().retired > 0);

    // Model a host refusing a later publication, without changing process
    // permissions for other tests. The earlier entry must remain usable.
    let before = engine.stats();
    let refused = engine.compilation.attempt(&mut engine.stats, || {
        Err::<CompiledBlock, _>(CompileError::Publication("denied".into()))
    });
    assert!(refused.is_none());
    assert_eq!(
        engine.stats().compilation_attempts,
        before.compilation_attempts + 1
    );
    assert_eq!(engine.stats().compiled_regions, before.compiled_regions);
    assert_eq!(engine.publication_failure(), Some("denied"));
    engine.restart();
    assert_eq!(engine.publication_failure(), Some("denied"));
    assert!(!engine.fallback_only());
    // Cross the backedge once to reach a dispatch boundary in this
    // request, then retire the next nine instructions in retained code.
    assert_eq!(
        machine.run_native(budget(18), &mut engine),
        ordinary.run(budget(18))
    );
    assert_eq!(machine.state_digest(), ordinary.state_digest());
    assert_eq!(machine.cpu.gpr[8], 0xffff_ffff_8000_0004);
    assert_eq!(engine.stats().reused_retired, 9);
    engine.stop_compiling();
    assert_eq!(engine.publication_failure(), Some("denied"));
    assert_eq!(engine.stats().compilation_attempts, 0);
}

#[test]
fn stopped_compiler_skips_cold_dispatch_and_preserves_blocks_under_pressure() {
    let mut cold = NativeCpu::default();
    cold.stop_compiling();
    assert!(cold.fallback_only());
    let mut machine = boot();
    let mut ordinary = copy(&machine);
    let request = budget(9 * 8192);
    assert_eq!(
        machine.run_native(request, &mut cold),
        ordinary.run(request)
    );
    assert_eq!(machine.state_digest(), ordinary.state_digest());
    assert_eq!(cold.stats().reference_retired, 9 * 8192);
    assert_eq!(cold.stats().compilation_attempts, 0);
    assert_eq!(cold.stats().entries, 0);

    let (mut machine, mut prepared) = warm();
    prepared.stop_compiling();
    prepared.restart();
    assert!(!prepared.fallback_only());
    assert_eq!(prepared.blocks.exhaust_compilation_budget(), 1);
    let mut pressure = copy(&machine);
    pressure.cpu.pc = VirtualAddress(LOOP_PC.0 + 0x1000);
    // An ordinary full cache would reclaim the block after this many misses.
    for _ in 0..=u16::MAX {
        assert_eq!(
            pressure.run_native_block(&budget(9), 0, &mut prepared),
            None
        );
    }
    assert_eq!(
        machine.run_native_block(&budget(9), 0, &mut prepared),
        Some((
            9,
            Some(DelaySlot {
                branch_pc: VirtualAddress(LOOP_PC.0 + 7 * 4),
                resume_pc: LOOP_PC,
            })
        ))
    );
    assert_eq!(machine.observe_cpu().delay_slot, None);
    assert_eq!(machine.cpu.pc, LOOP_PC);
    assert_eq!(prepared.stats().reused_retired, 9);
    assert_eq!(prepared.stats().compilation_attempts, 0);
}

#[test]
fn stopped_compiler_reuses_a_guarded_block_across_restart_but_never_replaces_it() {
    let (_, mut engine) = warm();
    assert!(engine.stats().compilation_attempts > 0);
    engine.stop_compiling();
    engine.restart();
    let request = budget(9 * 8192);
    let mut machine = boot();
    let mut reference = copy(&machine);
    assert_eq!(
        machine.run_native(request, &mut engine),
        reference.run_integer_ir(request).run
    );
    assert_eq!(machine.state_digest(), reference.state_digest());
    let reused = engine.stats();
    assert!(reused.reused_retired > 0);
    assert_eq!(reused.reused_retired, reused.retired);
    assert_eq!(reused.compilation_attempts, 0);
    check_dirty_cache_bytes(&mut machine, BASE + 4, &[0x80, 0, 0, 4]);

    // Exceed normal warmup again with +5 instead of +1 at the same PC.
    // The new sum selects BASE+8 and must never execute in the old block.
    let mut changed = boot();
    changed.ram[0x424..0x428].copy_from_slice(&0x2508_0005_u32.to_be_bytes());
    let mut reference = copy(&changed);
    assert_eq!(
        changed.run_native(request, &mut engine),
        reference.run_integer_ir(request).run
    );
    let end = engine.stats();
    assert_eq!(end.changed_code, reused.changed_code + 1);
    assert_eq!(end.entries, reused.entries);
    assert_eq!(end.reference_retired - reused.reference_retired, 9 * 8192);
    assert_eq!(end.compilation_attempts, 0);
    assert_eq!(end.compiled_bytes, 0);
    check_dirty_cache_bytes(&mut changed, BASE + 8, &[0x80, 0, 0, 8]);
    assert_eq!(changed.state_digest(), reference.state_digest());
}

#[test]
fn native_restart_reuses_a_productive_block_with_fresh_memory_and_counters() {
    let (_, mut engine) = warm();
    engine.restart();
    let stats = engine.stats();
    assert_eq!(stats.entries, 0);
    assert_eq!(stats.retired, 0);
    assert_eq!(stats.reference_retired, 0);
    assert_eq!(stats.compiled_regions, 0);
    assert_eq!(stats.compiled_bytes, 0);
    assert_eq!(stats.compilation_ns, 0);
    assert_eq!(stats.reused_blocks, 0);
    assert_eq!(stats.reused_retired, 0);

    // Fetch the loop into a different machine. BASE still contains
    // 0x80000003. Start at the next word instead and watch the live data.
    let mut machine = boot();
    assert_eq!(machine.run(budget(9)).retired, 9);
    machine.cpu.gpr[2] += 4;
    let mut reference = copy(&machine);
    // The first request pays the outstanding fetch wait and can enter
    // immediately. The next starts without a pending stall and steps
    // one pass before the backedge makes the entry eligible again.
    assert!(machine.cpu_stall.unwrap().pending >= 2);
    for (reused, stepped) in [(27, 0), (45, 9)] {
        let request = budget(27);
        let report = machine.run_native(request, &mut engine);
        assert_eq!(report.retired, 27);
        assert_eq!(report, reference.run_integer_ir(request).run);
        assert_eq!(machine.state_digest(), reference.state_digest());
        let stats = engine.stats();
        assert_eq!(stats.reused_blocks, 1);
        assert_eq!(stats.reused_retired, reused);
        assert_eq!(stats.retired, reused);
        assert_eq!(stats.reference_retired, stepped);
        assert_eq!(stats.compiled_regions, 0);
    }
    assert_eq!(machine.cpu.gpr[8], 0xffff_ffff_8000_0005);
    check_dirty_cache_bytes(&mut machine, BASE + 8, &[0x80, 0, 0, 5]);
}

#[test]
fn native_restart_checks_the_new_instruction_view_before_reusing_code() {
    let (_, mut engine) = warm();
    engine.restart();
    let mut machine = boot();
    // Same PC, different ADDIU. The old executable must never add one.
    machine.ram[0x424..0x428].copy_from_slice(&0x2508_0005_u32.to_be_bytes());
    assert_eq!(machine.run(budget(9)).retired, 9);
    let mut reference = copy(&machine);
    let request = budget(27);
    assert_eq!(
        machine.run_native(request, &mut engine),
        reference.run_integer_ir(request).run
    );
    assert_eq!(engine.stats().changed_code, 1);
    assert_eq!(engine.stats().entries, 0);
    assert_eq!(engine.stats().reused_blocks, 0);
    assert_eq!(engine.stats().reused_retired, 0);
    assert_eq!(machine.cpu.gpr[8], 0xffff_ffff_8000_0008);
    assert_eq!(machine.state_digest(), reference.state_digest());
}

#[test]
fn native_restart_respects_restored_cached_code_and_an_owed_delay_slot() {
    let (mut machine, mut engine) = warm();
    let mut earlier = boot();
    // Fetch ADDIU +5, then put +1 back in RDRAM without invalidating
    // the instruction line. Only the checkpoint's I-cache has +5.
    earlier.ram[0x424..0x428].copy_from_slice(&0x2508_0005_u32.to_be_bytes());
    assert_eq!(earlier.run(budget(8)).retired, 8);
    assert_eq!(earlier.cpu.pc, VirtualAddress(LOOP_PC.0 + 32));
    earlier.ram[0x424..0x428].copy_from_slice(&0x2508_0001_u32.to_be_bytes());
    let state = crate::Snapshot::from_bytes(&earlier.snapshot_bytes(), &machine).unwrap();
    machine.restore_owned(state);
    engine.restart();

    // Complete the slot and three more iterations. The cached sum is
    // 0x80000003 + 5, so the indexed store must target BASE + 8.
    let request = budget(1 + 3 * 9);
    let run = machine.run_native(request, &mut engine);
    assert_eq!(run.retired, 28);
    assert_eq!(run, earlier.run(request));
    assert_eq!(machine.state_digest(), earlier.state_digest());
    assert_eq!(machine.cpu.gpr[8], 0xffff_ffff_8000_0008);
    check_dirty_cache_bytes(&mut machine, BASE + 8, &[0x80, 0, 0, 8]);
    assert_eq!(engine.stats().changed_code, 1);
    assert_eq!(engine.stats().reused_retired, 0);
}

#[test]
fn native_restart_drops_a_retained_block_that_never_retired_work() {
    let (mut machine, mut engine) = warm();
    engine.restart();
    machine.cpu.gpr[2] += 32;
    let digest = machine.state_digest();
    let request = without_fills(&machine, 9);
    assert_eq!(machine.run_native_block(&request, 0, &mut engine), None);
    assert_eq!(engine.stats().zero_retirement_entries, 1);
    assert_eq!(engine.stats().reused_blocks, 0);
    assert_eq!(engine.stats().reused_retired, 0);
    assert_eq!(machine.state_digest(), digest);
    machine.cpu.gpr[2] -= 32;
    engine.restart();
    let mut reference = copy(&machine);
    assert_eq!(machine.run_native_block(&budget(9), 0, &mut engine), None);
    assert_eq!(engine.stats().entries, 0);
    let request = budget(18);
    assert_eq!(
        machine.run_native(request, &mut engine),
        reference.run(request)
    );
    assert_eq!(machine.state_digest(), reference.state_digest());
    assert_eq!(engine.stats().reused_blocks, 0);
}

#[test]
fn native_restart_does_not_grant_a_second_chance_for_earlier_work() {
    let (mut machine, mut engine) = warm();
    engine.blocks.exhaust_compilation_budget();
    engine.restart();
    // Only the one retained block counts against this timeline's budget.
    assert_eq!(engine.blocks.exhaust_compilation_budget(), 1);
    let mut pressure = copy(&machine);
    pressure.cpu.pc = VirtualAddress(LOOP_PC.0 + 0x1000);
    for _ in 0..=u16::MAX {
        assert!(
            pressure
                .run_native_block(&budget(9), 0, &mut engine)
                .is_none()
        );
    }
    // One sweep can evict this block even though the previous timeline
    // ended on a productive hit. Re-entry must now earn ordinary warmup.
    assert_eq!(machine.run_native_block(&budget(9), 0, &mut engine), None);
    assert_eq!(engine.stats().entries, 0);
    assert_eq!(engine.stats().reused_blocks, 0);
    engine.restart();
    assert_eq!(engine.blocks.exhaust_compilation_budget(), 0);
}

#[test]
fn native_hot_block_leaves_a_cold_read_and_the_last_store_wait_to_stepping() {
    let (mut machine, mut engine) = warm();
    // The first read and write now alias in the last word of this line.
    // The next read is a valid cached address but its line is absent.
    machine.cpu.gpr[2] += 12;
    let mut reference = copy(&machine);
    let before = engine.stats();
    let ticks = machine.cpu.time.ticks();
    let request = without_fills(&machine, 7);
    assert_eq!(
        machine.run_native_block(&request, 0, &mut engine),
        Some((5, None))
    );
    assert_eq!(machine.cpu.time.ticks() - ticks, 6);
    assert_eq!(machine.cpu_stall.unwrap().pending, 1);
    assert_eq!(machine.cpu.pc, VirtualAddress(LOOP_PC.0 + 20));
    assert_eq!(machine.cpu.gpr[8], 1);
    check_dirty_cache_bytes(&mut machine, BASE + 12, &[0, 0, 0, 1]);
    assert_eq!(reference.run(budget(5)).retired, 5);
    assert_eq!(machine.state_digest(), reference.state_digest());
    assert_eq!(engine.stats().retired - before.retired, 5);
    assert_eq!(engine.stats().reads - before.reads, 1);
    assert_eq!(engine.stats().writes - before.writes, 1);
    let request = budget(4);
    assert_eq!(
        machine.run_native(request, &mut engine),
        reference.run(request)
    );
    assert_eq!(machine.state_digest(), reference.state_digest());
}

#[test]
fn native_hot_block_stops_before_a_watched_store() {
    let (mut machine, mut engine) = warm();
    // Start the new request at the preceding branch so an ordinary tick
    // has recomputed device deadlines before entry.
    assert_eq!(machine.run(budget(7)).retired, 7);
    machine.cop0.as_mut().unwrap().watch_lo = BASE | 1;
    let mut reference = copy(&machine);
    let before = engine.stats();
    let request = budget(9);
    let report = machine.run_native(request, &mut engine);
    assert_eq!(report.retired, 6);
    assert_eq!(
        report.exit,
        super::ExecutionExit::WatchpointDelivered {
            address: VirtualAddress(0xffff_ffff_8000_2684),
            access: super::Access::Store,
        }
    );
    assert_eq!(report, reference.run(request));
    assert_eq!(engine.stats().retired - before.retired, 4);
    assert_eq!(engine.stats().writes, before.writes);
    assert_eq!(machine.state_digest(), reference.state_digest());
}

#[test]
fn native_hot_block_preserves_the_first_miss_and_respects_instruction_visibility() {
    let (mut machine, mut engine) = warm();
    // IPL3 can put a VI line inside the three passes below. Cross
    // a nearby line first, keeping the same PC and resident lines.
    // Five nine-word passes with three interlocks each take 60 ticks.
    if machine.vi.as_ref().unwrap().next_line_tick() <= machine.cpu.time.ticks() + 60 {
        assert_eq!(machine.run(budget(45)).retired, 45);
        assert_eq!(machine.cpu.pc, LOOP_PC);
    }
    let prior = engine.stats();
    let original = machine.cpu.gpr[2];
    for address in [
        original + 1,
        original + 32,
        0xffff_ffff_a000_2680,
        0x8000_2680,
    ] {
        machine.cpu.gpr[2] = address;
        let digest = machine.state_digest();
        let request = without_fills(&machine, 30);
        assert_eq!(machine.run_native_block(&request, 0, &mut engine), None);
        assert_eq!(machine.state_digest(), digest);
    }
    assert_eq!(
        engine.stats().zero_retirement_entries - prior.zero_retirement_entries,
        4
    );
    machine.cpu.gpr[2] = original;
    let physical = PhysicalAddress(0x420);
    let mut line = *machine
        .icache
        .as_ref()
        .unwrap()
        .line_bytes(LOOP_PC, physical)
        .unwrap();
    // RAM can differ from the active instruction view. After replacement
    // the prepared block is stale even with identical entry and length.
    machine.ram[0x424..0x428].copy_from_slice(&0x2508_0005_u32.to_be_bytes());
    let mut reference = copy(&machine);
    // The cached unconditional branch completes three nine-word passes.
    // Each still adds one to the original word and stores at BASE + 4.
    let slot = super::DelaySlot {
        branch_pc: VirtualAddress(LOOP_PC.0 + 28),
        resume_pc: LOOP_PC,
    };
    assert_eq!(
        machine.run_native_block(&budget(30), 0, &mut engine),
        Some((27, Some(slot)))
    );
    assert_eq!(machine.cpu.gpr[8], 0xffff_ffff_8000_0004);
    assert_eq!(reference.run(budget(27)).retired, 27);
    assert_eq!(reference.state_digest(), machine.state_digest());
    // A tighter budget still exposes the prefix before the branch.
    assert_eq!(
        machine.run_native_block(&budget(7), 0, &mut engine),
        Some((7, None))
    );
    assert_eq!(reference.run(budget(7)).retired, 7);
    assert_eq!(reference.state_digest(), machine.state_digest());
    assert_eq!(machine.run(budget(2)).retired, 2);
    machine
        .icache
        .as_mut()
        .unwrap()
        .hit_invalidate(LOOP_PC, physical);
    let digest = machine.state_digest();
    assert_eq!(machine.run_native_block(&budget(30), 0, &mut engine), None);
    assert_eq!(machine.state_digest(), digest);
    line[4..8].copy_from_slice(&0x2508_0005_u32.to_be_bytes());
    machine
        .icache
        .as_mut()
        .unwrap()
        .fill(LOOP_PC, physical, line);
    let digest = machine.state_digest();
    assert_eq!(machine.run_native_block(&budget(30), 0, &mut engine), None);
    assert_eq!(machine.state_digest(), digest);
    assert_eq!(engine.stats().changed_code, prior.changed_code + 1);
    assert_eq!(machine.run_native(budget(2), &mut engine).retired, 2);
    assert_eq!(machine.cpu.gpr[8], 0xffff_ffff_8000_0008);
}

#[test]
fn native_hot_block_respects_a_budget_an_event_and_a_stop_inside_the_block() {
    let (mut machine, mut engine) = warm();
    assert_eq!(machine.run(budget(7)).retired, 7);
    let start = machine.cpu.time.ticks();
    for request in [
        budget(6),
        super::RunRequest {
            event_at: Some(super::GuestTime::from_ticks(start + 8)),
            ..budget(20)
        },
        super::RunRequest {
            stop_at: Some(VirtualAddress(LOOP_PC.0 + 16)),
            ..budget(20)
        },
    ] {
        let mut native = copy(&machine);
        let mut reference = copy(&machine);
        let before = engine.stats();
        let report = native.run_native(request, &mut engine);
        assert_eq!(report, reference.run(request));
        assert_eq!(native.state_digest(), reference.state_digest());
        assert_eq!(engine.stats().entries, before.entries);
    }
}
#[test]
fn native_hot_block_preserves_signed_unsigned_and_discarded_loads() {
    let payload = [
        0x3c02_8000, // lui v0, 0x8000
        0x3442_0000 | (BASE + 8),
        0x8c40_0000, // lw zero, 0(v0)
        0,
        0,
        0,
        0,
        0,
        0x8048_fff8, // lb t0, -8(v0)
        0x9049_fff9, // lbu t1, -7(v0)
        0x844a_fffa, // lh t2, -6(v0)
        0x944b_fffa, // lhu t3, -6(v0)
        0x8c4c_fff8, // lw t4, -8(v0)
        0x9c4d_fff8, // lwu t5, -8(v0)
        0xa049_0000, // sb t1, 0(v0)
        0xa44a_0002, // sh t2, 2(v0)
        0xac4d_0004, // sw t5, 4(v0)
        0x8c40_0004, // lw zero, 4(v0)
        0x8c4e_0000, // lw t6, 0(v0)
        0x15c0_fff4, // bne t6, zero, loop
        0,
    ];
    let mut machine = boot_payload_at(&payload, VirtualAddress(LOOP_PC.0 - 32));
    for (i, byte) in [0x80, 0xfe, 0x81, 0x23].into_iter().enumerate() {
        machine
            .record_test_write(PhysicalAddress(BASE + i as u32), byte)
            .unwrap();
    }
    let mut engine = NativeCpu::default();
    let request = budget(8 + 13 * 8192);
    let mut reference = copy(&machine);
    assert_eq!(
        machine.run_native(request, &mut engine),
        reference.run(request)
    );
    assert_eq!(machine.state_digest(), reference.state_digest());
    assert_eq!(machine.cpu.pc, LOOP_PC);
    let start = machine.cpu.time.ticks();
    let before = engine.stats();
    assert_eq!(
        machine.run_native_block(&budget(11), 0, &mut engine),
        Some((11, None))
    );
    // Three consecutive stores each leave the data port busy. The branch
    // still owes a separate clock for its just-loaded operand.
    assert_eq!(machine.cpu.time.ticks() - start, 14);
    assert_eq!(machine.cpu_stall.unwrap().pending, 1);
    assert_eq!(machine.cpu.gpr[0], 0);
    assert_eq!(
        &machine.cpu.gpr[8..15],
        &[
            0xffff_ffff_ffff_ff80,
            0xfe,
            0xffff_ffff_ffff_8123,
            0x8123,
            0xffff_ffff_80fe_8123,
            0x80fe_8123,
            0xffff_ffff_fe00_8123,
        ]
    );
    check_dirty_cache_bytes(
        &mut machine,
        BASE + 8,
        &[0xfe, 0, 0x81, 0x23, 0x80, 0xfe, 0x81, 0x23],
    );
    let after = engine.stats();
    assert_eq!(after.byte_reads - before.byte_reads, 2);
    assert_eq!(after.halfword_reads - before.halfword_reads, 2);
    assert_eq!(after.reads - before.reads, 4);
    assert_eq!(after.byte_writes - before.byte_writes, 1);
    assert_eq!(after.halfword_writes - before.halfword_writes, 1);
    assert_eq!(after.writes - before.writes, 1);
    assert_eq!(reference.run(budget(11)).retired, 11);
    assert_eq!(machine.state_digest(), reference.state_digest());
}

#[test]
fn native_hot_block_reserves_internal_waits_before_a_timer_interrupt() {
    let (mut machine, mut engine) = warm();
    let now = machine.cpu.time.ticks();
    let cop0 = machine.cop0.as_mut().unwrap();
    cop0.status = 0x8001; // IE and IM7
    cop0.cause &= !0x8000;
    cop0.count_origin = now;
    cop0.count_offset = 0;
    cop0.compare = 5;

    // Seven instructions plus LW -> ADDIU, SW -> LW and LW -> XOR.
    // The final retirement would land exactly on Compare.
    let mut reference = copy(&machine);
    let digest = machine.state_digest();
    assert_eq!(machine.run_native_block(&budget(20), 0, &mut engine), None);
    assert_eq!(machine.state_digest(), digest);
    let mut later = copy(&machine);
    let report = machine.run_native(budget(20), &mut engine);
    assert_eq!(report.retired, 7);
    assert_eq!(report.exit, super::ExecutionExit::InterruptDelivered);
    assert_eq!(report, reference.run(budget(20)));
    assert_eq!(machine.state_digest(), reference.state_digest());

    // With the same code and data but one more Count increment available,
    // publish all ten clocks, ahead of the next timer service.
    later.cop0.as_mut().unwrap().compare = 6;
    later.device_deadlines = later.next_device_deadlines();
    let mut reference = copy(&later);
    assert_eq!(
        later.run_native_block(&budget(20), 0, &mut engine),
        Some((7, None))
    );
    assert_eq!(later.cpu.time.ticks(), now + 10);
    assert_eq!(reference.run(budget(7)).retired, 7);
    assert_eq!(later.state_digest(), reference.state_digest());
}

#[test]
fn native_hot_block_refuses_active_dma_even_when_interrupts_are_masked() {
    let (mut machine, mut engine) = warm();
    machine.cop0.as_mut().unwrap().status &= !1;
    let rsp = machine.rsp.as_mut().unwrap();
    assert!(rsp.write_reg(PhysicalAddress(0x0404_0000), 0));
    assert!(rsp.write_reg(PhysicalAddress(0x0404_0004), 0x3000));
    assert!(rsp.write_reg(PhysicalAddress(0x0404_0008), 0xff));
    assert!(rsp.dma_active());
    let refusals = engine.stats().observation_boundary;
    let digest = machine.state_digest();
    assert_eq!(machine.run_native_block(&budget(20), 0, &mut engine), None);
    assert_eq!(engine.stats().observation_boundary, refusals + 1);
    assert_eq!(machine.state_digest(), digest);
    let mut reference = copy(&machine);
    let before = engine.stats().entries;
    assert_eq!(
        machine.run_native(budget(20), &mut engine),
        reference.run(budget(20))
    );
    assert_eq!(machine.state_digest(), reference.state_digest());
    assert_eq!(engine.stats().entries, before);
}

fn boot_divide() -> Machine {
    // The branch returns to DIVU, which the loop compiler and straight-line
    // decoder both decline. Only the 36 clocks following DIVU identify the
    // six register writes as a recurring entry point.
    let payload = [
        0x2404_002b, // addiu a0, zero, 43
        0x2405_0005, // addiu a1, zero, 5
        0x2408_0000, // addiu t0, zero, 0
        0,
        0,
        0,
        0,
        0,
        0x0085_001b, // divu a0, a1
        0x2508_0001, // addiu t0, t0, 1
        0x2509_0002, // addiu t1, t0, 2
        0x252a_0003, // addiu t2, t1, 3
        0x254b_0004, // addiu t3, t2, 4
        0x256c_0005, // addiu t4, t3, 5
        0x258d_0006, // addiu t5, t4, 6
        0x1000_fff8, // b loop
        0,
    ];
    let mut machine = boot_payload_at(&payload, VirtualAddress(LOOP_PC.0 - 32));
    assert_eq!(machine.run(budget(8)).retired, 8);
    machine
}

#[test]
fn native_hot_block_after_a_divide_can_run_with_no_room_for_new_code() {
    let mut machine = boot_divide();
    let mut reference = copy(&machine);
    let mut cold = copy(&machine);
    let mut engine = NativeCpu::default();
    let mut full = NativeCpu::default();
    full.blocks.exhaust_compilation_budget();

    let request = budget(9 * 8192);
    let expected = reference.run(request);
    assert_eq!(machine.run_native(request, &mut engine), expected);
    assert_eq!(cold.run_native(request, &mut full), expected);
    assert_eq!(expected.retired, 9 * 8192);
    assert_eq!([machine.hi_lo.hi, machine.hi_lo.lo], [3, 8]);
    assert_eq!(machine.cpu.gpr[8], 8192);
    assert_eq!(machine.cpu.gpr[13], 8192 + 20);
    assert_eq!(machine.state_digest(), reference.state_digest());
    assert_eq!(cold.state_digest(), reference.state_digest());
    assert_eq!(full.stats().retired, 0);
    assert_eq!(full.stats().reference_retired, expected.retired);

    let before = engine.stats();
    assert!(before.retired >= 6, "{before:?}");
    engine.blocks.exhaust_compilation_budget();
    let now = machine.cpu.time.ticks();
    let request = budget(9 * 16);
    assert_eq!(
        machine.run_native(request, &mut engine),
        reference.run(request)
    );
    assert!(engine.stats().retired > before.retired);
    assert_eq!(machine.cpu.time.ticks() - now, 16 * (9 + 36));
    assert_eq!(machine.state_digest(), reference.state_digest());
}

#[test]
fn native_hot_block_resumes_after_an_event_inside_a_divide() {
    let mut machine = boot_divide();
    let mut engine = NativeCpu::default();
    assert_eq!(
        machine.run_native(budget(9 * 8192), &mut engine).retired,
        9 * 8192
    );
    assert!(engine.stats().retired >= 6);
    let mut reference = copy(&machine);
    let start = machine.cpu.time.ticks();
    // One retirement and 17 of the 36 wait clocks. The six writes
    // following the divide cannot start in this request.
    let at = super::GuestTime::from_ticks(start + 18);
    let event = super::RunRequest {
        event_at: Some(at),
        ..budget(9)
    };
    let before = engine.stats();
    let report = machine.run_native(event, &mut engine);
    assert_eq!(
        report,
        super::RunReport {
            exit: super::ExecutionExit::EventDue { at },
            retired: 1,
        }
    );
    assert_eq!(report, reference.run(event));
    assert_eq!(machine.cpu_stall.unwrap().pending, 19);
    assert_eq!(machine.cpu.pc, VirtualAddress(LOOP_PC.0 + 4));
    assert_eq!(engine.stats().retired, before.retired);
    assert_eq!(machine.state_digest(), reference.state_digest());

    // A restored machine also has the wait debt. No host hint is
    // carried from the first request into this one.
    let mut restored = copy(&machine);
    let expected = reference.run(budget(6));
    assert_eq!(restored.run_native(budget(6), &mut engine), expected);
    assert_eq!(restored.cpu.time.ticks(), start + 43);
    assert_eq!(restored.cpu.gpr[8], 8193);
    assert_eq!(restored.cpu.gpr[13], 8213);
    assert_eq!(restored.state_digest(), reference.state_digest());
    assert_eq!(engine.stats().retired - before.retired, 6);
}

#[test]
fn native_hot_block_follows_the_working_set_when_compilation_fills() {
    let mut machine = boot_payload_at(
        &[
            0x3c0a_8020, // lui t2, 0x8020
            0xad40_0000, // zero four bins
            0xad40_0004,
            0xad40_0008,
            0xad40_000c,
            0x2408_2000, // addiu t0, zero, 8192
            0x240b_0000, // addiu t3, zero, 0
            0x240e_0000, // addiu t6, zero, 0
            0x310c_000c, // andi t4, t0, 12
            0x018a_6021, // addu t4, t4, t2
            0x8d8d_0000, // lw t5, 0(t4)
            0x25ad_0001, // addiu t5, t5, 1
            0xad8d_0000, // sw t5, 0(t4)
            0x2508_ffff, // addiu t0, t0, -1
            0x1500_fff9, // bne t0, zero, fill
            0x256b_0001, // addiu t3, t3, 1
            0x3c08_0004, // lui t0, 4
            0x310c_000c, // andi t4, t0, 12
            0x018a_6021, // addu t4, t4, t2
            0x8d8d_0000, // lw t5, 0(t4)
            0x01cd_7021, // addu t6, t6, t5
            0x2508_ffff, // addiu t0, t0, -1
            0x1500_fffa, // bne t0, zero, sum
            0,
        ],
        VirtualAddress(LOOP_PC.0 - 32),
    );
    let mut reference = copy(&machine);
    let mut engine = NativeCpu::default();
    let fill = budget(8 + 8192 * 8);
    assert_eq!(machine.run_native(fill, &mut engine), reference.run(fill));
    assert_eq!(machine.cpu.pc, VirtualAddress(LOOP_PC.0 + 32));
    assert_eq!(machine.cpu.gpr[11], 8192);
    assert_eq!(machine.state_digest(), reference.state_digest());
    let before = engine.stats();
    assert!(before.retired > 0);
    engine.blocks.exhaust_compilation_budget();

    // The only reusable capacity is the now-cold fill loop. Every bin
    // contains 2,048. A different loop reads them 262,144 times.
    let sum = budget(1 + 262144 * 7);
    assert_eq!(machine.run_native(sum, &mut engine), reference.run(sum));
    assert_eq!(machine.cpu.pc, VirtualAddress(LOOP_PC.0 + 64));
    assert_eq!(machine.cpu.gpr[14], 0x2000_0000);
    assert_eq!(machine.state_digest(), reference.state_digest());
    assert!(engine.stats().retired > before.retired);
}

#[test]
fn native_hot_block_earns_a_second_chance_only_by_retiring_work() {
    let (mut machine, mut engine) = warm();
    engine.blocks.exhaust_compilation_budget();
    let mut pressure = copy(&machine);
    pressure.cpu.pc = VirtualAddress(LOOP_PC.0 + 0x1000);
    let mut sweep = |engine: &mut NativeCpu| {
        // A full counter cycle of misses at another PC.
        for _ in 0..=u16::MAX {
            assert!(pressure.run_native_block(&budget(9), 0, engine).is_none());
        }
    };

    let before = engine.stats();
    let mut reference = copy(&machine);
    sweep(&mut engine);
    // Stop before the branch. Return to the entry by stepping the
    // branch and its slot, so only the seven-word prefix earns credit.
    assert_eq!(
        machine.run_native_block(&budget(7), 0, &mut engine),
        Some((7, None))
    );
    assert_eq!(reference.run(budget(7)).retired, 7);
    assert_eq!(machine.state_digest(), reference.state_digest());
    assert_eq!(machine.run(budget(2)), reference.run(budget(2)));
    assert_eq!(machine.cpu.pc, LOOP_PC);
    let live = engine.stats();
    assert_eq!(live.retired - before.retired, 7);
    assert_eq!(live.compiled_regions, before.compiled_regions);

    // The next pass reaches generated code, but refuses the very first
    // load. It cannot keep this block resident for another sweep.
    sweep(&mut engine);
    machine.cpu.gpr[2] += 32;
    let request = without_fills(&machine, 9);
    assert!(machine.run_native_block(&request, 0, &mut engine).is_none());
    assert_eq!(
        engine.stats().zero_retirement_entries,
        live.zero_retirement_entries + 1
    );
    sweep(&mut engine);
    machine.cpu.gpr[2] -= 32;
    assert!(
        machine
            .run_native_block(&budget(9), 0, &mut engine)
            .is_none()
    );
    assert_eq!(engine.stats().entries, live.entries + 1);
    assert_eq!(machine.state_digest(), reference.state_digest());
}

#[test]
fn native_hot_block_never_promotes_a_prefix_to_a_full_instruction_check() {
    let (mut machine, mut engine) = warm();
    let last = VirtualAddress(LOOP_PC.0 + 32);
    let mut line = [0; 32];
    line[..4].copy_from_slice(&0x2409_0007_u32.to_be_bytes()); // addiu t1, zero, 7
    let cache = machine.icache.as_mut().unwrap();
    cache.fill(last, PhysicalAddress(0x440), line);
    // Another site may already have validated its words in this view.
    cache.view().unwrap();
    let before = engine.stats();
    let mut short = copy(&machine);
    short.device_deadlines = short.next_device_deadlines();
    let mut control = copy(&short);
    assert_eq!(
        short.run_native_block(&budget(7), 0, &mut engine),
        Some((7, None))
    );
    assert_eq!(control.run_integer_ir(budget(7)).run.retired, 7);
    assert_eq!(short.state_digest(), control.state_digest());
    assert_eq!(engine.stats().changed_code, before.changed_code);

    // The shortened call could not see the modified slot on the next line.
    let digest = machine.state_digest();
    assert_eq!(machine.run_native_block(&budget(9), 0, &mut engine), None);
    assert_eq!(machine.state_digest(), digest);
    assert_eq!(engine.stats().changed_code, before.changed_code + 1);
    assert_eq!(machine.run_native(budget(9), &mut engine).retired, 9);
    assert_eq!(machine.cpu.gpr[9], 7);
}
