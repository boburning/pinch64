// SPDX-License-Identifier: GPL-3.0-or-later

//! One authored case table for the live kernel, the two interpreters and
//! the loaded functions. Obtain each pre-state by running guest instructions
//! on the exact machine, independently of any burst, compiler or fallback.

use super::exact;

pub(super) const ENTRY: u64 = 0xffff_ffff_8000_0400;
pub(super) const CACHED_STORE: &[u32] = &[
    0x4008_8000,
    0x3908_0001,
    0x4088_8000,
    0,
    0, // Config.K0 = 3
    0x3c09_8000,
    0x240a_2468,
    0xad2a_2000, // cached store at 0x2000
];

pub(super) fn advance(machine: &mut exact::Machine, count: u64) {
    let r = machine.run(exact::RunRequest {
        stop_at: None,
        event_at: None,
        instruction_budget: count,
    });
    assert_eq!(
        (r.retired, r.exit),
        (count, exact::ExecutionExit::BudgetExhausted)
    );
}

pub(super) fn halfway_program(mode: u32) -> Vec<u32> {
    vec![
        0x3c08_2400,
        0x4088_6000, // CU1 and FR
        0x3c09_3f80,
        0x4489_1000, // f2 = 1
        0x3c0a_3380,
        0x448a_2000, // f4 = 2^-24
        0x240b_0000 | mode,
        0x44cb_f800, // CTC1 t3,FCSR
        0x4604_1180, // ADD.S f6,f2,f4
        0x400c_7800, // MFC0 t4,PRId
        0x4404_3000,
        0x4445_f800, // MFC1 a0,f6 and CFC1 a1,FCSR
        0x44c0_f800, // CTC1 zero,FCSR
        0x4446_f800, // CFC1 a2,FCSR
    ]
}

#[derive(Clone, Copy, Debug)]
pub(super) enum Expect {
    Register(u64),
    HiLo(u64, u64),
    StepHiLo(u64, u64),
    Overflow,
    Reserved,
    Unsupported,
}

pub(super) struct Boundary {
    pub(super) name: &'static str,
    pub(super) a: u64,
    pub(super) b: u64,
    pub(super) instruction: u32,
    pub(super) expect: Expect,
    pub(super) words: Vec<u32>,
}

