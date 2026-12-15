// SPDX-License-Identifier: GPL-3.0-or-later

use super::{
    DATA, DelaySlot, GuestTime, LOOP_PC, Machine, NativeCpu, RunRequest, VirtualAddress,
    boot_payload, budget, copy,
};

const LEAF: VirtualAddress = VirtualAddress(0xffff_ffff_8000_04a0);
const PREFIX: [u32; 2] = [
    0x015f_5026, // xor t2, t2, ra
    0x25ce_0001, // addiu t6, t6, 1
];
const OLD_LINK: u64 = 0x0123_4567_89ab_cdef;

// The return slot and the closing slot both decrement t1. With t1 = 7,
// the backedge tests 6, 4, 2, 0. Its final slot leaves t1 = -1.
fn warm(prefix: &[u32], body: &[u32]) -> (Machine, DelaySlot) {
    let mut words = vec![
        0x3c08_8000, // lui t0, 0x8000
        0x3508_2000, // ori t0, t0, 0x2000
        0x240f_0003, // addiu t7, zero, 3
        0xad0f_0000, // sw t7, 0(t0)
        0x2409_0007, // addiu t1, zero, 7
        0x240a_0000, // addiu t2, zero, 0
        0,
        0,
    ];
    words.extend_from_slice(prefix);
    words.extend([
        0x0c00_0128,                                              // jal leaf
        0x03e0_5825,                                              // or t3, ra, zero
        0x1520_0000 | (-(prefix.len() as i16 + 3)) as u16 as u32, // bne t1, zero, loop
        0x2529_ffff,                                              // addiu t1, t1, -1
    ]);
    words.resize(40, 0);
    words.extend_from_slice(body);
    words.extend([0x03e0_0008, 0x2529_ffff]); // jr ra / addiu t1, t1, -1
    let mut machine = boot_payload(&words);
    let lap = (prefix.len() + body.len() + 6) as u64;
    assert_eq!(machine.run(budget(lap)).retired, lap);
    assert_eq!(machine.cpu.pc, LOOP_PC);
    machine.cpu.gpr[9..15].copy_from_slice(&[7, 0, 0, 0, 0, 0]);
    machine.cpu.gpr[31] = OLD_LINK;
    let edge = DelaySlot {
        branch_pc: VirtualAddress(LOOP_PC.0 + 4 * (prefix.len() as u64 + 2)),
        resume_pc: LOOP_PC,
    };
    (machine, edge)
}

#[test]
fn call_loop_preserves_both_links_and_all_three_slots() {
    for body in [&[][..], &[0x0189_6021][..]] {
        // addu t4, t4, t1
        let (mut machine, edge) = warm(&PREFIX, body);
        let mut reference = copy(&machine);
        let mut ir = copy(&machine);
        let mut engine = NativeCpu::default();
        let ticks = machine.cpu.time.ticks();
        let total = 4 * (8 + body.len() as u64);
        let link = 0xffff_ffff_8000_0430;
        assert_eq!(
            machine.try_native_loop(&budget(100), 0, edge, &mut engine),
            Some(total)
        );
        assert_eq!(machine.cpu.pc, VirtualAddress(link + 8));
        assert_eq!(machine.cpu.gpr[9], u64::MAX);
        assert_eq!(machine.cpu.gpr[10], OLD_LINK ^ link);
        assert_eq!(machine.cpu.gpr[11], link);
        assert_eq!(machine.cpu.gpr[12], if body.is_empty() { 0 } else { 16 });
        assert_eq!(machine.cpu.gpr[14], 4);
        assert_eq!(machine.cpu.gpr[31], link);
        assert_eq!(machine.cpu.time.ticks(), ticks + total);
        assert_eq!(engine.stats().iterations, 4);
        assert_eq!(engine.stats().reads, 0);
        assert_eq!(reference.run(budget(total)).retired, total);
        assert_eq!(ir.run_integer_ir(budget(total)).run.retired, total);
        assert_eq!(machine.state_digest(), reference.state_digest());
        assert_eq!(machine.state_digest(), ir.state_digest());
    }
}

