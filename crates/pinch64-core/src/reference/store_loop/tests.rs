// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;
use crate::GuestTime;

const LOOP: VirtualAddress = cached(0x420);
const BRANCH: VirtualAddress = VirtualAddress(LOOP.0 + 28);
const SLOT: VirtualAddress = VirtualAddress(BRANCH.0 + 4);
const END: VirtualAddress = VirtualAddress(SLOT.0 + 4);
const EDGE: DelaySlot = DelaySlot {
    branch_pc: BRANCH,
    resume_pc: LOOP,
};
const SOURCE: u32 = 0x2400;
const TABLE: u32 = 0x3400;
const DESTINATION: PhysicalAddress = PhysicalAddress(0x2700);
const LAP: u64 = 9;
const CLOCKS: u64 = 11; // A consumer immediately follows each cached load.
const LOOKUP_WORD: u32 = 0x8c42_0000; // lw v0, 0(v0)
const LOOKUP_HALFWORD: u32 = 0x9442_0000; // lhu v0, 0(v0)
const COPY_WORD: u32 = 0x0040_4021; // addu t0, v0, zero

const fn cached(address: u32) -> VirtualAddress {
    VirtualAddress(0xffff_ffff_8000_0000 | address as u64)
}

fn budget(instruction_budget: u64) -> RunRequest {
    RunRequest {
        instruction_budget,
        stop_at: None,
        event_at: None,
    }
}

fn copy(machine: &Machine) -> Machine {
    let mut reference = Machine::new(LOOP);
    reference.restore(&machine.snapshot());
    reference
}

fn warm_loop(warm_second_lookup: bool) -> Machine {
    warm_loop_with_lookup(warm_second_lookup, LOOKUP_WORD, COPY_WORD)
}

fn warm_loop_with_lookup(warm_second_lookup: bool, lookup: u32, value_write: u32) -> Machine {
    let program: Vec<_> = [
        0x9120_0000, // lbu zero, 0(t1) (cached destination alias)
        if warm_second_lookup {
            0x8cc0_0014 // lw zero, 20(a2) (table entry 5)
        } else {
            0 // nop
        },
        0x9062_0000, // loop: lbu v0, 0(v1)
        0x0002_1080, // sll v0, v0, 2
        0x00c2_1021, // addu v0, a2, v0
        lookup,
        value_write,
        0x2463_0001, // addiu v1, v1, 1
        0x2484_0002, // addiu a0, a0, 2
        0x1465_fff8, // bne v1, a1, loop
        0xa488_fffe, // sh t0, -2(a0)
        0,
    ]
    .into_iter()
    .flat_map(u32::to_be_bytes)
    .collect();
    let mut machine =
        Machine::load_kernel_test_program(PhysicalAddress(0x418), cached(0x418), &program).unwrap();
    machine.cop0.as_mut().unwrap().config |= 1;
    machine.cpu_stall = Some(Default::default());
    for (address, bytes) in [
        (SOURCE, &[1, 5, 1, 1, 1, 1, 1, 1, 2][..]),
        (TABLE + 4, &[0x12, 0x34, 0x56, 0x78][..]),
        (TABLE + 8, &[0x81, 0x23, 0xab, 0xcd][..]),
        (TABLE + 20, &[0, 1, 0x81, 0x23][..]),
        (DESTINATION.0, &[0x55; 18][..]),
    ] {
        machine.ram[address as usize..][..bytes.len()].copy_from_slice(bytes);
    }
    let uncached = 0xffff_ffff_a000_0000 | u64::from(DESTINATION.0);
    machine.cpu.gpr[3] = cached(SOURCE).0;
    machine.cpu.gpr[4] = uncached + 0x20;
    machine.cpu.gpr[5] = cached(SOURCE + 9).0;
    machine.cpu.gpr[6] = cached(TABLE).0;
    machine.cpu.gpr[9] = cached(DESTINATION.0).0;
    let warm = machine.run_integer_ir(budget(2 + LAP)).run;
    assert_eq!(warm.exit, ExecutionExit::BudgetExhausted);
    assert_eq!(warm.retired, 2 + LAP);
    assert_eq!(machine.cpu.pc, LOOP);
    // The final SH fetch filled the next I-cache line. Finish that debt.
    while machine.advance_cpu_stall() {}
    machine.cpu.gpr[3] = cached(SOURCE).0;
    machine.cpu.gpr[4] = uncached;
    machine.store_buffer = Default::default();
    machine
        .dcache
        .as_mut()
        .unwrap()
        .hit_mut(cached(DESTINATION.0), DESTINATION)
        .unwrap()
        .write(DESTINATION, &[0x12, 0x34]);
    machine
}

