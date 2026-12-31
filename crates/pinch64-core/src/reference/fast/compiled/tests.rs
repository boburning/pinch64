// SPDX-License-Identifier: GPL-3.0-or-later

//! When compiled code is used, and when it is not.

use super::*;

const RAM: usize = 0x8_4000;
const START: u64 = 0xffff_ffff_8008_1000;
const PHYSICAL: usize = 0x8_1000;
/// Its page, as a bit among the pages from a multiple of 64.
const BIT: u64 = 1 << (PHYSICAL / PAGE % 64);
/// `addiu r5, r5, N`, a return and its slot.
const FIRST: [u32; 3] = [0x24a5_0001, 0x03e0_0008, 0];
const OTHER: [u32; 3] = [0x24a5_0002, 0x03e0_0008, 0];

struct Bench {
    ram: Vec<u8>,
    map: Box<[u32; PAGES]>,
    compiled: Compiled,
    code: Code,
}

impl Bench {
    fn new() -> Self {
        Self::in_mode(CpuCompilation::Check)
    }

    fn in_mode(mode: CpuCompilation) -> Self {
        let mut map = vec![NO_READ; PAGES];
        for page in 0..RAM / PAGE {
            map[0x80000 + page] = (page * PAGE) as u32;
        }
        let (compiled, code) = *Compiled::new(mode, RAM).unwrap();
        let mut bench = Self {
            ram: vec![0; RAM],
            map: map.try_into().unwrap(),
            compiled,
            code,
        };
        bench.load(&FIRST);
        bench
    }

    /// As DMA does.
    fn load(&mut self, words: &[u32]) {
        for (index, word) in words.iter().enumerate() {
            self.ram[PHYSICAL + 4 * index..][..4].copy_from_slice(&word.to_be_bytes());
        }
        self.begin(BIT, 0);
    }

    /// With the bits of pages from the multiple of 64 before `PHYSICAL`.
    fn begin(&mut self, moved: u64, closed: u64) {
        const AT: usize = PHYSICAL / PAGE / 64;
        let (mut all_moved, mut guarded) = ([0; AT + 1], [(0, 0); AT + 1]);
        (all_moved[AT], guarded[AT].0) = (moved, closed);
        let Self {
            ram,
            compiled,
            code,
            ..
        } = self;
        compiled.begin(code, ram, &mut all_moved, &guarded);
    }

    fn at(&mut self, pc: u64) -> Option<u32> {
        let found = self.compiled.at(pc, &self.ram, &self.map);
        found.map(|(function, _)| function)
    }

    /// Go there until the function is asked for, and wait for it.
    fn heat(&mut self, pc: u64) {
        for _ in 0..self.compiled.busy() {
            self.compiled.reached(pc, true, &self.ram, &self.map);
        }
        let made = self.compiled.take(&mut self.code, true);
        self.compiled.generation += u32::from(made);
        self.begin(0, 0);
    }
}

#[test]
fn checking_compiles_a_burst_in_place_but_play_uses_the_worker() {
    let mut bench = Bench::new();
    for _ in 0..bench.compiled.busy() {
        bench.compiled.reached(START, true, &bench.ram, &bench.map);
    }
    assert_eq!(bench.at(START), None);
    bench.begin(0, 0);
    assert_eq!(bench.at(START), Some(0));
    assert_eq!(bench.compiled.stats(&bench.code).compilation_ns, 0);

    let mut play = Bench::in_mode(CpuCompilation::On);
    play.heat(START);
    assert_eq!(play.at(START), Some(0));
    assert!(!bench.compiled.worker.threaded());
    assert!(play.compiled.worker.threaded());
}

#[test]
fn a_busy_function_is_compiled_and_used_while_its_words_are_there() {
    let mut bench = Bench::new();
    assert_eq!(bench.at(START), None);
    bench.heat(START);
    assert_eq!(bench.at(START), Some(0));
    // The slot is no place to enter.
    assert_eq!(bench.at(START + 8), None);

    bench.load(&OTHER);
    assert_eq!(bench.at(START), None);
    bench.heat(START);
    assert_eq!(bench.at(START), Some(1));
    bench.load(&FIRST);
    assert_eq!(bench.at(START), Some(0));
    assert_eq!(bench.compiled.stats.functions, 2);
}

