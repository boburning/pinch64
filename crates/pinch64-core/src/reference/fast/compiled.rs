// SPDX-License-Identifier: GPL-3.0-or-later

//! Compiled CPU functions beside the interpreter of [`super::burst`], and
//! which to compile. All of it is host state: with or without it, and however
//! late a function is ready, the guest does the same.
//!
//! Each transfer to an address without compiled code counts there. A busy
//! address asks for the function around it, which another thread compiles from
//! a copy of its words. Bursts take finished functions up as they begin.
//!
//! A function runs only while RDRAM holds the words that it was made from.
//! They are compared when it is first used, and again after anything has
//! written to one of its pages. Compiled code never writes to a line of code
//! in use, and leaves such a store to the interpreter.

use super::burst::{NO_READ, PAGES};
use pinch64_native::cpu::{Code, Function, reach};
use std::collections::{BTreeMap, HashMap};
use std::hash::{BuildHasher, BuildHasherDefault, Hasher, RandomState};
use worker::{Job, Worker};

#[cfg(test)]
mod tests;
mod worker;

const PAGE: usize = 4096;
/// Bytes in a line of the instruction cache, the unit in which stores look for
/// code.
const LINE: usize = 32;
const WAYS: usize = 8192;
/// Transfers to an address before its function is asked for. Compiling a word
/// takes a Steam Deck about 45 us, and compiled code saves it 1.5 to 3.5 ns an
/// instruction, so most code never earns back the time to compile it. In the
/// first half to two minutes of six commercial games this compiles 30 to 53% of
/// the words that 2,000 transfers would, which run 72 to 97% of the
/// instructions.
const BUSY: u16 = 16_000;
/// An address whose code can't be compiled counts for up to this many times
/// longer, as a power of two, before each next try.
const MOST_PATIENCE: u16 = 2;
/// How far before a busy address its function can begin.
const LOOK_BACK: u32 = 4 * 1000;
/// Versions of the code at one start. Data that keeps changing would otherwise
/// be compiled for as long as the guest runs. One commercial game loaded 14
/// pieces of code at one address in two minutes, so leave ample room.
const VERSIONS: usize = 128;
/// Bytes of machine code at which all of it is freed and choosing begins
/// again. The most seen in ten minutes of a commercial game is 15 MB.
const MOST_CODE: usize = 48 << 20;

/// Host policy for [`crate::Machine::set_cpu_compilation`].
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum CpuCompilation {
    /// Interpret every CPU word.
    #[default]
    Off,
    /// Compile what is busy on another thread.
    On,
    /// For tests and training: compile sooner, in place, and compare each function's
    /// words with RDRAM in every burst. Panics if a change went unseen.
    Check,
}

/// What compiled CPU code did. The guest cannot tell.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
#[non_exhaustive]
pub struct CpuCompilationStats {
    /// Functions and guest words compiled, and the bytes of machine code now
    /// in memory.
    pub functions: u64,
    pub words: u64,
    pub code_bytes: u64,
    /// Time that the compiler's thread was busy.
    pub compilation_ns: u64,
    /// Guest instructions that compiled code completed.
    pub instructions: u64,
    /// Busy addresses looked at, and how many of them gave no new function.
    pub requests: u64,
    pub declined: u64,
    /// How often all machine code was freed because there was too much.
    pub cleared: u64,
    /// Why no more can be compiled, if so.
    pub failure: Option<String>,
}

struct Part {
    start: u32,
    /// As RDRAM holds them.
    words: Box<[u8]>,
    /// The generation in which RDRAM last held these words at `first`, or 0.
    seen: u32,
    first: u32,
}

/// What is known of an address that control went to.
#[derive(Clone, Copy)]
struct Way {
    pc: u32,
    /// In which the rest was true, but for `heat` and `patience`.
    generation: u32,
    /// The function that starts there.
    function: Option<u32>,
    /// The physical page.
    page: u32,
    /// Transfers without compiled code since the last request, to any address
    /// of this way.
    heat: u16,
    patience: u16,
}

const EMPTY: Way = Way {
    // No instruction's address.
    pc: 1,
    generation: 0,
    function: None,
    page: 0,
    heat: 0,
    patience: 0,
};

/// The place of an address in the ways. Code is often a multiple of their size
/// apart.
#[inline(always)]
fn way(pc: u32) -> usize {
    (pc >> 2 ^ pc >> 15) as usize % WAYS
}