pub(super) fn boundary_words() -> impl Iterator<Item = Boundary> {
    // The VR4300 has measured, non-MIPS32 behavior for mixed-width shifts,
    // MULT's signed 35-bit RT and DIV's full-width divisor. Keep plain
    // architectural expectations alongside the exact-machine comparison.
    use Expect::*;
    const fn special(rs: u32, rt: u32, rd: u32, sa: u32, fun: u32) -> u32 {
        rs << 21 | rt << 16 | rd << 11 | sa << 6 | fun
    }
    fn literal(reg: u32, value: u64) -> [u32; 6] {
        let lui = |half: u64| 0x3c00_0000 | reg << 16 | half as u16 as u32;
        let ori = |half: u64| 0x3400_0000 | reg << 21 | reg << 16 | half as u16 as u32;
        [
            lui(value >> 48),
            ori(value >> 32),
            special(0, reg, reg, 16, 0x38),
            ori(value >> 16),
            special(0, reg, reg, 16, 0x38),
            ori(value),
        ]
    }
    let neg = |x: i64| x as u64;
    // Cases are a table rather than individually repeated machine setups.
    #[rustfmt::skip]
    let cases = [
        ("SRA full source", 0, 0x1_0000_0000, special(0, 9, 2, 1, 3), Register(0xffff_ffff_8000_0000)),
        ("SRL low word", 0, 0x1_0000_0000, special(0, 9, 2, 1, 2), Register(0)),
        ("SRAV full source", 1, 0x1_0000_0000, special(8, 9, 2, 0, 7), Register(0xffff_ffff_8000_0000)),
        ("SRLV low word", 1, 0x1_0000_0000, special(8, 9, 2, 0, 6), Register(0)),
        ("ADDU low word", 0x1234_5678_7fff_ffff, 1, special(8, 9, 2, 0, 0x21), Register(0xffff_ffff_8000_0000)),
        ("SUBU low word", 0x8765_4321_0000_0000, 1, special(8, 9, 2, 0, 0x23), Register(u64::MAX)),
        ("DADDU wrap", u64::MAX, 1, special(8, 9, 2, 0, 0x2d), Register(0)),
        ("DSUBU wrap", 0, 1, special(8, 9, 2, 0, 0x2f), Register(u64::MAX)),
        ("MULT full RS", 0x1_0000_0001, 2, special(8, 9, 0, 0, 0x18), HiLo(2, 2)),
        ("MULT signed 35-bit RT", 2, 0x4_0000_0001, special(8, 9, 0, 0, 0x18), HiLo(neg(-8), 2)),
        ("MULTU low words", 0xdead_beef_ffff_ffff, 2, special(8, 9, 0, 0, 0x19), HiLo(1, neg(-2))),
        ("DIV full divisor", 25, 0x1_0000_0002, special(8, 9, 0, 0, 0x1a), HiLo(25, 0)),
        ("DIV signed", neg(-7), 2, special(8, 9, 0, 0, 0x1a), HiLo(neg(-1), neg(-3))),
        ("DIVU low words", u64::MAX, 2, special(8, 9, 0, 0, 0x1b), HiLo(1, 0x7fff_ffff)),
        ("DMULT signed", neg(-1), 2, special(8, 9, 0, 0, 0x1c), HiLo(neg(-1), neg(-2))),
        ("DMULTU wide", u64::MAX, 2, special(8, 9, 0, 0, 0x1d), HiLo(1, neg(-2))),
        ("DDIV signed", neg(-7), 2, special(8, 9, 0, 0, 0x1e), HiLo(neg(-1), neg(-3))),
        ("DDIVU wide", u64::MAX, 2, special(8, 9, 0, 0, 0x1f), HiLo(1, 0x7fff_ffff_ffff_ffff)),
        ("DIV zero fallback", neg(-7), 0, special(8, 9, 0, 0, 0x1a), StepHiLo(neg(-7), 1)),
        // Pinned Thar0/N64-IntegerMulDiv-Test ba98a31f, as in reference_hi_lo.
        ("DIV measured mismatched signs", 18, 0x0000_0000_ffff_fffe, special(8, 9, 0, 0, 0x1a), StepHiLo(0x5555_5568, 0xffff_ffff_aaaa_aaab)),
        // The exact interpreter intentionally refuses this unresolved boundary.
        ("DIV unresolved mismatched signs", 32, 0xffff_ffe8_0000_0030, special(8, 9, 0, 0, 0x1a), Unsupported),
        ("DIVU low zero fallback", 25, 0x1_0000_0000, special(8, 9, 0, 0, 0x1b), StepHiLo(25, u64::MAX)),
        ("DDIV overflow fallback", 0x8000_0000_0000_0000, u64::MAX, special(8, 9, 0, 0, 0x1e), StepHiLo(0, 0x8000_0000_0000_0000)),
        ("ADD overflow", 0x7fff_ffff, 1, special(8, 9, 2, 0, 0x20), Overflow),
        ("reserved SPECIAL2", 0, 0, 0x7000_0000, Reserved),
    ];
    cases.into_iter().map(|(name, a, b, instruction, expect)| {
        let mut words = literal(8, a).to_vec();
        words.extend(literal(9, b));
        words.extend([
            special(8, 0, 0, 0, 0x11),
            special(9, 0, 0, 0, 0x13),
            0x2402_55aa,
        ]);
        words.extend([instruction, 0x0000_000d]); // Refuse the next word if reached.
        Boundary {
            name,
            a,
            b,
            instruction,
            expect,
            words,
        }
    })
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct State {
    pub(super) pc: u64,
    pub(super) r: [u64; 32],
    pub(super) hi: u64,
    pub(super) lo: u64,
    pub(super) f: [u64; 32],
    pub(super) fcsr: u32,
}

impl State {
    fn read(m: &exact::Machine) -> Self {
        let cpu = m.observe_cpu();
        let debug = m.debug_registers();
        assert!(cpu.delay_slot.is_none());
        Self {
            pc: cpu.pc.0,
            r: *cpu.registers(),
            hi: debug.hi,
            lo: debug.lo,
            // Only the halfway sums start with nonzero FPRs.
            f: [0; 32],
            fcsr: m.exception_registers().unwrap().fcsr,
        }
    }
}

/// The outcome in the burst, before any exact step. Each classification
/// also checks what the exact engine actually did with the same word.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Outcome {
    Matched,
    ExactStep,
    Exception,
    Unsupported,
    InexactOmitted,
}

