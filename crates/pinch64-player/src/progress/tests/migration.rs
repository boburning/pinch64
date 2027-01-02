// SPDX-License-Identifier: GPL-3.0-or-later

//! Player imports and exports (#418). Byte orders follow `mupen64plus-core`
//! at `eb403312`. The `.eep` file stores bytes and `.sra` stores host-order
//! words (`mem[(addr + i) ^ 3]`). The combined `.srm` keeps EEPROM at 0
//! and SRAM at `0x20800`.

use super::*;

struct Game {
    _scratch: Scratch,
    dir: PathBuf,
    game: PathBuf,
    profile: PathBuf,
    image: CartridgeImage,
    paths: SavePaths,
}

impl Game {
    /// `board` is the ED header's save byte: 0x10 for 4 Kbit EEPROM,
    /// 0x30 for 32 KiB SRAM.
    fn new(label: &str, board: u8) -> Self {
        let scratch = scratch(label);
        let dir = scratch.0.clone();
        let game = dir.join("game.z64");
        fs::write(&game, cartridge_bytes(board)).unwrap();
        let image = open_image(&game);
        let profile = dir.join("profile");
        let paths = SavePaths::cartridge(&profile, &image);
        Self {
            _scratch: scratch,
            dir,
            game,
            profile,
            image,
            paths,
        }
    }

    fn source(&self, name: &str, bytes: &[u8]) -> PathBuf {
        let path = self.dir.join(name);
        fs::write(&path, bytes).unwrap();
        path
    }

    fn recover(&self, source: &Path, confirmed: Option<&Replacement>) -> Result<(), RecoveryError> {
        recover_cartridge(&self.profile, &self.game, &self.image, source, confirmed)
    }

    fn cold_save(&self) -> Vec<u8> {
        let (session, _owner) = boot(
            &self.game,
            &self.profile,
            LaunchHardware::default(),
            NO_PAKS,
        )
        .unwrap();
        session.save().unwrap().to_vec()
    }
}

fn eeprom_record() -> Vec<u8> {
    let mut eeprom = vec![0xff; 0x200];
    eeprom[..4].copy_from_slice(&[0x12, 0x34, 0x56, 0x78]);
    eeprom
}

#[test]
fn a_mupen64plus_eeprom_imports_into_an_empty_profile_and_cold_loads() {
    let game = Game::new("migrate-eep", 0x10);
    // A 4 Kbit game's .eep can be 0x800 bytes with an erased rest.
    let mut file = eeprom_record();
    file.resize(0x800, 0xff);
    let source = game.source("Game.EEP", &file);
    game.recover(&source, None).unwrap();
    assert_eq!(fs::read(&game.paths.data).unwrap(), eeprom_record());
    assert_eq!(fs::read(&source).unwrap(), file, "source untouched");
    assert_eq!(game.cold_save(), eeprom_record());
}

#[test]
fn an_occupied_save_needs_confirmation_and_keeps_the_previous_generation() {
    let game = Game::new("migrate-occupied", 0x10);
    fs::create_dir_all(game.paths.data.parent().unwrap()).unwrap();
    fs::write(&game.paths.data, [0x25; 0x200]).unwrap();
    let mut srm = vec![0xff; 0x4_8800];
    srm[..0x200].copy_from_slice(&eeprom_record());
    let source = game.source("Game.srm", &srm);
    let Err(RecoveryError::Confirm(choice)) = game.recover(&source, None) else {
        panic!("expected an explicit replacement choice");
    };
    assert_eq!(fs::read(&game.paths.data).unwrap(), [0x25; 0x200]);
    game.recover(&source, Some(&choice)).unwrap();
    assert_eq!(fs::read(&game.paths.data).unwrap(), eeprom_record());
    let previous = game
        .paths
        .data
        .with_added_extension("previous")
        .join(pinch64_host::previous_save_name(&[0x25; 0x200]));
    assert_eq!(fs::read(previous).unwrap(), [0x25; 0x200]);
    assert_eq!(fs::read(&source).unwrap(), srm);
    assert_eq!(game.cold_save(), eeprom_record());
}

#[test]
fn sram_words_return_to_cartridge_order() {
    let game = Game::new("migrate-sra", 0x30);
    let mut sra = vec![0xff; 0x8000];
    sra[..8].copy_from_slice(&[0x67, 0x45, 0x23, 0x10, 0xef, 0xcd, 0xab, 0x89]);
    let source = game.source("Game.sra", &sra);
    game.recover(&source, None).unwrap();
    let mut expected = vec![0xff; 0x8000];
    expected[..8].copy_from_slice(&[0x10, 0x23, 0x45, 0x67, 0x89, 0xab, 0xcd, 0xef]);
    assert_eq!(fs::read(&game.paths.data).unwrap(), expected);
    assert_eq!(game.cold_save(), expected);
}

