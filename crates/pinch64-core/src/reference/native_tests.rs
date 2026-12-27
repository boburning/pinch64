// SPDX-License-Identifier: GPL-3.0-or-later

use super::NativeCpu;
use super::block::refuse_fills;
use crate::tlb::TlbOperation;
use crate::{
    Access, CartridgeImage, DelaySlot, ExecutionExit, GuestTime, Machine, PhysicalAddress,
    RunReport, RunRequest, SoftwareException, TlbFault, VirtualAddress,
};

#[path = "native_tests/block_fill.rs"]
mod block_fill;
#[path = "native_tests/branch_slot.rs"]
mod branch_slot;
#[path = "native_tests/byte_update.rs"]
mod byte_update;
#[path = "native_tests/cache_stream.rs"]
mod cache_stream;
#[path = "native_tests/call_loop.rs"]
mod call_loop;
#[path = "native_tests/call_return.rs"]
mod call_return;
#[path = "native_tests/chain.rs"]
mod chain;
#[path = "native_tests/code_patch.rs"]
mod code_patch;
#[path = "native_tests/conditional.rs"]
mod conditional;
#[path = "native_tests/direct_call.rs"]
mod direct_call;
#[path = "native_tests/dma_overlay.rs"]
mod dma_overlay;
#[path = "native_tests/fallthrough.rs"]
mod fallthrough;
#[path = "native_tests/generated_blocks.rs"]
mod generated_blocks;
#[path = "native_tests/halfword_copy.rs"]
mod halfword_copy;
#[path = "native_tests/halfword_scan.rs"]
mod halfword_scan;
#[path = "native_tests/hot_backedge.rs"]
mod hot_backedge;
#[path = "native_tests/hot_bc1.rs"]
mod hot_bc1;
#[path = "native_tests/hot_block.rs"]
mod hot_block;
#[path = "native_tests/hot_checked.rs"]
mod hot_checked;
#[path = "native_tests/hot_compare.rs"]
mod hot_compare;
#[path = "native_tests/hot_cop0.rs"]
mod hot_cop0;
#[path = "native_tests/hot_cop1.rs"]
mod hot_cop1;
#[path = "native_tests/hot_cop1_memory.rs"]
mod hot_cop1_memory;
#[path = "native_tests/hot_doubleword.rs"]
mod hot_doubleword;
#[path = "native_tests/hot_merge.rs"]
mod hot_merge;
#[path = "native_tests/hot_moves.rs"]
mod hot_moves;
#[path = "native_tests/hot_product.rs"]
mod hot_product;
#[path = "native_tests/indexed.rs"]
mod indexed;
#[path = "native_tests/indirect_target.rs"]
mod indirect_target;
#[path = "native_tests/long_block.rs"]
mod long_block;
#[path = "native_tests/mapped_code.rs"]
mod mapped_code;
#[path = "poll_tests.rs"]
mod poll;
#[path = "receive_service_tests.rs"]
mod receive_service_tests;
#[path = "native_tests/region_restart.rs"]
mod region_restart;
#[path = "native_tests/region_spares.rs"]
mod region_spares;
#[path = "native_tests/register_prefix.rs"]
mod register_prefix;
#[path = "native_tests/replacement.rs"]
mod replacement;
#[path = "native_tests/short_call.rs"]
mod short_call;
#[path = "native_tests/word_product.rs"]
mod word_product;
#[path = "native_tests/word_scan.rs"]
mod word_scan;

impl Machine {
    fn try_native_loop(
        &mut self,
        request: &RunRequest,
        retired: u64,
        edge: DelaySlot,
        engine: &mut NativeCpu,
    ) -> Option<u64> {
        self.run_native_region(request, retired, edge, engine)
            .map(|(count, _)| count)
    }
}

const LOOP_PC: VirtualAddress = VirtualAddress(0xffff_ffff_8000_0420);
const BRANCH_PC: VirtualAddress = VirtualAddress(LOOP_PC.0 + 16);
const SLOT_PC: VirtualAddress = VirtualAddress(LOOP_PC.0 + 20);
const FINISH_PC: VirtualAddress = VirtualAddress(LOOP_PC.0 + 28);
const DATA: PhysicalAddress = PhysicalAddress(0x2000);

fn boot_loop() -> Machine {
    let payload = [
        0x3c08_8000u32, // lui t0, $8000
        0x3508_2000,    // ori t0, t0, $2000 (cached data word)
        0x3c0b_7fff,    // lui t3, $7fff
        0x356b_fff8,    // ori t3, t3, $fff8 (seed just short of word sign change)
        0xad0b_0000,    // sw t3, 0(t0)
        0x2409_002f,    // addiu t1, zero, 47
        0,
        0,
        0x8d0b_0000, // loop: lw t3, 0(t0)
        0x256b_0003, // addiu t3, t3, 3
        0xad0b_0000, // sw t3, 0(t0)
        0x2529_ffff, // addiu t1, t1, -1
        0x1520_fffb, // bne t1, zero, loop
        0x2529_ffff, // addiu t1, t1, -1 (also on the final, untaken branch)
        0xbd15_0000, // cache Hit_Writeback_Invalidate_D, 0(t0)
        0,
    ];
    let mut machine = boot_payload(&payload);
    // Warm the instruction line, then stop exactly at the loop head with
    // both cache lines warm. The first update has already taken effect.
    assert_eq!(
        machine.run(budget(6)),
        RunReport {
            exit: ExecutionExit::BudgetExhausted,
            retired: 6,
        }
    );
    check_prefix(&machine, LOOP_PC, 45, 0x7fff_fffb);
    machine
}

fn boot_payload(payload: &[u32]) -> Machine {
    boot_payload_at(payload, LOOP_PC)
}

fn boot_payload_at(payload: &[u32], pc: VirtualAddress) -> Machine {
    let mut rom = include_bytes!("../../tests/fixtures/libdragon-ipl3-compat.z64").to_vec();
    // IPL3's copy length affects the first blank VI deadline seen by each
    // loop. Give the short fixtures the same 320-byte transfer. Tests
    // that require a specific number of passes may still need to run
    // through a nearby line first as device timing changes.
    let bytes = size_of_val(payload).max(320);
    rom[0x10..0x14].copy_from_slice(&(bytes as u32).to_be_bytes());
    let end = rom.len() + bytes;
    rom.extend(payload.iter().copied().flat_map(u32::to_be_bytes));
    rom.resize(end, 0);
    let mut machine = Machine::start_cartridge_ipl3(CartridgeImage::from_bytes(rom).unwrap())
        .expect("authentic libdragon compatibility IPL3");
    assert_eq!(
        machine
            .run(RunRequest {
                stop_at: Some(pc),
                ..budget(2_000_000)
            })
            .exit,
        ExecutionExit::ReachedPc
    );
    machine
}

fn budget(instruction_budget: u64) -> RunRequest {
    RunRequest {
        stop_at: None,
        instruction_budget,
        event_at: None,
    }
}

/// Direct calls to try_native_loop start after the runner would pay the
/// backedge slot's wait. Stop there before issuing the loop head.
fn finish_backedge_wait(machine: &mut Machine, clocks: u32) {
    assert_eq!(machine.cpu_stall.unwrap().pending, clocks);
    let at = GuestTime::from_ticks(machine.cpu.time.ticks() + u64::from(clocks));
    let event = RunRequest {
        event_at: Some(at),
        ..budget(1)
    };
    assert_eq!(
        machine.run(event),
        RunReport {
            exit: ExecutionExit::EventDue { at },
            retired: 0
        }
    );
    assert_eq!(machine.cpu_stall.unwrap().pending, 0);
}

fn copy(machine: &Machine) -> Machine {
    let mut other = Machine::new(VirtualAddress(0));
    other.restore(&machine.snapshot());
    other
}

fn check_prefix(machine: &Machine, pc: VirtualAddress, count: u64, word: u32) {
    let cpu = machine.observe_cpu();
    assert_eq!(cpu.pc, pc);
    assert_eq!(cpu.register(9), Some(count));
    assert_eq!(cpu.register(11), Some(word as i32 as i64 as u64));
}

fn check_finish(machine: &Machine, word: u32) {
    check_prefix(machine, FINISH_PC, u64::MAX, word);
    assert_eq!(machine.observe_cpu().delay_slot, None);
    assert_eq!(machine.observe_word(DATA), Some(word));
}

const STREAM_DATA: PhysicalAddress = PhysicalAddress(0x2ff0);
const STREAM_BASE: u64 = 0xffff_ffff_a000_2ff0;
const STREAM_VALUE: u64 = 0x89ab_cdef_0000_4567;
const STREAM_STORE: VirtualAddress = VirtualAddress(LOOP_PC.0 + 8);
const STREAM_FINISH: VirtualAddress = VirtualAddress(LOOP_PC.0 + 20);

fn boot_linear_store() -> Machine {
    let mut machine = boot_payload(&[
        0x2402_0000, // addiu v0, zero, 0
        0x3c03_a000, // lui v1, 0xa000
        0x3463_2ff0, // ori v1, v1, 0x2ff0
        0x3c05_89ab, // lui a1, 0x89ab
        0x34a5_cdef, // ori a1, a1, 0xcdef
        0x0005_283c, // dsll32 a1, a1, 0
        0x34a5_4567, // ori a1, a1, 0x4567
        0x2406_000c, // addiu a2, zero, 12
        0x2442_0001, // loop: addiu v0, v0, 1
        0x0046_202a, // slt a0, v0, a2
        0xfc65_0000, // sd a1, 0(v1)
        0x1480_fffc, // bne a0, zero, loop
        0x2463_0008, // addiu v1, v1, 8 (also on fallthrough)
        0,
    ]);
    // Warm the loop's instruction line and retire its first store normally.
    assert_eq!(machine.run(budget(5)).retired, 5);
    assert_eq!(machine.observe_cpu().pc, LOOP_PC);
    assert_eq!(machine.cpu_stall.unwrap().pending, 0);
    machine
}

fn check_linear_stores(machine: &Machine, count: u32) {
    for index in 0..count {
        let address = PhysicalAddress(STREAM_DATA.0 + 8 * index);
        assert_eq!(
            machine.observe_bytes(address, 8),
            Some(&STREAM_VALUE.to_be_bytes()[..])
        );
        let mut hidden = [0; 4];
        assert!(machine.read_hidden_rdram_for_rdp(address.0, &mut hidden));
        assert_eq!(hidden, [3, 3, 0, 3]); // each halfword uses its odd byte's low bit
    }
    let next = PhysicalAddress(STREAM_DATA.0 + 8 * count);
    assert_eq!(machine.observe_bytes(next, 8), Some(&[0; 8][..]));
}

#[test]
fn native_store_runs_charge_each_word_and_leave_partial_iterations_to_reference() {
    // Six 64-byte fills. The third crosses 0x3000.
    let mut program = vec![
        0x3c04_a000,
        0x3484_2f60,
        0x2487_0180, // a0 = KSEG1 pointer, a3 = end
        0x3c05_89ab,
        0x34a5_4566, // a1 = fill pattern
        0,
        0x14c0_ffff, // wait: bne a2, zero, wait
        0x24c6_ffff, // addiu a2, a2, -1
    ];
    program.extend((0..16).map(|i| 0xac85_0000 + 4 * i)); // sw a1, 4*i(a0)
    program.extend([0x2484_0040, 0x1487_ffee, 0, 0]); // addiu a0,64; bne a0,a3; nop
    // Start the fill just after a blank VI line, independent of IPL3
    // timing. Each warm countdown iteration takes two clocks, including
    // the final untaken branch. All six fills then fit before the next line.
    let mut machine = boot_payload_at(&program, VirtualAddress(LOOP_PC.0 - 8));
    let wait = machine.vi.as_ref().unwrap().next_line_tick() - machine.cpu.time.ticks();
    machine.cpu.gpr[6] = wait / 2;
    assert_eq!(
        machine.run(budget(2 * (wait / 2 + 1))).exit,
        ExecutionExit::BudgetExhausted
    );
    assert_eq!(machine.cpu.pc, LOOP_PC);
    // Let the native request see the first completed backedge.
    assert_eq!(machine.run(budget(18)).retired, 18);
    let mut reference = copy(&machine);
    let mut native = NativeCpu::default();
    // Locate the eighth store in lap four with the single-step engine.
    // A saturated word burst spaces retirements 16 or 17 clocks apart.
    let mut witness = copy(&machine);
    let through_store = 1 + 2 * 19 + 8;
    assert_eq!(
        witness.run_integer_ir(budget(through_store)).run.retired,
        through_store
    );
    assert!((15..=16).contains(&witness.cpu_stall.unwrap().pending));
    let at = witness.cpu.time.ticks() + 7;
    let request = RunRequest {
        event_at: Some(GuestTime::from_ticks(at)),
        ..budget(200)
    };
    assert_eq!(
        machine.run_native(request, &mut native),
        reference.run(request)
    );
    assert!((8..=9).contains(&machine.cpu_stall.unwrap().pending));
    assert_eq!(machine.cpu.pc, VirtualAddress(LOOP_PC.0 + 32));
    assert_eq!(machine.state_digest(), reference.state_digest());
    assert_eq!(native.stats().writes, 16, "{:?}", native.stats());
    let finish = RunRequest {
        stop_at: Some(VirtualAddress(LOOP_PC.0 + 19 * 4)),
        ..budget(200)
    };
    assert_eq!(
        machine.run_native(finish, &mut native),
        reference.run(finish)
    );
    assert_eq!(machine.state_digest(), reference.state_digest());
    assert_eq!(native.stats().writes, 48);
    assert_eq!(native.stats().retired, 3 * 19);
    assert_eq!(
        machine.observe_cpu().register(4),
        Some(0xffff_ffff_a000_30e0)
    );
    assert_eq!(
        machine.observe_bytes(PhysicalAddress(0x2f60), 384).unwrap(),
        [0x89, 0xab, 0x45, 0x66].repeat(96)
    );
    let mut hidden = [0; 192];
    assert!(machine.read_hidden_rdram_for_rdp(0x2f60, &mut hidden));
    assert_eq!(hidden.as_slice(), [3, 0].repeat(96));
}

#[test]
fn native_word_fill_matches_uncached_stalls_and_page_crossing() {
    for slot in [0x2084_0004, 0x2484_0004] {
        // ADDI and ADDIU
        let mut machine = boot_payload(&[
            0x3c04_a000, // lui a0, 0xa000
            0x3484_2ff0, // ori a0, a0, 0x2ff0
            0x2485_002c, // addiu a1, a0, 44 (inclusive)
            0x3c08_89ab, // lui t0, 0x89ab
            0x3508_4566, // ori t0, t0, 0x4566
            0,
            0,
            0,
            0xac88_0000, // sw t0, 0(a0)
            0x1485_fffe, // bne a0, a1, loop
            slot,
            0,
        ]);
        assert_eq!(machine.run(budget(3)).retired, 3);
        let mut reference = copy(&machine);
        let mut native = NativeCpu::default();
        // The first SW paid a cold fetch and has drained. The sixth
        // warm SW issues at clock 15. It needs the second vacancy at
        // 22.5, so six ticks into its wait there are two left.
        let at = GuestTime::from_ticks(machine.cpu.time.ticks() + 5 * 3 + 1 + 6);
        let request = RunRequest {
            event_at: Some(at),
            ..budget(100)
        };
        assert_eq!(
            machine.run_native(request, &mut native),
            reference.run(request)
        );
        assert_eq!(machine.cpu_stall.unwrap().pending, 2);
        assert_eq!(machine.cpu.pc, VirtualAddress(LOOP_PC.0 + 4));
        assert_eq!(machine.state_digest(), reference.state_digest());
        let finish = RunRequest {
            stop_at: Some(VirtualAddress(LOOP_PC.0 + 12)),
            ..budget(100)
        };
        assert_eq!(
            machine.run_native(finish, &mut native),
            reference.run(finish)
        );
        assert_eq!(machine.observe_cpu().register(4), Some(STREAM_BASE + 48));
        assert_eq!(machine.state_digest(), reference.state_digest());
        assert_eq!(
            machine.observe_bytes(STREAM_DATA, 48).unwrap(),
            [0x89, 0xab, 0x45, 0x66].repeat(12)
        );
        let mut hidden = [0; 24];
        assert!(machine.read_hidden_rdram_for_rdp(STREAM_DATA.0, &mut hidden));
        assert_eq!(hidden.as_slice(), [3, 0].repeat(12));
        let stats = native.stats();
        assert!(stats.writes > 0, "{stats:?}");
        assert_eq!(stats.doubleword_writes, 0);
        assert_eq!(stats.retired, 3 * stats.writes);
    }
}

#[test]
fn native_stores_displace_a_prior_read_row_like_the_reference() {
    let mut machine = boot_payload(&[
        0x3c04_a010, // lui a0, 0xa010
        0x3484_1200, // ori a0, a0, 0x1200
        0x2485_0004, // addiu a1, a0, 4
        0x3c08_8000, // lui t0, 0x8000
        0xbd14_0420, // Fill I at the loop head
        0x3c09_8010, // lui t1, 0x8010
        0x8d20_0000, // lw zero, 0(t1) opens the primary page
        0,
        0xac88_0000, // sw t0, 0(a0) to a different page in that bank
        0x1485_fffe, // bne a0, a1, loop
        0x2484_0004,
        0x8d20_0010, // lw zero, 16(t1)
        0,
    ]);
    let mut reference = copy(&machine);
    let mut native = NativeCpu::default();
    let edge = DelaySlot {
        branch_pc: VirtualAddress(LOOP_PC.0 + 4),
        resume_pc: LOOP_PC,
    };
    // Enter before the first store, with both instruction lines warm.
    assert_eq!(
        machine.try_native_loop(&budget(100), 0, edge, &mut native),
        Some(6)
    );
    assert_eq!(native.stats().writes, 2);
    assert_eq!(reference.run(budget(6)).retired, 6);
    assert_eq!(machine.state_digest(), reference.state_digest());
    assert_eq!(
        machine.run_native(budget(1), &mut native),
        reference.run(budget(1))
    );
    assert_eq!(machine.cpu_stall.unwrap().pending, 41);
    assert_eq!(machine.state_digest(), reference.state_digest());
}

const HALFWORD_FILL_DATA: PhysicalAddress = PhysicalAddress(0x2ffc);

fn boot_halfword_fill() -> Machine {
    let mut machine = boot_payload(&[
        0x3c02_a000, // lui v0, 0xa000
        0x3442_2ffc, // ori v0, v0, 0x2ffc
        0x2443_000a, // addiu v1, v0, 10 (exclusive end)
        0x3c05_89ab, // lui a1, 0x89ab
        0x34a5_4567, // ori a1, a1, 0x4567
        0,
        0,
        0,
        0x2442_0002, // loop: addiu v0, v0, 2
        0x5443_fffe, // bnel v0, v1, loop
        0xa445_0000, // sh a1, 0(v0) (taken only)
        0,
    ]);
    seed_halfword_fill(&mut machine);
    machine
}

fn seed_halfword_fill(machine: &mut Machine) {
    machine.ram[0x2ffc..0x3008].copy_from_slice(&[
        0x12, 0x34, 0x23, 0x44, 0x34, 0x54, 0x45, 0x64, 0x56, 0x74, 0x67, 0x84,
    ]);
    machine.hidden_rdram.as_mut().unwrap().values_unrecorded()[0x17fe..0x1804].fill(2);
}

fn check_halfword_fill(machine: &Machine, bytes: [u8; 12], expected_hidden: [u8; 6]) {
    assert_eq!(
        machine.observe_bytes(HALFWORD_FILL_DATA, bytes.len()),
        Some(bytes.as_slice())
    );
    let mut hidden = [0; 6];
    assert!(machine.read_hidden_rdram_for_rdp(HALFWORD_FILL_DATA.0, &mut hidden));
    assert_eq!(hidden, expected_hidden);
}

#[test]
fn native_halfword_fill_uses_free_slots_and_annuls_the_final_store() {
    const WRITTEN_PAGES: std::ops::Range<u32> = 0x2000..0x4000;
    let mut machine = boot_halfword_fill();
    let mut reference = copy(&machine);
    let mut native = NativeCpu::default();
    let start = machine.observe_cpu().time.ticks();
    for state in [&mut machine, &mut reference] {
        assert_eq!(state.take_rdram_writes_for_rdp(), None);
    }

    // The stepped SH writes 0x2ffe. The two native SHs write the next page.
    let prefix = RunReport {
        exit: ExecutionExit::BudgetExhausted,
        retired: 9,
    };
    assert_eq!(machine.run_native(budget(9), &mut native), prefix);
    assert_eq!(reference.run(budget(9)), prefix);
    let stats = native.stats();
    assert_eq!(stats.halfword_writes, 2, "{stats:?}");
    assert_eq!(stats.retired, 6);
    assert_eq!(stats.writes, 0);
    assert_eq!(stats.doubleword_writes, 0);
    for state in [&mut machine, &mut reference] {
        assert_eq!(state.take_rdram_writes_for_rdp(), Some(vec![WRITTEN_PAGES]));
    }
    let cpu = machine.observe_cpu();
    assert_eq!(cpu.pc, LOOP_PC);
    assert_eq!(cpu.delay_slot, None);
    assert_eq!(cpu.register(2), Some(0xffff_ffff_a000_3002));
    assert_eq!(cpu.time.ticks(), start + 44 + 9); // cold I-cache line
    assert_eq!(machine.cpu_stall.unwrap().pending, 0);
    check_halfword_fill(
        &machine,
        [
            0x12, 0x34, 0x45, 0x67, 0x45, 0x67, 0x45, 0x67, 0x56, 0x74, 0x67, 0x84,
        ],
        [2, 3, 3, 3, 2, 2],
    );
    assert_eq!(machine.state_digest(), reference.state_digest());

    let finish = RunRequest {
        stop_at: Some(VirtualAddress(LOOP_PC.0 + 12)),
        ..budget(100)
    };
    let complete = RunReport {
        exit: ExecutionExit::ReachedPc,
        retired: 5, // one taken iteration, then only ADDIU and BNEL
    };
    assert_eq!(machine.run_native(finish, &mut native), complete);
    assert_eq!(reference.run(finish), complete);
    let cpu = machine.observe_cpu();
    assert_eq!(cpu.register(2), Some(0xffff_ffff_a000_3006));
    assert_eq!(cpu.delay_slot, None);
    assert_eq!(cpu.time.ticks(), start + 44 + 14);
    assert_eq!(machine.cpu_stall.unwrap().pending, 1); // annulled store
    assert_eq!(native.stats().halfword_writes, 2);
    assert_eq!(native.stats().retired, 8);
    check_halfword_fill(
        &machine,
        [
            0x12, 0x34, 0x45, 0x67, 0x45, 0x67, 0x45, 0x67, 0x45, 0x67, 0x67, 0x84,
        ],
        [2, 3, 3, 3, 3, 2],
    );
    assert_eq!(machine.state_digest(), reference.state_digest());
}

#[test]
fn native_halfword_fill_retains_a_wait_in_the_last_taken_slot() {
    let mut machine = boot_halfword_fill();
    machine.cpu.gpr[3] = machine.cpu.gpr[2] + 16;
    let mut reference = copy(&machine);
    let mut native = NativeCpu::default();
    // Seven taken SH slots. Slot six has waited until clock 23 relative
    // to the first SH. Slot seven issues at 26 and must wait until 39.
    assert_eq!(
        machine.run_native(budget(21), &mut native),
        reference.run(budget(21))
    );
    assert_eq!(native.stats().halfword_writes, 6);
    assert_eq!(machine.cpu_stall.unwrap().pending, 13);
    assert_eq!(machine.state_digest(), reference.state_digest());
    let mut restored = copy(&machine);
    assert_eq!(
        restored.run_integer_ir(budget(2)).run,
        machine.run_native(budget(2), &mut native)
    );
    assert_eq!(machine.cpu_stall.unwrap().pending, 1);
    assert_eq!(machine.state_digest(), restored.state_digest());
}

#[test]
fn native_halfword_fill_falls_back_before_a_watched_delay_slot_store() {
    let mut machine = boot_halfword_fill();
    let cop0 = machine.cop0.as_mut().unwrap();
    cop0.status &= !7;
    cop0.watch_lo = 0x3001; // store watch at physical 0x3000
    let mut reference = copy(&machine);
    let mut native = NativeCpu::default();
    let expected = RunReport {
        exit: ExecutionExit::WatchpointDelivered {
            address: VirtualAddress(0xffff_ffff_a000_3000),
            access: Access::Store,
        },
        retired: 5, // first SH retires, second SH faults in the slot
    };
    assert_eq!(machine.run_native(budget(100), &mut native), expected);
    assert_eq!(reference.run(budget(100)), expected);
    let stats = native.stats();
    assert_eq!(stats.halfword_writes, 0);
    assert!(stats.data_guard > 0, "{stats:?}");
    let exception = machine.exception_registers().unwrap();
    assert_eq!(exception.epc, VirtualAddress(LOOP_PC.0 + 4));
    assert_eq!(exception.cause & 0x8000_007c, 0x8000_005c); // BD with Watch
    check_halfword_fill(
        &machine,
        [
            0x12, 0x34, 0x45, 0x67, 0x34, 0x54, 0x45, 0x64, 0x56, 0x74, 0x67, 0x84,
        ],
        [2, 3, 2, 2, 2, 2],
    );
    assert_eq!(machine.state_digest(), reference.state_digest());
}

const CONDITIONAL_FILL_WORDS: [u32; 8] = [
    0x0002_2600, // sll a0, v0, 24
    0x0004_2603, // sra a0, a0, 24 (sign-extend the low byte)
    0x0481_fffa, // bgez a0, early_exit
    0x0002_3040, // sll a2, v0, 1
    0xa469_0000, // sh t1, 0(v1)
    0x2463_0002, // addiu v1, v1, 2
    0x1465_fff9, // bne v1, a1, loop
    0x30c2_00ff, // andi v0, a2, 255
];
const CONDITIONAL_FILL_BASE: u64 = 0xffff_ffff_a000_3000;

fn boot_conditional_halfword_fill(seed: u8) -> Machine {
    let mut payload = vec![
        0x3c03_a000,                   // lui v1, 0xa000
        0x3463_3000,                   // ori v1, v1, 0x3000
        0x2465_0004,                   // addiu a1, v1, 4 (exclusive end)
        0x2409_a567,                   // addiu t1, zero, -23193
        0x2402_0000 | u32::from(seed), // addiu v0, zero, seed
        0x2508_0001,                   // early exit target: addiu t0, t0, 1
        0,
        0,
    ];
    payload.extend(CONDITIONAL_FILL_WORDS);
    let mut machine = boot_payload(&payload);
    let line = machine.ram[0x420..0x440].try_into().unwrap();
    machine
        .icache
        .as_mut()
        .unwrap()
        .fill(LOOP_PC, PhysicalAddress(0x420), line);
    seed_halfword_fill(&mut machine);
    machine
}

