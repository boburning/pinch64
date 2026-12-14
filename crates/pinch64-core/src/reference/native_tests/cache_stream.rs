// SPDX-License-Identifier: GPL-3.0-or-later

use super::{
    DelaySlot, ExecutionExit, LOOP_PC, Machine, NativeCpu, PhysicalAddress, RunReport, RunRequest,
    VirtualAddress, boot_payload_at, budget, cached_address, check_dirty_cache_bytes, copy,
    finish_backedge_wait,
};

const SOURCE: u32 = 0x2680;
const DESTINATION: u32 = 0x26bc;
const INPUT: [u8; 16] = [
    0x81, 0x23, 0x45, 0x67, 0x43, 0x21, 0x65, 0x87, 0x01, 0x23, 0x45, 0x67, 0xff, 0x13, 0x57, 0x9b,
];

fn boot(destination: u32, count: u32, body: &[u32]) -> Machine {
    let mut payload = vec![
        0x3c02_8000,                          // lui v0, 0x8000
        0x3442_0000 | SOURCE,                 // ori v0, v0, source
        0x2446_0000 | (destination - SOURCE), // addiu a2, v0, distance
        0x240e_0000 | count,                  // addiu t6, zero, count
        0x9040_0000,                          // lbu zero, 0(v0)
        0x90c0_0000,                          // lbu zero, 0(a2)
        0x90c0_000c,                          // lbu zero, 12(a2)
        0,
    ];
    payload.extend_from_slice(body);
    let mut machine = boot_payload_at(&payload, VirtualAddress(LOOP_PC.0 - 32));
    for (i, byte) in INPUT.into_iter().enumerate() {
        machine
            .record_test_write(PhysicalAddress(SOURCE + i as u32), byte)
            .unwrap();
    }
    assert_eq!(machine.run(budget(8)).retired, 8);
    assert_eq!(machine.cpu.pc, LOOP_PC);
    machine
}

const BYTE_COPY: &[u32] = &[
    0x9048_0000, // lbu t0, 0(v0)
    0x24c6_0001, // addiu a2, a2, 1
    0x25ce_ffff, // addiu t6, t6, -1
    0x2442_0001, // addiu v0, v0, 1
    0x15c0_fffb, // bne t6, zero, loop
    0xa0c8_ffff, // sb t0, -1(a2)
    0x9049_0000, // lbu t1, 0(v0) also uses the data port
];
const BYTE_COPY_BACKEDGE: DelaySlot = DelaySlot {
    branch_pc: VirtualAddress(LOOP_PC.0 + 16),
    resume_pc: LOOP_PC,
};
const BYTE_COPY_END: VirtualAddress = VirtualAddress(LOOP_PC.0 + 24);

#[test]
fn native_cache_stream_resumes_a_byte_slot_wait_on_both_outcomes() {
    let mut machine = boot(DESTINATION, 5, BYTE_COPY);
    assert_eq!(machine.run(budget(6)).retired, 6);
    finish_backedge_wait(&mut machine, 1);
    let mut reference = copy(&machine);
    let mut native = NativeCpu::default();

    // Stop after three bytes at the line boundary, then run the last slot.
    for (count, clocks, pc) in [(18, 20, LOOP_PC), (6, 6, BYTE_COPY_END)] {
        let before = machine.cpu.time.ticks();
        assert_eq!(
            machine.try_native_loop(&budget(count), 0, BYTE_COPY_BACKEDGE, &mut native),
            Some(count)
        );
        assert_eq!(reference.run(budget(count)).retired, count);
        assert_eq!(machine.cpu.time.ticks() - before, clocks);
        assert_eq!(machine.cpu.pc, pc);
        assert_eq!(machine.cpu_stall.unwrap().pending, 1);
        assert_eq!(machine.state_digest(), reference.state_digest());
        finish_backedge_wait(&mut machine, 1);
        finish_backedge_wait(&mut reference, 1);
    }
    let stats = native.stats();
    assert_eq!((stats.byte_reads, stats.byte_writes), (4, 4));
    check_dirty_cache_bytes(&mut machine, DESTINATION, &INPUT[..5]);
    assert_eq!(machine.cpu.gpr[6], cached_address(DESTINATION + 5).0);
}

