// SPDX-License-Identifier: GPL-3.0-or-later

//! Standard controllers in ports 2–4 (Joybus channels 1–3).
//!
//! Expected bytes come from the N64brew Joybus protocol pages and the
//! libultra/libdragon controller code, not from the port-1 model: a
//! standard controller identifies as `05 00` with status 2 without a pak,
//! polls as two button bytes and two signed axes relative to its origin,
//! and an empty port sets the No Device flag (bit 7) of its RX length.

use pinch64_core::{
    Access, CartridgeImage, ControllerState, ExecutionExit, GuestTime, Machine, PhysicalAddress,
    RunReport, RunRequest, VirtualAddress,
};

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
// Instructions before the RD64B store, which runs Joybus as it issues.
const READ_ISSUE: u64 = 10;

fn machine(transfers: usize) -> Machine {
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
    let image = CartridgeImage::from_bytes(rom).unwrap();
    Machine::load_cartridge_test_program(image, ENTRY).unwrap()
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

fn install(machine: &mut Machine, frame: [u8; 64]) {
    for (offset, byte) in frame.into_iter().enumerate() {
        machine
            .record_test_write(PhysicalAddress(FRAME + offset as u32), byte)
            .unwrap();
    }
}

/// Run one frame through WR64B and RD64B and return PIF RAM as read back.
fn transfer(machine: &mut Machine, frame: [u8; 64]) -> [u8; 64] {
    install(machine, frame);
    run(machine, TRANSFER.len() as u64);
    machine
        .observe_bytes(PhysicalAddress(REPLY), 64)
        .unwrap()
        .try_into()
        .unwrap()
}

/// The same command to all four ports, each packet framed by NOPs as
/// libultra's `__osPackRequestData` lays them out, then the end marker.
fn every_port(packet: &[u8], reply_bytes: usize) -> [u8; 64] {
    let mut frame = [0; 64];
    let mut at = 0;
    for _ in 0..4 {
        frame[at] = 0xff;
        frame[at + 1..at + 1 + packet.len()].copy_from_slice(packet);
        frame[at + 1 + packet.len()..at + 1 + packet.len() + reply_bytes].fill(0xff);
        at += 1 + packet.len() + reply_bytes;
    }
    frame[at] = 0xfe;
    frame[63] = 1;
    frame
}

/// Start of port `port`'s receive buffer in an `every_port` frame.
fn rx(port: usize, packet_bytes: usize, reply_bytes: usize) -> usize {
    port * (1 + packet_bytes + reply_bytes) + 1 + packet_bytes
}

const IDENTIFY: [u8; 3] = [1, 3, 0];
const RESET: [u8; 3] = [1, 3, 0xff];
const POLL: [u8; 3] = [1, 4, 1];

#[test]
fn identify_finds_the_connected_ports_and_no_device_in_the_others() {
    let mut machine = machine(2);
    let held = ControllerState::default();
    assert!(machine.set_extra_controller(1, Some(held)));
    assert!(machine.set_extra_controller(3, Some(held)));
    let reply = transfer(&mut machine, every_port(&IDENTIFY, 3));
    for (port, (flags, data)) in [
        (0x03, [5, 0, 2]),
        (0x03, [5, 0, 2]),
        (0x83, [0xff; 3]),
        (0x03, [5, 0, 2]),
    ]
    .into_iter()
    .enumerate()
    {
        let at = rx(port, 3, 3);
        assert_eq!(reply[at - 2], flags, "port {}", port + 1);
        assert_eq!(&reply[at..at + 3], &data, "port {}", port + 1);
    }
    assert_eq!(machine.last_controller_sample(), None);

    // Removing a controller returns its port to No Device.
    assert!(machine.set_extra_controller(3, None));
    let reply = transfer(&mut machine, every_port(&IDENTIFY, 3));
    assert_eq!(reply[rx(3, 3, 3) - 2], 0x83);
    assert_eq!(reply[rx(1, 3, 3) - 2], 0x03);
}

#[test]
fn each_port_polls_its_own_input_and_restores_with_it() {
    let mut machine = machine(2);
    let inputs = [
        ControllerState {
            buttons: 0x8000,
            x: 1,
            y: -1,
        },
        ControllerState {
            buttons: 0x4020,
            x: 80,
            y: -80,
        },
        ControllerState {
            buttons: 0x0001,
            x: -128,
            y: 127,
        },
    ];
    assert!(machine.set_controller(ControllerState {
        buttons: 0x1000,
        x: 0,
        y: 0
    }));
    for (port, input) in inputs.into_iter().enumerate() {
        assert!(machine.set_extra_controller(port + 1, Some(input)));
    }
    let frame = every_port(&POLL, 4);
    install(&mut machine, frame);
    run(&mut machine, READ_ISSUE + 1);
    assert_eq!(
        machine.last_controller_sample(),
        Some(GuestTime::from_retired(READ_ISSUE))
    );
    let mut replay = Machine::new(VirtualAddress(0));
    replay.restore(&machine.snapshot());
    // Input set after the read issued does not change its reply.
    for candidate in [&mut machine, &mut replay] {
        for port in 1..4 {
            assert!(candidate.set_extra_controller(port, Some(ControllerState::default())));
        }
        run(candidate, TRANSFER.len() as u64 - READ_ISSUE - 1);
        let reply = candidate.observe_bytes(PhysicalAddress(REPLY), 64).unwrap();
        for (port, expected) in [
            [0x10, 0, 0, 0],
            [0x80, 0, 1, 0xff],
            [0x40, 0x20, 80, 176],
            [0, 1, 128, 127],
        ]
        .into_iter()
        .enumerate()
        {
            let at = rx(port, 3, 4);
            assert_eq!(reply[at - 2], 4, "port {}", port + 1);
            assert_eq!(&reply[at..at + 4], &expected, "port {}", port + 1);
        }
    }
    assert_eq!(machine.state_digest(), replay.state_digest());
}

#[test]
fn reset_latches_each_ports_origin_separately() {
    // osContReset sends Reset/Info to every port; each controller makes its
    // own current stick position neutral.
    let mut machine = machine(3);
    assert!(machine.set_controller(ControllerState {
        buttons: 0,
        x: 10,
        y: 20
    }));
    assert!(machine.set_extra_controller(
        2,
        Some(ControllerState {
            buttons: 0,
            x: -30,
            y: 40
        })
    ));
    let reply = transfer(&mut machine, every_port(&RESET, 3));
    assert_eq!(&reply[rx(2, 3, 3)..rx(2, 3, 3) + 3], &[5, 0, 2]);

    let held = ControllerState {
        buttons: 0,
        x: 0,
        y: 0,
    };
    assert!(machine.set_controller(held));
    assert!(machine.set_extra_controller(2, Some(held)));
    let reply = transfer(&mut machine, every_port(&POLL, 4));
    assert_eq!(&reply[rx(0, 3, 4) + 2..rx(0, 3, 4) + 4], &[246, 236]);
    assert_eq!(&reply[rx(2, 3, 4) + 2..rx(2, 3, 4) + 4], &[30, 216]);

    // A controller plugged in again powers up centered.
    assert!(machine.set_extra_controller(2, None));
    assert!(machine.set_extra_controller(2, Some(held)));
    let reply = transfer(&mut machine, every_port(&POLL, 4));
    assert_eq!(&reply[rx(2, 3, 4) + 2..rx(2, 3, 4) + 4], &[0, 0]);
}

#[test]
fn an_unqualified_displacement_in_port_4_stops_before_port_1_samples() {
    let mut machine = machine(2);
    assert!(machine.set_extra_controller(
        3,
        Some(ControllerState {
            buttons: 0,
            x: -120,
            y: 0
        })
    ));
    transfer(&mut machine, every_port(&RESET, 3));
    assert!(machine.set_extra_controller(
        3,
        Some(ControllerState {
            buttons: 0,
            x: 120,
            y: 0
        })
    ));
    install(&mut machine, every_port(&POLL, 4));
    run(&mut machine, READ_ISSUE);
    let before = machine.state_digest();
    assert_eq!(
        machine.run(RunRequest {
            instruction_budget: 1,
            stop_at: None,
            event_at: None,
        }),
        RunReport {
            exit: ExecutionExit::UnsupportedAddress {
                address: VirtualAddress(0xffff_ffff_a480_0004),
                access: Access::Store,
            },
            retired: 0,
        }
    );
    assert_eq!(machine.state_digest(), before);
    assert_eq!(machine.last_controller_sample(), None);
}

#[test]
fn pak_commands_to_ports_2_to_4_find_no_pak() {
    let mut machine = machine(3);
    assert!(machine.set_extra_controller(1, Some(ControllerState::default())));

    // Read with a valid address checksum: zero data, complemented data CRC.
    let mut frame = [0; 64];
    frame[1..6].copy_from_slice(&[3, 33, 2, 0, 0]);
    frame[39] = 0xfe;
    frame[63] = 1;
    let reply = transfer(&mut machine, frame);
    assert_eq!(reply[2], 33);
    assert_eq!(&reply[6..38], &[0; 32]);
    assert_eq!(reply[38], 0xff);

    // A write with a bad address checksum flags status bit 2 on the next Info.
    let mut frame = [0; 64];
    frame[1..6].copy_from_slice(&[35, 1, 3, 0, 1]);
    frame[41] = 0xfe;
    frame[63] = 1;
    transfer(&mut machine, frame);
    let mut frame = [0; 64];
    frame[1..4].copy_from_slice(&IDENTIFY);
    frame[7] = 0xfe;
    frame[63] = 1;
    let reply = transfer(&mut machine, frame);
    assert_eq!(&reply[4..7], &[5, 0, 6]);
}

#[test]
fn only_ports_2_to_4_of_a_cartridge_machine_connect() {
    let mut machine = machine(1);
    let before = machine.state_digest();
    let held = Some(ControllerState::default());
    assert!(!machine.set_extra_controller(0, held));
    assert!(!machine.set_extra_controller(4, held));
    assert!(machine.set_extra_controller(1, held));
    assert_ne!(machine.state_digest(), before);
    assert!(machine.set_extra_controller(1, None));
    // States without extra controllers keep their earlier digest.
    assert_eq!(machine.state_digest(), before);

    let mut diagnostic = Machine::new(VirtualAddress(0));
    assert!(!diagnostic.set_extra_controller(1, held));
}

#[test]
fn a_connected_port_refuses_commands_a_controller_does_not_take() {
    let mut machine = machine(1);
    let mut frame = [0; 64];
    frame[1..5].copy_from_slice(&[2, 2, 0x42, 0x42]);
    frame[7] = 0xfe;
    frame[63] = 1;
    // Empty, the port answers No Device to any command.
    let reply = transfer(&mut machine, frame);
    assert_eq!(reply[2], 0x82);

    let mut machine = connected_port_2();
    install(&mut machine, frame);
    run(&mut machine, 5);
    let before = machine.state_digest();
    assert_eq!(
        machine.run(RunRequest {
            instruction_budget: 1,
            stop_at: None,
            event_at: None,
        }),
        RunReport {
            exit: ExecutionExit::UnsupportedAddress {
                address: VirtualAddress(0xffff_ffff_a480_0010),
                access: Access::Store,
            },
            retired: 0,
        }
    );
    assert_eq!(machine.state_digest(), before);
}

fn connected_port_2() -> Machine {
    let mut machine = machine(1);
    assert!(machine.set_extra_controller(1, Some(ControllerState::default())));
    machine
}
