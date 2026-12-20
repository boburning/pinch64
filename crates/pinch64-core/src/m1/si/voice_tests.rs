// SPDX-License-Identifier: GPL-3.0-or-later

//! The Voice Recognition Unit driven by the PIF frames that ultralib's
//! `src/voice` functions build, with the unit in port 4 (channel 3).
//! Expected bytes follow those functions' layouts and checks, not the model.

use super::tests::{complete_reply, issue_reply};
use super::{ControllerState, Si, Utterance};

const CHANNEL: usize = 3;

/// `__osVoiceContDataCrc`, transcribed from ultralib `voicecrc.c`.
fn library_data_crc(data: &[u8]) -> u8 {
    let mut temp: u32 = 0;
    for &byte in data {
        let mut bit = 0x80;
        while bit != 0 {
            temp <<= 1;
            if byte & bit != 0 {
                if temp & 0x100 != 0 {
                    temp ^= 0x84;
                } else {
                    temp += 1;
                }
            } else if temp & 0x100 != 0 {
                temp ^= 0x85;
            }
            bit >>= 1;
        }
    }
    for _ in 0..8 {
        temp <<= 1;
        if temp & 0x100 != 0 {
            temp ^= 0x85;
        }
    }
    temp as u8
}

/// `__osContAddressCrc`, transcribed from ultralib `crc.c`.
fn library_address_crc(address: u16) -> u8 {
    let mut temp: u32 = 0;
    let mut bit: u32 = 0x400;
    while bit != 0 {
        temp <<= 1;
        if u32::from(address) & bit != 0 {
            if temp & 0x20 != 0 {
                temp ^= 0x14;
            } else {
                temp += 1;
            }
        } else if temp & 0x20 != 0 {
            temp ^= 0x15;
        }
        bit >>= 1;
    }
    for _ in 0..5 {
        temp <<= 1;
        if temp & 0x20 != 0 {
            temp ^= 0x15;
        }
    }
    (temp & 0x1f) as u8
}

/// Run one frame: upload it and read the PIF RAM back without timing.
fn transfer(si: &mut Si, frame: &[u8]) -> [u8; 64] {
    let mut ram = issue_reply(si, frame, 0, 10, false);
    let mut reply = [0; 64];
    reply.copy_from_slice(&si.pending.as_ref().expect("a read").bytes);
    complete_reply(si, &mut ram, 12, &reply);
    reply
}

/// A frame that skips channels 0–2 and ends after `packet`.
fn frame(packet: &[u8]) -> Vec<u8> {
    let mut frame = vec![0; CHANNEL];
    frame.extend(packet);
    frame.push(0xfe);
    frame
}

/// The address bytes of address 0, as every voice transfer sends them.
fn address() -> [u8; 2] {
    [0, library_address_crc(0)]
}

/// `__osVoiceGetStatus`: the device type and status byte.
fn status(si: &mut Si) -> [u8; 3] {
    let reply = transfer(si, &frame(&[1, 3, 0, 0xff, 0xff, 0xff]));
    assert_eq!(reply[CHANNEL + 1], 3, "no error flags");
    reply[CHANNEL + 3..CHANNEL + 6].try_into().unwrap()
}

/// `__osVoiceContRead2`: the status and error bytes, CRC checked.
fn read2(si: &mut Si) -> [u8; 2] {
    let [high, low] = address();
    let reply = transfer(si, &frame(&[0xff, 3, 3, 0x0b, high, low, 0xff, 0xff, 0xff]));
    let data = [reply[CHANNEL + 6], reply[CHANNEL + 7]];
    assert_eq!(reply[CHANNEL + 8], library_data_crc(&data));
    data
}

/// `__osVoiceContWrite4`, checking the echoed data CRC.
fn write4(si: &mut Si, data: [u8; 4]) {
    let [high, low] = address();
    let mut packet = vec![0xff, 7, 1, 0x0c, high, low];
    packet.extend(data);
    packet.push(0xff);
    let reply = transfer(si, &frame(&packet));
    assert_eq!(reply[CHANNEL + 10], library_data_crc(&data));
}

/// `__osVoiceContWrite20`, checking the echoed data CRC.
fn write20(si: &mut Si, data: &[u8]) {
    let [high, low] = address();
    let mut packet = vec![0xff, 23, 1, 0x0a, high, low];
    packet.extend(data);
    packet.push(0xff);
    let reply = transfer(si, &frame(&packet));
    assert_eq!(reply[CHANNEL + 26], library_data_crc(data));
}

