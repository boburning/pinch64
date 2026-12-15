// SPDX-License-Identifier: GPL-3.0-or-later

use super::{
    Access, DelaySlot, ExecutionExit, GuestTime, LOOP_PC, Machine, NativeCpu, PhysicalAddress,
    RunReport, RunRequest, VirtualAddress, boot_payload_at, budget, cached_address,
    check_dirty_cache_bytes, copy,
};

const SOURCE: u32 = 0x260e;
const TABLE: u32 = 0x3400;
const DESTINATION: u32 = 0x2700;
const SECOND_DESTINATION: u32 = 0x2980;
const LAST_DESTINATION: u32 = 0x2c00;
const BRANCH: VirtualAddress = VirtualAddress(LOOP_PC.0 + 24);
const SLOT: VirtualAddress = VirtualAddress(LOOP_PC.0 + 28);
const END: VirtualAddress = VirtualAddress(LOOP_PC.0 + 32);
const BACKEDGE: DelaySlot = DelaySlot {
    branch_pc: BRANCH,
    resume_pc: LOOP_PC,
};

fn boot_indexed_stream(warm_middle_lookup: bool) -> Machine {
    let mut machine = boot_with_advance(warm_middle_lookup, 0x2484_0280); // addiu a0, a0, 640
    super::finish_backedge_wait(&mut machine, 1);
    machine
}

fn boot_buffered_indexed_stream() -> Machine {
    let mut machine = boot_indexed_stream(true);
    machine.cpu.gpr[3] = cached_address(SOURCE).0;
    machine.cpu.gpr[4] = cached_address(DESTINATION).0 | 0x2000_0000;
    let now = machine.cpu.time.ticks();
    for tick in now - 4..now {
        assert_eq!(machine.store_buffer.post(tick, 8), 0);
    }
    machine
}

fn boot_with_advance(warm_middle_lookup: bool, advance: u32) -> Machine {
    let mut machine = boot_payload_at(
        &[
            0x9060_0000, // lbu zero, 0(v1) (source line)
            0x9060_0002, // lbu zero, 2(v1) (next source line)
            0x8cc0_000c, // lw zero, 12(a2) (table entry 3)
            if warm_middle_lookup {
                0x8cc0_0204 // lw zero, 516(a2) (table entry 0x81)
            } else {
                0x8cc0_2204 // lw zero, 8708(a2) (same cache index, different tag)
            },
            0x8cc0_03f0, // lw zero, 1008(a2) (table entry 0xfc)
            0x9080_0000, // lbu zero, 0(a0) (first store line)
            0x9080_0280, // lbu zero, 640(a0) (second store line)
            0x9080_2500, // lbu zero, 9472(a0) (same cache index as the final store)
            0x9062_0000, // loop: lbu v0, 0(v1)
            advance,
            0x0002_1080, // sll v0, v0, 2
            0x00c2_1021, // addu v0, a2, v0
            0x8c42_0000, // lw v0, 0(v0)
            0x2463_0001, // addiu v1, v1, 1
            0x1465_fff9, // bne v1, a1, loop
            0xa482_fd80, // sh v0, -640(a0)
            0,
        ],
        VirtualAddress(LOOP_PC.0 - 32),
    );
    for (address, bytes) in [
        (SOURCE, &[0x03, 0x81, 0xfc][..]),
        (0x340c, &[0x12, 0x34, 0x56, 0x78][..]),
        (0x3604, &[0x80, 0x00, 0x81, 0x23][..]),
        (0x37f0, &[0x00, 0x01, 0xab, 0xcd][..]),
        (DESTINATION, &[0x55; 4][..]),
        (SECOND_DESTINATION, &[0x55; 4][..]),
        (LAST_DESTINATION, &[0x55; 4][..]),
    ] {
        for (offset, &byte) in bytes.iter().enumerate() {
            machine
                .record_test_write(PhysicalAddress(address + offset as u32), byte)
                .unwrap();
        }
    }
    machine.cpu.gpr[3] = cached_address(SOURCE).0;
    machine.cpu.gpr[4] = cached_address(DESTINATION).0;
    machine.cpu.gpr[5] = cached_address(SOURCE + 3).0;
    machine.cpu.gpr[6] = cached_address(TABLE).0;
    // Warm the caches and execute the first iteration through its backedge.
    assert_eq!(machine.run(budget(16)).retired, 16);
    assert_eq!(machine.observe_cpu().pc, LOOP_PC);
    machine
}