#[test]
fn cached_store_loop_matches_ir_through_the_final_slot_and_interlock() {
    let mut batch = warm_loop(true);
    let start = batch.cpu.time.ticks();
    let skipped = batch.stall_ticks_skipped();
    for tick in start - 4..start {
        assert_eq!(batch.store_buffer.post(tick, 8), 0);
    }
    let mut candidate = copy(&batch);
    let mut reference = copy(&batch);
    let request = budget(9 * LAP);
    let expected = RunReport {
        exit: ExecutionExit::BudgetExhausted,
        retired: request.instruction_budget,
    };
    assert_eq!(
        batch.run_store_loop(&request, 0, EDGE, &mut Cache::default()),
        Some(expected.retired)
    );
    assert_eq!(candidate.run(request), expected);
    assert_eq!(reference.run_integer_ir(request).run, expected);
    assert_eq!(candidate.state_digest(), reference.state_digest());
    assert_eq!(batch.state_digest(), reference.state_digest());
    assert_eq!(batch.cpu.pc, END);
    assert_eq!(batch.cpu.delay_slot, None);
    assert_eq!(batch.cpu.gpr[8], 0xffff_ffff_8123_abcd);
    // The first eight stores impose 37 clocks before the ninth retires.
    assert_eq!(batch.cpu.time.ticks(), start + 9 * CLOCKS + 37);
    assert_eq!(batch.cpu_stall.unwrap().pending, 5);
    assert_eq!(batch.stall_ticks_skipped() - skipped, 9 * 2 + 37);
    // Rebuilding deadlines steps the first load and its interlock.
    // Resident execution absorbs the other interlock before the first backedge.
    assert_eq!(candidate.stall_ticks_skipped(), 1 + 8 * 2 + 37);
    assert_eq!(
        batch.observe_bytes(DESTINATION, 18),
        Some(
            &[
                0x56, 0x78, 0x81, 0x23, 0x56, 0x78, 0x56, 0x78, 0x56, 0x78, 0x56, 0x78, 0x56, 0x78,
                0x56, 0x78, 0xab, 0xcd
            ][..]
        )
    );
    let cache = batch.dcache.as_ref().unwrap();
    assert_eq!(
        cache.dirty_hit(cached(DESTINATION.0), DESTINATION),
        Some(DESTINATION)
    );
    assert_eq!(
        cache
            .hit(cached(DESTINATION.0), DESTINATION)
            .unwrap()
            .read::<2>(DESTINATION),
        [0x12, 0x34]
    );
}

#[test]
fn cached_store_loop_zero_extends_a_halfword_and_waits_for_its_consumer() {
    let mut batch = warm_loop_with_lookup(false, LOOKUP_HALFWORD, COPY_WORD);
    // The last source index selects the lower half of the resident word at TABLE + 8.
    batch.cpu.gpr[3] = cached(SOURCE + 8).0;
    batch.cpu.gpr[6] = cached(TABLE + 2).0;
    let mut reference = copy(&batch);
    let start = batch.cpu.time.ticks();

    assert_eq!(
        batch.run_store_loop(&budget(128), 0, EDGE, &mut Cache::default()),
        Some(LAP)
    );
    assert_eq!(reference.run_integer_ir(budget(LAP)).run.retired, LAP);
    assert_eq!(batch.cpu.pc, END);
    assert_eq!(batch.cpu.time.ticks(), start + CLOCKS);
    assert_eq!(batch.cpu.gpr[8], 0xabcd);
    assert_eq!(batch.observe_bytes(DESTINATION, 2), Some(&[0xab, 0xcd][..]));
    assert_eq!(batch.state_digest(), reference.state_digest());
}

#[test]
fn cached_store_loop_leaves_the_first_lap_untouched_on_an_odd_or_cold_halfword() {
    // The first lookup is at TABLE + 4 before these base adjustments.
    for offset in [1, 0x100] {
        let mut batch = warm_loop_with_lookup(false, LOOKUP_HALFWORD, COPY_WORD);
        batch.cpu.gpr[6] = cached(TABLE + offset).0;
        let before = batch.state_digest();

        assert_eq!(
            batch.run_store_loop(&budget(128), 0, EDGE, &mut Cache::default()),
            None
        );
        assert_eq!(batch.state_digest(), before);
    }
}

