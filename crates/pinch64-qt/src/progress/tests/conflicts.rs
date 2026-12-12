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
    assert_eq!(fs::read(&first_pak_path).unwrap(), card);
    assert_eq!(
        fs::metadata(&first_pak_path).unwrap().modified().unwrap(),
        modified
    );
    assert!(!save_path.exists());
    for port in 2..=4 {
        assert!(!profile.join(format!("paks/controller-{port}.mpk")).exists());
    }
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