#[test]
fn native_conditional_halfword_fill_reenters_the_enclosing_loop_after_an_immediate_exit() {
    let mut machine = boot_conditional_halfword_fill(0x80);
    let mut reference = copy(&machine);
    let mut native = NativeCpu::default();
    // One stepped store shifts out the only set bit. The next four
    // instructions exit without SH. The enclosing seven-word loop then
    // repeats twice, testing that same zero byte without another store.
    let request = budget(8 + 4 + 2 * 7);
    let expected = reference.run_integer_ir(request).run;
    assert_eq!(machine.run_native(request, &mut native), expected);
    let stats = native.stats();
    assert_eq!(stats.side_exits, 1, "{stats:?}");
    assert_eq!(stats.halfword_writes, 0, "{stats:?}");
    assert_eq!(stats.retired, 4 + 2 * 7, "{stats:?}");
    assert_eq!(machine.cpu.pc, VirtualAddress(LOOP_PC.0 - 12));
    assert_eq!(machine.cpu.gpr[3], CONDITIONAL_FILL_BASE + 2);
    assert_eq!(machine.state_digest(), reference.state_digest());
}

#[test]
fn native_conditional_halfword_fill_reaches_both_exits() {
    for (seed, target, retired, byte, signed_byte, shifted, early) in [
        (0xd0, LOOP_PC.0 - 12, 20, 0x40, 0x40, 0x80, 1),
        (0xd2, LOOP_PC.0 + 32, 16, 0x48, (-92_i64) as u64, 0x148, 0),
    ] {
        let mut machine = boot_conditional_halfword_fill(seed);
        // Let the early exit compete with a third store. With the short end
        // pointer both cases would instead finish after two stores.
        machine.cpu.gpr[5] += early * 2;
        let mut reference = copy(&machine);
        let mut native = NativeCpu::default();
        let request = RunRequest {
            stop_at: Some(VirtualAddress(target)),
            ..budget(100)
        };
        let expected = RunReport {
            exit: ExecutionExit::ReachedPc,
            retired,
        };
        assert_eq!(reference.run_integer_ir(request).run, expected);
        assert_eq!(machine.run_native(request, &mut native), expected);
        let stats = native.stats();
        assert_eq!(stats.halfword_writes, 1, "{stats:?}");
        assert_eq!(stats.side_exits, early, "{stats:?}");
        assert_eq!(stats.retired, retired - 8, "{stats:?}");
        let cpu = machine.observe_cpu();
        assert_eq!(cpu.register(2), Some(byte));
        assert_eq!(cpu.register(3), Some(CONDITIONAL_FILL_BASE + 4));
        assert_eq!(cpu.register(4), Some(signed_byte));
        assert_eq!(cpu.register(6), Some(shifted));
        assert_eq!(cpu.delay_slot, None);
        check_halfword_fill(
            &machine,
            [
                0x12, 0x34, 0x23, 0x44, 0xa5, 0x67, 0xa5, 0x67, 0x56, 0x74, 0x67, 0x84,
            ],
            [2, 2, 3, 3, 2, 2],
        );
        assert_eq!(machine.state_digest(), reference.state_digest());
    }
}

#[test]
fn native_conditional_halfword_fill_resumes_a_partial_store_wait() {
    let mut machine = boot_conditional_halfword_fill(0xff);
    machine.cpu.gpr[5] = CONDITIONAL_FILL_BASE + 8;
    let start = machine.cpu.time.ticks();
    for tick in start - 4..start {
        assert_eq!(machine.store_buffer.post(tick, 8), 0);
    }
    let mut reference = copy(&machine);
    let mut native = NativeCpu::default();
    // The first SH issues at clock 4. The generated SH issues at 12
    // and waits 10 clocks. The third SH issues at 30 and also waits 10.
    let at = GuestTime::from_ticks(start + 39);
    let request = RunRequest {
        event_at: Some(at),
        ..budget(100)
    };
    let expected = RunReport {
        exit: ExecutionExit::EventDue { at },
        retired: 21,
    };
    assert_eq!(reference.run_integer_ir(request).run, expected);
    assert_eq!(machine.run_native(request, &mut native), expected);
    let stats = native.stats();
    assert_eq!(stats.halfword_writes, 1, "{stats:?}");
    assert_eq!(stats.retired, 8, "{stats:?}");
    assert_eq!(machine.cpu.pc, VirtualAddress(LOOP_PC.0 + 20));
    assert_eq!(machine.cpu_stall.unwrap().pending, 2);
    check_halfword_fill(
        &machine,
        [
            0x12, 0x34, 0x23, 0x44, 0xa5, 0x67, 0xa5, 0x67, 0xa5, 0x67, 0x67, 0x84,
        ],
        [2, 2, 3, 3, 3, 2],
    );
    assert_eq!(machine.state_digest(), reference.state_digest());

    let mut restored = copy(&machine);
    let finish = RunRequest {
        stop_at: Some(VirtualAddress(LOOP_PC.0 + 32)),
        ..budget(100)
    };
    let complete = RunReport {
        exit: ExecutionExit::ReachedPc,
        retired: 11,
    };
    assert_eq!(restored.run_integer_ir(finish).run, complete);
    assert_eq!(machine.run_native(finish, &mut native), complete);
    check_halfword_fill(
        &machine,
        [
            0x12, 0x34, 0x23, 0x44, 0xa5, 0x67, 0xa5, 0x67, 0xa5, 0x67, 0xa5, 0x67,
        ],
        [2, 2, 3, 3, 3, 3],
    );
    assert_eq!(machine.state_digest(), restored.state_digest());
}

#[test]
fn native_conditional_halfword_fill_falls_back_before_a_watched_store() {
    let mut machine = boot_conditional_halfword_fill(0xff);
    machine.cpu.gpr[3] -= 2; // the first store writes the preceding page
    let cop0 = machine.cop0.as_mut().unwrap();
    cop0.status &= !7;
    cop0.watch_lo = 0x3001;
    let mut reference = copy(&machine);
    let mut native = NativeCpu::default();
    let expected = RunReport {
        exit: ExecutionExit::WatchpointDelivered {
            address: VirtualAddress(CONDITIONAL_FILL_BASE),
            access: Access::Store,
        },
        retired: 12, // one full iteration and the four instructions before SH
    };
    assert_eq!(reference.run_integer_ir(budget(100)).run, expected);
    assert_eq!(machine.run_native(budget(100), &mut native), expected);
    let stats = native.stats();
    assert_eq!(stats.data_guard, 1, "{stats:?}");
    assert_eq!(stats.halfword_writes, 0, "{stats:?}");
    let exception = machine.exception_registers().unwrap();
    assert_eq!(exception.epc, VirtualAddress(LOOP_PC.0 + 16));
    assert_eq!(exception.cause & 0x8000_007c, 0x0000_005c);
    check_halfword_fill(
        &machine,
        [
            0x12, 0x34, 0xa5, 0x67, 0x34, 0x54, 0x45, 0x64, 0x56, 0x74, 0x67, 0x84,
        ],
        [2, 3, 2, 2, 2, 2],
    );
    assert_eq!(machine.state_digest(), reference.state_digest());
}

#[test]
fn native_conditional_halfword_fill_rejects_unsafe_slots_and_exit_targets() {
    let machine = boot_conditional_halfword_fill(0);
    let cop0 = machine.cop0.as_ref().unwrap();
    for (index, replacement) in [
        (3, 0x0002_4840), // sll t1, v0, 1 changes the stored value
        (3, 0x0002_1840), // sll v1, v0, 1 changes the destination
        (7, 0x30c9_00ff), // andi t1, a2, 255 changes the next stored value
        (7, 0x30c3_00ff), // andi v1, a2, 255 changes the next destination
        (2, 0x0481_0002), // bgez a0 enters the increment after skipping SH
    ] {
        let mut words = CONDITIONAL_FILL_WORDS;
        words[index] = replacement;
        let end = VirtualAddress(LOOP_PC.0 + 32);
        assert!(super::decode_loop(&words, LOOP_PC, end, cop0).is_none());
    }
}

#[test]
fn native_linear_store_rejects_changes_to_the_fill_value_or_pointer() {
    let machine = boot_linear_store();
    let cop0 = machine.cop0.as_ref().unwrap();
    for slot in [
        0xa442_0000, // SH stores the changing pointer
        0xa465_0000, // SH uses the unchanged end pointer
        0xa445_0002, // SH skips the first destination
    ] {
        let words = [0x2442_0002, 0x5443_fffe, slot];
        let end = VirtualAddress(LOOP_PC.0 + 12);
        assert!(super::decode_loop(&words, LOOP_PC, end, cop0).is_none());
    }
    for (store, slot) in [
        (0xac88_0000, 0x2484_0008), // SW with a gap
        (0xfc88_0000, 0x2084_0004), // overlapping SD
        (0xac84_0000, 0x2084_0004), // pointer is the stored value
        (0xac88_0000, 0x20a4_0004), // ADDI uses a different input
    ] {
        let end = VirtualAddress(LOOP_PC.0 + 12);
        assert!(super::decode_loop(&[store, 0x1485_fffe, slot], LOOP_PC, end, cop0).is_none());
    }
    for (first, second, step) in [
        (0xac85_0000, 0xac85_0000, 8), // duplicate destination
        (0xac85_0000, 0xac85_0008, 8), // gap
        (0xac85_0000, 0xac86_0004, 8), // different value
        (0xac84_0000, 0xac84_0004, 8), // value is the pointer
        (0xac85_0000, 0xac85_0004, 4), // overlapping iterations
    ] {
        let words = [first, second, 0x2484_0000 + step, 0x1487_fffc, 0];
        let end = VirtualAddress(LOOP_PC.0 + 20);
        assert!(super::decode_loop(&words, LOOP_PC, end, cop0).is_none());
    }
    for change in [
        0x24a5_0001, // addiu a1, a1, 1 (changing value)
        0x2463_0008, // addiu v1, v1, 8 (second increment)
    ] {
        let words = [0xfc65_0000, change, 0x1480_fffd, 0x2463_0008];
        let end = VirtualAddress(LOOP_PC.0 + 16);
        assert!(super::decode_loop(&words, LOOP_PC, end, cop0).is_none());
    }
}

#[test]
fn native_linear_store_publishes_bytes_hidden_bits_and_written_pages() {
    const WRITTEN_PAGES: std::ops::Range<u32> = 0x2000..0x4000;
    let mut machine = boot_linear_store();
    let mut reference = copy(&machine);
    let mut native = NativeCpu::default();
    let now = machine.observe_cpu().time.ticks();
    for state in [&mut machine, &mut reference] {
        assert_eq!(state.take_rdram_writes_for_rdp(), None);
        assert_eq!(state.take_rdram_writes_for_rdp(), Some(vec![]));
    }
    let first = RunReport {
        exit: ExecutionExit::BudgetExhausted,
        retired: 10,
    };
    assert_eq!(machine.run_native(budget(10), &mut native), first);
    assert_eq!(reference.run(budget(10)), first);
    let stats = native.stats();
    assert_eq!(stats.writes, 0);
    assert_eq!(stats.doubleword_writes, 1, "{stats:?}");
    assert_eq!(stats.retired, 5);
    assert_eq!(stats.reads, 0);
    // The stepped store ends page 2, and only the generated store writes page 3.
    for state in [&mut machine, &mut reference] {
        assert_eq!(state.take_rdram_writes_for_rdp(), Some(vec![WRITTEN_PAGES]));
    }
    check_linear_stores(&machine, 3);
    assert_eq!(machine.state_digest(), reference.state_digest());

    let finish = RunRequest {
        stop_at: Some(STREAM_FINISH),
        ..budget(200)
    };
    let expected = RunReport {
        exit: ExecutionExit::ReachedPc,
        retired: 45,
    };
    assert_eq!(machine.run_native(finish, &mut native), expected);
    assert_eq!(reference.run(finish), expected);
    assert!(native.stats().doubleword_writes > stats.doubleword_writes);
    let cpu = machine.observe_cpu();
    // SD #12 takes the eighth vacancy, 7.5 + 7 * 18 clocks after
    // SD #1. Both endpoints include the store, branch and slot.
    assert_eq!(cpu.time.ticks(), now + 134);
    assert_eq!(cpu.register(2), Some(12));
    assert_eq!(cpu.register(3), Some(STREAM_BASE + 12 * 8));
    assert_eq!(cpu.delay_slot, None);
    check_linear_stores(&machine, 12);
    assert_eq!(machine.state_digest(), reference.state_digest());
}

#[test]
fn native_linear_store_stops_during_an_uncached_store_stall() {
    let mut machine = boot_linear_store();
    let mut reference = copy(&machine);
    let mut ir = copy(&machine);
    let mut native = NativeCpu::default();
    // Relative to SD #1, SD #6 waits for clock 26. SD #7 issues at
    // 31 and waits until 44. Stop after seven of its thirteen ticks.
    let at = GuestTime::from_ticks(machine.cpu.time.ticks() + (31 - 3) + 1 + 7);
    let request = RunRequest {
        event_at: Some(at),
        ..budget(200)
    };
    let expected = RunReport {
        exit: ExecutionExit::EventDue { at },
        retired: 28,
    };
    assert_eq!(machine.run_native(request, &mut native), expected);
    assert_eq!(reference.run(request), expected);
    assert_eq!(ir.run_integer_ir(request).run, expected);
    assert!(native.stats().doubleword_writes > 0, "{:?}", native.stats());
    let cpu = machine.observe_cpu();
    assert_eq!(cpu.time, at);
    assert_eq!(cpu.pc, VirtualAddress(STREAM_STORE.0 + 4));
    assert_eq!(cpu.register(2), Some(7));
    assert_eq!(cpu.register(3), Some(STREAM_BASE + 6 * 8));
    assert_eq!(machine.cpu_stall.unwrap().pending, 6);
    check_linear_stores(&machine, 7);
    assert_eq!(machine.state_digest(), reference.state_digest());
    assert_eq!(machine.state_digest(), ir.state_digest());

    let mut restored = copy(&machine);
    let finish = RunRequest {
        stop_at: Some(STREAM_FINISH),
        ..budget(200)
    };
    let expected = RunReport {
        exit: ExecutionExit::ReachedPc,
        retired: 27, // branch and slot, then five complete iterations
    };
    assert_eq!(machine.run_native(finish, &mut native), expected);
    assert_eq!(restored.run(finish), expected);
    assert_eq!(reference.run(finish), expected);
    assert_eq!(machine.state_digest(), restored.state_digest());
    assert_eq!(machine.state_digest(), reference.state_digest());
}

#[test]
fn native_linear_store_falls_back_before_a_watched_store() {
    let mut machine = boot_linear_store();
    let cop0 = machine.cop0.as_mut().unwrap();
    cop0.status &= !7; // allow watch exception delivery with interrupts masked
    cop0.watch_lo = (STREAM_DATA.0 + 16) | 1;
    let mut reference = copy(&machine);
    let mut native = NativeCpu::default();
    let expected = RunReport {
        exit: ExecutionExit::WatchpointDelivered {
            address: VirtualAddress(STREAM_BASE + 16),
            access: Access::Store,
        },
        retired: 7, // one complete iteration, then the next ADDIU and SLT
    };
    assert_eq!(machine.run_native(budget(200), &mut native), expected);
    assert_eq!(reference.run(budget(200)), expected);
    let stats = native.stats();
    assert_eq!(stats.doubleword_writes, 0);
    assert!(stats.data_guard > 0, "{stats:?}");
    assert_eq!(machine.cop0.as_ref().unwrap().epc, STREAM_STORE);
    check_linear_stores(&machine, 2);
    assert_eq!(machine.state_digest(), reference.state_digest());
}

const BYTE_COPY_SOURCE: u32 = 0x240a;
const BYTE_COPY_OVERLAP: u32 = 0x240c;
const BYTE_COPY_DESTINATION: u32 = 0x2444;
const BYTE_COPY_INPUT: [u8; 12] = [
    0x80, 0xf1, 0x32, 0x43, 0x54, 0x65, 0x76, 0x87, 0x98, 0xab, 0xcd, 0xef,
];
const BYTE_COPY_END: VirtualAddress = VirtualAddress(LOOP_PC.0 + 24);
const BYTE_COPY_STORE: VirtualAddress = VirtualAddress(LOOP_PC.0 + 8);

fn cached_address(physical: u32) -> VirtualAddress {
    VirtualAddress(0xffff_ffff_8000_0000 | u64::from(physical))
}

fn boot_byte_copy(destination: u32) -> Machine {
    boot_byte_stream(
        destination,
        0x240e_000a, // addiu t6, zero, 10
        [
            0xa0c8_0000, // sb t0, 0(a2)
            0x25ce_ffff, // addiu t6, t6, -1
            0x1dc0_fffb, // bgtz t6, loop
        ],
    )
}

fn boot_byte_stream(
    destination: u32,
    init_limit: u32,
    [first, second, branch]: [u32; 3],
) -> Machine {
    let mut machine = boot_payload_at(
        &[
            0x3c02_8000,                                    // lui v0, 0x8000
            0x3442_0000 | BYTE_COPY_SOURCE,                 // ori v0, v0, source
            0x2446_0000 | (destination - BYTE_COPY_SOURCE), // addiu a2, v0, distance
            init_limit,
            0x9040_0000, // lbu zero, 0(v0) (warm the first source line)
            0x9040_0006, // lbu zero, 6(v0) (warm the second source line)
            0x90c0_0000, // lbu zero, 0(a2) (warm the destination line)
            0,
            0x9048_0000, // loop: lbu t0, 0(v0)
            0x2442_0001, // addiu v0, v0, 1
            first,
            second,
            branch,
            0x24c6_0001, // addiu a2, a2, 1 (also on fallthrough)
            0,
        ],
        VirtualAddress(LOOP_PC.0 - 32),
    );
    for (start, bytes) in [
        (BYTE_COPY_SOURCE, &BYTE_COPY_INPUT[..]),
        (BYTE_COPY_DESTINATION, &[0x55; 10][..]),
    ] {
        for (offset, &value) in bytes.iter().enumerate() {
            machine
                .record_test_write(PhysicalAddress(start + offset as u32), value)
                .unwrap();
        }
    }
    assert_eq!(machine.run(budget(8)).retired, 8);
    assert_eq!(machine.observe_cpu().pc, LOOP_PC);
    machine
}

fn relocate_first_chip(machine: &mut Machine) {
    // Move the responder for the first 2 MiB from device ID 0 to ID 4.
    assert!(
        machine
            .ri
            .as_mut()
            .unwrap()
            .write_chip_word(PhysicalAddress(0x03f0_0004), 0x1000_0000)
    );
}

fn check_dirty_cache_bytes(machine: &mut Machine, start: u32, expected: &[u8]) {
    let cache = machine.dcache.as_mut().unwrap();
    for (offset, &byte) in expected.iter().enumerate() {
        let address = start + offset as u32;
        let physical = PhysicalAddress(address);
        let virtual_address = cached_address(address);
        assert_eq!(
            cache.dirty_hit(virtual_address, physical),
            Some(PhysicalAddress(address & !15))
        );
        let line = cache.hit_mut(virtual_address, physical).unwrap();
        assert_eq!(line.read::<1>(physical), [byte], "{physical:?}");
    }
}

#[test]
fn native_cache_misses_require_a_linear_cached_page() {
    let mut machine = boot_loop();
    let limit = std::num::NonZeroU32::new(12).unwrap();
    assert_eq!(
        machine
            .cache_walk_limit(0xffff_ffff_9fff_fff4, limit, 4, false)
            .map(std::num::NonZeroU32::get),
        Some(3)
    );
    for start in [0xffff_ffff_a000_0000, 0xffff_ffff_8000_3002, 0x8000_3000] {
        assert_eq!(machine.cache_walk_limit(start, limit, 4, false), None);
    }
    let cop0 = machine.cop0.as_ref().unwrap();
    for words in [
        [0xbc90_0000, 0x2484_0004, 0x1485_fffd, 0], // I-cache
        [0xbc95_0004, 0x2484_0004, 0x1485_fffd, 0], // displaced hit
        [0xbc91_0000, 0x2484_0008, 0x1485_fffd, 0], // different stride
        [0xbc91_0000, 0x2484_0004, 0x1485_fffd, 0x2484_0004], // second step
    ] {
        assert!(super::decode_loop(&words, LOOP_PC, BRANCH_PC, cop0).is_none());
    }
}

const CACHE_PROBE_ORIGINAL: [u8; 16] = [
    0x10, 0x32, 0x54, 0x76, 0x98, 0xba, 0xdc, 0xfe, 0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88,
];
const CACHE_PROBE_DIRTY: [u8; 16] = [
    0x89, 0xab, 0xcd, 0xef, 0x98, 0xba, 0xdc, 0xfe, 0x11, 0x22, 0x33, 0x44, 0x80, 0x00, 0x24, 0x18,
];

fn check_native_cache_dirty_boundary(operation: u32, published: &[u8; 16], stall: u32) {
    const HIT: PhysicalAddress = PhysicalAddress(0x2430);
    const ALIAS: PhysicalAddress = PhysicalAddress(0x441c);
    let mut machine = boot_payload_at(
        &[
            0x3c08_8000, // lui t0, 0x8000
            0x3508_2418, // ori t0, t0, 0x2418
            0x2509_0030, // addiu t1, t0, 48 (exclusive end at 0x2448)
            0x3c0a_89ab, // lui t2, 0x89ab
            0x354a_cdef, // ori t2, t2, 0xcdef
            0xad0a_0018, // sw t2, 24(t0) (matching line at 0x2430)
            0xad08_0024, // sw t0, 36(t0) (last word of that line)
            0xad0a_2004, // sw t2, 0x2004(t0) (aliases 0x241c by index)
            operation,   // loop: cache operation, 0(t0)
            0x2508_0004, // addiu t0, t0, 4
            0x1509_fffd, // bne t0, t1, loop
            0,           // nop
            0,
        ],
        VirtualAddress(LOOP_PC.0 - 32),
    );
    for (start, bytes) in [
        (HIT, &CACHE_PROBE_ORIGINAL[..]),
        (ALIAS, &[0x12, 0x34, 0x56, 0x78]),
    ] {
        for (offset, &byte) in bytes.iter().enumerate() {
            machine
                .record_test_write(PhysicalAddress(start.0 + offset as u32), byte)
                .unwrap();
        }
    }
    assert_eq!(machine.run(budget(12)).retired, 12); // setup and the first backedge
    let mut reference = copy(&machine);
    let mut native = NativeCpu::default();
    let start = machine.observe_cpu().time.ticks();
    let edge = DelaySlot {
        branch_pc: VirtualAddress(LOOP_PC.0 + 8),
        resume_pc: LOOP_PC,
    };

    // Five miss iterations (0x241c through 0x242c) fit before the dirty hit.
    // The first miss shares a dirty index with a different physical tag.
    assert_eq!(
        machine.try_native_loop(&budget(100), 0, edge, &mut native),
        Some(20)
    );
    let stats = native.stats();
    assert_eq!((stats.entries, stats.iterations, stats.retired), (1, 5, 20));
    let cpu = machine.observe_cpu();
    assert_eq!(cpu.pc, LOOP_PC);
    assert_eq!(cpu.delay_slot, None);
    assert_eq!(cpu.time.ticks(), start + 20 + 5 * 4); // four clocks per miss
    assert_eq!(cpu.register(8), Some(0xffff_ffff_8000_2430));
    assert_eq!(cpu.register(9), Some(0xffff_ffff_8000_2448));
    assert_eq!(machine.cpu_stall.unwrap().pending, 0);
    assert_eq!(
        machine.observe_bytes(HIT, 16),
        Some(CACHE_PROBE_ORIGINAL.as_slice())
    );
    check_dirty_cache_bytes(&mut machine, HIT.0, &CACHE_PROBE_DIRTY);
    check_dirty_cache_bytes(&mut machine, ALIAS.0, &[0x89, 0xab, 0xcd, 0xef]);
    assert_eq!(reference.run(budget(20)).retired, 20);
    assert_eq!(machine.state_digest(), reference.state_digest());

    let hit = RunReport {
        exit: ExecutionExit::BudgetExhausted,
        retired: 1,
    };
    assert_eq!(machine.run_native(budget(1), &mut native), hit);
    assert_eq!(reference.run(budget(1)), hit);
    let cpu = machine.observe_cpu();
    assert_eq!(cpu.pc, VirtualAddress(LOOP_PC.0 + 4));
    assert_eq!(cpu.time.ticks(), start + 41);
    assert_eq!(cpu.register(8), Some(0xffff_ffff_8000_2430));
    assert_eq!(machine.cpu_stall.unwrap().pending, stall);
    assert_eq!(machine.observe_bytes(HIT, 16), Some(published.as_slice()));
    assert!(
        machine
            .dcache
            .as_mut()
            .unwrap()
            .hit_mut(cached_address(HIT.0), HIT)
            .is_none()
    );
    assert_eq!(machine.state_digest(), reference.state_digest());

    {
        let at = GuestTime::from_ticks(start + 41 + 4);
        let pause = RunRequest {
            event_at: Some(at),
            ..budget(1)
        };
        let event = RunReport {
            exit: ExecutionExit::EventDue { at },
            retired: 0,
        };
        assert_eq!(machine.run_native(pause, &mut native), event);
        assert_eq!(reference.run(pause), event);
        assert_eq!(machine.cpu_stall.unwrap().pending, stall - 4);
        assert_eq!(machine.state_digest(), reference.state_digest());
        machine = copy(&machine);
    }

    let finish = RunRequest {
        stop_at: Some(VirtualAddress(LOOP_PC.0 + 16)),
        ..budget(100)
    };
    let completed = RunReport {
        exit: ExecutionExit::ReachedPc,
        retired: 23,
    };
    assert_eq!(machine.run_native(finish, &mut native), completed);
    assert_eq!(reference.run(finish), completed);
    let cpu = machine.observe_cpu();
    assert_eq!(cpu.time.ticks(), start + 44 + 10 * 4 + u64::from(stall));
    assert_eq!(cpu.register(8), Some(0xffff_ffff_8000_2448));
    assert_eq!(cpu.delay_slot, None);
    assert_eq!(machine.cpu_stall.unwrap().pending, 0);
    assert_eq!(machine.observe_word(ALIAS), Some(0x1234_5678));
    check_dirty_cache_bytes(&mut machine, ALIAS.0, &[0x89, 0xab, 0xcd, 0xef]);
    assert_eq!(machine.state_digest(), reference.state_digest());
}

