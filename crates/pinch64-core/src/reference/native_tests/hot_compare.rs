// SPDX-License-Identifier: GPL-3.0-or-later

use super::{
    DelaySlot, ExecutionExit, LOOP_PC, Machine, NativeCpu, RunReport, VirtualAddress, boot_payload,
    budget, copy,
};

const CU1: u32 = 1 << 29;
const FR: u32 = 1 << 26;
const CONDITION: u32 = 1 << 23;

fn warm(words: &[u32]) -> (Machine, NativeCpu) {
    let mut code = vec![0; 8];
    code.extend_from_slice(words);
    let mut machine = boot_payload(&code);
    machine.cop0.as_mut().unwrap().status = CU1 | FR;
    machine.cpu.gpr[15] = 8195;
    assert!(!machine.cop1.write_fcsr(0));
    let mut engine = NativeCpu::default();
    let count = words.len() as u64 * 8192;
    assert_eq!(
        machine.run_native(budget(count), &mut engine).retired,
        count
    );
    assert_eq!(machine.cpu.pc, LOOP_PC);
    (machine, engine)
}

#[test]
fn native_hot_compare_uses_live_fr_and_refuses_odd_doubles_in_paired_mode() {
    const ODD_DOUBLE: u32 = 0x4626_2832; // c.eq.d f5, f6
    let (hot, mut engine) = warm(&[
        0x4603_1832, // c.eq.s f3, f3
        0x4448_f800, // cfc1 t0, FCSR
        0x4628_3034, // c.olt.d f6, f8
        0x4449_f800, // cfc1 t1, FCSR
        ODD_DOUBLE,
        0x444a_f800, // cfc1 t2, FCSR
        0x25ef_ffff, // addiu t7, t7, -1
        0x15e0_fff8, // bne t7, zero, loop
        0,
    ]);
    for full in [true, false] {
        let mut machine = copy(&hot);
        machine.device_deadlines = machine.next_device_deadlines();
        machine.cop0.as_mut().unwrap().status = if full { CU1 | FR } else { CU1 };
        // Paired C.EQ.S takes fs from the low word of raw f2 and ft
        // from raw f3. Full mode compares 2 to itself.
        machine
            .cop1
            .write_doubleword(2, true, 0x4000_0000_3f80_0000);
        machine.cop1.write_word(3, true, 2.0_f32.to_bits());
        machine.cop1.write_doubleword(5, true, (-1.0_f64).to_bits());
        machine.cop1.write_doubleword(6, true, (-2.0_f64).to_bits());
        machine.cop1.write_doubleword(8, true, (-1.0_f64).to_bits());
        assert!(!machine.cop1.write_fcsr(0x0100_1006)); // FS, Inexact cause and flag, RM=2
        let mut reference = copy(&machine);
        let start = machine.cpu.time.ticks();
        let before = engine.stats();
        let (retired, slot, pc, fcsr) = if full {
            (
                9,
                Some(DelaySlot {
                    branch_pc: VirtualAddress(LOOP_PC.0 + 28),
                    resume_pc: LOOP_PC,
                }),
                LOOP_PC,
                0x0100_0006,
            )
        } else {
            (4, None, VirtualAddress(LOOP_PC.0 + 16), 0x0180_0006)
        };
        assert_eq!(
            machine.run_native_block(&budget(9), 0, &mut engine),
            Some((retired, slot))
        );
        assert_eq!(engine.stats().retired - before.retired, retired);
        assert_eq!(machine.cpu.time.ticks(), start + retired);
        assert_eq!(machine.cpu.pc, pc);
        assert_eq!(machine.cop1.fcsr(), fcsr);
        assert_eq!(
            machine.cpu.gpr[8],
            if full { 0x0180_0006 } else { 0x0100_0006 }
        );
        assert_eq!(machine.cpu.gpr[9], 0x0180_0006); // -2 < -1
        assert_eq!(reference.run(budget(retired)).retired, retired);
        assert_eq!(machine.state_digest(), reference.state_digest());

        if !full {
            let digest = machine.state_digest();
            let report = machine.run_native(budget(1), &mut engine);
            assert_eq!(
                report,
                RunReport {
                    exit: ExecutionExit::UnsupportedInstruction { word: ODD_DOUBLE },
                    retired: 0,
                }
            );
            assert_eq!(report, reference.run(budget(1)));
            assert_eq!(machine.state_digest(), digest);
            assert_eq!(reference.state_digest(), digest);
            assert_eq!(engine.stats().retired - before.retired, 4);
        }
    }
}

