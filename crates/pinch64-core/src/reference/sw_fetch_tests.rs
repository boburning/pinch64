// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;
use crate::{CartridgeImage, Snapshot};

const ENTRY: VirtualAddress = VirtualAddress(0xffff_ffff_8000_0400);
const UNCACHED_ENTRY: u64 = 0xffff_ffff_a000_0400;
const OLD: u32 = 0x3409_1111; // ori t1, zero, 0x1111
const PATCH: u32 = 0x3409_2222; // ori t1, zero, 0x2222
const SW: u32 = 0xac62_0000; // sw v0, 0(v1)

fn pc(word: usize) -> VirtualAddress {
    VirtualAddress(ENTRY.0 + 4 * word as u64)
}

fn physical(word: usize) -> PhysicalAddress {
    pc(word).direct_physical(true).unwrap()
}

fn request(stop: usize, budget: u64) -> RunRequest {
    RunRequest {
        stop_at: Some(pc(stop)),
        instruction_budget: budget,
        event_at: None,
    }
}

fn reached(retired: u64) -> RunReport {
    RunReport {
        exit: ExecutionExit::ReachedPc,
        retired,
    }
}

fn cartridge(program: &[u32], patch_at: usize) -> Machine {
    // The IPL3 configures installed RDRAM before the cached payload runs.
    let mut rom = include_bytes!("../../tests/fixtures/libdragon-ipl3-compat.z64").to_vec();
    rom[0x10..0x14].copy_from_slice(&256u32.to_be_bytes());
    let end = rom.len() + 256;
    rom.extend(program.iter().copied().flat_map(u32::to_be_bytes));
    rom.resize(end, 0);
    let mut machine =
        Machine::start_cartridge_ipl3(CartridgeImage::from_bytes(rom).unwrap()).unwrap();
    assert_eq!(
        machine.run(request(0, 2_000_000)).exit,
        ExecutionExit::ReachedPc
    );

    let source = physical(0);
    let line = machine.observe_bytes(source, LINE_BYTES).unwrap();
    let line = line.try_into().unwrap();
    machine.icache.as_mut().unwrap().fill(ENTRY, source, line);
    assert_eq!(machine.cached_kernel_instruction(pc(patch_at)), None);
    machine.cpu.gpr[2] = u64::from(PATCH);
    machine.cpu.gpr[3] = UNCACHED_ENTRY + 4 * patch_at as u64;
    machine.cpu.gpr[9] = 0;
    machine
}

#[test]
fn cartridge_uncached_sw_intersects_the_sequential_fetch_window() {
    // nemu64-test 9a8b9f7, icache.rs, ModifyWithinBasicBlockUncachedWrite
    // and ModifyWithinBasicBlockUncachedWriteCycle.
    for (store, cached, result) in [(5, PATCH, 0x2222), (6, OLD, 0x1111), (7, OLD, 0x1111)] {
        let mut program = [0; 9];
        program[store] = SW;
        program[8] = OLD;
        let mut machine = cartridge(&program, 8);
        assert_eq!(
            machine.run(request(store + 1, 8)),
            reached((store + 1) as u64)
        );
        assert_eq!(machine.observe_word(physical(8)), Some(PATCH));
        // The same fill moves to the writer on overlap. A subsequent
        // hit must not charge it again.
        let overlap = cached == OLD;
        assert_eq!(
            machine.cached_kernel_instruction(pc(8)),
            overlap.then_some(OLD)
        );
        assert_eq!(
            machine.cpu_stall.unwrap().pending,
            if overlap { 48 } else { 0 }
        );
        assert_eq!(machine.run(request(9, 3)), reached((8 - store) as u64));
        assert_eq!(
            machine.cpu.register(9),
            Some(result),
            "store at word {store}"
        );
        assert_eq!(machine.cached_kernel_instruction(pc(8)), Some(cached));
        assert_eq!(
            machine.cpu_stall.unwrap().pending,
            if overlap { 0 } else { 48 }
        );
    }
}

