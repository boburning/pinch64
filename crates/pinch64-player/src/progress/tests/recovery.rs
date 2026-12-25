// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;

const STORED: [u8; 512] = [0x25; 512];
const SELECTED: [u8; 512] = [0x87; 512];

struct Occupied {
    _scratch: Scratch,
    game: PathBuf,
    profile: PathBuf,
    image: CartridgeImage,
    paths: SavePaths,
    source: PathBuf,
}

impl Occupied {
    fn new(label: &str) -> Self {
        let scratch = scratch(label);
        let game = scratch.0.join("game.z64");
        let profile = scratch.0.join("profile");
        fs::write(&game, cartridge_bytes(0x10)).unwrap();
        let image = open_image(&game);
        let paths = SavePaths::cartridge(&profile, &image);
        fs::create_dir_all(paths.data.parent().unwrap()).unwrap();
        fs::write(&paths.data, STORED).unwrap();
        let copy = scratch.0.join("Pinch64-copy-1");
        fs::create_dir(&copy).unwrap();
        let source = copy.join(paths.data.file_name().unwrap());
        fs::write(&source, SELECTED).unwrap();
        receipt::publish(
            &copy,
            std::iter::once((source.as_path(), SELECTED.as_slice())),
        )
        .unwrap();
        Self {
            _scratch: scratch,
            game,
            profile,
            image,
            paths,
            source,
        }
    }

    fn recover(&self, confirmed: Option<&Replacement>) -> Result<(), RecoveryError> {
        recover_cartridge(
            &self.profile,
            &self.game,
            &self.image,
            &self.source,
            confirmed,
        )
    }

    fn prompt(&self) -> Replacement {
        let Err(RecoveryError::Confirm(choice)) = self.recover(None) else {
            panic!("expected an explicit replacement choice");
        };
        choice
    }

    fn previous(&self, bytes: &[u8]) -> PathBuf {
        self.paths
            .data
            .with_added_extension("previous")
            .join(pinch64_host::previous_save_name(bytes))
    }
}

#[test]
fn confirmation_never_authorizes_a_different_or_missing_destination() {
    let save = Occupied::new("recovery-changed");
    let choice = save.prompt();
    assert_eq!(fs::read(&save.paths.data).unwrap(), STORED);
    assert!(!has_history(&save.paths.data).unwrap());

    let competitor = [0x32; 512];
    fs::write(&save.paths.data, competitor).unwrap();
    assert_eq!(save.recover(Some(&choice)), Err(RecoveryError::Changed));
    assert_eq!(fs::read(&save.paths.data).unwrap(), competitor);
    fs::remove_file(&save.paths.data).unwrap();
    assert_eq!(save.recover(Some(&choice)), Err(RecoveryError::Changed));
    assert!(!save.paths.data.exists());
    assert!(!has_history(&save.paths.data).unwrap());

    fs::write(&save.paths.data, competitor).unwrap();
    save.recover(Some(&save.prompt())).unwrap();
    assert_eq!(fs::read(&save.source).unwrap(), SELECTED);
    assert_eq!(fs::read(&save.paths.data).unwrap(), SELECTED);
    assert_eq!(fs::read(save.previous(&competitor)).unwrap(), competitor);
}

#[test]
fn verified_export_retains_short_cartridge_progress_after_fresh_confirmation() {
    let save = Occupied::new("recovery-short-export");
    let intact = save.prompt();
    fs::write(&save.paths.data, b"short").unwrap();
    assert_eq!(save.recover(Some(&intact)), Err(RecoveryError::Changed));
    let short = save.prompt();
    assert!(short.incomplete());
    assert_eq!(fs::read(&save.paths.data).unwrap(), b"short");
    assert!(!has_history(&save.paths.data).unwrap());

    let competitor = b"other";
    fs::write(&save.paths.data, competitor).unwrap();
    assert_eq!(save.recover(Some(&short)), Err(RecoveryError::Changed));
    let current = save.prompt();
    let receipt = save.source.with_file_name("complete.sha256");
    let receipt_bytes = fs::read(&receipt).unwrap();
    let legacy = save.source.with_file_name("complete");
    fs::remove_file(&receipt).unwrap();
    fs::write(&legacy, []).unwrap();
    assert_eq!(save.recover(Some(&current)), Err(RecoveryError::Changed));
    assert_eq!(save.recover(None), Err(RecoveryError::Occupied));
    assert_eq!(fs::read(&save.paths.data).unwrap(), competitor);
    assert!(!has_history(&save.paths.data).unwrap());
    fs::remove_file(legacy).unwrap();
    fs::write(&receipt, &receipt_bytes).unwrap();

    save.recover(Some(&save.prompt())).unwrap();
    assert_eq!(fs::read(&save.paths.data).unwrap(), SELECTED);
    assert_eq!(fs::read(save.previous(competitor)).unwrap(), competitor);
    assert_eq!(fs::read(&save.source).unwrap(), SELECTED);
    assert_eq!(fs::read(receipt).unwrap(), receipt_bytes);
}

