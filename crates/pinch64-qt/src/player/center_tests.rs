// SPDX-License-Identifier: GPL-3.0-or-later

use sdl3::gamepad::Axis;
use sdl3::joystick::{JoystickType, VirtualJoystickDescription};

use super::*;

pub(super) fn check_center(io: DesktopIo) -> DesktopIo {
    extern "C" fn no_wake(_: *mut std::ffi::c_void) {}

    let joysticks = io.sdl.joystick().unwrap();
    let attach = || {
        joysticks
            .attach_virtual_joystick(
                VirtualJoystickDescription::new()
                    .name("Pinch64 stick center test")
                    .joystick_type(JoystickType::Gamepad)
                    .with_buttons([Button::South])
                    .with_axes([Axis::LeftX, Axis::LeftY]),
            )
            .unwrap()
    };
    let first = attach();
    let second = attach();
    let first_stick = joysticks.open(first.id()).unwrap();
    let second_stick = joysticks.open(second.id()).unwrap();
    const DRIFT: i16 = 20 * 256;
    first_stick.set_virtual_axis(0, DRIFT).unwrap();
    second_stick.set_virtual_axis(1, DRIFT).unwrap();

    let mut player = Player::new(FrameReady {
        context: std::ptr::null_mut(),
        notify: no_wake,
    })
    .unwrap();
    player.sdl = Some(io);
    let presence = [Presence::Auto; gamepad::PORTS];
    player.exchange.output.lock().unwrap().active_presence = presence;
    let tuning = StickSettings::default()
        .with(1, 0, 95)
        .unwrap()
        .with(2, 0, 111)
        .unwrap();
    player.set_sticks(tuning);

    let set_phase = |player: &mut Player, phase| {
        player.exchange.output.lock().unwrap().phase = phase;
        player.set_keys(0, phase == Phase::Playing, true);
    };
    let poll = |player: &mut Player| {
        let mut revision = 0;
        player.poll(true, |view| revision = view.gamepad_revision);
        revision
    };
    let gameplay = |player: &mut Player| {
        set_phase(player, Phase::Playing);
        poll(player);
        let axes = player
            .exchange
            .input
            .lock()
            .unwrap()
            .gameplay(presence)
            .map(|pad| pad.map(|pad| [pad.x, pad.y]));
        set_phase(player, Phase::Paused);
        axes
    };
    let centers = |player: &Player| [0, 1, 2, 3].map(|port| player.has_stick_center(port));
    let neutral = Some([0, 0]);

    set_phase(&mut player, Phase::Paused);
    let revision = poll(&mut player);
    assert_eq!(centers(&player), [false; 4]);
    assert_eq!(
        gameplay(&mut player),
        [Some([6, 0]), Some([0, -18]), None, None]
    );
    assert!(player.center_stick(0, revision, false));
    assert_eq!(gameplay(&mut player), [neutral, Some([0, -18]), None, None]);
    assert!(player.center_stick(1, revision, false));
    assert_eq!(gameplay(&mut player), [neutral, neutral, None, None]);
    assert_eq!(poll(&mut player), revision);

    // Repeated captures sample the uncorrected axes. A held direction
    // cannot overwrite the previous center, even on the same connection.
    assert!(player.center_stick(0, revision, false));
    first_stick.set_virtual_axis(0, 25 * 256).unwrap();
    assert!(!player.center_stick(0, revision, false));
    first_stick.set_virtual_axis(0, DRIFT).unwrap();
    assert_eq!(gameplay(&mut player), [neutral, neutral, None, None]);
    assert!(!player.center_stick(4, revision, false));
    assert!(!player.center_stick(2, revision, false));
    set_phase(&mut player, Phase::Playing);
    assert!(!player.center_stick(0, revision, true));
    set_phase(&mut player, Phase::Paused);

    // Both centers follow their open devices through a move and a swap.
    assert!(player.swap_gamepads(0, 2, revision));
    assert_eq!(centers(&player), [false, true, true, false]);
    assert_eq!(gameplay(&mut player), [neutral, neutral, neutral, None]);
    let revision = poll(&mut player);
    assert!(player.swap_gamepads(1, 2, revision));
    assert_eq!(gameplay(&mut player), [neutral, neutral, neutral, None]);
    let revision = poll(&mut player);
    assert!(player.center_stick(1, revision, true));
    assert_eq!(centers(&player), [false, false, true, false]);
    assert_eq!(player.sticks(), tuning);
    assert_eq!(
        gameplay(&mut player),
        [neutral, Some([18, 0]), neutral, None]
    );
    assert_eq!(poll(&mut player), revision);
    assert!(player.center_stick(1, revision, false));

    // The detach is queued when the still-connected pad is selected. A stale
    // revision must fail even though that pad itself has not changed ports.
    drop(second_stick);
    drop(second);
    assert!(!player.center_stick(1, revision, true));
    player.poll(false, |view| {
        assert_ne!(view.gamepad_revision, revision);
        assert_eq!(view.missing_gamepads, 1 << 2);
    });
    assert_eq!(centers(&player), [false, true, false, false]);
    drop(first_stick);
    drop(first);
    player.poll(true, |view| assert_eq!(view.missing_gamepads, 0b0110));
    assert_eq!(centers(&player), [false; 4]);

    // The identical pads come back in reverse order with opposite drift.
    let second = attach();
    let first = attach();
    let second_stick = joysticks.open(second.id()).unwrap();
    let first_stick = joysticks.open(first.id()).unwrap();
    second_stick.set_virtual_axis(1, -DRIFT).unwrap();
    first_stick.set_virtual_axis(0, -DRIFT).unwrap();
    for (port, stick, remaining) in [(2, &second_stick, 0b0010), (1, &first_stick, 0)] {
        let revision = poll(&mut player);
        assert!(player.reconnect_gamepad(Some(port), revision));
        poll(&mut player);
        stick.set_virtual_button(0, true).unwrap();
        player.poll(true, |view| assert_eq!(view.missing_gamepads, remaining));
        stick.set_virtual_button(0, false).unwrap();
    }
    assert_eq!(centers(&player), [false; 4]);
    assert_eq!(
        gameplay(&mut player),
        [neutral, Some([-18, 0]), Some([0, 15]), None]
    );

    let revision = poll(&mut player);
    assert!(player.center_stick(1, revision, false));
    assert!(player.center_stick(2, revision, false));
    assert_eq!(centers(&player), [false, true, true, false]);
    set_phase(&mut player, Phase::Home);
    player.poll(true, |view| assert_eq!(view.missing_gamepads, 0));
    assert_eq!(centers(&player), [false; 4]);
    assert!((1..=2).all(|port| player.gamepad_name(port).is_some()));

    drop((first_stick, second_stick));
    drop((first, second));
    player.poll(true, |view| assert_eq!(view.missing_gamepads, 0));
    assert!((0..gamepad::PORTS).all(|port| player.gamepad_name(port).is_none()));
    // SDL returns zero for unavailable axes too. A button-only controller
    // has no center to capture even when the readings appear neutral.
    let buttons = joysticks
        .attach_virtual_joystick(
            VirtualJoystickDescription::new()
                .name("Button pad")
                .joystick_type(JoystickType::Gamepad)
                .with_buttons([Button::South]),
        )
        .unwrap();
    set_phase(&mut player, Phase::Paused);
    let revision = poll(&mut player);
    assert!(player.gamepad_name(0).is_some());
    assert!(!player.has_left_stick(0));
    assert!(!player.center_stick(0, revision, false));
    drop(buttons);
    set_phase(&mut player, Phase::Home);
    poll(&mut player);
    player.sdl.take().unwrap()
}
