// SPDX-License-Identifier: GPL-3.0-or-later

use super::{
    Access, BRANCH_PC, DelaySlot, ExecutionExit, GuestTime, LOOP_PC, Machine, NativeCpu,
    RunRequest, SLOT_PC, VirtualAddress, boot_payload_at, budget, check_dirty_cache_bytes, copy,
};

const CALLEE: VirtualAddress = VirtualAddress(0xffff_ffff_8000_0440);
const LINK: u64 = 0xffff_ffff_8000_0438;
const OLD_LINK: u64 = 0x0123_4567_89ab_cdef;
const CALL: DelaySlot = DelaySlot {
    branch_pc: BRANCH_PC,
    resume_pc: CALLEE,
};
const READ_LINK: u32 = 0x03e0_4825; // or t1, ra, zero

fn warm(slot: u32) -> (Machine, NativeCpu) {
    let mut machine = boot_payload_at(
        &[
            0x3c02_8000, // lui v0, 0x8000
            0x8c40_2800, // lw zero, 0x2800(v0) (warm the store line)
            0x2408_0000, // addiu t0, zero, 0
            0,
            0,
            0,
            0x1000_0001, // dispatch: b head
            0,
            0x2508_0001, // head: addiu t0, t0, 1
            0x03e0_5025, // or t2, ra, zero
            0x010a_5826, // xor t3, t0, t2
            0x0160_6025, // or t4, t3, zero
            0x0c00_0110, // jal 0x8000_0440
            slot,
            0x0000_000d, // break at the link address
            0x0000_000d,
            0x1000_fff5, // callee: b dispatch, even if the slot overwrites ra
            0,
        ],
        VirtualAddress(LOOP_PC.0 - 32),
    );
    assert_eq!(machine.run(budget(8)).retired, 8);
    let mut engine = NativeCpu::default();
    let count = 10 * 8192;
    assert_eq!(
        machine.run_native(budget(count), &mut engine).retired,
        count
    );
    assert_eq!(machine.cpu.pc, LOOP_PC);
    machine.cpu.gpr[9] = 0;
    machine.cpu.gpr[31] = OLD_LINK;
    (machine, engine)
}

#[test]
fn native_hot_direct_call_writes_the_link_before_its_slot() {
    for (slot, link_after) in [(READ_LINK, LINK), (0x67ff_0004, LINK + 4)] {
        // The second slot is daddiu ra, ra, 4: it reads and overwrites the link.
        let (mut machine, mut engine) = warm(slot);
        let mut reference = copy(&machine);
        let before = engine.stats();
        let start = machine.cpu.time.ticks();
        assert_eq!(
            machine.run_native_block(&budget(6), 0, &mut engine),
            Some((6, Some(CALL)))
        );
        assert_eq!(engine.stats().retired - before.retired, 6);
        assert_eq!(machine.cpu.time.ticks() - start, 6);
        assert_eq!(machine.cpu.pc, CALLEE);
        assert_eq!(machine.cpu.delay_slot, None);
        assert_eq!(machine.cpu.gpr[10], OLD_LINK);
        assert_eq!(machine.cpu.gpr[31], link_after);
        if slot == READ_LINK {
            assert_eq!(machine.cpu.gpr[9], LINK);
        }
        assert_eq!(reference.run_integer_ir(budget(6)).run.retired, 6);
        assert_eq!(machine.state_digest(), reference.state_digest());
    }
}

#[test]
fn native_hot_direct_call_stops_before_the_call_when_its_slot_cannot_fit() {
    let (hot, mut engine) = warm(READ_LINK);
    let request_before_slot = RunRequest {
        stop_at: Some(SLOT_PC),
        ..budget(8)
    };
    let event_before_slot = RunRequest {
        event_at: Some(GuestTime::from_ticks(hot.cpu.time.ticks() + 6)),
        ..budget(8)
    };
    for request in [budget(5), request_before_slot, event_before_slot] {
        let mut machine = copy(&hot);
        machine.device_deadlines = machine.next_device_deadlines();
        let mut reference = copy(&machine);
        assert_eq!(
            machine.run_native_block(&request, 0, &mut engine),
            Some((4, None))
        );
        assert_eq!(machine.cpu.pc, BRANCH_PC);
        assert_eq!(machine.cpu.delay_slot, None);
        assert_eq!(machine.cpu.gpr[31], OLD_LINK);
        assert_eq!(reference.run_integer_ir(budget(4)).run.retired, 4);
        assert_eq!(machine.state_digest(), reference.state_digest());
    }
}

