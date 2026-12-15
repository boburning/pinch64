// SPDX-License-Identifier: GPL-3.0-or-later

use super::{
    BRANCH_PC, DelaySlot, ExecutionExit, LOOP_PC, Machine, NativeCpu, PhysicalAddress, SLOT_PC,
    VirtualAddress, boot_payload, budget, copy,
};

fn warm(body: &[u32]) -> (Machine, NativeCpu) {
    let mut program = vec![0; 8];
    program.extend_from_slice(body);
    let mut machine = boot_payload(&program);
    machine.cop0.as_mut().unwrap().status = 0;
    machine.cpu.gpr[8..16].fill(0);
    machine.cpu.gpr[14] = 8196;
    // A safe word and i32::MAX in the same cache line.
    machine.cpu.gpr[2] = 0xffff_ffff_8000_2800;
    for (offset, byte) in 0x0000_0000_7fff_ffff_u64
        .to_be_bytes()
        .into_iter()
        .enumerate()
    {
        machine
            .record_test_write(PhysicalAddress(0x2800 + offset as u32), byte)
            .unwrap();
    }
    let mut engine = NativeCpu::default();
    let n = body.len() as u64 * 8192;
    assert_eq!(machine.run_native(budget(n), &mut engine).retired, n);
    assert_eq!(machine.cpu.pc, LOOP_PC);
    (machine, engine)
}

fn overflow(machine: &Machine, reference: &mut Machine, epc: VirtualAddress, bd: bool) {
    // Retry from a snapshot without any compiled host code. Cause.Ov is
    // exception code 12. The fault does not retire or change a GPR.
    let mut restored = copy(machine);
    let report = restored.run_native(budget(1), &mut NativeCpu::default());
    assert_eq!(report.exit, ExecutionExit::ArithmeticOverflowDelivered);
    assert_eq!(report.retired, 0);
    let registers = restored.exception_registers().unwrap();
    assert_eq!(registers.epc, epc);
    assert_eq!(registers.cause & 0x8000_007c, (u32::from(bd) << 31) | 0x30);
    assert_eq!(restored.cpu.gpr, machine.cpu.gpr);
    assert_eq!(report, reference.run(budget(1)));
    assert_eq!(restored.state_digest(), reference.state_digest());
}

#[test]
fn native_checked_arithmetic_uses_live_widths_and_can_exit_on_the_first_step() {
    let (mut machine, mut engine) = warm(&[
        0x2108_ffff, // addi t0, t0, -1
        0x0128_4820, // add t1, t1, t0
        0x0128_5022, // sub t2, t1, t0
        0x616b_fffe, // daddi t3, t3, -2
        0x0168_602c, // dadd t4, t3, t0
        0x018b_682e, // dsub t5, t4, t3
        0x15c0_fff9, // bne t6, zero, loop
        0x25ce_ffff, // addiu t6, t6, -1
    ]);
    // Ignore the upper halves for word arithmetic, even at the signed limit.
    machine.cpu.gpr[8] = 0xdead_beef_8000_0001;
    machine.cpu.gpr[9] = 0x1234_5678_0000_0005;
    machine.cpu.gpr[11] = 0x2_0000_0002;
    let mut reference = copy(&machine);
    let before = engine.stats();
    assert_eq!(
        machine.run_native_block(&budget(8), 0, &mut engine),
        Some((
            8,
            Some(DelaySlot {
                branch_pc: VirtualAddress(LOOP_PC.0 + 24),
                resume_pc: LOOP_PC,
            })
        ))
    );
    let min = 0xffff_ffff_8000_0000;
    assert_eq!(
        machine.cpu.gpr[8..14],
        [min, min + 5, 5, 0x2_0000_0000, 0x1_8000_0000, min]
    );
    assert_eq!(reference.run(budget(8)).retired, 8);
    assert_eq!(machine.state_digest(), reference.state_digest());

    // The very next ADDI would subtract one from the minimum word.
    assert_eq!(machine.run_native_block(&budget(8), 0, &mut engine), None);
    assert_eq!(engine.stats().entries - before.entries, 2);
    assert_eq!(engine.stats().retired - before.retired, 8);
    assert_eq!(machine.state_digest(), reference.state_digest());
    overflow(&machine, &mut reference, LOOP_PC, false);
}

