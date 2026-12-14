// SPDX-License-Identifier: GPL-3.0-or-later

use super::{
    Access, DelaySlot, ExecutionExit, GuestTime, LOOP_PC, Machine, NativeCpu, PhysicalAddress,
    RunReport, RunRequest, VirtualAddress, boot_payload_at, budget, cached_address,
    check_dirty_cache_bytes, copy,
};

const SOURCE: u32 = 0x240a;
const OVERLAP: u32 = SOURCE + 2;
const DESTINATION: u32 = 0x244a;
const INPUT: [u8; 18] = [
    0x80, 0xf1, 0x32, 0x43, 0x54, 0x65, 0x76, 0x87, 0x98, 0xab, 0xcd, 0xef, 0x01, 0x23, 0x81, 0x23,
    0x45, 0x67,
];
const BRANCH: VirtualAddress = VirtualAddress(LOOP_PC.0 + 20);
const SLOT: VirtualAddress = VirtualAddress(BRANCH.0 + 4);
const END: VirtualAddress = VirtualAddress(SLOT.0 + 4);

fn boot_halfword_copy(destination: u32, source_stride: u32) -> Machine {
    let mut machine = boot_payload_at(
        &[
            0x3c0a_8000,                          // lui t2, 0x8000
            0x354a_0000 | SOURCE,                 // ori t2, t2, source
            0x2544_0000 | (destination - SOURCE), // addiu a0, t2, distance
            0x2403_0004,                          // addiu v1, zero, 4
            0x9540_0000,                          // lhu zero, 0(t2)
            0x9540_0006,                          // lhu zero, 6(t2)
            0x9480_0000,                          // lhu zero, 0(a0)
            0x9480_0006,                          // lhu zero, 6(a0)
            0x8546_0000,                          // loop: lh a2, 0(t2)
            0x2442_0001,                          // addiu v0, v0, 1
            0x0043_282a,                          // slt a1, v0, v1
            0x2484_0002,                          // addiu a0, a0, 2
            0x254a_0000 | source_stride,          // addiu t2, t2, stride
            0x14a0_fffa,                          // bne a1, zero, loop
            0xa486_fffe,                          // sh a2, -2(a0)
            0,
        ],
        VirtualAddress(LOOP_PC.0 - 32),
    );
    for (start, bytes) in [(SOURCE, &INPUT[..]), (DESTINATION - 2, &[0x55; 20][..])] {
        for (offset, &byte) in bytes.iter().enumerate() {
            machine
                .record_test_write(PhysicalAddress(start + offset as u32), byte)
                .unwrap();
        }
    }
    assert_eq!(machine.run(budget(8)).retired, 8);
    assert_eq!(machine.observe_cpu().pc, LOOP_PC);
    machine.cpu.gpr[2] = (-4i64) as u64;
    machine
}

#[test]
fn native_halfword_copy_sign_extends_the_load_and_executes_the_fallthrough_slot() {
    let mut machine = boot_halfword_copy(DESTINATION, 2);
    // Leave two iterations. The first reveals the backedge to the native runner.
    assert_eq!(machine.run(budget(42)).retired, 42);
    let mut reference = copy(&machine);
    let mut native = NativeCpu::default();
    let finish = RunRequest {
        stop_at: Some(END),
        ..budget(100)
    };
    let complete = RunReport {
        exit: ExecutionExit::ReachedPc,
        retired: 14,
    };
    assert_eq!(machine.run_native(finish, &mut native), complete);
    assert_eq!(reference.run(finish), complete);
    let stats = native.stats();
    assert_eq!(
        (stats.halfword_reads, stats.halfword_writes),
        (1, 1),
        "{stats:?}"
    );
    let cpu = machine.observe_cpu();
    assert_eq!(cpu.register(2), Some(4));
    assert_eq!(cpu.register(4), Some(cached_address(DESTINATION + 16).0));
    assert_eq!(cpu.register(5), Some(0));
    assert_eq!(cpu.register(6), Some(0xffff_ffff_ffff_8123));
    assert_eq!(cpu.register(10), Some(cached_address(SOURCE + 16).0));
    assert_eq!(cpu.delay_slot, None);
    check_dirty_cache_bytes(&mut machine, DESTINATION - 2, &[0x55; 2]);
    check_dirty_cache_bytes(&mut machine, DESTINATION, &INPUT[..16]);
    check_dirty_cache_bytes(&mut machine, DESTINATION + 16, &[0x55; 2]);
    assert_eq!(machine.state_digest(), reference.state_digest());
}

