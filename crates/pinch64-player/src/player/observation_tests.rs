// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;

#[test]
fn a_slow_observer_gets_only_the_latest_owned_frame_and_sees_retirement_once() {
    let (posted, wake) = mpsc::channel();
    let mut player = Player::new(move || posted.send(()).unwrap()).unwrap();
    {
        let mut out = player.exchange.output.lock().unwrap();
        out.phase = Phase::Paused;
        for field in 1..=3 {
            out.fields = field;
            let image = pinch64_host::Scanout {
                width: 1,
                height: 1,
                rgba: vec![[field as u8, 10, 20, 255]],
            };
            out.pictures
                .submit(&player.exchange, field, Some(image.into()), false);
        }
    }
    wake.recv_timeout(Duration::from_secs(5)).unwrap();
    let first = player.observe(false);
    let FrameUpdate::Replace(frame) = first.frame else {
        panic!("latest image missing")
    };
    assert_eq!(first.revision.field, 3);
    assert_eq!(frame.field, 3);
    assert!(matches!(
        player.observe(false).frame,
        FrameUpdate::Unchanged
    ));
    {
        let mut out = player.exchange.output.lock().unwrap();
        out.timeline += 1;
        out.pictures.clear();
    }
    let next = player.observe(false);
    assert_ne!(first.revision.timeline, next.revision.timeline);
    assert!(matches!(next.frame, FrameUpdate::Clear));
    assert!(matches!(
        player.observe(false).frame,
        FrameUpdate::Unchanged
    ));
    assert_eq!(frame.pixels, [[3, 10, 20, 255]]);
}

#[test]
fn rejected_requests_do_not_replace_a_completed_result_or_consume_a_revision() {
    let _devices = crate::player::DESKTOP_IO_TEST.lock().unwrap();
    let (send, wakes) = mpsc::channel();
    let mut player = Player::new(move || {
        let _ = send.send(());
    })
    .unwrap();
    assert!(!player.request(Action::Pause));
    assert!(player.request(Action::RecoverCard {
        profile: PathBuf::new(),
        source: PathBuf::new(),
    }));
    // No video field or timer is needed to observe a failed operation.
    wakes.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(!player.request(Action::ConfirmRecovery { request: 1 }));
    let after = player.observe(false);
    assert_eq!(after.revision.request, 1);
    assert_eq!(after.pending, Pending::None);
    assert_eq!(after.recovery, Recovery::Invalid);
    assert_eq!(player.observe(false).recovery, Recovery::Invalid);
    assert!(wakes.try_recv().is_err());
}

#[test]
fn archive_labels_survive_cancel_and_invalid_rows_never_start_work() {
    let mut player = Player::new(|| {}).unwrap();
    {
        let mut out = player.exchange.output.lock().unwrap();
        out.pending = Pending::Choosing;
        out.archive_labels = Arc::from([String::from("one"), String::from("two")]);
    }
    let choosing = player.observe(false);
    assert!(!player.request(Action::Select {
        request: 0,
        index: 2
    }));
    assert!(!player.request(Action::Select {
        request: 0,
        index: usize::MAX
    }));
    assert!(!player.request(Action::Select {
        request: 1,
        index: 0
    }));
    let same = player.observe(false);
    assert_eq!(choosing.revision, same.revision);
    assert!(Arc::ptr_eq(&choosing.archive_labels, &same.archive_labels));
    assert!(player.cancel_open());
    drop(player);
    assert_eq!(&*choosing.archive_labels, ["one", "two"]);
}

