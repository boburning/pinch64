// SPDX-License-Identifier: GPL-3.0-or-later

//! The engine against the reference CPU, whose own instruction semantics
//! are held to the hardware suite in `conformance/nemu64-test`. Expected
//! values in the code-change tests are written by hand.

use pinch64_core::ExecutionExit;
use pinch64_core::flat::{
    DATA_LINE, DATA_LINES, FETCH_LINE, FETCH_LINES, FlatBurst, FlatEngine, FlatExit, FlatProbe,
    GUARD_READ, NO_READ, NO_WRITE,
};
use pinch64_hybrid::{Hybrid, Options, build_native};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};

const RAM: usize = 0x40000;
const CODE: u32 = 0x8001_0000;
const DATA: u32 = 0x8000_4000;
/// Instructions that a line fill costs in these tests.
const FILL: u32 = 2;
/// The same for a data line.
const DATA_FILL: u32 = 3;
const CU1: u32 = 1 << 29;
const FR: u32 = 1 << 26;
/// Inexact cause and flag, which the contract leaves unmaintained.
const INEXACT: u32 = 1 << 12 | 1 << 2;

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        // SplitMix64.
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    fn below(&mut self, bound: u32) -> u32 {
        (self.next() % u64::from(bound)) as u32
    }

    fn pick<T: Copy>(&mut self, items: &[T]) -> T {
        items[self.below(items.len() as u32) as usize]
    }

    fn value(&mut self) -> u64 {
        match self.below(6) {
            0 => self.pick(&[0, 1, u64::MAX, i64::MIN as u64, i64::MAX as u64]),
            1 => self.pick(&[0x7fff_ffff, 0xffff_ffff_8000_0000, 0x8000_0000, 0xffff_ffff]),
            2 => u64::from(self.below(256)),
            3 | 4 => self.next() as u32 as i32 as u64,
            _ => self.next(),
        }
    }

    /// A bit pattern for a single (or double) register, mostly ordinary.
    fn float(&mut self, double: bool) -> u64 {
        const SINGLES: [f32; 10] = [
            0.0,
            -0.0,
            1.0,
            -1.5,
            0.5,
            2.5,
            -2.5,
            f32::MAX,
            f32::MIN_POSITIVE,
            f32::INFINITY,
        ];
        const DOUBLES: [f64; 12] = [
            0.0,
            -0.0,
            1.0,
            0.5,
            -2.5,
            f64::MAX,
            f64::MIN_POSITIVE,
            2_147_483_647.5,
            -2_147_483_648.5,
            9_007_199_254_740_991.0,
            1.000_000_059_604_644_8,
            f64::NEG_INFINITY,
        ];
        match (self.below(40), double) {
            (0, _) => self.next(),
            (1, false) => u64::from(self.pick(&[0x7fc0_0000u32, 0x7fbf_ffff, 1])),
            (1, true) => self.pick(&[1, 0x7ff8 << 48, 0x7ff7 << 48]),
            (2..=9, false) => u64::from(self.pick(&SINGLES).to_bits()),
            (2..=9, true) => self.pick(&DOUBLES).to_bits(),
            (10..=20, false) => u64::from((self.next() as i32 as f32 / 1024.0).to_bits()),
            (10..=20, true) => (self.next() as i64 as f64 / 1e12).to_bits(),
            // Any sign and fraction, with exponents near one.
            (_, false) => self.next() & 0x87ff_ffff | 0x3c00_0000,
            (_, true) => self.next() & 0x801f_ffff_ffff_ffff | 0x3fe0_0000_0000_0000,
        }
    }
}

/// The register that holds the program's first address throughout.
const OWN_CODE: u32 = 20;
/// CACHE operations that can change which lines are held, and two that cannot.
const CACHE_OPERATIONS: [u32; 11] = [
    0x00, 0x01, 0x08, 0x09, 0x0d, 0x10, 0x11, 0x15, 0x01, 0x19, 0x05,
];

fn i(op: u32, rs: u32, rt: u32, immediate: u32) -> u32 {
    op << 26 | rs << 21 | rt << 16 | immediate & 0xffff
}

fn r(function: u32, rs: u32, rt: u32, rd: u32, shift: u32) -> u32 {
    rs << 21 | rt << 16 | rd << 11 | shift << 6 | function
}

