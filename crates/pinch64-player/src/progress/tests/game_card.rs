// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;

const AUTO: [PakChoice; PORTS] = [
    PakChoice::GameCard,
    PakChoice::NoPak,
    PakChoice::NoPak,
    PakChoice::NoPak,
];

#[test]
fn dedicated_doom_card_rejects_a_short_note_even_with_the_right_owner() {
    use crate::progress::game_card;
    let root = scratch("auto-doom");
    let profile = root.0.join("profile");
    let game = root.0.join("image.z64");
    fs::write(&game, cartridge_bytes(0)).unwrap();
    let hex = "d3404a7e8ca9d20ba034651932e67aa90c6c475c5f4738f222cd1e3056df935f";
    let paths = || game_card::named(&profile, hex).unwrap();
    let (location, digest) = paths();
    let (_, binding) = game_card::open(paths().0, &profile, &game, &[], digest, Some(42)).unwrap();
    let mut card = fs::read(&location.data).unwrap();
    assert!(game_card::can_recover(&location, digest, &card));
    // Keep both allocation tables consistent and the owner file in place.
    for table in [0x100, 0x200] {
        card[table + 11] = 1;
        card[table + 1] -= 2;
    }
    card[0x300..0x309].copy_from_slice(b"NDME5D\0\x05\x02");
    card[0x310..0x317].copy_from_slice(&[0x1d, 0x28, 0x28, 0x26, 0x0f, 0x16, 0x14]);
    fs::write(&location.data, &card).unwrap();
    assert!(!game_card::can_recover(&location, digest, &card));
    // Restore can't displace a card with another ID or two bad tables here,
    // as it can for a game that isn't listed.
    let foreign = pinch64_host::new_controller_pak(99);
    assert!(!game_card::can_displace(&location, digest, &foreign[..]));
    let mut broken = card.clone();
    broken[0x101] ^= 1;
    broken[0x201] ^= 1;
    assert!(!game_card::can_displace(&location, digest, &broken));
    assert!(game_card::can_displace(&location, [0; 32], &foreign[..]));
    assert!(matches!(
        binding.reopen(&profile, &game, &[]),
        Err(Problem::GameCardUnavailable)
    ));
    assert_eq!(fs::read(&location.data).unwrap(), card);
    card[0x303] = b'X';
    fs::write(&location.data, &card).unwrap();
    assert!(game_card::can_recover(&location, digest, &card));
    assert!(binding.reopen(&profile, &game, &[]).is_ok());
    // A Transfer Pak's ROM is an input: the card must not be that file.
    assert!(matches!(
        binding.reopen(&profile, &game, &[location.data.as_path()]),
        Err(Problem::GameCardUnavailable)
    ));
    assert_eq!(fs::read(&location.data).unwrap(), card);
}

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
    assert_eq!(progress.restart_refusal(&session), None);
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
        &Default::default(),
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
    broken[0x201] ^= 1;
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
    let mut used = original.clone();
    used[0x700] = 1;
    fs::write(&paths.data, &used).unwrap();
    refused();
    assert!(!owner.exists());
    assert_eq!(fs::read(&paths.data).unwrap(), used);
    // Only the new card of a first launch that stopped before binding it.
    fs::write(&paths.data, &original).unwrap();
    let history = paths.data.with_added_extension("previous");
    fs::create_dir(&history).unwrap();
    refused();
    assert!(!owner.exists());
    fs::remove_dir(&history).unwrap();
    drop(launch().unwrap());
    assert_eq!(fs::read(&owner).unwrap(), binding);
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
    pending[0x201] ^= 1;
    session
        .reset_with_media(None, Some(Accessory::ControllerPak(Box::new(pending))))
        .unwrap();
    assert_eq!(
        progress.restart_refusal(&session),
        Some(StateResult::RestartFailed)
    );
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
fn a_dedicated_card_reopens_as_an_ordinary_game_left_it() {
    let root = scratch("auto-retail");
    let profile = root.0.join("profile");
    let game = root.0.join("image.z64");
    fs::write(&game, cartridge_bytes(0)).unwrap();
    let paths = SavePaths::game_card(&profile, &open_image(&game));
    let launch = || boot(&game, &profile, LaunchHardware::default(), AUTO);
    drop(launch().unwrap());
    let mut card = fs::read(&paths.data).unwrap();
    // One page under a written note whose status has other bits, as retail
    // games leave it.
    for table in [0x100, 0x200] {
        card[table + 11] = 1;
        card[table + 1] -= 2;
    }
    card[0x300..0x309].copy_from_slice(b"NTEE01\0\x05\x82");
    card[0x310] = 0x1a;
    // Then the second table alone, as when play ends inside a write.
    let mut interrupted = card.clone();
    interrupted[0x20b] = 3;
    interrupted[0x201] += 2;
    for left in [card, interrupted] {
        fs::write(&paths.data, &left).unwrap();
        let (session, progress) = launch().unwrap();
        assert_eq!(session.controller_pak().unwrap().as_slice(), left);
        assert_eq!(progress.restart_refusal(&session), None);
    }
}