/// Without the comparisons in every burst that [`CpuCompilation::Check`] makes.
#[test]
fn a_changed_page_ends_what_is_known_of_its_code() {
    let mut bench = Bench::in_mode(CpuCompilation::On);
    bench.heat(START);
    assert_eq!(bench.at(START), Some(0));
    let known = bench.compiled.generation;
    bench.begin(0, 0);
    bench.load(&FIRST);
    // The page holds the same code.
    assert_eq!(
        (bench.at(START), bench.compiled.generation),
        (Some(0), known)
    );
    bench.load(&OTHER);
    assert_eq!(bench.at(START), None);
    bench.load(&FIRST);
    assert_eq!(bench.at(START), Some(0));
    bench.begin(0, BIT);
    assert_ne!(bench.compiled.generation, known);
}

#[test]
fn a_store_over_code_in_use_ends_its_use() {
    let mut bench = Bench::new();
    bench.heat(START);
    assert!(!bench.compiled.holds(PHYSICAL as u32));
    bench.at(START);
    assert!(bench.compiled.holds(PHYSICAL as u32));
    assert!(!bench.compiled.holds(PHYSICAL as u32 + 0x20));

    bench.compiled.write(PHYSICAL as u32 + 2);
    bench.ram[PHYSICAL + 3] = 9;
    assert_eq!(bench.at(START), None);
}

#[test]
fn code_under_deferred_output_waits() {
    let mut bench = Bench::new();
    bench.heat(START);
    assert_eq!(bench.at(START), Some(0));
    let page = 0x80000 + PHYSICAL / PAGE;
    bench.map[page] |= NO_READ;
    bench.begin(0, BIT);
    assert_eq!(bench.at(START), None);
    bench.map[page] &= !NO_READ;
    bench.begin(0, 0);
    assert_eq!(bench.at(START), Some(0));
}

/// The page is as it was when all code was freed, but was open in between.
#[test]
fn code_that_waited_when_all_was_freed_waits_again() {
    let mut bench = Bench::in_mode(CpuCompilation::On);
    bench.heat(START);
    assert_eq!(bench.at(START), Some(0));
    let page = 0x80000 + PHYSICAL / PAGE;
    for closed in [true, false, true] {
        bench.map[page] = PHYSICAL as u32 | if closed { NO_READ } else { 0 };
        bench.begin(0, if closed { BIT } else { 0 });
        if closed {
            assert_eq!(bench.at(START), None);
            bench.compiled.clear();
            bench.code.clear();
        } else {
            bench.heat(START);
            assert_eq!(bench.at(START), Some(0));
        }
    }
}

#[test]
fn mapped_code_is_found_in_the_page_that_is_mapped() {
    let pc = 0x0040_0000;
    let mut bench = Bench::new();
    let page = pc as usize / PAGE;
    bench.map[page] = PHYSICAL as u32;
    bench.heat(pc);
    assert_eq!(bench.at(pc), Some(0));
    bench.map[page] = 0x2000;
    assert_eq!(bench.at(pc), None);
    bench.map[page] = PHYSICAL as u32;
    assert_eq!(bench.at(pc), Some(0));
}

#[test]
fn an_address_that_nothing_compiles_is_asked_for_less_and_less() {
    // SYSCALL, which the interpreter leaves to the exact step.
    let mut bench = Bench::new();
    bench.load(&[0x0c, 0x0c, 0x0c]);
    for _ in 0..16 {
        bench.heat(START);
    }
    let stats = &bench.compiled.stats;
    assert_eq!((stats.functions, stats.requests), (0, stats.declined));
    // After 1, 2 and 4 times the usual transfers, and 4 from then on.
    assert_eq!(stats.requests, 5);
}

#[test]
fn too_much_machine_code_is_freed_and_compiled_again() {
    let mut bench = Bench::new();
    bench.heat(START);
    bench.at(START);
    bench.compiled.most_code = bench.code.bytes();
    bench.load(&OTHER);
    bench.heat(START);
    assert_eq!(bench.compiled.stats.cleared, 1);
    assert_eq!(bench.at(START), Some(0));
    bench.load(&FIRST);
    assert_eq!(bench.at(START), None);
    bench.heat(START);
    assert_eq!(bench.at(START), Some(0));
    assert_eq!(bench.compiled.stats.cleared, 2);
    assert_eq!(bench.compiled.stats.functions, 3);
}
