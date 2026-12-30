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

/// The ordinary core at the first word, from there on the Fast engine.
fn control(words: &[u32]) -> exact::Machine {
    let image = exact::CartridgeImage::from_bytes(cartridge(words)).unwrap();
    let mut m = exact::Machine::start_cartridge_ipl3(image).unwrap();
    let entry = m.run(exact::RunRequest {
        instruction_budget: 10_000_000,
        stop_at: Some(exact::VirtualAddress(CODE)),
        event_at: None,
    });
    assert_eq!(entry.exit, exact::ExecutionExit::ReachedPc);
    m.set_engine(exact::Engine::Fast);
    m
}

#[test]
fn a_function_turns_interrupts_off_and_on_as_the_fast_engine_does() {
    let (words, start) = guest();
    let mut control = control(&words);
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

#[test]
fn a_status_move_entered_by_a_jump_fills_no_line() {
    let words = [
        0,
        0,
        0,
        0,
        0,
        0,
        0x0800_0000 | (LOAD + 32) >> 2 & 0x03ff_ffff, // J to the next line
        0,
        0x4002_6000, // MFC0 v0, Status
        0x2403_0001,
        STOP,
    ];
    let mut control = control(&words);
    let mut interpreted = payload(&words);
    let mut compiled = payload(&words);
    compiled.set_cpu_functions(Some(prepare(LOAD, &words[..10])));
    // The jump takes its slot along, so nine requests run the ten words.
    for _ in 0..9 {
        let expected = control.run(exact::RunRequest {
            instruction_budget: 1,
            stop_at: None,
            event_at: None,
        });
        for c in [&mut interpreted, &mut compiled] {
            assert_eq!(c.run(budget(1)).retired, expected.retired);
            assert_eq!(c.state_digest(), control.state_digest());
        }
    }
    assert_eq!(control.observe_cpu().pc.0, CODE + 40);
}

/// Numbers below a bound, always the same for one seed.
struct Numbers(u64);

impl Numbers {
    fn below(&mut self, bound: u32) -> u32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 20) as u32 % bound
    }
}

/// One word that does not branch. t0 is the data in KSEG0, k1 in KSEG1.
fn plain(q: &mut Numbers) -> u32 {
    match q.below(12) {
        0..=2 => 0x4080_6000 | (2 + q.below(4)) << 16, // MTC0 v0 to a1, Status
        3 => 0x4000_6000 | (9 + q.below(3)) << 16,     // MFC0 t1 to t3, Status
        4 => 0x8d00_0040 | (2 + q.below(2)) << 16 | (q.below(2) * 4), // LW v0 or v1
        5 => 0xad09_0100 | (q.below(64) * 4),
        6 => 0x8d0a_0100 | (q.below(1024) * 4),
        7 => 0x4009_4800, // MFC0 t1, Count
        8 => 0x0149_0018, // MULT t2, t1
        9 => 0x8f6b_0100, // LW t3 from KSEG1
        _ => 0x2529_0001, // ADDIU t1
    }
}

