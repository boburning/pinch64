// SPDX-License-Identifier: GPL-3.0-or-later

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use sha2::{Digest, Sha256};

use crate::guest;

use super::*;

mod mouse;
mod movie;
mod pak_ports;
mod voice;

const FLASH_BYTES: usize = 128 * 1024;
const SECTOR_BYTES: usize = 16 * 1024;
const ERASE_BUSY: u64 = 0x0002_0002;
const ERASE_READY: u64 = 0x0088_0088;

struct Scratch(PathBuf);

impl Scratch {
    fn new(label: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("pinch64-player-{label}-{}", std::process::id()));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn flash_guest(profile: &Path, fill: u8) -> Active {
    let mut code = guest::vi_ntsc(0x2000);
    code.push(0x3c08_a801); // lui t0, FlashRAM command register
    code.extend(guest::store(0, 0x4b00_0000)); // select sector 0
    code.extend(guest::store(0, 0x7800_0000)); // start erase
    code.extend([
        0x3c08_a800, // lui t0, FlashRAM status
        0x8d0a_0000, // lw t2, 0(t0)
        0x1000_fffe, // branch back to the status read
        0,
    ]);
    let mut bytes = guest::rom(code);
    bytes[0x3f] = 0x50; // libdragon's header for Matsushita FlashRAM
    let mut active = boot(profile, "erase.z64", bytes);
    active
        .session
        .reset_with_save(vec![fill; FLASH_BYTES].into_boxed_slice())
        .unwrap();
    assert!(active.sync_save());
    active
}

fn boot(profile: &Path, name: &str, bytes: Vec<u8>) -> Active {
    boot_with(profile, name, bytes, Fitted::default())
}

#[derive(Default)]
struct Fitted {
    hardware: LaunchHardware,
    paks: [PakChoice; gamepad::PORTS],
    cards: [Option<usize>; gamepad::PORTS],
    game_boys: [Option<PathBuf>; gamepad::PORTS],
}

fn boot_with(profile: &Path, name: &str, bytes: Vec<u8>, fitted: Fitted) -> Active {
    let game = profile.join(name);
    fs::write(&game, &bytes).unwrap();
    let image = CartridgeImage::from_bytes(bytes).unwrap();
    let (mut session, progress) = Progress::boot(
        image,
        &game,
        profile,
        fitted.hardware,
        fitted.paks,
        fitted.cards,
        42,
        &fitted.game_boys,
    )
    .unwrap();
    // So the whole suite can run on either engine.
    session.set_engine(EngineChoice::at_launch().engine());
    let state_files = StateFiles::new(&progress, &session);
    let left_off = state_files
        .left_off(&session, Mounted::new(&session, &progress))
        .ok();
    Active {
        movie: None,
        movies: profile.join("movies"),
        presence: [Presence::Empty; gamepad::PORTS],
        session,
        refuse_capture: None,
        progress,
        states: Default::default(),
        undo: None,
        went_on_from: SnapshotBuild::This,
        undo_load: UndoLoad::Nothing,
        seen: None,
        left_off,
        settles_at: None,
        rewind: Default::default(),
        state_files,
        pacer: Pacer::new(60.0),
        fast: None,
        slow: false,
        unpaced_deadline: false,
        repaying: false,
        // As on no Steam Deck, wherever this runs.
        awake: awake::Awake::with(Path::new("")),
        repeats: Default::default(),
        save_blocked: false,
        conflicts: 0,
        writes: WriteStatus::default(),
        mixer: Mixer::default(),
    }
}

#[test]
fn observed_rsp_follows_the_machine_across_timeline_changes() {
    let scratch = Scratch::new("observed-rsp");
    let mut active = flash_guest(&scratch.0, 0xff);
    let mut player = Player::new(|| {}).unwrap();
    assert_eq!(player.observe(false).native_rsp, None);
    for enabled in [false, true, false] {
        active.session.set_native_rsp(enabled);
        player
            .exchange
            .output
            .lock()
            .unwrap()
            .retire_frame(&active.session);
        assert_eq!(player.observe(false).native_rsp, Some(enabled));
    }
    player.finish().unwrap();
}

#[test]
fn only_ordinary_speed_waits_without_sleep_after_a_late_step() {
    let scratch = Scratch::new("awake");
    let deck = awake::tests::device("Jupiter", &[("ACAD", "Mains", "1")]);
    let exchange = Exchange::default();
    let mut active = flash_guest(&scratch.0, 0xff);
    active.awake = awake::Awake::with(deck.path());
    assert!(!active.waits_awake(Instant::now()));
    active.pacer = Pacer::new(60.0);
    std::thread::sleep(Duration::from_millis(50));
    exchange.speed.lock().unwrap().fast_limit = 200;
    for (fast, slow) in [(false, false), (false, true), (true, false), (false, false)] {
        exchange.fast_forward.store(fast, Ordering::Relaxed);
        exchange.slow_motion.store(slow, Ordering::Relaxed);
        active.step(&exchange, &|| {}, true);
        assert_eq!(active.waits_awake(Instant::now()), !fast && !slow);
    }
}

fn step(active: &mut Active) -> u64 {
    assert_eq!(
        active.session.run_field_with_ports([None; gamepad::PORTS]),
        CartridgeField::Field
    );
    assert!(active.sync_save());
    active.session.machine().observe_cpu().register(10).unwrap()
}

fn finish_erase(active: &mut Active) {
    for _ in 0..25 {
        match step(active) {
            ERASE_READY => return,
            status => assert_eq!(status, ERASE_BUSY),
        }
    }
    panic!("guest never observed a completed FlashRAM erase");
}

fn assert_progress_protected(active: &mut Active) {
    assert_eq!(
        active.session.save(),
        active.states[0].as_ref().unwrap().snapshot.save()
    );
    let before = active.session.machine().state_digest();
    let result = active.load_state(0);
    assert!(
        result == StateResult::ProtectProgress,
        "unexpected load result {}",
        result as u32
    );
    assert_eq!(active.session.machine().state_digest(), before);
}

#[test]
fn loading_before_a_live_flash_erase_preserves_it_until_completion() {
    let scratch = Scratch::new("live-erase");
    let mut active = flash_guest(&scratch.0, 0x31);
    assert!(active.capture_state(0) == StateResult::Captured);
    assert_eq!(step(&mut active), ERASE_BUSY);
    assert_progress_protected(&mut active);
    finish_erase(&mut active);

    let mut expected = vec![0x31; FLASH_BYTES];
    expected[..SECTOR_BYTES].fill(0xff);
    assert_eq!(active.session.save(), Some(expected.as_slice()));
    let save_path = fs::read_dir(scratch.0.join("saves"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| path.extension().is_some_and(|ext| ext == "sav"))
        .unwrap();
    assert_eq!(fs::read(save_path).unwrap(), expected);

    assert!(active.capture_state(0) == StateResult::Captured);
    let settled = active.session.machine().observe_cpu();
    assert_eq!(step(&mut active), ERASE_READY);
    assert!(active.session.machine().observe_cpu().time > settled.time);
    assert!(active.load_state(0) == StateResult::Loaded);
    assert_eq!(active.session.machine().observe_cpu(), settled);
}

#[test]
fn loading_a_pending_flash_erase_cannot_restart_a_completed_erase() {
    let scratch = Scratch::new("saved-erase");
    // Erasing an already erased sector leaves the committed bytes equal.
    let mut active = flash_guest(&scratch.0, 0xff);
    assert_eq!(step(&mut active), ERASE_BUSY);
    assert!(active.capture_state(0) == StateResult::Captured);
    finish_erase(&mut active);
    assert_progress_protected(&mut active);
    assert_eq!(step(&mut active), ERASE_READY);
}

#[test]
fn an_ordinary_exit_waits_for_guest_programming_without_advancing_it() {
    let scratch = Scratch::new("exit-during-erase");
    let mut active = flash_guest(&scratch.0, 0x31);
    assert_eq!(step(&mut active), ERASE_BUSY);
    let before = active.session.machine().state_digest();
    assert!(!active.prepare_return(false));
    assert!(!active.save_blocked);
    assert_eq!(active.session.machine().state_digest(), before);
    finish_erase(&mut active);
    assert!(active.prepare_return(false));
    let mut expected = vec![0x31; FLASH_BYTES];
    expected[..SECTOR_BYTES].fill(0xff);
    assert_eq!(active.session.save(), Some(expected.as_slice()));
}

#[test]
fn disconnected_worker_accepts_clean_progress() {
    check_disconnect("clean", false, false);
}

#[test]
fn disconnected_worker_reports_unfinished_guest_programming() {
    check_disconnect("busy", true, false);
}

#[test]
fn disconnected_worker_rechecks_an_external_edit_after_publication() {
    check_disconnect("replaced", false, true);
}

fn check_disconnect(label: &str, busy: bool, changed: bool) {
    let scratch = Scratch::new(&format!("disconnect-{label}"));
    let profile = scratch.0.clone();
    let (send, prepared) = mpsc::channel();
    let player = Player::spawn(move |exchange, requests| {
        // Construct the session on its owner thread, with the authored
        // FlashRAM guest stopped in a known state. No Vulkan is needed.
        let mut game = flash_guest(&profile, 0x42);
        if busy {
            assert_eq!(step(&mut game), ERASE_BUSY);
        }
        let path = fs::read_dir(profile.join("saves"))
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .find(|path| path.extension().is_some_and(|ext| ext == "sav"))
            .unwrap();
        exchange.output.lock().unwrap().phase = Phase::Paused;
        send.send(path).unwrap();
        run(exchange, requests, &|| {}, Some(game))
    })
    .unwrap();
    let path = prepared.recv_timeout(Duration::from_secs(30)).unwrap();
    let mut expected = vec![0x42; FLASH_BYTES];
    assert_eq!(fs::read(&path).unwrap(), expected);
    if changed {
        expected[4096] = 0x61;
        fs::write(&path, &expected).unwrap();
    }
    // No Return request or UI observation is available on this path.
    let result = player.finish();
    if busy || changed {
        assert_eq!(
            result.unwrap_err().to_string(),
            "Game progress may be incomplete after shutdown."
        );
    } else {
        result.unwrap();
    }
    assert_eq!(fs::read(path).unwrap(), expected);
}

#[test]
fn a_damaged_title_binding_refuses_a_card_before_opening_any_media() {
    // A title file this build cannot read may hold a binding to another
    // card, for example after an update. A choice that would mount a
    // profile card stops before progress opens; other choices still play.
    let scratch = Scratch::new("damaged-binding");
    let profile = &scratch.0;
    let bytes = guest::rom(guest::vi_ntsc(0x2000));
    let game = profile.join("game.z64");
    fs::write(&game, &bytes).unwrap();
    let digest = CartridgeImage::from_bytes(bytes.clone()).unwrap().sha256();
    let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    let ports = profile.join(format!("ports-{hex}.bin"));
    let damaged = b"P64PRT\xffunreadable".to_vec();
    fs::write(&ports, &damaged).unwrap();
    let refusal = GamePorts::load(profile, digest).unwrap_err();
    assert_eq!(refusal.kind(), std::io::ErrorKind::InvalidData);
    let listing = || {
        let mut names: Vec<_> = fs::read_dir(profile)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        names.sort();
        names
    };
    let before = listing();
    let open = |pak: PakChoice| {
        let request = OpenGame {
            reserved_pads: [false; 4],
            card_serial: 42,
            start: Start::Paused,
            eeprom_mode: EepromMode::Timed,
            recovery: None,
            game: game.clone(),
            add_on: None,
            profile: profile.clone(),
            display: DisplaySettings::default(),
            expansion: None,
            presence: [Presence::Auto; gamepad::PORTS],
            session_ports: 0,
            session_paks: 0,
            // Only port 1 asks for the pak, so exactly one card is at stake.
            requested_paks: [
                PakPreference::Manual(pak),
                PakPreference::Manual(PakChoice::NoPak),
                PakPreference::Manual(PakChoice::NoPak),
                PakPreference::Manual(PakChoice::NoPak),
            ],
            remembered: Default::default(),
            transfer_game: None,
            game_boys: Default::default(),
            room: None,
        };
        let image = CartridgeImage::from_bytes(bytes.clone()).unwrap();
        let plan = LaunchHardware::for_play(&image, None, false);
        Active::open(image, &request, plan, &mut None).map(|opened| opened.game_ports)
    };
    for pak in [PakChoice::Controller, PakChoice::GameCard] {
        assert!(matches!(open(pak), Err(Problem::UnreadableCardBinding)));
        assert_eq!(listing(), before);
        assert_eq!(fs::read(&ports).unwrap(), damaged);
    }
    // No card is at stake with a Rumble Pak, so the binding does not stop
    // the launch. Whether it then plays depends on the host renderer.
    assert!(!matches!(
        open(PakChoice::Rumble),
        Err(Problem::UnreadableCardBinding)
    ));
    assert_eq!(fs::read(&ports).unwrap(), damaged);
}

#[test]
fn defaults_and_title_writes_preserve_overrides_and_active_hardware() {
    let scratch = Scratch::new("setup");
    let profile = &scratch.0;
    let (posted, wake) = mpsc::channel();
    let (mut player, status) = Player::connect(profile, move || {
        let _ = posted.send(());
    })
    .unwrap();
    assert!(status.hardware);
    let wait = |player: &mut Player, expected| {
        wake.recv_timeout(Duration::from_secs(10)).unwrap();
        let view = player.observe(false);
        assert_eq!(view.edit_result, Some(expected));
        assert_eq!(view.pending, Pending::None);
        view
    };

    player.set_expansion_pak(Some(false));
    player.set_pause_on_disconnect(true);
    player.set_presence(3, Presence::Connected);
    player.set_pak(3, PakPreference::Manual(PakChoice::Rumble));
    assert!(player.save_setup(profile));
    assert!(!player.clear_controller_overrides());
    assert!(!player.reset_setup());
    assert!(!player.save_setup(profile));
    let saved = wait(&mut player, EditResult::Saved);
    assert_eq!((saved.session_ports, saved.session_paks), (8, 8));
    assert_eq!(
        fs::read(profile.join("setup.bin")).unwrap(),
        b"P64SET\x04\x00\x00\x00\x00\x01\x04\x04\x04\x02\x01"
    );
    assert!(player.reset_setup());
    assert!(player.clear_controller_overrides());
    let defaults = player.observe(false);
    assert_eq!(defaults.presence[3], Presence::Connected);
    assert_eq!(
        defaults.requested_paks[3],
        PakPreference::Manual(PakChoice::Rumble)
    );

    let digest = [0xab; 32];
    let title = profile.join(format!("ports-{}.bin", "ab".repeat(32)));
    let connect = GameChoice::Connection(Some(Presence::Connected));
    assert!(!player.save_game_port(profile, 1, connect));
    {
        let mut output = player.exchange.observation();
        output.phase = Phase::Paused;
        output.save_digest = digest;
        output.game_ports = Some(GamePorts::default());
        output.states[0] = Some("saved".into());
        output.active_presence[1] = Presence::Empty;
        output.cards[0] = 3;
    }
    assert!(!player.save_setup(profile));
    assert!(!player.save_game_port(profile, 4, connect));
    assert!(player.save_game_port(profile, 1, connect));
    assert!(!player.request(Action::Resume));
    let view = wait(&mut player, EditResult::Saved);
    assert_eq!(
        view.game_settings.unwrap().presence[1],
        Some(Presence::Connected)
    );
    assert_eq!(view.next_ports.unwrap()[1].presence, Presence::Connected);
    assert_eq!(view.presence[1], Presence::Empty);
    assert!(view.has_state);
    let mut record = b"P64PRT\x01".to_vec();
    record.extend(digest);
    record.extend([3, 1, 3, 3]);
    assert_eq!(fs::read(&title).unwrap(), record);

    // Another window selects card 4 for controller 2. The replacement
    // must survive, and the old title file cannot predict the next launch.
    let mut external = b"P64PRT\x04".to_vec();
    external.extend(digest);
    external.extend([3, 1, 3, 3, 3, 9, 3, 3]);
    fs::write(&title, &external).unwrap();
    assert_eq!(GamePorts::load(profile, digest).unwrap().paks[1], Some(9));
    assert!(player.save_game_port(profile, 1, GameChoice::Connection(None)));
    let refused = wait(&mut player, EditResult::Failed);
    assert_eq!(refused.game_settings, view.game_settings);
    assert_eq!(refused.cards[0], 3);
    assert_eq!(refused.cards, view.cards);
    assert_eq!(refused.presence[1], Presence::Empty);
    assert!(refused.has_state);
    assert!(refused.next_ports.is_none());
    assert!(player.observe(false).next_ports.is_none());
    assert_eq!(fs::read(&title).unwrap(), external);

    // A new checked write can establish the preview again.
    fs::write(&title, &record).unwrap();
    assert!(player.save_game_port(profile, 1, connect));
    let fresh = wait(&mut player, EditResult::Saved);
    assert_eq!(fresh.next_ports, view.next_ports);

    // A numbered card must still exist at write time.
    assert!(player.save_game_port(profile, 0, GameChoice::MountedCard(2)));
    let unchanged = wait(&mut player, EditResult::Failed);
    assert_eq!(unchanged.game_settings, view.game_settings);
    assert_eq!(fs::read(&title).unwrap(), record);
    player.finish().unwrap();
}

#[test]
fn card_install_reserves_the_player_through_a_partial_import() {
    use crate::{CardInstall, ImportError};

    let scratch = Scratch::new("card-install");
    let profile = &scratch.0;
    let source = profile.join("four.mpk");
    let card = |n| profile.join(format!("paks/controller-{n}.mpk"));
    let create = || Action::CreateCard {
        profile: profile.clone(),
    };
    let import = || Action::ImportCards {
        profile: profile.clone(),
        source: source.clone(),
    };
    let timeout = Duration::from_secs(10);
    let (start, held) = mpsc::channel();
    let (posted, wake) = mpsc::channel();
    let mut player = Player::spawn(move |exchange, requests| {
        held.recv_timeout(timeout).unwrap();
        run(
            exchange,
            requests,
            &move || {
                let _ = posted.send(());
            },
            None,
        )
    })
    .unwrap();

    player.exchange.observation().phase = Phase::Playing;
    assert!(!player.request(create()));
    player.exchange.observation().phase = Phase::Paused;
    assert!(!player.request(import()));
    player.exchange.observation().save_blocked = true;
    assert!(!player.request(create()));
    player.exchange.observation().save_blocked = false;
    assert!(player.request(create()));
    let before = player.observe(false);
    assert_eq!(before.pending, Pending::InstallingCards);
    assert!(before.card_install.is_none());
    assert!(!card(1).exists());
    assert!(!player.request(create()));
    assert!(!player.request(Action::Resume));
    start.send(()).unwrap();
    wake.recv_timeout(timeout).unwrap();
    let created = fs::read(card(1)).unwrap();
    assert_eq!(created.len(), 32768);
    assert!(!player.request(Action::Resume));
    let after = player.observe(false);
    assert_eq!(after.pending, Pending::None);
    assert_eq!(after.revision, before.revision);
    assert_eq!(after.card_install, Some(CardInstall::Created(Ok(1))));
    assert!(player.observe(false).card_install.is_none());

    player.exchange.observation().phase = Phase::Home;
    // Four nonblank, unrecognized media. Preserve each one verbatim.
    let bytes = [0x31, 0x42, 0x53, 0x64]
        .into_iter()
        .flat_map(|byte| std::iter::repeat_n(byte, 32768))
        .collect::<Vec<u8>>();
    fs::write(&source, &bytes).unwrap();
    assert!(player.request(import()));
    wake.recv_timeout(timeout).unwrap();
    assert!(!player.request(import()));
    assert!(!player.request(create()));
    let result = player.observe(false);
    assert_eq!(result.pending, Pending::None);
    assert_eq!(
        result.card_install,
        Some(CardInstall::Several(
            [Some(2), Some(3), Some(4), None],
            Err(ImportError::Full)
        ))
    );
    assert!(player.observe(false).card_install.is_none());
    assert_eq!(fs::read(&source).unwrap(), bytes);
    assert_eq!(fs::read(card(1)).unwrap(), created);
    for (port, expected) in bytes.as_chunks::<32768>().0.iter().take(3).enumerate() {
        assert_eq!(fs::read(card(port + 2)).unwrap(), expected.as_slice());
    }
    player.finish().unwrap();
}

#[test]
fn settings_reserve_the_paused_session_through_the_ui_handoff() {
    let scratch = Scratch::new("settings");
    let profile = &scratch.0;
    let buttons = profile.join("gamepads.bin");
    let range = profile.join("sticks.bin");
    let timeout = Duration::from_secs(10);
    let (start, held) = mpsc::channel();
    let (posted, wake) = mpsc::channel();
    // Hold the real worker before it can consume any write. The editor
    // must get control back with the old map and no filesystem effects.
    let mut player = Player::spawn(move |exchange, requests| {
        held.recv_timeout(timeout).unwrap();
        run(
            exchange,
            requests,
            &move || {
                let _ = posted.send(());
            },
            None,
        )
    })
    .unwrap();
    let swap = Some((0, 1));
    player.exchange.observation().phase = Phase::Playing;
    assert!(!player.change_pad(profile, 1, swap));
    player.exchange.observation().phase = Phase::Paused;
    assert!(!player.change_stick(profile, 0, 100, 5));
    assert!(player.change_pad(profile, 1, swap));
    let before = player.observe(false);
    assert_eq!(before.pending, Pending::SavingSettings);
    assert_eq!(before.edit_result, None);
    assert_eq!(before.revision.request, 1);
    assert_eq!(player.pad_source(1, 0), Some(0));
    assert!(!buttons.exists());
    assert!(!player.change_stick(profile, 0, 24, 127));
    assert!(!player.request(Action::Return {
        discard_programming: false
    }));
    start.send(()).unwrap();
    wake.recv_timeout(timeout).unwrap();
    // Durable already, but resume is still excluded until observation.
    let mut expected = b"P64PAD\x01".to_vec();
    for _ in 0..4 {
        expected.extend(0..14);
    }
    expected.swap(21, 22);
    assert_eq!(fs::read(&buttons).unwrap(), expected);
    assert_eq!(player.pad_source(1, 0), Some(0));
    assert!(!player.request(Action::Resume));
    assert!(!player.change_pad(profile, 1, None));
    let after = player.observe(false);
    assert_eq!(after.pending, Pending::None);
    assert_eq!(after.revision, before.revision);
    assert_eq!(after.edit_result, Some(EditResult::Saved));
    assert_eq!(player.pad_source(1, 0), Some(1));
    assert_eq!(player.pad_source(1, 1), Some(0));
    assert_eq!(player.observe(false).edit_result, None);

    assert!(player.change_stick(profile, 0, 24, 127));
    wake.recv_timeout(timeout).unwrap();
    assert_eq!(player.stick_range(0), Some([12, 127]));
    assert_eq!(player.observe(false).edit_result, Some(EditResult::Saved));
    assert_eq!(player.stick_range(0), Some([24, 127]));
    let mut external = *b"P64STK\x01\x18\x7f\x0c\x7f\x0c\x7f\x0c\x7f";
    assert_eq!(fs::read(&range).unwrap(), external);
    external[9] = 24;
    fs::write(&range, external).unwrap();
    assert!(player.change_stick(profile, 0, 0, 127));
    wake.recv_timeout(timeout).unwrap();
    assert_eq!(player.observe(false).edit_result, Some(EditResult::Failed));
    assert_eq!(player.stick_range(0), Some([24, 127]));
    assert_eq!(fs::read(&range).unwrap(), external);
    player.finish().unwrap();
}

#[test]
fn keyboard_changes_need_home_or_a_paused_game() {
    use crate::EditResult;

    let scratch = Scratch::new("keyboard");
    let (posted, wake) = mpsc::channel();
    let mut player = Player::new(move || {
        let _ = posted.send(());
    })
    .unwrap();
    let map = scratch.0.join("keyboard.bin");
    let original = *player.keys();
    let edit = Some((8, b'9'));
    assert_ne!(original[8], b'9');
    player.exchange.output.lock().unwrap().phase = Phase::Playing;
    assert!(!player.change_key(&scratch.0, edit));
    assert_eq!(*player.keys(), original);
    assert!(!map.exists());
    player.exchange.output.lock().unwrap().phase = Phase::Home;
    assert!(player.change_key(&scratch.0, edit));
    wake.recv_timeout(Duration::from_secs(10)).unwrap();
    assert!(!player.change_key(&scratch.0, None));
    assert_eq!(*player.keys(), original);
    assert_eq!(player.observe(false).edit_result, Some(EditResult::Saved));
    let before = fs::read(&map).unwrap();
    let remapped = *player.keys();
    assert_eq!(remapped[8], b'9');
    for (phase, pending) in [
        (Phase::Paused, Pending::Resuming),
        (Phase::Playing, Pending::None),
        (Phase::Home, Pending::Opening),
    ] {
        {
            let mut output = player.exchange.output.lock().unwrap();
            output.phase = phase;
            output.pending = pending;
        }
        for request in [None, Some((4, b'8'))] {
            assert!(!player.change_key(&scratch.0, request));
            assert_eq!(*player.keys(), remapped);
            assert_eq!(fs::read(&map).unwrap(), before);
        }
    }
}

#[test]
fn one_handed_layouts_and_toggles_never_save_during_play() {
    use crate::EditResult;
    use pinch64_sdl::keyboard::Layout;

    let scratch = Scratch::new("toggles");
    let (posted, wake) = mpsc::channel();
    let mut player = Player::new(move || {
        let _ = posted.send(());
    })
    .unwrap();
    let timeout = Duration::from_secs(10);
    let toggles = scratch.0.join("toggles.bin");
    let original = *player.keys();
    assert_eq!(player.toggle_mask(0), Some(0));
    assert_eq!(player.toggle_mask(4), None);
    player.exchange.output.lock().unwrap().phase = Phase::Playing;
    assert!(!player.change_toggles(&scratch.0, 1, 0x8000, 0));
    assert!(!player.choose_key_layout(&scratch.0, Layout::LeftHand));
    assert!(!toggles.exists());

    player.exchange.output.lock().unwrap().phase = Phase::Paused;
    assert!(player.choose_key_layout(&scratch.0, Layout::LeftHand));
    wake.recv_timeout(timeout).unwrap();
    // The write is reserved until the event thread takes its result.
    assert!(!player.change_toggles(&scratch.0, 1, 0x8020, 0x4000));
    assert_eq!(*player.keys(), original);
    assert_eq!(player.observe(false).edit_result, Some(EditResult::Saved));
    assert_eq!(player.keys(), b"ADSW1234 EZXQTGFHRC");

    // Reserved bits and ports past 4 are refused without a write.
    assert!(!player.change_toggles(&scratch.0, 1, 0x0040, 0));
    assert!(!player.change_toggles(&scratch.0, 4, 0x8000, 0));
    // So is a button that would do both.
    assert!(!player.change_toggles(&scratch.0, 1, 0x8000, 0x8000));
    assert!(!toggles.exists());
    assert!(player.change_toggles(&scratch.0, 1, 0x8020, 0x4000));
    wake.recv_timeout(timeout).unwrap();
    assert_eq!(player.toggle_mask(1), Some(0));
    assert_eq!(player.observe(false).edit_result, Some(EditResult::Saved));
    assert_eq!(
        fs::read(&toggles).unwrap(),
        b"P64TGL\x02\0\0\x20\x80\0\0\0\0\0\0\0\x40\0\0\0\0".to_vec()
    );
    assert_eq!(player.toggle_mask(1), Some(0x8020));
    assert_eq!(player.repeat_mask(1), Some(0x4000));
    assert_eq!(player.observe(false).edit_result, None);
    let saved = fs::read(&toggles).unwrap();

    // Another writer replaced the file: the stale write fails and the
    // session keeps its toggles.
    let external = b"P64TGL\x01\0\0\0\x80\0\0\0\0";
    fs::write(&toggles, external).unwrap();
    assert!(player.change_toggles(&scratch.0, 1, 0, 0));
    wake.recv_timeout(timeout).unwrap();
    assert_eq!(player.observe(false).edit_result, Some(EditResult::Failed));
    assert_eq!(player.toggle_mask(1), Some(0x8020));
    assert_eq!(fs::read(&toggles).unwrap(), external);
    fs::write(&toggles, &saved).unwrap();

    for (phase, pending) in [
        (Phase::Paused, Pending::Resuming),
        (Phase::Playing, Pending::None),
    ] {
        {
            let mut output = player.exchange.output.lock().unwrap();
            output.phase = phase;
            output.pending = pending;
        }
        assert!(!player.change_toggles(&scratch.0, 1, 0, 0));
        assert!(!player.choose_key_layout(&scratch.0, Layout::RightHand));
        assert_eq!(fs::read(&toggles).unwrap(), saved);
        assert_eq!(player.keys(), b"ADSW1234 EZXQTGFHRC");
    }

    // A fresh process reads both back.
    let (reopened, status) = Player::connect(&scratch.0, || {}).unwrap();
    assert!(status.keyboard && status.toggles);
    assert_eq!(reopened.keys(), b"ADSW1234 EZXQTGFHRC");
    assert_eq!(reopened.toggle_mask(1), Some(0x8020));
    assert_eq!(reopened.repeat_mask(1), Some(0x4000));
    drop(reopened);

    // An unreadable file warns, holds every button and is left in place.
    fs::write(&toggles, b"P64TGL\x03\0\0\0\0\0\0\0\0").unwrap();
    let (fallback, status) = Player::connect(&scratch.0, || {}).unwrap();
    assert!(!status.toggles);
    assert_eq!(fallback.toggle_mask(1), Some(0));
    assert_eq!(fs::read(&toggles).unwrap(), b"P64TGL\x03\0\0\0\0\0\0\0\0");
}

#[test]
fn speed_settings_never_save_during_play_and_apply_once_saved() {
    use crate::EditResult;

    let scratch = Scratch::new("speed");
    let (posted, wake) = mpsc::channel();
    let mut player = Player::new(move || {
        let _ = posted.send(());
    })
    .unwrap();
    let timeout = Duration::from_secs(10);
    let path = scratch.0.join("speed.bin");
    let defaults = SpeedSettings::default();
    let limited = defaults.next_fast_limit();
    player.exchange.output.lock().unwrap().phase = Phase::Playing;
    assert!(!player.change_speed(&scratch.0, limited));
    assert!(!path.exists());

    // Without a game, and then in a paused one.
    player.exchange.output.lock().unwrap().phase = Phase::Home;
    assert!(player.change_speed(&scratch.0, limited));
    wake.recv_timeout(timeout).unwrap();
    // Applied only once the event thread takes the result.
    assert_eq!(player.speed(), defaults);
    assert_eq!(player.observe(false).edit_result, Some(EditResult::Saved));
    assert_eq!(player.speed(), limited);
    assert_eq!(
        fs::read(&path).unwrap(),
        b"P64SPD\x0B\x96\x00\x32\x00\x09\xF8\xF2\xF1\xF9\xFA\xFB\xF7\xF3\xF4\xF5\xF6\x10\x02\x09\x08\x0F\x0E\x01\x06\x04\xFF\x00\x00\x60"
            .to_vec()
    );

    // Another writer replaced the file: the stale write fails and the
    // session keeps its settings.
    let external = b"P64SPD\x01\x00\x00\x19";
    fs::write(&path, external).unwrap();
    player.exchange.output.lock().unwrap().phase = Phase::Paused;
    assert!(player.change_speed(&scratch.0, limited.next_slow_speed()));
    wake.recv_timeout(timeout).unwrap();
    assert_eq!(player.observe(false).edit_result, Some(EditResult::Failed));
    assert_eq!(player.speed(), limited);
    assert_eq!(fs::read(&path).unwrap(), external);

    for (phase, pending) in [
        (Phase::Paused, Pending::Resuming),
        (Phase::Home, Pending::Opening),
        (Phase::Playing, Pending::None),
    ] {
        {
            let mut output = player.exchange.output.lock().unwrap();
            output.phase = phase;
            output.pending = pending;
        }
        assert!(!player.change_speed(&scratch.0, defaults));
        assert_eq!(fs::read(&path).unwrap(), external);
    }

    // A fresh process reads it back.
    let (reopened, status) = Player::connect(&scratch.0, || {}).unwrap();
    assert!(status.speed);
    assert_eq!(
        reopened.speed(),
        SpeedSettings {
            fast_limit: 0,
            slow_speed: 25,
            ..defaults
        }
    );
    drop(reopened);

    // So does a current file with sound, rebound keys, hotkeys and gamepad
    // shortcuts, play that goes on in the background and rewind.
    fs::write(
        &path,
        b"P64SPD\x09\x00\x00\x4B\x01\xF3\x60\xF1\xF2\xF9\xFA\xFB\xF4\xF5\xF6\xF7\xF8\x0F\x02\x00\x08\x10\x01\x0E\x03\x01\x01\x09",
    )
    .unwrap();
    let (reopened, status) = Player::connect(&scratch.0, || {}).unwrap();
    assert!(status.speed);
    assert_eq!(
        reopened.speed(),
        SpeedSettings {
            fast_limit: 0,
            slow_speed: 75,
            fast_audio: true,
            background: true,
            fast_key: 0xF3,
            slow_key: crate::speed::key::BACKQUOTE,
            hotkeys: [0xF1, 0xF2, 0xF9, 0xFA, 0xFB, 0xF4, 0xF5, 0xF6, 0xF7, 0xF8],
            shortcuts: [15, 2, 0, 8, 16, 1, 14, 3, 4, 255],
            rewind: true,
            rewind_key: crate::speed::key::TAB,
        }
    );
    drop(reopened);

    // An unreadable file warns, uses the defaults and is left in place.
    fs::write(&path, b"P64SPD\x0A\x00\x00\x32").unwrap();
    let (fallback, status) = Player::connect(&scratch.0, || {}).unwrap();
    assert!(!status.speed);
    assert_eq!(fallback.speed(), defaults);
    assert_eq!(fs::read(&path).unwrap(), b"P64SPD\x0A\x00\x00\x32");
}

#[test]
fn the_saved_volume_reaches_the_sound_and_changes_during_play() {
    let scratch = Scratch::new("volume");
    let path = scratch.0.join("volume.bin");
    fs::create_dir_all(&scratch.0).unwrap();
    fs::write(&path, b"P64VOL\x01\x32").unwrap();
    let (mut player, status) = Player::connect(&scratch.0, || {}).unwrap();
    assert!(status.volume);
    assert_eq!(player.observe(false).volume.level(), 50);
    assert_eq!(player.audio().gain(), 0.25);
    player.exchange.output.lock().unwrap().phase = Phase::Playing;
    player.set_volume(player.volume().toggle_mute());
    assert!(player.observe(false).volume.muted());
    assert_eq!(player.audio().gain(), 0.0);
    drop(player);

    fs::write(&path, b"P64VOL\x02").unwrap();
    let (player, status) = Player::connect(&scratch.0, || {}).unwrap();
    assert!(!status.volume && status.speed);
    assert_eq!((player.volume().level(), player.audio().gain()), (100, 1.0));
}

#[test]
fn display_settings_never_save_during_play() {
    let scratch = Scratch::new("display");
    let (posted, wake) = mpsc::channel();
    let mut player = Player::new(move || {
        let _ = posted.send(());
    })
    .unwrap();
    let path = scratch.0.join("display.bin");
    let defaults = crate::DisplaySettings::default();
    let next = defaults.next_size().toggle_sharp();
    player.exchange.output.lock().unwrap().phase = Phase::Playing;
    assert!(!player.change_display(&scratch.0, next));

    // Without a game, as in a paused one.
    player.exchange.output.lock().unwrap().phase = Phase::Home;
    let save = |player: &mut Player, next| {
        assert!(player.change_display(&scratch.0, next));
        wake.recv_timeout(Duration::from_secs(10)).unwrap();
        player.observe(false).edit_result
    };
    assert_eq!(save(&mut player, next), Some(EditResult::Saved));
    assert_eq!(player.display(), next);

    // An unreadable file refuses the write, warns and gives the defaults.
    fs::write(&path, b"P64DSP\x09\x00\x00").unwrap();
    assert_eq!(save(&mut player, defaults), Some(EditResult::Failed));
    assert_eq!(player.display(), next);
    let (fallback, status) = Player::connect(&scratch.0, || {}).unwrap();
    assert!(!status.display && status.speed);
    assert_eq!(fallback.display(), defaults);
    drop(fallback);
    assert_eq!(fs::read(&path).unwrap(), b"P64DSP\x09\x00\x00");

    fs::write(&path, b"P64DSP\x01\x02\x01").unwrap();
    let (reopened, status) = Player::connect(&scratch.0, || {}).unwrap();
    assert!(status.display);
    assert_eq!(
        reopened.display(),
        defaults.next_size().next_size().toggle_sharp()
    );
}

#[test]
fn a_game_with_its_own_display_settings_leaves_the_shared_ones_alone() {
    let scratch = Scratch::new("game-display");
    let profile = &scratch.0;
    let (posted, wake) = mpsc::channel();
    let mut player = Player::new(move || {
        let _ = posted.send(());
    })
    .unwrap();
    let digest = [7; 32];
    let play = |player: &mut Player| {
        let opened = Opened {
            active: flash_guest(profile, 0xff),
            game_ports: None,
            game_ports_problem: None,
            game_display: GameDisplay::load(profile, digest),
            game_start: None,
            game_start_problem: None,
            wider_view: GameView::default(),
            engine: EngineChoice::DEFAULT,
            double_refused: true,
            game_buttons: GameButtons::load(profile, digest),
            cheats: None,
        };
        let mut output = player.exchange.output.lock().unwrap();
        opened.publish(&mut output);
        output.phase = Phase::Paused;
        output.save_digest = digest;
    };
    let settle = |player: &mut Player, accepted: bool| {
        assert!(accepted);
        wake.recv_timeout(Duration::from_secs(10)).unwrap();
        assert_eq!(player.observe(false).edit_result, Some(EditResult::Saved));
    };
    let shown = |player: &mut Player| {
        let view = player.observe(false);
        assert_eq!(view.display, player.display());
        (view.own_display, view.display)
    };
    let shared = crate::DisplaySettings::default().next_crop();
    assert_eq!(shown(&mut player).0, None);
    assert!(!player.toggle_own_display(profile), "no game");
    play(&mut player);
    assert_eq!(shown(&mut player).0, Some(false));
    let accepted = player.change_display(profile, shared);
    settle(&mut player, accepted);

    // The game starts from what is in use, and then changes alone.
    let accepted = player.toggle_own_display(profile);
    settle(&mut player, accepted);
    assert_eq!(shown(&mut player), (Some(true), shared));
    let own = shared.next_size().toggle_double_resolution();
    let accepted = player.change_display(profile, own);
    settle(&mut player, accepted);
    assert_eq!(shown(&mut player), (Some(true), own));
    assert_eq!(crate::DisplaySettings::load(profile).unwrap(), shared);

    // The next start of the game has them, and no other game does. What its
    // renderer couldn't start ends with it.
    assert!(player.observe(false).double_refused);
    *player.exchange.output.lock().unwrap() = Output::default();
    assert!(!player.observe(false).double_refused);
    assert_eq!(shown(&mut player), (None, shared));
    play(&mut player);
    assert_eq!(shown(&mut player), (Some(true), own));
    assert_eq!(GameDisplay::load(profile, [8; 32]).saved, None);

    let accepted = player.toggle_own_display(profile);
    settle(&mut player, accepted);
    assert_eq!(shown(&mut player), (Some(false), shared));

    // Its own wait, also through a change to the shared ones and a new start.
    let other = shared.toggle_sharp();
    let accepted = player.change_display(profile, other);
    settle(&mut player, accepted);
    *player.exchange.output.lock().unwrap() = Output::default();
    assert!(!player.observe(false).own_display_kept);
    play(&mut player);
    assert!(player.observe(false).own_display_kept);
    assert_eq!(shown(&mut player), (Some(false), other));
    let accepted = player.toggle_own_display(profile);
    settle(&mut player, accepted);
    assert!(!player.observe(false).own_display_kept);
    assert_eq!(shown(&mut player), (Some(true), own));
    assert_eq!(crate::DisplaySettings::load(profile).unwrap(), other);

    // Deleting them, in use or kept, leaves the shared ones and other games.
    let path = profile.join(format!("display-{}.bin", "07".repeat(32)));
    let kept = crate::DisplaySettings::load_game(profile, digest).unwrap();
    crate::DisplaySettings::save_game(kept.unwrap(), profile, [8; 32], None).unwrap();
    for in_use in [true, false] {
        if !in_use {
            for _ in 0..2 {
                let accepted = player.toggle_own_display(profile);
                settle(&mut player, accepted);
            }
            // The new ones started from the shared ones.
            assert!(player.observe(false).own_display_kept);
        }
        let accepted = player.delete_own_display(profile);
        settle(&mut player, accepted);
        assert_eq!(shown(&mut player), (Some(false), other));
        assert!(!player.observe(false).own_display_kept && !path.exists());
        assert!(!player.delete_own_display(profile), "only once");
    }
    assert_eq!(crate::DisplaySettings::load(profile).unwrap(), other);
    assert_eq!(GameDisplay::load(profile, [8; 32]).saved, kept);
    let accepted = player.toggle_own_display(profile);
    settle(&mut player, accepted);
    assert_eq!(shown(&mut player), (Some(true), other));
    let accepted = player.delete_own_display(profile);
    settle(&mut player, accepted);
    let accepted = player.change_display(profile, shared);
    settle(&mut player, accepted);

    // With an unusable file the game has the shared settings. A change was
    // meant for the game, so it must not reach every other one instead.
    for (bytes, problem, kept) in [
        (&b"damaged"[..], Unusable::Damaged, "unusable"),
        (b"P64DSG\xff and more", Unusable::Newer, "unusable-2"),
    ] {
        fs::write(&path, bytes).unwrap();
        play(&mut player);
        assert_eq!(shown(&mut player), (None, shared));
        assert_eq!(player.observe(false).display_problem, Some(problem));
        assert!(!player.toggle_own_display(profile));
        assert!(!player.change_display(profile, own));
        assert!(!player.delete_own_display(profile));

        // The repair keeps the file and lets the game have its own again.
        assert!(!player.repair_own_buttons(profile), "nothing to repair");
        let accepted = player.repair_own_display(profile);
        settle(&mut player, accepted);
        assert_eq!(shown(&mut player), (Some(false), shared));
        assert_eq!(player.observe(false).display_problem, None);
        assert_eq!(crate::DisplaySettings::load(profile).unwrap(), shared);
        assert_eq!(fs::read(path.with_extension(kept)).unwrap(), bytes);
        assert!(!player.repair_own_display(profile), "only once");
        play(&mut player);
        assert_eq!(shown(&mut player), (Some(false), shared));
        let accepted = player.toggle_own_display(profile);
        settle(&mut player, accepted);
        let accepted = player.change_display(profile, own);
        settle(&mut player, accepted);
        assert_eq!(shown(&mut player), (Some(true), own));
    }

    // Another window repaired it first, and the game has settings again.
    let good = fs::read(&path).unwrap();
    fs::write(&path, b"damaged").unwrap();
    play(&mut player);
    fs::write(&path, &good).unwrap();
    assert!(player.repair_own_display(profile));
    wake.recv_timeout(Duration::from_secs(10)).unwrap();
    let view = player.observe(false);
    assert_eq!(view.edit_result, Some(EditResult::Failed));
    assert_eq!(view.display_problem, Some(Unusable::Damaged));
    assert_eq!(fs::read(&path).unwrap(), good);

    // Nothing says what a file has that can't be read at all.
    fs::remove_file(&path).unwrap();
    fs::create_dir(&path).unwrap();
    play(&mut player);
    assert_eq!(
        player.observe(false).display_problem,
        Some(Unusable::Unread)
    );
    assert!(!player.repair_own_display(profile));
    assert!(!player.change_display(profile, own));
    assert!(path.is_dir());
    player.finish().unwrap();
}

#[test]
fn a_game_whose_saved_paks_are_unusable_can_follow_the_profile_again() {
    let scratch = Scratch::new("repair-ports");
    let profile = &scratch.0;
    let (posted, wake) = mpsc::channel();
    let mut player = Player::new(move || {
        let _ = posted.send(());
    })
    .unwrap();
    let digest = [7; 32];
    let play = |player: &mut Player| {
        let (game_ports, game_ports_problem) = load_game_ports(profile, digest);
        let opened = Opened {
            active: flash_guest(profile, 0xff),
            game_ports,
            game_ports_problem,
            game_display: GameDisplay::default(),
            game_start: None,
            game_start_problem: None,
            wider_view: GameView::default(),
            engine: EngineChoice::DEFAULT,
            double_refused: false,
            game_buttons: GameButtons::default(),
            cheats: None,
        };
        let mut output = player.exchange.output.lock().unwrap();
        opened.publish(&mut output);
        output.phase = Phase::Paused;
        output.save_digest = digest;
        // The card in the game now, which a repair leaves alone.
        output.cards[0] = 3;
    };
    let settle = |player: &mut Player, accepted: bool, expected| {
        assert!(accepted);
        wake.recv_timeout(Duration::from_secs(10)).unwrap();
        let view = player.observe(false);
        assert_eq!(view.edit_result, Some(expected));
        view
    };
    assert!(!player.repair_game_ports(profile), "no game");
    play(&mut player);
    assert!(!player.repair_game_ports(profile), "nothing to repair");

    let rumble = GameChoice::Pak(Some(PakPreference::Manual(PakChoice::Rumble)));
    let path = profile.join(format!("ports-{}.bin", "07".repeat(32)));
    // The newest record of this build, cut short, is damaged. It named card 3.
    let mut cut = b"P64PRT\x04".to_vec();
    cut.extend(digest);
    cut.extend([3, 3, 3, 3, 8]);
    for (bytes, problem, kept) in [
        (cut, Unusable::Damaged, "unusable"),
        (
            b"P64PRT\x05 and more".to_vec(),
            Unusable::Newer,
            "unusable-2",
        ),
    ] {
        fs::write(&path, &bytes).unwrap();
        play(&mut player);
        let view = player.observe(false);
        assert_eq!(view.game_settings_problem, Some(problem));
        assert!(view.game_settings.is_none() && view.next_ports.is_none());
        assert!(!player.save_game_port(profile, 0, rumble));

        let accepted = player.repair_game_ports(profile);
        let view = settle(&mut player, accepted, EditResult::Saved);
        assert_eq!(view.game_settings_problem, None);
        assert_eq!(view.game_settings, Some(GamePorts::default().into()));
        assert!(view.next_ports.is_some());
        assert_eq!(view.cards[0], 3);
        assert_eq!(fs::read(path.with_extension(kept)).unwrap(), bytes);
        assert!(!path.exists());
        assert!(!player.repair_game_ports(profile), "only once");

        // Its own choices can be saved again, and the next launch has them.
        let accepted = player.save_game_port(profile, 0, rumble);
        settle(&mut player, accepted, EditResult::Saved);
        play(&mut player);
        assert_eq!(player.observe(false).game_settings.unwrap().paks[0], rumble);
    }

    // Another window repaired it first, and the game has choices again.
    let good = fs::read(&path).unwrap();
    fs::write(&path, b"damaged").unwrap();
    play(&mut player);
    fs::write(&path, &good).unwrap();
    let accepted = player.repair_game_ports(profile);
    let view = settle(&mut player, accepted, EditResult::Failed);
    assert_eq!(view.game_settings_problem, Some(Unusable::Damaged));
    assert!(view.game_settings.is_none() && view.next_ports.is_none());
    assert_eq!(fs::read(&path).unwrap(), good);

    // Nothing says what a file has that can't be read at all.
    fs::remove_file(&path).unwrap();
    fs::create_dir(&path).unwrap();
    play(&mut player);
    let view = player.observe(false);
    assert_eq!(view.game_settings_problem, Some(Unusable::Unread));
    assert!(!player.repair_game_ports(profile));
    assert!(path.is_dir());
    player.finish().unwrap();
}

#[test]
fn a_game_keeps_its_own_buttons_apart_from_the_shared_ones() {
    let scratch = Scratch::new("game-buttons");
    let profile = &scratch.0;
    let (posted, wake) = mpsc::channel();
    let mut player = Player::new(move || {
        let _ = posted.send(());
    })
    .unwrap();
    let digest = [7; 32];
    let play = |player: &mut Player| {
        let opened = Opened {
            active: flash_guest(profile, 0xff),
            game_ports: None,
            game_ports_problem: None,
            game_display: GameDisplay::default(),
            game_start: None,
            game_start_problem: None,
            wider_view: GameView::default(),
            engine: EngineChoice::DEFAULT,
            double_refused: false,
            game_buttons: GameButtons::load(profile, digest),
            cheats: None,
        };
        let mut output = player.exchange.output.lock().unwrap();
        opened.publish(&mut output);
        output.phase = Phase::Paused;
        output.save_digest = digest;
    };
    let settle = |player: &mut Player, accepted: bool| {
        assert!(accepted);
        wake.recv_timeout(Duration::from_secs(10)).unwrap();
        assert_eq!(player.observe(false).edit_result, Some(EditResult::Saved));
    };
    // Whether the game has its own, and the sources of A on two ports.
    let shown = |player: &mut Player| {
        let own = player.observe(false).own_buttons;
        (own, [0, 3].map(|port| player.pad_source(port, 0).unwrap()))
    };
    assert_eq!(shown(&mut player), (None, [0, 0]));
    assert!(!player.toggle_own_buttons(profile), "no game");
    // The shared ones can change before any game.
    let accepted = player.change_pad(profile, 0, Some((0, 14)));
    settle(&mut player, accepted);
    assert_eq!(shown(&mut player), (None, [14, 0]));
    play(&mut player);
    assert_eq!(shown(&mut player), (Some(false), [14, 0]));
    let shared = PadBindings::load(profile).unwrap();

    // The game starts from what is in use, and then changes alone.
    let accepted = player.toggle_own_buttons(profile);
    settle(&mut player, accepted);
    assert_eq!(shown(&mut player), (Some(true), [14, 0]));
    let accepted = player.change_pad(profile, 3, Some((0, 15)));
    settle(&mut player, accepted);
    let accepted = player.change_pad(profile, 0, None);
    settle(&mut player, accepted);
    assert_eq!(shown(&mut player), (Some(true), [0, 15]));
    assert_eq!(PadBindings::load(profile).unwrap(), shared);

    // The next start of the game has them, and no other game does.
    *player.exchange.output.lock().unwrap() = Output::default();
    assert_eq!(shown(&mut player), (None, [14, 0]));
    assert!(GameButtons::load(profile, [8; 32]).saved.is_none());
    play(&mut player);
    assert_eq!(shown(&mut player), (Some(true), [0, 15]));

    // They wait while the game uses the shared ones, which then change.
    let accepted = player.toggle_own_buttons(profile);
    settle(&mut player, accepted);
    assert_eq!(shown(&mut player), (Some(false), [14, 0]));
    let accepted = player.change_pad(profile, 0, Some((0, 16)));
    settle(&mut player, accepted);
    assert_eq!(shown(&mut player), (Some(false), [16, 0]));
    let accepted = player.toggle_own_buttons(profile);
    settle(&mut player, accepted);
    assert_eq!(shown(&mut player), (Some(true), [0, 15]));

    // Deleting them, in use or kept, leaves the shared ones on every port.
    let path = profile.join(format!("gamepads-{}.bin", "07".repeat(32)));
    let shared = PadBindings::load(profile).unwrap();
    for in_use in [true, false] {
        if !in_use {
            for own in [[16, 0]; 2] {
                let accepted = player.toggle_own_buttons(profile);
                settle(&mut player, accepted);
                assert_eq!(shown(&mut player).1, own);
            }
        }
        assert_eq!(player.observe(false).own_buttons_kept, !in_use);
        let accepted = player.delete_own_buttons(profile);
        settle(&mut player, accepted);
        assert_eq!(shown(&mut player), (Some(false), [16, 0]));
        assert!(!player.observe(false).own_buttons_kept && !path.exists());
        assert!(!player.delete_own_buttons(profile), "only once");
    }
    assert_eq!(PadBindings::load(profile).unwrap(), shared);

    // With an unusable file the game has the shared buttons, and a change
    // must not reach every other game instead.
    fs::write(&path, b"damaged").unwrap();
    play(&mut player);
    assert_eq!(shown(&mut player), (None, [16, 0]));
    assert_eq!(
        player.observe(false).buttons_problem,
        Some(Unusable::Damaged)
    );
    assert!(!player.toggle_own_buttons(profile));
    assert!(!player.delete_own_buttons(profile));
    assert!(!player.change_pad(profile, 3, Some((0, 14))));
    assert!(!player.change_pad(profile, 3, None));
    let shared = PadBindings::load(profile).unwrap();

    let accepted = player.repair_own_buttons(profile);
    settle(&mut player, accepted);
    assert_eq!(shown(&mut player), (Some(false), [16, 0]));
    assert_eq!(player.observe(false).buttons_problem, None);
    assert_eq!(PadBindings::load(profile).unwrap(), shared);
    let kept = path.with_extension("unusable");
    assert_eq!(fs::read(&kept).unwrap(), b"damaged");
    // Editing goes on as before, with the shared ones and the game's own.
    let accepted = player.change_pad(profile, 3, Some((0, 14)));
    settle(&mut player, accepted);
    let accepted = player.toggle_own_buttons(profile);
    settle(&mut player, accepted);
    assert_eq!(shown(&mut player), (Some(true), [16, 14]));
    play(&mut player);
    assert_eq!(shown(&mut player), (Some(true), [16, 14]));
    player.finish().unwrap();
}

/// A worker playing an idle guest that waits for interrupts. With `video`
/// the guest starts the VI, so every request reaches a field. Without it
/// every request ends at its budget.
fn advancing_player(label: &str, video: bool) -> (Scratch, Player) {
    let mut code = if video {
        guest::vi_ntsc(0x2000)
    } else {
        Vec::new()
    };
    code.extend([0x1000_ffff, 0]); // wait for interrupts
    running_player(label, code)
}

fn running_player(label: &str, code: Vec<u32>) -> (Scratch, Player) {
    let scratch = Scratch::new(label);
    let profile = scratch.0.clone();
    let (start, held) = mpsc::channel();
    // The session belongs to the worker thread.
    let mut player = Player::spawn(move |exchange, requests| {
        let mut active = boot(&profile, "idle.z64", guest::rom(code));
        active.presence[0] = Presence::Connected;
        {
            let mut output = exchange.output.lock().unwrap();
            output.state_unkept = active.state_files.failed();
            output.states_kept = active.state_files.kept();
        }
        held.recv_timeout(ADVANCE_TIMEOUT).unwrap();
        run(exchange, requests, &|| {}, Some(active))
    })
    .unwrap();
    // Home and a stopped game have no timed play to hold.
    assert!(!player.request(Action::Advance));
    player.exchange.observation().phase = Phase::Paused;
    assert!(!player.request(Action::Advance));
    player.exchange.observation().phase = Phase::Playing;
    start.send(()).unwrap();
    (scratch, player)
}

/// Only ends a test that stops getting anywhere. A guest boots for seconds
/// on a busy runner.
const ADVANCE_TIMEOUT: Duration = Duration::from_secs(60);

/// Late fields that a paced schedule may repay at once, which a stalled
/// runner causes, and a few for the two ends of a measurement.
const FIELD_SLACK: f64 = 16.0 + 4.0;

/// Let play run for a second at a time until a field came, and return the
/// views around it. No second may bring more fields than `most` allows. The
/// clock starts before the first view and stops after the last, so a stall of
/// this thread can only make the time longer. How fast play gets depends on
/// the runner, so the exact schedule has a test of its own.
fn play_at_most(player: &mut Player, most: impl Fn(f64) -> f64) -> (Observation, Observation) {
    let end = Instant::now() + ADVANCE_TIMEOUT;
    let mut start = None;
    loop {
        let since = Instant::now();
        let first = player.observe(false);
        thread::sleep(Duration::from_secs(1));
        let later = player.observe(false);
        let fields = (later.revision.field - first.revision.field) as f64;
        let bound = most(since.elapsed().as_secs_f64());
        assert!(fields <= bound, "{fields} fields, expected at most {bound}");
        start.get_or_insert(first);
        if fields > 0.0 {
            return (start.unwrap(), later);
        }
        assert!(Instant::now() < end, "no field came");
    }
}

fn wait_for(player: &mut Player, done: &dyn Fn(&Observation) -> bool) -> Observation {
    let end = Instant::now() + ADVANCE_TIMEOUT;
    loop {
        let view = player.observe(false);
        if done(&view) {
            return view;
        }
        assert!(
            Instant::now() < end,
            "frame advance did not settle: {:?} {:?} {:?} field {}",
            view.phase,
            view.pending,
            view.problem,
            view.revision.field
        );
        thread::sleep(Duration::from_millis(2));
    }
}

fn advance(player: &mut Player, steps: u64) -> Observation {
    assert!(player.request(Action::Advance));
    wait_for(player, &|view| {
        view.hold.is_some_and(|hold| hold.steps == steps)
    })
}

#[test]
fn frame_advance_holds_play_and_runs_one_request_with_held_controls_per_step() {
    let (_scratch, mut player) = advancing_player("advance", true);
    wait_for(&mut player, &|view| view.revision.field >= 2);

    // A run toward a Pak change ends in its own pause and is never held.
    player.exchange.observation().pak_run = true;
    assert!(!player.request(Action::Advance));
    player.exchange.observation().pak_run = false;

    // The first request only holds. Timed play stops.
    assert!(player.request(Action::Advance));
    let holding = wait_for(&mut player, &|view| view.hold.is_some());
    assert_eq!(holding.hold, Some(Hold::default()));
    // The 1x run and its window end with the hold, before any step.
    assert_eq!(holding.worker_run.requests, 0);
    assert_eq!((holding.window_guest_ns, holding.window_work_ns), (0, 0));

    // Each later request runs one guest request with the controls held now:
    // keyboard X is A on controller 1 by default.
    player.exchange.observation().input_digest = Some(pinch64_host::InputDigest::default());
    let mut expected = pinch64_host::InputDigest::default();
    let a = ControllerState {
        buttons: 0x8000,
        x: 0,
        y: 0,
    };
    let mut ticks = holding.guest_ticks;
    for (step, keys, state) in [
        (1, 1 << 8, a),
        (2, 1 << 8, a),
        (3, 0, ControllerState::default()),
    ] {
        player.set_keys(keys, true, true);
        expected.record(&[Some(state), None, None, None]);
        let view = advance(&mut player, step);
        assert_eq!(
            view.hold,
            Some(Hold {
                steps: step,
                fields: step,
                blank: false
            })
        );
        // Exactly one field per step: no timed field ran while held.
        assert_eq!(view.revision.field, holding.revision.field + step);
        assert!(view.guest_ticks > ticks);
        ticks = view.guest_ticks;
        assert_eq!(view.input_digest, Some(expected.clone().finish()));
        assert_eq!((view.phase, view.pending), (Phase::Playing, Pending::None));
        // Held steps stay out of pacing and input-sampling totals.
        assert_eq!(view.pacing_health.requests, holding.pacing_health.requests);
        assert_eq!(
            view.keyboard_sampling.samples,
            holding.keyboard_sampling.samples
        );
    }

    // A step queued before a pause never runs after it.
    {
        let mut output = player.exchange.observation();
        let requests = player.requests.as_ref().unwrap();
        requests.send(Action::Advance).unwrap();
        output.pending = Pending::Pausing;
        requests.send(Action::Pause).unwrap();
    }
    let paused = wait_for(&mut player, &|view| view.pending == Pending::None);
    assert_eq!((paused.phase, paused.hold), (Phase::Paused, None));
    assert_eq!(paused.guest_ticks, ticks);
    assert_eq!(paused.revision.field, holding.revision.field + 3);
    assert!(!player.request(Action::Advance));

    // Resume returns to timed play.
    assert!(player.request(Action::Resume));
    let resumed = wait_for(&mut player, &|view| {
        view.pending == Pending::None && view.revision.field > paused.revision.field + 2
    });
    assert_eq!((resumed.phase, resumed.hold), (Phase::Playing, None));
    assert_eq!(
        resumed.worker_run.guest_ticks,
        resumed.guest_ticks - paused.guest_ticks
    );
    player.finish().unwrap();
}

#[test]
fn a_frame_advance_step_without_a_field_ends_at_the_request_budget() {
    let (_scratch, mut player) = advancing_player("advance-blank", false);
    wait_for(&mut player, &|view| view.guest_ticks > 0);
    assert!(player.request(Action::Advance));
    let holding = wait_for(&mut player, &|view| view.hold.is_some());
    let view = advance(&mut player, 1);
    assert_eq!(
        view.hold,
        Some(Hold {
            steps: 1,
            fields: 0,
            blank: true
        })
    );
    assert_eq!(view.revision.field, holding.revision.field);
    assert_eq!(view.revision.field, 0);
    assert!(view.guest_ticks > holding.guest_ticks);
    assert_eq!(view.worker_run.guest_ticks, 0);
    assert_eq!((view.phase, view.problem), (Phase::Playing, Problem::None));
    assert!(player.request(Action::Pause));
    let paused = wait_for(&mut player, &|view| view.pending == Pending::None);
    assert_eq!(paused.guest_ticks, view.guest_ticks);
    assert!(player.request(Action::Resume));
    let resumed = wait_for(&mut player, &|view| view.worker_run.requests >= 2);
    assert_eq!(resumed.revision.field, 0);
    assert_eq!(
        resumed.worker_run.guest_ticks,
        resumed.guest_ticks - paused.guest_ticks
    );
    player.finish().unwrap();
}

#[test]
fn fast_forward_runs_uncapped_outside_paced_health_and_returns_to_1x() {
    let (_scratch, mut player) = advancing_player("fast-forward", true);
    let paced = wait_for(&mut player, &|view| view.revision.field >= 2);
    assert_eq!(paced.fast_forward, None);

    player.set_fast_forward(true);
    let start = wait_for(&mut player, &|view| view.fast_forward.is_some());
    // A speed appears once a measurement window ends.
    wait_for(&mut player, &|view| {
        view.fast_forward.is_some_and(|fast| fast.speed.is_some())
    });
    let (first, fast) = play_at_most(&mut player, |_| f64::INFINITY);
    let fields = (fast.revision.field - first.revision.field) as f64;
    let guest =
        (fast.guest_ticks - first.guest_ticks) as f64 / pinch64_host::GUEST_TICKS_PER_SECOND as f64;
    // The guest runs near 60 fields a second.
    assert!(
        (guest * 60.0 - fields).abs() < 2.0 + fields * 0.01,
        "{fields} fields, {guest} s"
    );
    // Uncapped requests never wait, so paced health excludes them.
    assert_eq!(fast.pacing_health.requests, start.pacing_health.requests);
    assert!(fast.pacing_health.uncapped_requests > start.pacing_health.uncapped_requests);
    assert_eq!(paced.pacing_health.uncapped_requests, 0);
    assert_eq!(fast.worker_run.requests, 0);

    // Release returns to the 1x schedule.
    player.set_fast_forward(false);
    wait_for(&mut player, &|view| {
        view.fast_forward.is_none() && view.pacing_health.requests > fast.pacing_health.requests
    });
    let (normal, later) = play_at_most(&mut player, |elapsed| elapsed * 60.0 + FIELD_SLACK);
    assert!(later.pacing_health.requests > normal.pacing_health.requests);

    // Frame advance ends it even while the request is still on.
    player.set_fast_forward(true);
    wait_for(&mut player, &|view| view.fast_forward.is_some());
    assert!(player.request(Action::Advance));
    let held = wait_for(&mut player, &|view| view.hold.is_some());
    assert_eq!(held.fast_forward, None);
    player.set_fast_forward(false);
    assert!(player.request(Action::Pause));
    wait_for(&mut player, &|view| view.pending == Pending::None);
    assert!(player.request(Action::Resume));
    wait_for(&mut player, &|view| {
        view.pending == Pending::None && view.hold.is_none()
    });

    // A pause ends it even while the request is still on, and the paused
    // view never reports it.
    player.set_fast_forward(true);
    wait_for(&mut player, &|view| view.fast_forward.is_some());
    assert!(player.request(Action::Pause));
    let paused = wait_for(&mut player, &|view| view.pending == Pending::None);
    assert_eq!((paused.phase, paused.fast_forward), (Phase::Paused, None));
    player.set_fast_forward(false);
    assert!(player.request(Action::Resume));
    let resumed = wait_for(&mut player, &|view| {
        view.pending == Pending::None && view.revision.field > paused.revision.field
    });
    assert_eq!(
        (resumed.phase, resumed.fast_forward),
        (Phase::Playing, None)
    );
    player.finish().unwrap();
}

#[test]
fn fast_forward_pictures_keep_a_60_hz_host_schedule_and_speed_needs_a_whole_window() {
    // Simulate steps of a fixed host length for one second at several
    // speeds. Pictures stay near 60 a second whenever steps are shorter.
    let period = FastRun::PICTURE_PERIOD;
    for (step, expected) in [
        (period * 2, 30..=30),
        (period * 5 / 6, 58..=60),
        (period / 2, 59..=61),
        (period / 3, 59..=61),
        (period / 10, 59..=61),
    ] {
        let origin = Instant::now();
        let mut run = FastRun::new(origin, 0);
        let mut now = origin;
        let mut pictures = 0;
        while now < origin + Duration::from_secs(1) {
            let pictured = run.picture_due(now);
            pictures += u32::from(pictured);
            run.finish_step(now, now + step, pictured);
            now += step;
        }
        assert!(
            expected.contains(&pictures),
            "{step:?}: {pictures} pictures"
        );
    }

    let start = Instant::now();
    let mut run = FastRun::new(start, 1_000);
    assert_eq!(
        run.observe(start + Duration::from_millis(249), u64::MAX),
        None
    );
    // Two guest seconds in a quarter host second.
    let ticks = 1_000 + 2 * pinch64_host::GUEST_TICKS_PER_SECOND;
    let speed = run.observe(start + FastRun::WINDOW, ticks).unwrap();
    assert!((speed - 8.0).abs() < 1e-3, "{speed}");
    // The next window starts there.
    assert_eq!(
        run.observe(
            start + FastRun::WINDOW * 2 - Duration::from_millis(1),
            ticks
        ),
        None
    );
}

#[test]
fn slow_motion_runs_at_half_speed_outside_paced_health_and_yields_to_fast_forward() {
    let (_scratch, mut player) = advancing_player("slow-motion", true);
    let paced = wait_for(&mut player, &|view| view.revision.field >= 2);
    assert!(!paced.slow_motion);

    player.set_slow_motion(true);
    wait_for(&mut player, &|view| {
        view.slow_motion && view.pacing_health.slow_requests > 0
    });
    // Late slow fields are repaid only up to 267 ms, which is 8 of them.
    let (slow, later) = play_at_most(&mut player, |elapsed| elapsed * 30.0 + 8.0 + 4.0);
    assert_eq!(later.pacing_health.requests, slow.pacing_health.requests);
    assert!(later.pacing_health.slow_requests > slow.pacing_health.slow_requests);
    // Slow waits stay out of the 1x wait totals.
    let waits = |view: &Observation| {
        (
            view.pacing_health.requested_wait_ns,
            view.pacing_health.elapsed_wait_ns,
        )
    };
    assert_eq!(waits(&later), waits(&slow));
    assert_eq!(later.worker_run.requests, 0);

    // Fast-forward takes precedence while both are on.
    player.set_fast_forward(true);
    wait_for(&mut player, &|view| {
        view.fast_forward.is_some() && !view.slow_motion
    });
    player.set_fast_forward(false);
    wait_for(&mut player, &|view| {
        view.fast_forward.is_none() && view.slow_motion
    });

    // A pause ends it; resuming with it off returns to 1x.
    assert!(player.request(Action::Pause));
    let paused = wait_for(&mut player, &|view| view.pending == Pending::None);
    assert!(!paused.slow_motion);
    player.set_slow_motion(false);
    assert!(player.request(Action::Resume));
    let resumed = wait_for(&mut player, &|view| {
        view.pending == Pending::None && view.pacing_health.requests > paced.pacing_health.requests
    });
    assert!(!resumed.slow_motion);
    // 1x waits count again.
    let paced_again = wait_for(&mut player, &|view| {
        view.pacing_health.requested_wait_ns > later.pacing_health.requested_wait_ns
    });
    assert!(paced_again.pacing_health.elapsed_wait_ns > later.pacing_health.elapsed_wait_ns);
    player.finish().unwrap();
}

/// Check the deadline that each step sets, without waiting for it. Late steps
/// only delay this: a few that end before their deadlines are enough.
#[test]
fn each_speed_spaces_its_steps_by_its_share_of_the_guest_time() {
    let scratch = Scratch::new("speed-steps");
    let mut code = guest::vi_ntsc(0x2000);
    code.extend([0x1000_ffff, 0]);
    let mut active = boot(&scratch.0, "idle.z64", guest::rom(code));
    let exchange = Exchange::default();
    exchange.observation().phase = Phase::Playing;
    let ticks = |active: &Active| active.session.machine().observe_cpu().time.ticks();
    let mut step = || {
        let before = ticks(&active);
        let deadline = active.step(&exchange, &|| {}, true);
        let end = Instant::now();
        let elapsed =
            (ticks(&active) - before) as f64 / pinch64_host::GUEST_TICKS_PER_SECOND as f64;
        (deadline, end, elapsed)
    };
    let choose = |fast, slow, fast_limit, slow_speed| {
        *exchange.speed.lock().unwrap() = SpeedSettings {
            fast_limit,
            slow_speed,
            ..SpeedSettings::default()
        };
        exchange.fast_forward.store(fast, Ordering::Relaxed);
        exchange.slow_motion.store(slow, Ordering::Relaxed);
    };

    // A limit scales the wait alike at any value. These leave a slow runner
    // time to end a step early.
    for (fast, slow, speed) in [
        (false, false, 1.0),
        (true, false, 0.5),
        (true, false, 0.25),
        (false, true, 0.5),
        (false, true, 0.25),
        (false, false, 1.0),
    ] {
        // One 1x step first, so fast-forward starts afresh each time. These
        // steps do not wait, so its last deadline can still lie ahead.
        choose(false, false, 0, 50);
        step();
        // Uncapped play never waits.
        choose(true, false, 0, 50);
        for _ in 0..20 {
            let (deadline, end, _) = step();
            assert!(deadline <= end, "uncapped play waits");
        }
        let percent = (speed * 100.0) as u8;
        choose(fast, slow, percent.into(), percent);
        // Two steps which end before their deadlines are not late, so the
        // deadlines are exactly one share of the guest time apart.
        let give_up = Instant::now() + ADVANCE_TIMEOUT;
        let mut last = None;
        let mut exact = 0;
        while exact < 5 {
            assert!(Instant::now() < give_up, "{speed}x: every step was late");
            let begun = Instant::now();
            let (deadline, end, elapsed) = step();
            let share = elapsed / speed;
            let early = deadline > end;
            if last.is_none() {
                let wait = deadline.saturating_duration_since(end).as_secs_f64();
                assert!(wait <= share + 1e-6, "{speed}x starts {wait} s ahead");
                // Leaving fast-forward starts a new schedule, so the time
                // before is not repaid. A limit's began with fast-forward.
                let after = deadline.duration_since(begun).as_secs_f64();
                assert!(fast || after >= share - 1e-6, "{speed}x repays old time");
            } else if let Some(Some(last)) = last
                && early
            {
                let apart = deadline.duration_since(last).as_secs_f64();
                assert!(
                    (apart - share).abs() < 1e-6,
                    "{speed}x: {apart} s, {share} s"
                );
                exact += 1;
            }
            last = Some(early.then_some(deadline));
        }
    }
}

#[test]
fn speed_settings_limit_fast_forward_and_set_the_slow_motion_speed() {
    let (_scratch, mut player) = advancing_player("speed-settings", true);
    wait_for(&mut player, &|view| view.revision.field >= 2);
    let waits = |view: &Observation| {
        (
            view.pacing_health.requested_wait_ns,
            view.pacing_health.elapsed_wait_ns,
        )
    };

    // A 150% limit: at most 90 fields a second, and its waits stay out of
    // the 1x totals.
    player.set_speed(SpeedSettings {
        fast_limit: 150,
        slow_speed: 25,
        ..SpeedSettings::default()
    });
    player.set_fast_forward(true);
    wait_for(&mut player, &|view| {
        view.fast_forward.is_some() && view.pacing_health.uncapped_requests > 0
    });
    let (first, later) = play_at_most(&mut player, |elapsed| elapsed * 90.0 + FIELD_SLACK);
    assert_eq!(waits(&later), waits(&first));
    assert_eq!(later.pacing_health.requests, first.pacing_health.requests);

    // Quarter-speed slow motion: at most 15 fields a second.
    player.set_fast_forward(false);
    player.set_slow_motion(true);
    wait_for(&mut player, &|view| {
        view.slow_motion && view.fast_forward.is_none()
    });
    // As above, 267 ms of these are 4 fields.
    let (first, later) = play_at_most(&mut player, |elapsed| elapsed * 15.0 + 4.0 + 3.0);
    assert_eq!(waits(&later), waits(&first));
    player.finish().unwrap();
}

#[test]
fn fast_forward_sound_is_optional_and_stays_outside_audio_health() {
    use super::StepAudio::*;
    // (halted, paced, fast-forward, fast-forward sound setting)
    assert_eq!(StepAudio::new(false, true, false, false), Play);
    assert_eq!(StepAudio::new(false, true, false, true), Play);
    assert_eq!(StepAudio::new(false, false, true, false), Mute);
    assert_eq!(StepAudio::new(false, false, true, true), PlayOutsideHealth);
    // Slow motion stays muted whatever the setting.
    assert_eq!(StepAudio::new(false, false, false, true), Mute);
    assert_eq!(StepAudio::new(true, true, false, false), Mute);
    assert_eq!(StepAudio::new(true, false, true, true), Mute);
}

#[test]
fn a_quick_save_during_play_keeps_playing_on_a_fresh_schedule() {
    let (_scratch, mut player) = advancing_player("quick-save", true);
    let before = wait_for(&mut player, &|view| view.revision.field >= 30);
    assert!(player.request(Action::CaptureState));
    let saved = wait_for(&mut player, &|view| view.pending == Pending::None);
    // The paced run restarts after the capture, so its time is no late
    // step and starts no catch-up burst.
    assert!(
        saved.worker_run.requests < before.worker_run.requests,
        "{} then {} paced requests",
        before.worker_run.requests,
        saved.worker_run.requests
    );
    assert_eq!(saved.phase, Phase::Playing);
    assert_eq!(saved.state_result, StateResult::Captured);
    assert!(saved.has_state);
    // Play goes on after the capture.
    let field = saved.revision.field;
    wait_for(&mut player, &|view| view.revision.field >= field + 2);
    // Pausing clears the result, as Resume does.
    assert!(player.request(Action::Pause));
    let paused = wait_for(&mut player, &|view| view.pending == Pending::None);
    assert_eq!(paused.state_result, StateResult::Idle);
    assert!(paused.has_state);
    assert!(player.request(Action::Resume));
    wait_for(&mut player, &|view| {
        view.phase == Phase::Playing && view.pending == Pending::None
    });
    // A frame advance hold only captures from the pause menu.
    advance(&mut player, 0);
    assert!(!player.request(Action::CaptureState));
    // So does a run toward a Pak change, which pauses itself.
    player.exchange.observation().hold = None;
    player.exchange.observation().pak_run = true;
    assert!(!player.request(Action::CaptureState));
    player.finish().unwrap();
}

#[test]
fn every_step_applies_the_cheats_and_a_restart_keeps_them() {
    let scratch = Scratch::new("cheat-steps");
    let mut active = flash_guest(&scratch.0, 0xff);
    let codes = Cheats::parse("80003000 0063\nF1003002 1234", 4 << 20).unwrap();
    active.session.set_cheats(Some(codes));
    let exchange = Exchange::default();
    let held = |active: &Active| {
        let mut bytes = [0; 4];
        let address = pinch64_core::PhysicalAddress(0x3000);
        active
            .session
            .machine()
            .load_for_host(address, &mut bytes)
            .map(|()| bytes)
    };
    for _ in 0..2 {
        // Codes start at the first step that finds the picture on.
        for _ in 0..4 {
            active.step(&exchange, &|| {}, false);
        }
        assert_eq!(held(&active), Ok([0x63, 0, 0x12, 0x34]));
        active.restart(&exchange);
        assert_ne!(held(&active), Ok([0x63, 0, 0x12, 0x34]));
    }
}

#[test]
fn a_held_repeat_button_reaches_the_game_as_presses() {
    use super::presence_tests::{REPLY, polling_rom};
    const A: u16 = 0x8000;
    let scratch = Scratch::new("repeats");
    let reading = boot(&scratch.0, "reads.z64", polling_rom());
    let deaf = flash_guest(&scratch.0, 0xff);
    // The second game never reads a controller, so its first press stays.
    for (mut active, presses) in [(reading, [A, A, A, 0, 0, 0, A, A, A, 0]), (deaf, [A; 10])] {
        let reads = presses.contains(&0);
        active.presence = [Presence::Auto; gamepad::PORTS];
        let exchange = Exchange::default();
        exchange.output.lock().unwrap().input_digest = Some(Default::default());
        let pad = ControllerState {
            buttons: A,
            x: 0,
            y: 0,
        };
        {
            let mut input = exchange.input.lock().unwrap();
            // Controller 1 holds the same button without the setting.
            input.set_toggles(Toggles {
                repeats: [0, A, 0, 0],
                ..Toggles::default()
            });
            input.set_keyboard(ControllerState::default(), true);
            input.set_gamepads([Some(pad), Some(pad), None, None], true);
        }
        let mut expected = pinch64_host::InputDigest::default();
        for (step, buttons) in presses.into_iter().enumerate() {
            active.step(&exchange, &|| {}, false);
            expected.record(&[
                Some(pad),
                Some(ControllerState { buttons, ..pad }),
                None,
                None,
            ]);
            let digest = exchange.output.lock().unwrap().input_digest.clone();
            assert_eq!(
                digest.unwrap().finish(),
                expected.clone().finish(),
                "step {step}, reads {reads}"
            );
            if reads {
                // Each reply follows three bytes of its seven-byte packet.
                let machine = active.session.machine();
                let reply = |port: u32| {
                    let address = pinch64_core::PhysicalAddress(REPLY + 7 * port + 3);
                    machine.observe_bytes(address, 2).unwrap().to_vec()
                };
                assert_eq!(reply(0), A.to_be_bytes(), "step {step}");
                assert_eq!(reply(1), buttons.to_be_bytes(), "step {step}");
            }
        }
    }
}

#[test]
fn a_restart_or_load_does_not_inherit_a_gap_between_repeated_presses() {
    use super::presence_tests::{REPLY, polling_rom};
    const A: u16 = 0x8000;
    let scratch = Scratch::new("repeat-timeline");
    let mut active = boot(&scratch.0, "reads.z64", polling_rom());
    active.presence[0] = Presence::Auto;
    let exchange = Exchange::default();
    active.step(&exchange, &|| {}, false);
    let before = active.point().unwrap();
    let held = ControllerState {
        buttons: A,
        x: 0,
        y: 0,
    };
    exchange.input.lock().unwrap().repeats[0] = A;
    let press = |game: &mut Active| {
        exchange.input.lock().unwrap().set_keyboard(held, true);
        let replies = [(); 4].map(|_| {
            game.step(&exchange, &|| {}, false);
            let address = pinch64_core::PhysicalAddress(REPLY + 3);
            game.session.machine().observe_bytes(address, 2).unwrap()[0]
        });
        // Pause in the gap. No guest step samples the release before resume.
        exchange
            .input
            .lock()
            .unwrap()
            .set_keyboard(ControllerState::default(), false);
        replies
    };
    let first = press(&mut active);
    assert_eq!(first, [0x80, 0x80, 0x80, 0]);
    let resumed = press(&mut active);
    active.restart(&exchange);
    let restarted = press(&mut active);
    active.enter(&before, None).unwrap();
    let loaded = press(&mut active);
    assert_eq!([resumed, restarted, loaded], [first; 3]);
}

#[test]
fn cheats_change_only_while_paused_and_outlast_a_state_saved_without_them() {
    let mut code = guest::vi_ntsc(0x2000);
    code.extend([
        0x3c09_a000, // lui t1, uncached RDRAM
        0x8d2a_3000, // lw t2, 0x3000(t1)
        0x1140_fffd, // wait until a cheat stores there
        0,
        0x3c08_a440, // lui t0, VI
        0xad00_0000, // turn the picture off
        0x1000_ffff,
        0,
    ]);
    let (_scratch, mut player) = running_player("cheat-change", code);
    let settled = |view: &Observation| view.pending == Pending::None;
    let blank = || vec!["Blank".to_owned()];
    assert!(
        !player.change_cheats(blank()),
        "opened without a cheat file"
    );
    let list = CheatFile::parse("[Blank]\nA1003002 0001\n[Broken]\n12000000 0000", 4 << 20);
    player.exchange.observation().cheats = Some(Arc::new(GameCheats {
        file: "cheats.txt".into(),
        list: Arc::new(list.unwrap()),
        on: Vec::new(),
        codes: 0,
    }));
    wait_for(&mut player, &|view| view.revision.field >= 2);
    assert!(!player.change_cheats(blank()), "in play");
    assert!(player.request(Action::Pause));
    wait_for(&mut player, &settled);
    assert!(player.request(Action::CaptureState));
    wait_for(&mut player, &settled);

    let now = |player: &mut Player| {
        let cheats = player.observe(false).cheats.unwrap();
        (cheats.on.clone(), cheats.codes)
    };
    assert!(!player.change_cheats(vec!["Broken".into()]));
    assert_eq!(now(&mut player), (vec![], 0));
    assert!(player.change_cheats(blank()));
    assert_eq!(now(&mut player), (blank(), 1));
    // The last change before play counts.
    assert!(player.change_cheats(Vec::new()));
    assert_eq!(now(&mut player), (vec![], 0));
    assert!(player.request(Action::Resume));
    let field = wait_for(&mut player, &settled).revision.field;
    wait_for(&mut player, &|view| view.revision.field > field + 3);

    // The state was saved without cheats, and play goes on with them.
    assert!(player.request(Action::Pause));
    wait_for(&mut player, &settled);
    assert!(player.change_cheats(blank()));
    assert!(player.request(Action::LoadState));
    let loaded = wait_for(&mut player, &settled);
    assert_eq!(loaded.state_result, StateResult::Loaded);
    assert!(player.request(Action::Resume));
    let begun = wait_for(&mut player, &settled);
    let blank = wait_for(&mut player, &|view| {
        view.guest_ticks > begun.guest_ticks + 100_000_000
    });
    assert!(blank.revision.field < loaded.revision.field + 10);
    player.finish().unwrap();
}

#[test]
fn the_gameshark_button_acts_while_held_on_every_kind_of_step() {
    let scratch = Scratch::new("cheat-button");
    let mut active = flash_guest(&scratch.0, 0xff);
    // The first code always puts back what the button's code changes.
    let codes = Cheats::parse("80003000 0001\n88003000 0063", 4 << 20).unwrap();
    active.session.set_cheats(Some(codes));
    let mut player = Player::new(|| {}).unwrap();
    let mut step = |player: &Player, timed| {
        active.step(&player.exchange, &|| {}, timed);
        let mut byte = [0];
        let address = pinch64_core::PhysicalAddress(0x3000);
        let machine = active.session.machine();
        machine.load_for_host(address, &mut byte).unwrap();
        byte[0]
    };
    for _ in 0..4 {
        step(&player, false);
    }
    for timed in [false, true] {
        assert_eq!(step(&player, timed), 1);
        player.set_gameshark(true);
        assert_eq!(step(&player, timed), 0x63);
        assert_eq!(step(&player, timed), 0x63);
        player.set_gameshark(false);
        assert_eq!(step(&player, timed), 1);
    }
    // The gamepad holds it only while the game has the controls.
    player.pad_holds.gameshark = true;
    player.set_keys(0, true, true);
    player.publish_holds();
    assert_eq!(step(&player, true), 1 + 0x62);
    player.set_keys(0, false, true);
    assert_eq!(step(&player, true), 1);
}

#[test]
fn a_game_opened_with_a_cheat_file_runs_its_codes_and_saves_apart() {
    let scratch = Scratch::new("cheat-open");
    let game = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../pinch64-headless/tests/fixtures/libdragon-overlay/overlay.z64");
    let file = scratch.0.join("cheats.txt");
    fs::write(
        &file,
        "80003000 0063\n[Lives]\n80003001 0064\n80003002 0065\n[Broken]\n12003000 0001\n",
    )
    .unwrap();
    let profile = scratch.0.join("profile");
    let image = || CartridgeImage::from_bytes(fs::read(&game).unwrap()).unwrap();
    let boot = |add_on: Option<AddOn>| {
        let request = OpenGame {
            reserved_pads: [false; 4],
            card_serial: 42,
            start: Start::Paused,
            eeprom_mode: EepromMode::Timed,
            recovery: None,
            game: game.clone(),
            add_on,
            profile: profile.clone(),
            display: DisplaySettings::default(),
            expansion: None,
            presence: [Presence::Auto; gamepad::PORTS],
            session_ports: 0,
            session_paks: 0,
            requested_paks: [PakPreference::Manual(PakChoice::NoPak); gamepad::PORTS],
            remembered: Default::default(),
            transfer_game: None,
            game_boys: Default::default(),
            room: None,
        };
        let paks = [PakChoice::NoPak; gamepad::PORTS];
        let hardware = LaunchHardware::default();
        Active::boot(image(), &request, hardware, paks, Default::default()).map(
            |(session, progress, cheats)| {
                assert_eq!(cheats.is_some(), request.add_on.is_some());
                // Its state goes there too.
                assert_eq!(progress.folder() == profile, cheats.is_none());
                let codes = session.cheats().map_or(0, |cheats| cheats.lines().len());
                assert_eq!(cheats.map_or(0, |cheats| cheats.codes), codes);
                session.cheats().map(|cheats| cheats.lines().to_vec())
            },
        )
    };
    let with = |on: Option<&[&str]>| {
        boot(Some(AddOn::Cheats {
            file: file.clone(),
            on: on.map(|on| on.iter().map(|&name| name.to_owned()).collect()),
            patch: None,
        }))
    };
    let lines = |lines: &[&str]| Ok(Some(lines.iter().map(|&line| line.to_owned()).collect()));
    assert_eq!(with(Some(&[])), lines(&["80003000 0063"]));
    assert_eq!(
        with(Some(&["Lives"])),
        lines(&["80003000 0063", "80003001 0064", "80003002 0065"])
    );
    // The file itself turns the broken one on.
    assert_eq!(with(None), Err(Problem::CheatLine(6)));
    fs::write(&file, "[Lives]\n80003001 0064\n").unwrap();
    assert_eq!(with(None), lines(&["80003001 0064"]));
    assert_eq!(with(Some(&["Gone"])), Err(Problem::NoCheats));
    // A game whose cheats were all turned off comes back that way.
    assert_eq!(with(Some(&[])), Ok(None));
    assert_eq!(boot(None), Ok(None));

    // A save conflict names the file that this session writes.
    let mut player = Player::new(|| {}).unwrap();
    let mut view = player.observe(false);
    view.save_digest = image().sha256();
    let hex = view.save_digest.map(|byte| format!("{byte:02x}")).concat();
    let save = format!("saves/{hex}.sav");
    let named = |view: &Observation| view.save_path(&profile, crate::SaveMedium::Cartridge);
    assert_eq!(named(&view), profile.join(&save));
    let list = CheatFile::parse("[Lives]\n80003001 0064", 4 << 20).unwrap();
    view.cheats = Some(Arc::new(GameCheats {
        file: file.clone(),
        list: Arc::new(list),
        // Turning them all off does not move the saves.
        on: Vec::new(),
        codes: 0,
    }));
    assert_eq!(named(&view), profile.join("cheats").join(&hex).join(&save));
}

/// A game with FlashRAM that counts for as long as it runs.
fn counting_game() -> Vec<u8> {
    let mut code = guest::vi_ntsc(0x2000);
    code.extend([
        0x254a_0001, // addiu t2, t2, 1
        0x1000_fffe,
        0,
    ]);
    let mut bytes = guest::rom(code);
    bytes[0x3f] = 0x50;
    bytes
}

fn kept_state(profile: &Path) -> PathBuf {
    let files = fs::read_dir(profile.join("states")).unwrap();
    let mut files = files
        .map(|file| file.unwrap().path())
        .filter(|file| !file.to_string_lossy().ends_with("-replaced.state"));
    let file = files.next().unwrap();
    assert!(files.next().is_none(), "one state for each slot");
    file
}

#[test]
fn a_state_outlasts_its_session_and_the_cheats_it_was_saved_with() {
    for codes in [None, Some("80003000 0063\n81003002 1234")] {
        let scratch = Scratch::new("kept-state");
        let mut active = boot(&scratch.0, "count.z64", counting_game());
        assert!(!active.state_files.found[0].is_some());
        let codes = codes.map(|codes| Cheats::parse(codes, 4 << 20).unwrap());
        active.session.set_cheats(codes);
        step(&mut active);
        assert!(active.capture_state(0) == StateResult::Captured);
        // The newest state is the slot's.
        step(&mut active);
        assert!(active.capture_state(0) == StateResult::Captured);
        let saved = active.session.machine().state_digest();
        step(&mut active);
        drop(active);
        kept_state(&scratch.0);

        let mut active = boot(&scratch.0, "count.z64", counting_game());
        assert!(active.state_files.found[0].is_some());
        let now = Cheats::parse("80003004 0001", 4 << 20).unwrap();
        active.session.set_cheats(Some(now.clone()));
        step(&mut active);
        assert_eq!(active.load_state(0), StateResult::Loaded);
        assert_eq!(active.session.machine().state_digest(), saved);
        assert_eq!(active.session.cheats(), Some(&now));
        // Loading it again needs no file.
        fs::remove_file(kept_state(&scratch.0)).unwrap();
        step(&mut active);
        assert_eq!(active.load_state(0), StateResult::Loaded);
        assert_eq!(active.session.machine().state_digest(), saved);
    }
}

/// The file as a core with another digest at `at` in its snapshot's header
/// writes it: of the sources at 20, of the layout at 52, or of the cartridge at 85.
fn from_another_core(file: &[u8], at: usize) -> Vec<u8> {
    let mut file = file.to_vec();
    let find = |file: &[u8], tag: &[u8]| {
        let mut windows = file.windows(tag.len());
        windows.position(|window| window == tag).unwrap()
    };
    let core = find(&file, b"pinch64/snapshot/");
    file[core + at] ^= 1;
    let end = file.len() - 4;
    let trailer = crc32fast::hash(&file[core..end]).to_le_bytes();
    file[end..].copy_from_slice(&trailer);
    // The host's header binds the core's trailer.
    let host = find(&file, b"pinch64/cartridge-snapshot/");
    let covered = [&file[host..core - 32], &trailer].concat();
    file[core - 32..core].copy_from_slice(&Sha256::digest(covered));
    let digest = pinch64_host::sha256_hex(&file[7 + 64..]);
    file[7..7 + 64].copy_from_slice(digest.as_bytes());
    file
}

#[test]
fn a_state_from_another_version_says_so_and_can_be_undone() {
    let scratch = Scratch::new("kept-version");
    let digest = |active: &Active| active.session.machine().state_digest();
    let mut active = boot(&scratch.0, "count.z64", counting_game());
    step(&mut active);
    let saved = digest(&active);
    assert_eq!(active.capture_state(0), StateResult::Captured);
    drop(active);
    let file = kept_state(&scratch.0);
    let other = from_another_core(&fs::read(&file).unwrap(), 20);
    fs::write(&file, &other).unwrap();

    let mut active = boot(&scratch.0, "count.z64", counting_game());
    let opened = digest(&active);
    // Again too, when it is no longer read from the file
    for _ in 0..2 {
        assert_eq!(active.load_state(0), StateResult::LoadedOtherVersion);
        assert_eq!(digest(&active), saved);
        assert_eq!(active.undo_load(), StateResult::Undone);
        assert_eq!(digest(&active), opened);
        assert_eq!(active.undo_load(), StateResult::LoadedOtherVersion);
        assert_eq!(active.undo_load(), StateResult::Undone);
    }
    assert!(fs::read(&file).unwrap() == other);
    // A state saved from there is this version's.
    assert_eq!(active.load_state(0), StateResult::LoadedOtherVersion);
    assert_eq!(active.capture_state(0), StateResult::Captured);
    assert_eq!(active.load_state(0), StateResult::Loaded);
    drop(active);

    // Where the game ended works the same way.
    let end = file.with_file_name(format!(
        "{}-end.state",
        file.file_stem().unwrap().to_str().unwrap()
    ));
    fs::write(end, other).unwrap();
    let mut active = boot(&scratch.0, "count.z64", counting_game());
    assert!(active.continues_from().is_some());
    assert_eq!(active.continue_game(), StateResult::LoadedOtherVersion);
    assert_eq!(digest(&active), saved);
}

/// Every file in the profile's folders for ordinary progress and for states.
/// Lock files hold nothing, and Windows lets nobody read one in use.
fn kept_files(profile: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut folders = ["saves", "paks", "states"]
        .map(|name| profile.join(name))
        .to_vec();
    let mut files = Vec::new();
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                folders.push(path);
            } else if path.extension().is_none_or(|extension| extension != "lock") {
                files.push((path.clone(), fs::read(path).unwrap()));
            }
        }
    }
    files.sort();
    files
}

