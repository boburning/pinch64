// SPDX-License-Identifier: GPL-3.0-or-later

use super::{
    Access, DelaySlot, ExecutionExit, Machine, NativeCpu, PhysicalAddress, RunReport,
    VirtualAddress, boot_payload_at, budget, cached_address, check_dirty_cache_bytes, copy,
};

const HEAD: VirtualAddress = VirtualAddress(0xffff_ffff_8000_0400);
const BRANCH: VirtualAddress = VirtualAddress(HEAD.0 + 60);
const END: VirtualAddress = VirtualAddress(HEAD.0 + 68);
const BACKEDGE: DelaySlot = DelaySlot {
    branch_pc: BRANCH,
    resume_pc: HEAD,
};
const SOURCE: u32 = 0x2400;
const DESTINATION: u32 = 0x2700;
const TABLE: u32 = 0x3400;
const HI_SEED: u64 = 0x1234_5678_9abc_def0;
const LO_SEED: u64 = 0xfedc_ba98_7654_3210;

fn boot_conditional_lookup() -> Machine {
    let mut machine = boot_payload_at(
        &[
            0x8549_0000, // lh t1, 0(t2)
            0x01a9_4823, // subu t1, t5, t1
            0x0125_382b, // sltu a3, t1, a1
            0x10e0_0007, // beq a3, zero, common
            0x0000_1025, // or v0, zero, zero
            0x00c9_0018, // mult a2, t1
            0x0000_4812, // mflo t1
            0x0128_4821, // addu t1, t1, t0
            0x0009_4840, // sll t1, t1, 1
            0x01c9_4821, // addu t1, t6, t1
            0x9522_0000, // lhu v0, 0(t1)
            0x2508_0001, // common: addiu t0, t0, 1
            0x010f_482a, // slt t1, t0, t7
            0xa562_0000, // sh v0, 0(t3)
            0x254a_0002, // addiu t2, t2, 2
            0x1520_fff0, // bne t1, zero, head
            0x256b_0002, // addiu t3, t3, 2
        ],
        HEAD,
    );
    for (start, bytes) in [
        (SOURCE, [0xff, 0xfd, 0xff, 0xfd]),
        (TABLE + 6, [0x21, 0x43, 0x91, 0xef]),
        (TABLE + 0x2008, [0x82, 0xf1, 0x55, 0x55]),
        (DESTINATION, [0x55; 4]),
    ] {
        for (offset, byte) in bytes.into_iter().enumerate() {
            machine
                .record_test_write(PhysicalAddress(start + offset as u32), byte)
                .unwrap();
        }
    }
    machine.cpu.gpr[5] = 8;
    machine.cpu.gpr[6] = 0xffff_fffe_ffff_fff9; // -2^32 - 7
    machine.cpu.gpr[8] = 31;
    machine.cpu.gpr[10] = cached_address(SOURCE).0;
    machine.cpu.gpr[11] = cached_address(DESTINATION).0;
    machine.cpu.gpr[13] = 1;
    machine.cpu.gpr[14] = cached_address(TABLE).0;
    machine.cpu.gpr[15] = 34;
    // The first iteration selects TABLE + 6 and warms the next iteration's lines.
    assert_eq!(machine.run(budget(17)).retired, 17);
    assert_eq!(machine.observe_cpu().pc, HEAD);
    // The slot fetched a new I-cache line. Reach the same boundary as
    // run_native, which drains pending stalls before entering a region.
    let ready = machine.cpu.time.ticks() + 44;
    let wait = super::RunRequest {
        event_at: Some(super::GuestTime::from_ticks(ready)),
        ..budget(1)
    };
    assert_eq!(machine.run(wait).retired, 0);
    assert_eq!(machine.cpu_stall.unwrap().pending, 0);
    machine.hi_lo.hi = HI_SEED;
    machine.hi_lo.lo = LO_SEED;
    machine
}