/// One instruction that is not a transfer. Registers 1 to 4 hold data
/// addresses and stay constant. `moves` allows reads of FCSR, whose Inexact
/// bits must then never have been set.
fn plain(rng: &mut Rng, floats: bool) -> u32 {
    let source = rng.below(32);
    let other = rng.below(32);
    let target = rng.pick(&[0, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17]);
    if floats && rng.below(3) != 0 {
        // Singles live in registers 0 to 7, doubles in 8 to 15 and integers
        // in 16 to 23, so that most operands mean something.
        let format = rng.pick(&[16, 16, 16, 17, 17, 17, 20, 21]);
        let base = match format {
            16 => 0,
            17 => 8,
            _ => 16,
        };
        let (fs, ft) = (base + rng.below(8), base + rng.below(8));
        let function = match (format, rng.below(8)) {
            (16 | 17, 0..=3) => rng.below(4),
            (16 | 17, 4) => 0x30 | rng.below(16),
            (16 | 17, 5) => 4 + rng.below(4),
            (16 | 17, 6) => rng.pick(&[8, 9, 10, 11, 12, 13, 14, 15, 0x24, 0x25]),
            (16, _) => 0x21,
            (17, _) => 0x20,
            _ => rng.pick(&[0x20, 0x21]),
        };
        let fd = rng.below(8)
            + match function {
                0x20 => 0,
                0x21 => 8,
                8..=15 | 0x24 | 0x25 => 16,
                _ => base,
            };
        let ft = if !(4..0x30).contains(&function) {
            ft
        } else {
            0
        };
        let fd = if function >= 0x30 { 0 } else { fd };
        return 0x11 << 26 | format << 21 | ft << 16 | fs << 11 | fd << 6 | function;
    }
    match rng.below(10) {
        0..=2 => {
            let function = rng.pick(&[
                0x20, 0x21, 0x22, 0x23, 0x24, 0x25, 0x26, 0x27, 0x2a, 0x2b, 0x2c, 0x2d, 0x2e, 0x2f,
                0x04, 0x06, 0x07, 0x14, 0x16, 0x17,
            ]);
            r(function, source, other, target, 0)
        }
        3 => {
            let function = rng.pick(&[0, 2, 3, 0x38, 0x3a, 0x3b, 0x3c, 0x3e, 0x3f]);
            r(function, 0, other, target, rng.below(32))
        }
        4 => match rng.below(3) {
            0 => r(rng.pick(&[0x10, 0x12]), 0, 0, target, 0),
            1 => r(rng.pick(&[0x11, 0x13]), source, 0, 0, 0),
            _ => r(0x18 + rng.below(8), source, other, 0, 0),
        },
        5 | 6 => {
            let op = rng.pick(&[8, 9, 10, 11, 12, 13, 14, 15, 24, 25]);
            i(
                op,
                if op == 15 { 0 } else { source },
                target,
                rng.next() as u32,
            )
        }
        7 => {
            let (rs, rd) = (rng.pick(&[0, 1, 4, 5]), rng.below(24));
            0x11 << 26 | rs << 21 | target << 16 | rd << 11
        }
        _ => {
            let (op, size) = rng.pick(&[
                (0x20, 1),
                (0x21, 2),
                (0x23, 4),
                (0x24, 1),
                (0x25, 2),
                (0x27, 4),
                (0x37, 8),
                (0x22, 1),
                (0x26, 1),
                (0x1a, 1),
                (0x1b, 1),
                (0x28, 1),
                (0x29, 2),
                (0x2b, 4),
                (0x3f, 8),
                (0x2a, 1),
                (0x2e, 1),
                (0x2c, 1),
                (0x2d, 1),
                (0x31, 4),
                (0x35, 8),
                (0x39, 4),
                (0x3d, 8),
                (0x2f, 4),
                (0x2f, 4),
            ]);
            let mut at = (rng.below(0x400) as i32 - 0x200) & -size;
            if op != 0x2f && rng.below(40) == 0 {
                at += 1;
            }
            // Data near the first two bases holds singles, the rest doubles.
            let (base, rt) = match op {
                0x31 | 0x39 => (1 + rng.below(2), rng.below(8)),
                0x35 | 0x3d => (3 + rng.below(2), 8 + rng.below(8)),
                0x2f => {
                    if rng.below(2) == 0 {
                        // The program's own code.
                        at = 4 * rng.below(40) as i32;
                        (OWN_CODE, rng.pick(&CACHE_OPERATIONS))
                    } else {
                        (1 + rng.below(4), rng.pick(&CACHE_OPERATIONS))
                    }
                }
                _ => (1 + rng.below(4), target),
            };
            i(op, base, rt, at as u32)
        }
    }
}

/// Straight code with short forward branches, ending in a jump to itself.
fn program(rng: &mut Rng, at: u32, floats: bool) -> Vec<u32> {
    let length = 30;
    let mut words = Vec::new();
    while words.len() < length {
        if rng.below(6) == 0 {
            let skip = 1 + rng.below(4);
            let (a, b) = (rng.below(18), rng.below(18));
            words.push(match rng.below(5) {
                4 => 3 << 26 | ((at >> 2) + words.len() as u32 + 1 + skip) & 0x03ff_ffff,
                0 => i(rng.pick(&[4, 5, 0x14, 0x15]), a, b, skip),
                1 => i(rng.pick(&[6, 7, 0x16, 0x17]), a, 0, skip),
                2 => i(1, a, rng.pick(&[0, 1, 2, 3, 0x10, 0x11, 0x12, 0x13]), skip),
                _ => i(0x11, 8, rng.below(4), skip),
            });
        }
        words.push(plain(rng, floats));
    }
    words.extend([0; 5]);
    let end = at + 4 * words.len() as u32;
    words.extend([2 << 26 | (end >> 2) & 0x03ff_ffff, 0]);
    words
}

struct Bench {
    directory: PathBuf,
    status: u32,
    /// A physical address that deferred RDP output would change.
    deferred: usize,
    engine: Hybrid,
    single: bool,
    hidden: Vec<u8>,
    written: Vec<u64>,
    map: Vec<u32>,
    fetched: [u32; FETCH_LINES],
    data: [u32; DATA_LINES],
}

impl Drop for Bench {
    fn drop(&mut self) {
        // Interpreted benches never create it.
        let _ = std::fs::remove_dir_all(&self.directory);
    }
}

impl Bench {
    fn new(prepare: bool, withhold: Option<u64>) -> Self {
        let mut map = vec![NO_READ | NO_WRITE; 1 << 20];
        for page in 0..RAM as u32 >> 12 {
            map[0x80000 + page as usize] = page << 12;
        }
        // Tests run side by side, so each prepares code in its own directory.
        static BENCHES: AtomicU32 = AtomicU32::new(0);
        let bench = BENCHES.fetch_add(1, Ordering::Relaxed);
        let directory = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("semantics-{}-{bench}", std::process::id()));
        Self {
            engine: Hybrid::new(Options {
                prepare,
                cache: Some(directory.clone()),
                withhold,
                ..Options::default()
            }),
            directory,
            single: false,
            status: CU1 | FR,
            deferred: usize::MAX,
            hidden: vec![0; RAM / 2],
            written: vec![0; 1],
            map,
            fetched: [0; FETCH_LINES],
            data: [0; DATA_LINES],
        }
    }

    /// Returns the instructions run and the time left after them.
    fn burst(&mut self, probe: &mut FlatProbe, left: i64) -> (FlatExit, i64, i64) {
        let fast_fp = probe.fcsr & (3 | 1 << 7) == 0;
        let mut burst = FlatBurst {
            gpr: &mut probe.gpr,
            fpr: &mut probe.fpr,
            hi: &mut probe.hi,
            lo: &mut probe.lo,
            fcsr: &mut probe.fcsr,
            ram: &mut probe.ram,
            hidden: &mut self.hidden,
            written: &mut self.written,
            map: &mut self.map,
            fill: &mut |_| NO_READ | NO_WRITE,
            clear: &|physical, bytes, _| {
                let end = physical as usize + bytes;
                !(physical as usize..end).contains(&self.deferred)
            },
            pc: probe.pc,
            slot: probe.slot,
            left,
            fetched: &mut self.fetched,
            fill_instructions: FILL,
            fills: 0,
            data: &mut self.data,
            data_fill_instructions: DATA_FILL,
            data_fills: 0,
            stalls: 0,
            inexact_missing: false,
            inexact_reads: 0,
            cop1: self.status & CU1 != 0,
            fast_fp,
            full_fpr: self.status & FR != 0,
            single: self.single,
            observe: None,
        };
        let exit = self.engine.burst(&mut burst);
        let waited =
            burst.fills * u64::from(FILL) + burst.data_fills * u64::from(DATA_FILL) + burst.stalls;
        let count = left - burst.left - waited.cast_signed();
        let left = burst.left;
        (probe.pc, probe.slot) = (burst.pc, burst.slot);
        (exit, count, left)
    }

    /// Make each address hot, then wait until its code is installed.
    fn prepare(&mut self, probe: &FlatProbe, entries: &[u32]) {
        for &entry in entries {
            for _ in 0..40 {
                let mut probe = FlatProbe {
                    pc: entry as i32 as u64,
                    ..probe.clone()
                };
                self.burst(&mut probe, 1);
            }
        }
        for _ in 0..2 {
            for _ in 0..600 {
                let mut probe = probe.clone();
                probe.pc = CODE as i32 as u64;
                self.burst(&mut probe, 1);
            }
            self.engine.finish();
        }
    }
}

