// SPDX-License-Identifier: GPL-3.0-or-later

use pinch64_core::{
    Access, CartridgeImage, ControllerState, EepromActivity, ExecutionExit, GuestTime, Machine,
    PhysicalAddress, RunReport, RunRequest, VirtualAddress,
};

const ENTRY: VirtualAddress = VirtualAddress(0xffff_ffff_b000_1000);
const FRAME: u32 = 0x200;
const REPLY: u32 = 0x280;

fn cartridge(words: &[u32]) -> CartridgeImage {
    let mut bytes = vec![0; 0x1000 + words.len() * 4];
    bytes[..4].copy_from_slice(&[0x80, 0x37, 0x12, 0x40]);
    for (chunk, word) in bytes[0x1000..].as_chunks_mut::<4>().0.iter_mut().zip(words) {
        *chunk = word.to_be_bytes();
    }
    CartridgeImage::from_bytes(bytes).unwrap()
}

fn frame(machine: &mut Machine, packet: &[u8]) {
    let mut bytes = [0xff; 64];
    bytes[..4].fill(0); // Skip controller channels 0–3.
    bytes[4..4 + packet.len()].copy_from_slice(packet);
    bytes[4 + packet.len()] = 0xfe;
    bytes[63] = 1;
    write_frame(machine, bytes);
}

fn write_frame(machine: &mut Machine, bytes: [u8; 64]) {
    for (offset, byte) in bytes.into_iter().enumerate() {
        machine
            .record_test_write(PhysicalAddress(FRAME + offset as u32), byte)
            .unwrap();
    }
}

fn run(machine: &mut Machine, instruction_budget: u64) {
    assert_eq!(
        machine.run(RunRequest {
            instruction_budget,
            stop_at: None,
            event_at: None,
        }),
        RunReport {
            exit: ExecutionExit::BudgetExhausted,
            retired: instruction_budget,
        }
    );
}

// A single packet transfer using documented SI registers. The nop after
// each DMA leaves two guest ticks, the established diagnostic SI model.
const TRANSFER: [u32; 13] = [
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
];
const PROGRAM_WAIT: [u32; 5] = [
    0x3c0b_0002, // lui t3, 2
    0x356b_dc6c, // ori t3, t3, $dc6c (187500)
    0x256b_ffff, // addiu t3, t3, -1
    0x1560_fffe, // bnez t3, -2
    0,           // nop in delay slot
];
const PROGRAM_WAIT_TICKS: u64 = 2 + 3 * 187_500;

const REPEAT_READ: [u32; 4] = [
    0x3409_0280, // ori t1, zero, $280
    0xad09_0000, // sw t1, SI_DRAM_ADDR
    0xad0a_0004, // sw t2, SI_PIF_ADDR_RD64B
    0,           // nop
];

#[test]
fn framed_packets_to_absent_joybus_channels_report_no_device() {
    let mut machine = Machine::load_cartridge_test_program(cartridge(&TRANSFER), ENTRY).unwrap();
    let mut request = [0xff; 64];
    request[..26].copy_from_slice(&[
        1, 3, 0, 0xa0, 0xa1, 0xa2, // port 1 identify
        2, 0x42, 0x42, 0x99, 0xb1, 0xb2, // port 2 arbitrary command with stale flags
        0,    // skip port 3
        1, 1, 0x6b, 0xd1, // port 4 arbitrary command
        3, 2, 0xc1, 0xc2, 0xc3, 0xe1, 0xe2, // absent cartridge serial device
        0xfe, 0xf1, // end marker and sentinel
    ]);
    request[63] = 1;
    write_frame(&mut machine, request);
    run(&mut machine, 12);
    assert_eq!(
        machine.observe_bytes(PhysicalAddress(REPLY), 64),
        Some(&[0; 64][..])
    );
    let mut replay = Machine::new(VirtualAddress(0));
    replay.restore(&machine.snapshot());

    // PIF RX flags are cleared before each live handshake. The absent
    // channels set only No Device and leave their response buffers intact.
    let mut expected = request;
    expected[3..6].copy_from_slice(&[5, 0, 2]);
    expected[7] = 0x82;
    expected[14] = 0x81;
    expected[18] = 0x82;
    expected[63] = 0;
    for candidate in [&mut machine, &mut replay] {
        run(candidate, 1);
        assert_eq!(
            candidate.observe_bytes(PhysicalAddress(REPLY), 64),
            Some(expected.as_slice())
        );
        assert_eq!(candidate.last_controller_sample(), None);
        assert_eq!(candidate.cartridge_eeprom(), None);
    }
    assert_eq!(machine.state_digest(), replay.state_digest());
}

#[test]
fn cartridge_si_dma_round_trips_raw_bytes_without_configuring_joybus() {
    let mut machine =
        Machine::load_cartridge_test_program_with_eeprom(cartridge(&TRANSFER), ENTRY, [0x5a; 512])
            .unwrap();
    let mut request = std::array::from_fn(|offset| 0xef ^ offset as u8);
    request[0] = 0xfd; // A line reset when a frame is configured.
    request[63] = 0;
    write_frame(&mut machine, request);

    run(&mut machine, 6);
    let mut replay = Machine::new(VirtualAddress(0));
    replay.restore(&machine.snapshot());
    for candidate in [&mut machine, &mut replay] {
        run(candidate, 6);
        assert_eq!(candidate.observe_cpu().register(2), Some(0x1000));
        assert_eq!(
            candidate.observe_bytes(PhysicalAddress(REPLY), 64),
            Some(&[0; 64][..])
        );
        run(candidate, 1);
        assert_eq!(
            candidate.observe_bytes(PhysicalAddress(REPLY), 64),
            Some(request.as_slice())
        );
        assert_eq!(candidate.last_controller_sample(), None);
        assert_eq!(candidate.cartridge_eeprom(), Some(&[0x5a; 512]));
    }
    assert_eq!(machine.state_digest(), replay.state_digest());
}

#[test]
fn cartridge_si_dma_keeps_configured_joybus_layout_when_control_is_zero() {
    let program = [&TRANSFER[..9], &TRANSFER, &TRANSFER].concat();
    let mut machine = Machine::load_cartridge_test_program(cartridge(&program), ENTRY).unwrap();
    let mut request = [0; 64];
    request[..8].copy_from_slice(&[1, 4, 1, 0x55, 0x55, 0x55, 0x55, 0xfe]);
    request[63] = 1;
    write_frame(&mut machine, request);
    run(&mut machine, 9);

    request[63] = 0;
    write_frame(&mut machine, request);
    assert!(machine.set_controller(ControllerState {
        buttons: 0x8511,
        x: 127,
        y: -119
    }));
    run(&mut machine, 11);
    assert_eq!(machine.last_controller_sample(), None);
    run(&mut machine, 2);
    request[3..7].copy_from_slice(&[0x85, 0x11, 127, 137]);
    assert_eq!(
        machine.observe_bytes(PhysicalAddress(REPLY), 64),
        Some(request.as_slice())
    );
    assert_eq!(
        machine.last_controller_sample(),
        Some(GuestTime::from_ticks(20))
    );

    // A raw write may change the byte at a prepared offset. The PIF reads
    // the TX header again there: `fe` has bit 7 set, which skips the
    // channel, so the read leaves PIF RAM and input alone. See the pinned
    // SM5 cmodel (joybusCopySendCount) and ares joyRun.
    request[0] = 0xfe;
    write_frame(&mut machine, request);
    run(&mut machine, 13);
    assert_eq!(
        machine.observe_bytes(PhysicalAddress(REPLY), 64),
        Some(request.as_slice())
    );
    assert_eq!(
        machine.last_controller_sample(),
        Some(GuestTime::from_ticks(20))
    );
}