pub(super) struct Sample {
    pub(super) name: String,
    pub(super) program: Vec<u32>,
    pub(super) before: State,
    pub(super) expected: (bool, State),
    outcome: Outcome,
    pub(super) cop1: bool,
}

impl Sample {
    pub(super) fn instruction(&self) -> u32 {
        self.program[((self.before.pc - ENTRY) / 4) as usize]
    }

    pub(super) fn data(&self) -> [u32; 512] {
        let mut data = [0; 512];
        if self.instruction() >> 26 == 0x2f {
            // The guest's LW filled the clean D line for 0x80002010.
            data[1] = 0x2010 / 16 + 1;
        }
        data
    }

    pub(super) fn check_lines(&self, retired: bool, fetched: &[u32; 512], data: &[u32; 512]) {
        // All probes use the first 16 KiB at KSEG0. No instruction here
        // can evict an instruction line.
        let mut expected = [0; 512];
        if retired {
            let line = ((self.before.pc - ENTRY + 0x400) / 32) as usize;
            expected[line] = line as u32 + 1;
        }
        assert_eq!(fetched, &expected, "{}", self.name);
        // Only Hit Invalidate D can retire with an initially occupied line.
        let expected = if retired { [0; 512] } else { self.data() };
        assert_eq!(data, &expected, "{}", self.name);
    }

    pub(super) fn ram(&self) -> [u8; 16384] {
        let mut ram = [0; 16384];
        assert!(self.program.len() <= (ram.len() - 0x400) / 4);
        let (slots, _) = ram[0x400..].as_chunks_mut::<4>();
        for (dst, word) in slots.iter_mut().zip(&self.program) {
            *dst = word.to_be_bytes();
        }
        ram
    }

    pub(super) fn compare(&self, engine: &str, actual: (bool, State)) -> Result<(), String> {
        let word = self.instruction();
        if actual != self.expected {
            return Err(format!(
                "{engine} {} {word:08x} {:?}: expected {:?}, observed {actual:?}",
                self.name, self.outcome, self.expected
            ));
        }
        let path = if actual.0 { "retired" } else { "refused" };
        println!(
            "{engine} {word:08x} {}: {path} {:?}",
            self.name, self.outcome
        );
        Ok(())
    }
}

pub(super) fn control(program: &[u32], prefix: usize, cop1: bool) -> exact::Machine {
    let bytes = program
        .iter()
        .copied()
        .flat_map(u32::to_be_bytes)
        .collect::<Vec<_>>();
    let mut m = exact::Machine::load_kernel_test_program(
        exact::PhysicalAddress(0x400),
        exact::VirtualAddress(ENTRY),
        &bytes,
    )
    .unwrap();
    advance(&mut m, prefix as u64);
    assert_eq!(m.observe_cpu().pc.0, ENTRY + 4 * prefix as u64);
    let status = m.debug_registers().status.unwrap();
    assert_eq!(status & 0x2400_0000, if cop1 { 0x2400_0000 } else { 0 });
    m
}

pub(super) fn step(m: &mut exact::Machine) -> (u64, exact::ExecutionExit) {
    let result = m.run(exact::RunRequest {
        instruction_budget: 1,
        stop_at: None,
        event_at: None,
    });
    (result.retired, result.exit)
}

