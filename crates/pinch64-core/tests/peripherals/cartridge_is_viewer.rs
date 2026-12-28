// SPDX-License-Identifier: GPL-3.0-or-later

//! IS-Viewer 64 text port behind the cartridge PI.
//!
//! The protocol follows libdragon's and nemu64-test's guest writers: word
//! stores fill the buffer at 0x13FF0020 and a word store to 0x13FF0014
//! sends the low halfword as the byte count. The pinned ares comparator
//! models the board as 64 KiB of PI RAM whose 0x16 halfword triggers output.

use pinch64_core::{
    Access, CartridgeImage, ExecutionExit, IsViewerAttachError, Machine, PhysicalAddress,
    RunRequest, VirtualAddress,
};

const ENTRY: VirtualAddress = VirtualAddress(0xffff_ffff_b000_1000);

/// A cartridge whose entry jumps to the program written at RDRAM 0.
fn machine_running_from_ram(program: &[u32]) -> Machine {
    let mut rom = vec![0; 0x1000];
    rom[..4].copy_from_slice(&0x8037_1240u32.to_be_bytes());
    // lui t0, $a000; jr t0; nop
    rom.extend(
        [0x3c08_a000u32, 0x0100_0008, 0]
            .into_iter()
            .flat_map(u32::to_be_bytes),
    );
    let cartridge = CartridgeImage::from_bytes(rom).unwrap();
    let mut machine = Machine::load_cartridge_test_program(cartridge, ENTRY).unwrap();
    for (index, byte) in program
        .iter()
        .copied()
        .flat_map(u32::to_be_bytes)
        .enumerate()
    {
        machine
            .record_test_write(PhysicalAddress(index as u32), byte)
            .unwrap();
    }
    machine
}

fn run(machine: &mut Machine, budget: u64) -> ExecutionExit {
    machine
        .run(RunRequest {
            stop_at: None,
            instruction_budget: budget,
            event_at: None,
        })
        .exit
}

const SEND_HI: [u32; 11] = [
    0x3c08_b3ff, // lui t0, $b3ff
    0x3c09_6869, // lui t1, "hi"
    0x3529_0a21, // ori t1, t1, "\n!"
    0xad09_0020, // sw t1, $20(t0)
    0x8d0a_0020, // lw t2, $20(t0): returns the PI write latch
    0x8d0b_0020, // lw t3, $20(t0): reads the board RAM
    0x240c_0003, // addiu t4, zero, 3
    0xad0c_0014, // sw t4, $14(t0): send three bytes
    0x8d0d_0014, // lw t5, $14(t0): returns the PI write latch
    0x8d0e_0014, // lw t6, $14(t0): the count halfword is not stored
    0,
];

#[test]
fn guest_text_reaches_the_host_and_the_buffer_reads_back() {
    let mut machine = machine_running_from_ram(&SEND_HI);
    machine.attach_is_viewer().unwrap();
    assert_eq!(run(&mut machine, 3 + 10), ExecutionExit::BudgetExhausted);
    let cpu = machine.observe_cpu();
    assert_eq!(cpu.register(10), Some(0x6869_0a21));
    assert_eq!(cpu.register(11), Some(0x6869_0a21));
    assert_eq!(cpu.register(13), Some(3));
    assert_eq!(cpu.register(14), Some(0));
    let output = machine.take_is_viewer_output();
    assert_eq!(output.bytes, b"hi\n");
    assert_eq!(output.dropped, 0);
    assert!(machine.take_is_viewer_output().bytes.is_empty());
}

#[test]
fn a_send_pending_at_a_snapshot_completes_once_per_execution() {
    let mut machine = machine_running_from_ram(&SEND_HI);
    machine.attach_is_viewer().unwrap();
    // Stop right after the count store, while the PI write is still pending.
    assert_eq!(run(&mut machine, 3 + 8), ExecutionExit::BudgetExhausted);
    assert!(machine.take_is_viewer_output().bytes.is_empty());
    let snapshot = machine.snapshot();
    let digest = machine.state_digest();

    assert_eq!(run(&mut machine, 2), ExecutionExit::BudgetExhausted);
    assert_eq!(machine.take_is_viewer_output().bytes, b"hi\n");
    let finished = machine.state_digest();

    machine.restore(&snapshot);
    assert_eq!(machine.state_digest(), digest);
    assert_eq!(run(&mut machine, 2), ExecutionExit::BudgetExhausted);
    assert_eq!(machine.take_is_viewer_output().bytes, b"hi\n");
    assert_eq!(machine.state_digest(), finished);
}

