// SPDX-License-Identifier: GPL-3.0-or-later

use super::{End, Game, GameCard, guest, pictures::Picture};
use pinch64_host::{Accessory, SaveLock, Scanout, previous_save_name, sha256_hex};
use std::fs;

// An authored program with a header ID for which the launch policy
// needs both a 32 KiB SRAM board and a Controller Pak.
fn counters() -> Vec<u8> {
    let mut code = guest::count_sram(0xc00);
    code.extend(guest::count_pak(0, 0xe00, 0xf00));
    code.extend(guest::vi_ntsc(guest::probe::FB));
    code.extend([0x1000_ffff, 0]); // idle
    assert!(0x400 + 4 * code.len() <= 0xc00);
    code.resize((0xe00 - 0x400) / 4, 0);
    code.extend(guest::pak_counter_frames(0));
    let mut rom = guest::rom(code);
    rom[0x3b..0x40].copy_from_slice(b"NP4E\0");
    rom
}

#[test]
fn both_counters_survive_a_cold_boot_in_a_different_byte_order() {
    let dir = tempfile::tempdir().unwrap();
    let mut rom = counters();
    let base = dir.path().join(sha256_hex(&rom));
    let mut first_id = None;
    for boot in [0u32, 1] {
        let mut game = Game::open(dir.path(), rom.clone()).unwrap();
        let pak = game.session.controller_pak().expect("port 1 card");
        assert_eq!(pak[0x7fe0], boot as u8);
        let prior = pak.to_vec();
        let id = pak[0x20..0x40].to_vec();
        assert_ne!(id[8..16], [0; 8]);
        assert_eq!(*first_id.get_or_insert_with(|| id.clone()), id);
        game.run().unwrap();
        assert_eq!(
            game.session.controller_pak().unwrap()[0x7fe0],
            boot as u8 + 1
        );
        assert_eq!(game.session.save().unwrap()[..4], boot.to_be_bytes());
        game.pause();
        assert_eq!(game.prepare_end().unwrap(), End::Ready);
        game.recheck_end(End::Ready, true).unwrap();
        drop(game);
        let card = fs::read(base.with_extension("mpk")).unwrap();
        assert_eq!(card[0x20..0x40], id);
        assert_eq!(card[0x7fe0], boot as u8 + 1);
        let retained = base
            .with_extension("mpk.previous")
            .join(previous_save_name(&prior));
        assert_eq!(fs::read(retained).unwrap(), prior);
        assert_eq!(
            fs::read(base.with_extension("sav")).unwrap()[..4],
            boot.to_be_bytes()
        );
        for word in rom.as_chunks_mut::<2>().0 {
            word.swap(0, 1);
        }
    }
}

#[test]
fn either_save_can_fail_without_losing_the_other_or_advancing_on_retry() {
    for block_card in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let rom = counters();
        let base = dir.path().join(sha256_hex(&rom));
        let save = base.with_extension("sav");
        let card = base.with_extension("mpk");
        let mut game = Game::open(dir.path(), rom).unwrap();
        let original = fs::read(&card).unwrap();
        let blocked = if block_card { &card } else { &save }.with_added_extension("previous");
        fs::write(&blocked, b"unrelated").unwrap();
        // Leave a distinguishable previous picture waiting for the window.
        // Even when the save fails, the guest's NTSC field must replace it.
        let old = Scanout {
            width: 1,
            height: 1,
            rgba: vec![[255; 4]],
        };
        game.pictures.submit(Some(old.into())).unwrap();
        game.pictures.drain();
        let error = game.run().unwrap_err();
        let expected = if block_card {
            "Could not save the Controller Pak."
        } else {
            "Save files changed elsewhere."
        };
        assert!(error.starts_with(expected), "{error}");
        assert!(game.saw_field);
        let Some(Picture::Pixels(frame)) = game.pictures.latest() else {
            panic!("missing NTSC field during storage error");
        };
        assert_eq!((frame.width, frame.height), (640, 240));
        game.session.finish_drawing();
        let before = game.session.machine().state_digest();
        assert!(game.prepare_end().is_err());
        assert_eq!(fs::read(&blocked).unwrap(), b"unrelated");
        if block_card {
            assert_eq!(fs::read(&card).unwrap(), original);
            assert_eq!(fs::read(&save).unwrap()[..4], [0; 4]);
        } else {
            assert_eq!(fs::read(&card).unwrap()[0x7fe0], 1);
            assert!(!save.exists());
        }
        for path in [&save, &card] {
            let lock = fs::File::open(path.with_added_extension("lock")).unwrap();
            assert!(SaveLock::acquire(lock).is_err());
        }
        fs::remove_file(blocked).unwrap();
        assert_eq!(game.prepare_end().unwrap(), End::Ready);
        game.recheck_end(End::Ready, false).unwrap();
        assert_eq!(game.session.machine().state_digest(), before);
        assert_eq!(fs::read(&card).unwrap()[0x7fe0], 1);
        assert_eq!(fs::read(&save).unwrap()[..4], [0; 4]);
        game.run().unwrap();
        game.session.finish_drawing();
        assert_ne!(game.session.machine().state_digest(), before);
    }
}

