// SPDX-License-Identifier: GPL-3.0-or-later

use super::{
    DelaySlot, GuestTime, LOOP_PC, Machine, NativeCpu, RunRequest, VirtualAddress, boot_payload,
    budget, copy, finish_backedge_wait,
};

const LOOP: [u32; 7] = [
    0x4008_4800, // mfc0 t0, Count
    0x0100_4023, // subu t0, t0, zero
    0x4009_6000, // mfc0 t1, Status
    0x0120_5021, // addu t2, t1, zero
    0x25ef_ffff, // addiu t7, t7, -1
    0x15e0_fffa, // bne t7, zero, loop
    0,
];

fn warm(words: [u32; 7]) -> (Machine, NativeCpu) {
    let mut payload = vec![0; 8];
    payload.extend(words);
    let mut machine = boot_payload(&payload);
    machine.cpu.gpr[15] = 8195;
    machine.cop0.as_mut().unwrap().status = 1 << 29; // CU1
    assert!(!machine.cop1.write_fcsr(0));
    let mut engine = NativeCpu::default();
    let n = 7 * 8192;
    assert_eq!(machine.run_native(budget(n), &mut engine).retired, n);
    assert_eq!(machine.cpu.pc, LOOP_PC);
    assert_eq!(machine.cpu.gpr[15], 3);
    (machine, engine)
}

#[test]
fn hot_block_resamples_count_and_status_and_pays_both_dependencies() {
    let (mut machine, mut engine) = warm(LOOP);
    let start = machine.cpu.time.ticks();
    let cop0 = machine.cop0.as_mut().unwrap();
    cop0.count_origin = start - 1;
    cop0.count_offset = 0x7fff_fffc;
    cop0.compare = 0x9000_0000;
    let mut reference = copy(&machine);
    let before = engine.stats();
    // Seven instructions plus two interlocks. At phase one, the next
    // issue is five Count increments later, crossing the sign bit.
    for (status, count) in [
        (0x8000_0000, 0x7fff_fffc),
        (0x2000_0000, 0xffff_ffff_8000_0001),
    ] {
        machine.cop0.as_mut().unwrap().status = status;
        reference.cop0.as_mut().unwrap().status = status;
        let now = machine.cpu.time.ticks();
        let end = GuestTime::from_ticks(now + 7);
        let tight = RunRequest {
            event_at: Some(end),
            ..budget(21)
        };
        // Even the five-word prefix would reach the event.
        assert_eq!(machine.run_native_block(&tight, 0, &mut engine), None);
        assert_eq!(machine.state_digest(), reference.state_digest());
        let edge = DelaySlot {
            branch_pc: VirtualAddress(LOOP_PC.0 + 20),
            resume_pc: LOOP_PC,
        };
        assert_eq!(
            machine.run_native_block(&budget(7), 0, &mut engine),
            Some((7, Some(edge)))
        );
        assert_eq!(reference.run_integer_ir(budget(7)).run.retired, 7);
        assert_eq!(machine.cpu.time.ticks(), now + 9);
        assert_eq!(machine.cpu.gpr[8], count);
        assert_eq!(machine.cpu.gpr[9], status as i32 as i64 as u64);
        assert_eq!(machine.cpu.gpr[10], machine.cpu.gpr[9]);
        assert_eq!(machine.state_digest(), reference.state_digest());
    }
    let after = engine.stats();
    assert_eq!(after.retired - before.retired, 14);
    assert_eq!(after.reads, before.reads);
    assert_eq!(after.compiled_regions, before.compiled_regions);
}

