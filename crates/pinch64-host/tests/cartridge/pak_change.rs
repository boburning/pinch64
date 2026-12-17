// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;
use pinch64_host::PakChange;

const RESULTS: u32 = 0xa80;
const STATUS: u32 = 0xb00;
const READ_CARD: u32 = STATUS + 0x40;
const READ_RUMBLE: u32 = STATUS + 0x80;
const WRITE_CARD: u32 = STATUS + 0xc0;
const START_MOTOR: u32 = STATUS + 0x100;
const COPY: u32 = RESULTS + 0x20;

/// Probe once per field, with all SI exchanges finished before the next
/// scanout starts. Keep a count in RDRAM to observe uninterrupted execution.
fn pak_probe(port: usize) -> Guest {
    pak_probe_copying(port, false)
}

/// With `copy`, also copy the 32 card bytes to `COPY` in a counted loop
/// after each card read, so that a compiled loop reads SI DMA data.
fn pak_probe_copying(port: usize, copy: bool) -> Guest {
    let mut guest = Guest::default().video();
    guest.data.push((EXCHANGE, exchange_routine()));
    let skip = vec![0; port];
    let mut card = [0x80; 37];
    card[..5].copy_from_slice(&[35, 1, 3, 0x7f, 0xec]);
    let mut motor = [1; 37];
    motor[..5].copy_from_slice(&[35, 1, 3, 0xc0, 0x1b]);
    let packets: [(u32, &[u8], usize); 5] = [
        (STATUS, &[1, 3, 0], 3),
        (READ_CARD, &[3, 33, 2, 0x7f, 0xec], 33),
        (READ_RUMBLE, &[3, 33, 2, 0x80, 0x01], 33),
        (WRITE_CARD, &card, 1),
        (START_MOTOR, &motor, 1),
    ];
    for (frame, packet, reply_bytes) in packets {
        guest
            .data
            .push((frame, pif_frame(&[&skip[..], packet].concat(), reply_bytes)));
    }

    guest.code.extend([
        0x3c0d_a000, // t5 = uncached RDRAM
        0x3c0b_a440, // t3 = VI
        0x340c_0064, // t4 = half-line 100, after the field starts at 36
    ]);
    let top = guest.code.len();
    guest.code.extend([
        0x8d6e_0010, // lw t6, VI_V_CURRENT
        0x15cc_fffe, // bne t6, t4, wait for half-line 100
        0,
    ]);
    let exchanges: [(u32, &[u32]); 6] = [
        (STATUS, &[5]),
        (STATUS, &[5]),
        (READ_CARD, &[5, 37]),   // first byte and CRC
        (READ_RUMBLE, &[5, 37]), // first byte and CRC
        (WRITE_CARD, &[]),
        (START_MOTOR, &[37]), // reply CRC
    ];
    let jal = 0x0c00_0000 | kseg0(EXCHANGE) >> 2 & 0x03ff_ffff;
    let mut result = RESULTS;
    for (frame, offsets) in exchanges {
        guest.code.extend([jal, 0x3404_0000 | frame]); // a0 = frame
        for &offset in offsets {
            guest.code.extend([
                0x91ae_0000 | (REPLY + port as u32 + offset), // lbu t6, reply byte
                0xa1ae_0000 | result,                         // sb t6, result byte
            ]);
            result += 1;
        }
        if copy && frame == READ_CARD {
            // The byte-copy shape that the native engine compiles, from
            // cached RDRAM after the SI DMA. The refills make every line
            // resident, so the loop compiles against live lines.
            let data = REPLY + port as u32 + 5;
            let lines = [data & !15, (data & !15) + 16, (data & !15) + 32];
            guest.code.push(0x3c05_8000); // a1 = cached RDRAM
            for line in lines {
                guest.code.push(0xbcb1_0000 | line); // cache hit invalidate D
            }
            for line in lines.into_iter().chain([COPY, COPY + 16]) {
                guest.code.push(0x90a0_0000 | line); // lbu zero, refill line
            }
            guest.code.extend([
                0x3c02_8000,        // lui v0, 0x8000
                0x3442_0000 | data, // ori v0, v0, first card byte
                0x3c06_8000,        // lui a2, 0x8000
                0x34c6_0000 | COPY, // ori a2, a2, copy
                0x240e_0020,        // addiu t6, zero, 32
                0x9048_0000,        // loop: lbu t0, 0(v0)
                0x2442_0001,        // addiu v0, v0, 1
                0xa0c8_0000,        // sb t0, 0(a2)
                0x25ce_ffff,        // addiu t6, t6, -1
                0x1dc0_fffb,        // bgtz t6, loop
                0x24c6_0001,        // addiu a2, a2, 1
                0xbcb5_0000 | COPY, // cache hit writeback invalidate D
                0xbcb5_0000 | (COPY + 16),
            ]);
        }
    }
    guest.code.extend([
        0x91ae_0000 | result, // lbu t6, probe count
        0x25ce_0001,          // addiu t6, t6, 1
        0xa1ae_0000 | result, // sb t6, probe count
        0x8d6e_0010,          // lw t6, VI_V_CURRENT
        0x11cc_fffe,          // beq t6, t4, wait until the line changes
        0,
    ]);
    let back = top as i32 - guest.code.len() as i32 - 1;
    guest.code.extend([0x1000_0000 | (back as u32 & 0xffff), 0]);
    guest
}