#[test]
fn a_state_from_another_version_cannot_replace_newer_progress() {
    use pinch64_host::Accessory::ControllerPak;
    type Play = fn(&mut Active);
    let on_cartridge: Play = |active| {
        let save = vec![0x31; FLASH_BYTES].into_boxed_slice();
        active.session.reset_with_save(save).unwrap();
    };
    let on_pak: Play = |active| {
        let card = pinch64_host::new_controller_pak(7);
        let card = Some(ControllerPak(card));
        active.session.reset_with_accessory(card);
    };
    for (label, play, expected) in [
        ("cartridge", on_cartridge, StateResult::ProtectProgress),
        ("pak", on_pak, StateResult::ProtectControllerPak),
    ] {
        let scratch = Scratch::new(&format!("update-{label}"));
        let profile = &scratch.0;
        crate::progress::create_card(profile, 42).unwrap();
        let open = || {
            let mut fitted = Fitted::default();
            fitted.paks[0] = PakChoice::Controller;
            fitted.cards[0] = Some(0);
            boot_with(profile, "count.z64", counting_game(), fitted)
        };
        let mut active = open();
        let save = vec![0x30; FLASH_BYTES].into_boxed_slice();
        active.session.reset_with_save(save).unwrap();
        step(&mut active);
        assert_eq!(active.capture_state(0), StateResult::Captured);
        active.keep_end();
        drop(active);
        let states: Vec<_> = fs::read_dir(profile.join("states"))
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .collect();
        assert_eq!(states.len(), 2);
        for state in states {
            let other = from_another_core(&fs::read(&state).unwrap(), 20);
            fs::write(state, other).unwrap();
        }
        // Without newer progress, this version takes both.
        assert_eq!(open().load_state(0), StateResult::LoadedOtherVersion);
        assert_eq!(open().continue_game(), StateResult::LoadedOtherVersion);

        let before = kept_files(profile);
        let mut active = open();
        play(&mut active);
        step(&mut active);
        drop(active);
        let newer = kept_files(profile);
        assert!(newer.len() > before.len(), "{label}: an earlier copy");

        let mut active = open();
        step(&mut active);
        let digest = active.session.machine().state_digest();
        for _ in 0..2 {
            assert_eq!(active.load_state(0), expected);
            assert_eq!(active.continue_game(), expected);
            assert_eq!(active.undo_load(), StateResult::LoadFailed);
        }
        assert_eq!(active.session.machine().state_digest(), digest);
        assert!(kept_files(profile) == newer);
        // Play goes on and ends, and still nothing older is written.
        step(&mut active);
        assert!(active.prepare_return(false));
        drop(active);
        assert!(kept_files(profile) == newer);
    }
}

