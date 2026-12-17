// SPDX-License-Identifier: GPL-3.0-or-later

//! An overlay loaded by PI DMA over compiled code, as a game loads one:
//! the guest copies a new body from the cartridge onto a hot loop, then
//! invalidates the instruction line before calling it. The DMA writes
//! RDRAM only, so until the line is invalidated both engines must keep
//! executing the old instructions: an instruction-cache hit keeps its
//! instruction when DMA or other writes change RDRAM (NEC VR4300 manual
//! §§11.2–11.3; libultra's osInvalICache page asks for the invalidation
//! after DMA-ing code). Then B replaces A and A
//! replaces B, each visible only after `CACHE Hit_Invalidate_I`.
//!
//! The first pair of tests overlays a loop that the loop engine compiles;
//! the second overlays a leaf that the block engine compiles.

use super::{ExecutionExit, NativeCpu, VirtualAddress, boot_payload_at, budget, copy};
use crate::RunRequest;

const MAIN: VirtualAddress = VirtualAddress(0xffff_ffff_8000_0440);
const FINISH: VirtualAddress = VirtualAddress(0xffff_ffff_8000_0494);

/// The subroutine at 0x80000420, one instruction line: six passes of
/// `t3 += step` on the cached word at `t0`, then return.
const fn body(step: u32) -> [u32; 8] {
    [
        0x8d0b_0000,        // loop: lw t3, 0(t0)
        0x256b_0000 | step, // addiu t3, t3, step
        0xad0b_0000,        // sw t3, 0(t0)
        0x2529_ffff,        // addiu t1, t1, -1
        0x1520_fffb,        // bne t1, zero, loop
        0x2529_ffff,        // addiu t1, t1, -1 (from 11: six passes)
        0x03e0_0008,        // jr ra
        0,
    ]
}

const A: [u32; 8] = body(3);
const B: [u32; 8] = body(11);

/// Payload at RDRAM 0x400 (cartridge 0x1000). Overlay A is at 0x500
/// (cartridge 0x1100) and B at 0x520 (cartridge 0x1120).
fn payload(invalidate_b: bool) -> Vec<u32> {
    let invalidate = 0xbdf0_0000; // cache Hit_Invalidate_I, 0(t7)
    let mut words = vec![0x0800_0110, 0, 0, 0, 0, 0, 0, 0]; // j main
    words.extend(A);
    words.extend([
        0x3c08_8000, // main: lui t0, $8000
        0x3508_2000, // ori t0, t0, $2000
        0xad00_0000, // sw zero, 0(t0)
        0x3c0f_8000, // lui t7, $8000
        0x35ef_0420, // ori t7, t7, $0420 (the loop's line)
        0x0c00_0108, // jal loop: A
        0x2409_000b, // addiu t1, zero, 11
        0x3c04_1000, // lui a0, $1000
        0x0c00_0127, // jal dma
        0x3484_1120, // ori a0, a0, $1120 (B)
        0x0c00_0108, // jal loop: still A, the line is unchanged
        0x2409_000b, // addiu t1, zero, 11
        if invalidate_b { invalidate } else { 0 },
        0x0c00_0108, // jal loop: B when invalidated
        0x2409_000b, // addiu t1, zero, 11
        0x3c04_1000, // lui a0, $1000
        0x0c00_0127, // jal dma
        0x3484_1100, // ori a0, a0, $1100 (A)
        invalidate,
        0x0c00_0108, // jal loop: A again
        0x2409_000b, // addiu t1, zero, 11
        0x1000_ffff, // finish: b finish
        0,
    ]);
    words.extend(DMA);
    assert_eq!(words.len() * 4, 0xd4);
    overlays(words, A, B)
}

