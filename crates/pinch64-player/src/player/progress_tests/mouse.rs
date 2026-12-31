// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;

// Before enabling VI, ask port 2 for Info, READ twice, then Reset.
// Preserve all four replies in SRAM through PI DMA for the service test.
fn probe() -> Vec<u8> {
    let mut code = Vec::new();
    for (frame, reply) in [
        (0x800, 0x1000),
        (0x840, 0x1040),
        (0x840, 0x1080),
        (0x880, 0x10c0),
    ] {
        code.extend(guest::pif_exchange(frame, reply));
    }
    code.extend([
        0x3c08_a460,
        0x3c09_0800,
        0x340a_1000,
        0x340b_00ff,
        0xad0a_0000,
        0xad09_0004,
        0xad0b_0008, // 256 bytes to SRAM
    ]);
    code.extend(guest::vi_ntsc(0x2000));
    code.extend([0x1000_ffff, 0]);
    code.resize(0x400 / 4, 0);
    for (command, size) in [(0, 3), (1, 4), (0xff, 3)] {
        code.extend(guest::pif_frame(1, &[1, size, command], usize::from(size)));
    }
    guest::rom(code)
}

fn check(save: &[u8]) {
    assert_eq!(&save[4..7], &[2, 0, 2]);
    assert_eq!(&save[68..72], &[0xc0, 0, 17, 0xf9]);
    assert_eq!(&save[132..136], &[0xc0, 0, 0, 0]);
    assert_eq!(&save[196..199], &[2, 0, 2]);
}

#[test]
fn mouse_replies_and_state_round_trip_on_both_engines() {
    for engine in [Engine::Exact, Engine::Fast] {
        let scratch = Scratch::new("mouse");
        let mut fitted = Fitted::default();
        fitted.paks[1] = PakChoice::Mouse;
        let mut active = boot_with(&scratch.0, "mouse.z64", probe(), fitted);
        active.session.set_engine(engine);
        active.presence.fill(Presence::Connected);
        let exchange = Exchange::default();
        *exchange.mouse.lock().unwrap() = pinch64_host::MouseInput {
            x: 17,
            y: -7,
            buttons: 0xc000,
        };
        active.step(&exchange, &|| {}, false);
        check(active.session.save().unwrap());
        assert_eq!(exchange.mouse.lock().unwrap().x, 0);
        assert_eq!(active.capture_state(0), StateResult::Captured);
        active.restart(&exchange);
        assert_eq!(active.session.machine().mouse_port(), Some(1));
        assert_eq!(active.load_state(0), StateResult::Loaded);
        check(active.session.save().unwrap());
        assert_eq!(active.session.machine().mouse_port(), Some(1));
        let same = Mounted::new(&active.session, &active.progress);
        let plain = Mounted::for_launch([PakChoice::NoPak; 4], [None; 4], [false; 4]).unwrap();
        assert_eq!(plain.fits(same), Err(StateResult::DifferentPaks));
        assert_eq!(same.fits(plain), Err(StateResult::DifferentPaks));
        assert!(active.keep_end());
        active.restart(&exchange);
        assert_eq!(active.resume(), StateResult::Loaded);
        exchange.observation().phase = Phase::Playing;
        play_on(&mut active, &exchange, 25);
        exchange.mouse.lock().unwrap().buttons = 0x8000;
        assert_eq!(hold_rewind(&mut active, &exchange).stopped, None);
        assert_eq!(exchange.mouse.lock().unwrap().buttons, 0);
        assert_eq!(active.session.machine().mouse_port(), Some(1));
        check(active.session.save().unwrap());
    }
}

#[test]
fn movie_samples_each_request_even_when_speed_changes_or_motion_stops() {
    use pinch64_host::movie::{Movie, Render};
    for engine in [Engine::Exact, Engine::Fast] {
        let scratch = Scratch::new("mouse-movie");
        let mut fitted = Fitted::default();
        fitted.paks[1] = PakChoice::Mouse;
        let mut active = boot_with(&scratch.0, "mouse.z64", probe(), fitted);
        active.session.set_engine(engine);
        active.presence.fill(Presence::Connected);
        let exchange = Exchange::default();
        active.movie = Some(
            super::super::movie::Recording::capture(&active.session, &active.movies, Render::Off)
                .unwrap(),
        );
        let samples = [
            (17, -7, 0xc000),
            (0, 0, 0xc000),
            (-100, 100, 0x4000),
            (400, -400, 0x8000),
            (0, 0, 0),
        ];
        for (i, (x, y, buttons)) in samples.into_iter().enumerate() {
            exchange.fast_forward.store(i == 2, Ordering::Relaxed);
            exchange.slow_motion.store(i == 3, Ordering::Relaxed);
            *exchange.mouse.lock().unwrap() = pinch64_host::MouseInput { x, y, buttons };
            active.step(&exchange, &|| {}, true);
        }
        check(active.session.save().unwrap());
        active.stop_movie(&exchange);
        let text = fs::read_to_string(active.movies.join("1/input.movie")).unwrap();
        let movie = Movie::parse(&text).unwrap();
        assert_eq!(movie.devices().mouse, Some(2));
        let (script, _, _, _) = movie.into_parts();
        for (i, (x, y, buttons)) in [
            (17, -7, 0xc000),
            (0, 0, 0xc000),
            (-100, 100, 0x4000),
            (127, -128, 0x8000),
            (0, 0, 0),
        ]
        .into_iter()
        .enumerate()
        {
            assert_eq!(
                script.ports_at(i as u64)[1],
                Some(ControllerState { x, y, buttons })
            );
        }
    }
}

