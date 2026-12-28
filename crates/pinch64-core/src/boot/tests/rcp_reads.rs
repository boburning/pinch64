// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;
use crate::GuestTime;
use crate::m1::Si;

const MI: u64 = UNCACHED_CODE + 0x0430_0000;
const VI: u64 = UNCACHED_CODE + 0x0440_0000;
const AI: u64 = UNCACHED_CODE + 0x0450_0000;
const SI: u64 = UNCACHED_CODE + 0x0480_0000;

/// The Accu64 #1400 body at each of the six CPU/Count phases: MFC0,
/// two producer slots, MFC0, two NOPs, an ADDU of both slots and a final
/// MFC0. A slot is an ALU copy or an LW of `offset` from `base`. With
/// `adjacent` the ADDU directly follows the slots instead. Returns the
/// middle and final Count intervals and the loaded values.
fn bracket(
    setup: fn(&mut Machine),
    base: u64,
    offset: u32,
    reads: [bool; 2],
    adjacent: bool,
) -> Vec<([u32; 2], [u64; 2])> {
    (0..6)
        .map(|skip| {
            let mut program = [0; 21];
            program[6] = 0xbe74_0020; // Fill I, 32(s3)
            program[7] = 0xbe74_0040; // Fill I, 64(s3)
            program[13] = 0x4009_4800; // mfc0 t1, Count
            program[14] = if reads[0] {
                0x8d0a_0000 | offset
            } else {
                0x0000_5025
            }; // t2
            program[15] = if reads[1] {
                0x8d0d_0000 | offset
            } else {
                0x0000_6825
            }; // t5
            let addu = 0x014d_7021; // addu t6, t2, t5
            let middle = 0x400c_4800; // mfc0 t4, Count
            if adjacent {
                program[16] = addu;
                program[19] = middle;
            } else {
                program[16] = middle;
                program[19] = addu;
            }
            program[20] = 0x400f_4800; // mfc0 t7, Count
            let mut m = stall_probe(CACHED_CODE + 4 * skip, &program);
            m.cpu.gpr[19] = CACHED_CODE;
            m.cpu.gpr[8] = base;
            setup(&mut m);
            assert_eq!(run_probe(&mut m, 14 - skip).retired, 14 - skip);
            assert_eq!(run_probe(&mut m, 7).retired, 7);
            let since = |gpr: usize| (m.cpu.gpr[gpr] as u32).wrapping_sub(m.cpu.gpr[9] as u32);
            ([since(12), since(15)], [m.cpu.gpr[10], m.cpu.gpr[13]])
        })
        .collect()
}

struct Contrast {
    /// Middle and final read-minus-ALU Count for a read in the first
    /// slot, the second slot and both, on the spaced schedule.
    first: [u32; 2],
    second: [u32; 2],
    both: [u32; 2],
    /// Final Count with an immediate ADDU minus the spaced arm, two reads.
    adjacent: u32,
}

/// Paired by phase against the ALU arm of the same schedule.
fn contrasts(setup: fn(&mut Machine), base: u64, offset: u32) -> Vec<Contrast> {
    let alu = bracket(setup, base, offset, [false, false], false);
    let first = bracket(setup, base, offset, [true, false], false);
    let second = bracket(setup, base, offset, [false, true], false);
    let both = bracket(setup, base, offset, [true, true], false);
    let adjacent = bracket(setup, base, offset, [true, true], true);
    let minus = |arm: &[([u32; 2], [u64; 2])], phase: usize| {
        [0, 1].map(|stamp| arm[phase].0[stamp] - alu[phase].0[stamp])
    };
    (0..6)
        .map(|phase| {
            assert_eq!(alu[phase].1, [0, 0]);
            Contrast {
                first: minus(&first, phase),
                second: minus(&second, phase),
                both: minus(&both, phase),
                adjacent: adjacent[phase].0[1] - both[phase].0[1],
            }
        })
        .collect()
}

fn check(
    base: u64,
    offset: u32,
    one: std::ops::RangeInclusive<u32>,
    two: std::ops::RangeInclusive<u32>,
) {
    for (phase, c) in contrasts(|_| {}, base, offset).into_iter().enumerate() {
        let at = format!("{base:x}+{offset:x} at phase {phase}");
        for read in [c.first, c.second] {
            assert!(
                read.iter().all(|count| one.contains(count)),
                "{at}: one read {read:?}"
            );
        }
        assert!(
            c.both.iter().all(|count| two.contains(count)),
            "{at}: two reads {:?}",
            c.both
        );
        assert!(
            (0..=1).contains(&c.adjacent),
            "{at}: adjacent {}",
            c.adjacent
        );
    }
}

