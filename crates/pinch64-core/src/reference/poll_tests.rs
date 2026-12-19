// SPDX-License-Identifier: GPL-3.0-or-later

use crate::{
    ExecutionExit, GuestTime, Machine, PhysicalAddress, RunReport, RunRequest, VirtualAddress,
};

#[path = "poll_tests/active.rs"]
mod active;
#[path = "poll_tests/timed.rs"]
mod timed;

const LOOP_PC: VirtualAddress = VirtualAddress(0xffff_ffff_8000_0420);
const DATA: PhysicalAddress = PhysicalAddress(0x2000);
const ADDRESS: VirtualAddress = VirtualAddress(0xffff_ffff_8000_2000);
const CODE: PhysicalAddress = PhysicalAddress(0x420);
const ORIGINAL: [u8; 8] = [0x87, 0x65, 0x43, 0x21, 0x10, 0x32, 0x54, 0x76];
const MODIFIED: [u8; 8] = [0x87, 0x65, 0x43, 0x22, 0x10, 0x32, 0x54, 0x76];
const RESTORE: VirtualAddress = VirtualAddress(LOOP_PC.0 + 32 * 4);
const RETIREMENTS: u64 = 35;
// The 32 caller words and three callee words issue in order. LW to ADDIU,
// SW to LHU, and LHU to BNE each add one clock on the warmed path.
const CLOCKS: u64 = 38;

fn budget(instruction_budget: u64) -> RunRequest {
    RunRequest {
        instruction_budget,
        stop_at: None,
        event_at: None,
    }
}

fn copy(machine: &Machine) -> Machine {
    let mut other = Machine::new(LOOP_PC);
    other.restore(&machine.snapshot());
    other
}

fn check_dirty(machine: &Machine, expected: &[u8; 8]) {
    let cache = machine.dcache.as_ref().unwrap();
    assert_eq!(cache.dirty_hit(ADDRESS, DATA), Some(DATA));
    assert_eq!(cache.hit(ADDRESS, DATA).unwrap().read::<8>(DATA), *expected);
}

fn check_run(candidate: &mut Machine, request: RunRequest, expected: RunReport) {
    #[cfg(feature = "native-cpu")]
    let mut mixed = copy(candidate);
    assert_eq!(candidate.run(request), expected);
    #[cfg(feature = "native-cpu")]
    {
        let mut native = crate::reference::native::NativeCpu::default();
        assert_eq!(mixed.run_native(request, &mut native), expected);
        assert_eq!(mixed.state_digest(), candidate.state_digest());
        assert_eq!(mixed.idle_ticks_skipped(), candidate.idle_ticks_skipped());
        assert_eq!(native.stats().retired, 0);
        assert_eq!(native.stats().reference_retired, expected.retired);
    }
}

fn poll_program() -> [u32; 36] {
    let mut program = [0; 36];
    program[31] = 0x0120_4825; // or t1, t1, zero (non-NOP slot)
    program[..9].copy_from_slice(&[
        0x8d09_0000, // loop: lw t1, 0(t0)
        0x252a_0001, // addiu t2, t1, 1
        0xdd0b_0000, // ld t3, 0(t0)
        0xad0a_0000, // sw t2, 0(t0), overwrite half of the saved doubleword
        0x950c_0002, // lhu t4, 2(t0), read part of the overwritten word
        0x158d_001d, // bne t4, t5, exit
        0,
        0x0c00_0000 | ((RESTORE.0 as u32 >> 2) & 0x03ff_ffff), // jal restore
        0,
    ]);
    program[9] = 0x3400_0000; // ori zero, zero, 0 (avoid a NOP prefix on return)
    program[30] = 0x1520_ffe1; // bne t1, zero, loop
    program[32] = 0xfd0b_0000; // restore: sd t3, 0(t0)
    program[33] = 0x03e0_0008; // jr ra
    program
}