const PRESTORE_LAP: u64 = 7;
const PRESTORE_EDGE: DelaySlot = DelaySlot {
    branch_pc: VirtualAddress(LOOP.0 + 20),
    resume_pc: LOOP,
};
const UNCACHED_DESTINATION: u64 = 0xffff_ffff_a000_0000 | DESTINATION.0 as u64;

fn warm_prebranch_store() -> Machine {
    let program: Vec<_> = [
        0x9082_0000u32, // loop: lbu v0, 0(a0)
        0x2442_0001,    // addiu v0, v0, 1 (load interlock)
        0x2484_0001,    // addiu a0, a0, 1
        0x2442_0001,    // addiu v0, v0, 1
        0xa463_0000,    // sh v1, 0(v1)
        0x1465_fffa,    // bne v1, a1, loop
        0x2463_0002,    // addiu v1, v1, 2
    ]
    .into_iter()
    .flat_map(u32::to_be_bytes)
    .collect();
    let mut batch =
        Machine::load_kernel_test_program(PhysicalAddress(0x420), LOOP, &program).unwrap();
    batch.cop0.as_mut().unwrap().config |= 1;
    batch.cpu_stall = Some(Default::default());
    batch.cpu.gpr[3] = UNCACHED_DESTINATION + 0x20;
    batch.cpu.gpr[4] = cached(SOURCE).0;
    batch.cpu.gpr[5] = UNCACHED_DESTINATION + 4;
    let warm = batch.run_integer_ir(budget(PRESTORE_LAP)).run;
    assert_eq!(warm.exit, ExecutionExit::BudgetExhausted);
    assert_eq!(warm.retired, PRESTORE_LAP);
    assert_eq!(batch.cpu.pc, LOOP);

    batch.cpu.gpr[3] = UNCACHED_DESTINATION;
    batch.cpu.gpr[4] = cached(SOURCE).0;
    batch.store_buffer = Default::default();
    let start = batch.cpu.time.ticks();
    for tick in start - 4..start {
        assert_eq!(batch.store_buffer.post(tick, 8), 0);
    }
    batch
}

#[test]
fn cached_store_loop_stops_before_a_prebranch_store_wait_crosses_an_event() {
    let mut batch = warm_prebranch_store();
    batch.cpu.gpr[5] = UNCACHED_DESTINATION + 12;
    let start = batch.cpu.time.ticks();
    let mut reference = copy(&batch);
    let at = GuestTime::from_ticks(start + 71);
    let request = RunRequest {
        event_at: Some(at),
        ..budget(128)
    };
    // Four laps take 61 ticks. The fifth fits without its store wait,
    // but SH at +66 must stall past the event before BNE can execute.
    assert_eq!(
        batch.run_store_loop(&request, 0, PRESTORE_EDGE, &mut Cache::default()),
        Some(4 * PRESTORE_LAP)
    );
    assert_eq!(batch.cpu.time.ticks(), start + 61);
    assert_eq!(
        reference
            .run_integer_ir(budget(4 * PRESTORE_LAP))
            .run
            .retired,
        4 * PRESTORE_LAP
    );
    assert_eq!(batch.state_digest(), reference.state_digest());
    let expected = RunReport {
        exit: ExecutionExit::EventDue { at },
        retired: 5,
    };
    assert_eq!(batch.run(request), expected);
    assert_eq!(reference.run_integer_ir(request).run, expected);
    assert_eq!(batch.cpu.pc, PRESTORE_EDGE.branch_pc);
    assert!(batch.cpu_stall.unwrap().pending > 0);
    assert_eq!(batch.state_digest(), reference.state_digest());
}

#[test]
fn cached_store_loop_finishes_a_prebranch_store_before_an_aliasing_slot() {
    let mut batch = warm_prebranch_store();
    let start = batch.cpu.time.ticks();
    let mut reference = copy(&batch);

    assert_eq!(
        batch.run_store_loop(&budget(128), 0, PRESTORE_EDGE, &mut Cache::default()),
        Some(3 * PRESTORE_LAP)
    );
    assert_eq!(
        reference.run_integer_ir(budget(3 * PRESTORE_LAP)).run,
        RunReport {
            exit: ExecutionExit::BudgetExhausted,
            retired: 3 * PRESTORE_LAP,
        }
    );
    assert_eq!(batch.state_digest(), reference.state_digest());

    // SH and BNE see the old v1. The final slot still increments it.
    assert_eq!(batch.cpu.pc, VirtualAddress(LOOP.0 + 28));
    assert_eq!(batch.cpu.gpr[3], UNCACHED_DESTINATION + 6);
    assert_eq!(
        batch.observe_bytes(DESTINATION, 6),
        Some(&[0x27, 0, 0x27, 2, 0x27, 4][..])
    );
    // Each lap has one load interlock. The second and third SH owe 9 and 10 ticks.
    assert_eq!(batch.cpu.time.ticks(), start + 3 * (PRESTORE_LAP + 1) + 19);
    assert_eq!(batch.cpu_stall.unwrap().pending, 0);
}