fn check_generated_iteration(machine: &mut Machine, retired: u64, ticks: u64, reads: u64) {
    let mut reference = copy(machine);
    let mut native = NativeCpu::default();
    let start = machine.observe_cpu().time.ticks();
    let destination = machine.cpu.gpr[11];
    assert_eq!(
        machine.try_native_loop(&budget(17), 0, BACKEDGE, &mut native),
        Some(retired)
    );
    assert_eq!(reference.run(budget(retired)).retired, retired);
    let stats = native.stats();
    assert_eq!(
        (
            stats.entries,
            stats.retired,
            stats.halfword_reads,
            stats.halfword_writes
        ),
        (1, retired, reads, 1),
        "{stats:?}"
    );
    let cpu = machine.observe_cpu();
    assert_eq!(cpu.time.ticks(), start + ticks);
    assert_eq!(cpu.delay_slot, None);
    assert_eq!(cpu.register(8), Some(33));
    assert_eq!(cpu.register(10), Some(cached_address(SOURCE + 4).0));
    assert_eq!(cpu.register(11), Some(destination + 2));
    assert_eq!(machine.state_digest(), reference.state_digest());
}

#[test]
fn native_conditional_lookup_charges_multiply_and_publishes_its_result() {
    let mut machine = boot_conditional_lookup();
    // LH feeds SUBU. That clock and four multiply ticks add to 17.
    check_generated_iteration(&mut machine, 17, 22, 2);
    // 1 - (-3) = 4. The product's signed low word is -28, so the next
    // table index is -28 + 32 = 4, and the unsigned LHU result is 0x91ef.
    let cpu = machine.observe_cpu();
    assert_eq!(cpu.pc, HEAD);
    assert_eq!(cpu.register(2), Some(0x91ef));
    assert_eq!(machine.hi_lo.hi, 0xffff_ffff_ffff_fffb);
    assert_eq!(machine.hi_lo.lo, 0xffff_ffff_ffff_ffe4);
    check_dirty_cache_bytes(&mut machine, DESTINATION, &[0x21, 0x43, 0x91, 0xef]);
}

#[test]
fn native_conditional_lookup_charges_a_table_delay_only_on_the_lookup_path() {
    let mut warm = boot_conditional_lookup();
    // Change the common tail to consume v0 from LHU or the skipped
    // path's OR. Both paths still pay the first LH-to-SUBU delay.
    let mut line: [u8; 32] = warm.ram[0x420..0x440].try_into().unwrap();
    line[12..16].copy_from_slice(&0x2448_0001u32.to_be_bytes()); // addiu t0, v0, 1
    warm.icache
        .as_mut()
        .unwrap()
        .fill(VirtualAddress(HEAD.0 + 32), PhysicalAddress(0x420), line);
    let mut native = NativeCpu::default();
    for (bound, retired, clocks, result) in [(8, 17, 23, 0x91f0), (4, 11, 12, 1)] {
        let mut machine = copy(&warm);
        machine.device_deadlines = machine.next_device_deadlines();
        machine.cpu.gpr[5] = bound;
        let start = machine.cpu.time.ticks();
        let mut reference = copy(&machine);
        assert_eq!(
            machine.try_native_loop(&budget(17), 0, BACKEDGE, &mut native),
            Some(retired)
        );
        assert_eq!(reference.run(budget(retired)).retired, retired);
        assert_eq!(machine.cpu.time.ticks(), start + clocks);
        assert_eq!(machine.cpu.gpr[8], result);
        assert_eq!(machine.state_digest(), reference.state_digest());
    }
    assert_eq!(native.stats().compiled_regions, 1);
}

#[test]
fn native_conditional_lookup_skips_an_invalid_table_and_preserves_hi_lo() {
    let mut machine = boot_conditional_lookup();
    machine.cpu.gpr[5] = 4; // 4 < 4 is false
    machine.cpu.gpr[14] = cached_address(TABLE + 1).0;
    machine.cpu.gpr[15] = 33; // the final backedge falls through
    check_generated_iteration(&mut machine, 11, 12, 1);
    let cpu = machine.observe_cpu();
    assert_eq!(cpu.pc, END);
    assert_eq!(cpu.register(2), Some(0));
    assert_eq!((machine.hi_lo.hi, machine.hi_lo.lo), (HI_SEED, LO_SEED));
    check_dirty_cache_bytes(&mut machine, DESTINATION, &[0x21, 0x43, 0, 0]);
}

