// SPDX-License-Identifier: GPL-3.0-or-later

use super::{
    Access, ExecutionExit, GuestTime, LOOP_PC, Machine, NativeCpu, PhysicalAddress, RunRequest,
    VirtualAddress, boot_payload_at, budget, check_dirty_cache_bytes, copy,
};

const BASE: u32 = 0x2800;
const FR: u32 = 1 << 26;
const CU1: u32 = 1 << 29;

fn warm() -> (Machine, NativeCpu) {
    let mut machine = boot_payload_at(
        &[
            0x3c02_8000, // lui v0, 0x8000
            0x3442_0000 | BASE,
            0x8c40_0000, // lw zero, 0(v0)
            0x2408_0000, // addiu t0, zero, 0
            0,
            0,
            0,
            0,
            0xc443_0000, // lwc1 f3, 0(v0)
            0xc444_0004, // lwc1 f4, 4(v0)
            0x4604_1982, // mul.s f6, f3, f4
            0x4606_3200, // add.s f8, f6, f6
            0xe448_0008, // swc1 f8, 8(v0)
            0xc44a_0008, // lwc1 f10, 8(v0)
            0x2508_0001, // addiu t0, t0, 1
            0x4606_5301, // sub.s f12, f10, f6
            0x0800_0108, // j loop
            0,
        ],
        VirtualAddress(LOOP_PC.0 - 32),
    );
    for (i, byte) in 0x3fc0_0000_4020_0000_u64
        .to_be_bytes()
        .into_iter()
        .enumerate()
    {
        machine
            .record_test_write(PhysicalAddress(BASE + i as u32), byte)
            .unwrap();
    }
    machine.cop0.as_mut().unwrap().status = CU1 | FR;
    assert!(!machine.cop1.write_fcsr(0));
    assert_eq!(machine.run(budget(8)).retired, 8);
    let mut engine = NativeCpu::default();
    assert_eq!(
        machine.run_native(budget(10 * 8192), &mut engine).retired,
        10 * 8192
    );
    assert_eq!(machine.cpu.pc, LOOP_PC);
    assert_eq!(machine.cpu.gpr[8], 8192);
    (machine, engine)
}

#[test]
fn native_hot_cop1_reads_live_register_mode_and_prices_the_actual_operands() {
    // In paired mode LWC1 f3 writes the upper half of f2, but fs=3
    // reads the lower half in MUL.S. Only the second multiply has a
    // power-of-two input. f4 always holds 2.5.
    for (full, product, sum, clocks) in [
        (true, 0x4070_0000_u32, 0x40f0_0000_u32, 17), // 1.5 * 2.5 = 3.75
        (false, 0x40a0_0000, 0x4120_0000, 14),        // 2 * 2.5 = 5
    ] {
        let (mut machine, mut engine) = warm();
        if !full {
            machine.cop0.as_mut().unwrap().status &= !FR;
        }
        machine.cop1.write_doubleword(2, true, 0x4000_0000);
        machine.cop1.write_doubleword(3, true, 0xdead_beef);
        machine.cop1.write_doubleword(12, true, u64::MAX);
        let mut reference = copy(&machine);
        let start = machine.cpu.time.ticks();
        let before = engine.stats();
        assert_eq!(
            machine.run_native_block(&budget(8), 0, &mut engine),
            Some((8, None))
        );
        // 8 retirements, 4 or 1 for MUL, 2 for ADD, 1 each for
        // LWC1 to MUL via f4 and MUL to ADD via f6, and 1 for SWC1 to LWC1.
        assert_eq!(machine.cpu.time.ticks(), start + clocks);
        assert_eq!(machine.cpu.pc, VirtualAddress(LOOP_PC.0 + 32));
        assert_eq!(machine.cpu.gpr[8], 8193);
        assert_eq!(machine.cop1.read_word(3, full), 0x3fc0_0000);
        assert_eq!(machine.cop1.read_doubleword(6, true), u64::from(product));
        assert_eq!(machine.cop1.read_word(10, true), sum);
        assert_eq!(machine.cop1.read_doubleword(12, true), u64::from(product));
        assert_eq!(machine.cop1.fcsr(), 0);
        check_dirty_cache_bytes(&mut machine, BASE + 8, &sum.to_be_bytes());
        let stall = machine.cpu_stall.unwrap();
        assert_eq!(stall.pending, 2);
        assert_eq!(stall.cop1_result, Some(12));
        assert_eq!(engine.stats().retired - before.retired, 8);
        assert_eq!(engine.stats().reads - before.reads, 3);
        assert_eq!(engine.stats().writes - before.writes, 1);
        assert_eq!(reference.run(budget(8)).retired, 8);
        assert_eq!(machine.state_digest(), reference.state_digest());
        let mut resumed = copy(&machine);
        assert_eq!(
            resumed.run_native(budget(1), &mut engine),
            reference.run(budget(1))
        );
        assert_eq!(resumed.cpu.time.ticks(), start + clocks + 3);
        assert_eq!(resumed.state_digest(), reference.state_digest());
    }
}