const BYTE_STORE_LAP: u64 = 6;
const BYTE_STORE_EDGE: DelaySlot = DelaySlot {
    branch_pc: VirtualAddress(LOOP.0 + 16),
    resume_pc: LOOP,
};
const BYTE_SOURCE: [u8; 5] = [0x12, 0x80, 0xff, 0, 0x7e];

fn warm_byte_store_loop() -> Machine {
    let program: Vec<_> = [
        0x9120_0000u32, // lbu zero, 0(r9) (warm the destination line)
        0x9066_0000,    // loop: lbu r6, 0(r3)
        0x2463_0001,    // addiu r3, r3, 1
        0x00c2_3026,    // xor r6, r6, r2
        0xa0e6_0000,    // sb r6, 0(r7)
        0x1483_fffb,    // bne r4, r3, loop
        0x24e7_0001,    // addiu r7, r7, 1
    ]
    .into_iter()
    .flat_map(u32::to_be_bytes)
    .collect();
    let mut machine =
        Machine::load_kernel_test_program(PhysicalAddress(0x41c), cached(0x41c), &program).unwrap();
    machine.cop0.as_mut().unwrap().config |= 1;
    machine.cpu_stall = Some(Default::default());
    machine.ram[SOURCE as usize..][..BYTE_SOURCE.len()].copy_from_slice(&BYTE_SOURCE);
    machine.ram[DESTINATION.0 as usize..][..32].fill(0x55);
    machine.cpu.gpr[2] = 0x1234_0000_0000_00a5;
    machine.cpu.gpr[3] = cached(SOURCE).0;
    machine.cpu.gpr[4] = cached(SOURCE + 4).0;
    machine.cpu.gpr[7] = UNCACHED_DESTINATION + 0x100;
    machine.cpu.gpr[9] = cached(DESTINATION.0).0;
    assert_eq!(
        machine.run_integer_ir(budget(1 + BYTE_STORE_LAP)).run,
        RunReport {
            exit: ExecutionExit::BudgetExhausted,
            retired: 1 + BYTE_STORE_LAP,
        }
    );
    assert_eq!(machine.cpu.pc, LOOP);
    machine.cpu.gpr[3] = cached(SOURCE).0;
    machine.store_buffer = Default::default();
    machine
}

#[test]
fn cached_store_loop_batches_byte_stores_that_feed_the_next_load() {
    let mut batch = warm_byte_store_loop();
    batch.cpu.gpr[7] = cached(SOURCE + 1).0;
    let start = batch.cpu.time.ticks();
    let mut candidate = copy(&batch);
    let mut reference = copy(&batch);
    let request = budget(4 * BYTE_STORE_LAP);
    let expected = RunReport {
        exit: ExecutionExit::BudgetExhausted,
        retired: 4 * BYTE_STORE_LAP,
    };
    assert_eq!(
        batch.run_store_loop(&request, 0, BYTE_STORE_EDGE, &mut Cache::default()),
        Some(expected.retired)
    );
    assert_eq!(candidate.run(request), expected);
    assert_eq!(reference.run_integer_ir(request).run, expected);
    assert_eq!(batch.state_digest(), reference.state_digest());
    assert_eq!(candidate.state_digest(), reference.state_digest());
    assert_eq!(batch.cpu.pc, VirtualAddress(LOOP.0 + 24));
    assert_eq!(batch.cpu.gpr[3], cached(SOURCE + 4).0);
    assert_eq!(batch.cpu.gpr[7], cached(SOURCE + 5).0);
    assert_eq!(batch.cpu.gpr[6], 0x1234_0000_0000_0012);
    // ADDIU separates LBU from its consumer, and BNE follows the cached SB.
    assert_eq!(batch.cpu.time.ticks(), start + 4 * BYTE_STORE_LAP);
    assert_eq!(batch.cpu_stall.unwrap().pending, 0);

    let source = PhysicalAddress(SOURCE);
    let cache = batch.dcache.as_ref().unwrap();
    assert_eq!(cache.dirty_hit(cached(SOURCE), source), Some(source));
    assert_eq!(
        cache.hit(cached(SOURCE), source).unwrap().read::<5>(source),
        [0x12, 0xb7, 0x12, 0xb7, 0x12]
    );
    assert_eq!(batch.observe_bytes(source, 5), Some(&BYTE_SOURCE[..]));
}

