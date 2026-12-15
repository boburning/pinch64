// SPDX-License-Identifier: GPL-3.0-or-later

use super::{
    Access, DelaySlot, ExecutionExit, LOOP_PC, Machine, NativeCpu, PhysicalAddress, VirtualAddress,
    boot_payload, budget, copy, finish_backedge_wait,
};

fn hot(body: &[u32]) -> (Machine, NativeCpu) {
    let mut image = vec![0; 8];
    image.extend_from_slice(body);
    let mut machine = boot_payload(&image);
    // The low half of each unsigned product by two points at the other
    // input. The first also sets HI. Both words fit the same cache line.
    for (addr, input) in [(0x2800, 0xc000_1404_u32), (0x2808, 0x4000_1400)] {
        for (i, value) in input.to_be_bytes().into_iter().enumerate() {
            machine
                .record_test_write(PhysicalAddress(addr + i as u32), value)
                .unwrap();
        }
    }
    machine.hi_lo.lo = 0xffff_ffff_8000_2800;
    machine.cpu.gpr[10] = 2;
    machine.cpu.gpr[8] = machine.hi_lo.lo;
    machine.cpu.gpr[9] = 1;
    machine.cpu.gpr[14] = 8195;
    let mut engine = NativeCpu::default();
    let n = body.len() as u64 * 8192;
    assert_eq!(machine.run_native(budget(n), &mut engine).retired, n);
    assert_eq!(machine.cpu.pc, LOOP_PC);
    assert_eq!(machine.cpu.gpr[14], 3);
    (machine, engine)
}

#[test]
fn native_hot_product_carries_the_address_and_exits_on_a_later_watched_load() {
    let (hot, mut engine) = hot(&[
        0x0000_4012, // mflo t0
        0x8d09_0000, // lw t1, 0(t0)
        0x012a_0019, // multu t1, t2
        0x0000_5810, // mfhi t3
        0x0000_6012, // mflo t4
        0x25ce_ffff, // addiu t6, t6, -1
        0x15c0_fff9, // bne t6, zero, loop
        0x25ef_0001, // addiu t7, t7, 1
    ]);
    assert_eq!(hot.hi_lo.lo, 0xffff_ffff_8000_2800);
    for watched in [false, true] {
        let mut machine = copy(&hot);
        machine.device_deadlines = machine.next_device_deadlines();
        if watched {
            let cop0 = machine.cop0.as_mut().unwrap();
            cop0.status &= !7;
            cop0.watch_lo = 0x280a;
        }
        let mut reference = copy(&machine);
        let before = engine.stats();
        let start = machine.cpu.time.ticks();
        // Each pass pays one load-use interlock and four MULTU clocks.
        // Only MFLO retires on the pass that reaches the watchpoint.
        let (passes, count, clocks, next, slot) = if watched {
            (1, 9, 14, 4, None)
        } else {
            (
                3,
                24,
                39,
                32,
                Some(DelaySlot {
                    branch_pc: VirtualAddress(LOOP_PC.0 + 24),
                    resume_pc: VirtualAddress(LOOP_PC.0 + 32),
                }),
            )
        };
        assert_eq!(
            machine.run_native_block(&budget(80), 0, &mut engine),
            Some((count, slot))
        );
        assert_eq!(machine.cpu.pc, VirtualAddress(LOOP_PC.0 + next));
        assert_eq!(machine.cpu.time.ticks() - start, clocks);
        assert_eq!(engine.stats().reads - before.reads, passes);
        assert_eq!(engine.stats().entries - before.entries, 1);
        assert_eq!(engine.stats().iterations - before.iterations, passes);
        assert_eq!(
            [machine.hi_lo.hi, machine.hi_lo.lo],
            [1, 0xffff_ffff_8000_2808]
        );
        assert_eq!(machine.cpu.gpr[11..13], [1, 0xffff_ffff_8000_2808]);
        assert_eq!(reference.run(budget(count)).retired, count);
        assert_eq!(machine.state_digest(), reference.state_digest());
        if watched {
            let mut resumed = copy(&machine);
            let trap = resumed.run_native(budget(1), &mut engine);
            assert_eq!(
                trap.exit,
                ExecutionExit::WatchpointDelivered {
                    address: VirtualAddress(0xffff_ffff_8000_2808),
                    access: Access::Load,
                }
            );
            assert_eq!(trap, reference.run(budget(1)));
            assert_eq!(resumed.state_digest(), reference.state_digest());
        }
    }
}