#[test]
fn without_the_board_the_window_reads_as_unpopulated_open_bus() {
    // A retail cartridge has no board behind 0x13FF0000: the store only
    // latches a ROM write and the window reads like the rest of Domain 1.
    let mut machine = machine_running_from_ram(&SEND_HI);
    assert_eq!(run(&mut machine, 3 + 10), ExecutionExit::BudgetExhausted);
    let cpu = machine.observe_cpu();
    // Each first load returns the pending write latch; the next repeats
    // the halfword address, like other unpopulated Domain 1 space (PR #410).
    assert_eq!(cpu.register(10), Some(0x6869_0a21));
    assert_eq!(cpu.register(11), Some(0x0020_0020));
    assert_eq!(cpu.register(13), Some(3));
    assert_eq!(cpu.register(14), Some(0x0014_0014));
    assert!(machine.take_is_viewer_output().bytes.is_empty());
}

#[test]
fn the_board_is_a_cold_launch_choice_outside_the_rom() {
    let mut machine = machine_running_from_ram(&SEND_HI);
    run(&mut machine, 1);
    assert_eq!(
        machine.attach_is_viewer(),
        Err(IsViewerAttachError::NotCold)
    );

    let mut rom = vec![0; 0x03ff_0004];
    rom[..4].copy_from_slice(&0x8037_1240u32.to_be_bytes());
    rom[0x1000..0x1004].copy_from_slice(&0x1000_ffffu32.to_be_bytes()); // b .
    let cartridge = CartridgeImage::from_bytes(rom).unwrap();
    let mut machine = Machine::load_cartridge_test_program(cartridge, ENTRY).unwrap();
    assert_eq!(
        machine.attach_is_viewer(),
        Err(IsViewerAttachError::OverlapsRom)
    );

    let mut machine = Machine::new(VirtualAddress(0xffff_ffff_a000_0000));
    assert_eq!(
        machine.attach_is_viewer(),
        Err(IsViewerAttachError::NoCartridge)
    );
}

#[test]
fn restore_leaves_the_text_stream_alone_so_a_replay_sends_again() {
    let mut machine = machine_running_from_ram(&SEND_HI);
    let detached = machine.snapshot();
    machine.attach_is_viewer().unwrap();
    assert_eq!(run(&mut machine, 3 + 8), ExecutionExit::BudgetExhausted);
    let pending = machine.snapshot();

    assert_eq!(run(&mut machine, 2), ExecutionExit::BudgetExhausted);
    machine.restore(&pending);
    assert_eq!(run(&mut machine, 2), ExecutionExit::BudgetExhausted);
    assert_eq!(machine.take_is_viewer_output().bytes, b"hi\nhi\n");

    // A snapshot from before the attach has no board and no stream.
    machine.restore(&pending);
    assert_eq!(run(&mut machine, 2), ExecutionExit::BudgetExhausted);
    machine.restore(&detached);
    assert!(machine.take_is_viewer_output().bytes.is_empty());
    assert_eq!(run(&mut machine, 3 + 10), ExecutionExit::BudgetExhausted);
    assert_eq!(machine.observe_cpu().register(11), Some(0x0020_0020));
    assert!(machine.take_is_viewer_output().bytes.is_empty());
}

/// Reads 8 bytes from the window at 0x13FF0020 into RDRAM 0x800 by PI DMA.
const DMA_FROM_WINDOW: [u32; 9] = [
    0x3c08_a460, // lui t0, $a460 (PI)
    0x3409_0800, // ori t1, zero, $800
    0xad09_0000, // sw t1, PI_DRAM_ADDR(t0)
    0x3c09_13ff, // lui t1, $13ff
    0x3529_0020, // ori t1, t1, $20
    0xad09_0004, // sw t1, PI_CART_ADDR(t0)
    0x3409_0007, // ori t1, zero, 7
    0xad09_000c, // sw t1, PI_WR_LEN(t0)
    0,
];

#[test]
fn without_the_board_dma_from_the_window_reads_open_bus() {
    let mut machine = machine_running_from_ram(&DMA_FROM_WINDOW);
    assert_eq!(
        run(&mut machine, 3 + 9 + 2000),
        ExecutionExit::BudgetExhausted
    );
    // PGS is left at 0, so each four-byte page latches its own halfword
    // address, as other unpopulated Domain 1 DMA does.
    assert_eq!(
        machine.observe_bytes(PhysicalAddress(0x800), 8),
        Some(&[0x00, 0x20, 0x00, 0x20, 0x00, 0x24, 0x00, 0x24][..])
    );
    assert!(machine.take_is_viewer_output().bytes.is_empty());

    let mut machine = machine_running_from_ram(&DMA_FROM_WINDOW);
    machine.attach_is_viewer().unwrap();
    // With the board attached, DMA to or from its RAM stays a stop.
    assert_eq!(run(&mut machine, 3 + 7), ExecutionExit::BudgetExhausted);
    let before = machine.state_digest();
    assert_eq!(
        run(&mut machine, 1),
        ExecutionExit::UnsupportedAddress {
            address: VirtualAddress(0xffff_ffff_a460_000c),
            access: Access::Store,
        }
    );
    assert_eq!(machine.state_digest(), before);
}