#[test]
fn a_kept_state_that_does_not_fit_changes_nothing() {
    let scratch = Scratch::new("kept-refusal");
    let profile = &scratch.0;
    let mut active = boot(profile, "count.z64", counting_game());
    step(&mut active);
    assert!(active.capture_state(0) == StateResult::Captured);
    drop(active);
    let file = kept_state(profile);
    let good = fs::read(&file).unwrap();

    let refused = |active: &mut Active, expected: StateResult, bytes: &[u8]| {
        fs::write(&file, bytes).unwrap();
        let before = active.session.machine().state_digest();
        assert_eq!(active.load_state(0), expected);
        assert_eq!(active.session.machine().state_digest(), before);
        assert_eq!(fs::read(&file).unwrap(), bytes);
    };
    let mut active = boot(profile, "count.z64", counting_game());
    let mut damaged = good.clone();
    damaged[good.len() / 2] ^= 1;
    refused(&mut active, StateResult::Unreadable, &damaged);
    refused(
        &mut active,
        StateResult::Unreadable,
        &good[..good.len() - 1],
    );
    refused(&mut active, StateResult::Unreadable, b"");
    let mut newer = good.clone();
    newer[6] += 1;
    refused(&mut active, StateResult::OtherVersion, &newer);
    // The snapshot itself is from another build, in an intact file.
    let mut other = good.clone();
    let tag = b"pinch64/cartridge-snapshot/";
    let at = other
        .windows(tag.len())
        .position(|window| window == tag)
        .unwrap();
    other[at] = b'P';
    let digest = pinch64_host::sha256_hex(&other[7 + 64..]);
    other[7..7 + 64].copy_from_slice(digest.as_bytes());
    refused(&mut active, StateResult::OtherVersion, &other);
    refused(
        &mut active,
        StateResult::OtherVersion,
        &from_another_core(&good, 52),
    );

    // Newer progress in the game's own save. The file itself is fine.
    let mut save = vec![0xff; FLASH_BYTES];
    save[0] = 1;
    active
        .session
        .reset_with_save(save.into_boxed_slice())
        .unwrap();
    refused(&mut active, StateResult::ProtectProgress, &good);
    drop(active);

    let mut other = Fitted::default();
    other.hardware.expansion_pak = !other.hardware.expansion_pak;
    let mut active = boot_with(profile, "count.z64", counting_game(), other);
    refused(&mut active, StateResult::OtherMemory, &good);
}