#[test]
fn native_hot_direct_call_multiplies_the_new_link_and_owes_the_callee_four_clocks() {
    let (mut machine, mut engine) = warm(0x03ff_0019); // multu ra, ra
    machine.hi_lo.hi = 0;
    machine.hi_lo.lo = 0;
    let mut reference = copy(&machine);
    let start = machine.cpu.time.ticks();
    assert_eq!(
        machine.run_native_block(&budget(6), 0, &mut engine),
        Some((6, Some(CALL)))
    );
    // The low word of the link is 2^31 + 1080. Squaring puts
    // 2^30 + 1080 in HI and 1080^2 in LO.
    assert_eq!(machine.cpu.gpr[10], OLD_LINK);
    assert_eq!(machine.cpu.gpr[31], LINK);
    assert_eq!(machine.hi_lo.hi, 0x4000_0438);
    assert_eq!(machine.hi_lo.lo, 1_166_400);
    assert_eq!(machine.cpu.pc, CALLEE);
    assert_eq!(machine.cpu.time.ticks() - start, 6);
    assert_eq!(machine.cpu_stall.unwrap().pending, 4);
    assert_eq!(reference.run(budget(6)).retired, 6);
    assert_eq!(machine.state_digest(), reference.state_digest());

    let mut restored = copy(&machine);
    assert_eq!(restored.run(budget(1)), reference.run(budget(1)));
    assert_eq!(restored.cpu.time.ticks() - start, 11);
    assert_eq!(restored.state_digest(), reference.state_digest());
}

#[test]
fn native_hot_direct_call_keeps_the_link_and_replays_a_refused_slot() {
    super::refuse_fills();
    let (hot, mut engine) = warm(0xac5f_2800); // sw ra, 0x2800(v0)
    for watched in [false, true] {
        let mut machine = copy(&hot);
        if watched {
            let cop0 = machine.cop0.as_mut().unwrap();
            cop0.status &= !7;
            cop0.watch_lo = 0x2801;
        } else {
            machine.cpu.gpr[2] += 32; // cold line
        }
        machine.device_deadlines = machine.next_device_deadlines();
        let mut reference = copy(&machine);
        let before = engine.stats();
        assert_eq!(
            machine.run_native_block(&budget(6), 0, &mut engine),
            Some((5, None))
        );
        assert_eq!(engine.stats().data_guard - before.data_guard, 1);
        assert_eq!(engine.stats().writes, before.writes);
        assert_eq!(machine.cpu.pc, SLOT_PC);
        assert_eq!(machine.cpu.delay_slot, Some(CALL));
        assert_eq!(machine.cpu.gpr[31], LINK);
        assert_eq!(reference.run_integer_ir(budget(5)).run.retired, 5);
        assert_eq!(machine.state_digest(), reference.state_digest());

        let report = machine.run_native(budget(1), &mut engine);
        assert_eq!(report, reference.run_integer_ir(budget(1)).run);
        if watched {
            assert_eq!(report.retired, 0);
            assert_eq!(
                report.exit,
                ExecutionExit::WatchpointDelivered {
                    address: VirtualAddress(0xffff_ffff_8000_2800),
                    access: Access::Store,
                }
            );
            let exception = machine.exception_registers().unwrap();
            assert_eq!(exception.epc, BRANCH_PC);
            assert_eq!(exception.cause & 0x8000_007c, 0x8000_005c);
        } else {
            assert_eq!(report.retired, 1);
            assert_eq!(machine.cpu.pc, CALLEE);
            check_dirty_cache_bytes(&mut machine, 0x2820, &[0x80, 0x00, 0x04, 0x38]);
        }
        assert_eq!(machine.cpu.delay_slot, None);
        assert_eq!(machine.cpu.gpr[31], LINK);
        assert_eq!(machine.state_digest(), reference.state_digest());
    }
}
