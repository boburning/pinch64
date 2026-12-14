// SPDX-License-Identifier: GPL-3.0-or-later

use super::{
    DATA, ExecutionExit, GuestTime, LOOP_PC, Machine, NativeCpu, PhysicalAddress, RunRequest,
    VirtualAddress, budget, copy, finish_backedge_wait,
};

fn machine(words: &[u32]) -> Machine {
    let code: Vec<_> = words.iter().copied().flat_map(u32::to_be_bytes).collect();
    let mut m = Machine::load_kernel_test_program(PhysicalAddress(0x420), LOOP_PC, &code).unwrap();
    m.cop0.as_mut().unwrap().config |= 1;
    m.cpu_stall = Some(Default::default());
    m
}

#[test]
fn native_word_product_keeps_both_halves_and_the_operand_order() {
    // Pinned Nemu VR4300 MULT contrasts also exercised in reference_hi_lo.
    // RT is signed at bit 34. Swapping the inputs can change just HI.
    for (op, rs, rt, hi, lo) in [
        (0x0109_0018, 0xee_ffff_ffff, 16, 0xeef, -16),
        (0x0109_0018, 16, 0xee_ffff_ffff, -17, -16),
        (0x0109_0018, 1, 0x4_0000_0000, -4, 0),
        (0x0109_0018, 1, 0x8_0000_0000, 0, 0),
        (0x0109_0019, 0xee_ffff_ffff, 16, 15, -16),
        (0x0109_0019, u64::MAX, u64::MAX, -2, 1),
    ] {
        let mut m = machine(&[
            op,          // mult[u] t0,t1
            0x0000_5010, // mfhi t2
            0x0000_5812, // mflo t3
            0x258c_ffff, // addiu t4,t4,-1
            0x1580_fffb, // bne t4,zero,loop
            0,
        ]);
        m.cpu.gpr[8] = rs;
        m.cpu.gpr[9] = rt;
        m.cpu.gpr[12] = 4;
        let mut control = copy(&m);
        let mut engine = NativeCpu::default();
        let request = budget(24);
        assert_eq!(m.run_native(request, &mut engine), control.run(request));
        assert_eq!(m.cpu.pc, VirtualAddress(LOOP_PC.0 + 24));
        assert_eq!(m.state_digest(), control.state_digest());
        let expected = [i64::from(hi) as u64, i64::from(lo) as u64];
        assert_eq!([m.hi_lo.hi, m.hi_lo.lo], expected);
        assert_eq!(m.cpu.gpr[10..12], expected);
        assert!(engine.stats().retired > 0);
    }
}

const UPDATE: [u32; 6] = [
    0x8d0b_0008, // lw t3,8(t0)
    0x016c_0019, // multu t3,t4
    0x0000_6812, // mflo t5
    0x01ae_6821, // addu t5,t5,t6
    0x1000_fffb, // b loop
    0xad0d_0008, // sw t5,8(t0)
];

fn warm_update() -> Machine {
    // 7 - x (mod 2^32) alternates -2 and 9. The multiplier has non-word
    // upper bits. The loaded word and stored result are both sign extended.
    let mut m = machine(&UPDATE);
    m.cpu.gpr[8] = 0xffff_ffff_8000_2000;
    m.cpu.gpr[12] = 0x1234_5678_ffff_ffff;
    m.cpu.gpr[14] = 7;
    m.ram[0x2008..0x200c].copy_from_slice(&(-2i32).to_be_bytes());
    assert_eq!(m.run(budget(6)).retired, 6);
    finish_backedge_wait(&mut m, 1);
    assert_eq!(m.cpu.gpr[13], 9);
    assert_eq!(m.cpu.pc, LOOP_PC);
    m
}

#[test]
fn native_word_product_charges_the_load_product_and_loop_carried_store_wait() {
    let mut m = warm_update();
    let mut control = copy(&m);
    let start = m.cpu.time.ticks();
    let mut engine = NativeCpu::default();
    let request = budget(30);
    // Six issues, one load wait, four multiply clocks, one store wait.
    // The request ends on the fifth store before its final wait.
    assert_eq!(
        m.run_native(request, &mut engine),
        control.run_integer_ir(request).run
    );
    assert_eq!(m.cpu.time.ticks(), start + 59);
    assert_eq!(m.cpu_stall.unwrap().pending, 1);
    assert_eq!(m.state_digest(), control.state_digest());
    assert_eq!([m.hi_lo.hi, m.hi_lo.lo], [8, (-9i64) as u64]);
    let address = VirtualAddress(m.cpu.gpr[8]);
    let line = m.dcache.as_ref().unwrap().hit(address, DATA).unwrap();
    assert_eq!(
        line.read::<4>(PhysicalAddress(0x2008)),
        (-2i32).to_be_bytes()
    );
    let stats = engine.stats();
    assert!(stats.iterations > 0);
    assert_eq!(stats.reads, stats.iterations);
    assert_eq!(stats.writes, stats.iterations);
    assert_eq!(stats.retired, 6 * stats.iterations);
}