#[test]
fn cartridge_can_discover_controller_ports_and_eeprom_in_one_frame() {
    let program = [TRANSFER.as_slice(), &REPEAT_READ].concat();
    for has_eeprom in [false, true] {
        let image = cartridge(&program);
        let mut machine = if has_eeprom {
            Machine::load_cartridge_test_program_with_eeprom(image, ENTRY, [0; 512]).unwrap()
        } else {
            Machine::load_cartridge_test_program(image, ENTRY).unwrap()
        };
        let mut request = [0; 64];
        // Libultra packs each controller request with a leading and trailing NOP.
        for command in request[..32].as_chunks_mut::<8>().0 {
            *command = [0xff, 1, 3, 0, 0xff, 0xff, 0xff, 0xff];
        }
        request[32..39].copy_from_slice(&[1, 3, 0, 0xff, 0xff, 0xff, 0xfe]);
        request[63] = 1;
        write_frame(&mut machine, request);

        for ticks in [13, 4] {
            run(&mut machine, ticks);
            let reply = machine.observe_bytes(PhysicalAddress(REPLY), 64).unwrap();
            assert_eq!(&reply[4..7], &[0x05, 0, 0x02]);
            for rx in [10, 18, 26] {
                assert_eq!(reply[rx], 0x83);
                assert_eq!(&reply[rx + 2..rx + 5], &[0xff; 3]);
            }
            let save_rx = if has_eeprom { 3 } else { 0x83 };
            assert_eq!(reply[33], save_rx);
            let save_reply = if has_eeprom { [0, 0x80, 0] } else { [0xff; 3] };
            assert_eq!(&reply[35..38], &save_reply);
            assert_eq!(reply[63], 0);
        }
    }
}

#[test]
fn controller_reset_info_latches_origin_at_read_issue_and_restores_it() {
    // The pinned libdragon boot uses these four consecutive Reset/Info
    // commands. Nintendo osContReset makes the current stick position neutral.
    let program = TRANSFER.repeat(2);
    let mut machine = Machine::load_cartridge_test_program(cartridge(&program), ENTRY).unwrap();
    let mut reset = [0; 64];
    for packet in reset[..24].as_chunks_mut::<6>().0 {
        *packet = [1, 3, 0xff, 0, 0, 0];
    }
    reset[24] = 0xfe;
    reset[63] = 1;
    write_frame(&mut machine, reset);
    assert!(machine.set_controller(ControllerState {
        buttons: 0,
        x: -9,
        y: 7
    }));
    run(&mut machine, 11);
    let before_read = machine.snapshot();

    assert!(machine.set_controller(ControllerState {
        buttons: 0,
        x: 30,
        y: -25
    }));
    run(&mut machine, 1);
    assert_eq!(machine.last_controller_sample(), None);
    assert_eq!(
        machine.observe_bytes(PhysicalAddress(REPLY), 64),
        Some(&[0; 64][..])
    );
    let mut replay = Machine::new(VirtualAddress(0));
    replay.restore(&machine.snapshot());

    let mut alternate = Machine::new(VirtualAddress(0));
    alternate.restore(&before_read);
    assert!(alternate.set_controller(ControllerState {
        buttons: 0,
        x: 26,
        y: -21
    }));
    run(&mut alternate, 1);

    let mut expected = reset;
    expected[3..6].copy_from_slice(&[5, 0, 2]);
    for index in [7, 13, 19] {
        expected[index] = 0x83;
    }
    expected[63] = 0;
    let sample = ControllerState {
        buttons: 0x8511,
        x: 36,
        y: -11,
    };
    for candidate in [&mut machine, &mut replay, &mut alternate] {
        assert!(candidate.set_controller(sample));
        run(candidate, 1);
        assert_eq!(
            candidate.observe_bytes(PhysicalAddress(REPLY), 64),
            Some(expected.as_slice())
        );
    }
    assert_eq!(machine.state_digest(), replay.state_digest());
    assert_ne!(machine.state_digest(), alternate.state_digest());

    let mut poll = [0; 64];
    poll[..3].copy_from_slice(&[1, 4, 1]);
    poll[7] = 0xfe;
    poll[63] = 1;
    for (candidate, expected_axes) in [
        (&mut machine, [6, 14]),
        (&mut replay, [6, 14]),
        (&mut alternate, [10, 10]),
    ] {
        write_frame(candidate, poll);
        run(candidate, TRANSFER.len() as u64);
        let reply = candidate
            .observe_bytes(PhysicalAddress(REPLY + 3), 4)
            .unwrap();
        assert_eq!(&reply[..2], &[0x85, 0x11]);
        assert_eq!(&reply[2..], &expected_axes);
    }
    assert_eq!(machine.state_digest(), replay.state_digest());
}

#[test]
fn controller_displacement_outside_the_wire_byte_stops_before_the_poll() {
    let program = TRANSFER.repeat(3);
    let mut machine = Machine::load_cartridge_test_program(cartridge(&program), ENTRY).unwrap();
    let mut request = [0; 64];
    request[..3].copy_from_slice(&[1, 3, 0xff]);
    request[6] = 0xfe;
    request[63] = 1;
    write_frame(&mut machine, request);
    assert!(machine.set_controller(ControllerState {
        buttons: 0,
        x: -120,
        y: 0
    }));
    run(&mut machine, TRANSFER.len() as u64);

    request[..3].copy_from_slice(&[1, 2, 1]);
    request[5] = 0xfe;
    request[6] = 0;
    write_frame(&mut machine, request);
    assert!(machine.set_controller(ControllerState {
        buttons: 0x8511,
        x: 120,
        y: 0
    }));
    run(&mut machine, TRANSFER.len() as u64);
    assert_eq!(
        machine.observe_bytes(PhysicalAddress(REPLY + 3), 2),
        Some(&[0x85, 0x11][..])
    );
    let previous_sample = machine.last_controller_sample();
    assert!(previous_sample.is_some());

    request[..3].copy_from_slice(&[1, 4, 1]);
    request[5] = 0;
    request[7] = 0xfe;
    write_frame(&mut machine, request);
    assert!(machine.set_controller(ControllerState {
        buttons: 0,
        x: 120,
        y: 0
    }));
    run(&mut machine, 11);
    let before = machine.state_digest();
    let report = machine.run(RunRequest {
        instruction_budget: 1,
        stop_at: None,
        event_at: None,
    });
    assert_eq!(
        report,
        RunReport {
            exit: ExecutionExit::UnsupportedAddress {
                address: VirtualAddress(0xffff_ffff_a480_0004),
                access: Access::Store,
            },
            retired: 0,
        }
    );
    assert_eq!(machine.state_digest(), before);
    assert_eq!(machine.last_controller_sample(), previous_sample);
}

#[test]
fn cartridge_controller_poll_samples_at_read_issue_and_restores_the_reply() {
    for receive_bytes in 1..=5 {
        check_controller_poll_reply(receive_bytes);
    }
}

