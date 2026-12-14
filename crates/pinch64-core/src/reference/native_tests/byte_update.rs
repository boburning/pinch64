// SPDX-License-Identifier: GPL-3.0-or-later

use super::{
    DelaySlot, ExecutionExit, LOOP_PC, Machine, NativeCpu, PhysicalAddress, RunReport, RunRequest,
    VirtualAddress, boot_payload_at, budget, cached_address, check_dirty_cache_bytes, copy,
};

const BASE: u32 = 0x2600;
const BACKING: [u8; 8] = [0x55, 0x55, 0x55, 0x55, 0x00, 0x7e, 0xff, 0x55];
const BACKEDGE: DelaySlot = DelaySlot {
    branch_pc: VirtualAddress(LOOP_PC.0 + 16),
    resume_pc: LOOP_PC,
};
const END: VirtualAddress = VirtualAddress(LOOP_PC.0 + 24);
const LOOP_WORDS: [u32; 6] = [
    0x02c3_3021, // addu a2, s6, v1
    0x90c5_0000, // lbu a1, 0(a2)
    0x2463_0001, // addiu v1, v1, 1
    0x24a5_0001, // addiu a1, a1, 1
    0x1523_fffb, // bne t1, v1, loop
    0xa0c5_0000, // sb a1, 0(a2)
];

fn boot_byte_update([address, load, advance, update, branch, store]: [u32; 6]) -> Machine {
    let mut machine = boot_payload_at(
        &[
            0x3c08_8000,        // lui t0, 0x8000
            0x3508_0000 | BASE, // ori t0, t0, base
            0,
            0,
            0x9100_000d, // lbu zero, 13(t0), warm the first line
            0x9100_0010, // lbu zero, 16(t0), warm the next line
            0,
            0,
            address,
            load,
            advance,
            update,
            branch,
            store,
            0x9100_0010, // lbu zero, 16(t0), interlocks with the final store
        ],
        VirtualAddress(LOOP_PC.0 - 16),
    );
    for (offset, byte) in BACKING.into_iter().enumerate() {
        machine
            .record_test_write(PhysicalAddress(BASE + 12 + offset as u32), byte)
            .unwrap();
    }
    assert_eq!(machine.run(budget(4)).retired, 4);
    assert_eq!(machine.cpu.pc, LOOP_PC);
    let first = BASE + 13;
    let physical = PhysicalAddress(first);
    machine
        .dcache
        .as_mut()
        .unwrap()
        .hit_mut(cached_address(first), physical)
        .unwrap()
        .write(physical, &[0x00, 0x80, 0xff]);
    machine
}

#[test]
fn native_indexed_byte_update_reads_dirty_bytes_and_stops_at_the_line_end() {
    let mut machine = boot_byte_update(LOOP_WORDS);
    machine.cpu.gpr[3] = 13;
    machine.cpu.gpr[9] = 19;
    machine.cpu.gpr[22] = cached_address(BASE).0;
    assert_eq!(machine.run(budget(6)).retired, 6);
    assert_eq!(machine.cpu.pc, LOOP_PC);
    // The next ADDU must replace a2 even when it names another live line.
    machine.cpu.gpr[6] = cached_address(BASE + 17).0;
    let now = machine.cpu.time.ticks();
    let mut reference = copy(&machine);
    let mut native = NativeCpu::default();

    // Offsets 14 and 15 fit before the boundary. The next line already hits.
    assert_eq!(
        machine.try_native_loop(&budget(100), 0, BACKEDGE, &mut native),
        Some(12)
    );
    assert_eq!(reference.run(budget(12)).retired, 12);
    let stats = native.stats();
    assert_eq!(
        (stats.retired, stats.byte_reads, stats.byte_writes),
        (12, 2, 2)
    );
    let cpu = machine.observe_cpu();
    assert_eq!(cpu.time.ticks(), now + 12);
    assert_eq!(cpu.pc, LOOP_PC);
    assert_eq!(cpu.delay_slot, None);
    assert_eq!(cpu.register(3), Some(16));
    assert_eq!(cpu.register(5), Some(0x100));
    assert_eq!(cpu.register(6), Some(cached_address(BASE + 15).0));
    check_dirty_cache_bytes(&mut machine, BASE + 12, &[0x55, 0x01, 0x81, 0x00]);
    assert_eq!(machine.state_digest(), reference.state_digest());

    let finish = RunRequest {
        stop_at: Some(END),
        ..budget(100)
    };
    let complete = RunReport {
        exit: ExecutionExit::ReachedPc,
        retired: 18,
    };
    assert_eq!(machine.run_native(finish, &mut native), complete);
    assert_eq!(reference.run(finish), complete);
    let stats = native.stats();
    assert_eq!(
        (stats.retired, stats.byte_reads, stats.byte_writes),
        (24, 4, 4)
    );
    let cpu = machine.observe_cpu();
    assert_eq!(cpu.time.ticks(), now + 30);
    assert_eq!(cpu.delay_slot, None);
    assert_eq!(cpu.register(3), Some(19));
    assert_eq!(cpu.register(5), Some(0x100));
    assert_eq!(cpu.register(6), Some(cached_address(BASE + 18).0));
    assert_eq!(machine.cpu_stall.unwrap().pending, 1);
    check_dirty_cache_bytes(&mut machine, BASE + 16, &[0x01, 0x7f, 0x00, 0x55]);
    assert_eq!(
        machine.observe_bytes(PhysicalAddress(BASE + 12), BACKING.len()),
        Some(&BACKING[..])
    );
    assert_eq!(machine.state_digest(), reference.state_digest());
}

#[test]
fn native_indexed_byte_update_refuses_a_load_that_changes_the_address_base() {
    let [address, _, advance, _, branch, _] = LOOP_WORDS;
    let mut machine = boot_byte_update([
        address,
        0x90d6_0000, // lbu s6, 0(a2)
        advance,
        0x26d6_0001, // addiu s6, s6, 1
        branch,
        0xa0d6_0000, // sb s6, 0(a2)
    ]);
    machine.cpu.gpr[3] = cached_address(BASE + 13).0;
    machine.cpu.gpr[9] = cached_address(BASE + 15).0;
    machine.cpu.gpr[22] = 0;
    assert_eq!(machine.run(budget(6)).retired, 6);
    assert_eq!(machine.cpu.pc, LOOP_PC);
    assert_eq!(machine.cpu.gpr[22], 1);
    let mut reference = copy(&machine);
    let mut native = NativeCpu::default();
    assert_eq!(
        machine.try_native_loop(&budget(100), 0, BACKEDGE, &mut native),
        None
    );
    let stats = native.stats();
    assert_eq!(
        (
            stats.unsupported_region,
            stats.retired,
            stats.byte_reads,
            stats.byte_writes
        ),
        (1, 0, 0, 0)
    );
    assert_eq!(machine.state_digest(), reference.state_digest());

    // The first loaded byte changed s6 to one, so the second lap skips offset 14.
    let finish = RunRequest {
        stop_at: Some(END),
        ..budget(6)
    };
    let complete = RunReport {
        exit: ExecutionExit::ReachedPc,
        retired: 6,
    };
    assert_eq!(machine.run_native(finish, &mut native), complete);
    assert_eq!(reference.run(finish), complete);
    assert_eq!(machine.observe_cpu().register(22), Some(0x100));
    check_dirty_cache_bytes(&mut machine, BASE + 13, &[0x01, 0x80, 0x00]);
    assert_eq!(machine.state_digest(), reference.state_digest());
}
