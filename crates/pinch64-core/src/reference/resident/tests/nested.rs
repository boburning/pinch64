// SPDX-License-Identifier: GPL-3.0-or-later

//! Nested transfers on cached code: an interrupt that becomes ready on a
//! displaced slot word, and stops there before the fetch fill shows.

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
fn faults_in_a_displaced_slot_stop_before_effects() {
    // j T; j U with T on a line that warm() leaves cold, or jr t1 to an
    // unaligned T. Each fault stops with the snapshot unchanged: a break,
    // an unaligned load, a TLB miss, a watched load, an unimplemented
    // add.w, a CTC1 raising an enabled cause and an unaligned fetch.
    let (t, u) = (ENTRY.0 + 0x40, ENTRY.0 + 0x60);
    let watched = |m: &mut Machine| m.cop0.as_mut().unwrap().watch_lo = WORD.0 | 2;
    let cu1 = |m: &mut Machine| m.cop0.as_mut().unwrap().status |= 0x2000_0000;
    let enabled = |m: &mut Machine| {
        cu1(m);
        m.cpu.gpr[9] = 0x1080; // Inexact cause and enable.
    };
    let unaligned = |m: &mut Machine| m.cpu.gpr[9] = ENTRY.0 + 0x41;
    let none = |_: &mut Machine| {};
    let cases: [(u32, u32, &Setup<'_>); 7] = [
        (jump(t), BREAK, &none),
        (jump(t), 0x8d09_0001, &none),    // lw t1, 1(t0)
        (jump(t), 0x8c09_0000, &none),    // lw t1, 0(zero): TLB refill
        (jump(t), 0x8d09_0000, &watched), // lw t1, 0(t0) on a watched word
        (jump(t), 0x4680_0000, &cu1),     // add.w f0, f0, f0
        (jump(t), 0x44c9_f800, &enabled), // ctc1 t1, FCSR
        (0x0120_0008, 0, &unaligned),     // jr t1
    ];
    for (outer, word, setup) in cases {
        let mut guest = warm(&[outer, jump(u), 0, 0]);
        let at = (t - ENTRY.0) as usize + 0x1000;
        guest.ram[at..at + 4].copy_from_slice(&word.to_be_bytes());
        setup(&mut guest);
        assert_eq!(guest.run(budget(2)).retired, 2);
        assert_eq!(guest.cpu.pc.0 & !1, t);
        let before = guest.snapshot_bytes();
        let mut control = copy(&guest);
        let report = guest.run(budget(1));
        assert_eq!(report.retired, 0, "{outer:08x} {word:08x}");
        assert!(
            matches!(
                report.exit,
                ExecutionExit::UnsupportedInstruction { .. }
                    | ExecutionExit::UnsupportedAddress { .. }
            ),
            "{outer:08x} {word:08x} {report:?}"
        );
        assert_eq!(control.run_integer_ir(budget(1)).run, report);
        assert!(guest.snapshot_bytes() == before, "{outer:08x} {word:08x}");
        assert!(
            control.snapshot_bytes() == before,
            "{outer:08x} {word:08x} integer IR"
        );
    }
}
