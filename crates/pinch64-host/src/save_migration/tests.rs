// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;
use crate::new_controller_pak;
use pinch64_core::{FlashModel, SaveSource};

/// Eight cartridge-order bytes and how a little-endian Mupen64Plus host
/// stores them as two words (`mem[(addr + i) ^ 3]`).
const RECORD: [u8; 8] = [0x10, 0x23, 0x45, 0x67, 0x89, 0xab, 0xcd, 0xef];
const STORED: [u8; 8] = [0x67, 0x45, 0x23, 0x10, 0xef, 0xcd, 0xab, 0x89];

fn board(device: SaveDevice, bytes: usize) -> SaveBoard {
    SaveBoard {
        device,
        bytes,
        source: SaveSource::HeaderHint,
    }
}

fn eeprom_4k() -> SaveBoard {
    board(SaveDevice::Eeprom, 0x200)
}

fn sram() -> SaveBoard {
    board(SaveDevice::Sram, 0x8000)
}

fn flash() -> SaveBoard {
    board(SaveDevice::FlashRam(FlashModel::Matsushita), 0x2_0000)
}

fn erased(len: usize) -> Vec<u8> {
    vec![0xff; len]
}

/// The struct in Mupen64Plus-Next's `libretro_memory.h` (EEPROM_MAX_SIZE
/// 0x800, four MEMPAK_SIZE 0x8000, SRAM_SIZE 0x8000, FLASHRAM_SIZE 0x20000).
#[test]
fn regions_follow_the_combined_struct() {
    assert_eq!(combined::EEPROM, 0..0x800);
    assert_eq!(combined::pak_region(0), 0x800..0x8800);
    assert_eq!(combined::pak_region(3), 0x1_8800..0x2_0800);
    assert_eq!(combined::pak_region(3).end, combined::SRAM.start);
    assert_eq!(combined::SRAM.len(), 0x8000);
    assert_eq!(combined::FLASHRAM.start, combined::SRAM.end);
    assert_eq!(combined::FLASHRAM.len(), 0x2_0000);
    assert_eq!(combined::BYTES, combined::FLASHRAM.end);
}

#[test]
fn the_extension_must_belong_to_the_named_profile() {
    use Profile::{Combined, Mupen64Plus};
    assert_eq!(identify(Mupen64Plus, "EEP", 0x200), Ok(SourceFile::Eeprom));
    assert_eq!(identify(Mupen64Plus, "eep", 0x800), Ok(SourceFile::Eeprom));
    assert_eq!(identify(Mupen64Plus, "sra", 0x8000), Ok(SourceFile::Sram));
    // .fla and .mpk have the same length; only the name tells them apart.
    assert_eq!(
        identify(Mupen64Plus, "fla", 0x2_0000),
        Ok(SourceFile::FlashRam)
    );
    assert_eq!(identify(Mupen64Plus, "mpk", 0x2_0000), Ok(SourceFile::Paks));
    assert_eq!(
        identify(Combined, "srm", 0x4_8800),
        Ok(SourceFile::Combined { appended: 0 })
    );
    assert_eq!(
        identify(Combined, "srm", 0x4_8800 + 0x1_8000),
        Ok(SourceFile::Combined { appended: 0x1_8000 })
    );
    for (profile, extension) in [
        (Mupen64Plus, "srm"),
        (Mupen64Plus, "sav"),
        (Mupen64Plus, ""),
        (Combined, "sra"),
    ] {
        assert!(
            matches!(
                identify(profile, extension, 0x8000),
                Err(IdentifyError::Extension { .. })
            ),
            "{extension}"
        );
    }
    for (profile, extension, len) in [
        (Mupen64Plus, "eep", 0x400),
        (Mupen64Plus, "sra", 0x1_8000),
        (Mupen64Plus, "mpk", 0x8000),
        (Combined, "srm", 0x4_8000),
        (Combined, "srm", 0x4_8801),
    ] {
        assert!(
            matches!(
                identify(profile, extension, len),
                Err(IdentifyError::Length { .. })
            ),
            "{extension} {len:#x}"
        );
    }
}

#[test]
fn reversed_words_return_to_cartridge_order_and_back() {
    for (extension, board, len) in [("sra", sram(), 0x8000), ("fla", flash(), 0x2_0000)] {
        let file = identify(Profile::Mupen64Plus, extension, len).unwrap();
        let mut source = erased(len);
        source[len - 8..].copy_from_slice(&STORED);
        let save = cartridge_save(file, &source, Some(&board)).unwrap();
        assert_eq!(save.len(), board.bytes);
        assert_eq!(save[len - 8..], RECORD);
        assert!(save[..len - 8].iter().all(|&b| b == 0xff));
        let copy = write_back(file, &source, Some(&board), Some(&save), &[None; PAKS]).unwrap();
        assert_eq!(copy, source, "{extension}");
    }
}