fn start(rng: &mut Rng, ram: &[u8], entry: u32) -> FlatProbe {
    let mut gpr = std::array::from_fn(|_| rng.value());
    gpr[0] = 0;
    for (index, base) in gpr[1..=4].iter_mut().enumerate() {
        *base = (DATA + 0x400 * index as u32) as i32 as u64;
    }
    gpr[OWN_CODE as usize] = entry as i32 as u64;
    FlatProbe {
        gpr,
        fpr: std::array::from_fn(|index| match index / 8 {
            0 => rng.float(false),
            1 => rng.float(true),
            _ => rng.value() as i32 as u64,
        }),
        hi: rng.value(),
        lo: rng.value(),
        // Flush, with any rounding mode in a quarter of the runs.
        fcsr: 1 << 24 | if rng.below(4) == 0 { rng.below(4) } else { 0 },
        pc: entry as i32 as u64,
        slot: None,
        ram: ram.to_vec(),
    }
}

/// Compare one program run in bursts of random length with the reference,
/// and the time it takes with [`check_time`].
/// Returns whether it ran to its end without an exception.
fn compare(bench: &mut Bench, rng: &mut Rng, first: &FlatProbe, words: &[u32]) -> bool {
    // Mostly the ordinary mode, sometimes paired registers or no COP1.
    bench.status = rng.pick(&[CU1 | FR, CU1 | FR, CU1 | FR, CU1, CU1, FR]);
    let mut hybrid = first.clone();
    let mut retired = 0;
    // Lines of the program that an earlier one left, as well as others.
    bench.fetched.fill(0);
    let line = (first.pc as u32 & 0x1fff_ffff) / FETCH_LINE as u32;
    for line in line..line + 8 {
        bench.fetched[line as usize % FETCH_LINES] =
            rng.pick(&[0, line + 1, line + 1 + FETCH_LINES as u32]);
    }
    let data = (DATA & 0x1fff_ffff) / DATA_LINE as u32;
    for line in data - 0x20..data + 0xe0 {
        bench.data[line as usize % DATA_LINES] =
            rng.pick(&[0, line + 1, line + 1 + DATA_LINES as u32]);
    }
    let before = (bench.fetched, bench.data);
    let mut bursts = Vec::new();
    let finished = loop {
        // Prepared code needs room for its longest waits.
        let longest = rng.pick(&[40, 400]);
        let left = 1 + i64::from(rng.below(longest));
        let (exit, count, after) = bench.burst(&mut hybrid, left);
        retired += count as u64;
        bursts.push(Burst {
            before: left,
            after,
            count,
            exit,
        });
        match exit {
            FlatExit::Idle => break true,
            FlatExit::Quantum => {}
            FlatExit::Publish { .. } => unreachable!("nothing is deferred"),
            FlatExit::Step => {
                let report = hybrid.run_reference(bench.status, 1);
                if report.exit != ExecutionExit::BudgetExhausted {
                    break false;
                }
                retired += report.retired;
            }
        }
        assert!(retired < 200, "the program ends");
    };
    let mut expected = first.clone();
    let entry = first.pc as usize & 0x1fff_ffff;
    write(&mut expected.ram, entry as u32, &without_cache(words));
    // An exception ends both runs at the same instruction.
    expected.run_reference(bench.status, retired + u64::from(!finished));
    write(&mut expected.ram, entry as u32, words);
    for probe in [&mut hybrid, &mut expected] {
        probe.fcsr &= !INEXACT;
    }
    if hybrid != expected {
        let differs = hybrid
            .ram
            .iter()
            .zip(&expected.ram)
            .position(|(left, right)| left != right);
        hybrid.ram.clear();
        expected.ram.clear();
        panic!(
            "RAM differs at {differs:x?} after {retired}\n{words:08x?}\n{first:x?}\n{hybrid:x?}\n{expected:x?}",
            first = FlatProbe {
                ram: Vec::new(),
                ..first.clone()
            }
        );
    }
    check_time(bench, first, words, before, &bursts);
    finished
}

struct Burst {
    before: i64,
    after: i64,
    count: i64,
    exit: FlatExit,
}

/// The bare reference CPU refuses CACHE, which here changes no register and no
/// memory, so it runs a NOP there.
fn without_cache(words: &[u32]) -> Vec<u32> {
    let cache = |word: u32| word >> 26 == 0x2f;
    words
        .iter()
        .map(|&word| if cache(word) { 0 } else { word })
        .collect()
}

/// The CACHE operation, if any, and address of a load, store or CACHE.
fn address(word: u32, probe: &FlatProbe) -> Option<(Option<u32>, u32)> {
    let (op, base, rt) = (word >> 26, word >> 21 & 31, word >> 16 & 31);
    let address = (probe.gpr[base as usize] as u32).wrapping_add(word as i16 as u32) & 0x1fff_ffff;
    // LB to SWR but for the two reserved ones, LWC1, LDC1, LD, SWC1, SDC1, SD.
    let accesses =
        (0x20..=0x2f).contains(&op) || [0x31, 0x35, 0x37, 0x39, 0x3d, 0x3f].contains(&op);
    (accesses || matches!(op, 0x1a | 0x1b)).then(|| ((op == 0x2f).then_some(rt), address))
}

/// The bit of a data cache record that says that a store changed the line.
const CHANGED: u32 = 1 << 30;

