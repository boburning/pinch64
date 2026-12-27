// SPDX-License-Identifier: GPL-3.0-or-later

use sdl3::joystick::{JoystickType, VirtualJoystickDescription};

use super::*;

/// A swap comes back at the next start and connection, but not in a game.
pub(super) fn check_pad_order(io: DesktopIo) -> DesktopIo {
    let profile = std::env::temp_dir().join(format!("pinch64-pad-order-{}", std::process::id()));
    assert!(!profile.exists());
    let joysticks = io.sdl.joystick().unwrap();
    // Another name makes it another kind.
    let attach = |name| {
        joysticks
            .attach_virtual_joystick(
                VirtualJoystickDescription::new()
                    .name(name)
                    .joystick_type(JoystickType::Gamepad)
                    .with_buttons([Button::South]),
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

    // A game keeps its gamepads where they are.
    let io = player.sdl.as_mut().unwrap();
    let second = attach("Connected");
    io.pump(Some(ControllerMenu::Game), true, None, true);
    assert_eq!(names(&player), [is("Handheld"), is("Connected"), None]);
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