/// Hashes an address in the same way in each run, so that training counts stay
/// the same.
#[derive(Default)]
struct Spread(u64);

impl Hasher for Spread {
    fn write(&mut self, _: &[u8]) {
        unreachable!("addresses are u32");
    }

    fn write_u32(&mut self, address: u32) {
        self.0 = u64::from(address).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    }

    fn finish(&self) -> u64 {
        // The table uses the lowest bits, which the product mixes least.
        self.0.rotate_left(32)
    }
}

/// Compiled functions of one machine, whose machine code is in a [`Code`].
pub(crate) struct Compiled {
    mode: CpuCompilation,
    /// Always [`MOST_CODE`] but in tests.
    most_code: usize,
    /// By their numbers there.
    parts: Vec<Part>,
    /// Where control can enter a function in KSEG0, by the physical word, or
    /// at another address: a place in `chain`, plus one.
    entries: Box<[u32]>,
    mapped: HashMap<u32, u32, BuildHasherDefault<Spread>>,
    /// A part and the next place for the same address. Longer parts are first.
    chain: Vec<(u32, u32)>,
    ways: Box<[Way]>,
    /// Goes up when any way may no longer be true.
    generation: u32,
    /// The generation since which the words of a page may differ.
    changed: Box<[u32]>,
    /// A bit for each page where a function was looked for, and for those
    /// among them that deferred RDP output closed to reads.
    pages: Box<[u64]>,
    closed: Box<[u64]>,
    /// The words of `pages` that are not empty, as a bit each. The others are
    /// empty in `closed` too.
    used: u64,
    /// A bit for each page where a function's words were not found.
    absent: Box<[u64]>,
    /// Whether a line holds code that was found valid since its page changed,
    /// and what such lines hold.
    lines: Box<[bool]>,
    /// Such a line was added since the last [`Self::takes_lines`].
    took_lines: bool,
    held: Box<[u8]>,
    /// A bit for each word that was called, by its address without the top.
    called: Box<[u64]>,
    /// Hashes of what was asked for, by its start.
    // Random table probes here would change training counts.
    asked: BTreeMap<u32, Vec<u64>>,
    hasher: RandomState,
    worker: Worker,
    pub stats: CpuCompilationStats,
}

impl Compiled {
    /// `None` if this mode compiles nothing.
    pub fn new(mode: CpuCompilation, ram_bytes: usize) -> Option<Box<(Self, Code)>> {
        if mode == CpuCompilation::Off {
            return None;
        }
        let compiled = Self {
            mode,
            most_code: MOST_CODE,
            parts: Vec::new(),
            entries: vec![0; ram_bytes / 4].into(),
            mapped: HashMap::default(),
            chain: Vec::new(),
            ways: vec![EMPTY; WAYS].into(),
            generation: 1,
            changed: vec![1; ram_bytes / PAGE].into(),
            pages: vec![0; (ram_bytes / PAGE).div_ceil(64)].into(),
            used: 0,
            closed: vec![0; (ram_bytes / PAGE).div_ceil(64)].into(),
            absent: vec![0; (ram_bytes / PAGE).div_ceil(64)].into(),
            lines: vec![false; ram_bytes / LINE].into(),
            took_lines: false,
            held: vec![0; ram_bytes].into(),
            called: vec![0; ram_bytes / 256].into(),
            asked: BTreeMap::new(),
            hasher: RandomState::new(),
            worker: Worker::new(mode == CpuCompilation::Check),
            stats: CpuCompilationStats::default(),
        };
        Some(Box::new((compiled, Code::new(&super::burst::LAYOUT))))
    }

    pub fn mode(&self) -> CpuCompilation {
        self.mode
    }

    /// The counts, with those of the compiler's thread.
    pub fn stats(&self, code: &Code) -> CpuCompilationStats {
        let (compilation_ns, failure) = self.worker.report();
        CpuCompilationStats {
            code_bytes: code.bytes() as u64,
            compilation_ns,
            failure,
            ..self.stats.clone()
        }
    }