#[test]
fn a_kept_state_needs_the_same_paks_cards_and_game_boy_cartridges() {
    let scratch = Scratch::new("kept-paks");
    let rom = |name: &str, title: u8| {
        let mut rom = vec![0; 0x8000];
        rom[0x134] = title;
        let path = scratch.0.join(name);
        fs::write(&path, rom).unwrap();
        path
    };
    let card = |number| scratch.0.join(format!("paks/controller-{number}.mpk"));
    crate::progress::create_card(&scratch.0, 42).unwrap();
    fs::copy(card(1), card(2)).unwrap();
    let (first, second) = (rom("first.gb", b'A'), rom("second.gb", b'B'));
    let with = |pak, card, game_boy: Option<&PathBuf>| {
        let mut fitted = Fitted::default();
        fitted.paks[0] = pak;
        fitted.cards[0] = card;
        fitted.game_boys[0] = game_boy.cloned();
        fitted
    };
    let open = |fitted| boot_with(&scratch.0, "count.z64", counting_game(), fitted);
    use PakChoice::*;
    let same_card = || with(Controller, Some(0), None);
    let same_game_boy = || with(Transfer, None, Some(&first));
    let cases: [(&dyn Fn() -> Fitted, Vec<Fitted>); 2] = [
        (
            &same_card,
            // The cards hold the same bytes, so only their numbers differ.
            vec![with(Controller, Some(1), None), with(Rumble, None, None)],
        ),
        (
            &same_game_boy,
            vec![
                with(Transfer, None, Some(&second)),
                with(Transfer, None, None),
            ],
        ),
    ];
    for (same, others) in cases {
        let mut active = open(same());
        step(&mut active);
        assert!(active.capture_state(0) == StateResult::Captured);
        drop(active);
        for other in others {
            assert_eq!(open(other).load_state(0), StateResult::DifferentPaks);
        }
        assert_eq!(open(same()).load_state(0), StateResult::Loaded);
    }
}

#[test]
fn a_point_made_without_a_pak_loads_once_the_pak_is_out() {
    use PakChoice::*;
    let scratch = Scratch::new("take-pak-out");
    crate::progress::create_card(&scratch.0, 42).unwrap();
    let open = |port: usize, pak| {
        let mut fitted = Fitted::default();
        fitted.paks[port] = pak;
        fitted.cards[port] = (pak == Controller).then_some(0);
        boot_with(&scratch.0, "count.z64", counting_game(), fitted)
    };
    let digest = |active: &Active| active.session.machine().state_digest();
    let mut active = open(0, NoPak);
    step(&mut active);
    assert!(active.capture_state(0) == StateResult::Captured);
    active.keep_end();
    let point = digest(&active);
    drop(active);

    for pak in [Rumble, Controller] {
        for from_slot in [false, true] {
            let mut active = open(0, pak);
            let before = digest(&active);
            let load = |active: &mut Active| match from_slot {
                true => active.load_state(0),
                false => active.continue_game(),
            };
            assert!(active.continues_from().is_some());
            assert_eq!(load(&mut active), StateResult::TakePakOut);
            assert_eq!(digest(&active), before);
            assert_eq!(
                active.progress.change_pak(&mut active.session, 0, NoPak, 0),
                PakResult::Removed
            );
            assert!(active.continues_from().is_some());
            assert_eq!(load(&mut active), StateResult::Loaded);
            assert_eq!(digest(&active), point);
        }
    }
    // The advice names controller 1, and a Transfer Pak can't come out.
    for (port, pak) in [(1, Controller), (0, Transfer)] {
        let mut active = open(port, pak);
        assert!(active.continues_from().is_none());
        assert_eq!(active.load_state(0), StateResult::DifferentPaks);
    }
}

#[test]
fn rumble_paks_of_controllers_2_to_4_never_refuse_a_point() {
    use PakChoice::*;
    let scratch = Scratch::new("rumble-for-all");
    let open = |paks| {
        let fitted = Fitted {
            paks,
            ..Default::default()
        };
        boot_with(&scratch.0, "count.z64", counting_game(), fitted)
    };
    let mut active = open([Rumble, NoPak, NoPak, NoPak]);
    step(&mut active);
    assert!(active.capture_state(0) == StateResult::Captured);
    active.keep_end();
    let count = |active: &Active| active.session.machine().observe_cpu().time;
    let point = count(&active);
    drop(active);

    for from_slot in [false, true] {
        let mut active = open([Rumble; 4]);
        assert!(active.continues_from().is_some());
        let loaded = match from_slot {
            true => active.load_state(0),
            false => active.continue_game(),
        };
        assert_eq!(loaded, StateResult::Loaded);
        assert_eq!(count(&active), point);
        assert_eq!(PakChoice::installed(&active.session), [Rumble; 4]);
        step(&mut active);
        // What is saved from here has the Paks.
        assert!(active.capture_state(1) == StateResult::Captured);
        assert_eq!(active.load_state(1), StateResult::Loaded);
        assert_eq!(active.undo_load(), StateResult::Undone);
    }
    // Only the slots with a Rumble Pak get one.
    let mut active = open([Rumble, NoPak, Rumble, NoPak]);
    assert_eq!(active.load_state(0), StateResult::Loaded);
    assert_eq!(
        PakChoice::installed(&active.session),
        [Rumble, NoPak, Rumble, NoPak]
    );
    drop(active);
    // A state made with them loads where a port is now empty, but not where
    // it has another Pak.
    let mut active = open([Rumble, NoPak, NoPak, NoPak]);
    assert_eq!(active.load_state(1), StateResult::Loaded);
    assert_eq!(
        PakChoice::installed(&active.session),
        [Rumble, NoPak, NoPak, NoPak]
    );
    drop(active);
    let mut active = open([Rumble, Transfer, NoPak, NoPak]);
    assert_eq!(active.load_state(1), StateResult::DifferentPaks);
    drop(active);
    // Controller 1's Pak still has to come out first.
    let mut active = open([NoPak; 4]);
    step(&mut active);
    assert!(active.capture_state(2) == StateResult::Captured);
    drop(active);
    let mut active = open([Rumble; 4]);
    assert_eq!(active.load_state(2), StateResult::TakePakOut);
}

#[test]
fn an_older_point_loads_beside_the_mouse_that_auto_plugs_in() {
    use PakChoice::*;
    let scratch = Scratch::new("rumble-and-mouse");
    let open = |paks| {
        let fitted = Fitted {
            paks,
            ..Default::default()
        };
        boot_with(&scratch.0, "count.z64", counting_game(), fitted)
    };
    let old = [
        [Rumble, NoPak, NoPak, NoPak],
        [Rumble, Mouse, NoPak, NoPak],
        [Rumble; 4],
    ];
    for (slot, paks) in old.into_iter().enumerate() {
        let mut active = open(paks);
        step(&mut active);
        assert!(active.capture_state(slot) == StateResult::Captured);
    }
    for (slot, paks) in old.into_iter().enumerate() {
        let mut active = open([Rumble, Mouse, Rumble, Rumble]);
        active.progress.auto_device = Some((1, Mouse));
        assert_eq!(active.load_state(slot), StateResult::Loaded);
        assert_eq!(
            PakChoice::installed(&active.session),
            [
                Rumble,
                if paks[1] == Mouse { Mouse } else { NoPak },
                Rumble,
                Rumble
            ]
        );
    }
}

#[test]
fn auto_gives_every_ordinary_controller_a_rumble_pak() {
    use PakChoice::*;
    let game = AutoPakGame {
        has_save: true,
        uses_rumble: true,
        ..Default::default()
    };
    assert_eq!(PakChoice::recommendations(game, [false; 4]), [Rumble; 4]);
    for device in [Mouse, Voice] {
        for (first, presence, expected) in [
            (Rumble, Presence::Auto, device),
            (Rumble, Presence::Connected, Rumble),
            (NoPak, Presence::Connected, NoPak),
        ] {
            let mut connections = [Presence::Auto; 4];
            connections[1] = presence;
            let ports = LaunchPorts::resolve(
                connections,
                0,
                [PakPreference::Auto; 4],
                0,
                Some(GamePorts::default()),
                [first, device, first, first],
            );
            assert_eq!(ports.paks, [first, expected, first, first]);
        }
    }
}

#[test]
fn the_newest_of_several_quick_saves_is_kept() {
    let scratch = Scratch::new("kept-newest");
    let mut active = boot(&scratch.0, "count.z64", counting_game());
    let states: Vec<_> = (0..4)
        .map(|_| {
            step(&mut active);
            assert!(active.capture_state(0) == StateResult::Captured);
            active.states[0].clone().unwrap()
        })
        .collect();
    let saved = active.session.machine().state_digest();
    active.state_files.finish();
    // Faster than they can be written, so some wait and are replaced.
    for state in states {
        active.state_files.write(0, state, None);
    }
    drop(active);
    let mut active = boot(&scratch.0, "count.z64", counting_game());
    assert_eq!(active.load_state(0), StateResult::Loaded);
    assert_eq!(active.session.machine().state_digest(), saved);
}

#[test]
fn waiting_slots_are_written_in_the_order_saved() {
    let scratch = Scratch::new("kept-order");
    let mut active = boot(&scratch.0, "count.z64", counting_game());
    let mut save = |slot| {
        step(&mut active);
        assert!(active.capture_state(slot) == StateResult::Captured);
        active.states[slot].clone().unwrap()
    };
    let states = [(3, save(3)), (4, save(4)), (0, save(0))];
    active.state_files.finish();
    fs::remove_dir_all(scratch.0.join("states")).unwrap();
    // Slots 5 and 1 wait for slot 4.
    for (slot, state) in states {
        active.state_files.write(slot, state, None);
    }
    drop(active);
    let active = boot(&scratch.0, "count.z64", counting_game());
    assert_eq!(active.state_files.newest, 0);
}

#[test]
fn each_slot_keeps_its_own_state() {
    let scratch = Scratch::new("kept-slots");
    let file = |slot: usize| {
        let digest = kept_digest();
        let name = match slot {
            0 => format!("{digest}.state"),
            _ => format!("{digest}-{}.state", slot + 1),
        };
        scratch.0.join("states").join(name)
    };
    let mut active = boot(&scratch.0, "count.z64", counting_game());
    assert_eq!(active.state_files.newest, 0);
    let mut saved = Vec::new();
    // Slot 4 is saved before slot 2, without waiting for either write.
    for slot in [0, 3, 1] {
        step(&mut active);
        assert!(active.capture_state(slot) == StateResult::Captured);
        saved.push((slot, active.session.machine().state_digest()));
    }
    for (slot, digest) in &saved {
        assert_eq!(active.load_state(*slot), StateResult::Loaded);
        assert_eq!(active.session.machine().state_digest(), *digest);
    }
    drop(active);
    let written = [0, 1, 3].map(|slot| fs::read(file(slot)).unwrap());
    assert!(!file(2).exists() && !file(4).exists());

    // The slot saved last is the one a session starts with.
    let hour = std::time::Duration::from_secs(3600);
    let at = |slot, age: u32| {
        let opened = fs::File::options().write(true).open(file(slot)).unwrap();
        opened
            .set_modified(std::time::SystemTime::now() - hour * age)
            .unwrap();
    };
    at(0, 3);
    at(1, 2);
    at(3, 1);
    let mut active = boot(&scratch.0, "count.z64", counting_game());
    let found = active.state_files.found.each_ref().map(Option::is_some);
    assert_eq!(found, [true, true, false, true, false]);
    assert_eq!(active.state_files.newest, 3);
    for (slot, digest) in &saved {
        assert_eq!(active.load_state(*slot), StateResult::Loaded);
        assert_eq!(active.session.machine().state_digest(), *digest);
    }
    // Saving to one leaves the other files alone.
    step(&mut active);
    assert!(active.capture_state(1) == StateResult::Captured);
    drop(active);
    assert_eq!(fs::read(file(0)).unwrap(), written[0]);
    assert_eq!(fs::read(file(3)).unwrap(), written[2]);
    assert!(fs::read(file(1)).unwrap() != written[1]);
}

/// A picture of one color, with lines twice as wide as they are high.
fn shown(color: [u8; 4]) -> Option<Arc<StatePicture>> {
    StatePicture::new(640, 240, color.repeat(640 * 240)).map(Arc::new)
}

#[test]
fn a_state_keeps_its_own_picture() {
    const RED: [u8; 4] = [255, 0, 0, 255];
    const BLUE: [u8; 4] = [0, 0, 255, 255];
    let scratch = Scratch::new("state-pictures");
    let digest = kept_digest();
    let states = scratch.0.join("states");
    let png = |slot: &str| states.join(format!("{digest}{slot}.png"));
    let state = |slot: &str| states.join(format!("{digest}{slot}.state"));
    // Slots 1 to 3 as a new session finds them.
    let found = || {
        let mut active = boot(&scratch.0, "count.z64", counting_game());
        let pictures = active.state_files.pictures();
        let colors = [0, 1, 2].map(|slot| {
            let picture = pictures.get(slot)?;
            assert_eq!(picture.size(), (320, 240));
            let color = *picture.rgba().first_chunk::<4>().unwrap();
            assert_eq!(picture.rgba(), color.repeat(320 * 240));
            Some(color)
        });
        for slot in 0..3 {
            let loaded = active.load_state(slot);
            assert_eq!(
                loaded == StateResult::Loaded,
                state(["", "-2", "-3"][slot]).exists()
            );
        }
        colors
    };

    let mut active = boot(&scratch.0, "count.z64", counting_game());
    let pictures = active.state_files.pictures();
    for (slot, shown) in [(0, shown(RED)), (1, shown(BLUE)), (2, None)] {
        step(&mut active);
        active.see(shown);
        assert!(active.capture_state(slot) == StateResult::Captured);
    }
    active.state_files.finish();
    // This session has them too.
    assert!(pictures.get(0).is_some() && pictures.get(1).is_some());
    assert!(pictures.get(2).is_none() && !png("-3").exists());
    drop(active);
    assert_eq!(found(), [Some(RED), Some(BLUE), None]);

    // Another state's picture is not shown, even with its state's name.
    let (first, second) = (fs::read(png("")).unwrap(), fs::read(png("-2")).unwrap());
    fs::write(png(""), &second).unwrap();
    assert_eq!(found(), [None, Some(BLUE), None]);
    // Neither is a damaged one, a cut one, a huge one or no file at all.
    let mut damaged = first.clone();
    damaged[60] ^= 0xff;
    let cut = [&first[..first.len() / 2], &first[first.len() - 64..]].concat();
    for bytes in [damaged, cut, vec![0; 2 << 20], Vec::new()] {
        fs::write(png(""), bytes).unwrap();
        assert_eq!(found(), [None, Some(BLUE), None]);
    }
    fs::remove_file(png("")).unwrap();
    fs::create_dir(png("")).unwrap();
    assert_eq!(found(), [None, Some(BLUE), None]);

    // A state saves although its picture can't be written.
    let mut active = boot(&scratch.0, "count.z64", counting_game());
    step(&mut active);
    step(&mut active);
    let old = fs::read(state("")).unwrap();
    active.see(shown(RED));
    assert!(active.capture_state(0) == StateResult::Captured);
    // One saved without a picture leaves none of the state it replaced.
    step(&mut active);
    assert!(active.capture_state(1) == StateResult::Captured);
    active.state_files.finish();
    assert_eq!(active.state_files.failed()[0].load(Ordering::Relaxed), 0);
    drop(active);
    assert!(fs::read(state("")).unwrap() != old && !png("-2").exists());
    fs::remove_dir(png("")).unwrap();
    assert_eq!(found(), [None, None, None]);
}

#[test]
fn a_state_saved_after_a_load_has_the_picture_of_that_point() {
    let scratch = Scratch::new("picture-after-load");
    let mut active = boot(&scratch.0, "count.z64", counting_game());
    let pictures = active.state_files.pictures();
    let saved = |active: &mut Active| {
        assert_eq!(active.capture_state(1), StateResult::Captured);
        active.state_files.finish();
        let picture = pictures.get(1)?;
        Some(*picture.rgba().first_chunk::<4>().unwrap())
    };
    let [red, green, blue] = [[255, 0, 0, 255], [0, 255, 0, 255], [0, 0, 255, 255]];
    step(&mut active);
    active.see(shown(red));
    assert_eq!(active.capture_state(0), StateResult::Captured);
    active.state_files.finish();
    step(&mut active);
    active.see(shown(green));
    // The window shows nothing from a load until the game runs.
    assert_eq!(active.load_state(0), StateResult::Loaded);
    assert_eq!(saved(&mut active), Some(red));
    assert_eq!(active.undo_load(), StateResult::Undone);
    assert_eq!(saved(&mut active), Some(green));
    assert_eq!(active.undo_load(), StateResult::Loaded);
    assert_eq!(saved(&mut active), Some(red));
    // A game that has run on without a picture has none.
    step(&mut active);
    assert_eq!(saved(&mut active), None);
    active.see(shown(blue));
    assert_eq!(saved(&mut active), Some(blue));
}

#[test]
fn a_waiting_state_keeps_the_picture_of_an_earlier_one_away() {
    let scratch = Scratch::new("waiting-picture");
    let mut active = boot(&scratch.0, "count.z64", counting_game());
    let pictures = active.state_files.pictures();
    step(&mut active);
    // Large, so that the writer is busy with it when the next state comes.
    let large = StatePicture::new(4096, 4096, vec![255; 4096 * 4096 * 4]);
    active.see(large.map(Arc::new));
    assert_eq!(active.capture_state(0), StateResult::Captured);
    while active.state_files.waiting() {
        std::thread::yield_now();
    }
    active.seen = None;
    assert_eq!(active.capture_state(0), StateResult::Captured);
    assert!(active.state_files.waiting());
    while active.state_files.busy() {
        assert!(pictures.get(0).is_none());
    }
    assert!(pictures.get(0).is_none());
}

#[test]
fn a_state_from_another_window_brings_its_picture() {
    let scratch = Scratch::new("picture-of-another-window");
    let other = Scratch::new("picture-in-another-window");
    let [red, blue] = [[255, 0, 0, 255], [0, 0, 255, 255]];
    let save = |scratch: &Scratch, color| {
        let mut active = boot(&scratch.0, "count.z64", counting_game());
        step(&mut active);
        active.see(shown(color));
        assert_eq!(active.capture_state(0), StateResult::Captured);
    };
    save(&scratch, red);
    let mut first = boot(&scratch.0, "count.z64", counting_game());
    let color =
        |active: &Active| active.state_files.pictures().get(0).unwrap().rgba()[..4].to_vec();
    assert_eq!(color(&first), red);
    // The other window has a profile of its own, for its lock on the game.
    save(&other, blue);
    for file in fs::read_dir(other.0.join("states")).unwrap() {
        let file = file.unwrap();
        let name = scratch.0.join("states").join(file.file_name());
        fs::copy(file.path(), name).unwrap();
    }
    assert_eq!(first.load_state(0), StateResult::Loaded);
    assert_eq!(color(&first), blue);
}

/// The SHA-256 that names the counting game's files.
fn kept_digest() -> &'static str {
    // Once, for tests that run together.
    static DIGEST: LazyLock<String> = LazyLock::new(|| {
        let scratch = Scratch::new("kept-digest");
        let active = boot(&scratch.0, "count.z64", counting_game());
        let digest = active.session.cartridge_sha256();
        digest.iter().map(|byte| format!("{byte:02x}")).collect()
    });
    &DIGEST
}

#[test]
fn a_game_changes_its_state_slot() {
    let (scratch, mut player) = advancing_player("state-slot", true);
    wait_for(&mut player, &|view| view.revision.field >= 2);
    let idle = |view: &Observation| view.pending == Pending::None;
    // During play, and round to the first slot.
    for slot in (1..STATE_SLOTS).chain([0]) {
        assert!(player.next_state_slot());
        let view = player.observe(false);
        assert_eq!((view.phase, view.state_slot), (Phase::Playing, slot));
    }
    // Back from the first to the last, and down to the first again.
    for slot in (0..STATE_SLOTS).rev() {
        assert!(player.previous_state_slot());
        assert_eq!(player.observe(false).state_slot, slot);
    }
    // A file where the folder belongs, so slot 1 can't be written.
    let states = scratch.0.join("states");
    fs::write(&states, b"").unwrap();
    assert!(player.request(Action::Pause));
    let view = wait_for(&mut player, &idle);
    assert_eq!((view.state_slot, view.has_state), (0, false));
    // A real capture can finish before the next line runs.
    player.exchange.observation().pending = Pending::CapturingState;
    assert!(!player.next_state_slot(), "still saving");
    assert!(!player.previous_state_slot(), "still saving");
    player.exchange.observation().pending = Pending::None;
    assert!(player.request(Action::CaptureState));
    let failed = wait_for(&mut player, &|view| idle(view) && view.state_unkept != 0);
    assert!(failed.has_state && failed.slot_unkept);
    assert!(!failed.state_saved.is_empty());

    assert!(player.next_state_slot());
    let view = player.observe(false);
    assert_eq!((view.state_slot, view.has_state), (1, false));
    assert_eq!(view.state_result, StateResult::Idle);
    assert!(view.state_saved.is_empty());
    assert!(!player.request(Action::LoadState));
    fs::remove_file(&states).unwrap();
    assert!(player.request(Action::CaptureState));
    let view = wait_for(&mut player, &idle);
    // The other slot's failure is no news about this one.
    assert_eq!(view.state_unkept, failed.state_unkept);
    assert!(view.has_state && !view.slot_unkept);

    // The state that could not be written still loads.
    for _ in 1..STATE_SLOTS {
        assert!(player.next_state_slot());
    }
    assert_eq!(player.observe(false).state_slot, 0);
    assert!(player.request(Action::LoadState));
    let view = wait_for(&mut player, &idle);
    assert_eq!(view.state_result, StateResult::Loaded);
    // Home has no slot to change.
    assert!(player.request(Action::Return {
        discard_programming: false
    }));
    wait_for(&mut player, &|view| view.phase == Phase::Home);
    assert!(!player.next_state_slot());
    player.finish().unwrap();
}

#[test]
fn a_state_lost_as_the_game_ends_is_reported_on_home() {
    let (scratch, mut player) = advancing_player("lost-state", true);
    wait_for(&mut player, &|view| view.revision.field >= 2);
    fs::write(scratch.0.join("states"), b"").unwrap();
    assert!(player.request(Action::Pause));
    wait_for(&mut player, &|view| view.pending == Pending::None);
    assert!(player.request(Action::CaptureState));
    wait_for(&mut player, &|view| view.pending == Pending::None);
    assert!(player.request(Action::Return {
        discard_programming: false
    }));
    let home = wait_for(&mut player, &|view| view.phase == Phase::Home);
    assert_ne!(home.state_unkept, 0);
    player.finish().unwrap();
}

#[test]
fn a_state_that_cannot_be_written_works_until_the_game_ends() {
    let scratch = Scratch::new("unkept-state");
    let mut player = Player::new(|| {}).unwrap();
    let opened = Opened {
        active: boot(&scratch.0, "count.z64", counting_game()),
        game_ports: None,
        game_ports_problem: None,
        game_display: GameDisplay::default(),
        game_start: None,
        game_start_problem: None,
        wider_view: GameView::default(),
        engine: EngineChoice::DEFAULT,
        double_refused: false,
        game_buttons: GameButtons::default(),
        cheats: None,
    };
    // A file where the folder belongs.
    fs::write(scratch.0.join("states"), b"").unwrap();
    let mut active = opened.publish(&mut player.exchange.output.lock().unwrap());
    let view = player.observe(false);
    assert!(!view.has_state && view.state_unkept == 0);
    step(&mut active);
    assert!(active.capture_state(0) == StateResult::Captured);
    let saved = active.session.machine().state_digest();
    active.state_files.finish();
    let first = player.observe(false).state_unkept;
    assert_ne!(first, 0);
    assert!(!active.save_blocked);
    // Each failure can be told apart, so each is reported.
    assert!(active.capture_state(0) == StateResult::Captured);
    active.state_files.finish();
    assert!(![0, first].contains(&player.observe(false).state_unkept));
    step(&mut active);
    assert_eq!(active.load_state(0), StateResult::Loaded);
    assert_eq!(active.session.machine().state_digest(), saved);

    // The next one can be written, and the next open offers it.
    fs::remove_file(scratch.0.join("states")).unwrap();
    assert!(active.capture_state(0) == StateResult::Captured);
    active.state_files.finish();
    assert_eq!(player.observe(false).state_unkept, 0);
    drop(active);
    let opened = Opened {
        active: boot(&scratch.0, "count.z64", counting_game()),
        game_ports: None,
        game_ports_problem: None,
        game_display: GameDisplay::default(),
        game_start: None,
        game_start_problem: None,
        wider_view: GameView::default(),
        engine: EngineChoice::DEFAULT,
        double_refused: false,
        game_buttons: GameButtons::default(),
        cheats: None,
    };
    opened.publish(&mut player.exchange.output.lock().unwrap());
    assert!(player.observe(false).has_state);
    player.finish().unwrap();
}

#[test]
fn a_cartridge_clock_goes_back_only_with_a_state_of_this_session() {
    let scratch = Scratch::new("kept-clock");
    let mut bytes = guest::rom(vec![0x1000_ffff, 0]);
    bytes[0x3c..0x40].copy_from_slice(b"ED\0\x01"); // a Joybus clock, no save
    let mut active = boot(&scratch.0, "clock.z64", bytes.clone());
    let start = active.session.cartridge_clock().unwrap();
    assert!(active.capture_state(0) == StateResult::Captured);
    let later = start.advanced(3 * 86_400);
    assert!(active.session.set_cartridge_clock(later));
    assert_eq!(active.load_state(0), StateResult::Loaded);
    assert_eq!(active.session.cartridge_clock(), Some(start));
    drop(active);

    let mut active = boot(&scratch.0, "clock.z64", bytes);
    assert!(active.session.set_cartridge_clock(later));
    assert_eq!(active.load_state(0), StateResult::Loaded);
    assert_eq!(active.session.cartridge_clock(), Some(later));
}

#[test]
fn a_load_can_be_undone_and_redone() {
    let scratch = Scratch::new("undo-load");
    let mut active = boot(&scratch.0, "count.z64", counting_game());
    let digest = |active: &Active| active.session.machine().state_digest();
    step(&mut active);
    assert_eq!(active.capture_state(0), StateResult::Captured);
    let saved = digest(&active);
    step(&mut active);
    let played = digest(&active);
    assert_eq!(active.undo_load, UndoLoad::Nothing);
    assert_eq!(active.load_state(0), StateResult::Loaded);
    assert_eq!((digest(&active), active.undo_load), (saved, UndoLoad::Undo));
    // Back to where it was, and then to where it was undone.
    step(&mut active);
    let later = digest(&active);
    assert_eq!(active.undo_load(), StateResult::Undone);
    assert_eq!(
        (digest(&active), active.undo_load),
        (played, UndoLoad::Redo)
    );
    assert_eq!(active.undo_load(), StateResult::Loaded);
    assert_eq!((digest(&active), active.undo_load), (later, UndoLoad::Undo));

    // A refused load keeps the point, and the slots stay as they were.
    assert_eq!(active.load_state(1), StateResult::Unreadable);
    assert_eq!(active.undo_load(), StateResult::Undone);
    assert_eq!(digest(&active), played);
    assert!(active.states[1].is_none());

    // Cheats chosen since stay on.
    let now = Cheats::parse("80003004 0001", 4 << 20).unwrap();
    active.session.set_cheats(Some(now.clone()));
    assert_eq!(active.undo_load(), StateResult::Loaded);
    assert_eq!(active.session.cheats(), Some(&now));
}

#[test]
fn undoing_a_load_cannot_replace_newer_progress() {
    let scratch = Scratch::new("undo-progress");
    let mut active = flash_guest(&scratch.0, 0x31);
    assert_eq!(active.capture_state(0), StateResult::Captured);
    assert_eq!(active.load_state(0), StateResult::Loaded);
    finish_erase(&mut active);
    let before = active.session.machine().state_digest();
    for _ in 0..2 {
        assert_eq!(active.undo_load(), StateResult::ProtectProgress);
        assert_eq!(active.session.machine().state_digest(), before);
        assert_eq!(active.undo_load, UndoLoad::Undo);
    }
}

#[test]
fn a_paused_game_undoes_a_load_until_it_restarts() {
    let (_scratch, mut player) = advancing_player("undo-row", true);
    wait_for(&mut player, &|view| view.revision.field >= 2);
    let idle = |view: &Observation| view.pending == Pending::None;
    let act = |player: &mut Player, action| {
        assert!(player.request(action));
        let view = wait_for(player, &idle);
        assert_eq!(view.phase, Phase::Paused);
        (view.state_result, view.undo_load)
    };
    act(&mut player, Action::Pause);
    assert!(!player.request(Action::UndoLoad));
    act(&mut player, Action::CaptureState);
    let loaded = (StateResult::Loaded, UndoLoad::Undo);
    let undone = (StateResult::Undone, UndoLoad::Redo);
    assert_eq!(act(&mut player, Action::LoadState), loaded);
    assert_eq!(act(&mut player, Action::UndoLoad), undone);
    assert_eq!(act(&mut player, Action::UndoLoad), loaded);
    let restarted = (StateResult::Restarted, UndoLoad::Nothing);
    assert_eq!(act(&mut player, Action::Restart), restarted);
    assert!(!player.request(Action::UndoLoad));
    player.finish().unwrap();
}

/// The first slot's file, and the state it replaced.
fn first_slot(profile: &Path) -> [PathBuf; 2] {
    let states = profile.join("states");
    ["", "-replaced"].map(|kind| states.join(format!("{}{kind}.state", kept_digest())))
}

fn save_at_next_step(active: &mut Active, color: [u8; 4]) -> [u8; 32] {
    step(active);
    active.see(shown(color));
    assert_eq!(active.capture_state(0), StateResult::Captured);
    active.session.machine().state_digest()
}

fn load_first(active: &mut Active) -> [u8; 32] {
    assert_eq!(active.load_state(0), StateResult::Loaded);
    active.session.machine().state_digest()
}

#[test]
fn the_state_that_a_save_replaced_comes_back_with_its_picture() {
    let scratch = Scratch::new("undo-save");
    let [red, green, blue] = [[255, 0, 0, 255], [0, 255, 0, 255], [0, 0, 255, 255]];
    let open = || boot(&scratch.0, "count.z64", counting_game());
    let undo = |active: &Active| active.state_files.kept().undo(0);
    let color =
        |active: &Active| active.state_files.pictures().get(0).unwrap().rgba()[..4].to_vec();

    let mut active = open();
    let first = save_at_next_step(&mut active, red);
    active.state_files.finish();
    assert_eq!(undo(&active), UndoSave::Nothing);
    let second = save_at_next_step(&mut active, blue);
    active.state_files.finish();
    assert_eq!(undo(&active), UndoSave::Undo);
    // File times can be coarser than these saves.
    let now = SystemTime::now();
    let [slot, replaced] = first_slot(&scratch.0);
    let set = |path: &Path, time| {
        let file = fs::File::options().write(true).open(path).unwrap();
        file.set_modified(time).unwrap();
    };
    set(&replaced, now - std::time::Duration::from_secs(3600));
    set(&slot, now);

    // It outlasts the session, and the game stays where it is.
    drop(active);
    let mut active = open();
    assert_eq!(
        (undo(&active), color(&active)),
        (UndoSave::Undo, blue.to_vec())
    );
    let here = active.session.machine().state_digest();
    assert_eq!(active.undo_save(0), StateResult::SaveUndone);
    assert_eq!(active.session.machine().state_digest(), here);
    assert_eq!(
        (undo(&active), color(&active)),
        (UndoSave::Redo, red.to_vec())
    );
    let hour_ago = saved_at(now - std::time::Duration::from_secs(3600));
    assert_eq!(active.state_files.saved(0), Some(hour_ago));
    assert_eq!(load_first(&mut active), first);
    assert_eq!(active.undo_save(0), StateResult::SaveRedone);
    assert_eq!(
        (undo(&active), color(&active)),
        (UndoSave::Undo, blue.to_vec())
    );
    assert_eq!(load_first(&mut active), second);

    // Pinch64 ended after a save moved the state, before its picture.
    drop(active);
    let [slot_picture, picture] = [&slot, &replaced].map(|path| path.with_extension("png"));
    fs::remove_file(&slot).unwrap();
    fs::rename(&picture, &slot_picture).unwrap();
    let mut active = open();
    assert!(active.state_files.pictures().get(0).is_none());
    assert_eq!(active.undo_save(0), StateResult::SaveUndone);
    assert_eq!(color(&active), red);
    // Past the points saved above, which this session starts before.
    step(&mut active);
    step(&mut active);
    save_at_next_step(&mut active, blue);

    // A save after an undo replaces the state that came back.
    assert_eq!(active.undo_save(0), StateResult::SaveUndone);
    save_at_next_step(&mut active, green);
    assert_eq!(active.undo_save(0), StateResult::SaveUndone);
    assert_eq!(
        (load_first(&mut active), color(&active)),
        (first, red.to_vec())
    );
    let files = fs::read_dir(scratch.0.join("states")).unwrap().count();
    assert_eq!(files, 4, "two states and their pictures");
}

#[test]
fn saving_faster_than_states_are_written_keeps_the_one_before_the_last() {
    let scratch = Scratch::new("undo-fast-saves");
    let mut active = boot(&scratch.0, "count.z64", counting_game());
    let mut digests = Vec::new();
    let states: Vec<_> = (0..5)
        .map(|_| {
            digests.push(save_at_next_step(&mut active, [0; 4]));
            active.states[0].clone().unwrap()
        })
        .collect();
    active.state_files.finish();
    for state in &states {
        active.state_files.write(0, state.clone(), None);
    }
    // The same point again is no state to go back from.
    for _ in 0..3 {
        active.state_files.write(0, states[4].clone(), None);
        active.state_files.finish();
    }
    assert_eq!(active.undo_save(0), StateResult::SaveUndone);
    assert_eq!(load_first(&mut active), digests[3]);
}

