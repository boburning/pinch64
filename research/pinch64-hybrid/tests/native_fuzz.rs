// SPDX-License-Identifier: GPL-3.0-or-later

//! Functions compiled ahead of time against the interpreter, one burst at a
//! time and from the same state. `semantics.rs` holds the interpreter to the
//! reference CPU and a timing model, so equality here is what compiled code
//! owes. Everything is seeded.

use pinch64_core::ExecutionExit;
use pinch64_core::flat::{
    DATA_LINE, DATA_LINES, FETCH_LINE, FETCH_LINES, FlatBurst, FlatEngine, FlatExit, FlatProbe,
    GUARD_READ, GUARD_WRITE, NO_READ, NO_WRITE,
};
use pinch64_hybrid::{Hybrid, Options, build_native};
use std::path::PathBuf;

const RAM: usize = 0x40000;
const PAGES: usize = RAM >> 12;
const DATA: u32 = 0x8000_4000;
const FILL: u32 = 2;
const DATA_FILL: u32 = 3;
const CU1: u32 = 1 << 29;
const FR: u32 = 1 << 26;

const NOP: u32 = 0;
/// A branch to itself.
const WAIT: u32 = 0x1000_ffff;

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

    fn one_in(&mut self, bound: u32) -> bool {
        self.below(bound) == 0
    }
}

fn i(op: u32, rs: u32, rt: u32, immediate: u32) -> u32 {
    op << 26 | rs << 21 | rt << 16 | immediate & 0xffff
}

fn r(function: u32, rs: u32, rt: u32, rd: u32) -> u32 {
    rs << 21 | rt << 16 | rd << 11 | function
}

fn jump(op: u32, target: u32) -> u32 {
    op << 26 | (target >> 2) & 0x03ff_ffff
}

/// A word of a function, with the plan's letter for what a loader changes.
#[derive(Clone, Copy)]
struct Planned {
    bits: u32,
    letter: &'static str,
}

#[derive(Clone)]
struct Function {
    start: u32,
    words: Vec<Planned>,
}

impl Function {
    fn new(start: u32, words: &[u32]) -> Self {
        let words = words
            .iter()
            .map(|&bits| Planned { bits, letter: "" })
            .collect();
        Self { start, words }
    }

    fn line(&self) -> String {
        let words: Vec<_> = self
            .words
            .iter()
            .map(|word| format!("{:08x}{}", word.bits, word.letter))
            .collect();
        format!("{:08x} {}\n", self.start, words.join(","))
    }

    fn bits(&self) -> Vec<u32> {
        self.words.iter().map(|word| word.bits).collect()
    }

    fn end(&self) -> u32 {
        self.start + 4 * self.words.len() as u32
    }
}

fn write(ram: &mut [u8], at: u32, words: &[u32]) {
    let at = (at & 0x1fff_ffff) as usize;
    for (bytes, word) in ram[at..].as_chunks_mut::<4>().0.iter_mut().zip(words) {
        bytes.copy_from_slice(&word.to_be_bytes());
    }
}

/// Registers that random words write. The others hold addresses and words.
const TARGETS: [u32; 14] = [0, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17];

