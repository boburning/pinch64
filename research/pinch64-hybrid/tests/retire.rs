// SPDX-License-Identifier: GPL-3.0-or-later

//! The retire record under the runtime. Every expected count is worked out
//! here from the guest's words.

use pinch64_core::flat::{
    Contract, DATA_LINES, FETCH_LINES, FlatBurst, FlatEngine, FlatExit, NO_READ, NO_WRITE,
};
use pinch64_core::{ExecutionExit, Machine, RunRequest, VirtualAddress};
use pinch64_hybrid::{Hybrid, Options};

mod image;
use image::{LOAD, image};

const JR_RA: u32 = 0x03e0_0008;
const IDLE: u32 = 0x1000_ffff;
/// The instructions asked for while the record is taken.
const BUDGET: u64 = 100_000;

/// The address of the guest's word `index`.
const fn at(index: u32) -> u32 {
    LOAD + 4 * index
}

fn address(at: u32) -> VirtualAddress {
    VirtualAddress(i64::from(at as i32) as u64)
}

const fn jal(index: u32) -> u32 {
    0x0c00_0000 | (at(index) >> 2) & 0x03ff_ffff
}

/// A branch word `base` at word `from`, to word `to`.
const fn to(base: u32, from: u32, to: u32) -> u32 {
    base | (to.wrapping_sub(from + 1) & 0xffff)
}

/// What the guest's handler runs for one system call: skip it.
const HANDLER: [u32; 5] = [
    0x401a_7000, // 180: mfc0 k0, EPC
    0x275a_0004, // 184: addiu k0, k0, 4
    0x409a_7000, // 188: mtc0 k0, EPC
    0,           // 18c
    0x4200_0018, // 190: eret
];

/// Where the record begins.
const START: u32 = 18;

/// A loop, calls of every kind, a system call and an idle loop. The words
/// before `START` put the handler at the general vector.
fn guest() -> Vec<u32> {
    let mut words = vec![
        0x4080_6000, // mtc0 zero, Status
        0x3c08_a000, // lui t0, 0xa000
    ];
    for (index, word) in HANDLER.iter().enumerate() {
        words.push(0x3c09_0000 | word >> 16); // lui t1, high
        words.push(0x3529_0000 | word & 0xffff); // ori t1, t1, low
        words.push(0xad09_0180 + 4 * index as u32); // sw t1, 0x180+n(t0)
    }
    words.push(0x3c18_a404); // 17: lui t8, 0xa404
    assert_eq!(words.len() as u32, START);
    words.extend([
        0x3410_0005,                   // 18: ori s0, zero, 5
        0x2631_0001,                   // 19: loop: addiu s1, s1, 1
        0x2610_ffff,                   // 20: addiu s0, s0, -1
        to(0x1600_0000, 21, 19),       // 21: bne s0, zero, loop
        0,                             // 22
        jal(46),                       // 23: jal F
        0,                             // 24
        0x3c19_0000 | at(48) >> 16,    // 25: lui t9, high of G
        0x3739_0000 | at(48) & 0xffff, // 26: ori t9, t9, low of G
        0x0320_f809,                   // 27: jalr ra, t9
        0,                             // 28
        to(0x0411_0000, 29, 50),       // 29: bgezal zero, H (taken)
        0,                             // 30
        to(0x0410_0000, 31, 43),       // 31: bltzal zero (not taken)
        0,                             // 32
        to(0x0412_0000, 33, 43),       // 33: bltzall zero (not taken, annulled)
        0x3412_0007,                   // 34: ori s2, zero, 7 (never retires)
        0x3c14_8000,                   // 35: lui s4, 0x8000
        to(0x0692_0000, 36, 52),       // 36: bltzall s4, K (taken)
        0,                             // 37
        jal(46),                       // 38: jal F
        0x8f0b_0010,                   // 39: lw t3, 0x10(t8): SP_STATUS in the slot
        to(0x5220_0000, 40, 43),       // 40: beql s1, zero (not taken: s1 is 5)
        0x3413_0001,                   // 41: ori s3, zero, 1 (never retires)
        0x0000_000c,                   // 42: syscall
        0,                             // 43
        IDLE,                          // 44: b 44
        0,                             // 45
        JR_RA,                         // 46: F
        0,                             // 47
        JR_RA,                         // 48: G
        0,                             // 49
        JR_RA,                         // 50: H
        0,                             // 51
        JR_RA,                         // 52: K
        0,                             // 53
    ]);
    words
}

fn run(machine: &mut Machine, instructions: u64, stop_at: Option<u32>) -> pinch64_core::RunReport {
    machine.run(RunRequest {
        stop_at: stop_at.map(address),
        instruction_budget: instructions,
        event_at: None,
    })
}

/// A machine under the runtime, stopped at guest word `index`.
fn start(words: &[u32], index: u32, options: Options) -> Machine {
    let mut machine = Machine::start_cartridge_ipl3(image(words)).unwrap();
    machine.set_flat_engine(Box::new(Hybrid::new(options)), Contract::default());
    let report = run(&mut machine, 8_000_000, Some(at(index)));
    assert_eq!(report.exit, ExecutionExit::ReachedPc);
    machine
}

