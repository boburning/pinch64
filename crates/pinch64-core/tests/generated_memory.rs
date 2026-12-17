// SPDX-License-Identifier: GPL-3.0-or-later

//! Fixed-seed generated sequences of CPU loads, stores, left/right merges
//! and data-cache operations through cached (kseg0) and uncached (kseg1)
//! aliases.
//!
//! Each sequence runs against an independent model of big-endian RAM and
//! the VR4300 data cache from NEC U10504EJ7V0UM00: 8 KiB, direct-mapped,
//! 16-byte lines indexed by virtual address bits 12..4 and tagged by the
//! physical address (§11.2), write-back with allocation on a store miss
//! (§11.3.2), and uncached accesses that neither read nor update the
//! cache. The merge lanes follow the chapter 16 big-endian tables; a
//! partial LWR keeps the register's upper word, and every other word load
//! sign-extends (the console table in nemu64-test `9a8b9f7`
//! `src/tests/tlb64/mod.rs`, `lwr`). The CACHE operations follow the
//! chapter 16 CACHE table and the console cases in nemu64-test
//! `src/tests/cop0/dcache_cache.rs`: Index Write Back Invalidate selects
//! the line by index alone, the Hit operations by tag, and Hit Write Back
//! leaves a written line clean. CACHE operands are word-aligned anywhere
//! in the line; a misaligned operand raises an address error (nemu64-test
//! `UnalignedCacheData`, directed in `reference_dcache.rs`). All CACHE
//! operands use the kseg0 alias.
//!
//! The model starts with every line invalid, as the test harness's data
//! cache does. On the console the cache is undefined until the boot code
//! initializes it.
//!
//! Two 256-byte windows 8 KiB apart share their cache indices, so lines
//! hit, miss and evict each other's dirty data. Every loaded value is
//! logged through an uncached store. The checks compare the log, the
//! registers and RAM before the final write-back, and RAM after it, in
//! both engines.
//!
//! Out of scope here, and directed elsewhere: DMA against dirty or stale
//! lines (`pi_dma.rs`, `sp_dma.rs`), faulting accesses inside a sequence,
//! Create Dirty Exclusive and the tag operations, LL/SC, COP1 loads and
//! stores, TLB-mapped and XKPHYS accesses and virtual-index synonyms.

use pinch64_core::{ExecutionExit, Machine, PhysicalAddress, RunRequest, VirtualAddress};
use proptest::prelude::*;
use proptest::test_runner::{Config, RngAlgorithm, RngSeed, TestCaseError, TestRunner};

const ENTRY: u64 = 0xffff_ffff_a000_1000;
const RAM: usize = 0x4000;
/// Physical windows that share every cache index.
const WINDOWS: [u32; 2] = [0x0400, 0x2400];
const WINDOW_BYTES: u32 = 0x100;
const SOURCES: usize = 0x0c00;
const LOG: usize = 0x3000;
const OPERATIONS: usize = 64;
const CASES: u32 = 96;

const T0: u32 = 8; // kseg0 base
const T1: u32 = 9; // kseg1 base
const S0: u32 = 16; // load destination
/// Store sources: six fixed values and the latest load.
const STORE_SOURCES: [u32; 7] = [10, 11, 12, 13, 14, 15, S0];

const SETUP: [u32; 7] = [
    0x400a_8000, // mfc0 t2, Config
    0x394a_0001, // xori t2, t2, 1 (K0=3: kseg0 cacheable)
    0x408a_8000, // mtc0 t2, Config
    0,
    0,
    0x3c08_8000, // lui t0, $8000
    0x3c09_a000, // lui t1, $a000
];

#[derive(Clone, Copy, Debug)]
enum Width {
    Byte,
    Half,
    Word,
    Double,
}

