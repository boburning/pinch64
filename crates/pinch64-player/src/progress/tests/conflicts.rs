// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;

#[test]
fn dirty_media_preserve_external_changes_and_retry_after_the_files_are_moved() {
    let scratch = scratch("progress-conflicts");
    let game = scratch.0.join("game.z64");
    let profile = scratch.0.join("profile");
    fs::write(&game, cartridge_bytes(0x30)).unwrap();
    let hardware = LaunchHardware::default();
    let (mut session, mut progress) = boot(&game, &profile, hardware, ALL_PAKS).unwrap();
    let save_path = progress.cartridge.as_ref().unwrap().path.clone();
    let first_pak_path = profile.join("paks/controller-1.mpk");
    let fourth_pak_path = profile.join("paks/controller-4.mpk");

    let mut original_save = vec![0; 32 * 1024];
    original_save[0x13] = 0x81;
    session
        .reset_with_save(original_save.clone().into_boxed_slice())
        .unwrap();
    progress.sync(&session).unwrap();
    assert_eq!(fs::read(&save_path).unwrap(), original_save);
    assert!(!save_path.with_added_extension("previous").exists());
    assert!(!first_pak_path.exists());
    assert!(!fourth_pak_path.exists());

    let mut external_save = original_save.clone();
    external_save[0x7ff1] = 0xc4;
    let external_pak = b"truncated card from another program";
    fs::write(&save_path, &external_save).unwrap();
    fs::write(&first_pak_path, external_pak).unwrap();

    // Clean guest data stays clean even when an external program edits its files.
    progress.sync(&session).unwrap();
    assert_eq!(fs::read(&save_path).unwrap(), external_save);
    assert_eq!(fs::read(&first_pak_path).unwrap(), external_pak);
    assert!(!fourth_pak_path.exists());

    let mut pending_save = original_save;
    pending_save[0x07] = 0x62;
    let mut pending_first_pak = [0; CONTROLLER_PAK_BYTES];
    pending_first_pak[0x7fe0] = 0x42;
    let mut pending_fourth_pak = [0; CONTROLLER_PAK_BYTES];
    pending_fourth_pak[0x7ff0] = 0x31;
    session
        .reset_with_media(
            Some(pending_save.clone().into_boxed_slice()),
            Some(Accessory::ControllerPak(Box::new(pending_first_pak))),
        )
        .unwrap();
    assert!(session.set_extra_accessory(
        3,
        Some(Accessory::ControllerPak(Box::new(pending_fourth_pak)))
    ));

    let failure = progress.sync(&session).unwrap_err();
    assert_eq!(failure.conflicts, 0b00011);
    assert_eq!(fs::read(&save_path).unwrap(), external_save);
    assert_eq!(fs::read(&first_pak_path).unwrap(), external_pak);
    assert_eq!(fs::read(&fourth_pak_path).unwrap(), pending_fourth_pak);

    let saved_external_cart = save_path.with_extension("external");
    let saved_external_pak = first_pak_path.with_extension("external");
    fs::rename(&save_path, &saved_external_cart).unwrap();
    let failure = progress.sync(&session).unwrap_err();
    assert_eq!(failure.conflicts, 0b00010);
    assert_eq!(fs::read(&save_path).unwrap(), pending_save);
    assert_eq!(fs::read(&first_pak_path).unwrap(), external_pak);

    fs::rename(&first_pak_path, &saved_external_pak).unwrap();
    progress.sync(&session).unwrap();
    assert_eq!(fs::read(&first_pak_path).unwrap(), pending_first_pak);
    assert_eq!(fs::read(&saved_external_cart).unwrap(), external_save);
    assert_eq!(fs::read(&saved_external_pak).unwrap(), external_pak);
    drop(progress);
    drop(session);

    let (reopened, _progress) = boot(&game, &profile, hardware, ALL_PAKS).unwrap();
    assert_eq!(reopened.save(), Some(pending_save.as_slice()));
    assert_eq!(reopened.controller_pak(), Some(&pending_first_pak));
    assert_eq!(reopened.extra_controller_pak(3), Some(&pending_fourth_pak));
}

#[test]
fn unchanged_media_are_neither_created_nor_replaced_on_sync() {
    use std::io::Write;
    use std::time::{Duration, UNIX_EPOCH};

    let scratch = scratch("unchanged-progress");
    let game = scratch.0.join("game.z64");
    let profile = scratch.0.join("profile");
    fs::write(&game, cartridge_bytes(0x30)).unwrap();
    let first_pak_path = profile.join("paks/controller-1.mpk");
    fs::create_dir_all(first_pak_path.parent().unwrap()).unwrap();
    let mut card = [0; CONTROLLER_PAK_BYTES];
    card[0x07] = 0x18;
    let mut file = File::create(&first_pak_path).unwrap();
    file.write_all(&card).unwrap();
    file.set_modified(UNIX_EPOCH + Duration::from_secs(1_000_000_000))
        .unwrap();
    let modified = file.metadata().unwrap().modified().unwrap();
    drop(file);

    let (session, mut progress) =
        boot(&game, &profile, LaunchHardware::default(), ALL_PAKS).unwrap();
    let save_path = progress.cartridge.as_ref().unwrap().path.clone();
    progress.sync(&session).unwrap();
    progress.recheck_published();
    progress.sync(&session).unwrap();
    assert_eq!(fs::read(&first_pak_path).unwrap(), card);
    assert_eq!(
        fs::metadata(&first_pak_path).unwrap().modified().unwrap(),
        modified
    );
    assert!(!save_path.exists());
    for port in 2..=4 {
        assert!(!profile.join(format!("paks/controller-{port}.mpk")).exists());
    }

    // A deleted, previously mounted file is different from a blank slot.
    fs::remove_file(&first_pak_path).unwrap();
    progress.recheck_published();
    progress.sync(&session).unwrap();
    assert_eq!(fs::read(&first_pak_path).unwrap(), card);
    assert!(!save_path.exists());
}

