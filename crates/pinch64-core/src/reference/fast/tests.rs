// SPDX-License-Identifier: GPL-3.0-or-later

//! A burst against the exact step, whose own instruction semantics are held to
//! the hardware suite in `conformance/nemu64-test`. Expected values in the
//! tests of times and cache lines are written by hand.

use super::burst::{CHANGED, LINE, UNWRITTEN, has_fast_fp};
use super::*;

mod ahead;
#[cfg(feature = "compiled-cpu")]
mod changed_code;
#[cfg(feature = "compiled-cpu")]
mod compiled_accesses;
#[cfg(feature = "compiled-cpu")]
mod compiled_boundaries;
mod idle_slices;
mod interrupts;
mod shortcuts;
mod snapshot;

const RAM: usize = 0x40000;
const CODE: u32 = 0x8001_0000;
const DATA: u32 = 0x8000_4000;
/// Bytes in a line of each cache.
const FETCH_LINE: usize = 32;
const DATA_LINE: usize = 16;
/// What a line fill takes, as the module documents.
const FILL: i64 = 44;
const CU1: u32 = 1 << 29;
const FR: u32 = 1 << 26;
/// Inexact cause and flag, which a burst leaves unmaintained.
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

const CTC1_FCSR: u32 = 0x44c0_f800;
const MFC0_COUNT: u32 = 0x4000_4800;
const MFC0_STATUS: u32 = 0x4000_6000;
const MTC0_STATUS: u32 = 0x4080_6000;
const MTC0_EPC: u32 = 0x4080_7000;
/// Status: interrupts are on, but not at the exception level.
const IE: u32 = 1;
const EXL: u32 = 2;
/// The one interrupt that waits throughout, in Cause and in the mask of Status.
const PENDING: u32 = 1 << 8;
/// The register that holds the program's first address throughout.
const OWN_CODE: u32 = 20;
/// A register that only ever holds values fit for Status.
const FOR_STATUS: u32 = 19;
/// CACHE operations that can change which lines are held, and some that cannot.
const CACHE_OPERATIONS: [u32; 12] = [
    0x00, 0x01, 0x08, 0x09, 0x0d, 0x10, 0x11, 0x15, 0x01, 0x19, 0x18, 0x14,
];

fn i(op: u32, rs: u32, rt: u32, immediate: u32) -> u32 {
    op << 26 | rs << 21 | rt << 16 | immediate & 0xffff
}

/// ADD.S.
fn add(fs: u32, ft: u32, fd: u32) -> u32 {
    0x4600_0000 | ft << 16 | fs << 11 | fd << 6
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
        if floats && rng.below(12) == 0 {
            // Mostly another rounding mode, else any enables and causes.
            let fcsr = if rng.below(8) == 0 {
                rng.next() as u32
            } else {
                rng.below(4)
            };
            words.extend([i(0x0d, 0, 5, fcsr), CTC1_FCSR | 5 << 16]);
        }
        if rng.below(12) == 0 {
            // Mostly interrupts and their mask, once the exception level.
            let change = rng.pick(&[0, IE, IE, 0xfe00 | IE, PENDING, 0xff00, EXL]);
            words.extend([
                MFC0_STATUS | FOR_STATUS << 16,
                i(0x0e, FOR_STATUS, FOR_STATUS, change),
                MTC0_STATUS | FOR_STATUS << 16,
                MTC0_EPC | rng.pick(&[0, 1, 5, 17]) << 16,
                MFC0_STATUS | rng.pick(&[0, 5, 6, 17]) << 16,
            ]);
        }
        words.push(plain(rng, floats));
    }
    words.extend([0; 5]);
    let end = at + 4 * words.len() as u32;
    words.extend([2 << 26 | (end >> 2) & 0x03ff_ffff, 0]);
    words
}

/// A bare CPU over RDRAM.
#[derive(Clone, Debug, PartialEq)]
struct Probe {
    gpr: [u64; 32],
    fpr: [u64; 32],
    hi: u64,
    lo: u64,
    fcsr: u32,
    status: u32,
    write_latch: u64,
    epc: u64,
    pc: u64,
    slot: Option<(u64, u64)>,
    ram: Vec<u8>,
    hidden: Vec<u8>,
}

impl Probe {
    /// Run `instructions` with the exact step.
    fn run_exact(&mut self, instructions: u64) -> crate::RunReport {
        let mut machine = Machine::with_ram(VirtualAddress(self.pc), 0);
        machine.ram = std::mem::take(&mut self.ram).into_boxed_slice();
        let hidden = std::mem::take(&mut self.hidden).into_boxed_slice();
        machine.hidden_rdram = Some(crate::hidden_rdram::HiddenRdram::new(hidden));
        machine.cop0 = Some(Cop0 {
            status: self.status,
            write_latch: self.write_latch,
            epc: VirtualAddress(self.epc),
            cause: PENDING,
            ..Cop0::default()
        });
        machine.cpu.gpr = self.gpr;
        machine.cpu.delay_slot = self.slot.map(|(branch, resume)| DelaySlot {
            branch_pc: VirtualAddress(branch),
            resume_pc: VirtualAddress(resume),
        });
        machine.hi_lo.hi = self.hi;
        machine.hi_lo.lo = self.lo;
        let (fpr, fcsr) = machine.cop1.registers_and_fcsr();
        (*fpr, *fcsr) = (self.fpr, self.fcsr);
        let report = machine.run(RunRequest {
            stop_at: None,
            instruction_budget: instructions,
            event_at: None,
        });
        self.ram = vec![0; machine.ram.len()];
        machine.read_rdram_for_host(&mut self.ram);
        let hidden = machine.hidden_rdram.as_ref().expect("given above");
        self.hidden = hidden.values().to_vec();
        self.gpr = machine.cpu.gpr;
        (self.hi, self.lo) = (machine.hi_lo.hi, machine.hi_lo.lo);
        let (fpr, fcsr) = machine.cop1.registers_and_fcsr();
        (self.fpr, self.fcsr) = (*fpr, *fcsr);
        let cop0 = machine.cop0.as_ref().expect("given above");
        (self.status, self.write_latch) = (cop0.status, cop0.write_latch);
        self.epc = cop0.epc.0;
        self.pc = machine.cpu.pc.0;
        self.slot = machine
            .cpu
            .delay_slot
            .map(|slot| (slot.branch_pc.0, slot.resume_pc.0));
        report
    }
}

struct Bench {
    /// A physical address that deferred RDP output would change.
    deferred: usize,
    written: Vec<u64>,
    map: Box<[u32; PAGES]>,
    fetched: [u32; FETCH_LINES],
    data: [u32; DATA_LINES],
    unwritten: [[u8; 16]; DATA_LINES],
    posted: [u32; POSTED],
    posted_old: [[u8; 16]; POSTED],
    posts: u32,
    rsp_runs: bool,
    /// Whether stores through KSEG0 wait in the data cache.
    cached: bool,
    #[cfg(feature = "compiled-cpu")]
    compiled: Option<Box<(compiled::Compiled, pinch64_native::cpu::Code)>>,
    #[cfg(feature = "compiled-cpu")]
    hits: pinch64_native::cpu::Hits,
    #[cfg(feature = "compiled-cpu")]
    hits_posted: burst::Posted,
    /// The next burst goes on from the last, but for the RSP.
    #[cfg(feature = "compiled-cpu")]
    keeps_hits: bool,
}

/// The guest's caches, and what the RSP has not reached.
struct Caches {
    lines: [u32; FETCH_LINES],
    data: [u32; DATA_LINES],
    unwritten: [[u8; 16]; DATA_LINES],
    posted: Vec<(u32, [u8; 16])>,
}

impl Bench {
    fn new() -> Self {
        let mut map = vec![NO_READ | NO_WRITE; PAGES];
        for page in 0..RAM as u32 >> 12 {
            map[0x80000 + page as usize] = page << 12;
        }
        Self {
            deferred: usize::MAX,
            written: vec![0; 1],
            map: map.try_into().unwrap(),
            fetched: [0; FETCH_LINES],
            data: [0; DATA_LINES],
            unwritten: [[0; 16]; DATA_LINES],
            posted: [0; POSTED],
            posted_old: [[0; 16]; POSTED],
            posts: 0,
            rsp_runs: false,
            cached: true,
            #[cfg(feature = "compiled-cpu")]
            compiled: None,
            #[cfg(feature = "compiled-cpu")]
            hits: pinch64_native::cpu::Hits::new(RAM),
            #[cfg(feature = "compiled-cpu")]
            hits_posted: burst::Posted::Any,
            #[cfg(feature = "compiled-cpu")]
            keeps_hits: false,
        }
    }

    /// Compile code at these addresses, and run it from the next burst on
    /// wherever RDRAM holds it. Does nothing without the feature.
    fn compile(&mut self, code: &[(u32, &[u32])]) {
        #[cfg(feature = "compiled-cpu")]
        {
            let compiled = self.compiled.get_or_insert_with(|| {
                compiled::Compiled::new(crate::CpuCompilation::Check, RAM).expect("it is on")
            });
            for &(start, words) in code {
                compiled.0.compile(&mut compiled.1, start, words);
            }
        }
        #[cfg(not(feature = "compiled-cpu"))]
        let _ = code;
    }

    /// Take over the compiled code of another.
    #[cfg_attr(not(feature = "compiled-cpu"), expect(unused_variables))]
    fn take_compiled(&mut self, other: &mut Self) {
        #[cfg(feature = "compiled-cpu")]
        {
            self.compiled = other.compiled.take();
        }
    }

    /// Everything but a burst's own stores may have changed RDRAM. Returns how
    /// many instructions compiled code has completed.
    #[cfg_attr(not(feature = "compiled-cpu"), expect(unused_variables))]
    fn load(&mut self, ram: &[u8]) -> u64 {
        #[cfg(feature = "compiled-cpu")]
        if let Some((compiled, code)) = self.compiled.as_deref_mut() {
            compiled.begin(code, ram, &mut [u64::MAX], &[(0, 0)]);
            return compiled.stats.instructions;
        }
        0
    }

    fn caches(&self) -> Caches {
        let posted = self.posted.iter().copied().zip(self.posted_old);
        Caches {
            lines: self.fetched,
            data: self.data,
            unwritten: self.unwritten,
            posted: posted.take(self.posts as usize).collect(),
        }
    }

    /// Returns the instructions run and the time left after them.
    fn burst(&mut self, probe: &mut Probe, left: i64) -> (End, i64, i64) {
        // A test may have changed the map or the records since the last one.
        #[cfg(feature = "compiled-cpu")]
        if !std::mem::take(&mut self.keeps_hits) {
            self.hits = pinch64_native::cpu::Hits::new(probe.ram.len());
        }
        let (fast_fp, other_mode) = (has_fast_fp(probe.fcsr), burst::has_other_mode(probe.fcsr));
        let mut burst = Burst {
            gpr: &mut probe.gpr,
            fpr: &mut probe.fpr,
            hi: &mut probe.hi,
            lo: &mut probe.lo,
            fcsr: &mut probe.fcsr,
            ram: &mut probe.ram,
            hidden: &mut probe.hidden,
            written: &mut self.written,
            map: &mut self.map,
            fill: &mut |_| NO_READ | NO_WRITE,
            clear: &|physical, bytes, _| {
                let end = physical as usize + bytes;
                !(physical as usize..end).contains(&self.deferred)
            },
            status: probe.status,
            write_latch: probe.write_latch,
            epc: probe.epc,
            returned: false,
            returns_above: i64::MIN,
            interrupt_mask: 0,
            cause: PENDING,
            pc: probe.pc,
            slot: probe.slot,
            left,
            count: &|_| panic!("Count isn't in these programs"),
            fetched: &mut self.fetched,
            data: &mut self.data,
            unwritten: &mut self.unwritten,
            posted: &mut self.posted,
            posted_old: &mut self.posted_old,
            posts: &mut self.posts,
            rsp_runs: self.rsp_runs,
            rsp_can_signal: false,
            rsp_is_current: false,
            cached_segment: if self.cached { 4 } else { 8 },
            fills: 0,
            data_fills: 0,
            stalls: 0,
            cop1: probe.status & CU1 != 0,
            fast_fp,
            other_mode,
            computed: None,
            stepped_banks: 0,
            breaks_round: false,
            full_fpr: probe.status & FR != 0,
            publish: None,
            turn: None,
            rounds: Rounds::new(left),
            #[cfg(feature = "compiled-cpu")]
            compiled: burst::Use::new(
                self.compiled
                    .as_deref_mut()
                    .map(|(compiled, code)| (compiled, &*code)),
                &mut self.hits,
                &mut self.hits_posted,
            ),
        };
        let end = burst.run();
        let fills = (burst.fills + burst.data_fills).cast_signed();
        let waited = FILL * fills + burst.stalls.cast_signed();
        let count = left - burst.left - waited;
        let left = burst.left;
        (probe.pc, probe.slot) = (burst.pc, burst.slot);
        (probe.status, probe.write_latch) = (burst.status, burst.write_latch);
        probe.epc = burst.epc;
        (end, count, left)
    }
}

fn start(rng: &mut Rng, ram: &[u8], entry: u32) -> Probe {
    let mut gpr = std::array::from_fn(|_| rng.value());
    gpr[0] = 0;
    for (index, base) in gpr[1..=4].iter_mut().enumerate() {
        *base = (DATA + 0x400 * index as u32) as i32 as u64;
    }
    gpr[OWN_CODE as usize] = entry as i32 as u64;
    // Mostly the ordinary mode, sometimes paired registers or no COP1.
    let status = rng.pick(&[CU1 | FR, CU1 | FR, CU1 | FR, CU1, CU1, FR])
        | rng.pick(&[0, IE, PENDING, 0xfe00 | IE]);
    gpr[FOR_STATUS as usize] = rng.next() << 32 | u64::from(status);
    Probe {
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
        status,
        write_latch: rng.next(),
        epc: rng.next(),
        pc: entry as i32 as u64,
        slot: None,
        ram: ram.to_vec(),
        hidden: ram[..RAM / 2].iter().map(|byte| byte & 3).collect(),
    }
}

/// Compare one program run in bursts of random length with the exact step,
/// and the time it takes with [`check_time`].
/// Returns whether it ran to its end without an exception.
fn compare(bench: &mut Bench, rng: &mut Rng, first: &Probe, words: &[u32]) -> bool {
    bench.load(&first.ram);
    let mut fast = first.clone();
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
    bench.cached = rng.below(4) != 0;
    bench.rsp_runs = rng.below(4) != 0;
    // Sometimes little room is left.
    bench.posts = rng.pick(&[0, 0, POSTED as u32 - 2]);
    let before = bench.caches();
    let mut bursts = Vec::new();
    let finished = loop {
        let longest = rng.pick(&[40, 400]);
        let left = 1 + i64::from(rng.below(longest));
        let (exit, count, after) = bench.burst(&mut fast, left);
        retired += count as u64;
        bursts.push(Record {
            before: left,
            after,
            count,
            exit,
        });
        match exit {
            End::Idle => break true,
            End::Time => {}
            End::Publish { .. } => unreachable!("nothing is deferred"),
            End::Step => {
                // The RSP catches up first.
                bench.posts = 0;
                let report = fast.run_exact(1);
                if report.exit != ExecutionExit::BudgetExhausted {
                    break false;
                }
                retired += report.retired;
                if fast.status & (IE | EXL | PENDING) == IE | PENDING {
                    let report = fast.run_exact(1);
                    assert_eq!(report.exit, ExecutionExit::InterruptDelivered);
                    break false;
                }
            }
        }
        assert!(retired < 200, "the program ends");
    };
    let mut expected = first.clone();
    let entry = first.pc as usize & 0x1fff_ffff;
    write(&mut expected.ram, entry as u32, &without_cache(words));
    // An exception ends both runs at the same instruction.
    expected.run_exact(retired + u64::from(!finished));
    write(&mut expected.ram, entry as u32, words);
    for probe in [&mut fast, &mut expected] {
        probe.fcsr &= !INEXACT;
    }
    if fast != expected {
        let differs = fast
            .ram
            .iter()
            .zip(&expected.ram)
            .position(|(left, right)| left != right);
        let same_hidden = fast.hidden == expected.hidden;
        for probe in [&mut fast, &mut expected] {
            probe.ram.clear();
            probe.hidden.clear();
        }
        panic!(
            "RAM differs at {differs:x?}, hidden bits same {same_hidden}, after {retired}\n{words:08x?}\n{first:x?}\n{fast:x?}\n{expected:x?}",
            first = Probe {
                ram: Vec::new(),
                hidden: Vec::new(),
                ..first.clone()
            }
        );
    }
    check_time(bench, first, words, before, &bursts);
    finished
}

struct Record {
    before: i64,
    after: i64,
    count: i64,
    exit: End,
}

/// The bare CPU refuses CACHE, which here changes no register and no
/// memory, so it runs a NOP there.
fn without_cache(words: &[u32]) -> Vec<u32> {
    let cache = |word: u32| word >> 26 == 0x2f;
    words
        .iter()
        .map(|&word| if cache(word) { 0 } else { word })
        .collect()
}

/// The CACHE operation, if any, and address of a load, store or CACHE.
fn address(word: u32, probe: &Probe) -> Option<(Option<u32>, u32)> {
    let (op, base, rt) = (word >> 26, word >> 21 & 31, word >> 16 & 31);
    let address = (probe.gpr[base as usize] as u32).wrapping_add(word as i16 as u32) & 0x1fff_ffff;
    // LB to SWR but for the two reserved ones, LWC1, LDC1, LD, SWC1, SDC1, SD.
    let accesses =
        (0x20..=0x2f).contains(&op) || [0x31, 0x35, 0x37, 0x39, 0x3d, 0x3f].contains(&op);
    (accesses || matches!(op, 0x1a | 0x1b)).then(|| ((op == 0x2f).then_some(rt), address))
}