/// Clocks beyond the first of an integer or floating-point operation, from
/// NEC tables 3-12 and 7-14 and the core's measured short cases.
fn operation_wait(word: u32, probe: &FlatProbe, status: u32) -> i64 {
    if word >> 26 == 0 {
        return match word & 63 {
            0x18 | 0x19 => 4,  // MULT, MULTU
            0x1a | 0x1b => 36, // DIV, DIVU
            0x1c | 0x1d => 7,  // DMULT, DMULTU
            0x1e | 0x1f => 68, // DDIV, DDIVU
            _ => 0,
        };
    }
    let (format, function) = (word >> 21 & 31, word & 63);
    if word >> 26 != 0x11 || format < 16 {
        return 0;
    }
    let (ft, fs) = (word as usize >> 16 & 31, word as usize >> 11 & 31);
    let source = probe.fpr[if status & FR != 0 { fs } else { fs & !1 }];
    // A value's magnitude, and whether only its exponent is in use.
    let shape = |bits: u64| match format {
        16 => (u64::from(bits as u32 & 0x7fff_ffff), bits & 0x7f_ffff == 0),
        _ => (bits & (u64::MAX >> 1), bits & ((1 << 52) - 1) == 0),
    };
    match (format, function) {
        (20 | 21, _) => {
            let zero = if format == 20 {
                source as u32 == 0
            } else {
                source == 0
            };
            if zero { 1 } else { 4 }
        }
        (_, 0..=3) => {
            let (a, b) = (shape(source), shape(probe.fpr[ft]));
            let short = a.0 == 0 || b.0 == 0 || function == 2 && (a.1 || b.1);
            match (short, function, format) {
                (true, ..) => 1,
                (_, 0 | 1, _) => 2,
                (_, 2, 16) => 4,
                (_, 2, _) => 7,
                (_, _, 16) => 28,
                _ => 57,
            }
        }
        (_, 4) if shape(source).0 == 0 => 1,
        (16, 4) => 28,
        (_, 4) => 57,
        // ABS, MOV, NEG, CVT.D and comparisons take one clock.
        (_, 5 | 6 | 7 | 0x21 | 0x30..) => 0,
        (_, 0x20) => 1,
        _ => 4,
    }
}

/// NEC 4.6.5 and 4.6.7: a load whose register the next word names, and a store
/// before another use of the data cache, hold the pipeline for a clock.
fn next_wait(word: u32, next: u32) -> i64 {
    let loads = |word: u32| matches!(word >> 26, 0x20..=0x27 | 0x37);
    let stores = |word: u32| matches!(word >> 26, 0x28..=0x2e | 0x39 | 0x3d | 0x3f);
    let others = |word: u32| matches!(word >> 26, 0x1a | 0x1b | 0x31 | 0x35);
    if stores(word) {
        return i64::from(loads(next) || stores(next) || others(next));
    }
    let register = word >> 16 & 31;
    if !loads(word) || register == 0 {
        return 0;
    }
    let (rs, rt) = (next >> 21 & 31, next >> 16 & 31);
    i64::from(match next >> 26 {
        2 | 3 => false,
        0x2f => rs == register && rt == 5,
        0x10 | 0x11 => rs < 8 && rt == register,
        0x31 | 0x35 | 0x39 | 0x3d => rs == register,
        _ => rs == register || rt == register,
    })
}

/// Follow the program one instruction at a time through the reference CPU and
/// two written-out direct-mapped caches of 512 lines, of 32 bytes for code and
/// 16 for data. Each burst must end where, and with the time and lines that,
/// this gives.
fn check_time(
    bench: &Bench,
    first: &FlatProbe,
    words: &[u32],
    (mut lines, mut data): ([u32; FETCH_LINES], [u32; DATA_LINES]),
    bursts: &[Burst],
) {
    let mut probe = first.clone();
    write(&mut probe.ram, first.pc as u32, &without_cache(words));
    for burst in bursts {
        let mut left = burst.before;
        for index in 0..burst.count {
            // Time can run out before a slot only if it starts the burst.
            assert!(left > 0 || index > 0 && probe.slot.is_some());
            let at = (probe.pc - first.pc) as usize / 4;
            let word = words[at];
            left -= operation_wait(word, &probe, bench.status);
            // The word after a slot is not the one below it.
            if probe.slot.is_none() && probe.pc & 0xffc != 0xffc {
                let next = words.get(at + 1).copied().unwrap_or_else(|| {
                    let at = (probe.pc as usize + 4) & 0x1fff_ffff;
                    u32::from_be_bytes(probe.ram[at..at + 4].try_into().unwrap())
                });
                left -= next_wait(word, next);
            }
            match address(word, &probe) {
                None => {}
                Some((None, at)) => {
                    let line = at / 16;
                    let held = &mut data[line as usize % 512];
                    if *held & !CHANGED != line + 1 {
                        *held = line + 1;
                        left -= i64::from(DATA_FILL);
                    }
                    if word >> 26 >= 0x28 && !matches!(word >> 26, 0x31 | 0x35 | 0x37) {
                        *held |= CHANGED;
                    }
                }
                Some((Some(operation), at)) => {
                    let code = &mut lines[at as usize / 32 % 512];
                    let data = &mut data[at as usize / 16 % 512];
                    let changed = *data & CHANGED != 0;
                    let hit = *data & !CHANGED == at / 16 + 1;
                    match operation {
                        // Index Invalidate and Index Store Tag.
                        0x00 | 0x08 => {
                            *code = 0;
                            left -= if operation == 0 { 5 } else { 0 };
                        }
                        0x01 | 0x09 => {
                            *data = 0;
                            left -= match (operation, changed) {
                                (1, true) => 17,
                                (1, false) => 6,
                                _ => 0,
                            };
                        }
                        0x05 => left -= 5, // Index Load Tag
                        // Hit Invalidate, for data also with Writeback.
                        0x10 if *code == at / 32 + 1 => *code = 0,
                        0x11 if hit => *data = 0,
                        0x15 if hit => {
                            *data = 0;
                            left -= if changed { 10 } else { 6 };
                        }
                        0x19 if hit => {
                            *data &= !CHANGED;
                            left -= if changed { 44 } else { 0 };
                        }
                        // Create Dirty Exclusive.
                        0x0d => *data = (at / 16 + 1) | CHANGED,
                        _ => {}
                    }
                }
            }
            let line = (probe.pc as u32 & 0x1fff_ffff) / 32;
            if lines[line as usize % 512] != line + 1 {
                lines[line as usize % 512] = line + 1;
                left -= i64::from(FILL);
            }
            left -= 1;
            probe.run_reference(bench.status, 1);
        }
        assert_eq!(left, burst.after);
        match burst.exit {
            FlatExit::Quantum => assert!(left <= 0),
            FlatExit::Step => {
                probe.run_reference(bench.status, 1);
            }
            _ => {}
        }
    }
    assert_eq!(lines, bench.fetched);
    assert_eq!(data, bench.data);
}