#[test]
fn returning_to_the_original_guest_bytes_does_not_clear_a_conflict() {
    let scratch = scratch("reverted-conflict");
    let game = scratch.0.join("game.z64");
    let profile = scratch.0.join("profile");
    fs::write(&game, cartridge_bytes(0x30)).unwrap();
    let hardware = LaunchHardware::default();
    let (mut session, mut progress) = boot(&game, &profile, hardware, NO_PAKS).unwrap();
    let path = progress.cartridge.as_ref().unwrap().path.clone();
    let original = vec![1; 32 * 1024];
    session
        .reset_with_save(original.clone().into_boxed_slice())
        .unwrap();
    progress.sync(&session).unwrap();
    let external = vec![2; original.len()];
    fs::write(&path, &external).unwrap();
    session
        .reset_with_save(vec![3; original.len()].into_boxed_slice())
        .unwrap();
    assert_eq!(progress.sync(&session).unwrap_err().conflicts, 1);
    session
        .reset_with_save(original.clone().into_boxed_slice())
        .unwrap();
    assert_eq!(progress.sync(&session).unwrap_err().conflicts, 1);
    let aside = profile.join("external.sav");
    fs::rename(&path, &aside).unwrap();
    progress.sync(&session).unwrap();
    assert_eq!(fs::read(path).unwrap(), original);
    assert_eq!(fs::read(aside).unwrap(), external);
}

#[cfg(any(target_os = "linux", windows))]
#[test]
fn desktop_publication_keeps_a_reverted_profile_save_pending() {
    let scratch = scratch("desktop-save");
    let paths = SavePaths::pak(&scratch.0, 0);
    let path = paths.data.clone();
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let original = [0x18; CONTROLLER_PAK_BYTES];
    fs::write(&path, original).unwrap();
    let mut card = SaveFile::open(paths, CONTROLLER_PAK_BYTES).unwrap();

    #[cfg(target_os = "linux")]
    let desktop = {
        let file = File::open(&path).unwrap();
        file.try_lock().unwrap();
        file
    };
    #[cfg(windows)]
    let desktop = pinch64_host::lock_save_target(&path).unwrap();
    assert!(matches!(
        card.sync(Some(&[0x19; CONTROLLER_PAK_BYTES])),
        Err(FileFailure::Write(WriteStateError::BeforeReplacement(error)))
            if error.kind() == io::ErrorKind::WouldBlock
    ));
    assert_eq!(fs::read(&path).unwrap(), original);
    let winner = [0x20; CONTROLLER_PAK_BYTES];
    pinch64_host::write_state(&path, &winner).unwrap();
    drop(desktop);
    assert!(matches!(
        card.sync(Some(&original)),
        Err(FileFailure::Conflict)
    ));
    let moved = scratch.0.join("moved.mpk");
    fs::rename(&path, &moved).unwrap();
    card.sync(Some(&original)).unwrap();
    assert_eq!(fs::read(moved).unwrap(), winner);
    assert_eq!(fs::read(path).unwrap(), original);
}

#[cfg(any(target_os = "linux", windows))]
#[test]
fn desktop_first_publication_excludes_card_import_and_autosave() {
    let scratch = scratch("desktop-first-save");
    let profile = &scratch.0;
    let source = profile.join("source.mpk");
    let bytes = [0x42; CONTROLLER_PAK_BYTES];
    fs::write(&source, bytes).unwrap();
    let paths = SavePaths::pak(profile, 0);
    let path = paths.data.clone();
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    #[cfg(target_os = "linux")]
    let desktop = {
        let file = File::open(path.parent().unwrap()).unwrap();
        file.try_lock().unwrap();
        file
    };
    #[cfg(windows)]
    let desktop = pinch64_host::lock_save_target(&path).unwrap();
    assert_eq!(import_card(profile, &source), Err(ImportError::Storage));
    let mut card = SaveFile::open(paths, CONTROLLER_PAK_BYTES).unwrap();
    assert!(matches!(
        card.sync(Some(&bytes)),
        Err(FileFailure::Write(WriteStateError::BeforeReplacement(error)))
            if error.kind() == io::ErrorKind::WouldBlock
    ));
    assert!(!path.exists());
    drop(desktop);
    card.sync(Some(&bytes)).unwrap();
    assert_eq!(fs::read(path).unwrap(), bytes);
}

#[test]
fn failed_comparison_cannot_hide_a_replacement_when_the_guest_reverts() {
    let scratch = scratch("failed-comparison");
    let paths = SavePaths::pak(&scratch.0, 0);
    let path = paths.data.clone();
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let original = [0xaa; CONTROLLER_PAK_BYTES];
    fs::write(&path, original).unwrap();
    let mut card = SaveFile::open(paths, CONTROLLER_PAK_BYTES).unwrap();

    fs::remove_file(&path).unwrap();
    fs::create_dir(&path).unwrap();
    assert!(matches!(
        card.sync(Some(&[0xbb; CONTROLLER_PAK_BYTES])),
        Err(FileFailure::Write(WriteStateError::BeforeReplacement(_)))
    ));
    fs::remove_dir(&path).unwrap();
    let other = [0xcc; CONTROLLER_PAK_BYTES];
    fs::write(&path, other).unwrap();
    assert!(matches!(
        card.sync(Some(&original)),
        Err(FileFailure::Conflict)
    ));
    assert_eq!(fs::read(path).unwrap(), other);
}

