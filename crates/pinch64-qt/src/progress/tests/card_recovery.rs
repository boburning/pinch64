// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;

fn previous(paths: &SavePaths, bytes: &[u8]) -> PathBuf {
    paths
        .data
        .with_added_extension("previous")
        .join(pinch64_host::previous_save_name(bytes))
}

fn retain(paths: &SavePaths, bytes: &[u8]) -> PathBuf {
    let source = previous(paths, bytes);
    fs::create_dir_all(source.parent().unwrap()).unwrap();
    fs::write(&source, bytes).unwrap();
    source
}

fn prompt(profile: &Path, source: &Path) -> Replacement {
    let Err(RecoveryError::Confirm(choice)) = recover_card(profile, source, None) else {
        panic!("expected a choice for the selected card");
    };
    choice
}

#[test]
fn numbered_restore_keeps_its_slot_and_cold_loads_the_selected_raw_card() {
    let root = scratch("restore-numbered");
    let profile = root.0.join("profile");
    let game = root.0.join("image.z64");
    fs::write(&game, cartridge_bytes(0)).unwrap();
    let paths = SavePaths::pak(&profile, 2);
    let selected = vec![0xc7; CONTROLLER_PAK_BYTES];
    let stored = vec![0x32; CONTROLLER_PAK_BYTES];
    let source = retain(&paths, &selected);
    fs::write(&paths.data, &stored).unwrap();

    drop(prompt(&profile, &source));
    assert_eq!(fs::read(&paths.data).unwrap(), stored);
    assert!(!previous(&paths, &stored).exists());
    recover_card(&profile, &source, Some(&prompt(&profile, &source))).unwrap();
    assert_eq!(fs::read(&source).unwrap(), selected);
    assert_eq!(fs::read(previous(&paths, &stored)).unwrap(), stored);
    for index in [0, 1, 3] {
        let other = SavePaths::pak(&profile, index);
        assert!(!other.data.exists());
        assert!(!other.lock.exists());
    }

    let (session, progress) = Progress::boot(
        open_image(&game),
        &game,
        &profile,
        LaunchHardware::default(),
        FIRST_PAK,
        [Some(2), None, None, None],
        42,
    )
    .unwrap();
    assert_eq!(progress.cards(), [3, 0, 0, 0]);
    assert_eq!(session.controller_pak().unwrap().as_slice(), selected);
}

#[test]
fn confirmation_cannot_follow_changed_files_or_recreate_a_missing_card() {
    let root = scratch("restore-changed");
    let profile = &root.0;
    let paths = SavePaths::pak(profile, 0);
    let selected = vec![0x83; CONTROLLER_PAK_BYTES];
    let stored = vec![0x91; CONTROLLER_PAK_BYTES];
    let competing = vec![0x49; CONTROLLER_PAK_BYTES];
    let source = retain(&paths, &selected);
    let other = retain(&paths, &competing);
    fs::write(&paths.data, &stored).unwrap();
    let choice = prompt(profile, &source);
    let commit = || recover_card(profile, &source, Some(&choice));

    assert_eq!(
        recover_card(profile, &other, Some(&choice)),
        Err(RecoveryError::Changed)
    );
    fs::write(&source, &competing).unwrap();
    assert_eq!(commit(), Err(RecoveryError::Invalid));
    assert_eq!(fs::read(&paths.data).unwrap(), stored);
    fs::write(&source, &selected).unwrap();
    fs::write(&paths.data, &competing).unwrap();
    assert_eq!(commit(), Err(RecoveryError::Changed));
    assert_eq!(fs::read(&paths.data).unwrap(), competing);
    fs::write(&paths.data, b"short").unwrap();
    assert_eq!(commit(), Err(RecoveryError::Changed));
    assert_eq!(
        recover_card(profile, &source, None),
        Err(RecoveryError::Occupied)
    );
    assert_eq!(fs::read(&paths.data).unwrap(), b"short");
    fs::remove_file(&paths.data).unwrap();
    assert_eq!(commit(), Err(RecoveryError::Changed));
    assert_eq!(
        recover_card(profile, &source, None),
        Err(RecoveryError::Occupied)
    );
    assert!(!paths.data.exists());
    assert!(!previous(&paths, &stored).exists());
    assert_eq!(fs::read(&source).unwrap(), selected);
    assert!(!SavePaths::pak(profile, 1).data.exists());
}

