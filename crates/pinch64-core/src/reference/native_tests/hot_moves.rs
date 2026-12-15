// SPDX-License-Identifier: GPL-3.0-or-later

use super::{
    DelaySlot, ExecutionExit, LOOP_PC, Machine, NativeCpu, VirtualAddress, boot_payload, budget,
    copy,
};

const CU1: u32 = 1 << 29;
const FR: u32 = 1 << 26;

fn warm(words: &[u32]) -> (Machine, NativeCpu) {
    let mut code = vec![0; 8];
    code.extend_from_slice(words);
    let mut machine = boot_payload(&code);
    machine.cop0.as_mut().unwrap().status = CU1 | FR;
    machine.cpu.gpr[8..15].fill(0);
    machine.cpu.gpr[15] = 8195;
    assert!(!machine.cop1.write_fcsr(0));
    let mut engine = NativeCpu::default();
    let n = words.len() as u64 * 8192;
    assert_eq!(machine.run_native(budget(n), &mut engine).retired, n);
    assert_eq!(machine.cpu.pc, LOOP_PC);
    assert_eq!(machine.cpu.gpr[15], 3);
    (machine, engine)
}

#[test]
fn native_hot_moves_follow_live_register_pairing_and_control_bits() {
    let (hot, mut engine) = warm(&[
        0x44a8_1000, // dmtc1 t0, f2
        0x4489_1800, // mtc1 t1, f3
        0x440a_1800, // mfc1 t2, f3
        0x442b_1000, // dmfc1 t3, f2
        0x44cc_f800, // ctc1 t4, FCSR
        0x444d_f800, // cfc1 t5, FCSR
        0x444e_0000, // cfc1 t6, FCR0
        0x4400_1000, // mfc1 zero, f2
        0x25ef_ffff, // addiu t7, t7, -1
        0x15e0_fff6, // bne t7, zero, loop
        0x448a_2800, // mtc1 t2, f5
    ]);
    for mode in [CU1 | FR, CU1, FR] {
        let mut machine = copy(&hot);
        machine.device_deadlines = machine.next_device_deadlines();
        machine.cop0.as_mut().unwrap().status = mode;
        machine
            .cop1
            .write_doubleword(3, true, 0x2222_3333_4444_5555);
        machine.cpu.gpr[8] = 0x1357_9bdf_2468_ace0;
        machine.cpu.gpr[9] = 0x4321_4321_89ab_cdef;
        machine.cpu.gpr[12] = 0xfc80_0003; // condition, round down and reserved bits
        let mut reference = copy(&machine);
        let start = machine.cpu.time.ticks();
        let before = engine.stats();
        let progress = machine.run_native_block(&budget(33), 0, &mut engine);
        if mode & CU1 == 0 {
            assert_eq!(progress, None);
            assert_eq!(engine.stats().entries, before.entries);
            assert_eq!(machine.state_digest(), reference.state_digest());
            assert_eq!(
                machine.run_native(budget(1), &mut engine),
                reference.run(budget(1))
            );
            assert_eq!(machine.state_digest(), reference.state_digest());
            continue;
        }
        assert_eq!(
            progress,
            Some((
                11,
                Some(DelaySlot {
                    branch_pc: VirtualAddress(LOOP_PC.0 + 36),
                    resume_pc: LOOP_PC,
                })
            ))
        );
        assert_eq!(engine.stats().entries - before.entries, 1);
        assert_eq!(machine.cpu.time.ticks(), start + 11);
        assert_eq!(machine.cpu.gpr[0], 0);
        assert_eq!(machine.cpu.gpr[10], 0xffff_ffff_89ab_cdef);
        assert_eq!(machine.cpu.gpr[13..15], [0x80_0003, 0xa00]);
        if mode & FR != 0 {
            assert_eq!(machine.cpu.gpr[11], 0x1357_9bdf_2468_ace0);
            assert_eq!(machine.cop1.read_doubleword(3, true), 0x2222_3333_89ab_cdef);
            assert_eq!(machine.cop1.read_word(5, true), 0x89ab_cdef);
        } else {
            assert_eq!(machine.cpu.gpr[11], 0x89ab_cdef_2468_ace0);
            assert_eq!(machine.cop1.read_doubleword(3, true), 0x2222_3333_4444_5555);
            assert_eq!(machine.cop1.read_word(5, false), 0x89ab_cdef);
        }
        assert_eq!(reference.run(budget(11)).retired, 11);
        assert_eq!(machine.state_digest(), reference.state_digest());
    }
}