/// What runs a program.
#[derive(Clone, Copy, Eq, PartialEq)]
enum Path {
    Interpreter,
    /// Regions found while the program runs.
    Prepared,
    /// Whole functions compiled before it runs.
    Functions,
}

/// A plan for `build_native` with each program as one function. Every other
/// program leaves open what a loader could change, and gives other bits there.
fn plan(entries: &[(u32, Vec<u32>)]) -> String {
    let mut plan = String::new();
    for (index, (at, words)) in entries.iter().enumerate() {
        let words: Vec<String> = words
            .iter()
            .map(|&word| match word >> 26 {
                0x09 | 0x0d | 0x0f | 0x20..=0x2b | 0x31 | 0x39 if index % 2 == 1 => {
                    format!("{:08x}h", word ^ 0x5a5a)
                }
                2 | 3 if index % 2 == 1 => format!("{:08x}j", word ^ 0x0155_5555),
                _ => format!("{word:08x}"),
            })
            .collect();
        plan.push_str(&format!("{at:08x} {}\n", words.join(",")));
    }
    plan
}

fn against_reference(path: Path, floats: bool, programs: u32, runs: u32) {
    let mut rng = Rng(0x5eed + u64::from(floats));
    let mut ram: Vec<u8> = (0..RAM).map(|_| rng.next() as u8).collect();
    let doubles = (DATA + 0x600) as usize & 0x1fff_ffff;
    for (index, bytes) in ram.as_chunks_mut::<8>().0.iter_mut().enumerate() {
        let value = if index * 8 < doubles {
            rng.float(false) << 32 | rng.float(false) & 0xffff_ffff
        } else {
            rng.float(true)
        };
        bytes.copy_from_slice(&value.to_be_bytes());
    }
    let mut entries = Vec::new();
    let mut at = CODE;
    for _ in 0..programs {
        let words = program(&mut rng, at, floats);
        for (index, word) in words.iter().enumerate() {
            let offset = (at & 0x1fff_ffff) as usize + 4 * index;
            ram[offset..offset + 4].copy_from_slice(&word.to_be_bytes());
        }
        entries.push((at, words.clone()));
        at += 4 * words.len() as u32 + 0x40;
    }
    let mut bench = Bench::new(path == Path::Prepared, None);
    if path == Path::Functions {
        let built = build_native(&plan(&entries), &bench.directory, 2).unwrap();
        assert_eq!(built.functions, entries.len());
        bench.engine = Hybrid::new(Options {
            functions: Some(bench.directory.clone()),
            ..Options::default()
        });
    }
    if path == Path::Prepared {
        let probe = start(&mut rng, &ram, CODE);
        let starts: Vec<u32> = entries.iter().map(|(at, _)| *at).collect();
        bench.prepare(&probe, &starts);
    }
    let before = bench.engine.counters();
    let mut finished = 0;
    for _ in 0..runs {
        for (at, words) in &entries {
            let first = start(&mut rng, &ram, *at);
            finished += u32::from(compare(&mut bench, &mut rng, &first, words));
        }
    }
    let after = bench.engine.counters();
    let native = after.native - before.native;
    let interpreted = after.interpreted - before.interpreted;
    eprintln!(
        "{finished}/{} finished, {native} native, {interpreted} interpreted",
        programs * runs
    );
    assert!(
        finished > programs * runs / 4,
        "most programs reach their end"
    );
    match path {
        Path::Interpreter => assert_eq!(native, 0),
        Path::Prepared => assert!(native > interpreted),
        // The interpreter runs only a slot whose branch ran before a burst.
        Path::Functions => assert!(native > 200 * interpreted),
    }
    let blocks = native - (after.stepped - before.stepped);
    assert_eq!(blocks > native / 4, path != Path::Interpreter);
}

#[test]
fn interpreted_integer_code_matches_the_reference() {
    against_reference(Path::Interpreter, false, 400, 10);
}

#[test]
fn interpreted_floating_point_matches_the_reference() {
    against_reference(Path::Interpreter, true, 400, 10);
}

/// One instruction at a time, with the slot of a branch still to come, as the
/// reference does it.
#[test]
fn single_instructions_match_the_reference() {
    let mut rng = Rng(11);
    let mut bench = Bench::new(false, None);
    bench.single = true;
    let (mut ran, mut slots) = (0, 0);
    for round in 0..400 {
        bench.status = rng.pick(&[CU1 | FR, CU1 | FR, CU1, FR]);
        let words = without_cache(&program(&mut rng, CODE, round % 2 == 1));
        let mut ram = vec![0; RAM];
        ram.iter_mut().for_each(|byte| *byte = rng.value() as u8);
        write(&mut ram, CODE & 0x1fff_ffff, &words);
        let mut probe = start(&mut rng, &ram, CODE);
        loop {
            let mut expected = probe.clone();
            let (exit, count, _) = bench.burst(&mut probe, 1);
            match exit {
                FlatExit::Idle => break,
                FlatExit::Step => assert_eq!(count, 0),
                _ => assert_eq!((exit, count), (FlatExit::Quantum, 1)),
            }
            let report = expected.run_reference(bench.status, 1);
            if exit == FlatExit::Step {
                probe = expected;
                if report.exit != ExecutionExit::BudgetExhausted {
                    break;
                }
                continue;
            }
            assert_eq!(report.retired, 1);
            ran += 1;
            slots += u32::from(probe.slot.is_some());
            for probe in [&mut probe, &mut expected] {
                probe.fcsr &= !INEXACT;
            }
            assert!(probe == expected, "{words:08x?} at {:x}", expected.pc);
        }
    }
    assert!(
        ran > 5000 && slots > 300,
        "{ran} instructions, {slots} slots"
    );
}