/// One word that is not a transfer, for a function of `length` words. Register
/// 20 holds the start of the running function and 23 that of the next one.
/// Without `stores`, it leaves code alone, so that the function stays matched
/// for longer.
fn plain(rng: &mut Rng, length: u32, stores: bool) -> u32 {
    let (source, other) = (rng.below(32), rng.below(32));
    let target = rng.pick(&TARGETS);
    match rng.below(20) {
        0..=2 => r(
            rng.pick(&[0x21, 0x23, 0x24, 0x25, 0x26, 0x2a, 0x2d, 0x04, 0x07]),
            source,
            other,
            target,
        ),
        3 => i(
            rng.pick(&[8, 9, 10, 13, 15, 25]),
            source,
            target,
            rng.next() as u32,
        ),
        4 => match rng.below(3) {
            0 => r(rng.pick(&[0x10, 0x12]), 0, 0, target),
            1 => r(0, 0, other, target) | rng.below(32) << 6,
            _ => r(0x18 + rng.below(8), source, other, 0),
        },
        5..=8 => {
            let (op, size) = rng.pick(&[
                (0x20, 1),
                (0x21, 2),
                (0x23, 4),
                (0x23, 4),
                (0x27, 4),
                (0x37, 8),
                (0x22, 1),
                (0x26, 1),
                (0x28, 1),
                (0x29, 2),
                (0x2b, 4),
                (0x3f, 8),
                (0x2a, 1),
                (0x2e, 1),
            ]);
            // Sometimes the last word of a page, or a bad address.
            let base = if rng.one_in(10) { 29 } else { 1 + rng.below(4) };
            let mut at = if base == 29 {
                0
            } else {
                (rng.below(0x200) as i32 - 0x100) & -size
            };
            if rng.one_in(60) {
                at += 1;
            }
            i(op, base, target, at as u32)
        }
        9 if stores => {
            // A store of a word that is code.
            let base = rng.pick(&[20, 20, 20, 23]);
            let value = rng.pick(&[25, 25, 26, 27, 28]);
            i(0x2b, base, value, 4 * rng.below(length))
        }
        10 | 11 => i(0x2b, 1 + rng.below(4), target, 4 * rng.below(64)),
        12 => {
            let operation = rng.pick(&[0x00, 0x01, 0x08, 0x0d, 0x10, 0x11, 0x15, 0x19, 0x05]);
            let base = rng.pick(&[20, 20, 1, 23]);
            i(0x2f, base, operation, 4 * rng.below(length))
        }
        13 => {
            // MFC1, DMFC1, MTC1 and DMTC1.
            let rs = rng.pick(&[0, 1, 4, 5]);
            0x11 << 26 | rs << 21 | target << 16 | rng.below(16) << 11
        }
        14 => {
            let format = rng.pick(&[16, 17]);
            let function = rng.pick(&[0, 1, 2, 3, 5, 6, 0x32, 0x3c]);
            let fd = if function >= 0x30 { 0 } else { rng.below(8) };
            let ft = if (4..0x30).contains(&function) {
                0
            } else {
                rng.below(8)
            };
            0x11 << 26 | format << 21 | ft << 16 | rng.below(8) << 11 | fd << 6 | function
        }
        15 => {
            let op = rng.pick(&[0x31, 0x35, 0x39, 0x3d]);
            i(op, 1 + rng.below(4), rng.below(8), 8 * rng.below(32))
        }
        16 => NOP,
        _ => i(9, source, target, rng.next() as u32),
    }
}

/// Words that only the reference step takes.
const REFUSED: [u32; 5] = [
    0x0000_000c, // syscall
    0x0000_000d, // break
    0x4008_6000, // mfc0 t0, Status
    0xc025_0000, // ll a1, 0(at)
    0x0000_000f, // sync
];

/// A function of `length` words at `start`, with every kind of transfer.
/// `others` are places that it may call or jump to.
fn random(rng: &mut Rng, start: u32, length: u32, others: &[u32]) -> Function {
    let stores = rng.one_in(2);
    let mut words: Vec<u32> = Vec::new();
    while words.len() < length as usize {
        let at = words.len() as u32;
        if at + 1 < length && rng.one_in(6) {
            let (a, b) = (rng.below(18), rng.below(18));
            // Within the function, or a little outside.
            let offset = rng.below(length + 2).wrapping_sub(at + 2);
            let elsewhere = if rng.one_in(2) {
                start + 4 * rng.below(length)
            } else {
                rng.pick(others)
            };
            words.push(match rng.below(8) {
                0 => i(rng.pick(&[4, 5, 0x14, 0x15]), a, b, offset),
                1 => i(rng.pick(&[6, 7, 0x16, 0x17]), a, 0, offset),
                2 => i(
                    1,
                    a,
                    rng.pick(&[0, 1, 2, 3, 0x10, 0x11, 0x12, 0x13]),
                    offset,
                ),
                3 => i(0x11, 8, rng.below(4), offset),
                4 => jump(rng.pick(&[2, 3]), elsewhere),
                5 => r(8, rng.pick(&[18, 19, 21, 31]), 0, 0),
                6 => {
                    // With rd the same as rs, too.
                    let (rs, rd) = rng.pick(&[(18, 31), (22, 22), (22, 22), (19, 0), (31, 31)]);
                    r(9, rs, 0, rd)
                }
                _ => {
                    if rng.one_in(3) {
                        WAIT
                    } else {
                        jump(2, start + 4 * at)
                    }
                }
            });
            words.push(match rng.below(8) {
                0 | 1 => NOP,
                2 if stores => i(0x2b, 20, rng.pick(&[25, 26, 27]), 4 * rng.below(length)),
                3 => i(0x2b, 1, 6, 4 * rng.below(64)),
                4 if rng.one_in(3) => jump(2, start),
                _ => plain(rng, length, stores),
            });
        } else if rng.one_in(50) {
            words.push(rng.pick(&REFUSED));
        } else {
            words.push(plain(rng, length, stores));
        }
    }
    words.truncate(length as usize);
    Function::new(start, &words)
}