#[test]
fn call_loop_rechecks_both_ranges_and_the_combined_limit() {
    let (mut machine, edge) = warm(&[0; 26], &[]);
    let mut engine = NativeCpu::default();
    assert_eq!(
        machine.try_native_loop(&budget(32), 0, edge, &mut engine),
        Some(32)
    );
    let now = machine.cpu.time.ticks();
    let unchanged = machine.state_digest();
    for request in [
        budget(31),
        RunRequest {
            event_at: Some(GuestTime::from_ticks(now + 31)),
            ..budget(100)
        },
        RunRequest {
            stop_at: Some(VirtualAddress(LOOP_PC.0 + 4)),
            ..budget(100)
        },
        RunRequest {
            stop_at: Some(VirtualAddress(LEAF.0 + 4)),
            ..budget(100)
        },
    ] {
        assert_eq!(
            machine.try_native_loop(&request, 0, edge, &mut engine),
            None
        );
        assert_eq!(machine.state_digest(), unchanged);
    }
    let (mut longer, edge) = warm(&[0; 27], &[]);
    assert_eq!(
        longer.try_native_loop(&budget(100), 0, edge, &mut engine),
        None
    );
}

#[test]
fn call_loop_rejects_an_unstable_input_or_return_address() {
    for (prefix, body) in [
        (0x2508_0004, 0x8d0c_0000), // advance t0 before lw t4, 0(t0)
        (0, 0x03ea_f826),           // xor ra, ra, t2 changes the return on this pass
    ] {
        let (mut machine, edge) = warm(&[prefix], &[body]);
        machine.cpu.gpr[10] = 4;
        let mut engine = NativeCpu::default();
        let before = machine.state_digest();
        assert_eq!(
            machine.try_native_loop(&budget(100), 0, edge, &mut engine),
            None
        );
        assert_eq!(engine.stats().unsupported_region, 1);
        assert_eq!(machine.state_digest(), before);
    }
}

#[test]
fn call_loop_counts_the_prefix_before_a_divide_and_trap_exit() {
    let (mut machine, edge) = warm(
        &PREFIX,
        &[
            0x8d0f_0000, // lw t7, 0(t0)
            0x012f_001a, // div zero, t1, t7
            0x01e0_0034, // teq t7, zero
        ],
    );
    machine
        .dcache
        .as_mut()
        .unwrap()
        .hit_mut(VirtualAddress(0xffff_ffff_8000_2000), DATA)
        .unwrap()
        .write(DATA, &[0; 4]);
    let mut reference = copy(&machine);
    let mut engine = NativeCpu::default();
    let ticks = machine.cpu.time.ticks();
    assert_eq!(
        machine.try_native_loop(&budget(100), 0, edge, &mut engine),
        Some(6)
    );
    assert_eq!(machine.cpu.pc, VirtualAddress(LEAF.0 + 8));
    assert_eq!(machine.cpu.gpr[10], OLD_LINK);
    assert_eq!(machine.cpu.gpr[11], 0xffff_ffff_8000_0430);
    assert_eq!(machine.hi_lo.hi, 7);
    assert_eq!(machine.hi_lo.lo, u64::MAX);
    assert_eq!(machine.cpu.time.ticks(), ticks + 7); // six instructions and the LW interlock
    assert_eq!(machine.cpu_stall.unwrap().pending, 36);
    assert_eq!(engine.stats().side_exits, 1);
    assert_eq!(engine.stats().reads, 1);
    assert_eq!(reference.run(budget(6)).retired, 6);
    assert_eq!(machine.state_digest(), reference.state_digest());
}

#[test]
fn call_loop_charges_a_divide_even_without_a_load() {
    let (mut machine, edge) = warm(&PREFIX, &[0x0120_001a]); // div zero, t1, zero
    // Warm-up left HI = 7 and LO = -1. Change both expected results.
    machine.cpu.gpr[9] = (-5i64) as u64;
    let mut reference = copy(&machine);
    let ticks = machine.cpu.time.ticks();
    let mut engine = NativeCpu::default();
    assert_eq!(
        machine.try_native_loop(&budget(9), 0, edge, &mut engine),
        Some(9)
    );
    assert_eq!(machine.cpu.time.ticks(), ticks + 9 + 36);
    assert_eq!(machine.hi_lo.hi, (-5i64) as u64);
    assert_eq!(machine.hi_lo.lo, 1);
    assert_eq!(engine.stats().reads, 0);
    assert_eq!(reference.run(budget(9)).retired, 9);
    assert_eq!(machine.state_digest(), reference.state_digest());
}
