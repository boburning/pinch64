// SPDX-License-Identifier: GPL-3.0-or-later

use sdl3::joystick::{JoystickType, VirtualJoystickDescription};

use super::*;

/// On each new press of A, increment a byte in the last block of that port's
/// Controller Pak through Joybus. Holding A across polls counts once.
fn counter_game() -> Vec<u8> {
    const FRAMES: u32 = 0x1000;
    const REPLY: u32 = 0x1200;
    let mut code = guest::vi_ntsc(0x10_0000);
    code.extend([0x3410_0000, 0x3411_0000]); // s0, s1 = 0
    let poll = code.len();
    for port in 0..2 {
        // Each port has a button poll and the status, read and write
        // frames for its counter. A leading skip byte selects port 2.
        let frame = FRAMES + port * 0x100;
        let count = guest::count_pak(port, frame + 64, REPLY);
        let previous = 16 + port;
        code.extend(guest::pif_exchange(frame, REPLY));
        code.extend([
            0x3c0c_a000,                            // lui t4, uncached RDRAM
            0x918c_0000 | (REPLY + port + 3),       // lbu t4, first button byte
            0x318c_0080,                            // andi t4, t4, A
            0x000c_782b | (previous << 21),         // sltu t7, previous, t4
            0x11e0_0000 | (count.len() as u32 + 1), // beqz t7, skip count
            0x0180_0025 | (previous << 11),         // move previous, t4
        ]);
        code.extend(count);
    }
    let back = poll as i32 - code.len() as i32 - 1;
    code.extend([0x1000_0000 | (back as u32 & 0xffff), 0]);
    code.resize(((FRAMES - 0x400) / 4) as usize, 0);
    for port in 0..2 {
        code.extend(guest::pif_frame(port, &[1, 4, 1], 4));
        code.extend(guest::pak_counter_frames(port));
    }
    let mut image = guest::rom(code);
    image[0x3f] = 0; // No cartridge save.
    image
}

// Deliberately use card 2 on controller 1 and card 1 on controller 2.
fn open(profile: &Path) -> Player {
    use PakChoice::{Controller, NoPak};
    let profile = profile.to_owned();
    let mut player = Player::spawn(move |exchange, requests| {
        let mut active = boot_with(
            &profile,
            "two.z64",
            counter_game(),
            Fitted {
                paks: [Controller, Controller, NoPak, NoPak],
                cards: [Some(1), Some(0), None, None],
                ..Fitted::default()
            },
        );
        active.presence = [Presence::Auto; gamepad::PORTS];
        {
            let mut output = exchange.observation();
            output.active_presence = active.presence;
            output.phase = Phase::Paused;
        }
        run(exchange, requests, &|| {}, Some(active))
    })
    .unwrap();
    wait_for(&mut player, &|view| view.phase == Phase::Paused);
    player.open_gamepads();
    player.set_keys(0, false, true);
    player
}

fn resume_and_hold(player: &mut Player) {
    assert!(player.request(Action::Resume));
    wait_for(player, &|view| view.phase == Phase::Playing);
    player.set_keys(0, true, true);
    player.observe(true);
    wait_for(player, &|view| view.revision.field >= 2);
    assert!(player.request(Action::Advance));
    wait_for(player, &|view| view.hold.is_some());
}

fn field(player: &mut Player) {
    let hold = player.observe(true).hold.unwrap();
    assert_eq!(
        advance(player, hold.steps + 1).hold.unwrap().fields,
        hold.fields + 1
    );
}

#[test]
fn swapping_and_reconnecting_pads_keeps_both_cards_with_their_ports() {
    let _desktop = DESKTOP_IO_TEST.lock().unwrap();
    assert!(sdl3::hint::set_with_priority(
        "SDL_GAMECONTROLLER_IGNORE_DEVICES_EXCEPT",
        "0x0000/0x0000",
        &sdl3::hint::Hint::Override,
    ));
    let scratch = Scratch::new("pak-ports");
    let profile = &scratch.0;
    let cards = profile.join("paks");
    fs::create_dir(&cards).unwrap();
    let files = [
        cards.join("controller-1.mpk"),
        cards.join("controller-2.mpk"),
    ];
    let image = |card, counter| {
        let mut bytes = vec![0; pinch64_core::CONTROLLER_PAK_BYTES];
        bytes[0x6a0] = 0x27 + card; // Distinguish the cards outside the written block.
        bytes[0x7fe0] = counter;
        bytes
    };
    let check = |first, second| {
        for (card, (file, counter)) in files.iter().zip([first, second]).enumerate() {
            let bytes = fs::read(file).unwrap();
            let expected = image(card as u8, counter);
            assert_eq!(bytes.len(), expected.len(), "{}", file.display());
            assert_eq!(bytes[0x7fe0], counter, "{}", file.display());
            assert!(
                bytes == expected,
                "other bytes changed on {}",
                file.display()
            );
        }
    };
    fs::write(&files[0], image(0, 10)).unwrap();
    fs::write(&files[1], image(1, 40)).unwrap();

    let mut player = open(profile);
    let joysticks = player.sdl.as_ref().unwrap().sdl.joystick().unwrap();
    let attach = |name| {
        let device = joysticks
            .attach_virtual_joystick(
                VirtualJoystickDescription::new()
                    .name(name)
                    .joystick_type(JoystickType::Gamepad)
                    .with_buttons([Button::South]),
            )
            .unwrap();
        let buttons = joysticks.open(device.id()).unwrap();
        (device, buttons)
    };
    let left = attach("Left");
    let right = attach("Right");
    let revision = player.observe(true).gamepad_revision;
    assert!(player.swap_gamepads(0, 1, revision, false));
    resume_and_hold(&mut player);

    // Left now drives controller 2. Disconnect it with A held.
    left.1.set_virtual_button(0, true).unwrap();
    field(&mut player);
    check(11, 40);
    drop(left);
    assert_eq!(player.observe(true).missing_gamepads, 2);
    let sample = *player.exchange.input.lock().unwrap();
    assert_eq!(
        sample.gameplay([Presence::Auto; gamepad::PORTS])[1],
        Some(ControllerState::default())
    );
    field(&mut player);
    check(11, 40);
    assert!(player.request(Action::Pause));
    wait_for(&mut player, &|view| view.phase == Phase::Paused);
    let replacement = attach("Spare");
    let revision = player.observe(true).gamepad_revision;
    assert!(player.reconnect_gamepad(Some(1), revision));
    replacement.1.set_virtual_button(0, true).unwrap();
    assert_eq!(player.observe(true).missing_gamepads, 0);

    // Keep holding the confirmation into play. Only a fresh press counts.
    resume_and_hold(&mut player);
    field(&mut player);
    check(11, 40);
    replacement.1.set_virtual_button(0, false).unwrap();
    field(&mut player);
    check(11, 40);
    replacement.1.set_virtual_button(0, true).unwrap();
    field(&mut player);
    player.finish().unwrap();
    check(12, 40);

    // A fresh worker must read both persisted counters through Joybus.
    drop((right, replacement));
    let mut player = open(profile);
    let (_left, left) = attach("Left");
    let (_right, right) = attach("Right");
    player.observe(true);
    resume_and_hold(&mut player);
    left.set_virtual_button(0, true).unwrap();
    field(&mut player);
    check(12, 41);
    left.set_virtual_button(0, false).unwrap();
    right.set_virtual_button(0, true).unwrap();
    field(&mut player);
    player.finish().unwrap();
    check(13, 41);
}