/// `__osVoiceContRead36`: the 36 result bytes, CRC checked.
fn read36(si: &mut Si) -> [u8; 36] {
    let [high, low] = address();
    let mut packet = vec![0xff, 3, 37, 0x09, high, low];
    packet.extend([0xff; 37]);
    let reply = transfer(si, &frame(&packet));
    let data: [u8; 36] = reply[CHANNEL + 6..CHANNEL + 42].try_into().unwrap();
    assert_eq!(reply[CHANNEL + 42], library_data_crc(&data));
    data
}

/// `__osVoiceSetADConverter`: the reply byte, whose bit 0 is an error.
fn set_converter(si: &mut Si, data: u8, check: u8) -> u8 {
    let reply = transfer(si, &frame(&[3, 1, 0x0d, data, check, 0xff]));
    reply[CHANNEL + 5]
}

/// The error code `__osVoiceCheckResult` shifts into bits 8–15.
fn check_result(si: &mut Si) -> u8 {
    assert_eq!(status(si)[2] & 1, 0, "not busy");
    let [command, error] = read2(si);
    assert_eq!(command & 0x40, 0);
    error
}

/// `osVoiceInit` with its five converter bytes.
fn init(si: &mut Si) {
    assert_eq!(status(si), [0, 1, 0]);
    // __osContChannelReset: a line reset on the unit's channel.
    let reset = transfer(si, &[0, 0, 0, 0xfd, 0xfe]);
    assert_eq!(&reset[..5], &[0, 0, 0, 0xfd, 0xfe]);
    for byte in [0x1e, 0x6e, 0x08, 0x56, 0x03] {
        assert_eq!(
            set_converter(si, byte, library_address_crc(u16::from(byte) << 3)),
            0
        );
    }
    assert_eq!(status(si)[2] & 2, 0);
    write4(si, [0, 0, 1, 0]);
    assert_eq!(check_result(si), 0);
}

/// `osVoiceSetWord`'s 40-byte buffer for `word`, an even-length string.
fn word_buffer(word: &[u8]) -> [u8; 40] {
    let k = word.len();
    let mut buf = [0; 40];
    for j in (0..k).step_by(2) {
        buf[39 - k + j] = word[j];
        buf[38 - k + j] = word[j + 1];
    }
    buf[34 - k] = 3;
    buf
}

/// `osVoiceSetWord`, returning the checked error code.
fn set_word(si: &mut Si, word: &[u8]) -> u8 {
    let buf = word_buffer(word);
    if word.len() >= 15 {
        write20(si, &buf[..20]);
    }
    write20(si, &buf[20..]);
    check_result(si)
}

/// `osVoiceGetReadData` from mode 1 when the unit has heard something.
struct Result {
    answer_num: u8,
    answers: [u16; 5],
    status: u8,
}

fn read_data(si: &mut Si) -> Result {
    assert_eq!(status(si)[2] & 1, 0);
    let command = read2(si)[0] & 7;
    assert!(command == 0 || command == 7, "result not ready: {command}");
    write4(si, [0, 0, 6, 0]);
    let temp = read36(si);
    let field = |at: usize| u16::from_le_bytes([temp[at], temp[at + 1]]);
    assert_eq!(field(4), 0, "no warnings");
    // Nominal level, signal-to-noise and duration, little-endian.
    assert_eq!([field(8), field(10), field(12)], [3_000, 3_000, 800]);
    Result {
        answer_num: temp[6],
        answers: std::array::from_fn(|i| field(14 + 4 * i)),
        status: temp[34] & 7,
    }
}

fn unit() -> Si {
    let mut si = Si::cartridge(None);
    assert!(si.set_cartridge_controller(0, Some(ControllerState::default())));
    assert!(si.attach_voice(CHANNEL));
    si
}

const HELLO: &[u8] = &[0x82, 0xb1, 0x82, 0xf1];
const LONG: &[u8] = &[
    0x82, 0xa8, 0x82, 0xcd, 0x82, 0xe6, 0x82, 0xa4, 0x82, 0xb2, 0x82, 0xb4, 0x82, 0xa2, 0x82, 0xdc,
];

#[test]
fn library_crcs_match_the_unit() {
    for length in 1..=40 {
        let data: Vec<u8> = (0..length).map(|i| (i * 37 + length) as u8).collect();
        assert_eq!(
            super::controller_pak::data_crc(&data),
            library_data_crc(&data)
        );
    }
    for address in [0, 0x8, 0x7f8, 0x400] {
        let codeword = (address << 5) | u16::from(library_address_crc(address));
        assert!(super::controller_pak::valid_address_crc(codeword));
        assert!(!super::controller_pak::valid_address_crc(codeword ^ 1));
    }
}