#[test]
fn cartridge_uncached_sw_in_a_delay_slot_intersects_the_taken_fetch() {
    // nemu64-test 9a8b9f7, icache.rs, ModifyTargetOfBranchFromDelaySlot
    // and ModifyTargetOfBranchFromDelaySlotCycle.
    for (patch_at, cached, result) in [(8, OLD, 0x1111), (16, PATCH, 0x2222)] {
        let mut program = [0; 17];
        program[2] = 0x1000_0005; // beq zero, zero, word 8
        program[3] = SW;
        program[patch_at] = OLD;
        let mut machine = cartridge(&program, patch_at);
        assert_eq!(machine.run(request(8, 4)), reached(4));
        assert_eq!(machine.observe_word(physical(patch_at)), Some(PATCH));
        assert_eq!(
            machine.cached_kernel_instruction(pc(patch_at)),
            (patch_at == 8).then_some(OLD)
        );
        assert_eq!(
            machine.run(request(patch_at + 1, 9)),
            reached((patch_at - 7) as u64)
        );
        assert_eq!(
            machine.cpu.register(9),
            Some(result),
            "patch at word {patch_at}"
        );
        assert_eq!(
            machine.cached_kernel_instruction(pc(patch_at)),
            Some(cached)
        );
    }
}

#[test]
fn cartridge_posted_uncached_sw_preserves_fetched_bytes_across_restore() {
    // nemu64-test 9a8b9f7, icache.rs, ModifyWithinBasicBlockMultipleSW.
    let mut program = [0; 16];
    let patches: [u32; 8] = std::array::from_fn(|i| 0x3529_0000 | (1 << i)); // ori t1, t1, bit
    for (i, word) in program[..8].iter_mut().enumerate() {
        *word = 0xac70_0000 | ((i as u32) << 16) | (4 * i as u32); // sw s0+i, 4*i(v1)
    }
    let mut machine = cartridge(&program, 8);
    for (reg, word) in machine.cpu.gpr[16..24].iter_mut().zip(patches) {
        *reg = u64::from(word);
    }
    assert_eq!(machine.run(request(8, 8)), reached(8));
    assert_eq!(machine.cpu.register(9), Some(0));
    for (i, word) in patches.into_iter().enumerate() {
        assert_eq!(machine.observe_word(physical(8 + i)), Some(word));
        assert_eq!(
            machine.cached_kernel_instruction(pc(8 + i)),
            Some(if i < 6 { word } else { 0 }),
            "cached word {i}"
        );
    }

    let pending = machine.state_digest();
    let checkpoint = Snapshot::from_bytes(&machine.snapshot_bytes(), &machine).unwrap();
    assert_eq!(machine.state_digest(), pending);
    let finish = request(16, 8);
    assert_eq!(machine.run(finish), reached(8));
    assert_eq!(machine.cpu.register(9), Some(0x3f));
    let uninterrupted = machine.state_digest();

    machine.restore_owned(checkpoint);
    assert_eq!(machine.state_digest(), pending);
    let ir = machine.run_integer_ir(finish);
    assert_eq!(ir.run, reached(8));
    assert_eq!(ir.ir_retired, 8);
    assert_eq!(machine.cpu.register(9), Some(0x3f));
    assert_eq!(machine.state_digest(), uninterrupted);
}

#[test]
fn cartridge_dirty_writeback_only_overlaps_the_immediate_fetch() {
    // Hit Write Back D and a cached SW replacing the dirty line at +8 KiB.
    for writeback in [0xbc79_0000, SW | 8192] {
        for (at, result) in [(6, 0x2222), (7, 0x1111)] {
            let mut program = [0; 9];
            program[2] = SW;
            program[at] = writeback;
            program[8] = OLD;
            let mut machine = cartridge(&program, 8);
            machine.cpu.gpr[3] = pc(8).0;
            assert_eq!(machine.run(request(at, 8)), reached(at as u64));
            assert_eq!(machine.observe_word(physical(8)), Some(OLD));
            assert_eq!(machine.run(request(9, 3)), reached((9 - at) as u64));
            assert_eq!(machine.observe_word(physical(8)), Some(PATCH));
            assert_eq!(
                machine.cpu.register(9),
                Some(result),
                "{writeback:08x} at {at}"
            );
        }
    }
}

#[test]
fn cartridge_sw_slot_does_not_fill_the_discarded_fallthrough() {
    let mut program = [0; 17];
    program[6] = 0x1000_0009; // beq zero, zero, word 16
    program[7] = SW;
    program[8] = OLD;
    let mut machine = cartridge(&program, 8);
    assert_eq!(machine.run(request(16, 8)), reached(8));
    assert_eq!(machine.observe_word(physical(8)), Some(PATCH));
    assert_eq!(machine.cached_kernel_instruction(pc(8)), None);
}
