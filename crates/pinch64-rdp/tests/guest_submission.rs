// SPDX-License-Identifier: GPL-3.0-or-later

//! Commands that a guest CPU program submits through the canonical machine's RDP
//! command interface (DPC), rendered by paraLLEl-RDP on a real Vulkan device.
//!
//! The machine frames the DMA'd commands; this fixture feeds its capture to the
//! renderer unchanged. FILL expectations follow N64brew "Reality Display
//! Processor/Commands" rev. 5947, as in `fill.rs`: inclusive right and lower
//! edges, even pixels from fill color bits 31:16 and odd pixels from 15:0. The
//! renderer's RDRAM is checked; delivering RDP output into the machine's RDRAM is
//! a separate, still open contract.

mod common;

use common::*;
use pinch64_core::{
    CartridgeImage, ExecutionExit, Machine, PhysicalAddress, RdpCommand, RunRequest, VirtualAddress,
};

const ENTRY: VirtualAddress = VirtualAddress(0xffff_ffff_b000_1000);
const LIST: u32 = 0x0000_1000;

/// A cartridge test program that sets DPC_START to `LIST` and DPC_END to `end`.
fn submitting_machine(end: u32) -> (Machine, u64) {
    let words = [
        0x3c08_a410,                   // lui t0, 0xa410 (DPC registers)
        0x3c09_0000 | LIST >> 16,      // lui t1, LIST >> 16
        0x3529_0000 | (LIST & 0xffff), // ori t1, t1, LIST
        0xad09_0000,                   // sw t1, DPC_START
        0x3c09_0000 | end >> 16,       // lui t1, end >> 16
        0x3529_0000 | (end & 0xffff),  // ori t1, t1, end
        0xad09_0004,                   // sw t1, DPC_END
    ];
    let mut image = vec![0; 0x1000];
    image[..4].copy_from_slice(&[0x80, 0x37, 0x12, 0x40]);
    image.extend(words.iter().flat_map(|word| word.to_be_bytes()));
    let machine =
        Machine::load_cartridge_test_program(CartridgeImage::from_bytes(image).unwrap(), ENTRY)
            .unwrap();
    (machine, words.len() as u64)
}

/// Writes command words into the machine's RDRAM at `LIST` as recorded host input.
fn seed(machine: &mut Machine, words: &[u32]) {
    for (index, byte) in words.iter().flat_map(|word| word.to_be_bytes()).enumerate() {
        machine
            .record_test_write(PhysicalAddress(LIST + index as u32), byte)
            .expect("inside RDRAM");
    }
}

/// Runs the program and returns the commands it submitted.
fn run_and_capture(words: &[u32]) -> Vec<RdpCommand> {
    let end = LIST + (words.len() as u32) * 4;
    let (mut machine, budget) = submitting_machine(end);
    seed(&mut machine, words);
    let report = machine.run(RunRequest {
        stop_at: None,
        instruction_budget: budget,
        event_at: None,
    });
    assert_eq!(report.exit, ExecutionExit::BudgetExhausted);
    assert_eq!(report.retired, budget);
    let capture = machine
        .take_rdp_commands()
        .expect("cartridge profile has a DPC");
    assert!(!capture.incomplete);
    capture.commands
}

#[test]
fn guest_submitted_fill_renders_the_inclusive_rectangle() {
    const FB: u32 = 0x0010_0000;
    const WIDTH: u32 = 32;
    const HEIGHT: u32 = 16;
    const EVEN: u16 = 0xf801;
    const ODD: u16 = 0x07c1;
    let list = [
        set_color_image(FORMAT_RGBA, SIZE_16, WIDTH, FB),
        set_scissor(0, 0, px(WIDTH), px(HEIGHT)),
        set_other_modes_cycle(CYCLE_FILL),
        set_fill_color(u32::from(EVEN) << 16 | u32::from(ODD)),
        fill_rectangle(px(4), px(2), px(19), px(9)),
        sync_full(),
    ];
    let words: Vec<u32> = list.iter().flatten().copied().collect();
    let commands = run_and_capture(&words);
    assert_eq!(commands.len(), list.len());

    let mut rdp = renderer();
    for command in &commands {
        rdp.command(command).expect("well-formed command");
    }
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            let inside = (4..=19).contains(&x) && (2..=9).contains(&y);
            let expected = match (inside, x % 2) {
                (false, _) => 0,
                (true, 0) => EVEN,
                (true, _) => ODD,
            };
            assert_eq!(pixel16(&mut rdp, FB, WIDTH, x, y), expected, "({x}, {y})");
        }
    }
}

#[test]
fn machine_framing_agrees_with_the_renderer_length_table() {
    // One command per opcode, each padded with zero doublewords to the length
    // pinch64-rdp expects. A zero doubleword frames as a one-doubleword NOP, so
    // any disagreement adds, drops or merges commands. Both tables come from the
    // same documentation; this checks agreement, not hardware behavior.
    let mut words = Vec::new();
    for opcode in 0..64u8 {
        words.push(u32::from(opcode) << 24);
        words.push(0);
        words.resize(
            words.len() + (pinch64_rdp::command_doublewords(opcode) - 1) * 2,
            0,
        );
    }
    let commands = run_and_capture(&words);
    let framed: Vec<(u8, usize)> = commands
        .iter()
        .map(|command| ((command[0] >> 24) as u8 & 0x3f, command.len() / 2))
        .collect();
    let expected: Vec<(u8, usize)> = (0..64u8)
        .map(|opcode| (opcode, pinch64_rdp::command_doublewords(opcode)))
        .collect();
    assert_eq!(framed, expected);
}