    /// Before a burst. `moved`: a bit for each page of RDRAM that anything but
    /// a burst has written since this last cleared the bit, which it does only
    /// near pages where a function was looked for. `guarded`: the same bits for
    /// the pages that must not be read now, and for those that must not be
    /// written.
    pub fn begin(
        &mut self,
        code: &mut Code,
        ram: &[u8],
        moved: &mut [u64],
        guarded: &[(u64, u64)],
    ) {
        let mut stale = self.mode == CpuCompilation::Check;
        if stale || self.worker.ready() {
            stale |= self.take(code, self.mode == CpuCompilation::Check);
        }
        let mut used = self.used;
        while used != 0 {
            let index = used.trailing_zeros() as usize;
            used &= used - 1;
            let pages = self.pages[index];
            let closed = guarded[index].0 & pages;
            stale |= std::mem::replace(&mut self.closed[index], closed) != closed;
            let mut bits = std::mem::take(&mut moved[index]) & pages;
            while bits != 0 {
                let page = index * 64 + bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if self.absent[index] & 1 << (page % 64) != 0 || !self.unchanged(page, ram) {
                    self.change(page);
                    stale = true;
                }
            }
        }
        if stale {
            self.advance();
        }
    }

    /// Whether a page still holds the code that was found there.
    fn unchanged(&self, page: usize, ram: &[u8]) -> bool {
        let lines = page * (PAGE / LINE)..(page + 1) * (PAGE / LINE);
        let mut code = lines.filter(|&line| self.lines[line]);
        code.all(|line| {
            let bytes = line * LINE..(line + 1) * LINE;
            ram[bytes.clone()] == self.held[bytes]
        })
    }

    /// Take up what the compiler has finished, or with `wait` all that was
    /// asked for.
    #[cold]
    fn take(&mut self, code: &mut Code, wait: bool) -> bool {
        let made = self.worker.take(wait);
        let any = !made.is_empty();
        for batch in made {
            if code.bytes() + batch.bytes() > self.most_code {
                self.clear();
                code.clear();
            }
            for made in code.add(batch) {
                self.add(made.function, &made.entries);
            }
        }
        any
    }

    /// Forget all functions and what was asked for.
    fn clear(&mut self) {
        self.parts.clear();
        self.chain.clear();
        self.mapped.clear();
        self.entries.fill(0);
        self.pages.fill(0);
        self.used = 0;
        self.closed.fill(0);
        self.absent.fill(0);
        self.lines.fill(false);
        self.asked.clear();
        self.ways.fill(EMPTY);
        self.stats.cleared += 1;
    }

    /// Compile the code at an address, and the functions that it calls there.
    #[cfg(test)]
    pub fn compile(&mut self, code: &mut Code, start: u32, words: &[u32]) {
        let live = |pc: u32| words.get((pc.wrapping_sub(start) / 4) as usize).copied();
        let calls = words.iter().filter(|&word| word >> 26 == 3);
        let called = calls.filter_map(|word| reach(start & 0xf000_0000 | word << 6 >> 4, live));
        let mut functions: Vec<_> = called
            .map(|span| Function {
                start: span.start,
                words: span.step_by(4).filter_map(live).collect(),
            })
            .collect();
        functions.push(Function {
            start,
            words: words.to_vec(),
        });
        let made = pinch64_native::cpu::compile(functions, &super::burst::LAYOUT);
        for made in code.add(made.expect("it compiles")) {
            self.add(made.function, &made.entries);
        }
        self.advance();
    }

    /// The next function in the [`Code`].
    fn add(&mut self, function: Function, entries: &[usize]) {
        self.stats.functions += 1;
        self.stats.words += function.words.len() as u64;
        let part = self.parts.len() as u32;
        for &index in entries {
            let pc = function.start + 4 * index as u32;
            let head = if function.mapped() {
                self.mapped.entry(pc).or_default()
            } else {
                &mut self.entries[(pc & 0x1fff_ffff) as usize / 4]
            };
            // The longest first, so that a piece does not hide the whole.
            let (mut before, mut next) = (0, *head);
            while next != 0 {
                let (other, after) = self.chain[next as usize - 1];
                if self.parts[other as usize].words.len() <= 4 * function.words.len() {
                    break;
                }
                (before, next) = (next, after);
            }
            self.chain.push((part, next));
            let place = self.chain.len() as u32;
            if before == 0 {
                *head = place;
            } else {
                self.chain[before as usize - 1].1 = place;
            }
        }
        let words = function.words.iter().flat_map(|word| word.to_be_bytes());
        self.parts.push(Part {
            start: function.start,
            words: words.collect(),
            seen: 0,
            first: 0,
        });
    }