/// Clocks beyond the first of an integer or floating-point operation, from
/// NEC tables 3-12 and 7-14 and the core's measured short cases.
fn operation_wait(word: u32, probe: &Probe) -> i64 {
    if word >> 21 == MTC0_STATUS >> 21 {
        return 1;
    }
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
    let source = probe.fpr[if probe.status & FR != 0 { fs } else { fs & !1 }];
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

/// Follow the program one instruction at a time through the exact step and
/// two written-out direct-mapped caches of 512 lines, of 32 bytes for code and
/// 16 for data. Each burst must end where, and with the time and lines that,
/// this gives. A data line keeps what RDRAM held before its first store until
/// it is written back or loses its place.
fn check_time(bench: &Bench, first: &Probe, words: &[u32], before: Caches, bursts: &[Record]) {
    let Caches {
        mut lines,
        mut data,
        unwritten,
        mut posted,
    } = before;
    let mut kept: [Option<[u8; 16]>; DATA_LINES] = std::array::from_fn(|index| {
        let held = data[index] & UNWRITTEN != 0;
        data[index] &= !UNWRITTEN;
        held.then_some(unwritten[index])
    });
    let mut probe = first.clone();
    write(&mut probe.ram, first.pc as u32, &without_cache(words));
    for burst in bursts {
        let mut left = burst.before;
        let mut computed = None;
        for index in 0..burst.count {
            // Time can run out before a slot only if it starts the burst.
            assert!(left > 0 || index > 0 && probe.slot.is_some());
            let at = (probe.pc - first.pc) as usize / 4;
            let word = words[at];
            left -= operation_wait(word, &probe);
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
                    let kept = &mut kept[line as usize % 512];
                    let hit = *held & !CHANGED == line + 1;
                    let stores = word >> 26 >= 0x28 && !matches!(word >> 26, 0x31 | 0x35 | 0x37);
                    let start = line as usize * 16;
                    let ram = probe.ram[start..start + 16].try_into().unwrap();
                    if stores && !bench.cached {
                        let old = kept.take_if(|_| hit).unwrap_or(ram);
                        if bench.rsp_runs && posted.last().is_none_or(|last| last.0 != line) {
                            posted.push((line, old));
                        }
                        assert!(posted.len() <= POSTED, "a full list refuses a store");
                    }
                    if !hit {
                        if let Some(old) = kept.take()
                            && bench.rsp_runs
                        {
                            posted.push(((*held & !CHANGED) - 1, old));
                            if posted.len() > POSTED {
                                posted.clear();
                            }
                        }
                        *held = line + 1;
                        left -= FILL;
                    }
                    if stores {
                        *held |= CHANGED;
                        if bench.cached {
                            kept.get_or_insert(ram);
                        }
                    }
                }
                Some((Some(operation), at)) => {
                    let code = &mut lines[at as usize / 32 % 512];
                    let data = &mut data[at as usize / 16 % 512];
                    let changed = *data & CHANGED != 0;
                    let hit = *data & !CHANGED == at / 16 + 1;
                    if matches!(operation, 0x01 | 0x09)
                        || matches!(operation, 0x11 | 0x15 | 0x19) && hit
                        || operation == 0x0d && !hit
                    {
                        if let Some(old) = kept[at as usize / 16 % 512].take()
                            && bench.rsp_runs
                        {
                            posted.push(((*data & !CHANGED) - 1, old));
                        }
                        assert!(posted.len() <= POSTED, "a full list refuses CACHE");
                    }
                    let place = match (*data & !CHANGED, hit) {
                        (0, _) => 0,
                        (_, true) => 1,
                        (_, false) => 2,
                    } + 2 * usize::from(changed);
                    let own = *code == at / 32 + 1;
                    let clocks = (cache_times::DATA.iter())
                        .find(|(listed, _)| *listed == operation)
                        .map(|(_, clocks)| clocks[place])
                        .or_else(|| {
                            (cache_times::CODE.iter())
                                .find(|(listed, _)| *listed == operation)
                                .map(|(_, clocks)| clocks[usize::from(own)])
                        });
                    left -= i64::from(clocks.expect("an operation of a burst"));
                    match operation {
                        // Index Invalidate and Index Store Tag.
                        0x00 | 0x08 => *code = 0,
                        0x01 | 0x09 => *data = 0,
                        // Hit Invalidate, for data also with Writeback.
                        0x10 if own => *code = 0,
                        0x11 | 0x15 if hit => *data = 0,
                        0x19 if hit => *data &= !CHANGED,
                        // Create Dirty Exclusive.
                        0x0d => *data = (at / 16 + 1) | CHANGED,
                        _ => {}
                    }
                }
            }
            let line = (probe.pc as u32 & 0x1fff_ffff) / 32;
            // An exact step's words record nothing: moves of Status, MTC0 to
            // EPC, CTC1 to FCSR, and COP1 operations but MOV in another rounding mode than
            // nearest. Those wait for the result of one just before.
            let operates = word >> 25 == 0x23 && word & 63 != 6 && probe.fcsr & 3 != 0;
            if operates
                && computed.is_some_and(|fd| [word >> 11 & 31, word >> 16 & 31].contains(&fd))
            {
                left -= 1;
            }
            computed = (operates && word & 0x30 != 0x30).then_some(word >> 6 & 31);
            let stepped = operates
                || matches!(
                    word & 0xffe0_ffff,
                    MFC0_STATUS | MTC0_STATUS | MTC0_EPC | CTC1_FCSR
                );
            if !stepped && lines[line as usize % 512] != line + 1 {
                lines[line as usize % 512] = line + 1;
                left -= FILL;
            }
            left -= 1;
            probe.run_exact(1);
        }
        assert_eq!(left, burst.after);
        match burst.exit {
            End::Time => assert!(left <= 0),
            End::Step => {
                posted.clear();
                probe.run_exact(1);
            }
            _ => {}
        }
    }
    assert_eq!(lines, bench.fetched);
    assert!(posted == bench.caches().posted);
    for (index, kept) in kept.iter().enumerate() {
        let held = bench.data[index];
        assert_eq!(held & !UNWRITTEN, data[index]);
        assert_eq!(
            (held & UNWRITTEN != 0).then_some(bench.unwritten[index]),
            *kept
        );
    }
}

fn against_the_exact_step(floats: bool, programs: u32, runs: u32) {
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
    let code: Vec<_> = entries
        .iter()
        .map(|(at, words)| (*at, words.as_slice()))
        .collect();
    let mut compiled = Bench::new();
    compiled.compile(&code);
    let mut ran = Vec::new();
    for mut bench in [Bench::new(), compiled] {
        let mut finished = 0;
        for _ in 0..runs {
            for &(at, words) in &code {
                let first = start(&mut rng, &ram, at);
                finished += u32::from(compare(&mut bench, &mut rng, &first, words));
            }
        }
        assert!(
            finished > programs * runs / 4,
            "most programs reach their end"
        );
        ran.push(bench.load(&ram));
    }
    // The interpreter runs the rest, up to the next branch or jump.
    let least = u64::from(4 * programs * runs);
    assert!(ran[1] > least || !cfg!(feature = "compiled-cpu"), "{ran:?}");
}

#[test]
fn integer_code_matches_the_exact_step() {
    against_the_exact_step(false, 400, 10);
}

#[test]
fn floating_point_matches_the_exact_step() {
    against_the_exact_step(true, 400, 10);
}

#[test]
fn conversions_in_another_rounding_mode_stay_in_the_burst() {
    // CTC1, CVT.W.S and CFC1, the same with CVT.W.D, and CTC1 of nearest.
    let words = [
        CTC1_FCSR | 5 << 16,
        0x4600_0024 | 16 << 6,
        0x4440_f800 | 6 << 16,
        CTC1_FCSR | 5 << 16,
        0x4620_0024 | 1 << 11 | 17 << 6,
        0x4440_f800 | 7 << 16,
        CTC1_FCSR,
        2 << 26 | ((CODE + 28) >> 2) & 0x03ff_ffff,
        0,
    ];
    let values = [
        0.0,
        1.0,
        1.5,
        2.5,
        -0.25,
        -1.5,
        -7.0,
        8_388_607.5,
        -2_147_483_648.0,
    ];
    for mode in 0..4 {
        for value in values {
            let mut first = blank(CODE);
            write(&mut first.ram, CODE, &words);
            first.gpr[5] = mode;
            first.fpr[0] = u64::from((value as f32).to_bits());
            first.fpr[1] = f64::to_bits(value);
            let mut fast = first.clone();
            let (end, count, _) = Bench::new().burst(&mut fast, 1000);
            // Mode 0 is the ordinary one, which leaves out Inexact.
            assert_eq!((end, count), (End::Idle, 7), "mode {mode}, {value}");
            let mut exact = first;
            exact.run_exact(7);
            if mode == 0 {
                for fcsr in &mut exact.gpr[6..=7] {
                    *fcsr &= !u64::from(INEXACT);
                }
            }
            assert!(fast == exact, "mode {mode}, {value}");
        }
    }
}

/// Every operation in every other mode leaves the same registers and the same
/// FCSR, with Inexact, as the exact step. Only MOV and arithmetic on doubles
/// are left out, and operands or results beyond the normal numbers.
#[test]
fn another_rounding_mode_gives_exact_results_and_flags() {
    let mut rng = Rng(64);
    let (single, double) = (16, 17);
    let mut kinds = vec![(single, 0x20 + 1), (double, 0x20)];
    kinds.extend([0, 1, 2, 3, 4].map(|function| (single, function)));
    kinds.extend([(20, 0x20), (20, 0x21), (21, 0x20), (21, 0x21)]);
    for format in [single, double] {
        kinds.extend([5, 7, 0x24, 0x25, 0x3c, 0x32, 0x3e].map(|function| (format, function)));
        kinds.extend((8..16).map(|function| (format, function)));
    }
    let ends: [f32; 8] = [
        0.0,
        -0.0,
        f32::MIN_POSITIVE,
        f32::MAX,
        -f32::MAX,
        1.0,
        -1.0,
        16_777_216.0,
    ];
    let mut compiled = Bench::new();
    let starts = |index: usize| CODE + 64 * index as u32;
    let programs: Vec<[u32; 4]> = (kinds.iter().enumerate())
        .map(|(index, &(format, function))| {
            let ft = if matches!(function, 0..=3 | 0x30..) {
                1
            } else {
                0
            };
            let fd = if function >= 0x30 { 0 } else { 2 };
            [
                0,
                0x11 << 26 | format << 21 | ft << 16 | 3 << 11 | fd << 6 | function,
                2 << 26 | (starts(index) + 8) >> 2 & 0x03ff_ffff,
                0,
            ]
        })
        .collect();
    let code: Vec<_> = (programs.iter().enumerate())
        .map(|(index, words)| (starts(index), words.as_slice()))
        .collect();
    compiled.compile(&code);
    let mut ram = vec![0; RAM];
    for &(at, words) in &code {
        write(&mut ram, at, words);
    }
    for mut bench in [Bench::new(), compiled] {
        for line in (CODE & 0x1fff_ffff) / 32..(starts(kinds.len()) & 0x1fff_ffff) / 32 {
            bench.fetched[line as usize % FETCH_LINES] = line + 1;
        }
        bench.load(&ram);
        for (index, &(format, function)) in kinds.iter().enumerate() {
            let (mut ran, mut inexact) = (0, 0);
            for _ in 0..1500 {
                let mut operand = || match format {
                    16 if rng.below(8) == 0 => rng.pick(&ends).to_bits().into(),
                    16 => rng.float(false) & 0xffff_ffff,
                    // At a single, halfway between two or anywhere.
                    17 => {
                        let single = f64::from(f32::from_bits(rng.float(false) as u32)).to_bits();
                        let low = rng.next() & 0xffff_ffff;
                        single ^ rng.pick(&[0, 1 << 28, 1 << 28 | 1, low])
                    }
                    _ => (rng.next().cast_signed() >> (8 + rng.below(56) * rng.below(2)))
                        .cast_unsigned(),
                };
                let (a, mut b) = (operand(), operand());
                if format == 16 && rng.below(4) == 0 {
                    // Far apart, equal and opposite.
                    b = rng.pick(&[a, a ^ 1 << 31, b ^ 0x1000_0000]);
                }
                let mut first = blank(starts(index));
                first.ram.copy_from_slice(&ram);
                (first.fpr[3], first.fpr[1]) = (a, b);
                // Any flags, causes and condition from before.
                first.fcsr = rng.next() as u32 & 0x0183_f07c | (1 + rng.below(3));
                let mut fast = first.clone();
                let (end, count, _) = bench.burst(&mut fast, 1000);
                if end == End::Step {
                    assert_eq!(count, 1);
                    continue;
                }
                assert_eq!((end, count), (End::Idle, 2));
                let mut exact = first;
                exact.run_exact(2);
                assert!(
                    fast == exact,
                    "{format} {function:x} of {a:x} and {b:x}: {:x} {:x}, not {:x} {:x}",
                    fast.fpr[2],
                    fast.fcsr,
                    exact.fpr[2],
                    exact.fcsr
                );
                ran += 1;
                inexact += exact.fcsr >> 12 & 1;
            }
            assert!(ran > 400, "{format} {function:x} ran {ran} times");
            let rounds = !matches!(function, 5 | 7 | 0x30..) && (format, function) != (16, 0x21);
            let whole = (format, function) == (20, 0x21);
            assert!(
                !rounds || whole || inexact > 100,
                "{format} {function:x}: {inexact}"
            );
        }
    }
}

/// A machine on the fast engine, within a slice, that is about to run `word`
/// from RDRAM with `status` in Status and in T0.
fn at_a_word(word: u32, status: u32) -> Machine {
    let mut machine = Machine::with_ram(VirtualAddress(CODE as i32 as u64), 0);
    let mut ram = vec![0; RAM];
    write(&mut ram, CODE, &[word]);
    machine.ram = ram.into_boxed_slice();
    let hidden = vec![0; RAM / 2].into_boxed_slice();
    machine.hidden_rdram = Some(crate::hidden_rdram::HiddenRdram::new(hidden));
    machine.cpu_stall = Some(crate::cpu_stall::CpuStall {
        cop1_result: Some(3),
        ..Default::default()
    });
    machine.cop0 = Some(Cop0 {
        status,
        cause: PENDING,
        ..Cop0::default()
    });
    // The RSP asks for an interrupt too, which Cause does not hold.
    let mut mi = crate::mi::MipsInterface::default();
    assert!(mi.write_word(PhysicalAddress(0x0430_000c), 2));
    machine.mi = Some(mi);
    let mut rsp = crate::rsp::Rsp::default();
    assert!(rsp.write_reg(crate::rsp::Rsp::SP_STATUS, 0x10));
    machine.rsp = Some(rsp);
    // The video output opened a row in the bank of the code.
    let mut ri = crate::ri::RdramInterface::default();
    ri.video_read(0);
    machine.ri = Some(ri);
    machine.fast = Some(Box::new(FastState::new(machine.cpu.time)));
    machine.fast_state().slice_end = SLICE;
    machine
}

#[test]
fn mask_store_cannot_hide_a_syncfull_already_due_in_this_slice() {
    let request = RunRequest {
        stop_at: None,
        instruction_budget: 1,
        event_at: None,
    };
    for (word, mi_store) in [(i(0x2b, 8, 9, 12), true), (MTC0_STATUS, false)] {
        for tick in [120, 121, 200] {
            // Close the MI or CPU gate with IP2 enabled and no known DP edge.
            let mut machine = at_a_word(word, IE | 1 << 10);
            machine.cpu.gpr[8] = 0xffff_ffff_a430_0000;
            machine.cpu.gpr[9] = 0x400;
            let mut mi = crate::mi::MipsInterface::default();
            assert!(mi.write_word(PhysicalAddress(0x0430_000c), 0x800));
            machine.mi = Some(mi);
            machine.dp = Some(Default::default());
            machine.ram[..8].copy_from_slice(&0x2900_0000_0000_0000_u64.to_be_bytes());
            // RSP writes END at tick 1. The one SyncFull takes 4 + 116 ticks.
            let mut rsp = crate::rsp::Rsp::default();
            rsp.enable_cpu_clock();
            let words = [i(ADDIU, 0, 5, 8), 0x4085_4800, 0x0000_000d];
            for (at, word) in (0x0400_1000..).step_by(4).zip(words) {
                assert!(rsp.write_local_word(PhysicalAddress(at), word));
            }
            assert!(rsp.write_reg(crate::rsp::Rsp::SP_STATUS, 5));
            machine.rsp = Some(rsp);
            machine.cpu.time = crate::GuestTime::from_ticks(tick);
            let (exit, retired) = machine.run_fast(&request, 0);
            let mask = machine
                .mi
                .as_ref()
                .unwrap()
                .read_word(PhysicalAddress(0x0430_000c), 0);
            if tick < 121 {
                assert_eq!(mask, Some(if mi_store { 0 } else { 0x20 }));
                assert_eq!(retired, 1);
                assert!(
                    !machine
                        .cop0
                        .as_ref()
                        .unwrap()
                        .interrupt_ready(machine.rcp_interrupt_requested())
                );
                if mi_store {
                    assert!(!machine.rcp_interrupt_requested());
                }
            } else {
                assert_eq!(exit, Some(ExecutionExit::InterruptDelivered));
                assert_eq!(mask, Some(0x20));
                assert_eq!(retired, 0);
                assert!(machine.rcp_interrupt_requested());
            }
        }
    }
}