/// Copies 32 bytes from cartridge address `a0` over the line at RDRAM
/// 0x420, then waits for the PI.
const DMA: [u32; 14] = [
    0x3c0c_a460, // dma: lui t4, $a460 (PI)
    0x240d_0420, // addiu t5, zero, $0420
    0xad8d_0000, // sw t5, PI_DRAM_ADDR
    0xad84_0004, // sw a0, PI_CART_ADDR
    0x240d_001f, // addiu t5, zero, 31
    0xad8d_000c, // sw t5, PI_WR_LEN (32 bytes into RDRAM)
    0x8d8e_0010, // poll: lw t6, PI_STATUS
    0x31ce_0003, // andi t6, t6, 3 (DMA or I/O busy)
    0x15c0_fffd, // bne t6, zero, poll
    0,
    0x240d_0002, // addiu t5, zero, 2
    0xad8d_0010, // sw t5, PI_STATUS (clear the interrupt)
    0x03e0_0008, // jr ra
    0,
];

fn overlays(mut words: Vec<u32>, a: [u32; 8], b: [u32; 8]) -> Vec<u32> {
    words.resize(0x40, 0);
    words.extend(a);
    words.extend(b);
    words
}

/// A straight block at 0x80000420 for the block engine: one `t3 += step`
/// on the cached word at `t0`, then return.
const fn leaf(step: u32) -> [u32; 8] {
    [
        0x8d0b_0000,        // lw t3, 0(t0)
        0x256b_0000 | step, // addiu t3, t3, step
        0xad0b_0000,        // sw t3, 0(t0)
        0x03e0_0008,        // jr ra
        0,
        0,
        0,
        0,
    ]
}

/// Each phase calls the leaf `CALLS` times from a counting driver. This
/// must stay above the block engine's 4,096-visit threshold so that each
/// phase that changes the code recompiles and then runs it natively.
const CALLS: u64 = 5000;
const _: () = assert!(CALLS <= 0xffff); // an ORI immediate

/// The same phases as [`payload`], calling [`leaf`] from a driver. Main
/// keeps the same 21 words before `finish`, so `MAIN` and `FINISH` match.
fn block_payload(invalidate_b: bool) -> Vec<u32> {
    let invalidate = 0xbdf0_0000; // cache Hit_Invalidate_I, 0(t7)
    let mut words = vec![0x0800_0110, 0, 0, 0, 0, 0, 0, 0]; // j main
    words.extend(leaf(3));
    words.extend([
        0x3c08_8000, // main: lui t0, $8000
        0x3508_2000, // ori t0, t0, $2000
        0xad00_0000, // sw zero, 0(t0)
        0x3c0f_8000, // lui t7, $8000
        0x35ef_0420, // ori t7, t7, $0420 (the leaf's line)
        0x0c00_0127, // jal drive: A
        0,
        0x3c04_1000, // lui a0, $1000
        0x0c00_0130, // jal dma
        0x3484_1120, // ori a0, a0, $1120 (B)
        0x0c00_0127, // jal drive: still A, the line is unchanged
        0,
        if invalidate_b { invalidate } else { 0 },
        0x0c00_0127, // jal drive: B when invalidated
        0,
        0x3c04_1000, // lui a0, $1000
        0x0c00_0130, // jal dma
        0x3484_1100, // ori a0, a0, $1100 (A)
        invalidate,
        0x0c00_0127, // jal drive: A again
        0,
        0x1000_ffff, // finish: b finish
        0,
        0x03e0_8825,                // drive: or s1, ra, zero
        0x3410_0000 | CALLS as u32, // ori s0, zero, CALLS
        0x0c00_0108,                // next: jal leaf
        0,
        0x2610_ffff, // addiu s0, s0, -1
        0x1600_fffc, // bne s0, zero, next
        0,
        0x0220_0008, // jr s1
        0,
    ]);
    words.extend(DMA);
    assert_eq!(words.len() * 4, 0xf8);
    overlays(words, leaf(3), leaf(11))
}

fn run(invalidate_b: bool) -> (u64, NativeCpu) {
    run_payload(&payload(invalidate_b))
}

fn run_payload(payload: &[u32]) -> (u64, NativeCpu) {
    let mut machine = boot_payload_at(payload, MAIN);
    let mut reference = copy(&machine);
    let mut native = NativeCpu::default();
    let request = RunRequest {
        stop_at: Some(FINISH),
        ..budget(1_000_000)
    };
    let report = machine.run_native(request, &mut native);
    assert_eq!(report.exit, ExecutionExit::ReachedPc);
    assert_eq!(report, reference.run(request));
    // The running total names the first wrong phase before the digest.
    assert_eq!(machine.cpu.gpr[11], reference.cpu.gpr[11]);
    assert_eq!(machine.state_digest(), reference.state_digest());
    (machine.cpu.gpr[11], native)
}