#[test]
fn native_hot_cop1_repays_the_last_result_before_a_watched_store() {
    let (mut machine, mut engine) = warm();
    machine.cop0.as_mut().unwrap().watch_lo = (BASE + 8) | 1;
    // Change the product so an early write cannot hide behind identical bytes.
    machine.cop0.as_mut().unwrap().status &= !FR;
    machine.cop1.write_word(2, true, 0x4000_0000);
    let mut reference = copy(&machine);
    let start = machine.cpu.time.ticks();
    let before = engine.stats();
    assert_eq!(
        machine.run_native_block(&budget(8), 0, &mut engine),
        Some((4, None))
    );
    assert_eq!(machine.cpu.time.ticks(), start + 6);
    assert_eq!(machine.cpu.pc, VirtualAddress(LOOP_PC.0 + 16));
    assert_eq!(machine.cop1.read_word(8, true), 0x4120_0000);
    assert_eq!(machine.cpu_stall.unwrap().pending, 3);
    assert_eq!(machine.cpu_stall.unwrap().cop1_result, Some(8));
    assert_eq!(engine.stats().writes, before.writes);
    check_dirty_cache_bytes(&mut machine, BASE + 8, &0x40f0_0000_u32.to_be_bytes());
    assert_eq!(reference.run(budget(4)).retired, 4);
    assert_eq!(machine.state_digest(), reference.state_digest());
    let mut resumed = copy(&machine);
    let report = resumed.run_native(budget(1), &mut engine);
    assert_eq!(
        report.exit,
        ExecutionExit::WatchpointDelivered {
            address: VirtualAddress(0xffff_ffff_8000_2808),
            access: Access::Store,
        }
    );
    assert_eq!(report, reference.run(budget(1)));
    assert_eq!(resumed.state_digest(), reference.state_digest());
}

#[test]
fn native_hot_cop1_retries_an_exception_with_the_old_fcsr_and_destination() {
    let (mut machine, mut engine) = warm();
    machine.cop0.as_mut().unwrap().status &= !FR;
    machine.cop1.write_word(2, true, 1); // subnormal input via fs=3
    machine
        .cop1
        .write_doubleword(6, true, 0x1234_5678_9abc_def0);
    assert!(!machine.cop1.write_fcsr(0x1004)); // previous Inexact cause and flag
    let mut reference = copy(&machine);
    let start = machine.cpu.time.ticks();
    assert_eq!(
        machine.run_native_block(&budget(8), 0, &mut engine),
        Some((2, None))
    );
    assert_eq!(machine.cpu.time.ticks(), start + 2);
    // The refused multiply has not consumed the load's wait.
    assert_eq!(machine.cpu_stall.unwrap().pending, 1);
    assert_eq!(machine.cpu.pc, VirtualAddress(LOOP_PC.0 + 8));
    assert_eq!(machine.cop1.fcsr(), 0x1004);
    assert_eq!(machine.cop1.read_doubleword(6, true), 0x1234_5678_9abc_def0);
    assert_eq!(reference.run(budget(2)).retired, 2);
    assert_eq!(machine.state_digest(), reference.state_digest());
    let report = machine.run_native(budget(1), &mut engine);
    assert_eq!(report.retired, 0);
    assert_eq!(report.exit, ExecutionExit::FloatingPointExceptionDelivered);
    assert_eq!(machine.cpu_stall.unwrap().pending, 6);
    assert_eq!(machine.cop1.fcsr(), 0x2_0004);
    assert_eq!(machine.cop1.read_doubleword(6, true), 0x1234_5678_9abc_def0);
    let exception = machine.exception_registers().unwrap();
    assert_eq!(exception.epc, VirtualAddress(LOOP_PC.0 + 8));
    assert_eq!(exception.cause & 0x8000_007c, 15 << 2);
    assert_eq!(report, reference.run(budget(1)));
    assert_eq!(machine.state_digest(), reference.state_digest());
}