#[test]
fn native_halfword_copy_observes_forward_overlap_across_a_cache_line() {
    let mut machine = boot_halfword_copy(OVERLAP, 2);
    let mut reference = copy(&machine);
    let mut native = NativeCpu::default();
    let prefix = RunReport {
        exit: ExecutionExit::BudgetExhausted,
        retired: 14,
    };
    assert_eq!(machine.run_native(budget(14), &mut native), prefix);
    assert_eq!(reference.run(budget(14)), prefix);
    let first = native.stats();
    assert!(
        first.halfword_reads > 0 && first.halfword_writes > 0,
        "{first:?}"
    );
    let cpu = machine.observe_cpu();
    assert_eq!(cpu.pc, LOOP_PC);
    assert_eq!(cpu.delay_slot, None);
    assert_eq!(cpu.register(2), Some(0xffff_ffff_ffff_fffe));
    assert_eq!(cpu.register(5), Some(1));
    check_dirty_cache_bytes(&mut machine, OVERLAP, &[0x80, 0xf1, 0x80, 0xf1]);
    assert_eq!(machine.state_digest(), reference.state_digest());

    // Five further iterations complete. Each of the six LHs follows SH.
    // The eighth branch leaves its SH pending.
    let at = GuestTime::from_ticks(machine.observe_cpu().time.ticks() + 41 + 6);
    let event = RunRequest {
        event_at: Some(at),
        ..budget(100)
    };
    let stopped = RunReport {
        exit: ExecutionExit::EventDue { at },
        retired: 41,
    };
    assert_eq!(machine.run_native(event, &mut native), stopped);
    assert_eq!(reference.run(event), stopped);
    let stats = native.stats();
    assert!(
        stats.halfword_reads > first.halfword_reads
            && stats.halfword_writes > first.halfword_writes,
        "{stats:?}"
    );
    let cpu = machine.observe_cpu();
    assert_eq!(cpu.pc, SLOT);
    assert_eq!(
        cpu.delay_slot,
        Some(DelaySlot {
            branch_pc: BRANCH,
            resume_pc: END,
        })
    );
    assert_eq!(cpu.register(6), Some(0xffff_ffff_ffff_80f1));
    check_dirty_cache_bytes(&mut machine, OVERLAP, &[0x80, 0xf1].repeat(7));
    check_dirty_cache_bytes(&mut machine, OVERLAP + 14, &[0x45, 0x67]);
    assert_eq!(machine.state_digest(), reference.state_digest());

    let finish = RunRequest {
        stop_at: Some(END),
        ..budget(100)
    };
    let complete = RunReport {
        exit: ExecutionExit::ReachedPc,
        retired: 1,
    };
    assert_eq!(machine.run_native(finish, &mut native), complete);
    assert_eq!(reference.run(finish), complete);
    assert_eq!(machine.observe_cpu().delay_slot, None);
    check_dirty_cache_bytes(&mut machine, SOURCE, &[0x80, 0xf1].repeat(9));
    assert_eq!(
        machine.observe_bytes(PhysicalAddress(SOURCE), INPUT.len()),
        Some(&INPUT[..])
    );
    assert_eq!(machine.state_digest(), reference.state_digest());
}

#[test]
fn native_halfword_copy_rejects_a_different_source_stride() {
    let mut machine = boot_halfword_copy(DESTINATION, 4);
    let mut reference = copy(&machine);
    let mut native = NativeCpu::default();
    let prefix = RunReport {
        exit: ExecutionExit::BudgetExhausted,
        retired: 28,
    };
    assert_eq!(machine.run_native(budget(28), &mut native), prefix);
    assert_eq!(reference.run(budget(28)), prefix);
    let stats = native.stats();
    assert_eq!(
        (stats.halfword_reads, stats.halfword_writes),
        (0, 0),
        "{stats:?}"
    );
    assert!(stats.unsupported_region > 0, "{stats:?}");
    check_dirty_cache_bytes(
        &mut machine,
        DESTINATION,
        &[0x80, 0xf1, 0x54, 0x65, 0x98, 0xab, 0x01, 0x23],
    );
    assert_eq!(machine.state_digest(), reference.state_digest());
}