#[test]
fn vi_reads_match_the_console_read_minus_alu_contrasts() {
    // Accu64 #1400 with the format off: one VI_CURRENT or VI_WIDTH read
    // adds a median 10–12 Count in either slot (single samples reach 13)
    // and two add 21–22. Moving the ADDU next to the reads adds 0–1. The
    // mirror shares the register by inference. Both reads see one value.
    for offset in [0x10, 0x08, 0x48] {
        check(VI, offset, 10..=12, 21..=22);
        assert!(
            bracket(|_| {}, VI, offset, [true, true], false)
                .iter()
                .all(|(_, [a, b])| a == b)
        );
    }
}

#[test]
fn ai_reads_match_the_console_read_minus_alu_contrast() {
    // Accu64 #1401 stamps after the producer: one AI_LEN or AI_STATUS
    // read adds 10–11 Count, apart from rare longer reads, both idle and
    // in its enabled-active arm. Here the cost does not depend on AI busy
    // or enabled state. No AI sample or RDRAM fetch falls in the probe,
    // and #1401 did not target reads coincident with one.
    fn playing(m: &mut Machine) {
        let tick = m.cpu.time.ticks();
        let layout = m.rdram_map();
        let ai = m.cartridge_ai.as_mut().expect("cartridge AI");
        // A buffer away from the probe code, at the 0x5F0 DAC rate.
        for (register, value) in [
            (0x10, 0x5f0),
            (0x14, 15),
            (8, 1),
            (0, 0x10_0000),
            (4, 0x4000),
        ] {
            assert!(ai.write(register, value, tick, layout));
        }
        // DMA busy and enabled, with the buffer far longer than the probe.
        // Queuing it also raises MI.AI, which the reads do not touch.
        assert_eq!(ai.read(0x0c).unwrap() & 0x4200_0000, 0x4200_0000);
    }
    fn idle(_: &mut Machine) {}
    for (setup, arm) in [(idle as fn(&mut Machine), "idle"), (playing, "playing")] {
        for offset in [0x04, 0x0c] {
            for (phase, c) in contrasts(setup, AI, offset).into_iter().enumerate() {
                for read in [c.first, c.second] {
                    assert!(
                        (10..=11).contains(&read[0]),
                        "{offset:x} {arm} at phase {phase}: {read:?}"
                    );
                }
            }
        }
    }
}

#[test]
fn mi_reads_match_the_console_read_minus_alu_contrasts() {
    // Accu64 #1400: one MI_VERSION read adds 5–6 Count and two add 11–12.
    // The other MI registers and mirrors share that port by inference.
    for offset in [0x04, 0x00, 0x08, 0x0c, 0x24] {
        check(MI, offset, 5..=6, 11..=12);
    }
    assert!(
        bracket(|_| {}, MI, 0x04, [true, true], false)
            .iter()
            .all(|(_, values)| *values == [0x0202_0102; 2])
    );
}

#[test]
fn a_vi_read_service_resumes_across_an_event_and_restore() {
    // Two back-to-back VI_CURRENT reads through a mirror. An event lands
    // in the first read's service. The original and a byte snapshot
    // resumed with integer IR both finish it once, then issue the second.
    let mut m = stall_probe(CACHED_CODE, &[0, 0x8d09_0050, 0x8d0a_0050, 0]);
    m.cpu.gpr[8] = VI;
    assert_eq!(run_probe(&mut m, 2).retired, 2);
    let first = m.cpu.time.ticks() - 1;
    let current = u64::from(m.vi.as_ref().unwrap().read(4));
    assert_eq!(m.cpu.gpr[9], current);
    let at = GuestTime::from_ticks(first + 13);
    let mut request = RunRequest {
        instruction_budget: 2,
        event_at: Some(at),
        stop_at: None,
    };
    assert_eq!(
        m.run(request),
        RunReport {
            exit: ExecutionExit::EventDue { at },
            retired: 0
        }
    );
    assert!((9..=10).contains(&pending_stall(&m)));
    let saved = crate::Snapshot::from_bytes(&m.snapshot_bytes(), &m).unwrap();
    assert_eq!(run_probe(&mut m, 1).retired, 1);
    let second = m.cpu.time.ticks() - 1;
    assert!((22..=23).contains(&(second - first)), "{}", second - first);
    assert_eq!(m.cpu.gpr[9], current);
    assert_eq!(m.cpu.gpr[10], current);
    let expected = m.state_digest();
    m.restore(&saved);
    request.event_at = None;
    request.instruction_budget = 1;
    assert_eq!(m.run_integer_ir(request).ir_retired, 1);
    assert_eq!(m.state_digest(), expected);
}