/// A guest that copies a random loop to `to` and runs it there. Returns its
/// words and where the loop starts.
fn random_guest(seed: u64, to: u32) -> (Vec<u32>, usize) {
    let mut q = Numbers(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
    let mut lap = vec![
        0x3c02_3400,
        0x3442_8001, // v0: the timer and IE
        0x3c03_3400,
        0x3463_8000, // v1: without IE
    ];
    let length = 60 + q.below(80) as usize;
    let mut slot = false;
    while lap.len() < length {
        let room = length - lap.len();
        if !slot && room > 14 && q.below(5) == 0 {
            let skip = 1 + q.below(12);
            let target = to + 4 * (lap.len() as u32 + 1 + skip);
            lap.push(match q.below(4) {
                0 => 0x1000_0000 | skip,                      // BEQ zero, zero
                1 => 0x1520_0000 | skip,                      // BNE t1, zero
                2 => 0x5520_0000 | skip,                      // BNEL t1, zero
                _ => 0x0800_0000 | target >> 2 & 0x03ff_ffff, // J
            });
            slot = true;
        } else {
            lap.push(plain(&mut q));
            slot = false;
        }
    }
    lap.extend([0, 0x2652_ffff]); // s2 -= 1
    let back = -(lap.len() as i32) - 1;
    lap.extend([0x1640_0000 | back as u32 & 0xffff, plain(&mut q), 0, STOP]);

    let (mut words, start) = guest();
    words.truncate(start);
    words.extend([
        0x3c1b_a002, // k1 = data in KSEG1
        0x3c02_3400,
        0x3442_8001,
        0x3c03_3400,
        0x3463_8000,
        0x3c04_3400,
        0x3484_0001, // a0: IE, but nothing let through
        0x3c05_3000,
        0x34a5_8001, // a1: another FR
        0xad02_0040,
        0xad03_0044,
        0x2412_00c8, // s2 = 200 laps
    ]);
    // A direct jump keeps the high nibble of the caller's PC.
    let jump = if to >> 29 == 5 {
        &[
            0x3c0d_0000 | to >> 16,
            0x35ad_0000 | to & 0xffff,
            0x01a0_0008,
            0,
        ][..] // JR t5
    } else {
        &[0x0800_0000 | to >> 2 & 0x03ff_ffff, 0][..]
    };
    let from = LOAD + 4 * (words.len() as u32 + 11 + jump.len() as u32);
    words.extend([
        0x3c0c_0000 | from >> 16,
        0x358c_0000 | from & 0xffff, // t4 = the loop here
        0x3c0d_0000 | to >> 16,
        0x35ad_0000 | to & 0xffff, // t5 = where it runs
        0x240e_0000 | lap.len() as u32,
        0x8d8f_0000, // LW t7, 0(t4)
        0xadaf_0000, // SW t7, 0(t5)
        0x258c_0004,
        0x25ce_ffff,
        0x15c0_fffb, // BNE t6, zero, back to the load
        0x25ad_0004,
    ]);
    words.extend_from_slice(jump);
    let start = words.len();
    assert_eq!(LOAD + 4 * start as u32, from);
    words.extend(lap);
    (words, start)
}

#[test]
fn random_loops_with_status_moves_match_the_fast_engine() {
    let mut interrupts = 0;
    for seed in 1..=32 {
        // Any place in a line, in one of four RDRAM banks.
        let base = if seed <= 16 { 0x8003_0000 } else { 0xa003_0000 };
        let to = base + ((seed as u32 % 4) << 20) + 4 * (seed as u32 % 8);
        let (words, start) = random_guest(seed, to);
        let code = prepare(to, &words[start..words.len() - 1]);
        let mut control = control(&words);
        let mut interpreted = payload(&words);
        let mut compiled = payload(&words);
        compiled.set_cpu_functions(Some(code.clone()));
        let recording = bus::record(&mut compiled);
        let mut q = Numbers(seed);
        loop {
            let most = [7, 100, 3000][q.below(3) as usize];
            let instructions = u64::from(1 + q.below(most));
            let expected = control.run(exact::RunRequest {
                instruction_budget: instructions,
                stop_at: None,
                event_at: None,
            });
            let cpu = control.observe_cpu();
            for c in [&mut interpreted, &mut compiled] {
                assert_eq!(c.run(budget(instructions)).retired, expected.retired);
                assert_eq!(
                    c.observe_cpu().time.ticks(),
                    cpu.time.ticks(),
                    "seed {seed} at {:x}",
                    cpu.pc.0
                );
                // A digest reads all memory, so not after every short request.
                if instructions > 100 || expected.retired < instructions {
                    assert_eq!(c.state_digest(), control.state_digest(), "seed {seed}");
                }
            }
            match expected.exit {
                exact::ExecutionExit::InterruptDelivered => interrupts += 1,
                exact::ExecutionExit::BudgetExhausted => {}
                exact::ExecutionExit::UnsupportedInstruction { word: STOP } => break,
                other => panic!("seed {seed}: {other:?} at {:x}", cpu.pc.0),
            }
        }
        let share = compiled.cpu_share().unwrap();
        assert!(share.compiled > share.stepped_inside, "{share:?}");
        let (identity, log, _) = bus::finish(&mut compiled, recording);
        identity.replay(&log[..]).unwrap();
        identity.replay_with_functions(&log[..], code).unwrap();
    }
    assert!(interrupts > 50, "{interrupts}");
}