#[test]
fn a_home_action_reports_worker_failure_before_the_completion_wake_returns() {
    let (notify, pending) = mpsc::channel();
    let (release, resume) = mpsc::channel();
    let mut player = Player::spawn(move |exchange, requests| {
        assert!(matches!(requests.recv(), Ok(Action::CreateCard { .. })));
        assert_eq!(exchange.observation().pending, Pending::InstallingCards);
        // Hold the worker inside the wake. The UI cannot rely on an already
        // finished thread or a second poll from the gameplay device timer.
        let wake = move || {
            let _ = notify.send(());
            let _ = resume.recv_timeout(Duration::from_secs(5));
        };
        let _completed = Completed {
            exchange,
            wake: &wake,
        };
        panic!("failed outside the observation lock");
    })
    .unwrap();
    assert!(player.request(Action::CreateCard {
        profile: PathBuf::new(),
    }));
    pending.recv_timeout(Duration::from_secs(5)).unwrap();
    let view = player.observe(false);
    assert!(!player.worker.as_ref().unwrap().is_finished());
    release.send(()).unwrap();
    assert!(player.finish().is_err());
    assert_eq!(view.problem, Problem::Worker);
    assert_eq!(view.pending, Pending::None);
}

#[test]
fn failed_end_survives_a_missed_wakeup_and_fails_the_join() {
    for observe in [true, false] {
        let (notify, pending) = mpsc::channel();
        let mut player = Player::spawn(move |exchange, requests| {
            assert!(matches!(requests.recv(), Ok(Action::Return { .. })));
            let mut output = exchange.output.lock().unwrap();
            assert_eq!(output.pending, Pending::Returning);
            // A partial publication must not be interpreted as a successful End.
            output.phase = Phase::Home;
            notify.send(()).unwrap();
            panic!("session failed while ending");
        })
        .unwrap();
        player.exchange.output.lock().unwrap().phase = Phase::Paused;
        assert!(player.request(Action::Return {
            discard_programming: false
        }));
        pending.recv_timeout(Duration::from_secs(5)).unwrap();
        if observe {
            let failed = player.observe(false);
            assert_eq!(failed.problem, Problem::Worker);
            assert_eq!(failed.pending, Pending::None);
            assert!(matches!(failed.frame, FrameUpdate::Clear));
            assert_eq!(player.observe(false).problem, Problem::Worker);
            assert!(!player.request(Action::Pause));
        }
        assert!(player.finish().is_err());
    }
}

#[test]
fn failed_progress_flush_is_returned_even_without_a_window() {
    let player = Player::spawn(|_, requests| {
        assert!(requests.recv().is_err());
        Err(std::io::Error::other("flush failed"))
    })
    .unwrap();
    assert_eq!(player.finish().unwrap_err().to_string(), "flush failed");
}

#[test]
fn startup_wait_belongs_to_the_accepted_request_and_ends_at_shutdown() {
    #[derive(Clone, Copy)]
    enum Release {
        Ready,
        Cancel,
        Shutdown,
    }

    let _devices = DESKTOP_IO_TEST.lock().unwrap();
    for release in [Release::Ready, Release::Cancel, Release::Shutdown] {
        let (waiting, prepared) = mpsc::channel();
        let (released, done) = mpsc::channel();
        let limit = Duration::from_secs(10);
        let mut player = Player::spawn(move |exchange, requests| {
            let Action::Open(request) = requests.recv().unwrap() else {
                panic!("expected open");
            };
            let Start::Chosen(_, Some(ready)) = request.start else {
                panic!("positional launch missed the startup wait");
            };
            assert_eq!(ready.try_recv(), Err(mpsc::TryRecvError::Empty));
            waiting.send(()).unwrap();
            assert_eq!(
                ready.recv_timeout(limit),
                Err(mpsc::RecvTimeoutError::Disconnected)
            );
            released
                .send(exchange.cancel_open.load(Ordering::Relaxed))
                .unwrap();
            Ok(())
        })
        .unwrap();
        let open = |player: &mut Player| {
            player.open_as_chosen("game".into(), None, "profile".into(), true)
        };
        assert!(open(&mut player));
        prepared.recv_timeout(limit).unwrap();
        assert_eq!(player.observe(false).pending, Pending::Opening);
        assert!(!open(&mut player));
        match release {
            Release::Ready => {
                player.window_ready();
                player.window_ready();
            }
            Release::Cancel => assert!(player.cancel_open()),
            Release::Shutdown => player.stop().unwrap(),
        }
        assert_eq!(
            done.recv_timeout(limit).unwrap(),
            !matches!(release, Release::Ready)
        );
        player.finish().unwrap();
    }
}

