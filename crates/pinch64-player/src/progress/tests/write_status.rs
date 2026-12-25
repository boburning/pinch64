// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;

#[test]
fn failed_media_report_each_cause_and_keep_the_first_write_error() {
    use io::ErrorKind::{PermissionDenied, StorageFull};

    let mut failure = SyncFailure::default();
    failure.record(0, io::Error::from(PermissionDenied).into());
    failure.record(1, io::Error::from(StorageFull).into());
    failure.record(2, io::Error::from(StorageFull).into());
    failure.record(3, FileFailure::Conflict);
    failure.record(
        4,
        FileFailure::Write(WriteStateError::DirectorySync(StorageFull.into())),
    );

    assert_eq!(failure.conflicts, 0b01000);
    assert_eq!(
        failure.status,
        WriteStatus {
            full: 0b00110,
            unconfirmed: 0b10000,
            other: 0b00001,
        }
    );
    assert!(matches!(
        failure.write,
        Some(WriteStateError::BeforeReplacement(error)) if error.kind() == PermissionDenied
    ));
}

#[test]
fn only_running_out_of_space_before_replacement_delays_a_retry() {
    use io::ErrorKind::{PermissionDenied, StorageFull};

    let full = FileFailure::from(io::Error::from(StorageFull));
    assert_eq!(full.retry_delay(), Some(Duration::from_secs(1)));
    for failure in [
        FileFailure::Conflict,
        FileFailure::WaitingForSpace,
        FileFailure::from(io::Error::from(PermissionDenied)),
        FileFailure::Write(WriteStateError::DirectorySync(StorageFull.into())),
    ] {
        assert_eq!(failure.retry_delay(), None);
    }
}

// Place a pending retry well in the future. Tests move the deadline
// instead of sleeping or relying on a file operation to finish in time.
fn waiting(file: &mut SaveFile) {
    file.retry_sync = true;
    file.retry_at = Some(Instant::now() + Duration::from_secs(3600));
}

#[test]
fn full_save_keeps_its_warning_while_a_card_writes_and_retries_the_latest_bytes() {
    let root = scratch("full-save");
    let game = root.0.join("game.z64");
    fs::write(&game, cartridge_bytes(0x30)).unwrap();
    let profile = root.0.join("profile");
    let (mut session, mut progress) =
        boot(&game, &profile, LaunchHardware::default(), FIRST_PAK).unwrap();
    let cartridge = progress.cartridge.as_mut().unwrap();
    let save = cartridge.path.clone();
    let card = profile.join("paks/controller-1.mpk");
    waiting(cartridge);
    let at = cartridge.retry_at;
    for byte in [1, 2] {
        let pak = [byte + 10; CONTROLLER_PAK_BYTES];
        session
            .reset_with_media(
                Some(vec![byte; 32768].into_boxed_slice()),
                Some(Accessory::ControllerPak(Box::new(pak))),
            )
            .unwrap();
        let pending = progress.sync(&session).unwrap_err();
        assert!(pending.blocks());
        assert_eq!(pending.status.full, 1);
        assert!(pending.write.is_none());
        assert!(!save.exists());
        assert_eq!(progress.cartridge.as_ref().unwrap().retry_at, at);
        assert_eq!(fs::read(&card).unwrap(), pak);
    }

    progress.cartridge.as_mut().unwrap().retry_at = Some(Instant::now());
    progress.sync(&session).unwrap();
    assert_eq!(fs::read(&save).unwrap(), vec![2; 32768]);
    assert!(progress.cartridge.as_ref().unwrap().retry_at.is_none());
    session
        .reset_with_save(vec![3; 32768].into_boxed_slice())
        .unwrap();
    progress.sync(&session).unwrap();
    assert_eq!(fs::read(save).unwrap(), vec![3; 32768]);
}

#[test]
fn closing_rechecks_a_full_card_immediately_and_preserves_an_external_edit() {
    let root = scratch("full-card");
    let game = root.0.join("game.z64");
    fs::write(&game, cartridge_bytes(0x30)).unwrap();
    let (mut session, mut progress) = boot(
        &game,
        &root.0.join("profile"),
        LaunchHardware::default(),
        FIRST_PAK,
    )
    .unwrap();
    let card = &mut progress.controller_paks[0].as_mut().unwrap().file;
    let path = card.path.clone();
    waiting(card);
    let latest = [0x42; CONTROLLER_PAK_BYTES];
    session
        .reset_with_media(
            Some(vec![0x57; 32768].into_boxed_slice()),
            Some(Accessory::ControllerPak(Box::new(latest))),
        )
        .unwrap();
    let pending = progress.sync(&session).unwrap_err();
    assert!(pending.blocks());
    assert_eq!(pending.status.full, 1 << 1);
    assert_eq!(
        fs::read(&progress.cartridge.as_ref().unwrap().path).unwrap(),
        vec![0x57; 32768]
    );
    assert!(!path.exists());

    fs::write(&path, b"external").unwrap();
    let conflict = progress.sync_closing(&session).unwrap_err();
    assert_eq!(conflict.conflicts, 1 << 1);
    assert_eq!(conflict.status, WriteStatus::default());
    assert_eq!(fs::read(&path).unwrap(), b"external");
    fs::remove_file(&path).unwrap();
    progress.sync(&session).unwrap();
    assert_eq!(fs::read(path).unwrap(), latest);
}

#[test]
fn a_clock_waiting_for_space_does_not_block_play_and_close_tries_again() {
    let root = scratch("full-clock");
    let (game, profile) = clock_game(&root);
    let (session, mut progress) =
        boot(&game, &profile, LaunchHardware::default(), NO_PAKS).unwrap();
    let clock = progress.clock.as_mut().unwrap();
    let path = clock.path.clone();
    waiting(clock);
    let pending = progress.sync(&session).unwrap_err();
    assert_eq!(pending.status.full, 1 << CLOCK_SLOT);
    assert!(!pending.blocks());
    assert!(!path.exists());
    progress.sync_closing(&session).unwrap();
    assert_eq!(fs::read(path).unwrap().len(), CLOCK_FILE_BYTES);
}