#[test]
fn a_running_guest_sees_controller_pak_removal_and_rumble_insertion() {
    for port in [0, 3] {
        let mut session = pak_probe(port).boot();
        let probe = |session: &mut CartridgeSession, expected: [u8; 8]| {
            assert_eq!(
                session.run_field_with_ports([Some(ControllerState::default()); 4]),
                CartridgeField::Field
            );
            assert_eq!(
                session.machine().observe_bytes(PhysicalAddress(RESULTS), 8),
                Some(expected.as_slice()),
                "port {}",
                port + 1
            );
        };
        let rumble = |session: &CartridgeSession| {
            if port == 0 {
                session.rumble()
            } else {
                session.extra_rumble(port)
            }
        };

        probe(&mut session, [0; 8]); // before the first probe's VI line
        let mut contents = Box::new([0x5a; CONTROLLER_PAK_BYTES]);
        contents[PAK_COUNTER..].fill(0xfe);
        assert_eq!(
            session.change_pak(port, PakChange::InsertController(&contents)),
            Ok(None)
        );
        // Info twice; Card byte and CRC; Rumble ID and CRC; motor-write CRC;
        // guest probe count. CRCs follow libdragon's joybus_accessory.c, as
        // recorded in pinch64-core's cartridge_controller_pak.rs.
        probe(&mut session, [3, 1, 0xfe, 0xe1, 0, 0, 0xeb, 1]);

        let card_state = session.snapshot().unwrap();
        let removed = session.change_pak(port, PakChange::Remove).unwrap();
        contents[PAK_COUNTER..].fill(0x80); // the guest's committed block
        assert_eq!(removed, Some(contents));
        assert_eq!(
            session.restore(&card_state),
            Err(RestoreError::OtherAccessories)
        );
        probe(&mut session, [2, 2, 0, 0xff, 0, 0xff, 0x14, 2]);

        assert_eq!(session.change_pak(port, PakChange::InsertRumble), Ok(None));
        assert_eq!(rumble(&session), Some(false));
        probe(&mut session, [3, 1, 0, 0, 0x80, 0xb8, 0xeb, 3]);
        assert_eq!(
            session.restore(&card_state),
            Err(RestoreError::OtherAccessories)
        );
        assert_eq!(rumble(&session), Some(true));
    }
}

/// A cartridge whose ROM differs from game_boy()'s only in its second bank.
fn other_rom() -> GameBoyCartridge {
    let mut rom = vec![0; 0x8000];
    rom[0x147] = 0x1b;
    rom[0x149] = 2;
    rom[0x4000] = 1;
    GameBoyCartridge::new(rom.into(), Some(vec![0x88; 0x2000].into())).unwrap()
}