fn check_indexed_entries(native: &NativeCpu, entries: u64) {
    let stats = native.stats();
    assert_eq!(
        (stats.entries, stats.retired, stats.byte_reads, stats.reads),
        (entries, 7 * entries, entries, entries),
        "{stats:?}"
    );
    assert_eq!(
        (stats.byte_writes, stats.halfword_writes, stats.writes),
        (0, 0, 0)
    );
}

#[test]
fn native_indexed_stream_commits_uncached_stores_on_both_branch_outcomes() {
    let mut machine = boot_indexed_stream(true);
    // A known row in the destination bank distinguishes a committed
    // direct store from a lookup that leaves the slot pending.
    machine
        .ri
        .as_mut()
        .unwrap()
        .read_fill(PhysicalAddress(0x3400), 0x3400);
    machine.cpu.gpr[4] |= 0x2000_0000; // KSEG1
    for address in [SECOND_DESTINATION, LAST_DESTINATION] {
        let halfword = address as usize / 2;
        machine.hidden_rdram.as_mut().unwrap().values_unrecorded()[halfword..halfword + 2].fill(2);
    }
    let now = machine.cpu.time.ticks();
    let mut reference = copy(&machine);
    let mut native = NativeCpu::default();
    assert_eq!(
        machine.try_native_loop(&budget(16), 0, BACKEDGE, &mut native),
        Some(16)
    );
    assert_eq!(reference.run(budget(16)).retired, 16);
    let stats = native.stats();
    assert_eq!((stats.entries, stats.iterations, stats.retired), (2, 2, 16));
    assert_eq!(
        (stats.byte_reads, stats.reads, stats.halfword_writes),
        (2, 2, 2)
    );
    let cpu = machine.observe_cpu();
    assert_eq!(cpu.time.ticks(), now + 16);
    assert_eq!(cpu.pc, END);
    assert_eq!(cpu.delay_slot, None);
    assert_eq!(cpu.register(2), Some(0x0001_abcd));
    assert_eq!(cpu.register(3), Some(cached_address(SOURCE + 3).0));
    assert_eq!(
        cpu.register(4),
        Some(cached_address(0x2e80).0 | 0x2000_0000)
    );
    for (address, bytes) in [
        (SECOND_DESTINATION, [0x81, 0x23, 0x55, 0x55]),
        (LAST_DESTINATION, [0xab, 0xcd, 0x55, 0x55]),
    ] {
        assert_eq!(
            machine.observe_bytes(PhysicalAddress(address), 4),
            Some(&bytes[..])
        );
        let mut hidden = [0; 2];
        assert!(machine.read_hidden_rdram_for_rdp(address, &mut hidden));
        assert_eq!(hidden, [3, 2]);
    }
    assert_eq!(machine.cpu_stall.unwrap().pending, 0);
    assert_eq!(machine.state_digest(), reference.state_digest());
}

