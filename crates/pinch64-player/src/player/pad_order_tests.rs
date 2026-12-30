// SPDX-License-Identifier: GPL-3.0-or-later

use sdl3::joystick::{JoystickType, VirtualJoystickDescription};

use super::*;

/// A swap comes back at the next start and connection, but not in a game.
pub(super) fn check_pad_order(io: DesktopIo) -> DesktopIo {
    let profile = std::env::temp_dir().join(format!("pinch64-pad-order-{}", std::process::id()));
    assert!(!profile.exists());
    let joysticks = io.sdl.joystick().unwrap();
    const SOUTH: u32 = 0;
    const DOWN: u32 = 1;
    // Another name makes it another kind.
    let attach = |name| {
        joysticks
            .attach_virtual_joystick(
                VirtualJoystickDescription::new()
                    .name(name)
                    .joystick_type(JoystickType::Gamepad)
                    .with_buttons([Button::South, Button::DPadDown]),
            )
            .unwrap()
    };
    let names = |player: &Player| [0, 1, 2].map(|port| player.gamepad_name(port));
    let is = |name: &str| Some(name.to_owned());
    let connect = |io| {
        let (mut player, settings) = Player::connect(&profile, || {}).unwrap();
        player.sdl = Some(io);
        let order = player.pad_order.clone();
        player.set_pad_order(order);
        player.observe(true);
        (player, settings)
    };
    let swap = |player: &mut Player| {
        let revision = player.sdl.as_ref().unwrap().gamepad_revision;
        assert!(player.swap_gamepads(0, 1, revision, false));
        assert!(player.keep_pad_order(&profile));
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(result) = player.observe(true).edit_result {
                return result;
            }
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(1));
        }
    };

    let (mut player, _) = connect(io);
    let first = attach("Handheld");
    let second = attach("Connected");
    player.observe(true);
    assert_eq!(names(&player), [is("Handheld"), is("Connected"), None]);
    assert_eq!(swap(&mut player), EditResult::Saved);
    assert!(!player.keep_pad_order(&profile), "nothing new to save");
    drop((first, second));
    player.observe(true);

    // One alone is controller 1. The other one takes that place on Home.
    let first = attach("Handheld");
    player.observe(true);
    assert_eq!(names(&player), [is("Handheld"), None, None]);
    let second = attach("Connected");
    player.observe(true);
    assert_eq!(names(&player), [is("Connected"), is("Handheld"), None]);

    // Without the first one, the other one is controller 1 on Home.
    drop(second);
    player.observe(true);
    assert_eq!(names(&player), [is("Handheld"), None, None]);

    // A launch failure still accepts the bottom button on any gamepad,
    // even on the poll where the preferred pad returns.
    let pad = joysticks.open(first.id()).unwrap();
    pad.set_virtual_button(SOUTH, true).unwrap();
    let second = attach("Connected");
    let io = player.sdl.as_mut().unwrap();
    assert_eq!(
        io.pump(Some(ControllerMenu::Home), true, None, false).1,
        [MenuCommand::Activate]
    );
    pad.set_virtual_button(SOUTH, false).unwrap();
    assert_eq!(names(&player), [is("Connected"), is("Handheld"), None]);

    // A game keeps the missing controller, even while paused. On Home
    // the gamepad that's left can run the menu.
    let game = Some(ControllerMenu::Game);
    let menu = Some(ControllerMenu::Pause);
    drop(second);
    let io = player.sdl.as_mut().unwrap();
    let (ports, ..) = io.pump(game, false, None, true);
    assert_eq!(ports[0], Some(ControllerState::default()));
    io.pump(menu, true, None, true);
    assert_eq!(io.missing, 1);
    let paused = io.gamepad_revision;
    assert_eq!(names(&player), [None, is("Handheld"), None]);
    player.observe(true);
    assert_eq!(names(&player), [is("Handheld"), None, None]);
    assert!(!player.swap_gamepads(0, 1, paused, false));
    pad.set_virtual_button(DOWN, true).unwrap();
    let io = player.sdl.as_mut().unwrap();
    assert_eq!(
        io.pump(menu, true, None, false).1,
        [MenuCommand::ScrollDown]
    );

    // On an ordinary menu a press by the outgoing controller 1
    // doesn't activate anything for the incoming one.
    pad.set_virtual_button(DOWN, false).unwrap();
    pad.set_virtual_button(SOUTH, true).unwrap();
    let second = attach("Connected");
    assert!(io.pump(menu, true, None, false).1.is_empty());
    pad.set_virtual_button(SOUTH, false).unwrap();
    drop(pad);
    assert_eq!(names(&player), [is("Connected"), is("Handheld"), None]);

    // Opening the next game can release the seat before the next poll.
    drop(second);
    let io = player.sdl.as_mut().unwrap();
    io.pump(game, false, None, true);
    io.end_controller_session();
    io.pump(None, false, None, false);
    assert_eq!(names(&player), [is("Handheld"), None, None]);

    // Leaving controller 1 to the keyboard isn't a disconnect.
    let home = player.observe(true).gamepad_revision;
    assert!(player.swap_gamepads(0, 1, home, false));
    player.sdl.as_mut().unwrap().pump(game, false, None, true);
    let home = player.observe(true).gamepad_revision;
    assert_eq!(names(&player), [None, is("Handheld"), None]);
    assert!(player.swap_gamepads(1, 0, home, false));

    // Two of a kind stay where they are, although the kind has a place.
    let twin = attach("Handheld");
    player.observe(true);
    assert_eq!(names(&player), [is("Handheld"), is("Handheld"), None]);
    drop(first);
    player.observe(true);
    assert_eq!(names(&player), [None, is("Handheld"), None]);
    let first = attach("Handheld");
    drop(twin);
    player.observe(true);

    // A pad that joins during a game waits for Home to take its place.
    let io = player.sdl.as_mut().unwrap();
    let second = attach("Connected");
    io.pump(game, true, None, true);
    assert_eq!(names(&player), [is("Handheld"), is("Connected"), None]);

    // Holding Down on both pads doesn't pass a repeat from Pause to
    // Home or a menu press to the next game.
    let io = player.sdl.as_mut().unwrap();
    let pads = [first.id(), second.id()].map(|id| joysticks.open(id).unwrap());
    for pad in &pads {
        pad.set_virtual_button(DOWN, true).unwrap();
    }
    assert_eq!(io.pump(menu, true, None, true).1, [MenuCommand::ScrollDown]);
    io.menu_repeat.as_mut().unwrap().due = Instant::now();
    assert!(io.pump(menu, true, None, false).1.is_empty());
    assert!(io.menu_repeat.is_none());
    assert_eq!(
        io.pump(game, false, None, true).0[..2],
        [Some(ControllerState::default()); 2]
    );
    for pad in pads {
        pad.set_virtual_button(DOWN, false).unwrap();
    }
    assert_eq!(names(&player), [is("Connected"), is("Handheld"), None]);
    drop(player.sdl.take());
    player.finish().unwrap();

    // A game that opens at the start has them in order at once.
    let (mut player, settings) = Player::connect(&profile, || {}).unwrap();
    assert!(settings.pad_order);
    let mut io = DesktopIo::for_profile(&player.layouts, &player.pad_order).unwrap();
    io.pump(Some(ControllerMenu::Game), true, None, true);
    player.sdl = Some(io);
    assert_eq!(names(&player), [is("Connected"), is("Handheld"), None]);
    let io = player.sdl.take().unwrap();
    player.finish().unwrap();

    // Without a usable file a swap still counts until the end.
    let damaged = b"damaged".as_slice();
    std::fs::write(profile.join("gamepad-order.bin"), damaged).unwrap();
    let (mut player, settings) = connect(io);
    assert!(!settings.pad_order);
    assert_eq!(names(&player), [is("Connected"), is("Handheld"), None]);
    assert_eq!(swap(&mut player), EditResult::Failed);
    drop((first, second));
    player.observe(true);
    let second = attach("Connected");
    player.observe(true);
    let first = attach("Handheld");
    player.observe(true);
    assert_eq!(names(&player), [is("Handheld"), is("Connected"), None]);
    assert_eq!(
        std::fs::read(profile.join("gamepad-order.bin")).unwrap(),
        damaged
    );
    let mut io = player.sdl.take().unwrap();
    player.finish().unwrap();
    std::fs::remove_dir_all(profile).unwrap();
    drop((first, second));
    io.pad_order = Order::default();
    io.pump(Some(ControllerMenu::Home), false, None, false);
    io
}