#[test]
#[ignore = "requires Vulkan, run with PINCH64_ENGINE=accurate and fast"]
fn mouse_from_player_to_guest_sram() {
    let _devices = desktop_io_test();
    let scratch = Scratch::new("mouse-service");
    let rom = scratch.0.join("mouse.z64");
    let bytes = probe();
    fs::write(&rom, &bytes).unwrap();
    let mut player = Player::new(|| {}).unwrap();
    player.set_presence(1, Presence::Connected);
    assert!(player.set_mouse(1));
    assert!(!player.set_mouse(2));
    assert!(player.open(rom, scratch.0.clone(), true, false));
    let opened = wait_for(&mut player, &|v| v.pending == Pending::None);
    assert_eq!(opened.phase, Phase::Paused, "{:?}", opened.problem);
    assert_eq!(opened.installed_paks[1], PakChoice::Mouse);
    assert!(player.request(Action::RecordMovie));
    let recording = wait_for(&mut player, &|v| v.pending == Pending::None);
    assert_eq!(recording.movie, MovieStatus::Recording);
    player.mouse_motion(20, 2, false, true);
    player.mouse_motion(-3, 5, true, true);
    assert!(player.request(Action::Resume));
    wait_for(&mut player, &|v| v.revision.field >= 2);
    let command = |player: &mut Player, action| {
        assert!(player.request(action));
        wait_for(player, &|v| v.pending == Pending::None)
    };
    command(&mut player, Action::Pause);
    assert_eq!(
        command(&mut player, Action::CaptureState).state_result,
        StateResult::Captured
    );
    // Motion already queued and motion still in the capture thread belong
    // to the next request. A second release cannot duplicate either.
    player.mouse_motion(-100, -100, true, true);
    player.release_mouse_with_motion(-1, -2);
    player.release_mouse();
    command(&mut player, Action::Resume);
    advance(&mut player, 0);
    advance(&mut player, 1);
    player.mouse_motion(500, 500, false, true);
    advance(&mut player, 2);
    player.release_mouse();
    for i in 3..24 {
        advance(&mut player, i);
    }
    command(&mut player, Action::Pause);
    // Loading ends the recording. Unlike a resume, it must discard
    // motion collected on the timeline we just left.
    player.release_mouse_with_motion(20, 0);
    assert_eq!(player.exchange.mouse.lock().unwrap().x, 20);
    let loaded = command(&mut player, Action::LoadState);
    assert_eq!(loaded.state_result, StateResult::Loaded);
    assert_eq!(loaded.movie, MovieStatus::Saved(1));
    assert_eq!(player.exchange.mouse.lock().unwrap().x, 0);
    command(&mut player, Action::Resume);
    advance(&mut player, 0);
    advance(&mut player, 1);
    command(&mut player, Action::Pause);
    let path = scratch.0.join("movies/1/input.movie");
    let text = fs::read_to_string(&path).unwrap();
    assert!(text.contains("0x0000 -101 102"), "{text}");
    assert!(text.contains("0x4000 127 -128"));
    fs::write(&path, text.replace("mouse 2", "mouse 3")).unwrap();
    assert_eq!(
        command(&mut player, Action::WatchMovie(1)).movie,
        MovieStatus::Mouse
    );
    fs::write(path, text).unwrap();
    assert_eq!(
        command(&mut player, Action::WatchMovie(1)).movie,
        MovieStatus::Watching
    );
    player.mouse_motion(44, 55, true, true);
    advance(&mut player, 0);
    advance(&mut player, 1);
    assert_eq!(player.exchange.mouse.lock().unwrap().x, 0);
    let moment = command(&mut player, Action::Pause).movie_position;
    assert!(command(&mut player, Action::Practice).practicing);
    player.mouse_motion(99, 4, true, false);
    assert_eq!(player.exchange.mouse.lock().unwrap().buttons, 0);
    player.mouse_motion(0, 0, false, false);
    player.mouse_motion(20, 4, true, false);
    assert_eq!(player.exchange.mouse.lock().unwrap().buttons, 0x8000);
    wait_for(&mut player, &|v| v.practicing && v.revision.field >= 10);
    assert_eq!(player.exchange.mouse.lock().unwrap().x, 0);
    assert_eq!(command(&mut player, Action::Pause).movie_position, moment);
    player.release_mouse_with_motion(8, 6);
    player.release_mouse();
    assert_eq!(player.exchange.mouse.lock().unwrap().x, 8);
    let resumed = command(&mut player, Action::Resume);
    player.mouse_motion(99, 0, true, false);
    wait_for(&mut player, &|v| v.guest_ticks > resumed.guest_ticks);
    assert_eq!(player.exchange.mouse.lock().unwrap().buttons, 0);
    player.mouse_motion(0, 0, false, false);
    command(&mut player, Action::Pause);
    assert_eq!(player.exchange.mouse.lock().unwrap().x, 0);
    player.release_mouse_with_motion(42, 0);
    assert_eq!(player.exchange.mouse.lock().unwrap().x, 42);
    command(&mut player, Action::ReturnToMovie);
    assert_eq!(player.exchange.mouse.lock().unwrap().x, 0);
    let done = wait_for(&mut player, &|v| v.movie != MovieStatus::Watching);
    assert_eq!(done.movie, MovieStatus::Complete);
    assert_eq!(player.exchange.mouse.lock().unwrap().buttons, 0);
    player.finish().unwrap();
    let name = format!("{}.sav", pinch64_host::sha256_hex(&bytes));
    check(&fs::read(scratch.0.join("saves").join(name)).unwrap());
}
