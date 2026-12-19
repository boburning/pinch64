// SPDX-License-Identifier: GPL-3.0-or-later

use super::{
    Access, DelaySlot, ExecutionExit, LOOP_PC, Machine, NativeCpu, PhysicalAddress, VirtualAddress,
    boot_payload_at, budget, cached_address, check_dirty_cache_bytes, copy,
};

const BASE: u32 = 0x2860;
const OUT: u32 = BASE + 32;
const CU1: u32 = 1 << 29;
const FR: u32 = 1 << 26;
const EVEN: u64 = 0xfff8_1234_89ab_cdef;
const ODD: u64 = 0x0000_5678_fedc_ba98;
const HIGH: u64 = 0x8000_0000_0000_0001;
const EDGE: DelaySlot = DelaySlot {
    branch_pc: VirtualAddress(LOOP_PC.0 + 20),
    resume_pc: LOOP_PC,
};

fn warm() -> (Machine, NativeCpu) {
    let payload = [
        0x3c03_8000, // lui v1, 0x8000
        0x3463_0000 | BASE,
        0x2462_0008, // addiu v0, v1, 8
        0x2464_0030, // addiu a0, v1, 48 (scratch during warmup)
        0x8c60_0000, // lw zero, 0(v1)
        0x8c80_fff0, // lw zero, -16(a0) (prime OUT)
        0,
        0,
        0x2529_0001, // loop: addiu t1, t1, 1
        0xf443_fff8, // sdc1 f3, -8(v0)
        0xd465_0000, // ldc1 f5, 0(v1)
        0x4428_2800, // dmfc1 t0, f5
        0xd447_0000, // ldc1 f7, 0(v0)
        0x1440_fffa, // bne v0, zero, loop
        0xf487_0000, // sdc1 f7, 0(a0)
    ];
    let mut machine = boot_payload_at(&payload, VirtualAddress(LOOP_PC.0 - 32));
    for (start, data) in [(BASE + 8, HIGH), (OUT, u64::MAX)] {
        for (index, byte) in data.to_be_bytes().into_iter().enumerate() {
            machine
                .record_test_write(PhysicalAddress(start + index as u32), byte)
                .unwrap();
        }
    }
    machine.cop0.as_mut().unwrap().status = CU1 | FR;
    assert_eq!(machine.run(budget(8)).retired, 8);
    let mut engine = NativeCpu::default();
    let count = 7 * 8192;
    assert_eq!(
        machine.run_native(budget(count), &mut engine).retired,
        count
    );
    assert_eq!(machine.cpu.pc, LOOP_PC);
    machine.cpu.gpr[4] = cached_address(OUT).0;
    machine.cop1.write_doubleword(2, true, EVEN);
    machine.cop1.write_doubleword(3, true, ODD);
    machine.cop1.write_doubleword(4, true, 11);
    machine.cop1.write_doubleword(5, true, 13);
    assert!(!machine.cop1.write_fcsr(7));
    (machine, engine)
}

#[test]
fn native_hot_cop1_doublewords_follow_live_pairs_without_interpreting_the_bits() {
    // FR=0 aliases odd doubleword transfers to the entire even register.
    // Read both physical registers in full mode to check the untouched one.
    let (hot, mut engine) = warm();
    for (mode, value, pair) in [(0, EVEN, [EVEN, 13]), (FR, ODD, [11, ODD])] {
        let mut machine = copy(&hot);
        machine.device_deadlines = machine.next_device_deadlines();
        machine.cop0.as_mut().unwrap().status = CU1 | mode;
        let mut reference = copy(&machine);
        let start = machine.cpu.time.ticks();
        let before = engine.stats();
        assert_eq!(
            machine.run_native_block(&budget(7), 0, &mut engine),
            Some((7, Some(EDGE)))
        );
        // SDC1 followed immediately by LDC1 owes one data port clock.
        assert_eq!(machine.cpu.time.ticks() - start, 8);
        assert_eq!(machine.cpu.gpr[8], value);
        assert_eq!([4, 5].map(|i| machine.cop1.read_doubleword(i, true)), pair);
        assert_eq!(machine.cop1.fcsr(), 7);
        check_dirty_cache_bytes(&mut machine, BASE, &value.to_be_bytes());
        check_dirty_cache_bytes(&mut machine, OUT, &HIGH.to_be_bytes());
        assert_eq!(
            machine.observe_bytes(PhysicalAddress(OUT), 8),
            Some([0xff; 8].as_slice())
        );
        let after = engine.stats();
        assert_eq!(after.doubleword_reads - before.doubleword_reads, 2);
        assert_eq!(after.doubleword_writes - before.doubleword_writes, 2);
        assert_eq!((after.reads, after.writes), (before.reads, before.writes));
        assert_eq!(reference.run(budget(7)).retired, 7);
        assert_eq!(machine.state_digest(), reference.state_digest());
    }
}