#[test]
fn repeated_passes_sample_their_own_tick_and_stop_before_compare() {
    let (mut machine, mut engine) = warm(LOOP);
    let now = machine.cpu.time.ticks();
    let cop0 = machine.cop0.as_mut().unwrap();
    cop0.count_origin = now - 1;
    cop0.count_offset = 0xffff_fffd;
    cop0.compare = 7; // ten increments, nineteen ticks away
    let mut reference = copy(&machine);
    let before = engine.stats();
    // The next increment after two full passes would trigger Compare.
    assert_eq!(
        machine
            .run_native_block(&budget(21), 0, &mut engine)
            .unwrap()
            .0,
        14
    );
    assert_eq!(machine.cpu.gpr[8], 2);
    assert_eq!(machine.cpu.time.ticks(), now + 18);
    assert_eq!(machine.cpu.gpr[15], 1);
    assert_eq!(engine.stats().entries - before.entries, 1);
    assert_eq!(reference.run_integer_ir(budget(14)).run.retired, 14);
    assert_eq!(machine.state_digest(), reference.state_digest());
    assert_eq!(machine.run_native(budget(7), &mut engine).retired, 7);
    assert_eq!(reference.run_integer_ir(budget(7)).run.retired, 7);
    assert_eq!(machine.state_digest(), reference.state_digest());
}

#[test]
fn count_with_variable_cop1_clocks_reenters_at_the_actual_time() {
    let mut words = LOOP;
    words[2] = 0x4604_1182; // mul.s f6, f2, f4
    words[3] = 0;
    let (mut machine, mut engine) = warm(words);
    let now = machine.cpu.time.ticks();
    let cop0 = machine.cop0.as_mut().unwrap();
    cop0.count_origin = now;
    cop0.count_offset = 123;
    cop0.compare = 500;
    machine.cop1.write_word(4, false, 0x4020_0000); // 2.5
    // The multiply costs four extra ticks for 1.5, one for 2.0.
    for (operand, ticks, sample) in [(0x3fc0_0000, 12, 123), (0x4000_0000, 21, 129)] {
        machine.cop1.write_word(2, false, operand);
        let mut reference = copy(&machine);
        assert_eq!(
            machine
                .run_native_block(&budget(21), 0, &mut engine)
                .unwrap()
                .0,
            7
        );
        assert_eq!(machine.cpu.time.ticks(), now + ticks);
        assert_eq!(machine.cpu.gpr[8], sample);
        assert_eq!(reference.run_integer_ir(budget(7)).run.retired, 7);
        assert_eq!(machine.state_digest(), reference.state_digest());
    }
}

#[test]
fn a_surviving_count_destination_keeps_the_ordinary_two_samples_across_restore() {
    let mut words = LOOP;
    words[1] = 0x0100_5823; // subu t3, t0, zero
    let (mut machine, mut engine) = warm(words);
    let now = machine.cpu.time.ticks();
    let cop0 = machine.cop0.as_mut().unwrap();
    cop0.count_origin = now - 1;
    cop0.count_offset = 0x7fff_ffff;
    cop0.compare = 0x9000_0000;
    let mut reference = copy(&machine);
    assert_eq!(machine.run_native_block(&budget(21), 0, &mut engine), None);
    assert_eq!(machine.run_native(budget(1), &mut engine).retired, 1);
    assert_eq!(machine.cpu.gpr[8], 0x7fff_ffff);
    assert_eq!(machine.cpu_stall.unwrap().count_writeback, Some(8));
    let mut restored = copy(&machine);
    assert_eq!(restored.run_native(budget(1), &mut engine).retired, 1);
    assert_eq!(restored.cpu.gpr[11], 0x7fff_ffff);
    assert_eq!(restored.cpu.gpr[8], 0xffff_ffff_8000_0000);
    assert_eq!(restored.cpu.time.ticks(), now + 3);
    assert_eq!(reference.run_integer_ir(budget(2)).run.retired, 2);
    assert_eq!(restored.state_digest(), reference.state_digest());
}

#[test]
fn unsupported_transfers_do_not_become_ordinary_word_reads() {
    for (index, instruction) in [
        (0, 0x4080_6000), // mtc0 zero, Status
        (0, 0x4028_6000), // dmfc0 t0, Status
        (0, 0x4008_6800), // mfc0 t0, Cause
        (2, 0x4009_4800), // mfc0 t1, Count after an interlock
    ] {
        let mut words = LOOP;
        words[index] = instruction;
        let (mut machine, mut engine) = warm(words);
        let before = machine.state_digest();
        assert_eq!(machine.run_native_block(&budget(21), 0, &mut engine), None);
        assert_eq!(machine.state_digest(), before);
    }
}