#[test]
fn native_cache_stream_batches_resident_lines_with_overlapping_cursors() {
    let destination = SOURCE + 12;
    let mut machine = boot(destination, 18, BYTE_COPY);
    assert_eq!(machine.run(budget(6)).retired, 6);
    finish_backedge_wait(&mut machine, 1);
    let now = machine.cpu.time.ticks();
    let mut reference = copy(&machine);
    let mut native = NativeCpu::default();
    let finish = RunRequest {
        stop_at: Some(BYTE_COPY_END),
        ..budget(120)
    };

    // One dispatch copies 3 bytes in the first shared line, 12 across two
    // different lines, and 2 in the second shared line.
    assert_eq!(
        machine.try_native_loop(&finish, 0, BYTE_COPY_BACKEDGE, &mut native),
        Some(102)
    );
    assert_eq!(
        reference.run(finish),
        RunReport {
            exit: ExecutionExit::ReachedPc,
            retired: 102,
        }
    );
    assert_eq!(
        machine.run_native(finish, &mut native),
        RunReport {
            exit: ExecutionExit::ReachedPc,
            retired: 0,
        }
    );
    assert_eq!(machine.cpu.time.ticks() - now, 118); // 102 issues and 16 interlocks
    assert_eq!(machine.cpu_stall.unwrap().pending, 1);
    assert_eq!(machine.cpu.pc, BYTE_COPY_END);
    assert_eq!(machine.cpu.delay_slot, None);
    assert_eq!(machine.cpu.gpr[2], cached_address(SOURCE + 18).0);
    assert_eq!(machine.cpu.gpr[6], cached_address(destination + 18).0);
    check_dirty_cache_bytes(
        &mut machine,
        destination,
        &[&INPUT[..12], &INPUT[..6]].concat(),
    );
    assert_eq!(machine.state_digest(), reference.state_digest());
    let stats = native.stats();
    assert_eq!(
        (stats.entries, stats.iterations, stats.retired),
        (3, 17, 102)
    );
    assert_eq!(
        (stats.byte_reads, stats.byte_writes, stats.data_guard),
        (17, 17, 0)
    );
}

#[test]
fn native_cache_stream_keeps_completed_lines_when_the_next_source_misses() {
    let mut machine = boot(DESTINATION, 18, BYTE_COPY);
    let next_source = SOURCE + 16;
    machine
        .record_test_write(PhysicalAddress(next_source), 0xe6)
        .unwrap();
    assert_eq!(machine.run(budget(6)).retired, 6);
    finish_backedge_wait(&mut machine, 1);
    // Isolate the next source fill from the RDRAM row left open by warmup.
    machine
        .ri
        .as_mut()
        .unwrap()
        .forget_read_row(next_source as usize);
    let now = machine.cpu.time.ticks();
    let mut reference = copy(&machine);
    let mut native = NativeCpu::default();

    // The two warmed destination lines allow 3 + 12 bytes before the
    // source cursor reaches the cold line.
    assert_eq!(
        machine.try_native_loop(&budget(120), 0, BYTE_COPY_BACKEDGE, &mut native),
        Some(90)
    );
    assert_eq!(reference.run(budget(90)).retired, 90);
    let stats = native.stats();
    assert_eq!(
        (stats.entries, stats.iterations, stats.retired),
        (2, 15, 90)
    );
    assert_eq!(
        (stats.byte_reads, stats.byte_writes, stats.data_guard),
        (15, 15, 0)
    );
    assert_eq!(machine.cpu.time.ticks() - now, 104); // 90 issues and 14 interlocks
    assert_eq!(machine.cpu_stall.unwrap().pending, 1);
    assert_eq!(machine.cpu.pc, LOOP_PC);
    assert_eq!(machine.cpu.delay_slot, None);
    assert_eq!(machine.cpu.gpr[2], cached_address(next_source).0);
    assert_eq!(machine.cpu.gpr[6], cached_address(DESTINATION + 16).0);
    assert!(
        machine
            .dcache
            .as_ref()
            .unwrap()
            .hit(cached_address(next_source), PhysicalAddress(next_source))
            .is_none()
    );
    check_dirty_cache_bytes(&mut machine, DESTINATION, &INPUT);
    assert_eq!(machine.state_digest(), reference.state_digest());

    let load = RunRequest {
        stop_at: Some(VirtualAddress(LOOP_PC.0 + 4)),
        ..budget(1)
    };
    let loaded = RunReport {
        exit: ExecutionExit::ReachedPc,
        retired: 1,
    };
    assert_eq!(machine.run_native(load, &mut native), loaded);
    assert_eq!(reference.run(load), loaded);
    assert_eq!(machine.cpu.time.ticks() - now, 106); // slot wait and load issue
    assert_eq!(machine.cpu_stall.unwrap().pending, 41); // isolated clean byte-load fill
    assert_eq!(machine.cpu.gpr[8], 0xe6);
    assert_eq!(native.stats().entries, 2);
    assert_eq!(native.stats().reference_retired, 1);
    assert_eq!(machine.state_digest(), reference.state_digest());
}