#[test]
fn ordinary_and_paused_starts_need_no_window() {
    let _devices = DESKTOP_IO_TEST.lock().unwrap();
    for paused in [false, true] {
        let mut player = Player::spawn(move |_, requests| {
            let Action::Open(request) = requests.recv().unwrap() else {
                panic!("expected open");
            };
            assert!(matches!(
                (paused, request.start),
                (true, Start::Paused) | (false, Start::Play)
            ));
            Ok(())
        })
        .unwrap();
        assert!(player.open("game".into(), "profile".into(), paused, false));
        player.finish().unwrap();
    }
    let mut player = Player::spawn(move |_, requests| {
        let Action::Open(request) = requests.recv().unwrap() else {
            panic!("expected open");
        };
        assert!(matches!(request.start, Start::Chosen(_, None)));
        Ok(())
    })
    .unwrap();
    assert!(player.open_as_chosen("game".into(), None, "profile".into(), false));
    player.finish().unwrap();
}

#[test]
fn unreadable_startup_game_finishes_before_window_ready() {
    let _devices = DESKTOP_IO_TEST.lock().unwrap();
    let (send, wakes) = mpsc::channel();
    let mut player = Player::new(move || {
        let _ = send.send(());
    })
    .unwrap();
    assert!(player.open_as_chosen(PathBuf::new(), None, PathBuf::new(), true));
    wakes.recv_timeout(Duration::from_secs(5)).unwrap();
    let failed = player.observe(false);
    assert_eq!(failed.phase, Phase::Home);
    assert_eq!(failed.problem, Problem::ReadGame);
    assert_eq!(failed.pending, Pending::None);
    // Another open remains independent, even before the late redraw.
    assert!(player.open(PathBuf::new(), PathBuf::new(), false, false));
    player.window_ready();
    wakes.recv_timeout(Duration::from_secs(5)).unwrap();
    let next = player.observe(false);
    assert_eq!(next.revision.request, 2);
    assert_eq!(next.problem, Problem::ReadGame);
    player.finish().unwrap();
}

#[test]
fn a_patch_that_can_not_be_used_starts_nothing() {
    let _devices = DESKTOP_IO_TEST.lock().unwrap();
    let fixtures =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../pinch64-headless/tests/fixtures");
    let patch = fixtures.join("libdragon-overlay/patched.bps");
    let game = fixtures.join("libdragon-overlay/overlay.z64");
    let other = fixtures.join("libdragon-crash/crash.z64");
    let directory = tempfile::tempdir().unwrap();
    let profile = directory.path().join("profile");
    let (send, wakes) = mpsc::channel();
    let mut player = Player::new(move || {
        let _ = send.send(());
    })
    .unwrap();
    for (game, patch, problem) in [
        (&other, &patch, Problem::OtherPatch),
        (&game, &game, Problem::ReadPatch),
        (
            &game,
            &directory.path().join("gone.bps"),
            Problem::ReadPatch,
        ),
        (
            &directory.path().join("gone.z64"),
            &patch,
            Problem::ReadGame,
        ),
    ] {
        assert!(player.open_with(game.clone(), AddOn::Patch(patch.clone()), profile.clone(),));
        wakes.recv_timeout(Duration::from_secs(5)).unwrap();
        let view = player.observe(false);
        assert_eq!((view.phase, view.pending), (Phase::Home, Pending::None));
        assert_eq!(view.problem, problem);
    }
    assert!(!profile.exists());

    // The patched game asks for its own save. The original stays known by
    // its own digest, so a list can find its file again.
    let hex = |digest: [u8; 32]| digest.map(|byte| format!("{byte:02x}")).concat();
    const ORIGINAL: &str = "bdb794689cbcd3bd1b7767745ddd1195167eab708e82260595f18dde954d87a7";
    const PATCHED: &str = "a527865b0c2ef69f5c83890067ff77821ac9266354f570730bd915a753efd8fe";
    std::fs::create_dir_all(profile.join("saves")).unwrap();
    std::fs::write(profile.join(format!("saves/{PATCHED}.sav")), b"short").unwrap();
    assert!(player.open_with(game.clone(), AddOn::Patch(patch), profile));
    wakes.recv_timeout(Duration::from_secs(5)).unwrap();
    let view = player.observe(false);
    assert_eq!(view.problem, Problem::SaveSize);
    assert_eq!(hex(view.source_digest), ORIGINAL);
    assert_eq!(hex(view.save_digest), PATCHED);
    player.finish().unwrap();
}