#[test]
fn eeprom_is_bytewise_and_a_4kbit_game_may_use_a_16kbit_file() {
    let mut short = erased(0x200);
    short[..8].copy_from_slice(&RECORD);
    let mut long = erased(0x800);
    long[..8].copy_from_slice(&RECORD);
    for source in [&short, &long] {
        let save = cartridge_save(SourceFile::Eeprom, source, Some(&eeprom_4k())).unwrap();
        assert_eq!(save.len(), 0x200);
        assert_eq!(save[..8], RECORD);
        let copy = write_back(
            SourceFile::Eeprom,
            source,
            Some(&eeprom_4k()),
            Some(&save),
            &[None; PAKS],
        )
        .unwrap();
        assert_eq!(&copy, source);
    }
    // Data past the 4 Kbit board would be lost: refuse instead.
    long[0x7ff] = 0;
    assert_eq!(
        cartridge_save(SourceFile::Eeprom, &long, Some(&eeprom_4k())),
        Err(Mismatch::Size {
            source: 0x800,
            board: 0x200
        })
    );
    // A 16 Kbit game cannot use a 4 Kbit file.
    let eeprom_16k = board(SaveDevice::Eeprom, 0x800);
    assert_eq!(
        cartridge_save(SourceFile::Eeprom, &short, Some(&eeprom_16k)),
        Err(Mismatch::Size {
            source: 0x200,
            board: 0x800
        })
    );
}

#[test]
fn the_game_board_must_match_the_file() {
    let source = erased(0x8000);
    assert_eq!(
        cartridge_save(SourceFile::Sram, &source, Some(&eeprom_4k())),
        Err(Mismatch::Medium {
            source: Medium::Sram,
            board: Medium::Eeprom
        })
    );
    assert_eq!(
        cartridge_save(SourceFile::Sram, &source, None),
        Err(Mismatch::NoBoard)
    );
    // Mupen64Plus has no place for a banked SRAM board.
    assert_eq!(
        cartridge_save(
            SourceFile::Sram,
            &source,
            Some(&board(SaveDevice::Sram, 0x1_8000))
        ),
        Err(Mismatch::Size {
            source: 0x8000,
            board: 0x1_8000
        })
    );
    let paks = vec![0; 0x2_0000];
    assert_eq!(
        cartridge_save(SourceFile::Paks, &paks, Some(&sram())),
        Err(Mismatch::NoCartridgeSave)
    );
    let card = [0; CONTROLLER_PAK_BYTES];
    assert_eq!(
        write_back(
            SourceFile::Sram,
            &source,
            None,
            None,
            &[Some(&card), None, None, None]
        ),
        Err(Mismatch::NoPaks)
    );
}

/// The combined file holds every medium; the game's board picks one, and
/// writing it back leaves the other media and the Paks alone.
#[test]
fn a_combined_file_gives_the_board_its_own_region() {
    let mut source = erased(combined::BYTES);
    source[..8].copy_from_slice(&RECORD);
    source[combined::SRAM.start..][..8].copy_from_slice(&STORED);
    source[combined::FLASHRAM.end - 8..].copy_from_slice(&STORED);
    source[combined::pak_region(2)].fill(0x5a);
    let file = identify(Profile::Combined, "srm", source.len()).unwrap();

    let eeprom = cartridge_save(file, &source, Some(&eeprom_4k())).unwrap();
    assert_eq!(eeprom.len(), 0x200);
    assert_eq!(eeprom[..8], RECORD);
    let sram_save = cartridge_save(file, &source, Some(&sram())).unwrap();
    assert_eq!(sram_save[..8], RECORD);
    let flash_save = cartridge_save(file, &source, Some(&flash())).unwrap();
    assert_eq!(flash_save[0x2_0000 - 8..], RECORD);

    let mut changed = sram_save.clone();
    changed[8..12].copy_from_slice(&[1, 2, 3, 4]);
    let copy = write_back(file, &source, Some(&sram()), Some(&changed), &[None; PAKS]).unwrap();
    assert_eq!(copy[combined::SRAM.start + 8..][..4], [4, 3, 2, 1]);
    let mut expected = source.clone();
    expected[combined::SRAM.start + 8..][..4].copy_from_slice(&[4, 3, 2, 1]);
    assert_eq!(copy, expected);

    let paks = controller_paks(file, &source);
    assert_eq!(paks.len(), PAKS);
    assert!(paks[2].iter().all(|&b| b == 0x5a));
    let back = write_back(
        file,
        &source,
        None,
        None,
        &[Some(paks[0]), Some(paks[1]), Some(paks[2]), Some(paks[3])],
    )
    .unwrap();
    assert_eq!(back, source);
}

