// SPDX-License-Identifier: GPL-3.0-or-later

use super::{
    Access, DelaySlot, ExecutionExit, LOOP_PC, Machine, NativeCpu, PhysicalAddress, RunReport,
    VirtualAddress, boot_payload_at, budget, cached_address, copy,
};

const SOURCE: u32 = 0x2680;
const SLOT_DATA: u32 = SOURCE + 9;
const COLD_DATA: u32 = SLOT_DATA + 32;
const OLD: u64 = 0xabcd_ef01_8123_4567;
const PAIR: u64 = 0x12e4_56a7;
const BRANCH: VirtualAddress = VirtualAddress(LOOP_PC.0 + 24);
const SLOT: VirtualAddress = VirtualAddress(LOOP_PC.0 + 28);
const EDGE: DelaySlot = DelaySlot {
    branch_pc: BRANCH,
    resume_pc: LOOP_PC,
};

fn warm() -> (Machine, NativeCpu) {
    let payload = [
        0x3c02_8000,          // lui v0, 0x8000
        0x3442_0000 | SOURCE, // ori v0, v0, source
        0x3c08_8012,          // lui t0, 0x8012
        0x3508_e456,          // ori t0, t0, 0xe456
        0xac48_0000,          // sw t0, 0(v0) (dirty cached input)
        0x2443_0001,          // addiu v1, v0, 1
        0x2444_000c,          // addiu a0, v0, 12
        0,
        0x8848_0000, // loop: lwl t0, 0(v0)
        0x9849_0000, // lwr t1, 0(v0)
        0x0160_5025, // or t2, t3, zero
        0x886a_0000, // lwl t2, 0(v1)
        0x986a_0003, // lwr t2, 3(v1)
        0x0140_6825, // or t5, t2, zero
        0x1440_fff9, // bne v0, zero, loop
        0x988c_fffd, // lwr t4, -3(a0)
    ];
    let mut machine = boot_payload_at(&payload, VirtualAddress(LOOP_PC.0 - 32));
    for (start, word) in [
        (SOURCE, 0x5522_3344_u32),
        (SOURCE + 4, 0xa789_abcd),
        (SLOT_DATA - 1, 0x5423_007e),
        (COLD_DATA - 1, 0x3276_a79b),
    ] {
        for (offset, byte) in word.to_be_bytes().into_iter().enumerate() {
            machine
                .record_test_write(PhysicalAddress(start + offset as u32), byte)
                .unwrap();
        }
    }
    assert_eq!(machine.run(budget(8)).retired, 8);
    let mut engine = NativeCpu::default();
    let count = 8 * 8192;
    assert_eq!(
        machine.run_native(budget(count), &mut engine).retired,
        count
    );
    assert_eq!(machine.cpu.pc, LOOP_PC);
    assert!(engine.stats().reads > 0, "{:?}", engine.stats());
    (machine, engine)
}

#[test]
fn native_hot_merge_uses_the_live_destination_and_all_byte_offsets() {
    let (hot, mut engine) = warm();
    for (offset, left, right) in [
        (0, 0xffff_ffff_8012_e456, 0xabcd_ef01_8123_4580),
        (1, 0x0000_0000_12e4_5667, 0xabcd_ef01_8123_8012),
        (2, 0xffff_ffff_e456_4567, 0xabcd_ef01_8180_12e4),
        (3, 0x0000_0000_5623_4567, 0xffff_ffff_8012_e456),
    ] {
        let mut machine = copy(&hot);
        machine.device_deadlines = machine.next_device_deadlines();
        machine.cpu.gpr[2] = cached_address(SOURCE + offset).0;
        machine.cpu.gpr[8..13].copy_from_slice(&[OLD, OLD, 0, OLD, OLD]);
        let mut reference = copy(&machine);
        let before = engine.stats();
        let ticks = machine.cpu.time.ticks();
        assert_eq!(
            machine.run_native_block(&budget(8), 0, &mut engine),
            Some((8, Some(EDGE)))
        );
        // The paired LWR uses the LWL result, and OR immediately uses the LWR result.
        assert_eq!(machine.cpu.time.ticks() - ticks, 10);
        assert_eq!(machine.cpu_stall.unwrap().pending, 0);
        assert_eq!(
            machine.cpu.gpr[8..14],
            [left, right, PAIR, OLD, 0xabcd_ef01_8123_5423, PAIR],
            "offset {offset}"
        );
        assert_eq!(
            machine.observe_word(PhysicalAddress(SOURCE)),
            Some(0x5522_3344)
        );
        let after = engine.stats();
        assert_eq!(after.retired - before.retired, 8);
        assert_eq!(after.reads - before.reads, 5);
        assert_eq!(after.data_guard, before.data_guard);
        assert_eq!(reference.run(budget(8)).retired, 8);
        assert_eq!(machine.state_digest(), reference.state_digest());
    }
}

#[test]
fn native_hot_merge_retries_a_cold_or_watched_delay_slot() {
    super::refuse_fills();
    let (hot, mut engine) = warm();
    for address in [COLD_DATA, SLOT_DATA] {
        let mut machine = copy(&hot);
        let cop0 = machine.cop0.as_mut().unwrap();
        cop0.status &= !7;
        if address == SLOT_DATA {
            cop0.watch_lo = (SLOT_DATA - 1) | 2;
        }
        machine.device_deadlines = machine.next_device_deadlines();
        machine.cpu.gpr[4] = cached_address(address + 3).0;
        machine.cpu.gpr[12] = OLD;
        let mut reference = copy(&machine);
        let before = engine.stats();
        let ticks = machine.cpu.time.ticks();
        assert_eq!(
            machine.run_native_block(&budget(8), 0, &mut engine),
            Some((7, None))
        );
        assert_eq!(machine.cpu.time.ticks() - ticks, 9);
        assert_eq!(machine.cpu.pc, SLOT);
        assert_eq!(machine.cpu.delay_slot, Some(EDGE));
        assert_eq!(machine.cpu.gpr[12], OLD);
        let after = engine.stats();
        assert_eq!(after.data_guard - before.data_guard, 1);
        assert_eq!(after.retired - before.retired, 7);
        assert_eq!(after.reads - before.reads, 4);
        assert_eq!(reference.run(budget(7)).retired, 7);
        assert_eq!(machine.state_digest(), reference.state_digest());

        let mut restored = copy(&machine);
        let expected = if address == COLD_DATA {
            RunReport {
                exit: ExecutionExit::BudgetExhausted,
                retired: 1,
            }
        } else {
            RunReport {
                exit: ExecutionExit::WatchpointDelivered {
                    address: cached_address(address),
                    access: Access::Load,
                },
                retired: 0,
            }
        };
        assert_eq!(machine.run_native(budget(1), &mut engine), expected);
        assert_eq!(reference.run(budget(1)), expected);
        assert_eq!(restored.run(budget(1)), expected);
        assert_eq!(machine.state_digest(), reference.state_digest());
        assert_eq!(restored.state_digest(), reference.state_digest());
        assert_eq!(machine.cpu.delay_slot, None);
        if address == COLD_DATA {
            assert_eq!(machine.cpu.pc, LOOP_PC);
            assert_eq!(machine.cpu.gpr[12], 0xabcd_ef01_8123_3276);
        } else {
            let exception = machine.exception_registers().unwrap();
            assert_eq!(exception.epc, BRANCH);
            assert_eq!(exception.cause & 0x8000_007c, 0x8000_005c);
            assert_eq!(machine.cpu.gpr[12], OLD);
        }
    }
}
