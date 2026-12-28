// SPDX-License-Identifier: GPL-3.0-or-later

//! Stop, step and continue on the reference engine, as a debugger uses
//! them, on the two pinned libdragon programs in the headless fixtures.
//!
//! Expectations come from the programs' disassembly (`objdump -d` of the
//! checked-in ELF files) and the MIPS rules for jumps, delay slots and
//! exceptions (MIPS IV Instruction Set rev. 3.2, Appendix A; NEC VR4300
//! User's Manual U10504EJ7V0UM00, chapter 6):
//!
//! ```text
//! crash.elf
//! 8000e9c0 <store_result>: sw zero,0(zero)
//! 8000e9e0 <main>:         addiu sp,sp,-40
//! 8000ea0c <main+0x2c>:    jal store_result
//! 8000ea10 <main+0x30>:    li a0,42             (delay slot)
//! 800130c0 <wait_ms+0x20>: mfc0 v0,c0_count     (loop head)
//! 800130c4:                subu v0,v0,v1
//! 800130c8:                sltu v0,v0,a0
//! 800130cc:                bnez v0,800130c0
//! 800130d0:                nop                  (delay slot)
//! overlay.elf
//! 8000eaa8 <main+0xa8>:    b 8000eaa8           (idle loop)
//! 8000eaac <main+0xac>:    nop                  (delay slot)
//! ```

use pinch64_core::{
    Access, CartridgeImage, DelaySlot, ExecutionExit, Machine, RunReport, RunRequest, Snapshot,
    TlbFault, VirtualAddress,
};

const FIXTURES: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../pinch64-headless/tests/fixtures"
);
const CRASH: &str = "libdragon-crash/crash.z64";
const OVERLAY: &str = "libdragon-overlay/overlay.z64";

const STORE_RESULT: u32 = 0x8000_e9c0;
const MAIN: u32 = 0x8000_e9e0;
const CALL: u32 = 0x8000_ea0c;
const CALL_SLOT: u32 = 0x8000_ea10;
const WAIT_LOOP: u32 = 0x8001_30c0;
const IDLE_LOOP: u32 = 0x8000_eaa8;
const IDLE_SLOT: u32 = 0x8000_eaac;
/// Enough for either program to reach the code under test.
const BUDGET: u64 = 40_000_000;

fn boot(fixture: &str) -> Machine {
    let bytes = std::fs::read(format!("{FIXTURES}/{fixture}")).unwrap();
    Machine::start_cartridge_ipl3(CartridgeImage::from_bytes(bytes).unwrap()).unwrap()
}

fn restored(fixture: &str, snapshot: &Snapshot) -> Machine {
    let mut machine = boot(fixture);
    machine.restore(snapshot);
    machine
}

fn kseg0(address: u32) -> VirtualAddress {
    VirtualAddress(i64::from(address as i32) as u64)
}

fn run(machine: &mut Machine, stop: Option<u32>, budget: u64) -> RunReport {
    machine.run(RunRequest {
        stop_at: stop.map(kseg0),
        instruction_budget: budget,
        event_at: None,
    })
}

fn step(machine: &mut Machine) -> RunReport {
    run(machine, None, 1)
}

/// Continue from a stop: step off the stopped PC, then run to `stop`.
fn resume(machine: &mut Machine, stop: u32, budget: u64) -> (u64, ExecutionExit) {
    let first = step(machine);
    assert_eq!(first.exit, ExecutionExit::BudgetExhausted);
    let rest = run(machine, Some(stop), budget);
    (first.retired + rest.retired, rest.exit)
}

const FAULT: ExecutionExit = ExecutionExit::TlbFaultDelivered {
    address: VirtualAddress(0),
    access: Access::Store,
    fault: TlbFault::Miss,
};

#[test]
fn a_breakpoint_stops_before_its_instruction_and_continuing_changes_nothing() {
    let mut plain = boot(CRASH);
    let uninterrupted = run(&mut plain, None, BUDGET);
    assert_eq!(uninterrupted.exit, FAULT);
    let total = uninterrupted.retired;

    // The store faults without retiring, so the call retires two
    // instructions before the fault and the store none.
    for (stop, before_fault) in [
        (MAIN, None),
        (CALL, Some(2)),
        (CALL_SLOT, Some(1)),
        (STORE_RESULT, Some(0)),
    ] {
        let mut machine = boot(CRASH);
        let reached = run(&mut machine, Some(stop), BUDGET);
        assert_eq!(reached.exit, ExecutionExit::ReachedPc, "{stop:#x}");
        assert_eq!(machine.observe_cpu().pc, kseg0(stop));
        if let Some(before_fault) = before_fault {
            assert_eq!(total - reached.retired, before_fault, "{stop:#x}");
        }
        // A stop at the current PC retires nothing: continuing steps first.
        let again = run(&mut machine, Some(stop), BUDGET);
        assert_eq!((again.exit, again.retired), (ExecutionExit::ReachedPc, 0));
        let mut retired = reached.retired;
        let exit = loop {
            let report = run(&mut machine, None, (total - retired).max(1));
            retired += report.retired;
            if report.exit != ExecutionExit::BudgetExhausted {
                break report.exit;
            }
        };
        assert_eq!((exit, retired), (FAULT, total), "{stop:#x}");
        assert_eq!(machine.state_digest(), plain.state_digest(), "{stop:#x}");
        assert_eq!(machine.observe_cpu(), plain.observe_cpu(), "{stop:#x}");
    }
}