impl Width {
    fn bytes(self) -> u32 {
        match self {
            Self::Byte => 1,
            Self::Half => 2,
            Self::Word => 4,
            Self::Double => 8,
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum Merge {
    WordLeft,
    WordRight,
    DoubleLeft,
    DoubleRight,
}

impl Merge {
    fn bytes(self) -> u32 {
        match self {
            Self::WordLeft | Self::WordRight => 4,
            Self::DoubleLeft | Self::DoubleRight => 8,
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum CacheOp {
    IndexWriteBackInvalidate,
    HitInvalidate,
    HitWriteBackInvalidate,
    HitWriteBack,
}

#[derive(Clone, Copy, Debug)]
enum Operation {
    Load { width: Width, signed: bool },
    Store { width: Width, source: u32 },
    MergeLoad { merge: Merge, initial: u32 },
    MergeStore { merge: Merge, source: u32 },
    Cache(CacheOp),
}

#[derive(Clone, Copy, Debug)]
struct Access {
    operation: Operation,
    cached: bool,
    address: u32,
}

fn access() -> impl Strategy<Value = Access> {
    let width = prop_oneof![
        Just(Width::Byte),
        Just(Width::Half),
        Just(Width::Word),
        Just(Width::Double)
    ];
    let merge = prop_oneof![
        Just(Merge::WordLeft),
        Just(Merge::WordRight),
        Just(Merge::DoubleLeft),
        Just(Merge::DoubleRight)
    ];
    let cache = prop_oneof![
        Just(CacheOp::IndexWriteBackInvalidate),
        Just(CacheOp::HitInvalidate),
        Just(CacheOp::HitWriteBackInvalidate),
        Just(CacheOp::HitWriteBack)
    ];
    let source = prop::sample::select(STORE_SOURCES.as_slice());
    let operation = prop_oneof![
        4 => (width.clone(), any::<bool>())
            .prop_map(|(width, signed)| Operation::Load { width, signed }),
        4 => (width, source.clone()).prop_map(|(width, source)| Operation::Store { width, source }),
        2 => (merge.clone(), source.clone())
            .prop_map(|(merge, initial)| Operation::MergeLoad { merge, initial }),
        2 => (merge, source).prop_map(|(merge, source)| Operation::MergeStore { merge, source }),
        1 => cache.prop_map(Operation::Cache),
    ];
    (
        operation,
        prop::bool::weighted(0.7),
        0..2usize,
        0..WINDOW_BYTES,
    )
        .prop_map(|(operation, cached, window, offset)| {
            let alignment = match operation {
                Operation::Load { width, .. } | Operation::Store { width, .. } => width.bytes(),
                Operation::MergeLoad { .. } | Operation::MergeStore { .. } => 1,
                Operation::Cache(_) => 4,
            };
            let cached = cached || matches!(operation, Operation::Cache(_));
            Access {
                operation,
                cached,
                address: WINDOWS[window] + offset / alignment * alignment,
            }
        })
}

fn i_type(opcode: u32, base: u32, rt: u32, offset: u32) -> u32 {
    opcode << 26 | base << 21 | rt << 16 | offset
}

/// The program, and the index after each load at which it logs S0.
fn program(accesses: &[Access]) -> (Vec<u32>, usize) {
    let mut words = SETUP.to_vec();
    for (index, register) in (10..16).enumerate() {
        words.push(i_type(0x37, T1, register, (SOURCES + 8 * index) as u32)); // ld
    }
    let mut logged = 0;
    for access in accesses {
        let base = if access.cached { T0 } else { T1 };
        let at = access.address;
        let mut log = |words: &mut Vec<u32>| {
            words.push(i_type(0x3f, T1, S0, (LOG + 8 * logged) as u32)); // sd s0
            logged += 1;
        };
        match access.operation {
            Operation::Load { width, signed } => {
                let opcode = match (width, signed) {
                    (Width::Byte, true) => 0x20,
                    (Width::Byte, false) => 0x24,
                    (Width::Half, true) => 0x21,
                    (Width::Half, false) => 0x25,
                    (Width::Word, true) => 0x23,
                    (Width::Word, false) => 0x27,
                    (Width::Double, _) => 0x37,
                };
                words.push(i_type(opcode, base, S0, at));
                log(&mut words);
            }
            Operation::Store { width, source } => {
                let opcode = match width {
                    Width::Byte => 0x28,
                    Width::Half => 0x29,
                    Width::Word => 0x2b,
                    Width::Double => 0x3f,
                };
                words.push(i_type(opcode, base, source, at));
            }
            Operation::MergeLoad { merge, initial } => {
                if initial != S0 {
                    words.push(initial << 21 | S0 << 11 | 0x2d); // daddu s0, initial, zero
                }
                let opcode = match merge {
                    Merge::WordLeft => 0x22,
                    Merge::WordRight => 0x26,
                    Merge::DoubleLeft => 0x1a,
                    Merge::DoubleRight => 0x1b,
                };
                words.push(i_type(opcode, base, S0, at));
                log(&mut words);
            }
            Operation::MergeStore { merge, source } => {
                let opcode = match merge {
                    Merge::WordLeft => 0x2a,
                    Merge::WordRight => 0x2e,
                    Merge::DoubleLeft => 0x2c,
                    Merge::DoubleRight => 0x2d,
                };
                words.push(i_type(opcode, base, source, at));
            }
            Operation::Cache(op) => {
                let code = match op {
                    CacheOp::IndexWriteBackInvalidate => 0x01,
                    CacheOp::HitInvalidate => 0x11,
                    CacheOp::HitWriteBackInvalidate => 0x15,
                    CacheOp::HitWriteBack => 0x19,
                };
                words.push(i_type(0x2f, base, code, at));
            }
        }
    }
    let flush = words.len();
    for line in (0..WINDOW_BYTES).step_by(16) {
        // cache Index_Write_Back_Invalidate_D for each shared index
        words.push(i_type(0x2f, T0, 0x01, WINDOWS[0] + line));
    }
    words.push(0);
    (words, flush)
}

#[derive(Clone, Copy, Default)]
struct Line {
    valid: bool,
    dirty: bool,
    /// Physical address of the line.
    tag: u32,
    data: [u8; 16],
}

/// RAM, the data cache and the registers that the sequence uses.
struct Model {
    ram: Vec<u8>,
    lines: [Line; 512],
    registers: [u64; 32],
    log: Vec<u64>,
}

impl Model {
    fn index(address: u32) -> usize {
        (address as usize >> 4) & 511
    }

    fn write_back(&mut self, index: usize) {
        let line = self.lines[index];
        if line.valid && line.dirty {
            let at = line.tag as usize;
            self.ram[at..at + 16].copy_from_slice(&line.data);
        }
        self.lines[index].dirty = false;
    }

    /// The cached line holding `address`, filled on a miss after writing
    /// back a dirty victim.
    fn line(&mut self, address: u32) -> &mut Line {
        let index = Self::index(address);
        let tag = address & !15;
        if !(self.lines[index].valid && self.lines[index].tag == tag) {
            self.write_back(index);
            let mut data = [0; 16];
            data.copy_from_slice(&self.ram[tag as usize..tag as usize + 16]);
            self.lines[index] = Line {
                valid: true,
                dirty: false,
                tag,
                data,
            };
        }
        &mut self.lines[index]
    }

    fn read(&mut self, cached: bool, address: u32, length: u32) -> Vec<u8> {
        let start = address as usize;
        if cached {
            let offset = start & 15;
            self.line(address).data[offset..offset + length as usize].to_vec()
        } else {
            self.ram[start..start + length as usize].to_vec()
        }
    }

    fn write(&mut self, cached: bool, address: u32, bytes: &[u8]) {
        let start = address as usize;
        if cached {
            let line = self.line(address);
            line.data[start & 15..(start & 15) + bytes.len()].copy_from_slice(bytes);
            line.dirty = true;
        } else {
            self.ram[start..start + bytes.len()].copy_from_slice(bytes);
        }
    }

    fn step(&mut self, access: &Access) {
        let Access {
            operation,
            cached,
            address,
        } = *access;
        match operation {
            Operation::Load { width, signed } => {
                let bytes = self.read(cached, address, width.bytes());
                let mut value = bytes
                    .iter()
                    .fold(0u64, |value, &byte| value << 8 | u64::from(byte));
                let bits = 8 * width.bytes();
                if signed && bits < 64 {
                    value = ((value << (64 - bits)) as i64 >> (64 - bits)) as u64;
                }
                self.registers[S0 as usize] = value;
                self.log.push(value);
            }
            Operation::Store { width, source } => {
                let bytes = self.registers[source as usize].to_be_bytes();
                self.write(cached, address, &bytes[8 - width.bytes() as usize..]);
            }
            Operation::MergeLoad { merge, initial } => {
                let size = merge.bytes() as usize;
                let aligned = address & !(merge.bytes() - 1);
                let memory = self.read(cached, aligned, merge.bytes());
                let k = (address - aligned) as usize;
                let old = self.registers[initial as usize];
                let mut register = old.to_be_bytes();
                let lanes = &mut register[8 - size..];
                match merge {
                    Merge::WordLeft | Merge::DoubleLeft => {
                        lanes[..size - k].copy_from_slice(&memory[k..]);
                    }
                    Merge::WordRight | Merge::DoubleRight => {
                        lanes[size - 1 - k..].copy_from_slice(&memory[..=k]);
                    }
                }
                let mut value = u64::from_be_bytes(register);
                let whole_word_sign = match merge {
                    Merge::WordLeft => true,
                    Merge::WordRight => k == 3,
                    _ => false,
                };
                if whole_word_sign {
                    value = value as u32 as i32 as u64;
                } else if matches!(merge, Merge::WordRight) {
                    value = old & !0xffff_ffff | value & 0xffff_ffff;
                }
                self.registers[S0 as usize] = value;
                self.log.push(value);
            }
            Operation::MergeStore { merge, source } => {
                let size = merge.bytes() as usize;
                let aligned = address & !(merge.bytes() - 1);
                let k = (address - aligned) as usize;
                let register = self.registers[source as usize].to_be_bytes();
                let lanes = &register[8 - size..];
                match merge {
                    Merge::WordLeft | Merge::DoubleLeft => {
                        self.write(cached, address, &lanes[..size - k]);
                    }
                    Merge::WordRight | Merge::DoubleRight => {
                        self.write(cached, aligned, &lanes[size - 1 - k..]);
                    }
                }
            }
            Operation::Cache(op) => {
                let index = Self::index(address);
                let hit = self.lines[index].valid && self.lines[index].tag == address & !15;
                match op {
                    CacheOp::IndexWriteBackInvalidate => {
                        self.write_back(index);
                        self.lines[index].valid = false;
                    }
                    CacheOp::HitInvalidate if hit => self.lines[index].valid = false,
                    CacheOp::HitWriteBackInvalidate if hit => {
                        self.write_back(index);
                        self.lines[index].valid = false;
                    }
                    CacheOp::HitWriteBack if hit => self.write_back(index),
                    _ => {}
                }
            }
        }
    }
}

fn runner(seed: u64) -> TestRunner {
    TestRunner::new(Config {
        cases: CASES,
        failure_persistence: None,
        rng_algorithm: RngAlgorithm::ChaCha,
        rng_seed: RngSeed::Fixed(seed),
        ..Config::default()
    })
}

fn observe(machine: &Machine) -> (Vec<u8>, Vec<u64>) {
    let ram = machine
        .observe_bytes(PhysicalAddress(0), RAM)
        .unwrap()
        .to_vec();
    let registers = machine.observe_cpu().registers().to_vec();
    (ram, registers)
}

fn check(accesses: &[Access], fill: &[u8]) -> Result<(), TestCaseError> {
    let (words, flush) = program(accesses);
    let mut image = vec![0; RAM];
    for (target, word) in image[0x1000..]
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .zip(&words)
    {
        *target = word.to_be_bytes();
    }
    let mut fill = fill.iter().copied().cycle();
    for window in WINDOWS {
        for byte in &mut image[window as usize..(window + WINDOW_BYTES) as usize] {
            *byte = fill.next().unwrap();
        }
    }
    for byte in &mut image[SOURCES..SOURCES + 48] {
        *byte = fill.next().unwrap();
    }

    let mut model = Model {
        ram: image.clone(),
        lines: [Line::default(); 512],
        registers: [0; 32],
        log: Vec::new(),
    };
    for (index, register) in (10..16).enumerate() {
        let at = SOURCES + 8 * index;
        model.registers[register] = u64::from_be_bytes(image[at..at + 8].try_into().unwrap());
    }
    for access in accesses {
        model.step(access);
    }
    for (index, value) in model.log.iter().enumerate() {
        let at = LOG + 8 * index;
        model.ram[at..at + 8].copy_from_slice(&value.to_be_bytes());
    }
    let before_flush = model.ram.clone();
    for line in (0..WINDOW_BYTES).step_by(16) {
        model.step(&Access {
            operation: Operation::Cache(CacheOp::IndexWriteBackInvalidate),
            cached: true,
            address: WINDOWS[0] + line,
        });
    }

    let mut observations = Vec::new();
    for integer_ir in [false, true] {
        let mut machine =
            Machine::load_kernel_test_program(PhysicalAddress(0), VirtualAddress(ENTRY), &image)
                .unwrap();
        let mut phase = Vec::new();
        for stop in [flush, words.len() - 1] {
            let request = RunRequest {
                instruction_budget: words.len() as u64,
                stop_at: Some(VirtualAddress(ENTRY + 4 * stop as u64)),
                event_at: None,
            };
            if integer_ir {
                let report = machine.run_integer_ir(request);
                prop_assert_eq!(report.run.exit, ExecutionExit::ReachedPc);
                prop_assert_eq!(report.ir_retired, report.run.retired);
            } else {
                prop_assert_eq!(machine.run(request).exit, ExecutionExit::ReachedPc);
            }
            phase.push(observe(&machine));
        }
        observations.push((phase, machine.state_digest()));
    }
    let ir = observations.pop().unwrap();
    let (reference, digest) = observations.pop().unwrap();
    prop_assert!(ir.0 == reference && ir.1 == digest, "engines disagree");

    let (ram, registers) = &reference[0];
    for (index, expected) in model.log.iter().enumerate() {
        let at = LOG + 8 * index;
        let actual = u64::from_be_bytes(ram[at..at + 8].try_into().unwrap());
        prop_assert_eq!(actual, *expected, "load {} of {:#?}", index, accesses);
    }
    for register in (10..16).chain([S0 as usize]) {
        prop_assert_eq!(
            registers[register],
            model.registers[register],
            "r{}",
            register
        );
    }
    for (name, actual, expected) in [
        ("before the final write-back", ram, &before_flush),
        ("after the final write-back", &reference[1].0, &model.ram),
    ] {
        if let Some(at) = (0..RAM).find(|&at| actual[at] != expected[at]) {
            prop_assert!(
                false,
                "RAM {} differs first at {:#06x}: {:02x} != {:02x}; {:#?}",
                name,
                at,
                actual[at],
                expected[at],
                accesses
            );
        }
    }
    Ok(())
}

#[test]
fn generated_accesses_follow_the_write_back_cache_model() {
    runner(0x5ca1_ab1e)
        .run(
            &(
                prop::collection::vec(access(), 1..=OPERATIONS),
                prop::collection::vec(any::<u8>(), 64),
            ),
            |(accesses, fill)| check(&accesses, &fill),
        )
        .unwrap();
}