/// Only Pinch64 appends a banked SRAM board, in cartridge order.
#[test]
fn a_banked_sram_board_needs_the_appended_region() {
    let banked = board(SaveDevice::Sram, 0x1_8000);
    let plain = erased(combined::BYTES);
    let file = identify(Profile::Combined, "srm", plain.len()).unwrap();
    assert_eq!(
        cartridge_save(file, &plain, Some(&banked)),
        Err(Mismatch::NoRegion { board: 0x1_8000 })
    );

    let mut appended = erased(combined::BYTES + 0x1_8000);
    appended[combined::BYTES..][..8].copy_from_slice(&RECORD);
    let file = identify(Profile::Combined, "srm", appended.len()).unwrap();
    let save = cartridge_save(file, &appended, Some(&banked)).unwrap();
    assert_eq!(save[..8], RECORD);
    assert_eq!(save.len(), 0x1_8000);
}

#[test]
fn preview_reports_media_byte_order_and_pak_directories() {
    let formatted = new_controller_pak(7);
    let mut source = vec![0; 0x2_0000];
    source[0x8000..0x1_0000].copy_from_slice(formatted.as_slice());
    source[0x1_0000..0x1_8000].fill(0x33);
    let paks = preview(SourceFile::Paks, &source);
    assert!(paks.cartridge.is_empty());
    let spaces: Vec<_> = paks.paks.iter().map(|pak| pak.space).collect();
    assert_eq!(spaces[0], PakSpace::Blank);
    assert!(matches!(spaces[1], PakSpace::Formatted { .. }));
    assert_eq!(spaces[2], PakSpace::Unknown);
    assert!(paks.paks.iter().all(|pak| pak.notes == 0));
    assert_eq!(
        controller_paks(SourceFile::Paks, &source)[1],
        formatted.as_slice()
    );

    let mut srm = erased(combined::BYTES);
    srm[combined::SRAM.start] = 1;
    srm[combined::EEPROM].fill(0);
    let preview = preview(SourceFile::Combined { appended: 0 }, &srm);
    let media: Vec<_> = preview
        .cartridge
        .iter()
        .map(|r| (r.medium, r.len, r.words_reversed, r.content))
        .collect();
    assert_eq!(
        media,
        [
            (Medium::Eeprom, 0x800, false, Content::Zero),
            (Medium::Sram, 0x8000, true, Content::Data),
            (Medium::FlashRam, 0x2_0000, true, Content::Erased),
        ]
    );
    assert_eq!(preview.paks.len(), PAKS);
}

#[test]
fn project64_files_may_end_early_or_hold_banks() {
    use Profile::Project64;
    for (extension, len) in [("eep", 0), ("eep", 0x10), ("eep", 0x800), ("sra", 0x1_8000)] {
        assert!(
            identify(Project64, extension, len).is_ok(),
            "{extension} {len}"
        );
    }
    for (extension, len) in [
        ("eep", 0x801),
        ("sra", 0x2_0001),
        ("fla", 0x2_0001),
        ("mpk", 0x2_0000),
        ("srm", 0x4_8800),
    ] {
        assert!(
            identify(Project64, extension, len).is_err(),
            "{extension} {len}"
        );
    }
    assert_eq!(
        identify(Project64, "MPK", 0x8000),
        Ok(SourceFile::Project64Pak)
    );
    assert_eq!(
        SourceFile::Project64(Medium::Sram).profile(),
        Profile::Project64
    );
}

#[test]
fn a_short_project64_file_reads_as_erased_past_its_end() {
    // Two EEPROM lines, written one 8-byte line at a time.
    let eep = SourceFile::Project64(Medium::Eeprom);
    let mut lines = erased(0x10);
    lines[8..].copy_from_slice(&RECORD);
    let save = cartridge_save(eep, &lines, Some(&eeprom_4k())).unwrap();
    assert_eq!(save.len(), 0x200);
    assert_eq!(save[8..0x10], RECORD);
    assert!(save[0x10..].iter().all(|&b| b == 0xff));

    // One SRAM word pair, in Project64's `(offset + i) ^ 3` order.
    let sra = SourceFile::Project64(Medium::Sram);
    let save = cartridge_save(sra, &STORED, Some(&sram())).unwrap();
    assert_eq!(save[..8], RECORD);
    assert!(save[8..].iter().all(|&b| b == 0xff));
    // Writing back fills the board, and reads back the same progress.
    let copy = write_back(sra, &STORED, Some(&sram()), Some(&save), &[None; PAKS]).unwrap();
    assert_eq!(copy.len(), 0x8000);
    assert_eq!(copy[..8], STORED);
    assert_eq!(cartridge_save(sra, &copy, Some(&sram())).unwrap(), save);

    let fla = SourceFile::Project64(Medium::FlashRam);
    let save = cartridge_save(fla, &[], Some(&flash())).unwrap();
    assert_eq!(save, erased(0x2_0000));
    assert_eq!(
        cartridge_save(fla, &[], Some(&sram())),
        Err(Mismatch::Medium {
            source: Medium::FlashRam,
            board: Medium::Sram
        })
    );
}

