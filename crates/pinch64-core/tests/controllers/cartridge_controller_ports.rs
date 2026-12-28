// SPDX-License-Identifier: GPL-3.0-or-later

//! Standard controllers in ports 2–4 (Joybus channels 1–3).
//!
//! Expected bytes come from the N64brew Joybus protocol pages and the
//! libultra/libdragon controller code, not from the port-1 model: a
//! standard controller identifies as `05 00` with status 2 without a pak,
//! polls as two button bytes and two signed axes relative to its origin,
//! and an empty port sets the No Device flag (bit 7) of its RX length.

use pinch64_core::{
    Access, Accessory, CONTROLLER_PAK_BYTES, CartridgeImage, ControllerState, ExecutionExit,
    GuestTime, Machine, PhysicalAddress, RunReport, RunRequest, VirtualAddress,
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
fn identify_and_reset_respect_each_receive_count_and_still_recenter() {
    // The PIF counts received bytes. Identify and Reset both return a
    // two-byte device ID and one status byte (libdragon joybus_commands.h).
    let mut machine = machine(2);
    let held = ControllerState {
        buttons: 0x8000,
        x: -35,
        y: 42,
    };
    assert!(machine.set_controller(held));
    assert!(machine.set_extra_controller(1, Some(held)));
    assert!(machine.set_extra_controller(3, Some(held)));
    let mut frame = [0; 64];
    frame[..24].copy_from_slice(&[
        1, 0xc1, 0xff, 0xaa, // short Reset still sets the origin
        1, 4, 0, 0xbb, 0xbb, 0xbb, 0xbb, // long Identify
        1, 4, 0, 0xcc, 0xcc, 0xcc, 0xcc, // empty port
        1, 2, 0, 0xdd, 0xdd, // short Identify after the timeouts
        0xfe,
    ]);
    frame[63] = 1;
    let mut expected = [0; 64];
    expected[..24].copy_from_slice(&[
        1, 1, 0xff, 5, 1, 0x44, 0, 5, 0, 2, 0xbb, 1, 0x84, 0, 0xcc, 0xcc, 0xcc, 0xcc, 1, 2, 0, 5,
        0, 0xfe,
    ]);
    assert_eq!(transfer(&mut machine, frame), expected);
    assert_eq!(machine.last_controller_sample(), None);
    let poll = transfer(&mut machine, every_port(&POLL, 4));
    for (port, axes) in [(0, [0, 0]), (1, [221, 42]), (3, [221, 42])] {
        let start = rx(port, 3, 4);
        assert_eq!(&poll[start..start + 4], &[0x80, 0, axes[0], axes[1]]);
    }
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
    machine.begin_cartridge_polls();
    install(&mut machine, frame);
    run(&mut machine, READ_ISSUE + 1);
    for port in 0..4 {
        let polls = machine.cartridge_polls(port).unwrap();
        assert_eq!(polls.count, 1);
        assert_eq!(polls.first.0, GuestTime::from_ticks(READ_ISSUE));
        assert_eq!(polls.last, polls.first);
    }
    assert_eq!(
        machine.last_controller_sample(),
        Some(GuestTime::from_ticks(READ_ISSUE))
    );
    let mut replay = Machine::new(VirtualAddress(0));
    replay.restore(&machine.snapshot());
    // The observer belongs to the caller, not to the saved machine.
    assert!(replay.cartridge_polls(0).is_none());
    assert_eq!(
        replay.last_cartridge_poll(0),
        machine.last_cartridge_poll(0)
    );
    // Beginning the next window with RD64B in flight must not count its
    // completion again, even after restore. Leave the original window open.
    replay.begin_cartridge_polls();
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
            assert_eq!(
                candidate.last_cartridge_poll(port),
                Some((GuestTime::from_ticks(READ_ISSUE), expected.as_slice()))
            );
        }
    }
    for port in 0..4 {
        assert_eq!(machine.cartridge_polls(port).unwrap().count, 1);
        assert!(replay.cartridge_polls(port).is_none());
    }
    assert_eq!(machine.state_digest(), replay.state_digest());
}