    /// Nothing that a way says holds from here on.
    fn advance(&mut self) {
        self.generation += 1;
        if self.generation == u32::MAX {
            // Begin again, with every function to be compared.
            self.generation = 1;
            self.ways.fill(EMPTY);
            self.changed.fill(1);
            for part in &mut self.parts {
                part.seen = 0;
            }
        }
    }

    /// The words of a page may differ from the next generation on.
    #[cold]
    fn change(&mut self, page: usize) {
        self.changed[page] = self.generation + 1;
        self.absent[page / 64] &= !(1 << (page % 64));
        self.lines[page * (PAGE / LINE)..][..PAGE / LINE].fill(false);
    }

    /// The interpreter is about to write at a physical address.
    #[inline(always)]
    pub fn write(&mut self, at: u32) {
        if self.lines[at as usize / LINE] {
            self.change(at as usize / PAGE);
            self.advance();
        }
    }

    /// Whether the line at a physical address holds code in use.
    #[inline(always)]
    pub fn holds(&self, at: u32) -> bool {
        self.lines[at as usize / LINE]
    }

    /// Whether any more lines hold code in use since this was last asked.
    #[inline(always)]
    pub fn takes_lines(&mut self) -> bool {
        std::mem::take(&mut self.took_lines)
    }

    /// The function to enter at a PC now, and the physical page of the PC.
    #[inline(always)]
    pub fn at(&mut self, pc: u64, ram: &[u8], map: &[u32; PAGES]) -> Option<(u32, u32)> {
        let way = self.ways[way(pc as u32)];
        let entry = map[pc as u32 as usize / PAGE];
        if (way.pc, way.generation) == (pc as u32, self.generation)
            && pc as i32 as u64 == pc
            && (pc as u32 >> 30 == 2 || entry & (!0xfff | NO_READ) == way.page)
        {
            return way.function.map(|function| (function, way.page));
        }
        self.find(pc, ram, map)
    }

    #[inline(never)]
    fn find(&mut self, pc: u64, ram: &[u8], map: &[u32; PAGES]) -> Option<(u32, u32)> {
        let low = pc as u32;
        if low as i32 as u64 != pc || low & 3 != 0 {
            return None;
        }
        let entry = map[low as usize / PAGE];
        if entry & NO_READ != 0 {
            return None;
        }
        let page = entry & !0xfff;
        let mut place = match low >> 29 {
            4 => self.entries[(page | low & 0xfff) as usize / 4],
            5 => return None,
            _ => self.mapped.get(&low).copied().unwrap_or(0),
        };
        let mut found = None;
        while place != 0 {
            let (part, next) = self.chain[place as usize - 1];
            if self.valid(part as usize, page, ram, map) {
                found = Some(part);
                break;
            }
            place = next;
        }
        let way = &mut self.ways[way(low)];
        *way = Way {
            pc: low,
            generation: self.generation,
            function: found,
            page,
            ..*way
        };
        found.map(|function| (function, page))
    }

    /// Whether RDRAM holds the words of a part. `page`: where the page of the
    /// PC is, which for a mapped function is the only one.
    fn valid(&mut self, part: usize, page: u32, ram: &[u8], map: &[u32; PAGES]) -> bool {
        let part = &mut self.parts[part];
        let mapped = part.start >> 30 != 2;
        let first = if mapped {
            page | part.start & 0xfff
        } else {
            part.start & 0x1fff_ffff
        };
        let bytes = first as usize..first as usize + part.words.len();
        let pages = bytes.start / PAGE..bytes.end.div_ceil(PAGE);
        for page in pages.clone() {
            self.pages[page / 64] |= 1 << (page % 64);
            self.used |= 1 << (page / 64);
        }
        // Deferred RDP output may change what is there.
        if !mapped && pages.clone().any(|page| map[0x80000 + page] & NO_READ != 0) {
            return false;
        }
        let known = part.seen != 0
            && part.first == first
            && self.changed[pages.clone()]
                .iter()
                .all(|&at| at <= part.seen);
        if known && self.mode != CpuCompilation::Check {
            return true;
        }
        let same = ram[bytes.clone()] == *part.words;
        assert!(same || !known, "code changed unseen at {:08x}", part.start);
        if !same {
            part.seen = 0;
            for page in pages {
                self.absent[page / 64] |= 1 << (page % 64);
            }
            return false;
        }
        (part.seen, part.first) = (self.generation, first);
        if !known {
            let lines = bytes.start / LINE..bytes.end.div_ceil(LINE);
            let bytes = lines.start * LINE..lines.end * LINE;
            self.held[bytes.clone()].copy_from_slice(&ram[bytes]);
            self.lines[lines].fill(true);
            self.took_lines = true;
        }
        true
    }

