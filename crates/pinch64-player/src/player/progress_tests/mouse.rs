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
        assert_eq!(hold_rewind(&mut active, &exchange).stopped, None);
        assert_eq!(active.session.machine().mouse_port(), Some(1));
        check(active.session.save().unwrap());
        assert!(matches!(
            super::super::movie::Recording::prepare(&active.session, &active.movies, false),
            Err(MovieStatus::Mouse)
        ));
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
    let refused = wait_for(&mut player, &|v| v.pending == Pending::None);
    assert_eq!(refused.movie, MovieStatus::Mouse);
    assert_eq!(refused.guest_ticks, opened.guest_ticks);
    player.mouse_motion(20, 2, false, true);
    player.mouse_motion(-3, 5, true, true);
    assert!(player.request(Action::Resume));
    wait_for(&mut player, &|v| v.revision.field >= 2);
    assert!(player.request(Action::Pause));
    wait_for(&mut player, &|v| v.phase == Phase::Paused);
    player.finish().unwrap();
    let name = format!("{}.sav", pinch64_host::sha256_hex(&bytes));
    check(&fs::read(scratch.0.join("saves").join(name)).unwrap());
}