/// Running these rounds would take hours.
#[test]
fn a_thread_that_yields_to_itself_passes_its_rounds() {
    let status = CU1 | FR | EXL;
    let mut machine = at_a_word(0, status);
    machine.cop0.as_mut().unwrap().cause = 0;
    machine.engine = Engine::Fast;
    let round = [
        MTC0_STATUS | 8 << 16,
        0x4089_7000, // mtc0 t1, epc
        i(0x2b, 12, 9, 0),
        i(0x23, 11, 13, 12),
        i(0x2b, 11, 10, 12),
        0x4200_0018,
    ];
    write(&mut machine.ram, CODE, &round);
    machine.cpu.gpr[8] = status.into();
    machine.cpu.gpr[9] = CODE as i32 as u64;
    machine.cpu.gpr[10] = 0x555;
    machine.cpu.gpr[11] = 0xffff_ffff_a430_0000;
    machine.cpu.gpr[12] = DATA as i32 as u64;
    let request = RunRequest {
        stop_at: None,
        instruction_budget: 1 << 40,
        event_at: None,
    };
    let (exit, retired) = machine.run_fast(&request, 0);
    assert_eq!(exit, Some(ExecutionExit::BudgetExhausted));
    assert_eq!(retired, 1 << 40);
    // The host still learns which page the rounds wrote.
    let (_, written) = machine.hidden_rdram.as_mut().unwrap().values_and_pages();
    assert_eq!(written[0], 1 << (DATA as usize % RAM / 4096));
}

/// A burst runs moves of Status as the exact step does.
#[test]
fn moves_of_status_in_a_burst_leave_what_the_exact_step_leaves() {
    let request = RunRequest {
        stop_at: None,
        instruction_budget: 1,
        event_at: None,
    };
    let mode = CU1 | FR;
    let cases = [
        // Status before and after, and whether a burst can do that.
        (mode, mode, true),
        (mode, mode | IE, true),
        (mode | IE | 0xfa00, mode, true),
        // CU3, so that MFC0 extends a sign.
        (mode | 1 << 31, mode | 1 << 31 | IE, true),
        (mode | PENDING, mode | 0xff00, true),
        (mode | EXL | IE, mode | EXL | IE | PENDING, true),
        // It lets an interrupt in.
        (mode | PENDING, mode | PENDING | IE, false),
        (mode | IE, mode | PENDING | IE, false),
        (mode, mode | 1 << 10 | IE, false),
        // A thread is about to return with the exception level set.
        (mode, mode | EXL, true),
        (mode | IE | PENDING & 0x7f00, mode | EXL | IE, true),
        (mode | EXL, mode, true),
        (mode | EXL | IE, mode | PENDING | IE, false),
        // User mode below the exception level.
        (mode | EXL | 0x10, mode | 0x10, false),
        // It changes more than interrupts.
        (mode | IE, CU1 | IE, false),
        (mode, mode | 0x80, false),
    ];
    for word in [MFC0_STATUS | 8 << 16, MFC0_STATUS, MTC0_STATUS | 8 << 16] {
        for (before, after, possible) in cases {
            let machine = || {
                let mut machine = at_a_word(word, before);
                machine.cpu.gpr[8] = 0x1234_5678 << 32 | u64::from(after);
                machine
            };
            let name = format!("{word:08x} from {before:08x} to {after:08x}");
            let mut burst = machine();
            let progress = burst.burst_fast(&request, 0);
            if word & MTC0_STATUS == MTC0_STATUS && !possible {
                assert!(
                    matches!(progress, Progress::Step { local: true, .. }),
                    "{name}"
                );
                assert_eq!(burst.state_digest(), machine().state_digest(), "{name}");
                continue;
            }
            assert!(matches!(progress, Progress::Used(1)), "{name}");
            let mut step = machine();
            assert!(step.step::<false, false>(None).is_ok(), "{name}");
            step.pay_fast_stall();
            assert_eq!(burst.state_digest(), step.state_digest(), "{name}");
        }
    }
    let [mut burst, mut step] = [(); 2].map(|()| {
        let mut machine = at_a_word(MTC0_EPC | 8 << 16, mode);
        machine.cpu.gpr[8] = 0x1234_5678_8765_4321;
        machine
    });
    assert!(matches!(burst.burst_fast(&request, 0), Progress::Used(1)));
    assert!(step.step::<false, false>(None).is_ok());
    step.pay_fast_stall();
    assert_eq!(burst.state_digest(), step.state_digest());
    // A burst that ends before such a word leaves it to the next one.
    burst.cpu.pc = VirtualAddress(CODE as i32 as u64);
    assert!(!burst.needs_step());
    // DMFC0 and DMTC0 of Status, and the word moves of Cause.
    for word in [0x4028_6000, 0x40a8_6000, 0x4008_6800, 0x4088_6800] {
        let mut machine = at_a_word(word, mode);
        machine.cpu.gpr[8] = mode.into();
        let before = machine.state_digest();
        let progress = machine.burst_fast(&request, 0);
        assert!(matches!(progress, Progress::Step { .. }), "{word:08x}");
        assert_eq!(machine.state_digest(), before, "{word:08x}");
    }
}

/// A burst returns to a thread as the exact step does, unless that lets an
/// interrupt in or is when rounds of a waiting thread are looked for.
#[test]
fn a_burst_returns_to_a_thread_as_the_exact_step_does() {
    let other = CODE + 0x1008;
    let words = [
        i(0x23, 11, 13, 12), // lw t5, MI_INTR_MASK
        i(ADDIU, 13, 14, 1),
        MTC0_EPC | 8 << 16,
        Cop0::ERET,
    ];
    let machine = |status: u32| {
        let mut m = at_a_word(0, status);
        write(&mut m.ram, CODE, &words);
        // It reads the LLbit, which ERET clears: SC r0, 0(t4).
        write(&mut m.ram, other, &[i(ADDIU, 13, 15, 2), i(0x38, 12, 0, 0)]);
        // No line is filled, so that the exact steps take the same time.
        for line in [CODE, other].map(|at| (at & 0x1fff_ffff) >> 5) {
            m.fast_state().fetched[line as usize % FETCH_LINES] = line + 1;
        }
        m.cpu.gpr[8] = other as i32 as u64;
        m.cpu.gpr[11] = 0xffff_ffff_a430_0000;
        m.cpu.gpr[12] = DATA as i32 as u64;
        m.cop0.as_mut().unwrap().ll_bit = true;
        m.cpu_stall.as_mut().unwrap().cop1_result = None;
        m.yields.due = SLICE;
        m
    };
    let request = |instruction_budget| RunRequest {
        stop_at: None,
        instruction_budget,
        event_at: None,
    };
    let mode = CU1 | FR | EXL;
    for status in [mode, mode | IE, mode & !EXL] {
        let mut step = machine(status);
        for _ in 0..5 {
            assert!(step.step::<false, false>(None).is_ok());
            step.pay_fast_stall();
        }
        assert_eq!(step.cpu.pc.0, other as i32 as u64 + 4);
        assert_eq!(step.cpu.gpr[13..16], [1, 2, 3]);
        assert!(!step.cop0.as_ref().unwrap().ll_bit);
        // The budget counts ticks: five words, a read and two moves of COP0.
        let mut burst = machine(status);
        let progress = burst.burst_fast(&request(18), 0);
        assert!(matches!(progress, Progress::Used(5)), "{status:x}");
        assert_eq!(burst.state_digest(), step.state_digest(), "{status:x}");
    }
    // Rounds are looked for from a time on, here the ERET's own. A tick later
    // is too late to keep it from running.
    let mut m = machine(mode);
    m.yields.due = 16;
    assert!(matches!(m.burst_fast(&request(18), 0), Progress::Used(5)));
    for (status, due) in [(mode | IE | PENDING, SLICE), (mode, 0), (mode, 15)] {
        let mut m = machine(status);
        m.yields.due = due;
        let progress = m.burst_fast(&request(18), 0);
        assert!(matches!(progress, Progress::Stopped(3)), "{status:x}");
        let before = m.state_digest();
        let progress = m.burst_fast(&request(18), 3);
        let to_step = matches!(
            progress,
            Progress::Step {
                local: true,
                returns: true
            }
        );
        assert!(to_step, "{status:x}");
        assert_eq!(m.state_digest(), before, "{status:x}");
    }
    // Alone, ERET closes the row in the bank of the code as a step does.
    let [mut burst, mut step] = [(); 2].map(|()| {
        let mut m = at_a_word(Cop0::ERET, mode);
        m.cop0.as_mut().unwrap().epc = VirtualAddress(other as i32 as u64);
        m.yields.due = SLICE;
        m
    });
    assert!(matches!(
        burst.burst_fast(&request(1), 0),
        Progress::Used(1)
    ));
    assert!(step.step::<false, false>(None).is_ok());
    step.pay_fast_stall();
    assert_eq!(burst.state_digest(), step.state_digest());
    // Only the exact step loads the mask in a delay slot.
    let mut m = machine(mode);
    write(&mut m.ram, CODE, &[i(4, 0, 0, 2), words[0]]);
    assert!(matches!(m.burst_fast(&request(18), 0), Progress::Used(1)));
    assert!(matches!(
        m.burst_fast(&request(18), 1),
        Progress::Step { local: true, .. }
    ));
}

/// The second round leaves the same registers, but its ERET leads elsewhere.
#[test]
fn a_round_that_returns_by_epc_is_not_told_to_repeat() {
    let mode = CU1 | FR;
    let mut m = at_a_word(0, mode);
    // States are kept only after some time.
    let round = CODE + 0x300;
    let words = [
        MTC0_STATUS | 8 << 16,
        Cop0::ERET,
        MTC0_EPC | 9 << 16, // where the first ERET leads
        i(4, 0, 0, -4i32 as u32),
        0,
        i(ADDIU, 0, 15, 1), // where the second one does
        i(4, 0, 0, -1i32 as u32),
        0,
    ];
    write(&mut m.ram, round, &words);
    write(&mut m.ram, round - 8, &[i(4, 0, 0, 1), 0]);
    for line in (CODE & 0x1fff_ffff) / 32..=(round & 0x1fff_ffff) / 32 {
        m.fast_state().fetched[line as usize % FETCH_LINES] = line + 1;
    }
    m.cpu.gpr[8] = (mode | EXL).into();
    m.cpu.gpr[9] = (round + 20) as i32 as u64;
    m.cop0.as_mut().unwrap().epc = VirtualAddress((round + 8) as i32 as u64);
    m.yields.due = SLICE;
    let request = RunRequest {
        stop_at: None,
        instruction_budget: 1000,
        event_at: None,
    };
    m.burst_fast(&request, 0);
    assert_eq!(m.cpu.gpr[15], 1);
}

/// A burst reads Count at the time at which the exact step would, and doesn't
/// take rounds that wait for it to repeat.
#[test]
fn a_burst_reads_count_as_the_exact_step_does() {
    let read = |register: u32| MFC0_COUNT | register << 16;
    // A line fill, a wait for a load and a division pass between the reads.
    let mut mixed = vec![read(8), read(0), i(0x23, 1, 9, 0), i(ADDIU, 9, 9, 1)];
    mixed.extend([read(10), r(0x1b, 4, 5, 0, 0), read(11), 0, read(12)]);
    mixed.extend([i(4, 0, 0, 1), 0, read(13), read(14), i(14, 0, 15, 7)]);
    // Each round leaves the same registers until Count is past r4.
    let waits = [
        read(8),
        r(0x2b, 8, 4, 9, 0),
        i(ADDIU, 0, 8, 0),
        i(5, 9, 0, -4i32 as u32),
        0,
        read(10),
    ];
    // Only the exact step reads Count in a delay slot.
    let slot = [i(4, 0, 0, 2), read(8), 0, read(10)];
    for (words, steps) in [(&mixed[..], 0), (&waits, 0), (&slot, 1)] {
        for (now, origin, offset, held) in [
            (0, 0, 0, true),
            (1, 0, 0, true),
            (1000, 0, 0x7fff_fffe, true),
            (1001, 0, 0xffff_ff00, false),
            (1000, 1002, 50, false),
        ] {
            let machine = || {
                let mut m = at_a_word(0, CU1 | FR | IE);
                write(&mut m.ram, CODE, words);
                m.engine = Engine::Fast;
                m.cpu.time = crate::GuestTime::from_ticks(now);
                m.fast_state().slice_end = now + 50_000;
                // If the lines of the code are held, only a read breaks the
                // round of a yield.
                m.yields.broken = false;
                let line = (CODE & 0x1fff_ffff) as usize / 32;
                for line in line..line + 2 {
                    m.fast_state().fetched[line % FETCH_LINES] =
                        if held { line as u32 + 1 } else { 0 };
                }
                m.cpu.gpr[1] = DATA as i32 as u64;
                m.cpu.gpr[5] = 3;
                let cop0 = m.cop0.as_mut().unwrap();
                cop0.cause = 0;
                (cop0.count_origin, cop0.count_offset) = (origin, offset);
                let limit = cop0.read_word(9, m.cpu.time, false).unwrap();
                m.cpu.gpr[4] = limit.wrapping_add(2000) as i32 as u64;
                m
            };
            let end = (CODE + 4 * words.len() as u32) as i32 as u64;
            let name = format!("{} words at {now}", words.len());
            let request = |instruction_budget| RunRequest {
                instruction_budget,
                stop_at: None,
                event_at: None,
            };
            // Only the exact step runs the reads here.
            let mut stepped = machine();
            let mut count = 0;
            while stepped.cpu.pc.0 != end && count < 10_000 {
                let at = (stepped.cpu.pc.0 as u32 - CODE) as usize / 4;
                if words[at] & 0xffe0_ffff == MFC0_COUNT {
                    assert!(
                        stepped.fast_map.is_none() || !stepped.needs_step(),
                        "{name}"
                    );
                    assert!(stepped.step::<false, false>(None).is_ok(), "{name}");
                    stepped.pay_fast_stall();
                    count += 1;
                } else if let Progress::Used(used) = stepped.burst_fast(&request(1), 0) {
                    count += used;
                } else {
                    panic!("{name}: no burst at word {at}");
                }
            }
            assert_eq!(stepped.cpu.pc.0, end, "{name}");
            let mut burst = machine();
            // One burst that lasts as long, but for the steps.
            let (mut done, mut stops) = (0, 0);
            while done < count {
                let left = stepped.cpu.time.ticks() - burst.cpu.time.ticks();
                match burst.burst_fast(&request(left), 0) {
                    Progress::Used(used) => done += used,
                    Progress::Step { local: true, .. } => {
                        assert!(burst.step::<false, false>(None).is_ok(), "{name}");
                        burst.pay_fast_stall();
                        (done, stops) = (done + 1, stops + 1);
                    }
                    _ => panic!("{name}: another way on"),
                }
            }
            assert_eq!((done, stops), (count, steps), "{name}");
            assert!(burst.yields.broken, "{name}");
            assert_eq!(burst.observe_cpu(), stepped.observe_cpu(), "{name}");
            assert_eq!(burst.state_digest(), stepped.state_digest(), "{name}");
        }
    }
}

/// So does arithmetic in another rounding mode, which can wait for the result
/// of an exact step before it and leave one that the next word waits for.
#[test]
fn another_rounding_mode_in_a_burst_leaves_what_the_exact_step_leaves() {
    let request = RunRequest {
        stop_at: None,
        instruction_budget: 1,
        event_at: None,
    };
    let compare = 0x4600_003c | 2 << 16 | 1 << 11;
    for word in [
        add(1, 2, 4),
        add(3, 2, 4),
        add(1, 3, 3),
        compare,
        compare | 2 << 11,
    ] {
        for mode in 1..4 {
            let machine = || {
                let mut machine = at_a_word(word, CU1 | FR);
                write(&mut machine.ram, CODE + 4, &[add(4, 1, 5)]);
                let (fpr, fcsr) = machine.cop1.registers_and_fcsr();
                for (register, value) in [(1, 1.5_f32), (2, 1e-9), (3, -0.1)] {
                    fpr[register] = value.to_bits().into();
                }
                *fcsr = 1 << 24 | mode;
                machine
            };
            let mut burst = machine();
            let progress = burst.burst_fast(&request, 0);
            assert!(matches!(progress, Progress::Used(1)), "{word:08x}");
            let mut step = machine();
            assert!(step.step::<false, false>(None).is_ok());
            step.pay_fast_stall();
            assert_eq!(burst.state_digest(), step.state_digest(), "{word:08x}");
        }
    }
}

