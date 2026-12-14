// SPDX-License-Identifier: GPL-3.0-or-later

use super::{
    Access, DelaySlot, ExecutionExit, LOOP_PC, Machine, NativeCpu, PhysicalAddress, RunReport,
    RunRequest, VirtualAddress, boot_payload_at, budget, cached_address, copy,
};

const SOURCE: u32 = 0x2608;
const DESTINATION: u32 = 0x2640;
const INPUT: [u16; 6] = [0x0124, 0x8122, 0x9244, 0xa566, 0xb688, 0xc7aa];
const BRANCH: VirtualAddress = VirtualAddress(LOOP_PC.0 + 28);
const END: VirtualAddress = VirtualAddress(LOOP_PC.0 + 36);
const FORWARD_EXIT: VirtualAddress = VirtualAddress(LOOP_PC.0 + 40);

fn boot_scan(input: [u16; 6]) -> Machine {
    let mut machine = boot_payload_at(
        &[
            0x3c08_8000,                              // lui t0, 0x8000
            0x3508_0000 | (SOURCE - 2),               // ori t0, t0, source - 2
            0x2509_0000 | (DESTINATION - SOURCE + 2), // addiu t1, t0, distance
            0x240a_0006,                              // addiu t2, zero, 6
            0x240c_0000,                              // addiu t4, zero, 0
            0x9500_0002,                              // lhu zero, 2(t0), warm the first line
            0x9500_000a,                              // lhu zero, 10(t0), warm the second line
            0x9520_0000,                              // lhu zero, 0(t1), warm the destination
            0x5580_0001,                              // loop: bnel t4, zero, advance
            0xa52d_0000,                              // sh t5, 0(t1), taken slot only
            0x2529_0002,                              // advance: addiu t1, t1, 2
            0x112e_0006,                              // beq t1, t6, forward_exit
            0x2508_0002,                              // addiu t0, t0, 2, on both outcomes
            0x950b_0000,                              // lhu t3, 0(t0)
            0x254a_ffff,                              // addiu t2, t2, -1
            0x1540_fff8,                              // bne t2, zero, loop
            0x316c_0001,                              // andi t4, t3, 1, on both outcomes
            0,                                        // terminal fallthrough
            0,                                        // forward_exit
        ],
        VirtualAddress(LOOP_PC.0 - 32),
    );
    for (offset, byte) in input.into_iter().flat_map(u16::to_be_bytes).enumerate() {
        machine
            .record_test_write(PhysicalAddress(SOURCE + offset as u32), byte)
            .unwrap();
    }
    assert_eq!(machine.run(budget(8)).retired, 8);
    assert_eq!(machine.observe_cpu().pc, LOOP_PC);
    machine.cpu.gpr[13] = 0x4a65;
    machine.cpu.gpr[14] = 0;
    // Finish the data fill and fetch both instruction lines before measuring.
    let registers = machine.cpu.gpr;
    // The last slot itself starts the second line. A second pass also
    // pays that stall without executing a taken store.
    for _ in 0..2 {
        assert_eq!(machine.run(budget(8)).retired, 8);
        assert_eq!(machine.cpu.pc, LOOP_PC);
        machine.cpu.gpr = registers;
    }
    assert_eq!(machine.cpu_stall.unwrap().pending, 0);
    machine
}

#[test]
fn native_halfword_scan_commits_the_forward_slot_and_zero_extends_the_load() {
    let mut machine = boot_scan(INPUT);
    machine.cpu.gpr[14] = cached_address(DESTINATION + 6).0;
    let mut reference = copy(&machine);
    let mut ir = copy(&machine);
    let mut native = NativeCpu::default();
    let now = machine.observe_cpu().time.ticks();
    let finish = RunRequest {
        stop_at: Some(FORWARD_EXIT),
        ..budget(100)
    };
    // Two full annulled rows take eight retirements and nine clocks each.
    // The third row exits after the forward slot, with four retirements and five clocks.
    let expected = RunReport {
        exit: ExecutionExit::ReachedPc,
        retired: 20,
    };
    assert_eq!(machine.run_native(finish, &mut native), expected);
    assert_eq!(reference.run(finish), expected);
    assert_eq!(ir.run_integer_ir(finish).run, expected);
    let stats = native.stats();
    assert_eq!(
        (stats.entries, stats.iterations, stats.side_exits),
        (1, 1, 1)
    );
    assert_eq!(stats.retired, 12);
    assert_eq!((stats.halfword_reads, stats.halfword_writes), (1, 0));
    let cpu = machine.observe_cpu();
    assert_eq!(cpu.time.ticks(), now + 23);
    assert_eq!(cpu.pc, FORWARD_EXIT);
    assert_eq!(cpu.delay_slot, None);
    assert_eq!(cpu.register(8), Some(cached_address(SOURCE + 4).0));
    assert_eq!(cpu.register(9), Some(cached_address(DESTINATION + 6).0));
    assert_eq!(cpu.register(10), Some(4));
    assert_eq!(cpu.register(11), Some(0x8122));
    assert_eq!(machine.state_digest(), reference.state_digest());
    assert_eq!(machine.state_digest(), ir.state_digest());
}

