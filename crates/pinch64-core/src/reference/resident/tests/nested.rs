// SPDX-License-Identifier: GPL-3.0-or-later

//! Nested transfers on cached code: an interrupt that becomes ready on a
//! displaced slot word, faults there, and each engine's results.

use super::*;

const BREAK: u32 = 0x0000_000d;

type Setup<'a> = dyn Fn(&mut Machine) + 'a;

fn jump(target: u64) -> u32 {
    0x0800_0000 | (target as u32 & 0x0fff_ffff) >> 2
}

#[test]
fn an_interrupt_waits_out_a_displaced_slot_in_every_engine() {
    // j T; j U; then T: addiu t1 and U: addiu t2 runs. The timer can come
    // ready while T runs as j U's slot. The resident runs must not batch
    // past it, and nothing delivers on T itself.
    let (t, u) = (ENTRY.0 + 16, ENTRY.0 + 48);
    let mut words = vec![jump(t), jump(u), 0, 0];
    words.extend([0x2529_0001; 8]); // T: addiu t1, t1, 1
    words.extend([0x254a_0001; 8]); // U: addiu t2, t2, 1
    let mut deferred = false;
    for compare in 0..8 {
        let mut guest = warm(&words);
        let cop0 = guest.cop0.as_mut().unwrap();
        cop0.compare = compare;
        cop0.status = 0x8001;
        let mut control = copy(&guest);
        let report = guest.run(budget(12));
        assert_eq!(report, control.run_integer_ir(budget(12)).run, "{compare}");
        assert_eq!(guest.state_digest(), control.state_digest(), "{compare}");
        if report.exit == ExecutionExit::InterruptDelivered {
            let epc = guest.cop0.as_ref().unwrap().epc;
            assert_ne!(epc, VirtualAddress(t), "{compare}");
            deferred |= epc == VirtualAddress(u);
        }
    }
    assert!(deferred, "no case readied the timer on the displaced word");
}

#[test]
fn faults_in_a_displaced_slot_save_the_inner_jump() {
    // j T; j U with T on a line that warm() leaves cold, or jr t1 to an
    // unaligned T. A break, an unaligned load, a TLB miss, a watched load,
    // an unimplemented add.w, a CTC1 raising an enabled cause and an
    // unaligned fetch. nemu64-test 2084333 measures BREAK and SYSCALL. The
    // others share its exception entry.
    let (t, u) = (ENTRY.0 + 0x40, ENTRY.0 + 0x60);
    let watched = |m: &mut Machine| m.cop0.as_mut().unwrap().watch_lo = WORD.0 | 2;
    let cu1 = |m: &mut Machine| m.cop0.as_mut().unwrap().status |= 0x2000_0000;
    let enabled = |m: &mut Machine| {
        cu1(m);
        m.cpu.gpr[9] = 0x1080; // Inexact cause and enable.
    };
    let unaligned = |m: &mut Machine| m.cpu.gpr[9] = ENTRY.0 + 0x41;
    let none = |_: &mut Machine| {};
    // The word at T, Cause.ExcCode, the vector and BadVAddr if it is written.
    let general = 0xffff_ffff_8000_0180;
    let refill = 0xffff_ffff_8000_0000;
    let odd = ENTRY.0 + 0x41;
    type Case<'a> = (u32, u32, &'a Setup<'a>, u32, u64, Option<u64>);
    let cases: [Case<'_>; 7] = [
        (jump(t), BREAK, &none, 9, general, None),
        // lw t1, 1(t0)
        (jump(t), 0x8d09_0001, &none, 4, general, Some(DATA.0 + 1)),
        // lw t1, 0(zero): TLB refill
        (jump(t), 0x8c09_0000, &none, 2, refill, Some(0)),
        // lw t1, 0(t0) on a watched word
        (jump(t), 0x8d09_0000, &watched, 23, general, None),
        // add.w f0, f0, f0
        (jump(t), 0x4680_0000, &cu1, 15, general, None),
        // ctc1 t1, FCSR
        (jump(t), 0x44c9_f800, &enabled, 15, general, None),
        // jr t1
        (0x0120_0008, 0, &unaligned, 4, general, Some(odd)),
    ];
    for (outer, word, setup, code, vector, bad) in cases {
        let mut guest = warm(&[outer, jump(u), 0, 0]);
        let at = (t - ENTRY.0) as usize + 0x1000;
        guest.ram[at..at + 4].copy_from_slice(&word.to_be_bytes());
        setup(&mut guest);
        guest.cop0.as_mut().unwrap().bad_vaddr = VirtualAddress(0x55);
        assert_eq!(guest.run(budget(2)).retired, 2);
        assert_eq!(guest.cpu.pc.0 & !1, t);
        let mut control = copy(&guest);
        #[cfg(feature = "native-cpu")]
        let mut native = copy(&guest);
        let report = guest.run(budget(1));
        assert_eq!(report.retired, 0, "{outer:08x} {word:08x}");
        assert_eq!(control.run_integer_ir(budget(1)).run, report);
        assert_eq!(guest.state_digest(), control.state_digest());
        #[cfg(feature = "native-cpu")]
        {
            let mut engine = crate::NativeCpu::default();
            assert_eq!(native.run_native(budget(1), &mut engine), report);
            assert_eq!(guest.state_digest(), native.state_digest());
        }
        let cop0 = guest.cop0.as_ref().unwrap();
        assert_eq!(cop0.epc, VirtualAddress(ENTRY.0 + 4), "{word:08x}");
        assert_eq!(cop0.cause >> 31, 1, "{word:08x}");
        assert_eq!(cop0.cause >> 2 & 31, code, "{word:08x} {report:?}");
        assert_eq!(cop0.bad_vaddr.0, bad.unwrap_or(0x55), "{word:08x}");
        assert_eq!(guest.cpu.delay_slot, None);
        assert_eq!(guest.cpu.pc.0, vector, "{word:08x}");
    }
}

