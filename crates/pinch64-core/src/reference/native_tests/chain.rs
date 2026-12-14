// SPDX-License-Identifier: GPL-3.0-or-later

use super::{
    DelaySlot, ExecutionExit, Machine, NativeCpu, PhysicalAddress, RunReport, RunRequest,
    VirtualAddress, boot_payload_at, budget, cached_address, check_dirty_cache_bytes, copy,
};

const HEAD: VirtualAddress = VirtualAddress(0xffff_ffff_8000_0410);
const FIRST_TABLE: u32 = 0x3100;
const SECOND_TABLE: u32 = 0x3200;
const WORD_TABLE: u32 = 0x3400;
const DESTINATION: u32 = 0x2800;
const DECREMENT: u32 = 0x24a5_ffff; // addiu a1, a1, -1
const SHORT_LEN: u64 = 14;
const LONG_LEN: u64 = 18;

fn boot_short_chain(warm_middle: bool, decrement: u32) -> Machine {
    boot_chain(
        &[
            0x0003_1083, // sra v0, v1, 2
            0x3042_007f, // andi v0, v0, 0x7f
            0x0122_1021, // addu v0, t1, v0
            0x9042_0000, // lbu v0, 0(v0)
            0x2484_0020, // addiu a0, a0, 32
            0x0142_1021, // addu v0, t2, v0
            0x9042_0000, // lbu v0, 0(v0)
            decrement,
            0x0002_1080, // sll v0, v0, 2
            0x0162_1021, // addu v0, t3, v0
            0x8c42_0000, // lw v0, 0(v0)
            0x0068_1821, // addu v1, v1, t0
            0x14a6_fff3, // bne a1, a2, head
            0xa482_ffe0, // sh v0, -32(a0)
        ],
        &[(3, 0x214), (5, 2), (6, 0), (8, 4)],
        warm_middle,
    )
}

fn boot_long_chain() -> Machine {
    boot_chain(
        &[
            0x0006_1283, // sra v0, a2, 10
            0x0007_1c03, // sra v1, a3, 16
            0x3042_0fc0, // andi v0, v0, 0x0fc0
            0x3063_003f, // andi v1, v1, 0x003f
            0x0043_1025, // or v0, v0, v1
            0x0122_1021, // addu v0, t1, v0
            0x9042_0000, // lbu v0, 0(v0)
            0x2484_0002, // addiu a0, a0, 2
            0x0142_1021, // addu v0, t2, v0
            0x9042_0000, // lbu v0, 0(v0)
            DECREMENT,
            0x0002_1080, // sll v0, v0, 2
            0x0162_1021, // addu v0, t3, v0
            0x8c42_0000, // lw v0, 0(v0)
            0x00ed_3821, // addu a3, a3, t5
            0x00cc_3021, // addu a2, a2, t4
            0x04a1_ffef, // bgez a1, head
            0xa482_fffe, // sh v0, -2(a0)
        ],
        &[
            (5, 2),
            (6, 0x1_5000),
            (7, 0x4a_0000),
            (12, 0x1_0000),
            (13, 0x3_0000),
        ],
        true,
    )
}

fn boot_chain(body: &[u32], registers: &[(usize, u64)], warm_middle: bool) -> Machine {
    let mut program = vec![
        if warm_middle {
            0x9140_00e2 // lbu zero, 0xe2(t2)
        } else {
            0x9140_20e2 // lbu zero, 0x20e2(t2) (same index, different tag)
        },
        0x8d60_03c4, // lw zero, 0x3c4(t3)
        0x9080_0000, // lbu zero, 0(a0)
        0x9120_008d, // lbu zero, 0x8d(t1) (second split index)
    ];
    program.extend_from_slice(body);
    let mut machine = boot_payload_at(&program, VirtualAddress(HEAD.0 - 16));
    for (address, bytes) in [
        (FIRST_TABLE + 0x05, &[0x81, 0xe2][..]),
        (FIRST_TABLE + 0x4a, &[0x81][..]),
        (FIRST_TABLE + 0x8d, &[0xe2][..]),
        (SECOND_TABLE + 0x81, &[0x16][..]),
        (SECOND_TABLE + 0xe2, &[0xf1][..]),
        (WORD_TABLE + 0x58, &[0x12, 0x34, 0x56, 0x78][..]),
        (WORD_TABLE + 0x3c4, &[0x80, 0x00, 0x81, 0x23][..]),
        (WORD_TABLE + 0x3cc, &[0x89, 0xab, 0xcd, 0xef][..]),
        (DESTINATION, &[0x55; 4][..]),
        (DESTINATION + 32, &[0x55; 4][..]),
    ] {
        for (offset, &byte) in bytes.iter().enumerate() {
            machine
                .record_test_write(PhysicalAddress(address + offset as u32), byte)
                .unwrap();
        }
    }
    for (register, address) in [
        (4, DESTINATION),
        (9, FIRST_TABLE),
        (10, SECOND_TABLE),
        (11, WORD_TABLE),
    ] {
        machine.cpu.gpr[register] = cached_address(address).0;
    }
    for &(register, value) in registers {
        machine.cpu.gpr[register] = value;
    }
    // Retire a reference iteration to warm the code and first set of reads.
    let count = program.len() as u64;
    assert_eq!(machine.run(budget(count)).retired, count);
    assert_eq!(machine.observe_cpu().pc, HEAD);
    machine
}