/// The wait for a result just before is the same however bursts are cut and
/// whoever ran the word before, and a result is never taken for another's.
#[test]
fn waits_in_another_rounding_mode_do_not_depend_on_where_bursts_end() {
    const MAPPED: u32 = 0x0040_0000;
    const SELECT: u32 = CTC1_FCSR | 5 << 16;
    let back = |to: u32| 2 << 26 | (CODE + 4 * to) >> 2 & 0x03ff_ffff;
    // Too small a product, so only the exact step runs it.
    let tiny = 0x4600_0002 | 6 << 16 | 6 << 11 | 3 << 6;
    let chain = [add(1, 2, 4), add(4, 1, 5), add(5, 4, 4), add(1, 1, 7), 0, 0];
    let programs: [(&[u32], u32, u32); 6] = [
        (&chain, 1, CODE),
        (&chain, 1, MAPPED),
        // The second word is the first of a page elsewhere in RDRAM.
        (&chain, 1, MAPPED + 0xffc),
        // The step's result counts only for a word that runs in another mode.
        (&[tiny, add(3, 1, 4), 0, back(1), 0], 0, CODE),
        (&[tiny, add(3, 1, 4), SELECT, back(1), 0], 0, CODE),
        (
            &[tiny, add(3, 1, 4), add(4, 3, 3), SELECT, back(1), 0],
            2,
            CODE,
        ),
    ];
    for (index, (words, mode, entry)) in programs.into_iter().enumerate() {
        // Requests of up to so many instructions, and whether the map of pages
        // is forgotten between them, as after a restore.
        let run = |most: u64, total: u64, forgets: bool| {
            let mut machine = at_a_word(0, CU1 | FR);
            machine.cpu_stall = Some(Default::default());
            machine.engine = Engine::Fast;
            if entry == MAPPED + 0xffc {
                write(&mut machine.ram, CODE + 0xffc, &words[..1]);
                write(&mut machine.ram, CODE + 0x2000, &words[1..]);
            } else {
                write(&mut machine.ram, CODE, words);
            }
            machine.cpu.pc = VirtualAddress(entry as i32 as u64);
            machine.cpu.gpr[5] = 1 << 24 | 1;
            let (fpr, fcsr) = machine.cop1.registers_and_fcsr();
            for (register, value) in [(1, 1.5_f32), (2, 1e-9), (6, 1e-30)] {
                fpr[register] = value.to_bits().into();
            }
            *fcsr = 1 << 24 | mode;
            let tlb = &mut machine.cop0.as_mut().unwrap().tlb;
            // That page and the second after it, valid, dirty and global.
            let page = u64::from((CODE & 0x1fff_ffff) >> 12);
            for (register, value) in [
                (0, 0),
                (10, MAPPED.into()),
                (2, page << 6 | 0x1f),
                (3, (page + 2) << 6 | 0x1f),
            ] {
                assert!(tlb.write_word(register, value));
            }
            assert!(tlb.execute(TlbOperation::WriteIndexed));
            let mut done = 0;
            while done < total {
                if forgets {
                    machine.fast_mapping_changed();
                }
                let request = RunRequest {
                    stop_at: None,
                    instruction_budget: most.min(total - done),
                    event_at: None,
                };
                done += machine.run_fast(&request, 0).1;
            }
            machine
        };
        // The long runs have bursts of several rounds, line fills and all.
        for total in (1..8).chain(100..108) {
            let whole = run(total, total, false);
            // Each takes two clocks more, and the second waits for the first.
            if index < 3 && total == 2 {
                assert_eq!(whole.cpu.time.ticks(), 7, "program {index}");
            }
            for (most, forgets) in [(1, false), (1, true), (3, true)] {
                let cut = run(most, total, forgets);
                let name = format!("program {index}, {total} by {most}, {forgets}");
                assert_eq!(cut.cpu.time, whole.cpu.time, "{name}");
                assert_eq!(cut.state_digest(), whole.state_digest(), "{name}");
            }
        }
    }
}

/// Compiled code leaves the word whose wait it has no time for.
#[test]
fn compiled_waits_in_another_rounding_mode_end_the_burst_where_it_ends() {
    // CVT.S.W takes all the time that was set aside for it, and a comparison
    // none but the wait for its result.
    let convert = |fd: u32| 0x4680_0020 | 2 << 11 | fd << 6;
    let compare = |fs: u32| 0x4600_003c | 1 << 16 | fs << 11;
    let words = [
        0,
        convert(4),
        compare(4),
        convert(5),
        compare(5),
        convert(7),
        compare(7),
        // The last word of its block, for which that wait can leave no time.
        0,
        2 << 26 | ((CODE + 32) >> 2) & 0x03ff_ffff,
        0,
    ];
    let mut first = blank(CODE);
    write(&mut first.ram, CODE, &words);
    (first.status, first.fcsr) = (CU1 | FR, 1 << 24 | 1);
    (first.fpr[1], first.fpr[2]) = (0x3fc0_0000, 3);
    let mut compiled = Bench::new();
    compiled.compile(&[(CODE, &words)]);
    compiled.load(&first.ram);
    for left in 1..120 {
        let mut plain = Bench::new();
        let (mut a, mut b) = (first.clone(), first.clone());
        for bench in [&mut plain, &mut compiled] {
            for line in 0..2 {
                let line = (CODE & 0x1fff_ffff) / 32 + line;
                bench.fetched[line as usize % FETCH_LINES] = line + 1;
            }
        }
        assert_eq!(
            plain.burst(&mut a, left),
            compiled.burst(&mut b, left),
            "{left}"
        );
        assert!(a == b, "{left}");
    }
    assert!(compiled.load(&first.ram) > 0 || !cfg!(feature = "compiled-cpu"));
}

