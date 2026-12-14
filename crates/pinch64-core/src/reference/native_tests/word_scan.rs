// SPDX-License-Identifier: GPL-3.0-or-later

use super::{
    Access, DelaySlot, ExecutionExit, GuestTime, LOOP_PC, Machine, NativeCpu, PhysicalAddress,
    RunReport, RunRequest, VirtualAddress, boot_payload_at, budget, cached_address, copy,
};

const SOURCE: u32 = 0x2604;
const NEGATIVE: u32 = 0x8000_0023;
const INPUT: [u32; 7] = [
    0x1020_3040,
    0x2030_4050,
    0x3040_5060,
    0x4050_6070,
    0x5060_7080,
    0x6070_8090,
    NEGATIVE,
];
const BRANCH: VirtualAddress = VirtualAddress(LOOP_PC.0 + 12);
const SLOT: VirtualAddress = VirtualAddress(LOOP_PC.0 + 16);
const END: VirtualAddress = VirtualAddress(LOOP_PC.0 + 20);
const BACKEDGE: DelaySlot = DelaySlot {
    branch_pc: BRANCH,
    resume_pc: LOOP_PC,
};

fn boot_scan() -> Machine {
    let mut machine = boot_payload_at(
        &[
            0x3c04_8000,          // lui a0, 0x8000
            0x3484_0000 | SOURCE, // ori a0, a0, source
            0x2405_0000,          // addiu a1, zero, 0
            0x2406_0000,          // addiu a2, zero, 0
            0x8c80_0000,          // lw zero, 0(a0), warm the source line
            0x8c80_000c,          // lw zero, 12(a0), warm the next line
            0,
            0,
            0x8c82_0000, // loop: lw v0, 0(a0)
            0x24a5_0001, // addiu a1, a1, 1
            0x00c2_102a, // slt v0, a2, v0
            0x1440_fffc, // bne v0, zero, loop
            0x2484_0004, // addiu a0, a0, 4, on both outcomes
            0,
        ],
        VirtualAddress(LOOP_PC.0 - 32),
    );
    for (offset, byte) in INPUT.into_iter().flat_map(u32::to_be_bytes).enumerate() {
        machine
            .record_test_write(PhysicalAddress(SOURCE + offset as u32), byte)
            .unwrap();
    }
    assert_eq!(machine.run(budget(8)).retired, 8);
    let registers = machine.cpu.gpr;
    // Fetch the loop's I-cache line, then restore the registers at the head.
    assert_eq!(machine.run(budget(5)).retired, 5);
    assert_eq!(machine.cpu.pc, LOOP_PC);
    assert_eq!(machine.cpu_stall.unwrap().pending, 0);
    machine.cpu.gpr = registers;
    machine
}

#[test]
fn native_word_scan_sign_extends_and_commits_the_fallthrough_slot() {
    let mut machine = boot_scan();
    let third = PhysicalAddress(SOURCE + 8);
    machine
        .dcache
        .as_mut()
        .unwrap()
        .hit_mut(cached_address(third.0), third)
        .unwrap()
        .write(third, &NEGATIVE.to_be_bytes());
    let mut reference = copy(&machine);
    let mut ir = copy(&machine);
    let mut native = NativeCpu::default();
    let now = machine.cpu.time.ticks();
    let finish = RunRequest {
        stop_at: Some(END),
        ..budget(100)
    };
    // SLT sees the dirty cached negative word on the third row. The independent
    // ADDIU immediately after LW avoids a load interlock.
    let expected = RunReport {
        exit: ExecutionExit::ReachedPc,
        retired: 15,
    };
    assert_eq!(machine.run_native(finish, &mut native), expected);
    assert_eq!(reference.run(finish), expected);
    assert_eq!(ir.run_integer_ir(finish).run, expected);
    let stats = native.stats();
    assert_eq!((stats.entries, stats.retired, stats.reads), (1, 10, 2));
    let cpu = machine.observe_cpu();
    assert_eq!(cpu.time.ticks(), now + 15);
    assert_eq!(cpu.pc, END);
    assert_eq!(cpu.delay_slot, None);
    assert_eq!(cpu.register(2), Some(0));
    assert_eq!(cpu.register(4), Some(cached_address(SOURCE + 12).0));
    assert_eq!(cpu.register(5), Some(3));
    assert_eq!(machine.observe_word(third), Some(INPUT[2]));
    assert_eq!(machine.state_digest(), reference.state_digest());
    assert_eq!(machine.state_digest(), ir.state_digest());
}