fn check_lookup_refusal(machine: &mut Machine, reference: &Machine) -> NativeCpu {
    let mut native = NativeCpu::default();
    assert_eq!(
        machine.try_native_loop(&budget(100), 0, BACKEDGE, &mut native),
        None
    );
    let stats = native.stats();
    assert_eq!((stats.data_guard, stats.entries), (1, 0), "{stats:?}");
    assert_eq!(
        (stats.retired, stats.halfword_reads, stats.halfword_writes),
        (0, 0, 0)
    );
    assert_eq!(machine.state_digest(), reference.state_digest());
    native
}

#[test]
fn relocated_chip_allows_a_dirty_hit_but_no_direct_store_to_the_old_address() {
    let mut machine = boot_conditional_lookup();
    super::relocate_first_chip(&mut machine);
    assert!(
        machine
            .rdram_map()
            .unanswered(PhysicalAddress(DESTINATION + 2), 2)
    );
    let cached = machine.cpu.gpr[11];
    machine.cpu.gpr[11] |= 0x2000_0000; // KSEG1 bypasses the dirty line.
    let before = copy(&machine);
    check_lookup_refusal(&mut machine, &before);

    machine.cpu.gpr[11] = cached;
    check_generated_iteration(&mut machine, 17, 22, 2);
    check_dirty_cache_bytes(&mut machine, DESTINATION, &[0x21, 0x43, 0x91, 0xef]);
    assert_eq!(&machine.ram[DESTINATION as usize..][..4], &[0x55; 4]);
}

#[test]
fn native_conditional_lookup_falls_back_for_a_needed_cache_fill() {
    let mut machine = boot_conditional_lookup();
    machine.cpu.gpr[14] = cached_address(TABLE + 0x2000).0;
    let mut reference = copy(&machine);
    let mut native = check_lookup_refusal(&mut machine, &reference);
    let load = RunReport {
        exit: ExecutionExit::BudgetExhausted,
        retired: 11,
    };
    assert_eq!(machine.run_native(budget(11), &mut native), load);
    assert_eq!(reference.run(budget(11)), load);
    assert_eq!(machine.observe_cpu().register(2), Some(0x82f1));
    assert_eq!(machine.cpu_stall.unwrap().pending, 41); // clean halfword-load fill
    assert_eq!(machine.state_digest(), reference.state_digest());
}

#[test]
fn native_conditional_lookup_falls_back_for_a_needed_misaligned_load() {
    let mut machine = boot_conditional_lookup();
    machine.cpu.gpr[14] = cached_address(TABLE + 1).0;
    machine.cop0.as_mut().unwrap().status &= !7;
    let mut reference = copy(&machine);
    let mut native = check_lookup_refusal(&mut machine, &reference);
    let fault = RunReport {
        exit: ExecutionExit::AddressErrorDelivered {
            address: cached_address(TABLE + 9),
            access: Access::Load,
        },
        retired: 10,
    };
    assert_eq!(machine.run_native(budget(100), &mut native), fault);
    assert_eq!(reference.run(budget(100)), fault);
    let exception = machine.exception_registers().unwrap();
    assert_eq!(exception.epc, VirtualAddress(HEAD.0 + 40));
    assert_eq!(exception.cause & 0x8000_007c, 0x0000_0010);
    assert_eq!(machine.state_digest(), reference.state_digest());
}

#[test]
fn native_conditional_lookup_reserves_the_multiply_before_entry() {
    let mut machine = boot_conditional_lookup();
    let mut reference = copy(&machine);
    let mut native = NativeCpu::default();
    // 17 retirements and four multiply ticks would fit without the LH delay.
    let request = super::RunRequest {
        event_at: Some(super::GuestTime::from_ticks(machine.cpu.time.ticks() + 22)),
        ..budget(100)
    };
    assert_eq!(
        machine.try_native_loop(&request, 0, BACKEDGE, &mut native),
        None
    );
    assert_eq!(native.stats().observation_boundary, 1);
    assert_eq!(machine.state_digest(), reference.state_digest());
    assert_eq!(
        machine.run_native(request, &mut native),
        reference.run(request)
    );
    assert_eq!(machine.state_digest(), reference.state_digest());
}