#[test]
fn a_poll_reports_only_received_bytes_after_recenter() {
    let mut machine = machine(3);
    machine.begin_cartridge_polls();
    assert!(machine.set_controller(ControllerState {
        buttons: 0,
        x: 30,
        y: 25,
    }));
    transfer(&mut machine, every_port(&RESET, 3));
    assert_eq!(machine.last_cartridge_poll(0), None);
    assert!(machine.set_controller(ControllerState {
        buttons: 0x8010,
        x: 21,
        y: -7,
    }));
    transfer(&mut machine, every_port(&[1, 3, 1], 3));
    let first_tick = GuestTime::from_ticks(TRANSFER.len() as u64 + READ_ISSUE);
    let first = (first_tick, &[0x80, 0x10, 247][..]);
    assert_eq!(machine.last_cartridge_poll(0), Some(first));
    assert_eq!(machine.last_cartridge_poll(1), None);
    assert_eq!(machine.last_cartridge_poll(4), None);

    // Only the second read reaches port 3. A fifth receive times out.
    // The sentinel is not a controller byte.
    assert!(machine.set_extra_controller(2, Some(ControllerState::default())));
    transfer(&mut machine, every_port(&[1, 5, 1], 5));
    let tick = GuestTime::from_ticks(2 * TRANSFER.len() as u64 + READ_ISSUE);
    assert_eq!(
        machine.last_cartridge_poll(0),
        Some((tick, &[0x80, 0x10, 247, 224][..]))
    );
    let polls = machine.cartridge_polls(0).unwrap();
    assert_eq!(polls.count, 2); // Reset was not a button read.
    assert_eq!(polls.first, first);
    assert_eq!(polls.last, (tick, &[0x80, 0x10, 247, 224][..]));
    let other = machine.cartridge_polls(2).unwrap();
    assert_eq!(other.count, 1);
    assert_eq!(other.first, (tick, &[0; 4][..]));
    assert!(machine.cartridge_polls(1).is_none());
    assert!(machine.cartridge_polls(4).is_none());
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
fn a_displacement_beyond_the_byte_goes_around() {
    // By inference from Nintendo's patents, the controller sends the low byte
    // of the count since Reset. Each value is worked out by hand from the two
    // positions.
    let mut machine = machine(3);
    let hold = |machine: &mut Machine, positions: [(i8, i8); 4]| {
        for (port, (x, y)) in positions.into_iter().enumerate() {
            let state = ControllerState { buttons: 0, x, y };
            assert!(match port {
                0 => machine.set_controller(state),
                _ => machine.set_extra_controller(port, Some(state)),
            });
        }
    };
    let axes = |reply: [u8; 64]| {
        [0, 1, 2, 3].map(|port| [reply[rx(port, 3, 4) + 2], reply[rx(port, 3, 4) + 3]])
    };
    let origins = [(57, 57), (-120, 0), (127, -128), (80, -80)];
    hold(&mut machine, origins);
    transfer(&mut machine, every_port(&RESET, 3));

    hold(&mut machine, [(0, -80), (120, 0), (-128, 127), (-80, 80)]);
    assert_eq!(
        axes(transfer(&mut machine, every_port(&POLL, 4))),
        [
            [0xc7, 0x77], // -57 and -137, which is 119 - 256
            [0xf0, 0x00], // 240
            [0x01, 0xff], // -255, which is 1 - 256, and 255
            [0x60, 0xa0], // -160, which is 96 - 256, and 160
        ]
    );
    // Back at the origin, it is neutral again.
    hold(&mut machine, origins);
    assert_eq!(
        axes(transfer(&mut machine, every_port(&POLL, 4))),
        [[0, 0]; 4]
    );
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
    let frame = foreign_command();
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

#[test]
fn polling_only_port_2_sets_the_sample_time() {
    let mut machine = machine(1);
    assert!(machine.set_extra_controller(
        1,
        Some(ControllerState {
            buttons: 0x0200,
            x: 0,
            y: 0
        })
    ));
    let mut frame = [0; 64];
    frame[1..4].copy_from_slice(&POLL); // The leading 00 skips port 1.
    frame[8] = 0xfe;
    frame[63] = 1;
    let reply = transfer(&mut machine, frame);
    assert_eq!(&reply[4..6], &[0x02, 0]);
    assert_eq!(
        machine.last_controller_sample(),
        Some(GuestTime::from_ticks(READ_ISSUE))
    );
}

#[test]
fn the_digest_tells_extra_controller_state_apart() {
    let held = ControllerState::default();
    let tilted = ControllerState {
        buttons: 0,
        x: 12,
        y: -12,
    };
    // Port number: the same controller in port 2 or port 3.
    let mut second = machine(2);
    let mut third = machine(2);
    assert!(second.set_extra_controller(1, Some(held)));
    assert!(third.set_extra_controller(2, Some(held)));
    assert_ne!(second.state_digest(), third.state_digest());

    // Origin: Reset/Info with the stick in two places, then the same input.
    let mut frame = [0; 64];
    frame[1..4].copy_from_slice(&RESET);
    frame[7] = 0xfe;
    frame[63] = 1;
    let mut centered = machine(2);
    let mut offset = machine(2);
    assert!(centered.set_extra_controller(1, Some(held)));
    assert!(offset.set_extra_controller(1, Some(tilted)));
    transfer(&mut centered, frame);
    transfer(&mut offset, frame);
    assert!(offset.set_extra_controller(1, Some(held)));
    assert_ne!(centered.state_digest(), offset.state_digest());

    // Address error: pak writes with a good and a bad address checksum.
    let mut frame = [0; 64];
    frame[1..6].copy_from_slice(&[35, 1, 3, 0, 0]);
    frame[41] = 0xfe;
    frame[63] = 1;
    let mut good = machine(4);
    let mut bad = machine(4);
    for candidate in [&mut good, &mut bad] {
        assert!(candidate.set_extra_controller(1, Some(held)));
    }
    transfer(&mut good, frame);
    frame[5] = 1;
    transfer(&mut bad, frame);
    // The same port-1 exchange leaves PIF RAM and RDRAM alike, so only the
    // pending port-2 address error tells the states apart.
    let mut frame = [0; 64];
    frame[..3].copy_from_slice(&IDENTIFY);
    frame[6] = 0xfe;
    frame[63] = 1;
    assert_eq!(transfer(&mut good, frame), transfer(&mut bad, frame));
    assert_ne!(good.state_digest(), bad.state_digest());
    // Port 2 reports it on the next Info.
    let mut frame = [0; 64];
    frame[1..4].copy_from_slice(&IDENTIFY);
    frame[7] = 0xfe;
    frame[63] = 1;
    assert_eq!(transfer(&mut good, frame)[6], 2);
    assert_eq!(transfer(&mut bad, frame)[6], 6);
}

/// A frame that an empty port 2 accepts and a controller refuses.
fn foreign_command() -> [u8; 64] {
    let mut frame = [0; 64];
    frame[1..5].copy_from_slice(&[2, 2, 0x42, 0x42]);
    frame[7] = 0xfe;
    frame[63] = 1;
    frame
}

fn assert_read_refused(machine: &mut Machine) {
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
}

#[test]
fn connecting_during_a_dma_configure_refuses_the_next_read() {
    let mut machine = machine(1);
    install(&mut machine, foreign_command());
    run(&mut machine, 6); // WR64B has issued and not committed.
    assert!(machine.set_extra_controller(1, Some(ControllerState::default())));
    run(&mut machine, READ_ISSUE - 6);
    assert_read_refused(&mut machine);
}

#[test]
fn connecting_during_a_pif_word_configure_refuses_the_next_read() {
    const PIF_WORDS: u64 = 4 + 16 * 4;
    for connect in [false, true] {
        let mut program = vec![
            0x3c0b_bfc0, // lui t3, $bfc0 (PIF)
            0x3c08_a480, // lui t0, $a480 (SI)
            0x3c0a_1fc0, // lui t2, $1fc0
            0x354a_07c0, // ori t2, t2, $07c0 (SI PIF RAM address)
        ];
        for (index, bytes) in foreign_command().as_chunks::<4>().0.iter().enumerate() {
            let value = u32::from_be_bytes(*bytes);
            program.extend([
                0x3c09_0000 | (value >> 16),    // lui t1, upper
                0x3529_0000 | (value & 0xffff), // ori t1, t1, lower
                0xad69_07c0 + index as u32 * 4, // sw t1, word(t3)
                0,                              // WR4B completes
            ]);
        }
        program.extend([
            0xad00_0018, // acknowledge WR4B
            0x3409_0280, // ori t1, zero, $280
            0xad09_0000, // sw t1, SI_DRAM_ADDR
            0xad0a_0004, // sw t2, SI_PIF_ADDR_RD64B
            0,
            0,
        ]);
        let mut rom = vec![0; 0x1000 + program.len() * 4];
        rom[..4].copy_from_slice(&[0x80, 0x37, 0x12, 0x40]);
        for (chunk, word) in rom[0x1000..]
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(&program)
        {
            *chunk = word.to_be_bytes();
        }
        let image = CartridgeImage::from_bytes(rom).unwrap();
        let mut machine = Machine::load_cartridge_test_program(image, ENTRY).unwrap();
        // The last word, with the configure bit, has issued.
        run(&mut machine, PIF_WORDS - 1);
        if connect {
            assert!(machine.set_extra_controller(1, Some(ControllerState::default())));
        }
        run(&mut machine, 4);
        if connect {
            assert_read_refused(&mut machine);
        } else {
            run(&mut machine, 2);
            let reply = machine.observe_bytes(PhysicalAddress(REPLY), 8).unwrap();
            assert_eq!(reply, &[0, 2, 0x82, 0x42, 0x42, 0, 0, 0xfe]);
        }
    }
}

#[test]
fn a_refused_configure_has_its_own_digest() {
    let held = Some(ControllerState::default());
    let mut refused = machine(1);
    install(&mut refused, foreign_command());
    // The same bytes written without the configure bit leave no layout and
    // would round-trip raw, so only the refusal tells the states apart.
    let mut plain = machine(1);
    let mut unconfigured = foreign_command();
    unconfigured[63] = 0;
    install(&mut plain, unconfigured);
    for candidate in [&mut refused, &mut plain] {
        run(candidate, 6);
        assert!(candidate.set_extra_controller(1, held));
        run(candidate, READ_ISSUE - 6);
    }
    plain
        .record_test_write(PhysicalAddress(FRAME + 63), 1)
        .unwrap();
    assert_eq!(
        refused.observe_bytes(PhysicalAddress(FRAME), 64),
        plain.observe_bytes(PhysicalAddress(FRAME), 64)
    );
    assert_ne!(refused.state_digest(), plain.state_digest());
    assert_read_refused(&mut refused);
    run(&mut plain, 1);
}

#[test]
fn only_a_later_configure_clears_a_refused_one() {
    const SECOND: u32 = 0x240;
    let program = [
        &TRANSFER[..8],
        &[
            0x3409_0000 | SECOND, // ori t1, zero, second request
            0xad09_0000,          // sw t1, SI_DRAM_ADDR
            0xad0a_0010,          // sw t2, WR64B
            0,
            0xad00_0018, // acknowledge the completed WR64B
        ],
        &TRANSFER[8..],
    ]
    .concat();
    let mut rom = vec![0; 0x1000 + program.len() * 4];
    rom[..4].copy_from_slice(&[0x80, 0x37, 0x12, 0x40]);
    for (chunk, word) in rom[0x1000..]
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .zip(&program)
    {
        *chunk = word.to_be_bytes();
    }
    for configure in [0, 1] {
        let image = CartridgeImage::from_bytes(rom.clone()).unwrap();
        let mut machine = Machine::load_cartridge_test_program(image, ENTRY).unwrap();
        install(&mut machine, foreign_command());
        let mut identify = [0; 64];
        identify[..3].copy_from_slice(&IDENTIFY);
        identify[6] = 0xfe;
        identify[63] = configure;
        for (offset, byte) in identify.into_iter().enumerate() {
            machine
                .record_test_write(PhysicalAddress(SECOND + offset as u32), byte)
                .unwrap();
        }
        run(&mut machine, 6);
        assert!(machine.set_extra_controller(1, Some(ControllerState::default())));
        run(&mut machine, READ_ISSUE + 5 - 6);
        if configure == 0 {
            assert_read_refused(&mut machine);
        } else {
            run(&mut machine, 3);
            let reply = machine.observe_bytes(PhysicalAddress(REPLY), 7).unwrap();
            assert_eq!(reply, &[1, 3, 0, 5, 0, 2, 0xfe]);
        }
    }
}

#[test]
fn a_plain_pif_word_write_keeps_a_refused_configure() {
    // Rewrite the first word unchanged, without the configure bit.
    let rewrite = [
        0x3c0b_bfc0, // lui t3, $bfc0 (PIF)
        0x3c09_0002, // lui t1, $0002
        0x3529_0242, // ori t1, t1, $0242
        0xad69_07c0, // sw t1, first PIF RAM word
        0,           // WR4B completes
        0xad00_0018, // acknowledge it
    ];
    let program = [&TRANSFER[..8], &rewrite, &TRANSFER[8..]].concat();
    let mut rom = vec![0; 0x1000 + program.len() * 4];
    rom[..4].copy_from_slice(&[0x80, 0x37, 0x12, 0x40]);
    for (chunk, word) in rom[0x1000..]
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .zip(&program)
    {
        *chunk = word.to_be_bytes();
    }
    let image = CartridgeImage::from_bytes(rom).unwrap();
    let mut machine = Machine::load_cartridge_test_program(image, ENTRY).unwrap();
    install(&mut machine, foreign_command());
    run(&mut machine, 6);
    assert!(machine.set_extra_controller(1, Some(ControllerState::default())));
    run(&mut machine, READ_ISSUE + rewrite.len() as u64 - 6);
    assert_read_refused(&mut machine);
}

#[test]
fn connecting_after_a_configure_commits_refuses_the_next_read() {
    let mut machine = machine(1);
    install(&mut machine, foreign_command());
    run(&mut machine, 8); // The configure has committed.
    assert!(machine.set_extra_controller(1, Some(ControllerState::default())));
    run(&mut machine, READ_ISSUE - 8);
    assert_read_refused(&mut machine);
}

/// One packet on port `port` (0 for port 1): the channels before it are
/// skipped with zero bytes, as libdragon addresses a single port.
fn on_port(port: usize, packet: &[u8], reply_bytes: usize) -> ([u8; 64], usize) {
    let mut frame = [0; 64];
    let at = port + packet.len();
    frame[port..at].copy_from_slice(packet);
    frame[at..at + reply_bytes].fill(0xff);
    frame[at + reply_bytes] = 0xfe;
    frame[63] = 1;
    (frame, at)
}

/// Run one packet on `port` and return its RX length byte and reply.
fn port_exchange(
    machine: &mut Machine,
    port: usize,
    packet: &[u8],
    reply_bytes: usize,
) -> (u8, Vec<u8>) {
    let (frame, at) = on_port(port, packet, reply_bytes);
    let reply = transfer(machine, frame);
    (reply[port + 1], reply[at..at + reply_bytes].to_vec())
}

/// A 35-byte accessory write of 32 equal bytes to a checksummed address.
fn fill_write(address: u16, fill: u8) -> [u8; 37] {
    let mut packet = [fill; 37];
    packet[..3].copy_from_slice(&[35, 1, 3]);
    packet[3..5].copy_from_slice(&address.to_be_bytes());
    packet
}

// libdragon `joybus_accessory_calculate_addr_checksum` and
// `joybus_accessory_calculate_data_crc` (src/joybus/joybus_accessory.c,
// public domain): 0x0200 is 0x0219 and 0xc000 is 0xc01b. Its CRC8
// (polynomial 0x85, MSB first, eight zero bits appended), run separately,
// gives 0xd1 for 32 bytes of 0x5a; it also reproduces the pinned 0xeb for
// 32 bytes of 0x01 and 0x33 for the bytes 0 through 31.
const BLOCK: u16 = 0x0219;
const MOTOR: u16 = 0xc01b;

#[test]
fn ports_2_to_4_carry_their_own_paks() {
    let mut machine = machine(18);
    let held = ControllerState::default();
    for port in 1..=3 {
        assert!(machine.set_extra_controller(port, Some(held)));
    }
    let data: [u8; 32] = std::array::from_fn(|i| i as u8);
    let mut contents = Box::new([0; CONTROLLER_PAK_BYTES]);
    contents[0x200..0x220].copy_from_slice(&data);
    assert!(machine.set_extra_pak(1, Some(Accessory::ControllerPak(contents))));
    assert!(machine.set_extra_pak(3, Some(Accessory::RumblePak)));
    assert_eq!(machine.extra_rumble_motor(3), Some(false));
    assert_eq!(machine.extra_rumble_motor(1), None);
    assert_eq!(machine.extra_controller_pak(2), None);
    assert_eq!(machine.cartridge_controller_pak(), None);

    // Status: pak inserted and newly inserted (CONT_CARD_ON | CONT_CARD_PULL)
    // once, then only inserted; no pak reports 2 (CONT_CARD_PULL alone).
    let reply = transfer(&mut machine, every_port(&IDENTIFY, 3));
    for (port, status) in [2, 3, 2, 3].into_iter().enumerate() {
        let at = rx(port, 3, 3);
        assert_eq!(&reply[at..at + 3], &[5, 0, status], "port {}", port + 1);
    }
    let reply = transfer(&mut machine, every_port(&IDENTIFY, 3));
    for (port, status) in [2, 1, 2, 1].into_iter().enumerate() {
        let at = rx(port, 3, 3);
        assert_eq!(&reply[at..at + 3], &[5, 0, status], "port {}", port + 1);
    }

    // Port 2 reads and writes its Controller Pak.
    let read = [3, 33, 2, 0x02, 0x19];
    let (flags, reply) = port_exchange(&mut machine, 1, &read, 33);
    assert_eq!(flags, 33);
    assert_eq!(reply[..32], data);
    assert_eq!(reply[32], 0x33);
    assert_eq!(
        port_exchange(&mut machine, 1, &fill_write(BLOCK, 0x5a), 1).1,
        [0xd1]
    );
    assert_eq!(
        machine.extra_controller_pak(1).unwrap()[0x200..0x220],
        [0x5a; 32]
    );
    // Port 3 has no pak: zero data and the complemented CRC.
    let (_, reply) = port_exchange(&mut machine, 2, &read, 33);
    assert_eq!(reply, [[0; 32].as_slice(), &[0xff]].concat());
    // Port 4's Rumble Pak runs its motor; port 1 has no accessory.
    assert_eq!(
        port_exchange(&mut machine, 3, &fill_write(MOTOR, 1), 1).1,
        [0xeb]
    );
    assert_eq!(machine.extra_rumble_motor(3), Some(true));
    assert_eq!(machine.cartridge_rumble_motor(), None);

    // Unplugging port 4's controller stops its motor, which stays stopped
    // when it is plugged back in.
    let running = machine.state_digest();
    assert!(machine.set_extra_controller(3, None));
    assert_eq!(machine.extra_rumble_motor(3), Some(false));
    assert_ne!(machine.state_digest(), running);
    assert!(machine.set_extra_controller(3, Some(held)));
    assert_eq!(machine.extra_rumble_motor(3), Some(false));
    assert_eq!(port_exchange(&mut machine, 3, &IDENTIFY, 3).1, [5, 0, 3]);
    assert_eq!(
        port_exchange(&mut machine, 3, &fill_write(MOTOR, 1), 1).1,
        [0xeb]
    );
    assert_eq!(machine.extra_rumble_motor(3), Some(true));

    // A restore brings back every slot.
    let mut replay = Machine::new(VirtualAddress(0));
    replay.restore(&machine.snapshot());
    assert_eq!(replay.state_digest(), machine.state_digest());
    assert_eq!(replay.extra_rumble_motor(3), Some(true));
    assert_eq!(
        replay.extra_controller_pak(1).unwrap()[0x200..0x220],
        [0x5a; 32]
    );

    // An unplugged controller keeps its Pak; the port answers no device
    // meanwhile, and the Pak answers again once the controller is back.
    assert!(machine.set_extra_controller(1, None));
    assert_eq!(port_exchange(&mut machine, 1, &read, 33).0, 0x80 | 33);
    assert!(machine.extra_controller_pak(1).is_some());
    assert!(machine.set_extra_controller(1, Some(held)));
    // The controller powers up with the Pak in place, so the Pak reports its
    // insertion again and answers as absent until a status request (as ares
    // `Gamepad::connect` latches it).
    let (_, reply) = port_exchange(&mut machine, 1, &read, 33);
    assert_eq!(reply, [[0; 32].as_slice(), &[0xff]].concat());
    assert_eq!(port_exchange(&mut machine, 1, &IDENTIFY, 3).1, [5, 0, 3]);
    assert_eq!(port_exchange(&mut machine, 1, &IDENTIFY, 3).1, [5, 0, 1]);
    let (_, reply) = port_exchange(&mut machine, 1, &read, 33);
    assert_eq!(reply[..32], [0x5a; 32]);
    // Updating a connected controller's input does not.
    assert!(machine.set_extra_controller(
        1,
        Some(ControllerState {
            buttons: 0x8000,
            x: 0,
            y: 0
        })
    ));
    assert_eq!(port_exchange(&mut machine, 1, &IDENTIFY, 3).1, [5, 0, 1]);

    // Removing the Pak empties the slot.
    assert!(machine.set_extra_pak(1, None));
    assert_eq!(machine.extra_controller_pak(1), None);
    let (_, reply) = port_exchange(&mut machine, 1, &read, 33);
    assert_eq!(reply[32], 0xff);
    assert_eq!(machine.last_controller_sample(), None);
}

#[test]
fn extra_paks_change_the_digest_and_refuse_other_ports() {
    let mut machine = machine(1);
    let empty = machine.state_digest();
    assert!(!machine.set_extra_pak(0, Some(Accessory::RumblePak)));
    assert!(!machine.set_extra_pak(4, Some(Accessory::RumblePak)));
    assert_eq!(machine.state_digest(), empty);
    assert!(machine.set_extra_pak(2, Some(Accessory::RumblePak)));
    let rumble = machine.state_digest();
    assert_ne!(rumble, empty);
    let blank = Box::new([0; CONTROLLER_PAK_BYTES]);
    assert!(machine.set_extra_pak(2, Some(Accessory::ControllerPak(blank))));
    assert_ne!(machine.state_digest(), rumble);
    assert!(machine.set_extra_pak(2, None));
    assert_eq!(machine.state_digest(), empty);
    // The same accessory in another slot is another state.
    assert!(machine.set_extra_pak(1, Some(Accessory::RumblePak)));
    let second = machine.state_digest();
    assert!(machine.set_extra_pak(1, None));
    assert!(machine.set_extra_pak(2, Some(Accessory::RumblePak)));
    assert_ne!(machine.state_digest(), second);
    // A direct-load diagnostic has no Pak slots.
    let mut diagnostic = Machine::new(VirtualAddress(0));
    assert!(!diagnostic.set_extra_pak(1, Some(Accessory::RumblePak)));
}

/// Configure `configured`, then write `rewrite` without the configure bit
/// and stop before its RD64B issues.
fn rewrite_after_configure(machine: &mut Machine, configured: [u8; 64], rewrite: [u8; 64]) {
    transfer(machine, configured);
    install(machine, rewrite);
    run(machine, READ_ISSUE);
}

#[test]
fn an_all_zero_rewrite_after_a_configure_reads_back_unchanged() {
    // The SM5 PIF keeps the configured channel offsets and reads each TX
    // and RX length again at a read. `00 00` sends and receives nothing,
    // so PIF RAM reads back as written and no input is sampled. See the
    // pinned SM5 cmodel, joybusTransferChannel and joybusCopySendCount.
    let mut machine = machine(3);
    assert!(machine.set_extra_controller(1, Some(ControllerState::default())));
    rewrite_after_configure(&mut machine, every_port(&POLL, 4), [0; 64]);
    let sampled = machine.last_controller_sample();
    assert_eq!(sampled, Some(GuestTime::from_ticks(READ_ISSUE)));
    run(&mut machine, 3);
    assert_eq!(
        machine.observe_bytes(PhysicalAddress(REPLY), 64),
        Some(&[0; 64][..])
    );
    assert_eq!(machine.last_controller_sample(), sampled);

    // The same offsets stay prepared: a frame that only restores the
    // packets, still without the configure bit, polls again.
    let mut again = every_port(&POLL, 4);
    again[63] = 0;
    let reply = transfer(&mut machine, again);
    assert_eq!(&reply[rx(0, 3, 4)..rx(0, 3, 4) + 4], &[0; 4]);
    assert_eq!(
        machine.last_controller_sample(),
        Some(GuestTime::from_ticks(
            2 * TRANSFER.len() as u64 + READ_ISSUE
        ))
    );
}

#[test]
fn a_read_takes_the_lengths_now_at_each_prepared_offset() {
    // Identify prepares packets of 3 + 3 bytes. A raw rewrite puts a poll
    // with a four-byte reply at the same offsets, reaching into each
    // port's trailing NOP, and the read runs it.
    let mut machine = machine(2);
    assert!(machine.set_extra_controller(
        1,
        Some(ControllerState {
            buttons: 0x0200,
            x: 0,
            y: 0
        })
    ));
    let configured = every_port(&IDENTIFY, 3);
    let mut rewrite = configured;
    for port in 0..4 {
        let start = rx(port, 3, 3) - 3;
        rewrite[start..start + 3].copy_from_slice(&POLL);
    }
    rewrite[63] = 0;
    rewrite_after_configure(&mut machine, configured, rewrite);
    run(&mut machine, 3);
    let reply = machine.observe_bytes(PhysicalAddress(REPLY), 64).unwrap();
    let at = |port| rx(port, 3, 3);
    assert_eq!(&reply[at(0)..at(0) + 4], &[0; 4]);
    assert_eq!(&reply[at(1)..at(1) + 4], &[0x02, 0, 0, 0]);
    // Ports 3 and 4 are empty: No Device in the RX length, data kept. The
    // last reply now covers the end marker.
    for (port, kept) in [(2, [0xff; 4]), (3, [0xff, 0xff, 0xff, 0xfe])] {
        assert_eq!(reply[at(port) - 2], 0x84);
        assert_eq!(reply[at(port)..at(port) + 4], kept);
    }
}

#[test]
fn a_counted_line_reset_uses_the_live_tx_flag_before_reading_rx() {
    // Pinned SM5 joybusCopySendCount returns before joybusCopyRecvCount.
    // Port 1's apparent receive would overlap the next packet if decoded.
    // The other prepared offsets still run, including the connected port 2.
    let mut machine = machine(2);
    assert!(machine.set_extra_controller(1, Some(ControllerState::default())));
    let configured = every_port(&IDENTIFY, 3);
    let mut rewrite = configured;
    rewrite[1..7].copy_from_slice(&[0x41, 0xff, 1, 0xa1, 0xa2, 0xa3]);
    rewrite[63] = 0;
    rewrite_after_configure(&mut machine, configured, rewrite);
    run(&mut machine, 3);
    let mut expected = rewrite;
    expected[11..14].copy_from_slice(&[5, 0, 2]);
    expected[16] = 0x83;
    expected[23] = 0x83;
    assert_eq!(
        machine.observe_bytes(PhysicalAddress(REPLY), 64),
        Some(&expected[..])
    );
    assert_eq!(machine.last_controller_sample(), None);
}

#[test]
fn a_rewrite_the_model_does_not_cover_stops_before_the_read() {
    // A receive with no command byte and a packet that now overlaps
    // the next prepared one are left unqualified.
    let configured = every_port(&IDENTIFY, 3);
    let start = rx(0, 3, 3) - 3;
    let mut receive_only = configured;
    receive_only[start..start + 2].copy_from_slice(&[0, 3]);
    let mut overlapping = configured;
    overlapping[start + 1] = 9; // Reaches into port 2's packet.
    for mut rewrite in [receive_only, overlapping] {
        rewrite[63] = 0;
        let mut machine = machine(2);
        rewrite_after_configure(&mut machine, configured, rewrite);
        assert_read_refused(&mut machine);
    }
}

/// A port-1 frame: `packet` at `start`, its reply bytes filled with `ff`,
/// then the end marker.
fn port_1_frame(start: usize, packet: &[u8], reply_bytes: usize, configure: bool) -> [u8; 64] {
    let mut frame = [0; 64];
    frame[..start].fill(0xff);
    frame[start..start + packet.len()].copy_from_slice(packet);
    let end = start + packet.len() + reply_bytes;
    frame[start + packet.len()..end].fill(0xff);
    if end < 63 {
        frame[end] = 0xfe;
    }
    frame[63] = u8::from(configure);
    frame
}

#[test]
fn a_long_poll_times_out_after_four_bytes_and_preserves_the_tail() {
    // SM5 receives a byte at a time. The standard controller stops
    // after two button bytes and two signed axes. Even the largest
    // receive ending immediately before the control byte leaves its
    // unwritten suffix in PIF RAM.
    for len in [5, 60] {
        let mut machine = machine(2);
        let mut request = port_1_frame(0, &[1, len | 0xc0, 1], usize::from(len), false);
        request[3..3 + usize::from(len)].fill(0xa7);
        rewrite_after_configure(&mut machine, port_1_frame(0, &POLL, 4, true), request);
        assert!(machine.set_controller(ControllerState {
            buttons: 0x8020,
            x: -7,
            y: 45,
        }));
        run(&mut machine, 1);
        assert_eq!(
            machine.last_controller_sample(),
            Some(GuestTime::from_ticks(TRANSFER.len() as u64 + READ_ISSUE))
        );
        let mut expected = request;
        expected[1] = len | 0x40;
        expected[3..7].copy_from_slice(&[0x80, 0x20, 0xf9, 45]);
        let mut replay = Machine::new(VirtualAddress(0));
        replay.restore(&machine.snapshot());
        for candidate in [&mut machine, &mut replay] {
            assert!(candidate.set_controller(ControllerState::default()));
            run(candidate, 2);
            assert_eq!(
                candidate.observe_bytes(PhysicalAddress(REPLY), 64),
                Some(&expected[..])
            );
        }
    }
}

#[test]
fn a_long_poll_distinguishes_timeout_from_no_device_and_keeps_later_ports() {
    let mut machine = machine(1);
    assert!(machine.set_extra_controller(
        2,
        Some(ControllerState {
            buttons: 0x4000,
            x: 1,
            y: -1,
        })
    ));
    let frame = every_port(&[1, 5, 1], 5);
    let reply = transfer(&mut machine, frame);
    let mut expected = frame;
    expected[63] = 0;
    for (port, flags) in [0x45, 0x85, 0x45, 0x85].into_iter().enumerate() {
        expected[rx(port, 3, 5) - 2] = flags;
    }
    expected[4..8].fill(0);
    expected[22..26].copy_from_slice(&[0x40, 0, 1, 0xff]);
    assert_eq!(reply, expected);
}

#[test]
fn a_rewrite_runs_only_at_the_offsets_the_configure_prepared() {
    // A re-parse of each rewrite would find an Identify and answer it. The
    // PIF instead keeps what the configure prepared, so none of these
    // runs and PIF RAM reads back exactly as written.
    let identify_at_0 = port_1_frame(0, &IDENTIFY, 3, false);
    let mut skip_then_end = [0; 64];
    skip_then_end[1] = 0xfe; // Channel 0 skipped, parsing ends.
    skip_then_end[63] = 1;
    let mut line_reset = [0; 64];
    line_reset[0] = 0xfd;
    line_reset[1] = 0xfe;
    line_reset[63] = 1;
    for (configured, rewrite) in [
        // Offset 0 now holds a NOP byte, whose bit 7 skips the channel.
        (
            port_1_frame(0, &IDENTIFY, 3, true),
            port_1_frame(1, &IDENTIFY, 3, false),
        ),
        (skip_then_end, identify_at_0),
        (line_reset, identify_at_0),
    ] {
        let mut machine = machine(2);
        rewrite_after_configure(&mut machine, configured, rewrite);
        run(&mut machine, 3);
        assert_eq!(
            machine.observe_bytes(PhysicalAddress(REPLY), 64),
            Some(&rewrite[..])
        );
    }
}

#[test]
fn an_idle_header_clears_its_rx_flags() {
    // SM5 clears RX bits 7 and 6 in PIF RAM for a channel it does not skip,
    // before it sends or receives anything.
    let mut rewrite = [0; 64];
    rewrite[1] = 0xc0;
    let mut machine = machine(2);
    rewrite_after_configure(&mut machine, port_1_frame(0, &IDENTIFY, 3, true), rewrite);
    run(&mut machine, 3);
    assert_eq!(
        machine.observe_bytes(PhysicalAddress(REPLY), 64),
        Some(&[0; 64][..])
    );
}

#[test]
fn a_rewritten_packet_must_end_before_the_control_byte() {
    // Identify prepared to end at byte 62. A four-byte reply would reach
    // the control byte, which the model leaves unqualified.
    let configured = port_1_frame(57, &IDENTIFY, 3, true);
    let mut rewrite = configured;
    rewrite[58] = 4;
    rewrite[63] = 0;
    let mut machine = machine(2);
    rewrite_after_configure(&mut machine, configured, rewrite);
    assert_read_refused(&mut machine);
}