pub(super) fn samples() -> Vec<Sample> {
    use Outcome::*;
    use exact::ExecutionExit::*;
    let mut rows = Vec::new();
    for case in boundary_words() {
        let mut m = control(&case.words, case.words.len() - 2, false);
        let before = State::read(&m);
        let word = case.instruction;
        assert_eq!(
            (before.hi, before.lo, before.r[2]),
            (case.a, case.b, 0x55aa)
        );
        let result = step(&mut m);
        let after = State::read(&m);
        let outcome = match case.expect {
            Expect::Register(value) => {
                assert_eq!(result, (1, BudgetExhausted));
                assert_eq!(after.r[2], value);
                Matched
            }
            Expect::HiLo(hi, lo) | Expect::StepHiLo(hi, lo) => {
                assert_eq!(result, (1, BudgetExhausted));
                assert_eq!((after.hi, after.lo), (hi, lo));
                if matches!(case.expect, Expect::StepHiLo(_, _)) {
                    ExactStep
                } else {
                    Matched
                }
            }
            Expect::Overflow => {
                assert_eq!(result, (0, ArithmeticOverflowDelivered));
                Exception
            }
            Expect::Reserved => {
                assert_eq!(result, (0, ReservedInstructionDelivered { word }));
                Exception
            }
            Expect::Unsupported => {
                assert_eq!(result, (0, UnsupportedInstruction { word }));
                assert_eq!(after, before);
                Unsupported
            }
        };
        rows.push(Sample {
            name: case.name.into(),
            program: case.words,
            before,
            outcome,
            expected: if outcome == Matched {
                (true, after)
            } else {
                (false, before)
            },
            cop1: false,
        });
    }

    // NEC VR4300 User's Manual pp. 402–404. Exercise all 19 unlisted
    // selectors plus Hit Invalidate D at the same aligned, cached address.
    // A hit on an uncached address can itself be unsupported in the oracle.
    for op in 0..32 {
        if op != 0x11 && matches!((op >> 2, op & 3), (0..=2 | 4..=6, 0 | 1) | (3, 1)) {
            continue;
        }
        let word = 0xbd00_0000 | op << 16;
        let mut program = CACHED_STORE[..5].to_vec();
        program.extend([0x3c08_8000, 0x3508_2010, 0x8d09_0000, word]); // LW t1,0(t0)
        let mut m = control(&program, 8, false);
        let before = State::read(&m);
        assert_eq!(before.r[8], 0xffff_ffff_8000_2010);
        let (outcome, expected) = if op == 0x11 {
            assert_eq!(step(&mut m), (1, BudgetExhausted));
            (Matched, (true, State::read(&m)))
        } else {
            assert_eq!(step(&mut m), (0, UnsupportedInstruction { word }));
            assert_eq!(State::read(&m), before);
            (Unsupported, (false, before))
        };
        rows.push(Sample {
            name: format!("CACHE {op:#04x}"),
            program,
            before,
            outcome,
            expected,
            cop1: false,
        });
    }

    // Both the C2 and fast profiles omit new disabled Inexact. Preserve
    // an earlier sticky flag. An enabled Inexact must reach the exact step.
    for (name, mode) in [
        ("ADD.S halfway", 0),
        ("ADD.S sticky Inexact", 4),
        ("ADD.S enabled Inexact", 0x80),
    ] {
        let program = halfway_program(mode);
        let mut m = control(&program, 8, true);
        let mut before = State::read(&m);
        before.f[2] = 0x3f80_0000;
        before.f[4] = 0x3380_0000;
        assert_eq!(before.fcsr, mode);
        let (outcome, expected) = if mode == 0x80 {
            assert_eq!(step(&mut m), (0, FloatingPointExceptionDelivered));
            (Exception, (false, before))
        } else {
            assert_eq!(step(&mut m), (1, BudgetExhausted));
            let mut after = State::read(&m);
            assert_eq!(after.fcsr, 0x1004);
            advance(&mut m, 2); // PRId, then MFC1 a0,f6
            assert_eq!(m.observe_cpu().register(4), Some(0x3f80_0000));
            after.f = before.f;
            after.f[6] = 0x3f80_0000;
            after.fcsr = mode;
            (InexactOmitted, (true, after))
        };
        rows.push(Sample {
            name: name.into(),
            program,
            before,
            outcome,
            expected,
            cop1: true,
        });
    }

    for (outcome, count) in [
        (Matched, 19),
        (ExactStep, 4),
        (Exception, 3),
        (Unsupported, 20),
        (InexactOmitted, 2),
    ] {
        assert_eq!(
            rows.iter().filter(|s| s.outcome == outcome).count(),
            count,
            "{outcome:?}"
        );
    }
    rows
}