#[test]
fn short_cartridge_recovery_still_checks_export_contents_and_game() {
    let save = Occupied::new("recovery-short-invalid-export");
    fs::write(&save.paths.data, b"short").unwrap();
    for invalid in [b"short".as_slice(), STORED.as_slice()] {
        fs::write(&save.source, invalid).unwrap();
        assert_eq!(save.recover(None), Err(RecoveryError::Invalid));
        assert_eq!(fs::read(&save.source).unwrap(), invalid);
    }
    fs::write(&save.source, SELECTED).unwrap();

    let other_game = save.game.with_file_name("other.z64");
    let mut bytes = cartridge_bytes(0x10);
    bytes[0x20] ^= 1;
    fs::write(&other_game, bytes).unwrap();
    let image = open_image(&other_game);
    let other = SavePaths::cartridge(&save.profile, &image);
    assert_ne!(other.data, save.paths.data);
    fs::write(&other.data, b"foreign").unwrap();
    assert_eq!(
        recover_cartridge(&save.profile, &other_game, &image, &save.source, None),
        Err(RecoveryError::Invalid)
    );
    assert_eq!(fs::read(&other.data).unwrap(), b"foreign");
    assert_eq!(fs::read(&save.paths.data).unwrap(), b"short");
    assert!(!has_history(&save.paths.data).unwrap());
}

#[test]
fn retained_cartridge_history_recovers_an_empty_destination() {
    let mut save = Occupied::new("recovery-empty-history");
    save.source = save.previous(&SELECTED);
    fs::create_dir(save.source.parent().unwrap()).unwrap();
    fs::write(&save.source, SELECTED).unwrap();
    fs::write(&save.paths.data, []).unwrap();
    let choice = save.prompt();
    assert!(choice.incomplete());
    assert!(fs::read(&save.paths.data).unwrap().is_empty());
    let preserved = save.previous(&[]);
    assert!(!preserved.exists());

    save.recover(Some(&choice)).unwrap();
    assert_eq!(fs::read(&save.source).unwrap(), SELECTED);
    assert!(fs::read(&preserved).unwrap().is_empty());
    save.source = preserved;
    assert_eq!(save.recover(None), Err(RecoveryError::Invalid));
    let (session, _owner) = boot(
        &save.game,
        &save.profile,
        LaunchHardware::default(),
        NO_PAKS,
    )
    .unwrap();
    assert_eq!(session.save(), Some(SELECTED.as_slice()));
}

#[test]
fn confirmation_binds_the_selected_bytes_and_the_complete_receipt() {
    let save = Occupied::new("recovery-copy");
    let choice = save.prompt();
    let receipt = save.source.with_file_name("complete.sha256");
    fs::remove_file(&receipt).unwrap();
    assert_eq!(save.recover(Some(&choice)), Err(RecoveryError::Invalid));
    // A valid new receipt with an additional sibling still describes a
    // different copy, even though the selected bytes match.
    let card = save.source.with_file_name("controller-1.mpk");
    receipt::publish(
        save.source.parent().unwrap(),
        [
            (save.source.as_path(), SELECTED.as_slice()),
            (card.as_path(), &[0; CONTROLLER_PAK_BYTES]),
        ]
        .into_iter(),
    )
    .unwrap();
    assert_eq!(save.recover(Some(&choice)), Err(RecoveryError::Changed));
    fs::remove_file(receipt).unwrap();
    fs::write(save.source.with_file_name("complete"), []).unwrap();
    assert_eq!(save.recover(Some(&choice)), Err(RecoveryError::Changed));

    // Legacy receipts don't bind the bytes. The choice still must.
    let legacy = save.prompt();
    fs::write(&save.source, [0x19; 512]).unwrap();
    assert_eq!(save.recover(Some(&legacy)), Err(RecoveryError::Changed));
    assert_eq!(fs::read(&save.source).unwrap(), [0x19; 512]);
    assert_eq!(fs::read(&save.paths.data).unwrap(), STORED);
    assert!(!has_history(&save.paths.data).unwrap());
}