#[test]
fn cached_store_loop_leaves_a_cold_byte_destination_to_ordinary_execution() {
    let mut batch = warm_byte_store_loop();
    let address = DESTINATION.0 + 13;
    let cold = PhysicalAddress(DESTINATION.0 + 16);
    batch.cpu.gpr[7] = cached(address).0;
    let start = batch.cpu.time.ticks();
    let mut reference = copy(&batch);

    assert_eq!(
        batch.run_store_loop(&budget(128), 0, BYTE_STORE_EDGE, &mut Cache::default()),
        Some(3 * BYTE_STORE_LAP)
    );
    assert_eq!(
        reference.run_integer_ir(budget(3 * BYTE_STORE_LAP)).run,
        RunReport {
            exit: ExecutionExit::BudgetExhausted,
            retired: 3 * BYTE_STORE_LAP,
        }
    );
    assert_eq!(batch.state_digest(), reference.state_digest());
    assert_eq!(batch.cpu.pc, LOOP);
    assert_eq!(batch.cpu.gpr[3], cached(SOURCE + 3).0);
    assert_eq!(batch.cpu.gpr[7], cached(cold.0).0);
    assert_eq!(batch.cpu.gpr[6], 0x1234_0000_0000_005a);
    assert_eq!(batch.cpu.time.ticks(), start + 3 * BYTE_STORE_LAP);

    let cache = batch.dcache.as_ref().unwrap();
    let tail = PhysicalAddress(address - 1);
    assert_eq!(
        cache.dirty_hit(cached(address), PhysicalAddress(address)),
        Some(DESTINATION)
    );
    assert_eq!(
        cache.hit(cached(tail.0), tail).unwrap().read::<4>(tail),
        [0x55, 0xb7, 0x25, 0x5a]
    );
    assert!(cache.hit(cached(cold.0), cold).is_none());
    assert_eq!(batch.observe_bytes(tail, 5), Some(&[0x55; 5][..]));

    let finish = budget(BYTE_STORE_LAP);
    let expected = RunReport {
        exit: ExecutionExit::BudgetExhausted,
        retired: BYTE_STORE_LAP,
    };
    assert_eq!(batch.run(finish), expected);
    assert_eq!(reference.run_integer_ir(finish).run, expected);
    assert_eq!(batch.state_digest(), reference.state_digest());
    // The ordinary SB allocates the cold line and pays the 45-clock fill.
    assert_eq!(batch.cpu.time.ticks(), start + 4 * BYTE_STORE_LAP + 45);
    assert_eq!(batch.cpu.pc, VirtualAddress(LOOP.0 + 24));
    assert_eq!(batch.cpu.gpr[7], cached(cold.0 + 1).0);
    let cache = batch.dcache.as_ref().unwrap();
    assert_eq!(cache.dirty_hit(cached(cold.0), cold), Some(cold));
    assert_eq!(
        cache.hit(cached(cold.0), cold).unwrap().read::<2>(cold),
        [0xa5, 0x55]
    );
    assert_eq!(batch.observe_bytes(tail, 6), Some(&[0x55; 6][..]));
}

const DOUBLEWORD_LAP: u64 = 5;
const DOUBLEWORD_LAPS: u64 = 7;
const DOUBLEWORD_EDGE: DelaySlot = DelaySlot {
    branch_pc: VirtualAddress(LOOP.0 + 12),
    resume_pc: LOOP,
};
const DOUBLEWORD_BYTES: [u8; 8] = [0x89, 0x67, 0x45, 0x23, 0x10, 0xfe, 0xdc, 0xba];

