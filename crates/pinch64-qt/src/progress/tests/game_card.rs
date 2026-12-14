// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;

const AUTO: [PakChoice; PORTS] = [
    PakChoice::GameCard,
    PakChoice::NoPak,
    PakChoice::NoPak,
    PakChoice::NoPak,
];

#[test]
fn dedicated_card_survives_relaunch_and_copies_without_using_a_numbered_slot() {
    let root = scratch("auto-card");
    let profile = root.0.join("profile");
    let game = root.0.join("image.z64");
    fs::write(&game, cartridge_bytes(0)).unwrap();
    for i in 1..=4 {
        assert_eq!(create_card(&profile, u64::from(i)), Ok(i));
    }
    let numbered = SavePaths::pak(&profile, 0).data;
    let shared = fs::read(&numbered).unwrap();
    let paths = SavePaths::game_card(&profile, &open_image(&game));
    let (session, progress) = boot(&game, &profile, LaunchHardware::default(), AUTO).unwrap();
    assert_eq!(progress.cards(), [5, 0, 0, 0]);
    assert!(progress.can_restart(&session));
    let bytes = fs::read(&paths.data).unwrap();
    assert_ne!(bytes, shared);
    assert_eq!(session.controller_pak().unwrap().as_slice(), bytes);
    assert_eq!(&bytes[0x28..0x30], &42u64.to_be_bytes());
    assert!(matches!(
        boot(&game, &profile, LaunchHardware::default(), AUTO),
        Err(Problem::GameCardUnavailable)
    ));
    // The guest's dedicated card cannot lock out a manual choice.
    let (manual, _) = boot(&game, &profile, LaunchHardware::default(), FIRST_PAK).unwrap();
    assert_eq!(manual.controller_pak().unwrap().as_slice(), shared);
    assert_eq!(progress.copy_saves(&session, &root.0).unwrap(), 1);
    let copy = root
        .0
        .join("Pinch64-copy-1")
        .join(paths.data.file_name().unwrap());
    assert_eq!(import_card(&root.0.join("other"), &copy), Ok(1));
    fs::write(&copy, &shared).unwrap();
    assert_eq!(
        import_card(&root.0.join("other"), &copy),
        Err(ImportError::Invalid)
    );
    drop(progress);
    let (reopened, _) = Progress::boot(
        open_image(&game),
        &game,
        &profile,
        LaunchHardware::default(),
        AUTO,
        [None; PORTS],
        999,
    )
    .unwrap();
    assert_eq!(reopened.controller_pak().unwrap().as_slice(), bytes);
    assert_eq!(fs::read(&numbered).unwrap(), shared);
}

#[test]
fn never_adopt_repair_or_replace_unverified_game_media() {
    let root = scratch("auto-refuse");
    let profile = root.0.join("profile");
    let game = root.0.join("image.z64");
    fs::write(&game, cartridge_bytes(0)).unwrap();
    let paths = SavePaths::game_card(&profile, &open_image(&game));
    let owner = paths.data.with_extension("owner");
    let launch = || boot(&game, &profile, LaunchHardware::default(), AUTO);
    drop(launch().unwrap());
    let original = fs::read(&paths.data).unwrap();
    let binding = fs::read(&owner).unwrap();
    let refused = || assert!(matches!(launch(), Err(Problem::GameCardUnavailable)));
    fs::remove_file(&paths.data).unwrap();
    refused();
    assert!(!paths.data.exists());
    let mut broken = original.clone();
    broken[0x101] ^= 1;
    for wrong in [
        vec![0; 5],
        broken,
        pinch64_host::new_controller_pak(99).to_vec(),
    ] {
        fs::write(&paths.data, &wrong).unwrap();
        refused();
        assert_eq!(fs::read(&paths.data).unwrap(), wrong);
        assert_eq!(fs::read(&owner).unwrap(), binding);
    }
    fs::write(&paths.data, &original).unwrap();
    let numbered = SavePaths::pak(&profile, 1).data;
    fs::hard_link(&paths.data, &numbered).unwrap();
    refused();
    fs::remove_file(numbered).unwrap();
    fs::remove_file(&owner).unwrap();
    refused();
    assert!(!owner.exists());
    assert_eq!(fs::read(&paths.data).unwrap(), original);
}