#[test]
fn a_game_with_changed_boot_code_gets_as_far_as_its_save() {
    let _devices = DESKTOP_IO_TEST.lock().unwrap();
    let directory = tempfile::tempdir().unwrap();
    let mut bytes = crate::guest::rom(vec![0x1000_ffff, 0]);
    bytes[0x3c..0x40].copy_from_slice(b"ED\0\x10"); // a 512-byte EEPROM
    // After the end of the IPL3's code.
    bytes[0xf80] ^= 1;
    let game = directory.path().join("hack.z64");
    std::fs::write(&game, &bytes).unwrap();
    let image = pinch64_core::CartridgeImage::from_bytes(bytes).unwrap();
    let saves = directory.path().join("profile/saves");
    std::fs::create_dir_all(&saves).unwrap();
    let digest = pinch64_host::sha256_hex(image.bytes());
    std::fs::write(saves.join(format!("{digest}.sav")), b"short").unwrap();
    let (send, wakes) = mpsc::channel();
    let mut player = Player::new(move || {
        let _ = send.send(());
    })
    .unwrap();
    assert!(player.open(game, directory.path().join("profile"), false, false));
    wakes.recv_timeout(Duration::from_secs(5)).unwrap();
    // The save on file is what stops it, under the game's own digest.
    let view = player.observe(false);
    assert_eq!(view.problem, Problem::SaveSize);
    assert_eq!(view.save_digest, image.sha256());
    player.finish().unwrap();
}