fn check_controller_poll_reply(receive_bytes: usize) {
    let program = [TRANSFER.as_slice(), &REPEAT_READ].concat();
    let mut machine = Machine::load_cartridge_test_program(cartridge(&program), ENTRY).unwrap();
    let mut request = [0x55; 64];
    request[..3].copy_from_slice(&[1, 0xc0 | receive_bytes as u8, 1]);
    let next = 3 + receive_bytes;
    request[next..next + 7].copy_from_slice(&[1, 3, 0, 0xa1, 0xb2, 0xc3, 0xfe]);
    request[63] = 1;
    write_frame(&mut machine, request);
    assert!(machine.set_controller(ControllerState {
        buttons: 0x8511,
        x: 127,
        y: -119
    }));
    run(&mut machine, 12);
    assert_eq!(
        machine.last_controller_sample(),
        Some(GuestTime::from_ticks(11))
    );
    let mut replay = Machine::new(VirtualAddress(0));
    replay.restore(&machine.snapshot());
    for candidate in [&mut machine, &mut replay] {
        assert!(candidate.set_controller(ControllerState {
            buttons: 0x2040,
            x: -7,
            y: 34
        }));
        run(candidate, 1);
        let header = if receive_bytes == 5 {
            0x45
        } else {
            receive_bytes as u8
        };
        assert_eq!(
            candidate.observe_bytes(PhysicalAddress(REPLY + 1), 2 + receive_bytes),
            Some(&[header, 1, 0x85, 0x11, 127, 137, 0x55][..2 + receive_bytes])
        );
        assert_eq!(
            candidate.observe_bytes(PhysicalAddress(REPLY + next as u32), 7),
            Some(&[1, 0x83, 0, 0xa1, 0xb2, 0xc3, 0xfe][..])
        );
        run(candidate, 4);
        assert_eq!(
            candidate.observe_bytes(PhysicalAddress(REPLY + 3), receive_bytes),
            Some(&[0x20, 0x40, 249, 34, 0x55][..receive_bytes])
        );
        assert_eq!(
            candidate.observe_bytes(PhysicalAddress(REPLY + next as u32), 7),
            Some(&[1, 0x83, 0, 0xa1, 0xb2, 0xc3, 0xfe][..])
        );
        assert_eq!(
            candidate.last_controller_sample(),
            Some(GuestTime::from_ticks(15))
        );
    }
    assert_eq!(machine.state_digest(), replay.state_digest());
}