fn warm_doubleword_fill() -> Machine {
    let program: Vec<_> = [
        0x2463_0001u32, // loop: addiu v1, v1, 1
        0x0066_282a,    // slt a1, v1, a2
        0xfc44_0000,    // sd a0, 0(v0)
        0x14a0_fffc,    // bne a1, zero, loop
        0x2442_0008,    // addiu v0, v0, 8
    ]
    .into_iter()
    .flat_map(u32::to_be_bytes)
    .collect();
    let mut machine =
        Machine::load_kernel_test_program(PhysicalAddress(0x420), LOOP, &program).unwrap();
    machine.cop0.as_mut().unwrap().config |= 1;
    machine.cpu_stall = Some(Default::default());
    machine.cpu.gpr[2] = UNCACHED_DESTINATION + 0x100;
    machine.cpu.gpr[4] = 0x8967_4523_10fe_dcba;
    machine.cpu.gpr[6] = DOUBLEWORD_LAPS;
    assert_eq!(
        machine.run_integer_ir(budget(DOUBLEWORD_LAP)).run.retired,
        DOUBLEWORD_LAP
    );
    assert_eq!(machine.cpu.pc, LOOP);

    machine.cpu.gpr[2] = UNCACHED_DESTINATION;
    machine.cpu.gpr[3] = 0;
    machine.store_buffer = Default::default();
    let destination = DESTINATION.0 as usize;
    machine.ram[destination - 8..destination + 8 * (DOUBLEWORD_LAPS as usize + 1)].fill(0x55);
    machine
}

#[test]
fn cached_store_loop_batches_a_prebranch_doubleword_fill_through_the_final_slot() {
    let mut batch = warm_doubleword_fill();
    let mut reference = copy(&batch);
    let start = batch.cpu.time.ticks();
    let request = budget(DOUBLEWORD_LAPS * DOUBLEWORD_LAP);
    let expected = RunReport {
        exit: ExecutionExit::BudgetExhausted,
        retired: request.instruction_budget,
    };
    assert_eq!(batch.run(request), expected);
    assert_eq!(reference.run_integer_ir(request).run, expected);
    assert_eq!(batch.state_digest(), reference.state_digest());
    assert_eq!(batch.cpu.pc, VirtualAddress(LOOP.0 + 20));
    assert_eq!(batch.cpu.gpr[2], UNCACHED_DESTINATION + 8 * DOUBLEWORD_LAPS);
    assert_eq!(batch.cpu.gpr[3], DOUBLEWORD_LAPS);
    assert_eq!(batch.cpu_stall.unwrap().pending, 0);
    // The sixth and seventh SD owe one and thirteen ticks. Ordinary
    // dispatch skips only waits of at least two ticks.
    assert_eq!(batch.cpu.time.ticks(), start + 49);
    assert_eq!(batch.stall_ticks_skipped(), 14);
    let mut bytes = vec![0x55; 8];
    bytes.extend(DOUBLEWORD_BYTES.repeat(DOUBLEWORD_LAPS as usize));
    bytes.extend([0x55; 8]);
    assert_eq!(
        batch.observe_bytes(PhysicalAddress(DESTINATION.0 - 8), bytes.len()),
        Some(bytes.as_slice())
    );
}

#[test]
fn cached_store_loop_resumes_after_an_event_in_doubleword_admission_debt() {
    let mut batch = warm_doubleword_fill();
    let start = batch.cpu.time.ticks();
    for tick in start - 5..start - 1 {
        assert_eq!(batch.store_buffer.post(tick, 8), 0);
    }
    let mut reference = copy(&batch);
    let at = GuestTime::from_ticks(start + 32);
    let request = RunRequest {
        event_at: Some(at),
        ..budget(DOUBLEWORD_LAPS * DOUBLEWORD_LAP)
    };
    // The first two laps take 6 and 18 clocks. The third store issues
    // at +26 and owes 13 clocks, so only its scalar prefix fits.
    assert_eq!(
        batch.run_store_loop(&request, 0, DOUBLEWORD_EDGE, &mut Cache::default()),
        Some(2 * DOUBLEWORD_LAP)
    );
    assert_eq!(batch.cpu.time.ticks(), start + 24);
    assert_eq!(
        batch.run(request),
        RunReport {
            exit: ExecutionExit::EventDue { at },
            retired: 3,
        }
    );
    assert_eq!(
        reference.run_integer_ir(request).run,
        RunReport {
            exit: ExecutionExit::EventDue { at },
            retired: 2 * DOUBLEWORD_LAP + 3,
        }
    );
    assert_eq!(batch.state_digest(), reference.state_digest());
    assert_eq!(batch.cpu.pc, DOUBLEWORD_EDGE.branch_pc);
    assert_eq!(batch.cpu.gpr[2], UNCACHED_DESTINATION + 16);
    assert_eq!(batch.cpu_stall.unwrap().pending, 8);
    assert_eq!(
        batch.observe_bytes(PhysicalAddress(DESTINATION.0 + 16), 8),
        Some(&DOUBLEWORD_BYTES[..])
    );
    assert_eq!(
        batch.observe_bytes(PhysicalAddress(DESTINATION.0 + 24), 8),
        Some(&[0x55; 8][..])
    );

    let finish = budget((DOUBLEWORD_LAPS - 2) * DOUBLEWORD_LAP - 3);
    let expected = RunReport {
        exit: ExecutionExit::BudgetExhausted,
        retired: finish.instruction_budget,
    };
    assert_eq!(batch.run(finish), expected);
    assert_eq!(reference.run_integer_ir(finish).run, expected);
    assert_eq!(batch.state_digest(), reference.state_digest());
    assert_eq!(batch.cpu.time.ticks(), start + 114);
    assert_eq!(batch.cpu.pc, VirtualAddress(LOOP.0 + 20));
}

