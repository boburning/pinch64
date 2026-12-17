// SPDX-License-Identifier: GPL-3.0-or-later

//! Nested transfers on cached code: an interrupt that becomes ready on a
//! displaced slot word, and stops there before the fetch fill shows.

use super::*;

const BREAK: u32 = 0x0000_000d;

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
fn faults_in_a_displaced_slot_stop_before_the_fetch_fill() {
    // j T; j U with T on a line that warm() leaves cold. Each fault stops
    // with the snapshot unchanged: a break, an unaligned load, a TLB miss
    // and a watched load.
    let (t, u) = (ENTRY.0 + 0x40, ENTRY.0 + 0x60);
    for (word, watch) in [
        (BREAK, false),
        (0x8d09_0001, false), // lw t1, 1(t0)
        (0x8c09_0000, false), // lw t1, 0(zero): TLB refill
        (0x8d09_0000, true),  // lw t1, 0(t0) on a watched word
    ] {
        let mut guest = warm(&[jump(t), jump(u), 0, 0]);
        let at = (t - ENTRY.0) as usize + 0x1000;
        guest.ram[at..at + 4].copy_from_slice(&word.to_be_bytes());
        if watch {
            guest.cop0.as_mut().unwrap().watch_lo = WORD.0 | 2;
        }
        assert_eq!(guest.run(budget(2)).retired, 2);
        assert_eq!(guest.cpu.pc, VirtualAddress(t));
        let before = guest.snapshot_bytes();
        let mut control = copy(&guest);
        let report = guest.run(budget(1));
        assert_eq!(report.retired, 0, "{word:08x}");
        assert!(
            matches!(
                report.exit,
                ExecutionExit::UnsupportedInstruction { .. }
                    | ExecutionExit::UnsupportedAddress { .. }
            ),
            "{word:08x} {report:?}"
        );
        assert_eq!(control.run_integer_ir(budget(1)).run, report);
        assert!(guest.snapshot_bytes() == before, "{word:08x}");
        assert!(control.snapshot_bytes() == before, "{word:08x} integer IR");
    }
}