#[test]
fn undoing_a_save_never_takes_a_state_that_it_did_not_see() {
    let scratch = Scratch::new("undo-other-window");
    let mut active = boot(&scratch.0, "count.z64", counting_game());
    let states = [[1; 4], [2; 4], [3; 4]].map(|color| {
        let digest = save_at_next_step(&mut active, color);
        active.state_files.finish();
        (digest, fs::read(first_slot(&scratch.0)[0].clone()).unwrap())
    });
    let [slot, replaced] = first_slot(&scratch.0);
    // As another window leaves the files after it saved.
    fs::write(&replaced, &states[2].1).unwrap();
    fs::write(&slot, &states[0].1).unwrap();
    assert_eq!(active.undo_save(0), StateResult::SlotChanged);
    assert_eq!(fs::read(&slot).unwrap(), states[0].1);
    assert_eq!(fs::read(&replaced).unwrap(), states[2].1);
    // This window's own state still loads.
    assert_eq!(load_first(&mut active), states[2].0);
    // The player knows now, so asking again does it.
    assert_ne!(active.undo_save(0), StateResult::SlotChanged);
    assert_eq!(fs::read(&slot).unwrap(), states[2].1);
    assert_eq!(fs::read(&replaced).unwrap(), states[0].1);
}

#[test]
fn a_replaced_state_stays_when_it_cannot_come_back_or_load() {
    let scratch = Scratch::new("undo-refused");
    let open = || boot(&scratch.0, "count.z64", counting_game());
    let mut active = open();
    let first = save_at_next_step(&mut active, [1; 4]);
    let second = save_at_next_step(&mut active, [2; 4]);
    drop(active);
    let [slot, replaced] = first_slot(&scratch.0);
    let [newer, older] = [&slot, &replaced].map(|path| fs::read(path).unwrap());

    // A damaged file changes nothing.
    let mut damaged = older.clone();
    *damaged.last_mut().unwrap() ^= 1;
    fs::write(&replaced, &damaged).unwrap();
    let mut active = open();
    assert_eq!(active.undo_save(0), StateResult::EarlierUnreadable);
    assert_eq!(fs::read(&slot).unwrap(), newer);
    assert_eq!(fs::read(&replaced).unwrap(), damaged);
    assert_eq!(load_first(&mut active), second);
    drop(active);

    // One of another version comes back, but only that version loads it.
    let mut foreign = older.clone();
    foreign[6] ^= 0x80;
    fs::write(&replaced, &foreign).unwrap();
    let mut active = open();
    active.undo_save(0);
    assert_eq!(active.load_state(0), StateResult::OtherVersion);
    assert_eq!(fs::read(&slot).unwrap(), foreign);
    active.undo_save(0);
    assert_eq!(load_first(&mut active), second);
    drop(active);

    // Pinch64 ended after it moved the old state and before the new one had
    // its name.
    fs::write(&replaced, &older).unwrap();
    fs::remove_file(&slot).unwrap();
    let mut active = open();
    assert_eq!(active.state_files.kept().undo(0), UndoSave::Undo);
    assert_eq!(active.undo_save(0), StateResult::SaveUndone);
    assert_eq!(load_first(&mut active), first);
    assert_eq!(active.state_files.kept().undo(0), UndoSave::Nothing);
    drop(active);

    // It ended during an undo, before the newer one had its name.
    fs::write(replaced.with_added_extension("aside"), &newer).unwrap();
    let mut active = open();
    assert_ne!(active.state_files.kept().undo(0), UndoSave::Nothing);
    active.undo_save(0);
    assert_eq!(load_first(&mut active), second);
}

#[test]
fn a_save_that_cannot_keep_the_old_state_leaves_it_in_its_slot() {
    let scratch = Scratch::new("undo-no-room");
    let mut active = boot(&scratch.0, "count.z64", counting_game());
    save_at_next_step(&mut active, [1; 4]);
    active.state_files.finish();
    let [slot, replaced] = first_slot(&scratch.0);
    let first = fs::read(&slot).unwrap();
    // Nothing can take the place of a folder.
    fs::create_dir_all(replaced.join("in the way")).unwrap();
    let second = save_at_next_step(&mut active, [2; 4]);
    active.state_files.finish();
    assert_ne!(active.state_files.failed()[0].load(Ordering::Relaxed), 0);
    assert_eq!(fs::read(&slot).unwrap(), first);
    // The new one is only in memory, and undoing must not lose it.
    assert_eq!(active.undo_save(0), StateResult::SlotFailed);
    assert_eq!(load_first(&mut active), second);
}

#[test]
fn a_paused_game_undoes_a_save_in_the_current_slot() {
    let (_scratch, mut player) = advancing_player("undo-save-row", true);
    wait_for(&mut player, &|view| view.revision.field >= 2);
    let idle = |view: &Observation| view.pending == Pending::None;
    assert!(player.request(Action::CaptureState));
    let first = wait_for(&mut player, &idle).revision.field;
    wait_for(&mut player, &|view| view.revision.field > first);
    assert!(player.request(Action::CaptureState));
    wait_for(&mut player, &idle);
    assert!(!player.request(Action::UndoSave), "not during play");
    assert!(player.request(Action::Pause));
    wait_for(&mut player, &|view| {
        idle(view) && view.undo_save == UndoSave::Undo
    });
    assert!(player.request(Action::UndoSave));
    let view = wait_for(&mut player, &idle);
    assert_eq!(
        (view.phase, view.state_result, view.has_state),
        (Phase::Paused, StateResult::SaveUndone, true)
    );
    // The other slots have nothing to undo.
    assert!(player.next_state_slot());
    assert_eq!(player.observe(false).undo_save, UndoSave::Nothing);
    assert!(!player.request(Action::UndoSave));
    player.finish().unwrap();
}

#[test]
fn a_protected_state_stays_in_its_slot() {
    let scratch = Scratch::new("protect");
    let open = || boot(&scratch.0, "count.z64", counting_game());
    let mut active = open();
    save_at_next_step(&mut active, [1; 4]);
    let kept = save_at_next_step(&mut active, [2; 4]);
    // The same point in another slot is not protected with it.
    assert_eq!(active.capture_state(1), StateResult::Captured);
    assert_eq!(active.state_files.protect(0, true), StateResult::Protected);
    let files = first_slot(&scratch.0).map(|path| fs::read(path).unwrap());
    let unchanged = || first_slot(&scratch.0).map(|path| fs::read(path).unwrap()) == files;
    for _ in 0..2 {
        step(&mut active);
        assert_eq!(active.capture_state(0), StateResult::SlotProtected);
        assert_eq!(active.state_files.kept().undo(0), UndoSave::Nothing);
        assert_ne!(active.undo_save(0), StateResult::SaveUndone);
        assert_eq!(active.capture_state(1), StateResult::Captured);
        active.state_files.finish();
        assert!(unchanged());
        assert_eq!(load_first(&mut active), kept);
        // Also in the next session.
        drop(active);
        active = open();
    }
    assert_eq!(
        active.state_files.protect(0, false),
        StateResult::Unprotected
    );
    assert_eq!(active.state_files.kept().undo(0), UndoSave::Undo);
    let next = save_at_next_step(&mut active, [3; 4]);
    assert_eq!(load_first(&mut active), next);
    active.state_files.finish();
    // The new state is not protected, and the one before it can come back.
    assert_eq!(active.state_files.kept().protection(0), Protection::Off);
    assert_eq!(active.undo_save(0), StateResult::SaveUndone);
    assert_eq!(load_first(&mut active), kept);
}

#[test]
fn windows_respect_what_another_one_protected() {
    let scratch = Scratch::new("protect-windows");
    let mut active = boot(&scratch.0, "count.z64", counting_game());
    save_at_next_step(&mut active, [1; 4]);
    save_at_next_step(&mut active, [2; 4]);
    active.state_files.finish();
    let [slot, _] = first_slot(&scratch.0);
    let kept = fs::read(&slot).unwrap();
    let mut other = StateFiles::new(&active.progress, &active.session);
    assert_eq!(other.protect(0, true), StateResult::Protected);

    // This window's undo and a write already on its way come too late.
    assert_eq!(active.state_files.kept().undo(0), UndoSave::Undo);
    assert_eq!(active.undo_save(0), StateResult::SlotChanged);
    step(&mut active);
    let late = Arc::new(active.point().unwrap());
    active.state_files.write(0, late, None);
    active.state_files.finish();
    assert_ne!(active.state_files.failed()[0].load(Ordering::Relaxed), 0);
    assert_eq!(active.capture_state(0), StateResult::SlotProtected);
    assert_eq!(fs::read(&slot).unwrap(), kept);

    // A choice for a state that is no longer there changes nothing.
    let mut stale = StateFiles::new(&active.progress, &active.session);
    assert_eq!(other.protect(0, false), StateResult::Unprotected);
    step(&mut active);
    let newer = Arc::new(active.point().unwrap());
    other.write(0, newer, None);
    other.finish();
    for _ in 0..2 {
        // Asking again doesn't help until the window shows what is there.
        assert_eq!(stale.protect(0, true), StateResult::SlotChanged);
        assert!(!other.protects(0));
        stale.protects(0);
    }
    stale.show(0);
    assert_eq!(stale.protect(0, true), StateResult::Protected);
    assert!(other.protects(0));
}

#[test]
fn states_stay_when_nobody_can_tell_which_are_protected() {
    let scratch = Scratch::new("protect-unreadable");
    let mut active = boot(&scratch.0, "count.z64", counting_game());
    save_at_next_step(&mut active, [1; 4]);
    assert_eq!(active.capture_state(1), StateResult::Captured);
    assert_eq!(active.state_files.protect(0, true), StateResult::Protected);
    let file = first_slot(&scratch.0)[0].with_extension("protected");
    let good = fs::read(&file).unwrap();
    let protection = |active: &Active| {
        [0, 1, 2].map(|slot| {
            active.state_files.protects(slot);
            active.state_files.kept().protection(slot)
        })
    };
    assert_eq!(
        protection(&active),
        [Protection::On, Protection::Off, Protection::Off]
    );

    // An empty slot can still take a state.
    fs::write(&file, &good[..good.len() / 2]).unwrap();
    assert_eq!(
        protection(&active),
        [Protection::Unknown, Protection::Unknown, Protection::Off]
    );
    for slot in [0, 1] {
        assert_eq!(active.capture_state(slot), StateResult::SlotProtected);
    }
    // The player gives up one of them, which protects the other.
    assert_eq!(
        active.state_files.protect(1, false),
        StateResult::Unprotected
    );
    assert_eq!(
        protection(&active),
        [Protection::On, Protection::Off, Protection::Off]
    );

    // A choice that can't be written leaves things as they are.
    fs::remove_file(&file).unwrap();
    fs::create_dir(&file).unwrap();
    assert_eq!(
        active.state_files.protect(0, false),
        StateResult::SlotFailed
    );
    assert_eq!(active.capture_state(0), StateResult::SlotProtected);
}

#[test]
fn a_paused_game_protects_the_current_slot() {
    let (scratch, mut player) = advancing_player("protect-row", true);
    wait_for(&mut player, &|view| view.revision.field >= 2);
    let idle = |view: &Observation| view.pending == Pending::None;
    assert!(player.request(Action::CaptureState));
    wait_for(&mut player, &idle);
    assert!(
        !player.request(Action::ProtectState(true)),
        "not during play"
    );
    assert!(player.request(Action::Pause));
    wait_for(&mut player, &idle);
    for (on, protection, result) in [
        (true, Protection::On, StateResult::Protected),
        (false, Protection::Off, StateResult::Unprotected),
    ] {
        assert!(player.request(Action::ProtectState(on)));
        let view = wait_for(&mut player, &idle);
        assert_eq!(
            (view.phase, view.state_result, view.protection),
            (Phase::Paused, result, protection)
        );
    }
    assert!(player.request(Action::RenameState("Castle".into())));
    let view = wait_for(&mut player, &idle);
    assert_eq!(view.state_result, StateResult::Renamed);
    assert_eq!(&*view.state_name, "Castle");
    // Another window changes this slot, and saves and protects a state in the
    // next one. Only the second one shows here: this window still has its own
    // state for the first.
    let paths = fs::read_dir(scratch.0.join("states")).unwrap();
    let path = paths
        .map(|entry| entry.unwrap().path())
        .find(|path| path.extension().is_some_and(|kind| kind == "state"))
        .unwrap();
    let mut bytes = fs::read(&path).unwrap();
    bytes[7] = if bytes[7] == b'0' { b'1' } else { b'0' };
    let digest = String::from_utf8(bytes[7..71].to_vec()).unwrap();
    let name = path.file_stem().unwrap().to_str().unwrap();
    let next = path.with_file_name(format!("{name}-2.state"));
    let old = SystemTime::now() - Duration::from_secs(400 * 24 * 3600);
    for path in [&path, &next] {
        fs::write(path, &bytes).unwrap();
        let file = fs::File::options().write(true).open(path).unwrap();
        file.set_modified(old).unwrap();
    }
    let list = format!("Pinch64 protected states 1\n2 {digest}\nend\n");
    fs::write(path.with_extension("protected"), list).unwrap();
    let saved = player.observe(false).state_saved;
    assert!(player.request(Action::ProtectState(true)));
    let view = wait_for(&mut player, &idle);
    assert_eq!(view.state_result, StateResult::SlotTaken);
    assert_eq!(view.state_saved, saved);
    assert!(player.next_state_slot());
    assert!(!player.observe(false).has_state);
    assert!(player.request(Action::CaptureState));
    let view = wait_for(&mut player, &idle);
    assert_eq!(
        (view.state_result, view.protection, view.has_state),
        (StateResult::SlotProtected, Protection::On, true)
    );
    assert_eq!(view.state_saved, saved_at(old));
    // There is nothing to protect in an empty slot.
    assert!(player.next_state_slot());
    assert!(!player.request(Action::ProtectState(true)));
    player.finish().unwrap();
}

#[test]
fn protection_is_for_the_state_that_the_window_shows() {
    let scratch = Scratch::new("protect-shown");
    let player = Player::new(|| {}).unwrap();
    let mut active = boot(&scratch.0, "count.z64", counting_game());
    let own = save_at_next_step(&mut active, SHOWN[0]);
    active.state_files.finish();
    step(&mut active);
    let newer = active.session.machine().state_digest();
    let point = Arc::new(active.point().unwrap());
    let mut other = StateFiles::new(&active.progress, &active.session);
    for slot in [0, 1] {
        other.write(slot, point.clone(), shown(SHOWN[1]));
        other.finish();
        assert_eq!(other.protect(slot, true), StateResult::Protected);
    }
    let mut active = opened(active).publish(&mut player.exchange.output.lock().unwrap());
    // This window may have the only copy of its state, so no choice drops it.
    assert_eq!(active.capture_state(0), StateResult::SlotProtected);
    for on in [false, true] {
        let refused = (StateResult::SlotTaken, false);
        assert_eq!(active.protect_state(0, on), refused);
        assert_eq!(load_first(&mut active), own);
        assert!(other.protects(0));
    }
    // Neither does an undo after that, now that the other window has two
    // states there.
    assert_eq!(other.protect(0, false), StateResult::Unprotected);
    step(&mut active);
    let third = Arc::new(active.point().unwrap());
    other.write(0, third, None);
    other.finish();
    assert_eq!(
        active.protect_state(0, true),
        (StateResult::SlotTaken, false)
    );
    assert_eq!(active.undo_save(0), StateResult::SlotChanged);
    assert_eq!(load_first(&mut active), own);
    // A slot that was empty when this window looked.
    assert_eq!(active.capture_state(1), StateResult::SlotProtected);
    let picture = active.state_files.pictures().get(1).unwrap();
    assert_eq!(picture.rgba()[..4], SHOWN[1]);
    let done = (StateResult::Unprotected, false);
    assert_eq!(active.protect_state(1, false), done);
    // Once this window loaded it, the choice is for that one, even if the
    // earlier one is back.
    assert_eq!(active.capture_state(2), StateResult::Captured);
    active.state_files.finish();
    active.states[2] = None;
    let mut other = StateFiles::new(&active.progress, &active.session);
    other.write(2, point, None);
    other.finish();
    assert_eq!(active.load_state(2), StateResult::Loaded);
    assert_eq!(active.session.machine().state_digest(), newer);
    assert_eq!(other.undo_save(2), StateResult::SaveUndone);
    assert_eq!(
        active.protect_state(2, true),
        (StateResult::SlotTaken, false)
    );
}

#[test]
fn a_name_stays_with_its_state() {
    let scratch = Scratch::new("state-name");
    let open = || boot(&scratch.0, "count.z64", counting_game());
    let mut active = open();
    let name = |active: &Active| active.state_files.kept().name(0);
    let named = (StateResult::Renamed, false);
    save_at_next_step(&mut active, SHOWN[0]);
    assert_eq!(active.rename_state(0, " First\ncastle "), named);
    assert_eq!(&*name(&active), "First castle");
    // The same point in another slot has no name.
    active.capture_state(1);
    active.state_files.finish();
    assert_eq!(&*active.state_files.kept().name(1), "");

    // A new state has none, from the moment the player saves it.
    step(&mut active);
    let newer = Arc::new(active.point().unwrap());
    active.state_files.write(0, newer, None);
    assert_eq!(&*name(&active), "");
    active.state_files.finish();
    assert_eq!(&*name(&active), "");
    assert_eq!(active.rename_state(0, "Second"), named);
    for (result, expected) in [
        (StateResult::SaveUndone, "First castle"),
        (StateResult::SaveRedone, "Second"),
    ] {
        assert_eq!(active.undo_save(0), result);
        assert_eq!(&*name(&active), expected);
        // Also in the next session.
        drop(active);
        active = open();
        assert_eq!(&*name(&active), expected);
    }

    // Naming changes neither state nor what is protected.
    let files = || first_slot(&scratch.0).map(|path| fs::read(path).unwrap());
    let before = files();
    assert_eq!(active.state_files.protect(0, true), StateResult::Protected);
    assert_eq!(active.rename_state(0, "Third"), named);
    assert_eq!(active.state_files.kept().protection(0), Protection::On);
    assert_eq!(&*name(&active), "Third");
    assert_eq!(active.rename_state(0, " "), named);
    assert_eq!(&*name(&active), "");
    assert_eq!(files(), before);
    // The one before it keeps its own.
    assert_eq!(
        active.state_files.protect(0, false),
        StateResult::Unprotected
    );
    assert_eq!(active.undo_save(0), StateResult::SaveUndone);
    assert_eq!(&*name(&active), "First castle");

    // A damaged file costs the names and nothing else.
    let [slot, _] = first_slot(&scratch.0);
    let list = slot.with_extension("names");
    fs::write(&list, b"Pinch64 state names 1\n1 ").unwrap();
    drop(active);
    active = open();
    assert_eq!(&*name(&active), "");
    assert_eq!(active.load_state(0), StateResult::Loaded);
    assert_eq!(active.rename_state(0, "Again"), named);
    assert_eq!(&*name(&active), "Again");
    // A newer version's stays as it is.
    let newer = b"Pinch64 state names 2\n\xff";
    fs::write(&list, newer).unwrap();
    assert_eq!(active.rename_state(0, "Lost").0, StateResult::SlotFailed);
    assert_eq!(fs::read(&list).unwrap(), newer);
    // One that can't be written leaves the name there was.
    fs::remove_file(&list).unwrap();
    fs::create_dir(&list).unwrap();
    assert_eq!(active.rename_state(0, "Lost").0, StateResult::SlotFailed);
    assert_eq!(&*name(&active), "Again");
}

#[test]
fn a_name_is_for_the_state_that_the_window_shows() {
    let scratch = Scratch::new("state-name-windows");
    let mut active = boot(&scratch.0, "count.z64", counting_game());
    let own = save_at_next_step(&mut active, SHOWN[0]);
    active.state_files.finish();
    let mut viewer = StateFiles::new(&active.progress, &active.session);
    let mut other = StateFiles::new(&active.progress, &active.session);
    step(&mut active);
    other.write(0, Arc::new(active.point().unwrap()), None);
    other.finish();
    assert_eq!(other.rename(0, "Other"), StateResult::Renamed);

    // A window with its own state there keeps it, and one without shows the
    // other one first, with its name.
    let refused = (StateResult::SlotTaken, false);
    assert_eq!(active.rename_state(0, "Mine"), refused);
    assert_eq!(&*active.state_files.kept().name(0), "");
    assert_eq!(load_first(&mut active), own);
    assert_eq!(viewer.rename(0, "Mine"), StateResult::SlotChanged);
    assert_eq!(&*viewer.kept().name(0), "");
    viewer.show(0);
    assert_eq!(&*viewer.kept().name(0), "Other");
    assert_eq!(viewer.rename(0, "Mine"), StateResult::Renamed);
    other.show(0);
    assert_eq!(&*other.kept().name(0), "Mine");
    // An undo still notices the state that this window has not seen.
    assert_eq!(active.undo_save(0), StateResult::SlotChanged);
}

/// The states and pictures of three points, by the color in the picture.
struct Points([(PathBuf, Vec<u8>, Vec<u8>); 3]);

const SHOWN: [[u8; 4]; 3] = [[255, 0, 0, 255], [0, 255, 0, 255], [0, 0, 255, 255]];

impl Points {
    /// Leaves the first point replaced and the second in the slot.
    fn save(profile: &Path) -> Self {
        let mut active = boot(profile, "count.z64", counting_game());
        let [slot, replaced] = first_slot(profile);
        let mut points = SHOWN.map(|color| {
            save_at_next_step(&mut active, color);
            active.state_files.finish();
            let files = [slot.clone(), slot.with_extension("png")];
            let [state, picture] = files.map(|file| fs::read(file).unwrap());
            (slot.clone(), state, picture)
        });
        points[0].0 = replaced;
        for (path, state, picture) in &points[..2] {
            fs::write(path, state).unwrap();
            fs::write(path.with_extension("png"), picture).unwrap();
        }
        Self(points)
    }

    /// Which points the two files have, whole and with no other's picture.
    fn kept(&self, files: &StateFiles, profile: &Path) -> [usize; 2] {
        let [slot, replaced] = first_slot(profile);
        let kept = [&slot, &replaced].map(|path| {
            let state = fs::read(path).unwrap();
            let point = self.0.iter().position(|(_, of, _)| *of == state);
            let point = point.expect("a whole state");
            if let Some(picture) = crate::state_picture::load(path).unwrap() {
                assert_eq!(picture.rgba()[..4], SHOWN[point]);
            }
            point
        });
        if let Some(shown) = files.pictures().get(0) {
            assert_eq!(shown.rgba()[..4], SHOWN[kept[0]]);
        }
        let left = fs::read_dir(profile.join("states")).unwrap();
        let aside = left.filter(|file| {
            let name = file.as_ref().unwrap().file_name();
            name.to_string_lossy().ends_with(".aside")
        });
        assert_eq!(aside.count(), 0);
        kept
    }

    /// Both states come back and load, with the pictures of those before
    /// the third.
    fn check(&self, files: &mut StateFiles, profile: &Path) -> [usize; 2] {
        let kept = self.kept(files, profile);
        for expected in [[kept[1], kept[0]], kept] {
            let undone = files.undo_save(0);
            assert!(matches!(
                undone,
                StateResult::SaveUndone | StateResult::SaveRedone
            ));
            assert_eq!(self.kept(files, profile), expected);
            if expected[0] < 2 {
                assert!(files.pictures().get(0).is_some(), "{expected:?}");
            }
        }
        kept
    }
}

#[test]
fn a_slot_is_whole_again_wherever_a_save_or_an_undo_ended() {
    const NONE: Option<usize> = None;
    let some = |point| Some(point);
    let scratch = Scratch::new("undo-interrupted");
    let points = Points::save(&scratch.0);
    let [slot, replaced] = first_slot(&scratch.0);
    let aside = |path: &Path| path.with_added_extension("aside");
    let [picture, other] = [&slot, &replaced].map(|path| path.with_extension("png"));
    let files = [
        slot.clone(),
        replaced.clone(),
        aside(&replaced),
        picture,
        other.clone(),
        aside(&other),
    ];
    let mut active = boot(&scratch.0, "count.z64", counting_game());
    step(&mut active);
    step(&mut active);
    save_at_next_step(&mut active, SHOWN[2]);
    let third = active.states[0].take().unwrap();
    drop(active);
    let left = [
        // The point in the slot, the one before it and the one on its way, then
        // the same for their pictures. First a save of the third point.
        ([NONE, some(0), some(1)], [some(1), some(0), NONE], [1, 0]),
        (
            [some(2), some(0), some(1)],
            [some(1), some(0), NONE],
            [2, 1],
        ),
        ([some(2), some(1), NONE], [some(1), some(0), NONE], [2, 1]),
        ([some(2), some(1), NONE], [NONE, some(0), some(1)], [2, 1]),
        ([some(2), some(1), NONE], [some(0), some(1), NONE], [2, 1]),
        ([some(2), some(1), NONE], [some(2), some(1), NONE], [2, 1]),
        // An undo.
        ([some(0), NONE, some(1)], [some(1), some(0), NONE], [0, 1]),
        ([some(0), some(1), NONE], [some(1), some(0), NONE], [0, 1]),
        ([some(0), some(1), NONE], [NONE, some(0), some(1)], [0, 1]),
        ([some(0), some(1), NONE], [some(0), NONE, some(1)], [0, 1]),
    ];
    let lay = |states: [Option<usize>; 3], pictures: [Option<usize>; 3]| {
        for (at, (file, point)) in files
            .iter()
            .zip(states.into_iter().chain(pictures))
            .enumerate()
        {
            let _ = fs::remove_file(file);
            if let Some(point) = point {
                let (_, state, picture) = &points.0[point];
                fs::write(file, if at < 3 { state } else { picture }).unwrap();
            }
        }
    };
    for (states, pictures, expected) in left {
        // The next session, and a window that was open already.
        lay(states, pictures);
        let mut active = boot(&scratch.0, "count.z64", counting_game());
        assert_eq!(points.check(&mut active.state_files, &scratch.0), expected);
        lay([Some(1), Some(0), None], [Some(1), Some(0), None]);
        let open = || StateFiles::new(&active.progress, &active.session);
        let mut second = open();
        lay(states, pictures);
        if second.undo_save(0) == StateResult::SlotChanged {
            assert_eq!(points.kept(&open(), &scratch.0), expected);
        } else {
            assert_eq!(points.kept(&second, &scratch.0), [expected[1], expected[0]]);
        }
        lay(states, pictures);
        let mut second = open();
        lay(states, pictures);
        second.write(0, third.clone(), shown(SHOWN[2]));
        second.finish();
        assert_eq!(points.kept(&second, &scratch.0)[0], 2);
    }
}

#[test]
fn an_empty_slot_still_offers_its_earlier_state() {
    let scratch = Scratch::new("undo-empty-slot");
    let points = Points::save(&scratch.0);
    fs::remove_file(&first_slot(&scratch.0)[0]).unwrap();
    let mut player = Player::new(|| {}).unwrap();
    let opened = opened(boot(&scratch.0, "count.z64", counting_game()));
    let mut active = opened.publish(&mut player.exchange.output.lock().unwrap());
    let view = player.observe(false);
    assert_eq!((view.has_state, view.undo_save), (false, UndoSave::Undo));
    assert_eq!(active.undo_save(0), StateResult::SaveUndone);
    assert_eq!(player.observe(false).undo_save, UndoSave::Nothing);
    let picture = player.observe(false).state_picture.unwrap();
    assert_eq!(picture.rgba()[..4], SHOWN[0]);
    assert_eq!(fs::read(&points.0[1].0).unwrap(), points.0[0].1);
    assert_eq!(active.load_state(0), StateResult::Loaded);
    drop(active);
    player.finish().unwrap();
}

/// Ends a real save and a real undo after each rename that they make.
#[cfg(target_os = "linux")]
#[test]
#[ignore = "needs strace"]
fn a_killed_save_or_undo_leaves_two_whole_states() {
    use std::os::unix::process::ExitStatusExt;
    use std::process::Command;
    const CHILD: &str = "PINCH64_TEST_KILLED_SAVE";
    if let Ok(does) = std::env::var(CHILD) {
        let mut active = boot(Path::new("."), "count.z64", counting_game());
        if does == "save" {
            step(&mut active);
            step(&mut active);
            save_at_next_step(&mut active, SHOWN[2]);
            active.state_files.finish();
        } else {
            assert_eq!(active.undo_save(0), StateResult::SaveUndone);
        }
        std::process::exit(0);
    }
    let scratch = Scratch::new("undo-killed");
    let points = Points::save(&scratch.0);
    // Progress of other games, which is not the states' to touch.
    for (folder, file) in [("saves", "game.sra"), ("paks", "card.mpk")] {
        fs::create_dir_all(scratch.0.join(folder)).unwrap();
        fs::write(scratch.0.join(folder).join(file), file).unwrap();
    }
    let others = || {
        let mut files = kept_files(&scratch.0);
        files.retain(|(path, _)| !path.starts_with(scratch.0.join("states")));
        files
    };
    let progress = others();
    for (does, outcomes) in [("save", [[1, 0], [2, 1]]), ("undo", [[1, 0], [0, 1]])] {
        let mut kills = [0; 2];
        for after in 1.. {
            assert!(after < 30, "{does} never finished");
            fs::remove_dir_all(scratch.0.join("states")).unwrap();
            fs::create_dir(scratch.0.join("states")).unwrap();
            for (path, state, picture) in &points.0[..2] {
                fs::write(path, state).unwrap();
                fs::write(path.with_extension("png"), picture).unwrap();
            }
            let renames = "rename,renameat,renameat2";
            let ran = Command::new("strace")
                .args(["-f", "-o", "/dev/null", "-e", &format!("trace={renames}")])
                .args(["-e", &format!("inject={renames}:signal=KILL:when={after}")])
                .arg(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "--ignored",
                    std::thread::current().name().unwrap(),
                ])
                .current_dir(&scratch.0)
                .env(CHILD, does)
                .output()
                .unwrap();
            let mut active = boot(&scratch.0, "count.z64", counting_game());
            let kept = points.check(&mut active.state_files, &scratch.0);
            drop(active);
            assert_eq!(others(), progress);
            if ran.status.success() {
                assert_eq!(kept, outcomes[1]);
                break;
            }
            assert_eq!(ran.status.signal(), Some(9), "{ran:?}");
            let outcome = outcomes.iter().position(|&outcome| outcome == kept);
            kills[outcome.expect("before or after")] += 1;
        }
        println!("{does}: killed before {}, after {}", kills[0], kills[1]);
        assert!(kills[0] >= 1 && kills[1] >= 3, "{does}: {kills:?}");
    }
}

/// A game that only waits, so a minute of it passes quickly.
fn waiting_game(profile: &Path) -> Active {
    let mut code = guest::vi_ntsc(0x2000);
    code.extend([0x1000_ffff, 0]);
    let mut bytes = guest::rom(code);
    bytes[0x3f] = 0x50; // libdragon's header for Matsushita FlashRAM
    boot(profile, "wait.z64", bytes)
}

fn switch_settings(expansion: Option<bool>) -> SwitchSettings {
    SwitchSettings {
        reserved_pads: [false; 4],
        expansion,
        presence: [Presence::Auto; gamepad::PORTS],
        session_ports: 0,
        requested_paks: [PakPreference::Manual(PakChoice::NoPak); gamepad::PORTS],
        session_paks: 0,
        game_boys: [false; gamepad::PORTS],
    }
}

