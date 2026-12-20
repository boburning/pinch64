// SPDX-License-Identifier: GPL-3.0-or-later

//! The Snap Station link driven through libultra-style Pak frames, in the
//! order Pokémon Snap uses it (J. Chambers' 2021 reverse engineering): the
//! 0x8000 probe, the save steps 0xcc and 0x33, the reset step 0x5a, then the
//! photo display 0x01, 0x02 per photo and 0x04. The CRC literals come from
//! libultra's data CRC, computed apart from the model; those of the echoed
//! save and reset steps (0x27, 0xaa, 0x59) match the replies Chambers
//! reports.
//! The half-second photo hold is this emulator's choice.

use super::tests::{complete_reply, issue_reply};
use super::{Accessory, Si};
use crate::{GUEST_TICKS_PER_SECOND, GuestTime};

/// Guest ticks in `ms` milliseconds.
const fn ms(ms: u64) -> u64 {
    ms * GUEST_TICKS_PER_SECOND / 1000
}

/// libultra's Pak block addresses with their checksum.
const PROBE: [u8; 2] = [0x80, 0x01];
const STEP: [u8; 2] = [0xc0, 0x1b];

/// Run one frame on port 1 at guest tick `at` and return the PIF RAM.
fn transfer(si: &mut Si, frame: &[u8], at: u64) -> [u8; 64] {
    let mut ram = issue_reply(si, frame, at, at + 10, false);
    let mut reply = [0; 64];
    reply.copy_from_slice(&si.pending.as_ref().expect("a read").bytes);
    complete_reply(si, &mut ram, at + 12, &reply);
    reply
}

/// The 32 data bytes and CRC of a block read on port 1 at `address`.
fn read_block(si: &mut Si, address: [u8; 2], at: u64) -> ([u8; 32], u8) {
    let mut frame = vec![3, 33, 2, address[0], address[1]];
    frame.extend([0xff; 33]);
    frame.push(0xfe);
    let reply = transfer(si, &frame, at);
    assert_eq!(reply[1], 33, "no error flags");
    (reply[5..37].try_into().unwrap(), reply[37])
}

/// Write 32 bytes of `value` to the block at `address` on port 1 and
/// return the data CRC the accessory answers.
fn write_block(si: &mut Si, address: [u8; 2], value: u8, at: u64) -> u8 {
    let mut frame = vec![35, 1, 3, address[0], address[1]];
    frame.extend([value; 32]);
    frame.extend([0xff, 0xfe]);
    transfer(si, &frame, at)[37]
}

/// What a 0xc000 read returns: zeros, then this byte last.
fn step(last: u8, crc: u8) -> ([u8; 32], u8) {
    let mut data = [0; 32];
    data[31] = last;
    (data, crc)
}

/// Ask port 1 for its status at `at` and return the slot byte.
fn slot_status(si: &mut Si, at: u64) -> u8 {
    transfer(si, &[1, 3, 0, 0xff, 0xff, 0xff, 0xfe], at)[5]
}

/// A station in port 1 at this step, with its insertion reported.
fn station_at(step: u8) -> Si {
    let mut si = Si::cartridge(None);
    si.attach_snap_station(step, 0);
    assert_eq!(slot_status(&mut si, 0), 3);
    assert_eq!(slot_status(&mut si, 100), 1);
    si
}

#[test]
fn the_game_finds_the_station_and_saves_through_it() {
    let mut si = station_at(0);
    // The probe: 32 0xfe, then 32 0x85 written, and 0x85 read back. The
    // write-up's log shows zeros read after the 0xfe write; the model always
    // answers 0x85, as Chambers' Project64 station does. libultra's data
    // CRC of 32 0x85 bytes is 0xf5.
    write_block(&mut si, PROBE, 0xfe, ms(1));
    assert_eq!(read_block(&mut si, PROBE, ms(2)), ([0x85; 32], 0xf5));
    write_block(&mut si, PROBE, 0x85, ms(3));
    assert_eq!(read_block(&mut si, PROBE, ms(4)), ([0x85; 32], 0xf5));
    // Before any step, and around the save, 0xc000 echoes the last step.
    assert_eq!(read_block(&mut si, STEP, ms(5)), step(0, 0));
    // A write answers the CRC of the 32 bytes written; the reads after it
    // answer 0x27 and 0xaa, as logged.
    assert_eq!(write_block(&mut si, STEP, 0xcc, ms(10)), 0x8b);
    assert_eq!(read_block(&mut si, STEP, ms(11)), step(0xcc, 0x27));
    assert_eq!(write_block(&mut si, STEP, 0x33, ms(500)), 0x81);
    assert_eq!(read_block(&mut si, STEP, ms(501)), step(0x33, 0xaa));
    // Other blocks read zero.
    assert_eq!(read_block(&mut si, [0x00, 0x00], ms(502)), ([0; 32], 0));
    let status = si.snap_station(0).unwrap();
    assert_eq!((status.step, status.photos_shown), (0x33, 0));
    assert!(!status.reset_requested);
}