/// Mark words that a loader could change.
fn loosen(rng: &mut Rng, function: &mut Function) {
    for word in &mut function.words {
        let op = word.bits >> 26;
        if rng.one_in(4) {
            word.letter = match op {
                0x09 | 0x0d | 0x0f | 0x20..=0x2b | 0x31 | 0x39 => "h",
                2 | 3 => "j",
                _ if rng.one_in(3) => "x",
                _ => "",
            };
        }
    }
}

/// What RDRAM holds for a function: the planned words, with other bits where
/// the plan leaves them open. Sometimes a bit that it does not leave open
/// differs too, so that the function must not run.
fn image(rng: &mut Rng, function: &Function) -> Vec<u32> {
    let changed = if rng.one_in(8) {
        rng.below(function.words.len() as u32) as usize
    } else {
        usize::MAX
    };
    let mut words: Vec<u32> = function
        .words
        .iter()
        .map(|word| match word.letter {
            "h" => (word.bits & !0xffff) | (4 * rng.below(16)),
            "j" => (word.bits & !0x03ff_ffff) | ((word.bits ^ rng.below(16)) & 0x03ff_ffff),
            "x" => rng.pick(&[NOP, i(9, 6, 6, 7), word.bits, r(0x21, 5, 6, 7)]),
            _ => word.bits,
        })
        .collect();
    if let Some(word) = words.get_mut(changed) {
        // Another source or target register.
        *word ^= 1 << rng.pick(&[16, 21]);
    }
    words
}

struct Side {
    engine: Hybrid,
    probe: FlatProbe,
    hidden: Vec<u8>,
    written: [u64; 1],
    map: Vec<u32>,
    fetched: [u32; FETCH_LINES],
    data: [u32; DATA_LINES],
}

#[derive(Debug, PartialEq)]
struct Outcome {
    exit: FlatExit,
    left: i64,
    fills: u64,
    data_fills: u64,
    stalls: u64,
}

impl Side {
    fn new(functions: Option<PathBuf>) -> Self {
        let mut map = vec![NO_READ | NO_WRITE; 1 << 20];
        for page in 0..PAGES {
            map[0x80000 + page] = (page as u32) << 12;
        }
        Self {
            engine: Hybrid::new(Options {
                functions,
                ..Options::default()
            }),
            probe: blank(),
            hidden: vec![0; RAM / 2],
            written: [0],
            map,
            fetched: [0; FETCH_LINES],
            data: [0; DATA_LINES],
        }
    }

    fn burst(&mut self, status: u32, deferred: usize, left: i64) -> Outcome {
        let probe = &mut self.probe;
        let mut burst = FlatBurst {
            gpr: &mut probe.gpr,
            fpr: &mut probe.fpr,
            hi: &mut probe.hi,
            lo: &mut probe.lo,
            fast_fp: probe.fcsr & (3 | 1 << 7) == 0,
            fcsr: &mut probe.fcsr,
            ram: &mut probe.ram,
            hidden: &mut self.hidden,
            written: &mut self.written,
            map: &mut self.map,
            fill: &mut |_| NO_READ | NO_WRITE,
            clear: &|physical, bytes, _| {
                !(physical as usize..physical as usize + bytes).contains(&deferred)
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
            cop1: status & CU1 != 0,
            full_fpr: status & FR != 0,
            single: false,
            observe: None,
        };
        let exit = self.engine.burst(&mut burst);
        let outcome = Outcome {
            exit,
            left: burst.left,
            fills: burst.fills,
            data_fills: burst.data_fills,
            stalls: burst.stalls,
        };
        (probe.pc, probe.slot) = (burst.pc, burst.slot);
        outcome
    }
}

fn blank() -> FlatProbe {
    FlatProbe {
        gpr: [0; 32],
        fpr: [0; 32],
        hi: 0,
        lo: 0,
        fcsr: 1 << 24,
        pc: 0,
        slot: None,
        ram: vec![0; RAM],
    }
}

/// The interpreting engine and the one with compiled functions.
struct Pair {
    sides: [Side; 2],
    status: u32,
    deferred: usize,
    case: String,
}

impl Pair {
    /// Both from this state, with every line of code compared again.
    fn reset(&mut self, case: String, probe: &FlatProbe, lines: &[u32], data: &[u32]) {
        for side in &mut self.sides {
            side.probe.clone_from(probe);
            side.hidden.fill(0);
            side.written = [0];
            for page in 0..PAGES {
                side.map[0x80000 + page] = (page as u32) << 12;
            }
            side.fetched.copy_from_slice(lines);
            side.data.copy_from_slice(data);
            side.engine.pages_written(&[u64::MAX]);
        }
        self.status = CU1 | FR;
        self.deferred = usize::MAX;
        self.case = case;
    }

