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
