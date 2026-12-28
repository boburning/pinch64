// SPDX-License-Identifier: GPL-3.0-or-later

//! Drive controller and accessory commands through the same guest SI transfers.
//! Each module supplies its own packets and expected responses.

use pinch64_core::{
    CartridgeImage, ExecutionExit, Machine, PhysicalAddress, RunReport, RunRequest, VirtualAddress,
};

mod cartridge_controller_pak;
mod cartridge_controller_ports;
mod cartridge_transfer_pak;

const ENTRY: VirtualAddress = VirtualAddress(0xffff_ffff_b000_1000);
const FRAME: u32 = 0x200;
const REPLY: u32 = 0x280;

const TRANSFER: [u32; 13] = [
    0x3c08_a480, // lui t0, $a480, SI
    0x3409_0200, // ori t1, zero, $200, request
    0xad09_0000, // sw t1, SI_DRAM_ADDR
    0x3c0a_1fc0, // lui t2, $1fc0
    0x354a_07c0, // ori t2, t2, $7c0
    0xad0a_0010, // sw t2, WR64B
    0,
    0xad00_0018, // acknowledge the completed WR64B
    0x3409_0280, // ori t1, zero, $280, response
    0xad09_0000, // sw t1, SI_DRAM_ADDR
    0xad0a_0004, // sw t2, RD64B
    0,           // let the reply commit
    0xad00_0018, // acknowledge the completed RD64B
];

fn image(transfers: usize) -> CartridgeImage {
    let mut rom = vec![0; 0x1000 + transfers * TRANSFER.len() * 4];
    rom[..4].copy_from_slice(&[0x80, 0x37, 0x12, 0x40]);
    for (bytes, word) in rom[0x1000..]
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .zip(TRANSFER.repeat(transfers))
    {
        *bytes = word.to_be_bytes();
    }
    CartridgeImage::from_bytes(rom).unwrap()
}

fn machine(transfers: usize) -> Machine {
    Machine::load_cartridge_test_program(image(transfers), ENTRY).unwrap()
}

fn run(machine: &mut Machine, retired: u64) {
    assert_eq!(
        machine.run(RunRequest {
            stop_at: None,
            instruction_budget: retired,
            event_at: None
        }),
        RunReport {
            exit: ExecutionExit::BudgetExhausted,
            retired
        }
    );
}

fn install_frame(machine: &mut Machine, frame: [u8; 64]) {
    for (offset, byte) in frame.into_iter().enumerate() {
        machine
            .record_test_write(PhysicalAddress(FRAME + offset as u32), byte)
            .unwrap();
    }
}

/// Run one frame through WR64B and RD64B and return PIF RAM as read back.
fn transfer(machine: &mut Machine, frame: [u8; 64]) -> [u8; 64] {
    install_frame(machine, frame);
    run(machine, TRANSFER.len() as u64);
    machine
        .observe_bytes(PhysicalAddress(REPLY), 64)
        .unwrap()
        .try_into()
        .unwrap()
}