#[test]
fn a_save_for_another_board_is_refused_without_writing() {
    let game = Game::new("migrate-refused", 0x10);
    let mut tail = eeprom_record();
    tail.resize(0x800, 0xff);
    tail[0x7ff] = 0;
    for (name, bytes) in [
        ("Game.sra", vec![0xff; 0x8000]),
        ("Game.fla", vec![0xff; 0x2_0000]),
        ("Game.eep", vec![0xff; 0x801]),
        ("Game.eep", tail),
        ("Game.srm", vec![0xff; 0x4_8000]),
    ] {
        let source = game.source(name, &bytes);
        assert_eq!(
            game.recover(&source, None),
            Err(RecoveryError::Invalid),
            "{name}"
        );
        assert!(!game.paths.data.exists(), "{name}");
        assert_eq!(fs::read(&source).unwrap(), bytes);
    }
}

/// Project64 (`Project64-core` at `0cb25d11`) writes SRAM in the same word
/// order but only as far as the game wrote, and EEPROM one 8-byte line at
/// a time. The player reads the rest as erased.
#[test]
fn a_short_project64_save_imports_with_an_erased_rest() {
    let game = Game::new("migrate-pj64-sra", 0x30);
    let source = game.source(
        "GAME.sra",
        &[0x67, 0x45, 0x23, 0x10, 0xef, 0xcd, 0xab, 0x89],
    );
    game.recover(&source, None).unwrap();
    let mut expected = vec![0xff; 0x8000];
    expected[..8].copy_from_slice(&[0x10, 0x23, 0x45, 0x67, 0x89, 0xab, 0xcd, 0xef]);
    assert_eq!(fs::read(&game.paths.data).unwrap(), expected);
    assert_eq!(game.cold_save(), expected);

    let game = Game::new("migrate-pj64-eep", 0x10);
    let source = game.source("GAME.eep", &eeprom_record()[..8]);
    game.recover(&source, None).unwrap();
    assert_eq!(fs::read(&game.paths.data).unwrap(), eeprom_record());
}

/// A Project64 `.mpk` is one card, so the card import takes it as is.
#[test]
fn a_project64_card_imports_to_a_free_slot() {
    let game = Game::new("migrate-pj64-mpk", 0x10);
    let card = pinch64_host::new_controller_pak(9);
    let source = game.source("GAME_Cont_2.mpk", card.as_slice());
    assert_eq!(import_card(&game.profile, &source), Ok(1));
    assert_eq!(
        fs::read(SavePaths::pak(&game.profile, 0).data).unwrap(),
        card.as_slice()
    );
}

/// Mupen64Plus formats all four cards in its `.mpk`; RetroArch's combined
/// `.srm` keeps four cards at `0x800`. Only cards with saves are copied.
#[test]
fn a_foreign_set_in_a_history_folder_cannot_claim_the_missing_card() {
    let game = Game::new("migrate-reserved-card", 0x10);
    let slot = SavePaths::pak(&game.profile, 0);
    let history = slot.data.with_added_extension("previous");
    fs::create_dir_all(&history).unwrap();
    let original = [0x37; 32768];
    let retained = history.join(pinch64_host::previous_save_name(&original));
    fs::write(&retained, original).unwrap();

    // A foreign set still has a source path for collision checks. It is
    // not a retained generation of this slot even when stored beside one.
    let source = history.join("foreign.mpk");
    let mut set = vec![0; 4 * 32768];
    set[32768..65536].fill(0x5a);
    fs::write(&source, &set).unwrap();
    let (copied, result) = import_foreign_cards(&game.profile, &source);
    assert_eq!(result, Ok(()));
    assert_eq!(copied, [None, Some(2), None, None]);
    assert!(!slot.data.exists());
    assert_eq!(
        fs::read(SavePaths::pak(&game.profile, 1).data).unwrap(),
        &set[32768..65536]
    );
    assert_eq!(fs::read(&retained).unwrap(), original);
    assert_eq!(fs::read(source).unwrap(), set);
    assert_eq!(import_card(&game.profile, &retained), Ok(1));
    assert_eq!(fs::read(slot.data).unwrap(), original);
}

