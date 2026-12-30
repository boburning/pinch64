// SPDX-License-Identifier: GPL-3.0-or-later

//! Deliberately shallow build. A warms C, calls unmapped B, then calls C
//! again. All execution stays on one Fast v2 cartridge.

mod record;

use super::super::{
    events::{advance, interrupt},
    rsp,
};
use super::{Arc, CODE, LOAD, Prepared, STOP, at, budget, bus, part, payload, share, stopped};
use pinch64_hybrid_machine::{BusEvent, Position, ReplayCounts};

const B: usize = 32;
const C: usize = 48;
const VECTOR: u64 = 0xffff_ffff_8000_0180;

fn guest(compare: u32, replace: bool) -> Vec<u32> {
    let mut w = vec![
        0x4080_6000, // disable interrupts
        0x3c08_a000, // t0 = uncached RDRAM
    ];
    rsp::write(
        &mut w,
        8,
        0x180,
        &[
            0x4080_5800, // acknowledge by writing Compare
            0xad09_000c, // set all six MI masks
            0x2694_0001, // count handlers in s4
            0x4200_0018, // ERET
        ],
    );
    w.extend([
        0x3c08_a430, // t0 = MI registers
        0x2409_0aaa, // t1 = set all masks
        0x240a_0555, // t2 = clear all masks
        0x2414_0000, // s4 = 0
        0x2410_0000, // s0 = 0
        0x2411_0000, // s1 = 0
        0x0c00_4030, // JAL C
        0xad0a_000c, // clear all masks
        0x340c_8001, // IM7 | IE
        0x408c_6000, // MTC0 t4, Status
        0x240b_0000 | compare,
        0x4080_4800, // MTC0 zero, Count
        0x408b_5800, // MTC0 t3, Compare
        0x0c00_4020, // JAL B
        0x2610_0001, // s0 += 1
        0x0c00_4030, // JAL C after B returns
        0x2610_0040, // s0 += 64
        STOP,
    ]);
    assert_eq!(w.len(), B);
    w.extend([
        0x2610_0002, // B: s0 += 2
        0x2610_0004,
        0x2610_0008,
        0x8d12_000c, // read MI masks into s2
        0x3c0d_a001, // t5 = uncached alias of code
        0x3c0e_2631,
        0x35ce_0003,                           // t6 = ADDIU s1, s1, 3
        if replace { 0xadae_00c0 } else { 0 }, // replace C in place
        0x2610_0010,
        0x03e0_0008, // JR ra
        0x2610_0020,
    ]);
    w.resize(C, STOP);
    w.extend([
        0x2631_0001, // C: s1 += 1
        0x2631_0002,
        0x03e0_0008, // JR ra
        0x2631_0004,
    ]);
    w
}

fn build(words: &[u32]) -> Arc<Prepared> {
    let a = part(LOAD, &words[..B]);
    let c = part(LOAD + 4 * C as u32, &words[C..]);
    Arc::new(Prepared::compile(&format!("{a}\n{c}")).unwrap())
}

fn check_effects(mut trace: Vec<(u64, Position, BusEvent)>, timer: bool, compare: u32) {
    let irq = u64::from(timer);
    let mask = 63 * irq;
    let store = |pc, value: u32| BusEvent::Store {
        pc,
        physical: 0x0430_000c,
        width: 4,
        bytes: value.to_be_bytes().to_vec(),
    };
    let mut effects = vec![(1, at(21, 0), store(CODE + 0x54, 0x555))];
    if timer {
        // Delivery and the handler's Compare write share a position.
        // Check their order before separating the COP0 inputs below.
        assert!(trace.windows(2).any(|pair| {
            matches!(pair[0].2, BusEvent::Interrupt { .. })
                && matches!(pair[1].2, BusEvent::Cop0 { pc: VECTOR, .. })
        }));
        effects.push((1, at(36, 0), BusEvent::Interrupt { lines: 0x8000 }));
        effects.push((1, at(37, 0), store(VECTOR + 4, 0xaaa)));
    }
    effects.push((
        1,
        at(36 + 4 * irq, 0),
        BusEvent::Load {
            pc: CODE + 0x8c,
            physical: 0x0430_000c,
            bytes: (mask as u32).to_be_bytes().to_vec(),
        },
    ));
    let mut writes = Vec::new();
    let mut times = Vec::new();
    trace.retain(|(segment, pos, event)| {
        let BusEvent::Cop0 {
            pc,
            time,
            lines,
            value,
            ..
        } = event
        else {
            return true;
        };
        assert_eq!(*segment, 1);
        writes.push((*pos, *pc, *lines, value.unwrap()));
        times.push(*time);
        false
    });
    assert_eq!(trace, effects);
    let mut expected = vec![
        (at(0, 0), CODE, 0, 0),
        (at(27, 0), CODE + 0x5c, 0, 0x8001),
        (at(29, 0), CODE + 0x64, 0, 0),
        (at(30, 0), CODE + 0x68, 0, u64::from(compare)),
    ];
    if timer {
        expected.push((at(36, 0), VECTOR, 0x8000, 0));
    }
    assert_eq!(writes, expected);
    assert_eq!(times[3], times[2] + 1);
    if timer {
        assert_eq!(times[4], times[2] + 52);
    }
}

