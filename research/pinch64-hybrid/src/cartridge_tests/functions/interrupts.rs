// SPDX-License-Identifier: GPL-3.0-or-later

//! A guest that turns interrupts off and on around its work, as the games'
//! kernel does, while a timer interrupt keeps coming. The Fast engine of the
//! ordinary core is the control for when each interrupt comes in.

use super::super::cartridge;
use super::{CODE, LOAD, STOP, budget, bus, payload, prepare, stopped};
use pinch64_core as exact;
use pinch64_hybrid_machine::BusEvent;

/// Laps of the loop.
const LAPS: u32 = 2000;

fn guest() -> (Vec<u32>, usize) {
    // Count the interrupt and set the next one 1,000 counts ahead.
    let handler = [
        0x401a_4800, // MFC0 k0, Count
        0x275a_03e8, // k0 += 1000
        0x409a_5800, // MTC0 k0, Compare
        0x26f7_0001, // s7 += 1
        0x4200_0018, // ERET
        0,
    ];
    let mut words = vec![
        0x2417_0000, // s7 = 0
        0x3c08_a000, // t0 = KSEG1
    ];
    for (at, word) in handler.into_iter().enumerate() {
        words.extend([
            0x3c09_0000 | word >> 16,
            0x3529_0000 | word & 0xffff,
            0xad09_0180 + 4 * at as u32,
        ]);
    }
    words.extend([
        0x4008_4800, // MFC0 t0, Count
        0x2508_03e8,
        0x4088_5800, // MTC0 t0, Compare
        0x3c08_8002, // t0 = data
        0x2412_0000 | LAPS,
        0x3c02_3400,
        0x3442_8001, // v0 = CU1, FR, the timer and IE
        0x4082_6000, // MTC0 v0, Status
        0,
    ]);
    let start = words.len();
    words.extend([
        0x4002_6000, // MFC0 v0, Status
        0x2401_fffe,
        0x0041_1824, // v1 = v0 without IE
        0x4083_6000, // MTC0 v1, Status
        0x8d10_0000, // LW s0, 0(t0)
        0x2610_0001,
        0xad10_0000, // SW s0, 0(t0)
        0x4082_6000, // MTC0 v0, Status
        0x2652_ffff, // s2 -= 1
        0x1640_fff6, // BNE s2, zero, back to MFC0
        0,
        STOP,
    ]);
    (words, start)
}

#[test]
fn a_function_turns_interrupts_off_and_on_as_the_fast_engine_does() {
    let (words, start) = guest();
    let mut control = {
        let image = exact::CartridgeImage::from_bytes(cartridge(&words)).unwrap();
        let mut m = exact::Machine::start_cartridge_ipl3(image).unwrap();
        let entry = m.run(exact::RunRequest {
            instruction_budget: 10_000_000,
            stop_at: Some(exact::VirtualAddress(CODE)),
            event_at: None,
        });
        assert_eq!(entry.exit, exact::ExecutionExit::ReachedPc);
        m.set_engine(exact::Engine::Fast);
        m
    };
    let code = prepare(LOAD + 4 * start as u32, &words[start..words.len() - 1]);
    let mut interpreted = payload(&words);
    let mut compiled = payload(&words);
    compiled.set_cpu_functions(Some(code.clone()));
    let recording = bus::record(&mut compiled);
    // Each interrupt ends a request, so this compares where each came in.
    let mut interrupts = 0;
    loop {
        let expected = control.run(exact::RunRequest {
            instruction_budget: 1_000_000,
            stop_at: None,
            event_at: None,
        });
        let time = control.observe_cpu().time.ticks();
        for c in [&mut interpreted, &mut compiled] {
            let actual = c.run(budget(1_000_000));
            assert_eq!(actual.retired, expected.retired);
            assert_eq!(c.observe_cpu().time.ticks(), time);
            assert_eq!(c.state_digest(), control.state_digest());
        }
        match expected.exit {
            exact::ExecutionExit::InterruptDelivered => interrupts += 1,
            exact::ExecutionExit::UnsupportedInstruction { word: STOP } => break,
            other => panic!("{other:?}"),
        }
    }
    let cpu = control.observe_cpu();
    assert_eq!(cpu.register(16), Some(u64::from(LAPS)));
    assert_eq!(cpu.register(23), Some(interrupts));
    assert!(interrupts > 10, "{interrupts}");

    // Only a write that lets the waiting interrupt in is left to the step.
    let share = compiled.cpu_share().unwrap();
    assert!(
        share.compiled > 11 * u64::from(LAPS) - 2 * interrupts,
        "{share:?}"
    );
    assert!(share.stepped_inside <= interrupts, "{share:?}");

    // The log names only those writes, and a replay finds the others itself.
    let (identity, log, _) = bus::finish(&mut compiled, recording);
    let retired = compiled.position().retired;
    for functions in [None, Some(code)] {
        let counts = match functions {
            Some(code) => identity.replay_with_functions(&log[..], code),
            None => identity.replay(&log[..]),
        }
        .unwrap();
        assert_eq!(
            counts.compiled + counts.interpreted + counts.stepped,
            retired
        );
    }
}

#[test]
fn a_replay_forgets_a_line_that_has_fallen_since_the_last_event() {
    let words = [
        0x3c0d_3400,
        0x408d_6000, // MTC0 t5, Status: no interrupts
        0x3c08_a404, // t0 = SP registers
        0x3c09_a430, // t1 = MI registers
        0x240a_0002,
        0xad2a_000c, // let the SP interrupt through
        0x240b_0010,
        0xad0b_0010, // raise it
        0x400c_4800, // MFC0 t4, Count, logged with its line up
        0x240b_0008,
        0xad0b_0010, // clear it
        0x35ae_0401,
        0x408e_6000, // MTC0 t6, Status: enable it
        0x2410_0001, // s0 = 1
        STOP,
    ];
    let mut c = payload(&words);
    let recording = bus::record(&mut c);
    assert_eq!(c.run(budget(100)), stopped(14));
    assert_eq!(c.observe_cpu().register(16), Some(1));
    let (identity, log, trace) = bus::finish(&mut c, recording);
    let logged: Vec<_> = trace
        .iter()
        .filter_map(|(_, _, event)| match event {
            BusEvent::Cop0 { pc, lines, .. } => Some((*pc, *lines)),
            _ => None,
        })
        .collect();
    assert!(logged.contains(&(CODE + 32, 0x400)), "{logged:x?}");
    assert!(logged.iter().all(|&(pc, _)| pc != CODE + 48));
    identity.replay(&log[..]).unwrap();
}