#[test]
fn native_hot_cop1_rounds_a_halfway_product_and_retries_enabled_inexact() {
    let (hot, mut engine) = warm();
    // In paired mode f3 as fs reads f2's low word. The other input is
    // 2.5, so the product is 2.5 plus exactly 2.5 single ULPs.
    for (mode, expected) in [(0, 0x4020_0002), (2, 0x4020_0003), (0x80, 0)] {
        let mut machine = copy(&hot);
        machine.device_deadlines = machine.next_device_deadlines();
        machine.cop0.as_mut().unwrap().status &= !FR;
        machine.cop1.write_word(2, true, 0x3f80_0002);
        machine.cop1.write_doubleword(6, true, u64::MAX);
        let original = 0x0080_0010 | mode; // condition and sticky Overflow
        assert!(!machine.cop1.write_fcsr(original));
        let mut reference = copy(&machine);
        let start = machine.cpu.time.ticks();
        let before = engine.stats();
        let count = if mode == 0x80 { 2 } else { 8 };
        assert_eq!(
            machine.run_native_block(&budget(8), 0, &mut engine),
            Some((count, None))
        );
        assert_eq!(engine.stats().retired - before.retired, count);
        assert_eq!(reference.run(budget(count)).retired, count);
        assert_eq!(machine.state_digest(), reference.state_digest());
        if mode == 0x80 {
            assert_eq!(machine.cpu.time.ticks(), start + 2);
            assert_eq!(machine.cop1.fcsr(), original);
            assert_eq!(machine.cop1.read_doubleword(6, true), u64::MAX);
            let report = machine.run_native(budget(1), &mut engine);
            assert_eq!(report.exit, ExecutionExit::FloatingPointExceptionDelivered);
            assert_eq!(report.retired, 0);
            assert_eq!(machine.cop1.fcsr(), original | 0x1000);
            assert_eq!(machine.cop1.read_doubleword(6, true), u64::MAX);
            assert_eq!(report, reference.run(budget(1)));
            assert_eq!(machine.state_digest(), reference.state_digest());
        } else {
            // The later exact add and subtract clear Cause but leave Inexact sticky.
            assert_eq!(machine.cpu.time.ticks(), start + 17);
            assert_eq!(machine.cop1.read_doubleword(6, true), expected);
            assert_eq!(machine.cop1.read_doubleword(12, true), expected);
            assert_eq!(machine.cop1.fcsr(), original | 4);
        }
    }
}

#[test]
fn native_hot_cop1_forwards_negative_zero_and_subtracts_it_from_itself() {
    let (mut machine, mut engine) = warm();
    // The paired fs reads the low word of f2. Load 2.5 into f4 as usual.
    machine.cop0.as_mut().unwrap().status &= !FR;
    machine.cop1.write_word(2, true, 0x8000_0000);
    assert!(!machine.cop1.write_fcsr(0x0080_1014));
    let mut reference = copy(&machine);
    let start = machine.cpu.time.ticks();
    let before = engine.stats().retired;
    assert_eq!(
        machine.run_native_block(&budget(8), 0, &mut engine),
        Some((8, None))
    );
    assert_eq!(engine.stats().retired - before, 8);
    // A zero makes both the product and its doubled sum short.
    // Count both FPR dependencies and the store-to-load interlock.
    assert_eq!(machine.cpu.time.ticks(), start + 13);
    assert_eq!(machine.cpu_stall.unwrap().pending, 1);
    assert_eq!(machine.cop1.read_doubleword(6, true), 0x8000_0000);
    assert_eq!(machine.cop1.read_word(10, true), 0x8000_0000);
    assert_eq!(machine.cop1.read_doubleword(12, true), 0);
    assert_eq!(machine.cop1.fcsr(), 0x0080_0014);
    assert_eq!(reference.run(budget(8)).retired, 8);
    assert_eq!(machine.state_digest(), reference.state_digest());
}