    /// Give a page these flags in both maps.
    fn close(&mut self, page: usize, flags: u32) {
        for side in &mut self.sides {
            side.map[0x80000 + page] = (page as u32) << 12 | flags;
        }
    }

    /// Another writer changes code, and reports it.
    fn replace(&mut self, at: u32, words: &[u32]) {
        for side in &mut self.sides {
            write(&mut side.probe.ram, at, words);
            let page = (at & 0x1fff_ffff) >> 12;
            let last = ((at & 0x1fff_ffff) + 4 * words.len() as u32 - 1) >> 12;
            side.engine
                .pages_written(&[(page..=last).fold(0, |set, page| set | 1 << page)]);
        }
    }

    fn compare(&self, what: &str) {
        let [a, b] = &self.sides;
        let case = &self.case;
        let registers = |probe: &FlatProbe| {
            (
                probe.gpr, probe.fpr, probe.hi, probe.lo, probe.fcsr, probe.pc, probe.slot,
            )
        };
        assert_eq!(
            registers(&a.probe),
            registers(&b.probe),
            "{case}: registers, {what}"
        );
        let differs = |a: &[u8], b: &[u8]| a.iter().zip(b).position(|(a, b)| a != b);
        assert!(
            a.probe.ram == b.probe.ram,
            "{case}: RAM at {:x?}, {what}",
            differs(&a.probe.ram, &b.probe.ram)
        );
        assert!(
            a.hidden == b.hidden,
            "{case}: hidden RAM at {:x?}, {what}",
            differs(&a.hidden, &b.hidden)
        );
        assert_eq!(a.written, b.written, "{case}: written pages, {what}");
        assert!(a.fetched == b.fetched, "{case}: code line record, {what}");
        assert!(a.data == b.data, "{case}: data line record, {what}");
        let ram = 0x80000..0x80000 + PAGES;
        assert!(a.map[ram.clone()] == b.map[ram], "{case}: map, {what}");
    }