#[test]
fn a_switch_checks_the_remembered_game_and_offered_point_without_opening_progress() {
    let scratch = Scratch::new("switch-preflight");
    let mut active = waiting_game(&scratch.0);
    let digest = active.session.cartridge_sha256();
    let expansion = Some(active.session.hardware().expansion_pak);
    let game = Played {
        member: None,
        transfers: Default::default(),
        path: scratch.0.join("wait.z64"),
        digest: Some(digest),
        patched: None,
        add_on: None,
    };
    let cancel = AtomicBool::new(false);
    let identity = SwitchIdentity::Image {
        source: digest,
        played: digest,
        cheats: None,
    };
    let untouched = scratch.0.join("unopened");
    assert_eq!(
        check_switch(
            &game,
            &untouched,
            None,
            &switch_settings(expansion),
            &cancel
        ),
        Ok(identity)
    );
    assert!(!untouched.exists());
    let check = |point| {
        check_switch(
            &game,
            &scratch.0,
            point,
            &switch_settings(expansion),
            &cancel,
        )
    };
    assert_eq!(check(Some(digest)), Err(SwitchRefusal::LeftOff));
    step(&mut active);
    assert!(active.prepare_return(false));
    assert!(active.keep_end());
    drop(active);
    let end = kept_state(&scratch.0);
    let original = fs::read(&end).unwrap();
    let rom = fs::read(&game.path).unwrap();
    assert!(crate::can_go_on(&scratch.0, &digest, false));
    assert_eq!(check(Some(digest)), Ok(identity));
    assert_eq!(fs::read(&end).unwrap(), original);
    assert_eq!(
        check_switch(
            &game,
            &scratch.0,
            Some(digest),
            &switch_settings(expansion.map(|value| !value)),
            &cancel
        ),
        Err(SwitchRefusal::LeftOff)
    );
    // A readable layout alone cannot promise a usable continuation.
    // Keep all three checksums valid but bind the snapshot to another game.
    let incompatible = from_another_core(&original, 85);
    fs::write(&end, &incompatible).unwrap();
    assert!(crate::can_go_on(&scratch.0, &digest, false));
    assert_eq!(check(Some(digest)), Err(SwitchRefusal::LeftOff));
    assert_eq!(check(None), Ok(identity));
    assert_eq!(fs::read(&end).unwrap(), incompatible);
    fs::write(&end, &original).unwrap();
    // Ordinary progress newer than the offered point is refused. Create
    // an authored save path if the otherwise idle guest never wrote one.
    let name: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
    let save = scratch.0.join("saves").join(format!("{name}.sav"));
    let existed = save.exists();
    if !existed {
        fs::create_dir_all(save.parent().unwrap()).unwrap();
        fs::write(&save, vec![0xff; FLASH_BYTES]).unwrap();
    }
    let file = fs::OpenOptions::new().write(true).open(&save).unwrap();
    let old_time = file.metadata().unwrap().modified().unwrap();
    file.set_modified(fs::metadata(&end).unwrap().modified().unwrap() + Duration::from_secs(2))
        .unwrap();
    assert_eq!(check(Some(digest)), Err(SwitchRefusal::LeftOff));
    file.set_modified(old_time).unwrap();
    drop(file);
    if !existed {
        fs::remove_file(save).unwrap();
    }
    assert_eq!(check(Some(digest)), Ok(identity));
    // The inexpensive list scan still believes this header; the actual
    // preflight reads and rejects a damaged body, without writing anything.
    let mut damaged = original.clone();
    *damaged.last_mut().unwrap() ^= 1;
    fs::write(&end, &damaged).unwrap();
    assert!(crate::can_go_on(&scratch.0, &digest, false));
    assert_eq!(check(Some(digest)), Err(SwitchRefusal::LeftOff));
    assert_eq!(check(None), Ok(identity)); // explicit Beginning remains available
    assert_eq!(fs::read(&end).unwrap(), damaged);
    fs::write(&end, &original).unwrap();
    assert_eq!(check(Some(digest)), Ok(identity));
    fs::remove_file(&game.path).unwrap();
    assert_eq!(check(None), Err(SwitchRefusal::Content(Problem::ReadGame)));
    fs::write(&game.path, counting_game()).unwrap();
    assert_eq!(check(None), Err(SwitchRefusal::Changed));
    assert_eq!(check(Some(digest)), Err(SwitchRefusal::Changed));
    fs::write(&game.path, &rom).unwrap();
    assert_eq!(check(Some(digest)), Ok(identity));
    assert_eq!(fs::read(&end).unwrap(), original);
}

#[test]
fn a_switch_preflights_the_destination_title_and_window_accessory_choices() {
    let scratch = Scratch::new("switch-media");
    let folder = &scratch.0;
    assert_eq!(crate::progress::create_card(folder, 42).unwrap(), 1);
    let mut active = boot_with(
        folder,
        "card.z64",
        counting_game(),
        Fitted {
            paks: [
                PakChoice::Controller,
                PakChoice::Rumble,
                PakChoice::NoPak,
                PakChoice::Transfer,
            ],
            ..Fitted::default()
        },
    );
    let digest = active.session.cartridge_sha256();
    let game = Played {
        member: None,
        transfers: Default::default(),
        path: folder.join("card.z64"),
        digest: Some(digest),
        patched: None,
        add_on: None,
    };
    let mut settings = switch_settings(Some(active.session.hardware().expansion_pak));
    settings.requested_paks[3] = PakPreference::Manual(PakChoice::Transfer);
    let title = GamePorts {
        paks: [GamePorts::card_code(0), Some(2), None, None],
        ..GamePorts::default()
    };
    title.save(folder, digest, GamePorts::default()).unwrap();
    // Independently generated actual mounted state: no prediction based
    // on the file we are about to read.
    assert_eq!(active.progress.cards(), [1, 0, 0, 0]);
    assert!(active.session.rumble().is_none());
    assert!(active.session.extra_rumble(1).is_some());
    assert!(transfer_pak(&active.session, 3).is_some());
    step(&mut active);
    assert!(active.prepare_return(false));
    assert!(active.keep_end());
    drop(active);
    let end = kept_state(folder);
    let original = fs::read(&end).unwrap();
    let names = |path: &Path| {
        let mut names: Vec<_> = fs::read_dir(path)
            .unwrap()
            .map(|file| file.unwrap().file_name())
            .collect();
        names.sort();
        names
    };
    let card_files = names(&folder.join("paks"));
    let cancel = AtomicBool::new(false);
    let check = |settings: &SwitchSettings, continues: bool| {
        check_switch(
            &game,
            folder,
            continues.then_some(digest),
            settings,
            &cancel,
        )
    };
    let good = check(&settings, true).unwrap();

    let changed_card = GamePorts {
        paks: [GamePorts::card_code(1), Some(2), None, None],
        ..title
    };
    changed_card.save(folder, digest, title).unwrap();
    assert!(crate::can_go_on(folder, &digest, false));
    assert_eq!(check(&settings, true), Err(SwitchRefusal::LeftOff));
    assert_eq!(check(&settings, false), Ok(good));

    // A successful check can precede the title change. The real worker
    // must refuse the old selection before boot (no new card or profile
    // publication), rather than simply fail the post-boot state restore.
    {
        let _desktop = desktop_io_test();
        let mut player = Player::new(|| {}).unwrap();
        player.expansion = settings.expansion;
        player.requested_paks = settings.requested_paks;
        assert!(player.open_switch(game.path.clone(), None, folder.clone(), good, Some(digest)));
        let view = wait_for(&mut player, &|view| {
            view.pending == Pending::None && view.problem != Problem::None
        });
        assert_eq!(
            (view.phase, view.problem),
            (Phase::Home, Problem::SwitchChanged)
        );
        player.finish().unwrap();
    }
    assert_eq!(names(&folder.join("paks")), card_files);
    assert_eq!(fs::read(&end).unwrap(), original);
    title.save(folder, digest, changed_card).unwrap();
    assert_eq!(check(&settings, true), Ok(good));

    // A departing game sharing this card can publish progress after the
    // first check. A later timestamp alone must prevent opening progress.
    let card = folder.join("paks").join("controller-1.mpk");
    let card_bytes = fs::read(&card).unwrap();
    let file = fs::OpenOptions::new().write(true).open(&card).unwrap();
    let old_time = file.metadata().unwrap().modified().unwrap();
    file.set_modified(fs::metadata(&end).unwrap().modified().unwrap() + Duration::from_secs(2))
        .unwrap();
    assert_eq!(check(&settings, true), Err(SwitchRefusal::LeftOff));
    {
        let _desktop = desktop_io_test();
        let mut player = Player::new(|| {}).unwrap();
        player.expansion = settings.expansion;
        player.requested_paks = settings.requested_paks;
        assert!(player.open_switch(game.path.clone(), None, folder.clone(), good, Some(digest)));
        let view = wait_for(&mut player, &|view| {
            view.pending == Pending::None && view.problem != Problem::None
        });
        assert_eq!(
            (view.phase, view.problem),
            (Phase::Home, Problem::SwitchChanged)
        );
        player.finish().unwrap();
    }
    assert_eq!(fs::read(&end).unwrap(), original);
    assert_eq!(fs::read(&card).unwrap(), card_bytes);
    file.set_modified(old_time).unwrap();
    drop(file);
    assert_eq!(check(&settings, true), Ok(good));

    // A window override wins over the matching title binding.
    settings.requested_paks[0] = PakPreference::Manual(PakChoice::NoPak);
    settings.session_paks = 1;
    assert_eq!(check(&settings, true), Err(SwitchRefusal::LeftOff));
    settings.requested_paks[0] = PakPreference::Manual(PakChoice::Controller);
    assert_eq!(check(&settings, true), Ok(good));
    settings.session_paks = 0;
    // An empty port has no Pak. Only a Rumble Pak isn't missed.
    for (port, expected) in [(1, Ok(good)), (0, Err(SwitchRefusal::LeftOff))] {
        settings.presence[port] = Presence::Empty;
        settings.session_ports = 1 << port;
        assert_eq!(check(&settings, true), expected);
        settings.presence[port] = Presence::Auto;
    }
    settings.session_ports = 0;

    // A newly inserted Game Boy cartridge isn't the empty Transfer Pak
    // in the saved point. No ROM need be opened to know it's different.
    settings.game_boys[3] = true;
    assert_eq!(check(&settings, true), Err(SwitchRefusal::LeftOff));
    assert_eq!(check(&settings, false), Ok(good));
    settings.game_boys[3] = false;
    assert_eq!(check(&settings, true), Ok(good));
    assert_eq!(fs::read(&end).unwrap(), original);
    assert_eq!(names(&folder.join("paks")), card_files);
}

#[test]
fn a_switch_distinguishes_a_dedicated_game_card_from_numbered_media() {
    let scratch = Scratch::new("switch-game-card");
    let mut active = boot_with(
        &scratch.0,
        "dedicated.z64",
        counting_game(),
        Fitted {
            paks: [
                PakChoice::GameCard,
                PakChoice::NoPak,
                PakChoice::NoPak,
                PakChoice::NoPak,
            ],
            ..Fitted::default()
        },
    );
    let digest = active.session.cartridge_sha256();
    let game = Played {
        member: None,
        transfers: Default::default(),
        path: scratch.0.join("dedicated.z64"),
        digest: Some(digest),
        patched: None,
        add_on: None,
    };
    let mut settings = switch_settings(Some(active.session.hardware().expansion_pak));
    settings.requested_paks[0] = PakPreference::Manual(PakChoice::GameCard);
    // The guest sees a Controller Pak but the profile owns a different card.
    assert_eq!(active.progress.cards(), [5, 0, 0, 0]);
    step(&mut active);
    assert!(active.prepare_return(false));
    assert!(active.keep_end());
    drop(active);
    let cancel = AtomicBool::new(false);
    let check = |settings: &SwitchSettings| {
        check_switch(&game, &scratch.0, Some(digest), settings, &cancel)
    };
    assert!(check(&settings).is_ok());
    settings.requested_paks[0] = PakPreference::Manual(PakChoice::Controller);
    assert_eq!(check(&settings), Err(SwitchRefusal::LeftOff));
    settings.requested_paks[0] = PakPreference::Manual(PakChoice::GameCard);
    settings.requested_paks[1] = PakPreference::Manual(PakChoice::GameCard);
    assert_eq!(check(&settings), Err(SwitchRefusal::LeftOff));
}

#[test]
fn a_switch_checks_patch_and_cheat_files_with_the_normal_loader() {
    let scratch = Scratch::new("switch-recipe");
    let rom =
        include_bytes!("../../../pinch64-headless/tests/fixtures/libdragon-overlay/overlay.z64");
    let bps =
        include_bytes!("../../../pinch64-headless/tests/fixtures/libdragon-overlay/patched.bps");
    let path = scratch.0.join("game.z64");
    let patch = scratch.0.join("game.bps");
    let codes = scratch.0.join("game.txt");
    fs::write(&path, rom).unwrap();
    fs::write(&patch, bps).unwrap();
    fs::write(&codes, "80003001 0064\n").unwrap();
    let cancel = AtomicBool::new(false);
    let Content::Ready(image) = content::open_to_play(&path, &cancel).unwrap() else {
        panic!("expected one game");
    };
    let patched = content::patched(&image, &patch, &cancel).unwrap().0;
    assert_eq!(
        pinch64_host::sha256_hex(patched.bytes()),
        "a527865b0c2ef69f5c83890067ff77821ac9266354f570730bd915a753efd8fe"
    );
    let profile = scratch.0.join("unopened");
    let mut game = Played {
        member: None,
        transfers: Default::default(),
        path: path.clone(),
        digest: Some(image.sha256()),
        patched: Some(patched.sha256()),
        add_on: Some(AddOn::Cheats {
            file: codes.clone(),
            on: None,
            patch: Some(patch.clone()),
        }),
    };
    let check = |game: &Played| check_switch(game, &profile, None, &switch_settings(None), &cancel);
    let identity = check(&game).unwrap();
    assert!(
        matches!(identity, SwitchIdentity::Image { source, played, cheats: Some(_) } if source == image.sha256() && played == patched.sha256())
    );
    game.patched = Some([0; 32]);
    assert_eq!(check(&game), Err(SwitchRefusal::Changed));
    game.patched = Some(patched.sha256());
    fs::remove_file(&patch).unwrap();
    assert_eq!(
        check(&game),
        Err(SwitchRefusal::Content(Problem::ReadPatch))
    );
    fs::write(&patch, bps).unwrap();
    fs::remove_file(&codes).unwrap();
    assert_eq!(
        check(&game),
        Err(SwitchRefusal::Content(Problem::ReadCheats))
    );
    fs::write(&codes, "80003001 0064\n").unwrap();
    assert_eq!(check(&game), Ok(identity));
    assert!(!profile.exists());
    assert_eq!(fs::read(&path).unwrap(), rom);
    assert_eq!(fs::read(&patch).unwrap(), bps);

    // A valid but different cheat choice after preflight must not open
    // progress. The real launch worker checks the codes before boot.
    let _desktop = desktop_io_test();
    fs::write(&codes, "80003001 0065\n").unwrap();
    let mut player = Player::new(|| {}).unwrap();
    assert!(player.open_switch(path, game.add_on, profile.clone(), identity, None));
    let view = wait_for(&mut player, &|view| {
        view.pending == Pending::None && view.problem != Problem::None
    });
    assert_eq!(
        (view.phase, view.problem),
        (Phase::Home, Problem::SwitchChanged)
    );
    assert!(!profile.exists());
    player.finish().unwrap();
}

#[test]
fn a_switch_checks_actual_destination_identity_before_any_progress() {
    use std::io::Write as _;

    let _desktop = desktop_io_test();
    let scratch = Scratch::new("switch-launch");
    let profile = scratch.0.join("unopened");
    let path = scratch.0.join("game.z64");
    let a = counting_game();
    let mut b = a.clone();
    b.extend_from_slice(&[0; 4]);
    // Distinguishable, complete images, with the same save board.
    fs::write(&path, &a).unwrap();
    let mut game = Played {
        member: None,
        transfers: Default::default(),
        path: path.clone(),
        digest: None,
        patched: None,
        add_on: None,
    };
    let cancel = AtomicBool::new(false);
    let identity = check_switch(&game, &profile, None, &switch_settings(None), &cancel).unwrap();
    let SwitchIdentity::Image { played, .. } = identity else {
        panic!("expected one image");
    };

    fs::write(&path, &b).unwrap();
    let mut player = Player::new(|| {}).unwrap();
    let refused = |player: &mut Player| {
        let view = wait_for(player, &|view| {
            view.pending == Pending::None && view.problem != Problem::None
        });
        assert_eq!(
            (view.phase, view.problem),
            (Phase::Home, Problem::SwitchChanged)
        );
        assert!(!profile.exists());
    };
    for left_off in [None, Some(played)] {
        assert!(player.open_switch(path.clone(), None, profile.clone(), identity, left_off));
        refused(&mut player);
    }

    // A previously single image cannot turn into a chooser. A recent file
    // that did have multiple unknown members can deliberately choose one.
    let mut zip = zip::ZipWriter::new(fs::File::create(&path).unwrap());
    for (name, bytes) in [("a.z64", &a), ("b.z64", &b)] {
        zip.start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(bytes).unwrap();
    }
    zip.finish().unwrap();
    assert!(player.open_switch(path.clone(), None, profile.clone(), identity, None));
    refused(&mut player);
    // A recent multi-member archive still asks, but a different member
    // must never run with the previously selected writable cartridge.
    let mut bound = game.clone();
    bound.member = Some(played);
    Arc::make_mut(&mut bound.transfers)[0] = Some(Transfer::Empty);
    let mut disabled = switch_settings(None);
    disabled.presence[0] = Presence::Empty;
    disabled.session_ports = 1;
    assert_eq!(
        check_switch(&bound, &profile, None, &disabled, &cancel),
        Err(SwitchRefusal::Content(Problem::TransferPortEmpty))
    );
    assert_eq!(
        check_switch(&bound, &profile, None, &switch_settings(None), &cancel),
        Ok(SwitchIdentity::Archive)
    );
    bound.transfers = Arc::new([
        Some(Transfer::Cartridge {
            path: scratch.0.join("missing.gb"),
            digest: [7; 32],
            clock: false,
        }),
        None,
        None,
        None,
    ]);
    assert!(player.open_recent(bound, profile.clone(), RecentStart::Beginning));
    let view = wait_for(&mut player, &|view| view.pending == Pending::Choosing);
    assert!(player.request(Action::Select {
        request: view.revision.request,
        index: 1
    }));
    refused(&mut player);
    game.digest = Some(played);
    assert_eq!(
        check_switch(&game, &profile, None, &switch_settings(None), &cancel),
        Err(SwitchRefusal::Changed)
    );
    game.digest = None;
    // Old entries for a patched multi-member archive can name the
    // resulting image but not its member. Withdraw Continue, yet keep
    // the deliberate ordinary chooser available on a new Beginning.
    game.patched = Some(played);
    assert_eq!(
        check_switch(
            &game,
            &profile,
            Some(played),
            &switch_settings(None),
            &cancel
        ),
        Err(SwitchRefusal::LeftOff)
    );
    assert_eq!(
        check_switch(&game, &profile, None, &switch_settings(None), &cancel),
        Ok(SwitchIdentity::Archive)
    );
    assert!(player.open_switch(
        path.clone(),
        None,
        profile.clone(),
        SwitchIdentity::Archive,
        None
    ));
    let view = wait_for(&mut player, &|view| view.pending == Pending::Choosing);
    assert_eq!(view.archive_labels.len(), 2);
    assert!(player.cancel_open());
    wait_for(&mut player, &|view| {
        view.phase == Phase::Home && view.pending == Pending::None
    });
    assert!(!profile.exists());
    fs::write(&path, &a).unwrap();
    assert!(player.open_switch(path, None, profile.clone(), SwitchIdentity::Archive, None));
    refused(&mut player);
    player.finish().unwrap();
}

