// SPDX-License-Identifier: GPL-3.0-or-later

//! The Bio Sensor read through libultra-style Pak frames. The expected bytes
//! follow Raphnet's measurements (every byte 0x00 during a pulse, 0x03
//! between pulses, read from 0xc000), not the model. The pulse timing is
//! this emulator's synthetic choice: a beat every 60 / BPM seconds of guest
//! time from the insertion, lasting 200 ms or half the period.

use super::tests::{complete_reply, issue_reply};
use super::{Accessory, Si};
use crate::{GUEST_TICKS_PER_SECOND, GuestTime};

/// Guest ticks in `ms` milliseconds.
const fn ms(ms: u64) -> u64 {
    ms * GUEST_TICKS_PER_SECOND / 1000
}

/// libultra's Pak block addresses with their checksum: 0xc000 is the
/// address Rumble Pak motor writes use (`0xc01b`), 0x8000 the probe.
const PULSE: [u8; 2] = [0xc0, 0x1b];
const PROBE: [u8; 2] = [0x80, 0x01];

/// Run one frame on port 1 at guest tick `at` and return the PIF RAM.
fn transfer(si: &mut Si, frame: &[u8], at: u64) -> [u8; 64] {
    let mut ram = issue_reply(si, frame, at, at + 10, false);
    let mut reply = [0; 64];
    reply.copy_from_slice(&si.pending.as_ref().expect("a read").bytes);
    complete_reply(si, &mut ram, at + 12, &reply);
    reply
}

/// The Info status byte of the accessory slot on port 1.
fn slot_status(si: &mut Si, at: u64) -> u8 {
    let reply = transfer(si, &[1, 3, 0, 0xff, 0xff, 0xff, 0xfe], at);
    reply[5]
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

/// A Bio Sensor in port 1, inserted at guest tick 0, with its insertion
/// reported.
fn sensor(beats_per_minute: u16) -> Si {
    let mut si = Si::cartridge(None);
    si.attach_bio_sensor(beats_per_minute, GuestTime::from_ticks(0));
    // A new accessory reports its insertion once (status 3), then 1.
    assert_eq!(slot_status(&mut si, 0), 3);
    assert_eq!(slot_status(&mut si, 100), 1);
    si
}

#[test]
fn the_sensor_beats_at_the_chosen_rate() {
    let mut si = sensor(60);
    // libultra's data CRC of 32 0x00 bytes is 0x00, of 32 0x03 bytes 0xb8.
    let beat = ([0x00; 32], 0x00);
    let rest = ([0x03; 32], 0xb8);
    // One beat a second, each lasting 200 ms.
    for (at, expected) in [
        (ms(100), beat),
        (ms(199), beat),
        // The exchange runs at the frame's read, 10 ticks after `at`: the
        // beat's last tick, then its end.
        (ms(200) - 11, beat),
        (ms(200) - 10, rest),
        (ms(201), rest),
        (ms(900), rest),
        (ms(1_050), beat),
        (ms(1_300), rest),
        (ms(60_010), beat),
    ] {
        assert_eq!(read_block(&mut si, PULSE, at), expected, "at {at}");
    }
    // Other blocks read zero, and writes change nothing.
    assert_eq!(read_block(&mut si, PROBE, ms(2_050)), ([0; 32], 0));
    let mut write = vec![35, 1, 3, PULSE[0], PULSE[1]];
    write.extend([0x01; 32]);
    write.extend([0xff, 0xfe]);
    transfer(&mut si, &write, ms(2_060));
    assert_eq!(read_block(&mut si, PULSE, ms(2_070)), beat);
    assert_eq!(read_block(&mut si, PULSE, ms(2_500)), rest);
}

#[test]
fn a_fast_beat_lasts_half_its_period_and_zero_never_beats() {
    // 200 beats a minute: every 300 ms, each beat 150 ms long.
    let mut si = sensor(200);
    for (at, beating) in [
        (ms(140), true),
        (ms(160), false),
        (ms(310), true),
        (ms(460), false),
    ] {
        let (data, _) = read_block(&mut si, PULSE, at);
        assert_eq!(data, [if beating { 0x00 } else { 0x03 }; 32], "at {at}");
    }
    let mut si = sensor(0);
    for at in [ms(1), ms(500), ms(1_000)] {
        assert_eq!(read_block(&mut si, PULSE, at).0, [0x03; 32]);
    }
}

#[test]
fn the_sensor_counts_from_its_insertion_in_any_port() {
    let mut si = Si::cartridge(None);
    // Controller 3, with the sensor in its Pak slot.
    assert!(si.set_cartridge_controller(2, Some(Default::default())));
    let inserted = ms(5_500);
    assert!(si.set_extra_pak(
        2,
        Some(Accessory::BioSensor {
            beats_per_minute: 60
        }),
        GuestTime::from_ticks(inserted),
    ));
    assert_eq!(si.bio_sensor(2), Some(60));
    assert_eq!(si.bio_sensor(0), None);
    assert_eq!(si.bio_sensor(1), None);
    // Port 3's packet follows two skipped channels.
    let read = |si: &mut Si, at: u64| {
        let mut frame = vec![0, 0, 3, 33, 2, PULSE[0], PULSE[1]];
        frame.extend([0xff; 33]);
        frame.push(0xfe);
        let reply = transfer(si, &frame, at);
        reply[7]
    };
    transfer(&mut si, &[0, 0, 1, 3, 0, 0xff, 0xff, 0xff, 0xfe], inserted);
    // A beat starts at the insertion, not at a whole second of guest time.
    assert_eq!(read(&mut si, inserted + ms(100)), 0x00);
    assert_eq!(read(&mut si, inserted + ms(600)), 0x03);
    assert_eq!(read(&mut si, inserted + ms(1_100)), 0x00);
}

#[test]
fn snapshots_restores_and_fingerprints_keep_the_rate_and_phase() {
    let fingerprint = |si: &Si| {
        let mut bytes = Vec::new();
        si.encode_cartridge(&mut bytes);
        bytes
    };
    let mut si = sensor(72);
    let other_rate = sensor(73);
    let mut rumble = Si::cartridge(None);
    rumble.attach_rumble_pak();
    assert!(!si.same_cartridge_paks(&other_rate));
    assert!(!si.same_cartridge_paks(&rumble));
    assert_ne!(fingerprint(&si), fingerprint(&other_rate));

    let bytes = postcard::to_allocvec(&si).unwrap();
    let mut restored: Si = postcard::from_bytes(&bytes).unwrap();
    assert_eq!(fingerprint(&restored), fingerprint(&si));
    assert!(restored.same_cartridge_paks(&si));
    assert_eq!(restored.bio_sensor(0), Some(72));
    // The restored sensor keeps its insertion time: 72 beats a minute is a
    // beat every 833 ms from tick 0.
    for (at, beating) in [(ms(100), true), (ms(500), false), (ms(900), true)] {
        let data = [if beating { 0x00 } else { 0x03 }; 32];
        assert_eq!(read_block(&mut restored, PULSE, at).0, data, "at {at}");
        assert_eq!(read_block(&mut si, PULSE, at).0, data, "at {at}");
    }
}