#[test]
fn controller_poll_without_a_receive_buffer_stops_before_si_starts() {
    let mut machine = Machine::load_cartridge_test_program(cartridge(&TRANSFER), ENTRY).unwrap();
    let mut request = [0x55; 64];
    request[..4].copy_from_slice(&[1, 0, 1, 0xfe]);
    request[63] = 1;
    write_frame(&mut machine, request);
    run(&mut machine, 5);
    let before = machine.state_digest();
    assert_eq!(
        machine.run(RunRequest {
            instruction_budget: 1,
            stop_at: None,
            event_at: None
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

#[test]
fn cartridge_joybus_reply_may_end_before_but_not_overlap_the_control_byte() {
    let mut request = [0xff; 64];
    request[56..63].copy_from_slice(&[1, 4, 1, 0xff, 0xff, 0xff, 0xff]);
    request[63] = 1;
    let mut machine = Machine::load_cartridge_test_program(cartridge(&TRANSFER), ENTRY).unwrap();
    write_frame(&mut machine, request);
    run(&mut machine, 13);
    assert_eq!(
        machine.observe_bytes(PhysicalAddress(REPLY + 59), 5),
        Some(&[0; 5][..])
    );

    request.copy_within(56..62, 57);
    request[56] = 0xff;
    let mut unchanged = Machine::load_cartridge_test_program(cartridge(&TRANSFER), ENTRY).unwrap();
    write_frame(&mut unchanged, request);
    run(&mut unchanged, 13);
    request[63] = 0;
    assert_eq!(
        unchanged.observe_bytes(PhysicalAddress(REPLY), 64),
        Some(request.as_slice())
    );
    assert_eq!(unchanged.last_controller_sample(), None);
}

#[test]
fn homebrew_16_kibit_eeprom_reports_its_own_joybus_identifier() {
    let mut bytes = cartridge(&TRANSFER).bytes().to_vec();
    // Libdragon's header writer emits ED and save nibble 2 for 16 Kibits.
    bytes[0x3c..0x40].copy_from_slice(&[b'E', b'D', 0, 0x22]);
    let mut machine =
        Machine::load_cartridge_test_program(CartridgeImage::from_bytes(bytes).unwrap(), ENTRY)
            .unwrap();
    frame(&mut machine, &[1, 3, 0x00, 0xff, 0xff, 0xff]);
    run(&mut machine, 13);
    assert_eq!(
        machine.observe_bytes(PhysicalAddress(REPLY + 7), 3),
        Some(&[0, 0xc0, 0][..])
    );
    assert_eq!(machine.cartridge_eeprom(), None);
    assert_eq!(machine.cartridge_eeprom_bytes(), Some(&[0xff; 2048][..]));
}

#[test]
fn sixteen_kibit_last_block_is_independent_and_survives_programming_and_restart() {
    let mut program = TRANSFER.repeat(3);
    program.extend(PROGRAM_WAIT);
    let mut initial = [0x33; 2048];
    initial[504..512].fill(0x3f);
    initial[2040..2048].fill(0xc0);
    let mut machine =
        Machine::load_cartridge_test_program_with_eeprom_16k(cartridge(&program), ENTRY, initial)
            .unwrap();
    for (block, byte) in [(0x3f, 0x3f), (0xff, 0xc0)] {
        frame(&mut machine, &[2, 8, 4, block, 0, 0, 0, 0, 0, 0, 0, 0]);
        run(&mut machine, 13);
        assert_eq!(
            machine.observe_bytes(PhysicalAddress(REPLY + 8), 8),
            Some(&[byte; 8][..])
        );
    }

    let data = [0x8c, 0xb9, 0x27, 0x3a, 0x15, 0x64, 0x5e, 0xd0];
    let mut write = [10, 1, 5, 0xff, 0, 0, 0, 0, 0, 0, 0, 0, 0xff];
    write[4..12].copy_from_slice(&data);
    frame(&mut machine, &write);
    run(&mut machine, 13);
    assert_eq!(
        machine.observe_bytes(PhysicalAddress(REPLY + 16), 1),
        Some(&[0][..])
    );
    assert_eq!(machine.cartridge_eeprom_bytes(), Some(&initial[..]));

    let mut replay = Machine::new(VirtualAddress(0));
    replay.restore(&machine.snapshot());
    for candidate in [&mut machine, &mut replay] {
        run(candidate, PROGRAM_WAIT_TICKS);
        let stored = candidate.cartridge_eeprom_bytes().unwrap();
        assert_eq!(stored[..2040], initial[..2040]);
        assert_eq!(stored[2040..], data);
    }
    assert_eq!(machine.state_digest(), replay.state_digest());
    let persisted = machine
        .cartridge_eeprom_bytes()
        .unwrap()
        .try_into()
        .unwrap();
    let mut restarted = Machine::load_cartridge_test_program_with_eeprom_16k(
        cartridge(&TRANSFER),
        ENTRY,
        persisted,
    )
    .unwrap();
    frame(&mut restarted, &[2, 8, 4, 0xff, 0, 0, 0, 0, 0, 0, 0, 0]);
    run(&mut restarted, 13);
    assert_eq!(
        restarted.observe_bytes(PhysicalAddress(REPLY + 8), 8),
        Some(&data[..])
    );
}

#[test]
fn homebrew_header_selects_4_kibit_eeprom_for_guest_si() {
    // ed64romconfig writes ED at 0x3c and 4-Kibit EEPROM in the high
    // nibble of byte 0x3f. Region-free and expansion flags are separate.
    let mut bytes = cartridge(&TRANSFER).bytes().to_vec();
    bytes[0x3c..0x40].copy_from_slice(&[b'E', b'D', 0, 0x1a]);
    let mut auto = Machine::load_cartridge_test_program(
        CartridgeImage::from_bytes(bytes.clone()).unwrap(),
        ENTRY,
    )
    .unwrap();
    assert_eq!(auto.cartridge_eeprom(), Some(&[0xff; 512]));
    frame(&mut auto, &[0xff, 1, 3, 0, 0xff, 0xff, 0xff]);
    run(&mut auto, 13);
    assert_eq!(
        auto.observe_bytes(PhysicalAddress(REPLY + 8), 3),
        Some(&[0, 0x80, 0][..])
    );

    let manual = Machine::load_cartridge_test_program_with_eeprom(
        CartridgeImage::from_bytes(bytes.clone()).unwrap(),
        ENTRY,
        [0x42; 512],
    )
    .unwrap();
    assert_eq!(manual.cartridge_eeprom(), Some(&[0x42; 512]));

    for (id, save) in [
        (*b"SM", 0x10),
        (*b"ED", 0),
        (*b"ED", 0x30),
        (*b"ED", 0x50),
        (*b"ED", 0xf0),
    ] {
        bytes[0x3c..0x3e].copy_from_slice(&id);
        bytes[0x3f] = save;
        let mut other = Machine::load_cartridge_test_program(
            CartridgeImage::from_bytes(bytes.clone()).unwrap(),
            ENTRY,
        )
        .unwrap();
        assert_eq!(other.cartridge_eeprom(), None);
        frame(&mut other, &[1, 3, 0, 0xff, 0xff, 0xff]);
        run(&mut other, 13);
        assert_eq!(
            other.observe_bytes(PhysicalAddress(REPLY + 5), 1),
            Some(&[0x83][..])
        );
    }
}

#[test]
fn guest_identifies_4_kibit_cartridge_on_joybus_channel_four() {
    let mut program = TRANSFER.to_vec();
    program.extend([
        0x3c0b_a430, // lui t3, $a430
        0x8d63_0008, // lw v1, MI_INTR
        0x340c_0008, // ori t4, zero, set SI in MI mask
        0xad6c_000c, // sw t4, MI_INTR_MASK
        0x4004_6800, // mfc0 a0, Cause
        0xad00_0018, // sw zero, SI_STATUS
        0x8d65_0008, // lw a1, MI_INTR
        0x4006_6800, // mfc0 a2, Cause
        0x8d07_0000, // lw a3, SI_DRAM_ADDR
    ]);
    let mut machine =
        Machine::load_cartridge_test_program_with_eeprom(cartridge(&program), ENTRY, [0; 512])
            .unwrap();
    // Libultra inserts a leading NOP for the identify request.
    frame(&mut machine, &[0xff, 1, 3, 0, 0xff, 0xff, 0xff]);
    run(&mut machine, 12);
    assert_eq!(machine.observe_cpu().register(2), Some(0x1000));
    assert_eq!(
        machine.observe_bytes(PhysicalAddress(REPLY + 8), 3),
        Some(&[0, 0, 0][..])
    );
    run(&mut machine, 1);
    assert_eq!(
        machine.observe_bytes(PhysicalAddress(REPLY + 8), 3),
        Some(&[0, 0x80, 0][..])
    );
    run(&mut machine, 9);
    let cpu = machine.observe_cpu();
    assert_eq!(cpu.register(3), Some(2)); // SI source
    assert_eq!(cpu.register(4), Some(0x400)); // IP2 while unacknowledged
    assert_eq!(cpu.register(5), Some(0));
    assert_eq!(cpu.register(6), Some(0));
    assert_eq!(cpu.register(7), Some(u64::from(REPLY + 60)));
}

#[test]
fn busy_write_survives_restore_and_committed_data_survives_restart() {
    check_busy_write(1);
    check_busy_write(3);
}

fn check_busy_write(rx: u8) {
    let mut program = TRANSFER.repeat(3);
    program.extend(PROGRAM_WAIT);
    program.extend(TRANSFER);
    let image = cartridge(&program);
    let initial = [0x55; 512];
    let mut machine =
        Machine::load_cartridge_test_program_with_eeprom(image, ENTRY, initial).unwrap();
    // Block 0x7f aliases block 63 in a 4-Kibit EEPROM.
    let data = [0x71, 0x25, 0x39, 0xe8, 0xb0, 0xc2, 0x7a, 0xd1];
    let mut write = vec![0xa7; 12 + usize::from(rx)];
    write[..4].copy_from_slice(&[10, rx | 0xc0, 5, 0x7f]);
    let check_status = |machine: &Machine, status| {
        let reply = machine.observe_bytes(PhysicalAddress(REPLY), 64).unwrap();
        assert_eq!(reply[5], if rx == 1 { 1 } else { 0x43 });
        assert_eq!(reply[16], status);
        if rx == 3 {
            assert_eq!(&reply[17..20], &[0xa7, 0xa7, 0xfe]);
        }
    };
    write[4..12].copy_from_slice(&data);
    frame(&mut machine, &write);
    machine
        .record_test_write(PhysicalAddress(REPLY + 16), 0x93)
        .unwrap();
    run(&mut machine, 11); // Packet configured, yet no cartridge exchange.
    assert!(!machine.cartridge_save_busy());
    assert_eq!(machine.cartridge_eeprom(), Some(&initial));
    assert_eq!(machine.eeprom_activity(), Some(EepromActivity::default()));
    run(&mut machine, 1); // Both SI reply and EEPROM programming are pending.
    assert_eq!(
        machine.observe_bytes(PhysicalAddress(REPLY + 16), 1),
        Some(&[0x93][..])
    );
    let pending = machine.snapshot();
    let pending_digest = machine.state_digest();
    let mut committed = initial;
    committed[504..512].copy_from_slice(&data);
    let mut previous_run = None;
    let mut persistent = initial;
    for attempt in 1..=2 {
        assert_eq!(machine.state_digest(), pending_digest);
        assert!(machine.cartridge_save_busy());
        assert_eq!(machine.cartridge_eeprom(), Some(&initial));
        run(&mut machine, 1);
        check_status(&machine, 0);
        assert!(machine.cartridge_save_busy());
        frame(&mut machine, &[1, 3, 0, 0xff, 0xff, 0xff]);
        run(&mut machine, 13);
        assert_eq!(
            machine.observe_bytes(PhysicalAddress(REPLY + 7), 3),
            Some(&[0, 0x80, 0x80][..])
        );
        write[3] = 0;
        frame(&mut machine, &write);
        run(&mut machine, 13);
        check_status(&machine, 0x80);

        // The write accepted at tick 11 uses the documented 6 ms upper
        // bound at the reference profile's nominal 93.75 MHz coordinate.
        const DUE: u64 = 562_511;
        run(&mut machine, DUE - 1 - 39);
        assert!(machine.cartridge_save_busy());
        assert_eq!(machine.cartridge_eeprom(), Some(&initial));
        run(&mut machine, 1);
        assert!(!machine.cartridge_save_busy());
        assert_eq!(machine.cartridge_eeprom(), Some(&committed));
        frame(&mut machine, &[2, 8, 4, 0xff, 0, 0, 0, 0, 0, 0, 0, 0]);
        run(&mut machine, 39 + PROGRAM_WAIT_TICKS + 13 - DUE);
        assert_eq!(
            machine.observe_bytes(PhysicalAddress(REPLY + 8), 8),
            Some(&data[..])
        );
        let finished = machine.state_digest();
        if let Some(previous) = previous_run.replace(finished) {
            assert_eq!(finished, previous);
        }
        persistent.copy_from_slice(machine.cartridge_eeprom().unwrap());
        machine.restore(&pending);
        // The accepted write was already in flight at the checkpoint.
        // Only the busy retry recurs. Neither count changes the digest.
        assert_eq!(
            machine.eeprom_activity(),
            Some(EepromActivity {
                writes_accepted: 1,
                writes_busy: attempt,
                reads_busy: 0,
            })
        );
    }

    let mut restarted =
        Machine::load_cartridge_test_program_with_eeprom(cartridge(&TRANSFER), ENTRY, persistent)
            .unwrap();
    frame(&mut restarted, &[2, 8, 4, 63, 0, 0, 0, 0, 0, 0, 0, 0]);
    run(&mut restarted, 13);
    assert_eq!(
        restarted.observe_bytes(PhysicalAddress(REPLY + 8), 8),
        Some(&data[..])
    );
}

#[test]
fn eeprom_identity_obeys_the_receive_count_while_programming() {
    let mut machine = Machine::load_cartridge_test_program_with_eeprom_16k(
        cartridge(&TRANSFER.repeat(3)),
        ENTRY,
        [0x55; 2048],
    )
    .unwrap();
    frame(&mut machine, &[10, 1, 5, 9, 1, 2, 3, 4, 5, 6, 7, 8, 0]);
    run(&mut machine, 13);
    frame(&mut machine, &[1, 0xc2, 0, 0xaa, 0xbb]);
    run(&mut machine, 13);
    assert_eq!(
        machine.observe_bytes(PhysicalAddress(REPLY + 4), 6),
        Some(&[1, 2, 0, 0, 0xc0, 0xfe][..])
    );
    frame(&mut machine, &[1, 4, 0xff, 0xaa, 0xbb, 0xcc, 0xdd]);
    run(&mut machine, 13);
    assert_eq!(
        machine.observe_bytes(PhysicalAddress(REPLY + 4), 8),
        Some(&[1, 0x44, 0xff, 0, 0xc0, 0x80, 0xdd, 0xfe][..])
    );
}

#[test]
fn eeprom_read_timeout_preserves_received_bytes_and_unwritten_rx_tail() {
    // EEPROM command 04 returns eight bytes. PIF-NUS sets RX timeout
    // when an overlong receive runs out of data, after publishing the
    // bytes it got. An absent device has its separate bit 7.
    let payload = [0x61, 0x07, 0xf2, 0x98, 0xaa, 0x38, 0xcf, 0x49];
    let mut initial = [0x5a; 512];
    initial[..8].copy_from_slice(&payload);
    for busy in [false, true] {
        for rx in [1_u8, 7, 8, 9, 54] {
            let program = TRANSFER.repeat(if busy { 2 } else { 1 });
            let mut machine = Machine::load_cartridge_test_program_with_eeprom(
                cartridge(&program),
                ENTRY,
                initial,
            )
            .unwrap();
            if busy {
                frame(&mut machine, &[10, 1, 5, 1, 1, 2, 3, 4, 5, 6, 7, 8, 0]);
                run(&mut machine, 13);
            }
            let mut packet = vec![0xa7; 4 + usize::from(rx)];
            packet[..4].copy_from_slice(&[2, rx | 0xc0, 4, 0]);
            frame(&mut machine, &packet);
            let mut expected: [u8; 64] = machine
                .observe_bytes(PhysicalAddress(FRAME), 64)
                .unwrap()
                .try_into()
                .unwrap();
            expected[5] = rx | if rx > 8 { 0x40 } else { 0 };
            let received = usize::from(rx).min(8);
            let reply = if busy { [0xff; 8] } else { payload };
            expected[8..8 + received].copy_from_slice(&reply[..received]);
            expected[63] = 0;

            run(&mut machine, 11);
            let old_reply = machine
                .observe_bytes(PhysicalAddress(REPLY), 64)
                .unwrap()
                .to_vec();
            run(&mut machine, 1);
            assert_eq!(
                machine.observe_bytes(PhysicalAddress(REPLY), 64),
                Some(old_reply.as_slice())
            );
            let mut replay = Machine::new(VirtualAddress(0));
            assert_eq!(
                machine.eeprom_activity().unwrap().reads_busy,
                u64::from(busy)
            );
            assert_eq!(replay.eeprom_activity(), None);
            replay.restore(&machine.snapshot());
            assert_eq!(replay.eeprom_activity(), Some(EepromActivity::default()));
            run(&mut machine, 1);
            let result = replay.run_integer_ir(RunRequest {
                instruction_budget: 1,
                stop_at: None,
                event_at: None,
            });
            assert_eq!(
                result.run,
                RunReport {
                    exit: ExecutionExit::BudgetExhausted,
                    retired: 1
                }
            );
            assert_eq!(replay.state_digest(), machine.state_digest());
            assert_eq!(
                replay.observe_bytes(PhysicalAddress(REPLY), 64),
                Some(expected.as_slice())
            );
            assert_eq!(replay.cartridge_eeprom(), Some(&initial));
        }
    }
}

#[test]
fn unsupported_packet_stops_before_dma_or_eeprom_changes() {
    let mut machine =
        Machine::load_cartridge_test_program_with_eeprom(cartridge(&TRANSFER), ENTRY, [0; 512])
            .unwrap();
    // A truncated request declares the wrong transmit length for command 5.
    frame(&mut machine, &[2, 1, 5, 3, 0xff]);
    run(&mut machine, 5);
    let before = machine.state_digest();
    let report = machine.run(RunRequest {
        instruction_budget: 1,
        stop_at: None,
        event_at: None,
    });
    assert_eq!(
        report,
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

#[test]
fn direct_pif_readback_observes_the_prepared_packet_without_running_it() {
    let inspect = [
        0x3c0b_bfc0, // lui t3, $bfc0
        0x8d63_07c4, // lw v1, PIF_RAM+4
        0x8d64_07d0, // lw a0, PIF_RAM+16, pending reply byte
        0x3c0c_bfcf, // lui t4, $bfcf
        0x358c_ffc0, // ori t4, t4, $ffc0, highest PIF RAM mirror
        0x8d85_0010, // lw a1, 16(t4)
        0x8d06_0018, // lw a2, SI_STATUS
        0x3c0d_a430, // lui t5, $a430
        0x8da7_0008, // lw a3, MI_INTR
        0x8d69_07fc, // lw t1, PIF control byte in the last word
    ];
    let program = [&TRANSFER[..9], &inspect, &TRANSFER[9..], &[0x8d70_07d0]].concat();
    let save = [0x42; 512];
    let mut machine =
        Machine::load_cartridge_test_program_with_eeprom(cartridge(&program), ENTRY, save).unwrap();
    frame(
        &mut machine,
        &[10, 1, 5, 0x3f, 1, 2, 3, 4, 5, 6, 7, 8, 0xff],
    );
    run(&mut machine, (9 + inspect.len()) as u64);
    let cpu = machine.observe_cpu();
    assert_eq!(cpu.register(3), Some(0x0a01_053f));
    assert_eq!(cpu.register(4), Some(0xffff_ffff_fffe_ffff));
    assert_eq!(cpu.register(5), cpu.register(4));
    assert_eq!(cpu.register(6), Some(0));
    assert_eq!(cpu.register(7), Some(0));
    assert_eq!(cpu.register(9), Some(0xffff_ffff_ffff_ff00));
    assert_eq!(machine.cartridge_eeprom(), Some(&save));
    assert_eq!(machine.last_controller_sample(), None);

    // The RD64B command, unlike the preceding direct loads, starts programming.
    run(&mut machine, 5);
    assert_eq!(
        machine.observe_bytes(PhysicalAddress(REPLY + 16), 1),
        Some(&[0][..])
    );
    assert_eq!(machine.observe_cpu().register(16), Some(0x00fe_ffff));
    assert_eq!(machine.cartridge_eeprom(), Some(&save));
}

#[test]
fn narrow_pif_ram_reads_select_big_endian_lanes_of_the_committed_word() {
    // N64brew memory map rev. 5763. SI supplies the aligned word while
    // the CPU selects the original byte or halfword lane.
    let setup = [
        0x3c08_bfcf, // lui t0, $bfcf
        0x3508_ffc0, // ori t0, t0, $ffc0, highest PIF RAM mirror
        0x3c09_bfc0, // lui t1, $bfc0
        0x3c0a_81fe, // lui t2, $81fe
        0x354a_937c, // ori t2, t2, $937c
        0xad0a_0000, // sw t2, 0(t0), WR4B
        0x3c0b_a480, // lui t3, $a480 (SI), word commits here
        0xad60_0018, // sw zero, SI_STATUS, acknowledge
    ];
    let inspect = [
        0x8122_07c0, // lb v0, PIF RAM+0
        0x9103_0001, // lbu v1, mirror+1
        0x8524_07c0, // lh a0, PIF RAM+0
        0x9505_0002, // lhu a1, mirror+2
        0x9126_07c3, // lbu a2, PIF RAM+3
        0x8d67_0018, // lw a3, SI_STATUS
    ];
    let odd_address = [0x9525_07c1]; // lhu a1, PIF RAM+1 (misaligned)
    let program = [setup.as_slice(), &inspect, &odd_address].concat();
    let mut machine = Machine::load_cartridge_test_program(cartridge(&program), ENTRY).unwrap();
    run(&mut machine, setup.len() as u64);
    let mut replay = Machine::new(VirtualAddress(0));
    replay.restore(&machine.snapshot());
    for candidate in [&mut machine, &mut replay] {
        run(candidate, inspect.len() as u64);
        let cpu = candidate.observe_cpu();
        for (register, expected) in [
            (2, 0xffff_ffff_ffff_ff81),
            (3, 0xfe),
            (4, 0xffff_ffff_ffff_81fe),
            (5, 0x937c),
            (6, 0x7c),
            (7, 0),
        ] {
            assert_eq!(
                cpu.register(register),
                Some(expected),
                "register {register}"
            );
        }
        assert_eq!(candidate.last_controller_sample(), None);
        assert_eq!(
            candidate.run(RunRequest {
                instruction_budget: 1,
                stop_at: None,
                event_at: None
            }),
            RunReport {
                exit: ExecutionExit::AddressErrorDelivered {
                    address: VirtualAddress(0xffff_ffff_bfc0_07c1),
                    access: Access::Load,
                },
                retired: 0,
            },
        );
        assert_eq!(candidate.observe_cpu().register(5), Some(0x937c));
    }
    assert_eq!(machine.state_digest(), replay.state_digest());
}

#[test]
fn narrow_cpu_pif_ram_writes_publish_a_shifted_full_word_on_si_completion() {
    // The Memory Map's RCP register example shifts SB's entire source
    // word by 16 at lane 1. SH at lane 2 presents the unshifted word.
    let program = [
        0x3c08_a480, // lui t0, $a480 (SI)
        0x3c09_bfc0, // lui t1, $bfc0 (PIF RAM)
        0x3c0a_1234, // lui t2, $1234
        0x354a_5678, // ori t2, t2, $5678
        0xa12a_07c1, // sb t2, PIF RAM+1, first WR4B
        0xa52a_07c2, // sh t2, PIF RAM+2, ignored during first WR4B
        0x8d22_07c0, // lw v0, PIF RAM, first committed word
        0x8d03_0018, // lw v1, SI_STATUS
        0xad00_0018, // sw zero, SI_STATUS, acknowledge
        0xa52a_07c2, // sh t2, PIF RAM+2, second WR4B
        0x8d04_0018, // lw a0, SI_STATUS, busy only
        0x8d25_07c0, // lw a1, PIF RAM, second committed word
    ];
    let mut machine = Machine::load_cartridge_test_program(cartridge(&program), ENTRY).unwrap();
    run(&mut machine, 5);
    let mut replay = Machine::new(VirtualAddress(0));
    replay.restore(&machine.snapshot());
    for candidate in [&mut machine, &mut replay] {
        run(candidate, 7);
        let cpu = candidate.observe_cpu();
        assert_eq!(cpu.register(2), Some(0x5678_0000));
        assert_eq!(cpu.register(3), Some(0x1000));
        assert_eq!(cpu.register(4), Some(3));
        assert_eq!(cpu.register(5), Some(0x1234_5678));
        assert_eq!(candidate.last_controller_sample(), None);
    }
    assert_eq!(machine.state_digest(), replay.state_digest());
}

#[test]
fn direct_pif_ram_read_observes_a_write_due_at_its_retirement() {
    // Pinned Nemu tests issue LW, LB and LH immediately after WR4B.
    // N64brew SI rev. 5663 also orders a read of another word after WR4B.
    let program = [
        0x3c08_a480, // lui t0, $a480 (SI)
        0x3c09_bfc0, // lui t1, $bfc0 (PIF)
        0x3c0a_81ab, // lui t2, $81ab
        0x354a_cd67, // ori t2, t2, $cd67
        0xad2a_07c0, // sw t2, PIF_RAM (initially unwritten)
        0x8d22_07c0, // lw v0, PIF_RAM immediately after WR4B
        0x8d03_0018, // lw v1, SI_STATUS after retirement
        0xad00_0018, // sw zero, SI_STATUS, acknowledge
        0xad2a_07c4, // sw t2, PIF_RAM+4
        0x8124_07c4, // lb a0, PIF_RAM+4 immediately after WR4B
        0xad20_07c0, // sw zero, PIF_RAM to replace the old word
        0x8525_07c6, // lh a1, the distinct PIF_RAM+4 halfword
        0xad2a_07c0, // sw t2, PIF_RAM to replace the old word again
        0x9526_07c0, // lhu a2, PIF_RAM immediately after WR4B
        0x8d07_0018, // lw a3, SI_STATUS after retirement
    ];
    let mut machine = Machine::load_cartridge_test_program(cartridge(&program), ENTRY).unwrap();
    run(&mut machine, 5);
    let mut replay = Machine::new(VirtualAddress(0));
    replay.restore(&machine.snapshot());
    run(&mut machine, 10);
    let mixed = replay.run_integer_ir(RunRequest {
        instruction_budget: 10,
        stop_at: None,
        event_at: None,
    });
    assert_eq!(mixed.run.retired, 10);
    assert_eq!(mixed.ir_retired, 10);
    let cpu = replay.observe_cpu();
    assert_eq!(cpu.register(2), Some(0xffff_ffff_81ab_cd67));
    assert_eq!(cpu.register(3), Some(0x1000));
    assert_eq!(cpu.register(4), Some(0xffff_ffff_ffff_ff81));
    assert_eq!(cpu.register(5), Some(0xffff_ffff_ffff_cd67));
    assert_eq!(cpu.register(6), Some(0x81ab));
    assert_eq!(cpu.register(7), Some(0x1000));
    assert_eq!(replay.last_controller_sample(), None);
    assert_eq!(machine.state_digest(), replay.state_digest());
}

#[test]
fn direct_pif_read_during_inflight_si_write_stops_before_readback() {
    let next_frame = [
        0x3c0b_bfc0, // lui t3, $bfc0
        0x8d63_07c4, // lw v1, PIF_RAM+4 from the committed frame
        0x3409_0200, // ori t1, zero, $200
        0xad09_0000, // sw t1, SI_DRAM_ADDR
        0xad0a_0010, // sw t2, SI_PIF_ADDR_WR64B
        0x8d64_07c4, // lw a0, PIF_RAM+4 while the new frame is pending
    ];
    let program = [&TRANSFER[..9], &next_frame].concat();
    let mut machine =
        Machine::load_cartridge_test_program_with_eeprom(cartridge(&program), ENTRY, [0; 512])
            .unwrap();
    frame(&mut machine, &[1, 3, 0, 0xff, 0xff, 0xff]);
    run(&mut machine, 11);
    assert_eq!(machine.observe_cpu().register(3), Some(0x0103_00ff));
    frame(&mut machine, &[2, 8, 4, 2, 0, 0, 0, 0, 0, 0, 0, 0]);
    run(&mut machine, 3);
    let before = machine.state_digest();
    assert_eq!(
        machine.run(RunRequest {
            instruction_budget: 1,
            stop_at: None,
            event_at: None,
        }),
        RunReport {
            exit: ExecutionExit::UnsupportedAddress {
                address: VirtualAddress(0xffff_ffff_bfc0_07c4),
                access: Access::Load,
            },
            retired: 0,
        }
    );
    assert_eq!(machine.state_digest(), before);
}

#[test]
fn direct_pif_write_is_resumable_and_while_busy_ignores_a_second_store() {
    // N64brew Serial Interface rev 5663 and Memory Map's SI external bus
    // describe an asynchronous WR4B that sets both busy bits and raises SI.
    let program = [
        0x3c08_a480, // lui t0, $a480 (SI)
        0x3c09_bfc0, // lui t1, $bfc0 (PIF)
        0x3c0a_1122, // lui t2, $1122
        0x354a_3344, // ori t2, t2, $3344
        0x3c0b_5566, // lui t3, $5566
        0x356b_7788, // ori t3, t3, $7788
        0xad2a_07c0, // sw t2, PIF_RAM, snapshot while pending
        0x8d02_0018, // lw v0, SI_STATUS, both busy bits set
        0x8d23_07c0, // lw v1, PIF_RAM, first write now visible
        0x8d04_0018, // lw a0, SI_STATUS, IRQ complete
        0xad00_0018, // sw zero, SI_STATUS, acknowledge
        0xad2a_07c4, // sw t2, PIF_RAM+4
        0,
        0xad2b_07c0, // sw t3, PIF_RAM
        0xad2b_07c4, // sw t3, PIF_RAM+4, ignored when busy
        0x8d25_07c0, // lw a1, PIF_RAM
        0x3c0c_bfcf, // lui t4, $bfcf
        0x358c_ffc0, // ori t4, t4, $ffc0, highest RAM mirror
        0x8d86_0004, // lw a2, PIF_RAM+4 through the mirror
        0x3c0d_a430, // lui t5, $a430 (MI)
        0x8da7_0008, // lw a3, MI_INTR
        0xad00_0018, // acknowledge SI again
        0x8db0_0008, // lw s0, MI_INTR, clear
    ];
    let mut machine = Machine::load_cartridge_test_program(cartridge(&program), ENTRY).unwrap();
    run(&mut machine, 7);
    let mut replay = Machine::new(VirtualAddress(0));
    replay.restore(&machine.snapshot());
    for candidate in [&mut machine, &mut replay] {
        run(candidate, 16);
        let cpu = candidate.observe_cpu();
        assert_eq!(cpu.register(2), Some(3));
        assert_eq!(cpu.register(3), Some(0x1122_3344));
        assert_eq!(cpu.register(4), Some(0x1000));
        assert_eq!(cpu.register(5), Some(0x5566_7788));
        assert_eq!(cpu.register(6), Some(0x1122_3344));
        assert_eq!(cpu.register(7), Some(2));
        assert_eq!(cpu.register(16), Some(0));
        assert_eq!(candidate.last_controller_sample(), None);
    }
    assert_eq!(machine.state_digest(), replay.state_digest());
}

fn write_pif_frame(program: &mut Vec<u32>, frame: [u8; 64]) {
    program.extend([
        0x3c0b_bfc0, // lui t3, $bfc0 (PIF)
        0x3c08_a480, // lui t0, $a480 (SI)
        0x3c0a_1fc0, // lui t2, $1fc0
        0x354a_07c0, // ori t2, t2, $07c0 (SI PIF RAM address)
    ]);
    for (index, bytes) in frame.as_chunks::<4>().0.iter().enumerate() {
        let value = u32::from_be_bytes(*bytes);
        program.extend([
            0x3c09_0000 | (value >> 16),    // lui t1, upper
            0x3529_0000 | (value & 0xffff), // ori t1, t1, lower
            0xad69_07c0 + index as u32 * 4, // sw t1, word(t3)
            0,                              // nominal WR4B completion boundary
        ]);
    }
}

#[test]
fn direct_word_writes_prepare_but_only_rd64_samples_controller_input() {
    let held = ControllerState {
        buttons: 0x8120,
        x: -26,
        y: 97,
    };
    for control in [0, 1] {
        // PIF-NUS rev 5759 specifies bit 0 as the parse command for any
        // PIF RAM write. RD4B returns bytes and RD64B executes the command.
        let mut frame = [0x55; 64];
        frame[..8].copy_from_slice(&[1, 4, 1, 0x33, 0x44, 0x55, 0x66, 0xfe]);
        frame[60..].copy_from_slice(&[0x72, 0xe0, 0xa1, control]);
        let mut program = Vec::new();
        write_pif_frame(&mut program, frame);
        program.extend([
            0x8d62_07c0, // lw v0, first PIF RAM word
            0x8d63_07fc, // lw v1, last PIF RAM word
            0xad00_0018, // sw zero, SI_STATUS, acknowledge WR4B
        ]);
        let staged = program.len() as u64;
        program.extend(REPEAT_READ);
        let mut machine = Machine::load_cartridge_test_program(cartridge(&program), ENTRY).unwrap();
        assert!(machine.set_controller(held));
        run(&mut machine, staged);
        assert_eq!(machine.observe_cpu().register(2), Some(0x0104_0133));
        assert_eq!(machine.observe_cpu().register(3), Some(0x72e0_a100));
        assert_eq!(machine.last_controller_sample(), None);
        run(&mut machine, 4);
        if control == 1 {
            frame[3..7].copy_from_slice(&[0x81, 0x20, 230, 97]);
            assert_eq!(
                machine.last_controller_sample(),
                Some(GuestTime::from_ticks(staged + 2))
            );
        } else {
            assert_eq!(machine.last_controller_sample(), None);
        }
        frame[63] = 0;
        assert_eq!(
            machine.observe_bytes(PhysicalAddress(REPLY), 64),
            Some(frame.as_slice())
        );
    }
}

#[test]
fn a_direct_edit_runs_the_lengths_now_at_the_prepared_offset() {
    let mut identify = [0; 64];
    identify[..7].copy_from_slice(&[1, 3, 0, 0, 0, 0, 0xfe]);
    identify[63] = 1;
    let mut program = Vec::new();
    write_pif_frame(&mut program, identify);
    program.extend([
        0x3c09_0104, // lui t1, $0104 (one transmit byte, four receive bytes)
        0x3529_0100, // ori t1, t1, $0100 (poll, first reply byte)
        0xad69_07c0, // sw t1, PIF_RAM
        0,
        0x3409_00fe, // ori t1, zero, $fe, end marker moves one byte later
        0xad69_07c4, // sw t1, PIF_RAM+4
        0,
        0x8d62_07c0, // lw v0, raw changed poll header is visible
    ]);
    let staged = program.len() as u64;
    program.extend(REPEAT_READ);
    program.push(0); // let the reply commit
    let mut machine = Machine::load_cartridge_test_program(cartridge(&program), ENTRY).unwrap();
    run(&mut machine, staged + 2);
    assert_eq!(machine.observe_cpu().register(2), Some(0x0104_0100));
    // The PIF keeps the prepared offset 0 and reads the new lengths there,
    // so the edited poll runs with its four-byte reply.
    run(&mut machine, 3);
    assert_eq!(
        machine.observe_bytes(PhysicalAddress(REPLY), 8),
        Some(&[1, 4, 1, 0, 0, 0, 0, 0xfe][..])
    );
    assert_eq!(
        machine.last_controller_sample(),
        Some(GuestTime::from_ticks(staged + 2))
    );
}

#[test]
fn joybus_tx_skip_preserves_reply_bytes_and_can_be_cleared_without_reparsing() {
    check_tx_flag(0x80);
}

#[test]
fn joybus_counted_reset_keeps_the_window_without_polling_or_writing_eeprom() {
    // The reset flag acts on the line before the PIF can send a command.
    check_tx_flag(0x40);
}

fn check_tx_flag(flag: u8) {
    // PIF-NUS rev 5759 masks the TX count during preparation and checks bit
    // 7 at RD64B execution. SM5 then checks bit 6 before clearing RX flags.
    let enable_poll = [
        0x3c0b_bfc0, // lui t3, $bfc0
        0x3c0c_01c4, // lui t4, $01c4, clear flag but keep both length bytes
        0x358c_0133, // ori t4, t4, $0133, poll command and response marker
        0xad6c_07c0, // sw t4, PIF_RAM, edit prepared TX header
        0,           // wait for WR4B completion
    ];
    let program = [TRANSFER.as_slice(), &enable_poll, &REPEAT_READ].concat();
    let save = [0x42; 512];
    let mut machine =
        Machine::load_cartridge_test_program_with_eeprom(cartridge(&program), ENTRY, save).unwrap();
    let mut frame = [0xff; 64];
    frame[..7].copy_from_slice(&[flag | 1, 0xc4, 1, 0x33, 0x44, 0x55, 0x66]);
    frame[7..9].copy_from_slice(&[flag, 0xc0]); // an empty packet still occupies a channel
    frame[9..15].copy_from_slice(&[1, 3, 0, 0x3c, 0x4d, 0x5e]); // missing port 3
    frame[15] = 0; // skip port 4
    frame[16..29].copy_from_slice(&[flag | 10, 0xc1, 5, 0x23, 1, 2, 3, 4, 5, 6, 7, 8, 0xde]);
    frame[29] = 0xfe;
    frame[63] = 1;
    write_frame(&mut machine, frame);
    assert!(machine.set_controller(ControllerState {
        buttons: 0x8120,
        x: -26,
        y: 97,
    }));
    run(&mut machine, 12); // RD64B has issued, but the reply is still pending.
    assert_eq!(machine.last_controller_sample(), None);
    let mut replay = Machine::new(VirtualAddress(0));
    replay.restore(&machine.snapshot());
    frame[10] = 0x83; // port 3 alone reports absent
    frame[63] = 0;
    let mut polled = frame;
    polled[..7].copy_from_slice(&[1, 4, 1, 0x81, 0x20, 230, 97]);
    for candidate in [&mut machine, &mut replay] {
        run(candidate, 1);
        assert_eq!(
            candidate.observe_bytes(PhysicalAddress(REPLY), 64),
            Some(frame.as_slice())
        );
        assert_eq!(candidate.last_controller_sample(), None);
        run(candidate, (enable_poll.len() + REPEAT_READ.len()) as u64);
        assert_eq!(
            candidate.observe_bytes(PhysicalAddress(REPLY), 64),
            Some(polled.as_slice())
        );
        assert_eq!(
            candidate.last_controller_sample(),
            Some(GuestTime::from_ticks(20))
        );
        assert_eq!(candidate.cartridge_eeprom(), Some(&save));
    }
    assert_eq!(machine.state_digest(), replay.state_digest());
}

#[test]
fn joybus_abandons_a_header_without_room_for_its_rx_length() {
    let mut request = [0xff; 64];
    request[62..].copy_from_slice(&[0x80, 1]);
    let mut machine = Machine::load_cartridge_test_program(cartridge(&TRANSFER), ENTRY).unwrap();
    write_frame(&mut machine, request);
    run(&mut machine, 13);
    request[63] = 0;
    assert_eq!(
        machine.observe_bytes(PhysicalAddress(REPLY), 64),
        Some(request.as_slice())
    );
    assert_eq!(machine.last_controller_sample(), None);
}

#[test]
fn counted_reset_does_not_require_a_supported_command() {
    let mut reset = [0xff; 64];
    reset[..7].copy_from_slice(&[0x41, 3, 0x7d, 0, 0, 0, 0xfe]);
    reset[63] = 1;
    let mut machine = Machine::load_cartridge_test_program(cartridge(&TRANSFER), ENTRY).unwrap();
    write_frame(&mut machine, reset);
    run(&mut machine, 13);
    reset[63] = 0;
    assert_eq!(
        machine.observe_bytes(PhysicalAddress(REPLY), 64),
        Some(&reset[..])
    );
}

#[test]
fn real_time_clock_commands_get_no_response_from_an_eeprom_board() {
    // Only a cartridge with a clock answers Joybus commands 6–8, and no
    // modeled board has one. Pinned ares leaves them invalid without a clock,
    // so its PIF sets bit 7 of the receive length and writes no reply bytes.
    for packet in [
        &[1, 3, 0x06, 0xa1, 0xa2, 0xa3][..],
        &[
            2, 9, 0x07, 2, 0xa1, 0xa2, 0xa3, 0xa4, 0xa5, 0xa6, 0xa7, 0xa8, 0xa9,
        ],
        &[10, 1, 0x08, 2, 1, 2, 3, 4, 5, 6, 7, 8, 0xa1],
    ] {
        let mut machine = Machine::load_cartridge_test_program_with_eeprom(
            cartridge(&TRANSFER),
            ENTRY,
            [0x5a; 512],
        )
        .unwrap();
        frame(&mut machine, packet);
        run(&mut machine, 13);
        let mut expected = packet.to_vec();
        expected[1] |= 0x80;
        assert_eq!(
            machine.observe_bytes(PhysicalAddress(REPLY + 4), packet.len()),
            Some(expected.as_slice()),
            "command {:#04x}",
            packet[2]
        );
        assert_eq!(machine.observe_cpu().register(2), Some(0x1000));
    }
}
