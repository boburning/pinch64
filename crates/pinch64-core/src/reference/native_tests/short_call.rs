// SPDX-License-Identifier: GPL-3.0-or-later

use super::{
    DelaySlot, ExecutionExit, GuestTime, LOOP_PC, Machine, NativeCpu, PhysicalAddress, RunRequest,
    VirtualAddress, boot_payload_at, budget, copy,
};

const CALLER: VirtualAddress = VirtualAddress(0xffff_ffff_8000_0440);
const LINK: VirtualAddress = VirtualAddress(0xffff_ffff_8000_0450);
const CALL: DelaySlot = DelaySlot {
    branch_pc: VirtualAddress(0xffff_ffff_8000_0448),
    resume_pc: LOOP_PC,
};
const RETURN: DelaySlot = DelaySlot {
    branch_pc: VirtualAddress(0xffff_ffff_8000_0428),
    resume_pc: LINK,
};
const CONSUME: u32 = 0x252a_0001; // addiu t2, t1, 1

fn warm(first: u32) -> (Machine, NativeCpu) {
    let mut machine = boot_payload_at(
        &[
            0x3c02_8000, // lui v0, 0x8000
            0x8c40_2800, // lw zero, 0x2800(v0)
            0x1000_000d, // b caller
            0x2408_0001, // addiu t0, zero, 1
            0,
            0,
            0,
            0,
            first,       // callee at 0x420
            0x03e0_5825, // or t3, ra, zero
            0x03e0_0008, // jr ra
            0x258c_0001, // addiu t4, t4, 1
            0,
            0,
            0,
            0,
            0x1100_0007, // caller at 0x440: beq t0, zero, rare (false)
            0x03e0_6825, // or t5, ra, zero
            0x0c00_0108, // jal callee
            0x8c49_2800, // lw t1, 0x2800(v0)
            0x1000_fffb, // b caller
            0,
        ],
        VirtualAddress(0xffff_ffff_8000_0400),
    );
    for (offset, byte) in 41_u32.to_be_bytes().into_iter().enumerate() {
        machine
            .record_test_write(PhysicalAddress(0x2800 + offset as u32), byte)
            .unwrap();
    }
    assert_eq!(machine.run(budget(4)).retired, 4);
    let mut engine = NativeCpu::default();
    let count = 10 * 8192;
    assert_eq!(
        machine.run_native(budget(count), &mut engine).retired,
        count
    );
    assert_eq!(machine.cpu.pc, CALLER);
    machine.cpu.gpr[9..14].fill(0);
    machine.cpu.gpr[31] = 17;
    (machine, engine)
}

#[test]
fn short_call_respects_stops_below_the_caller_and_pays_the_load_delay() {
    let (hot, mut engine) = warm(CONSUME);
    let start = hot.cpu.time.ticks();
    let until = |ticks| RunRequest {
        event_at: Some(GuestTime::from_ticks(start + ticks)),
        ..budget(8)
    };
    let stop = |pc| RunRequest {
        stop_at: Some(pc),
        ..budget(8)
    };
    // One interlock between the call slot and first callee instruction.
    // The return pair alone costs two more ticks. A stop in the gap
    // between spans must not shorten the eight-word path.
    for (request, complete) in [
        (stop(RETURN.branch_pc), false),
        (until(9), false),
        (until(10), true),
        (stop(VirtualAddress(LOOP_PC.0 + 16)), true),
    ] {
        let mut machine = copy(&hot);
        machine.device_deadlines = machine.next_device_deadlines();
        let mut reference = copy(&machine);
        let count = if complete { 8 } else { 6 };
        let before = engine.stats();
        assert_eq!(
            machine.run_native_block(&request, 0, &mut engine),
            Some((count, complete.then_some(RETURN)))
        );
        assert_eq!(engine.stats().entries, before.entries + 1);
        assert_eq!(machine.cpu.time.ticks() - start, count + 1);
        assert_eq!(
            machine.cpu.pc,
            if complete { LINK } else { RETURN.branch_pc }
        );
        assert_eq!(
            &machine.cpu.gpr[9..14],
            &[41, 42, LINK.0, u64::from(complete), 17]
        );
        assert_eq!(machine.cpu.gpr[31], LINK.0);
        assert_eq!(reference.run(budget(count)).retired, count);
        assert_eq!(machine.state_digest(), reference.state_digest());
    }
}