#[test]
fn prepared_integer_code_matches_the_reference() {
    against_reference(Path::Prepared, false, 120, 20);
}

#[test]
fn prepared_floating_point_matches_the_reference() {
    against_reference(Path::Prepared, true, 120, 20);
}

#[test]
fn compiled_functions_match_the_reference_on_integers() {
    against_reference(Path::Functions, false, 60, 40);
}

#[test]
fn compiled_functions_match_the_reference_on_floating_point() {
    against_reference(Path::Functions, true, 60, 40);
}

const ADDIU: u32 = 9;

/// Counts r5 down to zero, adding a constant to r6 on each pass.
fn loop_adding(constant: u32) -> [u32; 6] {
    [
        i(ADDIU, 6, 6, constant),
        i(ADDIU, 5, 5, 0xffff),
        i(5, 5, 0, -3i32 as u32),
        0,
        2 << 26 | ((CODE + 16) >> 2) & 0x03ff_ffff,
        0,
    ]
}

fn write(ram: &mut [u8], at: u32, words: &[u32]) {
    let at = (at & 0x1fff_ffff) as usize;
    for (bytes, word) in ram[at..].as_chunks_mut::<4>().0.iter_mut().zip(words) {
        bytes.copy_from_slice(&word.to_be_bytes());
    }
}

fn blank(pc: u32) -> FlatProbe {
    FlatProbe {
        gpr: [0; 32],
        fpr: [0; 32],
        hi: 0,
        lo: 0,
        fcsr: 0,
        pc: pc as i32 as u64,
        slot: None,
        ram: vec![0; RAM],
    }
}

/// The loop's sum, whether it ran natively, and the machine afterwards.
fn sum(bench: &mut Bench, probe: &FlatProbe, passes: u64) -> (u64, bool) {
    let mut probe = probe.clone();
    probe.gpr[5] = passes;
    let before = bench.engine.counters().native;
    let (exit, ..) = bench.burst(&mut probe, 1000);
    assert_eq!(exit, FlatExit::Idle);
    (probe.gpr[6], bench.engine.counters().native > before)
}

#[test]
fn code_replaced_by_a_transfer_is_not_run_from_its_old_preparation() {
    let mut bench = Bench::new(true, None);
    let mut probe = blank(CODE);
    write(&mut probe.ram, CODE, &loop_adding(3));
    assert_eq!(sum(&mut bench, &probe, 10), (30, false));
    bench.prepare(&probe, &[CODE]);
    assert_eq!(sum(&mut bench, &probe, 10), (30, true));

    // The machine reports the page a DMA wrote. The new code was never seen.
    write(&mut probe.ram, CODE, &loop_adding(7));
    let page = (CODE & 0x1fff_ffff) >> 12;
    bench.engine.pages_written(&[1 << page]);
    assert_eq!(sum(&mut bench, &probe, 10), (70, false));

    // Loading the first code again makes its preparation usable again.
    write(&mut probe.ram, CODE, &loop_adding(3));
    bench.engine.pages_written(&[1 << page]);
    assert_eq!(sum(&mut bench, &probe, 10), (30, true));
}

#[test]
fn a_store_into_running_prepared_code_takes_effect() {
    // Each pass stores r7 over the add. The first pass adds 1, later ones 5.
    let words = [
        i(ADDIU, 6, 6, 1),
        i(0x2b, 1, 7, 0),
        i(ADDIU, 5, 5, 0xffff),
        i(5, 5, 0, -4i32 as u32),
        0,
        2 << 26 | ((CODE + 20) >> 2) & 0x03ff_ffff,
        0,
    ];
    let mut bench = Bench::new(true, None);
    let mut probe = blank(CODE);
    write(&mut probe.ram, CODE, &words);
    probe.gpr[1] = CODE as i32 as u64;
    probe.gpr[7] = u64::from(i(ADDIU, 6, 6, 5));
    let mut quiet = probe.clone();
    quiet.gpr[1] = DATA as i32 as u64;
    bench.prepare(&quiet, &[CODE]);
    assert_eq!(sum(&mut bench, &quiet, 10), (10, true));
    assert_eq!(sum(&mut bench, &probe, 10), (1 + 9 * 5, true));
    assert!(bench.engine.counters().code_stores > 0);
}

#[test]
fn a_withheld_region_runs_through_the_interpreter() {
    let mut bench = Bench::new(true, Some(1));
    let mut probe = blank(CODE);
    write(&mut probe.ram, CODE, &loop_adding(3));
    bench.prepare(&probe, &[CODE]);
    assert_eq!(sum(&mut bench, &probe, 10), (30, false));
    let counters = bench.engine.counters();
    assert!(counters.regions_withheld > 0);
    assert_eq!(counters.native, 0);
}

#[test]
fn prepared_code_stops_at_a_page_closed_to_reads() {
    let mut bench = Bench::new(true, None);
    let mut probe = blank(CODE);
    write(&mut probe.ram, CODE, &loop_adding(3));
    bench.prepare(&probe, &[CODE]);
    let page = CODE as usize >> 12;
    bench.map[page] |= NO_READ;
    probe.gpr[5] = 10;
    assert_eq!(
        bench.burst(&mut probe.clone(), 100),
        (FlatExit::Step, 0, 100)
    );
    bench.map[page] &= !NO_READ;
    assert_eq!(sum(&mut bench, &probe, 10), (30, true));
}

/// The reference raises the address error of a PC that is not a multiple of 4
/// or not sign-extended, even where the rest of the address names a page that
/// can be read.
#[test]
fn a_jump_to_a_bad_address_leaves_it_to_the_reference() {
    let base = CODE as i32 as u64;
    let near_zero = [1, 2, 3, 5, 0xffd, 0x1001];
    let beside_the_jump = [base + 1, base + 2, base + 0xffd, base & 0xffff_ffff];
    for target in near_zero.into_iter().chain(beside_the_jump) {
        let mut bench = Bench::new(false, None);
        bench.map[0] = 0;
        let mut probe = blank(CODE);
        write(&mut probe.ram, CODE, &[r(8, 1, 0, 0, 0), 0]); // jr r1
        probe.gpr[1] = target;
        let (exit, count, left) = bench.burst(&mut probe, 100);
        assert_eq!((exit, count, probe.pc), (FlatExit::Step, 2, target));
        assert_eq!(bench.burst(&mut probe, left), (FlatExit::Step, 0, left));
        assert_eq!((probe.pc, probe.slot), (target, None));
    }
}