#[test]
fn native_cache_miss_prefix_leaves_dirty_writeback_to_reference() {
    check_native_cache_dirty_boundary(0xbd15_0000, &CACHE_PROBE_DIRTY, 10);
}

#[test]
fn native_cache_miss_prefix_leaves_dirty_discard_to_reference() {
    check_native_cache_dirty_boundary(0xbd11_0000, &CACHE_PROBE_ORIGINAL, 6);
}

#[test]
fn native_cache_line_walk_bounds_discard_and_stops_before_writeback() {
    const HIT: PhysicalAddress = PhysicalAddress(0x3030);
    const SLOT: VirtualAddress = VirtualAddress(LOOP_PC.0 + 12);
    const END: VirtualAddress = VirtualAddress(LOOP_PC.0 + 16);
    let edge = DelaySlot {
        branch_pc: VirtualAddress(LOOP_PC.0 + 8),
        resume_pc: LOOP_PC,
    };

    for (operation, published, stall) in [
        (0xbcd1_0000, 0x1032_5476, 6),  // HitInvalidateD
        (0xbcd5_0000, 0x89ab_cdef, 10), // HitWritebackInvalidateD
    ] {
        let discard_walk = operation == 0xbcd1_0000;
        let mut machine = boot_payload_at(
            &[
                0x3c02_8000, // lui v0, 0x8000
                0x3442_2fc0, // ori v0, v0, 0x2fc0
                0x2443_0080, // addiu v1, v0, 128 (exclusive end at 0x3040)
                0x0040_3025, // or a2, v0, zero
                0x3c0a_89ab, // lui t2, 0x89ab
                0x354a_cdef, // ori t2, t2, 0xcdef
                0xac4a_0070, // sw t2, 112(v0) (dirty the line at 0x3030)
                0xac4a_0080, // sw t2, 128(v0) (just past the walk)
                0x2442_0010, // loop: addiu v0, v0, 16
                operation,   // cache operation, 0(a2)
                0x1443_fffd, // bne v0, v1, loop
                0x0040_3025, // or a2, v0, zero
                0,
            ],
            VirtualAddress(LOOP_PC.0 - 32),
        );
        for (offset, byte) in CACHE_PROBE_ORIGINAL.into_iter().enumerate() {
            machine
                .record_test_write(PhysicalAddress(HIT.0 + offset as u32), byte)
                .unwrap();
        }
        assert_eq!(machine.run(budget(12)).retired, 12); // setup and the first backedge
        let mut reference = copy(&machine);
        let mut native = NativeCpu::default();
        let start = machine.cpu.time.ticks();

        // An event inside the walk stops it before the first iteration that
        // cannot finish at least a clock before it, its CACHE stall included.
        let clocks = 4 + if discard_walk { 6 } else { 4 };
        for ticks in 1..=2 * clocks + 1 {
            let request = RunRequest {
                event_at: Some(GuestTime::from_ticks(start + ticks)),
                ..budget(100)
            };
            let mut walked = copy(&machine);
            walked.device_deadlines = walked.next_device_deadlines();
            let mut expected = copy(&reference);
            let retired = 4 * ((ticks - 1) / clocks);
            assert_eq!(
                walked.try_native_loop(&request, 0, edge, &mut native),
                (retired > 0).then_some(retired),
                "{operation:#x}, event after {ticks}"
            );
            if retired > 0 {
                assert_eq!(expected.run(budget(retired)).retired, retired);
            }
            assert_eq!(walked.state_digest(), expected.state_digest());
        }
        let mut native = NativeCpu::default();

        // The first three generated iterations cover 0x2fd0 through 0x2ff0.
        assert_eq!(
            machine.try_native_loop(&budget(100), 0, edge, &mut native),
            Some(12)
        );
        assert_eq!(reference.run(budget(12)).retired, 12);
        let cpu = machine.observe_cpu();
        assert_eq!(cpu.pc, LOOP_PC);
        assert_eq!(cpu.time.ticks(), start + 12 + 3 * 4);
        assert_eq!(cpu.delay_slot, None);
        assert_eq!(cpu.register(2), Some(cached_address(0x3000).0));
        assert_eq!(cpu.register(6), cpu.register(2));
        assert_eq!(machine.state_digest(), reference.state_digest());

        let mut mismatched = copy(&machine);
        mismatched.device_deadlines = mismatched.next_device_deadlines();
        mismatched.cpu.gpr[6] = cached_address(0x3020).0;
        let before = mismatched.state_digest();
        assert_eq!(
            mismatched.try_native_loop(&budget(100), 0, edge, &mut native),
            None
        );
        assert_eq!(mismatched.state_digest(), before);

        // Permit only the two misses before the dirty hit for the
        // discard walk. Writeback must stop there even with room left.
        assert_eq!(machine.run(budget(4)), reference.run(budget(4)));
        let limit = if discard_walk { 8 } else { 100 };
        assert_eq!(
            machine.try_native_loop(&budget(limit), 0, edge, &mut native),
            Some(8)
        );
        assert_eq!(reference.run(budget(8)).retired, 8);
        let stats = native.stats();
        assert_eq!((stats.entries, stats.iterations, stats.retired), (2, 5, 20));
        let cpu = machine.observe_cpu();
        assert_eq!(cpu.pc, LOOP_PC);
        assert_eq!(cpu.time.ticks(), start + 24 + 6 * 4);
        assert_eq!(cpu.delay_slot, None);
        assert_eq!(cpu.register(2), Some(cached_address(HIT.0).0));
        assert_eq!(cpu.register(6), cpu.register(2));
        assert_eq!(machine.observe_word(HIT), Some(0x1032_5476));
        check_dirty_cache_bytes(&mut machine, HIT.0, &[0x89, 0xab, 0xcd, 0xef]);
        assert_eq!(machine.state_digest(), reference.state_digest());

        if discard_walk {
            // With budget left, fall through on the first dirty hit
            // or after both dirty lines and a final miss.
            for (end, retired) in [(0x3040, 4), (0x3060, 12)] {
                let mut discard = copy(&machine);
                discard.cpu.gpr[3] = cached_address(end).0;
                discard.device_deadlines = discard.next_device_deadlines();
                let mut expected = copy(&reference);
                expected.cpu.gpr[3] = cached_address(end).0;
                assert_eq!(
                    discard.try_native_loop(&budget(100), 0, edge, &mut native),
                    Some(retired)
                );
                assert_eq!(expected.run(budget(retired)).retired, retired);
                assert_eq!(discard.observe_cpu().pc, END);
                assert_eq!(discard.observe_word(HIT), Some(published));
                let cache = discard.dcache.as_ref().unwrap();
                for address in [HIT, PhysicalAddress(0x3040)] {
                    assert_eq!(
                        cache.hit(cached_address(address.0), address).is_some(),
                        address.0 >= end
                    );
                }
                assert_eq!(discard.state_digest(), expected.state_digest());
            }
        }

        assert_eq!(
            machine.run_native(budget(2), &mut native),
            reference.run(budget(2))
        );
        let cpu = machine.observe_cpu();
        assert_eq!(cpu.pc, edge.branch_pc);
        assert_eq!(cpu.time.ticks(), start + 26 + 6 * 4);
        assert_eq!(cpu.register(2), Some(cached_address(0x3040).0));
        assert_eq!(cpu.register(6), Some(cached_address(HIT.0).0));
        assert_eq!(machine.cpu_stall.unwrap().pending, stall);
        assert_eq!(machine.observe_word(HIT), Some(published));
        assert!(
            machine
                .dcache
                .as_mut()
                .unwrap()
                .hit_mut(cached_address(HIT.0), HIT)
                .is_none()
        );
        assert_eq!(machine.state_digest(), reference.state_digest());

        let step = budget(1);
        assert_eq!(machine.run_native(step, &mut native), reference.run(step));
        let cpu = machine.observe_cpu();
        assert_eq!(cpu.pc, SLOT);
        assert_eq!(cpu.register(6), Some(cached_address(HIT.0).0));
        assert_eq!(
            cpu.delay_slot,
            Some(DelaySlot {
                branch_pc: edge.branch_pc,
                resume_pc: END,
            })
        );
        assert_eq!(machine.state_digest(), reference.state_digest());

        assert_eq!(machine.run_native(step, &mut native), reference.run(step));
        let cpu = machine.observe_cpu();
        assert_eq!(cpu.pc, END);
        assert_eq!(cpu.delay_slot, None);
        assert_eq!(cpu.time.ticks(), start + 28 + 6 * 4 + u64::from(stall));
        assert_eq!(cpu.register(6), Some(cached_address(0x3040).0));
        assert_eq!(machine.state_digest(), reference.state_digest());
    }
}

#[test]
fn native_byte_copy_observes_forward_overlap_across_a_cache_line() {
    let mut machine = boot_byte_copy(BYTE_COPY_OVERLAP);
    let mut reference = copy(&machine);
    let mut native = NativeCpu::default();
    let source = cached_address(BYTE_COPY_SOURCE).0;
    let destination = cached_address(BYTE_COPY_OVERLAP).0;
    let prefix = RunReport {
        exit: ExecutionExit::BudgetExhausted,
        retired: 12,
    };
    assert_eq!(machine.run_native(budget(12), &mut native), prefix);
    assert_eq!(reference.run(budget(12)), prefix);
    let stats = native.stats();
    assert!(stats.byte_reads > 0 && stats.byte_writes > 0, "{stats:?}");
    assert_eq!(machine.observe_cpu().register(8), Some(0xf1));
    check_dirty_cache_bytes(&mut machine, BYTE_COPY_OVERLAP, &[0x80, 0xf1, 0x54]);
    assert_eq!(machine.state_digest(), reference.state_digest());

    // Two more iterations complete, then the next BGTZ retires before its slot.
    let at = GuestTime::from_ticks(machine.observe_cpu().time.ticks() + 17);
    let event = RunRequest {
        event_at: Some(at),
        ..budget(100)
    };
    let stopped = RunReport {
        exit: ExecutionExit::EventDue { at },
        retired: 17,
    };
    assert_eq!(machine.run_native(event, &mut native), stopped);
    assert_eq!(reference.run(event), stopped);
    let at_event = native.stats();
    assert!(
        at_event.byte_reads > stats.byte_reads && at_event.byte_writes > stats.byte_writes,
        "{at_event:?}"
    );
    let cpu = machine.observe_cpu();
    assert_eq!(cpu.pc, SLOT_PC);
    assert_eq!(
        cpu.delay_slot,
        Some(DelaySlot {
            branch_pc: BRANCH_PC,
            resume_pc: LOOP_PC,
        })
    );
    assert_eq!(cpu.register(2), Some(source + 5));
    assert_eq!(cpu.register(6), Some(destination + 4));
    check_dirty_cache_bytes(
        &mut machine,
        BYTE_COPY_OVERLAP,
        &[0x80, 0xf1, 0x80, 0xf1, 0x80, 0x87],
    );
    assert_eq!(machine.state_digest(), reference.state_digest());

    let finish = RunRequest {
        stop_at: Some(BYTE_COPY_END),
        ..budget(100)
    };
    let complete = RunReport {
        exit: ExecutionExit::ReachedPc,
        retired: 31,
    };
    assert_eq!(machine.run_native(finish, &mut native), complete);
    assert_eq!(reference.run(finish), complete);
    let cpu = machine.observe_cpu();
    assert_eq!(cpu.register(2), Some(source + 10));
    assert_eq!(cpu.register(6), Some(destination + 10));
    assert_eq!(cpu.register(8), Some(0xf1));
    assert_eq!(cpu.register(14), Some(0));
    assert_eq!(cpu.delay_slot, None);
    check_dirty_cache_bytes(&mut machine, BYTE_COPY_SOURCE, &[0x80, 0xf1].repeat(6));
    assert_eq!(
        machine.observe_bytes(PhysicalAddress(BYTE_COPY_SOURCE), 12),
        Some(&BYTE_COPY_INPUT[..])
    );
    assert_eq!(machine.state_digest(), reference.state_digest());
}

#[test]
fn native_byte_copy_writes_a_distinct_cache_line() {
    let mut machine = boot_byte_copy(BYTE_COPY_DESTINATION);
    let mut reference = copy(&machine);
    let mut native = NativeCpu::default();
    let finish = RunRequest {
        stop_at: Some(BYTE_COPY_END),
        ..budget(100)
    };
    let complete = RunReport {
        exit: ExecutionExit::ReachedPc,
        retired: 60,
    };
    assert_eq!(machine.run_native(finish, &mut native), complete);
    assert_eq!(reference.run(finish), complete);
    let stats = native.stats();
    assert!(stats.byte_reads > 0 && stats.byte_writes > 0, "{stats:?}");
    assert_eq!(machine.observe_cpu().register(8), Some(0xab));
    check_dirty_cache_bytes(&mut machine, BYTE_COPY_DESTINATION, &BYTE_COPY_INPUT[..10]);
    assert_eq!(
        machine.observe_bytes(PhysicalAddress(BYTE_COPY_DESTINATION), 10),
        Some(&[0x55; 10][..])
    );
    assert_eq!(machine.state_digest(), reference.state_digest());
}

#[test]
fn native_byte_copy_falls_back_before_a_watched_store() {
    let mut machine = boot_byte_copy(BYTE_COPY_DESTINATION);
    let watched = BYTE_COPY_DESTINATION + 4;
    let cop0 = machine.cop0.as_mut().unwrap();
    cop0.status &= !7;
    cop0.watch_lo = watched | 1;
    let mut reference = copy(&machine);
    let mut native = NativeCpu::default();
    let expected = RunReport {
        exit: ExecutionExit::WatchpointDelivered {
            address: cached_address(watched),
            access: Access::Store,
        },
        retired: 26, // four iterations, then LBU and ADDIU before SB faults
    };
    assert_eq!(machine.run_native(budget(100), &mut native), expected);
    assert_eq!(reference.run(budget(100)), expected);
    let stats = native.stats();
    assert_eq!((stats.byte_reads, stats.byte_writes), (0, 0), "{stats:?}");
    assert!(stats.data_guard > 0, "{stats:?}");
    assert_eq!(machine.cop0.as_ref().unwrap().epc, BYTE_COPY_STORE);
    assert_eq!(machine.observe_cpu().register(8), Some(0x54));
    check_dirty_cache_bytes(
        &mut machine,
        BYTE_COPY_DESTINATION,
        &[0x80, 0xf1, 0x32, 0x43, 0x55],
    );
    assert_eq!(machine.state_digest(), reference.state_digest());
}

const BYTE_TRANSFORM_XOR: u32 = 0x3908_ff5a; // xori t0, t0, 0xff5a

fn boot_byte_transform(destination: u32, update: u32) -> Machine {
    let mut machine = boot_byte_stream(
        destination,
        0x244e_000a, // addiu t6, v0, 10 (exclusive source end)
        [
            update,
            0xa0c8_0000, // sb t0, 0(a2)
            0x144e_fffb, // bne v0, t6, loop
        ],
    );
    // The first iteration warms the loop's instruction line.
    assert_eq!(machine.run(budget(6)).retired, 6);
    assert_eq!(machine.observe_cpu().pc, LOOP_PC);
    machine
}

#[test]
fn native_byte_transform_stores_xor_result_and_preserves_full_registers() {
    let mut machine = boot_byte_transform(BYTE_COPY_DESTINATION, BYTE_TRANSFORM_XOR);
    let mut reference = copy(&machine);
    let mut native = NativeCpu::default();
    let mut cpu = machine.observe_cpu();
    let finish = RunRequest {
        stop_at: Some(BYTE_COPY_END),
        ..budget(100)
    };
    let complete = RunReport {
        exit: ExecutionExit::ReachedPc,
        retired: 54,
    };
    assert_eq!(machine.run_native(finish, &mut native), complete);
    assert_eq!(reference.run(finish), complete);
    let stats = native.stats();
    assert!(stats.byte_reads > 0, "{stats:?}");
    assert_eq!(stats.byte_writes, stats.byte_reads, "{stats:?}");
    assert_eq!(stats.retired, 6 * stats.byte_writes, "{stats:?}");

    cpu.pc = BYTE_COPY_END;
    cpu.time = GuestTime::from_ticks(cpu.time.ticks() + 54);
    cpu.delay_slot = None;
    cpu.gpr[2] = cached_address(BYTE_COPY_SOURCE + 10).0;
    cpu.gpr[6] = cached_address(BYTE_COPY_DESTINATION + 10).0;
    cpu.gpr[8] = 0xfff1; // 0xab XOR 0xff5a retains the high byte in t0.
    cpu.gpr[14] = cached_address(BYTE_COPY_SOURCE + 10).0;
    assert_eq!(machine.observe_cpu(), cpu);
    check_dirty_cache_bytes(
        &mut machine,
        BYTE_COPY_DESTINATION,
        &[0xda, 0xab, 0x68, 0x19, 0x0e, 0x3f, 0x2c, 0xdd, 0xc2, 0xf1],
    );
    assert_eq!(
        machine.observe_bytes(PhysicalAddress(BYTE_COPY_DESTINATION), 10),
        Some(&[0x55; 10][..])
    );
    assert_eq!(machine.state_digest(), reference.state_digest());
}

#[test]
fn native_byte_transform_observes_forward_overlap_and_resumes_fallthrough_slot() {
    const DESTINATION: u32 = BYTE_COPY_SOURCE + 1;
    let mut machine = boot_byte_transform(DESTINATION, BYTE_TRANSFORM_XOR);
    let mut reference = copy(&machine);
    let mut native = NativeCpu::default();
    let mut cpu = machine.observe_cpu();
    // Eight complete iterations and the final untaken branch fit before the event.
    let at = GuestTime::from_ticks(cpu.time.ticks() + 53);
    let event = RunRequest {
        event_at: Some(at),
        ..budget(100)
    };
    let stopped = RunReport {
        exit: ExecutionExit::EventDue { at },
        retired: 53,
    };
    assert_eq!(machine.run_native(event, &mut native), stopped);
    assert_eq!(reference.run(event), stopped);
    let stats = native.stats();
    assert!(stats.byte_reads > stats.entries, "{stats:?}");
    assert_eq!(stats.byte_writes, stats.byte_reads, "{stats:?}");

    cpu.pc = SLOT_PC;
    cpu.time = at;
    cpu.delay_slot = Some(DelaySlot {
        branch_pc: BRANCH_PC,
        resume_pc: BYTE_COPY_END,
    });
    cpu.gpr[2] = cached_address(BYTE_COPY_SOURCE + 10).0;
    cpu.gpr[6] = cached_address(DESTINATION + 9).0;
    cpu.gpr[8] = 0xff80;
    cpu.gpr[14] = cached_address(BYTE_COPY_SOURCE + 10).0;
    assert_eq!(machine.observe_cpu(), cpu);
    // The next load consumes the preceding store even within a single
    // generated entry. XOR twice restores the original low byte.
    check_dirty_cache_bytes(
        &mut machine,
        DESTINATION,
        &[0xda, 0x80, 0xda, 0x80, 0xda, 0x80, 0xda, 0x80, 0xda, 0x80],
    );
    assert_eq!(
        machine.observe_bytes(PhysicalAddress(BYTE_COPY_SOURCE), 12),
        Some(&BYTE_COPY_INPUT[..])
    );
    assert_eq!(machine.state_digest(), reference.state_digest());

    let finish = RunRequest {
        stop_at: Some(BYTE_COPY_END),
        ..budget(100)
    };
    let complete = RunReport {
        exit: ExecutionExit::ReachedPc,
        retired: 1,
    };
    assert_eq!(machine.run_native(finish, &mut native), complete);
    assert_eq!(reference.run(finish), complete);
    cpu.pc = BYTE_COPY_END;
    cpu.time = GuestTime::from_ticks(at.ticks() + 1);
    cpu.delay_slot = None;
    cpu.gpr[6] = cached_address(DESTINATION + 10).0;
    assert_eq!(machine.observe_cpu(), cpu);
    assert_eq!(machine.state_digest(), reference.state_digest());
}

#[test]
fn native_byte_transform_declines_writes_to_either_pointer() {
    let edge = DelaySlot {
        branch_pc: BRANCH_PC,
        resume_pc: LOOP_PC,
    };
    for update in [
        0x2442_0001, // addiu v0, v0, 1 (source)
        0x24c6_0001, // addiu a2, a2, 1 (destination)
    ] {
        let mut machine = boot_byte_transform(BYTE_COPY_DESTINATION, update);
        let before = machine.state_digest();
        let mut native = NativeCpu::default();
        assert_eq!(
            machine.try_native_loop(&budget(6), 0, edge, &mut native),
            None,
            "update {update:#010x}"
        );
        let stats = native.stats();
        assert_eq!(stats.unsupported_region, 1, "{stats:?}");
        assert_eq!(stats.entries, 0, "{stats:?}");
        assert_eq!(machine.state_digest(), before);
    }
}

const BYTE_FILL_START: u32 = 0x245c;
const BYTE_FILL_BRANCH: VirtualAddress = VirtualAddress(LOOP_PC.0 + 12);
const BYTE_FILL_END: VirtualAddress = VirtualAddress(LOOP_PC.0 + 20);

fn boot_byte_fill() -> Machine {
    let mut machine = boot_payload_at(
        &[
            0x3c06_8000,                   // lui a2, 0x8000
            0x34c6_0000 | BYTE_FILL_START, // ori a2, a2, destination
            0x2408_00f4,                   // addiu t0, zero, 0xf4
            0x240e_0008,                   // addiu t6, zero, 8
            0x90c0_0000,                   // lbu zero, 0(a2) (warm the first line)
            0x90c0_0004,                   // lbu zero, 4(a2) (warm the second line)
            0,
            0,
            0x2508_0003, // loop: addiu t0, t0, 3
            0xa0c8_0000, // sb t0, 0(a2)
            0x25ce_ffff, // addiu t6, t6, -1
            0x1dc0_fffc, // bgtz t6, loop
            0x24c6_0001, // addiu a2, a2, 1 (also on fallthrough)
            0,
        ],
        VirtualAddress(LOOP_PC.0 - 32),
    );
    for address in BYTE_FILL_START - 1..=BYTE_FILL_START + 8 {
        machine
            .record_test_write(PhysicalAddress(address), 0x55)
            .unwrap();
    }
    assert_eq!(machine.run(budget(8)).retired, 8);
    assert_eq!(machine.observe_cpu().pc, LOOP_PC);
    machine
}

#[test]
fn native_byte_fill_crosses_a_cache_line_and_resumes_a_live_slot() {
    let mut machine = boot_byte_fill();
    let mut reference = copy(&machine);
    let mut native = NativeCpu::default();
    let destination = cached_address(BYTE_FILL_START).0;

    // Pay the cold instruction fetch and leave two bytes on this line.
    let prefix = machine.run_native(budget(10), &mut native);
    assert_eq!(prefix.retired, 10);
    assert_eq!(reference.run(budget(10)), prefix);
    let first = native.stats();
    assert!(first.byte_writes > 0, "{first:?}");
    assert_eq!(machine.observe_cpu().register(6), Some(destination + 2));
    assert_eq!(machine.state_digest(), reference.state_digest());

    // Four further iterations, then the seventh branch before its slot.
    let at = GuestTime::from_ticks(machine.observe_cpu().time.ticks() + 24);
    let event = RunRequest {
        event_at: Some(at),
        ..budget(100)
    };
    let stopped = RunReport {
        exit: ExecutionExit::EventDue { at },
        retired: 24,
    };
    assert_eq!(machine.run_native(event, &mut native), stopped);
    assert_eq!(reference.run(event), stopped);
    let stats = native.stats();
    assert_eq!(stats.byte_reads, 0, "{stats:?}");
    assert!(stats.byte_writes >= first.byte_writes + 2, "{stats:?}");
    let cpu = machine.observe_cpu();
    assert_eq!(cpu.pc, VirtualAddress(BYTE_FILL_BRANCH.0 + 4));
    assert_eq!(
        cpu.delay_slot,
        Some(DelaySlot {
            branch_pc: BYTE_FILL_BRANCH,
            resume_pc: LOOP_PC,
        })
    );
    assert_eq!(cpu.register(6), Some(destination + 6));
    assert_eq!(cpu.register(8), Some(0x109));
    assert_eq!(cpu.register(14), Some(1));
    check_dirty_cache_bytes(
        &mut machine,
        BYTE_FILL_START - 1,
        &[0x55, 0xf7, 0xfa, 0xfd, 0x00, 0x03, 0x06, 0x09, 0x55, 0x55],
    );
    assert_eq!(machine.state_digest(), reference.state_digest());

    let finish = RunRequest {
        stop_at: Some(BYTE_FILL_END),
        ..budget(100)
    };
    let complete = RunReport {
        exit: ExecutionExit::ReachedPc,
        retired: 6,
    };
    assert_eq!(machine.run_native(finish, &mut native), complete);
    assert_eq!(reference.run(finish), complete);
    let cpu = machine.observe_cpu();
    assert_eq!(cpu.pc, BYTE_FILL_END);
    assert_eq!(cpu.delay_slot, None);
    assert_eq!(cpu.register(6), Some(destination + 8));
    assert_eq!(cpu.register(8), Some(0x10c));
    assert_eq!(cpu.register(14), Some(0));
    let finished = native.stats();
    assert_eq!(finished.byte_reads, 0, "{finished:?}");

    check_dirty_cache_bytes(
        &mut machine,
        BYTE_FILL_START - 1,
        &[0x55, 0xf7, 0xfa, 0xfd, 0x00, 0x03, 0x06, 0x09, 0x0c, 0x55],
    );
    assert_eq!(
        machine.observe_bytes(PhysicalAddress(BYTE_FILL_START - 1), 10),
        Some(&[0x55; 10][..])
    );
    assert_eq!(machine.state_digest(), reference.state_digest());
}

