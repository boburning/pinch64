// SPDX-License-Identifier: GPL-3.0-or-later

use super::{
    Access, DelaySlot, ExecutionExit, LOOP_PC, Machine, NativeCpu, PhysicalAddress, RunReport,
    VirtualAddress, boot_payload, budget, cached_address, check_dirty_cache_bytes, copy,
};

const SOURCE: u32 = 0x2400;
const DESTINATION: u32 = 0x2440;
const LOAD: VirtualAddress = VirtualAddress(LOOP_PC.0 + 19 * 4);

fn boot_loop(caller_len: u64, slot: u32) -> Machine {
    let mut payload = [0; 34];
    let words = &mut payload[8..];
    words[..4].copy_from_slice(&[
        0x2508_0003, // addiu t0, t0, 3
        0x3109_0003, // andi t1, t0, 3
        0x0009_4840, // sll t1, t1, 1
        0x650d_fffb, // daddiu t5, t0, -5
    ]);
    words[4..18].fill(0x25ce_0002); // addiu t6, t6, 2, fourteen times
    words[18..22].copy_from_slice(&[
        0x0209_502d, // daddu t2, s0, t1
        0x954b_0000, // lhu t3, 0(t2)
        0x2631_0001, // addiu s1, s1, 1 (independent of the load)
        0xa64b_0000, // sh t3, 0(s2)
    ]);
    if caller_len == 24 {
        words[22..24].copy_from_slice(&[0x1633_ffe9, slot]); // bne s1, s3, loop
    } else {
        words[22..25].copy_from_slice(&[
            0x396c_0100, // xori t4, t3, 0x100
            0x1633_ffe8, // bne s1, s3, loop
            slot,
        ]);
    }
    let mut machine = boot_payload(&payload);
    let input = [0x12, 0x34, 0x56, 0x78, 0x80, 0x42, 0xff, 0x11];
    for (offset, byte) in input.into_iter().enumerate() {
        machine
            .record_test_write(PhysicalAddress(SOURCE + offset as u32), byte)
            .unwrap();
    }
    for (register, value) in [
        (8, 0x7fff_fffc),
        (14, 0),
        (15, 0),
        (16, cached_address(SOURCE).0),
        (17, 0),
        (18, cached_address(DESTINATION).0),
        (19, 2),
    ] {
        machine.cpu.gpr[register] = value;
    }
    machine.cop0.as_mut().unwrap().status &= !(7 | (1 << 22));
    let gpr = machine.cpu.gpr;
    // Warm all instruction and data lines, then restore the initial inputs.
    assert_eq!(machine.run(budget(caller_len)).retired, caller_len);
    assert_eq!(machine.observe_cpu().pc, LOOP_PC);
    // The 25th word is the first fetch in a new line. Its fill is still
    // owed when the retirement budget stops at the backedge.
    assert_eq!(
        machine.cpu_stall.unwrap().pending,
        if caller_len == 25 { 48 } else { 0 }
    );
    machine.cpu.gpr = gpr;
    machine
}

#[test]
fn native_register_prefix_obeys_the_full_caller_budget() {
    for caller_len in [24, 25] {
        let start = boot_loop(caller_len, 0x25ef_0007); // addiu t7, t7, 7
        let end = VirtualAddress(LOOP_PC.0 + caller_len * 4);
        let slot = VirtualAddress(end.0 - 4);
        let branch = VirtualAddress(end.0 - 8);
        for (remaining, native_retired, pc, pending, t7) in [
            (
                1,
                0,
                slot,
                Some(DelaySlot {
                    branch_pc: branch,
                    resume_pc: end,
                }),
                7,
            ),
            (0, 19, end, None, 14),
        ] {
            let mut machine = copy(&start);
            let mut reference = copy(&start);
            let mut native = NativeCpu::default();
            let retired = 2 * caller_len - remaining;
            let report = RunReport {
                exit: ExecutionExit::BudgetExhausted,
                retired,
            };
            assert_eq!(machine.run_native(budget(retired), &mut native), report);
            assert_eq!(reference.run(budget(retired)), report);
            let stats = native.stats();
            assert_eq!(stats.retired, native_retired, "{stats:?}");
            assert_eq!(stats.reference_retired, retired - native_retired);
            assert_eq!((stats.reads, stats.writes), (0, 0));
            let cpu = machine.observe_cpu();
            assert_eq!(cpu.pc, pc);
            assert_eq!(cpu.delay_slot, pending);
            assert_eq!(
                cpu.time.ticks(),
                start.observe_cpu().time.ticks()
                    + u64::from(start.cpu_stall.unwrap().pending)
                    + retired
            );
            assert_eq!(cpu.register(8), Some(0xffff_ffff_8000_0002));
            assert_eq!(cpu.register(10), Some(cached_address(SOURCE + 4).0));
            assert_eq!(cpu.register(11), Some(0x8042));
            assert_eq!(cpu.register(13), Some(0xffff_ffff_7fff_fffd));
            assert_eq!(cpu.register(14), Some(56));
            assert_eq!(cpu.register(15), Some(t7));
            assert_eq!(cpu.register(17), Some(2));
            check_dirty_cache_bytes(&mut machine, DESTINATION, &[0x80, 0x42]);
            assert_eq!(machine.state_digest(), reference.state_digest());
        }
    }
}