#[test]
fn a_restart_keeps_the_whole_save_before_an_interrupted_one() {
    let scratch = Scratch::new("restart-history");
    let mut active = waiting_game(&scratch.0);
    let capacity = active.session.save().unwrap().len();
    let image = |byte: u8| vec![byte; capacity].into_boxed_slice();
    let save = |active: &mut Active, byte, requests| {
        active.session.reset_with_save(image(byte)).unwrap();
        for _ in 0..=requests {
            assert!(active.sync_save());
        }
    };
    save(&mut active, 1, 600);
    save(&mut active, 2, 0);
    active.restart(&Exchange::default());
    assert_eq!(active.session.save(), Some(&*image(2)));
    // The part stands like a whole save, and the game then saves again.
    for _ in 0..600 {
        assert!(active.sync_save());
    }
    for byte in 3..=5 {
        save(&mut active, byte, 0);
    }
    let history = fs::read_dir(scratch.0.join("saves"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| path.extension().is_some_and(|ext| ext == "previous"))
        .unwrap();
    let copy = history.join(pinch64_host::previous_save_name(&image(1)));
    assert_eq!(fs::read(copy).unwrap(), &*image(1));
}

fn play_a_minute(active: &mut Active) {
    for _ in 0..61 * 60 {
        let field = active.session.run_field_with_ports([None; gamepad::PORTS]);
        assert_eq!(field, CartridgeField::Field);
    }
}

#[test]
fn a_game_goes_on_from_where_it_ended() {
    let scratch = Scratch::new("left-off");
    let digest = |active: &Active| active.session.machine().state_digest();
    let mut active = waiting_game(&scratch.0);
    assert!(active.continues_from().is_none());
    play_a_minute(&mut active);
    assert!(active.prepare_return(false));
    active.keep_left_off();
    let ended = digest(&active);
    drop(active);
    assert!(
        kept_state(&scratch.0)
            .to_str()
            .unwrap()
            .ends_with("-end.state")
    );

    let mut active = waiting_game(&scratch.0);
    assert!(active.state_files.found.iter().all(Option::is_none));
    assert!(active.continues_from().is_some());
    step(&mut active);
    let opened = digest(&active);
    // A moment's look at the game leaves the point for the next time.
    active.keep_left_off();
    assert_eq!(active.continue_game(), StateResult::Loaded);
    assert_eq!(digest(&active), ended);
    assert!(active.continues_from().is_none());
    assert_eq!(active.continue_game(), StateResult::LoadFailed);
    assert_eq!(active.undo_load(), StateResult::Undone);
    assert_eq!(digest(&active), opened);
    drop(active);
    let mut active = waiting_game(&scratch.0);
    assert_eq!(active.continue_game(), StateResult::Loaded);
    assert_eq!(digest(&active), ended);

    // From there on, each end is a new point.
    step(&mut active);
    active.keep_left_off();
    let ended = digest(&active);
    drop(active);
    let mut active = waiting_game(&scratch.0);
    assert_eq!(active.continue_game(), StateResult::Loaded);
    assert_eq!(digest(&active), ended);
}

#[test]
fn a_game_keeps_a_picture_of_where_it_ended() {
    let [red, green] = [[255, 0, 0, 255], [0, 255, 0, 255]];
    let scratch = Scratch::new("left-off-picture");
    let color = |picture: Option<StatePicture>| {
        let picture = picture?;
        assert_eq!(picture.size(), (320, 240));
        Some(*picture.rgba().first_chunk::<4>().unwrap())
    };
    let mut active = waiting_game(&scratch.0);
    let game = active.session.cartridge_sha256();
    let kept = || color(crate::left_off_picture(&scratch.0, &game, false));
    assert_eq!(kept(), None);
    step(&mut active);
    active.see(shown(red));
    assert!(active.prepare_return(false));
    active.keep_end();
    assert_eq!(kept(), Some(red));
    drop(active);

    // The next game has it, for a state saved there before it runs on.
    let mut active = waiting_game(&scratch.0);
    step(&mut active);
    active.see(shown(green));
    assert_eq!(active.continue_game(), StateResult::Loaded);
    assert_eq!(active.capture_state(0), StateResult::Captured);
    active.state_files.finish();
    let slot = active.state_files.pictures().get(0).unwrap();
    assert_eq!(slot.rgba().first_chunk(), Some(&red));
    assert_eq!(active.undo_load(), StateResult::Undone);
    active.keep_end();
    assert_eq!(kept(), Some(green));

    // Not one of another point, and none if the window showed nothing.
    let name: String = game.iter().map(|byte| format!("{byte:02x}")).collect();
    let file = scratch.0.join(format!("states/{name}-end.state"));
    assert!(file.with_extension("png").is_file());
    let state = fs::read(&file).unwrap();
    step(&mut active);
    active.keep_end();
    assert_eq!(kept(), None);
    assert!(fs::read(&file).unwrap() != state && !file.with_extension("png").exists());
}

#[test]
fn a_game_with_newer_progress_starts_over() {
    let scratch = Scratch::new("left-off-progress");
    let mut active = waiting_game(&scratch.0);
    step(&mut active);
    active.keep_end();
    let save = |active: &mut Active, fill| {
        let save = vec![fill; FLASH_BYTES].into_boxed_slice();
        active.session.reset_with_save(save).unwrap();
    };
    save(&mut active, 0x31);
    assert!(active.sync_save());
    drop(active);

    let mut active = waiting_game(&scratch.0);
    assert!(active.continues_from().is_none());
    let before = active.session.machine().state_digest();
    assert_eq!(active.continue_game(), StateResult::ProtectProgress);
    assert_eq!(active.session.machine().state_digest(), before);

    // A damaged point is only not offered.
    let file = kept_state(&scratch.0);
    let mut bytes = fs::read(&file).unwrap();
    *bytes.last_mut().unwrap() ^= 1;
    drop(active);
    fs::write(&file, bytes).unwrap();
    let active = waiting_game(&scratch.0);
    assert!(active.left_off.is_none() && !active.save_blocked);
}

#[test]
fn home_goes_on_before_the_game_runs() {
    let scratch = Scratch::new("left-off-home");
    let mut active = waiting_game(&scratch.0);
    let game = active.session.cartridge_sha256();
    let offered = || crate::can_go_on(&scratch.0, &game, false);
    assert!(!offered());
    step(&mut active);
    assert!(active.sync_save());
    active.keep_end();
    let ended = active.session.machine().state_digest();
    drop(active);
    assert!(offered());
    assert!(!crate::can_go_on(&scratch.0, &[7; 32], false));
    assert!(!crate::can_go_on(&scratch.0, &game, true));

    let mut active = waiting_game(&scratch.0);
    let opened = active.session.machine().state_digest();
    // Another game took the place of the file that Home shows.
    assert_eq!(active.go_on([7; 32]), StateResult::OtherGame);
    assert_eq!(active.session.machine().state_digest(), opened);
    assert_eq!(active.go_on(game), StateResult::Loaded);
    assert_eq!(active.session.machine().state_digest(), ended);
    assert_eq!(active.undo_load(), StateResult::Undone);
    assert_eq!(active.session.machine().state_digest(), opened);
    drop(active);

    // A point without its picture is one all the same, and a damaged one is
    // found out when the game opens. Without a point there is none.
    let file = kept_state(&scratch.0);
    let good = fs::read(&file).unwrap();
    let mut damaged = good.clone();
    *damaged.last_mut().unwrap() ^= 1;
    for (bytes, offer) in [
        (Some(damaged), true),
        (Some(vec![0; 300]), false),
        (None, false),
    ] {
        match bytes {
            Some(bytes) => fs::write(&file, bytes).unwrap(),
            None => fs::remove_file(&file).unwrap(),
        }
        assert_eq!(offered(), offer);
        let mut active = waiting_game(&scratch.0);
        assert_eq!(active.go_on(game), StateResult::Unreadable);
        assert_eq!(active.session.machine().state_digest(), opened);
    }
    // Another version kept it, which laid its states out differently.
    let tag = b"pinch64/snapshot/v3\0";
    let layout = good.windows(tag.len()).position(|at| at == tag).unwrap() + tag.len() + 32;
    let mut other = good.clone();
    other[layout] ^= 1;
    let hashed = crate::states::DIGEST + 7;
    let digest = pinch64_host::sha256_hex(&other[hashed..]);
    other[7..hashed].copy_from_slice(digest.as_bytes());
    fs::write(&file, other).unwrap();
    assert!(!offered());
    let mut active = waiting_game(&scratch.0);
    assert_eq!(active.go_on(game), StateResult::OtherVersion);
    drop(active);

    // The game never opens again with a buffered EEPROM or a Game Boy
    // cartridge by itself.
    let tag = b"pinch64/cartridge-snapshot/v5\0";
    let hardware = good.windows(tag.len()).position(|at| at == tag).unwrap() + tag.len();
    let game_boy = hashed + 2 * gamepad::PORTS;
    for (at, bits) in [(hardware, 4), (game_boy, 1)] {
        let mut other = good.clone();
        assert_eq!(other[at] & bits, 0);
        other[at] |= bits;
        fs::write(&file, other).unwrap();
        assert!(!offered());
    }

    // The game was saved after Home looked.
    fs::write(&file, &good).unwrap();
    assert!(offered());
    let mut active = waiting_game(&scratch.0);
    let save = vec![0x31; FLASH_BYTES].into_boxed_slice();
    active.session.reset_with_save(save).unwrap();
    assert!(active.sync_save());
    drop(active);
    let mut active = waiting_game(&scratch.0);
    let opened = active.session.machine().state_digest();
    assert_eq!(active.go_on(game), StateResult::ProtectProgress);
    assert_eq!(active.session.machine().state_digest(), opened);
    assert_eq!(fs::read(&file).unwrap(), good, "the point stays");
}

#[test]
fn home_does_not_go_on_past_newer_progress() {
    let scratch = Scratch::new("left-off-newer");
    let mut code = guest::vi_ntsc(0x2000);
    code.extend([0x1000_ffff, 0]);
    let mut bytes = guest::rom(code);
    bytes[0x3f] = 0x50;
    let mut fitted = Fitted::default();
    fitted.paks[0] = PakChoice::Controller;
    let mut active = boot_with(&scratch.0, "card.z64", bytes, fitted);
    let game = active.session.cartridge_sha256();
    step(&mut active);
    active.keep_end();
    drop(active);
    let name: String = game.iter().map(|byte| format!("{byte:02x}")).collect();
    let ended = fs::metadata(kept_state(&scratch.0))
        .unwrap()
        .modified()
        .unwrap();
    let offered = || crate::can_go_on(&scratch.0, &game, false);
    assert!(offered());
    let write = |file: &str, time| {
        let file = scratch.0.join(file);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::File::create(file).unwrap().set_modified(time).unwrap();
    };
    let second = Duration::from_secs(1);
    // The other cards are none of its business.
    for (file, newer) in [
        ("paks/controller-1.mpk".to_owned(), true),
        ("paks/controller-3.mpk".to_owned(), false),
        (format!("saves/{name}.sav"), true),
    ] {
        write(&file, ended);
        assert!(offered(), "{file}");
        write(&file, ended + second);
        assert_eq!(offered(), !newer, "{file}");
        write(&file, ended - second);
        assert!(offered(), "{file}");
    }
}

#[test]
fn only_the_games_that_ended_last_keep_a_point() {
    let scratch = Scratch::new("left-off-games");
    let mut active = waiting_game(&scratch.0);
    let states = scratch.0.join("states");
    fs::create_dir(&states).unwrap();
    let hour = Duration::from_secs(3600);
    let old = |name: &str, age: u32| {
        let file = fs::File::create(states.join(name)).unwrap();
        file.set_modified(SystemTime::now() - hour * age).unwrap();
    };
    for age in 1..=9 {
        old(&format!("{age}-end.state"), age);
        old(&format!("{age}-end.png"), age);
        // Slots last until the player deletes them.
        old(&format!("{age}.state"), 100 + age);
    }
    active.keep_end();
    let left = |name: String| states.join(name).exists();
    // The player may open the oldest one next.
    assert!((1..=9).all(|age| left(format!("{age}-end.state"))));
    // Each game that opens forgets the oldest, but never its own.
    let own = active.state_files.end_mark().with_extension("state");
    let file = fs::File::options().write(true).open(own).unwrap();
    file.set_modified(SystemTime::now() - hour * 50).unwrap();
    drop(active);
    let active = waiting_game(&scratch.0);
    for age in 1..=9 {
        assert_eq!(left(format!("{age}-end.state")), age <= 8, "{age}");
        assert_eq!(left(format!("{age}-end.png")), age <= 8, "{age}");
        assert!(left(format!("{age}.state")));
    }
    assert!(
        active
            .state_files
            .left_off(
                &active.session,
                Mounted::new(&active.session, &active.progress)
            )
            .is_ok()
    );
}

#[test]
fn an_end_that_cannot_be_kept_is_reported() {
    let scratch = Scratch::new("left-off-lost");
    let lost = |active: Active| {
        let failed = Active::end(Some(active));
        failed.iter().any(|slot| slot.load(Ordering::Relaxed) != 0)
    };
    // A file where the folder belongs.
    fs::write(scratch.0.join("states"), b"").unwrap();
    // Nobody expects a point after a moment's look.
    let mut active = waiting_game(&scratch.0);
    step(&mut active);
    active.keep_left_off();
    assert!(!lost(active));
    let mut active = waiting_game(&scratch.0);
    play_a_minute(&mut active);
    assert!(!active.keep_left_off());
    // The question before the end has said it already.
    assert!(!lost(active));

    fs::remove_file(scratch.0.join("states")).unwrap();
    let mut active = waiting_game(&scratch.0);
    play_a_minute(&mut active);
    active.keep_left_off();
    assert!(!lost(active));
}

#[test]
fn a_game_stays_open_until_its_end_is_written_or_given_up() {
    let scratch = Scratch::new("end-unkept");
    let states = scratch.0.join("states");
    let away = scratch.0.join("states-away");
    let mut active = waiting_game(&scratch.0);
    play_a_minute(&mut active);
    assert!(active.keep_left_off());
    drop(active);
    let idle = |view: &Observation| view.pending == Pending::None;
    // Paused after a minute of play, with a file where the folder belongs.
    let at_a_minute = || {
        let mut player = play(&scratch.0, waiting_game);
        for action in [Action::Pause, Action::Continue] {
            assert!(player.request(action));
            wait_for(&mut player, &idle);
        }
        fs::rename(&states, &away).unwrap();
        fs::write(&states, b"").unwrap();
        player
    };
    let mend = || {
        fs::remove_file(&states).unwrap();
        fs::rename(&away, &states).unwrap();
    };
    let refused = |player: &mut Player, times| {
        assert!(player.request(Action::End { lose_place: false }));
        let view = wait_for(player, &idle);
        assert_eq!((view.phase, view.unkept_ends), (Phase::Paused, times));
        assert_eq!((view.problem, view.state_unkept), (Problem::None, 0));
        assert!(!view.save_blocked);
        view.guest_ticks
    };
    let ended = |mut player: Player, action| {
        assert!(player.request(action));
        let home = wait_for(&mut player, &|view| view.phase == Phase::Home);
        assert_eq!(home.unkept_ends, 0);
        player.finish().unwrap();
        home.state_unkept
    };
    let kept = || fs::read(kept_state(&scratch.0)).unwrap();
    let first = kept();

    let mut player = at_a_minute();
    let ticks = refused(&mut player, 1);
    assert_eq!(refused(&mut player, 2), ticks);
    // The game plays on. An end in play, as the window closes, pauses it.
    assert!(player.request(Action::Resume));
    wait_for(&mut player, &|view| view.guest_ticks > ticks);
    assert!(
        !player.request(Action::End { lose_place: true }),
        "nobody was asked"
    );
    assert!(refused(&mut player, 3) > ticks);
    // The next end is kept.
    mend();
    assert_eq!(ended(player, Action::End { lose_place: false }), 0);
    let second = kept();
    assert!(second != first);

    // Giving it up ends the game without a report, and the earlier one stays.
    let mut player = at_a_minute();
    refused(&mut player, 1);
    assert_eq!(ended(player, Action::End { lose_place: true }), 0);
    mend();
    assert!(kept() == second);

    // Nobody was asked here, so Home says it.
    let end = Action::Return {
        discard_programming: false,
    };
    assert_ne!(ended(at_a_minute(), end), 0);
    // A game that leaves no point yet ends at once.
    let mut player = play(&scratch.0, waiting_game);
    assert!(player.request(Action::Pause));
    wait_for(&mut player, &idle);
    assert_eq!(ended(player, Action::End { lose_place: false }), 0);
}

#[test]
fn a_game_stays_open_when_its_end_cannot_be_captured() {
    let scratch = Scratch::new("end-capture-unavailable");
    let mut first = waiting_game(&scratch.0);
    let expected_save = vec![0x31; first.session.save().unwrap().len()];
    first
        .session
        .reset_with_save(expected_save.clone().into_boxed_slice())
        .unwrap();
    assert!(first.sync_save());
    play_a_minute(&mut first);
    assert!(first.prepare_return(false));
    assert!(first.keep_left_off());
    let mark = first.state_files.end_mark();
    let state = mark.with_extension("state");
    let save = fs::read_dir(scratch.0.join("saves"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| path.extension().is_some_and(|ext| ext == "sav"))
        .unwrap();
    drop(first);
    let kept = || fs::read(&state).unwrap();
    let ordinary_saved = || assert_eq!(fs::read(&save).unwrap(), expected_save);
    let first = kept();
    let refuse_capture = Arc::new(AtomicBool::new(true));
    let open = || {
        refuse_capture.store(true, Ordering::Relaxed);
        let profile = scratch.0.clone();
        let refuse_capture = refuse_capture.clone();
        let (begun, ready) = mpsc::channel();
        let player = Player::spawn(move |exchange, requests| {
            let mut active = waiting_game(&profile);
            assert_eq!(active.resume(), StateResult::Loaded);
            assert!(active.session.machine().observe_cpu().time.ticks() >= KEEPS_END_TICKS);
            assert!(active.session.halted().is_none());
            assert!(!active.session.machine().cartridge_save_busy());
            assert!(active.point().is_some());
            // Inject an unavailable capture at the same boundary as a refused host snapshot.
            active.refuse_capture = Some(refuse_capture);
            assert!(active.point().is_none());
            let active = {
                let mut output = exchange.output.lock().unwrap();
                let active = opened(active).publish(&mut output);
                output.retire_frame(&active.session);
                output.inspect_progress(&active.session, None);
                output.phase = Phase::Paused;
                active
            };
            begun.send(()).unwrap();
            run(exchange, requests, &|| {}, Some(active))
        })
        .unwrap();
        ready.recv_timeout(ADVANCE_TIMEOUT).unwrap();
        assert!(mark.exists());
        player
    };
    let idle = |view: &Observation| view.pending == Pending::None;
    let refused = |player: &mut Player, times| {
        assert!(player.request(Action::End { lose_place: false }));
        let view = wait_for(player, &idle);
        assert_eq!((view.phase, view.unkept_ends), (Phase::Paused, times));
        assert_eq!((view.problem, view.state_unkept), (Problem::None, 0));
        assert!(!view.save_blocked);
        ordinary_saved();
        view.guest_ticks
    };
    let end = |mut player: Player, action| {
        assert!(player.request(action));
        let home = wait_for(&mut player, &|view| view.phase == Phase::Home);
        assert_eq!(home.unkept_ends, 0);
        player.finish().unwrap();
        assert!(!mark.exists());
        ordinary_saved();
        home.state_unkept
    };
    let mut player = open();
    assert!(player.request(Action::CaptureState));
    let view = wait_for(&mut player, &idle);
    assert_eq!(view.state_result, StateResult::CaptureUnavailable);
    assert!(!view.has_state);
    let ticks = refused(&mut player, 1);
    assert!(mark.exists());
    assert_eq!(refused(&mut player, 2), ticks);
    assert!(mark.exists());
    assert_eq!(kept(), first);
    assert!(player.request(Action::Resume));
    wait_for(&mut player, &|view| view.guest_ticks > ticks);
    assert!(!player.request(Action::End { lose_place: true }));
    assert!(refused(&mut player, 3) > ticks);
    assert_eq!(kept(), first);
    refuse_capture.store(false, Ordering::Relaxed);
    assert_eq!(end(player, Action::End { lose_place: false }), 0);
    let second = kept();
    assert_ne!(first, second);
    let mut player = open();
    refused(&mut player, 1);
    assert!(mark.exists());
    assert_eq!(end(player, Action::End { lose_place: true }), 0);
    assert_eq!(kept(), second);
    assert_ne!(
        end(
            open(),
            Action::Return {
                discard_programming: false,
            },
        ),
        0
    );
    assert_eq!(kept(), second);
    let player = open();
    player.finish().unwrap();
    assert!(!mark.exists());
    ordinary_saved();
    assert_eq!(kept(), second);
    assert_eq!(kept_state(&scratch.0), state);
}

#[test]
fn the_pause_menu_offers_where_the_game_ended() {
    let scratch = Scratch::new("left-off-menu");
    let mut first = waiting_game(&scratch.0);
    let game = first.session.cartridge_sha256();
    play_a_minute(&mut first);
    first.keep_left_off();
    drop(first);
    let idle = |view: &Observation| view.pending == Pending::None;
    let mut player = play(&scratch.0, waiting_game);
    let view = wait_for(&mut player, &|view| view.phase == Phase::Playing);
    assert!(view.left_off.is_some());
    assert!(!player.request(Action::Continue), "only while paused");
    assert!(player.request(Action::Pause));
    let paused = wait_for(&mut player, &idle);
    assert!(paused.left_off.is_some());
    assert!(player.request(Action::Continue));
    let view = wait_for(&mut player, &idle);
    assert_eq!(view.state_result, StateResult::Loaded);
    assert_eq!(
        (view.left_off.clone(), view.undo_load),
        (None, UndoLoad::Undo)
    );
    assert!(view.guest_ticks > paused.guest_ticks);
    assert!(!player.request(Action::Continue));
    // Ending keeps the new point and its picture before Home shows.
    let file = kept_state(&scratch.0);
    fs::remove_file(&file).unwrap();
    let red = [255, 0, 0, 255];
    let end = Action::Return {
        discard_programming: false,
    };
    assert!(player.request_with(end, StatePicture::new(1, 1, red.to_vec())));
    wait_for(&mut player, &|view| view.phase == Phase::Home);
    assert!(file.exists());
    let picture = crate::left_off_picture(&scratch.0, &game, false).unwrap();
    assert_eq!(picture.rgba().first_chunk(), Some(&red));
    player.finish().unwrap();

    // So does a player that stops with the game open.
    let mut player = play(&scratch.0, waiting_game);
    assert!(player.request(Action::Pause));
    wait_for(&mut player, &idle);
    assert!(player.request(Action::Continue));
    wait_for(&mut player, &idle);
    fs::remove_file(&file).unwrap();
    player.finish().unwrap();
    assert!(file.exists());
}

fn opened(active: Active) -> Opened {
    Opened {
        active,
        game_ports: None,
        game_ports_problem: None,
        game_display: GameDisplay::default(),
        game_start: None,
        game_start_problem: None,
        wider_view: GameView::default(),
        engine: EngineChoice::DEFAULT,
        double_refused: false,
        game_buttons: GameButtons::default(),
        cheats: None,
    }
}

/// A player with `game` open and playing.
fn play(profile: &Path, game: fn(&Path) -> Active) -> Player {
    let profile = profile.to_owned();
    let (begun, ready) = mpsc::channel();
    let player = Player::spawn(move |exchange, requests| {
        let game = opened(game(&profile));
        let active = {
            let mut output = exchange.output.lock().unwrap();
            let active = game.publish(&mut output);
            output.phase = Phase::Playing;
            active
        };
        begun.send(()).unwrap();
        run(exchange, requests, &|| {}, Some(active))
    })
    .unwrap();
    ready.recv_timeout(ADVANCE_TIMEOUT).unwrap();
    player
}

#[test]
fn a_game_opened_from_home_waits_where_it_ended() {
    let scratch = Scratch::new("left-off-opened");
    let mut active = waiting_game(&scratch.0);
    let game = active.session.cartridge_sha256();
    let beginning = active.session.machine().observe_cpu().time.ticks();
    step(&mut active);
    active.keep_end();
    let ended = active.session.machine().observe_cpu().time.ticks();
    assert!(ended > beginning);
    drop(active);

    for (played, result, ticks) in [
        (game, StateResult::Loaded, ended),
        ([7; 32], StateResult::OtherGame, beginning),
    ] {
        let (began, at) = mpsc::channel();
        // Without a graphics card, stand in for the part of opening a game
        // that needs one.
        let mut player = Player::spawn(move |exchange, requests| {
            let Action::Open(request) = requests.recv().unwrap() else {
                panic!("expected open");
            };
            let mut game = opened(waiting_game(&request.profile));
            let went_on = game.go_on(&request.start);
            began
                .send(game.active.session.machine().observe_cpu().time.ticks())
                .unwrap();
            let active = {
                let mut output = exchange.output.lock().unwrap();
                let mut active = game.publish(&mut output);
                active.begin(&request.start, went_on, &mut output);
                active
            };
            run(exchange, requests, &|| {}, Some(active))
        })
        .unwrap();
        assert!(player.open_left_off("wait.z64".into(), None, scratch.0.clone(), played));
        assert_eq!(at.recv_timeout(ADVANCE_TIMEOUT).unwrap(), ticks);
        let view = wait_for(&mut player, &|view| view.phase != Phase::Home);
        assert_eq!((view.phase, view.state_result), (Phase::Paused, result));
        assert_eq!(
            view.engine.unwrap().last_restore.is_some(),
            result == StateResult::Loaded
        );
        assert_eq!(
            view.undo_load == UndoLoad::Undo,
            result == StateResult::Loaded
        );
        player.finish().unwrap();
    }
}

#[test]
fn a_game_goes_on_by_itself_unless_that_went_wrong_the_last_time() {
    let scratch = Scratch::new("resume");
    let profile = &scratch.0;
    let trying = |active: &Active| active.state_files.end_mark().exists();
    let open = |start: &Start| {
        let mut game = opened(waiting_game(profile));
        let went_on = game.go_on(start);
        let result = went_on.as_ref().map(|went_on| went_on.result);
        let mut output = Output::default();
        let mut active = game.publish(&mut output);
        active.begin(start, went_on, &mut output);
        (active, result, output)
    };
    let resume = Start::Resume(None);

    // It never ended, so it plays from its beginning.
    let (mut active, result, output) = open(&resume);
    assert_eq!((result, output.phase), (None, Phase::Playing));
    assert!(!trying(&active));
    let ticks = |active: &Active| active.session.machine().observe_cpu().time.ticks();
    let beginning = ticks(&active);
    step(&mut active);
    active.keep_end();
    let ended = ticks(&active);
    drop(active);

    // The mark is there until the game has gone on for a while.
    let (mut active, result, output) = open(&resume);
    assert_eq!(result, Some(StateResult::Loaded));
    assert_eq!((output.phase, ticks(&active)), (Phase::Paused, ended));
    active.settle(ended + SETTLED_TICKS - 1);
    assert!(trying(&active));
    active.settle(ended + SETTLED_TICKS);
    assert!(!trying(&active));
    drop(active);

    // The process stops soon after. The game then waits at its beginning,
    // each time, until the player's own Continue works.
    drop(open(&resume));
    for _ in 0..2 {
        let (mut active, result, output) = open(&resume);
        assert_eq!(result, Some(StateResult::WentWrong));
        assert_eq!((output.phase, ticks(&active)), (Phase::Paused, beginning));
        assert_eq!(output.state_result, StateResult::WentWrong);
        assert!(output.left_off.is_some(), "it can still go on");
        // Ending it from there says nothing about the point.
        active.keep_left_off();
        assert!(trying(&active));
    }
    let (mut active, ..) = open(&resume);
    assert_eq!(active.continue_game(), StateResult::Loaded);
    assert!(trying(&active));
    // Whoever ends the game could still use it.
    active.keep_left_off();
    assert!(!trying(&active));
    drop(active);

    // A new point has not gone wrong.
    drop(open(&resume));
    let (mut active, ..) = open(&resume);
    active.keep_end();
    assert!(!trying(&active));
    drop(active);
    let (mut active, result, _) = open(&resume);
    assert_eq!(result, Some(StateResult::Loaded));
    active.keep_left_off();
    drop(active);

    // A choice on Home is no attempt of its own.
    let digest = waiting_game(profile).session.cartridge_sha256();
    let (active, result, _) = open(&Start::LeftOff(digest));
    assert_eq!(result, Some(StateResult::Loaded));
    assert!(!trying(&active));
    drop(active);

    // A point that can't be used says why, and stays.
    let end = opened(waiting_game(profile))
        .active
        .state_files
        .end_mark()
        .with_extension("state");
    fs::write(&end, b"damaged").unwrap();
    let (active, result, output) = open(&resume);
    assert_eq!(result, Some(StateResult::Unreadable));
    assert_eq!((output.phase, ticks(&active)), (Phase::Paused, beginning));
    assert!(!trying(&active));
    assert_eq!(fs::read(&end).unwrap(), b"damaged");
}

#[test]
fn only_a_point_that_was_tried_can_go_wrong() {
    let scratch = Scratch::new("resume-tried");
    let resume = Start::Resume(None);
    let open = || {
        let mut game = opened(waiting_game(&scratch.0));
        let result = game.go_on(&resume).unwrap().result;
        (game, result)
    };
    let mut active = waiting_game(&scratch.0);
    step(&mut active);
    active.keep_end();
    let mark = active.state_files.end_mark();
    drop(active);

    // The player gave up before the game ran.
    let (mut game, result) = open();
    assert_eq!(result, StateResult::Loaded);
    assert!(mark.exists());
    game.cancel(&resume);
    drop(game);
    assert!(!mark.exists());

    // The player went elsewhere in the game, which may be hours earlier.
    let elsewhere: [fn(&mut Active); 2] = [
        |active| active.restart(&Exchange::default()),
        |active| assert_eq!(active.undo_load(), StateResult::Undone),
    ];
    for go in elsewhere {
        let (mut game, result) = open();
        assert_eq!(result, StateResult::Loaded);
        go(&mut game.active);
        assert!(!mark.exists());
    }

    // Giving up says nothing about an attempt before that.
    drop(open());
    let (mut game, result) = open();
    assert_eq!(result, StateResult::WentWrong);
    game.cancel(&resume);
    drop(game);
    assert!(mark.exists());

    // A point that is older than the save says so instead.
    let mut game = opened(waiting_game(&scratch.0));
    let capacity = game.active.session.save().unwrap().len();
    let save = vec![1; capacity].into_boxed_slice();
    game.active.session.reset_with_save(save).unwrap();
    let result = game.go_on(&resume).unwrap().result;
    assert_eq!(result, StateResult::ProtectProgress);
    drop(game);

    // So does one that can't be read, which can't be tried again either.
    let end = mark.with_extension("state");
    let point = fs::read(&end).unwrap();
    fs::write(&end, b"damaged").unwrap();
    let (game, result) = open();
    assert_eq!(result, StateResult::Unreadable);
    assert!(game.active.continues_from().is_none());
    assert!(mark.exists());
    drop(game);
    fs::write(&end, point).unwrap();
    fs::remove_file(&mark).unwrap();

    // Playing on is what shows that it worked.
    let mut player = play(&scratch.0, |profile| {
        let mut active = waiting_game(profile);
        assert_eq!(active.resume(), StateResult::Loaded);
        assert!(active.state_files.end_mark().exists());
        active.settles_at = Some(0);
        active
    });
    wait_for(&mut player, &|_| !mark.exists());
    player.finish().unwrap();
}

#[test]
fn console_edits_apply_only_on_reopen_and_keep_the_mounted_save_path() {
    let scratch = Scratch::new("console-edit");
    let profile = &scratch.0;
    let mut bytes = guest::rom(vec![0x1000_ffff, 0]);
    bytes[0x3b..0x40].fill(0);
    let mut image = CartridgeImage::from_bytes(bytes.clone()).unwrap();
    let digest = image.sha256();
    assert_eq!(image.save_board(), None);
    let choices = ConsoleChoices {
        save: crate::SaveChip::Eeprom4k,
        tv: crate::TvChoice::Pal,
    };
    let home = profile.clone();
    let rom = bytes.clone();
    let mut player = Player::spawn(move |exchange, requests| {
        let active = boot(&home, "prototype.z64", rom);
        run(exchange, requests, &|| {}, Some(active))
    })
    .unwrap();
    assert!(!player.set_console(choices));
    {
        let mut output = player.exchange.observation();
        output.phase = Phase::Paused;
        output.save_digest = digest;
        output.console_profile = Some(profile.clone());
        output.auto_pak_game = AutoPakGame::from(&image);
    }
    assert_eq!(player.observe(false).auto_paks[0], PakChoice::GameCard);
    assert!(player.set_console(choices));
    assert!(!player.set_console(Default::default()));
    let view = wait_for(&mut player, &|v| v.edit_result.is_some());
    assert_eq!(view.edit_result, Some(EditResult::Saved));
    assert_eq!(view.console, choices);
    assert_eq!(view.auto_paks[0], PakChoice::NoPak);
    assert_eq!(view.active_console, ConsoleChoices::default());
    let hex = digest.map(|byte| format!("{byte:02x}")).concat();
    assert_eq!(
        view.save_path(profile, crate::SaveMedium::Cartridge),
        profile.join(format!("saves/{hex}.sav"))
    );
    player.finish().unwrap();

    console::apply(profile, &mut image).unwrap();
    let plan = LaunchHardware::for_play(&image, None, false);
    assert_eq!(plan.hardware.console, choices);
    assert_eq!(plan.save_board.unwrap().source, crate::SaveSource::Manual);
    assert_eq!(image.bytes(), bytes);
    assert_eq!(image.sha256(), digest);
    assert!(AutoPakGame::from(&image).has_save);
    let session = CartridgeSession::boot_image_to_play(image, None, plan.hardware, None).unwrap();
    assert_eq!(session.save().unwrap().len(), 512);
    assert_eq!(
        session.machine().television(),
        pinch64_core::Television::Pal
    );
}

#[test]
fn console_mismatch_withdraws_continue_and_refuses_a_switch() {
    let scratch = Scratch::new("console-continue");
    let profile = &scratch.0;
    let mut active = waiting_game(profile);
    let digest = active.session.cartridge_sha256();
    let settings = switch_settings(Some(active.session.hardware().expansion_pak));
    step(&mut active);
    assert!(active.prepare_return(false));
    assert!(active.keep_end());
    drop(active);
    let game = Played::new(profile.join("wait.z64"), None);
    let auto = ConsoleChoices::default();
    assert!(crate::can_go_on(profile, &digest, false));
    assert!(
        check_switch(
            &game,
            profile,
            Some(digest),
            &settings,
            &AtomicBool::new(false)
        )
        .is_ok()
    );
    for next in [
        ConsoleChoices {
            tv: crate::TvChoice::Pal,
            ..auto
        },
        ConsoleChoices {
            save: crate::SaveChip::FlashRam,
            ..auto
        },
    ] {
        console::save(profile, digest, auto, next).unwrap();
        assert!(!crate::can_go_on(profile, &digest, false));
        assert_eq!(
            check_switch(
                &game,
                profile,
                Some(digest),
                &settings,
                &AtomicBool::new(false)
            ),
            Err(SwitchRefusal::LeftOff)
        );
        console::save(profile, digest, next, auto).unwrap();
        assert!(crate::can_go_on(profile, &digest, false));
    }
}

#[test]
fn a_game_starts_where_the_player_chose_for_it() {
    let scratch = Scratch::new("game-start");
    let profile = &scratch.0;
    let (posted, wake) = mpsc::channel();
    let mut player = Player::new(move || {
        let _ = posted.send(());
    })
    .unwrap();
    let digest = [7; 32];
    let play = |player: &mut Player| {
        let mut game = opened(flash_guest(profile, 0xff));
        (game.game_start, game.game_start_problem) = load_game_start(profile, digest);
        let own = game.game_start;
        let mut output = player.exchange.output.lock().unwrap();
        game.publish(&mut output);
        output.phase = Phase::Paused;
        output.save_digest = digest;
        own
    };
    let change = |player: &mut Player| {
        assert!(player.change_game_start(profile));
        wake.recv_timeout(Duration::from_secs(10)).unwrap();
        let view = player.observe(false);
        assert_eq!(view.edit_result, Some(EditResult::Saved));
        assert_eq!(view.game_start_problem, None);
        view.game_start.unwrap()
    };
    let off = LaunchSettings::default();
    let on = off.toggle_resume();
    let goes_on = |own, shared| match Start::Chosen(shared, None).resolved(own) {
        Start::Resume(None) => true,
        Start::Play => false,
        _ => panic!("another start"),
    };
    assert!(!player.change_game_start(profile), "no game");
    assert_eq!(player.observe(false).game_start, None);

    // Its own choice holds from the next start, whatever the shared one is.
    let own = play(&mut player);
    assert_eq!(own, Some(GameStart::LikeOthers));
    assert!(goes_on(own, on) && !goes_on(own, off));
    assert_eq!(change(&mut player), GameStart::LeftOff);
    let own = play(&mut player);
    assert!(goes_on(own, on) && goes_on(own, off));
    assert_eq!(change(&mut player), GameStart::Beginning);
    let own = play(&mut player);
    assert!(!goes_on(own, on) && !goes_on(own, off));
    assert_eq!(player.launch_settings(), off);

    // Both ways to start wait for the window if there is one to wait for.
    for (own, resumes) in [(GameStart::LeftOff, true), (GameStart::Beginning, false)] {
        let (_ready, wait) = mpsc::channel();
        match Start::Chosen(on, Some(wait)).resolved(Some(own)) {
            Start::Resume(Some(_)) => assert!(resumes),
            Start::AwaitWindow(_) => assert!(!resumes),
            _ => panic!("another start"),
        }
    }

    // With an unusable file the game starts like the others until the player
    // sets it aside.
    let path = profile.join(format!("launch-{}.bin", "07".repeat(32)));
    for (bytes, problem, kept) in [
        (&b"damaged"[..], Unusable::Damaged, "unusable"),
        (b"P64LCG\xff and more", Unusable::Newer, "unusable-2"),
    ] {
        fs::write(&path, bytes).unwrap();
        let own = play(&mut player);
        assert!(own.is_none() && goes_on(own, on) && !goes_on(own, off));
        assert_eq!(player.observe(false).game_start_problem, Some(problem));
        assert_eq!(change(&mut player), GameStart::LikeOthers);
        assert_eq!(fs::read(path.with_extension(kept)).unwrap(), bytes);
        assert_eq!(change(&mut player), GameStart::LeftOff);
    }
    fs::remove_file(&path).unwrap();
    fs::create_dir(&path).unwrap();
    play(&mut player);
    assert_eq!(
        player.observe(false).game_start_problem,
        Some(Unusable::Unread)
    );
    assert!(!player.change_game_start(profile));
    player.finish().unwrap();
}

#[test]
fn a_wider_view_reaches_the_machine_with_the_next_field() {
    let scratch = Scratch::new("wider-play");
    let mut active = copied_game(&scratch.0);
    let exchange = Exchange::default();
    let both = WiderView {
        enabled: true,
        flat_shape: true,
    };
    for saved in [
        None,
        Some(WiderView::default().toggle()),
        Some(both),
        Some(both.toggle()),
        Some(both),
        Some(WiderView::default()),
        None,
    ] {
        let view = GameView {
            saved,
            problem: None,
        };
        exchange.output.lock().unwrap().wider_view = view;
        active.step(&exchange, &|| {}, false);
        let wider = active.session.machine().wider_view();
        assert_eq!(wider, saved.is_some_and(|v| v.enabled));
        assert_eq!(active.session.machine().flat_shape(), saved == Some(both));
    }
}

#[test]
fn states_and_continue_use_the_current_wider_view_choices() {
    let scratch = Scratch::new("wider-return");
    let mut active = waiting_game(&scratch.0);
    play_a_minute(&mut active);
    assert_eq!(active.capture_state(0), StateResult::Captured);
    assert!(active.prepare_return(false));
    active.keep_left_off();
    drop(active);

    let mut active = waiting_game(&scratch.0);
    let exchange = Exchange::default();
    let both = WiderView {
        enabled: true,
        flat_shape: true,
    };
    exchange.output.lock().unwrap().wider_view.saved = Some(both);
    assert_eq!(active.continue_game(), StateResult::Loaded);
    active.step(&exchange, &|| {}, false);
    assert!(active.session.machine().flat_shape());
    assert_eq!(active.load_state(0), StateResult::Loaded);
    active.step(&exchange, &|| {}, false);
    assert!(active.session.machine().flat_shape());

    assert_eq!(active.capture_state(1), StateResult::Captured);
    exchange.output.lock().unwrap().wider_view.saved = Some(both.toggle());
    active.step(&exchange, &|| {}, false);
    assert_eq!(active.load_state(1), StateResult::Loaded);
    active.step(&exchange, &|| {}, false);
    assert!(!active.session.machine().wider_view());
    assert!(!active.session.machine().flat_shape());
}

#[test]
fn a_game_keeps_its_own_wider_view() {
    let scratch = Scratch::new("wider-view");
    let profile = &scratch.0;
    let (posted, wake) = mpsc::channel();
    let mut player = Player::new(move || {
        let _ = posted.send(());
    })
    .unwrap();
    let digest = [7; 32];
    let play = |player: &mut Player| {
        let mut game = opened(flash_guest(profile, 0xff));
        game.wider_view = GameView::load(profile, digest);
        let mut output = player.exchange.output.lock().unwrap();
        game.publish(&mut output);
        output.phase = Phase::Paused;
        output.save_digest = digest;
        output.wider_view.wider()
    };
    let change = |player: &mut Player| {
        assert!(player.change_wider_view(profile));
        wake.recv_timeout(Duration::from_secs(10)).unwrap();
        let view = player.observe(false);
        assert_eq!(view.edit_result, Some(EditResult::Saved));
        assert_eq!(view.wider_view_problem, None);
        let live = player.exchange.output.lock().unwrap().wider_view.wider();
        assert_eq!(view.wider_view.map(|v| v.enabled), Some(live));
        live
    };
    assert!(!player.change_wider_view(profile), "no game");
    assert_eq!(player.observe(false).wider_view, None);

    assert!(!player.change_flat_shape(profile));
    assert!(!play(&mut player));
    assert!(!player.change_flat_shape(profile));
    assert!(change(&mut player));
    assert!(play(&mut player));
    assert!(!player.observe(false).wider_view.unwrap().flat_shape);
    let flat = |player: &mut Player| {
        assert!(player.change_flat_shape(profile));
        wake.recv_timeout(Duration::from_secs(10)).unwrap();
        assert_eq!(player.observe(false).edit_result, Some(EditResult::Saved));
    };
    flat(&mut player);
    assert!(!change(&mut player));
    assert!(!play(&mut player));
    assert!(!player.change_flat_shape(profile));
    assert!(change(&mut player));
    assert!(play(&mut player));
    assert!(player.observe(false).wider_view.unwrap().flat_shape);
    flat(&mut player);
    assert!(play(&mut player));
    assert!(!player.observe(false).wider_view.unwrap().flat_shape);
    assert!(!change(&mut player));
    assert!(!play(&mut player));

    // An unusable file leaves it off until the player sets the file aside.
    let path = profile.join(format!("wider-view-{}.bin", "07".repeat(32)));
    fs::write(&path, b"damaged").unwrap();
    assert!(!play(&mut player));
    let view = player.observe(false);
    assert_eq!(view.wider_view, None);
    assert_eq!(view.wider_view_problem, Some(Unusable::Damaged));
    assert!(!change(&mut player));
    assert_eq!(
        fs::read(path.with_extension("unusable")).unwrap(),
        b"damaged"
    );
    assert!(change(&mut player));

    // Nothing can change without knowing what the file says.
    fs::remove_file(&path).unwrap();
    fs::create_dir(&path).unwrap();
    assert!(!play(&mut player));
    let problem = player.observe(false).wider_view_problem;
    assert_eq!(problem, Some(Unusable::Unread));
    assert!(!player.change_wider_view(profile));
    player.finish().unwrap();
}

/// Counts in memory, so its state shows how far it ran, with code that it
/// first copies there as games do.
fn copied_game(profile: &Path) -> Active {
    let mut code = guest::vi_ntsc(0x2000);
    code.push(0x3c08_a030); // lui t0, 0xa030
    let counter = [
        0x3c08_8031, // lui t0, 0x8031
        0x8d09_0000, // loop: lw t1, 0(t0)
        0x2529_0001, // addiu t1, t1, 1
        0x1000_fffd, // b loop
        0xad09_0000, // sw t1, 0(t0)
    ];
    for (word, at) in counter.into_iter().zip((0..).step_by(4)) {
        code.extend(guest::store(at, word));
    }
    code.extend([
        0x3c08_8030, // lui t0, 0x8030
        0x0100_0008, // jr t0
        0,
    ]);
    boot(profile, "count.z64", guest::rom(code))
}

fn counting_player(profile: &Path, chosen: Engine, start: Start) -> Player {
    let profile = profile.to_owned();
    Player::spawn(move |exchange, requests| {
        let mut game = opened(copied_game(&profile));
        game.engine = EngineChoice::Forced(chosen);
        game.active.session.set_engine(chosen);
        let went_on = game.go_on(&start);
        let active = {
            let mut output = exchange.output.lock().unwrap();
            let mut active = game.publish(&mut output);
            active.begin(&start, went_on, &mut output);
            active
        };
        run(exchange, requests, &|| {}, Some(active))
    })
    .unwrap()
}

#[test]
fn the_reported_engine_is_the_one_that_runs() {
    let forced = EngineChoice::Forced;
    assert_eq!(EngineChoice::named("accurate"), forced(Engine::Exact));
    assert_eq!(EngineChoice::named("fast"), forced(Engine::Fast));
    assert_eq!(EngineChoice::named("faster"), EngineChoice::DEFAULT);

    for chosen in [Engine::Exact, Engine::Fast] {
        let scratch = Scratch::new(match chosen {
            Engine::Exact => "engine-exact",
            Engine::Fast => "engine-fast",
        });
        let mut player = counting_player(&scratch.0, chosen, Start::Play);
        let runs = |view: &Observation| view.engine.map(|engine| engine.running);
        let view = wait_for(&mut player, &|view| view.revision.field > 3);
        assert_eq!(view.engine.unwrap().chosen, forced(chosen));
        wait_for(&mut player, &|view| runs(view) == Some(chosen));

        // A restart begins on the exact engine and goes on as chosen.
        assert!(player.request(Action::Pause));
        wait_for(&mut player, &|view| {
            view.phase == Phase::Paused && view.pending == Pending::None
        });
        assert!(player.request(Action::Restart));
        let view = wait_for(&mut player, &|view| view.pending == Pending::None);
        assert_eq!(runs(&view), Some(Engine::Exact));
        assert_eq!(view.engine.unwrap().chosen, forced(chosen));
        assert!(player.request(Action::Resume));
        wait_for(&mut player, &|view| {
            view.phase == Phase::Playing && runs(view) == Some(chosen)
        });
        player.finish().unwrap();
    }
}

#[cfg(all(target_arch = "x86_64", any(target_os = "linux", windows)))]
#[test]
fn busy_game_code_is_compiled_while_it_plays() {
    let scratch = Scratch::new("compiled-play");
    let mut game = copied_game(&scratch.0);
    game.session.set_engine(Engine::Fast);
    // Another thread compiles, at its own pace.
    let compiled = (0..2000).any(|_| {
        step(&mut game);
        let stats = game.session.machine().cpu_compilation_stats();
        stats.is_some_and(|stats| stats.instructions > 0)
    });
    assert!(compiled);

    // The accurate engine doesn't, nor a session told not to.
    let mut compiles = |engine, interpret: bool| {
        game.session.set_engine(engine);
        if interpret {
            game.session.interpret_cpu();
        }
        step(&mut game);
        game.session.machine().cpu_compilation_stats().is_some()
    };
    assert!(!compiles(Engine::Exact, false));
    assert!(compiles(Engine::Fast, false));
    assert!(!compiles(Engine::Fast, true));
}

/// Both ways between the engines: the one that a game ran on, and the one that
/// it opens on next.
const MOVES: [[Engine; 2]; 2] = [[Engine::Fast, Engine::Exact], [Engine::Exact, Engine::Fast]];

#[test]
fn the_reported_restore_survives_the_handover_until_the_next_load_or_restart() {
    let act = |player: &mut Player, action| {
        assert!(player.request(action));
        wait_for(player, &|view| view.pending == Pending::None)
    };
    for [saved, chosen] in MOVES {
        let scratch = Scratch::new(&format!("reported-restore-{saved:?}"));
        let mut game = copied_game(&scratch.0);
        game.session.set_engine(saved);
        for _ in 0..3 {
            step(&mut game);
        }
        assert_eq!(game.session.engine(), saved);
        assert_eq!(game.capture_state(0), StateResult::Captured);
        assert!(game.keep_end());
        drop(game);

        let mut player = counting_player(&scratch.0, chosen, Start::Resume(None));
        let check = |view: &Observation, running, last_restore| {
            let engine = view.engine.unwrap();
            assert_eq!(engine.chosen, EngineChoice::Forced(chosen));
            assert_eq!(
                (engine.running, engine.last_restore),
                (running, last_restore)
            );
        };
        // Continue happens before the first publication. The slot is loaded
        // into the running session after it has switched engines.
        let mut loaded = wait_for(&mut player, &|view| view.phase == Phase::Paused);
        for from_slot in [false, true] {
            if from_slot {
                loaded = act(&mut player, Action::LoadState);
                assert_eq!(loaded.state_result, StateResult::Loaded);
                check(&loaded, saved, Some(saved));
                let undone = act(&mut player, Action::UndoLoad);
                assert_eq!(undone.state_result, StateResult::Undone);
                check(&undone, chosen, Some(chosen));
                loaded = act(&mut player, Action::UndoLoad); // Redo.
            }
            assert_eq!(loaded.state_result, StateResult::Loaded);
            check(&loaded, saved, Some(saved));
            assert!(player.request(Action::Resume));
            let later = wait_for(&mut player, &|view| {
                view.phase == Phase::Playing && view.revision.field > loaded.revision.field
            });
            assert_eq!(later.state_result, StateResult::Idle);
            check(&later, chosen, Some(saved));
            check(&act(&mut player, Action::Pause), chosen, Some(saved));
        }

        check(&act(&mut player, Action::Restart), Engine::Exact, None);
        // Even when Fast is requested, a save before execution is Exact.
        let captured = act(&mut player, Action::CaptureState);
        assert_eq!(captured.state_result, StateResult::Captured);
        check(&captured, Engine::Exact, None);
        check(
            &act(&mut player, Action::LoadState),
            Engine::Exact,
            Some(Engine::Exact),
        );
        player.finish().unwrap();
    }
}

#[test]
fn a_state_and_continue_go_on_with_the_other_engine() {
    for [made, next] in MOVES {
        let scratch = Scratch::new(&format!("state-{made:?}"));
        let mut active = copied_game(&scratch.0);
        active.session.set_engine(made);
        for _ in 0..3 {
            step(&mut active);
        }
        assert_eq!(active.session.engine(), made);
        assert!(active.capture_state(0) == StateResult::Captured);
        active.keep_end();
        let ended = active.session.machine().state_digest();
        drop(active);

        for goes_on in [|active: &mut Active| active.load_state(0), Active::resume] {
            let mut active = copied_game(&scratch.0);
            active.session.set_engine(next);
            assert_eq!(goes_on(&mut active), StateResult::Loaded);
            assert_eq!(active.session.machine().state_digest(), ended);
            assert_eq!(active.session.engine(), made);
            for _ in 0..3 {
                step(&mut active);
            }
            assert_eq!(active.session.engine(), next);
            // The memory it counts in goes on from there.
            assert_ne!(active.session.machine().state_digest(), ended);
        }
    }
}

#[test]
fn a_cartridge_save_and_an_unfinished_one_reach_the_other_engine() {
    for [made, next] in MOVES {
        let scratch = Scratch::new(&format!("save-{made:?}"));
        let mut expected = vec![0x31; FLASH_BYTES];
        expected[..SECTOR_BYTES].fill(0xff);

        // While the erase still runs.
        let mut active = flash_guest(&scratch.0, 0x31);
        active.session.set_engine(made);
        assert_eq!(step(&mut active), ERASE_BUSY);
        assert_eq!(active.session.engine(), made);
        active.session.set_engine(next);
        finish_erase(&mut active);
        assert_eq!(active.session.engine(), next);
        assert_eq!(active.session.save(), Some(expected.as_slice()));
        drop(active);

        // And from its file, in the next session.
        let rom = fs::read(scratch.0.join("erase.z64")).unwrap();
        let mut active = boot(&scratch.0, "erase.z64", rom);
        active.session.set_engine(made);
        assert_eq!(active.session.save(), Some(expected.as_slice()));
        finish_erase(&mut active);
        assert_eq!(active.session.engine(), made);
        assert_eq!(active.session.save(), Some(expected.as_slice()));
    }
}

/// Root writes in any folder, so this takes the folder away instead.
#[test]
fn a_game_does_not_go_on_by_itself_if_that_can_not_be_noted() {
    let scratch = Scratch::new("resume-unnoted");
    let mut active = waiting_game(&scratch.0);
    step(&mut active);
    active.keep_end();
    drop(active);
    let mut game = opened(waiting_game(&scratch.0));
    let beginning = game.active.session.machine().state_digest();
    let mark = game.active.state_files.end_mark();
    fs::remove_dir_all(mark.parent().unwrap()).unwrap();
    assert_eq!(game.active.resume(), StateResult::Unnoted);
    assert_eq!(game.active.session.machine().state_digest(), beginning);
    // The player can still ask for it.
    assert_eq!(game.active.continue_game(), StateResult::Loaded);
}

#[test]
fn a_game_that_stops_after_it_went_on_by_itself_does_not_do_so_again() {
    let scratch = Scratch::new("resume-stopped");
    let mut code = guest::vi_ntsc(0x2000);
    // A reserved instruction in its own handler never ends.
    code.extend([0x3c08_a000, 0x3409_0005, 0xad09_0180, 0x0000_0005]);
    let rom = guest::rom(code);
    let start = Start::Resume(None);
    let boot = || opened(boot(&scratch.0, "stop.z64", rom.clone()));
    boot().active.keep_end();
    let mut game = boot();
    assert_eq!(game.go_on(&start).unwrap().result, StateResult::Loaded);
    let mut active = game.active;
    active.session.run_field_with_ports([None; gamepad::PORTS]);
    assert!(active.session.halted().is_some());
    active.keep_left_off();
    drop(active);
    assert_eq!(boot().go_on(&start).unwrap().result, StateResult::WentWrong);
}

#[test]
fn a_stopped_game_or_an_unfinished_save_keeps_the_earlier_point() {
    let scratch = Scratch::new("left-off-busy");
    let mut active = flash_guest(&scratch.0, 0x31);
    active.keep_end();
    let file = kept_state(&scratch.0);
    let earlier = fs::read(&file).unwrap();
    step(&mut active);
    assert!(active.session.machine().cartridge_save_busy());
    assert!(active.point().is_some());
    active.keep_end();
    assert!(fs::read(&file).unwrap() == earlier);
    drop(active);

    let scratch = Scratch::new("left-off-stopped");
    let mut code = guest::vi_ntsc(0x2000);
    // A reserved instruction in its own handler never ends.
    code.extend([
        0x3c08_a000, // lui t0, RDRAM
        0x3409_0005, // ori t1, zero, a reserved word
        0xad09_0180, // sw t1, 0x180(t0), the exception handler
        0x0000_0005, // the reserved word
    ]);
    let mut active = boot(&scratch.0, "stop.z64", guest::rom(code));
    active.keep_end();
    let file = kept_state(&scratch.0);
    let earlier = fs::read(&file).unwrap();
    active.session.run_field_with_ports([None; gamepad::PORTS]);
    assert!(active.session.halted().is_some());
    active.keep_end();
    assert!(fs::read(&file).unwrap() == earlier);
}

#[test]
fn a_game_that_its_boot_code_refuses_says_so() {
    let scratch = Scratch::new("refused");
    let mut player = play(&scratch.0, |profile| {
        boot(profile, "changed.z64", guest::rom(guest::refusal()))
    });
    let view = wait_for(&mut player, &|view| view.picture == Picture::Refused);
    // It is not a crash, and the player can still end the game.
    assert_eq!((view.phase, view.problem), (Phase::Playing, Problem::None));
    // A restart tries again and ends the same way.
    assert!(player.request(Action::Pause));
    wait_for(&mut player, &|view| view.phase == Phase::Paused);
    assert!(player.request(Action::Restart));
    let restarted = wait_for(&mut player, &|view| view.pending == Pending::None);
    assert_eq!(restarted.picture, Picture::Starting);
    assert!(player.request(Action::Resume));
    wait_for(&mut player, &|view| view.picture == Picture::Refused);
}

#[test]
fn a_game_with_changed_boot_code_plays_and_restarts() {
    let scratch = Scratch::new("changed-boot");
    let mut player = play(&scratch.0, |profile| {
        let mut bytes = counting_game();
        // After the end of the IPL3's code.
        bytes[0xf80] ^= 1;
        boot(profile, "hack.z64", bytes)
    });
    let view = wait_for(&mut player, &|view| view.revision.field >= 2);
    assert!(view.changed_boot_code);
    assert_eq!((view.phase, view.problem), (Phase::Playing, Problem::None));
    assert!(player.request(Action::Pause));
    wait_for(&mut player, &|view| view.phase == Phase::Paused);
    assert!(player.request(Action::Restart));
    let restarted = wait_for(&mut player, &|view| view.pending == Pending::None);
    assert!(restarted.changed_boot_code);
    let start = restarted.revision.field;
    assert!(player.request(Action::Resume));
    wait_for(&mut player, &|view| view.revision.field >= start + 2);
}

/// [`counting_game`] with this V_SYNC and first half-line of the picture.
fn game_with_height<const SYNC: u16, const START: u16>(profile: &Path) -> Active {
    let mut bytes = counting_game();
    // vi_ntsc writes 0x20d to V_SYNC and 0x25 and 0x1ff to V_VIDEO.
    for (from, to) in [(0x020d, SYNC), (0x0025, START)] {
        let mut at = (0x1000..bytes.len()).step_by(2);
        let at = at.find(|&at| bytes[at..at + 2] == u16::to_be_bytes(from));
        let at = at.unwrap();
        bytes[at..at + 2].copy_from_slice(&to.to_be_bytes());
    }
    boot(profile, "game.z64", bytes)
}

#[test]
fn a_height_that_does_not_fit_the_register_makes_short_fields() {
    let scratch = Scratch::new("short-fields");
    let mut player = play(&scratch.0, game_with_height::<0x834, 0x25>);
    let short = wait_for(&mut player, &|view| {
        // A game can still be setting up.
        assert!(!view.short_fields || view.guest_ticks >= SHORT_FIELD_TICKS);
        view.short_fields
    });
    assert!(short.revision.field > 0);
    // A loaded state begins its own run, at the same guest time.
    assert!(player.request(Action::Pause));
    wait_for(&mut player, &|view| view.phase == Phase::Paused);
    assert!(player.request(Action::CaptureState));
    wait_for(&mut player, &|view| {
        view.state_result == StateResult::Captured && view.pending == Pending::None
    });
    assert!(player.request(Action::LoadState));
    let loaded = wait_for(&mut player, &|view| {
        view.state_result == StateResult::Loaded && view.pending == Pending::None
    });
    assert!(loaded.guest_ticks >= SHORT_FIELD_TICKS && !loaded.short_fields);
}

#[test]
fn only_fields_shorter_than_a_television_s_are_short() {
    for (name, game, short) in [
        (
            "ntsc",
            game_with_height::<525, 0x25> as fn(&Path) -> Active,
            false,
        ),
        ("pal", game_with_height::<625, 0x5f>, false),
        // 0x834 with PAL's window, and twice NTSC's height. No field
        // reaches the start of these pictures.
        ("pal-unreached", game_with_height::<0x834, 0x5f>, true),
        ("ntsc-unreached", game_with_height::<1050, 0x25>, true),
    ] {
        let scratch = Scratch::new("field-length");
        let mut active = game(&scratch.0);
        let first = active.session.run_field(ControllerState::default());
        let expected = if short {
            CartridgeField::NoField
        } else {
            CartridgeField::Field
        };
        assert_eq!(first, expected, "{name}");
        assert_eq!(has_short_fields(&active.session), short, "{name}");
    }
}

#[test]
fn only_a_game_of_an_odd_size_may_be_cut_off() {
    fn sized<const SIZE: usize>(profile: &Path) -> Active {
        let mut bytes = counting_game();
        bytes.resize(SIZE, 0);
        boot(profile, "game.z64", bytes)
    }
    for (open, cut_off) in [
        (sized::<0x11_0000> as fn(&Path) -> Active, true),
        (sized::<0x20_0000>, false),
    ] {
        let scratch = Scratch::new("cut-off");
        let mut player = play(&scratch.0, open);
        let view = wait_for(&mut player, &|view| view.revision.field >= 2);
        assert_eq!(view.may_be_cut_off, cut_off);
        assert_eq!((view.phase, view.problem), (Phase::Playing, Problem::None));
    }
}

#[test]
fn a_point_that_cannot_load_is_not_offered() {
    // Closing during a save is refused, and the game stays open.
    let scratch = Scratch::new("left-off-refused");
    let mut active = flash_guest(&scratch.0, 0x31);
    active.keep_end();
    drop(active);
    let mut player = play(&scratch.0, |profile| {
        let bytes = fs::read(profile.join("erase.z64")).unwrap();
        boot(profile, "erase.z64", bytes)
    });
    assert!(player.observe(false).left_off.is_some());
    // The guest begins its save before the first field.
    wait_for(&mut player, &|view| view.revision.field >= 1);
    assert!(player.request(Action::Return {
        discard_programming: false
    }));
    let view = wait_for(&mut player, &|view| view.pending == Pending::None);
    assert_eq!(view.phase, Phase::Paused);
    assert!(view.save_programming && view.left_off.is_none());
    assert!(!player.request(Action::Continue));
    drop(player);

    // Nor while progress still has to be written.
    let scratch = Scratch::new("left-off-blocked");
    let mut active = waiting_game(&scratch.0);
    active.keep_end();
    drop(active);
    let mut active = waiting_game(&scratch.0);
    assert!(active.continues_from().is_some());
    active.save_blocked = true;
    assert!(active.continues_from().is_none());
}

/// Play `fields` fields, with rewind on.
fn play_on(active: &mut Active, exchange: &Exchange, fields: usize) {
    exchange.speed.lock().unwrap().rewind = true;
    for _ in 0..fields {
        active.end_rewind(&mut exchange.observation());
        active.step(exchange, &|| {}, true);
    }
}

fn hold_rewind(active: &mut Active, exchange: &Exchange) -> Rewinding {
    active.rewind.hurry();
    active.step_back(exchange, &|| {});
    exchange.observation().rewind.unwrap()
}

#[test]
fn rewind_goes_back_through_the_last_seconds_of_the_same_play() {
    let scratch = Scratch::new("rewind");
    let mut active = waiting_game(&scratch.0);
    let exchange = Exchange::default();
    exchange.observation().phase = Phase::Playing;
    let ticks = |active: &Active| active.session.machine().observe_cpu().time.ticks();
    // Play as it was one field after each point, to find it again.
    let mut played = std::collections::HashMap::new();
    for _ in 0..34 * 60 {
        let at_point = active.rewind.newest() == Some(ticks(&active));
        play_on(&mut active, &exchange, 1);
        if at_point {
            played.insert(ticks(&active), active.session.machine().state_digest());
        }
    }
    let ended = ticks(&active);
    let second = pinch64_host::GUEST_TICKS_PER_SECOND;

    let mut last = ended;
    let mut views = Vec::new();
    loop {
        let view = hold_rewind(&mut active, &exchange);
        if view.stopped.is_some() {
            assert_eq!(view.stopped, Some(RewindStop::Oldest));
            assert_eq!(ticks(&active), last);
            break;
        }
        // One field after a point of the play before.
        let now = ticks(&active);
        assert_eq!(
            played.get(&now),
            Some(&active.session.machine().state_digest())
        );
        assert!(last - now <= second + second / 10, "{last} to {now}");
        assert_eq!(exchange.observation().guest_ticks, now);
        last = now;
        views.push(view.seconds);
    }
    assert_eq!(views.len(), 30);
    assert!(views.is_sorted());
    assert!((28..=30).contains(views.last().unwrap()), "{views:?}");

    // Play goes on from there as it did before, and can go back again.
    play_on(&mut active, &exchange, 90);
    assert_eq!(exchange.observation().rewind, None);
    let view = hold_rewind(&mut active, &exchange);
    assert_eq!(view.stopped, None);
    assert!(ticks(&active) < last + second + second / 10);
    // Rewind that is switched off keeps nothing.
    exchange.speed.lock().unwrap().rewind = false;
    active.step(&exchange, &|| {}, true);
    let view = hold_rewind(&mut active, &exchange);
    assert_eq!(view.stopped, Some(RewindStop::Oldest));
}

#[test]
fn rewind_never_goes_back_past_saved_progress() {
    let scratch = Scratch::new("rewind-progress");
    // The guest erases a sector of its FlashRAM and then only waits, so it
    // is done after the first point.
    let mut code = guest::vi_ntsc(0x2000);
    code.push(0x3c08_a801); // lui t0, FlashRAM command register
    code.extend(guest::store(0, 0x4b00_0000)); // select sector 0
    code.extend(guest::store(0, 0x7800_0000)); // start erase
    code.extend([0x1000_ffff, 0]);
    let mut bytes = guest::rom(code);
    bytes[0x3f] = 0x50;
    let mut active = boot(&scratch.0, "erase.z64", bytes);
    let filled = vec![0x31; FLASH_BYTES].into_boxed_slice();
    active.session.reset_with_save(filled).unwrap();
    let exchange = Exchange::default();
    exchange.observation().phase = Phase::Playing;
    play_on(&mut active, &exchange, 1);
    let first = active.session.save().unwrap().to_vec();
    play_on(&mut active, &exchange, 220);
    let save = active.session.save().unwrap().to_vec();
    assert_ne!(first, save);
    let mut back = 0;
    let stopped = loop {
        match hold_rewind(&mut active, &exchange).stopped {
            None => back += 1,
            Some(stopped) => break stopped,
        }
    };
    assert_eq!((back, stopped), (3, RewindStop::Progress));
    assert_eq!(active.session.save(), Some(&save[..]));
    // It stays there while held, and later play has points of its own.
    let before = active.session.machine().state_digest();
    let view = hold_rewind(&mut active, &exchange);
    assert_eq!(view.stopped, Some(RewindStop::Progress));
    assert_eq!(active.session.machine().state_digest(), before);
    play_on(&mut active, &exchange, 90);
    assert_eq!(hold_rewind(&mut active, &exchange).stopped, None);
    // A load, an undo or a restart starts over.
    assert_eq!(active.capture_state(0), StateResult::Captured);
    let moves: [fn(&mut Active, &Exchange); 3] = [
        |active, _| assert_eq!(active.load_state(0), StateResult::Loaded),
        |active, _| assert_eq!(active.undo_load(), StateResult::Undone),
        |active, exchange| active.restart(exchange),
    ];
    for go in moves {
        play_on(&mut active, &exchange, 90);
        go(&mut active, &exchange);
        assert_eq!(active.rewind.newest(), None);
        play_on(&mut active, &exchange, 1);
        assert_eq!(
            hold_rewind(&mut active, &exchange).stopped,
            Some(RewindStop::Oldest)
        );
    }
}

#[test]
fn a_held_rewind_goes_back_until_release_or_pause() {
    let (_scratch, mut player) = advancing_player("rewind-hold", true);
    let ticks = pinch64_host::GUEST_TICKS_PER_SECOND;
    // Off, it only says so, and play goes on.
    player.set_rewind(true);
    let off = wait_for(&mut player, &|view| view.rewind.is_some());
    assert_eq!(off.rewind.unwrap().stopped, Some(RewindStop::Off));
    wait_for(&mut player, &|view| view.guest_ticks > off.guest_ticks);
    player.set_rewind(false);
    wait_for(&mut player, &|view| view.rewind.is_none());

    player.set_speed(SpeedSettings {
        rewind: true,
        ..SpeedSettings::default()
    });
    player.set_fast_forward(true);
    let from = off.guest_ticks + 5 * ticks;
    wait_for(&mut player, &|view| view.guest_ticks > from);
    // It takes precedence over fast-forward.
    player.set_rewind(true);
    let back = wait_for(&mut player, &|view| {
        view.rewind.is_some_and(|rewind| rewind.seconds >= 2)
    });
    assert_eq!(back.fast_forward, None);
    player.set_fast_forward(false);
    player.set_rewind(false);
    let released = wait_for(&mut player, &|view| {
        view.rewind.is_none() && view.pacing_health.requests > back.pacing_health.requests
    });
    assert_eq!(released.phase, Phase::Playing);
    wait_for(&mut player, &|view| view.guest_ticks > released.guest_ticks);

    // Frame advance and a pause end it even while the request is still on.
    player.set_rewind(true);
    wait_for(&mut player, &|view| view.rewind.is_some());
    assert_eq!(advance(&mut player, 0).rewind, None);
    assert!(player.request(Action::Pause));
    wait_for(&mut player, &|view| view.pending == Pending::None);
    assert!(player.request(Action::Resume));
    wait_for(&mut player, &|view| view.rewind.is_some());
    assert!(player.request(Action::Pause));
    let paused = wait_for(&mut player, &|view| view.pending == Pending::None);
    assert_eq!((paused.phase, paused.rewind), (Phase::Paused, None));
    player.finish().unwrap();
}

#[test]
fn continue_needs_the_same_remembered_cartridge_and_current_progress() {
    let scratch = Scratch::new("continue-transfer");
    let rom = scratch.0.join("cart.gb");
    let mut bytes = vec![0; 0x8000];
    bytes[0x147] = 3;
    bytes[0x149] = 2;
    fs::write(&rom, &bytes).unwrap();
    let save = scratch
        .0
        .join("gameboy")
        .join(format!("{}.sav", pinch64_host::sha256_hex(&bytes)));
    fs::create_dir_all(save.parent().unwrap()).unwrap();
    fs::write(&save, vec![17; 8192]).unwrap();
    let open = || {
        let mut fitted = Fitted::default();
        fitted.paks[0] = PakChoice::Transfer;
        fitted.game_boys[0] = Some(rom.clone());
        boot_with(&scratch.0, "count.z64", counting_game(), fitted)
    };
    let mut active = open();
    step(&mut active);
    let game = active.session.cartridge_sha256();
    let transfers = active.progress.transfers(&active.session);
    assert!(active.keep_end());
    drop(active);
    let offered =
        |ports: &Transfers| crate::can_resume_recent(&scratch.0, &game, false, Some(ports));
    assert!(offered(&transfers));
    assert!(!crate::can_go_on(&scratch.0, &game, false));
    let mut other = transfers.clone();
    let Some(Transfer::Cartridge { clock, .. }) = &mut Arc::make_mut(&mut other)[0] else {
        panic!()
    };
    *clock = true;
    assert!(!offered(&other));
    let Some(Transfer::Cartridge { digest, clock, .. }) = &mut Arc::make_mut(&mut other)[0] else {
        panic!()
    };
    *clock = false;
    digest[31] ^= 1;
    assert!(!offered(&other));
    let recent = Played {
        digest: Some(game),
        transfers: transfers.clone(),
        ..Played::new(scratch.0.join("count.z64"), None)
    };
    let check = || {
        check_switch(
            &recent,
            &scratch.0,
            Some(game),
            &switch_settings(Some(false)),
            &AtomicBool::new(false),
        )
    };
    assert!(check().is_ok(), "{:?}", check().err());
    let mut settings = switch_settings(None);
    settings.presence[0] = Presence::Empty;
    settings.session_ports = 1;
    assert_eq!(
        check_switch(
            &recent,
            &scratch.0,
            None,
            &settings,
            &AtomicBool::new(false)
        ),
        Err(SwitchRefusal::Content(Problem::TransferPortEmpty))
    );
    settings.session_paks = 1;
    assert!(
        check_switch(
            &recent,
            &scratch.0,
            None,
            &settings,
            &AtomicBool::new(false)
        )
        .is_ok()
    );
    fs::remove_file(&rom).unwrap();
    assert_eq!(
        check(),
        Err(SwitchRefusal::Content(Problem::MissingGameBoy))
    );
    fs::write(&rom, &bytes).unwrap();
    assert_eq!(open().go_on(game), StateResult::Loaded);
    fs::write(&save, vec![18; 8192]).unwrap();
    let later = std::time::SystemTime::now() + std::time::Duration::from_secs(10);
    fs::OpenOptions::new()
        .write(true)
        .open(&save)
        .unwrap()
        .set_modified(later)
        .unwrap();
    assert!(!offered(&transfers));
    assert_eq!(open().go_on(game), StateResult::ProtectProgress);
    assert_eq!(fs::read(save).unwrap(), vec![18; 8192]);
}

#[test]
fn a_recent_launch_refuses_replaced_files_before_progress() {
    let _desktop = desktop_io_test();
    let scratch = Scratch::new("transfer-identity");
    let profile = scratch.0.join("profile");
    let path = scratch.0.join("game.z64");
    let rom = scratch.0.join("cart.gb");
    let bytes = counting_game();
    fs::write(&path, &bytes).unwrap();
    let mut game = Played::new(path, None);
    game.transfers = Arc::new([
        Some(Transfer::Cartridge {
            path: rom.clone(),
            digest: [7; 32],
            clock: false,
        }),
        None,
        None,
        None,
    ]);
    let mut player = Player::new(|| {}).unwrap();
    let mut refused = |game: &Played, mode, problem| {
        assert!(player.open_recent(game.clone(), profile.clone(), mode));
        let view = wait_for(&mut player, &|view| {
            view.pending == Pending::None && view.problem != Problem::None
        });
        assert_eq!((view.phase, view.problem), (Phase::Home, problem));
        assert!(!profile.exists());
    };
    game.digest = Some([9; 32]);
    refused(&game, RecentStart::Beginning, Problem::SwitchChanged);
    let digest = CartridgeImage::from_bytes(bytes).unwrap().sha256();
    game.digest = Some(digest);
    refused(
        &game,
        RecentStart::Chosen { startup: false },
        Problem::MissingGameBoy,
    );
    fs::write(&rom, vec![0; 0x8000]).unwrap();
    refused(
        &game,
        RecentStart::Continue(digest),
        Problem::ChangedGameBoy,
    );
    player.set_presence(0, Presence::Empty);
    assert!(player.open_recent(game, profile.clone(), RecentStart::Beginning));
    let view = wait_for(&mut player, &|view| view.pending == Pending::None);
    assert_eq!(view.problem, Problem::TransferPortEmpty);
    assert!(!profile.exists());
    player.finish().unwrap();
}

#[test]
fn paused_preview_keeps_the_recent_pak_above_saved_port_settings() {
    let mut player = Player::new(|| {}).unwrap();
    {
        let mut out = player.exchange.output.lock().unwrap();
        out.phase = Phase::Paused;
        let mut ports = GamePorts::default();
        ports.paks[1] = Some(1);
        out.game_ports = Some(ports);
        Arc::make_mut(&mut out.transfers)[1] = Some(Transfer::Empty);
    }
    let view = player.observe(false);
    let next = view.next_ports.unwrap()[1];
    assert_eq!(next.pak, PakChoice::Transfer);
    assert_eq!(next.card, None);
    assert_eq!(view.session_paks & 2, 2);
    assert_eq!(player.session_paks, 0);
    player.exchange.output.lock().unwrap().phase = Phase::Home;
    player.finish().unwrap();
}

#[test]
fn continue_requires_an_empty_transfer_pak_on_the_same_port() {
    let scratch = Scratch::new("continue-empty");
    let mut fitted = Fitted::default();
    fitted.paks[0] = PakChoice::Transfer;
    let mut active = boot_with(&scratch.0, "count.z64", counting_game(), fitted);
    step(&mut active);
    let game = active.session.cartridge_sha256();
    let mut ports = active.progress.transfers(&active.session);
    assert!(active.keep_end());
    drop(active);
    let offered =
        |ports: &Transfers| crate::can_resume_recent(&scratch.0, &game, false, Some(ports));
    assert!(offered(&ports));
    Arc::make_mut(&mut ports).swap(0, 1);
    assert!(!offered(&ports));
    assert!(!offered(&Default::default()));
}

fn write_auto_upgrade_profile(root: &Path, transfer: bool) {
    let mut game = waiting_game(root);
    if transfer {
        game.session
            .reset_with_accessory(Some(pinch64_host::Accessory::TransferPak(None)));
    }
    let mut recording = super::movie::Recording::capture(
        &game.session,
        &game.movies,
        pinch64_host::movie::Render::Off,
    )
    .unwrap();
    step(&mut game);
    recording.record(&game.session, [None; 4], None, &[], None);
    recording.finish().unwrap();
    assert_eq!(game.capture_state(0), StateResult::Captured);
    assert!(game.keep_end());
    game.state_files.finish();
}

#[test]
fn auto_upgrade_keeps_recorded_ports() {
    let scratch = Scratch::new("auto-upgrade");
    let root = std::env::var_os("PINCH64_UPGRADE_TEST")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            write_auto_upgrade_profile(&scratch.0, false);
            scratch.0.clone()
        });
    let bytes = fs::read(root.join("wait.z64")).unwrap();
    for auto in [
        Some((3, PakChoice::Voice)),
        Some((1, PakChoice::Mouse)),
        Some((0, PakChoice::Transfer)),
        None,
    ] {
        let mut paks = [PakChoice::NoPak; 4];
        if let Some((p, choice)) = auto {
            paks[p] = choice;
        }
        let mut game = boot_with(
            &root,
            "wait.z64",
            bytes.clone(),
            Fitted {
                paks,
                ..Default::default()
            },
        );
        assert_eq!(PakChoice::installed(&game.session), paks);
        if auto.is_some() {
            assert_eq!(game.load_state(0), StateResult::DifferentPaks);
        }
        super::movie::check_upgrade(&game.session, &game.movies, auto, [PakChoice::NoPak; 4]);
        let ports = LaunchPorts::resolve(
            [Presence::Auto; 4],
            0,
            [PakPreference::Auto; 4],
            0,
            Some(GamePorts {
                presence: [None; 4],
                paks: [None; 4],
            }),
            paks,
        );
        assert_eq!(ports.auto_device, auto);
        game.progress.auto_device = ports.auto_device;
        super::room::check_upgrade(bytes.clone());
        game.left_off = game
            .state_files
            .left_off(&game.session, Mounted::new(&game.session, &game.progress))
            .ok();
        assert_eq!(game.load_state(0), StateResult::Loaded);
        assert_eq!(PakChoice::installed(&game.session), [PakChoice::NoPak; 4]);
        assert_eq!(game.undo_load(), StateResult::Undone);
        assert_eq!(PakChoice::installed(&game.session), paks);
        assert_eq!(game.continue_game(), StateResult::Loaded);
        assert_eq!(PakChoice::installed(&game.session), [PakChoice::NoPak; 4]);
        game.restart(&Exchange::default());
        assert_eq!(PakChoice::installed(&game.session), ports.paks);
    }
}