#[test]
fn dedicated_conflict_blocks_exit_and_invalid_guest_directory_blocks_restart() {
    let root = scratch("auto-conflict");
    let profile = root.0.join("profile");
    let game = root.0.join("image.z64");
    fs::write(&game, cartridge_bytes(0)).unwrap();
    let paths = SavePaths::game_card(&profile, &open_image(&game));
    let launch = || boot(&game, &profile, LaunchHardware::default(), AUTO);
    let (mut session, mut progress) = launch().unwrap();
    let original = fs::read(&paths.data).unwrap();
    let mut pending = *session.controller_pak().unwrap();
    pending[0x101] ^= 1;
    session
        .reset_with_media(None, Some(Accessory::ControllerPak(Box::new(pending))))
        .unwrap();
    assert!(!progress.can_restart(&session));
    fs::write(&paths.data, b"external").unwrap();
    let failure = progress.sync_closing(&session).unwrap_err();
    assert_eq!(failure.conflicts, 1 << 6);
    assert!(failure.blocks());
    assert_eq!(fs::read(&paths.data).unwrap(), b"external");
    fs::write(&paths.data, original).unwrap();
    progress.sync_closing(&session).unwrap();
    drop(progress);
    fs::remove_file(&paths.data).unwrap();
    fs::remove_file(paths.data.with_extension("owner")).unwrap();
    assert!(matches!(launch(), Err(Problem::GameCardUnavailable)));
    assert!(!paths.data.exists());
}

#[test]
fn changing_the_owner_blocks_dirty_publication_clean_release_and_swaps() {
    let root = scratch("auto-owner");
    let profile = root.0.join("profile");
    let game = root.0.join("image.z64");
    fs::write(&game, cartridge_bytes(0)).unwrap();
    let paths = SavePaths::game_card(&profile, &open_image(&game));
    let owner = paths.data.with_extension("owner");
    let (mut session, mut progress) =
        boot(&game, &profile, LaunchHardware::default(), AUTO).unwrap();
    let original = *session.controller_pak().unwrap();
    let identity = fs::read(&owner).unwrap();
    fs::remove_file(&owner).unwrap();
    assert_eq!(
        progress.change_pak(&mut session, 0, PakChoice::NoPak, 0),
        PakResult::SavePending
    );
    assert_eq!(
        progress.sync_closing(&session).unwrap_err().conflicts,
        1 << 7
    );
    let mut pending = original;
    pending[0x700] ^= 1;
    session
        .reset_with_media(None, Some(Accessory::ControllerPak(Box::new(pending))))
        .unwrap();
    fs::write(&owner, b"changed").unwrap();
    let failure = progress.sync(&session).unwrap_err();
    assert!(failure.blocks());
    assert_eq!(failure.conflicts, 1 << 7);
    assert_eq!(fs::read(&paths.data).unwrap(), original);
    assert_eq!(progress.copy_saves(&session, &root.0).unwrap(), 1);
    fs::write(&owner, identity).unwrap();
    progress.sync(&session).unwrap();
    assert_eq!(fs::read(&paths.data).unwrap(), pending);
}

#[test]
fn reinsert_only_the_original_dedicated_card_without_recreating_it() {
    let root = scratch("auto-reinsert");
    let profile = root.0.join("profile");
    let game = root.0.join("image.z64");
    fs::write(&game, cartridge_bytes(0)).unwrap();
    let paths = SavePaths::game_card(&profile, &open_image(&game));
    let owner = paths.data.with_extension("owner");
    let launch = || boot(&game, &profile, LaunchHardware::default(), AUTO);
    let (mut session, mut progress) = launch().unwrap();
    let original = *session.controller_pak().unwrap();
    let binding = fs::read(&owner).unwrap();
    assert_eq!(
        progress.change_pak(&mut session, 0, PakChoice::NoPak, 0),
        PakResult::Removed
    );
    fs::remove_file(&paths.data).unwrap();
    fs::remove_file(&owner).unwrap();
    let mut insert = |port| progress.change_pak(&mut session, port, PakChoice::GameCard, PORTS);
    assert_eq!(insert(0), PakResult::Unreadable);
    assert!(!paths.data.exists());
    assert!(!owner.exists());
    drop(
        Progress::boot(
            open_image(&game),
            &game,
            &profile,
            LaunchHardware::default(),
            AUTO,
            [None; PORTS],
            999,
        )
        .unwrap(),
    );
    assert_eq!(insert(0), PakResult::Unreadable);
    fs::write(&paths.data, original).unwrap();
    fs::write(&owner, binding).unwrap();
    assert_eq!(insert(1), PakResult::Unavailable);
    assert_eq!(insert(0), PakResult::Inserted);
    assert_eq!(progress.cards(), [5, 0, 0, 0]);
    assert_eq!(*session.controller_pak().unwrap(), original);
}