#[test]
fn native_hot_cop1_rechecks_usability_and_reserves_the_elapsed_clocks() {
    for disabled in [false, true] {
        let (mut machine, mut engine) = warm();
        if disabled {
            machine.cop0.as_mut().unwrap().status &= !CU1;
        }
        let mut reference = copy(&machine);
        let at = GuestTime::from_ticks(machine.cpu.time.ticks() + 9);
        let request = RunRequest {
            event_at: (!disabled).then_some(at),
            ..budget(8)
        };
        let before = engine.stats();
        assert_eq!(machine.run_native_block(&request, 0, &mut engine), None);
        assert_eq!(machine.state_digest(), reference.state_digest());
        assert_eq!(engine.stats().entries, before.entries);
        if disabled {
            assert_eq!(
                engine.stats().unsupported_region,
                before.unsupported_region + 1
            );
        } else {
            assert_eq!(
                engine.stats().observation_boundary,
                before.observation_boundary + 1
            );
        }
        let report = machine.run_native(request, &mut engine);
        if disabled {
            assert_eq!(report.exit, ExecutionExit::Cop1UnusableDelivered);
            assert_eq!(report.retired, 0);
            assert_eq!(machine.cpu_stall.unwrap().pending, 4);
        } else {
            assert_eq!(report.exit, ExecutionExit::EventDue { at });
            assert_eq!(report.retired, 4);
            // ADD has just issued after the f4 and multiply waits.
            assert_eq!(machine.cpu_stall.unwrap().pending, 3);
            assert_eq!(machine.cpu_stall.unwrap().cop1_result, Some(8));
        }
        assert_eq!(report, reference.run(request));
        assert_eq!(machine.state_digest(), reference.state_digest());
    }
}

#[test]
fn native_hot_cop1_prices_consecutive_lwc1s_and_the_selected_slot_successor() {
    let mut machine = boot_payload_at(
        &[
            0x3c02_8000,
            0x3442_0000 | BASE,
            0x8c40_0000, // lw zero,0(v0)
            0,
            0,
            0,
            0,
            0,
            0xc442_0000, // lwc1 f2,0(v0)
            0xc442_0004, // lwc1 f2,4(v0)
            0x4403_1000, // mfc1 v1,f2
            0x24e7_0001, // addiu a3,a3,1
            0x1465_fffb, // bne v1,a1,loop
            0xc442_0000, // lwc1 f2,0(v0) before next lap
        ],
        VirtualAddress(LOOP_PC.0 - 32),
    );
    machine
        .record_test_write(PhysicalAddress(BASE + 3), 17)
        .unwrap();
    machine
        .record_test_write(PhysicalAddress(BASE + 7), 42)
        .unwrap();
    machine.cop0.as_mut().unwrap().status = CU1 | FR;
    assert_eq!(machine.run(budget(8)).retired, 8);
    let mut engine = NativeCpu::default();
    machine.cpu.gpr[5] = 0;
    let n = 6 * 8192;
    assert_eq!(machine.run_native(budget(n), &mut engine).retired, n);
    assert_eq!(machine.cpu.pc, LOOP_PC);
    super::finish_backedge_wait(&mut machine, 1);
    let hot = machine.snapshot();
    for taken in [true, false] {
        machine.restore(&hot);
        machine.device_deadlines = machine.next_device_deadlines();
        machine.cpu.gpr[5] = if taken { 0 } else { 42 };
        let mut reference = copy(&machine);
        let before = engine.stats().retired;
        let start = machine.cpu.time.ticks();
        assert_eq!(
            machine.run_native_block(&budget(6), 0, &mut engine),
            Some((
                6,
                Some(super::DelaySlot {
                    branch_pc: VirtualAddress(LOOP_PC.0 + 16),
                    resume_pc: if taken {
                        LOOP_PC
                    } else {
                        VirtualAddress(LOOP_PC.0 + 24)
                    },
                })
            ))
        );
        assert_eq!(engine.stats().retired - before, 6);
        assert_eq!(machine.cpu.time.ticks() - start, 8); // two internal waits
        assert_eq!(machine.cpu_stall.unwrap().pending, u32::from(taken));
        assert_eq!(machine.cpu.gpr[3], 42);
        assert_eq!(machine.cop1.read_word(2, true), 17);
        assert_eq!(reference.run(budget(6)).retired, 6);
        assert_eq!(machine.state_digest(), reference.state_digest());
    }
}