    /// One burst on each, then the reference step if one is needed. Returns
    /// whether the guest can go on.
    fn burst(&mut self, left: i64) -> bool {
        let [a, b] = self
            .sides
            .each_mut()
            .map(|side| side.burst(self.status, self.deferred, left));
        assert_eq!(a, b, "{}: a burst of {left}", self.case);
        self.compare("after a burst");
        match a.exit {
            FlatExit::Quantum => true,
            FlatExit::Idle => false,
            FlatExit::Publish { .. } => {
                self.deferred = usize::MAX;
                true
            }
            FlatExit::Step => {
                let reports = self.sides.each_mut().map(|side| {
                    let before = side.probe.ram.clone();
                    let report = side.probe.run_reference(self.status, 1);
                    let pages = before
                        .chunks(4096)
                        .zip(side.probe.ram.chunks(4096))
                        .enumerate()
                        .filter(|(_, (before, after))| before != after)
                        .fold(0, |set, (page, _)| set | 1u64 << page);
                    side.engine.pages_written(&[pages]);
                    (report.exit, report.retired)
                });
                assert_eq!(reports[0], reports[1], "{}: the step", self.case);
                self.compare("after the step");
                reports[0].0 == ExecutionExit::BudgetExhausted
            }
        }
    }
}

/// Code at fixed places for what random code reaches too seldom.
mod at {
    pub const RANDOM: u32 = 0x8001_0000;
    pub const CROSSING: u32 = 0x8001_1fc0;
    pub const PAGE_END: u32 = 0x8001_2f80;
    pub const OVERLAY: u32 = 0x8001_4000;
    pub const LOOSE: u32 = 0x8001_4400;
    pub const LONG: u32 = 0x8001_5000;
    pub const DIVIDE: u32 = 0x8001_7000;
    pub const LINES: u32 = 0x8001_7058;
    pub const OWN_CACHE: u32 = 0x8001_7100;
    pub const STORE_NEXT: u32 = 0x8001_7200;
    pub const MAKE_LOAD: u32 = 0x8001_7240;
    pub const STORE_AHEAD: u32 = 0x8001_7280;
    pub const STORE_IN_SLOT: u32 = 0x8001_7300;
    pub const LINK_SAME: u32 = 0x8001_7400;
    pub const LINKED: u32 = 0x8001_7440;
    pub const FOLLOWED: u32 = 0x8001_7500;
    pub const HALF: u32 = 0x8001_7600;
    pub const LOAD_AT_END: u32 = 0x8001_7ff8;
    pub const INTO_NEXT: u32 = 0x8001_8ff0;
}

/// The hand-written functions.
fn written() -> Vec<Function> {
    let add = |value| i(9, 6, 6, value);
    let lw = i(0x23, 1, 7, 0);
    let ddiv = r(0x1e, 5, 5, 0);
    let mut half = Function::new(at::HALF, &[add(1), add(1), WAIT, NOP]);
    half.words[0].letter = "h";
    vec![
        // The longest wait, then words that take a clock each.
        Function::new(at::DIVIDE, &[ddiv, NOP, NOP, add(1), WAIT, NOP]),
        // Two words on one line and the rest on the next.
        Function::new(
            at::LINES,
            &[add(1), add(1), add(1), add(1), add(1), WAIT, NOP],
        ),
        Function::new(
            at::OWN_CACHE,
            &[
                i(0x2f, 20, 0, 0),
                add(1),
                i(0x2f, 20, 0x10, 0),
                add(1),
                WAIT,
                NOP,
            ],
        ),
        // Stores a NOP over the load after it.
        Function::new(at::STORE_NEXT, &[i(0x2b, 20, 0, 4), lw, add(1), WAIT, NOP]),
        // Stores a load over the NOP after it.
        Function::new(at::MAKE_LOAD, &[i(0x2b, 20, 27, 4), NOP, add(1), WAIT, NOP]),
        Function::new(
            at::STORE_AHEAD,
            &[i(0x2b, 20, 25, 8), NOP, add(1), WAIT, NOP],
        ),
        Function::new(
            at::STORE_IN_SLOT,
            &[i(4, 0, 0, 1), i(0x2b, 20, 25, 8), add(1), WAIT, NOP],
        ),
        Function::new(at::LINK_SAME, &[r(9, 22, 0, 22), NOP, WAIT, NOP]),
        // Ends in a load, with the next word in another doubleword.
        Function::new(at::FOLLOWED, &[add(1), add(1), add(1), lw]),
        half,
        // A load in the last word of a page, used on the next.
        Function::new(at::LOAD_AT_END, &[add(1), lw, r(0x21, 7, 7, 8), WAIT, NOP]),
        // Crosses into the next page.
        Function::new(
            at::INTO_NEXT,
            &[
                add(1),
                add(1),
                add(1),
                add(1),
                add(1),
                add(1),
                add(1),
                WAIT,
                NOP,
            ],
        ),
        Function::new(at::LINKED, &[add(1), WAIT, NOP]),
    ]
}

/// The registers, apart from what a function's start decides.
fn registers(rng: &mut Rng, entry: u32, next: u32, starts: &[u32]) -> [u64; 32] {
    let mut gpr: [u64; 32] = std::array::from_fn(|_| match rng.below(4) {
        0 => u64::from(rng.below(4)),
        1 => rng.next() as u32 as i32 as u64,
        _ => rng.next(),
    });
    gpr[0] = 0;
    let address = |at: u32| at as i32 as u64;
    for (index, base) in gpr[1..=4].iter_mut().enumerate() {
        *base = address(DATA + 0x100 + 0x200 * index as u32);
    }
    for register in [18, 19, 21, 22, 31] {
        let start = rng.pick(starts);
        gpr[register] = address(start + 4 * if rng.one_in(2) { rng.below(8) } else { 0 });
    }
    gpr[20] = address(entry);
    gpr[23] = address(next);
    gpr[25] = address(i(9, 6, 6, 5));
    gpr[26] = 0;
    gpr[27] = address(i(0x23, 1, 7, 0));
    gpr[28] = address(jump(2, rng.pick(starts)));
    gpr[29] = address(DATA + 0xffc);
    gpr
}

struct Directory(PathBuf);

impl Drop for Directory {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct Corpus {
    /// What random cases enter. Overlays at one address follow one another.
    random: Vec<Function>,
    overlays: Vec<Function>,
    long: Function,
    written: Vec<Function>,
    ram: Vec<u8>,
}

fn corpus(rng: &mut Rng) -> Corpus {
    let mut starts = Vec::new();
    let mut at = at::RANDOM;
    let mut lengths = Vec::new();
    for _ in 0..24 {
        let length = 6 + rng.below(50);
        starts.push(at);
        lengths.push(length);
        // With no gap, so that neighbours share lines.
        at += 4 * length;
    }
    starts.extend([at::CROSSING, at::PAGE_END, at::OVERLAY, at::LOOSE]);
    lengths.extend([40, 32, 32, 40]);
    let mut random_functions: Vec<Function> = starts
        .iter()
        .zip(&lengths)
        .map(|(&start, &length)| random(rng, start, length, &starts))
        .collect();
    // Ends the page, and the function, with a load.
    let last = random_functions[25].words.len() - 1;
    random_functions[25].words[last].bits = i(0x23, 1, 7, 8);
    random_functions[25].words[last - 1].bits = i(0x2b, 1, 6, 0);
    loosen(rng, &mut random_functions[27]);
    let overlays = vec![
        random(rng, at::OVERLAY, 32, &starts),
        random(rng, at::OVERLAY, 20, &starts),
    ];
    for at in 0..3 {
        let mut function = random(rng, at::LOOSE + 0x100 * (at + 1), 30, &starts);
        loosen(rng, &mut function);
        random_functions.push(function);
    }
    // More than one part, with a transfer at the last word of the first.
    let mut long = vec![i(9, 6, 6, 1); 1100];
    long[1023] = i(4, 0, 0, 1);
    long[1024] = NOP;
    long[1098] = WAIT;
    long[1099] = NOP;
    let long = Function::new(at::LONG, &long);
    let written = written();
    let mut ram: Vec<u8> = (0..RAM).map(|_| rng.next() as u8).collect();
    // Doubles that arithmetic takes.
    for bytes in ram[0x4000..0x5000].as_chunks_mut::<8>().0 {
        if rng.one_in(2) {
            bytes.copy_from_slice(&(f64::from(rng.below(64)) + 0.5).to_be_bytes());
        }
    }
    for function in random_functions.iter().chain(&written).chain([&long]) {
        write(&mut ram, function.start, &function.bits());
    }
    Corpus {
        random: random_functions,
        overlays,
        long,
        written,
        ram,
    }
}

/// Run one hand-written function with each budget, with its lines held and
/// not.
fn sweeps(pair: &mut Pair, rng: &mut Rng, corpus: &Corpus) {
    let starts: Vec<u32> = corpus
        .written
        .iter()
        .map(|function| function.start)
        .collect();
    for function in &corpus.written {
        let start = function.start;
        let page = ((start & 0x1fff_ffff) >> 12) as usize;
        let mut probe = blank();
        probe.ram.clone_from(&corpus.ram);
        probe.pc = start as i32 as u64;
        probe.gpr = registers(rng, start, start + 0x40, &starts);
        probe.gpr[5] = 3;
        probe.gpr[22] = at::LINKED as i32 as u64;
        for held in [false, true] {
            for left in 1..90 {
                let mut lines = [0; FETCH_LINES];
                let mut data = [0; DATA_LINES];
                if held {
                    let physical = (start & 0x1fff_ffff) as usize / FETCH_LINE;
                    for line in physical..physical + 8 {
                        lines[line % FETCH_LINES] = line as u32 + 1;
                    }
                    let line = (probe.gpr[1] as u32 & 0x1fff_ffff) as usize / DATA_LINE;
                    data[line % DATA_LINES] = line as u32 + 1;
                }
                let case = format!("{start:x}, budget {left}, held {held}");
                pair.reset(case, &probe, &lines, &data);
                if pair.burst(left) {
                    pair.burst(200);
                }
            }
        }
        // The same code again, after what it needs has changed. Nothing tells
        // the engine of a change to the map.
        let lines = [0; FETCH_LINES];
        let data = [0; DATA_LINES];
        let after = function.end();
        let closed = [
            (page, NO_READ, usize::MAX),
            (page + 1, NO_READ, usize::MAX),
            (page, NO_READ | GUARD_READ, (after & 0x1fff_ffff) as usize),
            (
                page,
                NO_READ | GUARD_READ,
                (start & 0x1fff_ffff) as usize + 4,
            ),
            (
                page + 1,
                NO_READ | GUARD_READ,
                (after & 0x1fff_ffff) as usize - 4,
            ),
            (4, NO_WRITE | GUARD_WRITE, 0x4100),
        ];
        for (page, flags, deferred) in closed {
            let case = format!("{start:x}, page {page:x} closed with {flags:x} at {deferred:x}");
            pair.reset(case, &probe, &lines, &data);
            pair.burst(200);
            for side in &mut pair.sides {
                side.probe.clone_from(&probe);
            }
            pair.close(page, flags);
            pair.deferred = deferred;
            for _ in 0..3 {
                if !pair.burst(200) {
                    break;
                }
            }
        }
        // And after other code has taken its place.
        let case = format!("{start:x}, replaced");
        pair.reset(case, &probe, &lines, &data);
        pair.burst(200);
        for side in &mut pair.sides {
            side.probe.clone_from(&probe);
        }
        // Another immediate, and then another target register.
        for change in [3, 1 << 16] {
            let mut words = function.bits();
            words[0] ^= change;
            pair.replace(start, &words);
            for side in &mut pair.sides {
                (side.probe.pc, side.probe.slot) = (probe.pc, None);
            }
            pair.burst(200);
        }
    }
}

/// The long function runs compiled from its first word to its last: its parts
/// keep the transfer with its slot.
fn long(pair: &mut Pair, corpus: &Corpus) {
    let mut probe = blank();
    probe.ram.clone_from(&corpus.ram);
    probe.pc = corpus.long.start as i32 as u64;
    for left in [5000, 1030, 1025, 1024, 1023, 1022, 700] {
        pair.reset(
            format!("long, {left}"),
            &probe,
            &[0; FETCH_LINES],
            &[0; DATA_LINES],
        );
        let before = pair.sides[1].engine.counters().interpreted;
        while pair.burst(left) {}
        assert_eq!(pair.sides[1].engine.counters().interpreted, before);
        assert_eq!(pair.sides[1].probe.gpr[6], 1096);
    }
}

/// Random entries into random functions, with code and the map changing
/// between bursts.
fn cases(pair: &mut Pair, rng: &mut Rng, corpus: &Corpus, count: u32) {
    let starts: Vec<u32> = corpus
        .random
        .iter()
        .map(|function| function.start)
        .collect();
    let mut probe = blank();
    for case in 0..count {
        probe.ram.clone_from(&corpus.ram);
        // RDRAM holds other bits where the plan leaves them open.
        for function in corpus
            .random
            .iter()
            .filter(|function| function.words.iter().any(|word| !word.letter.is_empty()))
        {
            write(&mut probe.ram, function.start, &image(rng, function));
        }
        let overlay = rng.below(3) as usize;
        if let Some(other) = corpus.overlays.get(overlay) {
            write(&mut probe.ram, other.start, &other.bits());
        }
        let mut index = rng.below(corpus.random.len() as u32) as usize;
        if rng.one_in(8) {
            index = 26; // The overlays' address.
        }
        let function = &corpus.random[index];
        let length = function.words.len() as u32;
        let next = corpus.random[(index + 1) % corpus.random.len()].start;
        probe.gpr = registers(rng, function.start, next, &starts);
        probe.fpr = std::array::from_fn(|_| (f64::from(rng.below(64)) / 4.0).to_bits());
        probe.hi = rng.next();
        probe.lo = rng.next();
        probe.fcsr = 1 << 24 | if rng.one_in(6) { rng.below(4) } else { 0 };
        let at = rng.below(length);
        probe.pc = u64::from(function.start + 4 * at) as u32 as i32 as u64;
        probe.slot = None;
        if at > 0 && rng.one_in(6) {
            // As after a branch whose slot is still to come.
            let resume = rng.pick(&starts) + 4 * rng.below(6);
            probe.slot = Some((probe.pc - 4, resume as i32 as u64));
        }
        let mut lines = [0; FETCH_LINES];
        for line in 0..0x300 {
            let line = (0x10000 / FETCH_LINE) + line;
            let other = line + FETCH_LINES;
            lines[line % FETCH_LINES] = rng.pick(&[0, line, line, other]) as u32 + 1;
        }
        let mut data = [0; DATA_LINES];
        for line in 0x400..0x500usize {
            data[line % DATA_LINES] = rng.pick(&[0, line + 1, (line + 1) | (1 << 30)]) as u32;
        }
        pair.reset(format!("case {case}"), &probe, &lines, &data);
        if rng.one_in(10) {
            pair.status = rng.pick(&[CU1, FR, 0]);
        }
        let longest = rng.pick(&[4, 40, 400, 400]);
        for _ in 0..12 {
            if rng.one_in(6) {
                // A page of code, or of data, is closed or opened.
                let page = rng.pick(&[0x10, 0x10, 0x11, 0x12, 0x13, 0x14, 0x15, 4, 5]);
                let guarded = NO_READ | GUARD_READ;
                let flags = rng.pick(&[
                    0,
                    0,
                    NO_READ,
                    guarded,
                    guarded,
                    NO_WRITE,
                    NO_WRITE | GUARD_WRITE,
                ]);
                pair.close(page, flags);
                // Often a word of the code that is running, or just after it.
                pair.deferred = if page >= 0x10 && rng.one_in(2) {
                    (function.start & 0x1fff_ffff) as usize + 4 * rng.below(length + 2) as usize
                } else {
                    (page << 12) + 4 * rng.below(1024) as usize
                };
            }
            if rng.one_in(10) {
                if rng.one_in(2) && function.start == at::OVERLAY {
                    let other = rng.pick(&[&corpus.random[26], &corpus.overlays[0]]);
                    pair.replace(other.start, &other.bits());
                } else {
                    let word = 4 * rng.below(length);
                    pair.replace(function.start + word, &[plain(rng, length, true)]);
                }
            }
            if !pair.burst(1 + i64::from(rng.below(longest))) {
                break;
            }
        }
    }
}

#[test]
fn compiled_functions_leave_what_the_interpreter_leaves() {
    // The second has a function across a page closed to reads and one that
    // deferred drawing guards.
    std::thread::scope(|scope| {
        for seed in [0xa2, 9] {
            scope.spawn(move || fuzz(seed));
        }
    });
}

fn fuzz(seed: u64) {
    let mut rng = Rng(seed);
    let corpus = corpus(&mut rng);
    let directory = Directory(
        PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("native-fuzz-{}-{seed}", std::process::id())),
    );
    let all: Vec<&Function> = corpus
        .random
        .iter()
        .chain(&corpus.overlays)
        .chain([&corpus.long])
        .chain(&corpus.written)
        .collect();
    let plan: String = all.iter().map(|function| function.line()).collect();
    let built = build_native(&plan, &directory.0, 2).unwrap();
    assert_eq!(built.functions, all.len());
    let mut pair = Pair {
        sides: [Side::new(None), Side::new(Some(directory.0.clone()))],
        status: CU1 | FR,
        deferred: usize::MAX,
        case: String::new(),
    };
    long(&mut pair, &corpus);
    sweeps(&mut pair, &mut rng, &corpus);
    let swept = pair.sides[1].engine.counters();
    cases(&mut pair, &mut rng, &corpus, 6000);
    let counters = pair.sides[1].engine.counters();
    eprintln!("{swept:?}\n{counters:?}");
    // Compiled code did most of the work, in both of its forms.
    assert!(counters.native > 2 * counters.interpreted, "{counters:?}");
    assert!(counters.stepped > counters.native / 20, "{counters:?}");
    assert!(
        counters.native - counters.stepped > counters.native / 20,
        "{counters:?}"
    );
    assert!(counters.code_stores > 1000, "{counters:?}");
}
