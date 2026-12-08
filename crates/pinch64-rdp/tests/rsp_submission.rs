// SPDX-License-Identifier: GPL-3.0-or-later

//! A fill that guest RSP code submits over XBUS through its COP0 DPC registers,
//! rendered by paraLLEl-RDP on a real Vulkan device and returned to the machine.
//!
//! N64brew "Reality Display Processor/Interface" rev. 5765 maps RSP COP0
//! $c8–$c11 to DPC_START, DPC_END, DPC_CURRENT and DPC_STATUS. FILL expectations follow "Reality Display
//! Processor/Commands" rev. 5947, as in `fill.rs`: inclusive edges, even pixels
//! from fill color bits 31:16 and odd pixels from 15:0.

mod common;

use common::*;
use pinch64_core::{
    CartridgeImage, ExecutionExit, Machine, PhysicalAddress, RdpOutput, RspExit, RspRunReport,
    RunRequest, VirtualAddress,
};

const ENTRY: u64 = 0xffff_ffff_b000_1000;
const FB: u32 = 0x0010_0000;
const WIDTH: u32 = 32;
const EVEN: u16 = 0x07c1;
const ODD: u16 = 0xf801;
const SENTINEL: u16 = 0x5a5a;

fn pixel(x: u32, y: u32) -> u32 {
    FB + (y * WIDTH + x) * 2
}

/// RSP code: store `commands` in DMEM at $100, select XBUS, submit them through
/// $c8/$c9 and break.
fn microcode(commands: &[[u32; 2]]) -> Vec<u32> {
    let mut words = Vec::new();
    let mut load = |value: u32, then: u32| {
        words.extend([
            0x3c01_0000 | (value >> 16),
            0x3421_0000 | (value & 0xffff),
            then,
        ]);
    };
    for (index, word) in commands.iter().flatten().enumerate() {
        load(*word, 0xac01_0100 | (4 * index as u32)); // sw r1, $100+4i(zero)
    }
    load(1 << 1, 0x4081_5800); // mtc0 r1, DPC_STATUS: SET_XBUS
    load(0x100, 0x4081_4000); // mtc0 r1, DPC_START
    load(0x100 + 8 * commands.len() as u32, 0x4081_4800); // mtc0 r1, DPC_END
    words.push(0x0000_000d); // break
    words
}

/// A cartridge test machine whose CPU uploads `code` to IMEM and releases the
/// manually clocked RSP, then loads each probed RDRAM word into r16 onwards.
fn load(code: &[u32], probes: &[u32]) -> (Machine, VirtualAddress, VirtualAddress) {
    let mut cpu = vec![
        0x3c08_b000,                     // lui t0, $b000
        0x3508_1400,                     // ori t0, t0, $1400 (the microcode in ROM)
        0x3c09_a400,                     // lui t1, $a400
        0x3529_1000,                     // ori t1, t1, $1000 (IMEM)
        0x240a_0000 | code.len() as u32, // addiu t2, zero, word count
        0x8d0b_0000,                     // lw t3, 0(t0)
        0xad2b_0000,                     // sw t3, 0(t1)
        0x2508_0004,                     // addiu t0, t0, 4
        0x2529_0004,                     // addiu t1, t1, 4
        0x254a_ffff,                     // addiu t2, t2, -1
        0x1540_fffa,                     // bne t2, zero, -6 words
        0,
        0x3c0c_a408, // lui t4, $a408
        0xad80_0000, // sw zero, 0(t4) (SP_PC)
        0x3c0d_a404, // lui t5, $a404
        0x240e_0001, // addiu t6, zero, 1
        0xadae_0010, // sw t6, $10(t5) (SP_STATUS: CLR_HALT)
    ];
    let released = VirtualAddress(ENTRY + 4 * cpu.len() as u64);
    for (index, &address) in probes.iter().enumerate() {
        let kseg1 = 0xa000_0000 | address;
        cpu.push(0x3c18_0000 | (kseg1.wrapping_add(0x8000) >> 16)); // lui t8, hi
        cpu.push(0x8f00_0000 | ((16 + index as u32) << 16) | (kseg1 & 0xffff)); // lw
    }
    let done = VirtualAddress(ENTRY + 4 * cpu.len() as u64);
    cpu.push(0);
    let mut rom = vec![0; 0x1400 + 4 * code.len()];
    rom[..4].copy_from_slice(&[0x80, 0x37, 0x12, 0x40]);
    for (offset, words) in [(0x1000, cpu.as_slice()), (0x1400, code)] {
        for (index, word) in words.iter().enumerate() {
            rom[offset + 4 * index..offset + 4 * index + 4].copy_from_slice(&word.to_be_bytes());
        }
    }
    let machine = Machine::load_cartridge_test_program(
        CartridgeImage::from_bytes(rom).unwrap(),
        VirtualAddress(ENTRY),
    )
    .unwrap();
    (machine, released, done)
}