#[test]
fn replacing_a_card_retains_two_raw_generations_across_reopen_and_failed_stage() {
    let scratch = scratch("previous-card");
    let paths = SavePaths::pak(&scratch.0, 0);
    let path = paths.data.clone();
    let history = path.with_added_extension("previous");
    let mut card = SaveFile::open(paths, CONTROLLER_PAK_BYTES).unwrap();
    let first = [0x61; CONTROLLER_PAK_BYTES];
    let second = [0x72; CONTROLLER_PAK_BYTES];
    let third = [0x83; CONTROLLER_PAK_BYTES];
    let fourth = [0x94; CONTROLLER_PAK_BYTES];
    let copy = |bytes: &[u8]| history.join(pinch64_host::previous_save_name(bytes));
    card.sync(Some(&first)).unwrap();
    assert!(!history.exists());
    card.sync(Some(&second)).unwrap();
    drop(card);
    assert_eq!(fs::read_dir(&history).unwrap().count(), 1);
    assert_eq!(fs::read(copy(&first)).unwrap(), first);
    let mut card = SaveFile::open(SavePaths::pak(&scratch.0, 0), CONTROLLER_PAK_BYTES).unwrap();
    card.sync(Some(&third)).unwrap();
    assert_eq!(fs::read_dir(&history).unwrap().count(), 2);
    assert_eq!(fs::read(copy(&first)).unwrap(), first);
    assert_eq!(fs::read(copy(&second)).unwrap(), second);

    let stage = path.with_added_extension("partial");
    fs::create_dir(&stage).unwrap();
    assert!(matches!(
        card.sync(Some(&fourth)),
        Err(FileFailure::Write(WriteStateError::BeforeReplacement(_)))
    ));
    assert_eq!(fs::read(&path).unwrap(), third);
    assert_eq!(fs::read_dir(&history).unwrap().count(), 2);
    assert_eq!(fs::read(copy(&first)).unwrap(), first);
    assert_eq!(fs::read(copy(&second)).unwrap(), second);
    fs::remove_dir(stage).unwrap();
    card.sync(Some(&fourth)).unwrap();
    assert_eq!(fs::read(&path).unwrap(), fourth);
    assert_eq!(fs::read_dir(&history).unwrap().count(), 2);
    assert_eq!(fs::read(copy(&second)).unwrap(), second);
    assert_eq!(fs::read(copy(&third)).unwrap(), third);
}

/// Make recovery copies older than any written now, one minute apart, so that
/// their order does not depend on the resolution of the file system's clock.
fn outdate(copies: &[PathBuf]) {
    use std::time::{Duration, UNIX_EPOCH};
    for (minute, copy) in (0..).zip(copies) {
        fs::File::options()
            .write(true)
            .open(copy)
            .unwrap()
            .set_modified(UNIX_EPOCH + Duration::from_secs(1_000_000_000 + minute * 60))
            .unwrap();
    }
}

/// The parts in which a game writes `save` over a 512-byte cartridge save.
fn parts(bytes: &mut [u8; 512], save: u8) -> impl Iterator<Item = [u8; 512]> {
    (0..16).map(move |part| {
        bytes[part * 32..][..32].fill(save);
        *bytes
    })
}

/// Publish these bytes and let them stand for this many requests.
fn stand(file: &mut SaveFile, bytes: &[u8], requests: u32) {
    for _ in 0..=requests {
        file.sync(Some(bytes)).unwrap();
    }
}

#[test]
fn a_finished_save_outlasts_an_interrupted_one_and_the_next_mount() {
    for torn in 1..=16 {
        let scratch = scratch("whole-save");
        let paths = || SavePaths::new(scratch.0.join("test.sav"));
        let history = paths().data.with_added_extension("previous");
        let copy = |bytes: &[u8]| history.join(pinch64_host::previous_save_name(bytes));
        let bytes = &mut [0; 512];
        fs::write(&paths().data, *bytes).unwrap();
        let mut file = SaveFile::open_cartridge(paths(), 512).unwrap();
        // Hexen paused for up to 211 requests between the parts of a save.
        for part in parts(bytes, 1) {
            stand(&mut file, &part, 211);
        }
        let whole = [1; 512];
        stand(&mut file, &whole, 600);
        for part in parts(bytes, 2).take(torn) {
            stand(&mut file, &part, 211);
            // Every part is in the file at once.
            assert_eq!(fs::read(&file.path).unwrap(), part);
            assert_eq!(fs::read(copy(&whole)).unwrap(), whole);
        }
        // The two latest versions, that save and the one at open. At first
        // that save is one of the latest.
        let kept = if torn < 3 { 3 } else { 4 };
        assert_eq!(fs::read_dir(&history).unwrap().count(), kept);
        drop(file);
        outdate(&[copy(&[0; 512])]);

        // The game rejects the interrupted save and starts another.
        let mut file = SaveFile::open_cartridge(paths(), 512).unwrap();
        for part in parts(bytes, 3) {
            stand(&mut file, &part, 600);
            assert_eq!(fs::read(copy(&whole)).unwrap(), whole);
        }
        assert!(fs::read_dir(&history).unwrap().count() <= 8);
    }
}

#[test]
fn a_finished_save_outlasts_an_end_before_the_oldest_part_is_removed() {
    let scratch = scratch("whole-unpruned");
    let paths = || SavePaths::new(scratch.0.join("test.sav"));
    let history = paths().data.with_added_extension("previous");
    let copy = |byte| history.join(pinch64_host::previous_save_name(&[byte; 512]));
    // Play ended after part 5 was published, before the copy of part 2 went.
    fs::write(&paths().data, [5; 512]).unwrap();
    fs::create_dir(&history).unwrap();
    for byte in 0..=4 {
        fs::write(copy(byte), [byte; 512]).unwrap();
    }
    outdate(&(0..=4).map(copy).collect::<Vec<_>>());
    let mut file = SaveFile::open_cartridge(paths(), 512).unwrap();
    for byte in 6..=9 {
        stand(&mut file, &[byte; 512], 0);
    }
    // The finished save, 1, and all that followed. Not the one before it.
    for byte in [1, 2, 3, 4, 5, 7, 8] {
        assert!(copy(byte).exists(), "{byte}");
    }
    assert_eq!(fs::read_dir(&history).unwrap().count(), 7);
}