#[test]
fn native_hot_cop1_doubleword_refusal_keeps_the_destination_and_accounts_for_the_store() {
    super::refuse_fills();
    let (hot, mut engine) = warm();
    // The cold access still needs the data port. A watched read
    // takes its exception before using it (boot/tests/store_busy.rs).
    for (watch, wait) in [(false, 1), (true, 0)] {
        let mut machine = copy(&hot);
        machine.device_deadlines = machine.next_device_deadlines();
        if watch {
            // Allow the store, then refuse the load even on a dirty hit.
            machine.cop0.as_mut().unwrap().watch_lo = BASE | 2;
        } else {
            machine.cpu.gpr[3] = cached_address(BASE + 64).0;
        }
        let mut reference = copy(&machine);
        let before = engine.stats();
        assert_eq!(
            machine.run_native_block(&budget(7), 0, &mut engine),
            Some((2, None))
        );
        assert_eq!(machine.cpu_stall.unwrap().pending, wait);
        assert_eq!(machine.cop1.read_doubleword(5, true), 13);
        check_dirty_cache_bytes(&mut machine, BASE, &ODD.to_be_bytes());
        assert_eq!(engine.stats().doubleword_reads, before.doubleword_reads);
        assert_eq!(reference.run(budget(2)).retired, 2);
        assert_eq!(machine.state_digest(), reference.state_digest());
        let report = machine.run_native(budget(5), &mut engine);
        if watch {
            assert_eq!(
                report.exit,
                ExecutionExit::WatchpointDelivered {
                    address: cached_address(BASE),
                    access: Access::Load,
                }
            );
        } else {
            assert_eq!(report.retired, 5);
        }
        assert_eq!(report, reference.run(budget(5)));
        assert_eq!(machine.state_digest(), reference.state_digest());
    }
}

#[test]
fn native_hot_cop1_doubleword_store_needs_eight_byte_alignment_in_a_slot() {
    let (mut machine, mut engine) = warm();
    let bad = cached_address(OUT + 4);
    machine.cpu.gpr[4] = bad.0;
    let mut reference = copy(&machine);
    let before = engine.stats();
    assert_eq!(
        machine.run_native_block(&budget(7), 0, &mut engine),
        Some((6, None))
    );
    assert_eq!(machine.cpu.delay_slot, Some(EDGE));
    assert_eq!(
        engine.stats().doubleword_writes - before.doubleword_writes,
        1
    );
    assert_eq!(reference.run(budget(6)).retired, 6);
    assert_eq!(machine.state_digest(), reference.state_digest());
    let mut resumed = copy(&machine);
    let report = resumed.run_native(budget(1), &mut engine);
    assert_eq!(
        report.exit,
        ExecutionExit::AddressErrorDelivered {
            address: bad,
            access: Access::Store
        }
    );
    assert_eq!(report, reference.run(budget(1)));
    assert_eq!(resumed.state_digest(), reference.state_digest());
    let exception = resumed.exception_registers().unwrap();
    assert_eq!(exception.epc, EDGE.branch_pc);
    assert_eq!(exception.cause & 0x8000_007c, 0x8000_0014);
}