#[test]
fn si_status_reads_match_the_console_bracket() {
    // Accu64 #559 v1 brackets each warm SI_STATUS read as MFC0, LW, a
    // dependent OR and MFC0, and takes 12–15 Count over the whole sweep.
    // The interface is idle here; the console's posted-write arm differed
    // by −1 to +2 Count. SI_DRAM_ADDR and the mirror share the port by
    // inference.
    for offset in [0x18, 0x00, 0x38] {
        for skip in 0..6 {
            let mut program = [0; 17];
            program[6] = 0xbe74_0020; // Fill I, 32(s3)
            program[7] = 0xbe74_0040; // Fill I, 64(s3)
            program[13] = 0x4015_4800; // mfc0 s5, Count
            program[14] = 0x8cac_0000 | offset; // lw t4, offset(a1)
            program[15] = 0x0180_6025; // or t4, t4, zero
            program[16] = 0x400d_4800; // mfc0 t5, Count
            let mut m = stall_probe(CACHED_CODE + 4 * skip, &program);
            m.cpu.gpr[19] = CACHED_CODE;
            m.cpu.gpr[5] = SI;
            assert!(m.cartridge_si.is_some());
            assert_eq!(run_probe(&mut m, 14 - skip).retired, 14 - skip);
            assert_eq!(run_probe(&mut m, 3).retired, 3);
            let count = (m.cpu.gpr[13] as u32).wrapping_sub(m.cpu.gpr[21] as u32);
            // The DPC service gives 12–13 in this bracket, as in RDO1.
            assert!(
                (12..=13).contains(&count),
                "{offset:x} at phase {skip}: {count}"
            );
            let register = Si::register(PhysicalAddress(0x0480_0000 | offset)).unwrap();
            let expected = m.cartridge_si.as_ref().unwrap().read(register).unwrap();
            assert_eq!(m.cpu.gpr[12], u64::from(expected));
        }
    }
}

const PI: u64 = UNCACHED_CODE + 0x0460_0000;

/// A warm, isolated PI-register body with the PRP1 five observation
/// slots, neutral/consuming XOR, and common close. Measure guest CPU
/// clocks (the console disambiguates both Count halves), not host time.
fn pi_register_body(skip: u64, slots: [Option<u32>; 5], consume: bool) -> (usize, u64) {
    let mut program = [0; 21];
    program[6] = 0xbe74_0020; // Fill I, 32(s3)
    program[7] = 0xbe74_0040; // Fill I, 64(s3)
    for (index, offset) in slots.into_iter().enumerate() {
        if let Some(offset) = offset {
            program[14 + index] = 0x8d00_0000 | ((10 + index as u32) << 16) | offset;
        }
    }
    // XOR t7,zero,zero, or XOR t7,t6,zero immediately after slot 4.
    program[19] = if consume { 0x01c0_7826 } else { 0x0000_7826 };
    let mut m = stall_probe(CACHED_CODE + 4 * skip, &program);
    m.cpu.gpr[19] = CACHED_CODE;
    m.cpu.gpr[8] = PI;
    assert_eq!(run_probe(&mut m, 14 - skip).retired, 14 - skip);
    assert_eq!(pending_stall(&m), 0);
    let start = m.cpu.time.ticks();
    let pi = m.pi.as_ref().unwrap();
    assert_eq!(pi.read_word(PhysicalAddress(0x0460_0010)).unwrap() & 3, 0);
    let values = slots.map(|offset| {
        offset.map(|offset| pi.read_word(PhysicalAddress(0x0460_0000 + offset)).unwrap())
    });
    assert_eq!(run_probe(&mut m, 7).retired, 7);
    assert_eq!(pending_stall(&m), 0);
    for (index, value) in values.into_iter().enumerate() {
        if let Some(value) = value {
            assert_eq!(m.cpu.gpr[10 + index], u64::from(value));
        }
    }
    if consume {
        assert_eq!(m.cpu.gpr[15], m.cpu.gpr[14]);
    }
    ((start % 6) as usize, m.cpu.time.ticks() - start)
}