#[test]
fn native_byte_fill_falls_back_before_a_watched_store() {
    let mut machine = boot_byte_fill();
    let watched = BYTE_FILL_START + 4;
    let cop0 = machine.cop0.as_mut().unwrap();
    cop0.status &= !7;
    cop0.watch_lo = watched | 1;
    let mut reference = copy(&machine);
    let mut native = NativeCpu::default();
    let expected = RunReport {
        exit: ExecutionExit::WatchpointDelivered {
            address: cached_address(watched),
            access: Access::Store,
        },
        retired: 21, // four complete iterations and the next ADDIU before SB faults
    };
    assert_eq!(machine.run_native(budget(100), &mut native), expected);
    assert_eq!(reference.run(budget(100)), expected);
    let stats = native.stats();
    assert_eq!((stats.byte_reads, stats.byte_writes), (0, 0), "{stats:?}");
    assert!(stats.data_guard > 0, "{stats:?}");
    assert_eq!(
        machine.cop0.as_ref().unwrap().epc,
        VirtualAddress(LOOP_PC.0 + 4)
    );
    assert_eq!(
        machine.observe_cpu().register(6),
        Some(cached_address(watched).0)
    );
    assert_eq!(machine.observe_cpu().register(8), Some(0x103));
    check_dirty_cache_bytes(&mut machine, BYTE_FILL_START, &[0xf7, 0xfa, 0xfd, 0x00]);
    assert_eq!(machine.state_digest(), reference.state_digest());
}

#[test]
fn native_register_loop_commits_the_taken_forward_branch_slot_and_exact_prefix() {
    let machine = boot_payload(&[
        0x2409_0005, // addiu t1, zero, 5
        0x240c_0014, // addiu t4, zero, 20
        0x2408_0000, // addiu t0, zero, 0
        0x240b_0000, // addiu t3, zero, 0
        0x240d_0000, // addiu t5, zero, 0
        0x240e_0000, // addiu t6, zero, 0
        0,
        0,
        0x2508_0001, // loop: addiu t0, t0, 1
        0x1109_0006, // beq t0, t1, exit
        0x2508_0001, // addiu t0, t0, 1 (forward branch slot)
        0x256b_0007, // addiu t3, t3, 7
        0x150c_fffb, // bne t0, t4, loop
        0x25ad_000b, // addiu t5, t5, 11 (back branch slot)
        0x256b_0010, // addiu t3, t3, 16 (only on terminal fallthrough)
        0,
        0x8c0e_0001, // exit: lw t6, 1(zero) (address error)
        0,
    ]);
    let side_slot = VirtualAddress(LOOP_PC.0 + 8);
    let target = VirtualAddress(LOOP_PC.0 + 32);
    let finish = RunRequest {
        stop_at: Some(target),
        ..budget(200)
    };
    let mut reference = copy(&machine);
    let mut ir = copy(&machine);
    let mut generated = copy(&machine);
    let mut native = NativeCpu::default();
    let expected = RunReport {
        exit: ExecutionExit::ReachedPc,
        retired: 15, // two complete six-instruction iterations plus three at the exit
    };
    assert_eq!(generated.run_native(finish, &mut native), expected);
    assert_eq!(reference.run(finish), expected);
    assert_eq!(ir.run_integer_ir(finish).run, expected);
    let stats = native.stats();
    assert_eq!(stats.entries, 1);
    assert_eq!(stats.iterations, 1);
    assert_eq!(stats.side_exits, 1);
    assert_eq!(stats.retired, 9);
    let cpu = generated.observe_cpu();
    assert_eq!(cpu.pc, target);
    assert_eq!(cpu.delay_slot, None);
    assert_eq!(cpu.register(8), Some(6)); // the exit observes 5 before the slot
    assert_eq!(cpu.register(11), Some(14));
    assert_eq!(cpu.register(13), Some(22));
    assert_eq!(cpu.register(14), Some(0)); // target has not executed
    assert_eq!(generated.state_digest(), reference.state_digest());
    assert_eq!(generated.state_digest(), ir.state_digest());

    let mut stopped = copy(&machine);
    // Reuse the artifact. The full-loop budget permits the second iteration,
    // then ordinary execution stops before the third iteration's branch slot.
    assert_eq!(
        stopped.run_native(budget(14), &mut native),
        RunReport {
            exit: ExecutionExit::BudgetExhausted,
            retired: 14,
        }
    );
    assert_eq!(native.stats().retired - stats.retired, 6);
    assert_eq!(native.stats().side_exits, stats.side_exits);
    let cpu = stopped.observe_cpu();
    assert_eq!(cpu.pc, side_slot);
    assert_eq!(cpu.register(8), Some(5));
    assert_eq!(
        cpu.delay_slot,
        Some(DelaySlot {
            branch_pc: VirtualAddress(LOOP_PC.0 + 4),
            resume_pc: target,
        })
    );
    let mut restored = copy(&stopped);
    drop(native);
    assert_eq!(
        restored.run(finish),
        RunReport {
            exit: ExecutionExit::ReachedPc,
            retired: 1,
        }
    );
    assert_eq!(restored.state_digest(), generated.state_digest());
    let fault = RunReport {
        exit: ExecutionExit::AddressErrorDelivered {
            address: VirtualAddress(1),
            access: Access::Load,
        },
        retired: 0,
    };
    assert_eq!(restored.run(budget(1)), fault);
    assert_eq!(reference.run(budget(1)), fault);
    let cop0 = restored.cop0.as_ref().unwrap();
    assert_eq!(cop0.epc, target);
    assert_eq!(cop0.cause & 0x8000_007c, 4 << 2);
    assert_eq!(restored.state_digest(), reference.state_digest());
}

fn boot_terminal_likely_loop(backedge_slot: u32) -> Machine {
    let mut machine = boot_payload(&[
        0x2408_0000, // addiu t0, zero, 0 (iteration number)
        0x2406_0008, // addiu a2, zero, 8 (forward exit threshold)
        0x3c09_8000, // lui t1, 0x8000
        0x3529_2000, // ori t1, t1, 0x2000
        0x240b_0004, // addiu t3, zero, 4 (terminal threshold)
        0xad2b_0000, // sw t3, 0(t1) (warm, dirty cache line)
        0x240a_0000, // addiu t2, zero, 0 (forward slot effects)
        0x240d_0000, // addiu t5, zero, 0 (backedge slot effects)
        0x2508_0001, // loop: addiu t0, t0, 1
        0x1106_0006, // beq t0, a2, forward_exit
        0x254a_0007, // addiu t2, t2, 7
        0x8d22_0000, // lw v0, 0(t1)
        0x0102_602b, // sltu t4, t0, v0
        0x5580_fffa, // bnel t4, zero, loop
        backedge_slot,
        0, // terminal fallthrough
        0, // forward_exit
    ]);
    assert_eq!(machine.run(budget(7)).retired, 7);
    assert_eq!(machine.observe_cpu().pc, LOOP_PC);
    assert_eq!(machine.observe_cpu().register(8), Some(1));
    assert_eq!(machine.cpu_stall.unwrap().pending, 0);
    machine
}

#[test]
fn native_terminal_likely_loop_counts_annulled_and_forward_exit_prefixes() {
    let machine = boot_terminal_likely_loop(0x25ad_000b); // addiu t5, t5, 11
    let now = machine.observe_cpu().time;
    // Each request observes its first backedge after the seven instructions
    // at t0 = 2. The terminal exit annuls the BNEL slot at t0 = 4. The forward
    // exit at t0 = 3 executes its own slot and skips the load and backedge.
    // The LW-to-SLTU delay occurs three times or just once, respectively.
    for (forward, stop, [retired, clocks], [native_retired, iterations, reads], [t0, t2, t4, t5]) in [
        (
            8,
            VirtualAddress(LOOP_PC.0 + 28),
            [20, 23],
            [13, 1, 2],
            [4, 28, 0, 33],
        ),
        (
            3,
            VirtualAddress(LOOP_PC.0 + 32),
            [10, 11],
            [3, 0, 0],
            [3, 21, 1, 22],
        ),
    ] {
        let mut generated = copy(&machine);
        generated.cpu.gpr[6] = forward;
        let mut reference = copy(&generated);
        let mut native = NativeCpu::default();
        let request = RunRequest {
            stop_at: Some(stop),
            ..budget(200)
        };
        let expected = RunReport {
            exit: ExecutionExit::ReachedPc,
            retired,
        };
        assert_eq!(generated.run_native(request, &mut native), expected);
        assert_eq!(reference.run(request), expected);
        let stats = native.stats();
        assert_eq!(stats.entries, 1, "{stats:?}");
        assert_eq!(stats.iterations, iterations, "{stats:?}");
        assert_eq!(stats.side_exits, 1, "{stats:?}");
        assert_eq!(stats.retired, native_retired, "{stats:?}");
        assert_eq!(stats.reads, reads, "{stats:?}");
        let cpu = generated.observe_cpu();
        assert_eq!(cpu.pc, stop);
        assert_eq!(cpu.time.ticks(), now.ticks() + clocks);
        assert_eq!(
            generated.cpu_stall.unwrap().pending,
            u32::from(forward == 8)
        );
        assert_eq!(cpu.register(2), Some(4));
        assert_eq!(cpu.register(8), Some(t0));
        assert_eq!(cpu.register(10), Some(t2));
        assert_eq!(cpu.register(12), Some(t4));
        assert_eq!(cpu.register(13), Some(t5));
        assert_eq!(cpu.delay_slot, None);
        assert_eq!(generated.state_digest(), reference.state_digest());
    }
}

#[test]
fn native_terminal_likely_loop_refuses_a_backedge_slot_that_changes_the_load_base() {
    let mut machine = boot_terminal_likely_loop(0x2529_0001); // addiu t1, t1, 1
    machine.cpu.gpr[9] -= 1; // undo the warming iteration's slot, keeping the load valid
    let before = machine.state_digest();
    let edge = DelaySlot {
        branch_pc: VirtualAddress(LOOP_PC.0 + 20),
        resume_pc: LOOP_PC,
    };
    let mut native = NativeCpu::default();
    assert_eq!(
        machine.try_native_loop(&budget(40), 0, edge, &mut native),
        None
    );
    let stats = native.stats();
    assert_eq!(stats.unsupported_region, 1, "{stats:?}");
    assert_eq!(stats.entries, 0, "{stats:?}");
    assert_eq!(machine.state_digest(), before);
}

const ANNULLED_FINISH: VirtualAddress = VirtualAddress(LOOP_PC.0 + 36);
const ANNULLED_FORWARD_EXIT: VirtualAddress = VirtualAddress(LOOP_PC.0 + 44);
const ANNULLED_REGISTER_SLOT: u32 = 0x24e7_0010; // addiu a3, a3, 16
const ANNULLED_TRACKING_SLOT: u32 = 0x24e7_0001; // addiu a3, a3, 1

fn boot_annulled_loop(leading_displacement: u32, slot: u32) -> Machine {
    let head = 0x50e8_0000 | leading_displacement;
    let mut machine = boot_payload(&[
        0x2408_0000, // addiu t0, zero, 0 (shift count)
        0x2407_0007, // addiu a3, zero, 7 (leading branch threshold)
        0x2406_0008, // addiu a2, zero, 8 (forward exit threshold)
        0x3c09_8000, // lui t1, 0x8000
        0x3529_2000, // ori t1, t1, 0x2000
        0x240b_000f, // addiu t3, zero, 15 (seed and mask)
        0x240a_0000, // addiu t2, zero, 0 (count effects of the forward slot)
        0xad2b_0000, // sw t3, 0(t1) (warm, dirty cache line)
        head,        // loop: beql a3, t0, target
        slot,        // only executed when BEQL is taken
        0x10c8_0008, // after_likely: beq a2, t0, forward_exit
        0x254a_0007, // addiu t2, t2, 7 (runs on either BEQ outcome)
        0x8d22_0000, // lw v0, 0(t1)
        0x010b_2004, // sllv a0, t3, t0
        0x0044_6024, // and t4, v0, a0
        0x5580_fff8, // bnel t4, zero, loop
        0x2508_0001, // addiu t0, t0, 1 (annulled when the mask reaches zero)
        0,           // terminal fallthrough
        0,
        0, // forward_exit
    ]);
    // Two taken iterations warm both instruction lines and the data line.
    assert_eq!(machine.run(budget(16)).retired, 16);
    assert_eq!(machine.observe_cpu().pc, LOOP_PC);
    assert_eq!(machine.observe_cpu().register(8), Some(2));
    assert_eq!(machine.cpu_stall.unwrap().pending, 0);
    machine
}

#[test]
fn native_annulled_loop_counts_terminal_and_guard_prefixes() {
    let register_slot = boot_annulled_loop(1, ANNULLED_REGISTER_SLOT);
    let tracking_slot = boot_annulled_loop(1, ANNULLED_TRACKING_SLOT);
    let memory_slot = boot_annulled_loop(1, 0x8d27_0000); // lw a3, 0(t1)
    // At shifts 2 and 3 the backedge takes eight instructions. A forward BEQ
    // prefix takes three and a terminal BNEL prefix takes seven. Each taken
    // BEQL with a rejoining register slot adds one instruction to its route.
    for (
        label,
        machine,
        [leading, forward],
        stop,
        retired,
        [native_retired, reads, entries, zero_retirement_entries],
        final_leading,
        mask,
    ) in [
        (
            "terminal",
            &register_slot,
            [7, 8],
            ANNULLED_FINISH,
            23,
            [15, 2, 1, 0],
            7,
            0,
        ),
        (
            "immediate",
            &register_slot,
            [3, 8],
            ANNULLED_FINISH,
            24,
            [16, 2, 1, 0],
            19,
            0,
        ),
        (
            "leading",
            &register_slot,
            [4, 8],
            ANNULLED_FINISH,
            24,
            [16, 2, 1, 0],
            20,
            0,
        ),
        // An immediate guard with a load slot replays the branch and load.
        (
            "memory replay",
            &memory_slot,
            [3, 8],
            ANNULLED_FINISH,
            24,
            [7, 1, 2, 1],
            15,
            0,
        ),
        (
            "forward",
            &register_slot,
            [7, 4],
            ANNULLED_FORWARD_EXIT,
            19,
            [11, 1, 1, 0],
            7,
            8,
        ),
        (
            "consecutive taken slots",
            &tracking_slot,
            [3, 8],
            ANNULLED_FINISH,
            25,
            [17, 2, 1, 0],
            5,
            0,
        ),
        (
            "forward after taken slots",
            &tracking_slot,
            [3, 4],
            ANNULLED_FORWARD_EXIT,
            21,
            [13, 1, 1, 0],
            5,
            8,
        ),
    ] {
        let now = machine.observe_cpu().time.ticks();
        let mut generated = copy(machine);
        generated.cpu.gpr[6] = forward;
        generated.cpu.gpr[7] = leading;
        let mut reference = copy(&generated);
        let mut ir = copy(&generated);
        let mut native = NativeCpu::default();
        let request = RunRequest {
            stop_at: Some(stop),
            ..budget(200)
        };
        let expected = RunReport {
            exit: ExecutionExit::ReachedPc,
            retired,
        };
        assert_eq!(
            generated.run_native(request, &mut native),
            expected,
            "{label}"
        );
        assert_eq!(reference.run(request), expected, "{label}");
        assert_eq!(ir.run_integer_ir(request).run, expected, "{label}");
        let stats = native.stats();
        assert_eq!(stats.entries, entries, "{label}: {stats:?}");
        assert_eq!(
            stats.zero_retirement_entries, zero_retirement_entries,
            "{label}: {stats:?}"
        );
        assert_eq!(stats.retired, native_retired, "{label}: {stats:?}");
        assert_eq!(stats.reads, reads, "{label}: {stats:?}");
        assert_eq!(stats.side_exits, entries, "{label}: {stats:?}");
        let cpu = generated.observe_cpu();
        assert_eq!(cpu.pc, stop, "{label}");
        // Two nine-clock iterations, then either four clocks through the
        // forward slot or eight through BNEL with its annul still owed.
        let terminal = stop == ANNULLED_FINISH;
        assert_eq!(
            cpu.time.ticks(),
            now + if terminal { 26 } else { 22 },
            "{label}"
        );
        assert_eq!(
            generated.cpu_stall.unwrap().pending,
            u32::from(terminal),
            "{label}"
        );
        assert_eq!(cpu.register(7), Some(final_leading), "{label}");
        assert_eq!(cpu.register(8), Some(4), "{label}");
        assert_eq!(cpu.register(10), Some(35), "{label}");
        assert_eq!(cpu.register(12), Some(mask), "{label}");
        assert_eq!(cpu.delay_slot, None, "{label}");
        assert_eq!(
            generated.state_digest(),
            reference.state_digest(),
            "{label}"
        );
        assert_eq!(generated.state_digest(), ir.state_digest(), "{label}");
    }
}

#[test]
fn native_likely_replay_delivers_a_store_fault_in_the_live_slot() {
    // MIPS IV rev. 3.2 A-35 (BEQL) and NEC U10504EJ7V0UM00 §6.4.7.
    // Shifts 2 and 3 annul SW, retiring eight instructions each. At
    // shift 4 the taken BEQL retires, but its misaligned store must not.
    let mut machine = boot_annulled_loop(1, 0xad28_0001); // sw t0, 1(t1)
    machine.cpu.gpr[7] = 4; // BEQL a3, t0 first takes the branch at shift 4
    let time = machine.observe_cpu().time.ticks();
    let mut reference = copy(&machine);
    let mut split = copy(&machine);
    let mut native = NativeCpu::default();
    let address = VirtualAddress(0xffff_ffff_8000_2001);
    let fault = ExecutionExit::AddressErrorDelivered {
        address,
        access: Access::Store,
    };
    let expected = RunReport {
        exit: fault,
        retired: 17,
    };
    assert_eq!(machine.run_native(budget(32), &mut native), expected);
    assert_eq!(reference.run(budget(32)), expected);
    let stats = native.stats();
    assert_eq!(stats.retired, 8); // shift 3, then replay BEQL through the machine
    assert_eq!(stats.side_exits, 1);
    assert_eq!(stats.reads, 1);
    assert_eq!(stats.writes, 0);
    let cpu = machine.observe_cpu();
    assert_eq!(cpu.time.ticks(), time + 19);
    assert_eq!(cpu.pc, VirtualAddress(0xffff_ffff_8000_0180));
    assert_eq!(cpu.delay_slot, None);
    assert_eq!(cpu.register(10), Some(28)); // four ordinary BEQ slots, no fifth
    let cop0 = machine.cop0.as_ref().unwrap();
    assert_eq!(cop0.bad_vaddr, address);
    assert_eq!(cop0.epc, LOOP_PC);
    assert_eq!(cop0.cause & 0x8000_007c, 0x8000_0014); // BD and AdES
    check_dirty_cache_bytes(&mut machine, DATA.0, &[0, 0, 0, 15]);
    assert_eq!(machine.state_digest(), reference.state_digest());

    // Stop after the branch and restore without the generated code.
    assert_eq!(
        split.run_native(budget(17), &mut native),
        RunReport {
            exit: ExecutionExit::BudgetExhausted,
            retired: 17,
        }
    );
    assert_eq!(native.stats().retired - stats.retired, 8);
    drop(native);
    let cpu = split.observe_cpu();
    assert_eq!(cpu.time.ticks(), time + 19);
    assert_eq!(cpu.pc, VirtualAddress(LOOP_PC.0 + 4));
    assert_eq!(
        cpu.delay_slot,
        Some(DelaySlot {
            branch_pc: LOOP_PC,
            resume_pc: VirtualAddress(LOOP_PC.0 + 8),
        })
    );
    let mut restored = copy(&split);
    assert_eq!(
        restored.run_integer_ir(budget(1)).run,
        RunReport {
            exit: fault,
            retired: 0,
        }
    );
    assert_eq!(restored.state_digest(), machine.state_digest());
}

#[test]
fn native_annulled_head_reserves_a_clock_even_without_a_rejoining_slot() {
    let mut generated = boot_annulled_loop(10, ANNULLED_REGISTER_SLOT);
    generated.cpu.gpr[8] = 0; // shifts 0, 1 and 2 all take the backedge
    let mut reference = copy(&generated);
    let mut native = NativeCpu::default();
    // Each iteration retires eight instructions in nine clocks. After
    // the observed first backedge, only one more complete iteration fits
    // before this event on the third BNEL, just before its live slot.
    let at = GuestTime::from_ticks(generated.cpu.time.ticks() + 26);
    let request = RunRequest {
        event_at: Some(at),
        ..budget(200)
    };
    let expected = RunReport {
        exit: ExecutionExit::EventDue { at },
        retired: 23,
    };
    assert_eq!(generated.run_native(request, &mut native), expected);
    assert_eq!(reference.run(request), expected);
    assert_eq!(native.stats().iterations, 1);
    assert_eq!(native.stats().retired, 8);
    assert_eq!(generated.cpu.time, at);
    assert_eq!(generated.cpu.pc, VirtualAddress(LOOP_PC.0 + 32));
    assert_eq!(generated.cpu.gpr[8], 2);
    assert_eq!(generated.cpu.delay_slot.unwrap().resume_pc, LOOP_PC);
    assert_eq!(generated.state_digest(), reference.state_digest());
}

#[test]
fn native_rejoining_likely_slot_respects_the_observation_boundary() {
    let mut machine = boot_annulled_loop(1, ANNULLED_TRACKING_SLOT);
    machine.cpu.gpr[7] = 3;
    let at = GuestTime::from_ticks(machine.observe_cpu().time.ticks() + 25);
    for (request, exit) in [
        (budget(24), ExecutionExit::BudgetExhausted),
        (
            RunRequest {
                event_at: Some(at),
                ..budget(200)
            },
            ExecutionExit::EventDue { at },
        ),
    ] {
        let mut generated = copy(&machine);
        let mut reference = copy(&machine);
        let mut ir = copy(&machine);
        let mut native = NativeCpu::default();
        let expected = RunReport { exit, retired: 24 };
        assert_eq!(generated.run_native(request, &mut native), expected);
        assert_eq!(reference.run(request), expected);
        assert_eq!(ir.run_integer_ir(request).run, expected);
        // Shift 2 retires eight instructions and shift 3 retires nine. Only
        // seven more fit before the terminal BNEL at shift 4 would retire.
        let stats = native.stats();
        assert_eq!(stats.entries, 1);
        assert_eq!(stats.iterations, 1);
        assert_eq!(stats.side_exits, 0);
        assert_eq!(stats.retired, 9);
        assert_eq!(stats.reads, 1);
        let cpu = generated.observe_cpu();
        assert_eq!(cpu.pc, VirtualAddress(LOOP_PC.0 + 28));
        assert_eq!(cpu.time, at);
        assert_eq!(cpu.register(7), Some(5));
        assert_eq!(cpu.register(12), Some(0));
        assert_eq!(cpu.delay_slot, None);
        assert_eq!(generated.state_digest(), reference.state_digest());
        assert_eq!(generated.state_digest(), ir.state_digest());
    }
}

#[test]
fn native_likely_slot_that_changes_the_cached_load_base_exits() {
    let mut generated = boot_annulled_loop(1, 0x2529_0001); // addiu t1, t1, 1
    generated.cpu.gpr[7] = 3;
    let now = generated.observe_cpu().time.ticks();
    let mut reference = copy(&generated);
    let mut ir = copy(&generated);
    let mut native = NativeCpu::default();
    let request = budget(200);
    let expected = RunReport {
        exit: ExecutionExit::AddressErrorDelivered {
            address: VirtualAddress(0xffff_ffff_8000_2001),
            access: Access::Load,
        },
        retired: 12, // eight at shift 2, then four before the misaligned load
    };
    assert_eq!(generated.run_native(request, &mut native), expected);
    assert_eq!(reference.run(request), expected);
    assert_eq!(ir.run_integer_ir(request).run, expected);
    let stats = native.stats();
    assert_eq!(stats.entries, 1);
    assert_eq!(stats.side_exits, 1);
    assert_eq!(stats.retired, 2);
    assert_eq!(stats.reads, 0);
    let cpu = generated.observe_cpu();
    assert_eq!(cpu.time.ticks(), now + 13);
    assert_eq!(cpu.register(9), Some(0xffff_ffff_8000_2001));
    assert_eq!(
        generated.cop0.as_ref().unwrap().epc,
        VirtualAddress(LOOP_PC.0 + 16)
    );
    assert_eq!(generated.state_digest(), reference.state_digest());
    assert_eq!(generated.state_digest(), ir.state_digest());
}

#[test]
fn native_annulled_loop_resumes_at_the_taken_likely_target() {
    let mut generated = boot_annulled_loop(10, ANNULLED_REGISTER_SLOT); // target is PC + 44
    generated.cpu.gpr[7] = 3;
    let now = generated.observe_cpu().time.ticks();
    let mut reference = copy(&generated);
    let mut ir = copy(&generated);
    let mut native = NativeCpu::default();
    let request = RunRequest {
        stop_at: Some(ANNULLED_FORWARD_EXIT),
        ..budget(200)
    };
    let expected = RunReport {
        exit: ExecutionExit::ReachedPc,
        retired: 10, // eight instructions at shift 2 and the taken BEQL with its slot
    };
    assert_eq!(generated.run_native(request, &mut native), expected);
    assert_eq!(reference.run(request), expected);
    assert_eq!(ir.run_integer_ir(request).run, expected);
    let stats = native.stats();
    assert_eq!(stats.entries, 1);
    assert_eq!(stats.side_exits, 1);
    assert_eq!(stats.retired, 2);
    assert_eq!(stats.reads, 0);
    let cpu = generated.observe_cpu();
    assert_eq!(cpu.pc, ANNULLED_FORWARD_EXIT);
    assert_eq!(cpu.time.ticks(), now + 11);
    assert_eq!(cpu.register(7), Some(19));
    assert_eq!(cpu.register(8), Some(3));
    assert_eq!(cpu.register(10), Some(21));
    assert_eq!(cpu.delay_slot, None);
    assert_eq!(generated.state_digest(), reference.state_digest());
    assert_eq!(generated.state_digest(), ir.state_digest());
}

const LEAF_PC: VirtualAddress = VirtualAddress(LOOP_PC.0 + 32);
const LEAF_TRAP: VirtualAddress = VirtualAddress(LEAF_PC.0 + 20);
const LEAF_FINISH: VirtualAddress = VirtualAddress(LOOP_PC.0 + 16);

fn boot_read_only_leaf() -> Machine {
    boot_dividing_leaf(0x1140_0005) // beq t2, zero, return
}

fn boot_dividing_leaf(after_load: u32) -> Machine {
    boot_dividing_leaf_with_divisor(after_load, 0x8d0b_0020) // lw t3, 32(t0)
}