#[test]
fn the_unit_takes_the_port_of_a_controller() {
    let mut si = Si::cartridge(None);
    assert!(si.set_cartridge_controller(CHANNEL, Some(ControllerState::default())));
    assert!(!si.attach_voice(CHANNEL));
    assert!(si.set_cartridge_controller(CHANNEL, None));
    assert!(!si.attach_voice(0));
    assert!(!si.attach_voice(4));
    assert!(si.attach_voice(CHANNEL));
    assert!(!si.attach_voice(1), "one unit");
    assert!(!si.set_cartridge_controller(CHANNEL, Some(ControllerState::default())));
    assert!(si.set_cartridge_controller(CHANNEL, None));
    assert_eq!(si.voice_port(), Some(CHANNEL));
}

#[test]
fn a_four_port_read_gets_no_response_from_the_unit() {
    let mut si = unit();
    let slot = [0xff, 1, 4, 1, 0xff, 0xff, 0xff, 0xff];
    let mut request = slot.repeat(4);
    request.push(0xfe);
    let reply = transfer(&mut si, &request);
    // Port 1 answers, ports 2 and 3 are empty, port 4 holds the unit.
    assert_eq!(reply[2], 4);
    assert_eq!(&reply[4..8], &[0; 4]);
    for port in 1..4 {
        assert_eq!(reply[8 * port + 2], 0x84);
        assert_eq!(&reply[8 * port + 4..8 * port + 8], &[0xff; 4]);
    }
}

#[test]
fn init_load_and_recognize_a_word() {
    let mut si = unit();
    init(&mut si);
    // ClearDictionary(2), then two words, the second sent in two blocks.
    write4(&mut si, [2, 0, 2, 0]);
    assert_eq!(check_result(&mut si), 0);
    assert_eq!(set_word(&mut si, HELLO), 0);
    assert_eq!(set_word(&mut si, LONG), 0);
    assert_eq!(set_word(&mut si, HELLO), 1, "memory full");
    let words = si.voice_words().unwrap();
    assert_eq!(words.len(), 2);
    assert_eq!(&*words[0], HELLO);
    assert_eq!(&*words[1], LONG);

    // The unit listens after init, and a word outside the dictionary is refused.
    assert!(si.voice_listening());
    assert!(!si.hear(Utterance::Word(2)));
    assert!(si.hear(Utterance::Word(1)));
    assert!(!si.hear(Utterance::Word(0)), "one utterance per result");
    let result = read_data(&mut si);
    assert_eq!(result.answer_num, 1);
    assert_eq!(result.answers, [1, 0x7fff, 0x7fff, 0x7fff, 0x7fff]);
    assert_eq!(result.status, 0);
    // Once read, the unit listens again.
    assert_eq!(read2(&mut si)[0] & 7, 1);
    assert!(si.voice_listening());

    assert!(si.hear(Utterance::Unmatched));
    let result = read_data(&mut si);
    assert_eq!(result.answer_num, 0);
    assert_eq!(result.answers[0], 0x7fff);
}

#[test]
fn start_and_stop_control_listening() {
    let mut si = unit();
    init(&mut si);
    write4(&mut si, [0, 0, 7, 0]);
    assert_eq!(check_result(&mut si), 0);
    assert_eq!(read2(&mut si)[0] & 7, 0);
    assert!(!si.voice_listening());
    assert!(!si.hear(Utterance::Unmatched));
    write4(&mut si, [5, 0, 0, 0]);
    assert_eq!(check_result(&mut si), 0);
    assert_eq!(read2(&mut si)[0] & 7, 1);
    assert!(si.hear(Utterance::Unmatched));
    assert_eq!(read2(&mut si)[0] & 7, 7);
    // Stopping drops what was heard.
    write4(&mut si, [0, 0, 7, 0]);
    write4(&mut si, [5, 0, 0, 0]);
    assert_eq!(read2(&mut si)[0] & 7, 1);
    assert!(si.voice_listening());
}