#[test]
fn native_hot_moves_return_before_a_faulting_control_write_in_or_out_of_a_slot() {
    for slot in [false, true] {
        let (mut machine, mut engine) = if slot {
            warm(&[
                0x440a_0800, // mfc1 t2, f1
                0x444d_0000, // cfc1 t5, FCR0
                0x240b_0007, // addiu t3, zero, 7
                0x25ef_ffff, // addiu t7, t7, -1
                0x15e0_fffb, // bne t7, zero, loop
                0x44cc_f800, // ctc1 t4, FCSR
            ])
        } else {
            warm(&[
                0x444d_0000, // cfc1 t5, FCR0
                0x240b_0007, // addiu t3, zero, 7
                0x44cc_f800, // ctc1 t4, FCSR
                0x440a_0800, // mfc1 t2, f1
                0x25ef_ffff, // addiu t7, t7, -1
                0x15e0_fffa, // bne t7, zero, loop
                0,
            ])
        };
        machine.cpu.gpr[11] = 0;
        machine.cpu.gpr[12] = 0x2_0000; // unimplemented operation cause
        assert!(!machine.cop1.write_fcsr(0x1004));
        let count = if slot { 5 } else { 2 };
        let mut reference = copy(&machine);
        let start = machine.cpu.time.ticks();
        assert_eq!(
            machine.run_native_block(&budget(14), 0, &mut engine),
            Some((count, None))
        );
        assert_eq!(machine.cpu.time.ticks(), start + count);
        assert_eq!(machine.cpu.gpr[11], 7);
        assert_eq!(machine.cop1.fcsr(), 0x1004);
        assert_eq!(machine.cpu.pc, VirtualAddress(LOOP_PC.0 + 4 * count));
        assert_eq!(machine.cpu.delay_slot.is_some(), slot);
        assert_eq!(reference.run(budget(count)).retired, count);
        assert_eq!(machine.state_digest(), reference.state_digest());
        let mut restored = copy(&machine);
        let trap = restored.run_native(budget(1), &mut engine);
        assert_eq!(trap.retired, 0);
        assert_eq!(trap.exit, ExecutionExit::FloatingPointExceptionDelivered);
        assert_eq!(restored.cop1.fcsr(), 0x2_0000);
        let ex = restored.exception_registers().unwrap();
        assert_eq!(
            ex.epc,
            VirtualAddress(LOOP_PC.0 + if slot { 16 } else { 8 })
        );
        // Only the non-slot control write observes the following MFC1 for CE.
        assert_eq!(
            ex.cause & 0xb000_007c,
            if slot { 0x8000_003c } else { 0x1000_003c }
        );
        assert_eq!(trap, reference.run(budget(1)));
        assert_eq!(restored.state_digest(), reference.state_digest());
    }
}

fn conversions() -> (Machine, NativeCpu) {
    warm(&[
        0x4488_0000, // mtc1 t0, f0
        0x4680_00a0, // cvt.s.w f2, f0
        0x4600_110d, // trunc.w.s f4, f2
        0x4409_2000, // mfc1 t1, f4
        0x0149_5021, // addu t2, t2, t1
        0x2508_0001, // addiu t0, t0, 1
        0x25ef_ffff, // addiu t7, t7, -1
        0x15e0_fff8, // bne t7, zero, loop
        0,
    ])
}

