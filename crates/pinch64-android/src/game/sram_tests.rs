// SPDX-License-Identifier: GPL-3.0-or-later

use super::{End, Game, guest};
use pinch64_core::PhysicalAddress;
use pinch64_host::{previous_save_name, sha256_hex};
use std::fs;
use std::path::{Path, PathBuf};

const PI_RD_LEN: u32 = 8; // RDRAM to SRAM
const PI_WR_LEN: u32 = 12; // SRAM to RDRAM
const IDLE: [u32; 2] = [0x1000_ffff, 0];
const SIZE: usize = 32 * 1024;
const ORIGINAL: &[u8] = &[0x31; SIZE];

fn slow_sram_rom(length_register: u32, tail: &[u32]) -> Vec<u8> {
    let mut code = guest::vi_ntsc(0x2_0000);
    code.push(0x3c08_a460); // PI
    code.extend(guest::store(0x28, 255)); // Domain 2 pulse width
    code.extend(guest::store(0, 0x1000)); // RDRAM
    code.extend(guest::store(4, 0x0800_0000)); // SRAM
    code.extend(guest::store(length_register, SIZE as u32 - 1));
    code.extend_from_slice(tail);
    // The compatibility IPL3 copies the payload to RDRAM at 0x400.
    code.resize((0x1000 - 0x400) / 4, 0);
    code.extend([0xa5a5_a5a5; SIZE / 4]);
    guest::rom(code)
}

fn seed(root: &Path, rom: &[u8]) -> PathBuf {
    let path = root.join(sha256_hex(rom)).with_extension("sav");
    fs::write(&path, ORIGINAL).unwrap();
    path
}

#[test]
fn end_during_an_sram_transfer_cannot_report_a_clean_save() {
    let dir = tempfile::tempdir().unwrap();
    let rom = slow_sram_rom(PI_RD_LEN, &IDLE);
    let path = seed(dir.path(), &rom);
    let mut game = Game::open(dir.path(), rom.clone()).unwrap();
    assert!(game.run().unwrap());
    let bytes = game.session.save().unwrap();
    let split = bytes.iter().take_while(|&&b| b == 0xa5).count();
    assert!(split > 0 && split < SIZE);
    assert_eq!(bytes[split..], ORIGINAL[split..]);
    assert_eq!(fs::read(&path).unwrap(), bytes);
    let history = path
        .with_added_extension("previous")
        .join(previous_save_name(ORIGINAL));
    assert_eq!(fs::read(&history).unwrap(), ORIGINAL);

    let before = game.session.machine().state_digest();
    let end = game.prepare_end().unwrap();
    assert_eq!(end, End::IncompleteSram);
    assert!(game.recheck_end(End::Ready, true).is_err());
    game.recheck_end(end, false).unwrap();
    assert_eq!(game.session.machine().state_digest(), before);

    for _ in 0..12 {
        assert!(game.run().unwrap());
        if game.prepare_end().unwrap() == End::Ready {
            break;
        }
    }
    assert!(game.recheck_end(end, true).is_err());
    game.recheck_end(End::Ready, true).unwrap();
    drop(game);
    let reopened = Game::open(dir.path(), rom).unwrap();
    assert_eq!(reopened.session.save().unwrap(), &[0xa5; SIZE]);
    assert_eq!(fs::read(history).unwrap(), ORIGINAL);
}

#[test]
fn a_halt_before_the_first_sram_buffer_requires_explicit_discard() {
    let dir = tempfile::tempdir().unwrap();
    // Halt on a reserved instruction in its own exception handler.
    let rom = slow_sram_rom(
        PI_RD_LEN,
        &[0x3c08_a000, 0x3409_0005, 0xad09_0180, 0x0000_0005],
    );
    let path = seed(dir.path(), &rom);
    let mut game = Game::open(dir.path(), rom).unwrap();
    assert!(game.run().is_err());
    assert!(game.session.halted().is_some());
    let before = game.session.machine().state_digest();
    let end = game.prepare_end().unwrap();
    assert_eq!(end, End::IncompleteSram);
    assert!(game.recheck_end(end, false).is_err());
    assert!(game.recheck_end(End::Ready, true).is_err());
    game.recheck_end(end, true).unwrap();
    assert_eq!(game.session.machine().state_digest(), before);
    assert_eq!(fs::read(path).unwrap(), ORIGINAL);
}

#[test]
fn a_partial_read_of_sram_still_allows_clean_end() {
    let dir = tempfile::tempdir().unwrap();
    let rom = slow_sram_rom(PI_WR_LEN, &IDLE);
    let path = seed(dir.path(), &rom);
    let mut game = Game::open(dir.path(), rom).unwrap();
    assert!(game.run().unwrap());
    // The first word has arrived in RDRAM, the last still has the IPL3 pattern.
    let machine = game.session.machine();
    assert_eq!(
        machine.observe_word(PhysicalAddress(0x1000)),
        Some(0x3131_3131)
    );
    assert_eq!(
        machine.observe_word(PhysicalAddress(0x8ffc)),
        Some(0xa5a5_a5a5)
    );
    assert_eq!(game.prepare_end().unwrap(), End::Ready);
    game.recheck_end(End::Ready, true).unwrap();
    assert_eq!(fs::read(path).unwrap(), ORIGINAL);
}