/// The VR4300 indexes the cache with the virtual address and compares the
/// physical one.
#[test]
fn mapped_code_is_indexed_by_its_virtual_address() {
    let mut bench = Bench::new(false, None);
    let mut probe = blank(0x0040_3000);
    let words = [
        i(ADDIU, 6, 6, 3),
        i(ADDIU, 5, 5, 0xffff),
        i(5, 5, 0, -3i32 as u32),
        0,
        0x1000_ffff,
        0,
    ];
    write(&mut probe.ram, CODE, &words);
    bench.map[0x403] = CODE & 0x1fff_ffff;
    assert_eq!(sum(&mut bench, &probe, 10), (30, false));
    let mut expected = [0; FETCH_LINES];
    expected[0x3000 / FETCH_LINE] = (CODE & 0x1fff_ffff) / FETCH_LINE as u32 + 1;
    assert_eq!(bench.fetched, expected);
}

/// Time that code takes with every line held at first, by hand. The program
/// loads a word, runs one CACHE operation and loads the next word. Every line
/// is held again at the end.
#[test]
fn cache_operations_make_the_next_use_of_a_line_pay() {
    // The operation, what it names, the fills of code and data it causes, and
    // its own time for an unchanged line and one that a store changed.
    for (operation, code, fills, data_fills, waits) in [
        (0x01, false, 0, 1, [6, 17]), // Index Writeback Invalidate
        (0x11, false, 0, 1, [0, 0]),  // Hit Invalidate
        (0x15, false, 0, 1, [6, 10]), // Hit Writeback Invalidate
        (0x19, false, 0, 0, [0, 44]), // Hit Writeback
        (0x0d, false, 0, 0, [0, 0]),  // Create Dirty Exclusive
        (0x00, true, 1, 0, [5, 5]),   // Index Invalidate
        (0x10, true, 1, 0, [0, 0]),   // Hit Invalidate
        (0x10, false, 0, 0, [0, 0]),  // of a line not held
    ] {
        for (prepare, changed) in [(false, 0), (true, 0), (false, 1), (true, 1)] {
            let mut bench = Bench::new(prepare, None);
            let mut probe = blank(CODE);
            // CACHE names its own line, which only its own completion holds.
            let words = [
                i(0x23, 1, 6, 4),
                i(0x2f, if code { 2 } else { 1 }, operation, 0),
                i(0x23, 1, 7, 8),
                0x1000_ffff,
                0,
            ];
            write(&mut probe.ram, CODE, &words);
            probe.gpr[1] = (DATA + 0x100) as i32 as u64;
            probe.gpr[2] = CODE as i32 as u64;
            if prepare {
                bench.prepare(&probe, &[CODE]);
            }
            let hold = |line: usize, address: u32| (address as usize & 0x1fff_ffff) / line;
            let (code_line, data_line) = (hold(FETCH_LINE, CODE), hold(DATA_LINE, DATA + 0x100));
            bench.fetched.fill(0);
            bench.data.fill(0);
            bench.fetched[code_line % FETCH_LINES] = code_line as u32 + 1;
            bench.data[data_line % DATA_LINES] =
                (data_line as u32 + 1) | if changed == 1 { CHANGED } else { 0 };
            let held = (bench.fetched, bench.data);
            let native = bench.engine.counters().native;
            let (exit, count, left) = bench.burst(&mut probe, 200);
            assert_eq!((exit, count), (FlatExit::Idle, 3));
            assert_eq!(bench.engine.counters().native > native, prepare);
            let waited = fills * i64::from(FILL) + data_fills * i64::from(DATA_FILL);
            let expected = 200 - 3 - waited - waits[changed];
            assert_eq!(left, expected, "operation {operation:#x}, {changed}");
            let mut held = held;
            held.1[data_line % DATA_LINES] = data_line as u32 + 1;
            // Only a hit invalidate of code or of another line leaves the
            // mark, and Create Dirty Exclusive makes it.
            if operation == 0x0d || changed == 1 && matches!(operation, 0x00 | 0x10) {
                held.1[data_line % DATA_LINES] |= CHANGED;
            }
            assert!(
                held == (bench.fetched, bench.data),
                "{operation:#x}, {changed}"
            );
        }
    }
}

/// Each pair runs once with every line held, so that only its waits and the two
/// instructions take time. The expected waits are written out from the
/// VR4300 manual's 4.6.5 and 4.6.7 and the core's measured cases.
#[test]
fn a_word_waits_for_the_one_after_it() {
    let load = |base, rt| i(0x23, base, rt, 0);
    let addu = |rd: u32, rs: u32, rt: u32| rs << 21 | rt << 16 | rd << 11 | 0x21;
    let double = |fd: u32, fs: u32, ft: u32, function: u32| {
        0x4620_0000 | ft << 16 | fs << 11 | fd << 6 | function
    };
    for (name, first, next, wait) in [
        ("a use as rs", load(1, 6), addu(7, 6, 5), 1),
        ("a use as rt", load(1, 6), addu(7, 5, 6), 1),
        ("another register", load(1, 6), addu(6, 5, 7), 0),
        ("the zero register", load(1, 0), addu(7, 0, 0), 0),
        ("a base", load(1, 8), i(0x31, 8, 6, 0), 1),
        ("an FPR of the same number", load(1, 6), i(0x31, 1, 6, 0), 0),
        (
            "a stored FPR of that number",
            load(1, 6),
            i(0x39, 1, 6, 0),
            0,
        ),
        ("MTC1", load(1, 6), 0x4480_0000 | 6 << 16, 1),
        ("a stored value", load(1, 6), i(0x2b, 1, 6, 0), 1),
        ("Index Load Tag", load(1, 6), i(0x2f, 6, 5, 0), 1 + 5),
        ("Hit Writeback", load(1, 6), i(0x2f, 6, 0x19, 0), 0),
        ("LUI's target", load(1, 6), i(0x0f, 0, 6, 1), 1),
        ("a loaded FPR", i(0x31, 1, 6, 0), addu(7, 6, 6), 0),
        ("a load after a store", i(0x2b, 1, 5, 0), load(1, 6), 1),
        (
            "a store after a store",
            i(0x2b, 1, 5, 0),
            i(0x2b, 1, 5, 4),
            1,
        ),
        ("LDC1 after SDC1", i(0x3d, 1, 6, 0), i(0x35, 1, 8, 0), 1),
        ("ADDU after a store", i(0x2b, 1, 5, 0), addu(7, 5, 5), 0),
        ("DDIV", addu(7, 5, 5), 1 << 21 | 5 << 16 | 0x1e, 68),
        ("DIV", addu(7, 5, 5), 5 << 21 | 5 << 16 | 0x1a, 36),
        ("MULTU", addu(7, 5, 5), 5 << 21 | 5 << 16 | 0x19, 4),
        ("DIV.D", 0, double(4, 2, 2, 3), 57),
        ("ADD.D", 0, double(4, 2, 2, 0), 2),
        ("MUL.D", 0, double(4, 2, 2, 2), 7),
        ("MUL.D by zero", 0, double(4, 2, 0, 2), 1),
        ("MOV.D", 0, double(4, 2, 0, 6), 0),
    ] {
        for prepare in [false, true] {
            let mut bench = Bench::new(prepare, None);
            let mut probe = blank(CODE);
            write(&mut probe.ram, CODE, &[first, next, 0x1000_ffff, 0]);
            probe.gpr[1] = DATA as i32 as u64;
            // What the first word loads is a base too.
            write(&mut probe.ram, DATA, &[DATA]);
            probe.gpr[5] = 3;
            probe.fpr[2] = 1.1f64.to_bits();
            if prepare {
                bench.prepare(&probe, &[CODE]);
            }
            bench.fetched[(CODE as usize & 0x1fff_ffff) / FETCH_LINE % FETCH_LINES] =
                (CODE & 0x1fff_ffff) / FETCH_LINE as u32 + 1;
            bench.data[(DATA as usize & 0x1fff_ffff) / DATA_LINE % DATA_LINES] =
                (DATA & 0x1fff_ffff) / DATA_LINE as u32 + 1;
            let native = bench.engine.counters().native;
            let end = bench.burst(&mut probe, 500);
            assert_eq!(end, (FlatExit::Idle, 2, 498 - wait), "{name}, {prepare}");
            assert_eq!(bench.engine.counters().native > native, prepare, "{name}");
        }
    }
}

