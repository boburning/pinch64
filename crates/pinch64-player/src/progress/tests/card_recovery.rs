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

fn copy_card(root: &Path, paths: &SavePaths, bytes: &[u8], number: u8) -> PathBuf {
    let copy = root.join(format!("Pinch64-copy-{number}"));
    fs::create_dir(&copy).unwrap();
    let source = copy.join(paths.data.file_name().unwrap());
    fs::write(&source, bytes).unwrap();
    receipt::publish(&copy, std::iter::once((source.as_path(), bytes))).unwrap();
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
        &Default::default(),
    )
    .unwrap();
    assert_eq!(progress.cards(), [3, 0, 0, 0]);
    assert_eq!(session.controller_pak().unwrap().as_slice(), selected);
}

#[test]
fn confirmation_cannot_follow_changed_files() {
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
    let short = prompt(profile, &source);
    assert!(short.incomplete());
    fs::write(&paths.data, b"other").unwrap();
    assert_eq!(
        recover_card(profile, &source, Some(&short)),
        Err(RecoveryError::Changed)
    );
    assert_eq!(fs::read(&paths.data).unwrap(), b"other");
    assert!(!previous(&paths, b"short").exists());
    fs::remove_file(&paths.data).unwrap();
    assert_eq!(commit(), Err(RecoveryError::Changed));
    assert!(prompt(profile, &source).missing_card());
    assert!(!paths.data.exists());
    assert!(!previous(&paths, &stored).exists());
    assert_eq!(fs::read(&source).unwrap(), selected);
    assert!(!SavePaths::pak(profile, 1).data.exists());
}

#[test]
fn numbered_restore_retains_truncated_and_empty_destinations() {
    let root = scratch("restore-short-card");
    let profile = &root.0;
    let selected = pinch64_host::new_controller_pak(42);
    for (slot, stored) in [b"short".as_slice(), b""].into_iter().enumerate() {
        let paths = SavePaths::pak(profile, slot);
        let source = retain(&paths, selected.as_slice());
        fs::write(&paths.data, stored).unwrap();
        let preserved = previous(&paths, stored);

        let choice = prompt(profile, &source);
        assert!(choice.incomplete());
        assert!(!choice.missing_card());
        assert_eq!(fs::read(&paths.data).unwrap(), stored);
        assert!(!preserved.exists());

        let commit = || recover_card(profile, &source, Some(&choice));
        let lock = paths.open_lock().unwrap();
        assert_eq!(commit(), Err(RecoveryError::InUse));
        drop(lock);

        fs::write(&preserved, b"unrelated backup").unwrap();
        assert_eq!(commit(), Err(RecoveryError::Storage));
        assert_eq!(fs::read(&paths.data).unwrap(), stored);
        assert_eq!(fs::read(&preserved).unwrap(), b"unrelated backup");
        assert_eq!(fs::read(&source).unwrap(), selected.as_slice());
        fs::remove_file(&preserved).unwrap();

        commit().unwrap();
        assert_eq!(fs::read(&paths.data).unwrap(), selected.as_slice());
        assert_eq!(fs::read(&source).unwrap(), selected.as_slice());
        assert_eq!(fs::read(&preserved).unwrap(), stored);
        assert_eq!(
            recover_card(profile, &preserved, None),
            Err(RecoveryError::Invalid)
        );
    }
}

#[test]
fn missing_numbered_card_restores_only_its_own_retained_history() {
    let root = scratch("restore-missing-numbered-history");
    let profile = &root.0;
    let paths = SavePaths::pak(profile, 2);
    let selected = vec![0xc7; CONTROLLER_PAK_BYTES];
    let older = vec![0x32; CONTROLLER_PAK_BYTES];
    let source = retain(&paths, &selected);
    let older_source = retain(&paths, &older);
    let sibling = SavePaths::pak(profile, 1);
    fs::write(&sibling.data, &older).unwrap();

    let missing = prompt(profile, &source);
    assert!(missing.missing_card());
    assert!(!paths.data.exists());
    let commit = || recover_card(profile, &source, Some(&missing));

    fs::write(&paths.data, &older).unwrap();
    assert_eq!(commit(), Err(RecoveryError::Changed));
    assert_eq!(fs::read(&paths.data).unwrap(), older);
    fs::remove_file(&paths.data).unwrap();

    let lock = paths.open_lock().unwrap();
    assert_eq!(
        recover_card(profile, &source, None),
        Err(RecoveryError::InUse)
    );
    assert_eq!(commit(), Err(RecoveryError::InUse));
    assert!(!paths.data.exists());
    drop(lock);

    commit().unwrap();
    assert_eq!(fs::read(&paths.data).unwrap(), selected);
    assert_eq!(fs::read(&source).unwrap(), selected);
    assert_eq!(fs::read(&older_source).unwrap(), older);
    assert_eq!(fs::read(&sibling.data).unwrap(), older);
    for index in [0, 3] {
        let other = SavePaths::pak(profile, index);
        assert!(!other.data.exists());
        assert!(!other.lock.exists());
    }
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

        let short = root.0.join("short.mpk");
        fs::write(&short, b"short").unwrap();
        fs::remove_file(&paths.data).unwrap();
        symlink(&short, &paths.data).unwrap();
        assert_eq!(
            recover_card(&profile, &source, None),
            Err(RecoveryError::Occupied)
        );
        assert_eq!(fs::read_link(&paths.data).unwrap(), short);
        assert_eq!(fs::read(&short).unwrap(), b"short");
        fs::remove_file(&paths.data).unwrap();
        fs::write(&paths.data, &stored).unwrap();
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

    let oversized = vec![0x16; CONTROLLER_PAK_BYTES + 1];
    fs::write(&paths.data, &oversized).unwrap();
    assert_eq!(
        recover_card(&profile, &source, None),
        Err(RecoveryError::Occupied)
    );
    assert_eq!(fs::read(&paths.data).unwrap(), oversized);
}

