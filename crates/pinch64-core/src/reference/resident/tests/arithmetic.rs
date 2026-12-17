// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;

const PRODUCT: u32 = 0x4604_1982; // mul.s f6,f3,f4

fn product(words: &[u32], full: bool, mode: u32) -> Machine {
    let mut guest = warm(words);
    guest.cop0.as_mut().unwrap().status = if full { 0x2400_0000 } else { 0x2000_0000 };
    // Paired FS reads f2's low word. FR selects f3 instead.
    guest.cop1.write_doubleword(2, true, 0xaabb_ccdd_3f80_0001);
    guest.cop1.write_doubleword(3, true, 0x1234_1234_4000_0000);
    guest.cop1.write_doubleword(4, true, 0x4567_4567_3fc0_0000);
    guest.cop1.write_doubleword(6, true, u64::MAX);
    assert!(!guest.cop1.write_fcsr(0x0080_0000 | mode));
    guest
}

#[test]
fn resident_product_observes_the_register_mode_rounding_and_clocks() {
    let words = [
        PRODUCT,
        0x4606_3200, // add.s f8,f6,f6
        0x4608_4281, // sub.s f10,f8,f8
    ];
    // In paired mode the first product is 1.5 plus 1.5 single
    // ULPs. Nearest chooses the even neighbor. In full mode the
    // first source is exactly 2, so the short product is exact.
    for (fr, mode, first, doubled, time, flag) in [
        (false, 0, 0x3fc0_0002, 0x4040_0002, 5, 4),
        (false, 1, 0x3fc0_0001, 0x4040_0001, 5, 4),
        (false, 2, 0x3fc0_0002, 0x4040_0002, 5, 4),
        (false, 3, 0x3fc0_0001, 0x4040_0001, 5, 4),
        (true, 0, 0x4040_0000, 0x40c0_0000, 2, 0),
    ] {
        for count in 1..=3 {
            let mut guest = product(&words, fr, mode);
            let mut control = copy(&guest);
            let b = budget(count);
            let run = guest.run_resident::<false>(&b, 0).unwrap();
            assert_eq!(run.retired, count);
            assert_eq!(guest.cop1.read_doubleword(6, true), first);
            let cause = if count == 1 && flag != 0 { 0x1000 } else { 0 };
            assert_eq!(guest.cop1.fcsr(), 0x00800000 | mode | flag | cause);
            // Each dependent arithmetic issue waits only once.
            assert_eq!(
                guest.cpu.time.ticks(),
                [1, time + 1, time + 5][count as usize - 1]
            );
            assert_eq!(
                guest.cpu_stall.unwrap().pending,
                if count == 1 { time as u32 - 1 } else { 3 }
            );
            if count > 1 {
                assert_eq!(guest.cop1.read_doubleword(8, true), doubled);
            }
            if count == 3 {
                assert_eq!(
                    guest.cop1.read_doubleword(10, true),
                    if mode == 3 { 0x80000000 } else { 0 }
                );
            }
            assert_eq!(control.run_integer_ir(b).run.retired, count);
            assert_eq!(guest.state_digest(), control.state_digest());
        }
        for at in 1..=15 {
            let start = product(&words, fr, mode);
            let mut guest = copy(&start);
            let mut control = copy(&start);
            let b = RunRequest {
                event_at: Some(GuestTime::from_ticks(at)),
                ..budget(3)
            };
            assert_eq!(guest.run(b), control.run_integer_ir(b).run);
            assert_eq!(guest.state_digest(), control.state_digest());
            if guest.cpu.pc.0 < ENTRY.0 + 12 {
                let mut restored = copy(&guest);
                let n = (ENTRY.0 + 12 - restored.cpu.pc.0) / 4;
                assert_eq!(
                    restored.run(budget(n)),
                    control.run_integer_ir(budget(n)).run
                );
                assert_eq!(restored.state_digest(), control.state_digest());
            }
        }
    }
}

#[test]
fn unusable_cop1_takes_priority_over_an_enabled_arithmetic_trap() {
    for word in [PRODUCT, 0x4600_198d] {
        let mut guest = product(&[word], false, 0x80);
        guest.cop0.as_mut().unwrap().status = 0;
        let mut control = copy(&guest);
        let req = budget(2);
        let run = guest.run_resident::<false>(&req, 0).unwrap();
        assert_eq!(run.retired, 0);
        assert_eq!(
            run.completed_slot,
            Err(ExecutionExit::Cop1UnusableDelivered)
        );
        assert_eq!(guest.cop1.fcsr(), 0x0080_0080);
        assert_eq!(guest.cop1.read_doubleword(6, true), u64::MAX);
        let registers = guest.exception_registers().unwrap();
        assert_eq!(registers.epc, ENTRY);
        assert_eq!(registers.cause & 0xb000_007c, 0x1000_002c);
        assert_eq!(
            control.run_integer_ir(req).run.exit,
            ExecutionExit::Cop1UnusableDelivered
        );
        assert_eq!(guest.state_digest(), control.state_digest());
    }
}

#[test]
fn enabled_inexact_on_the_slot_does_not_publish_the_product() {
    let mut guest = product(&[0x1000_0002, PRODUCT, 0, 0], false, 128);
    let mut control = copy(&guest);
    let req = budget(3);
    let run = guest.run_resident::<false>(&req, 0).unwrap();
    assert_eq!(run.retired, 1);
    assert_eq!(
        run.completed_slot,
        Err(ExecutionExit::FloatingPointExceptionDelivered)
    );
    assert_eq!(guest.cpu.time.ticks(), 1);
    assert_eq!(guest.cpu_stall.unwrap().pending, 9);
    assert_eq!(guest.cop1.fcsr(), 0x0080_1080);
    assert_eq!(guest.cop1.read_doubleword(6, true), u64::MAX);
    let registers = guest.exception_registers().unwrap();
    assert_eq!(registers.epc, ENTRY);
    assert_eq!(registers.cause & 0x8000007c, 0x8000003c);
    let report = control.run_integer_ir(req).run;
    assert_eq!(report.retired, 1);
    assert_eq!(report.exit, ExecutionExit::FloatingPointExceptionDelivered);
    assert_eq!(guest.state_digest(), control.state_digest());
}

#[test]
fn widen_scale_and_truncate_on_odd_registers() {
    let mut guest = product(
        &[
            0x4600_19a1, // cvt.d.s f6, f3
            0x4624_3202, // mul.d f8, f6, f4
            0x4620_42cd, // trunc.w.d f11,f8
        ],
        false,
        0,
    );
    guest.cop1.write_doubleword(4, true, 0x3ff8_0000_0000_0000);
    let mut control = copy(&guest);
    let req = budget(3);
    let run = guest.run_resident::<false>(&req, 0).unwrap();
    assert_eq!(run.retired, 3);
    assert_eq!(guest.cop1.read_doubleword(6, true), 0x3ff0_0000_2000_0000);
    assert_eq!(guest.cop1.read_doubleword(8, true), 0x3ff8_0000_3000_0000);
    assert_eq!(guest.cop1.read_doubleword(11, true), 1);
    assert_eq!(guest.cop1.fcsr(), 0x0080_1004);
    assert_eq!(guest.cpu.time.ticks(), 11);
    assert_eq!(guest.cpu_stall.unwrap().pending, 5);
    assert_eq!(control.run_integer_ir(req).run.retired, 3);
    assert_eq!(guest.state_digest(), control.state_digest());
}