#[test]
fn cached_store_loop_leaves_a_four_byte_aligned_doubleword_to_the_store_exception() {
    let mut batch = warm_doubleword_fill();
    let address = VirtualAddress(UNCACHED_DESTINATION + 4);
    batch.cpu.gpr[2] = address.0;
    let mut reference = copy(&batch);
    let before = batch.state_digest();
    let request = budget(DOUBLEWORD_LAPS * DOUBLEWORD_LAP);
    assert_eq!(
        batch.run_store_loop(&request, 0, DOUBLEWORD_EDGE, &mut Cache::default()),
        None
    );
    assert_eq!(batch.state_digest(), before);
    let expected = RunReport {
        exit: ExecutionExit::AddressErrorDelivered {
            address,
            access: Access::Store,
        },
        retired: 2,
    };
    assert_eq!(batch.run(request), expected);
    assert_eq!(reference.run_integer_ir(request).run, expected);
    assert_eq!(batch.state_digest(), reference.state_digest());
    assert_eq!(batch.observe_bytes(DESTINATION, 16), Some(&[0x55; 16][..]));
}

#[test]
fn cached_store_loop_leaves_a_lookup_miss_after_a_committed_slot() {
    let mut batch = warm_loop(false);
    let start = batch.cpu.time.ticks();
    let mut reference = copy(&batch);
    assert_eq!(
        batch.run_store_loop(&budget(128), 0, EDGE, &mut Cache::default()),
        Some(LAP)
    );
    assert_eq!(reference.run_integer_ir(budget(LAP)).run.retired, LAP);
    assert_eq!(batch.state_digest(), reference.state_digest());
    assert_eq!(batch.cpu.pc, LOOP);
    assert_eq!(batch.cpu.time.ticks(), start + CLOCKS);
    assert_eq!(batch.cpu_stall.unwrap().pending, 0);
    assert_eq!(
        batch.observe_bytes(DESTINATION, 4),
        Some(&[0x56, 0x78, 0x55, 0x55][..])
    );

    assert_eq!(
        batch.run(budget(LAP)),
        reference.run_integer_ir(budget(LAP)).run
    );
    assert_eq!(batch.state_digest(), reference.state_digest());
    assert_eq!(
        batch.observe_bytes(DESTINATION, 4),
        Some(&[0x56, 0x78, 0x81, 0x23][..])
    );
}

#[test]
fn cached_store_loop_revalidates_its_body_and_load_interlocks() {
    let request = budget(128);
    let mut cache = Cache::default();
    // Keep the second lookup cold so each successful batch commits exactly one lap.
    assert_eq!(
        warm_loop(false).run_store_loop(&request, 0, EDGE, &mut cache),
        Some(LAP)
    );
    let first_body = cache.body.as_ptr();
    let one_lap = RunReport {
        exit: ExecutionExit::BudgetExhausted,
        retired: LAP,
    };
    for (value_write, result, clocks, value, bytes) in [
        (COPY_WORD, Some(LAP), CLOCKS, 0x1234_5678, [0x56, 0x78]),
        // ADDIU writes a constant without consuming the preceding LW.
        (0x2408_1357, Some(LAP), CLOCKS - 1, 0x1357, [0x13, 0x57]),
        // ADDI produces the same value in IR, but checked arithmetic is ineligible.
        (0x2008_1357, None, CLOCKS - 1, 0x1357, [0x13, 0x57]),
    ] {
        let mut batch = warm_loop_with_lookup(false, LOOKUP_WORD, value_write);
        let mut reference = copy(&batch);
        let start = batch.cpu.time.ticks();
        assert_eq!(batch.run_store_loop(&request, 0, EDGE, &mut cache), result);
        if value_write == COPY_WORD {
            assert_eq!(cache.body.as_ptr(), first_body);
        }
        if result.is_none() {
            assert_eq!(batch.state_digest(), reference.state_digest());
            assert_eq!(batch.run(budget(LAP)), one_lap);
        }
        assert_eq!(reference.run_integer_ir(budget(LAP)).run, one_lap);
        assert_eq!(batch.cpu.pc, LOOP);
        assert_eq!(batch.cpu.time.ticks(), start + clocks);
        assert_eq!(batch.cpu.gpr[8], value);
        assert_eq!(batch.observe_bytes(DESTINATION, 2), Some(&bytes[..]));
        assert_eq!(batch.state_digest(), reference.state_digest());
    }
}

