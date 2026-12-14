// SPDX-License-Identifier: GPL-3.0-or-later

use super::{
    DATA, DelaySlot, ExecutionExit, GuestTime, LOOP_PC, Machine, NativeCpu, PhysicalAddress,
    RunReport, RunRequest, VirtualAddress, budget, cached_address, check_dirty_cache_bytes, copy,
};

const CODE: PhysicalAddress = PhysicalAddress(0x420);
const ORIGINAL: [u8; 8] = [0x87, 0x65, 0x43, 0x21, 0x10, 0x32, 0x54, 0x76];
const MODIFIED: [u8; 8] = [0x87, 0x65, 0x43, 0x22, 0x10, 0x32, 0x54, 0x76];
const RESTORE: VirtualAddress = VirtualAddress(LOOP_PC.0 + 32 * 4);
const BACKEDGE: DelaySlot = DelaySlot {
    branch_pc: VirtualAddress(LOOP_PC.0 + 30 * 4),
    resume_pc: LOOP_PC,
};
const RETIREMENTS: u64 = 35;
// The 32 caller words and three callee words issue in order. LW to ADDIU,
// SW to LHU, and LHU to BNE each add one clock on the warmed path.
const CLOCKS: u64 = 38;

fn poll_program() -> [u32; 36] {
    let mut program = [0; 36];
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
    machine.cpu.gpr[8] = cached_address(DATA.0).0;
    machine.cpu.gpr[13] = 0x4322;
    let warm = machine.run_integer_ir(budget(RETIREMENTS)).run;
    assert_eq!(warm.exit, ExecutionExit::BudgetExhausted);
    assert_eq!(warm.retired, RETIREMENTS);
    assert_eq!(machine.cpu.pc, LOOP_PC);
    assert_eq!(machine.cpu_stall.unwrap().pending, 0);
    check_dirty_cache_bytes(&mut machine, DATA.0, &ORIGINAL);
    machine
}

#[test]
fn native_poll_can_cross_video_reads_while_all_data_is_resident() {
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
    assert_eq!(m.run_native(request, &mut NativeCpu::default()), expected);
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
fn native_poll_retires_only_complete_repeats_before_an_observation() {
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
        let mut native = NativeCpu::default();
        let expected = RunReport {
            exit,
            retired: 10 * RETIREMENTS + prefix,
        };
        assert_eq!(candidate.run_native(request, &mut native), expected);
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
        check_dirty_cache_bytes(&mut candidate, DATA.0, &MODIFIED);
        assert_eq!(candidate.observe_bytes(DATA, 8), Some(ORIGINAL.as_slice()));
        assert!(candidate.idle_ticks_skipped() >= RETIREMENTS);
        assert!(candidate.stall_ticks_skipped() >= CLOCKS - RETIREMENTS);
        assert_eq!(native.stats().retired, 0);
        assert_eq!(native.stats().reference_retired, expected.retired);
    }
}

#[test]
fn native_poll_delivers_compare_after_the_store_interlock() {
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
    assert_eq!(
        candidate.run_native(budget(500), &mut NativeCpu::default()),
        expected
    );
    assert_eq!(reference.run(budget(500)), expected);
    assert_eq!(candidate.cpu.time.ticks(), start + elapsed);
    assert_eq!(
        candidate.cop0.as_ref().unwrap().epc,
        VirtualAddress(LOOP_PC.0 + 16)
    );
    assert_eq!(candidate.state_digest(), reference.state_digest());
    assert!(candidate.idle_ticks_skipped() >= RETIREMENTS);
    check_dirty_cache_bytes(&mut candidate, DATA.0, &MODIFIED);
}

#[test]
fn native_poll_leaves_a_stop_inside_the_callee_to_reference() {
    let mut candidate = warm_poll(poll_program());
    candidate.device_deadline = candidate.next_device_deadline();
    let mut reference = copy(&candidate);
    let mut native = NativeCpu::default();
    let start = candidate.cpu.time.ticks();
    let request = RunRequest {
        stop_at: Some(RESTORE),
        ..budget(500)
    };
    assert_eq!(
        candidate.try_native_loop(&request, 0, BACKEDGE, &mut native),
        None
    );
    let expected = RunReport {
        exit: ExecutionExit::ReachedPc,
        retired: 9,
    };
    assert_eq!(candidate.run_native(request, &mut native), expected);
    assert_eq!(reference.run_integer_ir(request).run, expected);
    assert_eq!(candidate.state_digest(), reference.state_digest());
    assert_eq!(candidate.cpu.pc, RESTORE);
    assert_eq!(candidate.cpu.time.ticks(), start + 12);
    check_dirty_cache_bytes(&mut candidate, DATA.0, &MODIFIED);
    assert_eq!(candidate.idle_ticks_skipped(), 0);
}

fn check_refusal(machine: &mut Machine, case: &str) {
    machine.device_deadline = machine.next_device_deadline();
    let mut native = NativeCpu::default();
    let digest = machine.state_digest();
    assert_eq!(
        machine.try_native_loop(&budget(500), 0, BACKEDGE, &mut native),
        None,
        "{case}"
    );
    assert_eq!(native.stats().unsupported_region, 1, "{case}");
    assert_eq!(machine.state_digest(), digest, "{case}");
    assert_eq!(machine.idle_ticks_skipped(), 0, "{case}");
}

#[test]
fn native_poll_rejects_changes_to_registers_cache_or_observable_accesses() {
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
    let address = cached_address(DATA.0);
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