/// Ask for `BUDGET` instructions, over as many requests as exceptions make,
/// and return how many ended in one.
fn spend(machine: &mut Machine) -> u32 {
    let (mut total, mut exceptions) = (0, 0);
    while total < BUDGET {
        let report = run(machine, BUDGET - total, None);
        total += report.retired;
        match report.exit {
            ExecutionExit::BudgetExhausted => {}
            ExecutionExit::SoftwareExceptionDelivered { .. } => exceptions += 1,
            exit => panic!("{exit:?}"),
        }
    }
    assert_eq!(total, BUDGET);
    exceptions
}

fn expected(words: &[u32]) -> Vec<(u32, u32, u64)> {
    let mut expected: Vec<(u32, u32, u64)> = Vec::new();
    let mut add = |indices: &[u32], count| {
        expected.extend(
            indices
                .iter()
                .map(|&index| (at(index), words[index as usize], count)),
        );
    };
    add(&[18], 1);
    add(&[19, 20, 21, 22], 5);
    add(&[23, 24, 25, 26, 27, 28, 29, 30, 31, 32, 33], 1);
    add(&[35, 36, 37, 38, 39, 40, 43], 1);
    add(&[46, 47], 2); // F, for the calls at 23 and 38.
    add(&[48, 49, 50, 51, 52, 53], 1);
    expected.extend(
        HANDLER
            .iter()
            .enumerate()
            .map(|(index, &word)| (0x8000_0180 + 4 * index as u32, word, 1)),
    );
    expected.sort_unstable();
    expected
}

#[test]
fn the_record_counts_what_the_runtime_retires() {
    let words = guest();
    let mut machine = start(&words, START, Options::default());
    let mut plain = start(&words, START, Options::default());
    machine.enable_retire_record();
    let before = machine.flat_position().retired;
    let bursts = |machine: &mut Machine| machine.flat_engine().unwrap().1.burst_instructions;
    let engine_before = bursts(&mut machine);
    assert_eq!(spend(&mut machine), 1);
    assert_eq!(spend(&mut plain), 1);
    // The runtime, not the reference loop, ran these.
    assert!(bursts(&mut machine) > engine_before + 30);
    let ran = machine.flat_position().retired - before;
    let record = machine.take_retire_record().unwrap();

    assert_eq!(record.instructions, expected(&words));
    // 1 + 4 * 5 + 11 + 7 + 2 * 2 + 6 + 5.
    assert_eq!(record.retired, 54);
    assert_eq!(ran, 54);
    // F, G, H and K. No untaken branch names word 43.
    assert_eq!(
        record.call_targets,
        [at(46), at(48), at(50), at(52)].map(|at| (at, JR_RA))
    );
    // The idle loop retires nothing, and takes the rest of the request.
    assert_eq!(record.idle, [(at(44), BUDGET - 54)]);
    assert_eq!(record.idle_skipped, BUDGET - 54);
    assert_eq!(machine.state_digest(), plain.state_digest());
}

/// Main calls a countdown twice. The record covers the second call.
fn twice() -> Vec<u32> {
    vec![
        0x4080_6000,            //  0: mtc0 zero, Status
        0x3408_ffff,            //  1: ori t0, zero, 0xffff
        jal(9),                 //  2: jal F
        0,                      //  3
        0x3408_03e8,            //  4: ori t0, zero, 1000
        jal(9),                 //  5: jal F
        0,                      //  6
        IDLE,                   //  7: b 7
        0,                      //  8
        0x2508_ffff,            //  9: F: addiu t0, t0, -1
        to(0x1500_0000, 10, 9), // 10: bne t0, zero, F
        0,                      // 11
        JR_RA,                  // 12
        0,                      // 13
    ]
}

#[test]
fn prepared_code_does_not_run_while_counting() {
    let words = twice();
    let mut machine = start(
        &words,
        0,
        Options {
            prepare: true,
            ..Options::default()
        },
    );
    let hybrid = |machine: &mut Machine| {
        let (engine, _) = machine.flat_engine().unwrap();
        let hybrid = engine.as_any().downcast_mut::<Hybrid>().unwrap();
        hybrid.finish();
        hybrid.counters().native
    };
    // Many requests make enough bursts to install what is prepared.
    for _ in 0..300 {
        run(&mut machine, 200, None);
    }
    hybrid(&mut machine);
    for _ in 0..300 {
        run(&mut machine, 200, None);
    }
    let native = hybrid(&mut machine);
    assert!(native > 0, "the loop is prepared");
    let report = run(&mut machine, 8_000_000, Some(at(4)));
    assert_eq!(report.exit, ExecutionExit::ReachedPc);
    let native = hybrid(&mut machine);
    machine.enable_retire_record();
    spend(&mut machine);
    assert_eq!(hybrid(&mut machine), native);
    let record = machine.take_retire_record().unwrap();
    let count = |index: u32, count| (at(index), words[index as usize], count);
    assert_eq!(
        record.instructions,
        [
            count(4, 1),
            count(5, 1),
            count(6, 1),
            count(9, 1000),
            count(10, 1000),
            count(11, 1000),
            count(12, 1),
            count(13, 1),
        ]
    );
    assert_eq!(record.call_targets, [(at(9), words[9])]);
    assert_eq!(record.idle, [(at(7), BUDGET - 3005)]);
}