#[test]
fn malformed_words_masks_and_reset() {
    let mut si = unit();
    init(&mut si);
    write4(&mut si, [2, 0, 4, 0]);
    // A block without a marker, and a word without its zero halfword.
    write20(&mut si, &[0; 20]);
    assert_eq!(check_result(&mut si), 2);
    let mut buf = word_buffer(HELLO);
    buf[37 - HELLO.len()] = 0x11;
    write20(&mut si, &buf[20..]);
    assert_eq!(check_result(&mut si), 2);
    assert_eq!(si.voice_words().unwrap().len(), 0);
    // osVoiceMaskDictionary(pattern, 3) for three words.
    let pattern = [0xa5, 0x0f, 0x00];
    let mut mask = [0; 20];
    mask[14] = 4;
    mask[16..19].copy_from_slice(&pattern);
    write20(&mut si, &mask);
    assert_eq!(check_result(&mut si), 0);
    assert_eq!(set_word(&mut si, HELLO), 0);
    // A reset empties the unit.
    let reply = transfer(&mut si, &frame(&[1, 3, 0xff, 0, 0, 0]));
    assert_eq!(&reply[CHANNEL + 3..CHANNEL + 6], &[0, 1, 0]);
    assert_eq!(si.voice_words().unwrap().len(), 0);
    assert_eq!(read2(&mut si), [0, 0]);
}

/// Whether the unit's machine accepts `frame` as a configured request.
fn parses(si: &Si, frame: &[u8]) -> bool {
    let mut bytes = [0; 64];
    bytes[..frame.len()].copy_from_slice(frame);
    bytes[63] = 1;
    let super::Joybus::Cartridge(cartridge) = &si.joybus else {
        unreachable!("cartridge SI")
    };
    cartridge.packet_layout(&bytes).is_some()
}

fn with_reply(packet: &[u8], rx: usize) -> Vec<u8> {
    let mut packet = packet.to_vec();
    packet.extend(std::iter::repeat_n(0xff, rx));
    packet
}

#[test]
fn unqualified_voice_packets_are_unsupported() {
    let si = unit();
    let [high, low] = address();
    assert!(parses(
        &si,
        &frame(&with_reply(&[0xff, 3, 3, 0x0b, high, low], 3))
    ));
    for packet in [
        // An address other than 0.
        with_reply(&[0xff, 3, 3, 0x0b, 0, 0x01], 3),
        // A four-byte command the library never sends.
        with_reply(&[0xff, 7, 1, 0x0c, 0, 0, 9, 0, 0, 0], 1),
        // A READ36 with a short receive.
        with_reply(&[0xff, 3, 3, 0x09, 0, 0], 3),
        // A converter byte with a bad check.
        with_reply(&[3, 1, 0x0d, 0x1e, 0x0d], 1),
        // A Controller Pak read.
        with_reply(&[3, 33, 2, 0, 0], 33),
    ] {
        assert!(!parses(&si, &frame(&packet)), "{packet:02x?}");
    }
    // A voice command on port 1, which has a controller.
    let mut controller = with_reply(&[0xff, 3, 3, 0x0b, 0, 0], 3);
    controller.push(0xfe);
    assert!(!parses(&si, &controller));
}

#[test]
fn timed_voice_transfers_take_their_wire_time() {
    // The settled one-port READ service moves five bytes in 19,500 Count;
    // each further byte adds 1,500 Count. READ36 moves 40, SWRITE 4.
    let check = library_address_crc(0x1e << 3);
    for (packet, bytes) in [
        (with_reply(&[0xff, 3, 37, 0x09, 0, 0], 37), 40),
        (with_reply(&[3, 1, 0x0d, 0x1e, check], 1), 4),
    ] {
        let mut si = unit();
        let read_at = 20_000;
        let _ = issue_reply(&mut si, &frame(&packet), 0, read_at, true);
        let due = read_at + 2 * (19_500 + 1_500 * bytes - 1_500 * 5);
        assert_eq!(si.next_due(), Some(due));
    }
}