#[test]
fn a_copy_that_goes_out_again_counts_from_then() {
    let scratch = scratch("whole-again");
    let paths = || SavePaths::new(scratch.0.join("test.sav"));
    let history = paths().data.with_added_extension("previous");
    let copy = |byte| history.join(pinch64_host::previous_save_name(&[byte; 512]));
    // The player recovered 1, whose copy is the oldest here.
    fs::write(&paths().data, [1; 512]).unwrap();
    fs::create_dir(&history).unwrap();
    for byte in 1..=5 {
        fs::write(copy(byte), [byte; 512]).unwrap();
    }
    outdate(&(1..=5).map(copy).collect::<Vec<_>>());
    let mut file = SaveFile::open_cartridge(paths(), 512).unwrap();
    for byte in 6..=9 {
        stand(&mut file, &[byte; 512], 0);
    }
    drop(file);
    let mut file = SaveFile::open_cartridge(paths(), 512).unwrap();
    for byte in 10..=13 {
        stand(&mut file, &[byte; 512], 0);
        assert_eq!(fs::read(copy(1)).unwrap(), [1; 512]);
    }
}

#[test]
fn a_finished_save_outlasts_one_that_a_restart_interrupted() {
    let scratch = scratch("whole-restart");
    let game = scratch.0.join("game.z64");
    let profile = scratch.0.join("profile");
    fs::write(&game, cartridge_bytes(0x10)).unwrap();
    let (mut session, mut progress) =
        boot(&game, &profile, LaunchHardware::default(), NO_PAKS).unwrap();
    let path = progress.cartridge.as_ref().unwrap().path.clone();
    let mut save = |progress: &mut Progress, byte: u8, requests| {
        session.reset_with_save(Box::new([byte; 512])).unwrap();
        for _ in 0..=requests {
            progress.sync(&session).unwrap();
        }
    };
    let copy = |byte| {
        path.with_added_extension("previous")
            .join(pinch64_host::previous_save_name(&[byte; 512]))
    };
    save(&mut progress, 1, 0);
    save(&mut progress, 2, 600);
    for part in 3..=6 {
        save(&mut progress, part, 211);
    }
    progress.restarted();
    // The part stands at the title screen, and the game then saves again.
    save(&mut progress, 6, 600);
    for part in 7..=10 {
        save(&mut progress, part, 600);
        assert_eq!(fs::read(copy(2)).unwrap(), [2; 512]);
    }
    // A restart after a whole save changes nothing. The next one that
    // may have interrupted a save keeps the whole save before that.
    let kept = |expected: &[u8]| {
        for &byte in expected {
            assert_eq!(fs::read(copy(byte)).unwrap(), [byte; 512]);
        }
        let history = path.with_added_extension("previous");
        assert_eq!(fs::read_dir(history).unwrap().count(), expected.len());
    };
    progress.restarted();
    save(&mut progress, 11, 0);
    kept(&[2, 9, 10]);
    progress.restarted();
    for part in 12..=14 {
        save(&mut progress, part, 0);
    }
    kept(&[10, 12, 13]);
}

#[test]
fn earlier_copies_of_another_length_stay_for_the_mount() {
    let scratch = scratch("whole-length");
    let paths = SavePaths::new(scratch.0.join("test.sav"));
    let history = paths.data.with_added_extension("previous");
    let copy = |byte| history.join(pinch64_host::previous_save_name(&[byte; 512]));
    // Another emulator's shorter file replaced a Game Boy save.
    fs::write(&paths.data, [0; 508]).unwrap();
    fs::create_dir(&history).unwrap();
    for byte in 1..=4 {
        fs::write(copy(byte), [byte; 512]).unwrap();
    }
    let mut file =
        SaveFile::open_media(paths, 512, Problem::ReadGameBoy, game_boy_open_problem).unwrap();
    for byte in 5..=8 {
        stand(&mut file, &[byte; 512], 0);
    }
    for byte in 1..=4 {
        assert!(copy(byte).exists(), "{byte}");
    }
}

#[test]
fn only_bytes_that_stood_long_enough_replace_the_finished_save() {
    let scratch = scratch("whole-boundary");
    let paths = SavePaths::new(scratch.0.join("test.sav"));
    let history = paths.data.with_added_extension("previous");
    let copy = |byte| history.join(pinch64_host::previous_save_name(&[byte; 512]));
    fs::write(&paths.data, [0; 512]).unwrap();
    let mut file = SaveFile::open_cartridge(paths, 512).unwrap();
    stand(&mut file, &[1; 512], 600);
    for byte in 2..=6 {
        stand(&mut file, &[byte; 512], 599);
        assert!(copy(1).exists());
    }
    // Time in which the guest had other bytes that could not be written
    // does not count for those in the file.
    let stage = file.path.with_added_extension("partial");
    fs::create_dir(&stage).unwrap();
    for _ in 0..700 {
        assert!(file.sync(Some(&[7; 512])).is_err());
    }
    fs::remove_dir(stage).unwrap();
    for byte in 7..=10 {
        stand(&mut file, &[byte; 512], 0);
        assert!(copy(1).exists());
    }
    stand(&mut file, &[11; 512], 600);
    for byte in 12..=15 {
        stand(&mut file, &[byte; 512], 0);
        assert!(copy(11).exists());
    }
    assert!(!copy(1).exists());
    assert_eq!(fs::read_dir(&history).unwrap().count(), 4);
}

