// SPDX-License-Identifier: GPL-3.0-or-later

use super::{
    Access, DelaySlot, ExecutionExit, LOOP_PC, Machine, NativeCpu, PhysicalAddress, RunReport,
    VirtualAddress, boot_payload_at, budget, cached_address, check_dirty_cache_bytes, copy,
};

const SOURCE: u32 = 0x2680;
const DESTINATION: u32 = SOURCE + 32;
const COLD_SLOT: u32 = SOURCE + 64;
const HIGH: [u8; 8] = [0x80, 0x12, 0x34, 0x56, 0x89, 0xab, 0xcd, 0xef];
const ONES: [u8; 8] = [0xff; 8];
const BACKING: [u8; 16] = [0x55; 16];
const BRANCH: VirtualAddress = VirtualAddress(LOOP_PC.0 + 24);
const SLOT: VirtualAddress = VirtualAddress(LOOP_PC.0 + 28);
const EDGE: DelaySlot = DelaySlot {
    branch_pc: BRANCH,
    resume_pc: LOOP_PC,
};

fn warm() -> (Machine, NativeCpu) {
    let payload = [
        0x3c02_8000,                 // lui v0, 0x8000
        0x3442_0000 | (SOURCE + 16), // ori v0, v0, source + 16 (warmup input is zero)
        0x8c40_fff0,                 // lw zero, -16(v0) (prime the measured inputs)
        0x2443_0010,                 // addiu v1, v0, 16 (destination)
        0x2464_0008,                 // addiu a0, v1, 8 (slot destination)
        0,
        0,
        0,
        0x256b_0001, // loop: addiu t3, t3, 1
        0xdc48_0000, // ld t0, 0(v0)
        0xfc68_0000, // sd t0, 0(v1)
        0xdc69_0000, // ld t1, 0(v1)
        0x0120_5025, // or t2, t1, zero
        0xdc40_0000, // ld zero, 0(v0)
        0x1440_fff9, // bne v0, zero, loop
        0xfc89_0000, // sd t1, 0(a0)
    ];
    let mut machine = boot_payload_at(&payload, VirtualAddress(LOOP_PC.0 - 32));
    for (start, bytes) in [
        (SOURCE, HIGH.as_slice()),
        (SOURCE + 8, &ONES),
        (DESTINATION, &BACKING),
    ] {
        for (offset, &byte) in bytes.iter().enumerate() {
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
    let stats = engine.stats();
    assert!(
        stats.doubleword_reads > 0 && stats.doubleword_writes > 0,
        "{stats:?}"
    );
    (machine, engine)
}

#[test]
fn native_hot_doubleword_preserves_all_bits_and_load_store_interlocks() {
    let (hot, mut engine) = warm();
    for (source, bytes, value) in [
        (SOURCE, HIGH, 0x8012_3456_89ab_cdef),
        (SOURCE + 8, ONES, u64::MAX),
    ] {
        let mut machine = copy(&hot);
        machine.device_deadlines = machine.next_device_deadlines();
        machine.cpu.gpr[2] = cached_address(source).0;
        let mut reference = copy(&machine);
        let before = engine.stats();
        let ticks = machine.cpu.time.ticks();
        assert_eq!(
            machine.run_native_block(&budget(8), 0, &mut engine),
            Some((8, Some(EDGE)))
        );
        // Eight instructions, two immediate load dependencies and one busy data port.
        assert_eq!(machine.cpu.time.ticks() - ticks, 11);
        assert_eq!(machine.cpu_stall.unwrap().pending, 0);
        assert_eq!(machine.cpu.gpr[0], 0);
        assert_eq!(machine.cpu.gpr[8..11], [value; 3]);
        check_dirty_cache_bytes(&mut machine, DESTINATION, &bytes);
        check_dirty_cache_bytes(&mut machine, DESTINATION + 8, &bytes);
        assert_eq!(
            machine.observe_bytes(PhysicalAddress(DESTINATION), BACKING.len()),
            Some(BACKING.as_slice())
        );
        let after = engine.stats();
        assert_eq!(after.retired - before.retired, 8);
        assert_eq!(after.doubleword_reads - before.doubleword_reads, 3);
        assert_eq!(after.doubleword_writes - before.doubleword_writes, 2);
        assert_eq!((after.reads, after.writes), (before.reads, before.writes));
        assert_eq!(reference.run(budget(8)).retired, 8);
        assert_eq!(machine.state_digest(), reference.state_digest());
    }
}

#[test]
fn native_hot_doubleword_retries_a_refused_store_in_its_delay_slot() {
    super::refuse_fills();
    let (hot, mut engine) = warm();
    for (address, exit, retired) in [
        (COLD_SLOT, ExecutionExit::BudgetExhausted, 1),
        (
            DESTINATION + 12,
            ExecutionExit::AddressErrorDelivered {
                address: cached_address(DESTINATION + 12),
                access: Access::Store,
            },
            0,
        ),
    ] {
        let mut machine = copy(&hot);
        machine.cop0.as_mut().unwrap().status &= !7;
        machine.device_deadlines = machine.next_device_deadlines();
        machine.cpu.gpr[2] = cached_address(SOURCE + 8).0;
        machine.cpu.gpr[4] = cached_address(address).0;
        let mut reference = copy(&machine);
        let before = engine.stats();
        let ticks = machine.cpu.time.ticks();
        assert_eq!(
            machine.run_native_block(&budget(8), 0, &mut engine),
            Some((7, None))
        );
        assert_eq!(machine.cpu.time.ticks() - ticks, 10);
        assert_eq!(machine.cpu.pc, SLOT);
        assert_eq!(machine.cpu.delay_slot, Some(EDGE));
        check_dirty_cache_bytes(&mut machine, DESTINATION, &ONES);
        check_dirty_cache_bytes(&mut machine, DESTINATION + 8, &[0; 8]);
        let after = engine.stats();
        assert_eq!(after.data_guard - before.data_guard, 1);
        assert_eq!(after.retired - before.retired, 7);
        assert_eq!(after.doubleword_writes - before.doubleword_writes, 1);
        assert_eq!(reference.run(budget(7)).retired, 7);
        assert_eq!(machine.state_digest(), reference.state_digest());

        let mut restored = copy(&machine);
        let expected = RunReport { exit, retired };
        assert_eq!(restored.run(budget(1)), expected);
        assert_eq!(reference.run(budget(1)), expected);
        assert_eq!(machine.run_native(budget(1), &mut engine), expected);
        assert_eq!(machine.state_digest(), reference.state_digest());
        assert_eq!(restored.state_digest(), reference.state_digest());
        assert_eq!(restored.cpu.delay_slot, None);
        if address == COLD_SLOT {
            assert_eq!(restored.cpu.pc, LOOP_PC);
            check_dirty_cache_bytes(&mut restored, COLD_SLOT, &ONES);
        } else {
            let exception = restored.exception_registers().unwrap();
            assert_eq!(exception.epc, BRANCH);
            assert_eq!(exception.cause & 0x8000_007c, 0x8000_0014);
            check_dirty_cache_bytes(&mut restored, DESTINATION + 8, &[0; 8]);
        }
    }
}