#[test]
fn native_conditional_lookup_bypasses_a_dirty_alias_and_sets_hidden_bits() {
    let mut machine = boot_conditional_lookup();
    machine.cpu.gpr[11] |= 0x2000_0000; // KSEG1
    let mut reference = copy(&machine);
    let mut native = NativeCpu::default();
    let request = super::RunRequest {
        event_at: Some(super::GuestTime::from_ticks(machine.cpu.time.ticks() + 19)),
        ..budget(100)
    };
    assert_eq!(
        machine.try_native_loop(&request, 0, BACKEDGE, &mut native),
        None
    );
    assert_eq!(native.stats().observation_boundary, 1);
    assert_eq!(machine.state_digest(), reference.state_digest());

    let mut partial = copy(&machine);
    assert_eq!(
        partial.run_native(request, &mut native),
        reference.run(request)
    );
    // SH retires at tick 19 after LH and MULT. It occupies a free slot.
    assert_eq!(partial.cpu.pc, VirtualAddress(HEAD.0 + 56));
    assert_eq!(partial.cpu_stall.unwrap().pending, 0);
    assert_eq!(
        partial.observe_bytes(PhysicalAddress(DESTINATION + 2), 2),
        Some(&[0x91, 0xef][..])
    );
    assert_eq!(partial.state_digest(), reference.state_digest());

    check_generated_iteration(&mut machine, 17, 22, 2);
    let dst = DESTINATION + 2;
    assert_eq!(
        machine.observe_bytes(PhysicalAddress(dst), 2),
        Some(&[0x91, 0xef][..])
    );
    let mut hidden = [0];
    assert!(machine.read_hidden_rdram_for_rdp(dst, &mut hidden));
    assert_eq!(hidden, [3]);
    check_dirty_cache_bytes(&mut machine, dst, &[0x55, 0x55]);
}

#[test]
fn native_conditional_lookup_accounts_for_backpressure_on_skipped_rows() {
    let mut machine = boot_conditional_lookup();
    machine.cpu.gpr[5] = 0; // skip the table on all three rows
    machine.cpu.gpr[11] |= 0x2000_0000;
    machine.cpu.gpr[15] = 35;
    let start = machine.cpu.time.ticks();
    // Start with four doublewords posted in the preceding four clocks.
    for tick in start - 4..start {
        assert_eq!(machine.store_buffer.post(tick, 8), 0);
    }
    let mut reference = copy(&machine);
    let mut native = NativeCpu::default();
    assert_eq!(
        machine.try_native_loop(&budget(51), 0, BACKEDGE, &mut native),
        Some(33)
    );
    assert_eq!(reference.run_integer_ir(budget(33)).run.retired, 33);
    // The three SHs reach the buffer at clocks 8, 20, 34 and can
    // proceed at 8, 22, 40. Four instructions remain including SH.
    assert_eq!(machine.cpu.time.ticks(), start + 44);
    assert_eq!(native.stats().halfword_writes, 3);
    assert_eq!(machine.state_digest(), reference.state_digest());
}

#[test]
fn native_conditional_lookup_rechecks_each_row_and_stops_at_the_first_miss() {
    for miss in [false, true] {
        let mut machine = boot_conditional_lookup();
        machine.cpu.gpr[11] |= 0x2000_0000;
        if !miss {
            // -1 - (-3) selects row 2, index 18 - 2*7 = 4. The
            // next input is zero, so row -1 fails the unsigned check.
            machine.cpu.gpr[13] = u64::MAX;
            machine.cpu.gpr[8] = 18;
            machine.cpu.gpr[15] = 20;
        }
        // With the original registers the second lookup is at TABLE+52,
        // outside the resident line. Leave that iteration untouched.
        let mut reference = copy(&machine);
        let mut native = NativeCpu::default();
        let start = machine.cpu.time.ticks();
        let (retired, ticks, entries, reads) = if miss { (17, 22, 1, 2) } else { (28, 34, 2, 3) };
        assert_eq!(
            machine.try_native_loop(&budget(34), 0, BACKEDGE, &mut native),
            Some(retired)
        );
        assert_eq!(reference.run(budget(retired)).retired, retired);
        assert_eq!(machine.cpu.time.ticks(), start + ticks);
        let stats = native.stats();
        assert_eq!(
            (
                stats.entries,
                stats.halfword_reads,
                stats.halfword_writes,
                stats.data_guard
            ),
            (entries, reads, entries, u64::from(miss))
        );
        assert_eq!(machine.cpu.pc, if miss { HEAD } else { END });
        assert_eq!(machine.state_digest(), reference.state_digest());
    }
}