#[test]
fn a_multi_write_save_keeps_the_card_from_mount_until_remount() {
    let scratch = scratch("mount-history");
    let paths = || SavePaths::pak(&scratch.0, 0);
    let path = paths().data;
    let history = path.with_added_extension("previous");
    let image = |byte: u8| vec![byte; CONTROLLER_PAK_BYTES];
    let copy = |byte| history.join(pinch64_host::previous_save_name(&image(byte)));
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, image(1)).unwrap();
    let mut card = SaveFile::open_card(paths()).unwrap();
    assert!(!history.exists());
    for byte in 2..=7 {
        card.sync(Some(&image(byte))).unwrap();
        assert_eq!(fs::read(copy(1)).unwrap(), image(1));
    }
    assert_eq!(fs::read_dir(&history).unwrap().count(), 3);
    assert_eq!(fs::read(copy(5)).unwrap(), image(5));
    assert_eq!(fs::read(copy(6)).unwrap(), image(6));
    drop(card);

    // The latest four copies before a mount stay for it, and no longer.
    let kept = |expected: &[u8]| {
        assert_eq!(fs::read_dir(&history).unwrap().count(), expected.len());
        for &byte in expected {
            assert_eq!(fs::read(copy(byte)).unwrap(), image(byte));
        }
    };
    let mut card = SaveFile::open_card(paths()).unwrap();
    for byte in 8..=11 {
        card.sync(Some(&image(byte))).unwrap();
    }
    kept(&[1, 5, 6, 7, 9, 10]);
    drop(card);
    outdate(&[copy(1), copy(5), copy(6)]);

    let mut card = SaveFile::open_card(paths()).unwrap();
    kept(&[1, 5, 6, 7, 9, 10]);
    for byte in 12..=15 {
        card.sync(Some(&image(byte))).unwrap();
    }
    kept(&[6, 7, 9, 10, 11, 13, 14]);
    assert_eq!(fs::read(path).unwrap(), image(15));
}

#[test]
fn card_history_rotates_after_reusing_earlier_bytes() {
    let scratch = scratch("reused-card-bytes");
    let paths = SavePaths::pak(&scratch.0, 0);
    let path = paths.data.clone();
    let history = path.with_added_extension("previous");
    let copy = |bytes: &[u8]| history.join(pinch64_host::previous_save_name(bytes));
    let mut card = SaveFile::open(paths, CONTROLLER_PAK_BYTES).unwrap();
    let first = [0x15; CONTROLLER_PAK_BYTES];
    let second = [0x26; CONTROLLER_PAK_BYTES];
    let third = [0x37; CONTROLLER_PAK_BYTES];
    let fourth = [0x48; CONTROLLER_PAK_BYTES];
    let fifth = [0x59; CONTROLLER_PAK_BYTES];
    for bytes in [&first, &second, &first, &third, &first] {
        card.sync(Some(bytes)).unwrap();
    }
    assert_eq!(fs::read(&path).unwrap(), first);
    assert_eq!(fs::read_dir(&history).unwrap().count(), 2);
    assert_eq!(fs::read(copy(&third)).unwrap(), third);

    card.sync(Some(&fourth)).unwrap();
    assert_eq!(fs::read_dir(&history).unwrap().count(), 2);
    assert_eq!(fs::read(copy(&first)).unwrap(), first);
    assert_eq!(fs::read(copy(&third)).unwrap(), third);

    card.sync(Some(&fifth)).unwrap();
    assert_eq!(fs::read(&path).unwrap(), fifth);
    assert_eq!(fs::read_dir(&history).unwrap().count(), 2);
    assert_eq!(fs::read(copy(&first)).unwrap(), first);
    assert_eq!(fs::read(copy(&fourth)).unwrap(), fourth);
}

#[test]
fn occupied_recovery_names_block_replacement_and_unrelated_files_survive_rotation() {
    let scratch = scratch("occupied-history");
    let paths = SavePaths::pak(&scratch.0, 0);
    let path = paths.data.clone();
    let mut card = SaveFile::open(paths, CONTROLLER_PAK_BYTES).unwrap();
    let first = [1; CONTROLLER_PAK_BYTES];
    let second = [2; CONTROLLER_PAK_BYTES];
    let third = [4; CONTROLLER_PAK_BYTES];
    let fourth = [5; CONTROLLER_PAK_BYTES];
    card.sync(Some(&first)).unwrap();
    let history = path.with_added_extension("previous");
    fs::create_dir(&history).unwrap();
    let name = |data| history.join(format!("pinch64-{}.raw", pinch64_host::sha256_hex(data)));
    let copy = name(&first);
    let edited = [3; CONTROLLER_PAK_BYTES];
    fs::write(&copy, edited).unwrap();
    assert!(card.sync(Some(&second)).is_err());
    assert_eq!(fs::read(&path).unwrap(), first);
    assert_eq!(fs::read(&copy).unwrap(), edited);
    assert!(!path.with_added_extension("partial").exists());
    let unrelated = history.join(format!("{}.raw", pinch64_host::sha256_hex(&edited)));
    fs::rename(&copy, &unrelated).unwrap();
    card.sync(Some(&second)).unwrap();
    assert_eq!(fs::read(&copy).unwrap(), first);
    fs::write(&copy, edited).unwrap();
    card.sync(Some(&third)).unwrap();
    card.sync(Some(&fourth)).unwrap();
    assert_eq!(fs::read(name(&second)).unwrap(), second);
    assert_eq!(fs::read(name(&third)).unwrap(), third);
    assert_eq!(fs::read(copy).unwrap(), edited);
    assert_eq!(fs::read(unrelated).unwrap(), edited);
}

#[cfg(unix)]
#[test]
fn a_redirected_history_directory_cannot_publish_or_prune() {
    let scratch = scratch("redirected-history");
    let paths = SavePaths::pak(&scratch.0, 0);
    let path = paths.data.clone();
    let mut card = SaveFile::open(paths, CONTROLLER_PAK_BYTES).unwrap();
    let first = [0x91; CONTROLLER_PAK_BYTES];
    card.sync(Some(&first)).unwrap();
    let elsewhere = scratch.0.join("elsewhere");
    fs::create_dir(&elsewhere).unwrap();
    std::os::unix::fs::symlink(&elsewhere, path.with_added_extension("previous")).unwrap();
    assert!(card.sync(Some(&[0x92; CONTROLLER_PAK_BYTES])).is_err());
    assert_eq!(fs::read(path).unwrap(), first);
    assert_eq!(fs::read_dir(elsewhere).unwrap().count(), 0);
}