#[test]
fn a_new_window_can_retry_the_same_pending_pak_write_on_the_same_worker() {
    pending_after_detach(true);
}

#[test]
fn retiring_an_unclaimed_worker_retries_progress_and_releases_both_locks() {
    pending_after_detach(false);
}

fn pending_after_detach(reattach: bool) {
    use super::worker::{Mounted, Worker};
    use std::sync::mpsc;
    use std::thread;
    use std::time::Duration;

    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_path_buf();
    let rom = counters();
    let base = root.join(sha256_hex(&rom));
    let owner = base.with_extension("owner");
    let hidden = base.with_extension("hidden");
    let card = base.with_extension("mpk");
    let (report, seen) = mpsc::channel();
    let worker = Worker::start().unwrap();
    let detached = worker
        .attach(move |prior| {
            assert!(prior.is_none());
            let mut game = Game::open(&root, rom).unwrap();
            fs::rename(base.with_extension("owner"), base.with_extension("hidden")).unwrap();
            let error = game.run().unwrap_err();
            assert!(error.starts_with("Could not save the Controller Pak."));
            assert_eq!(game.session.controller_pak().unwrap()[0x7fe0], 1);
            game.button(0x8000, true);
            game.session.finish_drawing();
            report
                .send((
                    thread::current().id(),
                    game.session.machine().state_digest(),
                ))
                .unwrap();
            Some(Mounted {
                game,
                stopped: Some(error),
            })
        })
        .unwrap();
    assert!(detached.recv_timeout(Duration::from_secs(10)).unwrap());
    let (thread_id, digest) = seen.recv().unwrap();
    for medium in ["sav", "mpk"] {
        let lock = fs::File::open(card.with_extension(format!("{medium}.lock"))).unwrap();
        assert!(SaveLock::acquire(lock).is_err());
    }
    assert_eq!(fs::read(&card).unwrap()[0x7fe0], 0);
    fs::rename(hidden, owner).unwrap();
    if reattach {
        let final_window = worker
            .attach(move |prior| {
                let mut mounted = prior.unwrap();
                assert_eq!(thread::current().id(), thread_id);
                mounted.attach(|_| true);
                assert!(
                    mounted
                        .stopped
                        .unwrap()
                        .starts_with("Could not save the Controller Pak.")
                );
                let game = &mut mounted.game;
                assert_eq!((game.held, game.pressed), (0, 0));
                assert!(game.pcm.is_empty());
                assert_eq!(game.session.machine().state_digest(), digest);
                assert_eq!(game.prepare_end().unwrap(), End::Ready);
                game.recheck_end(End::Ready, false).unwrap();
                assert_eq!(game.session.machine().state_digest(), digest);
                None
            })
            .unwrap();
        assert!(!final_window.recv_timeout(Duration::from_secs(10)).unwrap());
    }
    worker.join().unwrap();
    assert_eq!(fs::read(&card).unwrap()[0x7fe0], 1);
    assert_eq!(fs::read(card.with_extension("sav")).unwrap()[..4], [0; 4]);
    for medium in ["sav", "mpk"] {
        let lock = fs::File::open(card.with_extension(format!("{medium}.lock"))).unwrap();
        assert!(SaveLock::acquire(lock).is_ok());
    }
}