#[test]
fn a_busy_card_cannot_be_replaced_or_diverted_to_another_slot() {
    let root = scratch("restore-card-writers");
    let profile = &root.0;
    let paths = SavePaths::pak(profile, 1);
    let selected = vec![0x71; CONTROLLER_PAK_BYTES];
    let stored = vec![0x14; CONTROLLER_PAK_BYTES];
    let source = retain(&paths, &selected);
    fs::write(&paths.data, &stored).unwrap();
    let choice = prompt(profile, &source);

    let lock = paths.open_lock().unwrap();
    assert_eq!(
        recover_card(profile, &source, Some(&choice)),
        Err(RecoveryError::InUse)
    );
    assert_eq!(
        paths.open_lock().unwrap_err().kind(),
        io::ErrorKind::WouldBlock
    );
    drop(lock);
    #[cfg(any(target_os = "linux", windows))]
    {
        let desktop = pinch64_host::lock_save_target(&paths.data).unwrap();
        assert_eq!(
            recover_card(profile, &source, Some(&choice)),
            Err(RecoveryError::InUse)
        );
        drop(desktop);
    }
    assert_eq!(fs::read(&paths.data).unwrap(), stored);
    assert_eq!(fs::read(&source).unwrap(), selected);
    assert!(!SavePaths::pak(profile, 0).data.exists());
    recover_card(profile, &source, Some(&prompt(profile, &source))).unwrap();
    assert_eq!(fs::read(&paths.data).unwrap(), selected);
}

#[test]
fn matching_names_outside_the_profile_and_aliased_files_are_not_choices() {
    let root = scratch("restore-card-aliases");
    let profile = root.0.join("profile");
    let paths = SavePaths::pak(&profile, 0);
    let other = SavePaths::pak(&profile, 1);
    let selected = vec![0x88; CONTROLLER_PAK_BYTES];
    let stored = vec![0x42; CONTROLLER_PAK_BYTES];
    let source = retain(&paths, &selected);
    fs::write(&paths.data, &stored).unwrap();
    let invalid = |file: &Path| {
        assert_eq!(
            recover_card(&profile, file, None),
            Err(RecoveryError::Invalid)
        )
    };
    let separate = SavePaths::pak(&root.0.join("separate"), 0);
    let outside = retain(&separate, &selected);
    invalid(&outside);
    invalid(&paths.data);
    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        let shortcut = other.data.with_added_extension("previous");
        symlink(source.parent().unwrap(), &shortcut).unwrap();
        invalid(&shortcut.join(source.file_name().unwrap()));
        fs::remove_file(&source).unwrap();
        symlink(&outside, &source).unwrap();
        invalid(&source);
        fs::remove_file(&source).unwrap();
        fs::write(&source, &selected).unwrap();
    }
    let choice = prompt(&profile, &source);
    for (file, alias) in [(&source, &other.lock), (&paths.data, &other.data)] {
        fs::hard_link(file, alias).unwrap();
        assert_eq!(
            recover_card(&profile, &source, Some(&choice)),
            Err(RecoveryError::Invalid)
        );
        fs::remove_file(alias).unwrap();
    }
    assert_eq!(fs::read(&source).unwrap(), selected);
    assert_eq!(fs::read(&paths.data).unwrap(), stored);
}