fn run_cpu(machine: &mut Machine, to: VirtualAddress) {
    let report = machine.run(RunRequest {
        stop_at: Some(to),
        instruction_budget: 10_000,
        event_at: None,
    });
    assert_eq!(report.exit, ExecutionExit::ReachedPc);
}

#[test]
fn rsp_submitted_fill_reaches_machine_rdram_before_the_rsp_continues() {
    const HEIGHT: u32 = 8;
    let list = [
        set_color_image(FORMAT_RGBA, SIZE_16, WIDTH, FB),
        set_scissor(0, 0, px(WIDTH - 1), px(HEIGHT)),
        set_other_modes_cycle(CYCLE_FILL),
        set_fill_color(u32::from(EVEN) << 16 | u32::from(ODD)),
        fill_rectangle(px(8), px(1), px(15), px(4)),
        sync_full(),
    ];
    let code = microcode(&list);
    let probes = [pixel(8, 1), pixel(6, 1), pixel(14, 4), pixel(8, 5)];
    let (mut machine, released, done) = load(&code, &probes);
    assert!(machine.set_rdp_output(RdpOutput::Host));
    run_cpu(&mut machine, released);
    // The framebuffer starts as a sentinel in the machine's RDRAM.
    let sentinel: Vec<u8> = std::iter::repeat_n(SENTINEL.to_be_bytes(), (WIDTH * HEIGHT) as usize)
        .flatten()
        .collect();
    for (offset, &byte) in sentinel.iter().enumerate() {
        machine
            .record_test_write(PhysicalAddress(FB + offset as u32), byte)
            .unwrap();
    }

    let end_move = code.len() as u64 - 1;
    assert_eq!(
        machine.run_rsp(10_000),
        Some(RspRunReport {
            exit: RspExit::RdpOutputPending,
            retired: end_move,
        })
    );
    let capture = machine.take_rdp_commands().unwrap();
    assert!(!capture.incomplete);
    let submitted: Vec<&[u32]> = list.iter().map(|command| &command[..]).collect();
    assert_eq!(
        capture.commands.iter().map(|c| &c[..]).collect::<Vec<_>>(),
        submitted
    );
    let mut rdp = renderer();
    render_and_complete(&mut machine, &mut rdp, &capture.commands);
    assert_eq!(
        machine.run_rsp(10_000),
        Some(RspRunReport {
            exit: RspExit::Break,
            retired: 1,
        })
    );
    run_cpu(&mut machine, done);
    let cpu = machine.observe_cpu();
    let probe = |index: u8| cpu.register(16 + index).unwrap() as u32;
    let pair = |first: u16, second: u16| u32::from(first) << 16 | u32::from(second);
    // Inside at the upper-left and lower-right corners; outside to the left and
    // one row below.
    assert_eq!(probe(0), pair(EVEN, ODD));
    assert_eq!(probe(1), pair(SENTINEL, SENTINEL));
    assert_eq!(probe(2), pair(EVEN, ODD));
    assert_eq!(probe(3), pair(SENTINEL, SENTINEL));
}