#[test]
fn resident_lookups_survive_moving_the_backing_chip_but_stores_follow_it() {
    let mut machine = boot_indexed_stream(true);
    // The two source bytes (0x81, 0xfc) and both table words are
    // already resident under their original physical tags.
    super::relocate_first_chip(&mut machine);
    let map = machine.rdram_map();
    assert!(map.unanswered(PhysicalAddress(SOURCE + 1), 1));
    assert!(map.unanswered(PhysicalAddress(TABLE + 0x204), 4));
    // KSEG1 stores now have to use the relocated physical address.
    machine.cpu.gpr[4] = 0xffff_ffff_a040_0000 + u64::from(SECOND_DESTINATION);
    let mut stepped = copy(&machine);
    let mut batch = copy(&machine);
    // The direct probe bypasses dispatch after restore.
    batch.device_deadlines = batch.next_device_deadlines();
    let request = budget(16);
    let start = machine.cpu.time.ticks();
    assert_eq!(stepped.run_integer_ir(request).run.retired, 16);
    assert_eq!(stepped.cpu.time.ticks(), start + 16);
    assert_eq!(stepped.cpu.pc, END);
    assert_eq!(stepped.cpu.gpr[2], 0x0001_abcd);
    for (backing, half) in [
        (SECOND_DESTINATION, [0x81, 0x23]),
        (LAST_DESTINATION, [0xab, 0xcd]),
    ] {
        assert_eq!(&stepped.ram[backing as usize..][..2], &half);
    }
    let mut native = NativeCpu::default();
    let generated = machine.try_native_loop(&request, 0, BACKEDGE, &mut native);
    let batched = batch.run_store_loop(&request, 0, BACKEDGE, &mut Default::default());
    assert_eq!((generated, batched), (Some(16), Some(16)));
    assert_eq!(native.stats().retired, 16);
    assert_eq!(machine.state_digest(), stepped.state_digest());
    assert_eq!(batch.state_digest(), stepped.state_digest());
}

#[test]
fn native_indexed_stream_pays_only_interior_buffer_waits_before_exit() {
    let mut machine = boot_buffered_indexed_stream();
    // Give the dirty cached alias a different value from the first SH.
    let dst = PhysicalAddress(DESTINATION);
    machine
        .dcache
        .as_mut()
        .unwrap()
        .hit_mut(cached_address(DESTINATION), dst)
        .unwrap()
        .write(dst, &[0x12, 0x34]);
    let now = machine.cpu.time.ticks();
    let request = RunRequest {
        event_at: Some(GuestTime::from_ticks(now + 32)),
        ..budget(24)
    };
    let mut reference = copy(&machine);
    let mut native = NativeCpu::default();
    assert_eq!(
        machine.try_native_loop(&request, 0, BACKEDGE, &mut native),
        Some(24)
    );
    assert_eq!(
        reference.run_integer_ir(request).run,
        RunReport {
            exit: ExecutionExit::BudgetExhausted,
            retired: 24,
        }
    );
    // At +7, +15, +30 the oldest SD has 14, 34, 40 half clocks
    // left. Outside the 21-half-clock overlap that costs 0, 7, 10.
    assert_eq!(machine.cpu.time.ticks(), now + 31);
    assert_eq!(machine.cpu_stall.unwrap().pending, 10);
    let stats = native.stats();
    assert_eq!(
        (stats.iterations, stats.retired, stats.halfword_writes),
        (3, 24, 3)
    );
    assert_eq!(machine.observe_cpu().pc, END);
    assert_eq!(machine.observe_bytes(dst, 2), Some(&[0x56, 0x78][..]));
    check_dirty_cache_bytes(&mut machine, DESTINATION, &[0x12, 0x34]);
    assert_eq!(machine.state_digest(), reference.state_digest());
}

#[test]
fn native_indexed_stream_leaves_buffer_wait_pending_at_event_bound() {
    let mut machine = boot_buffered_indexed_stream();
    let now = machine.cpu.time.ticks();
    let at = GuestTime::from_ticks(now + 25);
    let request = RunRequest {
        event_at: Some(at),
        ..budget(24)
    };
    let mut reference = copy(&machine);
    let mut native = NativeCpu::default();

    // The third round needs eight retirements and the seven clocks
    // still owed by the second SH.
    assert_eq!(
        machine.try_native_loop(&request, 0, BACKEDGE, &mut native),
        Some(16)
    );
    assert_eq!(reference.run_integer_ir(budget(16)).run.retired, 16);
    let stats = native.stats();
    assert_eq!(
        (stats.iterations, stats.retired, stats.halfword_writes),
        (2, 16, 2)
    );
    assert_eq!(machine.cpu.time.ticks(), now + 16);
    assert_eq!(machine.cpu_stall.unwrap().pending, 7);
    assert_eq!(machine.observe_cpu().pc, LOOP_PC);
    assert_eq!(machine.observe_cpu().delay_slot, None);
    let last = PhysicalAddress(LAST_DESTINATION);
    assert_eq!(machine.observe_bytes(last, 2), Some(&[0x55, 0x55][..]));
    assert_eq!(machine.state_digest(), reference.state_digest());

    let event = RunReport {
        exit: ExecutionExit::EventDue { at },
        retired: 2,
    };
    assert_eq!(machine.run_native(request, &mut native), event);
    assert_eq!(reference.run_integer_ir(request).run, event);
    assert_eq!(machine.cpu.time, at);
    assert_eq!(machine.cpu_stall.unwrap().pending, 0);
    assert_eq!(machine.state_digest(), reference.state_digest());
}