/// The engine by itself, one instruction at a time and in one burst. A store
/// that replaces its own word reports the word that ran, and `jalr zero` is
/// no call.
#[test]
fn the_engine_reports_each_word_it_retires() {
    const CODE: u32 = 0x8000_1000;
    const STORE: u32 = 0xad00_0000; // sw zero, 0(t0)
    const JALR_ZERO: u32 = 0x03e0_0009; // jalr zero, ra
    let words = [
        0x0c00_0408,           // 0: jal 8
        0,                     // 1
        to(0x0410_0000, 2, 4), // 2: bltzal zero (not taken)
        0,                     // 3
        IDLE,                  // 4: b 4
        0,                     // 5
        0,                     // 6
        0,                     // 7
        STORE,                 // 8
        JALR_ZERO,             // 9
        0,                     // 10
    ];
    let pc = |index: u32| CODE + 4 * index;
    let expected = [
        (pc(0), words[0], Some(pc(8))),
        (pc(1), 0, None),
        (pc(8), STORE, None),
        (pc(9), JALR_ZERO, None),
        (pc(10), 0, None),
        (pc(2), words[2], None),
        (pc(3), 0, None),
    ];
    for single in [false, true] {
        let mut ram = vec![0; 0x40_0000];
        for (index, word) in words.iter().enumerate() {
            let at = 0x1000 + 4 * index;
            ram[at..at + 4].copy_from_slice(&word.to_be_bytes());
        }
        let mut map = vec![NO_READ | NO_WRITE; 1 << 20];
        map[0x80001] = 0x1000;
        let (mut hidden, mut written) = (vec![0; 0x20_0000], vec![0; 16]);
        let (mut gpr, mut fpr) = ([0; 32], [0; 32]);
        gpr[8] = i64::from(pc(8) as i32) as u64;
        let (mut hi, mut lo, mut fcsr) = (0, 0, 0);
        let (mut fetched, mut data) = ([0; FETCH_LINES], [0; DATA_LINES]);
        let mut engine = Hybrid::new(Options::default());
        let mut reports = Vec::new();
        let mut at = i64::from(CODE as i32) as u64;
        let mut slot = None;
        loop {
            let mut observe = |pc, word, call| reports.push((pc, word, call));
            let mut burst = FlatBurst {
                gpr: &mut gpr,
                fpr: &mut fpr,
                hi: &mut hi,
                lo: &mut lo,
                fcsr: &mut fcsr,
                ram: &mut ram,
                hidden: &mut hidden,
                written: &mut written,
                map: &mut map,
                fill: &mut |_| NO_READ | NO_WRITE,
                clear: &|_, _, _| true,
                pc: at,
                slot,
                left: if single { 1 } else { 1000 },
                fetched: &mut fetched,
                fill_instructions: 0,
                fills: 0,
                data: &mut data,
                data_fill_instructions: 0,
                data_fills: 0,
                stalls: 0,
                inexact_missing: false,
                inexact_reads: 0,
                cop1: false,
                fast_fp: false,
                full_fpr: false,
                single,
                observe: Some(&mut observe),
            };
            let exit = engine.burst(&mut burst);
            (at, slot) = (burst.pc, burst.slot);
            match exit {
                FlatExit::Idle => break,
                FlatExit::Quantum => assert!(single),
                exit => panic!("{exit:?}"),
            }
        }
        assert_eq!(reports, expected, "single: {single}");
        assert_eq!(at as u32, pc(4));
    }
}

#[test]
fn the_runtime_takes_over_while_counting() {
    let words = guest();
    let mut machine = Machine::start_cartridge_ipl3(image(&words)).unwrap();
    machine.set_flat_engine(
        Box::new(Hybrid::new(Options::default())),
        Contract::default(),
    );
    machine.enable_retire_record();
    let report = run(&mut machine, 8_000_000, Some(at(START)));
    assert_eq!(report.exit, ExecutionExit::ReachedPc);
    assert!(machine.flat_engine().unwrap().1.burst_instructions >= u64::from(START));
    let record = machine.take_retire_record().unwrap();
    // The boot code before the guest is counted too. The guest's words up to
    // here are straight-line code.
    let counted: Vec<_> = record
        .instructions
        .into_iter()
        .filter(|&(pc, ..)| (at(0)..at(START)).contains(&pc))
        .collect();
    let once: Vec<_> = (0..START)
        .map(|index| (at(index), words[index as usize], 1))
        .collect();
    assert_eq!(counted, once);
}