#[test]
fn status_in_a_taken_slot_interlocks_with_the_resume_instruction() {
    let mut words = LOOP;
    words[..4].copy_from_slice(&[0x312a_00ff, 0, 0, 0]); // andi t2, t1, 255
    words[6] = 0x4009_6000; // mfc0 t1, Status
    let (mut machine, mut engine) = warm(words);
    finish_backedge_wait(&mut machine, 1);
    machine.cop0.as_mut().unwrap().status = 0x8000_0000;
    let mut reference = copy(&machine);
    assert_eq!(
        machine
            .run_native_block(&budget(7), 0, &mut engine)
            .unwrap()
            .0,
        7
    );
    assert_eq!(machine.cpu.gpr[9], 0xffff_ffff_8000_0000);
    assert_eq!(machine.cpu.pc, LOOP_PC);
    assert_eq!(machine.cpu_stall.unwrap().pending, 1);
    assert_eq!(reference.run_integer_ir(budget(7)).run.retired, 7);
    assert_eq!(machine.state_digest(), reference.state_digest());

    finish_backedge_wait(&mut machine, 1);
    finish_backedge_wait(&mut reference, 1);
    machine.cop0.as_mut().unwrap().status = 0x8000_0001;
    reference.cop0.as_mut().unwrap().status = 0x8000_0001;
    let before = engine.stats();
    let start = machine.cpu.time.ticks();
    let (count, slot) = machine
        .run_native_block(&budget(21), 0, &mut engine)
        .unwrap();
    assert_eq!(count, 14);
    assert_eq!(slot.unwrap().resume_pc, VirtualAddress(LOOP_PC.0 + 28));
    assert_eq!(engine.stats().entries - before.entries, 1);
    assert_eq!(machine.cpu.time.ticks(), start + 15);
    assert_eq!(machine.cpu.gpr[9], 0xffff_ffff_8000_0001);
    assert_eq!(machine.cpu.gpr[10], 1);
    assert_eq!(machine.cpu_stall.unwrap().pending, 0);
    assert_eq!(reference.run_integer_ir(budget(14)).run.retired, 14);
    assert_eq!(machine.state_digest(), reference.state_digest());
}

#[test]
fn repeated_count_samples_include_the_prior_multiply_slot_wait() {
    let mut words = LOOP;
    words[6] = 0x0108_0019; // multu t0, t0
    let (mut warm, mut engine) = warm(words);
    finish_backedge_wait(&mut warm, 4);
    for now in [warm.cpu.time.ticks(), u64::MAX - 36] {
        let mut machine = copy(&warm);
        // Isolate the clock limit from the cartridge's next VI line.
        machine.vi = None;
        machine.cpu.time = GuestTime::from_ticks(now);
        machine.device_deadlines = machine.next_device_deadlines();
        let cop0 = machine.cop0.as_mut().unwrap();
        cop0.count_origin = now;
        cop0.count_offset = 100;
        cop0.compare = 500;
        let mut control = copy(&machine);
        let before = engine.stats();
        // Seven issues, two read interlocks and a four-clock multiply.
        // Count samples 100, 106 and 113 at offsets 0, 13 and 26.
        let (count, slot) = machine
            .run_native_block(&budget(21), 0, &mut engine)
            .unwrap();
        assert_eq!(count, 21);
        assert_eq!(slot.unwrap().resume_pc, VirtualAddress(LOOP_PC.0 + 28));
        assert_eq!(machine.cpu.gpr[8], 113);
        assert_eq!(machine.hi_lo.lo, 113 * 113);
        assert_eq!(machine.cpu.time.ticks(), now + 35);
        assert_eq!(machine.cpu_stall.unwrap().pending, 4);
        assert_eq!(engine.stats().entries - before.entries, 1);
        assert_eq!(engine.stats().iterations - before.iterations, 3);
        assert_eq!(control.run_integer_ir(budget(count)).run.retired, count);
        assert_eq!(machine.state_digest(), control.state_digest());
    }
}