#[test]
fn native_hot_compare_carries_a_dependency_wait_without_an_fpr_result() {
    let (mut machine, mut engine) = warm(&[
        0,
        0,
        0,
        0,
        0x4604_1180, // add.s f6, f2, f4
        0x4600_3032, // c.eq.s f6, f0
        0x0800_0108, // j loop
        0,
    ]);
    for (reg, value) in [(0, 3.0_f32), (2, 1.0), (4, 2.0), (6, 2.0)] {
        machine.cop1.write_word(reg, true, value.to_bits());
    }
    assert!(!machine.cop1.write_fcsr(0));
    let mut reference = copy(&machine);
    let start = machine.cpu.time.ticks();
    let before = engine.stats();
    assert_eq!(
        machine.run_native_block(&budget(6), 0, &mut engine),
        Some((6, None))
    );
    // The ADD has two extra clocks. The compare reads the new 3.0 and
    // leaves its one dependency clock outstanding at the jump.
    assert_eq!(machine.cpu.time.ticks(), start + 8);
    assert_eq!(machine.cpu.pc, VirtualAddress(LOOP_PC.0 + 24));
    assert_eq!(machine.cop1.read_word(6, true), 3.0_f32.to_bits());
    assert_eq!(machine.cop1.fcsr(), CONDITION);
    let stall = machine.cpu_stall.unwrap();
    assert_eq!(stall.pending, 1);
    assert_eq!(stall.cop1_result, None);
    assert_eq!(engine.stats().retired - before.retired, 6);
    assert_eq!(reference.run(budget(6)).retired, 6);
    assert_eq!(machine.state_digest(), reference.state_digest());

    let mut restored = copy(&machine);
    assert_eq!(restored.run(budget(2)), reference.run(budget(2)));
    assert_eq!(restored.cpu.time.ticks(), start + 11);
    assert_eq!(restored.cpu.pc, LOOP_PC);
    assert_eq!(restored.state_digest(), reference.state_digest());
}

#[test]
fn native_hot_compare_retries_enabled_invalid_in_a_taken_slot() {
    let (hot, mut engine) = warm(&[
        0x2408_0007, // addiu t0, zero, 7
        0,
        0,
        0x25ef_ffff, // addiu t7, t7, -1
        0x15e0_fffb, // bne t7, zero, loop
        0x4624_103c, // c.lt.d f2, f4 (signals for a quiet guest NaN)
    ]);
    let slot = DelaySlot {
        branch_pc: VirtualAddress(LOOP_PC.0 + 16),
        resume_pc: LOOP_PC,
    };
    for enabled in [false, true] {
        let mut machine = copy(&hot);
        machine.device_deadlines = machine.next_device_deadlines();
        machine.cpu.gpr[8] = 0;
        machine
            .cop1
            .write_doubleword(2, true, 0x7ff0_0000_0000_0001);
        machine.cop1.write_doubleword(4, true, 1.0_f64.to_bits());
        let old_fcsr = 0x0080_4005 | if enabled { 0x800 } else { 0 };
        assert!(!machine.cop1.write_fcsr(old_fcsr));
        let mut reference = copy(&machine);
        let start = machine.cpu.time.ticks();
        let before = engine.stats();
        let retired = if enabled { 5 } else { 6 };
        assert_eq!(
            machine.run_native_block(&budget(6), 0, &mut engine),
            Some((retired, (!enabled).then_some(slot)))
        );
        assert_eq!(engine.stats().retired - before.retired, retired);
        assert_eq!(machine.cpu.time.ticks(), start + retired);
        assert_eq!(machine.cpu.gpr[8], 7);
        assert_eq!(machine.cpu.gpr[15], 2);
        assert_eq!(reference.run(budget(retired)).retired, retired);
        assert_eq!(machine.state_digest(), reference.state_digest());
        if !enabled {
            assert_eq!(machine.cpu.pc, LOOP_PC);
            assert_eq!(machine.cop1.fcsr(), 0x1_0045); // Invalid cause and sticky flag, false
            continue;
        }

        assert_eq!(machine.cpu.pc, VirtualAddress(LOOP_PC.0 + 20));
        assert_eq!(machine.cpu.delay_slot, Some(slot));
        assert_eq!(machine.cop1.fcsr(), old_fcsr);
        assert_eq!(machine.cpu_stall.unwrap().pending, 0);
        let mut restored = copy(&machine);
        let report = restored.run_native(budget(1), &mut engine);
        assert_eq!(report.exit, ExecutionExit::FloatingPointExceptionDelivered);
        assert_eq!(report.retired, 0);
        assert_eq!(restored.cop1.fcsr(), 0x0081_0805); // condition survives, only Invalid cause
        assert_eq!(restored.cpu.time.ticks(), start + 5);
        assert_eq!(restored.cpu_stall.unwrap().pending, 5);
        let exception = restored.exception_registers().unwrap();
        assert_eq!(exception.epc, slot.branch_pc);
        assert_eq!(exception.cause & 0xb000_007c, 0x8000_003c);
        assert_eq!(report, reference.run(budget(1)));
        assert_eq!(restored.state_digest(), reference.state_digest());
        assert_eq!(engine.stats().retired - before.retired, 5);
    }
}