#[test]
fn native_hot_product_in_a_slot_commits_both_halves_before_its_wait() {
    let (mut machine, mut engine) = hot(&[
        0x0000_5810, // mfhi t3
        0x0000_6012, // mflo t4
        0x0000_0010, // mfhi zero
        0x25ce_ffff, // addiu t6, t6, -1
        0x15c0_fffb, // bne t6, zero, loop
        0x0109_0018, // mult t0, t1
    ]);
    finish_backedge_wait(&mut machine, 4);
    machine.cpu.gpr[8] = 16;
    machine.cpu.gpr[9] = 0xee_ffff_ffff;
    let mut reference = copy(&machine);
    let start = machine.cpu.time.ticks();
    // RT is signed at bit 34. The low 35 bits are -0x100000001.
    let expected = [(-17i64) as u64, (-16i64) as u64];
    assert_eq!(
        machine.run_native_block(&budget(18), 0, &mut engine),
        Some((
            6,
            Some(DelaySlot {
                branch_pc: VirtualAddress(LOOP_PC.0 + 16),
                resume_pc: LOOP_PC,
            })
        ))
    );
    assert_eq!(machine.cpu.time.ticks(), start + 6);
    assert_eq!([machine.hi_lo.hi, machine.hi_lo.lo], expected);
    assert_eq!(machine.cpu_stall.unwrap().pending, 4);
    assert_eq!(reference.run(budget(6)).retired, 6);
    assert_eq!(machine.state_digest(), reference.state_digest());
    let mut restored = copy(&machine);
    assert_eq!(
        restored.run_native(budget(2), &mut engine),
        reference.run(budget(2))
    );
    assert_eq!(restored.cpu.time.ticks(), start + 12);
    assert_eq!(restored.cpu.gpr[11..13], expected);
    assert_eq!(restored.state_digest(), reference.state_digest());
}

#[test]
fn native_hot_product_preserves_its_wait_on_the_next_refused_transfer() {
    let (mut machine, mut engine) = hot(&[
        0x0000_6012, // mflo t4
        0x0109_0018, // mult t0, t1
        0x8d8b_0000, // lw t3, 0(t4)
        0x0000_6812, // mflo t5
        0x25ce_ffff, // addiu t6, t6, -1
        0x15c0_fffa, // bne t6, zero, loop
        0x0000_7810, // mfhi t7
    ]);
    let cop0 = machine.cop0.as_mut().unwrap();
    cop0.status &= !7;
    cop0.watch_lo = 0x2802;
    machine.cpu.gpr[8] = 0x1_0000_0001;
    machine.cpu.gpr[9] = 3;
    machine.cpu.gpr[11] = 42;
    let mut reference = copy(&machine);
    let start = machine.cpu.time.ticks();
    let before = engine.stats();
    assert_eq!(
        machine.run_native_block(&budget(18), 0, &mut engine),
        Some((2, None))
    );
    assert_eq!(engine.stats().reads, before.reads);
    // Full RS times three. The later reads still hold the previous halves.
    assert_eq!([machine.hi_lo.hi, machine.hi_lo.lo], [3, 3]);
    assert_eq!(machine.cpu.gpr[11], 42);
    assert_eq!(machine.cpu.gpr[13], 0xffff_ffff_8000_2800);
    assert_eq!(machine.cpu.gpr[15], u64::MAX);
    assert_eq!(machine.cpu.pc, VirtualAddress(LOOP_PC.0 + 8));
    assert_eq!(machine.cpu.time.ticks(), start + 2);
    assert_eq!(machine.cpu_stall.unwrap().pending, 4);
    assert_eq!(reference.run(budget(2)).retired, 2);
    assert_eq!(machine.state_digest(), reference.state_digest());
    let mut restored = copy(&machine);
    let trap = restored.run_native(budget(1), &mut engine);
    assert_eq!(
        trap.exit,
        ExecutionExit::WatchpointDelivered {
            address: VirtualAddress(0xffff_ffff_8000_2800),
            access: Access::Load,
        }
    );
    assert_eq!(trap, reference.run(budget(1)));
    assert_eq!(restored.state_digest(), reference.state_digest());
}
