// SPDX-License-Identifier: GPL-3.0-or-later

use sdl3::gamepad::Axis;
use sdl3::joystick::{Joystick, JoystickType, VirtualJoystickDescription};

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
    let travel = |player: &Player| [0, 1, 2, 3].map(|port| player.has_stick_travel(port));
    let tilt = |stick: &Joystick, [x, y]: [i16; 2]| {
        stick.set_virtual_axis(0, x * 256).unwrap();
        stick.set_virtual_axis(1, -y * 256).unwrap();
    };
    let sweep = |player: &mut Player,
                 stick: &Joystick,
                 rest: [i16; 2],
                 [left, right, down, up]: [i16; 4]| {
        for axes in [
            [left, rest[1]],
            [right, rest[1]],
            [rest[0], down],
            [rest[0], up],
            rest,
        ] {
            tilt(stick, axes);
            poll(player);
        }
    };
    let rest = [20, 0];
    let ends = [-80, 64, -100, 80];
    let calibrate = |player: &mut Player, port, revision, stick: &Joystick, rest| {
        assert!(player.begin_stick_travel(port, revision));
        sweep(player, stick, rest, ends);
        assert_eq!(player.apply_stick_travel(port, revision), 0);
    };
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
    assert!(!player.begin_stick_travel(0, revision));
    set_phase(&mut player, Phase::Paused);

    // Raw +64 qualifies even though it is only 44 units from the center.
    calibrate(&mut player, 0, revision, &first_stick, rest);
    assert_eq!(travel(&player), [true, false, false, false]);
    assert!(player.begin_stick_travel(0, revision));
    tilt(&first_stick, [-110, 0]);
    poll(&mut player);
    tilt(&first_stick, [63, 0]);
    poll(&mut player);
    tilt(&first_stick, [20, 100]);
    player.poll(false, |_| {});
    tilt(&first_stick, rest);
    assert_eq!(player.apply_stick_travel(0, revision), 0b1110);
    tilt(&first_stick, [-80, 0]);
    assert_eq!(gameplay(&mut player)[0], Some([-85, 0]));

    assert!(player.begin_stick_travel(0, revision));
    sweep(&mut player, &first_stick, rest, [-110, 110, -115, 120]);
    player.cancel_stick_travel();
    assert_eq!(player.apply_stick_travel(0, revision), u8::MAX);
    for (raw, guest) in [
        ([-80, 0], [-85, 0]),
        ([64, 0], [85, 0]),
        ([20, -100], [0, -85]),
        ([20, 80], [0, 85]),
        // X clips at its endpoint before the response shapes the diagonal.
        ([100, 40], [76, 38]),
    ] {
        tilt(&first_stick, raw);
        assert_eq!(gameplay(&mut player), [Some(guest), neutral, None, None]);
    }
    tilt(&first_stick, rest);
    assert_eq!(poll(&mut player), revision);

    // Calibration follows the open devices through a move and a swap.
    assert!(player.swap_gamepads(0, 2, revision, false));
    assert_eq!(centers(&player), [false, true, true, false]);
    assert_eq!(gameplay(&mut player), [neutral, neutral, neutral, None]);
    assert_eq!(travel(&player), [false, false, true, false]);
    tilt(&first_stick, [-80, 0]);
    assert_eq!(gameplay(&mut player)[2], Some([-85, 0]));
    tilt(&first_stick, rest);
    let revision = poll(&mut player);
    assert!(player.swap_gamepads(1, 2, revision, false));
    assert_eq!(gameplay(&mut player), [neutral, neutral, neutral, None]);
    assert_eq!(travel(&player), [false, true, false, false]);
    tilt(&first_stick, [-80, 0]);
    assert_eq!(gameplay(&mut player)[1], Some([-85, 0]));
    tilt(&first_stick, rest);
    let revision = poll(&mut player);
    assert!(player.center_stick(1, revision, true));
    assert_eq!(centers(&player), [false, false, true, false]);
    assert!(player.has_stick_travel(1));
    // Removing the center maps raw +20 to ~40 over the measured 0..64 span.
    assert_eq!(gameplay(&mut player)[1], Some([36, 0]));
    assert!(player.center_stick(1, revision, false));
    assert!(player.clear_stick_travel(1, revision));
    assert!(player.has_stick_center(1));
    assert_eq!(travel(&player), [false; 4]);
    assert_eq!(gameplay(&mut player)[1], neutral);

    assert!(player.center_stick(1, revision, true));
    assert_eq!(player.sticks(), tuning);
    assert_eq!(
        gameplay(&mut player),
        [neutral, Some([18, 0]), neutral, None]
    );
    assert_eq!(poll(&mut player), revision);
    assert!(player.center_stick(1, revision, false));
    calibrate(&mut player, 1, revision, &first_stick, rest);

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
    assert_eq!(travel(&player), [false; 4]);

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
    assert_eq!(travel(&player), [false; 4]);
    assert_eq!(
        gameplay(&mut player),
        [neutral, Some([-18, 0]), Some([0, 15]), None]
    );
    tilt(&first_stick, [-80, 0]);
    assert_eq!(gameplay(&mut player)[1], Some([-72, 0]));
    tilt(&first_stick, [-20, 0]);

    let revision = poll(&mut player);
    assert!(player.center_stick(1, revision, false));
    assert!(player.center_stick(2, revision, false));
    assert_eq!(centers(&player), [false, true, true, false]);
    calibrate(&mut player, 1, revision, &first_stick, [-20, 0]);
    assert!(player.has_stick_travel(1));
    set_phase(&mut player, Phase::Home);
    player.poll(true, |view| assert_eq!(view.missing_gamepads, 0));
    assert_eq!(centers(&player), [false; 4]);
    assert_eq!(travel(&player), [false; 4]);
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
    assert!(!player.begin_stick_travel(0, revision));
    drop(buttons);
    set_phase(&mut player, Phase::Home);
    poll(&mut player);
    player.sdl.take().unwrap()
}