#[test]
fn cards_with_saves_import_from_a_four_card_file() {
    let game = Game::new("migrate-mpk", 0x10);
    let empty = pinch64_host::new_controller_pak(1);
    let mut saved = pinch64_host::new_controller_pak(2);
    // One note of one page, game code "NTEA", at the first data page.
    saved[0x300..0x308].copy_from_slice(b"NTEA01\x00\x05");
    saved[0x308] = 2;
    let table = |card: &mut [u8], offset: usize| {
        card[offset + 10..offset + 12].copy_from_slice(&[0, 1]);
        let sum = card[offset + 10..offset + 0x100]
            .iter()
            .skip(1)
            .step_by(2)
            .fold(0u8, |sum, &b| sum.wrapping_add(b));
        card[offset + 1] = sum;
    };
    table(&mut saved[..], 0x100);
    table(&mut saved[..], 0x200);
    assert!(
        pinch64_host::pak_directory(&saved).1[0].blocks != 0,
        "the authored note is valid"
    );
    let mut mpk = Vec::new();
    for card in [&empty, &saved, &empty, &saved] {
        mpk.extend_from_slice(card.as_slice());
    }
    let source = game.source("Game.mpk", &mpk);
    let (copied, result) = import_foreign_cards(&game.profile, &source);
    assert_eq!(result, Ok(()));
    assert_eq!(copied, [None, Some(1), None, Some(2)]);
    for card in 0..2 {
        assert_eq!(
            fs::read(SavePaths::pak(&game.profile, card).data).unwrap(),
            saved.as_slice()
        );
    }
    assert_eq!(fs::read(&source).unwrap(), mpk, "source untouched");

    let mut srm = vec![0xff; 0x4_8800];
    srm[0x800..0x2_0800].fill(0);
    srm[0x800..0x8800].copy_from_slice(saved.as_slice());
    let source = game.source("Game.srm", &srm);
    let (copied, result) = import_foreign_cards(&game.profile, &source);
    assert_eq!(result, Ok(()));
    assert_eq!(copied, [Some(3), None, None, None]);

    let blank = game.source("Blank.mpk", &[0; 0x2_0000]);
    assert_eq!(
        import_foreign_cards(&game.profile, &blank),
        ([None; PORTS], Err(ImportError::Empty))
    );
    let fla = game.source("Game.fla", &[0; 0x2_0000]);
    assert_eq!(
        import_foreign_cards(&game.profile, &fla),
        ([None; PORTS], Err(ImportError::Invalid))
    );
}

fn entry_names(folder: &Path) -> Vec<String> {
    assert!(fs::symlink_metadata(folder).unwrap().is_dir());
    // A successful lookup alone would miss wrong case on Windows.
    let mut entries: Vec<_> = fs::read_dir(folder)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    entries.sort_unstable();
    entries
}

fn check_export(folder: &Path, files: &[(&str, &[u8])]) {
    assert_eq!(
        entry_names(folder),
        files.iter().map(|(name, _)| *name).collect::<Vec<_>>()
    );
    for (name, expected) in files {
        let path = folder.join(name);
        assert!(fs::symlink_metadata(&path).unwrap().is_file());
        let bytes = fs::read(&path).unwrap();
        assert_eq!(bytes.len(), expected.len(), "{name}");
        if let Some(offset) = bytes.iter().zip(*expected).position(|(a, b)| a != b) {
            panic!("wrong contents in {name} at {offset:#x}");
        }
    }
}