#[test]
fn native_indexed_stream_reports_a_lookup_miss_after_a_committed_slot() {
    let mut machine = boot_indexed_stream(false);
    // Replay the warm first row. The following lookup at TABLE+516
    // conflicts with the line warmed at TABLE+8708.
    machine.cpu.gpr[3] = cached_address(SOURCE).0;
    machine.cpu.gpr[4] = cached_address(DESTINATION).0 | 0x2000_0000;
    let mut reference = copy(&machine);
    let mut native = NativeCpu::default();
    assert_eq!(
        machine.try_native_loop(&budget(16), 0, BACKEDGE, &mut native),
        Some(8)
    );
    assert_eq!(reference.run(budget(8)).retired, 8);
    let stats = native.stats();
    assert_eq!((stats.entries, stats.retired, stats.data_guard), (1, 8, 1));
    assert_eq!(
        (stats.byte_reads, stats.reads, stats.halfword_writes),
        (1, 1, 1)
    );
    assert_eq!(machine.observe_cpu().pc, LOOP_PC);
    assert_eq!(
        machine.observe_bytes(PhysicalAddress(DESTINATION), 2),
        Some(&[0x56, 0x78][..])
    );
    assert_eq!(machine.state_digest(), reference.state_digest());
}

#[test]
fn native_indexed_stream_leaves_an_unanswered_store_pending_after_a_commit() {
    let mut machine = boot_indexed_stream(true);
    let unanswered = Machine::BASE_RDRAM_BYTES as u32;
    let answered = unanswered - 640;
    assert!(
        machine
            .rdram_map()
            .unanswered(PhysicalAddress(unanswered), 2)
    );
    machine.cpu.gpr[4] = cached_address(answered).0 | 0x2000_0000;
    let mut reference = copy(&machine);
    let mut native = NativeCpu::default();
    let now = machine.cpu.time.ticks();
    assert_eq!(
        machine.try_native_loop(&budget(16), 0, BACKEDGE, &mut native),
        Some(15)
    );
    assert_eq!(reference.run(budget(15)).retired, 15);
    let stats = native.stats();
    assert_eq!((stats.entries, stats.iterations, stats.retired), (2, 2, 15));
    assert_eq!(
        (stats.byte_reads, stats.reads, stats.halfword_writes),
        (2, 2, 1)
    );
    let cpu = machine.observe_cpu();
    assert_eq!(cpu.time.ticks(), now + 15);
    assert_eq!(cpu.pc, SLOT);
    assert_eq!(
        cpu.delay_slot,
        Some(DelaySlot {
            branch_pc: BRANCH,
            resume_pc: END
        })
    );
    assert_eq!(cpu.register(2), Some(0x0001_abcd));
    assert_eq!(cpu.register(3), Some(cached_address(SOURCE + 3).0));
    assert_eq!(
        machine.observe_bytes(PhysicalAddress(answered), 2),
        Some(&[0x81, 0x23][..])
    );
    assert_eq!(machine.cpu_stall.unwrap().pending, 0);
    assert_eq!(machine.state_digest(), reference.state_digest());

    let finish = RunRequest {
        stop_at: Some(END),
        ..budget(1)
    };
    let expected = RunReport {
        exit: ExecutionExit::ReachedPc,
        retired: 1,
    };
    assert_eq!(machine.run_native(finish, &mut native), expected);
    assert_eq!(reference.run(finish), expected);
    assert_eq!(native.stats().halfword_writes, 1);
    assert_eq!(machine.observe_cpu().delay_slot, None);
    assert_eq!(machine.cpu.time.ticks(), now + 16);
    assert_eq!(machine.cpu_stall.unwrap().pending, 38);
    assert_eq!(machine.state_digest(), reference.state_digest());
}