#[test]
fn the_reset_step_keeps_the_game_waiting_until_the_console_resets() {
    let mut si = station_at(0);
    assert_eq!(write_block(&mut si, STEP, 0x5a, ms(10)), 0xd1);
    // Busy until the host resets the console. 0xb3 is the CRC of 31 zeros
    // and 0x08.
    for at in [ms(11), ms(1_000), ms(60_000)] {
        assert_eq!(read_block(&mut si, STEP, at), step(0x08, 0xb3));
    }
    assert!(si.snap_station(0).unwrap().reset_requested);
    // After the reset the station is back with its step, no longer busy.
    let mut si = station_at(0x5a);
    assert_eq!(read_block(&mut si, STEP, ms(1)), step(0x5a, 0x59));
    assert!(!si.snap_station(0).unwrap().reset_requested);
}

#[test]
fn each_photo_is_held_for_half_a_second() {
    let mut si = station_at(0);
    write_block(&mut si, STEP, 0x01, ms(10));
    for photo in 0..16u64 {
        // The exchange runs at the frame's read, 10 ticks after `at`.
        let shown = ms(100 + photo * 1_000);
        write_block(&mut si, STEP, 0x02, shown - 10);
        let status = si.snap_station(0).unwrap();
        assert_eq!(u64::from(status.photos), photo + 1);
        assert_eq!(u64::from(status.photos_shown), photo + 1);
        assert_eq!(status.shown_at, Some(GuestTime::from_ticks(shown)));
        // Busy through the hold's last tick, then the step again. 0x8f is
        // the CRC of 31 zeros and 0x02.
        assert_eq!(read_block(&mut si, STEP, shown), step(0x08, 0xb3));
        assert_eq!(
            read_block(&mut si, STEP, shown + ms(500) - 11),
            step(0x08, 0xb3)
        );
        assert_eq!(
            read_block(&mut si, STEP, shown + ms(500) - 10),
            step(0x02, 0x8f)
        );
    }
    // The display's end, and a new display starts counting again.
    write_block(&mut si, STEP, 0x04, ms(20_000));
    assert_eq!(read_block(&mut si, STEP, ms(20_001)).0[31], 0x04);
    write_block(&mut si, STEP, 0x01, ms(21_000));
    let status = si.snap_station(0).unwrap();
    assert_eq!(
        (status.step, status.photos, status.photos_shown),
        (0x01, 0, 16)
    );
}

#[test]
fn the_station_works_in_port_4_and_survives_snapshots() {
    let mut si = Si::cartridge(None);
    assert!(si.set_cartridge_controller(3, Some(Default::default())));
    assert!(si.set_extra_pak(
        3,
        Some(Accessory::SnapStation {
            step: 0,
            photos_shown: 0
        }),
        GuestTime::from_ticks(0),
    ));
    assert!(si.snap_station(3).is_some());
    assert_eq!(si.snap_station(0), None);
    // Port 4's packets follow three skipped channels.
    transfer(&mut si, &[0, 0, 0, 1, 3, 0, 0xff, 0xff, 0xff, 0xfe], ms(1));
    let mut probe = vec![0, 0, 0, 3, 33, 2, PROBE[0], PROBE[1]];
    probe.extend([0xff; 33]);
    probe.push(0xfe);
    assert_eq!(transfer(&mut si, &probe, ms(2))[8], 0x85);
    let mut photo = vec![0, 0, 0, 35, 1, 3, STEP[0], STEP[1]];
    photo.extend([0x02; 32]);
    photo.extend([0xff, 0xfe]);
    transfer(&mut si, &photo, ms(3) - 10);

    let fingerprint = |si: &Si| {
        let mut bytes = Vec::new();
        si.encode_cartridge(&mut bytes);
        bytes
    };
    let bytes = postcard::to_allocvec(&si).unwrap();
    let restored: Si = postcard::from_bytes(&bytes).unwrap();
    assert_eq!(fingerprint(&restored), fingerprint(&si));
    assert!(restored.same_cartridge_paks(&si));
    assert_eq!(restored.snap_station(3), si.snap_station(3));
    let status = restored.snap_station(3).unwrap();
    assert_eq!((status.step, status.photos_shown), (0x02, 1));
    assert_eq!(status.shown_at, Some(GuestTime::from_ticks(ms(3))));
    // A station's state shows in the fingerprint, and another device in
    // its place does not restore. Two consoles that differ only in the
    // station's step or photo count have different fingerprints.
    let station = |step, photos_shown| {
        let mut si = Si::cartridge(None);
        si.set_cartridge_controller(3, Some(Default::default()));
        si.set_extra_pak(
            3,
            Some(Accessory::SnapStation { step, photos_shown }),
            GuestTime::from_ticks(0),
        );
        si
    };
    let fresh = station(0, 0);
    assert_ne!(fingerprint(&fresh), fingerprint(&station(0x33, 0)));
    assert_ne!(fingerprint(&fresh), fingerprint(&station(0, 1)));
    assert!(fresh.same_cartridge_paks(&si));
    let mut rumble = Si::cartridge(None);
    rumble.set_cartridge_controller(3, Some(Default::default()));
    rumble.set_extra_pak(3, Some(Accessory::RumblePak), GuestTime::from_ticks(0));
    assert!(!rumble.same_cartridge_paks(&si));
}