#[test]
fn native_hot_cop1_backedge_accounts_for_mixed_latencies_and_the_final_slot() {
    // Each pair adds 1.5 * 2.5 then 2 * 2.5 to the running sum.
    let mut warm = boot_payload_at(
        &[
            0x3c02_8000,
            0x3442_0000 | BASE,
            0x0040_5021, // addu t2, v0, zero
            0x8c40_0000, // lw zero, 0(v0)
            0x240b_2003, // addiu t3, zero, 8195
            0,
            0,
            0,
            0xc542_0000, // lwc1 f2, 0(t2)
            0xc444_0008, // lwc1 f4, 8(v0)
            0x4604_1202, // mul.s f8, f2, f4
            0x4608_3180, // add.s f6, f6, f8
            0xe446_000c, // swc1 f6, 12(v0)
            0xc446_000c, // lwc1 f6, 12(v0)
            0x256b_ffff, // addiu t3, t3, -1
            0x1560_fff8, // bne t3, zero, loop
            0x394a_0004, // xori t2, t2, 4
        ],
        VirtualAddress(LOOP_PC.0 - 32),
    );
    for (i, byte) in [0x3fc0_0000_u32, 0x4000_0000, 0x4020_0000]
        .into_iter()
        .flat_map(u32::to_be_bytes)
        .enumerate()
    {
        warm.record_test_write(PhysicalAddress(BASE + i as u32), byte)
            .unwrap();
    }
    warm.cop0.as_mut().unwrap().status = CU1 | FR;
    warm.cop1.write_word(6, true, 0);
    assert_eq!(warm.run(budget(8)).retired, 8);
    let mut engine = NativeCpu::default();
    assert_eq!(
        warm.run_native(budget(9 * 8192), &mut engine).retired,
        9 * 8192
    );
    assert_eq!(warm.cpu.pc, LOOP_PC);
    assert_eq!(warm.cop1.read_word(6, true), 0x470c_0000); // 35,840
    let mut reference = copy(&warm);
    let start = warm.cpu.time.ticks();
    let before = engine.stats();
    // Two passes would reach the event. Only one can run here.
    let limit = RunRequest {
        event_at: Some(GuestTime::from_ticks(start + 33)),
        ..budget(36)
    };
    let again = super::DelaySlot {
        branch_pc: VirtualAddress(LOOP_PC.0 + 28),
        resume_pc: LOOP_PC,
    };
    assert_eq!(
        warm.run_native_block(&limit, 0, &mut engine),
        Some((9, Some(again)))
    );
    assert_eq!(warm.cpu.time.ticks(), start + 18);
    assert_eq!(reference.run(budget(9)).retired, 9);
    assert_eq!(warm.state_digest(), reference.state_digest());
    let exit = super::DelaySlot {
        branch_pc: VirtualAddress(LOOP_PC.0 + 28),
        resume_pc: VirtualAddress(LOOP_PC.0 + 36),
    };
    assert_eq!(
        warm.run_native_block(&budget(36), 0, &mut engine),
        Some((18, Some(exit)))
    );
    // Nine issues, one load wait, three for the dependent ADD,
    // one for SWC1 to LWC1 and four or one for MUL give 18, 15, 18.
    assert_eq!(warm.cpu.time.ticks(), start + 51);
    assert_eq!(warm.cop1.read_word(6, true), 0x470c_0c80); // 35,852.5
    assert_eq!(warm.cpu.gpr[10], 0xffff_ffff_8000_2804);
    assert_eq!(warm.cpu.gpr[11], 0);
    assert_eq!(engine.stats().entries - before.entries, 2);
    assert_eq!(engine.stats().reads - before.reads, 9);
    assert_eq!(engine.stats().writes - before.writes, 3);
    assert_eq!(reference.run(budget(18)).retired, 18);
    assert_eq!(warm.state_digest(), reference.state_digest());
}