#[test]
fn project64_sram_banks_follow_each_other() {
    let banked = board(SaveDevice::Sram, 0x1_8000);
    let sra = SourceFile::Project64(Medium::Sram);
    let mut source = erased(0x1_8000);
    source[0x1_7ff8..].copy_from_slice(&STORED);
    let save = cartridge_save(sra, &source, Some(&banked)).unwrap();
    assert_eq!(save[0x1_7ff8..], RECORD);
    // The third bank's data does not fit a one-bank game.
    assert_eq!(
        cartridge_save(sra, &source, Some(&sram())),
        Err(Mismatch::Size {
            source: 0x1_8000,
            board: 0x8000
        })
    );
    source[0x1_7ff8..].fill(0xff);
    source[..8].copy_from_slice(&STORED);
    assert_eq!(
        cartridge_save(sra, &source, Some(&sram())).unwrap()[..8],
        RECORD
    );
}

#[test]
fn a_project64_mpk_holds_one_card() {
    let card = new_controller_pak(3);
    let file = SourceFile::Project64Pak;
    let preview = preview(file, card.as_slice());
    assert!(preview.cartridge.is_empty());
    assert_eq!(preview.paks.len(), 1);
    assert!(matches!(preview.paks[0].space, PakSpace::Formatted { .. }));
    assert_eq!(controller_paks(file, card.as_slice()), [&*card]);
    assert_eq!(
        cartridge_save(file, card.as_slice(), Some(&sram())),
        Err(Mismatch::NoCartridgeSave)
    );

    let other = new_controller_pak(4);
    let copy = write_back(
        file,
        card.as_slice(),
        None,
        None,
        &[Some(&other), None, None, None],
    )
    .unwrap();
    assert_eq!(copy, other.as_slice());
    assert_eq!(
        write_back(
            file,
            card.as_slice(),
            None,
            None,
            &[None, Some(&other), None, None]
        ),
        Err(Mismatch::NoPaks)
    );
}

#[test]
fn exports_read_back_as_the_same_progress() {
    let mut save = erased(0x8000);
    save[..8].copy_from_slice(&RECORD);
    let card = new_controller_pak(5);
    let paks = [None, Some(&*card), None, None];
    for profile in [Profile::Mupen64Plus, Profile::Project64, Profile::Combined] {
        let files = export(profile, Some(&sram()), Some(&save), &paks).unwrap();
        let mut cards = Vec::new();
        let mut saves = Vec::new();
        for Export { file, port, bytes } in &files {
            let identified = identify(profile, file.extension(), bytes.len()).unwrap();
            assert_eq!(identified, *file);
            if let Ok(found) = cartridge_save(*file, bytes, Some(&sram())) {
                saves.push(found);
            }
            for (index, found) in controller_paks(*file, bytes).into_iter().enumerate() {
                cards.push((port.unwrap_or(index), found.to_vec()));
            }
        }
        assert_eq!(saves, [save.clone()], "{profile:?}");
        let with_saves: Vec<_> = cards
            .iter()
            .filter(|(_, c)| c.iter().any(|&b| b != 0))
            .collect();
        assert_eq!(with_saves, [&(1, card.to_vec())], "{profile:?}");
    }
    let files = export(
        Profile::Mupen64Plus,
        Some(&sram()),
        Some(&save),
        &[None; PAKS],
    )
    .unwrap();
    assert_eq!(files.len(), 1, "no .mpk without a Pak");
    assert_eq!(files[0].bytes[..8], STORED);
}

#[test]
fn a_banked_sram_board_exports_where_its_profile_has_room() {
    let banked = board(SaveDevice::Sram, 0x1_8000);
    let mut save = erased(0x1_8000);
    save[0x1_7ff8..].copy_from_slice(&RECORD);
    assert_eq!(
        export(
            Profile::Mupen64Plus,
            Some(&banked),
            Some(&save),
            &[None; PAKS]
        ),
        Err(Mismatch::Size {
            source: 0x8000,
            board: 0x1_8000
        })
    );
    for profile in [Profile::Project64, Profile::Combined] {
        let files = export(profile, Some(&banked), Some(&save), &[None; PAKS]).unwrap();
        assert_eq!(
            cartridge_save(files[0].file, &files[0].bytes, Some(&banked)).unwrap(),
            save
        );
    }
    assert_eq!(
        export(Profile::Combined, None, Some(&save), &[None; PAKS]),
        Err(Mismatch::NoBoard)
    );
}