#[test]
fn native_word_product_leaves_a_partial_multiply_at_the_event() {
    let mut m = warm_update();
    let mut control = copy(&m);
    let at = GuestTime::from_ticks(m.cpu.time.ticks() + 65);
    let request = RunRequest {
        event_at: Some(at),
        ..budget(90)
    };
    let mut engine = NativeCpu::default();
    let report = m.run_native(request, &mut engine);
    assert_eq!(report, control.run(request));
    assert_eq!(report.exit, ExecutionExit::EventDue { at });
    assert_eq!(report.retired, 32);
    assert_eq!(m.cpu.pc, VirtualAddress(LOOP_PC.0 + 8));
    assert_eq!(m.cpu_stall.unwrap().pending, 2);
    assert_eq!([m.hi_lo.hi, m.hi_lo.lo], [(-3i64) as u64, 2]);
    assert_eq!(m.cpu.gpr[13], (-2i64) as u64); // MFLO has not issued yet.
    assert_eq!(m.state_digest(), control.state_digest());
    assert!(engine.stats().retired > 0);
    let mut restored = copy(&m);
    assert_eq!(restored.run(budget(1)), control.run(budget(1)));
    assert_eq!(restored.cpu.gpr[13], 2);
    assert_eq!(restored.state_digest(), control.state_digest());
}

#[test]
fn native_word_product_carries_lo_across_iterations_and_charges_each_multiply() {
    let mut m = machine(&[
        0x0000_4012, // mflo t0
        0x0109_0019, // multu t0,t1
        0x0000_4012, // mflo t0
        0x010a_0018, // mult t0,t2
        0x0000_0012, // mflo zero
        0x256b_ffff, // addiu t3,t3,-1
        0x1560_fff9, // bne t3,zero,loop
        0x0000_6012, // mflo t4
    ]);
    m.hi_lo.lo = 3;
    m.cpu.gpr[9] = 2;
    m.cpu.gpr[10] = u64::MAX;
    m.cpu.gpr[11] = 4;
    // 3, -6, 12, -24, 48. Start after warming the instruction line.
    assert_eq!(m.run(budget(8)).retired, 8);
    assert_eq!(m.hi_lo.lo, (-6i64) as u64);
    let start = m.cpu.time.ticks();
    let mut control = copy(&m);
    let mut engine = NativeCpu::default();
    let request = budget(24);
    assert_eq!(m.run_native(request, &mut engine), control.run(request));
    assert_eq!(m.cpu.time.ticks(), start + 48);
    assert_eq!(m.cpu.pc, VirtualAddress(LOOP_PC.0 + 32));
    assert_eq!(m.cpu.gpr[0], 0);
    assert_eq!(m.cpu.gpr[8], (-48i64) as u64);
    assert_eq!(m.cpu.gpr[12], 48);
    assert_eq!([m.hi_lo.hi, m.hi_lo.lo], [0, 48]);
    assert_eq!(m.state_digest(), control.state_digest());
    assert!(engine.stats().retired > 0);
}

#[test]
fn native_word_product_cannot_reuse_a_base_overwritten_by_mflo() {
    let mut m = machine(&[
        0x8d0b_0000, // lw t3,0(t0)
        0x016c_0019, // multu t3,t4
        0x0000_4012, // mflo t0
        0x1000_fffc, // b loop
        0,
    ]);
    // Following each pointer flips between two words in one line.
    m.cpu.gpr[8] = 0xffff_ffff_8000_2000;
    m.cpu.gpr[12] = 1;
    m.ram[0x2000..0x2004].copy_from_slice(&0x8000_2004u32.to_be_bytes());
    m.ram[0x2004..0x2008].copy_from_slice(&0x8000_2000u32.to_be_bytes());
    let mut control = copy(&m);
    let mut engine = NativeCpu::default();
    let request = budget(30);
    assert_eq!(m.run_native(request, &mut engine), control.run(request));
    assert_eq!(m.cpu.gpr[8], 0xffff_ffff_8000_2000);
    assert_eq!(m.state_digest(), control.state_digest());
    assert_eq!(engine.stats().retired, 0);
}

#[test]
fn native_word_product_in_a_delay_slot_leaves_all_four_clocks_owing() {
    let mut m = machine(&[
        0x2508_0001, // addiu t0,t0,1
        0x1000_fffe, // b loop
        0x0108_0019, // multu t0,t0
    ]);
    let mut control = copy(&m);
    let mut engine = NativeCpu::default();
    let request = budget(18);
    assert_eq!(m.run_native(request, &mut engine), control.run(request));
    assert_eq!(m.hi_lo.lo, 36);
    assert_eq!(m.cpu_stall.unwrap().pending, 4);
    assert_eq!(m.state_digest(), control.state_digest());
    assert_eq!(engine.stats().retired, 0);
}