#[test]
fn a_dma_overlay_runs_only_after_its_instruction_line_is_invalidated() {
    let (total, native) = run(true);
    // Six passes per call: A, A (stale line after the DMA), B, then A.
    assert_eq!(total, 6 * (3 + 3 + 11 + 3));
    // Each call enters the compiled loop once and runs its last five
    // passes; the loop words change before the third and fourth calls.
    let stats = native.stats();
    assert_eq!(
        (stats.entries, stats.iterations, stats.changed_code),
        (4, 20, 2),
        "{stats:?}"
    );
}

#[test]
fn a_dma_overlay_without_invalidation_keeps_the_old_instructions() {
    // Leaving out the invalidation after loading B keeps A visible for
    // the third call. The later invalidation then loads A over A.
    let (total, native) = run(false);
    assert_eq!(total, 6 * (3 + 3 + 3 + 3));
    // The compiled loop never sees B while A is resident.
    let stats = native.stats();
    assert_eq!(
        (stats.entries, stats.iterations, stats.changed_code),
        (4, 20, 0),
        "{stats:?}"
    );
}

#[test]
fn a_dma_overlay_reaches_the_block_engine_only_after_invalidation() {
    let (total, native) = run_payload(&block_payload(true));
    assert_eq!(total, CALLS * (3 + 3 + 11 + 3));
    // Two block sites hold the leaf: the driver's call joined to it, and
    // the leaf alone. Each sees both overlays become visible, discards its
    // block and compiles the new code. Every native leaf run is one load.
    let stats = native.stats();
    assert_eq!(stats.changed_code, 4, "{stats:?}");
    assert!(stats.reads > CALLS, "{stats:?}");
}

#[test]
fn a_dma_overlay_without_invalidation_keeps_the_old_block() {
    let (total, native) = run_payload(&block_payload(false));
    assert_eq!(total, CALLS * (3 + 3 + 3 + 3));
    let stats = native.stats();
    assert_eq!(stats.changed_code, 0, "{stats:?}");
    assert!(stats.reads > CALLS, "{stats:?}");
}

/// Big-endian bytes of an instruction line, as RDRAM holds them.
fn line_bytes(words: [u32; 8]) -> [u8; 32] {
    let bytes: Vec<u8> = words.into_iter().flat_map(u32::to_be_bytes).collect();
    bytes.try_into().unwrap()
}

#[test]
fn the_code_record_names_both_overlay_loads_and_each_version_of_the_line() {
    for (payload, a, b) in [
        (payload(true), A, B),
        (block_payload(true), leaf(3), leaf(11)),
    ] {
        let mut plain = boot_payload_at(&payload, MAIN);
        let mut reference = copy(&plain);
        let mut native = copy(&plain);
        reference.enable_code_record();
        native.enable_code_record();
        let request = RunRequest {
            stop_at: Some(FINISH),
            ..budget(1_000_000)
        };
        let report = plain.run(request);
        assert_eq!(report.exit, ExecutionExit::ReachedPc);
        assert_eq!(reference.run(request), report);
        assert_eq!(
            native.run_native(request, &mut NativeCpu::default()),
            report
        );
        // Observation changes nothing the guest or the digest can see.
        assert_eq!(reference.state_digest(), plain.state_digest());
        assert_eq!(native.state_digest(), plain.state_digest());

        let record = reference.take_code_record().unwrap();
        // Generated code runs only from filled lines, so both engines
        // fetch the same lines at the same guest times.
        assert_eq!(native.take_code_record().unwrap(), record);
        assert_eq!(record.dropped, 0);
        // The DMA routine writes PI_DRAM_ADDR 0x420, PI_CART_ADDR a0 and
        // PI_WR_LEN 31: B first, then A back.
        let loads: Vec<_> = record
            .loads
            .iter()
            .map(|load| (load.cartridge, load.dram, load.length))
            .collect();
        assert_eq!(loads, [(0x1000_1120, 0x420, 32), (0x1000_1100, 0x420, 32)]);
        // A fills first, B only after the invalidation that follows its
        // load. A's return is the same bytes, so it is not repeated.
        let overlaid: Vec<_> = record
            .lines
            .iter()
            .filter(|line| line.physical.0 == 0x420)
            .collect();
        assert_eq!(
            overlaid.iter().map(|line| line.bytes).collect::<Vec<_>>(),
            [line_bytes(a), line_bytes(b)]
        );
        assert!(overlaid[0].at < record.loads[0].at);
        assert!(record.loads[0].at < overlaid[1].at);
        assert!(overlaid[1].at < record.loads[1].at);
        // Every fetched line is reported once, aligned, with its bytes.
        for line in &record.lines {
            assert_eq!(line.physical.0 % 32, 0);
        }
        // A drained record starts empty.
        assert_eq!(reference.take_code_record(), Some(Default::default()));
        assert_eq!(plain.take_code_record(), None);
    }
}