#[test]
fn stepping_follows_a_call_through_its_delay_slot_into_a_fault() {
    let mut machine = boot(CRASH);
    assert_eq!(
        run(&mut machine, Some(CALL), BUDGET).exit,
        ExecutionExit::ReachedPc
    );
    let a0 = machine.observe_cpu().register(4).unwrap();
    assert_ne!(a0, 42);

    // The jump links and leaves its delay slot pending.
    assert_eq!(step(&mut machine).retired, 1);
    let cpu = machine.observe_cpu();
    assert_eq!(cpu.pc, kseg0(CALL_SLOT));
    assert_eq!(
        cpu.delay_slot,
        Some(DelaySlot {
            branch_pc: kseg0(CALL),
            resume_pc: kseg0(STORE_RESULT),
        })
    );
    assert_eq!(cpu.register(31), Some(kseg0(CALL + 8).0));
    assert_eq!(cpu.register(4), Some(a0));

    // The delay slot runs, then the target.
    assert_eq!(step(&mut machine).retired, 1);
    let cpu = machine.observe_cpu();
    assert_eq!(cpu.pc, kseg0(STORE_RESULT));
    assert_eq!(cpu.delay_slot, None);
    assert_eq!(cpu.register(4), Some(42));

    // Stepping the store delivers the fault before any effect.
    let delivered = step(&mut machine);
    assert_eq!((delivered.exit, delivered.retired), (FAULT, 0));
    let registers = machine.exception_registers().unwrap();
    assert_eq!(registers.epc, kseg0(STORE_RESULT));
    // ExcCode 3 is a TLB miss on a store, and BD is clear.
    assert_eq!((registers.cause >> 2) & 0x1f, 3);
    assert_eq!(registers.cause >> 31, 0);
    assert_ne!(machine.observe_cpu().pc, kseg0(STORE_RESULT));
}

#[test]
fn a_breakpoint_in_a_polling_loop_stops_on_every_pass() {
    // After the fault, libdragon's handler polls Count in wait_ms.
    let mut machine = boot(CRASH);
    assert_eq!(run(&mut machine, None, BUDGET).exit, FAULT);
    assert_eq!(
        run(&mut machine, Some(WAIT_LOOP), BUDGET).exit,
        ExecutionExit::ReachedPc
    );
    let start = machine.snapshot();
    // Five instructions per pass, at any PC in the loop.
    for index in 0..5 {
        let stop = WAIT_LOOP + 4 * index;
        let mut machine = restored(CRASH, &start);
        let passes: Vec<_> = (0..4).map(|_| resume(&mut machine, stop, 1_000)).collect();
        let first = if index == 0 { 5 } else { u64::from(index) };
        let expected = [first, 5, 5, 5].map(|retired| (retired, ExecutionExit::ReachedPc));
        assert_eq!(passes, expected, "{stop:#x}");
    }
    // The same number of instructions without a breakpoint reaches the
    // same state and guest time.
    let mut stopped = restored(CRASH, &start);
    for _ in 0..3 {
        resume(&mut stopped, WAIT_LOOP, 1_000);
    }
    let mut straight = restored(CRASH, &start);
    assert_eq!(run(&mut straight, None, 15).retired, 15);
    assert_eq!(stopped.state_digest(), straight.state_digest());
    assert_eq!(stopped.observe_cpu(), straight.observe_cpu());
}

#[test]
fn an_idle_loop_is_stopped_on_every_pass_and_bulk_runs_match_stepping() {
    let mut machine = boot(OVERLAY);
    assert_eq!(
        run(&mut machine, Some(IDLE_LOOP), BUDGET).exit,
        ExecutionExit::ReachedPc
    );
    let start = machine.snapshot();
    for (stop, first) in [(IDLE_LOOP, 2), (IDLE_SLOT, 1)] {
        let mut machine = restored(OVERLAY, &start);
        let mut passes = Vec::new();
        let mut ticks = Vec::new();
        for _ in 0..3 {
            passes.push(resume(&mut machine, stop, 100_000));
            ticks.push(machine.observe_cpu().time.ticks());
        }
        let expected = [first, 2, 2].map(|retired| (retired, ExecutionExit::ReachedPc));
        assert_eq!(passes, expected, "{stop:#x}");
        assert_eq!(ticks[2] - ticks[1], ticks[1] - ticks[0], "{stop:#x}");
    }
    // A request may retire the loop in bulk. One instruction per request
    // reaches the same state and guest time.
    for count in [10, 1_000, 20_000] {
        let mut bulk = restored(OVERLAY, &start);
        assert_eq!(run(&mut bulk, None, count).retired, count);
        let mut stepped = restored(OVERLAY, &start);
        for _ in 0..count {
            assert_eq!(step(&mut stepped).retired, 1);
        }
        assert_eq!(bulk.state_digest(), stepped.state_digest(), "{count}");
        assert_eq!(bulk.observe_cpu(), stepped.observe_cpu(), "{count}");
    }
}

#[test]
fn integer_ir_stops_where_the_reference_engine_stops() {
    for stop in [MAIN, CALL_SLOT, STORE_RESULT] {
        let mut reference = boot(CRASH);
        let expected = run(&mut reference, Some(stop), BUDGET);
        let mut ir = boot(CRASH);
        let actual = ir.run_integer_ir(RunRequest {
            stop_at: Some(kseg0(stop)),
            instruction_budget: BUDGET,
            event_at: None,
        });
        assert_eq!(
            (actual.run.exit, actual.run.retired),
            (expected.exit, expected.retired),
            "{stop:#x}"
        );
        assert_eq!(ir.state_digest(), reference.state_digest(), "{stop:#x}");
    }
}