#[test]
fn a_save_imported_with_a_patch_belongs_to_the_patched_game() {
    use std::fs;
    use std::io::Write as _;

    let _devices = DESKTOP_IO_TEST.lock().unwrap();
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../pinch64-headless/tests/fixtures");
    let game = fixtures.join("libdragon-overlay/overlay.z64");
    let other = fixtures.join("libdragon-crash/crash.z64");
    let good = fs::read(fixtures.join("libdragon-overlay/patched.bps")).unwrap();
    // For the same game, but it makes a different image.
    let different = fs::read(fixtures.join("libdragon-overlay/flips.bps")).unwrap();
    let directory = tempfile::tempdir().unwrap();
    let profile = directory.path().join("profile");
    let patch = directory.path().join("translation.bps");
    fs::write(&patch, &good).unwrap();
    // The patched game has a 512-byte EEPROM and the original has no save.
    let source = directory.path().join("played elsewhere.eep");
    let played = |byte| {
        fs::write(&source, [byte; 512]).unwrap();
        vec![byte; 512]
    };
    let mut writer =
        zip::ZipWriter::new(fs::File::create(directory.path().join("two.zip")).unwrap());
    for (name, file) in [("a.z64", &other), ("b.z64", &game)] {
        writer
            .start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        writer.write_all(&fs::read(file).unwrap()).unwrap();
    }
    writer.finish().unwrap();
    let archive = directory.path().join("two.zip");

    let (send, wakes) = mpsc::channel();
    let mut player = Player::new(move || {
        let _ = send.send(());
    })
    .unwrap();
    let complete = |player: &mut Player| {
        wakes.recv_timeout(Duration::from_secs(5)).unwrap();
        player.observe(false)
    };
    let import = |player: &mut Player, game: &Path, patch: Option<&Path>| {
        assert!(player.import_save(
            source.clone(),
            game.to_owned(),
            patch.map(Path::to_owned),
            profile.clone(),
        ));
        complete(player)
    };

    let first = played(0x11);
    let gone = directory.path().join("gone.bps");
    for (game, patch, problem) in [
        (&other, &patch, Problem::OtherPatch),
        (&game, &game, Problem::ReadPatch),
        (&game, &gone, Problem::ReadPatch),
    ] {
        let view = import(&mut player, game, Some(patch));
        assert_eq!((view.phase, view.pending), (Phase::Home, Pending::None));
        assert_eq!((view.problem, view.recovery), (problem, Recovery::None));
    }
    // The save fits only what the patch makes of the game.
    assert_eq!(import(&mut player, &game, None).recovery, Recovery::Invalid);
    assert!(!profile.exists());

    let view = import(&mut player, &game, Some(&patch));
    assert_eq!(view.recovery, Recovery::Imported);
    assert_eq!((view.phase, view.pending), (Phase::Home, Pending::None));
    let saves = profile.join("saves");
    let own = saves.join("a527865b0c2ef69f5c83890067ff77821ac9266354f570730bd915a753efd8fe.sav");
    let original =
        saves.join("bdb794689cbcd3bd1b7767745ddd1195167eab708e82260595f18dde954d87a7.sav");
    assert_eq!(fs::read(&own).unwrap(), first);
    assert!(!original.exists());
    fs::write(&original, b"the original's").unwrap();

    // Another save waits for a review, and the patch has to make the same
    // game again when it is confirmed.
    let second = played(0x22);
    let review = |player: &mut Player| {
        let view = import(player, &archive, Some(&patch));
        assert_eq!(view.pending, Pending::Choosing);
        assert!(player.request(Action::Select {
            request: view.revision.request,
            index: 1,
        }));
        let view = complete(player);
        assert_eq!(view.pending, Pending::ConfirmingRecovery);
        assert_eq!(
            view.recovery_paths.unwrap().destination,
            fs::canonicalize(&own).unwrap()
        );
        view.revision.request
    };
    let request = review(&mut player);
    fs::write(&patch, &different).unwrap();
    assert!(player.request(Action::ConfirmRecovery { request }));
    assert_eq!(complete(&mut player).recovery, Recovery::Changed);
    assert_eq!(fs::read(&own).unwrap(), first);

    fs::write(&patch, &good).unwrap();
    let request = review(&mut player);
    fs::remove_file(&patch).unwrap();
    assert!(player.request(Action::ConfirmRecovery { request }));
    assert_eq!(complete(&mut player).recovery, Recovery::Changed);
    assert_eq!(fs::read(&own).unwrap(), first);

    fs::write(&patch, &good).unwrap();
    let request = review(&mut player);
    assert!(player.request(Action::ConfirmRecovery { request }));
    assert_eq!(complete(&mut player).recovery, Recovery::Imported);
    assert_eq!(fs::read(&own).unwrap(), second);
    assert_eq!(fs::read(&original).unwrap(), b"the original's");
    player.finish().unwrap();
}