#[test]
fn store_tracking_keeps_native_execution_stepped_and_leaves_dma_code_unattributed() {
    let mut plain = boot_payload_at(&block_payload(true), MAIN);
    let mut reference = copy(&plain);
    let mut native = copy(&plain);
    reference.enable_code_store_record();
    native.enable_code_store_record();
    let request = RunRequest {
        stop_at: Some(FINISH),
        ..budget(1_000_000)
    };
    let report = plain.run(request);
    assert_eq!(reference.run(request), report);
    let mut engine = NativeCpu::default();
    assert_eq!(native.run_native(request, &mut engine), report);
    assert_eq!(engine.stats().retired, 0);
    assert_eq!(reference.state_digest(), plain.state_digest());
    assert_eq!(native.state_digest(), plain.state_digest());
    let record = reference.take_code_record().unwrap();
    assert_eq!(native.take_code_record().unwrap(), record);
    // The PI wrote both overlay versions, so no CPU store names them.
    let overlaid: Vec<_> = record
        .lines
        .iter()
        .filter(|line| line.physical.0 == 0x420)
        .collect();
    assert_eq!(overlaid.len(), 2);
    for line in overlaid {
        assert_eq!(line.stores, [None; 8]);
    }
}

#[test]
fn the_code_record_ignores_a_length_write_while_the_pi_is_busy() {
    // Start one transfer, then write PI_WR_LEN again before it finishes.
    // The second write starts nothing, so only the first is a load.
    let program = [
        0x3c0c_a460, // lui t4, $a460 (PI)
        0x240d_0420, // addiu t5, zero, $0420
        0xad8d_0000, // sw t5, PI_DRAM_ADDR
        0x3c04_1000, // lui a0, $1000
        0x3484_1120, // ori a0, a0, $1120
        0xad84_0004, // sw a0, PI_CART_ADDR
        0x240d_001f, // addiu t5, zero, 31
        0xad8d_000c, // sw t5, PI_WR_LEN: starts a transfer
        0xad8d_000c, // sw t5, PI_WR_LEN: the PI is still busy
        0x8d8e_0010, // poll: lw t6, PI_STATUS
        0x31ce_0003, // andi t6, t6, 3
        0x15c0_fffd, // bne t6, zero, poll
        0,
        0x1000_ffff, // finish: b finish
        0,
    ];
    let start = VirtualAddress(0xffff_ffff_8000_0400);
    let mut machine = boot_payload_at(&overlays(program.to_vec(), A, B), start);
    machine.enable_code_record();
    let report = machine.run(RunRequest {
        stop_at: Some(VirtualAddress(0xffff_ffff_8000_0434)),
        ..budget(100_000)
    });
    assert_eq!(report.exit, ExecutionExit::ReachedPc);
    let record = machine.take_code_record().unwrap();
    let loads: Vec<_> = record
        .loads
        .iter()
        .map(|load| (load.cartridge, load.dram, load.length))
        .collect();
    assert_eq!(loads, [(0x1000_1120, 0x420, 32)]);
}