#[test]
fn cached_store_loop_charges_both_load_interlocks_in_short_windows() {
    // Two nine-instruction laps need 22 clocks. Leave an SH on the
    // exact event tick for ordinary execution, even with budget left.
    for (deadline, budget_left, laps) in [
        (2 * CLOCKS, 2 * LAP, 1),
        (2 * CLOCKS + 1, 2 * LAP, 2),
        (4 * CLOCKS, 3 * LAP - 1, 2),
    ] {
        let mut batch = warm_loop(true);
        let mut reference = copy(&batch);
        let start = batch.cpu.time.ticks();
        let request = RunRequest {
            event_at: Some(GuestTime::from_ticks(start + deadline)),
            ..budget(budget_left)
        };
        assert_eq!(
            batch.run_store_loop(&request, 0, EDGE, &mut Cache::default()),
            Some(laps * LAP)
        );
        assert_eq!(batch.cpu.time.ticks(), start + laps * CLOCKS);
        assert_eq!(batch.cpu.pc, LOOP);
        assert_eq!(
            reference.run_integer_ir(budget(laps * LAP)).run.retired,
            laps * LAP
        );
        assert_eq!(batch.state_digest(), reference.state_digest());
    }
}

#[test]
fn cached_store_loop_respects_an_event_before_the_delay_slot() {
    let mut batch = warm_loop(true);
    let at = GuestTime::from_ticks(batch.cpu.time.ticks() + 7 * CLOCKS - 1);
    let mut candidate = copy(&batch);
    let mut reference = copy(&batch);
    let request = RunRequest {
        event_at: Some(at),
        ..budget(128)
    };
    assert_eq!(
        batch.run_store_loop(&request, 0, EDGE, &mut Cache::default()),
        Some(6 * LAP)
    );
    let expected = RunReport {
        exit: ExecutionExit::EventDue { at },
        retired: 7 * LAP - 1,
    };
    assert_eq!(candidate.run(request), expected);
    assert_eq!(reference.run_integer_ir(request).run, expected);
    assert_eq!(candidate.state_digest(), reference.state_digest());
    assert_eq!(candidate.cpu.time, at);
    assert_eq!(candidate.cpu.pc, SLOT);
    assert_eq!(candidate.cpu.delay_slot, Some(EDGE));
    assert_eq!(
        candidate.observe_bytes(PhysicalAddress(DESTINATION.0 + 10), 4),
        Some(&[0x56, 0x78, 0x55, 0x55][..])
    );
}

#[test]
fn cached_store_loop_stops_before_a_device_tick_even_without_an_interrupt() {
    let mut machine = warm_loop(true);
    let mut vi = crate::vi::Vi::cartridge(crate::Television::Ntsc);
    for (reg, value) in [
        (1, 0x2700),
        (2, 320),
        (6, 525),
        (7, 3093),
        (8, 3093),
        (9, 0x006c_02ec),
        (10, 0x0002_0008),
        (12, 0x200),
        (13, 0x400),
        (0, 2),
    ] {
        vi.write(reg, value);
    }
    let line = vi.next_line_tick();
    vi.advance(line, true);
    let read = vi.next_service_tick();
    assert!(line + 7 * CLOCKS < read && read < vi.next_line_tick());
    // The seventh SH would retire exactly on the next RGBA16 group.
    machine.cpu.time = GuestTime::from_ticks(read - 7 * CLOCKS);
    machine.vi = Some(vi);
    machine.device_deadlines = machine.next_device_deadlines();
    assert_eq!(machine.device_deadlines.next, read);
    assert!(machine.device_deadlines.idle > read);
    let mut reference = copy(&machine);
    assert_eq!(
        machine.run_store_loop(&budget(128), 0, EDGE, &mut Cache::default()),
        Some(6 * LAP)
    );
    assert_eq!(
        reference.run_integer_ir(budget(6 * LAP)).run.retired,
        6 * LAP
    );
    assert_eq!(machine.state_digest(), reference.state_digest());
}