fn boot_dividing_leaf_with_divisor(after_load: u32, set_divisor: u32) -> Machine {
    boot_payload(&[
        0x3c08_8000, // lui t0, 0x8000
        0x3508_2000, // ori t0, t0, 0x2000
        0x240a_ffea, // addiu t2, zero, -22
        0xad0a_0000, // sw t2, 0(t0) (dirty dividend line)
        0x240b_0005, // addiu t3, zero, 5
        0xad0b_0020, // sw t3, 32(t0) (distinct dirty divisor line)
        0x2409_0008, // addiu t1, zero, 8
        0x240c_0000, // addiu t4, zero, 0
        0x0c00_0110, // loop: jal leaf
        0x258c_0005, // addiu t4, t4, 5 (call slot)
        0x1520_fffd, // bne t1, zero, loop
        0x2529_ffff, // addiu t1, t1, -1 (back branch slot)
        0,
        0,
        0,
        0,
        0x8d0a_0000, // leaf: lw t2, 0(t0)
        after_load,
        0x258c_0007, // addiu t4, t4, 7 (early branch slot)
        set_divisor,
        0x014b_001a, // div zero, t2, t3
        0x0160_0034, // teq t3, zero
        0x0000_6810, // mfhi t5
        0x03e0_0008, // return: jr ra
        0x258c_000b, // addiu t4, t4, 11 (return slot)
    ])
}

#[test]
fn a_checked_caller_still_observes_a_new_stop_inside_the_leaf() {
    let mut machine = boot_read_only_leaf();
    let mut engine = NativeCpu::default();
    // One ordinary lap warms the caller and its separate nine-word leaf.
    assert_eq!(machine.run(budget(13)).retired, 13);
    assert_eq!(machine.cpu.pc, LOOP_PC);
    let edge = DelaySlot {
        branch_pc: VirtualAddress(LOOP_PC.0 + 8),
        resume_pc: LOOP_PC,
    };
    assert_eq!(
        machine.try_native_loop(&budget(13), 0, edge, &mut engine),
        Some(13)
    );
    let before = engine.stats();
    let request = RunRequest {
        stop_at: Some(VirtualAddress(LEAF_PC.0 + 4)),
        ..budget(100)
    };
    let mut control = copy(&machine);
    assert_eq!(
        machine.try_native_loop(&request, 0, edge, &mut engine),
        None
    );
    assert_eq!(
        engine.stats().observation_boundary,
        before.observation_boundary + 1
    );
    assert_eq!(machine.state_digest(), control.state_digest());
    let report = machine.run_native(request, &mut engine);
    assert_eq!(
        report,
        RunReport {
            exit: ExecutionExit::ReachedPc,
            retired: 3
        }
    );
    assert_eq!(report, control.run_integer_ir(request).run);
    assert_eq!(machine.state_digest(), control.state_digest());
}

#[test]
fn native_leaf_loop_revalidates_the_callee_instruction_view() {
    let mut machine = boot_read_only_leaf();
    let mut reference = copy(&machine);
    let mut ir = copy(&machine);
    let mut native = NativeCpu::default();
    let request = RunRequest {
        stop_at: Some(LEAF_FINISH),
        ..budget(200)
    };
    let expected = RunReport {
        exit: ExecutionExit::ReachedPc,
        retired: 117, // nine iterations with four caller and nine callee words
    };
    assert_eq!(machine.run_native(request, &mut native), expected);
    assert_eq!(reference.run(request), expected);
    assert_eq!(ir.run_integer_ir(request).run, expected);
    let first = native.stats();
    assert!(
        first.entries > 0 && first.retired > 0 && first.reads > 0,
        "{first:?}"
    );
    let cpu = machine.observe_cpu();
    assert_eq!(cpu.register(9), Some(u64::MAX));
    assert_eq!(cpu.register(12), Some(207)); // nine times 5 + 7 + 11
    assert_eq!(cpu.register(13), Some((-2i64) as u64));
    assert_eq!(cpu.register(31), Some(LOOP_PC.0 + 8));
    assert_eq!(machine.hi_lo.hi, (-2i64) as u64);
    assert_eq!(machine.hi_lo.lo, (-4i64) as u64);
    assert_eq!(machine.observe_word(DATA), Some(0));
    assert_eq!(machine.observe_word(PhysicalAddress(DATA.0 + 32)), Some(0));
    assert_eq!(machine.state_digest(), reference.state_digest());
    assert_eq!(machine.state_digest(), ir.state_digest());

    let return_slot = VirtualAddress(LEAF_PC.0 + 32);
    let changed_byte = PhysicalAddress(0x463);
    for state in [&mut machine, &mut reference] {
        state.record_test_write(changed_byte, 13).unwrap();
        state.cpu.pc = LOOP_PC;
        state.cpu.gpr[9] = 8;
        state.cpu.gpr[12] = 0;
    }
    assert_eq!(machine.run_native(request, &mut native), expected);
    assert_eq!(reference.run(request), expected);
    assert_eq!(machine.observe_cpu().register(12), Some(207)); // cached +11
    assert_eq!(native.stats().compiled_regions, first.compiled_regions);
    assert_eq!(machine.state_digest(), reference.state_digest());

    for state in [&mut machine, &mut reference] {
        state
            .icache
            .as_mut()
            .unwrap()
            .hit_invalidate(return_slot, PhysicalAddress(0x460));
        state.cpu.pc = LOOP_PC;
        state.cpu.gpr[9] = 8;
        state.cpu.gpr[12] = 0;
    }
    assert_eq!(machine.run_native(request, &mut native), expected);
    assert_eq!(reference.run(request), expected);
    assert_eq!(machine.observe_cpu().register(12), Some(225)); // visible +13
    assert_eq!(native.stats().changed_code, first.changed_code + 1);
    assert_eq!(native.stats().compiled_regions, first.compiled_regions + 1);
    assert_eq!(machine.state_digest(), reference.state_digest());
}

#[test]
fn native_leaf_allows_only_complete_divisions_before_an_event() {
    let mut machine = boot_read_only_leaf();
    assert_eq!(machine.run(budget(13)).retired, 13); // warm the caller and leaf
    let start = machine.cpu.time.ticks();
    let mut reference = copy(&machine);
    let mut ir = copy(&machine);
    let mut native = NativeCpu::default();
    // Each lap takes 51 clocks (13 retirements, LW to BEQ and LW to DIV
    // delays, 36 more for DIV). Seven retirements and both load delays
    // in lap three leave seven clocks for the last DIV's interlock.
    let at = GuestTime::from_ticks(start + 118);
    let request = RunRequest {
        event_at: Some(at),
        ..budget(200)
    };
    let expected = RunReport {
        exit: ExecutionExit::EventDue { at },
        retired: 33,
    };
    assert_eq!(machine.run_native(request, &mut native), expected);
    assert_eq!(native.stats().retired, 13);
    assert_eq!(machine.cpu.pc, LEAF_TRAP);
    assert_eq!(machine.cpu_stall.unwrap().pending, 29);
    assert_eq!(machine.hi_lo.hi, (-2i64) as u64);
    assert_eq!(machine.hi_lo.lo, (-4i64) as u64);
    assert_eq!(reference.run(request), expected);
    assert_eq!(ir.run_integer_ir(request).run, expected);
    assert_eq!(machine.state_digest(), reference.state_digest());
    assert_eq!(machine.state_digest(), ir.state_digest());

    let mut restored = copy(&machine);
    assert_eq!(restored.run(budget(1)).retired, 1);
    assert_eq!(restored.cpu.time.ticks(), start + 148);
    assert_eq!(restored.cpu_stall.unwrap().pending, 0);
    assert_eq!(reference.run(budget(1)).retired, 1);
    assert_eq!(restored.state_digest(), reference.state_digest());
}

#[test]
fn native_leaf_declines_a_full_register_divisor_before_committing_div() {
    let mut machine = boot_dividing_leaf_with_divisor(
        0x1140_0005, // beq t2, zero, return
        0x01c0_5825, // or t3, t6, zero
    );
    // The generated leaf would sign-extend this to -2 and produce 11.
    machine.cpu.gpr[14] = 0xffff_fffe;
    assert_eq!(machine.run(budget(13)).retired, 13);
    assert_eq!(machine.cpu.pc, LOOP_PC);
    let start = machine.cpu.time.ticks();
    let mut reference = copy(&machine);
    let mut engine = NativeCpu::default();
    let edge = DelaySlot {
        branch_pc: VirtualAddress(LOOP_PC.0 + 8),
        resume_pc: LOOP_PC,
    };
    assert_eq!(
        machine.try_native_loop(&budget(100), 0, edge, &mut engine),
        None
    );
    assert_eq!(engine.stats().unsupported_region, 1);
    assert_eq!(machine.state_digest(), reference.state_digest());

    // One 50-clock warm lap (13 words, LW to BEQ, 36 divide waits).
    // Seven more words, one load wait and seven clocks inside DIV.
    let at = GuestTime::from_ticks(start + 65);
    let request = RunRequest {
        event_at: Some(at),
        ..budget(100)
    };
    let report = machine.run_native(request, &mut engine);
    assert_eq!(
        report,
        RunReport {
            exit: ExecutionExit::EventDue { at },
            retired: 20
        }
    );
    assert_eq!(machine.cpu.pc, LEAF_TRAP);
    assert_eq!(machine.cpu_stall.unwrap().pending, 29);
    assert_eq!(machine.hi_lo.lo, 0x5555_5555);
    assert_eq!(machine.hi_lo.hi, 0xffff_ffff_aaaa_aa94);
    assert_eq!(reference.run(request), report);
    assert_eq!(machine.state_digest(), reference.state_digest());

    let mut restored = copy(&machine);
    let resumed = restored.run_integer_ir(budget(2));
    assert_eq!(resumed.run, reference.run(budget(2)));
    assert_eq!(restored.cpu.time.ticks(), start + 96);
    assert_eq!(restored.cpu.register(13), Some(0xffff_ffff_aaaa_aa94));
    assert_eq!(restored.state_digest(), reference.state_digest());
}

#[test]
fn native_leaf_trap_guard_resumes_before_teq_with_division_committed() {
    // Seven retirements, plus LW to DIV and (except for the independent
    // ADDIU) a delay on the first load. DIV t2, t2 costs 36 more before
    // the final DIV, whose own 36 clocks are still pending.
    check_leaf_trap(boot_read_only_leaf(), 9);
    check_leaf_trap(boot_dividing_leaf(0x240d_0001), 8); // addiu t5, zero, 1
    check_leaf_trap(boot_dividing_leaf(0x254d_0001), 9); // addiu t5, t2, 1
    check_leaf_trap(boot_dividing_leaf(0x014a_001a), 45);
}

fn check_leaf_trap(mut machine: Machine, elapsed: u64) {
    assert_eq!(machine.run(budget(13)).retired, 13); // warm one complete iteration
    assert_eq!(machine.observe_cpu().pc, LOOP_PC);
    let edge = DelaySlot {
        branch_pc: VirtualAddress(LOOP_PC.0 + 8),
        resume_pc: LOOP_PC,
    };
    let physical = PhysicalAddress(DATA.0 + 32);
    let virtual_address = VirtualAddress(0xffff_ffff_8000_2020);
    machine
        .dcache
        .as_mut()
        .unwrap()
        .hit_mut(virtual_address, physical)
        .unwrap()
        .write(physical, &[0; 4]);
    let mut reference = copy(&machine);
    let mut native = NativeCpu::default();
    let original = machine.state_digest();
    let stop_in_callee = RunRequest {
        stop_at: Some(LEAF_TRAP),
        ..budget(40)
    };
    assert_eq!(
        machine.try_native_loop(&stop_in_callee, 0, edge, &mut native),
        None
    );
    assert_eq!(machine.state_digest(), original);
    let event_in_callee = RunRequest {
        event_at: Some(GuestTime::from_ticks(machine.cpu.time.ticks() + 7)),
        ..budget(40)
    };
    assert_eq!(
        machine.try_native_loop(&event_in_callee, 0, edge, &mut native),
        None
    );
    assert_eq!(machine.state_digest(), original);

    assert_eq!(
        machine.try_native_loop(&budget(40), 0, edge, &mut native),
        Some(7)
    );
    let stats = native.stats();
    assert_eq!(stats.entries, 1);
    assert_eq!(stats.iterations, 0);
    assert_eq!(stats.side_exits, 1);
    assert_eq!(stats.reads, 2);
    let cpu = machine.observe_cpu();
    assert_eq!(cpu.pc, LEAF_TRAP);
    assert_eq!(cpu.delay_slot, None);
    assert_eq!(cpu.register(12), Some(35)); // 23 from the first loop, then 5 + 7
    assert_eq!(machine.hi_lo.hi, (-22i64) as u64);
    assert_eq!(machine.hi_lo.lo, 1);
    assert_eq!(
        machine.cpu.time.ticks(),
        reference.cpu.time.ticks() + elapsed
    );
    assert_eq!(machine.cpu_stall.unwrap().pending, 36);
    let mut restored = copy(&machine);
    drop(native);
    let fault = ExecutionExit::SoftwareExceptionDelivered {
        exception: SoftwareException::Trap,
    };
    assert_eq!(
        restored.run(budget(1)),
        RunReport {
            exit: fault,
            retired: 0
        }
    );
    assert_eq!(
        reference.run(budget(40)),
        RunReport {
            exit: fault,
            retired: 7
        }
    );
    let cop0 = restored.cop0.as_ref().unwrap();
    assert_eq!(cop0.epc, LEAF_TRAP);
    assert_eq!(cop0.cause & 0x8000_007c, 13 << 2);
    assert_eq!(restored.state_digest(), reference.state_digest());
}

#[test]
fn native_leaf_cache_miss_and_taken_early_branch_leave_exact_guest_state() {
    let mut machine = boot_read_only_leaf();
    assert_eq!(machine.run(budget(13)).retired, 13);
    let edge = DelaySlot {
        branch_pc: VirtualAddress(LOOP_PC.0 + 8),
        resume_pc: LOOP_PC,
    };
    let warm = machine.snapshot();
    let mut native = NativeCpu::default();
    machine.dcache.as_mut().unwrap().write_indexed_tag(
        VirtualAddress(0xffff_ffff_8000_2020),
        0,
        false,
    );
    let before_miss = machine.state_digest();
    assert_eq!(
        machine.try_native_loop(&budget(40), 0, edge, &mut native),
        None
    );
    assert_eq!(native.stats().data_guard, 1);
    assert_eq!(native.stats().entries, 0);
    assert_eq!(machine.state_digest(), before_miss);

    machine.restore(&warm);
    machine
        .dcache
        .as_mut()
        .unwrap()
        .hit_mut(VirtualAddress(0xffff_ffff_8000_2000), DATA)
        .unwrap()
        .write(DATA, &[0; 4]);
    let mut reference = copy(&machine);
    assert_eq!(
        machine.try_native_loop(&budget(40), 0, edge, &mut native),
        Some(5)
    );
    let target = VirtualAddress(LEAF_PC.0 + 28);
    let cpu = machine.observe_cpu();
    assert_eq!(cpu.pc, target);
    assert_eq!(cpu.delay_slot, None);
    assert_eq!(cpu.register(12), Some(35)); // call slot and early branch slot
    assert_eq!(cpu.time.ticks(), reference.cpu.time.ticks() + 6); // LW to taken BEQ
    assert_eq!(machine.cpu_stall.unwrap().pending, 0);
    assert_eq!(native.stats().iterations, 0);
    assert_eq!(native.stats().side_exits, 1);
    assert_eq!(native.stats().reads, 1); // the taken path skipped the second LW
    assert_eq!(
        reference.run(RunRequest {
            stop_at: Some(target),
            ..budget(40)
        }),
        RunReport {
            exit: ExecutionExit::ReachedPc,
            retired: 5
        }
    );
    assert_eq!(machine.state_digest(), reference.state_digest());
}

fn replace_loop_line(machine: &mut Machine, words: [u32; 8]) {
    let bytes = words.map(u32::to_be_bytes);
    machine.icache.as_mut().unwrap().fill(
        LOOP_PC,
        PhysicalAddress(0x420),
        bytes.as_flattened().try_into().unwrap(),
    );
}

#[test]
fn native_slot_store_uses_the_actual_data_successor_on_both_exits() {
    let warm = boot_loop();
    let edge = DelaySlot {
        branch_pc: VirtualAddress(LOOP_PC.0 + 8),
        resume_pc: LOOP_PC,
    };
    let mut native = NativeCpu::default();
    let load = 0x8d00_0004; // lw zero, 4(t0)
    for (fallthrough, retired, clocks, pending) in [
        (0, 8, 9, 1),             // one paid stall and a pending one
        (0, 12, 14, 0),           // the untaken branch selects a NOP
        (load, 12, 14, 1),        // fallthrough also needs the data cache
        (0x8da0_0004, 12, 14, 0), // t5 points to an uncached alias
    ] {
        let mut machine = copy(&warm);
        machine.device_deadlines = machine.next_device_deadlines();
        machine.cpu.gpr[9] = 3;
        machine.cpu.gpr[13] = 0xffff_ffff_a000_2000;
        replace_loop_line(
            &mut machine,
            [
                0x8d0b_0000, // lw t3, 0(t0)
                0x2529_ffff, // addiu t1, t1, -1
                0x1520_fffd, // bne t1, zero, loop
                0xad0b_0004, // sw t3, 4(t0)
                fallthrough,
                0,
                0,
                0,
            ],
        );
        let mut reference = copy(&machine);
        let start = machine.cpu.time.ticks();
        let request = budget(retired);
        assert_eq!(
            machine.try_native_loop(&request, 0, edge, &mut native),
            Some(retired)
        );
        assert_eq!(reference.run(request).retired, retired);
        assert_eq!(machine.cpu.time.ticks(), start + clocks);
        assert_eq!(machine.cpu_stall.unwrap().pending, pending);
        assert_eq!(machine.state_digest(), reference.state_digest());
    }
    assert_eq!(native.stats().compiled_regions, 1);
}

#[test]
fn native_adjacent_store_delays_limit_the_batch_before_an_event() {
    let mut machine = boot_loop();
    replace_loop_line(
        &mut machine,
        [
            0xad0b_0000, // sw t3, 0(t0)
            0xad0b_0004, // sw t3, 4(t0)
            0x8d0c_0004, // lw t4, 4(t0)
            0x2529_ffff, // addiu t1, t1, -1
            0x1520_fffb, // bne t1, zero, loop
            0,
            0,
            0,
        ],
    );
    let mut reference = copy(&machine);
    let mut native = NativeCpu::default();
    // Two complete eight-clock iterations, then the first store retires.
    let at = GuestTime::from_ticks(machine.cpu.time.ticks() + 17);
    let request = RunRequest {
        event_at: Some(at),
        ..budget(60)
    };
    let expected = RunReport {
        exit: ExecutionExit::EventDue { at },
        retired: 13,
    };
    assert_eq!(reference.run(request), expected);
    assert_eq!(machine.run_native(request, &mut native), expected);
    assert!(native.stats().writes >= 2);
    assert_eq!(machine.cpu_stall.unwrap().pending, 1);
    assert_eq!(machine.cpu.gpr[12], 0x7fff_fffb);
    assert_eq!(machine.state_digest(), reference.state_digest());
}

#[test]
fn native_slot_load_tracks_the_live_successor_on_both_exits() {
    let warm = boot_loop();
    let edge = DelaySlot {
        branch_pc: VirtualAddress(LOOP_PC.0 + 8),
        resume_pc: LOOP_PC,
    };
    let mut native = NativeCpu::default();
    let dependent = 0x256a_0001u32; // addiu t2, t3, 1
    for (fallthrough, retired, clocks, pending) in [
        (0, 8, 9, 1),           // second backedge, third iteration still owes a tick
        (0, 12, 14, 0),         // two internal delays, final load followed by NOP
        (dependent, 12, 14, 1), // same loop, different instruction just outside it
    ] {
        let mut machine = copy(&warm);
        // Restore discards the host deadline. Recompute it before
        // exercising a generated entry without a warm-up retirement.
        machine.device_deadlines = machine.next_device_deadlines();
        machine.cpu.gpr[9] = 3;
        let line = [
            dependent,
            0x2529_ffff, // addiu t1, t1, -1
            0x1520_fffd, // bne t1, zero, loop
            0x8d0b_0000, // lw t3, 0(t0)
            fallthrough,
            0,
            0,
            0,
        ];
        replace_loop_line(&mut machine, line);
        let start = machine.cpu.time.ticks();
        let mut reference = copy(&machine);
        let request = budget(retired);
        assert_eq!(
            machine.try_native_loop(&request, 0, edge, &mut native),
            Some(retired)
        );
        assert_eq!(reference.run(request).retired, retired);
        assert_eq!(machine.cpu.time.ticks(), start + clocks);
        assert_eq!(machine.cpu_stall.unwrap().pending, pending);
        assert_eq!(machine.state_digest(), reference.state_digest());
    }
    assert_eq!(native.stats().compiled_regions, 1);
}

#[test]
fn native_slot_load_uses_the_forward_exit_instead_of_fallthrough() {
    let mut machine = boot_loop();
    machine.cpu.gpr[9] = 0;
    let words = [
        0x1120_0005, // beq t1, zero, exit
        0x8d0b_0000, // lw t3, 0(t0)
        0x254a_0001, // addiu t2, t2, 1 (skipped)
        0x5520_fffc, // bnel t1, zero, loop
        0,
        0,
        0x256a_0001, // exit: addiu t2, t3, 1
        0,
    ];
    replace_loop_line(&mut machine, words);
    let edge = DelaySlot {
        branch_pc: VirtualAddress(LOOP_PC.0 + 12),
        resume_pc: LOOP_PC,
    };
    let mut reference = copy(&machine);
    let mut native = NativeCpu::default();
    assert_eq!(
        machine.try_native_loop(&budget(10), 0, edge, &mut native),
        Some(2)
    );
    assert_eq!(native.stats().side_exits, 1);
    assert_eq!(reference.run(budget(2)).retired, 2);
    assert_eq!(machine.cpu.pc, VirtualAddress(LOOP_PC.0 + 24));
    assert_eq!(machine.cpu_stall.unwrap().pending, 1);
    assert_eq!(machine.state_digest(), reference.state_digest());
}

#[test]
fn native_cached_load_consumers_budget_both_store_and_branch_delays() {
    let mut machine = boot_loop();
    let words = [
        0x8d0b_0000u32, // lw t3, 0(t0)
        0xad0b_0004,    // sw t3, 4(t0)
        0x8d0c_0004,    // lw t4, 4(t0)
        0x1580_fffc,    // bne t4, zero, loop
        0x2529_ffff,    // addiu t1, t1, -1
        0,
        0,
        0,
    ];
    replace_loop_line(&mut machine, words);
    let edge = DelaySlot {
        branch_pc: VirtualAddress(LOOP_PC.0 + 12),
        resume_pc: LOOP_PC,
    };
    let mut native = NativeCpu::default();
    let start = machine.cpu.time.ticks();
    let mut reference = copy(&machine);
    // Five issues, two load interlocks and a store port wait per lap.
    // Six more clocks pay for the two loads and store with their delays.
    let at = GuestTime::from_ticks(start + 8 + 6);
    let request = RunRequest {
        event_at: Some(at),
        ..budget(30)
    };
    assert_eq!(
        machine.try_native_loop(&request, 0, edge, &mut native),
        Some(5)
    );
    assert_eq!(machine.cpu.time.ticks(), start + 8);
    assert_eq!(native.stats().reads, 2);
    assert_eq!(native.stats().writes, 1);
    assert_eq!(machine.run_native(request, &mut native).retired, 3);
    assert_eq!(reference.run(request).retired, 8);
    assert_eq!(machine.cpu.pc, edge.branch_pc);
    assert_eq!(machine.cpu.gpr[12], 0x7fff_fffb);
    assert_eq!(machine.state_digest(), reference.state_digest());
}

#[test]
fn native_cached_load_consumers_leave_only_the_annul_pending() {
    let mut machine = boot_loop();
    replace_loop_line(
        &mut machine,
        [
            0x2529_ffff, // addiu t1, t1, -1
            0x8d0b_0000, // lw t3, 0(t0)
            0x5160_fffd, // beql t3, zero, loop
            0x254a_0001, // addiu t2, t2, 1 (annulled)
            0,
            0,
            0,
            0,
        ],
    );
    let edge = DelaySlot {
        branch_pc: VirtualAddress(LOOP_PC.0 + 8),
        resume_pc: LOOP_PC,
    };
    let mut native = NativeCpu::default();
    let start = machine.cpu.time.ticks();
    let mut reference = copy(&machine);
    assert_eq!(
        machine.try_native_loop(&budget(10), 0, edge, &mut native),
        Some(3)
    );
    assert_eq!(native.stats().side_exits, 1);
    assert_eq!(native.stats().reads, 1);
    assert_eq!(machine.cpu.pc, VirtualAddress(LOOP_PC.0 + 16));
    assert_eq!(machine.cpu.time.ticks(), start + 4);
    assert_eq!(machine.cpu_stall.unwrap().pending, 1);
    assert_eq!(reference.run(budget(3)).retired, 3);
    assert_eq!(machine.state_digest(), reference.state_digest());
}

#[test]
fn native_loop_preserves_the_load_interlock_at_an_event_deadline() {
    let mut machine = boot_loop();
    let mut ir = copy(&machine);
    let mut native = NativeCpu::default();
    // Four iterations of six instructions plus a load delay, then LW.
    let at = GuestTime::from_ticks(machine.cpu.time.ticks() + 29);
    let request = RunRequest {
        event_at: Some(at),
        ..budget(100)
    };
    let expected = RunReport {
        exit: ExecutionExit::EventDue { at },
        retired: 25,
    };
    assert_eq!(ir.run_integer_ir(request).run, expected);
    assert_eq!(machine.run_native(request, &mut native), expected);
    assert!(native.stats().reads > 0);
    assert_eq!(machine.cpu.pc, VirtualAddress(LOOP_PC.0 + 4));
    assert_eq!(machine.cpu_stall.unwrap().pending, 1);
    assert_eq!(machine.state_digest(), ir.state_digest());
    assert_eq!(
        machine.run_native(budget(1), &mut native),
        ir.run_integer_ir(budget(1)).run
    );
    assert_eq!(machine.cpu.time.ticks(), at.ticks() + 2);
    assert_eq!(machine.state_digest(), ir.state_digest());
}