#[test]
fn exports_preserve_header_case_and_place_mounted_cards_by_port() {
    let game = Game::new("export-files", 0x30);
    // Exercise every word of the 32 KiB SRAM with a distinct value.
    let words = 0x1020_3000u32..0x1020_5000;
    let sram: Vec<_> = words.clone().flat_map(u32::to_be_bytes).collect();
    let reversed: Vec<_> = words.flat_map(u32::to_le_bytes).collect();
    fs::create_dir_all(game.paths.data.parent().unwrap()).unwrap();
    fs::write(&game.paths.data, &sram).unwrap();

    let paks = game.profile.join("paks");
    fs::create_dir(&paks).unwrap();
    let cards = [1u8, 2, 3, 4].map(|number| {
        let mut card = pinch64_host::new_controller_pak(u64::from(number));
        card[0x500..].fill(number); // Distinguish the free pages too.
        fs::write(
            paks.join(format!("controller-{number}.mpk")),
            card.as_slice(),
        )
        .unwrap();
        card
    });

    // The three mounted cards are deliberately in different slots from
    // their port numbers. Card 1 stays on disk and port 3 is empty.
    let [_, port4, port1, port2] = &cards;
    let mut devices = ALL_PAKS;
    devices[2] = PakChoice::NoPak;
    let (session, progress) = Progress::boot(
        game.image,
        &game.game,
        &game.profile,
        LaunchHardware::default(),
        devices,
        [Some(2), Some(3), None, Some(1)],
        42,
        &Default::default(),
    )
    .unwrap();

    let out = game.dir.join("exports");
    fs::create_dir(&out).unwrap();
    // Checking only the final set would miss two swapped requests.
    let mut folders = Vec::new();
    for (format, folder) in [
        (Profile::Mupen64Plus, "Pinch64-for-Mupen64Plus-1"),
        (Profile::Project64, "Pinch64-for-Project64-1"),
        (Profile::Combined, "Pinch64-for-RetroArch-1"),
    ] {
        assert_eq!(progress.export_saves(&session, &out, format).unwrap(), 1);
        folders.push(folder);
        assert_eq!(entry_names(&out), folders);
    }

    let mut mpk = vec![0; 0x20000];
    mpk[..0x8000].copy_from_slice(port1.as_slice());
    mpk[0x8000..0x10000].copy_from_slice(port2.as_slice());
    mpk[0x18000..].copy_from_slice(port4.as_slice());
    check_export(
        &out.join("Pinch64-for-Mupen64Plus-1"),
        &[("Libdragon.mpk", &mpk), ("Libdragon.sra", &reversed)],
    );
    check_export(
        &out.join("Pinch64-for-Project64-1"),
        &[
            ("Libdragon.sra", &reversed),
            ("Libdragon_Cont_1.mpk", port1.as_slice()),
            ("Libdragon_Cont_2.mpk", port2.as_slice()),
            ("Libdragon_Cont_4.mpk", port4.as_slice()),
        ],
    );
    let mut combined = vec![0xff; 0x48800];
    combined[0x800..0x20800].copy_from_slice(&mpk);
    combined[0x20800..0x28800].copy_from_slice(&reversed);
    check_export(
        &out.join("Pinch64-for-RetroArch-1"),
        &[("Libdragon.srm", &combined)],
    );

    assert!(session.save().unwrap() == sram);
    assert!(fs::read(game.paths.data).unwrap() == sram);
    for (index, card) in cards.iter().enumerate() {
        let path = paks.join(format!("controller-{}.mpk", index + 1));
        assert!(fs::read(path).unwrap() == card.as_slice());
    }
}

#[test]
fn exported_files_take_a_portable_header_name() {
    let mut image = vec![0; 0x40];
    image[0x20..0x34].copy_from_slice(b"ZELDA: OCARINA/1   \x00");
    assert_eq!(export_title(&image), "ZELDA  OCARINA 1");
    image[0x20..0x34].fill(b' ');
    assert_eq!(export_title(&image), "game");
    assert_eq!(export_title(&[]), "game");
}

/// A Project64 `.eep` can end at `0x200` bytes for a 16 Kbit game, a length
/// Mupen64Plus writes only for 4 Kbit games.
#[test]
fn a_project64_eeprom_at_a_mupen64plus_length_fits_a_16kbit_game() {
    let game = Game::new("migrate-pj64-16k", 0x20);
    assert_eq!(game.image.save_board().unwrap().bytes, 0x800);
    let source = game.source("GAME.eep", &eeprom_record());
    game.recover(&source, None).unwrap();
    let mut expected = eeprom_record();
    expected.resize(0x800, 0xff);
    assert_eq!(fs::read(&game.paths.data).unwrap(), expected);
}

#[test]
fn seeded_reader_bad_imports_preserve_existing_progress() {
    let game = Game::new("short-imports", 0x10);
    let eeprom = eeprom_record();
    game.recover(&game.source("good.eep", &eeprom), None)
        .unwrap();
    let card = pinch64_host::new_controller_pak(42);
    assert_eq!(
        import_card(&game.profile, &game.source("good.mpk", card.as_slice())),
        Ok(1)
    );
    let first = SavePaths::pak(&game.profile, 0).data;
    for sample in crate::reader_cases::samples() {
        let short = &card[..sample % card.len()];
        let source = game.source("short.mpk", short);
        assert_eq!(
            import_card(&game.profile, &source),
            Err(ImportError::Invalid)
        );
        assert_eq!(fs::read(source).unwrap(), short);
        assert!(!SavePaths::pak(&game.profile, 1).data.exists());
        assert_eq!(fs::read(&first).unwrap(), card.as_slice());
        assert_eq!(fs::read(&game.paths.data).unwrap(), eeprom);

        // Project64 permits short EEPROM files. A non-erased tail past
        // the 4 Kbit board and short of a full 16 Kbit file cannot fit.
        let mut long = eeprom.clone();
        long.resize(0x201 + sample % 0x5ff, 0x55);
        let source = game.source("long.eep", &long);
        assert_eq!(game.recover(&source, None), Err(RecoveryError::Invalid));
        assert_eq!(fs::read(source).unwrap(), long);
        assert_eq!(fs::read(&game.paths.data).unwrap(), eeprom);
        assert_eq!(fs::read(&first).unwrap(), card.as_slice());
    }
}