#[test]
fn long_entries_clear_and_a_restart_discards_what_was_heard() {
    let mut si = unit();
    init(&mut si);
    write4(&mut si, [2, 0, 3, 0]);
    assert_eq!(check_result(&mut si), 0);
    // An 80-byte entry in four blocks, its marker in the first: zero,
    // marker 3, zero, 36 nonzero halfwords and the final zero.
    let mut entry = vec![0, 0, 3, 0, 0, 0];
    let word: Vec<u8> = (0..72).map(|i| 0x10 + i as u8).collect();
    for pair in word.chunks(2) {
        entry.extend([pair[1], pair[0]]);
    }
    entry.extend([0, 0]);
    assert_eq!(entry.len(), 80);
    for block in entry.chunks(20) {
        write20(&mut si, block);
    }
    assert_eq!(check_result(&mut si), 0);
    assert_eq!(&*si.voice_words().unwrap()[0], word.as_slice());
    // A new clear empties the dictionary.
    write4(&mut si, [2, 0, 1, 0]);
    assert_eq!(check_result(&mut si), 0);
    assert_eq!(si.voice_words().unwrap().len(), 0);
    assert_eq!(set_word(&mut si, HELLO), 0);
    assert_eq!(set_word(&mut si, HELLO), 1, "capacity one");

    // Start, stop and init drop an unread utterance; a read delivers one.
    assert!(si.hear(Utterance::Word(0)));
    write4(&mut si, [5, 0, 0, 0]);
    assert_eq!(read2(&mut si)[0] & 7, 1);
    assert!(si.voice_listening());
    let outcomes = si.voice_outcomes().unwrap();
    assert_eq!((outcomes.delivered, outcomes.discarded), (0, 1));
    assert!(si.hear(Utterance::Word(0)));
    let _ = read_data(&mut si);
    let outcomes = si.voice_outcomes().unwrap();
    assert_eq!((outcomes.delivered, outcomes.discarded), (1, 1));
    // A result read with nothing heard delivers nothing.
    write4(&mut si, [0, 0, 6, 0]);
    assert_eq!(read36(&mut si)[6], 0);
    assert_eq!(si.voice_outcomes().unwrap().delivered, 1);
    write4(&mut si, [5, 0, 0, 0]);
    // A repeated result command keeps the prepared answer.
    assert!(si.hear(Utterance::Word(0)));
    write4(&mut si, [0, 0, 6, 0]);
    write4(&mut si, [0, 0, 6, 0]);
    assert_eq!(read36(&mut si)[6], 1);
    assert_eq!(si.voice_outcomes().unwrap().delivered, 2);
    // Stop and a reset each drop an unread utterance; reset keeps counts.
    assert!(si.hear(Utterance::Unmatched));
    write4(&mut si, [0, 0, 7, 0]);
    let outcomes = si.voice_outcomes().unwrap();
    assert_eq!((outcomes.delivered, outcomes.discarded), (2, 2));
    write4(&mut si, [5, 0, 0, 0]);
    assert!(si.hear(Utterance::Word(0)));
    let _ = transfer(&mut si, &frame(&[1, 3, 0xff, 0, 0, 0]));
    let outcomes = si.voice_outcomes().unwrap();
    assert_eq!((outcomes.delivered, outcomes.discarded), (2, 3));
}

#[test]
fn the_unit_has_no_pak_slot() {
    let mut si = Si::cartridge(None);
    let time = super::GuestTime::from_ticks(0);
    assert!(si.set_extra_pak(CHANNEL, Some(super::Accessory::RumblePak), time));
    assert!(!si.attach_voice(CHANNEL));
    assert!(si.set_extra_pak(CHANNEL, None, time));
    assert!(si.attach_voice(CHANNEL));
    assert!(!si.set_extra_pak(CHANNEL, Some(super::Accessory::RumblePak), time));
    assert_eq!(
        si.change_pak(CHANNEL, super::PakChange::InsertRumble),
        Err(super::PakChangeError::InvalidPort)
    );
    assert!(si.set_extra_pak(1, Some(super::Accessory::RumblePak), time));
}

#[test]
fn the_unit_follows_snapshots_and_fingerprints() {
    let fingerprint = |si: &Si| {
        let mut bytes = Vec::new();
        si.encode_cartridge(&mut bytes);
        bytes
    };
    let plain = Si::cartridge(None);
    let mut elsewhere = Si::cartridge(None);
    assert!(elsewhere.attach_voice(2));
    let mut si = unit();
    assert!(!si.same_cartridge_paks(&elsewhere), "another port");
    let empty = fingerprint(&si);
    assert_ne!(empty, fingerprint(&plain));
    assert!(!si.same_cartridge_paks(&plain));
    init(&mut si);
    write4(&mut si, [2, 0, 2, 0]);
    assert_eq!(set_word(&mut si, HELLO), 0);
    // Hearing changes only the unit, which the fingerprint includes.
    let unheard = fingerprint(&si);
    assert!(si.hear(Utterance::Word(0)));
    let loaded = fingerprint(&si);
    assert_ne!(loaded, unheard);

    let bytes = postcard::to_allocvec(&si).unwrap();
    let mut restored: Si = postcard::from_bytes(&bytes).unwrap();
    assert_eq!(fingerprint(&restored), loaded);
    assert!(restored.same_cartridge_paks(&si));
    assert_eq!(restored.voice_words().unwrap().len(), 1);
    let result = read_data(&mut restored);
    assert_eq!(result.answer_num, 1);
    assert_eq!(result.answers[0], 0);
}