#[test]
fn native_hot_moves_interleave_short_and_long_conversions_on_one_backedge() {
    let (mut machine, mut engine) = conversions();
    machine.cpu.gpr[8] = u64::MAX;
    machine.cpu.gpr[10] = 420;
    let mut reference = copy(&machine);
    let start = machine.cpu.time.ticks();
    let before = engine.stats();
    // -1, 0 and +1. Each pass pays four clocks for TRUNC plus one
    // dependency, and CVT takes four extra clocks except one for zero.
    assert_eq!(
        machine.run_native_block(&budget(27), 0, &mut engine),
        Some((
            27,
            Some(DelaySlot {
                branch_pc: VirtualAddress(LOOP_PC.0 + 28),
                resume_pc: VirtualAddress(LOOP_PC.0 + 36),
            })
        ))
    );
    assert_eq!(engine.stats().entries - before.entries, 1);
    assert_eq!(engine.stats().iterations - before.iterations, 3);
    assert_eq!(machine.cpu.time.ticks(), start + 51);
    assert_eq!(machine.cpu.gpr[8..11], [2, 1, 420]);
    assert_eq!(machine.cop1.read_word(2, true), 0x3f80_0000);
    assert_eq!(machine.cop1.read_word(4, true), 1);
    assert_eq!(machine.cop1.fcsr(), 0);
    assert_eq!(reference.run(budget(27)).retired, 27);
    assert_eq!(machine.state_digest(), reference.state_digest());
}

#[test]
fn native_hot_moves_preserve_the_prefix_on_an_inexact_conversion() {
    let (mut machine, mut engine) = conversions();
    machine.cpu.gpr[8] = 16_777_217; // adjacent binary32 values are two apart here
    machine
        .cop1
        .write_doubleword(2, true, 0x7654_3210_89ab_cdef);
    assert!(!machine.cop1.write_fcsr(0x80)); // enable Inexact
    let mut reference = copy(&machine);
    let start = machine.cpu.time.ticks();
    assert_eq!(
        machine.run_native_block(&budget(27), 0, &mut engine),
        Some((1, None))
    );
    assert_eq!(machine.cpu.time.ticks(), start + 1);
    assert_eq!(machine.cpu.pc, VirtualAddress(LOOP_PC.0 + 4));
    assert_eq!(machine.cop1.read_word(0, true), 16_777_217);
    assert_eq!(machine.cop1.read_doubleword(2, true), 0x7654_3210_89ab_cdef);
    assert_eq!(machine.cop1.fcsr(), 0x80);
    assert_eq!(reference.run(budget(1)).retired, 1);
    assert_eq!(machine.state_digest(), reference.state_digest());
    let mut restored = copy(&machine);
    let trap = restored.run_native(budget(1), &mut engine);
    assert_eq!(trap.exit, ExecutionExit::FloatingPointExceptionDelivered);
    assert_eq!(
        restored.cop1.read_doubleword(2, true),
        0x7654_3210_89ab_cdef
    );
    assert_eq!(restored.cop1.fcsr(), 0x1080);
    assert_eq!(
        restored.exception_registers().unwrap().epc,
        VirtualAddress(LOOP_PC.0 + 4)
    );
    assert_eq!(trap, reference.run(budget(1)));
    assert_eq!(restored.state_digest(), reference.state_digest());
}