/// Prepared code starts a block only if its time cannot run out within it.
/// Here six CACHE operations drop the block's own line each time, every line is
/// absent at first, and the longest waits of each kind follow one another.
#[test]
fn prepared_code_ends_a_burst_where_the_interpreter_does() {
    let words = [
        i(0x2f, 2, 0x10, 0),
        i(0x2f, 2, 0x10, 0),
        i(0x23, 1, 6, 0),
        i(0x2f, 2, 0x10, 0),
        i(0x2f, 2, 0x10, 0),
        i(0x2f, 2, 0x10, 0),
        i(0x2f, 2, 0x10, 0),
        1 << 21 | 1 << 16 | 0x1e, // DDIV
        0x4622_1103,              // DIV.D
        i(0x2b, 1, 6, 0),
        i(0x2f, 1, 0x19, 0),
        2 << 26 | (CODE >> 2) & 0x03ff_ffff,
        i(0x2b, 1, 6, 0x20),
    ];
    let mut benches = [false, true].map(|prepare| Bench::new(prepare, None));
    let mut probe = blank(CODE);
    write(&mut probe.ram, CODE, &words);
    probe.gpr[1] = DATA as i32 as u64;
    probe.gpr[2] = CODE as i32 as u64;
    benches[1].prepare(&probe, &[CODE]);
    probe.fpr[2] = 1.1f64.to_bits();
    for left in 1..600 {
        let [interpreted, prepared] = benches.each_mut().map(|bench| {
            bench.fetched.fill(0);
            bench.data.fill(0);
            let mut probe = probe.clone();
            let end = bench.burst(&mut probe, left);
            (probe, end, bench.fetched, bench.data)
        });
        assert!(interpreted == prepared, "a burst of {left}");
    }
    assert!(benches[1].engine.counters().native > 500);
}

#[test]
fn code_beside_deferred_output_runs_and_code_under_it_waits() {
    for prepare in [false, true] {
        let mut bench = Bench::new(prepare, None);
        let mut probe = blank(CODE);
        // The loop starts one word in, so its branch and slot are in different
        // doublewords, the unit of the exact test.
        let entry = CODE + 4;
        let words = [
            i(ADDIU, 6, 6, 3),
            i(ADDIU, 5, 5, 0xffff),
            i(5, 5, 0, -3i32 as u32),
            0,
            2 << 26 | ((entry + 16) >> 2) & 0x03ff_ffff,
            0,
        ];
        write(&mut probe.ram, entry, &words);
        probe.pc = entry as i32 as u64;
        if prepare {
            bench.prepare(&probe, &[entry]);
        }
        bench.map[CODE as usize >> 12] |= NO_READ | GUARD_READ;
        assert_eq!(sum(&mut bench, &probe, 10), (30, prepare));

        // The slot of the loop's branch waits, before the branch has run.
        let slot = entry + 12;
        bench.deferred = (slot & 0x1fff_ffff) as usize;
        probe.gpr[5] = 10;
        let wait = FlatExit::Publish {
            physical: slot & 0x1fff_ffff,
            store: false,
        };
        assert_eq!(bench.burst(&mut probe, 100), (wait, 2, 98));
        assert_eq!((probe.pc as u32, probe.slot), (entry + 8, None));

        // Once drawn, the same burst goes on.
        bench.deferred = usize::MAX;
        assert_eq!(bench.burst(&mut probe, 98).0, FlatExit::Idle);
        assert_eq!(probe.gpr[6], 30);

        // So does a load, before it has run, for the word that decides its wait.
        write(
            &mut probe.ram,
            entry,
            &[i(0x23, 1, 6, 0), i(ADDIU, 6, 6, 3)],
        );
        probe.gpr[1] = DATA as i32 as u64;
        probe.pc = entry as i32 as u64;
        let mut bench = Bench::new(prepare, None);
        if prepare {
            bench.prepare(&probe, &[entry]);
        }
        bench.map[CODE as usize >> 12] |= NO_READ | GUARD_READ;
        bench.deferred = (entry as usize & 0x1fff_ffff) + 4;
        let wait = FlatExit::Publish {
            physical: (entry & 0x1fff_ffff) + 4,
            store: false,
        };
        assert_eq!(bench.burst(&mut probe, 100), (wait, 0, 100));
        assert_eq!(probe.pc as u32, entry);
    }
}
