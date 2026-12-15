// SPDX-License-Identifier: GPL-3.0-or-later

use super::{
    BRANCH_PC, DelaySlot, ExecutionExit, LOOP_PC, Machine, NativeCpu, PhysicalAddress, RunReport,
    SLOT_PC, VirtualAddress, boot_payload_at, budget, copy,
};

const CU1: u32 = 1 << 29;
const FR: u32 = 1 << 26;
const CONDITION: u32 = 1 << 23;
const FALLTHROUGH: VirtualAddress = VirtualAddress(LOOP_PC.0 + 24);
const TARGET: VirtualAddress = VirtualAddress(LOOP_PC.0 + 32);

fn warm(prefix: [u32; 4], branch: u32, slot: u32) -> (Machine, NativeCpu) {
    let mut code = vec![0; 8];
    code.extend(prefix);
    code.extend([branch, slot, 0x0800_0108, 0, 0x0800_0108, 0]); // both paths jump back
    let mut machine = boot_payload_at(&code, VirtualAddress(LOOP_PC.0 - 32));
    for (address, word) in [(0x2800, 7_u32), (0x2820, 0x89ab_cdef)] {
        for (offset, byte) in word.to_be_bytes().into_iter().enumerate() {
            machine
                .record_test_write(PhysicalAddress(address + offset as u32), byte)
                .unwrap();
        }
    }
    let condition = if branch & 0x0001_0000 == 0 {
        0
    } else {
        CONDITION
    };
    machine.cop0.as_mut().unwrap().status = CU1 | FR;
    machine.cpu.gpr[2] = 0xffff_ffff_8000_2800;
    machine.cpu.gpr[8] = u64::from(condition);
    machine.cpu.gpr[9] = u64::from(condition ^ CONDITION);
    assert!(!machine.cop1.write_fcsr(condition));
    assert_eq!(machine.run(budget(8)).retired, 8);
    let mut engine = NativeCpu::default();
    let count = 8 * 8192;
    assert_eq!(
        machine.run_native(budget(count), &mut engine).retired,
        count
    );
    assert_eq!(machine.cpu.pc, LOOP_PC);
    (machine, engine)
}

fn entry_copy(machine: &Machine) -> Machine {
    let mut restored = copy(machine);
    restored.device_deadlines = restored.next_device_deadlines();
    restored
}

#[test]
fn native_hot_bc1_samples_after_the_prefix_and_before_the_slot() {
    for (branch, taken_condition) in [(0x4500_0003, 0), (0x4501_0003, CONDITION)] {
        // BC1F and BC1T have distinct targets from their fallthroughs.
        let (hot, mut engine) = warm(
            [0, 0, 0, 0x44c8_f800], // ctc1 t0, FCSR
            branch,
            0x44c9_f800, // ctc1 t1, FCSR
        );
        for taken in [false, true] {
            let condition = if taken {
                taken_condition
            } else {
                taken_condition ^ CONDITION
            };
            let mut machine = entry_copy(&hot);
            machine.cpu.gpr[8] = u64::from(condition);
            machine.cpu.gpr[9] = u64::from(condition ^ CONDITION);
            assert!(!machine.cop1.write_fcsr(condition ^ CONDITION));
            let mut reference = copy(&machine);
            let start = machine.cpu.time.ticks();
            let before = engine.stats().retired;
            let resume_pc = if taken { TARGET } else { FALLTHROUGH };
            assert_eq!(
                machine.run_native_block(&budget(6), 0, &mut engine),
                Some((
                    6,
                    Some(DelaySlot {
                        branch_pc: BRANCH_PC,
                        resume_pc
                    })
                ))
            );
            assert_eq!(engine.stats().retired - before, 6);
            assert_eq!(machine.cpu.pc, resume_pc);
            assert_eq!(machine.cpu.delay_slot, None);
            assert_eq!(machine.cpu.time.ticks(), start + 6);
            assert_eq!(machine.cop1.fcsr(), condition ^ CONDITION);
            assert_eq!(reference.run(budget(6)).retired, 6);
            assert_eq!(machine.state_digest(), reference.state_digest());
        }
    }
}