#[test]
fn changed_owner_blocks_publication_and_both_end_decisions() {
    let dir = tempfile::tempdir().unwrap();
    let rom = counters();
    let base = dir.path().join(sha256_hex(&rom));
    let card = base.with_extension("mpk");
    let owner = base.with_extension("owner");
    let mut game = Game::open(dir.path(), rom).unwrap();
    let original = fs::read(&card).unwrap();
    let binding = fs::read(&owner).unwrap();
    fs::write(&owner, b"other owner").unwrap();
    assert!(game.run().is_err());
    assert_eq!(fs::read(&card).unwrap(), original);
    assert_eq!(fs::read(&owner).unwrap(), b"other owner");
    fs::write(&owner, &binding).unwrap();
    let request = game.prepare_end().unwrap();
    assert_eq!(request, End::Ready);
    let before = game.session.machine().state_digest();
    for changed in [&owner, &card] {
        let bytes = fs::read(changed).unwrap();
        let mut other = bytes.clone();
        other[0] ^= 1;
        fs::write(changed, &other).unwrap();
        for close in [false, true] {
            assert!(game.recheck_end(request, close).is_err());
            assert_eq!(game.session.machine().state_digest(), before);
            assert_eq!(fs::read(changed).unwrap(), other);
        }
        fs::write(changed, bytes).unwrap();
    }
    game.recheck_end(request, true).unwrap();
    assert_eq!(fs::read(card).unwrap()[0x7fe0], 1);
}

#[test]
fn unmatched_cartridge_progress_blocks_only_that_image_before_card_creation() {
    let dir = tempfile::tempdir().unwrap();
    let mut rom = counters();
    rom[0x3c..0x40].copy_from_slice(b"EDE\0"); // no cartridge save
    let base = dir.path().join(sha256_hex(&rom));
    let old = base.with_extension("sav");
    fs::write(&old, b"keep").unwrap();
    let mut swapped = rom.clone();
    for pair in swapped.as_chunks_mut::<2>().0 {
        pair.swap(0, 1);
    }
    assert!(Game::open(dir.path(), swapped).is_err());
    assert!(!base.with_extension("mpk.lock").exists());
    assert!(!base.with_extension("mpk").exists());
    assert!(!base.with_extension("owner").exists());
    let history = old.with_added_extension("previous");
    fs::create_dir(&history).unwrap();
    let copy = history.join("keep");
    fs::rename(&old, &copy).unwrap();
    assert!(Game::open(dir.path(), rom.clone()).is_err());
    assert!(!base.with_extension("mpk.lock").exists());
    assert!(!old.exists());
    *rom.last_mut().unwrap() ^= 1;
    let game = Game::open(dir.path(), rom).unwrap();
    assert!(game.session.controller_pak().is_some());
    assert_eq!(fs::read(copy).unwrap(), b"keep");
}

#[test]
fn end_rechecks_unmatched_progress_without_losing_the_independent_card() {
    let dir = tempfile::tempdir().unwrap();
    let mut rom = counters();
    rom[0x3c..0x40].copy_from_slice(b"EDE\0");
    let base = dir.path().join(sha256_hex(&rom));
    let save = base.with_extension("sav");
    let history = save.with_added_extension("previous");
    let mut game = Game::open(dir.path(), rom.clone()).unwrap();
    assert!(game.session.save().is_none());
    // Leave a card update waiting for the owner record to be restored.
    let owner = base.with_extension("owner");
    let binding = fs::read(&owner).unwrap();
    fs::remove_file(&owner).unwrap();
    assert!(game.run().is_err());
    let card = base.with_extension("mpk");
    assert_eq!(fs::read(&card).unwrap()[0x7fe0], 0);
    let before = game.session.machine().state_digest();
    fs::write(&owner, binding).unwrap();
    fs::write(&save, b"keep").unwrap();
    assert!(game.prepare_end().is_err());
    let committed = fs::read(&card).unwrap();
    assert_eq!(committed[0x7fe0], 1);
    assert_eq!(fs::read(&save).unwrap(), b"keep");

    // Either conflict can also appear after the dialog opens.
    let preserved = dir.path().join("preserved");
    fs::rename(&save, &preserved).unwrap();
    let request = game.prepare_end().unwrap();
    assert_eq!(request, End::Ready);
    let mut check_conflict = |path: &std::path::Path| {
        for close in [false, true] {
            assert!(game.recheck_end(request, close).is_err());
            assert_eq!(game.session.machine().state_digest(), before);
            assert_eq!(fs::read(path).unwrap(), b"keep");
        }
    };
    fs::rename(&preserved, &save).unwrap();
    check_conflict(&save);
    fs::create_dir(&history).unwrap();
    let copy = history.join("keep");
    fs::rename(&save, &copy).unwrap();
    check_conflict(&copy);

    fs::rename(&history, &preserved).unwrap();
    game.recheck_end(request, false).unwrap();
    game.recheck_end(request, true).unwrap();
    drop(game);
    let reopened = Game::open(dir.path(), rom).unwrap();
    assert_eq!(
        reopened.session.controller_pak().unwrap().as_slice(),
        committed
    );
    assert!(!save.exists());
}