fn backedge(length: u64) -> DelaySlot {
    DelaySlot {
        branch_pc: VirtualAddress(HEAD.0 + (length - 2) * 4),
        resume_pc: HEAD,
    }
}

fn check_prefix(
    machine: &mut Machine,
    reference: &mut Machine,
    length: u64,
    resume_pc: VirtualAddress,
) -> NativeCpu {
    let edge = backedge(length);
    let mut native = NativeCpu::default();
    assert_eq!(
        machine.try_native_loop(&budget(length), 0, edge, &mut native),
        Some(length - 1)
    );
    assert_eq!(reference.run(budget(length - 1)).retired, length - 1);
    let stats = native.stats();
    assert_eq!(
        (stats.entries, stats.retired, stats.byte_reads, stats.reads),
        (1, length - 1, 2, 1),
        "{stats:?}"
    );
    assert_eq!(stats.halfword_writes, 0);
    let cpu = machine.observe_cpu();
    assert_eq!(cpu.pc, VirtualAddress(edge.branch_pc.0 + 4));
    assert_eq!(cpu.delay_slot, Some(DelaySlot { resume_pc, ..edge }));
    assert_eq!(cpu.register(2), Some(0xffff_ffff_8000_8123));
    assert_eq!(machine.state_digest(), reference.state_digest());
    native
}

#[test]
fn native_lookup_chain_runs_the_fallthrough_store_in_reference() {
    let mut machine = boot_short_chain(true, DECREMENT);
    let mut reference = copy(&machine);
    let end = VirtualAddress(HEAD.0 + SHORT_LEN * 4);
    let mut native = check_prefix(&mut machine, &mut reference, SHORT_LEN, end);
    let finish = RunRequest {
        stop_at: Some(end),
        ..budget(1)
    };
    let complete = RunReport {
        exit: ExecutionExit::ReachedPc,
        retired: 1,
    };
    assert_eq!(machine.run_native(finish, &mut native), complete);
    assert_eq!(reference.run(finish), complete);
    check_dirty_cache_bytes(&mut machine, DESTINATION + 32, &[0x81, 0x23, 0x55, 0x55]);
    assert_eq!(native.stats().halfword_writes, 0);
    assert_eq!(machine.state_digest(), reference.state_digest());
}

#[test]
fn native_lookup_chain_preserves_the_secondary_index_on_a_backedge() {
    let mut machine = boot_long_chain();
    let mut reference = copy(&machine);
    let mut native = check_prefix(&mut machine, &mut reference, LONG_LEN, HEAD);
    let cpu = machine.observe_cpu();
    assert_eq!(cpu.register(3), Some(0x0d));
    assert_eq!(cpu.register(6), Some(0x3_5000));
    assert_eq!(cpu.register(7), Some(0x50_0000));

    let complete = RunReport {
        exit: ExecutionExit::BudgetExhausted,
        retired: 1,
    };
    assert_eq!(machine.run_native(budget(1), &mut native), complete);
    assert_eq!(reference.run(budget(1)), complete);
    assert_eq!(machine.observe_cpu().pc, HEAD);
    check_dirty_cache_bytes(&mut machine, DESTINATION, &[0x56, 0x78, 0x81, 0x23]);
    assert_eq!(native.stats().halfword_writes, 0);
    assert_eq!(machine.state_digest(), reference.state_digest());
}

#[test]
fn native_lookup_chain_declines_a_cold_middle_byte() {
    let mut machine = boot_short_chain(false, DECREMENT);
    let mut reference = copy(&machine);
    let mut native = NativeCpu::default();
    assert_eq!(
        machine.try_native_loop(&budget(SHORT_LEN), 0, backedge(SHORT_LEN), &mut native),
        None
    );
    let stats = native.stats();
    assert_eq!(
        (
            stats.data_guard,
            stats.entries,
            stats.byte_reads,
            stats.reads
        ),
        (1, 0, 0, 0),
        "{stats:?}"
    );
    assert_eq!(machine.state_digest(), reference.state_digest());

    let load = RunReport {
        exit: ExecutionExit::BudgetExhausted,
        retired: 7,
    };
    assert_eq!(machine.run_native(budget(7), &mut native), load);
    assert_eq!(reference.run(budget(7)), load);
    assert_eq!(machine.observe_cpu().register(2), Some(0xf1));
    assert_eq!(machine.cpu_stall.unwrap().pending, 41); // clean byte-load fill
    assert_eq!(machine.state_digest(), reference.state_digest());
}

#[test]
fn native_lookup_chain_declines_an_advance_that_clobbers_the_word_table_base() {
    let mut machine = boot_short_chain(true, 0x256b_0004); // addiu t3, t3, 4
    let mut reference = copy(&machine);
    let mut native = NativeCpu::default();
    assert_eq!(
        machine.try_native_loop(&budget(SHORT_LEN), 0, backedge(SHORT_LEN), &mut native),
        None
    );
    assert_eq!(native.stats().unsupported_region, 1);
    assert_eq!(machine.state_digest(), reference.state_digest());

    let load = RunReport {
        exit: ExecutionExit::BudgetExhausted,
        retired: 11,
    };
    assert_eq!(machine.run_native(budget(11), &mut native), load);
    assert_eq!(reference.run(budget(11)), load);
    assert_eq!(
        machine.observe_cpu().register(2),
        Some(0xffff_ffff_89ab_cdef)
    );
    assert_eq!(machine.state_digest(), reference.state_digest());
}
