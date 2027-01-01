// SPDX-License-Identifier: GPL-3.0-or-later

//! Same Fast timing profile on both sides, including Inexact and refusal
//! before an exact step. Independent instruction cases live in tests/cpu
//! (reference_cop1*, reference_memory_merges and integer_ir). The hand
//! charged CACHE cases are in the parent module.

use super::*;

pub(super) struct Pair {
    pub plain: Bench,
    pub native: Bench,
}

impl Pair {
    pub fn new() -> Self {
        Self {
            plain: Bench::new(),
            native: Bench::new(),
        }
    }

    /// Returns what compiled code left and how many instructions it ran.
    #[track_caller]
    pub fn run(&mut self, first: &Probe, time: i64) -> (Probe, u64) {
        let mut expected = first.clone();
        let mut actual = first.clone();
        let before = self.native.load(&actual.ram);
        let stop = self.plain.burst(&mut expected, time);
        assert_eq!(self.native.burst(&mut actual, time), stop, "budget {time}");
        let ran = self.native.compiled.as_ref().unwrap().0.stats.instructions - before;
        if actual != expected {
            let at = first.pc as usize & 0x1fff_ffff;
            let words = &first.ram[at..at + 16];
            panic!(
                "CPU or memory differs at {:x}, bytes {words:02x?}, status {:x}, FCSR {:x}, after {stop:?}",
                first.pc, first.status, first.fcsr
            );
        }
        let (a, b) = (&self.native, &self.plain);
        assert!(a.fetched == b.fetched && a.data == b.data);
        assert!(a.unwritten == b.unwritten && a.caches().posted == b.caches().posted);
        assert_eq!(a.written, b.written);
        (actual, ran)
    }
}

pub(super) fn idle(pc: u32) -> u32 {
    2 << 26 | (pc >> 2) & 0x03ff_ffff
}