#[test]
fn restore_the_last_good_card_after_doom_64_note_creation_is_interrupted() {
    use crate::progress::game_card;
    let root = scratch("interrupted-doom");
    let profile = root.0.join("profile");
    let game = root.0.join("image.z64");
    fs::write(&game, cartridge_bytes(0)).unwrap();
    let hex = "d3404a7e8ca9d20ba034651932e67aa90c6c475c5f4738f222cd1e3056df935f";
    let (paths, digest) = game_card::named(&profile, hex).unwrap();
    let (mut file, binding) = game_card::open(
        game_card::named(&profile, hex).unwrap().0,
        &profile,
        &game,
        &[],
        digest,
        Some(71),
    )
    .unwrap();
    let ready = fs::read(&paths.data).unwrap();
    let mut pending = ready.clone();
    // Both tables have the chain 5 -> 6 -> end. The note's written
    // flag is still clear at the end of the allocation field.
    for table in [0x100, 0x200] {
        pending[table + 11] = 6;
        pending[table + 13] = 1;
        pending[table + 1] += 1;
    }
    pending[0x300..0x308].copy_from_slice(b"NDME5D\0\x05");
    pending[0x310..0x317].copy_from_slice(&[0x1d, 0x28, 0x28, 0x26, 0x0f, 0x16, 0x14]);
    file.sync(Some(&pending)).unwrap();
    drop(file);
    assert!(matches!(
        binding.reopen(&profile, &game, &[]),
        Err(Problem::GameCardUnavailable)
    ));

    let source = previous(&paths, &ready);
    let choice = prompt(&profile, &source);
    assert_eq!(fs::read(&paths.data).unwrap(), pending);
    let owner = paths.data.with_extension("owner");
    let saved_owner = fs::read(&owner).unwrap();
    fs::write(&owner, b"changed").unwrap();
    let restore = || recover_card(&profile, &source, Some(&choice));
    assert_eq!(restore(), Err(RecoveryError::Invalid));
    assert_eq!(fs::read(&paths.data).unwrap(), pending);
    fs::write(&owner, &saved_owner).unwrap();
    restore().unwrap();
    assert_eq!(fs::read(&paths.data).unwrap(), ready);
    assert_eq!(fs::read(&source).unwrap(), ready);
    let interrupted = previous(&paths, &pending);
    assert_eq!(fs::read(&interrupted).unwrap(), pending);
    assert_eq!(
        recover_card(&profile, &interrupted, None),
        Err(RecoveryError::Invalid)
    );
    assert_eq!(fs::read(&owner).unwrap(), saved_owner);
    assert!(binding.reopen(&profile, &game, &[]).is_ok());
}