#[test]
fn native_indexed_stream_checks_stop_event_and_budget_before_uncached_stores() {
    let mut machine = boot_indexed_stream(true);
    machine.cpu.gpr[4] |= 0x2000_0000;
    let now = machine.cpu.time.ticks();
    let mut reference = copy(&machine);
    let mut native = NativeCpu::default();
    for request in [
        RunRequest {
            stop_at: Some(SLOT),
            ..budget(16)
        },
        RunRequest {
            event_at: Some(GuestTime::from_ticks(now + 7)),
            ..budget(16)
        },
        budget(7),
    ] {
        assert_eq!(
            machine.try_native_loop(&request, 0, BACKEDGE, &mut native),
            None
        );
        assert_eq!(machine.state_digest(), reference.state_digest());
    }
    assert_eq!(native.stats().observation_boundary, 3);

    assert_eq!(
        machine.try_native_loop(&budget(8), 0, BACKEDGE, &mut native),
        Some(8)
    );
    assert_eq!(reference.run(budget(8)).retired, 8);
    let stats = native.stats();
    assert_eq!(
        (stats.entries, stats.retired, stats.halfword_writes),
        (1, 8, 1)
    );
    assert_eq!(machine.observe_cpu().pc, LOOP_PC);
    assert_eq!(machine.observe_cpu().delay_slot, None);
    assert_eq!(machine.cpu.time.ticks(), now + 8);
    assert_eq!(
        machine.observe_bytes(PhysicalAddress(SECOND_DESTINATION), 2),
        Some(&[0x81, 0x23][..])
    );
    assert_eq!(
        machine.observe_bytes(PhysicalAddress(LAST_DESTINATION), 2),
        Some(&[0x55, 0x55][..])
    );
    assert_eq!(machine.state_digest(), reference.state_digest());
}

#[test]
fn native_indexed_stream_reads_live_cache_and_leaves_delay_slots_to_reference() {
    let mut machine = boot_indexed_stream(true);
    // Change backing RDRAM while the old 0x80008123 word remains in D-cache.
    machine
        .record_test_write(PhysicalAddress(0x3604), 0x42)
        .unwrap();
    let mut reference = copy(&machine);
    let mut native = NativeCpu::default();

    assert_eq!(
        machine.try_native_loop(&budget(8), 0, BACKEDGE, &mut native),
        Some(7)
    );
    assert_eq!(reference.run(budget(7)).retired, 7);
    check_indexed_entries(&native, 1);
    let cpu = machine.observe_cpu();
    assert_eq!(cpu.pc, SLOT);
    assert_eq!(cpu.delay_slot, Some(BACKEDGE));
    assert_eq!(cpu.register(2), Some(0xffff_ffff_8000_8123));
    assert_eq!(cpu.register(3), Some(cached_address(SOURCE + 2).0));
    assert_eq!(cpu.register(4), Some(cached_address(LAST_DESTINATION).0));
    assert_eq!(machine.state_digest(), reference.state_digest());

    // Retire the pending store, then let its backedge drive the final entry.
    let finish = RunRequest {
        stop_at: Some(END),
        ..budget(9)
    };
    let complete = RunReport {
        exit: ExecutionExit::ReachedPc,
        retired: 9,
    };
    assert_eq!(machine.run_native(finish, &mut native), complete);
    assert_eq!(reference.run(finish), complete);
    check_indexed_entries(&native, 2);
    let cpu = machine.observe_cpu();
    assert_eq!(cpu.delay_slot, None);
    assert_eq!(cpu.register(2), Some(0x0001_abcd));
    assert_eq!(cpu.register(3), Some(cached_address(SOURCE + 3).0));
    assert_eq!(cpu.register(4), Some(cached_address(0x2e80).0));
    assert_eq!(machine.cpu_stall.unwrap().pending, 45); // final SH D-cache line fill
    check_dirty_cache_bytes(&mut machine, DESTINATION, &[0x56, 0x78, 0x55, 0x55]);
    check_dirty_cache_bytes(&mut machine, SECOND_DESTINATION, &[0x81, 0x23, 0x55, 0x55]);
    check_dirty_cache_bytes(&mut machine, LAST_DESTINATION, &[0xab, 0xcd, 0x55, 0x55]);
    assert_eq!(machine.state_digest(), reference.state_digest());
}