fn warm_poll(program: [u32; 36]) -> Machine {
    let code: Vec<_> = program.into_iter().flat_map(u32::to_be_bytes).collect();
    let mut machine = Machine::load_kernel_test_program(CODE, LOOP_PC, &code).unwrap();
    machine.cop0.as_mut().unwrap().config |= 1; // Cached KSEG0.
    machine.cpu_stall = Some(Default::default());
    machine.ram[DATA.0 as usize..][..8].copy_from_slice(&ORIGINAL);
    machine.cpu.gpr[8] = ADDRESS.0;
    machine.cpu.gpr[13] = 0x4322;
    let warm = machine.run_integer_ir(budget(RETIREMENTS)).run;
    assert_eq!(warm.exit, ExecutionExit::BudgetExhausted);
    assert_eq!(warm.retired, RETIREMENTS);
    assert_eq!(machine.cpu.pc, LOOP_PC);
    assert_eq!(machine.cpu_stall.unwrap().pending, 0);
    check_dirty(&machine, &ORIGINAL);
    machine
}

#[test]
fn cached_poll_can_cross_video_reads_while_all_data_is_resident() {
    let mut m = warm_poll(poll_program());
    let mut vi = crate::vi::Vi::cartridge(false);
    for (reg, value) in [
        (1, 0x0fc0),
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
    m.vi = Some(vi);
    m.ri = Some(Default::default());
    let until = |tick| RunRequest {
        event_at: Some(GuestTime::from_ticks(tick)),
        ..budget(10_000)
    };
    // 32 output dots between groups means at most 247 ticks. The poll
    // needs room for 256 ticks. Group two enters the next 2 KiB row.
    m.run_integer_ir(until(5023));
    assert_eq!(m.cpu.time.ticks(), 5023);
    let mut reference = copy(&m);
    let request = until(6000);
    let expected = reference.run_integer_ir(request).run;
    check_run(&mut m, request, expected);
    assert!(m.idle_ticks_skipped() >= RETIREMENTS);
    assert_eq!(m.state_digest(), reference.state_digest());
    assert_eq!(
        m.vi.unwrap().next_service_tick(),
        reference.vi.unwrap().next_service_tick()
    );
    assert_eq!(
        m.ri.unwrap().read_fill(PhysicalAddress(0x800), 0x800),
        Some(crate::ri::RowAccess::Change)
    );
}

#[test]
fn cached_poll_retires_only_complete_repeats_before_an_observation() {
    let machine = warm_poll(poll_program());
    let start = machine.cpu.time.ticks();
    let at = GuestTime::from_ticks(start + 10 * CLOCKS + 7);
    for (request, exit, prefix, prefix_ticks) in [
        (
            budget(10 * RETIREMENTS + 4),
            ExecutionExit::BudgetExhausted,
            4,
            5,
        ),
        (
            RunRequest {
                event_at: Some(at),
                ..budget(500)
            },
            ExecutionExit::EventDue { at },
            5,
            7,
        ),
    ] {
        let mut candidate = copy(&machine);
        let mut reference = copy(&machine);
        let expected = RunReport {
            exit,
            retired: 10 * RETIREMENTS + prefix,
        };
        check_run(&mut candidate, request, expected);
        assert_eq!(reference.run_integer_ir(request).run, expected);
        assert_eq!(candidate.state_digest(), reference.state_digest());
        assert_eq!(
            candidate.cpu.time.ticks(),
            start + 10 * CLOCKS + prefix_ticks
        );
        assert_eq!(candidate.cpu.pc, VirtualAddress(LOOP_PC.0 + prefix * 4));
        assert_eq!(candidate.cpu.gpr[9], 0xffff_ffff_8765_4321);
        assert_eq!(candidate.cpu.gpr[12], 0x4322);
        assert_eq!(candidate.cpu_stall.unwrap().pending, 1);
        check_dirty(&candidate, &MODIFIED);
        assert_eq!(candidate.observe_bytes(DATA, 8), Some(ORIGINAL.as_slice()));
        assert!(candidate.idle_ticks_skipped() >= RETIREMENTS);
        assert!(candidate.stall_ticks_skipped() >= CLOCKS - RETIREMENTS);
        // Single retirement requests never qualify for the skip, and
        // exercise the scalar interpreter independently of IR lowering.
        let mut scalar = copy(&machine);
        for _ in 0..expected.retired {
            assert_eq!(scalar.run(budget(1)).retired, 1);
        }
        assert_eq!(scalar.state_digest(), candidate.state_digest());
        assert_eq!(scalar.idle_ticks_skipped(), 0);
    }
}

#[test]
fn cached_poll_delivers_compare_after_the_store_interlock() {
    let mut candidate = warm_poll(poll_program());
    let start = candidate.cpu.time.ticks();
    // Four retirements, a load interlock and the store interlock.
    let elapsed = 10 * CLOCKS + 6;
    let cop0 = candidate.cop0.as_mut().unwrap();
    cop0.status = 0x8001;
    cop0.cause &= !0x8000;
    cop0.count_origin = start;
    cop0.count_offset = 0;
    cop0.compare = (elapsed / 2) as u32;
    let mut reference = copy(&candidate);
    let expected = RunReport {
        exit: ExecutionExit::InterruptDelivered,
        retired: 10 * RETIREMENTS + 4,
    };
    check_run(&mut candidate, budget(500), expected);
    assert_eq!(reference.run_integer_ir(budget(500)).run, expected);
    assert_eq!(candidate.cpu.time.ticks(), start + elapsed);
    assert_eq!(
        candidate.cop0.as_ref().unwrap().epc,
        VirtualAddress(LOOP_PC.0 + 16)
    );
    assert_eq!(candidate.state_digest(), reference.state_digest());
    assert!(candidate.idle_ticks_skipped() >= RETIREMENTS);
    check_dirty(&candidate, &MODIFIED);
}

#[test]
fn cached_poll_leaves_a_stop_inside_the_callee_to_reference() {
    let mut candidate = warm_poll(poll_program());
    candidate.device_deadlines = candidate.next_device_deadlines();
    let mut reference = copy(&candidate);
    let start = candidate.cpu.time.ticks();
    let request = RunRequest {
        stop_at: Some(RESTORE),
        ..budget(500)
    };
    assert_eq!(candidate.skip_idle_loop(&request, 0), 0);
    let expected = RunReport {
        exit: ExecutionExit::ReachedPc,
        retired: 9,
    };
    check_run(&mut candidate, request, expected);
    assert_eq!(reference.run_integer_ir(request).run, expected);
    assert_eq!(candidate.state_digest(), reference.state_digest());
    assert_eq!(candidate.cpu.pc, RESTORE);
    assert_eq!(candidate.cpu.time.ticks(), start + 12);
    check_dirty(&candidate, &MODIFIED);
    assert_eq!(candidate.idle_ticks_skipped(), 0);
}

fn check_refusal(machine: &mut Machine, case: &str) {
    machine.device_deadlines = machine.next_device_deadlines();
    let digest = machine.state_digest();
    assert_eq!(machine.cached_poll_cost(&budget(500), 500), None, "{case}");
    assert_eq!(machine.skip_idle_loop(&budget(500), 0), 0, "{case}");
    assert_eq!(machine.state_digest(), digest, "{case}");
    assert_eq!(machine.idle_ticks_skipped(), 0, "{case}");
}

#[test]
fn cached_poll_rejects_changes_to_registers_cache_or_observable_accesses() {
    for (case, index, word) in [
        ("changing register", 31, 0x25ce_0001),   // addiu t6, t6, 1
        ("changing cache bytes", 9, 0xad0e_0008), // sw t6, 8(t0)
        ("time-dependent read", 9, 0x4000_4800),  // mfc0 zero, Count
    ] {
        let mut program = poll_program();
        program[index] = word;
        let mut machine = warm_poll(program);
        // The cache-only case wrote zero during warmup. Its next lap would
        // write 1 while preserving every register.
        machine.cpu.gpr[14] = 1;
        check_refusal(&mut machine, case);
    }

    let machine = warm_poll(poll_program());
    let mut uncached = copy(&machine);
    uncached.cpu.gpr[8] |= 0x2000_0000; // Access the same physical bytes through KSEG1.
    check_refusal(&mut uncached, "uncached alias");

    let mut watched = copy(&machine);
    watched.cop0.as_mut().unwrap().watch_lo = DATA.0 | 1; // Watch stores.
    check_refusal(&mut watched, "watched store");

    let mut cold = copy(&machine);
    cold.dcache = None;
    check_refusal(&mut cold, "cold data cache");

    let mut clean = machine;
    clean.dcache = None;
    let address = ADDRESS;
    let line = clean
        .cached_data_line(address, DATA, crate::Access::Load)
        .unwrap();
    assert_eq!(line.read::<8>(DATA), ORIGINAL);
    assert_eq!(
        clean.dcache.as_ref().unwrap().dirty_hit(address, DATA),
        None
    );
    check_refusal(&mut clean, "clean line would become dirty");
}

// A call masks interrupts around a cached read, transiently stores the
// masked status, then restores it before returning. The loop backedge
// stores the result. The annulled slot must never be fetched or executed.
fn warm_call_poll(initial_status: u32) -> Machine {
    let mut program = [0x01ad_6825_u32; 30]; // or t5,t5,t5
    program[..18].copy_from_slice(&[
        0x0c00_0000 | (((LOOP_PC.0 + 16) as u32 >> 2) & 0x03ff_ffff), // jal callee
        0,
        0x1000_fffd, // b loop
        0xad09_0008, // sw t1,8(t0)
        0x400a_6000, // callee: mfc0 t2,Status
        0x240b_fffe, // addiu t3,zero,-2
        0x014b_5024, // and t2,t2,t3
        0x408a_6000, // mtc0 t2,Status
        0x8d09_0000, // lw t1,0(t0)
        0x5529_0003, // bnel t1,t1,read
        0x0000_000d, // break (annulled)
        0x5129_0001, // beql t1,t1,read
        0xad0a_0004, // sw t2,4(t0)
        0x8d0b_0004, // read: lw t3,4(t0)
        0x400c_6000, // mfc0 t4,Status
        0x358c_0001, // ori t4,t4,1
        0x408c_6000, // mtc0 t4,Status
        0xad0c_0004, // sw t4,4(t0)
    ]);
    if initial_status == 0x8000 {
        // The caller entered masked. Make the final state match even
        // though the callee temporarily enabled interrupts at word 16.
        program[18] = 0x408a_6000; // mtc0 t2,Status
    }
    program[28] = 0x03e0_0008; // jr ra
    program[29] = 0;
    let code: Vec<_> = program.into_iter().flat_map(u32::to_be_bytes).collect();
    let mut m = Machine::load_kernel_test_program(CODE, LOOP_PC, &code).unwrap();
    let cop0 = m.cop0.as_mut().unwrap();
    cop0.config |= 1;
    cop0.status = initial_status;
    m.cpu_stall = Some(Default::default());
    m.ram[DATA.0 as usize..][..8].copy_from_slice(&ORIGINAL);
    m.cpu.gpr[8] = ADDRESS.0;
    assert_eq!(
        m.run_integer_ir(budget(CALL_RETIRED)).run.exit,
        ExecutionExit::BudgetExhausted
    );
    assert_eq!(m.cpu.pc, LOOP_PC);
    assert_eq!(m.cpu.gpr[11], 0x8000);
    assert_eq!(m.cop0.as_ref().unwrap().status, initial_status);
    assert_eq!(
        m.cop0.as_ref().unwrap().write_latch,
        u64::from(initial_status)
    );
    m
}

// 30 instructions minus the annulled slot. Two Status writes, a dependent
// LW, the annul, SW to LW, and MFC0 to ORI each cost one more clock.
const CALL_RETIRED: u64 = 29;
const CALL_CLOCKS: u64 = 35;

#[test]
fn cached_call_poll_counts_annuls_and_interlocks_and_matches_scalar_steps() {
    let mut candidate = warm_call_poll(0x8001);
    let mut scalar = copy(&candidate);
    let start = scalar.cpu.time.ticks();
    let count = 12 * CALL_RETIRED;
    for _ in 0..count {
        assert_eq!(scalar.run(budget(1)).retired, 1);
    }
    assert_eq!(scalar.cpu.time.ticks(), start + 12 * CALL_CLOCKS);
    assert_eq!(scalar.cpu.pc, LOOP_PC);
    assert_eq!(scalar.idle_ticks_skipped(), 0);
    check_run(
        &mut candidate,
        budget(count),
        RunReport {
            exit: ExecutionExit::BudgetExhausted,
            retired: count,
        },
    );
    assert_eq!(candidate.state_digest(), scalar.state_digest());
    assert!(candidate.idle_ticks_skipped() >= CALL_RETIRED);
}

fn check_unmasked_store(m: &Machine) {
    // Apply the pending-line Status rule to IM7. The store at word 17
    // issues before delivery. A second Status write at word 18 cannot.
    let line = m.dcache.as_ref().unwrap().hit(ADDRESS, DATA).unwrap();
    assert_eq!(
        u32::from_be_bytes(line.read(PhysicalAddress(DATA.0 + 4))),
        0x8001
    );
    assert_eq!(
        m.cop0.as_ref().unwrap().epc,
        VirtualAddress(LOOP_PC.0 + 18 * 4)
    );
}

#[test]
fn cached_call_poll_leaves_compare_during_masking_for_delivery_on_restore() {
    let mut candidate = warm_call_poll(0x8001);
    let start = candidate.cpu.time.ticks();
    let cop0 = candidate.cop0.as_mut().unwrap();
    cop0.cause &= !0x8000;
    cop0.count_origin = start;
    cop0.count_offset = 0;
    // Compare becomes pending at the LW, while Status.IE is clear.
    cop0.compare = ((12 * CALL_CLOCKS + 8) / 2) as u32;
    let mut control = copy(&candidate);
    let expected = RunReport {
        exit: ExecutionExit::InterruptDelivered,
        retired: 12 * CALL_RETIRED + 15,
    };
    assert_eq!(control.run_integer_ir(budget(500)).run, expected);
    assert_eq!(control.cpu.time.ticks(), start + 12 * CALL_CLOCKS + 21);
    check_unmasked_store(&control);
    check_run(&mut candidate, budget(500), expected);
    assert_eq!(candidate.state_digest(), control.state_digest());
    assert!(candidate.idle_ticks_skipped() >= CALL_RETIRED);
}

#[test]
fn cached_call_poll_stops_with_the_annul_clock_still_owed() {
    let mut candidate = warm_call_poll(0x8001);
    let mut control = copy(&candidate);
    let at = GuestTime::from_ticks(candidate.cpu.time.ticks() + 12 * CALL_CLOCKS + 10);
    let request = RunRequest {
        event_at: Some(at),
        ..budget(500)
    };
    let expected = RunReport {
        exit: ExecutionExit::EventDue { at },
        retired: 12 * CALL_RETIRED + 8,
    };
    assert_eq!(control.run_integer_ir(request).run, expected);
    check_run(&mut candidate, request, expected);
    assert_eq!(candidate.cpu.pc, VirtualAddress(LOOP_PC.0 + 11 * 4));
    assert_eq!(candidate.cpu_stall.unwrap().pending, 1);
    assert_eq!(candidate.cop0.as_ref().unwrap().status, 0x8000);
    assert_eq!(candidate.state_digest(), control.state_digest());
    assert!(candidate.idle_ticks_skipped() >= CALL_RETIRED);
}

#[test]
fn cached_call_poll_rejects_a_change_to_just_the_upper_write_latch() {
    let mut m = warm_call_poll(0x8001);
    assert!(m.cached_poll_cost(&budget(500), 500).is_some());
    m.cop0.as_mut().unwrap().write_latch |= 1 << 32;
    check_refusal(&mut m, "upper half of COP0 write latch changes");
}

#[test]
fn cached_call_poll_cannot_cover_a_temporary_interrupt_enable() {
    let mut m = warm_call_poll(0x8000);
    m.cop0.as_mut().unwrap().cause |= 0x8000;
    check_refusal(&mut m, "a pending interrupt would become deliverable");
    let mut control = copy(&m);
    let expected = RunReport {
        exit: ExecutionExit::InterruptDelivered,
        retired: 15,
    };
    check_run(&mut m, budget(500), expected);
    assert_eq!(control.run_integer_ir(budget(500)).run, expected);
    check_unmasked_store(&m);
    assert_eq!(m.state_digest(), control.state_digest());
    assert_eq!(m.idle_ticks_skipped(), 0);
}

const LUI_V0: u32 = 0x3c02_8000; // lui v0, 0x8000
const FLAG: u32 = 0x8c42_2000; // lw v0, 0x2000(v0)

fn short_poll(program: &[u32]) -> Machine {
    let code: Vec<_> = program.iter().copied().flat_map(u32::to_be_bytes).collect();
    let mut machine = Machine::load_kernel_test_program(CODE, LOOP_PC, &code).unwrap();
    machine.cop0.as_mut().unwrap().config |= 1; // Cached KSEG0.
    machine.cpu_stall = Some(Default::default());
    machine.rsp = Some(crate::rsp::Rsp::default());
    machine.cpu.gpr[8] = 0xffff_ffff_8000_0000;
    machine.cpu.gpr[10] = 0xffff_ffff_8000_0000;
    // Fill both caches with two laps, then stop at the loop head.
    let mut laps = 0;
    while laps < 2 {
        assert_eq!(machine.run_integer_ir(budget(1)).run.retired, 1);
        laps += u32::from(machine.cpu.pc == LOOP_PC && machine.cpu.delay_slot.is_none());
    }
    machine
}

fn compare_short_poll(program: &[u32], expect_skip: bool) {
    let machine = short_poll(program);
    let mut probe = copy(&machine);
    probe.device_deadlines = probe.next_device_deadlines();
    let proof = probe.cached_poll_cost(&budget(10_000), 5000);
    assert_eq!(proof.is_some(), expect_skip, "{program:08x?}");
    if expect_skip {
        // Commit the proof directly, as a hint would, and step as far.
        let skipped =
            crate::reference::poll::Probes::default().try_skip(&mut probe, &budget(3000), 0);
        assert!(skipped > 300, "{program:08x?}");
        let mut stepped = copy(&machine);
        assert_eq!(stepped.run_integer_ir(budget(skipped)).run.retired, skipped);
        assert_eq!(
            probe.state_digest(),
            stepped.state_digest(),
            "{program:08x?}"
        );
    }
    let start = machine.cpu.time.ticks();
    let mut armed = copy(&machine);
    let cop0 = armed.cop0.as_mut().unwrap();
    cop0.status |= 0x8001; // IE and IM7.
    cop0.compare = (start / 2 + 2000) as u32;
    for (machine, cuts) in [
        (&machine, [(3, None), (1000, Some(401)), (5000, None)]),
        (&armed, [(2, None), (999, Some(800)), (5000, None)]),
    ] {
        let mut candidate = copy(machine);
        let mut reference = copy(machine);
        #[cfg(feature = "native-cpu")]
        let (mut mixed, mut native) = (
            copy(machine),
            crate::reference::native::NativeCpu::default(),
        );
        for (instructions, event) in cuts {
            let request = RunRequest {
                event_at: event
                    .map(|ticks| GuestTime::from_ticks(reference.cpu.time.ticks() + ticks)),
                ..budget(instructions)
            };
            let expected = reference.run_integer_ir(request).run;
            assert_eq!(candidate.run(request), expected, "{program:08x?}");
            assert_eq!(candidate.state_digest(), reference.state_digest());
            #[cfg(feature = "native-cpu")]
            {
                assert_eq!(mixed.run_native(request, &mut native), expected);
                assert_eq!(mixed.state_digest(), reference.state_digest());
            }
        }
        // A 32-byte backedge without a call link is not in the hint table.
        let hinted = expect_skip && program.len() < 10;
        assert_eq!(
            candidate.idle_ticks_skipped() > 300,
            hinted,
            "{program:08x?} {} {}",
            candidate.idle_ticks_skipped(),
            candidate.stall_ticks_skipped()
        );
    }
}

#[test]
fn short_cached_polls_batch_like_stepping() {
    let call = 0x0c00_0000 | ((LOOP_PC.0 as u32 + 16) >> 2 & 0x03ff_ffff);
    for program in [
        // lui; lw; beqz loop; nop
        &[LUI_V0, FLAG, 0x1040_fffd, 0][..],
        // The same with beql, whose slot runs only when taken.
        &[LUI_V0, FLAG, 0x5040_fffd, 0],
        // lw v0, 0x2000(t0); beqz loop; nop
        &[0x8d02_2000, 0x1040_fffe, 0],
        // jal f; nop; beqz loop; nop. f: lui; lw; jr ra; nop
        &[call, 0, 0x1040_fffd, 0, LUI_V0, FLAG, 0x03e0_0008, 0],
        // Mask interrupts around the test and restore Status.
        &[
            LUI_V0,
            FLAG,
            0x4008_6000, // mfc0 t0, Status
            0x2409_fffe, // addiu t1, zero, -2
            0x0109_4824, // and t1, t0, t1
            0x4089_6000, // mtc0 t1, Status
            0,
            0x4088_6000, // mtc0 t0, Status
            0x1040_fff7, // beqz v0, loop
            0,
        ],
        // An idle RSP's DMEM through KSEG1.
        &[0x3c02_a400, 0x8c42_0000, 0x1040_fffd, 0],
    ] {
        compare_short_poll(program, true);
    }
}

#[test]
fn a_short_uncached_ram_poll_is_stepped() {
    // The KSEG1 load sees DMA writes, so every lap must run.
    compare_short_poll(&[0x3c02_a000, FLAG, 0x1040_fffd, 0], false);
}

#[test]
fn only_a_lui_forming_the_next_load_base_heads_a_poll() {
    use crate::reference::poll::lui_feeds_load;
    assert!(lui_feeds_load(LUI_V0, FLAG));
    assert!(lui_feeds_load(LUI_V0, 0x9442_0002)); // lhu v0, 2(v0)
    // The walk proves no byte or signed halfword load.
    assert!(!lui_feeds_load(LUI_V0, 0x9042_0003)); // lbu v0, 3(v0)
    assert!(!lui_feeds_load(LUI_V0, 0x8c62_2000)); // lw v0, 0x2000(v1)
    assert!(!lui_feeds_load(LUI_V0, 0x2442_0001)); // addiu v0, v0, 1
    assert!(!lui_feeds_load(LUI_V0, 0xac42_2000)); // sw v0, 0x2000(v0)
    assert!(!lui_feeds_load(0x3442_8000, FLAG)); // ori v0, v0, 0x8000
}

#[test]
fn an_unstable_loop_under_a_lui_load_head_is_walked_only_briefly() {
    // lui t0; lw t3, 0x2000(t0); 28 counting words; b loop; or s2, s2, zero
    let mut program = vec![0x3c08_8000, 0x8d0b_2000];
    program.extend([0x2529_0001; 28]); // addiu t1, t1, 1
    program.extend([0x1000_ffe1, 0x0240_9025]);
    let mut machine = short_poll(&program);
    machine.device_deadlines = machine.next_device_deadlines();
    crate::reference::poll::WALKED.with(|walked| walked.set(0));
    assert!(machine.cached_poll_cost(&budget(10_000), 5000).is_none());
    assert!(crate::reference::poll::WALKED.with(std::cell::Cell::get) <= 12);
}