#[test]
fn native_halfword_copy_guards_a_misaligned_store_in_the_fallthrough_slot() {
    let mut machine = boot_halfword_copy(DESTINATION, 2);
    assert_eq!(machine.run(budget(7)).retired, 7);
    super::finish_backedge_wait(&mut machine, 1);
    machine.cpu.gpr[2] = 3;
    machine.cpu.gpr[4] += 1;
    machine.cop0.as_mut().unwrap().status &= !7;
    let mut reference = copy(&machine);
    let mut native = NativeCpu::default();
    let edge = DelaySlot {
        branch_pc: BRANCH,
        resume_pc: LOOP_PC,
    };
    assert_eq!(
        machine.try_native_loop(&budget(100), 0, edge, &mut native),
        None
    );
    let stats = native.stats();
    assert_eq!(stats.data_guard, 1, "{stats:?}");
    assert_eq!(machine.state_digest(), reference.state_digest());

    let fault = RunReport {
        exit: ExecutionExit::AddressErrorDelivered {
            address: cached_address(DESTINATION + 3),
            access: Access::Store,
        },
        retired: 6,
    };
    assert_eq!(machine.run_native(budget(100), &mut native), fault);
    assert_eq!(reference.run(budget(100)), fault);
    let cop0 = machine.cop0.as_ref().unwrap();
    assert_eq!(cop0.epc, BRANCH);
    assert_eq!(cop0.cause & 0x8000_007c, 0x8000_0014);
    check_dirty_cache_bytes(&mut machine, DESTINATION, &[0x80, 0xf1, 0x55, 0x55]);
    assert_eq!(machine.state_digest(), reference.state_digest());
}

#[test]
fn native_halfword_copy_renews_at_the_first_line_end() {
    // After one stepped iteration the source has two halfwords left.
    // Give the destination one or three, with seven iterations left.
    for (destination, room) in [(OVERLAP, 1), (DESTINATION - 2, 2)] {
        let mut machine = boot_halfword_copy(destination, 2);
        assert_eq!(machine.run(budget(7)).retired, 7);
        super::finish_backedge_wait(&mut machine, 1);
        let mut reference = copy(&machine);
        let mut native = NativeCpu::default();
        let edge = DelaySlot {
            branch_pc: BRANCH,
            resume_pc: LOOP_PC,
        };
        // Cross that first boundary by one iteration, requiring a fresh call.
        let iterations = room + 1;
        let retired = 7 * iterations;
        assert_eq!(
            machine.try_native_loop(&budget(retired), 0, edge, &mut native),
            Some(retired)
        );
        assert_eq!(native.stats().entries, 2);
        assert_eq!(native.stats().halfword_reads, iterations);
        assert_eq!(native.stats().halfword_writes, iterations);
        assert_eq!(reference.run(budget(retired)).retired, retired);
        assert_eq!(machine.state_digest(), reference.state_digest());
    }
}

#[test]
fn native_halfword_copy_branches_on_the_wrapped_word_during_backward_overlap() {
    let mut machine = boot_halfword_copy(SOURCE, 2);
    // Read one halfword ahead of each store. Both pointers start in the
    // same cache line, and only the source crosses it after two iterations.
    machine.cpu.gpr[10] = cached_address(SOURCE + 2).0;
    machine.cpu.gpr[2] = 0x7fff_fffe;
    machine.cpu.gpr[3] = 0x8000_0000;
    let mut reference = copy(&machine);
    let mut native = NativeCpu::default();

    // Discovery steps the first iteration. The generated ADDIU must sign
    // extend the wrapped word before SLT compares it with the 64-bit limit.
    // A wide add instead makes them equal and exits the loop.
    let prefix = RunReport {
        exit: ExecutionExit::BudgetExhausted,
        retired: 14,
    };
    assert_eq!(machine.run_native(budget(14), &mut native), prefix);
    assert_eq!(reference.run(budget(14)), prefix);
    let stats = native.stats();
    assert_eq!(
        (stats.halfword_reads, stats.halfword_writes),
        (1, 1),
        "{stats:?}"
    );
    let cpu = machine.observe_cpu();
    assert_eq!(cpu.register(2), Some(0xffff_ffff_8000_0000));
    assert_eq!(cpu.register(5), Some(1));
    assert_eq!(cpu.pc, LOOP_PC);
    assert_eq!(cpu.delay_slot, None);
    check_dirty_cache_bytes(&mut machine, SOURCE, &INPUT[2..6]);
    assert_eq!(machine.state_digest(), reference.state_digest());

    // The next load comes from the new line. Commit its store in the old one.
    let next = budget(7);
    assert_eq!(machine.run_native(next, &mut native), reference.run(next));
    assert_eq!(machine.observe_cpu().register(6), Some(0x7687));
    check_dirty_cache_bytes(&mut machine, SOURCE, &INPUT[2..8]);
    assert_eq!(machine.state_digest(), reference.state_digest());
}