#[test]
fn previous_cartridge_import_checks_game_digest_and_contents_before_cold_boot() {
    let scratch = scratch("previous-import");
    let game = scratch.0.join("game.z64");
    let profile = scratch.0.join("clean");
    fs::write(&game, cartridge_bytes(0x30)).unwrap();
    let image = open_image(&game);
    let paths = SavePaths::cartridge(&profile, &image);
    let previous = scratch
        .0
        .join(paths.data.file_name().unwrap())
        .with_added_extension("previous");
    fs::create_dir(&previous).unwrap();
    let expected = [0x51; 32 * 1024];
    let source = previous.join(format!(
        "pinch64-{}.raw",
        pinch64_host::sha256_hex(&expected)
    ));
    let recover = |file: &Path| recover_cartridge(&profile, &game, &image, file, None);
    let invalid = Err(RecoveryError::Invalid);
    fs::write(&source, [0x52; 32 * 1024]).unwrap();
    assert_eq!(recover(&source), invalid);
    fs::write(&source, expected).unwrap();
    let other = scratch.0.join("another.sav.previous");
    fs::create_dir(&other).unwrap();
    let wrong_game = other.join(source.file_name().unwrap());
    fs::copy(&source, &wrong_game).unwrap();
    assert_eq!(recover(&wrong_game), invalid);
    let truncated = &expected[..1024];
    let short = previous.join(format!(
        "pinch64-{}.raw",
        pinch64_host::sha256_hex(truncated)
    ));
    fs::write(&short, truncated).unwrap();
    assert_eq!(recover(&short), invalid);
    assert!(!profile.exists());

    recover(&source).unwrap();
    assert!(matches!(recover(&source), Err(RecoveryError::Confirm(_))));
    let (session, _) = boot(&game, &profile, LaunchHardware::default(), NO_PAKS).unwrap();
    assert_eq!(session.save(), Some(expected.as_slice()));
    assert_eq!(fs::read(source).unwrap(), expected);
}

#[test]
fn missing_cartridge_save_with_history_requires_explicit_recovery() {
    let scratch = scratch("cartridge-history-only");
    let game = scratch.0.join("game.z64");
    let profile = scratch.0.join("profile");
    fs::write(&game, cartridge_bytes(0x10)).unwrap();
    let image = open_image(&game);
    let path = SavePaths::cartridge(&profile, &image).data;
    let history = path.with_added_extension("previous");
    fs::create_dir_all(&history).unwrap();
    let expected = [0x51; 512];
    let source = history.join(pinch64_host::previous_save_name(&expected));
    fs::write(&source, expected).unwrap();

    let open = || boot(&game, &profile, LaunchHardware::default(), NO_PAKS);
    assert!(matches!(open(), Err(Problem::MissingSaveWithHistory)));
    assert!(!path.exists());
    assert_eq!(fs::read(&source).unwrap(), expected);

    recover_cartridge(&profile, &game, &image, &source, None).unwrap();
    let (session, _progress) = open().unwrap();
    assert_eq!(session.save(), Some(expected.as_slice()));
    assert_eq!(fs::read(&path).unwrap(), expected);
    assert_eq!(fs::read(&source).unwrap(), expected);
}

#[test]
fn missing_numbered_card_with_history_refuses_open_and_paused_insertion() {
    let scratch = scratch("numbered-card-history-only");
    let game = scratch.0.join("game.z64");
    let profile = scratch.0.join("profile");
    fs::write(&game, cartridge_bytes(0)).unwrap();
    let path = SavePaths::pak(&profile, 0).data;
    let history = path.with_added_extension("previous");
    fs::create_dir_all(&history).unwrap();
    let expected = pinch64_host::new_controller_pak(42);
    let source = history.join(pinch64_host::previous_save_name(expected.as_slice()));
    fs::write(&source, expected.as_slice()).unwrap();

    let open = |paks| boot(&game, &profile, LaunchHardware::default(), paks);
    assert!(matches!(
        open(FIRST_PAK),
        Err(Problem::MissingCardWithHistory)
    ));
    assert!(!path.exists());
    assert_eq!(fs::read(&source).unwrap(), expected.as_slice());

    let (mut session, mut progress) = open(NO_PAKS).unwrap();
    let before = session.machine().state_digest();
    assert_eq!(
        progress.change_pak(&mut session, 1, PakChoice::Controller, 0),
        PakResult::Unreadable
    );
    assert_eq!(session.machine().state_digest(), before);
    assert_eq!(progress.cards(), [0; PORTS]);
    assert!(!path.exists());
    assert_eq!(fs::read(&source).unwrap(), expected.as_slice());

    let other = scratch.0.join("another.mpk");
    fs::write(&other, [0x42; CONTROLLER_PAK_BYTES]).unwrap();
    assert_eq!(create_card(&profile, 43), Ok(2));
    assert_eq!(import_card(&profile, &other), Ok(3));
    assert!(!path.exists());
    #[cfg(unix)]
    let selected = {
        let alias = scratch.0.join("profile-alias");
        std::os::unix::fs::symlink(&profile, &alias).unwrap();
        alias.join(source.strip_prefix(&profile).unwrap())
    };
    #[cfg(not(unix))]
    let selected = source.clone();
    assert_eq!(import_card(&profile, &selected), Ok(1));
    assert_eq!(
        progress.change_pak(&mut session, 1, PakChoice::Controller, 0),
        PakResult::Inserted
    );
    assert_eq!(session.extra_controller_pak(1), Some(expected.as_ref()));
    assert_eq!(fs::read(&path).unwrap(), expected.as_slice());
    assert_eq!(fs::read(&source).unwrap(), expected.as_slice());
}