#[test]
fn stopped_compiler_respects_a_pending_slot_and_a_restored_instruction_change() {
    let mut machine = boot_loop();
    let start = machine.snapshot();
    let mut engine = NativeCpu::default();
    assert_eq!(machine.run_native(budget(42), &mut engine).retired, 42);
    let warm = engine.stats();
    assert!(warm.compilation_attempts > 0 && warm.retired > 0);
    engine.stop_compiling();
    machine.restore(&start);
    let mut reference = copy(&machine);
    let at = GuestTime::from_ticks(machine.observe_cpu().time.ticks() + 62);
    let request = RunRequest {
        event_at: Some(at),
        ..budget(200)
    };
    let event = RunReport {
        exit: ExecutionExit::EventDue { at },
        retired: 53, // eight seven-clock iterations, then five words and the LW wait
    };
    assert_eq!(machine.run_native(request, &mut engine), event);
    assert_eq!(reference.run(request), event);
    check_prefix(&machine, SLOT_PC, 28, 0x8000_0016);
    assert_eq!(machine.observe_cpu().delay_slot.unwrap().resume_pc, LOOP_PC);
    assert_eq!(machine.state_digest(), reference.state_digest());
    let pending = engine.stats();
    assert!(pending.retired > warm.retired);
    let finish = RunRequest {
        stop_at: Some(FINISH_PC),
        ..budget(200)
    };
    let mut restored = copy(&machine);
    assert_eq!(
        restored.run_native(finish, &mut engine),
        reference.run(finish)
    );
    check_finish(&restored, 0x8000_0040);
    assert_eq!(restored.state_digest(), reference.state_digest());
    let reused = engine.stats();
    assert!(reused.retired > pending.retired);

    machine.restore(&start);
    machine
        .record_test_write(PhysicalAddress(0x427), 11)
        .unwrap();
    machine
        .icache
        .as_mut()
        .unwrap()
        .hit_invalidate(LOOP_PC, PhysicalAddress(0x420));
    let mut reference = copy(&machine);
    assert_eq!(
        machine.run_native(finish, &mut engine),
        reference.run(finish)
    );
    // One update of +3 before the snapshot, then 23 updates of +11.
    check_finish(&machine, 0x8000_00f8);
    assert_eq!(machine.state_digest(), reference.state_digest());
    let end = engine.stats();
    assert!(end.changed_code > reused.changed_code);
    assert_eq!(end.retired, reused.retired);
    assert_eq!(end.compilation_attempts, warm.compilation_attempts);
    assert_eq!(end.compiled_bytes, warm.compiled_bytes);
}

#[test]
fn native_loop_stops_before_a_delay_slot_and_restores_without_generated_code() {
    let mut machine = boot_loop();
    let mut reference = copy(&machine);
    let mut ir = copy(&machine);
    let mut native = NativeCpu::default();
    // Eight seven-clock iterations, then five retirements and the
    // LW interlock. The pending slot has yet to subtract one from t1.
    let at = GuestTime::from_ticks(machine.observe_cpu().time.ticks() + 62);
    let interrupted = RunRequest {
        event_at: Some(at),
        ..budget(200)
    };
    let expected = RunReport {
        exit: ExecutionExit::EventDue { at },
        retired: 53,
    };
    assert_eq!(machine.run_native(interrupted, &mut native), expected);
    assert_eq!(reference.run(interrupted), expected);
    assert_eq!(ir.run_integer_ir(interrupted).run, expected);
    let stats = native.stats();
    assert!(stats.entries > 0, "{stats:?}");
    assert!(stats.retired > 0 && stats.retired < expected.retired);
    assert_eq!(stats.reads, stats.writes);
    assert!(stats.writes > 0);
    check_prefix(&machine, SLOT_PC, 28, 0x8000_0016);
    assert_eq!(machine.observe_cpu().time, at);
    assert_eq!(
        machine.observe_cpu().delay_slot,
        Some(DelaySlot {
            branch_pc: BRANCH_PC,
            resume_pc: LOOP_PC,
        })
    );
    assert_eq!(machine.observe_word(DATA), Some(0)); // still dirty in D-cache
    assert_eq!(machine.state_digest(), reference.state_digest());
    assert_eq!(machine.state_digest(), ir.state_digest());

    let mut restored = copy(&machine);
    let finish = RunRequest {
        stop_at: Some(FINISH_PC),
        ..budget(200)
    };
    let expected = RunReport {
        exit: ExecutionExit::ReachedPc,
        retired: 86, // pending slot, 14 further iterations, one writeback
    };
    assert_eq!(machine.run_native(finish, &mut native), expected);
    assert_eq!(restored.run(finish), expected);
    assert_eq!(ir.run_integer_ir(finish).run, expected);
    assert!(native.stats().retired > stats.retired);
    // The condition samples zero on the final branch, then its slot leaves
    // -1 in t1. Testing the condition after the slot would never exit.
    check_finish(&machine, 0x8000_0040);
    assert_eq!(machine.state_digest(), restored.state_digest());
    assert_eq!(machine.state_digest(), ir.state_digest());
}

#[test]
fn a_declined_loop_rechecks_the_mapping_and_changed_words() {
    let mut machine = boot_loop();
    machine.cpu.gpr[9] = 4;
    machine.cpu.gpr[11] = 0;
    let mut words = [0; 8];
    words[..3].copy_from_slice(&[
        0x216b_0005, // addi t3, t3, 5 (checked arithmetic)
        0x1520_fffe, // bne t1, zero, loop
        0x2529_ffff, // addiu t1, t1, -1
    ]);
    replace_loop_line(&mut machine, words);
    let mut engine = NativeCpu::default();
    let edge = DelaySlot {
        branch_pc: VirtualAddress(LOOP_PC.0 + 4),
        resume_pc: LOOP_PC,
    };
    let request = budget(15);
    let digest = machine.state_digest();
    for _ in 0..2 {
        assert_eq!(
            machine.try_native_loop(&request, 0, edge, &mut engine),
            None
        );
    }
    assert_eq!(engine.stats().unsupported_region, 2);
    assert_eq!(machine.state_digest(), digest);
    // Keep the I-cache untouched but make KSEG0 uncached.
    let saved = machine.cop0.as_ref().unwrap().config;
    machine.cop0.as_mut().unwrap().config = (saved & !7) | 2;
    assert_eq!(
        machine.try_native_loop(&request, 0, edge, &mut engine),
        None
    );
    assert_eq!(engine.stats().instruction_view, 1);
    assert_eq!(engine.stats().unsupported_region, 2);
    machine.cop0.as_mut().unwrap().config = saved;

    words[0] = 0x256b_0003; // addiu t3, t3, 3
    replace_loop_line(&mut machine, words);
    let mut reference = copy(&machine);
    assert_eq!(
        machine.try_native_loop(&request, 0, edge, &mut engine),
        Some(15)
    );
    assert_eq!(engine.stats().changed_code, 1);
    assert_eq!(machine.cpu.gpr[11], 15);
    assert_eq!(machine.cpu.gpr[9], u64::MAX);
    assert_eq!(reference.run_integer_ir(request).run.retired, 15);
    assert_eq!(machine.state_digest(), reference.state_digest());
}

#[test]
fn native_loops_survive_unsupported_cache_collisions_and_revalidate_code() {
    // Each three-word loop has a declined counterpart 32 words later.
    // A stride of 35 puts each pair in a distinct primary cache slot.
    const PAIRS: usize = 12;
    const STRIDE: usize = 35;
    let mut payload = [0; 8 + PAIRS * STRIDE];
    let compiled_loop = [
        0x256b_0003, // addiu t3, t3, 3
        0x1520_fffe, // bne t1, zero, loop
        0x2529_ffff, // addiu t1, t1, -1 (branch slot)
    ];
    let mut declined = compiled_loop;
    declined[0] = 0x216b_0005; // addi t3, t3, 5 (checked arithmetic falls back)
    let mut cases = Vec::new();
    for i in 0..PAIRS {
        let index = 8 + i * STRIDE;
        payload[index..index + 3].copy_from_slice(&compiled_loop);
        payload[index + 32..index + 35].copy_from_slice(&declined);
        let pc = LOOP_PC.0 + (4 * i * STRIDE) as u64;
        let count = i as u64 + 1;
        cases.push((VirtualAddress(pc), None, 15, count));
        cases.push((VirtualAddress(pc + 128), None, 25, count));
    }
    // With every spare full, promoting the second loop displaces a
    // declined plan. Reuse that spare before evicting the first loop.
    let second = LOOP_PC.0 + (4 * STRIDE) as u64;
    let third_collision = 8 + STRIDE + 64;
    payload[third_collision..third_collision + 3].copy_from_slice(&declined);
    let count = PAIRS as u64;
    cases.extend([
        (VirtualAddress(second), None, 15, count),
        (VirtualAddress(second + 256), None, 25, count),
        (LOOP_PC, None, 15, count),
        (VirtualAddress(LOOP_PC.0 + 128), None, 25, count),
        (LOOP_PC, Some(11), 55, count + 1),
    ]);
    let mut machine = boot_payload(&payload);
    let mut reference = copy(&machine);
    let mut native = NativeCpu::default();

    assert_eq!(native.displaced.len(), PAIRS);
    for (pc, replacement, word, compiled_regions) in cases {
        for state in [&mut machine, &mut reference] {
            if let Some(immediate) = replacement {
                state
                    .record_test_write(PhysicalAddress(0x423), immediate)
                    .unwrap();
                state
                    .icache
                    .as_mut()
                    .unwrap()
                    .hit_invalidate(LOOP_PC, PhysicalAddress(0x420));
            }
            state.cpu.pc = pc;
            state.cpu.gpr[9] = 4;
            state.cpu.gpr[11] = 0;
        }
        let finish = VirtualAddress(pc.0 + 12);
        let request = RunRequest {
            stop_at: Some(finish),
            ..budget(40)
        };
        let expected = RunReport {
            exit: ExecutionExit::ReachedPc,
            retired: 15, // five iterations, including the final untaken branch and slot
        };
        let before = native.stats();
        assert_eq!(machine.run_native(request, &mut native), expected);
        assert_eq!(reference.run(request), expected);
        check_prefix(&machine, finish, u64::MAX, word);
        assert_eq!(machine.state_digest(), reference.state_digest());
        let stats = native.stats();
        let compiled = word != 25;
        assert_eq!(stats.entries > before.entries, compiled, "{stats:?}");
        assert_eq!(stats.retired > before.retired, compiled, "{stats:?}");
        assert_eq!(
            stats.unsupported_region > before.unsupported_region,
            !compiled,
            "{stats:?}"
        );
        assert_eq!(stats.compiled_regions, compiled_regions, "{stats:?}");
    }
}

#[test]
fn native_loop_observes_instruction_replacement_only_after_cache_invalidation() {
    let mut machine = boot_loop();
    let mut reference = copy(&machine);
    let mut native = NativeCpu::default();
    assert_eq!(
        machine.run_native(budget(42), &mut native),
        reference.run(budget(42))
    );
    assert!(native.stats().entries > 0, "{:?}", native.stats());
    check_prefix(&machine, LOOP_PC, 31, 0x8000_0010);

    for state in [&mut machine, &mut reference] {
        // Modify ADDIU's immediate from 3 to 11 in backing RDRAM. Until the
        // instruction line is invalidated, the old opcode remains visible.
        state.record_test_write(PhysicalAddress(0x427), 11).unwrap();
        assert_eq!(
            state.observe_word(PhysicalAddress(0x424)),
            Some(0x256b_000b)
        );
    }
    assert_eq!(
        machine.run_native(budget(12), &mut native),
        reference.run(budget(12))
    );
    check_prefix(&machine, LOOP_PC, 27, 0x8000_0016);
    assert_eq!(machine.state_digest(), reference.state_digest());

    for state in [&mut machine, &mut reference] {
        state
            .icache
            .as_mut()
            .unwrap()
            .hit_invalidate(LOOP_PC, PhysicalAddress(0x420));
    }
    let native_before = native.stats().retired;
    let finish = RunRequest {
        stop_at: Some(FINISH_PC),
        ..budget(200)
    };
    assert_eq!(
        machine.run_native(finish, &mut native),
        RunReport {
            exit: ExecutionExit::ReachedPc,
            retired: 85,
        }
    );
    assert_eq!(reference.run(finish).exit, ExecutionExit::ReachedPc);
    assert!(native.stats().retired > native_before);
    assert!(native.stats().changed_code > 0);
    // Ten updates of +3 used the old instruction. The remaining fourteen
    // add +11, starting from 0x80000016.
    check_finish(&machine, 0x8000_00b0);
    assert_eq!(machine.state_digest(), reference.state_digest());
}

#[test]
fn native_loop_falls_back_before_an_overflow_in_a_replaced_instruction() {
    let mut machine = boot_loop();
    let warm = machine.snapshot();
    let mut native = NativeCpu::default();
    assert_eq!(machine.run_native(budget(42), &mut native).retired, 42);
    let native_before = native.stats().retired;
    assert!(native_before > 0, "{:?}", native.stats());

    machine.restore(&warm);
    // Replace ADDIU t3, t3, 3 with ADDI t3, t3, 3. The first iteration after
    // this update reaches 0x7ffffffe. The second must fault before its store.
    machine
        .record_test_write(PhysicalAddress(0x424), 0x21)
        .unwrap();
    machine
        .icache
        .as_mut()
        .unwrap()
        .hit_invalidate(LOOP_PC, PhysicalAddress(0x420));
    let mut reference = copy(&machine);
    let mut ir = copy(&machine);
    let expected = RunReport {
        exit: ExecutionExit::ArithmeticOverflowDelivered,
        retired: 7, // a complete iteration and one further load
    };
    assert_eq!(machine.run_native(budget(200), &mut native), expected);
    assert_eq!(reference.run(budget(200)), expected);
    assert_eq!(ir.run_integer_ir(budget(200)).run, expected);
    assert_eq!(native.stats().retired, native_before);
    assert!(native.stats().changed_code > 0);
    check_prefix(
        &machine,
        VirtualAddress(0xffff_ffff_8000_0180),
        43,
        0x7fff_fffe,
    );
    let cop0 = machine.cop0.as_ref().unwrap();
    assert_eq!(cop0.epc, VirtualAddress(LOOP_PC.0 + 4));
    assert_eq!((cop0.cause >> 2) & 0x1f, 12);
    assert_eq!(machine.state_digest(), reference.state_digest());
    assert_eq!(machine.state_digest(), ir.state_digest());
}

#[test]
fn native_loop_delivers_timer_interrupt_at_the_first_eligible_instruction_boundary() {
    // Replace the IPL3 Count setup with both the initial clock and a
    // divider restarted by a write at tick 1.
    for origin in [0, 3] {
        let mut machine = boot_loop();
        let now = machine.observe_cpu().time.ticks();
        // The first Count transition at or after the tenth iteration's
        // branch falls either before or after its delay slot. From the
        // warm head that branch costs 53 retirements and nine LW delays.
        let at = origin + (now + 62 - origin).next_multiple_of(2);
        let in_slot = at == now + 62;
        let cop0 = machine.cop0.as_mut().unwrap();
        cop0.status = 0x8001; // IE and IM7
        cop0.cause &= !0x8000;
        cop0.count_origin = origin;
        cop0.count_offset = 0;
        cop0.compare = ((at - origin) / 2) as u32;
        let mut reference = copy(&machine);
        let mut native = NativeCpu::default();
        let expected = RunReport {
            exit: ExecutionExit::InterruptDelivered,
            retired: if in_slot { 53 } else { 54 },
        };
        assert_eq!(machine.run_native(budget(200), &mut native), expected);
        assert_eq!(reference.run(budget(200)), expected);
        assert!(native.stats().retired > 0, "{:?}", native.stats());
        check_prefix(
            &machine,
            VirtualAddress(0xffff_ffff_8000_0180),
            if in_slot { 28 } else { 27 },
            0x8000_0016,
        );
        assert_eq!(machine.observe_cpu().time.ticks(), at);
        assert_eq!(machine.observe_cpu().delay_slot, None);
        let cop0 = machine.cop0.as_ref().unwrap();
        assert_eq!(cop0.epc, if in_slot { BRANCH_PC } else { LOOP_PC });
        assert_eq!(
            cop0.cause & 0x8000_807c,
            if in_slot { 0x8000_8000 } else { 0x8000 }
        );
        assert_eq!(machine.state_digest(), reference.state_digest());
    }
}

#[test]
fn native_loop_delivers_vi_interrupt_at_the_scheduled_line_boundary() {
    const ENTRY: VirtualAddress = VirtualAddress(0xffff_ffff_8000_1000);
    // The first line is due after 2,048 video clocks in the cartridge timing
    // model. At 48,681,818 Hz, that is tick 3,944 of the 93,750,000 Hz CPU.
    const FIRST_LINE: u64 = 3_944;
    let program: Vec<_> = [
        0x2442_0001, // addiu v0, v0, 1
        0x1440_fffe, // bne v0, zero, ENTRY
        0x2463_0002, // addiu v1, v1, 2 (delay slot)
    ]
    .into_iter()
    .flat_map(u32::to_be_bytes)
    .collect();
    let mut machine =
        Machine::load_kernel_test_program(PhysicalAddress(0x1000), ENTRY, &program).unwrap();
    machine.cop0.as_mut().unwrap().config |= 1; // Cached KSEG0.
    assert_eq!(machine.run(budget(3)).retired, 3); // Warm the instruction line.

    // The line arrives on the eighteenth delay slot, before the next loop head.
    machine.cpu.time = GuestTime::from_ticks(FIRST_LINE - 54);
    let mut vi = crate::vi::Vi::cartridge(false);
    vi.write(0, 2); // Enable VI.
    vi.write(3, 2); // Interrupt on line 1.
    vi.write(6, 525); // Progressive NTSC field.
    vi.write(8, 3093); // Line 1 lasts 3,093 video clocks.
    machine.vi = Some(vi);
    let mi = machine.mi.get_or_insert_with(Default::default);
    assert!(mi.write_word(PhysicalAddress(0x0430_000c), 0x0080)); // Unmask VI.
    machine.cop0.as_mut().unwrap().status = 0x0401; // IE and IM2.

    let mut ir = copy(&machine);
    let mut native = NativeCpu::default();
    let expected = RunReport {
        exit: ExecutionExit::InterruptDelivered,
        retired: 54,
    };
    assert_eq!(machine.run_native(budget(200), &mut native), expected);
    assert_eq!(ir.run_integer_ir(budget(200)).run, expected);
    assert!(native.stats().retired > 0, "{:?}", native.stats());
    let cpu = machine.observe_cpu();
    assert_eq!(cpu.time.ticks(), FIRST_LINE);
    assert_eq!(cpu.pc, VirtualAddress(0xffff_ffff_8000_0180));
    assert_eq!(cpu.delay_slot, None);
    assert_eq!(cpu.register(2), Some(19));
    assert_eq!(cpu.register(3), Some(38));
    let vi = machine.vi.as_ref().unwrap();
    assert_eq!(vi.read(4), 2);
    assert!(vi.interrupt_pending());
    let cop0 = machine.cop0.as_ref().unwrap();
    assert_eq!(cop0.epc, ENTRY);
    assert_eq!(
        cop0.cause(machine.rcp_interrupt_requested()) & 0x8000_047c,
        0x0400
    );
    assert_eq!(machine.state_digest(), ir.state_digest());
}

#[test]
fn native_idle_wait_in_an_outer_loop_resumes_the_live_slot_after_rsp_break() {
    const WAIT: VirtualAddress = VirtualAddress(0xffff_ffff_8000_1000);
    let outer = DelaySlot {
        branch_pc: VirtualAddress(WAIT.0 + 12),
        resume_pc: WAIT,
    };
    let program: Vec<_> = [
        0x5040_ffff, // beql v0, zero, WAIT
        0x8c62_fffc, // lw v0, -4(v1)
        0x2484_0001, // addiu a0, a0, 1
        0x5000_fffc, // beql zero, zero, WAIT
        0,
    ]
    .into_iter()
    .flat_map(u32::to_be_bytes)
    .collect();
    let mut seed =
        Machine::load_kernel_test_program(PhysicalAddress(0x1000), WAIT, &program).unwrap();
    seed.cop0.as_mut().unwrap().config |= 1; // Cached KSEG0.
    seed.cpu.gpr[3] = 0xffff_ffff_8000_2004;
    assert_eq!(seed.run_integer_ir(budget(2)).run.retired, 2); // Warm both caches.
    seed.cpu.time = GuestTime::from_ticks(30);
    seed.cpu_stall = Some(Default::default());

    for warm in [true, false] {
        let mut machine = copy(&seed);
        let mut engine = NativeCpu::default();
        if warm {
            // Check the outer loop at its real head. The first branch
            // immediately leaves generated code with no guest effect.
            machine.device_deadlines = machine.next_device_deadlines();
            assert_eq!(
                machine.try_native_loop(&budget(20), 0, outer, &mut engine),
                Some(0)
            );
            assert_eq!(engine.stats().compiled_regions, 1);
        }
        machine.cpu.pc = outer.branch_pc;
        let rsp = machine.rsp.get_or_insert_with(Default::default);
        rsp.enable_cpu_clock();
        assert!(rsp.write_local_word(PhysicalAddress(0x0400_1000), 0)); // NOP
        assert!(rsp.write_local_word(PhysicalAddress(0x0400_1004), 0x0d)); // BREAK
        assert!(rsp.write_reg(PhysicalAddress(0x0404_0010), 1)); // Clear halt.
        let mut ir = copy(&machine);

        // The outer branch and slot retire at 31 and 32. BREAK at 33
        // leaves the self-branch's load due. Nine branch/load pairs
        // consume 18 ticks plus eight interlocks, with the ninth owed.
        let expected = RunReport {
            exit: ExecutionExit::BudgetExhausted,
            retired: 20,
        };
        assert_eq!(ir.run_integer_ir(budget(20)).run, expected);
        assert_eq!(machine.run_native(budget(20), &mut engine), expected);
        assert_eq!(machine.cpu.time.ticks(), 58);
        assert_eq!(machine.cpu.pc, WAIT);
        assert_eq!(machine.cpu.delay_slot, None);
        assert_eq!(machine.cpu_stall.unwrap().pending, 1);
        assert_eq!(machine.cpu.gpr[4], 0);
        assert_eq!(machine.state_digest(), ir.state_digest());
    }
}

#[test]
fn scheduled_dp_completion_bounds_generated_work_during_an_rsp_lead() {
    let mut machine = boot_loop();
    let start = machine.cpu.time;
    assert!(machine.set_rdp_output(crate::RdpOutput::Host));
    let commands = [
        0u64, // NoOps
        0,
        0,
        0,
        0,
        0x2900_0000_0000_0000,
    ];
    assert!(machine.dp.as_mut().unwrap().write(
        4,
        48,
        start,
        |address, _| Some(commands[address as usize / 8].to_be_bytes()),
        crate::dp::Submitter::Rsp.into(),
        None
    ));
    machine.take_rdp_commands();
    machine.cop0.as_mut().unwrap().status = 0x0401;
    let mi = machine.mi.as_mut().unwrap();
    assert!(mi.write_word(PhysicalAddress(0x0430_000c), 0x0800));
    let rsp = machine.rsp.as_mut().unwrap();
    assert!(rsp.write_local_word(PhysicalAddress(0x0400_1000), 0x1000_ffff)); // b .
    assert!(rsp.write_local_word(PhysicalAddress(0x0400_1004), 0));
    assert!(rsp.write_reg(PhysicalAddress(0x0408_0000), 0));
    assert!(rsp.write_reg(PhysicalAddress(0x0404_0010), 0x008d));

    // Six commands at four ticks each and the SyncFull's 116-tick drain
    // permit exactly twenty six-instruction iterations with one load
    // interlock each. The 21st LW must not issue.
    let mut ir = copy(&machine);
    let mut engine = NativeCpu::default();
    let expected = RunReport {
        exit: ExecutionExit::InterruptDelivered,
        retired: 120,
    };
    assert_eq!(ir.run_integer_ir(budget(200)).run, expected);
    assert_eq!(machine.run_native(budget(200), &mut engine), expected);
    assert!(engine.stats().retired > 0);
    assert!(machine.rsp_lead.has_led());
    assert!(machine.dp.as_ref().unwrap().interrupt_pending());
    assert_eq!(machine.cpu.time.ticks(), start.ticks() + 140);
    assert_eq!(machine.cop0.as_ref().unwrap().epc, LOOP_PC);
    check_prefix(
        &machine,
        VirtualAddress(0xffff_ffff_8000_0180),
        5,
        0x8000_0037,
    );
    assert_eq!(machine.state_digest(), ir.state_digest());
}

#[test]
fn native_loop_preserves_sp_dma_beats_while_interrupts_are_masked() {
    let mut machine = boot_loop();
    machine.cop0.as_mut().unwrap().status &= !1; // IE
    // Start a 256-byte RDRAM -> DMEM transfer at a boundary where the RSP is
    // halted. The eleventh 8-byte beat publishes after 43 guest ticks under
    // the established Pinch64 SP DMA timing model.
    const SAMPLE: u32 = 0x1020_3040;
    const SP_SAMPLE: PhysicalAddress = PhysicalAddress(0x0400_0850);
    for (offset, byte) in SAMPLE.to_be_bytes().into_iter().enumerate() {
        machine
            .record_test_write(PhysicalAddress(0x3050 + offset as u32), byte)
            .unwrap();
    }
    let rsp = machine.rsp.as_mut().unwrap();
    assert!(rsp.cpu_clock_idle());
    assert!(rsp.write_local_word(SP_SAMPLE, 0xffff_ffff));
    assert!(rsp.write_reg(PhysicalAddress(0x0404_0000), 0x0800));
    assert!(rsp.write_reg(PhysicalAddress(0x0404_0004), 0x3000));
    assert!(rsp.write_reg(PhysicalAddress(0x0404_0008), 0x00ff));

    let now = machine.observe_cpu().time.ticks();
    let mut reference = copy(&machine);
    let mut native = NativeCpu::default();
    // Six iterations take 42 ticks including the six LW delays.
    assert_eq!(
        machine.run_native(budget(36), &mut native),
        reference.run(budget(36))
    );
    assert_eq!(machine.observe_cpu().time.ticks(), now + 42);
    let rsp = machine.rsp.as_ref().unwrap();
    assert!(rsp.dma_active());
    assert_eq!(rsp.read_local_word(SP_SAMPLE), Some(0xffff_ffff));
    assert_eq!(native.stats().entries, 0);

    assert_eq!(
        machine.run_native(budget(1), &mut native),
        reference.run(budget(1))
    );
    assert_eq!(
        machine.rsp.as_ref().unwrap().read_local_word(SP_SAMPLE),
        Some(SAMPLE)
    );
    assert_eq!(machine.state_digest(), reference.state_digest());
    assert_eq!(
        machine.run_native(budget(54), &mut native),
        reference.run(budget(54))
    );
    assert!(!machine.rsp.as_ref().unwrap().dma_active());
    assert!(native.stats().entries > 0);
    assert_eq!(machine.state_digest(), reference.state_digest());
}