#[test]
fn native_register_prefix_commits_before_a_halfword_load_fault() {
    // The first lap stores 0xff11 and the backedge slot misaligns the source.
    let mut machine = boot_loop(25, 0x3a10_0001); // xori s0, s0, 1
    let mut reference = copy(&machine);
    let mut native = NativeCpu::default();
    let start = machine.observe_cpu().time.ticks();
    let address = cached_address(SOURCE + 5);
    let report = RunReport {
        exit: ExecutionExit::AddressErrorDelivered {
            address,
            access: Access::Load,
        },
        retired: 25 + 19,
    };
    assert_eq!(machine.run_native(budget(100), &mut native), report);
    assert_eq!(reference.run(budget(100)), report);
    let stats = native.stats();
    assert_eq!(
        (stats.retired, stats.reference_retired),
        (19, 25),
        "{stats:?}"
    );
    assert_eq!((stats.reads, stats.writes), (0, 0));
    let cpu = machine.observe_cpu();
    assert_eq!(cpu.pc, cached_address(0x180));
    assert_eq!(cpu.delay_slot, None);
    assert_eq!(cpu.time.ticks(), start + 48 + 44);
    assert_eq!(cpu.register(10), Some(address.0));
    assert_eq!(cpu.register(11), Some(0xff11));
    assert_eq!(cpu.register(14), Some(56));
    assert_eq!(cpu.register(17), Some(1));
    let cop0 = machine.cop0.as_ref().unwrap();
    assert_eq!(cop0.epc, LOAD);
    assert_eq!(cop0.cause & 0x8000_007c, 4 << 2);
    check_dirty_cache_bytes(&mut machine, DESTINATION, &[0xff, 0x11]);
    assert_eq!(machine.state_digest(), reference.state_digest());
}

#[test]
fn native_register_prefix_revalidates_the_live_instruction_view() {
    let start = boot_loop(24, 0x25ef_0007); // addiu t7, t7, 7
    let mut native = NativeCpu::default();
    let mut updated = copy(&start);
    // Change ADDIU t0, t0, 3 to +6 while the instruction line is cached.
    updated
        .record_test_write(PhysicalAddress(0x423), 6)
        .unwrap();
    for initial in [&start, &updated] {
        let mut machine = copy(initial);
        let mut reference = copy(initial);
        let before = native.stats();
        assert_eq!(
            machine.run_native(budget(48), &mut native),
            reference.run(budget(48))
        );
        assert_eq!(native.stats().retired - before.retired, 19);
        assert_eq!(native.stats().changed_code, 0);
        assert_eq!(
            machine.observe_cpu().register(8),
            Some(0xffff_ffff_8000_0002)
        );
        check_dirty_cache_bytes(&mut machine, DESTINATION, &[0x80, 0x42]);
        assert_eq!(machine.state_digest(), reference.state_digest());
    }
    updated
        .icache
        .as_mut()
        .unwrap()
        .hit_invalidate(LOOP_PC, PhysicalAddress(0x420));
    let mut reference = copy(&updated);
    let before = native.stats();
    assert_eq!(
        updated.run_native(budget(48), &mut native),
        reference.run(budget(48))
    );
    assert_eq!(native.stats().retired - before.retired, 19);
    assert_eq!(native.stats().changed_code, 1);
    assert_eq!(
        updated.observe_cpu().register(8),
        Some(0xffff_ffff_8000_0008)
    );
    check_dirty_cache_bytes(&mut updated, DESTINATION, &[0x12, 0x34]);
    assert_eq!(updated.state_digest(), reference.state_digest());
}