fn route(timer: bool, replace: bool) {
    // Count starts at T. The first increment is at T+4, then every
    // two ticks. Compare issues at T+1 and takes two ticks. JAL and
    // its slot cost two more. The cold line in B takes 44 ticks, so
    // the third ADDIU ends at T+52, just when Count reaches 25.
    let compare = if timer { 25 } else { 10_000 };
    let words = guest(compare, replace);
    let code = build(&words);
    let mut plain = payload(&words);
    let mut native = payload(&words);
    native.set_cpu_functions(Some(code.clone()));
    let logs = [bus::record(&mut plain), bus::record(&mut native)];

    for m in [&mut plain, &mut native] {
        advance(m, 33); // 29 in A and a complete first call to C
        let start = m.observe_cpu();
        assert_eq!(start.pc.0, CODE + 0x80);
        assert_eq!(start.register(31), Some(CODE + 0x74));
        assert_eq!(&start.registers()[16..=17], &[1, 7]);
        assert_eq!(m.debug_registers().cause.unwrap() & 0x8000, 0);
    }
    // The only reference steps so far are four MTC0s and the MI store.
    share(&native, [28, 0, 5, 0]);
    let saved = plain.snapshot_bytes().unwrap();
    assert!(native.snapshot_bytes().unwrap() == saved);
    if timer {
        for m in [&mut plain, &mut native] {
            let before = m.observe_cpu().time.ticks();
            assert_eq!(m.run(budget(100)), interrupt(3));
            assert_eq!(m.observe_cpu().pc.0, VECTOR);
            assert_eq!(m.observe_cpu().register(16), Some(15));
            let ex = m.exception_registers();
            assert_eq!(ex.time.ticks(), before + 47);
            assert_eq!(ex.epc.0, CODE + 0x8c);
            assert_eq!(ex.cause & 0x8000_807c, 0x8000); // IP7, no BD
            assert_eq!(m.position(), at(36, 0));
        }
        share(&native, [28, 3, 5, 0]);
        assert_eq!(native.state_digest(), plain.state_digest());
    }
    let irq = u64::from(timer);
    let mask = 63 * irq;
    for m in [&mut plain, &mut native] {
        advance(m, if timer { 4 + 8 } else { 11 });
        let back = m.observe_cpu();
        assert_eq!(back.pc.0, CODE + 0x74);
        assert_eq!(&back.registers()[16..=18], &[63, 7, mask]);
        assert_eq!(back.register(20), Some(irq));
    }
    // Only B's mask read and the handler's MTC0, store and ERET step.
    let outside = 1 + 3 * irq;
    share(&native, [28, 10 + irq, 5, outside]);
    let total = 50 + 4 * irq;
    for m in [&mut plain, &mut native] {
        assert_eq!(m.run(budget(100)), stopped(6));
        assert_eq!(m.observe_cpu().pc.0, CODE + 0x7c);
        let sum = if replace { 7 + 9 } else { 7 + 7 };
        assert_eq!(&m.observe_cpu().registers()[16..=17], &[127, sum]);
        assert_eq!(m.position(), at(total, 0));
    }
    // The second call and slot are generated. Replacing the first
    // word of C must exclude its entire four-word part on re-entry.
    let missed = if replace { 4 } else { 0 };
    share(&native, [34 - missed, 10 + irq + missed, 5, outside]);
    share(&plain, [0, total - 5 - outside, 0, 5 + outside]);
    assert_eq!(native.state_digest(), plain.state_digest());
    assert_eq!(native.stats(), plain.stats());

    let [first, second] = logs;
    let (control, expected, _) = bus::finish(&mut plain, first);
    let (id, bytes, trace) = bus::finish(&mut native, second);
    assert_eq!(id, control);
    assert!(bytes == expected);
    assert_eq!(id.at, at(total, 0));

    check_effects(trace, timer, compare);

    // Replay reserves a slot before a recorded event. The JAL before
    // the MI store and the last word before each of the Status and
    // Count writes run singly. The final JR can complete its slot.
    let compiled = 31 - missed;
    assert_eq!(
        id.replay_with_functions(&bytes[..], code.clone()).unwrap(),
        ReplayCounts {
            compiled,
            interpreted: total - compiled - 5 - outside,
            stepped: 5 + outside,
            checkpoints: 1,
            faults: 0,
        }
    );

    // Keep budgets identical when removing the recorder. A shorter
    // budget can run a generated block one word at a time.
    for (functions, control) in [(None, &plain), (Some(code.clone()), &native)] {
        let mut m = payload(&words);
        m.set_cpu_functions(functions.clone());
        advance(&mut m, 33);
        if timer {
            assert_eq!(m.run(budget(100)), interrupt(3));
        }
        advance(&mut m, if timer { 12 } else { 11 });
        assert_eq!(m.run(budget(100)), stopped(6));
        assert_eq!(m.position(), at(total, 0));
        assert_eq!(m.state_digest(), control.state_digest());
        assert_eq!(m.cpu_share(), control.cpu_share());
        assert_eq!(m.stats(), control.stats());

        // Restore at B with the timer armed, then remove caller cuts.
        m.restore(&saved).unwrap();
        m.set_cpu_functions(functions);
        if timer {
            assert_eq!(m.run(budget(100)), interrupt(3));
        }
        assert_eq!(m.run(budget(100)), stopped(if timer { 18 } else { 17 }));
        assert_eq!(m.state_digest(), plain.state_digest());
        assert_eq!(m.position(), at(total, 0));
    }

    // No cuts from entry apart from interrupt delivery.
    let mut m = payload(&words);
    m.set_cpu_functions(Some(code));
    if timer {
        assert_eq!(m.run(budget(100)), interrupt(36));
    }
    assert_eq!(m.run(budget(100)), stopped(if timer { 18 } else { 50 }));
    assert_eq!(m.position(), at(total, 0));
    assert_eq!(m.state_digest(), plain.state_digest());
    share(&m, [34 - missed, 10 + irq + missed, 5, outside]);
}

#[test]
fn an_omitted_callee_returns_to_generated_code_with_or_without_an_interrupt() {
    route(false, false);
    route(true, false);
}

#[test]
fn an_omitted_callee_can_replace_a_previously_generated_target() {
    route(true, true);
}

#[test]
fn an_unsupported_word_in_an_omitted_callee_stops_before_return() {
    let mut words = guest(25, false);
    words[B + 3] = STOP; // first instruction after ERET
    let mut plain = payload(&words);
    let mut native = payload(&words);
    native.set_cpu_functions(Some(build(&words)));
    for m in [&mut plain, &mut native] {
        assert_eq!(m.run(budget(100)), interrupt(36));
        assert_eq!(m.run(budget(100)), stopped(4));
        assert_eq!(m.run(budget(1)), stopped(0));
        assert_eq!(m.observe_cpu().pc.0, CODE + 0x8c);
        assert_eq!(&m.observe_cpu().registers()[16..=17], &[15, 7]);
        assert_eq!(m.observe_cpu().register(20), Some(1));
        assert_eq!(m.position(), at(40, 0));
    }
    share(&native, [28, 4, 5, 3]);
    assert_eq!(native.state_digest(), plain.state_digest());
}