fn writing_game_card(root: &Scratch) -> (CartridgeSession, Progress, PathBuf) {
    use crate::progress::game_card;
    let profile = root.0.join("profile");
    let game = root.0.join("image.z64");
    fs::write(&game, cartridge_bytes(0)).unwrap();
    let (mut session, mut progress) =
        boot(&game, &profile, LaunchHardware::default(), NO_PAKS).unwrap();
    // Use the measured Free64Doom v0.23 identity with authored Pak bytes.
    let hex = "0c8036b2176228e8a9fdfced918799b073c755ab5aa76b93dd056245c1c36fbe";
    let (paths, digest) = game_card::named(&profile, hex).unwrap();
    let data = paths.data.clone();
    let (_, binding) = game_card::open(paths, &profile, &game, &[], digest, Some(42)).unwrap();
    progress.game_card = Some(binding);
    assert_eq!(
        progress.change_pak(&mut session, 0, PakChoice::GameCard, PORTS),
        PakResult::Inserted
    );
    assert_eq!(progress.restart_refusal(&session), None);
    let mut pending = *session.controller_pak().unwrap();
    pending[0x500] = 1; // Guest data in a still-free page.
    assert!(pinch64_host::AutoPak::can_mount_card(digest, &pending));
    session
        .reset_with_media(None, Some(Accessory::ControllerPak(Box::new(pending))))
        .unwrap();
    progress.follow_game_card(&session);
    assert_eq!(
        progress.restart_refusal(&session),
        Some(StateResult::RestartPakBusy)
    );
    progress.sync(&session).unwrap();
    (session, progress, data)
}

#[test]
fn a_save_in_free_pages_stays_with_the_dedicated_card_until_the_game_finishes() {
    let root = scratch("game-card-writing");
    let (mut session, mut progress, _) = writing_game_card(&root);
    let pending = *session.controller_pak().unwrap();
    let busy = Some(StateResult::RestartPakBusy);
    assert_eq!(create_card(&progress.profile, 99), Ok(1));
    assert_eq!(
        progress.change_pak(&mut session, 0, PakChoice::NoPak, 0),
        PakResult::Removed
    );
    assert_eq!(progress.restart_refusal(&session), None);
    assert_eq!(
        progress.change_pak(&mut session, 0, PakChoice::Controller, 0),
        PakResult::Inserted
    );
    for _ in 0..300 {
        progress.follow_game_card(&session);
    }
    assert_eq!(progress.restart_refusal(&session), None);
    assert_eq!(
        progress.change_pak(&mut session, 0, PakChoice::NoPak, 0),
        PakResult::Removed
    );
    assert_eq!(
        progress.change_pak(&mut session, 0, PakChoice::GameCard, PORTS),
        PakResult::Inserted
    );
    assert_eq!(*session.controller_pak().unwrap(), pending);
    // Neither storage checks, repeated requests to restart nor time on
    // another card count toward settling a real deletion.
    for _ in 0..299 {
        assert_eq!(progress.restart_refusal(&session), busy);
        progress.follow_game_card(&session);
    }
    assert_eq!(progress.restart_refusal(&session), busy);
    progress.follow_game_card(&session);
    assert_eq!(progress.restart_refusal(&session), None);
}