#[test]
fn native_indexed_stream_leaves_a_misaligned_fallthrough_store_pending() {
    let mut machine = boot_indexed_stream(true);
    machine.cpu.gpr[4] += 1;
    machine.cpu.gpr[5] = cached_address(SOURCE + 2).0;
    machine.cop0.as_mut().unwrap().status &= !7;
    let mut reference = copy(&machine);
    let mut native = NativeCpu::default();

    assert_eq!(
        machine.try_native_loop(&budget(8), 0, BACKEDGE, &mut native),
        Some(7)
    );
    assert_eq!(reference.run(budget(7)).retired, 7);
    check_indexed_entries(&native, 1);
    let cpu = machine.observe_cpu();
    assert_eq!(cpu.pc, SLOT);
    assert_eq!(
        cpu.delay_slot,
        Some(DelaySlot {
            branch_pc: BRANCH,
            resume_pc: END
        })
    );
    assert_eq!(machine.state_digest(), reference.state_digest());

    let fault = RunReport {
        exit: ExecutionExit::AddressErrorDelivered {
            address: cached_address(SECOND_DESTINATION + 1),
            access: Access::Store,
        },
        retired: 0,
    };
    assert_eq!(machine.run_native(budget(1), &mut native), fault);
    assert_eq!(reference.run(budget(1)), fault);
    let cop0 = machine.cop0.as_ref().unwrap();
    assert_eq!(cop0.epc, BRANCH);
    assert_eq!(cop0.cause & 0x8000_007c, 0x8000_0014);
    assert_eq!(machine.state_digest(), reference.state_digest());
}

#[test]
fn native_indexed_stream_falls_back_before_a_table_cache_miss() {
    let mut machine = boot_indexed_stream(false);
    let mut reference = copy(&machine);
    let mut native = NativeCpu::default();

    assert_eq!(
        machine.try_native_loop(&budget(8), 0, BACKEDGE, &mut native),
        None
    );
    check_indexed_entries(&native, 0);
    assert_eq!(native.stats().data_guard, 1);
    assert_eq!(machine.state_digest(), reference.state_digest());

    let load = RunReport {
        exit: ExecutionExit::BudgetExhausted,
        retired: 5,
    };
    assert_eq!(machine.run_native(budget(5), &mut native), load);
    assert_eq!(reference.run(budget(5)), load);
    assert_eq!(
        machine.observe_cpu().register(2),
        Some(0xffff_ffff_8000_8123)
    );
    assert_eq!(machine.cpu_stall.unwrap().pending, 41); // clean LW D-cache line fill
    assert_eq!(machine.state_digest(), reference.state_digest());
}

#[test]
fn native_indexed_stream_declines_an_advance_that_changes_the_lookup() {
    for advance in [
        0x2442_0001, // addiu v0, v0, 1 changes the index
        0x24c6_0004, // addiu a2, a2, 4 changes the table base
        0x2447_0001, // addiu a3, v0, 1 consumes the byte before LW
    ] {
        let mut machine = boot_with_advance(true, advance);
        // Without the pointer advance SH misses 640 bytes before the warmed line.
        super::finish_backedge_wait(&mut machine, 45 + 1);
        let before = machine.state_digest();
        let mut native = NativeCpu::default();
        assert_eq!(
            machine.try_native_loop(&budget(8), 0, BACKEDGE, &mut native),
            None
        );
        assert_eq!(native.stats().unsupported_region, 1, "{advance:#010x}");
        assert_eq!(machine.state_digest(), before);
    }
}