#[test]
fn native_halfword_scan_retires_the_ordinary_backedge_slot_on_fallthrough() {
    let mut input = INPUT;
    input[1] = 0x8123;
    let mut machine = boot_scan(input);
    machine.cpu.gpr[10] = 2;
    let mut reference = copy(&machine);
    let mut ir = copy(&machine);
    let mut native = NativeCpu::default();
    let now = machine.observe_cpu().time.ticks();
    let finish = RunRequest {
        stop_at: Some(END),
        ..budget(100)
    };
    let expected = RunReport {
        exit: ExecutionExit::ReachedPc,
        retired: 16,
    };
    assert_eq!(machine.run_native(finish, &mut native), expected);
    assert_eq!(reference.run(finish), expected);
    assert_eq!(ir.run_integer_ir(finish).run, expected);
    let stats = native.stats();
    assert_eq!(
        (stats.entries, stats.iterations, stats.side_exits),
        (1, 1, 0)
    );
    assert_eq!(stats.retired, 8);
    assert_eq!((stats.halfword_reads, stats.halfword_writes), (1, 0));
    let cpu = machine.observe_cpu();
    assert_eq!(cpu.time.ticks(), now + 18);
    assert_eq!(cpu.pc, END);
    assert_eq!(cpu.delay_slot, None);
    assert_eq!(cpu.register(8), Some(cached_address(SOURCE + 2).0));
    assert_eq!(cpu.register(10), Some(0));
    assert_eq!(cpu.register(11), Some(0x8123));
    assert_eq!(cpu.register(12), Some(1));
    assert_eq!(machine.state_digest(), reference.state_digest());
    assert_eq!(machine.state_digest(), ir.state_digest());
}

#[test]
fn native_halfword_scan_replays_the_taken_head_and_delivers_the_slot_fault() {
    for odd_input in [0, 1] {
        let mut input = INPUT;
        input[odd_input] = 0x8123;
        let mut machine = boot_scan(input);
        machine.cpu.gpr[9] += 1;
        machine.cop0.as_mut().unwrap().status &= !7;
        let mut reference = copy(&machine);
        let mut ir = copy(&machine);
        let mut native = NativeCpu::default();
        let now = machine.observe_cpu().time.ticks();
        let generated_rows = odd_input as u64;
        let rows = 1 + generated_rows;
        let address = cached_address(DESTINATION + 2 * rows as u32 + 1);
        // The taken BNEL retires after the annulled rows. Its misaligned SH faults.
        let expected = RunReport {
            exit: ExecutionExit::AddressErrorDelivered {
                address,
                access: Access::Store,
            },
            retired: 8 * rows + 1,
        };
        assert_eq!(machine.run_native(budget(100), &mut native), expected);
        assert_eq!(reference.run(budget(100)), expected);
        assert_eq!(ir.run_integer_ir(budget(100)).run, expected);
        let stats = native.stats();
        assert_eq!((stats.entries, stats.side_exits), (1, 1));
        assert_eq!(stats.iterations, generated_rows);
        assert_eq!(stats.zero_retirement_entries, 1 - generated_rows);
        assert_eq!(stats.retired, 8 * generated_rows);
        assert_eq!(
            (stats.halfword_reads, stats.halfword_writes),
            (generated_rows, 0)
        );
        let cpu = machine.observe_cpu();
        assert_eq!(cpu.time.ticks(), now + 9 * rows + 1);
        assert_eq!(cpu.delay_slot, None);
        assert_eq!(
            cpu.register(8),
            Some(cached_address(SOURCE + 2 * odd_input as u32).0)
        );
        assert_eq!(cpu.register(9), Some(address.0));
        assert_eq!(cpu.register(11), Some(0x8123));
        let cop0 = machine.cop0.as_ref().unwrap();
        assert_eq!(cop0.bad_vaddr, address);
        assert_eq!(cop0.epc, LOOP_PC);
        assert_eq!(cop0.cause & 0x8000_007c, 0x8000_0014);
        assert_eq!(machine.state_digest(), reference.state_digest());
        assert_eq!(machine.state_digest(), ir.state_digest());
    }
}

#[test]
fn native_halfword_scan_stops_at_the_first_source_line_end() {
    let mut machine = boot_scan(INPUT);
    // The first row loads at offset eight. Only offsets ten, twelve and fourteen
    // belong to the same guarded line, even with the following line already warm.
    assert_eq!(machine.run(budget(8)).retired, 8);
    let mut reference = copy(&machine);
    let mut ir = copy(&machine);
    let mut native = NativeCpu::default();
    let now = machine.observe_cpu().time.ticks();
    let edge = DelaySlot {
        branch_pc: BRANCH,
        resume_pc: LOOP_PC,
    };
    assert_eq!(
        machine.try_native_loop(&budget(100), 0, edge, &mut native),
        Some(24)
    );
    assert_eq!(reference.run(budget(24)).retired, 24);
    assert_eq!(ir.run_integer_ir(budget(24)).run.retired, 24);
    let stats = native.stats();
    assert_eq!(
        (stats.entries, stats.iterations, stats.side_exits),
        (1, 3, 0)
    );
    assert_eq!(stats.retired, 24);
    assert_eq!((stats.halfword_reads, stats.halfword_writes), (3, 0));
    let cpu = machine.observe_cpu();
    assert_eq!(cpu.time.ticks(), now + 27);
    assert_eq!(cpu.pc, LOOP_PC);
    assert_eq!(cpu.delay_slot, None);
    assert_eq!(cpu.register(8), Some(cached_address(SOURCE + 6).0));
    assert_eq!(cpu.register(9), Some(cached_address(DESTINATION + 8).0));
    assert_eq!(cpu.register(10), Some(2));
    assert_eq!(cpu.register(11), Some(0xa566));
    assert_eq!(machine.state_digest(), reference.state_digest());
    assert_eq!(machine.state_digest(), ir.state_digest());
}