#[test]
fn reinserting_a_card_with_a_completed_note_allows_restart_immediately() {
    let root = scratch("game-card-complete");
    let (mut session, mut progress, data) = writing_game_card(&root);
    let mut pending = *session.controller_pak().unwrap();
    // Between removal and reinsertion another session can complete a save
    // on the very same card. Check the bytes just inserted before resuming.
    assert_eq!(
        progress.change_pak(&mut session, 0, PakChoice::NoPak, 0),
        PakResult::Removed
    );
    for table in [0x100, 0x200] {
        pending[table + 11] = 1; // Page 5 ends the one-page note.
        pending[table + 1] -= 2;
    }
    pending[0x300..0x30a].copy_from_slice(b"\0\0\0AE5\0\x05\x02\x03");
    pending[0x310..0x318].copy_from_slice(&[0x1f, 0x2b, 0x1e, 0x1e, 0x1d, 0x28, 0x28, 0x26]);
    fs::write(&data, pending).unwrap();
    assert_eq!(
        progress.change_pak(&mut session, 0, PakChoice::GameCard, PORTS),
        PakResult::Inserted
    );
    assert_eq!(*session.controller_pak().unwrap(), pending);
    assert_eq!(progress.restart_refusal(&session), None);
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
            &Default::default(),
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

#[test]
fn retained_game_card_recovers_its_own_binding_with_all_numbered_slots_full() {
    let root = scratch("recover-auto-card");
    let profile = root.0.join("profile");
    let game = root.0.join("image.z64");
    fs::write(&game, cartridge_bytes(0)).unwrap();
    for i in 1..=4 {
        assert_eq!(create_card(&profile, u64::from(i)), Ok(i));
    }
    let launch = || boot(&game, &profile, LaunchHardware::default(), AUTO);
    drop(launch().unwrap());
    let paths = SavePaths::game_card(&profile, &open_image(&game));
    let owner = paths.data.with_extension("owner");
    let binding = fs::read(&owner).unwrap();
    let bytes = fs::read(&paths.data).unwrap();
    let history = paths.data.with_added_extension("previous");
    fs::create_dir(&history).unwrap();
    let source = history.join(pinch64_host::previous_save_name(&bytes));
    fs::rename(&paths.data, &source).unwrap();
    assert!(matches!(launch(), Err(Problem::GameCardUnavailable)));
    assert_eq!(import_card(&profile, &source), Ok(5));
    assert_eq!(fs::read(&owner).unwrap(), binding);
    assert_eq!(fs::read(&source).unwrap(), bytes);
    let (session, progress) = launch().unwrap();
    assert_eq!(progress.cards(), [5, 0, 0, 0]);
    assert_eq!(session.controller_pak().unwrap().as_slice(), bytes);
    for index in 0..4 {
        assert_eq!(
            fs::read(SavePaths::pak(&profile, index).data).unwrap(),
            pinch64_host::new_controller_pak(index as u64 + 1).as_slice()
        );
    }
}

#[test]
fn only_a_safe_generation_in_the_bound_cards_own_history_can_restore_it() {
    let root = scratch("retained-owner");
    let profile = root.0.join("profile");
    let game = root.0.join("image.z64");
    fs::write(&game, cartridge_bytes(0)).unwrap();
    drop(boot(&game, &profile, LaunchHardware::default(), AUTO).unwrap());
    let paths = SavePaths::game_card(&profile, &open_image(&game));
    let owner = paths.data.with_extension("owner");
    let binding = fs::read(&owner).unwrap();
    let bytes = fs::read(&paths.data).unwrap();
    let history = paths.data.with_added_extension("previous");
    let retain = |folder: &Path, card: &[u8]| {
        fs::create_dir_all(folder).unwrap();
        let path = folder.join(pinch64_host::previous_save_name(card));
        fs::write(&path, card).unwrap();
        path
    };
    let source = retain(&history, &bytes);
    fs::remove_file(&paths.data).unwrap();
    let other = root.0.join("other").join(history.file_name().unwrap());
    assert_eq!(import_card(&profile, &retain(&other, &bytes)), Ok(1));
    assert!(!paths.data.exists());
    let lock = paths.open_lock().unwrap();
    assert_eq!(import_card(&profile, &source), Ok(2));
    drop(lock);
    assert!(!paths.data.exists());
    fs::remove_file(&owner).unwrap();
    assert_eq!(import_card(&profile, &source), Ok(3));
    assert!(!owner.exists());
    fs::write(&owner, &binding).unwrap();
    let unrelated = pinch64_host::new_controller_pak(73);
    assert_eq!(
        import_card(&profile, &retain(&history, unrelated.as_slice())),
        Ok(4)
    );
    assert!(!paths.data.exists());
    let mut damaged = bytes.clone();
    damaged[0x60] ^= 1;
    assert_eq!(
        import_card(&profile, &retain(&history, &damaged)),
        Err(ImportError::Full)
    );
    assert!(!paths.data.exists());
    fs::write(&paths.data, []).unwrap();
    assert_eq!(import_card(&profile, &source), Err(ImportError::Full));
    assert_eq!(fs::metadata(&paths.data).unwrap().len(), 0);
    assert_eq!(fs::read(owner).unwrap(), binding);
}
