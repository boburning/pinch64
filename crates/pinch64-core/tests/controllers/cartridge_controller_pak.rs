// SPDX-License-Identifier: GPL-3.0-or-later

use pinch64_core::{
    Access, CartridgeImage, ExecutionExit, Machine, PhysicalAddress, RunReport, RunRequest,
    VirtualAddress,
};

const ENTRY: VirtualAddress = VirtualAddress(0xffff_ffff_b000_1000);
const FRAME: u32 = 0x200;
const REPLY: u32 = 0x280;
const PAK_BYTES: usize = 32 * 1024;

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

fn with_pak(transfers: usize, contents: Box<[u8; PAK_BYTES]>) -> Machine {
    Machine::load_cartridge_test_program_with_controller_pak(image(transfers), ENTRY, contents)
        .unwrap()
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

fn prepare(machine: &mut Machine, packet: &[u8], reply_bytes: usize) {
    let mut frame = [0; 64];
    frame[..packet.len()].copy_from_slice(packet);
    frame[packet.len() + reply_bytes] = 0xfe;
    frame[63] = 1;
    install_frame(machine, frame);
}

fn install_frame(machine: &mut Machine, frame: [u8; 64]) {
    for (offset, byte) in frame.into_iter().enumerate() {
        machine
            .record_test_write(PhysicalAddress(FRAME + offset as u32), byte)
            .unwrap();
    }
}

fn exchange(machine: &mut Machine, packet: &[u8], reply_bytes: usize) -> Vec<u8> {
    prepare(machine, packet, reply_bytes);
    run(machine, TRANSFER.len() as u64);
    assert_eq!(
        machine.observe_bytes(PhysicalAddress(REPLY + 1), 1),
        Some(&[reply_bytes as u8][..])
    );
    machine
        .observe_bytes(PhysicalAddress(REPLY + packet.len() as u32), reply_bytes)
        .unwrap()
        .to_vec()
}

#[test]
fn absent_pak_write_probes_follow_the_port_observations() {
    // N64brew Joybus rev. 5942 specifies a complemented data CRC for a
    // connected controller with no pak and a no-response flag for no controller.
    for (skip, fill, observed_header, observed_crc) in [
        (0, 0x80, 0x01, 0x47),
        (0, 0xfe, 0x01, 0x1e),
        (1, 0x80, 0x81, 0xff),
        (1, 0xfe, 0x81, 0xff),
    ] {
        let mut frame = [0; 64];
        frame[skip..skip + 6].copy_from_slice(&[0xff, 0x23, 1, 3, 0x80, 1]);
        frame[skip + 6..skip + 38].fill(fill);
        frame[skip + 38..skip + 40].copy_from_slice(&[0xff, 0xfe]);
        frame[63] = 1;
        let mut machine = Machine::load_cartridge_test_program(image(1), ENTRY).unwrap();
        install_frame(&mut machine, frame);
        run(&mut machine, TRANSFER.len() as u64);
        frame[skip + 2] = observed_header;
        frame[skip + 38] = observed_crc;
        frame[63] = 0;
        assert_eq!(
            machine.observe_bytes(PhysicalAddress(REPLY), 64),
            Some(frame.as_slice())
        );
    }
}

#[test]
fn rumble_probe_survives_an_overrun_in_the_next_joybus_channel() {
    // Scrubbed #343 frames. The byte after the real reply is the next TX
    // header. FE is then RX length 62, not a terminator. SM5 discards
    // that channel when advancing the cursor past the end of RAM.
    for (skip, fill, tail, header, crc) in [
        (0, 0x80, 0x80, 0x01, 0x47),
        (0, 0xfe, 0x40, 0x01, 0x1e),
        (0, 0xfe, 0x01, 0x01, 0x1e),
        (0, 0xfe, 0xfc, 0x01, 0x1e),
        (1, 0xfe, 0x18, 0x81, 0xff),
        (1, 0xfe, 0x01, 0x81, 0xff),
    ] {
        let mut frame = [0; 64];
        frame[skip..skip + 6].copy_from_slice(&[0xff, 0x23, 1, 3, 0x80, 1]);
        frame[skip + 6..skip + 38].fill(fill);
        frame[skip + 38..skip + 41].copy_from_slice(&[0xff, tail, 0xfe]);
        frame[63] = 1;
        let mut machine = Machine::load_cartridge_test_program(image(1), ENTRY).unwrap();
        install_frame(&mut machine, frame);

        run(&mut machine, 6);
        let pending = machine.snapshot();
        run(&mut machine, 2);
        let configured = machine.snapshot();
        assert_eq!(
            machine.observe_bytes(PhysicalAddress(REPLY), 64),
            Some(&[0; 64][..])
        );
        run(&mut machine, 5);

        frame[skip + 2] = header;
        frame[skip + 38] = crc;
        frame[63] = 0;
        assert_eq!(
            machine.observe_bytes(PhysicalAddress(REPLY), 64),
            Some(frame.as_slice())
        );
        assert_eq!(machine.last_controller_sample(), None);

        for (checkpoint, budget) in [(&pending, 7), (&configured, 5)] {
            let mut replay = Machine::new(VirtualAddress(0));
            replay.restore(checkpoint);
            let report = replay.run_integer_ir(RunRequest {
                instruction_budget: budget,
                stop_at: None,
                event_at: None,
            });
            assert_eq!(
                report.run,
                RunReport {
                    exit: ExecutionExit::BudgetExhausted,
                    retired: budget,
                }
            );
            assert_eq!(replay.state_digest(), machine.state_digest());
        }
    }
}

#[test]
fn channel_reset_frames_continue_and_preserve_their_no_reply_slots() {
    // Pinned SM5 joybusCommandParse and joybusResetChannel. A reset occupies
    // one channel and one byte, with no RX header or reply bytes.
    for (prefix, no_response_header) in [
        ([0xfd, 0xfd, 0xfd, 0xfd, 0xfe, 0, 0, 0, 0], None),
        ([0xfd, 0xfd, 0xfd, 0xfd, 0, 0, 0, 0, 0], None),
        ([0xff, 0xfd, 1, 3, 0, 0x12, 0x34, 0x56, 0xfe], Some(3)),
    ] {
        let mut frame = [0; 64];
        frame[..prefix.len()].copy_from_slice(&prefix);
        frame[63] = 1;
        let mut machine = Machine::load_cartridge_test_program(image(1), ENTRY).unwrap();
        install_frame(&mut machine, frame);
        run(&mut machine, 6); // WR64B is still pending.
        let pending = machine.snapshot();
        let remaining = TRANSFER.len() as u64 - 6;
        run(&mut machine, 2);
        let configured = machine.snapshot();
        run(&mut machine, remaining - 2);
        if let Some(header) = no_response_header {
            // A reset consumes port one, so the next info packet is on absent port two.
            frame[header] |= 0x80;
        }
        frame[63] = 0;
        assert_eq!(
            machine.observe_bytes(PhysicalAddress(REPLY), 64),
            Some(frame.as_slice())
        );

        for (checkpoint, budget) in [(&pending, remaining), (&configured, remaining - 2)] {
            let mut mixed = Machine::new(VirtualAddress(0));
            mixed.restore(checkpoint);
            let report = mixed.run_integer_ir(RunRequest {
                instruction_budget: budget,
                stop_at: None,
                event_at: None,
            });
            assert_eq!(
                report.run,
                RunReport {
                    exit: ExecutionExit::BudgetExhausted,
                    retired: budget
                }
            );
            assert_eq!(mixed.state_digest(), machine.state_digest());
        }
    }
}

#[test]
fn a_raw_edit_keeps_a_prepared_line_reset() {
    // SM5 keeps each channel's reset status from the configure and runs it
    // on every read, whatever the bytes now hold. A line reset has no
    // frame bytes, so the zeroed frame reads back unchanged.
    // See the pinned SM5 cmodel (joybusTransferChannel) and ares joyRun.
    let mut control = Machine::load_cartridge_test_program(image(2), ENTRY).unwrap();
    let mut reset = Machine::load_cartridge_test_program(image(2), ENTRY).unwrap();
    for (machine, first) in [(&mut control, 0), (&mut reset, 0xfd)] {
        let mut frame = [0; 64];
        frame[0] = first;
        frame[63] = 1;
        install_frame(machine, frame);
        run(machine, TRANSFER.len() as u64);

        install_frame(machine, [0; 64]); // Control zero leaves the prepared layout intact.
        run(machine, 10); // Stop before the second RD64B.
    }
    assert_ne!(control.state_digest(), reset.state_digest());
    let mut restored = Machine::new(VirtualAddress(0));
    restored.restore(&reset.snapshot());
    let report = restored.run_integer_ir(RunRequest {
        instruction_budget: 3,
        stop_at: None,
        event_at: None,
    });
    assert_eq!(
        report.run,
        RunReport {
            exit: ExecutionExit::BudgetExhausted,
            retired: 3,
        }
    );
    run(&mut control, 3);
    run(&mut reset, 3);
    assert_eq!(restored.state_digest(), reset.state_digest());
    for machine in [&control, &reset] {
        assert_eq!(
            machine.observe_bytes(PhysicalAddress(REPLY), 64),
            Some(&[0; 64][..])
        );
    }
}

#[test]
fn controller_pak_requires_identify_and_returns_address_checked_data() {
    // N64brew Joybus rev. 5942. The address 0x0200 carries CRC5 0x19.
    // Independent polynomial division and pinned libdragon give CRC8 0x33
    // for the bytes 0 through 31.
    let data: [u8; 32] = std::array::from_fn(|i| i as u8);
    let mut contents = Box::new([0; PAK_BYTES]);
    contents[0x200..0x220].copy_from_slice(&data);
    let mut machine = with_pak(6, contents);
    let mut unavailable = [0; 33];
    unavailable[32] = 0xff;
    let read = [3, 33, 2, 0x02, 0x19];
    assert_eq!(exchange(&mut machine, &read, 33), unavailable);
    assert_eq!(exchange(&mut machine, &[1, 3, 0], 3), [5, 0, 3]);
    assert_eq!(exchange(&mut machine, &[1, 3, 0], 3), [5, 0, 1]);
    let actual = exchange(&mut machine, &read, 33);
    assert_eq!(actual[..32], data);
    assert_eq!(actual[32], 0x33);
    assert_eq!(
        exchange(&mut machine, &[3, 33, 2, 0x02, 0x18], 33),
        unavailable
    );
    assert_eq!(exchange(&mut machine, &[3, 33, 2, 0x80, 0x01], 33), [0; 33]);
    assert_eq!(machine.last_controller_sample(), None);
}

#[test]
fn short_controller_pak_read_copies_only_the_requested_prefix() {
    let block: [u8; 32] = std::array::from_fn(|byte| 0x96 ^ byte as u8);
    let mut contents = Box::new([0x11; PAK_BYTES]);
    contents[0x200..0x220].copy_from_slice(&block);
    let mut machine = with_pak(6, contents.clone());
    // Before Info, the inserted accessory responds as unavailable.
    assert_eq!(exchange(&mut machine, &[3, 1, 2, 0x02, 0x19], 1), [0]);
    assert_eq!(exchange(&mut machine, &[1, 3, 0], 3), [5, 0, 3]);

    assert_eq!(
        exchange(&mut machine, &[3, 1, 2, 0x02, 0x19], 1),
        block[..1]
    );

    // A seven-byte accessory reply is followed by a controller-two Info
    // packet in the same PIF frame. There is no CRC slot for the first reply.
    prepare(
        &mut machine,
        &[3, 7, 2, 0x02, 0x19, 0, 0, 0, 0, 0, 0, 0, 1, 3, 0],
        3,
    );
    run(&mut machine, 11);
    let snapshot = machine.snapshot();
    let mut digest = None;
    for _ in 0..2 {
        machine.restore(&snapshot);
        run(&mut machine, 2);
        assert_eq!(
            machine.observe_bytes(PhysicalAddress(REPLY + 5), 7),
            Some(&block[..7])
        );
        assert_eq!(
            machine.observe_bytes(PhysicalAddress(REPLY + 12), 7),
            Some(&[1, 0x83, 0, 0, 0, 0, 0xfe][..])
        );
        assert_eq!(exchange(&mut machine, &[3, 1, 2, 0x02, 0x18], 1), [0]);
        assert_eq!(exchange(&mut machine, &[1, 3, 0], 3), [5, 0, 5]);
        assert_eq!(machine.cartridge_controller_pak(), Some(&*contents));
        assert_eq!(machine.last_controller_sample(), None);
        let current = machine.state_digest();
        assert_eq!(*digest.get_or_insert(current), current);
    }
}

#[test]
fn controller_pak_rejects_zero_receive_sizes_before_si_starts() {
    let read = [3, 0, 2, 0x02, 0x19];
    let mut write = fill_write(0x0219, 0x80);
    write[1] = 0;
    for packet in [read.as_slice(), write.as_slice()] {
        let mut machine = with_pak(1, Box::new([0; PAK_BYTES]));
        prepare(&mut machine, packet, 0);
        run(&mut machine, 5);
        let before = machine.state_digest();
        assert_eq!(
            machine.run(RunRequest {
                stop_at: None,
                event_at: None,
                instruction_budget: 1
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
}

#[test]
fn long_controller_pak_read_returns_data_and_crc_before_receive_timeout() {
    // Libdragon defines the wire reply as 32 data bytes and one CRC byte.
    // SM5 stores each received byte before waiting for the next one.
    let data: [u8; 32] = std::array::from_fn(|byte| byte as u8);
    let mut contents = Box::new([0; PAK_BYTES]);
    contents[0x200..0x220].copy_from_slice(&data);
    let mut machine = with_pak(2, contents);
    assert_eq!(exchange(&mut machine, &[1, 3, 0], 3), [5, 0, 3]);

    let mut frame = [0; 64];
    frame[..5].copy_from_slice(&[3, 35, 2, 0x02, 0x19]);
    frame[38..41].copy_from_slice(&[0xc3, 0x7d, 0xfe]);
    frame[63] = 1;
    install_frame(&mut machine, frame);
    run(&mut machine, TRANSFER.len() as u64);

    frame[1] |= 0x40;
    frame[5..37].copy_from_slice(&data);
    frame[37] = 0x33; // CRC8 of the bytes 0 through 31.
    frame[63] = 0;
    assert_eq!(
        machine.observe_bytes(PhysicalAddress(REPLY), 64),
        Some(frame.as_slice())
    );
}

#[test]
fn long_controller_pak_write_commits_and_replays_reply_with_receive_timeout() {
    let mut machine = with_pak(2, Box::new([0; PAK_BYTES]));
    assert_eq!(exchange(&mut machine, &[1, 3, 0], 3), [5, 0, 3]);

    let mut packet = fill_write(0x7fec, 0x80);
    packet[1] = 3;
    let mut frame = [0; 64];
    frame[..packet.len()].copy_from_slice(&packet);
    frame[38..41].copy_from_slice(&[0xc3, 0x7d, 0xfe]);
    frame[63] = 1;
    install_frame(&mut machine, frame);
    run(&mut machine, 11); // The Pak write committed at RD64B issue.
    let mut replay = Machine::new(VirtualAddress(0));
    replay.restore(&machine.snapshot());

    frame[1] |= 0x40;
    frame[37] = 0xb8; // CRC8 of 32 bytes of 0x80.
    frame[63] = 0;
    for candidate in [&mut machine, &mut replay] {
        let committed = candidate.cartridge_controller_pak().unwrap();
        assert_eq!(&committed[0x7fc0..0x7fe0], &[0; 32]);
        assert_eq!(&committed[0x7fe0..], &packet[5..]);
        run(candidate, 2);
        assert_eq!(
            candidate.observe_bytes(PhysicalAddress(REPLY), 64),
            Some(frame.as_slice())
        );
    }
    assert_eq!(machine.state_digest(), replay.state_digest());
}

#[test]
fn controller_pak_write_replays_pending_reply_and_rejects_bad_crc() {
    // The final SRAM block at 0x7fe0 has CRC5 0x0c. The alternating
    // 0xa5/0x5a payload has CRC8 0x82, and a fully set block has CRC8 0x0a.
    let mut machine = with_pak(4, Box::new([0; PAK_BYTES]));
    assert_eq!(exchange(&mut machine, &[1, 3, 0], 3), [5, 0, 3]);
    let mut packet = [0; 37];
    packet[..5].copy_from_slice(&[35, 1, 3, 0x7f, 0xec]);
    for pair in packet[5..].as_chunks_mut::<2>().0 {
        *pair = [0xa5, 0x5a];
    }
    prepare(&mut machine, &packet, 1);
    run(&mut machine, 11); // write issued, response still pending
    assert_eq!(
        machine.cartridge_controller_pak().unwrap()[0x7fe0..],
        packet[5..]
    );
    let mut replay = Machine::new(VirtualAddress(0));
    replay.restore(&machine.snapshot());
    let mut bad = [0xff; 37];
    bad[..5].copy_from_slice(&[35, 1, 3, 0x7f, 0xed]);
    for candidate in [&mut machine, &mut replay] {
        run(candidate, 2);
        assert_eq!(
            candidate.observe_bytes(PhysicalAddress(REPLY + 37), 1),
            Some(&[0x82][..])
        );
        assert_eq!(exchange(candidate, &bad, 1), [0xf5]);
        let committed = candidate.cartridge_controller_pak().unwrap();
        assert_eq!(&committed[0x7fc0..0x7fe0], &[0; 32]);
        assert_eq!(&committed[0x7fe0..], &packet[5..]);
        let read = exchange(candidate, &[3, 33, 2, 0x7f, 0xec], 33);
        assert_eq!(read[..32], packet[5..]);
        assert_eq!(read[32], 0x82);
    }
    assert_eq!(machine.state_digest(), replay.state_digest());

    let mut restarted = with_pak(2, Box::new(*machine.cartridge_controller_pak().unwrap()));
    assert_eq!(exchange(&mut restarted, &[1, 3, 0], 3), [5, 0, 3]);
    let read = exchange(&mut restarted, &[3, 33, 2, 0x7f, 0xec], 33);
    assert_eq!(read[..32], packet[5..]);
    assert_eq!(read[32], 0x82);
}

#[test]
fn a_connected_controller_without_a_pak_returns_complemented_crc() {
    let mut machine = Machine::load_cartridge_test_program(image(4), ENTRY).unwrap();
    assert!(machine.cartridge_controller_pak().is_none());
    let mut expected = [0; 33];
    expected[32] = 0xff;
    assert_eq!(exchange(&mut machine, &[3, 33, 2, 0, 0], 33), expected);
    let mut write = [0xff; 37];
    write[..5].copy_from_slice(&[35, 1, 3, 0, 0]);
    assert_eq!(exchange(&mut machine, &write, 1), [0xf5]);
    write[4] = 1; // The controller checks the address with or without a Pak.
    assert_eq!(exchange(&mut machine, &write, 1), [0xf5]);
    assert_eq!(exchange(&mut machine, &[1, 3, 0], 3), [5, 0, 6]);
}

#[test]
fn identify_reports_the_previous_address_crc_error_across_restore() {
    // N64brew Joybus rev. 5942 assigns Info status bit 2 to a checksum
    // error in the previous controller command.
    let mut machine = with_pak(8, Box::new([0; PAK_BYTES]));
    let identify = [1, 3, 0];
    assert_eq!(exchange(&mut machine, &identify, 3), [5, 0, 3]);
    assert_eq!(exchange(&mut machine, &[3, 33, 2, 0, 1], 33)[32], 0xff);
    let mut replay = Machine::new(VirtualAddress(0));
    replay.restore(&machine.snapshot());
    for candidate in [&mut machine, &mut replay] {
        assert_eq!(exchange(candidate, &[0x81, 3, 0], 3), [0; 3]);
        assert_eq!(exchange(candidate, &identify, 3), [5, 0, 5]);
        assert_eq!(exchange(candidate, &identify, 3), [5, 0, 1]);
        assert_eq!(exchange(candidate, &[3, 33, 2, 0, 1], 33)[32], 0xff);
        assert_eq!(exchange(candidate, &[1, 4, 1], 4), [0; 4]);
        assert_eq!(exchange(candidate, &identify, 3), [5, 0, 1]);
    }
    assert_eq!(machine.state_digest(), replay.state_digest());
}

fn with_rumble_pak(transfers: usize) -> Machine {
    Machine::load_cartridge_test_program_with_rumble_pak(image(transfers), ENTRY).unwrap()
}

/// A 35-byte accessory write of 32 equal bytes to a checksummed address.
fn fill_write(address: u16, fill: u8) -> [u8; 37] {
    let mut packet = [fill; 37];
    packet[..3].copy_from_slice(&[35, 1, 3]);
    packet[3..5].copy_from_slice(&address.to_be_bytes());
    packet
}

fn filled_read(fill: u8, crc: u8) -> [u8; 33] {
    let mut reply = [fill; 33];
    reply[32] = crc;
    reply
}

// Addresses with their CRC5 and data CRC8 values come from libdragon's
// `joybus_accessory_calculate_addr_checksum` and
// `joybus_accessory_calculate_data_crc` (src/joybus/joybus_accessory.c,
// public domain): 0x8000 is 0x8001 and 0xc000 is 0xc01b; 32 bytes of 0x80
// give CRC8 0xb8, of 0xfe 0xe1, of 0x01 0xeb, and of 0x00 0x00.
const PROBE: u16 = 0x8001;
const MOTOR: u16 = 0xc01b;

#[test]
fn rumble_pak_answers_libdragon_accessory_detection() {
    // libdragon `joypad_accessory.c` writes 0..31 to the Controller Pak label
    // at 0x0000 and reads it back. A Rumble Pak returns other bytes, so it
    // writes 0x80 to the probe address and expects 0x80 back.
    let mut machine = with_rumble_pak(10);
    assert_eq!(machine.cartridge_controller_pak(), None);
    assert_eq!(machine.cartridge_rumble_motor(), Some(false));
    assert_eq!(exchange(&mut machine, &[1, 3, 0], 3), [5, 0, 3]);
    assert_eq!(exchange(&mut machine, &[1, 3, 0], 3), [5, 0, 1]);
    let mut label = [0; 37];
    label[..5].copy_from_slice(&[35, 1, 3, 0, 0]);
    for (byte, value) in label[5..].iter_mut().zip(0..) {
        *byte = value;
    }
    assert_eq!(exchange(&mut machine, &label, 1), [0x33]);
    assert_eq!(exchange(&mut machine, &[3, 33, 2, 0, 0], 33), [0; 33]);
    assert_eq!(exchange(&mut machine, &fill_write(PROBE, 0x80), 1), [0xb8]);
    let probe = [3, 33, 2, 0x80, 0x01];
    assert_eq!(exchange(&mut machine, &probe, 33), filled_read(0x80, 0xb8));
    assert_eq!(machine.cartridge_rumble_motor(), Some(false));
    // Writes below the motor blocks leave it alone, whatever bit 0 holds.
    assert_eq!(exchange(&mut machine, &fill_write(PROBE, 1), 1), [0xeb]);
    assert_eq!(exchange(&mut machine, &fill_write(0, 0xff), 1), [0x0a]);
    assert_eq!(machine.cartridge_rumble_motor(), Some(false));
    // The identifier answers through 0x8fe0 (CRC5 0x06), not at 0x9000
    // (0x1d), as in ares and Mupen64Plus.
    assert_eq!(
        exchange(&mut machine, &[3, 33, 2, 0x8f, 0xe6], 33),
        filled_read(0x80, 0xb8)
    );
    assert_eq!(exchange(&mut machine, &[3, 33, 2, 0x90, 0x1d], 33), [0; 33]);
}

#[test]
fn rumble_pak_answers_libultra_motor_init_and_drives_the_motor() {
    // libultra `osMotorInit` writes 0xfe to the probe address and fails if
    // byte 31 reads back as 0xfe (a Controller Pak), then writes 0x80 and
    // requires 0x80. `osMotorStart` and `osMotorStop` write 32 bytes of 1 or
    // 0 to 0xc000 and check the returned data CRC (libreultra `src/io/motor.c`, addresses
    // 1024 and 1536 in 32-byte blocks). Games call `osContInit` first, whose
    // status query ends the Pak's insertion report.
    let mut machine = with_rumble_pak(8);
    assert_eq!(exchange(&mut machine, &[1, 3, 0], 3), [5, 0, 3]);
    let probe = [3, 33, 2, 0x80, 0x01];
    assert_eq!(exchange(&mut machine, &fill_write(PROBE, 0xfe), 1), [0xe1]);
    assert_eq!(exchange(&mut machine, &probe, 33), filled_read(0x80, 0xb8));
    assert_eq!(exchange(&mut machine, &fill_write(PROBE, 0x80), 1), [0xb8]);
    assert_eq!(exchange(&mut machine, &probe, 33), filled_read(0x80, 0xb8));
    assert_eq!(exchange(&mut machine, &fill_write(MOTOR, 1), 1), [0xeb]);
    assert_eq!(machine.cartridge_rumble_motor(), Some(true));
    // The motor keeps running across a restore.
    let running = machine.state_digest();
    let mut replay = Machine::new(VirtualAddress(0));
    replay.restore(&machine.snapshot());
    assert_eq!(replay.cartridge_rumble_motor(), Some(true));
    assert_eq!(replay.state_digest(), running);
    for candidate in [&mut machine, &mut replay] {
        assert_eq!(exchange(candidate, &fill_write(MOTOR, 0), 1), [0]);
        assert_eq!(candidate.cartridge_rumble_motor(), Some(false));
        // A write with a bad address CRC leaves the motor alone.
        assert_eq!(
            exchange(candidate, &fill_write(MOTOR ^ 1, 1), 1),
            [0xeb ^ 0xff]
        );
        assert_eq!(candidate.cartridge_rumble_motor(), Some(false));
    }
    assert_eq!(machine.state_digest(), replay.state_digest());
}

#[test]
fn a_controller_pak_fails_the_rumble_probe() {
    // The same libultra probe on a Controller Pak reads back zeros outside its
    // 32 KiB, so `osMotorInit` rejects it, and it has no motor.
    let mut machine = with_pak(3, Box::new([0; PAK_BYTES]));
    assert_eq!(exchange(&mut machine, &[1, 3, 0], 3), [5, 0, 3]);
    assert_eq!(exchange(&mut machine, &fill_write(PROBE, 0x80), 1), [0xb8]);
    assert_eq!(exchange(&mut machine, &[3, 33, 2, 0x80, 0x01], 33), [0; 33]);
    assert_eq!(machine.cartridge_rumble_motor(), None);
    let plain = Machine::load_cartridge_test_program(image(1), ENTRY).unwrap();
    assert_eq!(plain.cartridge_rumble_motor(), None);
    assert_ne!(
        plain.state_digest(),
        with_rumble_pak(1).state_digest(),
        "a Rumble Pak is part of the state"
    );
}

#[test]
fn the_digest_tells_the_motor_states_apart() {
    // Two machines run the same frames except for the motor data.
    let digest = |fill: u8| {
        let mut machine = with_rumble_pak(3);
        assert_eq!(exchange(&mut machine, &[1, 3, 0], 3), [5, 0, 3]);
        exchange(&mut machine, &fill_write(MOTOR, fill), 1);
        exchange(&mut machine, &fill_write(PROBE, 0x80), 1);
        assert_eq!(machine.cartridge_rumble_motor(), Some(fill == 1));
        machine.state_digest()
    };
    assert_ne!(digest(1), digest(0));
}

#[test]
fn the_motor_follows_bit_0_of_writes_at_0xc000_and_above() {
    // The model's choice, following ares: guest libraries write only 0 or 1
    // at 0xc000. 0xe000 carries CRC5 0x16 (libdragon's table).
    let mut machine = with_rumble_pak(4);
    assert_eq!(exchange(&mut machine, &[1, 3, 0], 3), [5, 0, 3]);
    assert_eq!(exchange(&mut machine, &fill_write(MOTOR, 0xfe), 1), [0xe1]);
    assert_eq!(machine.cartridge_rumble_motor(), Some(false));
    assert_eq!(exchange(&mut machine, &fill_write(0xe016, 1), 1), [0xeb]);
    assert_eq!(machine.cartridge_rumble_motor(), Some(true));
    // Reads above the identifier return zero even while the motor runs, as
    // in Mupen64Plus (ares returns the motor state there).
    assert_eq!(exchange(&mut machine, &[3, 33, 2, 0xc0, 0x1b], 33), [0; 33]);
}