#[test]
fn cheats_that_can_not_be_used_start_nothing() {
    let _devices = DESKTOP_IO_TEST.lock().unwrap();
    let game = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../pinch64-headless/tests/fixtures/libdragon-overlay/overlay.z64");
    let directory = tempfile::tempdir().unwrap();
    let profile = directory.path().join("profile");
    let file = directory.path().join("cheats.txt");
    let (send, wakes) = mpsc::channel();
    let mut player = Player::new(move || {
        let _ = send.send(());
    })
    .unwrap();
    let mut open = |codes: Option<&[u8]>| {
        match codes {
            Some(codes) => std::fs::write(&file, codes).unwrap(),
            None => std::fs::remove_file(&file).unwrap(),
        }
        let add_on = AddOn::Cheats {
            file: file.clone(),
            on: None,
            patch: None,
        };
        assert!(player.open_with(game.clone(), add_on, profile.clone()));
        wakes.recv_timeout(Duration::from_secs(5)).unwrap();
        let view = player.observe(false);
        assert_eq!((view.phase, view.pending), (Phase::Home, Pending::None));
        assert!(view.cheats.is_none());
        view
    };
    let long = vec![b'#'; CHEATS_LIMIT + 1];
    for (codes, problem) in [
        (
            Some(&b"80001000 0001\n\nnot a code"[..]),
            Problem::CheatLine(3),
        ),
        (Some(b"D0001000 0001"), Problem::CheatLine(1)),
        (Some(b"# only a comment"), Problem::ReadCheats),
        (Some(&long), Problem::ReadCheats),
        (
            Some(b"cartridge NZZZ 00\n80001000 0001"),
            Problem::OtherCheats,
        ),
        (None, Problem::ReadCheats),
    ] {
        assert_eq!(open(codes).problem, problem);
    }
    assert!(!profile.exists());

    // A byte order mark, Windows line ends and a comment in another
    // encoding are fine: these codes get as far as the game's saves.
    let codes = b"\xef\xbb\xbf80001000 0001\r\n# vies infinies \xe9\r\n";
    let digest = CartridgeImage::from_bytes(std::fs::read(&game).unwrap())
        .unwrap()
        .sha256();
    let hex = digest.map(|byte| format!("{byte:02x}")).concat();
    let ordinary = profile.join(format!("saves/{hex}.sav"));
    let own = profile.join(format!("cheats/{hex}/saves/{hex}.sav"));
    for (save, problem) in [(&own, Problem::CheatSaves), (&ordinary, Problem::CheatCopy)] {
        std::fs::create_dir_all(save.parent().unwrap()).unwrap();
        std::fs::write(save, b"short").unwrap();
        assert_eq!(open(Some(codes)).problem, problem);
    }
    player.finish().unwrap();
}

#[test]
fn cheats_for_a_patched_game_use_its_own_saves() {
    let _devices = DESKTOP_IO_TEST.lock().unwrap();
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../pinch64-headless/tests/fixtures/libdragon-overlay");
    const PATCHED: &str = "a527865b0c2ef69f5c83890067ff77821ac9266354f570730bd915a753efd8fe";
    let directory = tempfile::tempdir().unwrap();
    let profile = directory.path().join("profile");
    let file = directory.path().join("cheats.txt");
    // These codes are for what the patch makes, not for the game itself.
    let codes = format!("cartridge sha256 {PATCHED}\n80001000 0001\n");
    std::fs::write(&file, codes).unwrap();
    let (send, wakes) = mpsc::channel();
    let mut player = Player::new(move || {
        let _ = send.send(());
    })
    .unwrap();
    let mut open = |patch: Option<&str>| {
        let add_on = AddOn::Cheats {
            file: file.clone(),
            on: None,
            patch: patch.map(|patch| fixtures.join(patch)),
        };
        assert!(player.open_with(fixtures.join("overlay.z64"), add_on, profile.clone()));
        wakes.recv_timeout(Duration::from_secs(5)).unwrap();
        let view = player.observe(false);
        assert_eq!((view.phase, view.pending), (Phase::Home, Pending::None));
        view.problem
    };
    assert_eq!(open(None), Problem::OtherCheats);
    assert_eq!(open(Some("flips.bps")), Problem::OtherCheats);
    assert_eq!(open(Some("overlay.z64")), Problem::ReadPatch);
    assert!(!profile.exists());
    // The copies come from the patched game's saves, and stay its own.
    let save = format!("saves/{PATCHED}.sav");
    let own = profile.join("cheats").join(PATCHED).join(&save);
    for (save, problem) in [
        (profile.join(&save), Problem::CheatCopy),
        (own, Problem::CheatSaves),
    ] {
        std::fs::create_dir_all(save.parent().unwrap()).unwrap();
        std::fs::write(save, b"short").unwrap();
        assert_eq!(open(Some("patched.bps")), problem);
    }
    player.finish().unwrap();
}