#[test]
fn native_fallback_observes_the_lockstep_rsp_at_sp_xbus_and_current_accesses() {
    use crate::reference::rsp_lead_tests::{compare, compare_current_polls, compare_xbus};
    let mut native = NativeCpu::default();
    for observed in [0, 0x4_0010, 0x8_0000] {
        for delay in [1, 200] {
            compare(observed, delay, |m, request| {
                m.run_native(request, &mut native)
            });
        }
    }
    compare_xbus(|m, request| m.run_native(request, &mut native));
    compare_current_polls(|m, request| m.run_native(request, &mut native));
    // Blocks may run the polling loops between the device accesses,
    // which stepping still performs.
    assert!(native.stats().reference_retired > 0);
}

#[test]
fn native_loop_stops_for_rsp_break_in_a_cpu_delay_slot() {
    let mut machine = boot_loop();
    let start = machine.cpu.time.ticks().next_multiple_of(3);
    machine.cpu.time = GuestTime::from_ticks(start);
    machine.cop0.as_mut().unwrap().status = 0x0401; // IE and IM2
    let mi = machine.mi.as_mut().unwrap();
    assert!(mi.write_word(PhysicalAddress(0x0430_000c), 2)); // unmask SP
    let rsp = machine.rsp.as_mut().unwrap();
    for index in 0..17 {
        assert!(rsp.write_local_word(PhysicalAddress(0x0400_1000 + 4 * index), 0));
    }
    assert!(rsp.write_local_word(PhysicalAddress(0x0400_1044), 0x0d)); // BREAK
    assert!(rsp.write_reg(PhysicalAddress(0x0408_0000), 0));
    assert!(rsp.write_reg(PhysicalAddress(0x0404_0010), 0x10d)); // interrupt on BREAK

    // From phase zero the 18th RSP tick falls on CPU clock 27.
    // Three full iterations and the fourth through BNE take 23
    // retirements and four LW interlocks. Its slot has not run.
    let mut ir = copy(&machine);
    let mut engine = NativeCpu::default();
    let expected = RunReport {
        exit: ExecutionExit::InterruptDelivered,
        retired: 23,
    };
    assert_eq!(ir.run_integer_ir(budget(100)).run, expected);
    assert_eq!(machine.run_native(budget(100), &mut engine), expected);
    assert_eq!(machine.cpu.time.ticks(), start + 27);
    check_prefix(
        &machine,
        VirtualAddress(0xffff_ffff_8000_0180),
        38,
        0x8000_0007,
    );
    let cop0 = machine.cop0.as_ref().unwrap();
    assert_eq!(cop0.epc, BRANCH_PC);
    assert_eq!(
        cop0.cause(machine.rcp_interrupt_requested()) & 0x8000_047c,
        0x8000_0400
    );
    assert_eq!(machine.state_digest(), ir.state_digest());
    assert!(engine.stats().retired > 0);
}

#[test]
fn native_loop_preserves_cpu_clocked_rsp_progress_until_break() {
    const SAMPLE: PhysicalAddress = PhysicalAddress(0x0400_0850);
    const SP_PC: PhysicalAddress = PhysicalAddress(0x0408_0000);
    let mut machine = boot_loop();
    machine.cop0.as_mut().unwrap().status &= !1; // IE
    let rsp = machine.rsp.as_mut().unwrap();
    assert!(rsp.cpu_clock_idle());
    assert!(!rsp.dma_active());
    assert!(rsp.write_local_word(SAMPLE, 0xffff_ffff));
    let mut microcode = [0; 19];
    microcode[0] = 0x2401_1234; // addiu r1, zero, $1234
    microcode[17] = 0xac01_0850; // sw r1, $850(zero)
    microcode[18] = 0x0000_000d; // break
    for (index, word) in microcode.into_iter().enumerate() {
        assert!(rsp.write_local_word(PhysicalAddress(0x0400_1000 + 4 * index as u32), word));
    }
    assert!(rsp.write_reg(SP_PC, 0));
    assert!(rsp.write_reg(PhysicalAddress(0x0404_0010), 0x008d)); // clear halt/broke, mask IRQ
    assert!(!rsp.cpu_clock_idle());

    // A single request can run generated code on both sides of BREAK.
    let mut uninterrupted = copy(&machine);
    let mut lockstep = copy(&machine);
    let mut engine = NativeCpu::default();
    assert_eq!(
        uninterrupted.run_native(budget(47), &mut engine),
        lockstep.run_integer_ir(budget(47)).run
    );
    assert!(uninterrupted.rsp_lead.has_led());
    assert!(engine.stats().retired > 0);
    assert!(engine.stats().reference_retired > 0);
    assert_eq!(uninterrupted.state_digest(), lockstep.state_digest());

    let now = machine.observe_cpu().time.ticks();
    let mut reference = copy(&machine);
    let mut native = NativeCpu::default();
    // 20 retirements and four LW delays supply 16 RSP ticks. The next
    // three CPU ticks reach the eighteenth RSP instruction (the store).
    for (retirements, elapsed, expected_sample) in [(20, 24, 0xffff_ffff), (3, 27, 0x1234)] {
        let request = budget(retirements);
        assert_eq!(
            machine.run_native(request, &mut native),
            reference.run_integer_ir(request).run
        );
        assert_eq!(machine.observe_cpu().time.ticks(), now + elapsed);
        let rsp = machine.rsp.as_ref().unwrap();
        assert!(!rsp.cpu_clock_idle());
        assert_eq!(rsp.read_local_word(SAMPLE), Some(expected_sample));
        assert!(native.stats().retired > 0);
        assert_eq!(machine.state_digest(), reference.state_digest());
    }

    let before_break = native.stats().retired;
    let request = budget(24);
    assert_eq!(
        machine.run_native(request, &mut native),
        reference.run_integer_ir(request).run
    );
    let rsp = machine.rsp.as_mut().unwrap();
    assert!(rsp.cpu_clock_idle());
    assert_eq!(rsp.read_reg(SP_PC), Some(19 * 4));
    assert!(native.stats().retired > before_break);
    assert_eq!(machine.state_digest(), reference.state_digest());
}

const MAPPED_LOOP: VirtualAddress = VirtualAddress(0x0040_0420);
const MAPPED_DATA: VirtualAddress = VirtualAddress(0x0040_2000);
const MAPPED_ASID: u64 = 0x2a;

fn map_cached_page(
    machine: &mut Machine,
    index: u64,
    page: u64,
    pfn: u64,
    asid: u64,
    writable: bool,
) {
    let tlb = &mut machine.cop0.as_mut().unwrap().tlb;
    // Non-global 4 KiB pages, C=3, V=1, and optional Dirty.
    assert!(tlb.write_word(0, index));
    assert!(tlb.write_word(5, 0));
    assert!(tlb.write_word(10, page | asid));
    assert!(tlb.write_word(2, (pfn << 6) | 0x1a | (u64::from(writable) << 2)));
    assert!(tlb.write_word(3, 0)); // unused odd page
    assert!(tlb.execute(TlbOperation::WriteIndexed));
}

fn boot_mapped_loop() -> Machine {
    let mut machine = boot_loop();
    // Use the same cache indices and physical tags as the warm KSEG0
    // aliases, so any change in eligibility comes from the live TLB.
    map_cached_page(&mut machine, 0, 0x0040_0000, 0, MAPPED_ASID, false);
    map_cached_page(&mut machine, 1, MAPPED_DATA.0, 2, MAPPED_ASID, true);
    machine.cpu.pc = MAPPED_LOOP;
    machine.cpu.gpr[8] = MAPPED_DATA.0;
    machine
}

#[test]
fn native_mapped_caller_checks_both_pages_at_the_delay_slot() {
    const START: VirtualAddress = VirtualAddress(0x0040_0ff8);
    const SLOT: VirtualAddress = VirtualAddress(0x0040_1000);
    const ODD_PFN: u32 = 3;
    let mut machine = boot_loop();
    map_cached_page(&mut machine, 0, 0x0040_0000, 0, MAPPED_ASID, false);
    let tlb = &mut machine.cop0.as_mut().unwrap().tlb;
    assert!(tlb.write_word(3, u64::from((ODD_PFN << 6) | 0x1a)));
    assert!(tlb.execute(TlbOperation::WriteIndexed));

    let cache = machine.icache.as_mut().unwrap();
    let mut even_line = [0; 32];
    even_line[24..28].copy_from_slice(&0x256b_0003u32.to_be_bytes()); // addiu t3, t3, 3
    even_line[28..32].copy_from_slice(&0x1520_fffeu32.to_be_bytes()); // bne t1, zero, START
    cache.fill(START, PhysicalAddress(0x0ff8), even_line);
    let mut odd_line = [0; 32];
    odd_line[..4].copy_from_slice(&0x2529_ffffu32.to_be_bytes()); // addiu t1, t1, -1
    cache.fill(SLOT, PhysicalAddress(ODD_PFN << 12), odd_line);
    machine.cpu.pc = START;
    machine.cpu.gpr[9] = 4;
    machine.cpu.gpr[11] = 0;

    let warm = machine.snapshot();
    let mut reference = copy(&machine);
    let mut native = NativeCpu::default();
    let finish = VirtualAddress(SLOT.0 + 4);
    let request = RunRequest {
        stop_at: Some(finish),
        ..budget(40)
    };
    let expected = RunReport {
        exit: ExecutionExit::ReachedPc,
        retired: 15, // five iterations, including the final untaken branch and slot
    };
    assert_eq!(machine.run_native(request, &mut native), expected);
    assert_eq!(reference.run(request), expected);
    check_prefix(&machine, finish, u64::MAX, 15);
    assert_eq!(machine.state_digest(), reference.state_digest());
    let before = native.stats();
    assert!(before.retired > 0, "{before:?}");

    machine.restore(&warm);
    machine
        .icache
        .as_mut()
        .unwrap()
        .write_indexed_tag(SLOT, 1, true); // valid contiguous-page tag, stale for this mapping
    let before_miss = machine.state_digest();
    let edge = DelaySlot {
        branch_pc: VirtualAddress(SLOT.0 - 4),
        resume_pc: START,
    };
    assert_eq!(
        machine.try_native_loop(&request, 0, edge, &mut native),
        None
    );
    let after = native.stats();
    assert_eq!(after.instruction_view, before.instruction_view + 1);
    assert_eq!(after.entries, before.entries);
    assert_eq!(machine.state_digest(), before_miss);
}

#[test]
fn native_mapped_loop_reuses_code_across_non_global_asids() {
    const SECOND_ASID: u64 = 0x6d;
    const SECOND_DATA: PhysicalAddress = PhysicalAddress(0x3000);
    const SECOND_SEED: u32 = 0x1234_5678;
    let mut machine = boot_mapped_loop();
    map_cached_page(&mut machine, 2, 0x0040_0000, 0, SECOND_ASID, false);
    map_cached_page(&mut machine, 3, MAPPED_DATA.0, 3, SECOND_ASID, true);
    for (index, byte) in SECOND_SEED.to_be_bytes().into_iter().enumerate() {
        machine
            .record_test_write(PhysicalAddress(SECOND_DATA.0 + index as u32), byte)
            .unwrap();
    }
    assert!(
        machine
            .cop0
            .as_mut()
            .unwrap()
            .tlb
            .write_word(10, MAPPED_ASID)
    );
    let mut reference = copy(&machine);
    let mut native = NativeCpu::default();
    let finish = VirtualAddress(MAPPED_LOOP.0 + 28);
    let finish_request = RunRequest {
        stop_at: Some(finish),
        ..budget(200)
    };
    let expected = RunReport {
        exit: ExecutionExit::ReachedPc,
        retired: 139, // 23 remaining iterations, then cache writeback
    };
    assert_eq!(machine.run_native(finish_request, &mut native), expected);
    assert_eq!(reference.run(finish_request), expected);
    let first = native.stats();
    assert!(first.entries > 0 && first.retired > 0, "{first:?}");
    assert_eq!(first.compiled_regions, 1);
    check_prefix(&machine, finish, u64::MAX, 0x8000_0040);
    assert_eq!(machine.observe_word(DATA), Some(0x8000_0040));
    assert_eq!(machine.observe_word(SECOND_DATA), Some(SECOND_SEED));
    assert_eq!(machine.state_digest(), reference.state_digest());

    for state in [&mut machine, &mut reference] {
        assert!(state.cop0.as_mut().unwrap().tlb.write_word(10, SECOND_ASID));
        state.cpu.pc = MAPPED_LOOP;
        state.cpu.gpr[9] = 47;
    }
    let prefix_request = budget(42);
    let expected = RunReport {
        exit: ExecutionExit::BudgetExhausted,
        retired: 42,
    };
    assert_eq!(machine.run_native(prefix_request, &mut native), expected);
    assert_eq!(reference.run(prefix_request), expected);
    let second = native.stats();
    assert!(
        second.entries > first.entries && second.retired > first.retired,
        "{second:?}"
    );
    assert_eq!(second.compiled_regions, first.compiled_regions);
    assert_eq!(second.changed_code, first.changed_code);
    check_prefix(&machine, MAPPED_LOOP, 33, 0x1234_568d); // seven updates of +3
    assert_eq!(machine.observe_word(DATA), Some(0x8000_0040));
    assert_eq!(machine.observe_word(SECOND_DATA), Some(SECOND_SEED));
    assert_eq!(machine.state_digest(), reference.state_digest());

    let mut restored = copy(&machine);
    drop(native);
    let expected = RunReport {
        exit: ExecutionExit::ReachedPc,
        retired: 103, // 17 remaining iterations, then cache writeback
    };
    assert_eq!(restored.run(finish_request), expected);
    assert_eq!(reference.run(finish_request), expected);
    check_prefix(&restored, finish, u64::MAX, 0x1234_56c0);
    assert_eq!(restored.observe_word(DATA), Some(0x8000_0040));
    assert_eq!(restored.observe_word(SECOND_DATA), Some(0x1234_56c0));
    assert_eq!(restored.state_digest(), reference.state_digest());
}

#[test]
fn native_mapped_loop_refuses_a_store_after_tlb_dirty_is_cleared() {
    let mut machine = boot_mapped_loop();
    let mut reference = copy(&machine);
    let mut ir = copy(&machine);
    let mut native = NativeCpu::default();
    let request = budget(42);
    let expected = RunReport {
        exit: ExecutionExit::BudgetExhausted,
        retired: 42,
    };
    assert_eq!(machine.run_native(request, &mut native), expected);
    assert_eq!(reference.run(request), expected);
    assert_eq!(ir.run_integer_ir(request).run, expected);
    let before = native.stats();
    assert!(before.entries > 0, "{before:?}");
    assert!(before.reads > 0 && before.writes > 0);
    check_prefix(&machine, MAPPED_LOOP, 31, 0x8000_0010);
    assert_eq!(machine.state_digest(), reference.state_digest());
    assert_eq!(machine.state_digest(), ir.state_digest());

    let branch = VirtualAddress(MAPPED_LOOP.0 + 16);
    for state in [&mut machine, &mut reference, &mut ir] {
        // At the branch, the body's store has incremented the dirty cached
        // word to 0x80000013. The next request can see a new back edge before
        // reentering that same (now read-only) body.
        assert_eq!(
            state.run(RunRequest {
                stop_at: Some(branch),
                ..budget(4)
            }),
            RunReport {
                exit: ExecutionExit::ReachedPc,
                retired: 4
            }
        );
        check_prefix(state, branch, 30, 0x8000_0013);
        map_cached_page(state, 1, MAPPED_DATA.0, 2, MAPPED_ASID, false);
    }

    let request = budget(200);
    let expected = RunReport {
        exit: ExecutionExit::TlbFaultDelivered {
            address: MAPPED_DATA,
            access: Access::Store,
            fault: TlbFault::Modification,
        },
        retired: 4, // BNE, its slot, LW, ADDIU, then SW faults
    };
    assert_eq!(machine.run_native(request, &mut native), expected);
    assert_eq!(reference.run(request), expected);
    assert_eq!(ir.run_integer_ir(request).run, expected);
    assert_eq!(native.stats().entries, before.entries);
    assert!(native.stats().data_guard > before.data_guard);
    check_prefix(
        &machine,
        VirtualAddress(0xffff_ffff_8000_0180),
        29,
        0x8000_0016,
    );
    let cop0 = machine.cop0.as_ref().unwrap();
    assert_eq!(cop0.epc, VirtualAddress(MAPPED_LOOP.0 + 8));
    assert_eq!(cop0.bad_vaddr, MAPPED_DATA);
    assert_eq!(cop0.cause & 0x8000_007c, 1 << 2);
    let line = machine
        .dcache
        .as_mut()
        .unwrap()
        .hit_mut(MAPPED_DATA, DATA)
        .unwrap();
    assert_eq!(line.read::<4>(DATA), 0x8000_0013u32.to_be_bytes());
    assert_eq!(machine.observe_word(DATA), Some(0));
    assert_eq!(machine.state_digest(), reference.state_digest());
    assert_eq!(machine.state_digest(), ir.state_digest());
}

#[test]
fn native_mapped_loop_observes_remapped_code_at_the_same_pc() {
    let mut machine = boot_mapped_loop();
    let mut reference = copy(&machine);
    let mut native = NativeCpu::default();
    assert_eq!(
        machine.run_native(budget(42), &mut native),
        reference.run(budget(42))
    );
    let before = native.stats();
    assert!(before.entries > 0, "{before:?}");
    check_prefix(&machine, MAPPED_LOOP, 31, 0x8000_0010);

    for state in [&mut machine, &mut reference] {
        let mut remapped: [u8; 32] = state
            .observe_bytes(PhysicalAddress(0x420), 32)
            .unwrap()
            .try_into()
            .unwrap();
        remapped[7] = 11; // ADDIU t3, t3, 11
        for (offset, byte) in remapped.into_iter().enumerate() {
            state
                .record_test_write(PhysicalAddress(0x1420 + offset as u32), byte)
                .unwrap();
        }
        map_cached_page(state, 0, 0x0040_0000, 1, MAPPED_ASID, false);
    }

    let finish = VirtualAddress(MAPPED_LOOP.0 + 28);
    let request = RunRequest {
        stop_at: Some(finish),
        ..budget(200)
    };
    let expected = RunReport {
        exit: ExecutionExit::ReachedPc,
        retired: 97, // the sixteen remaining iterations and cache writeback
    };
    assert_eq!(machine.run_native(request, &mut native), expected);
    assert_eq!(reference.run(request), expected);
    assert!(native.stats().changed_code > before.changed_code);
    assert!(native.stats().retired > before.retired);
    // Eight updates used +3. Sixteen updates on the new page add 176.
    check_prefix(&machine, finish, u64::MAX, 0x8000_00c0);
    assert_eq!(machine.observe_cpu().delay_slot, None);
    assert_eq!(machine.observe_word(DATA), Some(0x8000_00c0));
    assert_eq!(machine.state_digest(), reference.state_digest());
}

#[test]
fn generated_timer_callback_restores_inside_a_partially_completed_iteration() {
    const ENTRY: VirtualAddress = VirtualAddress(0xffff_ffff_a000_1000);
    const HANDLER: VirtualAddress = VirtualAddress(0xffff_ffff_8000_0180);
    const RECEIVE: VirtualAddress = VirtualAddress(ENTRY.0 + 13 * 4);
    const CALLBACK: VirtualAddress = VirtualAddress(0xffff_ffff_8000_2000);
    const MAILBOX: PhysicalAddress = PhysicalAddress(0x3000);
    const RESULT: PhysicalAddress = PhysicalAddress(MAILBOX.0 + 4);
    let main = [
        0x4008_8000, // mfc0 t0, Config
        0x3908_0001, // xori t0, t0, 1 (K0=2 to K0=3)
        0x4088_8000, // mtc0 t0, Config
        0,
        0,
        0x3c10_a000, // lui s0, $a000
        0x3610_3000, // ori s0, s0, $3000 (uncached mailbox)
        0x3c19_8000, // lui t9, $8000
        0x3739_2000, // ori t9, t9, $2000 (cached callback)
        0x3408_0020, // ori t0, zero, 32
        0x4088_5800, // mtc0 t0, Compare
        0x3408_8001, // ori t0, zero, $8001 (IP7 mask and IE)
        0x4088_6000, // mtc0 t0, Status
        0x8e04_0000, // receive: lw a0, 0(s0)
        0x1080_fffe, // beq a0, zero, receive
        0,           // nop
        0xae00_0000, // sw zero, 0(s0) (consume message)
        0x0320_f809, // jalr t9
        0,           // nop
        0xae02_0004, // sw v0, 4(s0) (publish result)
        0,
    ];
    let handler = [
        0x341a_0009, // ori k0, zero, 9
        0xae1a_0000, // sw k0, 0(s0) (deliver message)
        0x4080_5800, // mtc0 zero, Compare (acknowledge)
        0x4200_0018, // eret
    ];
    let callback = [
        0x340a_0008, // ori t2, zero, 8
        0x3402_0000, // ori v0, zero, 0
        0x0044_1021, // sum: addu v0, v0, a0
        0x254a_ffff, // addiu t2, t2, -1
        0x1540_fffd, // bne t2, zero, sum
        0,           // nop
        0x03e0_0008, // jr ra
        0,           // nop
    ];
    let mut image = vec![0; 0x2020];
    for (address, words) in [
        (0x180, handler.as_slice()),
        (0x1000, main.as_slice()),
        (0x2000, callback.as_slice()),
    ] {
        for (bytes, word) in image[address..]
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(words)
        {
            *bytes = u32::to_be_bytes(*word);
        }
    }

    let mut generated =
        Machine::load_kernel_test_program(PhysicalAddress(0), ENTRY, &image).unwrap();
    let stop_at = |pc| RunRequest {
        stop_at: Some(pc),
        ..budget(128)
    };
    assert_eq!(
        generated.run(stop_at(RECEIVE)).exit,
        ExecutionExit::ReachedPc
    );
    assert_eq!(generated.observe_word(MAILBOX), Some(0));
    assert_eq!(
        generated.run(budget(128)).exit,
        ExecutionExit::InterruptDelivered
    );
    // The direct clock advances Count once per two retirements.
    assert_eq!(generated.observe_cpu().time.ticks(), 64);
    assert_eq!(generated.observe_cpu().pc, HANDLER);
    assert_eq!(
        generated.run(stop_at(VirtualAddress(HANDLER.0 + 12))).exit,
        ExecutionExit::ReachedPc
    );
    assert_eq!(generated.observe_word(MAILBOX), Some(9));
    assert_eq!(
        generated.run(stop_at(RECEIVE)),
        RunReport {
            exit: ExecutionExit::ReachedPc,
            retired: 1
        }
    );
    assert_eq!(
        generated.run(stop_at(CALLBACK)).exit,
        ExecutionExit::ReachedPc
    );
    assert_eq!(generated.observe_word(MAILBOX), Some(0));
    assert_eq!(generated.observe_cpu().register(4), Some(9));

    let mut reference = copy(&generated);
    let mut native = NativeCpu::default();
    // Two setup instructions, three complete four-instruction iterations,
    // then the fourth addition. Pausing here must not replay that addition.
    let prefix = RunReport {
        exit: ExecutionExit::BudgetExhausted,
        retired: 15,
    };
    assert_eq!(generated.run_native(budget(15), &mut native), prefix);
    assert!(native.stats().retired > 0);
    assert_eq!(reference.run(budget(15)), prefix);
    assert_eq!(generated.state_digest(), reference.state_digest());
    let cpu = generated.observe_cpu();
    assert_eq!(cpu.pc, VirtualAddress(CALLBACK.0 + 12));
    assert_eq!(cpu.register(2), Some(36)); // Four additions of nine.
    assert_eq!(cpu.register(10), Some(5)); // Three decrements.
    assert_eq!(generated.observe_word(RESULT), Some(0));

    drop(native);
    let mut resumed = copy(&generated);
    let finish = stop_at(VirtualAddress(ENTRY.0 + 20 * 4));
    let suffix = RunReport {
        exit: ExecutionExit::ReachedPc,
        retired: 22, // Three remaining instructions, four loops, JR/slot and one store.
    };
    assert_eq!(resumed.run(finish), suffix);
    assert_eq!(reference.run(finish), suffix);
    assert_eq!(resumed.state_digest(), reference.state_digest());
    assert_eq!(resumed.observe_word(RESULT), Some(72));
}

fn deferred_draw(program: &[u32]) -> Machine {
    use crate::RdpOutput;
    const START: VirtualAddress = VirtualAddress(0xffff_ffff_8000_1000);
    const COLOR: usize = 0x10_0000;
    let commands = [
        0x3f10_000fu32,
        COLOR as u32, // 16-bit color, width 16
        0x3e00_0000,
        0x20_0000, // depth
        0x2d00_0000,
        4 << 2, // scissor
        0x3605_0028,
        0, // fill rectangle
    ];
    let mut rom = vec![0; 0x1004];
    rom[..4].copy_from_slice(&[0x80, 0x37, 0x12, 0x40]);
    let mut machine = Machine::load_cartridge_test_program(
        CartridgeImage::from_bytes(rom).unwrap(),
        VirtualAddress(0xffff_ffff_b000_1000),
    )
    .unwrap();
    machine.cpu.pc = START;
    machine.cop0.as_mut().unwrap().config |= 1;
    machine.cpu.gpr[8] = 0xffff_ffff_a410_0000;
    machine.cpu.gpr[10] = 0x2000;
    machine.cpu.gpr[11] = 0x2000 + 4 * commands.len() as u64;
    machine.cpu.gpr[14] = 6;
    for (address, words) in [(0x1000, program), (0x2000, commands.as_slice())] {
        for (bytes, word) in machine.ram[address..]
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(words)
        {
            *bytes = word.to_be_bytes();
        }
    }
    assert!(machine.set_rdp_output(RdpOutput::Host));
    machine.set_rdp_deferral(true);
    machine
}