fn floats(rng: &mut Rng) {
    eprintln!("float seed {:x}", rng.0);
    let mut ops = vec![i(17, 2, 6, 31 << 11)]; // CFC1 FCSR
    let fs = rng.pick(&[2, 3]) << 11;
    let fd = rng.pick(&[3, 5, 6]) << 6;
    for format in [0, 1, 4, 5] {
        ops.push(i(17, format, 6, fs));
    }
    for format in [16, 17] {
        let source = i(17, format, 0, fs);
        for function in 0..16 {
            let ft = if function < 4 { 6 << 16 } else { 0 };
            ops.push(source | ft | fd | function);
        }
        for function in [0x24, 0x25, if format == 16 { 0x21 } else { 0x20 }] {
            ops.push(source | fd | function);
        }
        for predicate in 0x30..0x40 {
            ops.push(i(17, format, 6, 2 << 11 | predicate));
        }
    }
    for format in [20, 21] {
        for function in [0x20, 0x21] {
            ops.push(i(17, format, 0, fs | fd | function));
        }
    }
    let mut pair = Pair::new();
    let mut first = blank(0x8000_0000);
    // Keep just the page containing these register-only programs.
    first.ram.truncate(4096);
    first.hidden.truncate(2048);
    for (index, word) in ops.into_iter().enumerate() {
        let at = 0x8000_0000 + 16 * index as u32;
        let words = [i(ADDIU, 7, 7, 1), word, idle(at + 8), 0];
        write(&mut first.ram, at, &words);
        pair.native.compile(&[(at, &words)]);
        first.pc = at as i32 as u64;
        let format = word >> 21 & 31;
        let bits = |v: f64| match format {
            16 => u64::from((v as f32).to_bits()),
            17 => v.to_bits(),
            _ => v as u64,
        };
        for fr in [0, FR] {
            first.status = CU1 | fr;
            // Inexact alone gates Fast arithmetic. Exercise the other
            // enables without it as well as turning them all on together.
            for enables in [0, 0x80, 0x100, 0x200, 0x400, 0x800, 0xf80] {
                for rounding in 0..4 {
                    first.fcsr = enables | rounding | 1 << 23;
                    for (a, b) in [
                        (bits(4.), bits(2.)),
                        (bits(-2.5), 0),
                        (bits(-0.), 0),
                        (bits(f64::INFINITY), bits(f64::NEG_INFINITY)),
                        (bits(f64::NAN), 1),
                        (1, bits(1.)),
                        (rng.next(), rng.next()),
                    ] {
                        first.fpr = std::array::from_fn(|_| rng.next());
                        first.fpr[2] = a;
                        first.fpr[3] = if fr == FR { a } else { rng.next() };
                        first.fpr[6] = b;
                        first.gpr[6] = rng.next();
                        let (after, ran) = pair.run(&first, 500);
                        // Even when the helper refuses, the prefix must run.
                        let done = after.pc == (at + 8) as i32 as u64;
                        assert_eq!(ran, 1 + u64::from(done), "{word:08x}");
                        if a == bits(4.) && b == bits(2.) && (enables & 0x80) | rounding == 0 {
                            assert!(done, "{word:08x}");
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn generated_floats() {
    floats(&mut Rng(0x2584));
}

#[test]
fn generated_boundaries() {
    exercise(0x2584);
}

fn slots(rng: &mut Rng) {
    let mut pair = Pair::new();
    let mut first = blank(CODE);
    first.gpr[1] = DATA as i32 as u64;
    for index in 0..16 {
        // The branch or its slot is the last word on the page.
        let at = CODE + 0x1000 * (index + 1) - 4 * (1 + index % 2);
        let op = [0x22, 0x26, 0x2a, 0x2e][index as usize / 4];
        let lane = index % 4;
        for branch in [4, 0x14] {
            let words = [
                i(branch, 5, 0, 2),
                i(op, 1, 6, lane),
                i(ADDIU, 7, 7, 1),
                i(ADDIU, 8, 8, 1),
                idle(at + 16),
                0,
            ];
            first.pc = at as i32 as u64;
            write(&mut first.ram, at, &words);
            pair.native.compile(&[(at, &words)]);
            for taken in [true, false] {
                first.gpr[5] = u64::from(!taken);
                first.gpr[6] = rng.next();
                write(&mut first.ram, DATA, &[rng.next() as u32]);
                for time in [1, 2, 3, 4, 500] {
                    let (after, ran) = pair.run(&first, time);
                    if time == 500 {
                        assert_eq!(after.gpr[7], u64::from(!taken));
                        assert_eq!(after.gpr[8], 1);
                        assert_eq!(ran, 3 + u64::from(!taken && branch == 4));
                    }
                }
            }
        }
    }
}

fn cache(rng: &mut Rng) {
    for operation in [1, 0x15, 0x19] {
        let mut pair = Pair::new();
        let mut first = blank(CODE);
        let words = [
            i(0x2f, 1, operation, 0),
            i(ADDIU, 2, 2, 0xffff),
            i(5, 2, 0, 0xfffd),
            i(ADDIU, 1, 1, 16),
            idle(CODE + 16),
            0,
        ];
        write(&mut first.ram, CODE, &words);
        pair.native.compile(&[(CODE, &words)]);
        first.gpr[1] = DATA as i32 as u64;
        first.gpr[2] = 12;
        for time in [45, 64, 97, 500] {
            let start = rng.below(3);
            for bench in [&mut pair.plain, &mut pair.native] {
                bench.rsp_runs = true;
                bench.posts = 0;
                for n in 0..12 {
                    let line = ((DATA & 0x1fff_ffff) >> 4) + n;
                    let index = line as usize % DATA_LINES;
                    bench.data[index] = match (start + n) % 3 {
                        0 => line + 1,
                        1 => (line + 1) | CHANGED | UNWRITTEN,
                        _ => line + 1 + DATA_LINES as u32,
                    };
                    bench.unwritten[index] = [n as u8; 16];
                }
            }
            let (after, ran) = pair.run(&first, time);
            if time == 500 {
                assert_eq!(ran, 48);
                assert_eq!(after.gpr[2], 0);
            }
        }
    }
}

fn rewrite(rng: &mut Rng) {
    let mut pair = Pair::new();
    for slot in [false, true] {
        let mut first = blank(CODE);
        let store = i(0x2b, 1, 2, 16);
        let words = [
            i(ADDIU, 5, 5, 1),
            if slot { i(ADDIU, 4, 4, 1) } else { store },
            i(4, 0, 0, 1),
            if slot { store } else { 0 },
            i(ADDIU, 3, 3, 1),
            idle(CODE + 20),
            0,
        ];
        let value = 2 + rng.below(1000);
        first.gpr[1] = CODE as i32 as u64;
        first.gpr[2] = u64::from(i(ADDIU, 3, 3, value));
        write(&mut first.ram, CODE, &words);
        pair.native.compile(&[(CODE, &words)]);
        let (after, ran) = pair.run(&first, 500);
        assert_eq!(after.gpr[3], u64::from(value));
        assert!(ran > 0);
    }
}

// Count increments every two ticks. Choose the starting parity so Compare
// falls after each word, including between a branch and its live slot.
fn interrupts(rng: &mut Rng) {
    let add = |rng: &mut Rng| i(ADDIU, 5, 5, 1 + rng.below(127));
    let words = [
        add(rng),
        i(4, 0, 0, 1),
        add(rng),
        add(rng),
        i(0x14, 0, 0, 1),
        add(rng),
        add(rng),
        add(rng),
    ];
    let mut first = blank(CODE);
    write(&mut first.ram, CODE, &words);
    let mut pair = Pair::new();
    pair.native.compile(&[(CODE, &words)]);
    let line = (CODE & 0x1fff_ffff) / 32;
    for bench in [&mut pair.native, &mut pair.plain] {
        bench.fetched[line as usize % FETCH_LINES] = line + 1;
    }
    for cut in 1..=words.len() as u64 {
        pair.run(&first, cut as i64);
        let [plain, native] = [false, true].map(|compile| {
            let mut m = snapshot::console_with(Engine::Fast, vec![0; 4096]);
            write(&mut m.ram, CODE, &words);
            m.cpu.time = crate::GuestTime::from_ticks(cut % 2);
            assert!(m.try_enter_fast());

            m.fast_state().fetched[line as usize % FETCH_LINES] = line + 1;
            let cop0 = m.cop0.as_mut().unwrap();
            cop0.status = IE | 1 << 15;
            cop0.compare = cut.div_ceil(2) as u32;
            if compile {
                m.set_cpu_compilation(crate::CpuCompilation::Check);
                let (compiled, code) = m.compiled_cpu.as_deref_mut().unwrap();
                compiled.compile(code, CODE, &words);
            }
            let report = m.run(RunRequest {
                instruction_budget: 100,
                stop_at: None,
                event_at: None,
            });
            assert_eq!(report.exit, ExecutionExit::InterruptDelivered);
            // Fast finishes the live slot even if the timer was due at the branch.
            let retired = cut + u64::from(matches!(cut, 2 | 5));
            assert_eq!(report.retired, retired, "cut {cut}");
            if compile && cut >= 3 {
                assert!(
                    m.cpu_compilation_stats().unwrap().instructions > 0,
                    "cut {cut}"
                );
            }
            (report, m.state_digest())
        });
        assert_eq!(plain, native, "cut {cut}");
    }
}

fn exercise(seed: u64) {
    eprintln!("seed {seed:x}");
    let mut rng = Rng(seed);
    slots(&mut rng);
    cache(&mut rng);
    rewrite(&mut rng);
    pending(&mut rng);
    interrupts(&mut rng);
}

#[test]
#[ignore = "larger fixed-seed sweep"]
fn more_generated_boundaries() {
    for seed in 0..16 {
        floats(&mut Rng(0x2585 + seed));
        exercise(0x2585 + seed);
    }
}

// The worker owns the old words. Replace them as DMA does before the
// next begin can install its answer, regardless of host scheduling.
fn pending(rng: &mut Rng) {
    let mut pair = Pair::new();
    pair.native.compile(&[]);
    let mut first = blank(CODE);
    let words = [i(ADDIU, 5, 5, 1), 0x03e0_0008, 0];
    write(&mut first.ram, CODE, &words);
    first.gpr[31] = first.pc + 16;
    write(&mut first.ram, CODE + 16, &[idle(CODE + 16), 0]);
    let compiled = &mut pair.native.compiled.as_deref_mut().unwrap().0;
    for _ in 0..u16::MAX {
        compiled.reached(first.pc, true, &first.ram, &pair.native.map);
        if compiled.stats.requests != 0 {
            break;
        }
    }
    assert_eq!(compiled.stats.requests, 1);
    let value = 2 + rng.below(1000);
    write(&mut first.ram, CODE, &[i(ADDIU, 5, 5, value)]);
    let (after, ran) = pair.run(&first, 500);
    assert_eq!((after.gpr[5], ran), (u64::from(value), 0));
    // Restore the old bytes to prove their compilation actually succeeded.
    write(&mut first.ram, CODE, &words);
    let (after, ran) = pair.run(&first, 500);
    assert_eq!((after.gpr[5], ran), (1, 3));
}