#[test]
fn restore_refuses_another_game_boy_rom_before_replacing_its_save() {
    let guest = Guest::default().video().idle();
    let mut session = guest.boot();
    let other = other_rom();
    let mount = |cart| Some(Accessory::TransferPak(Some(cart)));
    assert!(session.set_extra_accessory(3, mount(game_boy(0x11))));
    let state = session.snapshot().unwrap();
    assert!(session.set_extra_accessory(3, mount(other)));
    let before = session.machine().state_digest();
    let result = session.restore(&state);
    assert_eq!(
        game_boy_fill(session.extra_transfer_pak(3)),
        Some(Some(0x88))
    );
    assert_eq!(result, Err(RestoreError::OtherAccessories));
    assert_eq!(session.machine().state_digest(), before);

    assert!(session.set_extra_accessory(3, Some(Accessory::TransferPak(None))));
    assert_eq!(session.restore(&state), Err(RestoreError::OtherAccessories));
    assert!(matches!(session.extra_transfer_pak(3), Some(None)));

    // State bytes name the Game Boy ROM by digest and need it mounted.
    let bytes = state.to_bytes();
    assert_eq!(
        CartridgeSnapshot::from_bytes(&bytes, &session).err(),
        Some(RestoreError::State(SnapshotError::Incompatible))
    );
    assert!(session.set_extra_accessory(3, mount(other_rom())));
    assert_eq!(
        CartridgeSnapshot::from_bytes(&bytes, &session).err(),
        Some(RestoreError::State(SnapshotError::Incompatible))
    );

    // The same ROM with changed RAM remains compatible.
    assert!(session.set_extra_accessory(3, mount(game_boy(0x77))));
    let decoded = CartridgeSnapshot::from_bytes(&bytes, &session).unwrap();
    session.restore(&decoded).unwrap();
    assert_eq!(
        game_boy_fill(session.extra_transfer_pak(3)),
        Some(Some(0x11))
    );
    let digest = session.machine().state_digest();
    session.restore(&state).unwrap();
    assert_eq!(session.machine().state_digest(), digest);
}

/// The same Pak changes reach the guest identically on the reference
/// interpreter and the native CPU engine, which players select by default.
#[cfg(feature = "native-cpu")]
#[test]
fn reference_and_native_cpu_see_the_same_pak_changes() {
    fn trace(native: bool) -> Vec<(Vec<u8>, Option<bool>, [u8; 32])> {
        let mut session = pak_probe_copying(1, true).boot();
        let mut engine = pinch64_core::NativeCpu::default();
        let mut contents = Box::new([0x5a; CONTROLLER_PAK_BYTES]);
        contents[PAK_COUNTER..].fill(0xfe);
        let changes = [
            PakChange::InsertController(&contents),
            PakChange::Remove,
            PakChange::InsertRumble,
        ];
        let mut seen = Vec::new();
        for change in [None].into_iter().chain(changes.into_iter().map(Some)) {
            if let Some(change) = change {
                session.change_pak(1, change).unwrap();
            }
            let ports = [Some(ControllerState::default()); 4];
            let field = if native {
                session.run_native_field_with_ports(ports, &mut engine)
            } else {
                session.run_field_with_ports(ports)
            };
            assert_eq!(field, CartridgeField::Field);
            let results = session
                .machine()
                .observe_bytes(PhysicalAddress(RESULTS), 0x40);
            seen.push((
                results.unwrap().to_vec(),
                session.extra_rumble(1),
                session.machine().state_digest(),
            ));
        }
        // The comparison means nothing unless the compiled copy loop ran:
        // it reads and writes one byte per iteration.
        let stats = engine.stats();
        assert!(
            !native
                || stats.iterations >= 62
                    && stats.byte_reads >= 62
                    && stats.byte_writes == stats.byte_reads,
            "{stats:?}"
        );
        seen
    }
    let reference = trace(false);
    // The guest observes the inserted card, its removal and the Rumble Pak
    // (see a_running_guest_sees_controller_pak_removal_and_rumble_insertion).
    assert_eq!(reference[1].0[..8], [3, 1, 0xfe, 0xe1, 0, 0, 0xeb, 1]);
    // The guest loop copied the 32 card bytes, then fresh replies after
    // the card left: the invalidated lines did not keep the card's data.
    assert_eq!(reference[1].0[0x20..], [0xfe; 32]);
    assert_eq!(reference[2].0[0x20..], [0; 32]);
    assert_eq!(reference[3].0[0x20..], [0; 32]);
    assert_eq!(reference[3].1, Some(true));
    assert_eq!(trace(true), reference);
}
