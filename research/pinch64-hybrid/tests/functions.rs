// SPDX-License-Identifier: GPL-3.0-or-later

//! Functions compiled ahead of time, in a whole machine with the guest's own
//! exception handler.

use pinch64_core::flat::{BusLog, Contract, Replay};
use pinch64_core::{ExecutionExit, Machine, RunRequest, VirtualAddress};
use pinch64_hybrid::{Hybrid, Options, build_native, share};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

mod image;
use image::{LOAD, image};
#[path = "image/switching.rs"]
mod switching;
use switching::{switching_answer, switching_guest};

const BOOT: u64 = 8_000_000;

#[derive(Clone, Default)]
struct Shared(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for Shared {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

struct Directory(PathBuf);

impl Drop for Directory {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Compile functions at these addresses with these words.
fn compile(name: &str, functions: &[(u32, &[u32])]) -> Directory {
    let into = Directory(
        PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("functions-{name}-{}", std::process::id())),
    );
    let plan: String = functions
        .iter()
        .map(|(at, words)| {
            let words: Vec<_> = words.iter().map(|word| format!("{word:08x}")).collect();
            format!("{at:08x} {}\n", words.join(","))
        })
        .collect();
    let built = build_native(&plan, &into.0, 2).unwrap();
    assert_eq!(built.functions, functions.len());
    into
}

fn engine(functions: Option<&Directory>) -> Box<Hybrid> {
    Box::new(Hybrid::new(Options {
        functions: functions.map(|from| from.0.clone()),
        ..Options::default()
    }))
}

/// The guest at its first word, after the boot code.
fn start(words: &[u32], functions: Option<&Directory>) -> Machine {
    let mut machine = Machine::start_cartridge_ipl3(image(words)).unwrap();
    machine.set_flat_engine(engine(functions), Contract::default());
    let entry = machine.run(RunRequest {
        stop_at: Some(VirtualAddress(LOAD as i32 as u64)),
        instruction_budget: BOOT,
        event_at: None,
    });
    assert_eq!(entry.exit, ExecutionExit::ReachedPc);
    machine
}

fn run(machine: &mut Machine, instructions: u64) {
    let report = machine.run(RunRequest {
        stop_at: None,
        instruction_budget: instructions,
        event_at: None,
    });
    assert!(
        matches!(
            report.exit,
            ExecutionExit::BudgetExhausted
                | ExecutionExit::SoftwareExceptionDelivered { .. }
                | ExecutionExit::InterruptDelivered
        ),
        "{report:?}"
    );
}

fn register(machine: &Machine, index: u8) -> u32 {
    machine.observe_cpu().register(index).unwrap() as u32
}

/// The number after `name` in a share report.
fn number(report: &str, name: &str) -> u64 {
    let (_, rest) = report.split_once(&format!("\"{name}\":")).unwrap();
    rest.split([',', '}']).next().unwrap().parse().unwrap()
}

fn report(machine: &mut Machine) -> String {
    let at = machine.flat_position();
    let (engine, stats) = machine.flat_engine().unwrap();
    share::report(engine.as_any().downcast_ref().unwrap(), &stats, at).unwrap()
}

/// The guest has a timer interrupt, system calls, SP DMA and an RSP task. The
/// interrupts and the calls leave its one large function at many places, and
/// it goes on from there. Compiled, it runs as interpreted at every request.
#[test]
fn a_compiled_guest_runs_as_the_interpreted_one() {
    let words = switching_guest();
    let functions = compile("switching", &[(LOAD, &words)]);
    let mut machines = [start(&words, None), start(&words, Some(&functions))];
    let logs = [Shared::default(), Shared::default()];
    for (machine, log) in machines.iter_mut().zip(&logs) {
        machine.attach_bus_log(BusLog::new(Box::new(log.clone())));
    }
    let mut request = 0u64;
    while register(&machines[0], 22) != 1 {
        for machine in &mut machines {
            run(machine, 1501 + 137 * (request % 29));
            machine.checkpoint_bus_log();
        }
        request += 1;
        assert_eq!(machines[0].state_digest(), machines[1].state_digest());
        assert_eq!(machines[0].flat_position(), machines[1].flat_position());
    }
    for machine in &mut machines {
        let answer = [16, 23, 21].map(|index| register(machine, index));
        assert_eq!(answer, switching_answer());
        machine.detach_bus_log().unwrap().finish().unwrap();
    }
    let share = report(&mut machines[1]);
    let compiled = number(&share, "compiled");
    assert!(compiled * 10 > number(&share, "retired") * 9, "{share}");
    assert!(number(&share, "one_at_a_time") * 2 < compiled, "{share}");

    // The logs are one log, and compiled code replays it without devices.
    let log = logs[0].0.lock().unwrap().clone();
    assert!(log == *logs[1].0.lock().unwrap());
    let source = Box::new(std::io::Cursor::new(log));
    let mut replay = Replay::new(source, engine(Some(&functions))).unwrap();
    let mut matched = 0;
    while replay
        .next_checkpoint()
        .unwrap_or_else(|why| panic!("{why}"))
        .is_some()
    {
        matched += 1;
    }
    assert_eq!(matched, request + 1);
    let engine: &Hybrid = replay.engine().as_any().downcast_ref().unwrap();
    let counters = engine.counters();
    assert!(counters.native > 50 * counters.interpreted, "{counters:?}");
}

/// Calls F for each count of S1 up to 1,000, then sets S6. F adds 3 to S0
/// and reads SP_STATUS.
fn calling_guest() -> (Vec<u32>, u32) {
    let function = LOAD + 4 * 12;
    let words = vec![
        0x4080_6000, // mtc0 zero, Status
        0x3c18_a404, // lui t8, 0xa404
        0x2410_0000, // addiu s0, zero, 0
        0x2411_0000, // addiu s1, zero, 0
        0x2412_03e8, // addiu s2, zero, 1000
        0x0c00_0000 | (function >> 2) & 0x03ff_ffff,
        0x2631_0001, // addiu s1, s1, 1
        0x1632_fffd, // bne s1, s2, the call
        0,
        0x2416_0001, // addiu s6, zero, 1
        0x1000_ffff, // b .
        0,
        0x2610_0003, // F: addiu s0, s0, 3
        0x8f0b_0010, // lw t3, 0x10(t8)
        0x03e0_0008, // jr ra
        0,
    ];
    (words, function)
}

#[test]
fn a_share_counts_each_function() {
    let (words, function) = calling_guest();
    let functions = compile("share", &[(function, &words[12..])]);
    let mut machine = start(&words, Some(&functions));
    let before = machine.flat_position().retired;
    while register(&machine, 22) != 1 || register(&machine, 17) != 1000 {
        run(&mut machine, 777);
    }
    run(&mut machine, 777);
    assert_eq!(register(&machine, 16), 3000);
    let share = report(&mut machine);
    // F's load takes a reference step. The rest of it is compiled.
    assert_eq!(number(&share, "compiled"), 3 * 1000);
    assert_eq!(number(&share, "stepped_inside"), 1000);
    assert!(
        share.contains(&format!("[{function},16,")) && share.contains(",3000,1000]"),
        "{share}"
    );
    // Six words lead in, less the call, then four a call and one after.
    let retired = machine.flat_position().retired - before;
    assert_eq!(retired, 5 + 1000 * (4 + 4) + 1);
    let parts = [
        "compiled",
        "stepped_inside",
        "stepped_outside",
        "interpreted",
    ];
    let sum: u64 = parts.iter().map(|part| number(&share, part)).sum();
    assert_eq!(sum, number(&share, "retired"));
}

/// The guest writes new code over F. The function was compiled from the old
/// words, so it must not run any more.
#[test]
fn a_function_whose_words_changed_is_interpreted() {
    let (mut words, function) = calling_guest();
    let compiled = words[12..].to_vec();
    // Before the calls: F adds 5.
    let patch = [
        0x3c08_0000 | function >> 16,                // lui t0, high of F
        0x3508_0000 | ((function & 0xffff) + 4 * 5), // ori t0, t0, low of F
        0x3c09_2610,                                 // lui t1, high of the new add
        0x3529_0005,                                 // ori t1, t1, 5
        0xad09_0000,                                 // sw t1, 0(t0)
    ];
    words.splice(5..5, patch);
    let function = function + 4 * patch.len() as u32;
    words[10] = 0x0c00_0000 | (function >> 2) & 0x03ff_ffff;
    let functions = compile("changed", &[(function, &compiled)]);
    let mut machine = start(&words, Some(&functions));
    while register(&machine, 22) != 1 || register(&machine, 17) != 1000 {
        run(&mut machine, 777);
    }
    assert_eq!(register(&machine, 16), 5000);
    assert_eq!(number(&report(&mut machine), "compiled"), 0);
}

/// The guest with `f` as F. F sees S1 go from 1 to 1,000.
fn calling(f: &[u32]) -> (Vec<u32>, u32) {
    let (mut words, function) = calling_guest();
    words.splice(12.., f.iter().copied());
    (words, function)
}

fn until_done(machine: &mut Machine) {
    while register(machine, 22) != 1 || register(machine, 17) != 1000 {
        run(machine, 777);
    }
    run(machine, 777);
}

/// F stores `addiu s0, s0, S1` over a word that it runs next, so S0 ends as
/// the sum of 1 to 1,000. The compiled word adds nothing. It is next in line
/// after the store, or the target of the branch whose slot stores.
#[test]
fn a_function_that_rewrites_its_next_instructions_runs_the_new_ones() {
    let store = 0xad09_0000; // sw t1, 0(t0)
    let next: &[u32] = &[store, 0x2610_0000];
    // b over nothing: the store is its slot.
    let slot: &[u32] = &[0x1000_0001, store, 0x2610_0000];
    for (name, tail) in [("next", next), ("slot", slot)] {
        let function = LOAD + 4 * 12;
        let patched = function + 4 * (4 + tail.len() as u32 - 1);
        let mut f = vec![
            0x3c08_0000 | patched >> 16,    // lui t0
            0x3508_0000 | patched & 0xffff, // ori t0, t0
            0x3c09_2610,                    // lui t1, addiu s0, s0, 0
            0x0131_4825,                    // or t1, t1, s1
        ];
        f.extend(tail);
        f.extend([0x03e0_0008, 0]); // jr ra
        let (words, function) = calling(&f);
        let functions = compile(name, &[(function, &f)]);
        let mut machine = start(&words, Some(&functions));
        until_done(&mut machine);
        assert_eq!(register(&machine, 16), 500_500, "{name}");
        assert!(number(&report(&mut machine), "compiled") > 0, "{name}");
    }
}

/// A build in a directory that holds another plan's libraries runs and counts
/// none of them.
#[test]
fn a_reused_build_directory_has_only_the_last_plan() {
    let (words, function) = calling_guest();
    let functions = compile("reused", &[(function, &words[12..])]);
    // Somewhere that the guest never goes.
    let other = LOAD + 0x1000;
    let line = format!("{other:08x} 03e00008,00000000\n");
    build_native(&line, &functions.0, 2).unwrap();
    let mut machine = start(&words, Some(&functions));
    until_done(&mut machine);
    assert_eq!(register(&machine, 16), 3000);
    let share = report(&mut machine);
    assert_eq!(number(&share, "compiled"), 0);
    assert_eq!(number(&share, "stepped_inside"), 0);
    assert!(!share.contains(&format!("[{function},")), "{share}");
}

/// The engine keeps what it counted, so after a restore the parts are more
/// than what the guest has retired.
#[test]
fn a_share_after_a_restore_is_an_error() {
    let (words, function) = calling_guest();
    let functions = compile("restored", &[(function, &words[12..])]);
    let mut machine = start(&words, Some(&functions));
    let earlier = machine.snapshot();
    until_done(&mut machine);
    report(&mut machine);
    machine.restore(&earlier);
    let at = machine.flat_position();
    let (engine, stats) = machine.flat_engine().unwrap();
    let engine: &Hybrid = engine.as_any().downcast_ref().unwrap();
    assert!(share::report(engine, &stats, at).is_err());
}

/// F was compiled with another immediate than RDRAM holds, so its load takes a
/// reference step outside every function.
#[test]
fn a_step_in_a_function_that_does_not_match_is_outside() {
    let (words, function) = calling_guest();
    let mut other = words[12..].to_vec();
    other[0] = 0x2610_0004; // addiu s0, s0, 4
    let functions = compile("unmatched", &[(function, &other)]);
    let mut machine = start(&words, Some(&functions));
    until_done(&mut machine);
    assert_eq!(register(&machine, 16), 3000);
    let share = report(&mut machine);
    assert_eq!(number(&share, "compiled"), 0);
    assert_eq!(number(&share, "stepped_inside"), 0);
    assert!(number(&share, "stepped_outside") >= 1000, "{share}");
}

/// After the reference step for its load, F goes on in the middle of a block.
/// So each call runs the add after the load, the jump and its slot one at a
/// time, and the add before the load in a block. A device load before the first
/// call starts a new slice, and a hundred calls end long before it does.
#[test]
fn a_share_counts_what_ran_one_at_a_time() {
    let (mut words, function) = calling(&[
        0x2610_0003, // addiu s0, s0, 3
        0x8f0b_0010, // lw t3, 0x10(t8)
        0x2610_0001, // addiu s0, s0, 1
        0x03e0_0008, // jr ra
        0,
    ]);
    words[4] = 0x2412_0064; // addiu s2, zero, 100
    words.insert(5, 0x8f0b_0010); // lw t3, 0x10(t8)
    let function = function + 4;
    words[6] = 0x0c00_0000 | (function >> 2) & 0x03ff_ffff;
    let functions = compile("one-at-a-time", &[(function, &words[13..])]);
    let mut machine = start(&words, Some(&functions));
    // One request, so that none ends within a call.
    run(&mut machine, 100_000);
    assert_eq!(register(&machine, 16), 400);
    let share = report(&mut machine);
    assert_eq!(number(&share, "compiled"), 4 * 100);
    assert_eq!(number(&share, "one_at_a_time"), 3 * 100);
}

/// A loader can change the offset of LDL and LDR too, though a function leaves
/// both to the reference step. A branch has no such field.
#[test]
fn a_plan_may_leave_open_only_what_a_loader_changes() {
    let into = Directory(
        PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("functions-plan-{}", std::process::id())),
    );
    let plan = |word: &str| format!("80010000 {word},03e00008,00000000\n");
    for word in [
        "68820000h",
        "6c820000h",
        "8c820000h",
        "0c004000j",
        "10000001x",
    ] {
        assert!(build_native(&plan(word), &into.0, 1).is_ok(), "{word}");
    }
    for word in [
        "10000001h",
        "00000000h",
        "3c010000j",
        "8c82000",
        "8c820000q",
    ] {
        assert!(build_native(&plan(word), &into.0, 1).is_err(), "{word}");
    }
}