#[test]
fn native_word_scan_caps_the_batch_at_a_line_and_resumes_a_pending_slot() {
    let mut machine = boot_scan();
    let mut reference = copy(&machine);
    let mut ir = copy(&machine);
    let mut native = NativeCpu::default();
    let now = machine.cpu.time.ticks();
    // Offsets four, eight and twelve fit on the first line. The next line
    // already hits, so only the line limit can end a direct batch here.
    assert_eq!(
        machine.try_native_loop(&budget(100), 0, BACKEDGE, &mut native),
        Some(15)
    );
    assert_eq!(reference.run(budget(15)).retired, 15);
    assert_eq!(ir.run_integer_ir(budget(15)).run.retired, 15);
    assert_eq!(native.stats().reads, 3);
    let cpu = machine.observe_cpu();
    assert_eq!(cpu.time.ticks(), now + 15);
    assert_eq!(cpu.pc, LOOP_PC);
    assert_eq!(cpu.delay_slot, None);
    assert_eq!(cpu.register(4), Some(cached_address(SOURCE + 12).0));
    assert_eq!(cpu.register(5), Some(3));
    assert_eq!(machine.state_digest(), reference.state_digest());
    assert_eq!(machine.state_digest(), ir.state_digest());

    // Three more rows and the terminating branch fit before the event.
    let at = GuestTime::from_ticks(now + 34);
    let event = RunRequest {
        event_at: Some(at),
        ..budget(100)
    };
    let expected = RunReport {
        exit: ExecutionExit::EventDue { at },
        retired: 19,
    };
    assert_eq!(machine.run_native(event, &mut native), expected);
    assert_eq!(reference.run(event), expected);
    assert_eq!(ir.run_integer_ir(event).run, expected);
    assert_eq!(native.stats().reads, 5);
    let cpu = machine.observe_cpu();
    assert_eq!(cpu.time, at);
    assert_eq!(cpu.pc, SLOT);
    assert_eq!(
        cpu.delay_slot,
        Some(DelaySlot {
            branch_pc: BRANCH,
            resume_pc: END,
        })
    );
    assert_eq!(cpu.register(4), Some(cached_address(SOURCE + 24).0));
    assert_eq!(cpu.register(5), Some(7));
    assert_eq!(machine.state_digest(), reference.state_digest());
    assert_eq!(machine.state_digest(), ir.state_digest());

    let finish = RunRequest {
        stop_at: Some(END),
        ..budget(100)
    };
    let expected = RunReport {
        exit: ExecutionExit::ReachedPc,
        retired: 1,
    };
    assert_eq!(machine.run_native(finish, &mut native), expected);
    assert_eq!(reference.run(finish), expected);
    assert_eq!(ir.run_integer_ir(finish).run, expected);
    let cpu = machine.observe_cpu();
    assert_eq!(cpu.time.ticks(), now + 35);
    assert_eq!(cpu.delay_slot, None);
    assert_eq!(cpu.register(4), Some(cached_address(SOURCE + 28).0));
    assert_eq!(cpu.register(5), Some(7));
    assert_eq!(machine.state_digest(), reference.state_digest());
    assert_eq!(machine.state_digest(), ir.state_digest());
}

#[test]
fn native_word_scan_refuses_a_misaligned_load_before_retirement() {
    let mut machine = boot_scan();
    let address = cached_address(SOURCE + 1);
    machine.cpu.gpr[4] = address.0;
    machine.cop0.as_mut().unwrap().status &= !7;
    let mut reference = copy(&machine);
    let mut ir = copy(&machine);
    let mut native = NativeCpu::default();
    assert_eq!(
        machine.try_native_loop(&budget(100), 0, BACKEDGE, &mut native),
        None
    );
    let stats = native.stats();
    assert_eq!((stats.data_guard, stats.retired, stats.reads), (1, 0, 0));
    assert_eq!(machine.state_digest(), reference.state_digest());

    let expected = RunReport {
        exit: ExecutionExit::AddressErrorDelivered {
            address,
            access: Access::Load,
        },
        retired: 0,
    };
    assert_eq!(machine.run_native(budget(100), &mut native), expected);
    assert_eq!(reference.run(budget(100)), expected);
    assert_eq!(ir.run_integer_ir(budget(100)).run, expected);
    let cop0 = machine.cop0.as_ref().unwrap();
    assert_eq!(cop0.bad_vaddr, address);
    assert_eq!(cop0.epc, LOOP_PC);
    assert_eq!(cop0.cause & 0x8000_007c, 0x10);
    assert_eq!(machine.state_digest(), reference.state_digest());
    assert_eq!(machine.state_digest(), ir.state_digest());
}