#[test]
fn confirmation_respects_both_writers_and_requires_a_recoverable_previous_copy() {
    let save = Occupied::new("recovery-locked");
    let choice = save.prompt();
    let profile = save.paths.open_lock().unwrap();
    assert_eq!(save.recover(Some(&choice)), Err(RecoveryError::InUse));
    assert_eq!(
        save.paths.open_lock().unwrap_err().kind(),
        io::ErrorKind::WouldBlock
    );
    drop(profile);
    #[cfg(any(target_os = "linux", windows))]
    {
        let desktop = pinch64_host::lock_save_target(&save.paths.data).unwrap();
        assert_eq!(save.recover(Some(&choice)), Err(RecoveryError::InUse));
        assert_eq!(
            pinch64_host::lock_save_target(&save.paths.data)
                .unwrap_err()
                .kind(),
            io::ErrorKind::WouldBlock
        );
        drop(desktop);
    }
    assert!(!has_history(&save.paths.data).unwrap());
    let previous = save.previous(&STORED);
    fs::create_dir(previous.parent().unwrap()).unwrap();
    fs::write(&previous, b"unrelated").unwrap();
    assert_eq!(save.recover(Some(&choice)), Err(RecoveryError::Storage));
    assert_eq!(fs::read(&previous).unwrap(), b"unrelated");
    assert_eq!(fs::read(&save.source).unwrap(), SELECTED);
    assert_eq!(fs::read(&save.paths.data).unwrap(), STORED);
    fs::remove_file(&previous).unwrap();
    save.recover(Some(&save.prompt())).unwrap();
    assert_eq!(fs::read(&previous).unwrap(), STORED);
    assert_eq!(fs::read(&save.paths.data).unwrap(), SELECTED);
}

#[test]
fn selected_previous_generation_survives_rotation_and_cold_loads() {
    use std::time::{Duration, UNIX_EPOCH};

    let mut save = Occupied::new("recovery-prune");
    save.source = save.previous(&SELECTED);
    fs::create_dir(save.source.parent().unwrap()).unwrap();
    for (index, bytes) in [SELECTED, [1; 512], [2; 512], [3; 512], [4; 512], [5; 512]]
        .iter()
        .enumerate()
    {
        let mut file = File::create_new(save.previous(bytes)).unwrap();
        file.write_all(bytes).unwrap();
        file.set_modified(UNIX_EPOCH + Duration::from_secs(1_000_000_000 + index as u64 * 60))
            .unwrap();
    }

    save.recover(Some(&save.prompt())).unwrap();
    assert_eq!(fs::read(&save.source).unwrap(), SELECTED);
    assert_eq!(fs::read(save.previous(&STORED)).unwrap(), STORED);
    // A wrong choice leaves the latest four others to choose from.
    for byte in 2..=5 {
        assert_eq!(fs::read(save.previous(&[byte; 512])).unwrap(), [byte; 512]);
    }
    assert!(!save.previous(&[1; 512]).exists());
    let (session, _owner) = boot(
        &save.game,
        &save.profile,
        LaunchHardware::default(),
        NO_PAKS,
    )
    .unwrap();
    assert_eq!(session.save(), Some(SELECTED.as_slice()));
}

#[test]
fn identical_bytes_still_need_confirmation_without_rotating_history() {
    let save = Occupied::new("recovery-identical");
    fs::write(&save.paths.data, SELECTED).unwrap();
    save.recover(Some(&save.prompt())).unwrap();
    assert!(!has_history(&save.paths.data).unwrap());
    assert_eq!(fs::read(&save.paths.data).unwrap(), SELECTED);
    assert_eq!(fs::read(&save.source).unwrap(), SELECTED);
}

#[test]
fn destination_aliases_are_refused_even_when_the_bytes_match() {
    let save = Occupied::new("recovery-alias");
    fs::write(&save.paths.data, SELECTED).unwrap();
    let choice = save.prompt();
    fs::remove_file(&save.paths.data).unwrap();
    fs::hard_link(&save.source, &save.paths.data).unwrap();
    assert_eq!(save.recover(Some(&choice)), Err(RecoveryError::Invalid));
    fs::remove_file(&save.paths.data).unwrap();
    fs::write(&save.paths.data, SELECTED).unwrap();
    let card = SavePaths::game_card(&save.profile, &save.image);
    fs::create_dir_all(card.data.parent().unwrap()).unwrap();
    fs::hard_link(&save.paths.data, &card.data).unwrap();
    assert_eq!(save.recover(Some(&choice)), Err(RecoveryError::Storage));
    assert_eq!(fs::read(&card.data).unwrap(), SELECTED);
    assert_eq!(fs::read(&save.source).unwrap(), SELECTED);
    assert!(!has_history(&save.paths.data).unwrap());
}