/// Code in the exception vectors runs in batches while the fast engine waits.
/// The engine must still take over where single steps would let it.
#[test]
fn batches_in_the_vectors_keep_the_place_of_the_handover() {
    const VECTORS: u32 = 0x8000_0000;
    const AFTER: u32 = VECTORS + 0x400;
    const TOTAL: u64 = 300;
    let jump = |target: u32| 2 << 26 | target >> 2 & 0x03ff_ffff;
    // Copies words and sums them, across cache lines.
    let copy = [
        i(ADDIU, 8, 8, 1),
        i(ADDIU, 8, 8, 1),
        i(35, 1, 6, 0),
        r(0x21, 7, 6, 7, 0),
        i(43, 1, 7, 0x100),
        i(ADDIU, 1, 1, 4),
        i(ADDIU, 5, 5, 0xffff),
        i(5, 5, 0, -6i32 as u32),
        i(ADDIU, 8, 8, 1),
    ];
    let endings: [&[u32]; 4] = [
        &[],
        &[jump(CODE), i(ADDIU, 8, 8, 1)],
        &[jump(AFTER), i(ADDIU, 8, 8, 1)],
        // Its delay slot is the first word above the vectors.
        &[jump(CODE)],
    ];
    let after = [
        i(ADDIU, 8, 8, 1),
        i(ADDIU, 9, 9, 1),
        i(4, 0, 0, -2i32 as u32),
        0,
    ];
    // A page that maps the vectors lets the engine take over inside them, but
    // not at a delay slot. The time that its branch still owes runs the
    // devices first, after which a batch could begin at the slot.
    for (mapped, slot) in [(false, false), (false, true), (true, false), (true, true)] {
        for ending in endings {
            let words = [&copy, ending].concat();
            let entry = AFTER - 4 * words.len() as u32;
            let run = |batches: bool, budget: u64| {
                let mut machine = at_a_word(0, 0);
                machine.fast = None;
                machine.set_engine(Engine::Fast);
                // Cached, as IPL3 leaves it.
                machine.cop0.as_mut().unwrap().config |= 1;
                machine.cpu.pc = VirtualAddress(entry as i32 as u64);
                if slot {
                    machine.cpu.delay_slot = Some(DelaySlot {
                        branch_pc: VirtualAddress(machine.cpu.pc.0 - 4),
                        resume_pc: VirtualAddress(machine.cpu.pc.0 + 4),
                    });
                    machine.cpu_stall.as_mut().unwrap().pending = 1;
                }
                machine.cpu.gpr[1] = DATA as i32 as u64;
                machine.cpu.gpr[5] = 20;
                for at in (0..0x100).step_by(4) {
                    write(&mut machine.ram, DATA + at, &[at + 1]);
                }
                write(&mut machine.ram, entry, &words);
                write(&mut machine.ram, AFTER, &after);
                write(&mut machine.ram, CODE, &after);
                if mapped {
                    let tlb = &mut machine.cop0.as_mut().unwrap().tlb;
                    // Page 0, valid, dirty, global and cached.
                    for (register, value) in
                        [(0, 0), (10, 0xffff_ffff_8000_0000), (2, 0x1f), (3, 1)]
                    {
                        assert!(tlb.write_word(register, value));
                    }
                    assert!(tlb.execute(TlbOperation::WriteIndexed));
                }
                let before = resident::RETIRED.get()[0];
                let report = machine.run(RunRequest {
                    // Any stop keeps the exact engine to single steps.
                    stop_at: (!batches).then_some(VirtualAddress(0x40)),
                    instruction_budget: budget,
                    event_at: None,
                });
                assert_eq!(report.exit, ExecutionExit::BudgetExhausted);
                let batched = resident::RETIRED.get()[0] - before;
                let result = (
                    machine.engine(),
                    machine.engine_since(),
                    machine.cpu.pc,
                    report.retired,
                );
                ((result, machine.state_digest()), batched)
            };
            let name = format!("mapped {mapped}, slot {slot}, ending {ending:08x?}");
            for budget in (1..=TOTAL).rev().step_by(13) {
                let (stepped, none) = run(false, budget);
                assert_eq!(none, 0, "{name}");
                let (batched, count) = run(true, budget);
                assert_eq!(batched, stepped, "{name} after {budget}");
                if budget == TOTAL {
                    assert_eq!(batched.0.0, Engine::Fast, "{name}");
                    // With the page mapped, the first or second word hands over.
                    assert_eq!(count > 100, !mapped, "{name}: {count}");
                }
            }
        }
    }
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

fn blank(pc: u32) -> Probe {
    Probe {
        gpr: [0; 32],
        fpr: [0; 32],
        hi: 0,
        lo: 0,
        fcsr: 0,
        status: CU1 | FR,
        write_latch: 0,
        epc: 0,
        pc: pc as i32 as u64,
        slot: None,
        ram: vec![0; RAM],
        hidden: vec![0; RAM / 2],
    }
}

/// The loop's sum.
fn sum(bench: &mut Bench, probe: &Probe, passes: u64) -> u64 {
    let mut probe = probe.clone();
    probe.gpr[5] = passes;
    let (end, ..) = bench.burst(&mut probe, 1000);
    assert_eq!(end, End::Idle);
    probe.gpr[6]
}

#[test]
fn a_store_into_running_code_takes_effect() {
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
    let mut bench = Bench::new();
    let mut probe = blank(CODE);
    write(&mut probe.ram, CODE, &words);
    probe.gpr[1] = CODE as i32 as u64;
    probe.gpr[7] = u64::from(i(ADDIU, 6, 6, 5));
    assert_eq!(sum(&mut bench, &probe, 10), 1 + 9 * 5);
}

#[test]
fn a_burst_stops_at_a_page_closed_to_reads() {
    let mut bench = Bench::new();
    let mut probe = blank(CODE);
    write(&mut probe.ram, CODE, &loop_adding(3));
    let page = CODE as usize >> 12;
    bench.map[page] |= NO_READ;
    probe.gpr[5] = 10;
    assert_eq!(bench.burst(&mut probe.clone(), 100), (End::Step, 0, 100));
    bench.map[page] &= !NO_READ;
    assert_eq!(sum(&mut bench, &probe, 10), 30);
}

/// The exact step raises the address error of a PC that is not a multiple of 4
/// or not sign-extended, even where the rest of the address names a page that
/// can be read.
#[test]
fn a_jump_to_a_bad_address_leaves_it_to_the_exact_step() {
    let base = CODE as i32 as u64;
    let near_zero = [1, 2, 3, 5, 0xffd, 0x1001];
    let beside_the_jump = [base + 1, base + 2, base + 0xffd, base & 0xffff_ffff];
    for target in near_zero.into_iter().chain(beside_the_jump) {
        let mut bench = Bench::new();
        bench.map[0] = 0;
        let mut probe = blank(CODE);
        write(&mut probe.ram, CODE, &[r(8, 1, 0, 0, 0), 0]); // jr r1
        probe.gpr[1] = target;
        let (exit, count, left) = bench.burst(&mut probe, 100);
        assert_eq!((exit, count, probe.pc), (End::Step, 2, target));
        assert_eq!(bench.burst(&mut probe, left), (End::Step, 0, left));
        assert_eq!((probe.pc, probe.slot), (target, None));
    }
}

/// The VR4300 indexes the cache with the virtual address and compares the
/// physical one.
#[test]
fn mapped_code_is_indexed_by_its_virtual_address() {
    let mut bench = Bench::new();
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
    assert_eq!(sum(&mut bench, &probe, 10), 30);
    let mut expected = [0; FETCH_LINES];
    expected[0x3000 / FETCH_LINE] = (CODE & 0x1fff_ffff) / FETCH_LINE as u32 + 1;
    assert_eq!(bench.fetched, expected);
}

/// NEC VR4300 User's Manual, pp. 402–404. Bits 17:16 select I or D (0 or 1).
/// Operations 0 through 6 cover both, except Create Dirty Exclusive (3),
/// which covers only D. The exact engine refuses the unlisted combinations.
/// It also runs Index Load Tag (1), which sets TagLo.
#[test]
fn cache_refuses_uncovered_selectors_before_any_effect() {
    let mut bench = Bench::new();
    for op in 0..32 {
        let mut probe = blank(CODE);
        probe.gpr[1] = DATA as i32 as u64;
        write(&mut probe.ram, CODE, &[i(0x2f, 1, op, 0)]);
        bench.fetched.fill(0);
        bench.data.fill(0);
        let before = probe.clone();
        let (end, count, left) = bench.burst(&mut probe, 1);
        match (op >> 2, op & 3) {
            (0 | 2 | 4..=6, 0 | 1) | (3, 1) => {
                assert_eq!((end, count), (End::Time, 1), "CACHE {op:#x}");
                assert_eq!(probe.pc, before.pc + 4);
            }
            _ => {
                assert_eq!((end, count, left), (End::Step, 0, 1), "CACHE {op:#x}");
                assert!(probe == before, "CACHE {op:#x}");
                assert_eq!(bench.fetched, [0; FETCH_LINES]);
                assert_eq!(bench.data, [0; DATA_LINES]);
                assert_eq!(bench.written, [0]);
            }
        }
    }
}

/// Page 65 is loaded as a texture, then also drawn, then done with. Its
/// entries and those of TLB pages change each time, and only then.
#[test]
fn page_entries_follow_each_guard_that_changes() {
    const PAGE: u32 = 65;
    let mut map = PageMap::new(8 << 20);
    let free = PAGE << 12;
    let store = NO_WRITE | GUARD_WRITE;
    let load = NO_READ | GUARD_READ;
    for (wanted, flags) in [
        ((0, 2), store),
        ((2, 2), load | store),
        ((0, 2), store),
        ((0, 0), 0),
    ] {
        map.wanted[1] = wanted;
        for changes in [true, false] {
            map.entries[0x403] = free;
            map.mapped.push(0x403);
            map.follow_wanted();
            for segment in [0x80000, 0xa0000] {
                let at = |page: u32| map.entries[segment + page as usize];
                assert_eq!(at(PAGE), free | flags);
                assert_eq!([at(1), at(PAGE + 1)], [1 << 12, (PAGE + 1) << 12]);
            }
            assert_eq!(map.entries[0x403] == free, !changes);
            assert_eq!(map.mapped.is_empty(), changes);
        }
    }
}

/// Neither the following word nor the address in a live slot can make
/// a refused CACHE request publication of deferred RDP output.
#[test]
fn cache_refusal_precedes_deferred_reads() {
    let entry = CODE + 4;
    let mut bench = Bench::new();
    let mut probe = blank(entry);
    write(&mut probe.ram, entry, &[i(0x2f, 1, 0x12, 0)]);
    bench.map[entry as usize >> 12] |= NO_READ | GUARD_READ;
    bench.deferred = (entry as usize & 0x1fff_ffff) + 4;
    probe.gpr[1] = DATA as i32 as u64;
    assert_eq!(bench.burst(&mut probe, 1), (End::Step, 0, 1));

    probe.slot = Some((probe.pc - 4, probe.pc + 12));
    probe.gpr[1] = 0x0040_3000;
    let physical = DATA & 0x1fff_ffff;
    bench.map[0x403] = physical | NO_READ | GUARD_READ;
    bench.deferred = physical as usize;
    let before = probe.clone();
    assert_eq!(bench.burst(&mut probe, 1), (End::Step, 0, 1));
    assert!(probe == before);

    // The same address really is guarded for Hit Invalidate D.
    write(&mut probe.ram, entry, &[i(0x2f, 1, 0x11, 0)]);
    let wait = End::Publish {
        physical,
        store: false,
    };
    assert_eq!(bench.burst(&mut probe, 1), (wait, 0, 1));

    // Only the next instruction is now deferred, so CACHE can finish.
    probe.slot = None;
    bench.deferred = (entry as usize & 0x1fff_ffff) + 4;
    // It finds its line absent, which takes four clocks.
    assert_eq!(bench.burst(&mut probe, 1), (End::Time, 1, -FILL - 4));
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
        (0x11, false, 0, 1, [6, 6]),  // Hit Invalidate
        (0x15, false, 0, 1, [6, 10]), // Hit Writeback Invalidate
        (0x19, false, 0, 0, [4, 17]), // Hit Writeback
        (0x0d, false, 0, 0, [6, 4]),  // Create Dirty Exclusive
        (0x00, true, 1, 0, [5, 5]),   // Index Invalidate
        (0x10, true, 1, 0, [7, 7]),   // Hit Invalidate
        (0x10, false, 0, 0, [5, 5]),  // of a line not held
    ] {
        for changed in [0, 1] {
            let mut bench = Bench::new();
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
            let hold = |line: usize, address: u32| (address as usize & 0x1fff_ffff) / line;
            let (code_line, data_line) = (hold(FETCH_LINE, CODE), hold(DATA_LINE, DATA + 0x100));
            bench.fetched.fill(0);
            bench.data.fill(0);
            bench.fetched[code_line % FETCH_LINES] = code_line as u32 + 1;
            bench.data[data_line % DATA_LINES] =
                (data_line as u32 + 1) | if changed == 1 { CHANGED } else { 0 };
            let held = (bench.fetched, bench.data);
            let (exit, count, left) = bench.burst(&mut probe, 200);
            assert_eq!((exit, count), (End::Idle, 3));
            let waited = (fills + data_fills) * FILL;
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

/// The program runs one CACHE operation and then waits in a loop. The code and
/// the lines that CACHE names are apart.
#[test]
fn cache_operations_take_the_time_of_the_line_they_find() {
    let time = |operation, address: u32, fetched: u32, data: u32| {
        let mut bench = Bench::new();
        let mut probe = blank(CODE);
        write(
            &mut probe.ram,
            CODE,
            &[i(0x2f, 1, operation, 0), 0x1000_ffff, 0],
        );
        probe.gpr[1] = address as i32 as u64;
        bench.fetched.fill(0);
        bench.data.fill(0);
        let own = (CODE as usize & 0x1fff_ffff) / FETCH_LINE;
        bench.fetched[own % FETCH_LINES] = own as u32 + 1;
        bench.fetched[address as usize / FETCH_LINE % FETCH_LINES] = fetched;
        bench.data[address as usize / DATA_LINE % DATA_LINES] = data;
        let (exit, count, left) = bench.burst(&mut probe, 200);
        assert_eq!((exit, count), (End::Idle, 1), "{operation:#x}");
        200 - 1 - left
    };
    let address = DATA + 0x100;
    let line = |bytes: usize| (address as usize & 0x1fff_ffff) as u32 / bytes as u32 + 1;
    let (own, other) = (line(DATA_LINE), line(DATA_LINE) + DATA_LINES as u32);
    for (operation, clocks) in cache_times::DATA {
        let found = [0, own, other, own | CHANGED, other | CHANGED];
        let times = found.map(|record| time(operation, address, 0, record) as u32);
        assert_eq!(times, clocks, "{operation:#x}");
    }
    let (own, other) = (line(FETCH_LINE), line(FETCH_LINE) + FETCH_LINES as u32);
    for (operation, clocks) in cache_times::CODE {
        let times = [0, own, other].map(|record| time(operation, address, record, 0) as u32);
        assert_eq!(times, clocks, "{operation:#x}");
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
        (
            "Hit Writeback, its own time",
            load(1, 6),
            i(0x2f, 6, 0x19, 0),
            4,
        ),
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
        {
            let mut bench = Bench::new();
            let mut probe = blank(CODE);
            write(&mut probe.ram, CODE, &[first, next, 0x1000_ffff, 0]);
            probe.gpr[1] = DATA as i32 as u64;
            // What the first word loads is a base too.
            write(&mut probe.ram, DATA, &[DATA]);
            probe.gpr[5] = 3;
            probe.fpr[2] = 1.1f64.to_bits();
            bench.fetched[(CODE as usize & 0x1fff_ffff) / FETCH_LINE % FETCH_LINES] =
                (CODE & 0x1fff_ffff) / FETCH_LINE as u32 + 1;
            bench.data[(DATA as usize & 0x1fff_ffff) / DATA_LINE % DATA_LINES] =
                (DATA & 0x1fff_ffff) / DATA_LINE as u32 + 1;
            let end = bench.burst(&mut probe, 500);
            assert_eq!(end, (End::Idle, 2, 498 - wait), "{name}");
        }
    }
    // The exact step runs Index Load Tag, but the load has waited.
    let (mut bench, mut probe) = (Bench::new(), blank(CODE));
    write(&mut probe.ram, CODE, &[load(1, 6), i(0x2f, 6, 5, 0)]);
    probe.gpr[1] = DATA as i32 as u64;
    let waited = 500 - 1 - 1 - 2 * FILL;
    assert_eq!(bench.burst(&mut probe, 500), (End::Step, 1, waited));
}

#[test]
fn code_beside_deferred_output_runs_and_code_under_it_waits() {
    {
        let mut bench = Bench::new();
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
        bench.map[CODE as usize >> 12] |= NO_READ | GUARD_READ;
        assert_eq!(sum(&mut bench, &probe, 10), 30);

        // The slot of the loop's branch waits, before the branch has run.
        let slot = entry + 12;
        bench.deferred = (slot & 0x1fff_ffff) as usize;
        probe.gpr[5] = 10;
        let wait = End::Publish {
            physical: slot & 0x1fff_ffff,
            store: false,
        };
        assert_eq!(bench.burst(&mut probe, 100), (wait, 2, 98));
        assert_eq!((probe.pc as u32, probe.slot), (entry + 8, None));

        // Once drawn, the same burst goes on.
        bench.deferred = usize::MAX;
        assert_eq!(bench.burst(&mut probe, 98).0, End::Idle);
        assert_eq!(probe.gpr[6], 30);

        // So does a load, before it has run, for the word that decides its wait.
        write(
            &mut probe.ram,
            entry,
            &[i(0x23, 1, 6, 0), i(ADDIU, 6, 6, 3)],
        );
        probe.gpr[1] = DATA as i32 as u64;
        probe.pc = entry as i32 as u64;
        let mut bench = Bench::new();
        bench.map[CODE as usize >> 12] |= NO_READ | GUARD_READ;
        bench.deferred = (entry as usize & 0x1fff_ffff) + 4;
        let wait = End::Publish {
            physical: (entry & 0x1fff_ffff) + 4,
            store: false,
        };
        assert_eq!(bench.burst(&mut probe, 100), (wait, 0, 100));
        assert_eq!(probe.pc as u32, entry);

        // And arithmetic in another rounding mode, for the same reason.
        write(&mut probe.ram, entry, &[add(1, 2, 4), add(4, 1, 5)]);
        (probe.status, probe.fcsr) = (CU1 | FR, 1 << 24 | 1);
        assert_eq!(bench.burst(&mut probe, 100), (wait, 0, 100));
        assert_eq!(probe.pc as u32, entry);
    }
}

#[test]
fn a_state_of_a_version_that_cannot_go_on_is_refused() {
    let rom = include_bytes!("../../../tests/fixtures/libdragon-ipl3-compat.z64").to_vec();
    let image = crate::CartridgeImage::from_bytes(rom).unwrap();
    let mut machine = Machine::start_cartridge_ipl3(image).unwrap();
    let decode = |machine: &Machine| {
        crate::Snapshot::from_bytes(&machine.snapshot_bytes(), machine).map(|_| ())
    };
    let now = machine.cpu.time;
    let state = FastState::new(now);
    machine.fast = Some(Box::new(state.clone()));
    assert_eq!(decode(&machine), Ok(()));
    for profile in [0, CONTINUES - 1, PROFILE + 1, u8::MAX] {
        machine.fast = Some(Box::new(FastState {
            profile,
            ..state.clone()
        }));
        assert_eq!(decode(&machine), Err(crate::m1::SnapshotError::OtherTiming));
    }
    let damaged = [
        FastState {
            data: vec![0; DATA_LINES - 1],
            ..state.clone()
        },
        // A kept line belongs at another index.
        FastState {
            data: vec![UNWRITTEN | 1; DATA_LINES],
            ..state.clone()
        },
        // The slice would never end.
        FastState {
            slice_end: u64::MAX,
            ..state.clone()
        },
        // The RSP is ahead of the CPU.
        FastState {
            rsp_time: 2 * now.ticks() + 1,
            ..state
        },
    ];
    for state in damaged {
        machine.fast = Some(Box::new(state));
        assert_eq!(
            decode(&machine),
            Err(crate::m1::SnapshotError::InvalidState)
        );
    }
}

/// A restored RSP must not have to run most of guest time again.
#[test]
fn a_running_rsp_is_never_far_behind() {
    let now = crate::GuestTime::from_ticks(1 << 40);
    let mut state = FastState::new(now);
    state.rsp_time -= 2 * SLICE;
    assert!(state.valid(now, true));
    state.rsp_time = 0;
    assert!(!state.valid(now, true));
    // One that is halted has nothing to catch up with.
    assert!(state.valid(now, false));
}

/// The address after the last one is zero.
#[test]
fn code_can_end_at_the_top_of_the_address_space() {
    let mut bench = Bench::new();
    bench.map[0xfffff] = CODE & 0x1fff_ffff;
    let mut probe = blank(0xffff_fff4);
    let words = [
        i(ADDIU, 6, 6, 3),
        // A branch that is not taken, with its delay slot.
        i(5, 0, 0, 8),
        i(ADDIU, 6, 6, 5),
    ];
    write(&mut probe.ram, CODE + 0xff4, &words);
    assert_eq!(bench.burst(&mut probe, 100).0, End::Step);
    assert_eq!((probe.pc, probe.gpr[6]), (0, 8));

    // A branch whose delay slot would be at zero stays there.
    let mut probe = blank(0xffff_fffc);
    write(&mut probe.ram, CODE + 0xffc, &[i(4, 0, 0, 8)]);
    assert_eq!(bench.burst(&mut probe, 100).0, End::Step);
}

/// A burst of one instruction never comes back to its own branch, so it cannot
/// pass a lap. Returns why it ends, the instructions run and the time taken.
fn single_steps(bench: &mut Bench, probe: &mut Probe, time: i64) -> (End, i64, i64) {
    let (mut run, mut taken) = (0, 0);
    while taken < time {
        let (end, count, left) = bench.burst(probe, 1);
        run += count;
        taken += 1 - left;
        if end != End::Time {
            return (end, run, taken);
        }
    }
    (End::Time, run, taken)
}

/// Compare a loop at `CODE` with the same one run in single instructions, for
/// each of these times.
/// Returns why the last one ended.
fn check_loop(words: &[u32], first: &Probe, times: impl IntoIterator<Item = i64>) -> End {
    check_loop_from(Bench::new, words, first, times)
}

fn check_loop_from(
    bench: impl Fn() -> Bench,
    words: &[u32],
    first: &Probe,
    times: impl IntoIterator<Item = i64>,
) -> End {
    let mut last = End::Time;
    let mut first = first.clone();
    write(&mut first.ram, CODE, words);
    let mut kept = bench();
    kept.compile(&[(CODE, words)]);
    let times = times.into_iter().flat_map(|time| {
        let ways = 1 + usize::from(cfg!(feature = "compiled-cpu"));
        [(time, false), (time, true)].into_iter().take(ways)
    });
    for (time, compiles) in times {
        let (mut whole, mut steps) = (bench(), bench());
        if compiles {
            whole.take_compiled(&mut kept);
            whole.load(&first.ram);
        }
        let (mut fast, mut slow) = (first.clone(), first.clone());
        let (end, count, left) = whole.burst(&mut fast, time);
        last = end;
        let names = words
            .iter()
            .map(|word| format!("{word:08x}"))
            .collect::<Vec<_>>()
            .join(" ");
        assert_eq!(
            (end, count, time - left),
            single_steps(&mut steps, &mut slow, time),
            "{names} for {time}"
        );
        assert_eq!((fast.pc, fast.slot), (slow.pc, slow.slot), "{names}");
        assert_eq!(fast.gpr, slow.gpr, "{names} for {time}");
        assert!(fast.ram == slow.ram, "{names} for {time}");
        assert!(fast.hidden == slow.hidden, "{names} for {time}");
        assert_eq!(fast.fpr, slow.fpr, "{names} for {time}");
        assert_eq!(
            (fast.hi, fast.lo, fast.fcsr, fast.status, fast.write_latch),
            (slow.hi, slow.lo, slow.fcsr, slow.status, slow.write_latch),
            "{names} for {time}"
        );
        assert!(whole.fetched == steps.fetched && whole.data == steps.data);
        assert!(whole.caches().posted == steps.caches().posted, "{names}");
        assert_eq!(whole.written, steps.written);
        if compiles {
            kept.take_compiled(&mut whole);
        }
    }
    last
}

/// The page of `CODE` has deferred output, in the doubleword of an address.
fn beside_output(address: u32) -> Bench {
    let mut bench = Bench::new();
    bench.map[CODE as usize >> 12] |= NO_READ | GUARD_READ;
    bench.deferred = (address & 0x1fff_ffff) as usize;
    bench
}

/// Loops that wait and loops that only look as if they did.
#[test]
fn passed_laps_leave_what_running_them_leaves() {
    const LW: u32 = 0x23;
    let mut rng = Rng(11);
    let mut probe = blank(CODE);
    for byte in &mut probe.ram[..0x8000] {
        *byte = rng.pick(&[0, 0, 0, 1]);
    }
    // Two addresses share a data cache line index.
    let far = DATA + (DATA_LINES * DATA_LINE) as u32;
    for (index, base) in [DATA, DATA + 0x40, far].into_iter().enumerate() {
        probe.gpr[1 + index] = base as i32 as u64;
    }
    probe.gpr[8] = 5;
    let back = |words: usize| i(5, 5, 0, (words as u32 + 1).wrapping_neg());
    check_loop(&[i(LW, 1, 5, 0), back(1), 0], &probe, 1..200);
    // A branch to itself, and one with work in its slot.
    check_loop(&[i(5, 8, 0, 0xffff), 0], &probe, 1..200);
    check_loop(&[i(LW, 1, 5, 0), back(1), i(LW, 1, 6, 4)], &probe, 1..200);
    // Each lap replaces the other's data line.
    check_loop(
        &[i(LW, 1, 5, 0), i(LW, 3, 6, 0), i(5, 8, 0, -3i32 as u32), 0],
        &probe,
        1..200,
    );
    // The first time round, the loop's start leads to a store, well before it,
    // that replaces the start with a load. The line of that word is held.
    let mut rewritten = probe.clone();
    rewritten.gpr[4] = (CODE + 0x40) as i32 as u64;
    rewritten.gpr[9] = u64::from(i(LW, 1, 5, 0));
    let jump = |word: u32| 2 << 26 | (CODE + 4 * word) >> 2 & 0x3ff_ffff;
    let mut words = vec![i(LW, 4, 6, 0), jump(18), 0, i(0x2b, 4, 9, 0), jump(18), 0];
    words.resize(16, 0);
    words.extend([jump(3), 0, i(5, 8, 0, -3i32 as u32), 0]);
    check_loop(&words, &rewritten, 1..300);
    // The burst starts at the branch, which tests what the slot of the lap
    // before left. The second lap leaves another value.
    let mut middle = blank(CODE + 4);
    (middle.gpr[1], middle.gpr[5]) = (1, 1);
    check_loop(
        &[i(ADDIU, 0, 1, 0), back(1), i(ADDIU, 1, 5, 0)],
        &middle,
        1..200,
    );
    // The same at words 4 to 6, which words 0 to 3 lead back into: with the
    // loop as it was, and with a start that now counts down. Words 9 to 11
    // come first and fill the lines.
    let mut back_in = blank(CODE + 4 * 9);
    back_in.gpr[4] = (CODE + 4 * 4) as i32 as u64;
    back_in.gpr[5] = 1;
    back_in.gpr[9] = u64::from(i(ADDIU, 5, 5, 0xffff));
    for first in [0, i(0x2b, 4, 9, 0)] {
        let mut words = vec![first, i(ADDIU, 0, 5, 9), jump(5), 0];
        words.extend([i(ADDIU, 0, 5, 0), back(1), 0]);
        words.extend([jump(0), 0, i(LW, 4, 6, 0), jump(5), 0]);
        check_loop(&words, &back_in, 1..200);
    }
    // JR leads to word 5, then to word 20, and from there to word 0 after as
    // many instructions as a lap from word 0 has. Word 16 comes first.
    let at = |word: u32| CODE + 4 * word;
    let mut returns = blank(at(16));
    returns.gpr[1] = DATA as i32 as u64;
    returns.gpr[10] = at(5) as i32 as u64;
    returns.gpr[11] = CODE as i32 as u64;
    write(&mut returns.ram, DATA, &[at(20)]);
    let mut words = vec![0; 5];
    words.extend([i(LW, 1, 10, 0), r(8, 10, 0, 0, 0)]);
    words.resize(16, 0);
    words.extend([i(LW, 1, 6, 0), jump(6), 0, 0]);
    words.extend([i(ADDIU, 11, 10, 0), jump(6), 0]);
    check_loop(&words, &returns, 1..200);
    // The branch's second register.
    check_loop(
        &[
            i(ADDIU, 0, 1, 0),
            i(5, 0, 5, -2i32 as u32),
            i(ADDIU, 1, 5, 0),
        ],
        &middle,
        1..200,
    );
    // The loop's first word replaces itself with a load, in a lap as long as
    // any. Words 5 to 8 come first and fill the lines.
    let mut itself = blank(at(5));
    itself.gpr[1] = (DATA + 0x40) as i32 as u64;
    itself.gpr[4] = CODE as i32 as u64;
    itself.gpr[8] = 5;
    itself.gpr[9] = u64::from(i(LW, 1, 5, 0));
    write(&mut itself.ram, DATA + 0x40, &[7]);
    {
        let mut words = vec![i(0x2b, 4, 9, 0), i(5, 8, 0, -2i32 as u32), 0, 0, 0];
        words.extend([i(LW, 4, 6, 0), i(LW, 1, 7, 0), jump(1), 0]);
        check_loop(&words, &itself, 1..300);
    }
    // A register that counts the laps, near where a word overflows. DADDIU
    // goes past it.
    let mut counts = probe.clone();
    counts.gpr[6] = 0x7fff_fff0;
    for add in [ADDIU, 0x19] {
        for step in [1, 0xffff, 0x7fff] {
            let count = i(add, 6, 6, step);
            check_loop(&[i(5, 8, 0, 0xffff), count], &counts, 1..200);
            check_loop(&[count, i(LW, 1, 5, 0), back(2), 0], &counts, 1..200);
            // Two counts, a count that another word reads, and one that the
            // branch tests.
            let second = i(add, 7, 7, 2);
            check_loop(&[count, i(5, 8, 0, -2i32 as u32), second], &counts, 1..200);
            let copy = i(ADDIU, 6, 7, 0);
            check_loop(&[copy, i(5, 8, 0, -2i32 as u32), count], &counts, 1..200);
            check_loop(&[count, i(5, 6, 0, -2i32 as u32), 0], &counts, 1..200);
            // A branch that writes its return address there in each lap:
            // BGEZAL, BGEZALL and JAL to r31 and JALR to r6.
            let link = i(add, 31, 31, step);
            let mut calls = counts.clone();
            calls.gpr[10] = CODE as i32 as u64;
            for (call, count) in [
                (i(1, 0, 0x11, 0xffff), link),
                (i(1, 0, 0x13, 0xffff), link),
                (3 << 26 | CODE >> 2 & 0x3ff_ffff, link),
                (r(9, 10, 0, 6, 0), count),
            ] {
                check_loop(&[call, count], &calls, 1..200);
                let back = if call >> 26 == 1 { call - 1 } else { call };
                check_loop(&[count, back, 0], &calls, 1..200);
            }
        }
    }
    // A count in memory.
    let words = [
        i(LW, 1, 5, 0),
        i(ADDIU, 5, 6, 1),
        i(0x2b, 1, 6, 0),
        i(5, 8, 0, -4i32 as u32),
        0,
    ];
    check_loop(&words, &probe, 1..300);
    for _ in 0..1500 {
        let length = rng.below(6) as usize + 1;
        let mut words: Vec<u32> = (0..length)
            .map(|_| {
                let target = 5 + rng.below(4);
                let source = rng.pick(&[0, 5, 6, 7, 8]);
                let small = rng.below(8);
                match rng.below(14) {
                    0 => 0,
                    13 => i(rng.pick(&[ADDIU, 0x19]), target, target, 1 + small),
                    // Into the loop, or a new base.
                    12 if rng.below(2) == 0 => i(0x2b, 4, 9, 4 * small),
                    12 => i(ADDIU, 1 + rng.below(3), 1 + rng.below(3), 4 * small),
                    1 => i(15, 0, target, 0x8000),
                    2 => i(ADDIU, source, target, small),
                    3 => i(12, source, target, small),
                    4 => i(0x2b, 1 + rng.below(3), source, 4 * small),
                    5 => r(0x21, source, 5 + rng.below(4), target, 0),
                    6 => i(0x2f, 1, 0x19, 0),
                    _ => {
                        let op = rng.pick(&[0x20, 0x21, 0x23, 0x24, 0x25, 0x27, 0x37]);
                        i(op, 1 + rng.below(3), target, 8 * small)
                    }
                }
            })
            .collect();
        let slot = rng.pick(&[0, words[0], words[length - 1], i(ADDIU, 6, 5, 0)]);
        let taken = rng.pick(&[4, 5, 6, 7, 0x14, 0x15]);
        let other = if taken & 6 == 4 { rng.pick(&[0, 8]) } else { 0 };
        let behind = (length as u32 + 1).wrapping_neg();
        words.push(match rng.below(12) {
            0 => 2 << 26 | CODE >> 2 & 0x3ff_ffff,
            // BGEZAL, and JALR through a register that holds CODE.
            1 => i(1, 0, 0x11, behind),
            2 => r(9, 4, 0, 5 + rng.below(4), 0),
            _ => i(taken, 5 + rng.below(4), other, behind),
        });
        words.extend([
            slot,
            i(2, 0, 0, 0) | (CODE + 4 * (length as u32 + 2)) >> 2 & 0x3ff_ffff,
            0,
        ]);
        let times = [rng.below(60), rng.below(300), rng.below(3000)];
        let mut first = probe.clone();
        first.pc += u64::from(4 * rng.below(length as u32 + 1));
        first.gpr[4] = CODE as i32 as u64;
        first.gpr[9] = u64::from(i(LW, 1, 5, 0));
        first.gpr[5] = u64::from(rng.below(2));
        first.gpr[6] = u64::from(rng.below(2));
        let times = times.map(|time| i64::from(time) + 1);
        check_loop(&words, &first, times);
        // The same with deferred output in the page, perhaps under the loop.
        let word = rng.below(3 * words.len() as u32);
        let bench = || beside_output(CODE + 4 * word);
        check_loop_from(bench, &words, &first, times);
    }
}

/// Each lap stores what is there already, but the RSP still has to pass it.
#[test]
fn laps_that_add_to_what_the_rsp_has_not_reached_all_run() {
    const SW: u32 = 0x2b;
    let mut probe = blank(CODE);
    probe.gpr[1] = DATA as i32 as u64;
    probe.gpr[3] = (DATA + (DATA_LINES * DATA_LINE) as u32) as i32 as u64;
    probe.gpr[8] = 5;
    let back = |words: usize| i(5, 8, 0, (words as u32 + 1).wrapping_neg());
    for cached in [false, true] {
        let bench = match cached {
            false => || Bench {
                rsp_runs: true,
                cached: false,
                ..Bench::new()
            },
            true => || Bench {
                rsp_runs: true,
                ..Bench::new()
            },
        };
        // Two lines with one index, and one line.
        let end = check_loop_from(
            bench,
            &[i(SW, 1, 0, 0), i(SW, 3, 0, 0), back(2), 0],
            &probe,
            (1..700).step_by(7).chain([20_000]),
        );
        // A full list ends the burst at a store, but not at a fill.
        assert_eq!(end, if cached { End::Time } else { End::Step });
        check_loop_from(bench, &[i(SW, 1, 0, 0), back(1), 0], &probe, 1..200);
    }
}

/// Running these laps would take hours.
#[test]
fn a_wait_for_a_flag_passes_its_laps() {
    let mut bench = Bench::new();
    let mut probe = blank(CODE);
    // LW, a tick for the branch that waits for it, BEQ and an empty slot.
    write(
        &mut probe.ram,
        CODE,
        &[i(0x23, 1, 5, 0), i(4, 5, 0, -2i32 as u32), 0],
    );
    probe.gpr[1] = DATA as i32 as u64;
    let laps = 1_i64 << 40;
    // One fill for the code and one for the flag.
    let (end, count, left) = bench.burst(&mut probe, 2 * FILL + 4 * laps);
    assert_eq!((end, count, left), (End::Time, 3 * laps, 0));
    assert_eq!(probe.pc, CODE as i32 as u64);
}

/// An idle thread that measures itself. Running these laps would take hours.
#[test]
fn a_wait_that_counts_passes_its_laps() {
    for bench in [Bench::new(), beside_output(CODE + 0x100)] {
        passes_a_wait_that_counts(bench);
    }
}

fn passes_a_wait_that_counts(mut bench: Bench) {
    let mut probe = blank(CODE);
    write(
        &mut probe.ram,
        CODE,
        &[i(4, 0, 0, 0xffff), i(0x19, 4, 4, 1)],
    );
    probe.gpr[4] = 7;
    let laps = 1_i64 << 40;
    let (end, count, left) = bench.burst(&mut probe, FILL + 2 * laps);
    assert_eq!((end, count, left), (End::Time, 2 * laps, 0));
    assert_eq!(probe.pc, CODE as i32 as u64);
    assert_eq!(probe.gpr[4], 7 + laps.cast_unsigned());
}

/// A loop that calls a function at word 16, which saves registers on the stack
/// and turns interrupts off and on, and then runs `rest`.
fn calling_loop(rest: &[u32]) -> (Vec<u32>, Probe) {
    const LW: u32 = 0x23;
    let mut words = vec![3 << 26 | (CODE + 64) >> 2 & 0x3ff_ffff, i(ADDIU, 0, 4, 3)];
    words.extend(rest);
    words.extend([2 << 26 | CODE >> 2 & 0x3ff_ffff, 0]);
    assert!(words.len() <= 16);
    words.resize(16, 0);
    words.extend([i(ADDIU, 29, 29, -16i32 as u32), i(0x3f, 29, 31, 8)]);
    words.extend([
        i(0x2b, 29, 4, 4),
        MFC0_STATUS | 8 << 16,
        r(0x24, 8, 7, 9, 0),
    ]);
    words.extend([MTC0_STATUS | 9 << 16, i(LW, 1, 5, 0), MTC0_STATUS | 8 << 16]);
    words.extend([i(0x37, 29, 31, 8), i(LW, 29, 4, 4)]);
    words.extend([r(8, 31, 0, 0, 0), i(ADDIU, 29, 29, 16)]);
    let mut probe = blank(CODE);
    // No interrupt that is pending may come in.
    probe.status = CU1 | FR | IE;
    probe.gpr[1] = DATA as i32 as u64;
    probe.gpr[2] = (DATA + 0x40) as i32 as u64;
    probe.gpr[29] = (DATA + 0x800) as i32 as u64;
    probe.gpr[7] = -2i64 as u64;
    probe.fpr[2] = u64::from(1.5_f32.to_bits());
    (words, probe)
}

/// A loop at `CODE` around `word`. Before it, `first` and then divisions run,
/// for longer than a burst waits before it first keeps its state.
fn loop_after_divisions(word: u32, first: u32) -> (Vec<u32>, Probe) {
    let mut words = vec![
        word,
        i(5, 11, 0, -2i32 as u32),
        0,
        i(ADDIU, 0, 11, 1),
        first,
    ];
    words.extend([r(0x1b, 4, 4, 0, 0); 4]);
    words.extend([2 << 26 | CODE >> 2 & 0x3ff_ffff, 0]);
    // The branch is not taken yet, but the line of the loop is held.
    let (_, mut probe) = calling_loop(&[]);
    probe.pc = (CODE + 4) as i32 as u64;
    (probe.gpr[4], probe.gpr[5]) = (3, 2);
    (words, probe)
}

/// Loops of any shape that come back to the same state, and loops in which
/// one thing differs.
#[test]
fn passed_rounds_leave_what_running_them_leaves() {
    let times = || (100..700).step_by(7).chain((700..6000).step_by(211));
    let load = |rt| i(0x23, 2, rt, 0);
    let rests: &[&[u32]] = &[
        &[],
        // It takes two rounds to come back.
        &[i(14, 10, 10, 1)],
        // A count, in a register, a word and a byte, and stores that the next
        // one undoes.
        &[
            i(0x24, 2, 10, 1),
            i(ADDIU, 10, 10, 1),
            i(0x28, 2, 10, 1),
            i(ADDIU, 0, 10, 0),
        ],
        &[i(ADDIU, 10, 10, 1)],
        &[
            load(10),
            i(ADDIU, 10, 10, 1),
            i(0x2b, 2, 10, 0),
            i(ADDIU, 0, 10, 0),
        ],
        &[i(0x28, 2, 4, 1), i(0x28, 2, 0, 1)],
        &[i(0x29, 2, 4, 2), i(0x29, 2, 0, 2)],
        // As two functions called in turn save their return addresses, in a
        // word, a doubleword and in part of one.
        &[i(0x2b, 2, 4, 4), i(0x2b, 2, 0, 4)],
        &[i(0x3f, 2, 7, 8), i(0x3f, 2, 0, 8)],
        &[i(0x2a, 2, 7, 1), i(0x2e, 2, 7, 6), i(0x3f, 2, 0, 0)],
        // The first store of a word that a count then follows.
        &[
            load(10),
            i(0x2b, 2, 0, 0),
            i(ADDIU, 10, 10, 1),
            i(0x2b, 2, 10, 0),
            i(ADDIU, 0, 10, 0),
        ],
        // A count in the second word of a doubleword.
        &[
            i(0x37, 2, 10, 8),
            i(ADDIU, 10, 10, 1),
            i(0x3f, 2, 10, 8),
            i(ADDIU, 0, 10, 0),
        ],
        // A count after more words have changed than the shortcut remembers.
        &[
            i(0x3f, 2, 7, 8),
            i(0x3f, 2, 0, 8),
            load(10),
            i(ADDIU, 10, 10, 1),
            i(0x2b, 2, 10, 0),
            i(ADDIU, 0, 10, 0),
        ],
        // Counts in LO, HI and a floating-point register, and flags in FCSR and
        // Status that change to and fro.
        &[
            r(0x12, 0, 0, 10, 0),
            i(ADDIU, 10, 10, 1),
            r(0x13, 10, 0, 0, 0),
            i(ADDIU, 0, 10, 0),
        ],
        &[
            r(0x10, 0, 0, 10, 0),
            i(ADDIU, 10, 10, 1),
            r(0x11, 10, 0, 0, 0),
            i(ADDIU, 0, 10, 0),
        ],
        &[0x4602_0000],
        &[
            0x444a_f800,
            i(14, 10, 10, 0x40),
            0x44ca_f800,
            i(ADDIU, 0, 10, 0),
        ],
        &[
            MFC0_STATUS | 10 << 16,
            i(14, 10, 10, 0x200),
            MTC0_STATUS | 10 << 16,
            i(ADDIU, 0, 10, 0),
            i(ADDIU, 0, 8, 0),
            i(ADDIU, 0, 9, 0),
        ],
        // A line written back in each round, which takes time only if it
        // has changed.
        &[i(0x2f, 29, 0x19, 0xfff4), i(0x2f, 2, 1, 0)],
        &[i(0x2f, 2, 0x10, 0)],
        // Two addresses that share a data line index.
        &[load(10), i(0x23, 3, 11, 0)],
        // Division and multiplication wait.
        &[r(0x1b, 4, 4, 0, 0), r(0x18, 4, 4, 0, 0)],
        // An inner loop that counts.
        &[
            i(ADDIU, 0, 10, 9),
            i(5, 10, 0, 0xffff),
            i(ADDIU, 10, 10, 0xffff),
        ],
    ];
    for rest in rests {
        let (words, mut probe) = calling_loop(rest);
        probe.gpr[3] = probe.gpr[2] + (DATA_LINES * DATA_LINE) as u64;
        assert_eq!(check_loop(&words, &probe, times()), End::Time);
        probe.pc = (CODE + 64) as i32 as u64;
        (probe.gpr[4], probe.gpr[31]) = (3, (CODE + 8) as i32 as u64);
        assert_eq!(check_loop(&words, &probe, times()), End::Time);
    }

    // The state is kept just before the first time round. Only then does Hit
    // Writeback find a changed line, which takes time.
    let (words, probe) = loop_after_divisions(i(0x2f, 2, 0x19, 0), i(0x2b, 2, 4, 0));
    assert_eq!(check_loop(&words, &probe, times()), End::Time);
    // A round that selects another rounding mode and converts in it.
    let (words, mut probe) = loop_after_divisions(0x4600_1124, CTC1_FCSR | 5 << 16);
    (probe.gpr[5], probe.fpr[4]) = (0x1006, 2);
    assert_eq!(check_loop(&words, &probe, times()), End::Time);

    // Any mix of such words.
    let mut rng = Rng(23);
    for _ in 0..1500 {
        let rest: Vec<u32> = (0..rng.below(12))
            .map(|_| {
                let (target, source) = (10 + rng.below(4), 8 + rng.below(6));
                let place = 4 * rng.below(4);
                match rng.below(16) {
                    0 | 1 => i(14, target, target, 1),
                    2 => i(ADDIU, source, target, 1),
                    3..=5 => i(12, source, target, 7),
                    6 | 7 => i(ADDIU, 0, target, place),
                    8 => i(0x2b, 2, source, place),
                    9 => i(0x28, 2, source, rng.below(16)),
                    10 => i(0x29, 2, source, 2 * rng.below(8)),
                    11 | 12 => i(0x23, 2, target, place),
                    13 => i(0x2f, 2, rng.pick(&CACHE_OPERATIONS), place),
                    14 => r(rng.pick(&[0x10, 0x12]), 0, 0, target, 0),
                    _ => r(rng.pick(&[0x18, 0x11, 0x13]), source, 0, 0, 0),
                }
            })
            .collect();
        let (words, mut probe) = calling_loop(&rest);
        for value in &mut probe.gpr[10..14] {
            *value = u64::from(rng.below(3));
        }
        let times = [rng.below(700), rng.below(3000), rng.below(9000)];
        assert_eq!(
            check_loop(&words, &probe, times.map(|time| i64::from(time) + 1)),
            End::Time
        );
    }
}

/// Running these rounds would take hours.
#[test]
fn a_wait_that_calls_functions_passes_its_rounds() {
    // Divisions on both sides of a branch make each part of the round longer
    // than the first time between two kept states.
    let div = r(0x1b, 4, 4, 0, 0);
    let long = [div, div, div, div, 0x1000_0001, 0, div, div, div, div];
    for (rest, delay) in [
        (&[][..], 0),
        (&[i(14, 10, 10, 1)], 0),
        (&[i(0x2b, 2, 4, 4), i(0x2b, 2, 0, 4)], 0),
        (
            &[
                i(0x3f, 2, 7, 8),
                i(0x28, 2, 4, 9),
                i(0x3f, 2, 0, 8),
                i(0x28, 2, 0, 9),
            ],
            0,
        ),
        (&[], 100),
        (&long, 0),
    ] {
        let (mut words, mut probe) = calling_loop(rest);
        // A loop that ends comes first.
        probe.pc = u64::from(CODE + 4 * words.len() as u32) as i32 as u64;
        words.extend([
            i(ADDIU, 0, 11, delay),
            i(5, 11, 0, 0xffff),
            i(ADDIU, 11, 11, 0xffff),
            2 << 26 | CODE >> 2 & 0x3ff_ffff,
            0,
        ]);
        write(&mut probe.ram, CODE, &words);
        let mut compiled = Bench::new();
        compiled.compile(&[(CODE, &words)]);
        compiled.load(&probe.ram);
        for mut bench in [Bench::new(), compiled] {
            let (end, _, left) = bench.burst(&mut probe.clone(), 1 << 40);
            assert!(end == End::Time && left > -FILL);
        }
    }
}

/// The neighbor in RDRAM of a page is not the one in the address space.
#[test]
fn a_loop_across_pages_runs_the_words_mapped_there() {
    let count = i(ADDIU, 6, 6, 1);
    let wait = [i(0x23, 1, 5, 0), i(4, 5, 0, -2i32 as u32), 0];
    let page = CODE as usize >> 12;
    // The slot, or the load, that runs differs from what lies beside the
    // branch in RDRAM.
    for (start, at, word) in [(0xff8, 0x2_0000, count), (0xffc, 0x2_0ffc, count)] {
        let mut probe = blank(CODE + 0x1000 * u32::from(start == 0xffc));
        let mut bench = Bench::new();
        write(&mut probe.ram, 0x1_0000 + start, &wait);
        write(&mut probe.ram, at, &[word]);
        if start == 0xff8 {
            probe.pc += 0xff8;
            bench.map[page + 1] = 0x2_0000;
        } else {
            bench.map[page + 1] = 0x1_1000;
            bench.map[page] = 0x2_0000;
        }
        probe.gpr[1] = DATA as i32 as u64;
        let (end, ..) = bench.burst(&mut probe, 1000);
        assert_eq!(end, End::Time);
        assert!(probe.gpr[6] > 200, "{} passes", probe.gpr[6]);
    }
}

/// What CACHE does to a kept line when a burst left it to the exact step.
#[test]
fn an_exact_cache_step_shows_the_line_it_writes_back_or_drops() {
    let line = 0x30_0000 >> 4;
    let index = line as usize % DATA_LINES;
    let kept = (line + 1) | CHANGED | UNWRITTEN;
    let (hit, other) = (0x30_0000, 0x30_2000);
    for (operation, physical, shown) in [
        (0x01, other, true),
        (0x05, hit, false),
        (0x09, other, true),
        (0x0d, hit, false),
        (0x10, hit, false),
        (0x11, hit, true),
        (0x11, other, false),
        (0x15, hit, true),
        (0x19, hit, true),
        (0x19, other, false),
    ] {
        let mut fast = FastState::new(crate::GuestTime::from_ticks(0));
        fast.data[index] = kept;
        fast.cache_step(
            0xffff_ffff_8000_0000 | u64::from(physical),
            physical,
            operation,
        );
        let left = if shown { kept & !UNWRITTEN } else { kept };
        assert_eq!(fast.data[index], left, "{operation:#x} at {physical:#x}");
    }
}

/// NEC VR4300 User's Manual, TagLo register: PTagLo, from bit 8 up, holds bits
/// 31 to 12 of the physical address, and PState is in bits 7 and 6. The exact
/// engine's tags have the same form.
#[test]
fn index_load_tag_finds_the_lines_held() {
    let mut fast = FastState::new(crate::GuestTime::from_ticks(0));
    fast.data[0x15c] = ((0x59_55c0 >> 4) + 1) | CHANGED | UNWRITTEN;
    fast.fetched[0xae] = (0x59_55c0 >> 5) + 1;
    let tag = |address, operation| fast.index_tag(address, operation);
    assert_eq!(tag(0xffff_ffff_8000_15c0, 5), 0x0005_95c0);
    assert_eq!(tag(0xffff_ffff_8000_15c0, 4), 0x0005_9580);
    assert_eq!(tag(0xffff_ffff_8000_15d0, 5), 0);
    assert_eq!(tag(0xffff_ffff_8000_15e0, 4), 0);
}

/// A digest covers the kept bytes, and only those a transfer could read.
#[test]
fn a_digest_tells_kept_lines_apart() {
    let digest = |record, byte| {
        let mut fast = FastState::new(crate::GuestTime::from_ticks(0));
        fast.data[3] = record;
        fast.unwritten[3][5] = byte;
        let mut hash = sha2::Sha256::default();
        fast.hash_state(crate::GuestTime::from_ticks(0), &mut hash);
        sha2::Digest::finalize(hash)
    };
    assert_ne!(digest(4 | UNWRITTEN, 1), digest(4 | UNWRITTEN, 2));
    assert_eq!(digest(4, 1), digest(4, 2));
    let digest = |posts, byte| {
        let mut fast = FastState::new(crate::GuestTime::from_ticks(0));
        fast.posts = posts;
        fast.posted_old[1][5] = byte;
        let mut hash = sha2::Sha256::default();
        fast.hash_state(crate::GuestTime::from_ticks(0), &mut hash);
        sha2::Digest::finalize(hash)
    };
    assert_ne!(digest(2, 1), digest(2, 2));
    assert_eq!(digest(1, 1), digest(1, 2));
}

/// SP DMA finds each line as it was before the first change that the RSP has
/// not reached, and a device's write ends that.
#[test]
fn a_transfer_reads_lines_from_before_what_the_rsp_has_not_reached() {
    let mut ram: Vec<u8> = (0..64).collect();
    let now = ram.clone();
    let mut fast = FastState::new(crate::GuestTime::from_ticks(0));
    // Line 1 changed twice, and line 2 once between.
    for (entry, (line, old)) in [(1, 0xaa), (2, 0xbb), (1, 0xcc)].into_iter().enumerate() {
        fast.posted[entry] = line;
        fast.posted_old[entry] = [old; 16];
        fast.posts += 1;
    }
    // A later store through the cache waits as well.
    fast.data[1] = 2 | CHANGED | UNWRITTEN;
    fast.unwritten[1] = [0xdd; 16];
    fast.hide(&mut ram, 0x18..0x28);
    assert_eq!(ram[..16], now[..16]);
    assert_eq!(ram[16..32], [0xaa; 16]);
    assert_eq!(ram[32..48], [0xbb; 16]);
    fast.reveal(&mut ram, 0x18..0x28);
    assert_eq!(ram, now);
    fast.show_unwritten(0x10..0x18);
    fast.hide(&mut ram, 0..64);
    assert_eq!(ram[..32], now[..32]);
    assert_eq!(ram[32..48], [0xbb; 16]);
    fast.reveal(&mut ram, 0..64);
    assert_eq!(ram, now);
}

/// Every kept and posted line within a span, and no other, is found wherever
/// the span begins and however long it is.
#[test]
fn a_transfer_finds_all_lines_within_its_span_and_no_others() {
    const LINES: usize = 4 * DATA_LINES;
    const POSTED_BYTES: [u8; 16] = [0xbb; 16];
    let mut rng = Rng(41);
    for _ in 0..if cfg!(miri) { 10 } else { 2000 } {
        let mut fast = FastState::new(crate::GuestTime::from_ticks(0));
        for (index, record) in fast.data.iter_mut().enumerate() {
            let line = index + DATA_LINES * rng.below(4) as usize;
            let flags = rng.pick(&[CHANGED, CHANGED | UNWRITTEN]);
            *record = rng.pick(&[0, (line as u32 + 1) | flags]);
        }
        fast.posts = rng.below(POSTED as u32 + 1);
        for entry in 0..fast.posts as usize {
            let line = rng.below(LINES as u32);
            fast.posted[entry] = rng.pick(&[line, line, line, u32::MAX]);
            fast.posted_old[entry] = POSTED_BYTES;
        }
        // Each record has bytes of its own.
        let kept_bytes = |index: usize| [(index as u16 + 1).to_le_bytes(); 8].concat();
        for (index, kept) in fast.unwritten.iter_mut().enumerate() {
            kept.copy_from_slice(&kept_bytes(index));
        }
        let longest = [64, 0x1000, 16 * LINES][rng.below(3) as usize];
        let start = rng.below(16 * LINES as u32) as usize;
        // It may be empty or go on past the end of RDRAM.
        let span = start..start + rng.below(longest as u32 + 1) as usize;
        let touched = |line: usize| line * 16 < span.end && line * 16 + 16 > span.start;

        let mut ram = vec![0; 16 * LINES];
        fast.hide(&mut ram, span.clone());
        let (data, posted) = (fast.data.clone(), fast.posted.clone());
        let posts = fast.posts as usize;
        for (line, found) in ram.chunks(16).enumerate() {
            let record = data[line % DATA_LINES];
            let kept = record & UNWRITTEN != 0 && record & LINE == line as u32 + 1;
            let expected = if !touched(line) {
                vec![0; 16]
            } else if posted[..posts].contains(&(line as u32)) {
                POSTED_BYTES.to_vec()
            } else if kept {
                kept_bytes(line % DATA_LINES)
            } else {
                vec![0; 16]
            };
            assert_eq!(found, expected, "line {line} of {span:x?}");
        }
        fast.reveal(&mut ram, span.clone());
        assert!(ram.iter().all(|&byte| byte == 0));

        fast.show_unwritten(span.clone());
        for (&before, &after) in data.iter().zip(&fast.data) {
            let shown = before & LINE != 0 && touched((before & LINE) as usize - 1);
            assert_eq!(after, if shown { before & !UNWRITTEN } else { before });
        }
        for (&before, &after) in posted[..posts].iter().zip(&fast.posted) {
            let shown = touched(before as usize);
            assert_eq!(after, if shown { u32::MAX } else { before });
        }
    }
}

/// A cheat's store and an exact CACHE step must reach the kept lines.
#[test]
fn a_host_store_and_an_exact_cache_step_show_a_kept_line() {
    let at = crate::PhysicalAddress(0x2000);
    let address = VirtualAddress(0xffff_ffff_8000_2000);
    let mut machine = Machine::load_kernel_test_program(at, address, &[0; 4]).unwrap();
    let kept = ((0x2000 >> 4) + 1) | CHANGED | UNWRITTEN;
    let mut fast = FastState::new(machine.cpu.time);
    fast.data[0] = kept;
    machine.fast = Some(Box::new(fast));
    let held = |machine: &Machine| machine.fast.as_ref().unwrap().data[0];
    machine.store_for_host(at, &[1; 4], true).unwrap();
    assert_eq!(held(&machine), kept);
    machine.store_for_host(at, &[2; 4], false).unwrap();
    assert_eq!(held(&machine), kept & !UNWRITTEN);
    machine.fast_state().data[0] = kept;
    machine
        .execute_cache(address, 0x19, ExecutionExit::BudgetExhausted)
        .unwrap();
    assert_eq!(held(&machine), kept & !UNWRITTEN);
}

/// Submit the list, start an SP read alongside it and wait on CURRENT.
/// In the control, let the RSP catch up at most two words at a time. No
/// whole lap fits, and only the guest's DPC moves advance the DP until sync.
fn current_wait(commands: &[u64], bytes: u32, padding: usize, tick: u64, stepped: bool) -> Machine {
    let mut machine = Machine::new(VirtualAddress(0));
    machine.dp = Some(Default::default());
    assert!(machine.set_rdp_output(crate::dp::RdpOutput::Host));
    for (dest, command) in machine.ram.as_chunks_mut::<8>().0.iter_mut().zip(commands) {
        *dest = command.to_be_bytes();
    }
    let mut words = vec![
        i(ADDIU, 0, 5, commands.len() as u32 * 8),
        0x4085_4800, // MTC0 r5, DPC_END
        i(ADDIU, 0, 6, bytes - 1),
        0x4086_1000,              // MTC0 r6, SP_RD_LEN
        0x4008_5000,              // MFC0 r8, DPC_CURRENT
        i(5, 8, 5, -2i32 as u32), // Wait until CURRENT reaches END.
        0,
        0x4008_5000,
    ];
    words.extend(std::iter::repeat_n(0, padding));
    words.extend([i(4, 8, 5, (-2 - padding as i32) as u32), 0]); // Wait while equal.
    let mut rsp = crate::rsp::Rsp::default();
    rsp.enable_cpu_clock();
    for (at, word) in (0x0400_1000..).step_by(4).zip(words) {
        assert!(rsp.write_local_word(PhysicalAddress(at), word));
    }
    assert!(rsp.write_reg(PhysicalAddress(0x0404_0010), 5));
    machine.rsp = Some(rsp);
    machine.fast = Some(Box::new(FastState::new(machine.cpu.time)));
    if stepped {
        for at in (3..tick).step_by(3) {
            machine.cpu.time = crate::GuestTime::from_ticks(at);
            machine.run_fast_rsp().unwrap();
            if machine.rdp_output_pending() {
                machine.complete_rdp(&[]).unwrap();
            }
        }
    }
    machine.cpu.time = crate::GuestTime::from_ticks(tick);
    while !machine.sync_fast().unwrap() {
        machine.complete_rdp(&[]).unwrap();
    }
    machine
}

#[test]
fn passed_current_laps_preserve_cmd_busy_across_syncfull() {
    // END at tick 1. SyncFull takes 120 ticks, then two NoOps take 8.
    // The 64-byte DMA adds 16 ticks at 121, moving MI.DP to 137 and
    // CMD_BUSY's fall from 129 to 145. Both must be set at 141.
    let run = |stepped| current_wait(&[0x2900_0000_0000_0000, 0, 0], 64, 0, 141, stepped);
    let stepped = run(true);
    let passed = run(false);
    let status = |machine: &Machine| {
        let dp = machine.dp.as_ref().unwrap();
        assert!(dp.interrupt_pending());
        dp.read(0x0c, machine.cpu.time).unwrap()
    };
    assert_eq!(status(&stepped) & 0x40, 0x40);
    assert_eq!(status(&passed), status(&stepped));
    assert_eq!(passed.state_digest(), stepped.state_digest());
}

#[test]
fn passed_current_laps_match_running_random_programs() {
    const SYNC: u64 = 0x2900_0000_0000_0000;
    const IMAGE: u64 = 0x3d10_0000_0000_1000;
    const LOAD: u64 = 0x3300_0000_0700_0000;
    for seed in [0x2564, 0xd0c0_ffee] {
        let mut rng = Rng(seed);
        for case in 0..10_000 {
            // Vary the SyncFull edges, trailing command and upload work,
            // DMA debt, lap length and the point inside the wait we observe.
            let mut commands = vec![0; rng.below(8) as usize];
            commands.push(SYNC);
            for _ in 0..1 + rng.below(8) {
                match rng.below(6) {
                    0 => commands.push(SYNC),
                    1 => commands.extend([IMAGE, LOAD | u64::from(rng.below(256)) << 12]),
                    2 => commands.push(0x2800_0000_0000_0000),
                    _ => commands.push(0),
                }
            }
            let bytes = 8 * (1 + rng.below(128));
            let padding = rng.below(14) as usize;
            let tick = 100 + rng.next() % 900;
            let run =
                |stepped| current_wait(&commands, bytes, padding, tick, stepped).state_digest();
            assert_eq!(run(false), run(true), "seed {seed:#x} case {case}");
        }
    }
}

/// RSP code that waits for a STATUS bit, and what it then reads, whether its
/// laps pass or the slices are too short for one.
#[test]
fn a_wait_for_a_dpc_status_bit_ends_when_the_bit_changes() {
    const MFC0: u32 = 0x4000_0000;
    const MTC0: u32 = 0x4080_0000;
    for bit in [0x10, 0x40, 0x100] {
        let words = [
            i(ADDIU, 0, 17, 2), // Commands come from DMEM.
            MTC0 | 17 << 16 | 11 << 11,
            i(ADDIU, 0, 4, 0x200),
            i(ADDIU, 0, 5, 0x380),
            // Offer them, then wait while the bit is set.
            MTC0 | 4 << 16 | 8 << 11,
            MTC0 | 5 << 16 | 9 << 11,
            MFC0 | 8 << 16 | 11 << 11,
            i(12, 8, 8, bit),
            i(5, 8, 0, -3i32 as u32),
            0,
            // Note STATUS and CLOCK.
            MFC0 | 9 << 16 | 11 << 11,
            i(0x2b, 18, 9, 0x600),
            MFC0 | 9 << 16 | 12 << 11,
            i(0x2b, 18, 9, 0x604),
            i(ADDIU, 18, 18, 8),
            i(12, 18, 18, 0x1ff),
            0x0800_0004,
            0,
        ];
        let mut rsp = crate::rsp::Rsp::default();
        rsp.enable_cpu_clock();
        let mut write = |at: u32, word| assert!(rsp.write_local_word(PhysicalAddress(at), word));
        for (at, &word) in (0x0400_1000..).step_by(4).zip(&words) {
            write(at, word);
        }
        // Uploads to TMEM from an image, among empty commands.
        for (at, command) in (0x0400_0200..0x0400_0380).step_by(8).zip(0..) {
            let command = match command % 12 {
                0 => 0x3d10_0000_0010_0000,
                1 => 0x3510_0000_0700_0000,
                3 => 0x3300_0000_070f_f100,
                _ => 0_u64,
            };
            write(at, (command >> 32) as u32);
            write(at + 4, command as u32);
        }
        assert!(rsp.write_reg(PhysicalAddress(0x0404_0010), 5));
        let run = |slice: u64| {
            let mut machine = Machine::load_kernel_test_program(
                PhysicalAddress(0x1000),
                VirtualAddress(0xffff_ffff_8000_1000),
                &[0; 64],
            )
            .unwrap();
            machine.dp = Some(crate::dp::Dpc::default());
            assert!(machine.set_rdp_output(crate::dp::RdpOutput::Host));
            machine.cpu_stall = Some(Default::default());
            machine.rsp = Some(rsp.clone());
            machine.fast = Some(Box::new(FastState::new(machine.cpu.time)));
            for tick in (0..=60_000).step_by(slice as usize) {
                machine.cpu.time = crate::GuestTime::from_ticks(tick);
                while !machine.sync_fast().unwrap() {
                    let _ = machine.take_rdp_commands();
                    machine.complete_rdp(&[]).unwrap();
                }
            }
            let noted = machine.rsp.as_ref().unwrap();
            let noted: Vec<_> = (0x0400_0600..0x0400_0800)
                .step_by(4)
                .map(|at| noted.read_local_word(PhysicalAddress(at)))
                .collect();
            (machine.state_digest(), noted)
        };
        // A lap takes six ticks.
        let stepped = run(5);
        let noted = stepped.1[..64].iter();
        assert!(noted.copied().all(|word| word != Some(0)), "{bit:x}");
        for slice in [100, 3_000, 60_000] {
            assert!(run(slice) == stepped, "{bit:x} {slice}");
        }
    }
}

/// Each integer word that is compiled, with operands at the edges of what it
/// treats alike. Random operands seldom meet these.
#[cfg(feature = "compiled-cpu")]
#[test]
fn compiled_words_match_the_exact_step_at_edge_operands() {
    let values = [
        0,
        1,
        2,
        31,
        32,
        0x7fff_ffff,
        0x8000_0000,
        0xffff_ffff,
        0xffff_ffff_8000_0000,
        0xffff_ffff_ffff_8000,
        u64::MAX,
        i64::MAX as u64,
        i64::MIN as u64,
        0x0123_4567_89ab_cdef,
    ];
    let mut words = Vec::new();
    for function in [
        0x04, 0x06, 0x07, 0x14, 0x16, 0x17, 0x20, 0x21, 0x22, 0x23, 0x24, 0x25, 0x26, 0x27, 0x2a,
        0x2b, 0x2d, 0x2f,
    ] {
        words.push(r(function, 5, 6, 7, 0));
        words.push(r(function, 5, 6, 0, 0));
    }
    words.extend((0x18..0x20).map(|function| r(function, 5, 6, 0, 0)));
    words.extend([
        r(0x34, 5, 6, 0, 0),
        r(0x11, 5, 0, 0, 0),
        r(0x13, 5, 0, 0, 0),
    ]);
    words.extend([r(0x10, 0, 0, 7, 0), r(0x12, 0, 0, 7, 0)]);
    for function in [0, 2, 3, 0x38, 0x3a, 0x3b, 0x3c, 0x3e, 0x3f] {
        words.extend([0, 1, 31].map(|shift| r(function, 0, 6, 7, shift)));
    }
    for op in [8, 9, 10, 11, 12, 13, 14, 25] {
        words.extend([0, 1, 0x7fff, 0x8000, 0xffff].map(|value| i(op, 5, 7, value)));
    }
    words.extend([0, 1, 0x7fff, 0x8000].map(|value| i(15, 0, 7, value)));
    // Each branch to its second word, to add 1 or not in the slot.
    let mut branches: Vec<_> = [4, 5, 0x14, 0x15].map(|op| i(op, 5, 6, 3)).to_vec();
    branches.extend([6, 7, 0x16, 0x17].map(|op| i(op, 5, 0, 3)));
    branches.extend([0, 1, 2, 3, 0x10, 0x11, 0x12, 0x13].map(|rt| i(1, 5, rt, 3)));

    let mut code = Vec::new();
    let idle = |at: u32| 2 << 26 | at >> 2 & 0x03ff_ffff;
    for (index, &word) in words.iter().chain(&branches).enumerate() {
        let at = CODE + 0x20 * index as u32;
        let program = if index < words.len() {
            vec![word, idle(at + 4), 0]
        } else {
            let add = i(ADDIU, 7, 7, 1);
            vec![word, add, idle(at + 8), 0, idle(at + 16), 0]
        };
        code.push((at, program));
    }
    let mut first = blank(CODE);
    for (at, words) in &code {
        write(&mut first.ram, *at, words);
    }
    let mut bench = Bench::new();
    let functions: Vec<_> = code.iter().map(|(at, words)| (*at, &words[..])).collect();
    bench.compile(&functions);
    let before = bench.load(&first.ram);
    let mut retired = 0;
    for (at, words) in functions {
        first.pc = at as i32 as u64;
        for a in values {
            for b in values {
                (first.gpr[5], first.gpr[6]) = (a, b);
                (first.hi, first.lo) = (a, b);
                let mut fast = first.clone();
                let (end, count, _) = bench.burst(&mut fast, 1000);
                retired += count as u64;
                let mut exact = first.clone();
                let report = exact.run_exact(count as u64);
                assert_eq!(report.retired, count as u64);
                assert!(fast == exact, "{:08x} of {a:x} and {b:x}", words[0]);
                // An overflow or trap is for the exact step.
                assert!(end == End::Idle || end == End::Step && count == 0);
            }
        }
    }
    let compiled = bench.load(&first.ram) - before;
    assert!(compiled >= retired - 1000, "{compiled} of {retired}");
}

/// Compiled code does each floating-point word itself, and none with a bit
/// set that must be clear.
#[cfg(feature = "compiled-cpu")]
#[test]
fn compiled_floats_are_done_or_left_by_their_encoding() {
    let word = |format: u32, ft: u32, low: u32| 0x11 << 26 | format << 21 | ft << 16 | low;
    let (fs, fd) = (2 << 11, 4 << 6);
    let mut cases = Vec::new();
    for format in [0, 1, 4, 5] {
        cases.push((word(format, 6, fs), &[1, 0x20, 0x400][..]));
    }
    for format in [16, 17] {
        cases.extend((0..4).map(|function| (word(format, 6, fs | fd | function), &[][..])));
        for function in [
            4,
            5,
            6,
            7,
            0x0d,
            0x24,
            if format == 16 { 0x21 } else { 0x20 },
        ] {
            cases.push((word(format, 0, fs | fd | function), &[1 << 16][..]));
        }
        for function in 0x30..0x40 {
            cases.push((word(format, 6, fs | function), &[1 << 6][..]));
        }
    }
    for function in [0x20, 0x21] {
        cases.push((word(20, 0, fs | fd | function), &[1 << 16][..]));
    }
    let mut bench = Bench::new();
    let mut run = |word: u32| {
        let words = [word, 2 << 26 | (CODE + 4) >> 2 & 0x03ff_ffff, 0];
        let mut fast = blank(CODE);
        write(&mut fast.ram, CODE, &words);
        let format = word >> 21 & 31;
        let value = |x: f64| match format {
            16 => u64::from((x as f32).to_bits()),
            17 => x.to_bits(),
            _ => x as u64,
        };
        (fast.fpr[2], fast.fpr[6], fast.gpr[6]) = (value(4.0), value(2.0), 9);
        bench.compile(&[(CODE, &words)]);
        let before = bench.load(&fast.ram);
        let mut exact = fast.clone();
        let (end, count, _) = bench.burst(&mut fast, 1000);
        exact.run_exact(count as u64);
        assert!(fast == exact, "{word:08x}");
        (end, count as u64, bench.load(&fast.ram) - before)
    };
    for (word, clear) in cases {
        let (end, count, compiled) = run(word);
        assert!(
            end == End::Idle && compiled == count,
            "{word:08x} {compiled} {count}"
        );
        for bit in clear {
            let (end, count, _) = run(word | bit);
            assert!(end == End::Step && count == 0, "{word:08x} {bit:x} {count}");
        }
    }
}

/// Addresses that cross 0x8000_0000 are not the extension of their low halves.
#[cfg(feature = "compiled-cpu")]
#[test]
fn compiled_addresses_keep_all_their_bits() {
    let nops = [0; 4];
    let end = 0x7fff_fff0;
    let link = 3 << 26 | 0x0fff_f000 >> 2;
    let (up, past) = (i(4, 0, 0, 0x40), 0x8000_0000);
    let cases: [(u32, [u32; 4], i64, u64, u64); 4] = [
        (
            0x8000_0000,
            [i(4, 0, 0, 0xfff0), 0, 0, 0],
            2,
            0xffff_ffff_7fff_ffc4,
            0,
        ),
        (end, nops, 4, past, 0),
        (end, [up, 0, 0, 0], 2, 0x8000_00f4, 0),
        (end, [0, 0, link, 0], 4, 0x7fff_f000, past),
    ];
    for (at, words, time, pc, returns) in cases {
        for compiles in [false, true] {
            let mut bench = Bench::new();
            let mut probe = blank(at);
            if at == end {
                bench.map[at as usize >> 12] = 0x3000;
                write(&mut probe.ram, 0x3ff0, &words);
            } else {
                write(&mut probe.ram, at, &words);
            }
            if compiles {
                bench.compile(&[(at, &words)]);
            }
            let before = bench.load(&probe.ram);
            let (_, count, _) = bench.burst(&mut probe, time + FILL);
            let compiled = bench.load(&probe.ram) - before;
            assert_eq!(count, time, "{at:x}");
            assert_eq!(compiled, if compiles { count as u64 } else { 0 });
            assert_eq!(
                (probe.pc, probe.gpr[31]),
                (pc, returns),
                "{at:x} {compiles}"
            );
        }
    }
}

/// Compiled code leaves the unusual ones to the interpreter, before any effect.
#[cfg(feature = "compiled-cpu")]
#[test]
fn compiled_cache_operations_match_the_interpreter_at_every_kind_of_address() {
    let at = DATA & 0x1fff_ffff;
    let mapped = 0x0040_0000;
    // Three lines after the first are changed, and their old data waits for
    // the RSP.
    let prepare = |bench: &mut Bench, entry: u32| {
        bench.map[mapped as usize >> 12] = at | entry;
        bench.map[DATA as usize >> 12] = at | entry;
        bench.fetched.fill(0);
        bench.data.fill(0);
        (bench.posts, bench.rsp_runs) = (0, true);
        for index in 0..4 {
            let place = ((at >> 4) + index) as usize % DATA_LINES;
            let changed = if index > 0 { CHANGED | UNWRITTEN } else { 0 };
            bench.data[place] = ((at >> 4) + index + 1) | changed;
            bench.unwritten[place] = [index as u8; 16];
        }
    };
    let extended = |address: u32| address as i32 as u64;
    let addresses = [
        extended(DATA + 16),
        extended(DATA),
        extended(DATA + 16 + (DATA_LINES * DATA_LINE) as u32),
        extended(DATA + 18),
        extended((DATA + 16) | 0x2000_0000),
        u64::from(DATA + 16),
        extended(mapped + 16),
        extended(mapped + 0x1010),
        extended(0x8080_0010),
        // The line of the operation itself.
        extended(CODE),
    ];
    let entries = [
        0,
        NO_WRITE,
        NO_READ,
        NO_READ | GUARD_READ,
        NO_READ | NO_WRITE | UNFILLED,
    ];
    let next = 2 << 26 | (CODE + 20) >> 2 & 0x03ff_ffff;
    for operation in 0..32 {
        let cache = i(0x2f, 1, operation, 0);
        let count = i(ADDIU, 2, 2, 1);
        for words in [
            [cache, count, i(5, 0, 0, 0), 0, 0, next, 0],
            [i(4, 0, 0, 1), cache, count, 0, 0, next, 0],
        ] {
            let mut first = blank(CODE);
            write(&mut first.ram, CODE, &words);
            let (mut compiled, mut interpreted) = (Bench::new(), Bench::new());
            compiled.compile(&[(CODE, &words)]);
            for address in addresses {
                first.gpr[1] = address;
                for (entry, time) in entries
                    .into_iter()
                    .flat_map(|entry| [1, 45, 50, 61, 62, 63, 200].map(|time| (entry, time)))
                {
                    let [with, without] = [&mut compiled, &mut interpreted].map(|bench| {
                        prepare(bench, entry);
                        let mut probe = first.clone();
                        bench.load(&probe.ram);
                        let end = bench.burst(&mut probe, time);
                        let held = (bench.fetched, bench.data, bench.caches().posted);
                        (end, probe.pc, probe.slot, probe.gpr, held)
                    });
                    assert!(
                        with == without,
                        "{operation:x} at {address:x}, page {entry:x}, time {time}: {words:x?}"
                    );
                }
            }
        }
    }
}

/// The words after an operation have taken their time already, so it must know
/// to the clock whether its own is left.
#[cfg(feature = "compiled-cpu")]
#[test]
fn a_compiled_cache_operation_ends_the_burst_where_the_interpreter_does() {
    let count = i(ADDIU, 2, 2, 1);
    for operation in [0x01, 0x19] {
        let next = 2 << 26 | (CODE + 16) >> 2 & 0x03ff_ffff;
        let words = [count, i(0x2f, 1, operation, 0), count, count, next, 0];
        let mut first = blank(CODE);
        write(&mut first.ram, CODE, &words);
        first.gpr[1] = DATA as i32 as u64;
        for time in 1..300 {
            let (mut compiled, mut interpreted) = (Bench::new(), Bench::new());
            compiled.compile(&[(CODE, &words)]);
            let [with, without] = [&mut compiled, &mut interpreted].map(|bench| {
                // Both lines are there, and the data was changed.
                let (code, data) = (CODE & 0x1fff_ffff, DATA & 0x1fff_ffff);
                bench.fetched[(code >> 5) as usize % FETCH_LINES] = (code >> 5) + 1;
                bench.data[(data >> 4) as usize % DATA_LINES] = ((data >> 4) + 1) | CHANGED;
                let mut probe = first.clone();
                bench.load(&probe.ram);
                let end = bench.burst(&mut probe, time);
                (end, probe.pc, probe.gpr, bench.fetched, bench.data)
            });
            assert!(with == without, "{operation:x} for {time}");
        }
    }
}

/// The loop that writes back a range of the data cache, as games run it before
/// every DMA.
#[cfg(feature = "compiled-cpu")]
#[test]
fn a_loop_of_cache_operations_is_compiled_whole() {
    const LINES: u64 = 100;
    let words = [
        i(0x2f, 8, 1, 0),
        r(0x2b, 8, 9, 1, 0),
        i(5, 1, 0, -3i32 as u32),
        i(ADDIU, 8, 8, 16),
        2 << 26 | (CODE + 16) >> 2 & 0x03ff_ffff,
        0,
    ];
    let mut probe = blank(CODE);
    write(&mut probe.ram, CODE, &words);
    probe.gpr[8] = DATA as i32 as u64;
    probe.gpr[9] = probe.gpr[8] + 16 * (LINES - 1);
    let mut compiled = Bench::new();
    compiled.compile(&[(CODE, &words)]);
    let mut ends = Vec::new();
    for mut bench in [Bench::new(), compiled] {
        // Every other line is changed.
        for line in (0..LINES as usize).step_by(2) {
            bench.data[(DATA as usize >> 4) % DATA_LINES + line] =
                (((DATA & 0x1fff_ffff) >> 4) + line as u32 + 1) | CHANGED;
        }
        let mut probe = probe.clone();
        let before = bench.load(&probe.ram);
        let end = bench.burst(&mut probe, 10_000);
        let ran = bench.load(&probe.ram) - before;
        ends.push((end, probe.pc, probe.gpr, bench.data));
        assert_eq!(ran, if ends.len() == 2 { 4 * LINES } else { 0 });
    }
    assert!(ends[0] == ends[1]);
}

#[test]
fn snapshot_at_refused_dma_preserves_cmd_busy() {
    for first_dma in [true, false] {
        // END at tick 1 puts SyncFull at 121 and the last command at 137.
        // Each 64-byte DMA adds 16 ticks to the CMD fall. Either
        // the debt already exists or the refused DMA adds it on retry while
        // the fill is still running.
        let rom = include_bytes!("../../../tests/fixtures/libdragon-ipl3-compat.z64").to_vec();
        let image = crate::CartridgeImage::from_bytes(rom).unwrap();
        let mut machine =
            Machine::load_cartridge_test_program(image, VirtualAddress(0xffff_ffff_b000_0000))
                .unwrap();
        assert!(machine.set_rdp_output(crate::RdpOutput::Host));
        machine.rdp_defer_active = true;
        let commands = [
            0x2900_0000_0000_0000u64, // SyncFull
            0x3f10_000f_0000_2000,    // color at 0x2000
            0x2d00_0000_0004_0010,
            0x2f30_0000_0000_0000,
            0x3605_0028_0000_0000, // fill
        ];
        for (dest, command) in machine.ram.as_chunks_mut::<8>().0.iter_mut().zip(commands) {
            *dest = command.to_be_bytes();
        }
        let mut words = vec![
            i(ADDIU, 0, 5, 40),
            0x4085_4800, // DPC_END
            i(ADDIU, 0, 6, 63),
            if first_dma { 0x4086_1000 } else { 0 }, // SP_RD_LEN or NOP
            i(ADDIU, 0, 7, 0x2000),
            0x4087_0800, // SP_DRAM_ADDR
        ];
        words.resize(94, 0);
        words.push(0x4086_1000); // SP_RD_LEN at tick 141 needs the fill
        let mut rsp = crate::rsp::Rsp::default();
        rsp.enable_cpu_clock();
        for (at, word) in (0x0400_1000..).step_by(4).zip(words) {
            assert!(rsp.write_local_word(PhysicalAddress(at), word));
        }
        assert!(rsp.write_reg(PhysicalAddress(0x0404_0010), 5));
        machine.rsp = Some(rsp);
        machine.fast = Some(Box::new(FastState::new(machine.cpu.time)));
        machine.cpu.time = crate::GuestTime::from_ticks(143);
        assert!(!machine.sync_fast().unwrap());
        assert_eq!(machine.fast_state().rsp_time, 282);
        assert_eq!(
            machine.dp.as_ref().unwrap().owed(),
            if first_dma { 16 } else { 0 }
        );
        machine.complete_rdp(&[]).unwrap();
        let saved = crate::Snapshot::from_bytes(&machine.snapshot_bytes(), &machine).unwrap();
        let resume = |machine: &mut Machine| {
            assert!(machine.sync_fast().unwrap());
            machine
                .dp
                .as_ref()
                .unwrap()
                .read(0x0c, machine.cpu.time)
                .unwrap()
        };
        let status = resume(&mut machine);
        assert_eq!(status & 0x40, 0x40);
        let digest = machine.state_digest();
        machine.restore(&saved);
        assert_eq!(resume(&mut machine), status);
        assert_eq!(machine.state_digest(), digest);
    }
}