#[test]
fn dedicated_restore_requires_mountable_cards_and_the_surviving_owner() {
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
    // The SDK writes the tables block by block, first the one and then the
    // other. After the first block of each, both have the new checksum over
    // old links, as here for a note in the last page.
    for table in [0x100, 0x200] {
        broken[table + 1] -= 2;
    }
    for unusable in [broken, pinch64_host::new_controller_pak(99).to_vec()] {
        let bad = retain(&paths, &unusable);
        assert_eq!(
            recover_card(&profile, &bad, None),
            Err(RecoveryError::Invalid)
        );
        fs::write(&paths.data, &unusable).unwrap();
        assert!(matches!(launch(), Err(Problem::GameCardUnavailable)));
        // Agreeing to replace another version doesn't cover this one.
        assert_eq!(commit(), Err(RecoveryError::Changed));
        assert_eq!(fs::read(&paths.data).unwrap(), unusable);
        recover_card(&profile, &source, Some(&prompt(&profile, &source))).unwrap();
        assert_eq!(fs::read(&paths.data).unwrap(), selected);
        assert_eq!(
            fs::read(previous(&paths, &unusable)).unwrap(),
            unusable,
            "displaced bytes stay in history"
        );
        drop(launch().unwrap());
        fs::write(&paths.data, &stored).unwrap();
    }

    fs::write(&paths.data, b"short").unwrap();
    assert_eq!(
        recover_card(&profile, &source, None),
        Err(RecoveryError::Occupied)
    );
    assert_eq!(commit(), Err(RecoveryError::Changed));
    assert_eq!(fs::read(&paths.data).unwrap(), b"short");
    fs::write(&paths.data, &stored).unwrap();

    recover_card(&profile, &source, Some(&prompt(&profile, &source))).unwrap();
    assert_eq!(fs::read(&paths.data).unwrap(), selected);
    fs::remove_file(&paths.data).unwrap();
    let missing = prompt(&profile, &source);
    assert!(missing.missing_card());
    let recreate = || recover_card(&profile, &source, Some(&missing));
    fs::remove_file(&owner).unwrap();
    assert_eq!(recreate(), Err(RecoveryError::Invalid));
    assert!(!paths.data.exists());
    assert!(!owner.exists());
    fs::write(&owner, &wrong).unwrap();
    assert_eq!(recreate(), Err(RecoveryError::Invalid));
    assert!(!paths.data.exists());
    assert_eq!(fs::read(&owner).unwrap(), wrong);
    fs::write(&owner, &binding).unwrap();
    recreate().unwrap();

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
fn numbered_export_replacement_requires_a_current_receipt() {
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
fn missing_numbered_export_needs_confirmation_and_keeps_the_slots_history() {
    let root = scratch("restore-missing-numbered-export");
    let profile = root.0.join("profile");
    for i in 1..=4 {
        assert_eq!(create_card(&profile, u64::from(i)), Ok(i));
    }
    let paths = SavePaths::pak(&profile, 2);
    let stored = fs::read(&paths.data).unwrap();
    let history = retain(&paths, &stored);
    let selected = pinch64_host::new_controller_pak(81);
    let source = copy_card(&root.0, &paths, selected.as_slice(), 1);
    let recover = |choice: Option<&Replacement>| recover_card(&profile, &source, choice);
    let occupied = prompt(&profile, &source);
    fs::remove_file(&paths.data).unwrap();
    assert_eq!(recover(Some(&occupied)), Err(RecoveryError::Changed));

    let missing = prompt(&profile, &source);
    let commit = || recover(Some(&missing));
    assert!(!paths.data.exists());
    fs::write(&paths.data, selected.as_slice()).unwrap();
    assert_eq!(commit(), Err(RecoveryError::Changed));
    assert_eq!(fs::read(&paths.data).unwrap(), selected.as_slice());
    fs::remove_file(&paths.data).unwrap();

    let lock = paths.open_lock().unwrap();
    assert_eq!(recover(None), Err(RecoveryError::InUse));
    assert_eq!(commit(), Err(RecoveryError::InUse));
    drop(lock);
    #[cfg(any(target_os = "linux", windows))]
    {
        let publication = pinch64_host::lock_save_target(&paths.data).unwrap();
        assert_eq!(commit(), Err(RecoveryError::InUse));
        drop(publication);
    }

    let marker = source.with_file_name("complete.sha256");
    fs::remove_file(&marker).unwrap();
    assert_eq!(commit(), Err(RecoveryError::Invalid));
    let sibling = source.with_file_name("controller-1.mpk");
    receipt::publish(
        source.parent().unwrap(),
        [
            (source.as_path(), selected.as_slice()),
            (sibling.as_path(), stored.as_slice()),
        ]
        .into_iter(),
    )
    .unwrap();
    assert_eq!(commit(), Err(RecoveryError::Changed));
    assert!(!paths.data.exists());

    recover(Some(&prompt(&profile, &source))).unwrap();
    assert_eq!(fs::read(&paths.data).unwrap(), selected.as_slice());
    assert_eq!(fs::read(&source).unwrap(), selected.as_slice());
    assert_eq!(fs::read(history).unwrap(), stored);
    for index in [0, 1, 3] {
        assert_eq!(
            fs::read(SavePaths::pak(&profile, index).data).unwrap(),
            pinch64_host::new_controller_pak(index as u64 + 1).as_slice()
        );
    }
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
    assert_eq!(fs::read(&paths.data).unwrap(), selected);
    fs::remove_file(&paths.data).unwrap();
    let unrelated = pinch64_host::new_controller_pak(99);
    let wrong_id = copy_card(&root.0, &paths, unrelated.as_slice(), 2);
    assert_eq!(
        recover_card(&profile, &wrong_id, None),
        Err(RecoveryError::Invalid)
    );
    let missing = prompt(&profile, &source);
    fs::remove_file(&owner).unwrap();
    assert_eq!(
        recover_card(&profile, &source, Some(&missing)),
        Err(RecoveryError::Invalid)
    );
    assert!(!paths.data.exists());
    assert!(!owner.exists());
    fs::write(&owner, &binding).unwrap();
    recover_card(&profile, &source, Some(&missing)).unwrap();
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

#[test]
fn release_labels_require_the_exact_dedicated_card_name() {
    let label = |name: &str| game_card_title(Path::new(name));
    let known = "0c8036b2176228e8a9fdfced918799b073c755ab5aa76b93dd056245c1c36fbe";
    assert_eq!(label(&format!("{known}.mpk")), Some("Free64Doom v0.23"));
    let retail = "d3404a7e8ca9d20ba034651932e67aa90c6c475c5f4738f222cd1e3056df935f";
    assert_eq!(
        label(&format!("{retail}.mpk")),
        Some("Doom 64 (US revision 0)")
    );
    assert_eq!(label(&format!("e{}.mpk", &retail[1..])), None);
    assert_eq!(label(&format!("1{}.mpk", &known[1..])), None);
    assert_eq!(label(&format!("{known}.sav")), None);
    assert_eq!(label("Free64Doom.mpk"), None);
    assert_eq!(label("controller-1.mpk"), None);
}

#[test]
fn confirmation_for_an_earlier_recovery_cannot_replace_a_different_card() {
    use crate::{Action, Pending, Player, Recovery};
    use std::sync::mpsc;
    use std::time::Duration;

    let _devices = crate::player::DESKTOP_IO_TEST.lock().unwrap();
    let root = scratch("stale-recovery");
    let profile = &root.0;
    let first = SavePaths::pak(profile, 1);
    let second = SavePaths::pak(profile, 2);
    let before = vec![0x56; CONTROLLER_PAK_BYTES];
    let after = vec![0x79; CONTROLLER_PAK_BYTES];
    let mut sources = Vec::new();
    for paths in [&first, &second] {
        sources.push(retain(paths, &after));
        fs::write(&paths.data, &before).unwrap();
    }
    let (wake, events) = mpsc::channel();
    let (mut player, _) = Player::connect(profile, move || {
        let _ = wake.send(());
    })
    .unwrap();
    let complete = |player: &mut Player| {
        events.recv_timeout(Duration::from_secs(5)).unwrap();
        player.observe(false)
    };
    let prepare = |player: &mut Player, i: usize| {
        assert!(player.request(Action::RecoverCard {
            profile: profile.to_owned(),
            source: sources[i].clone(),
        }));
        let prompt = complete(player);
        assert_eq!(prompt.pending, Pending::ConfirmingRecovery);
        assert!(prompt.card_recovery);
        let paths = prompt.recovery_paths.unwrap();
        // The prompt shows the resolved paths. Windows can add a verbatim
        // prefix even when the selected file has no links in its path.
        assert_eq!(paths.source, fs::canonicalize(&sources[i]).unwrap());
        let expected = &[&first, &second][i].data;
        assert_eq!(paths.destination, fs::canonicalize(expected).unwrap());
        prompt.revision.request
    };
    let old = prepare(&mut player, 0);
    assert!(player.cancel_open());
    let canceled = complete(&mut player);
    assert_eq!(canceled.pending, Pending::None);
    assert!(canceled.recovery_paths.is_none());
    let current = prepare(&mut player, 1);
    assert_ne!(old, current);
    assert!(!player.request(Action::ConfirmRecovery { request: old }));
    assert_eq!(player.observe(false).pending, Pending::ConfirmingRecovery);
    for paths in [&first, &second] {
        assert_eq!(fs::read(&paths.data).unwrap(), before);
    }
    assert!(player.request(Action::ConfirmRecovery { request: current }));
    let restored = complete(&mut player);
    assert_eq!(restored.recovery, Recovery::Imported);
    assert!(restored.card_recovery);
    assert!(restored.recovery_paths.is_none());
    assert_eq!(fs::read(&first.data).unwrap(), before);
    assert_eq!(fs::read(&second.data).unwrap(), after);

    assert!(player.request(Action::RecoverCard {
        profile: profile.to_owned(),
        source: profile.join("not-a-card"),
    }));
    let rejected = complete(&mut player);
    assert_eq!(rejected.recovery, Recovery::Invalid);
    assert!(rejected.card_recovery);
    assert!(rejected.recovery_paths.is_none());
}