#[test]
fn another_profiles_retained_card_cannot_claim_a_missing_cards_slot() {
    let scratch = scratch("separate-card-history");
    let profile = scratch.0.join("Straße");
    let other = scratch.0.join("STRASSE");
    fs::create_dir(&profile).unwrap();
    if let Err(error) = fs::create_dir(&other) {
        // The volume may not support these as distinct directories.
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
        return;
    }
    let retain = |root: &Path, byte: u8| {
        let history = SavePaths::pak(root, 0)
            .data
            .with_added_extension("previous");
        fs::create_dir_all(&history).unwrap();
        let bytes = [byte; CONTROLLER_PAK_BYTES];
        let source = history.join(pinch64_host::previous_save_name(&bytes));
        fs::write(&source, bytes).unwrap();
        source
    };
    let own = retain(&profile, 1);
    let foreign = retain(&other, 2);
    assert_eq!(import_card(&profile, &foreign), Ok(2));
    assert!(!SavePaths::pak(&profile, 0).data.exists());
    assert_eq!(fs::read(own).unwrap(), [1; CONTROLLER_PAK_BYTES]);
    assert_eq!(fs::read(foreign).unwrap(), [2; CONTROLLER_PAK_BYTES]);
}

#[test]
fn crowded_history_does_not_accumulate_every_save_in_a_session() {
    let scratch = scratch("crowded-history");
    let paths = SavePaths::pak(&scratch.0, 0);
    let path = paths.data.clone();
    let history = path.with_added_extension("previous");
    let mut card = SaveFile::open(paths, CONTROLLER_PAK_BYTES).unwrap();
    card.sync(Some(&[0; CONTROLLER_PAK_BYTES])).unwrap();
    fs::create_dir(&history).unwrap();
    for i in 0..64 {
        fs::write(history.join(format!("foreign-{i}.raw")), [i]).unwrap();
    }
    for i in 1..=64 {
        card.sync(Some(&[i; CONTROLLER_PAK_BYTES])).unwrap();
        assert!(fs::read_dir(&history).unwrap().count() <= 66);
    }
    assert_eq!(fs::read_dir(&history).unwrap().count(), 66);
    assert_eq!(fs::read(path).unwrap(), [64; CONTROLLER_PAK_BYTES]);
    for i in [62, 63] {
        let previous = [i; CONTROLLER_PAK_BYTES];
        assert_eq!(
            fs::read(history.join(pinch64_host::previous_save_name(&previous))).unwrap(),
            previous
        );
    }
    for i in 0..64 {
        assert_eq!(
            fs::read(history.join(format!("foreign-{i}.raw"))).unwrap(),
            [i]
        );
    }
}

#[test]
fn cold_cleanup_prefers_recent_verified_bytes_until_publication_order_is_known() {
    use std::time::{Duration, UNIX_EPOCH};
    let scratch = scratch("cold-order");
    let path = scratch.0.join("test.sav");
    let history = path.with_added_extension("previous");
    let copy = |n| history.join(pinch64_host::previous_save_name(&[n; 512]));
    fs::write(&path, [4; 512]).unwrap();
    fs::create_dir(&history).unwrap();
    // The newest name has edited data. Of the two intact copies, prefer
    // the second. Avoid relying on the filesystem clock's resolution.
    for n in 1..=3 {
        fs::write(copy(n), [if n == 3 { 0 } else { n }; 512]).unwrap();
        fs::File::options()
            .write(true)
            .open(copy(n))
            .unwrap()
            .set_modified(UNIX_EPOCH + Duration::from_secs(1_000_000_000 + u64::from(n) * 60))
            .unwrap();
    }
    let mut save = SaveFile::open(SavePaths::new(path), 512).unwrap();
    save.sync(Some(&[5; 512])).unwrap();
    assert!(!copy(1).exists());
    assert_eq!(fs::read(copy(2)).unwrap(), [2; 512]);
    assert_eq!(fs::read(copy(4)).unwrap(), [4; 512]);
    fs::File::options()
        .write(true)
        .open(copy(4))
        .unwrap()
        .set_modified(UNIX_EPOCH + Duration::from_secs(900_000_000))
        .unwrap();
    save.sync(Some(&[6; 512])).unwrap();
    assert!(!copy(2).exists());
    assert_eq!(fs::read(copy(3)).unwrap(), [0; 512]);
    assert_eq!(fs::read(copy(4)).unwrap(), [4; 512]);
    assert_eq!(fs::read(copy(5)).unwrap(), [5; 512]);
}

#[test]
fn a_multi_block_save_keeps_the_cartridge_from_open_until_reopen() {
    let scratch = scratch("cartridge-history");
    let game = scratch.0.join("game.z64");
    let profile = scratch.0.join("profile");
    fs::write(&game, cartridge_bytes(0x10)).unwrap();
    let path = SavePaths::cartridge(&profile, &open_image(&game)).data;
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let history = path.with_added_extension("previous");
    let copy = |bytes: &[u8]| history.join(pinch64_host::previous_save_name(bytes));
    let mut bytes = [0x53; 512];
    fs::write(&path, bytes).unwrap();
    let first = copy(&bytes);

    for round in 1..=3 {
        let original = bytes;
        let (mut session, mut progress) =
            boot(&game, &profile, LaunchHardware::default(), NO_PAKS).unwrap();
        assert_eq!(session.save().unwrap(), original);
        if round == 1 {
            assert!(!history.exists());
        }
        // A table update can publish several blocks before its checksum.
        for offset in [8, 16, 24, 0] {
            bytes[offset] = round;
            session.reset_with_save(Box::new(bytes)).unwrap();
            progress.sync(&session).unwrap();
            assert_eq!(fs::read(&path).unwrap(), bytes);
            assert_eq!(fs::read(copy(&original)).unwrap(), original);
        }
        // This session's three, and up to four from before.
        let kept = [3, 6, 7][usize::from(round) - 1];
        assert_eq!(fs::read_dir(&history).unwrap().count(), kept);
        assert_eq!(first.exists(), round < 3);
        if round == 1 {
            outdate(std::slice::from_ref(&first));
        }
    }
}

