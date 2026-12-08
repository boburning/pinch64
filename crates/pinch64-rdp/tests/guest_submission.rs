// SPDX-License-Identifier: GPL-3.0-or-later

//! Commands that a guest CPU program submits through the canonical machine's RDP
//! command interface (DPC), rendered by paraLLEl-RDP on a real Vulkan device.
//!
//! The machine frames the DMA'd commands and holds the guest at the next
//! instruction boundary. This fixture acts as the host renderer: it mirrors the
//! machine's RDRAM into paraLLEl-RDP, feeds the capture unchanged, and returns the
//! changed bytes with `Machine::complete_rdp`. The guest then loads them. FILL
//! expectations follow N64brew "Reality Display Processor/Commands" rev. 5947, as
//! in `fill.rs`: inclusive right and lower edges, even pixels from fill color
//! bits 31:16 and odd pixels from 15:0.

mod common;

use common::*;
use pinch64_core::{
    CartridgeImage, ExecutionExit, Machine, PhysicalAddress, RdpCommand, RdpOutput, RdpWrite,
    RunReport, RunRequest, VirtualAddress,
};
use pinch64_rdp::{RDRAM_BASE_BYTES, Rdp};

const ENTRY: VirtualAddress = VirtualAddress(0xffff_ffff_b000_1000);
const LIST: u32 = 0x0000_1000;

/// Guest-visible state that the program reads back after submitting.
struct Readback {
    current: u32,
    status: u32,
    mi_interrupt: u32,
    /// Words loaded from each probed RDRAM address, in order.
    probes: Vec<u32>,
}

/// The first register that receives a probed word.
const PROBE_REGISTER: u8 = 16;

/// A cartridge test program that sets DPC_START to `LIST` and DPC_END to `end`,
/// then loads DPC_CURRENT into t2, DPC_STATUS into t3, MI_INTR into t5 and each
/// word at a physical RDRAM address in `probes` into r16 onwards. Returns the
/// machine, the number of instructions through the END store, and the total.
fn submitting_machine(end: u32, probes: &[u32]) -> (Machine, u64, u64) {
    let mut words = vec![
        0x3c08_a410,                   // lui t0, 0xa410 (DPC registers)
        0x3c09_0000 | LIST >> 16,      // lui t1, LIST >> 16
        0x3529_0000 | (LIST & 0xffff), // ori t1, t1, LIST
        0xad09_0000,                   // sw t1, DPC_START
        0x3c09_0000 | end >> 16,       // lui t1, end >> 16
        0x3529_0000 | (end & 0xffff),  // ori t1, t1, end
        0xad09_0004,                   // sw t1, DPC_END
        0x8d0a_0008,                   // lw t2, DPC_CURRENT
        0x8d0b_000c,                   // lw t3, DPC_STATUS
        0x3c0c_a430,                   // lui t4, 0xa430 (MI registers)
        0x8d8d_0008,                   // lw t5, MI_INTR
    ];
    for (index, &address) in probes.iter().enumerate() {
        let kseg1 = 0xa000_0000 | address;
        let rt = u32::from(PROBE_REGISTER) + index as u32;
        words.push(0x3c0e_0000 | (kseg1.wrapping_add(0x8000) >> 16)); // lui t6, hi
        words.push(0x8dc0_0000 | rt << 16 | (kseg1 & 0xffff)); // lw rt, lo(t6)
    }
    let mut image = vec![0; 0x1000];
    image[..4].copy_from_slice(&[0x80, 0x37, 0x12, 0x40]);
    image.extend(words.iter().flat_map(|word| word.to_be_bytes()));
    let mut machine =
        Machine::load_cartridge_test_program(CartridgeImage::from_bytes(image).unwrap(), ENTRY)
            .unwrap();
    assert!(machine.set_rdp_output(RdpOutput::Host));
    (machine, 7, words.len() as u64)
}

/// Writes guest bytes into the machine's RDRAM as recorded host input.
fn seed(machine: &mut Machine, address: u32, bytes: &[u8]) {
    for (index, &byte) in bytes.iter().enumerate() {
        machine
            .record_test_write(PhysicalAddress(address + index as u32), byte)
            .expect("inside RDRAM");
    }
}