#[test]
fn an_incomplete_directory_keeps_the_last_mountable_card_until_repaired() {
    let dir = tempfile::tempdir().unwrap();
    let mut rom = counters();
    rom[0x3c..0x40].copy_from_slice(b"EDE\0"); // no cartridge save
    let path = dir.path().join(sha256_hex(&rom)).with_extension("mpk");
    let mut game = Game::open(dir.path(), rom).unwrap();
    assert!(game.session.save().is_none());
    let mut bytes = Box::new(*game.session.controller_pak().unwrap());
    let original = bytes.to_vec();
    bytes[0x101] ^= 1;
    bytes[0x201] ^= 1;
    game.session
        .reset_with_accessory(Some(Accessory::ControllerPak(bytes.clone())));
    let request = game.prepare_end().unwrap();
    assert_eq!(request, End::IncompleteCard);
    assert!(game.recheck_end(End::Ready, true).is_err());
    game.recheck_end(request, false).unwrap();
    assert_eq!(game.session.controller_pak().unwrap(), &*bytes);
    game.recheck_end(request, true).unwrap();
    assert_eq!(fs::read(&path).unwrap(), original);
    bytes[0x101] ^= 1;
    bytes[0x201] ^= 1;
    bytes[0x500] = 7;
    game.session
        .reset_with_accessory(Some(Accessory::ControllerPak(bytes)));
    assert_eq!(game.prepare_end().unwrap(), End::Ready);
    assert_eq!(fs::read(path).unwrap()[0x500], 7);
}

// Documented revision identities, paired only with authored card data.
fn digest(hex: &str) -> [u8; 32] {
    std::array::from_fn(|i| u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).unwrap())
}

#[test]
fn doom_note_waits_for_its_written_flag() {
    let dir = tempfile::tempdir().unwrap();
    let title = digest("d3404a7e8ca9d20ba034651932e67aa90c6c475c5f4738f222cd1e3056df935f");
    let open = || GameCard::open(dir.path(), title).unwrap();
    let (mut card, mut bytes) = open();
    let blank = bytes.clone();
    // Pages 5 -> 6 -> end. Free pages were 3 each, checksum changes by 1.
    for table in [0x100, 0x200] {
        bytes[table + 11] = 6;
        bytes[table + 13] = 1;
        bytes[table + 1] += 1;
    }
    bytes[0x300..0x308].copy_from_slice(b"NDME5D\0\x05");
    bytes[0x310..0x317].copy_from_slice(&[0x1d, 0x28, 0x28, 0x26, 0x0f, 0x16, 0x14]);
    assert!(card.commit(&bytes, false).unwrap());
    assert!(card.commit(&bytes, true).unwrap());
    drop(card);
    let (mut card, mounted) = open();
    assert_eq!(mounted, blank);
    bytes[0x308] = 2;
    assert!(!card.commit(&bytes, false).unwrap());
    drop(card);
    assert_eq!(open().1, bytes);
}

#[test]
fn only_guest_requests_can_settle_an_apparent_note_deletion() {
    let dir = tempfile::tempdir().unwrap();
    let title = digest("0c8036b2176228e8a9fdfced918799b073c755ab5aa76b93dd056245c1c36fbe");
    let (mut card, mut bytes) = GameCard::open(dir.path(), title).unwrap();
    bytes[0x500] = 1;
    assert!(card.commit(&bytes, false).unwrap());
    for _ in 0..299 {
        assert!(card.commit(&bytes, true).unwrap());
        assert!(card.commit(&bytes, false).unwrap());
    }
    assert!(!card.commit(&bytes, false).unwrap());
    drop(card);
    assert_eq!(GameCard::open(dir.path(), title).unwrap().1, bytes);
}