#[test]
fn short_call_retries_its_slot_and_first_target_word_with_distinct_branch_state() {
    let (mut hot, mut engine) = warm(0x21aa_0001); // addi t2, t5, 1
    hot.cpu.gpr[31] = i32::MAX as u64;
    for cold in [true, false] {
        let mut machine = copy(&hot);
        if cold {
            machine.cpu.gpr[2] += 32;
        }
        machine.device_deadlines = machine.next_device_deadlines();
        let mut reference = copy(&machine);
        let count = if cold { 3 } else { 4 };
        let before = engine.stats();
        assert_eq!(
            machine.run_native_block(&budget(8), 0, &mut engine),
            Some((count, (!cold).then_some(CALL)))
        );
        assert_eq!(engine.stats().data_guard, before.data_guard + 1);
        assert_eq!(machine.cpu.gpr[31], LINK.0);
        assert_eq!(machine.cpu.gpr[13], i32::MAX as u64);
        assert_eq!(machine.cpu.delay_slot, cold.then_some(CALL));
        assert_eq!(reference.run_integer_ir(budget(count)).run.retired, count);
        assert_eq!(machine.state_digest(), reference.state_digest());

        // Either refusal must resume without the prior native engine.
        let mut restored = copy(&machine);
        let result = restored.run_native(budget(2), &mut NativeCpu::default());
        assert_eq!(result.retired, u64::from(cold));
        assert_eq!(result.exit, ExecutionExit::ArithmeticOverflowDelivered);
        let registers = restored.exception_registers().unwrap();
        assert_eq!(registers.epc, LOOP_PC);
        assert_eq!(registers.cause & 0x8000_007c, 0x30);
        assert_eq!(result, reference.run(budget(2)));
        assert_eq!(restored.state_digest(), reference.state_digest());
    }
}

#[test]
fn short_call_rechecks_both_spans_before_reusing_code() {
    for (address, replacement) in [
        (LOOP_PC, 0x252a_0002_u32), // addiu t2, t1, 2
        (CALLER, 0x1000_0007_u32),  // b rare
    ] {
        let (mut machine, mut engine) = warm(CONSUME);
        let physical = PhysicalAddress(address.0 as u32 & 0x1fff_ffff);
        let cache = machine.icache.as_mut().unwrap();
        let mut line = *cache.line_bytes(address, physical).unwrap();
        line[..4].copy_from_slice(&replacement.to_be_bytes());
        cache.fill(address, physical, line);
        let before = engine.stats();
        let digest = machine.state_digest();
        assert_eq!(machine.run_native_block(&budget(8), 0, &mut engine), None);
        assert_eq!(engine.stats().changed_code, before.changed_code + 1);
        assert_eq!(machine.state_digest(), digest);

        let mut reference = copy(&machine);
        let request = budget(if address == LOOP_PC { 8 } else { 2 });
        let report = machine.run_native(request, &mut engine);
        assert_eq!(report, reference.run(request));
        if address == LOOP_PC {
            assert_eq!(machine.cpu.gpr[10], 43);
            assert_eq!(machine.cpu.pc, LINK);
        } else {
            assert_eq!(machine.cpu.pc, VirtualAddress(CALLER.0 + 32));
            assert_eq!(machine.cpu.gpr[31], 17);
        }
        assert_eq!(machine.state_digest(), reference.state_digest());
    }
}

#[test]
fn short_call_to_its_own_head_stops_on_the_first_visit() {
    let mut machine = boot_payload_at(
        &[
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0x2529_0001, // addiu t1, t1, 1
            0x03e0_5025, // or t2, ra, zero
            0x0c00_0108, // jal 0x420
            0x03e0_5825, // or t3, ra, zero
        ],
        LOOP_PC,
    );
    let mut engine = NativeCpu::default();
    let count = 4 * 8192;
    assert_eq!(
        machine.run_native(budget(count), &mut engine).retired,
        count
    );
    machine.cpu.gpr[9..12].fill(0);
    machine.cpu.gpr[31] = 17;
    let mut reference = copy(&machine);
    let mut stopped = copy(&machine);
    stopped.device_deadlines = stopped.next_device_deadlines();
    // The same JAL is word 3 and word 7. Stopping on the later
    // occurrence would incorrectly allow the six-word prefix. The block
    // can cut before the followed call instead.
    let stop = RunRequest {
        stop_at: Some(VirtualAddress(LOOP_PC.0 + 8)),
        ..budget(8)
    };
    assert_eq!(
        stopped.run_native_block(&stop, 0, &mut engine),
        Some((2, None))
    );
    assert_eq!(stopped.cpu.pc, VirtualAddress(LOOP_PC.0 + 8));
    assert_eq!(&stopped.cpu.gpr[9..12], &[1, 17, 0]);
    assert_eq!(stopped.cpu.gpr[31], 17);
    let mut stepped = copy(&reference);
    let result = stepped.run(stop);
    assert_eq!(result.exit, ExecutionExit::ReachedPc);
    assert_eq!(result.retired, 2);
    assert_eq!(stopped.state_digest(), stepped.state_digest());

    let edge = DelaySlot {
        branch_pc: VirtualAddress(LOOP_PC.0 + 8),
        resume_pc: LOOP_PC,
    };
    assert_eq!(
        machine.run_native_block(&budget(8), 0, &mut engine),
        Some((8, Some(edge)))
    );
    let link = 0xffff_ffff_8000_0430;
    assert_eq!(&machine.cpu.gpr[9..12], &[2, link, link]);
    assert_eq!(machine.cpu.pc, LOOP_PC);
    assert_eq!(reference.run(budget(8)).retired, 8);
    assert_eq!(machine.state_digest(), reference.state_digest());
}