#[test]
fn native_hot_cop1_carries_a_double_result_from_a_slot_and_replays_a_trap_there() {
    let mut machine = super::boot_payload(&[
        0x2408_2003, // addiu t0, zero, 8195
        0,
        0,
        0,
        0,
        0,
        0,
        0,
        0x4624_3200, // add.d f8, f6, f4
        0x2508_ffff, // addiu t0, t0, -1
        0,
        0,
        0x1500_fffb, // bne t0, zero, loop
        0x4624_1183, // div.d f6, f2, f4
    ]);
    machine.cop0.as_mut().unwrap().status = CU1 | FR;
    machine.cop1.write_doubleword(2, true, 6.0_f64.to_bits());
    machine.cop1.write_doubleword(4, true, 3.0_f64.to_bits());
    machine.cop1.write_doubleword(6, true, 2.0_f64.to_bits());
    let mut engine = NativeCpu::default();
    assert_eq!(
        machine.run_native(budget(6 * 8192), &mut engine).retired,
        6 * 8192
    );
    super::finish_backedge_wait(&mut machine, 57);
    assert_eq!(machine.cpu_stall.unwrap().cop1_result, Some(6));
    machine.cop1.write_doubleword(8, true, 0);
    machine.cop1.write_doubleword(4, true, 10.0_f64.to_bits());
    assert!(!machine.cop1.write_fcsr(2)); // toward positive infinity
    let mut reference = copy(&machine);
    let start = machine.cpu.time.ticks();
    let slot = super::DelaySlot {
        branch_pc: VirtualAddress(LOOP_PC.0 + 16),
        resume_pc: LOOP_PC,
    };
    // The entry ADD consumes the slot's f6. The following DIV leaves a
    // fresh producer and its 57 remaining clocks at the branch target.
    assert_eq!(
        machine.run_native_block(&budget(12), 0, &mut engine),
        Some((6, Some(slot)))
    );
    assert_eq!(machine.cpu.time.ticks(), start + 9);
    assert_eq!(machine.cop1.read_doubleword(8, true), 12.0_f64.to_bits());
    // 6/10 lies strictly between the two binary64 values ending in
    // ...3333 and ...3334. Upward rounding sets Inexact cause and flag.
    let quotient = 0x3fe3_3333_3333_3334;
    assert_eq!(machine.cop1.read_doubleword(6, true), quotient);
    assert_eq!(machine.cop1.fcsr(), 0x1006);
    assert_eq!(machine.cpu_stall.unwrap().pending, 57);
    assert_eq!(machine.cpu_stall.unwrap().cop1_result, Some(6));
    assert_eq!(reference.run(budget(6)).retired, 6);
    assert_eq!(machine.state_digest(), reference.state_digest());

    super::finish_backedge_wait(&mut machine, 57);
    machine.cop1.write_doubleword(4, true, 0);
    assert!(!machine.cop1.write_fcsr(0x400)); // enable Divide by Zero
    let mut reference = copy(&machine);
    let start = machine.cpu.time.ticks();
    assert_eq!(
        machine.run_native_block(&budget(12), 0, &mut engine),
        Some((5, None))
    );
    assert_eq!(machine.cpu.time.ticks(), start + 7);
    assert_eq!(machine.cpu.pc, VirtualAddress(LOOP_PC.0 + 20));
    assert_eq!(machine.cpu.delay_slot, Some(slot));
    assert_eq!(machine.cop1.fcsr(), 0x400);
    assert_eq!(machine.cop1.read_doubleword(6, true), quotient);
    assert_eq!(reference.run(budget(5)).retired, 5);
    assert_eq!(machine.state_digest(), reference.state_digest());

    let mut resumed = copy(&machine);
    let report = resumed.run_native(budget(1), &mut engine);
    assert_eq!(report.exit, ExecutionExit::FloatingPointExceptionDelivered);
    assert_eq!(report.retired, 0);
    let exception = resumed.exception_registers().unwrap();
    assert_eq!(exception.epc, slot.branch_pc);
    assert_eq!(exception.cause & 0x8000_007c, 0x8000_003c);
    assert_eq!(resumed.cop1.fcsr(), 0x8400);
    assert_eq!(resumed.cpu_stall.unwrap().pending, 6);
    assert_eq!(report, reference.run(budget(1)));
    assert_eq!(resumed.state_digest(), reference.state_digest());
}