    fn busy(&self) -> u16 {
        match self.mode {
            CpuCompilation::Check => BUSY / 64,
            _ => BUSY,
        }
    }

    /// Whether code starts at a PC that control went to. If not, that counts.
    /// `called`: by a call.
    #[inline(always)]
    pub fn reached(&mut self, pc: u64, called: bool, ram: &[u8], map: &[u32; PAGES]) -> bool {
        if self.at(pc, ram, map).is_some() {
            return true;
        }
        let busy = self.busy();
        let way = &mut self.ways[way(pc as u32)];
        way.heat = way.heat.saturating_add(1);
        let heat = way.heat;
        let asks = heat >= busy << way.patience;
        // Once in a while is enough for what is busy.
        if called && heat % 8 == 1 {
            let (word, bit) = self.called_bit(pc as u32);
            self.called[word] |= bit;
        }
        if asks {
            self.ask(pc, ram, map);
        }
        false
    }

    fn called_bit(&self, pc: u32) -> (usize, u64) {
        let word = pc as usize / 4;
        (word / 64 % self.called.len(), 1 << (word % 64))
    }

    #[cold]
    #[inline(never)]
    fn ask(&mut self, pc: u64, ram: &[u8], map: &[u32; PAGES]) {
        self.stats.requests += 1;
        let low = pc as u32;
        let asked = low as i32 as u64 == pc && low >> 29 != 5 && self.choose(low, ram, map);
        self.stats.declined += u64::from(!asked);
        let way = &mut self.ways[way(low)];
        way.heat = 0;
        way.patience = if asked {
            0
        } else {
            (way.patience + 1).min(MOST_PATIENCE)
        };
    }

    /// Ask for the function around an address, or else for the code from there.
    /// Returns whether the compiler has it to do.
    fn choose(&mut self, pc: u32, ram: &[u8], map: &[u32; PAGES]) -> bool {
        let live = |pc: u32| {
            let entry = map[pc as usize / PAGE];
            if entry & NO_READ != 0 {
                return None;
            }
            let at = (entry & !0xfff | pc & 0xfff) as usize;
            Some(u32::from_be_bytes(*ram.get(at..)?.first_chunk()?))
        };
        let least = if pc >> 30 == 2 {
            pc.saturating_sub(LOOK_BACK).max(0x8000_0000)
        } else {
            pc & !0xfff
        };
        let around = (least..=pc)
            .rev()
            .step_by(4)
            .filter(|&start| {
                let (word, bit) = self.called_bit(start);
                self.called[word] & bit != 0
            })
            .take(3)
            .find_map(|start| reach(start, live).filter(|span| span.contains(&pc)));
        for span in [around, reach(pc, live)].into_iter().flatten() {
            let words: Option<Vec<u32>> = span.clone().step_by(4).map(live).collect();
            let Some(words) = words else { continue };
            let function = Function {
                start: span.start,
                words,
            };
            let hash = self.hasher.hash_one(&function);
            let versions = self.asked.entry(span.start).or_default();
            if versions.contains(&hash) {
                // It waits, or was compiled and its words may be back.
                if self.worker.ask_again(hash) {
                    return true;
                }
                self.advance();
                if self.at(pc as i32 as u64, ram, map).is_some() {
                    return true;
                }
                continue;
            }
            // Only if the interpreter doesn't have to run the word at PC.
            let index = (pc - span.start) as usize / 4;
            if self.worker.failed()
                || versions.len() >= VERSIONS
                || pinch64_native::cpu::entries(&function)
                    .binary_search(&index)
                    .is_err()
            {
                continue;
            }
            versions.push(hash);
            self.worker.ask(Job {
                hash,
                asks: 1,
                function,
            });
            return true;
        }
        false
    }
}