#[test]
fn pi_register_reads_match_the_console_single_and_pair_clock_contrasts() {
    // Accu64 PAR1/PRP1 measured warmed reads after a completed DMA and
    // its acknowledged IRQ, with zero fresh-versus-aged nominal shift.
    // PDR1 also measured the timing-register port. The independent
    // fixture here uses the isolated idle register path, not contention.
    // PRP1 aligns a single three-phase rotation using the head STATUS
    // controls, then predicts every pair without refitting the phase.
    let mut singles = [0; 6];
    let mut skips = [0; 6];
    for skip in 0..6 {
        let (phase, dry) = pi_register_body(skip, [None; 5], false);
        assert_eq!(dry, 7);
        assert_eq!(singles[phase], 0, "duplicate phase {phase}");
        let (observed, clocks) =
            pi_register_body(skip, [Some(0x10), None, None, None, None], false);
        assert_eq!(observed, phase);
        singles[phase] = clocks;
        skips[phase] = skip;
    }
    let nominal = [29, 28, 28]; // seven dry clocks + 22/21/21
    let rotation = (0..3)
        .find(|&r| (0..6).all(|phase| singles[phase] == nominal[(phase + r) % 3]))
        .unwrap_or_else(|| panic!("PI STATUS single-read clocks: {singles:?}"));
    let pairs = [[50, 49, 50], [51, 50, 49], [50, 49, 49], [50, 49, 50]];
    for (phase, skip) in skips.into_iter().enumerate() {
        let column = (phase + rotation) % 3;
        for offset in [0, 4, 0x10, 0x14, 0x20, 0x30, 0x50] {
            assert_eq!(
                pi_register_body(skip, [Some(offset), None, None, None, None], false),
                (phase, nominal[column])
            );
        }
        // The mirror uses the same inferred port service. Unmeasured
        // length and external latch words retain the 38-clock cost.
        for offset in [8, 0x0c, 0x34, 0x38] {
            assert_eq!(
                pi_register_body(skip, [Some(offset), None, None, None, None], false),
                (phase, 45)
            );
        }
        for (first, second) in [(0x10, 0x10), (0, 4), (4, 0)] {
            for (gap, expected) in pairs.iter().enumerate() {
                let mut slots = [None; 5];
                slots[0] = Some(first);
                slots[gap + 1] = Some(second);
                assert_eq!(
                    pi_register_body(skip, slots, false),
                    (phase, expected[column]),
                    "phase {phase}, gap {gap}"
                );
            }
        }
        assert_eq!(
            pi_register_body(skip, [Some(0), Some(4), Some(0x10), None, None], false),
            (phase, [72, 71, 71][column])
        );
        let slots = [None, None, None, None, Some(0x20)];
        let (_, neutral) = pi_register_body(skip, slots, false);
        assert_eq!(pi_register_body(skip, slots, true), (phase, neutral + 1));
    }
}

#[test]
fn a_pi_read_service_resumes_across_an_event_and_restore() {
    // Back-to-back status port reads with the same register
    // selected through a mirror. Stop inside the first nominal service,
    // then compare exact and restored integer IR without charging it twice.
    let mut m = stall_probe(CACHED_CODE, &[0, 0x8d09_0010, 0x8d0a_0050, 0]);
    m.cpu.gpr[8] = PI;
    assert_eq!(run_probe(&mut m, 2).retired, 2);
    let first = m.cpu.time.ticks() - 1;
    let status = u64::from(
        m.pi.as_ref()
            .unwrap()
            .read_word(PhysicalAddress(0x0460_0010))
            .unwrap(),
    );
    assert_eq!(m.cpu.gpr[9], status);
    let at = GuestTime::from_ticks(first + 13);
    let request = RunRequest {
        instruction_budget: 2,
        event_at: Some(at),
        stop_at: None,
    };
    assert_eq!(
        m.run(request),
        RunReport {
            exit: ExecutionExit::EventDue { at },
            retired: 0
        }
    );
    assert!((9..=10).contains(&pending_stall(&m)));
    let saved = crate::Snapshot::from_bytes(&m.snapshot_bytes(), &m).unwrap();
    assert_eq!(run_probe(&mut m, 1).retired, 1);
    assert!((22..=23).contains(&(m.cpu.time.ticks() - 1 - first)));
    assert_eq!(m.cpu.gpr[9], status);
    assert_eq!(m.cpu.gpr[10], status);
    let expected = m.state_digest();
    m.restore(&saved);
    assert_eq!(
        m.run_integer_ir(RunRequest {
            instruction_budget: 1,
            event_at: None,
            stop_at: None
        })
        .ir_retired,
        1
    );
    assert_eq!(m.state_digest(), expected);
}

#[test]
fn fast_engine_pi_word_uses_the_shared_exact_service() {
    // A fast RDRAM burst ends before an MMIO access. Its exact step
    // inherits the corrected service, not a new fast-specific override.
    let mut program = vec![0; 260];
    program[257] = 0x8d09_0010; // LW t1, PI_STATUS(t0)
    let mut m = stall_probe(CACHED_CODE + 0x400, &program);
    m.cpu.gpr[8] = PI;
    m.set_engine(crate::Engine::Fast);
    assert_eq!(run_probe(&mut m, 1).retired, 1);
    assert_eq!(m.engine(), crate::Engine::Fast);
    let status = u64::from(
        m.pi.as_ref()
            .unwrap()
            .read_word(PhysicalAddress(0x0460_0010))
            .unwrap(),
    );
    let start = m.cpu.time.ticks();
    assert_eq!(run_probe(&mut m, 1).retired, 1);
    assert_eq!(m.engine(), crate::Engine::Fast);
    assert_eq!(m.cpu.gpr[9], status);
    assert_eq!(
        m.cpu.time.ticks() - start,
        [22, 23, 22][(start % 3) as usize]
    );
    assert_eq!(pending_stall(&m), 0);
}