#[test]
fn dedicated_restore_requires_two_mountable_cards_and_the_surviving_owner() {
    let root = scratch("restore-game-card");
    let profile = root.0.join("profile");
    let game = root.0.join("image.z64");
    fs::write(&game, cartridge_bytes(0)).unwrap();
    for i in 1..=4 {
        assert_eq!(create_card(&profile, u64::from(i)), Ok(i));
    }
    let mut auto = NO_PAKS;
    auto[0] = PakChoice::GameCard;
    let launch = || boot(&game, &profile, LaunchHardware::default(), auto);
    drop(launch().unwrap());
    let paths = SavePaths::game_card(&profile, &open_image(&game));
    let owner = paths.data.with_extension("owner");
    let binding = fs::read(&owner).unwrap();
    let stored = fs::read(&paths.data).unwrap();
    let mut selected = stored.clone();
    selected[0x700] ^= 0x42;
    let source = retain(&paths, &selected);
    let choice = prompt(&profile, &source);
    let commit = || recover_card(&profile, &source, Some(&choice));
    fs::remove_file(&owner).unwrap();
    assert_eq!(commit(), Err(RecoveryError::Invalid));
    assert!(!owner.exists());
    let mut wrong = binding.clone();
    *wrong.last_mut().unwrap() ^= 1;
    fs::write(&owner, &wrong).unwrap();
    assert_eq!(commit(), Err(RecoveryError::Invalid));
    assert_eq!(fs::read(&owner).unwrap(), wrong);
    fs::write(&owner, &binding).unwrap();

    let mut broken = selected.clone();
    broken[0x101] ^= 1;
    for unusable in [broken, pinch64_host::new_controller_pak(99).to_vec()] {
        let bad = retain(&paths, &unusable);
        assert_eq!(
            recover_card(&profile, &bad, None),
            Err(RecoveryError::Invalid)
        );
        fs::write(&paths.data, &unusable).unwrap();
        assert_eq!(commit(), Err(RecoveryError::Invalid));
        assert_eq!(fs::read(&paths.data).unwrap(), unusable);
        fs::write(&paths.data, &stored).unwrap();
    }

    recover_card(&profile, &source, Some(&prompt(&profile, &source))).unwrap();
    assert_eq!(fs::read(&source).unwrap(), selected);
    assert_eq!(fs::read(previous(&paths, &stored)).unwrap(), stored);
    assert_eq!(fs::read(&owner).unwrap(), binding);
    let (session, progress) = launch().unwrap();
    assert_eq!(progress.cards(), [5, 0, 0, 0]);
    assert_eq!(session.controller_pak().unwrap().as_slice(), selected);
    for index in 0..4 {
        assert_eq!(
            fs::read(SavePaths::pak(&profile, index).data).unwrap(),
            pinch64_host::new_controller_pak(index as u64 + 1).as_slice()
        );
    }
}

#[test]
fn numbered_export_requires_a_current_receipt_and_its_occupied_slot() {
    let root = scratch("restore-numbered-export");
    let profile = root.0.join("profile");
    let paths = SavePaths::pak(&profile, 2);
    let other = SavePaths::pak(&profile, 0);
    let copy = root.0.join("Pinch64-copy-1");
    fs::create_dir(&copy).unwrap();
    fs::create_dir_all(paths.data.parent().unwrap()).unwrap();
    let source = copy.join(paths.data.file_name().unwrap());
    let sibling = copy.join(other.data.file_name().unwrap());
    let selected = vec![0x83; CONTROLLER_PAK_BYTES];
    let stored = vec![0x91; CONTROLLER_PAK_BYTES];
    let competing = vec![0x49; CONTROLLER_PAK_BYTES];
    let publish = |sibling_bytes: &[u8]| {
        fs::write(&sibling, sibling_bytes).unwrap();
        receipt::publish(
            &copy,
            [
                (source.as_path(), selected.as_slice()),
                (sibling.as_path(), sibling_bytes),
            ]
            .into_iter(),
        )
        .unwrap();
    };
    let recover = |choice: Option<&Replacement>| recover_card(&profile, &source, choice);
    fs::write(&source, &selected).unwrap();
    publish(&competing);
    assert_eq!(recover(None), Err(RecoveryError::Occupied));
    assert!(!paths.data.exists());
    fs::write(&paths.data, &stored).unwrap();

    let choice = prompt(&profile, &source);
    fs::write(&source, &competing).unwrap();
    assert_eq!(recover(Some(&choice)), Err(RecoveryError::Invalid));
    fs::write(&source, &selected).unwrap();

    let receipt_path = copy.join("complete.sha256");
    fs::remove_file(&receipt_path).unwrap();
    let legacy = copy.join("complete");
    fs::write(&legacy, []).unwrap();
    assert_eq!(recover(None), Err(RecoveryError::Invalid));
    fs::remove_file(legacy).unwrap();
    publish(&stored);
    assert_eq!(recover(Some(&choice)), Err(RecoveryError::Changed));

    for (file, alias) in [(&source, &other.data), (&receipt_path, &other.lock)] {
        fs::hard_link(file, alias).unwrap();
        assert_eq!(recover(None), Err(RecoveryError::Invalid));
        fs::remove_file(alias).unwrap();
    }
    assert_eq!(fs::read(&paths.data).unwrap(), stored);
    assert!(!previous(&paths, &stored).exists());

    fs::remove_file(&sibling).unwrap();
    recover(Some(&prompt(&profile, &source))).unwrap();
    assert_eq!(fs::read(&paths.data).unwrap(), selected);
    assert_eq!(fs::read(&source).unwrap(), selected);
    assert_eq!(fs::read(previous(&paths, &stored)).unwrap(), stored);
    assert!(!other.data.exists());
}