fn run(machine: &mut Machine, budget: u64) -> RunReport {
    machine.run(RunRequest {
        stop_at: None,
        instruction_budget: budget,
        event_at: None,
    })
}

/// The host side of a submission: renders `commands` over a mirror of the
/// machine's RDRAM and returns every changed byte run as the completion.
fn render_and_complete(machine: &mut Machine, rdp: &mut Rdp, commands: &[RdpCommand]) {
    let mut before = vec![0; RDRAM_BASE_BYTES];
    assert!(machine.read_rdram_for_rdp(0, &mut before));
    rdp.rdram().unwrap().write(0, &before).unwrap();
    for command in commands {
        rdp.command(command).expect("well-formed command");
    }
    let mut after = vec![0; RDRAM_BASE_BYTES];
    rdp.rdram().unwrap().read(0, &mut after).unwrap();
    let mut writes = Vec::new();
    let mut index = 0;
    while index < after.len() {
        if before[index] == after[index] {
            index += 1;
            continue;
        }
        let start = index;
        while index < after.len() && before[index] != after[index] {
            index += 1;
        }
        writes.push(RdpWrite {
            address: start as u32,
            bytes: &after[start..index],
        });
    }
    machine.complete_rdp(&writes).expect("writes inside RDRAM");
}

/// Runs the program, submitting `words` and rendering them with `rdp`, or
/// completing with no writes without one. Returns the submitted commands and
/// the guest's readback.
fn run_and_capture(
    words: &[u32],
    seeded: &[(u32, &[u8])],
    probes: &[u32],
    rdp: Option<&mut Rdp>,
) -> (Vec<RdpCommand>, Readback) {
    let end = LIST + (words.len() as u32) * 4;
    let (mut machine, submit, budget) = submitting_machine(end, probes);
    let list: Vec<u8> = words.iter().flat_map(|word| word.to_be_bytes()).collect();
    seed(&mut machine, LIST, &list);
    for &(address, bytes) in seeded {
        seed(&mut machine, address, bytes);
    }
    assert_eq!(
        run(&mut machine, budget),
        RunReport {
            exit: ExecutionExit::RdpOutputPending,
            retired: submit,
        },
        "the END store retires and the guest waits for the renderer"
    );
    let capture = machine
        .take_rdp_commands()
        .expect("cartridge profile has a DPC");
    assert!(!capture.incomplete);
    match rdp {
        Some(rdp) => render_and_complete(&mut machine, rdp, &capture.commands),
        None => machine.complete_rdp(&[]).unwrap(),
    }
    assert_eq!(
        run(&mut machine, budget - submit),
        RunReport {
            exit: ExecutionExit::BudgetExhausted,
            retired: budget - submit,
        }
    );
    let cpu = machine.observe_cpu();
    let register = |index| cpu.register(index).unwrap() as u32;
    let readback = Readback {
        current: register(10),
        status: register(11),
        mi_interrupt: register(13),
        probes: (0..probes.len())
            .map(|index| register(PROBE_REGISTER + index as u8))
            .collect(),
    };
    assert_eq!(
        readback.current, end,
        "DPC_CURRENT equals DPC_END after a transfer"
    );
    (capture.commands, readback)
}

fn boxed(commands: &[&[u32]]) -> Vec<RdpCommand> {
    commands.iter().map(|command| (*command).into()).collect()
}