#[test]
fn native_hot_bc1_likely_annuls_a_cold_slot_and_preserves_a_taken_retry() {
    for (branch, taken_condition) in [(0x4502_0003, 0), (0x4503_0003, CONDITION)] {
        // BC1FL and BC1TL have no other COP1 instruction in the block.
        let (hot, mut engine) = warm([0; 4], branch, 0x8c4a_0000); // lw t2, 0(v0)
        let slot = DelaySlot {
            branch_pc: BRANCH_PC,
            resume_pc: TARGET,
        };
        for (taken, cold) in [(true, false), (true, true), (false, true)] {
            let mut machine = entry_copy(&hot);
            let condition = if taken {
                taken_condition
            } else {
                taken_condition ^ CONDITION
            };
            assert!(!machine.cop1.write_fcsr(condition));
            machine.cpu.gpr[10] = u64::MAX;
            if cold {
                machine.cpu.gpr[2] += 32;
            }
            let mut reference = copy(&machine);
            let start = machine.cpu.time.ticks();
            let before = engine.stats();
            let (retired, pc, completed, pending) = match (taken, cold) {
                (true, false) => (6, TARGET, Some(slot), None),
                (true, true) => (5, SLOT_PC, None, Some(slot)),
                (false, _) => (5, FALLTHROUGH, None, None),
            };
            assert_eq!(
                machine.run_native_block(&budget(6), 0, &mut engine),
                Some((retired, completed))
            );
            assert_eq!(engine.stats().retired - before.retired, retired);
            assert_eq!(
                engine.stats().reads - before.reads,
                u64::from(completed.is_some())
            );
            assert_eq!(
                engine.stats().data_guard - before.data_guard,
                u64::from(pending.is_some())
            );
            assert_eq!(machine.cpu.pc, pc);
            assert_eq!(machine.cpu.delay_slot, pending);
            assert_eq!(machine.cpu.time.ticks(), start + retired);
            assert_eq!(machine.cpu_stall.unwrap().pending, u32::from(!taken));
            assert_eq!(
                machine.cpu.gpr[10],
                if completed.is_some() { 7 } else { u64::MAX }
            );
            assert_eq!(reference.run(budget(retired)).retired, retired);
            assert_eq!(machine.state_digest(), reference.state_digest());

            if pending.is_some() {
                // The selected branch target survives a restore and a changed condition.
                let mut restored = copy(&machine);
                for state in [&mut restored, &mut reference] {
                    assert!(!state.cop1.write_fcsr(condition ^ CONDITION));
                }
                let report = restored.run_native(budget(1), &mut engine);
                assert_eq!(report.retired, 1);
                assert_eq!(report, reference.run(budget(1)));
                assert_eq!(restored.cpu.pc, TARGET);
                assert_eq!(restored.cpu.delay_slot, None);
                assert_eq!(restored.cpu.gpr[10], 0xffff_ffff_89ab_cdef);
                assert_eq!(restored.state_digest(), reference.state_digest());
            }
        }

        let mut disabled = entry_copy(&hot);
        disabled.cop0.as_mut().unwrap().status &= !CU1;
        let mut reference = copy(&disabled);
        let before = engine.stats();
        assert_eq!(disabled.run_native_block(&budget(6), 0, &mut engine), None);
        assert_eq!(engine.stats().entries, before.entries);
        assert_eq!(engine.stats().retired, before.retired);
        assert_eq!(disabled.state_digest(), reference.state_digest());
        let report = disabled.run_native(budget(6), &mut engine);
        assert_eq!(
            report,
            RunReport {
                exit: ExecutionExit::Cop1UnusableDelivered,
                retired: 4
            }
        );
        let exception = disabled.exception_registers().unwrap();
        assert_eq!(exception.epc, BRANCH_PC);
        assert_eq!(exception.cause & 0xb000_007c, 0x1000_002c);
        assert_eq!(report, reference.run(budget(6)));
        assert_eq!(disabled.state_digest(), reference.state_digest());
    }
}
