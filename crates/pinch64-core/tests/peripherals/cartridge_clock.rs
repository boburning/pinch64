// SPDX-License-Identifier: GPL-3.0-or-later

//! The cartridge-channel Joybus clock, driven through SI DMA as a guest
//! drives it. Command layout and replies follow the pinned ares comparator
//! and libdragon's RTC driver, cited in the core module.

use pinch64_core::{
    Access, CartridgeClock, CartridgeImage, ExecutionExit, GUEST_TICKS_PER_SECOND, Machine,
    PhysicalAddress, RunReport, RunRequest, VirtualAddress,
};

const ENTRY: VirtualAddress = VirtualAddress(0xffff_ffff_b000_1000);
const FRAME: u32 = 0x200;
const REPLY: u32 = 0x280;
// The cartridge channel follows four skipped controller channels.
const PACKET: usize = 4;

// One WR64B and RD64B pair through documented SI registers, then back to
// the start for the next exchange.
const TRANSFER: [u32; 15] = [
    0x3c08_a480, // lui t0, $a480
    0x3409_0200, // ori t1, zero, $200
    0xad09_0000, // sw t1, SI_DRAM_ADDR
    0x3c0a_1fc0, // lui t2, $1fc0
    0x354a_07c0, // ori t2, t2, $07c0
    0xad0a_0010, // sw t2, SI_PIF_ADDR_WR64B
    0,           // nop
    0x8d02_0018, // lw v0, SI_STATUS
    0xad00_0018, // sw zero, SI_STATUS, acknowledge
    0x3409_0280, // ori t1, zero, $280
    0xad09_0000, // sw t1, SI_DRAM_ADDR
    0xad0a_0004, // sw t2, SI_PIF_ADDR_RD64B
    0,           // nop
    0x0800_0400, // j ENTRY
    0,           // nop
];

/// An ED homebrew header declaring `config` at byte 0x3F: the high nibble
/// selects the save type and bit 0 the clock.
fn machine(config: u8) -> Machine {
    let mut bytes = vec![0; 0x1000 + TRANSFER.len() * 4];
    bytes[..4].copy_from_slice(&[0x80, 0x37, 0x12, 0x40]);
    bytes[0x3c..0x40].copy_from_slice(&[b'E', b'D', b'E', config]);
    for (chunk, word) in bytes[0x1000..]
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .zip(TRANSFER)
    {
        *chunk = word.to_be_bytes();
    }
    let image = CartridgeImage::from_bytes(bytes).unwrap();
    assert_eq!(image.has_joybus_clock(), config & 1 != 0);
    Machine::load_cartridge_test_program(image, ENTRY).unwrap()
}

fn write_frame(machine: &mut Machine, packets: &[u8]) -> [u8; 64] {
    let mut bytes = [0xff; 64];
    bytes[..PACKET].fill(0);
    bytes[PACKET..PACKET + packets.len()].copy_from_slice(packets);
    bytes[PACKET + packets.len()] = 0xfe;
    bytes[63] = 1;
    for (offset, byte) in bytes.into_iter().enumerate() {
        machine
            .record_test_write(PhysicalAddress(FRAME + offset as u32), byte)
            .unwrap();
    }
    bytes
}

fn run(machine: &mut Machine, instruction_budget: u64) -> RunReport {
    machine.run(RunRequest {
        instruction_budget,
        stop_at: None,
        event_at: None,
    })
}

/// Run the transfer and return the cartridge channel's packet as read back.
fn exchange(machine: &mut Machine, packet: &[u8]) -> Vec<u8> {
    write_frame(machine, packet);
    assert_eq!(
        run(machine, TRANSFER.len() as u64).exit,
        ExecutionExit::BudgetExhausted
    );
    let reply = machine.observe_bytes(PhysicalAddress(REPLY), 64).unwrap();
    reply[PACKET..PACKET + packet.len()].to_vec()
}

const STATUS: [u8; 6] = [1, 3, 0x06, 0xaa, 0xaa, 0xaa];

fn read(block: u8) -> [u8; 13] {
    [
        2, 9, 0x07, block, 0xaa, 0xaa, 0xaa, 0xaa, 0xaa, 0xaa, 0xaa, 0xaa, 0xaa,
    ]
}

fn write(block: u8, data: [u8; 8]) -> [u8; 13] {
    let mut packet = [0; 13];
    packet[..4].copy_from_slice(&[10, 1, 0x08, block]);
    packet[4..12].copy_from_slice(&data);
    packet[12] = 0xaa;
    packet
}

#[test]
fn a_clock_only_channel_answers_clock_commands_and_nothing_else() {
    let mut machine = machine(0x01);
    assert_eq!(
        exchange(&mut machine, &STATUS),
        [1, 3, 0x06, 0x00, 0x10, 0x00]
    );
    let mut machine = self::machine(0x01);
    // No EEPROM answers its status command: the PIF flags no response
    // and leaves the receive bytes.
    assert_eq!(
        exchange(&mut machine, &[1, 3, 0x00, 0xaa, 0xaa, 0xaa]),
        [1, 0x83, 0x00, 0xaa, 0xaa, 0xaa]
    );
}