#[test]
fn auto_upgrade_restores_an_empty_transfer_pak_only_for_recorded_play() {
    use PakChoice::{NoPak, Transfer};
    let root = Scratch::new("recorded-transfer");
    write_auto_upgrade_profile(&root.0, true);
    let recorded = [Transfer, NoPak, NoPak, NoPak];
    let resolve = |home| {
        LaunchPorts::resolve(
            [Presence::Auto; 4],
            0,
            [home; 4],
            0,
            Some(GamePorts::default()),
            recorded,
        )
    };
    let ports = resolve(PakPreference::Auto);
    assert_eq!(ports.paks, [NoPak; 4]);
    assert_eq!(ports.auto_device, Some((0, Transfer)));
    assert_eq!(resolve(PakPreference::Manual(NoPak)).auto_device, None);
    let mut game = waiting_game(&root.0);
    assert_eq!(game.load_state(0), StateResult::DifferentPaks);
    game.progress.auto_device = ports.auto_device;
    super::movie::check_upgrade(&game.session, &game.movies, ports.auto_device, recorded);
    game.left_off = game
        .state_files
        .left_off(&game.session, Mounted::new(&game.session, &game.progress))
        .ok();
    assert_eq!(game.load_state(0), StateResult::Loaded);
    assert_eq!(PakChoice::installed(&game.session), recorded);
    assert_eq!(game.undo_load(), StateResult::Undone);
    assert_eq!(PakChoice::installed(&game.session), ports.paks);
    assert_eq!(game.continue_game(), StateResult::Loaded);
    assert_eq!(PakChoice::installed(&game.session), recorded);
    game.restart(&Exchange::default());
    assert_eq!(PakChoice::installed(&game.session), ports.paks);
}