#[test]
fn native_cache_stream_fills_previous_bytes_without_reading_a_source() {
    let mut machine = boot(
        DESTINATION,
        4,
        &[
            0x25ce_ffff, // addiu t6, t6, -1
            0x24c6_0001, // addiu a2, a2, 1
            0x15c0_fffd, // bne t6, zero, loop
            0xa0ce_ffff, // sb t6, -1(a2)
        ],
    );
    let mut reference = copy(&machine);
    let mut native = NativeCpu::default();
    let finish = RunRequest {
        stop_at: Some(VirtualAddress(LOOP_PC.0 + 16)),
        ..budget(32)
    };
    assert_eq!(
        machine.run_native(finish, &mut native).exit,
        ExecutionExit::ReachedPc
    );
    assert_eq!(reference.run(finish).retired, 16);
    check_dirty_cache_bytes(&mut machine, DESTINATION, &[3, 2, 1, 0]);
    assert_eq!(machine.state_digest(), reference.state_digest());
    let stats = native.stats();
    assert_eq!((stats.byte_reads, stats.byte_writes), (0, 3), "{stats:?}");
}

const WORD_TRANSFORM: &[u32] = &[
    0x8c48_0000, // lw t0, 0(v0)
    0x24c6_0004, // addiu a2, a2, 4
    0x3908_ffff, // xori t0, t0, 0xffff
    0xacc8_fffc, // sw t0, -4(a2)
    0x2442_0004, // addiu v0, v0, 4
    0x25ce_ffff, // addiu t6, t6, -1
    0x15c0_fff9, // bne t6, zero, loop
    0,
];

#[test]
fn native_cache_stream_transforms_signed_words_in_issue_order() {
    for destination in [DESTINATION, SOURCE + 4] {
        let mut machine = boot(destination, 4, WORD_TRANSFORM);
        let mut native = NativeCpu::default();
        let mut reference = copy(&machine);
        let finish = RunRequest {
            stop_at: Some(VirtualAddress(LOOP_PC.0 + 32)),
            ..budget(40)
        };
        assert_eq!(
            machine.run_native(finish, &mut native).exit,
            ExecutionExit::ReachedPc
        );
        assert_eq!(reference.run(finish).retired, 32);
        let expected = if destination == DESTINATION {
            [0x8123_ba98u32, 0x4321_9a78, 0x0123_ba98, 0xff13_a864]
        } else {
            [0x8123_ba98, 0x8123_4567, 0x8123_ba98, 0x8123_4567]
        };
        assert_eq!(machine.cpu.gpr[8], expected[3] as i32 as i64 as u64);
        check_dirty_cache_bytes(
            &mut machine,
            destination,
            &expected.map(u32::to_be_bytes).concat(),
        );
        assert_eq!(machine.state_digest(), reference.state_digest());
        let stats = native.stats();
        assert_eq!((stats.reads, stats.writes), (3, 3), "{stats:?}");
    }
}

#[test]
fn native_cache_stream_guards_before_transforming_a_word() {
    let mut machine = boot(DESTINATION, 4, WORD_TRANSFORM);
    assert_eq!(machine.run(budget(8)).retired, 8);
    assert_eq!(machine.cpu.pc, LOOP_PC);
    let edge = DelaySlot {
        branch_pc: VirtualAddress(LOOP_PC.0 + 24),
        resume_pc: LOOP_PC,
    };
    let mut native = NativeCpu::default();
    // Reuse one plan with a misaligned source, a cold destination,
    // a store watchpoint and a misaligned destination.
    for (src, dst, watch) in [
        (SOURCE + 5, DESTINATION + 4, 0),
        (SOURCE + 4, DESTINATION + 0x104, 0),
        (SOURCE + 4, DESTINATION + 4, (DESTINATION + 4) | 1),
        (SOURCE + 4, DESTINATION + 6, 0),
    ] {
        machine.cpu.gpr[2] = cached_address(src).0;
        machine.cpu.gpr[6] = cached_address(dst).0;
        machine.cop0.as_mut().unwrap().watch_lo = watch;
        let before = machine.state_digest();
        let guards = native.stats().data_guard;
        assert_eq!(
            machine.try_native_loop(&budget(32), 0, edge, &mut native),
            None
        );
        assert_eq!(machine.state_digest(), before);
        assert_eq!(
            native.stats().data_guard,
            guards + 1,
            "{:?}",
            native.stats()
        );
    }
    assert_eq!(native.stats().entries, 0);
}

#[test]
fn native_cache_stream_rejects_a_store_using_the_wrong_cursor() {
    // An advanced cursor with displacement zero writes the following
    // byte, which can be on a different line from the one guarded at entry.
    let mut body = BYTE_COPY.to_vec();
    body[5] = 0xa0c8_0000; // sb t0, 0(a2)
    let mut machine = boot(DESTINATION, 4, &body);
    let mut reference = copy(&machine);
    let mut native = NativeCpu::default();
    assert_eq!(
        machine.run_native(budget(24), &mut native),
        reference.run(budget(24))
    );
    check_dirty_cache_bytes(&mut machine, DESTINATION + 1, &INPUT[..4]);
    assert_eq!(machine.state_digest(), reference.state_digest());
    assert_eq!(native.stats().entries, 0);
    assert!(native.stats().unsupported_region > 0);
}