#[test]
fn deferred_draw_allows_resident_updates_but_stops_before_backing_access() {
    use crate::RdpWrite;

    const COLOR: usize = 0x10_0000;
    let program = [
        0x8d89_0000, // lw t1, 0(t4) before the draw
        0xad0a_0000, // sw t2, DPC_START(t0)
        0xad0b_0004, // sw t3, DPC_END(t0)
        0x8d89_0000, // loop: lw t1, 0(t4)
        0x2529_0001, // addiu t1, t1, 1
        0xad89_0000, // sw t1, 0(t4)
        0x25ce_ffff, // addiu t6, t6, -1
        0x15c0_fffb, // bnez t6, loop
        0,
        0x8daf_0000, // lw t7, 0(t5) via the uncached alias
        0x8d90_0000, // lw s0, 0(t4) via the dirty line
    ];
    for warm in [false, true] {
        let make = || {
            let mut words = program;
            if !warm {
                words[0] = 0;
            }
            let mut machine = deferred_draw(&words);
            machine.cpu.gpr[12] = 0xffff_ffff_8010_0000;
            machine.cpu.gpr[13] = 0xffff_ffff_a010_0000;
            machine
        };
        let mut machine = make();
        let mut reference = make();
        let mut native = NativeCpu::default();
        let expected = RunReport {
            exit: ExecutionExit::RdpOutputPending,
            retired: if warm { 39 } else { 3 },
        };
        assert_eq!(reference.run_integer_ir(budget(50)).run, expected);
        assert_eq!(machine.run_native(budget(50), &mut native), expected);
        assert_eq!(machine.state_digest(), reference.state_digest());
        assert_eq!(machine.ram[COLOR..COLOR + 4], [0; 4]);
        assert_eq!(native.stats().writes > 0, warm);
        for m in [&mut machine, &mut reference] {
            m.complete_rdp(&[RdpWrite {
                address: COLOR as u32,
                bytes: &[0, 0, 0, 10],
            }])
            .unwrap();
        }
        let rest = budget(41 - expected.retired);
        assert_eq!(
            machine.run_native(rest, &mut native),
            reference.run_integer_ir(rest).run
        );
        assert_eq!(machine.cpu.gpr[15], 10);
        assert_eq!(machine.cpu.gpr[16], if warm { 6 } else { 16 });
        assert_eq!(machine.state_digest(), reference.state_digest());
    }
}

#[test]
fn a_repeat_that_wraps_into_deferred_output_waits_for_it() {
    // The accessed line is outside the draw. Its 64-byte repeat wraps to
    // the start of the 2 KiB row, where the draw writes.
    const COLOR: usize = 0x10_0000;
    for access in [
        0xadaf_0000u32, // sw t7, 0(t5), uncached
        0xb1af_0000,    // sdl t7, 0(t5)
        0xbd99_0000,    // cache Hit_Writeback_D, 0(t4)
        0xbd81_0000,    // cache Index_Writeback_Invalidate_D, 0(t4)
        0x8d90_2000,    // lw s0, $2000(t4) evicts the line
    ] {
        let make = || {
            let mut machine = deferred_draw(&[
                0xad8f_0000, // sw t7, 0(t4) dirties the line
                0xad8f_0008, // sw t7, 8(t4)
                0xad0a_0000, // sw t2, DPC_START(t0)
                0xad0b_0004, // sw t3, DPC_END(t0)
                0xae32_0000, // sw s2, MI_MODE arms Repeat
                access,
            ]);
            machine.cpu.gpr[12] = 0xffff_ffff_8010_07f0;
            machine.cpu.gpr[13] = 0xffff_ffff_a010_07f0;
            machine.cpu.gpr[15] = 0x89ab_cdef_89ab_cdef;
            machine.cpu.gpr[17] = 0xffff_ffff_a430_0000;
            machine.cpu.gpr[18] = 0x13f; // set Repeat with count 63
            machine
        };
        let mut guest = make();
        let mut control = make();
        let mut native = NativeCpu::default();
        let stop = RunReport {
            exit: ExecutionExit::RdpOutputPending,
            retired: 5,
        };
        assert_eq!(guest.run_native(budget(6), &mut native), stop);
        assert_eq!(control.run_integer_ir(budget(6)).run, stop);
        assert_eq!(guest.state_digest(), control.state_digest());
        assert_eq!(guest.ram[COLOR..COLOR + 4], [0; 4], "{access:08x}");
        for m in [&mut guest, &mut control] {
            m.complete_rdp(&[crate::RdpWrite {
                address: COLOR as u32,
                bytes: &[1; 4],
            }])
            .unwrap();
        }
        assert_eq!(guest.run_native(budget(1), &mut native).retired, 1);
        assert_eq!(control.run_integer_ir(budget(1)).run.retired, 1);
        assert_eq!(guest.state_digest(), control.state_digest());
        // The repeat lands after the draw, not under it.
        assert_eq!(guest.ram[COLOR..COLOR + 4], [0x89, 0xab, 0xcd, 0xef]);
    }
}

#[test]
fn posted_store_follows_the_live_chip_selection() {
    let mut guest = boot_payload_at(
        &[
            0,
            0,           // warm the instruction line and pay its wait
            0xad09_0000, // sw t1, 0(t0) to the new address
            0xad49_0004, // sw t1, 4(t2) to the old one
        ],
        VirtualAddress(LOOP_PC.0 - 32),
    );
    assert_eq!(guest.run(budget(2)).retired, 2);
    assert_eq!(guest.cpu_stall.unwrap().pending, 0);
    relocate_first_chip(&mut guest);
    guest.cpu.gpr[8] = STREAM_BASE + 0x40_0000;
    guest.cpu.gpr[9] = STREAM_VALUE;
    guest.cpu.gpr[10] = STREAM_BASE;
    assert!(guest.rdram_map().unanswered(STREAM_DATA, 4));
    let mut control = copy(&guest);
    let run = guest.run_resident::<true>(&budget(2), 0).unwrap();
    assert_eq!(run.retired, 1);
    assert_eq!(&guest.ram[0x2ff0..0x2ff4], &[0, 0, 0x45, 0x67]);
    assert_eq!(control.run_integer_ir(budget(1)).run.retired, 1);
    assert_eq!(guest.state_digest(), control.state_digest());
}

#[test]
fn count_refill_waits_for_a_draw_into_the_jump_target() {
    let make = || {
        let mut m = deferred_draw(&[
            0xad0a_0000, // sw t2, DPC_START(t0)
            0xad0b_0004, // sw t3, DPC_END(t0)
            0x0804_0000, // j 0x8010_0000 (color page)
            0x4009_4800, // mfc0 t1, Count
        ]);
        m.cpu_stall = Some(Default::default());
        m.cpu.gpr[9] = 0xaaaa;
        m
    };
    let mut guest = make();
    let mut control = make();
    let mut native = NativeCpu::default();
    let stop = RunReport {
        exit: ExecutionExit::RdpOutputPending,
        retired: 3,
    };
    assert_eq!(guest.run_native(budget(5), &mut native), stop);
    assert_eq!(control.run_integer_ir(budget(5)).run, stop);
    assert_eq!(guest.state_digest(), control.state_digest());
    let target = VirtualAddress(0xffff_ffff_8010_0000);
    assert_eq!(guest.cpu.delay_slot.unwrap().resume_pc, target);
    assert_eq!(guest.cached_kernel_instruction(target), None);
    assert_eq!(guest.cpu.gpr[9], 0xaaaa);
    assert_eq!(guest.cpu_stall.unwrap().pending, 0);
    let start = guest.cpu.time.ticks();
    for m in [&mut guest, &mut control] {
        m.complete_rdp(&[crate::RdpWrite {
            address: 0x10_0000,
            bytes: &0x240c_1234u32.to_be_bytes(), // addiu t4, zero, 0x1234
        }])
        .unwrap();
    }
    let resumed = guest.run_native(budget(2), &mut native);
    assert_eq!(resumed, control.run_integer_ir(budget(2)).run);
    assert_eq!(resumed.retired, 2);
    assert_eq!(guest.cpu.gpr[9], (start + 44) / 2);
    assert_eq!(guest.cpu.gpr[12], 0x1234);
    assert_eq!(guest.cpu.time.ticks(), start + 46);
    assert_eq!(guest.state_digest(), control.state_digest());
}

#[test]
fn posted_store_waits_for_deferred_color_output_in_native_fallback() {
    use crate::RdpWrite;

    let make = || {
        let mut m = deferred_draw(&[
            0xad0a_0000, // sw t2, DPC_START(t0)
            0xad0b_0004, // sw t3, DPC_END(t0)
            0,
            0xa5ac_0002, // sh t4, 2(t5) in the color page
        ]);
        m.cpu_stall = Some(Default::default());
        m.cpu.gpr[12] = 0x1234;
        m.cpu.gpr[13] = 0xffff_ffff_a010_0000;
        m
    };
    let color = PhysicalAddress(0x10_0000);
    let mut guest = make();
    let mut control = make();
    let mut native = NativeCpu::default();
    assert_eq!(
        guest.run_native(budget(2), &mut native),
        control.run_integer_ir(budget(2)).run
    );
    assert!(guest.rdp_output_deferred());
    // Keep the NOP and SH together. Starting a fresh request on SH
    // would force an ordinary tick to establish device deadlines.
    let stop = RunReport {
        exit: ExecutionExit::RdpOutputPending,
        retired: 1,
    };
    assert_eq!(guest.run_native(budget(2), &mut native), stop);
    assert_eq!(control.run_integer_ir(budget(2)).run, stop);
    assert_eq!(guest.observe_word(color), Some(0));
    assert!(guest.store_buffer.idle(guest.cpu.time.ticks()));
    assert_eq!(guest.state_digest(), control.state_digest());
    for machine in [&mut guest, &mut control] {
        machine
            .complete_rdp(&[RdpWrite {
                address: color.0,
                bytes: &[0x56, 0x78, 0x9a, 0xbc],
            }])
            .unwrap();
    }
    assert_eq!(
        guest.run_native(budget(1), &mut native),
        control.run_integer_ir(budget(1)).run
    );
    assert_eq!(guest.observe_word(color), Some(0x5678_1234));
    assert_eq!(
        guest.store_buffer.remaining(guest.cpu.time.ticks()),
        [0, 0, 0, 31]
    );
    assert_eq!(guest.state_digest(), control.state_digest());
}

#[test]
fn native_fill_waits_for_deferred_rdp_output_before_writing_the_color_page() {
    use crate::RdpWrite;

    const START: VirtualAddress = VirtualAddress(0xffff_ffff_8000_1000);
    const FILL: VirtualAddress = VirtualAddress(START.0 + 8);
    const COLOR: usize = 0x10_0000;
    const VALUE: u64 = 0x1122_3344_5566_7788;
    let program = [
        0xad0a_0000u32, // sw t2, DPC_START(t0)
        0xad0b_0004,    // sw t3, DPC_END(t0)
        0xfdac_0000,    // fill: sd t4, 0(t5)
        0x25ce_ffff,    // addiu t6, t6, -1
        0x15c0_fffd,    // bnez t6, fill
        0x25ad_0008,    // addiu t5, t5, 8
        0,
    ];
    let mut machine = deferred_draw(&program);
    machine.cpu.gpr[12] = VALUE;
    machine.cpu.gpr[13] = 0xffff_ffff_a00f_fff8;
    let run = RunRequest {
        stop_at: Some(VirtualAddress(FILL.0 + 16)),
        ..budget(100)
    };
    let mut native = NativeCpu::default();

    // The ordinary first store is outside the draw's page. The next store
    // reaches the protected page at a native loop entry.
    assert_eq!(
        machine.run_native(run, &mut native),
        RunReport {
            exit: ExecutionExit::RdpOutputPending,
            retired: 6
        }
    );
    assert_eq!(machine.observe_cpu().pc, FILL);
    assert_eq!(machine.observe_cpu().register(14), Some(5));
    assert_eq!(
        machine.observe_cpu().register(13),
        Some(0xffff_ffff_a010_0000)
    );
    assert_eq!(machine.ram[COLOR - 8..COLOR], VALUE.to_be_bytes());
    assert_eq!(machine.ram[COLOR..COLOR + 8], [0; 8]);
    assert_eq!(native.stats().entries, 0);

    machine
        .complete_rdp(&[RdpWrite {
            address: COLOR as u32,
            bytes: &[0xaa; 8],
        }])
        .unwrap();
    assert_eq!(machine.ram[COLOR..COLOR + 8], [0xaa; 8]);
    assert_eq!(
        machine.run_native(run, &mut native),
        RunReport {
            exit: ExecutionExit::ReachedPc,
            retired: 20
        }
    );
    assert!(native.stats().doubleword_writes > 0, "{:?}", native.stats());
    assert_eq!(
        machine.ram[COLOR - 8..COLOR + 40],
        VALUE.to_be_bytes().repeat(6)
    );
}

/// While RDP output is deferred, a block's D-cache fill proceeds when its
/// line and victim lie outside the deferred commands' footprint, as
/// stepping's does, and stops for the output only on a line the draw
/// writes.
#[test]
fn native_fills_outside_deferred_rdp_output_proceed() {
    const LOOP: VirtualAddress = VirtualAddress(0xffff_ffff_8000_100c);
    const DATA: u64 = 0xffff_ffff_8004_0000;
    const COLOR: u64 = 0xffff_ffff_8010_0000;
    let program = [
        0xad0a_0000u32, // sw t2, DPC_START(t0)
        0xad0b_0004,    // sw t3, DPC_END(t0)
        0,
        0x8daf_0000, // loop: lw t7, 0(t5)
        0x4019_6000, // mfc0 t9, Status (loop regions refuse it)
        0x01f0_8021, // addu s0, t7, s0
        0x25ce_ffff, // addiu t6, t6, -1
        0x15c0_fffb, // bnez t6, loop
        0x25ad_0010, // addiu t5, t5, 16
        0,
    ];
    // A copy would not keep the host's deferral, so build each engine.
    // Deferral needs timed execution. Each pass loads from the next
    // line, so every load misses.
    let make_with = |program: &[u32]| {
        let mut machine = deferred_draw(program);
        machine.dp.as_mut().unwrap().outlast(1 << 40);
        machine.cpu_stall = Some(Default::default());
        machine.cpu.gpr[13] = DATA;
        machine.cpu.gpr[14] = 12_000;
        for (i, byte) in machine.ram[0x4_0000..0x7_0000].iter_mut().enumerate() {
            *byte = i as u8;
        }
        machine
    };
    let make = || make_with(&program);
    let (mut native, mut reference, mut stepped) = (make(), make(), make());
    let mut engine = NativeCpu::default();
    let to_end = RunRequest {
        stop_at: Some(VirtualAddress(LOOP.0 + 24)),
        ..budget(100_000)
    };
    let report = native.run_native(to_end, &mut engine);
    assert_eq!(report.exit, ExecutionExit::ReachedPc);
    assert!(native.rdp_output_deferred());
    assert!(engine.stats().data_fills > 1_000, "{:?}", engine.stats());
    // Each load's fill and at least the loop's first line delay the draw,
    // alike in every engine.
    let owed = |machine: &Machine| machine.dp.as_ref().unwrap().owed();
    let fills = 12_000 * crate::dp::contention::DATA_FILL;
    let lines = crate::dp::contention::INSTRUCTION_FILL..=100;
    assert!(
        lines.contains(&(owed(&native) - fills)),
        "{}",
        owed(&native)
    );
    assert_eq!(reference.run(to_end), report);
    assert_eq!(stepped.run_integer_ir(to_end).run, report);
    for other in [&reference, &stepped] {
        assert_eq!(other.observe_cpu(), native.observe_cpu());
        assert_eq!(other.state_digest(), native.state_digest());
        assert_eq!(owed(other), owed(&native));
    }

    // The same loop run up to the draw's color page stops for the output
    // at its first load there in every engine, after native fills below.
    let before = engine.stats().data_fills;
    for machine in [&mut native, &mut reference, &mut stepped] {
        machine.cpu.pc = LOOP;
        machine.cpu.gpr[13] = COLOR - 0x100;
        machine.cpu.gpr[14] = 100;
    }
    let report = native.run_native(to_end, &mut engine);
    assert_eq!(report.exit, ExecutionExit::RdpOutputPending);
    assert_eq!(native.cpu.gpr[13], COLOR);
    assert!(engine.stats().data_fills > before);
    assert_eq!(reference.run(to_end), report);
    assert_eq!(stepped.run_integer_ir(to_end).run, report);
    for other in [&reference, &stepped] {
        assert_eq!(other.observe_cpu(), native.observe_cpu());
        assert_eq!(other.state_digest(), native.state_digest());
    }

    // Without the Status read or a stop, the reference runs the loop in
    // its resident path, which fills the same lines.
    let mut resident_program = program;
    resident_program[4] = 0;
    let resident_fills = || crate::reference::resident::DATA_FILLS.with(std::cell::Cell::get);
    let (mut reference, mut stepped) = (make_with(&resident_program), make_with(&resident_program));
    let before = resident_fills();
    let passes = budget(3 + 6 * 12_000);
    let report = reference.run(passes);
    assert_eq!(report.exit, ExecutionExit::BudgetExhausted);
    assert_eq!(reference.cpu.pc, VirtualAddress(LOOP.0 + 24));
    assert!(reference.rdp_output_deferred());
    assert!(
        resident_fills() - before > 1_000,
        "{}",
        resident_fills() - before
    );
    assert_eq!(stepped.run_integer_ir(passes).run, report);
    assert_eq!(stepped.observe_cpu(), reference.observe_cpu());
    assert_eq!(stepped.state_digest(), reference.state_digest());
    assert!(owed(&reference) > fills);
    assert_eq!(owed(&stepped), owed(&reference));
}

/// Work that ends between two cache fills owes the first alone, whichever
/// engine runs them and wherever the host cuts the run.
#[test]
fn fills_near_the_end_of_the_work_count_alike_in_every_engine() {
    let mut program = Vec::new();
    for line in 0..3 {
        // ALU words, then a load that misses, across instruction lines.
        program.extend([0x25ce_ffff; 6]); // addiu t6, t6, -1
        program.push(0x8daf_0000 | (16 * line)); // lw t7, 16 * line(t5)
        program.extend([0x25ce_ffff; 5]);
    }
    let words = program.len() as u64;
    let mut cold = deferred_draw(&program);
    cold.cpu_stall = Some(Default::default());
    cold.cpu.gpr[13] = 0xffff_ffff_8004_0000;
    let start = cold.cpu.time.ticks();
    let cold = cold.snapshot();
    let ending = |end: u64| {
        let mut machine = Machine::new(VirtualAddress(0));
        machine.restore(&cold);
        machine.dp.as_mut().unwrap().outlast(end);
        machine
    };
    let result = |m: &Machine| (m.dp.as_ref().unwrap().owed(), m.cpu.time.ticks());
    let mut native = NativeCpu::default();
    let mut stepped = ending(start);
    stepped.run_integer_ir(budget(words));
    let mut seen = std::collections::BTreeSet::new();
    for end in (start + 1..stepped.cpu.time.ticks() + 40).step_by(3) {
        let (mut stepped, mut whole, mut compiled) = (ending(end), ending(end), ending(end));
        stepped.run_integer_ir(budget(words));
        whole.run(budget(words));
        compiled.run_native(budget(words), &mut native);
        assert_eq!(result(&whole), result(&stepped), "work ends at {end}");
        assert_eq!(result(&compiled), result(&stepped), "work ends at {end}");
        seen.insert(stepped.dp.as_ref().unwrap().owed());
        let (mut stepped, mut cut) = (ending(end), ending(end));
        for _ in 0..words / 4 {
            stepped.run_integer_ir(budget(4));
            cut.run(budget(4));
            assert_eq!(result(&cut), result(&stepped), "work ends at {end}");
        }
    }
    // Five instruction lines, the first always beside the work, and three
    // data lines end up in the debt one after another.
    assert_eq!(seen.len(), 5 + 3, "{seen:?}");
    // Beside the work each fill also takes 5 ticks longer. A load's own time
    // depends on its RCP clock phase, by a tick at most.
    let ticks = |end| {
        let mut machine = ending(end);
        machine.run(budget(words));
        machine.cpu.time.ticks()
    };
    let longer = ticks(1 << 40) - ticks(start);
    assert!((37..=43).contains(&longer), "{longer}");

    // The same where a plain triangle, which loses less, begins and ends.
    let last = stepped.cpu.time.ticks() + 40;
    let middle = (start + last) / 2;
    let mut seen = std::collections::BTreeSet::new();
    for edge in (start + 1..last).step_by(3) {
        for run in [start..edge, edge..last, edge..middle.max(edge + 1)] {
            let make = || {
                let mut machine = ending(1 << 40);
                machine.dp.as_mut().unwrap().draw_plain(run.clone());
                machine
            };
            let (mut stepped, mut whole, mut compiled) = (make(), make(), make());
            stepped.run_integer_ir(budget(words));
            whole.run(budget(words));
            compiled.run_native(budget(words), &mut native);
            assert_eq!(result(&whole), result(&stepped), "plain in {run:?}");
            assert_eq!(result(&compiled), result(&stepped), "plain in {run:?}");
            seen.insert(stepped.dp.as_ref().unwrap().owed());
        }
    }
    // From every fill beside the triangle to none.
    assert!(seen.len() > 5 + 3, "{seen:?}");
}

/// A store that waits for the output returns its line, so its fill delays
/// the draw only once the store runs.
#[test]
fn a_refused_store_takes_its_instruction_fill_back_from_the_rdp() {
    use crate::RdpWrite;

    let mut program = [0u32; 9];
    program[0] = 0xad0a_0000; // sw t2, DPC_START(t0)
    program[1] = 0xad0b_0004; // sw t3, DPC_END(t0)
    program[8] = 0xadac_0000; // sw t4, 0(t5), first in its line
    let make = || {
        let mut machine = deferred_draw(&program);
        machine.dp.as_mut().unwrap().outlast(1 << 40);
        machine.cpu_stall = Some(Default::default());
        machine.cpu.gpr[13] = 0xffff_ffff_a010_0000;
        machine
    };
    let owed = |machine: &Machine| machine.dp.as_ref().unwrap().owed();
    let mut native = NativeCpu::default();
    type Run<'a> = Box<dyn FnMut(&mut Machine, u64) -> RunReport + 'a>;
    let mut runs: [Run<'_>; 3] = [
        Box::new(|machine, words| machine.run(budget(words))),
        Box::new(|machine, words| machine.run_integer_ir(budget(words)).run),
        Box::new(|machine, words| machine.run_native(budget(words), &mut native)),
    ];
    for run in &mut runs {
        let mut machine = make();
        assert_eq!(run(&mut machine, 8).exit, ExecutionExit::BudgetExhausted);
        let before = owed(&machine);
        for _ in 0..2 {
            assert_eq!(run(&mut machine, 1).exit, ExecutionExit::RdpOutputPending);
            assert_eq!(owed(&machine), before);
        }
        machine
            .complete_rdp(&[RdpWrite {
                address: 0x10_0000,
                bytes: &[0xaa; 4],
            }])
            .unwrap();
        assert_eq!(run(&mut machine, 1).exit, ExecutionExit::BudgetExhausted);
        let fill = crate::dp::contention::INSTRUCTION_FILL;
        assert_eq!(owed(&machine), before + fill);
    }
}

/// A fill whose dirty victim is a line the deferred draw writes stops for
/// the output in every engine, even in a block that is already hot.
#[test]
fn native_fill_stops_for_deferred_output_on_a_dirty_victim() {
    const LOOP: VirtualAddress = VirtualAddress(0xffff_ffff_8000_1014);
    // Index 0, like the color line at 0x10_0000.
    const VICTIM_INDEX: u64 = 0xffff_ffff_8004_2000;
    for status in [true, false] {
        let mut program = [
            0x8d89_0000u32, // lw t1, 0(t4)
            0xad8c_0000,    // sw t4, 0(t4): dirty the color line
            0xad0a_0000,    // sw t2, DPC_START(t0)
            0xad0b_0004,    // sw t3, DPC_END(t0)
            0,
            0x8daf_0000, // loop: lw t7, 0(t5)
            0x4019_6000, // mfc0 t9, Status (loop regions refuse it)
            0x01f0_8021, // addu s0, t7, s0
            0x25ce_ffff, // addiu t6, t6, -1
            0x15c0_fffb, // bnez t6, loop
            0x25ad_0010, // addiu t5, t5, 16
            0,
        ];
        // Without the Status read and stops, the reference runs the loop
        // in its resident path instead of a native block.
        if !status {
            program[6] = 0;
        }
        let make = || {
            let mut machine = deferred_draw(&program);
            machine.cpu_stall = Some(Default::default());
            machine.cpu.gpr[12] = 0xffff_ffff_8010_0000;
            machine
        };
        let (mut fast, mut stepped) = (make(), make());
        let mut engine = NativeCpu::default();
        let run = |fast: &mut Machine, stepped: &mut Machine, engine: &mut NativeCpu, request| {
            let report = if status {
                fast.run_native(request, engine)
            } else {
                fast.run(request)
            };
            assert_eq!(stepped.run_integer_ir(request).run, report);
            assert_eq!(stepped.observe_cpu(), fast.observe_cpu());
            assert_eq!(stepped.state_digest(), fast.state_digest());
            report
        };
        // Warm the loop before the draw, so that a block is hot.
        for machine in [&mut fast, &mut stepped] {
            machine.cpu.pc = LOOP;
            machine.cpu.gpr[13] = 0xffff_ffff_8006_0000;
            machine.cpu.gpr[14] = 6_000;
        }
        let warm = if status {
            RunRequest {
                stop_at: Some(VirtualAddress(LOOP.0 + 24)),
                ..budget(100_000)
            }
        } else {
            budget(6 * 6_000)
        };
        let fills = (
            engine.stats().data_fills,
            crate::reference::resident::DATA_FILLS.with(std::cell::Cell::get),
        );
        run(&mut fast, &mut stepped, &mut engine, warm);
        assert_eq!(fast.cpu.pc, VirtualAddress(LOOP.0 + 24));
        // Dirty the color line, start the draw, then walk up to a line that
        // evicts it.
        for machine in [&mut fast, &mut stepped] {
            machine.cpu.pc = VirtualAddress(0xffff_ffff_8000_1000);
            machine.cpu.gpr[13] = VICTIM_INDEX - 0x100;
            machine.cpu.gpr[14] = 100;
        }
        let rest = if status {
            RunRequest {
                stop_at: Some(VirtualAddress(LOOP.0 + 24)),
                ..budget(1_000)
            }
        } else {
            budget(5 + 6 * 100)
        };
        let before = (
            engine.stats().data_fills,
            crate::reference::resident::DATA_FILLS.with(std::cell::Cell::get),
        );
        assert!(before.0 > fills.0 || before.1 > fills.1);
        let report = run(&mut fast, &mut stepped, &mut engine, rest);
        assert_eq!(report.exit, ExecutionExit::RdpOutputPending);
        assert_eq!(fast.cpu.gpr[13], VICTIM_INDEX);
        // Lines below it filled on the fast path while output was deferred.
        let after = if status {
            engine.stats().data_fills - before.0
        } else {
            crate::reference::resident::DATA_FILLS.with(std::cell::Cell::get) - before.1
        };
        assert!(after >= 10, "{after}");
        assert_eq!(fast.ram[0x10_0000..0x10_0004], [0; 4]);
    }
}