#[test]
fn guest_submitted_fill_reaches_machine_rdram_before_the_guest_continues() {
    const FB: u32 = 0x0010_0000;
    const WIDTH: u32 = 32;
    const HEIGHT: u32 = 16;
    const EVEN: u16 = 0xf801;
    const ODD: u16 = 0x07c1;
    const SENTINEL: u16 = 0x5a5a;
    let list = [
        set_color_image(FORMAT_RGBA, SIZE_16, WIDTH, FB),
        // FILL needs the scissor's lower-right x on a multiple of 4 minus 1.
        set_scissor(0, 0, px(WIDTH - 1), px(HEIGHT)),
        set_other_modes_cycle(CYCLE_FILL),
        set_fill_color(u32::from(EVEN) << 16 | u32::from(ODD)),
        fill_rectangle(px(4), px(2), px(19), px(9)),
        sync_full(),
    ];
    let words: Vec<u32> = list.iter().flatten().copied().collect();
    // The framebuffer plus one guard row above and below starts as a sentinel in
    // the machine's RDRAM; the renderer only sees it through the mirror.
    let guarded = FB - WIDTH * 2;
    let sentinel: Vec<u8> =
        std::iter::repeat_n(SENTINEL.to_be_bytes(), (WIDTH * (HEIGHT + 2)) as usize)
            .flatten()
            .collect();
    let pixel = |x: u32, y: u32| FB + (y * WIDTH + x) * 2;
    // The guest loads two pixels inside the rectangle's top-left corner and the
    // pair just left of it.
    let probes = [pixel(4, 2), pixel(2, 2)];
    let mut rdp = renderer();
    let (commands, readback) =
        run_and_capture(&words, &[(guarded, &sentinel)], &probes, Some(&mut rdp));
    // The capture is the submitted list, word for word and in order.
    let submitted: Vec<&[u32]> = list.iter().map(|command| &command[..]).collect();
    assert_eq!(commands, boxed(&submitted));
    // Interface rev. 5765 documents every DPC_STATUS bit except CBUF_READY (7) and
    // DMA_BUSY (8) as clear after SYNC_FULL with nothing pending; those two read
    // as "?" there and are left to the machine's model. MI_INTR bit 5 is DP.
    const UNDOCUMENTED_STATUS: u32 = 0x180;
    assert_eq!(readback.status & !UNDOCUMENTED_STATUS, 0);
    assert_ne!(readback.mi_interrupt & 1 << 5, 0);
    assert_eq!(
        readback.probes,
        [
            u32::from(EVEN) << 16 | u32::from(ODD),
            u32::from(SENTINEL) << 16 | u32::from(SENTINEL)
        ]
    );

    // The renderer's view, which the completion copied into the machine.
    let rdram = rdp.rdram().unwrap();
    for row in 0..HEIGHT + 2 {
        for x in 0..WIDTH {
            let y = row as i64 - 1;
            let inside = (4..=19).contains(&x) && (2..=9).contains(&y);
            let expected = match (inside, x % 2) {
                (false, _) => SENTINEL,
                (true, 0) => EVEN,
                (true, _) => ODD,
            };
            let address = (guarded + (row * WIDTH + x) * 2) as usize;
            assert_eq!(rdram.read_u16(address).unwrap(), expected, "({x}, {y})");
        }
    }
}

#[test]
fn machine_framing_agrees_with_the_renderer_length_table() {
    // One command per opcode, each padded with zero doublewords to the length
    // pinch64-rdp expects; a zero doubleword frames as a one-doubleword NOP, so
    // any disagreement adds, drops or merges commands. A second pass sets the
    // unused command bits 63:62 and nonzero operands, which framing must ignore.
    // Both tables come from the same documentation: this checks agreement, not
    // hardware behavior.
    let mut expected = Vec::new();
    for high_bits in [0x00, 0xc0] {
        for opcode in 0..64u8 {
            let mut command = vec![
                u32::from(high_bits | opcode) << 24 | 0x00ab_cdef,
                0x1234_5678,
            ];
            command.resize(pinch64_rdp::command_doublewords(opcode) * 2, 0);
            expected.push(command);
        }
    }
    let words: Vec<u32> = expected.iter().flatten().copied().collect();
    let (commands, _) = run_and_capture(&words, &[], &[], None);
    for (index, (actual, expected)) in commands.iter().zip(&expected).enumerate() {
        assert_eq!(
            &actual[..],
            &expected[..],
            "command {index} (0x{:08x})",
            expected[0]
        );
    }
    assert_eq!(commands.len(), expected.len());
}