#[test]
fn changed_progress_recovers_the_mounted_bytes_when_the_live_file_disappears() {
    let scratch = scratch("missing-at-publication");
    let game = scratch.0.join("game.z64");
    let profile = scratch.0.join("profile");
    fs::write(&game, cartridge_bytes(0x30)).unwrap();
    let path = SavePaths::cartridge(&profile, &open_image(&game)).data;
    let history = path.with_added_extension("previous");
    let original = vec![0x11; 32 * 1024];
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, &original).unwrap();
    let (mut session, mut progress) =
        boot(&game, &profile, LaunchHardware::default(), NO_PAKS).unwrap();
    fs::remove_file(&path).unwrap();
    for byte in 2..=6 {
        let next = vec![byte; original.len()];
        session
            .reset_with_save(next.clone().into_boxed_slice())
            .unwrap();
        if byte == 2 {
            // An obstruction must block recreation until retention succeeds.
            fs::write(&history, b"occupied").unwrap();
            let failure = progress.sync(&session).unwrap_err();
            assert!(matches!(
                failure.write,
                Some(WriteStateError::BeforeReplacement(_))
            ));
            assert!(!path.exists());
            assert_eq!(fs::read(&history).unwrap(), b"occupied");
            fs::remove_file(&history).unwrap();
        }
        progress.sync(&session).unwrap();
        assert_eq!(fs::read(&path).unwrap(), next);
    }
    let retained = history.join(pinch64_host::previous_save_name(&original));
    assert_eq!(fs::read(retained).unwrap(), original);
}

#[test]
fn recovering_a_numbered_card_reopens_its_slot_even_with_lower_slots_free() {
    let scratch = scratch("recover-fourth-card");
    let game = scratch.0.join("game.z64");
    let profile = scratch.0.join("profile");
    fs::write(&game, cartridge_bytes(0)).unwrap();
    let mut paks = NO_PAKS;
    paks[3] = PakChoice::Controller;
    let open = || boot(&game, &profile, LaunchHardware::default(), paks);

    let fourth = SavePaths::pak(&profile, 3);
    let history = fourth.data.with_added_extension("previous");
    fs::create_dir_all(&history).unwrap();
    let expected = pinch64_host::new_controller_pak(64);
    let source = history.join(pinch64_host::previous_save_name(expected.as_slice()));
    fs::write(&source, expected.as_slice()).unwrap();
    assert!(matches!(open(), Err(Problem::MissingCardWithHistory)));

    let number = import_card(&profile, &source).unwrap();
    let (session, _) = open().expect("same game and controller settings after import");
    assert_eq!(number, 4);
    assert_eq!(session.extra_controller_pak(3), Some(expected.as_ref()));
    assert_eq!(fs::read(&source).unwrap(), expected.as_slice());
    assert_eq!(fs::read(&fourth.data).unwrap(), expected.as_slice());
    for slot in 0..3 {
        assert!(!SavePaths::pak(&profile, slot).data.exists());
    }
}

#[test]
fn importing_a_retained_card_skips_its_busy_or_occupied_slot() {
    let scratch = scratch("retained-card-unavailable");
    let profile = scratch.0.join("profile");
    let fourth = SavePaths::pak(&profile, 3);
    let history = fourth.data.with_added_extension("previous");
    fs::create_dir_all(&history).unwrap();
    let bytes = pinch64_host::new_controller_pak(65);
    let source = history.join(pinch64_host::previous_save_name(bytes.as_slice()));
    fs::write(&source, bytes.as_slice()).unwrap();
    let lock = fourth.open_lock().unwrap();
    assert_eq!(import_card(&profile, &source), Ok(1));
    assert!(!fourth.data.exists());
    drop(lock);
    let current = pinch64_host::new_controller_pak(66);
    fs::write(&fourth.data, current.as_slice()).unwrap();
    assert_eq!(import_card(&profile, &source), Ok(2));
    assert_eq!(fs::read(&fourth.data).unwrap(), current.as_slice());
    assert_eq!(fs::read(&source).unwrap(), bytes.as_slice());
}

#[test]
fn a_patched_game_keeps_its_progress_apart_from_the_original() {
    let scratch = scratch("patched-progress");
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../pinch64-headless/tests/fixtures/libdragon-overlay");
    let game = fixture.join("overlay.z64");
    let profile = scratch.0.join("profile");
    let original = open_image(&game);
    let patched = || {
        let patch = fixture.join("patched.bps");
        pinch64_host::content::patched(&original, &patch, &AtomicBool::new(false))
            .unwrap()
            .0
    };
    let (own, first) = (
        SavePaths::cartridge(&profile, &patched()).data,
        SavePaths::cartridge(&profile, &original).data,
    );
    assert_ne!(own, first);
    fs::create_dir_all(own.parent().unwrap()).unwrap();
    fs::write(&own, [0x51; 512]).unwrap();
    let open = |image| {
        Progress::boot(
            image,
            &game,
            &profile,
            LaunchHardware::default(),
            NO_PAKS,
            [None; PORTS],
            42,
            &Default::default(),
        )
        .unwrap()
        .0
    };
    assert_eq!(open(patched()).save(), Some(&[0x51; 512][..]));
    // The original has no save board, and sees nothing of the other's.
    assert_eq!(open(open_image(&game)).save(), None);
    assert!(!first.exists());
}