#[test]
fn eeprom_and_clock_share_the_channel() {
    let mut machine = machine(0x11);
    let time = exchange(&mut machine, &read(2));
    assert_eq!(
        time[4..],
        [0x00, 0x00, 0x80, 0x01, 0x06, 0x01, 0x00, 0x01, 0x00],
        "the default 2000-01-01 00:00:00 Saturday, running"
    );
    let mut machine = self::machine(0x11);
    assert_eq!(
        exchange(&mut machine, &[1, 3, 0x00, 0xaa, 0xaa, 0xaa]),
        [1, 3, 0x00, 0x00, 0x80, 0x00],
        "a 4-Kibit EEPROM still identifies itself"
    );
    // Without the clock flag the EEPROM board leaves clock commands
    // unanswered, as before.
    let mut machine = self::machine(0x10);
    assert_eq!(
        exchange(&mut machine, &STATUS),
        [1, 0x83, 0x06, 0xaa, 0xaa, 0xaa]
    );
    assert_eq!(machine.cartridge_clock(), None);
    assert!(!machine.set_cartridge_clock(CartridgeClock::default()));
}

#[test]
fn the_host_sets_the_clock_and_it_counts_guest_time_across_restore() {
    let mut machine = machine(0x01);
    // 2026-12-31 23:59:59 Thursday, one tick before the next second.
    let state = CartridgeClock {
        time: [0x59, 0x59, 0xa3, 0x31, 0x04, 0x12, 0x26, 0x01],
        subsecond_ticks: GUEST_TICKS_PER_SECOND - 1,
        ..CartridgeClock::default()
    };
    assert!(!machine.set_cartridge_clock(CartridgeClock {
        subsecond_ticks: GUEST_TICKS_PER_SECOND,
        ..state
    }));
    assert!(machine.set_cartridge_clock(state));
    assert_eq!(machine.cartridge_clock(), Some(state));
    let mut replay = Machine::new(VirtualAddress(0));
    replay.restore(&machine.snapshot());
    for candidate in [&mut machine, &mut replay] {
        let reply = exchange(candidate, &read(2));
        assert_eq!(
            reply[4..],
            [0x00, 0x00, 0x80, 0x01, 0x05, 0x01, 0x27, 0x01, 0x00],
            "2027-01-01 00:00:00 Friday"
        );
    }
    assert_eq!(machine.state_digest(), replay.state_digest());
    assert_eq!(machine.cartridge_clock(), replay.cartridge_clock());
}

#[test]
fn guest_writes_stop_set_lock_and_restart_the_clock() {
    let mut machine = machine(0x01);
    // libdragon's MODE_SET, then the time, then MODE_RUN.
    assert_eq!(
        exchange(&mut machine, &write(0, [0x00, 0x04, 1, 2, 3, 4, 5, 6]))[12],
        0x80
    );
    let mut machine_status = exchange(&mut machine, &STATUS);
    assert_eq!(machine_status.split_off(3), [0x00, 0x10, 0x80]);
    let time = [0x30, 0x15, 0x92, 0x24, 0x04, 0x12, 0x26, 0x01];
    assert_eq!(exchange(&mut machine, &write(2, time))[12], 0x80);
    assert_eq!(
        exchange(&mut machine, &write(0, [0x03, 0x00, 1, 2, 3, 4, 5, 6]))[12],
        0x00
    );
    // Block 2 is now locked: this write is ignored.
    assert_eq!(exchange(&mut machine, &write(2, [0; 8]))[12], 0x00);
    let clock = machine.cartridge_clock().unwrap();
    assert_eq!(clock.time, time);
    assert_eq!(clock.control, [0x03, 0x00, 1, 2, 3, 4, 5, 6]);
    assert!(!clock.stopped());
    assert_eq!(exchange(&mut machine, &read(0))[4..12], clock.control);
}

#[test]
fn block_3_stops_before_the_read_commits() {
    let mut machine = machine(0x01);
    write_frame(&mut machine, &read(3));
    let before_rd64b = 11;
    assert_eq!(
        run(&mut machine, before_rd64b).exit,
        ExecutionExit::BudgetExhausted
    );
    let digest = machine.state_digest();
    assert_eq!(
        run(&mut machine, 1),
        RunReport {
            exit: ExecutionExit::UnsupportedAddress {
                address: VirtualAddress(0xffff_ffff_a480_0004),
                access: Access::Store,
            },
            retired: 0,
        }
    );
    assert_eq!(machine.state_digest(), digest);
}

#[test]
fn clock_commands_with_other_lengths_stop_before_any_effect() {
    let malformed: [&[u8]; 3] = [
        &[2, 1, 0x08, 0x00, 0xaa], // a write without its block
        &[
            1, 9, 0x07, 0xaa, 0xaa, 0xaa, 0xaa, 0xaa, 0xaa, 0xaa, 0xaa, 0xaa,
        ], // no block
        &[1, 2, 0x06, 0xaa, 0xaa], // a short status reply
    ];
    for config in [0x01, 0x11] {
        for packet in malformed {
            let mut machine = machine(config);
            write_frame(&mut machine, packet);
            let stop = (0..TRANSFER.len()).find_map(|_| {
                let digest = machine.state_digest();
                let report = run(&mut machine, 1);
                (report.exit != ExecutionExit::BudgetExhausted).then_some((report, digest))
            });
            let (report, digest) = stop.expect("the frame is refused");
            assert!(
                matches!(
                    report,
                    RunReport {
                        exit: ExecutionExit::UnsupportedAddress {
                            access: Access::Store,
                            ..
                        },
                        retired: 0,
                    }
                ),
                "{config:#x} {packet:x?}: {report:?}"
            );
            assert_eq!(machine.state_digest(), digest);
        }
    }
}