#[test]
fn native_checked_arithmetic_preserves_a_pending_load_before_overflow() {
    let (mut machine, mut engine) = warm(&[
        0x8c48_0000, // lw t0, 0(v0)
        0x2108_0001, // addi t0, t0, 1
        0x2529_0001, // addiu t1, t1, 1
        0x0128_5021, // addu t2, t1, t0
        0x15c0_fffb, // bne t6, zero, loop
        0x25ce_ffff, // addiu t6, t6, -1
    ]);
    machine.cpu.gpr[2] += 4;
    let mut reference = copy(&machine);
    let start = machine.cpu.time.ticks();
    assert_eq!(
        machine.run_native_block(&budget(6), 0, &mut engine),
        Some((1, None))
    );
    assert_eq!(machine.cpu.time.ticks(), start + 1);
    assert_eq!(machine.cpu_stall.unwrap().pending, 1);
    assert_eq!(machine.cpu.gpr[8], 0x7fff_ffff);
    assert_eq!(reference.run(budget(1)).retired, 1);
    assert_eq!(machine.state_digest(), reference.state_digest());
    overflow(
        &machine,
        &mut reference,
        VirtualAddress(LOOP_PC.0 + 4),
        false,
    );
}

#[test]
fn native_checked_arithmetic_keeps_prior_passes_and_the_faulting_slot() {
    let (hot, mut engine) = warm(&[
        0x25ce_ffff, // addiu t6, t6, -1
        0x2529_0001, // addiu t1, t1, 1
        0x654a_ffff, // daddiu t2, t2, -1
        0x012a_6021, // addu t4, t1, t2
        0x15c0_fffb, // bne t6, zero, loop
        0x616b_0001, // daddi t3, t3, 1
    ]);
    for (count, resume_pc) in [(4, LOOP_PC), (3, VirtualAddress(SLOT_PC.0 + 4))] {
        let mut machine = copy(&hot);
        machine.device_deadlines = machine.next_device_deadlines();
        machine.cpu.gpr[14] = count;
        machine.cpu.gpr[11] = 0x7fff_ffff_ffff_fffd;
        let mut reference = copy(&machine);
        let before = engine.stats();
        let start = machine.cpu.time.ticks();
        // Two complete passes. On the third the branch has retired but
        // the overflowing DADDI must still execute as its delay slot.
        assert_eq!(
            machine.run_native_block(&budget(48), 0, &mut engine),
            Some((17, None))
        );
        assert_eq!(engine.stats().iterations - before.iterations, 2);
        assert_eq!(machine.cpu.time.ticks(), start + 17);
        assert_eq!(machine.cpu.gpr[11], 0x7fff_ffff_ffff_ffff);
        assert_eq!(machine.cpu.gpr[14], count - 3);
        assert_eq!(machine.cpu.pc, SLOT_PC);
        assert_eq!(
            machine.cpu.delay_slot,
            Some(DelaySlot {
                branch_pc: BRANCH_PC,
                resume_pc
            })
        );
        assert_eq!(reference.run(budget(17)).retired, 17);
        assert_eq!(machine.state_digest(), reference.state_digest());
        overflow(&machine, &mut reference, BRANCH_PC, true);
    }
}

#[test]
fn native_checked_arithmetic_checks_even_a_discarded_result_unless_annulled() {
    let (hot, mut engine) = warm(&[
        0x25ce_ffff, // addiu t6, t6, -1
        0x2529_0001, // addiu t1, t1, 1
        0x654a_ffff, // daddiu t2, t2, -1
        0x012a_6021, // addu t4, t1, t2
        0x55c0_fffb, // bnel t6, zero, loop
        0x000b_002e, // dsub zero, zero, t3
    ]);
    for taken in [true, false] {
        let mut machine = copy(&hot);
        machine.device_deadlines = machine.next_device_deadlines();
        machine.cpu.gpr[14] = if taken { 2 } else { 1 };
        machine.cpu.gpr[11] = 1 << 63;
        let mut reference = copy(&machine);
        assert_eq!(
            machine.run_native_block(&budget(6), 0, &mut engine),
            Some((5, None))
        );
        assert_eq!(reference.run(budget(5)).retired, 5);
        assert_eq!(machine.state_digest(), reference.state_digest());
        if taken {
            assert_eq!(machine.cpu.pc, SLOT_PC);
            overflow(&machine, &mut reference, BRANCH_PC, true);
        } else {
            assert_eq!(machine.cpu.pc, VirtualAddress(SLOT_PC.0 + 4));
            assert_eq!(machine.cpu.delay_slot, None);
            assert_eq!(machine.cpu_stall.unwrap().pending, 1);
        }
    }
}