#[test]
fn native_hot_cop1_retires_a_four_word_return_and_preserves_a_cold_reload() {
    super::refuse_fills();
    let caller = VirtualAddress(LOOP_PC.0 + 16);
    let mut machine = boot_payload_at(
        &[
            0x3c02_8000, // lui v0, 0x8000
            0x3442_0000 | BASE,
            0x0040_1825, // or v1, v0, zero
            0x8c40_0000, // lw zero, 0(v0)
            0x2408_0000, // addiu t0, zero, 0
            0,
            0,
            0,
            0xe442_0000, // swc1 f2, 0(v0)
            0xc463_0000, // lwc1 f3, 0(v1)
            0x03e0_0008, // jr ra
            0x2508_0001, // addiu t0, t0, 1
            0x0800_0108, // j loop
            0,
        ],
        VirtualAddress(LOOP_PC.0 - 32),
    );
    machine.cop0.as_mut().unwrap().status = CU1 | FR;
    machine.cpu.gpr[31] = caller.0;
    assert_eq!(machine.run(budget(8)).retired, 8);
    let mut engine = NativeCpu::default();
    let warmup = 6 * 8192;
    assert_eq!(
        machine.run_native(budget(warmup), &mut engine).retired,
        warmup
    );
    assert_eq!(machine.cpu.pc, LOOP_PC);

    let stored = 0x89ab_cdef_u32;
    machine.cop1.write_word(2, true, stored);
    machine.cop1.write_word(3, true, 0);
    let mut cold = copy(&machine);
    cold.device_deadlines = cold.next_device_deadlines();
    let mut reference = copy(&machine);
    let start = machine.cpu.time.ticks();
    let before = engine.stats();
    let slot = super::DelaySlot {
        branch_pc: VirtualAddress(LOOP_PC.0 + 8),
        resume_pc: caller,
    };
    assert_eq!(
        machine.run_native_block(&budget(4), 0, &mut engine),
        Some((4, Some(slot)))
    );
    assert_eq!(machine.cpu.time.ticks(), start + 5);
    assert_eq!(machine.cpu.pc, caller);
    assert_eq!(machine.cpu.gpr[8], cold.cpu.gpr[8] + 1);
    assert_eq!(machine.cop1.read_word(3, true), stored);
    assert_eq!(engine.stats().retired - before.retired, 4);
    assert_eq!(engine.stats().reads - before.reads, 1);
    assert_eq!(engine.stats().writes - before.writes, 1);
    assert_eq!(reference.run(budget(4)).retired, 4);
    assert_eq!(machine.state_digest(), reference.state_digest());

    // A cacheable miss still owes the store's data port interlock.
    cold.cpu.gpr[3] += 32;
    let mut reference = copy(&cold);
    assert_eq!(
        cold.run_native_block(&budget(4), 0, &mut engine),
        Some((1, None))
    );
    assert_eq!(cold.cpu.pc, VirtualAddress(LOOP_PC.0 + 4));
    assert_eq!(cold.cpu.time.ticks(), start + 1);
    assert_eq!(cold.cpu_stall.unwrap().pending, 1);
    assert_eq!(cold.cop1.read_word(3, true), 0);
    check_dirty_cache_bytes(&mut cold, BASE, &stored.to_be_bytes());
    assert_eq!(reference.run(budget(1)).retired, 1);
    assert_eq!(cold.state_digest(), reference.state_digest());
    assert_eq!(
        cold.run_native(budget(3), &mut engine),
        reference.run(budget(3))
    );
    assert_eq!(cold.state_digest(), reference.state_digest());
}