#[test]
fn native_hot_moves_bound_a_root_and_its_unary_consumers_at_an_event() {
    let (mut machine, mut engine) = warm(&[
        0x44a8_1000, // dmtc1 t0, f2
        0x4620_1105, // abs.d f4, f2
        0x4620_2184, // sqrt.d f6, f4
        0x4620_3220, // cvt.s.d f8, f6
        0x4600_4287, // neg.s f10, f8
        0x4600_5306, // mov.s f12, f10
        0x4409_6000, // mfc1 t1, f12
        0x25ef_ffff, // addiu t7, t7, -1
        0x15e0_fff7, // bne t7, zero, loop
        0x442a_3000, // dmfc1 t2, f6
    ]);
    machine.cpu.gpr[8] = (-9.0_f64).to_bits();
    let mut reference = copy(&machine);
    let start = machine.cpu.time.ticks();
    let before = engine.stats();
    let at = super::GuestTime::from_ticks(start + 7);
    let request = super::RunRequest {
        event_at: Some(at),
        ..budget(30)
    };
    assert_eq!(machine.run_native_block(&request, 0, &mut engine), None);
    assert_eq!(engine.stats().entries, before.entries);
    assert_eq!(machine.state_digest(), reference.state_digest());

    // Four clocks of the root wait elapse before the event. The slot
    // reads the raw double, while the earlier GPR read sign extends -3f.
    let mut interrupted = copy(&machine);
    let result = interrupted.run_native(request, &mut engine);
    assert_eq!(result.exit, ExecutionExit::EventDue { at });
    assert_eq!(result.retired, 3);
    assert_eq!(interrupted.cpu_stall.unwrap().pending, 54);
    assert_eq!(interrupted.cpu_stall.unwrap().cop1_result, Some(6));
    assert_eq!(interrupted.cop1.read_doubleword(6, true), 3.0_f64.to_bits());
    let mut continued = copy(&interrupted);
    assert_eq!(continued.run_native(budget(7), &mut engine).retired, 7);

    assert_eq!(
        machine.run_native_block(&budget(30), 0, &mut engine),
        Some((
            10,
            Some(DelaySlot {
                branch_pc: VirtualAddress(LOOP_PC.0 + 32),
                resume_pc: LOOP_PC,
            })
        ))
    );
    // 10 issued, 57 extra for SQRT, 1 for narrowing and 4 dependencies.
    assert_eq!(machine.cpu.time.ticks(), start + 72);
    assert_eq!(machine.cpu.gpr[9], 0xffff_ffff_c040_0000);
    assert_eq!(machine.cpu.gpr[10], 3.0_f64.to_bits());
    assert_eq!(machine.cop1.fcsr(), 0);
    assert_eq!(reference.run(budget(10)).retired, 10);
    assert_eq!(machine.state_digest(), reference.state_digest());
    assert_eq!(continued.state_digest(), reference.state_digest());
}

#[test]
fn native_hot_moves_keep_the_conversion_wait_on_a_later_taken_exit() {
    let (mut machine, mut engine) = warm(&[
        0x4488_0000, // mtc1 t0, f0
        0x1520_0002, // bne t1, zero, truncate
        0x4680_00a0, // cvt.s.w f2, f0
        0x256b_0001, // addiu t3, t3, 1
        0x4600_110d, // truncate: trunc.w.s f4, f2
        0x440a_2000, // mfc1 t2, f4
        0x25ef_ffff, // addiu t7, t7, -1
        0x15e0_fff8, // bne t7, zero, loop
        0x01c0_4821, // addu t1, t6, zero
    ]);
    machine.cpu.gpr[8] = 37;
    machine.cpu.gpr[11] = 0;
    machine.cpu.gpr[14] = 1; // take the forward exit only on the second pass
    let mut reference = copy(&machine);
    let start = machine.cpu.time.ticks();
    let entries = engine.stats().entries;

    assert_eq!(
        machine.run_native_block(&budget(27), 0, &mut engine),
        Some((
            12,
            Some(DelaySlot {
                branch_pc: VirtualAddress(LOOP_PC.0 + 4),
                resume_pc: VirtualAddress(LOOP_PC.0 + 16),
            })
        ))
    );
    assert_eq!(engine.stats().entries, entries + 1);
    // One complete pass pays both four-clock waits without a dependency.
    assert_eq!(machine.cpu.time.ticks(), start + 20);
    assert_eq!(machine.cpu.gpr[9..12], [1, 37, 1]);
    assert_eq!(machine.cpu_stall.unwrap().pending, 4);
    assert_eq!(machine.cpu_stall.unwrap().cop1_result, Some(2));
    assert_eq!(reference.run(budget(12)).retired, 12);
    assert_eq!(machine.state_digest(), reference.state_digest());

    // At the taken target TRUNC consumes the slot result immediately.
    let mut restored = copy(&machine);
    assert_eq!(
        restored.run_native(budget(1), &mut engine),
        reference.run(budget(1))
    );
    assert_eq!(restored.cpu.time.ticks(), start + 25);
    assert_eq!(restored.cpu_stall.unwrap().pending, 5);
    assert_eq!(restored.cpu_stall.unwrap().cop1_result, Some(4));
    assert_eq!(restored.state_digest(), reference.state_digest());
}