#[test]
fn dedicated_export_restores_only_the_owned_card_with_all_numbered_slots_full() {
    let root = scratch("restore-game-card-export");
    let profile = root.0.join("profile");
    let game = root.0.join("image.z64");
    fs::write(&game, cartridge_bytes(0)).unwrap();
    for i in 1..=4 {
        assert_eq!(create_card(&profile, u64::from(i)), Ok(i));
    }
    let mut auto = NO_PAKS;
    auto[0] = PakChoice::GameCard;
    let launch = || boot(&game, &profile, LaunchHardware::default(), auto);
    let paths = SavePaths::game_card(&profile, &open_image(&game));
    let owner = paths.data.with_extension("owner");
    let (mut session, progress) = launch().unwrap();
    let binding = fs::read(&owner).unwrap();
    let stored = fs::read(&paths.data).unwrap();
    let mut selected = *session.controller_pak().unwrap();
    selected[0x700] ^= 0x42;
    session
        .reset_with_media(None, Some(Accessory::ControllerPak(Box::new(selected))))
        .unwrap();
    assert_eq!(progress.copy_saves(&session, &root.0).unwrap(), 1);
    drop(progress);
    let source = root
        .0
        .join("Pinch64-copy-1")
        .join(paths.data.file_name().unwrap());

    let choice = prompt(&profile, &source);
    let mut wrong = binding.clone();
    *wrong.last_mut().unwrap() ^= 1;
    fs::write(&owner, &wrong).unwrap();
    assert_eq!(
        recover_card(&profile, &source, Some(&choice)),
        Err(RecoveryError::Invalid)
    );
    assert_eq!(fs::read(&owner).unwrap(), wrong);
    assert_eq!(fs::read(&paths.data).unwrap(), stored);
    assert!(!previous(&paths, &stored).exists());
    fs::write(&owner, &binding).unwrap();

    recover_card(&profile, &source, Some(&choice)).unwrap();
    assert_eq!(fs::read(&source).unwrap(), selected);
    assert_eq!(fs::read(&owner).unwrap(), binding);
    assert_eq!(fs::read(previous(&paths, &stored)).unwrap(), stored);
    let (session, progress) = launch().unwrap();
    assert_eq!(progress.cards(), [5, 0, 0, 0]);
    assert_eq!(session.controller_pak(), Some(&selected));
    for index in 0..4 {
        assert_eq!(
            fs::read(SavePaths::pak(&profile, index).data).unwrap(),
            pinch64_host::new_controller_pak(index as u64 + 1).as_slice()
        );
    }
}