#[cfg(feature = "native-cpu")]
#[test]
fn transfers_in_a_slot_agree_in_every_engine() {
    // Each pass of a loop runs one pair, words 7 and 8, on cached code.
    // Words 9 to 16 each set their own bit of v1. T is word 12, U word 15
    // and EPC names word 16. The jump, BEQL and ERET results come from
    // nemu64-test 2084333, and the other likely forms are inferred.
    let at = |word: u64| ENTRY.0 + 4 * word;
    let (to_t, to_u) = (jump(at(12)), jump(at(15)));
    let untaken = 0x1400_0004; // bne zero, zero, T
    let taken = 0x1000_0004; // beq zero, zero, T
    let likely = 0x5000_0004; // beql zero, zero, T
    let old = 0x7000; // ra before the pair
    for (outer, inner, marks, link) in [
        (untaken, to_u, 0xc1, old),
        (untaken, to_u | 0x0400_0000, 0xc1, at(10)), // jal U
        (untaken, 0x01c0_0008, 0xc1, old),           // jr t6
        (untaken, 0x01c0_f809, 0xc1, at(10)),        // jalr ra, t6
        (to_t, 0x5000_0003, 0xc8, old),              // beql zero, zero, U
        (to_t, 0x51c0_0003, 0xf0, old),              // beql t6, zero, U: untaken
        (likely, 0x5000_0003, 0xc8, old),
        (likely, 0x51c0_0003, 0xf0, old),
        (to_t, 0x0413_0003, 0xc8, at(13)), // bgezall zero, U
        (to_t, 0x0412_0003, 0xf0, at(13)), // bltzall zero, U: untaken
        (to_t, 0x4502_0003, 0xc8, old),    // bc1fl U
        (to_t, 0x4503_0003, 0xf0, old),    // bc1tl U: untaken
        (untaken, 0x4200_0018, 0x80, old), // eret
        (taken, 0x4200_0018, 0x80, old),
        (to_t, 0x4200_0018, 0x80, old),
    ] {
        let mut words = vec![
            0x0000_1825, // or v1, zero, zero
            0x341f_7000, // ori ra, zero, $7000
        ];
        words.extend([0x258c_0001; 5]); // addiu t4, t4, 1
        words.extend([outer, inner]);
        words.extend((0..8).map(|bit| 0x3463_0000 | 1 << bit)); // ori v1, v1, 1 << bit
        words.extend([
            0x25ad_ffff, // addiu t5, t5, -1
            0x15a0_ffed, // bne t5, zero, word 0
            0,
            0,
        ]);
        let start = |passes| {
            let mut m = warm(&words);
            let cop0 = m.cop0.as_mut().unwrap();
            cop0.status |= 0x2000_0000;
            cop0.epc = VirtualAddress(at(16));
            m.cpu.gpr[13] = passes;
            m.cpu.gpr[14] = at(15);
            m
        };
        let end = |instructions| RunRequest {
            stop_at: Some(VirtualAddress(at(20))),
            ..budget(instructions)
        };
        // Short runs cut and restored at every boundary or at every fifth,
        // and a run long enough to compile the pass.
        for (passes, part) in [(3, 1), (3, 5), (6000, 200_000)] {
            let label = format!("{outer:08x} {inner:08x} {part}");
            let mut control = start(passes);
            let expected = control.run_integer_ir(end(200_000)).run;
            assert_eq!(expected.exit, ExecutionExit::ReachedPc, "{label}");
            assert_eq!(control.cpu.gpr[3], marks, "{label}");
            assert_eq!(control.cpu.gpr[31], link, "{label}");
            assert_eq!(control.cpu.gpr[12], 5 * passes, "{label}");
            for native in [false, true] {
                let mut engine = crate::NativeCpu::default();
                let mut guest = start(passes);
                let mut retired = 0;
                loop {
                    let report = if native {
                        guest.run_native(end(part), &mut engine)
                    } else {
                        guest.run(end(part))
                    };
                    retired += report.retired;
                    if report.exit == ExecutionExit::ReachedPc {
                        break;
                    }
                    assert_eq!(report.exit, ExecutionExit::BudgetExhausted, "{label}");
                    guest = copy(&guest);
                }
                assert_eq!(retired, expected.retired, "{label} {native}");
                assert_eq!(guest.state_digest(), control.state_digest(), "{label}");
                if native && passes == 6000 {
                    assert_ne!(engine.stats().retired, 0, "{label}: nothing compiled");
                }
            }
        }
    }
}
