// SPDX-License-Identifier: GPL-3.0-or-later

//! Guest motors reach only their own seat's device and stop on pause, focus
//! loss and detach. SDL's virtual driver calls `Rumble` only when a request
//! changes, so each device records its motor transitions, not renewals.

use std::ffi::c_void;

use sdl3::sys::joystick::{
    SDL_AttachVirtualJoystick, SDL_DetachVirtualJoystick, SDL_JOYSTICK_TYPE_GAMEPAD,
    SDL_JoystickID, SDL_VirtualJoystickDesc,
};

use super::*;

const DEVICES: usize = gamepad::PORTS + 1;
const ON: (u16, u16) = (0xffff, 0xffff);
const OFF: (u16, u16) = (0, 0);

static MOTORS: [Mutex<Vec<(u16, u16)>>; DEVICES] = [const { Mutex::new(Vec::new()) }; DEVICES];

unsafe extern "C" fn record(device: *mut c_void, low: u16, high: u16) -> bool {
    MOTORS[device as usize].lock().unwrap().push((low, high));
    true
}

// The safe builder leaves the motor callback unset, so attach directly.
fn attach(device: usize) -> SDL_JoystickID {
    let mut desc = SDL_VirtualJoystickDesc::new();
    desc.r#type = SDL_JOYSTICK_TYPE_GAMEPAD.0 as u16;
    desc.nbuttons = 1;
    desc.button_mask = 1u32 << Button::South.to_ll().0;
    desc.name = c"Pinch64 seat motor test".as_ptr();
    desc.userdata = device as *mut c_void;
    desc.Rumble = Some(record);
    // SAFETY: `desc` is initialized for this SDL version and outlives the
    // call, which copies it. `record` matches the callback signature.
    let id = unsafe { SDL_AttachVirtualJoystick(&desc) };
    assert_ne!(id.0, 0, "attach a virtual pad with a motor");
    id
}

fn detach(id: SDL_JoystickID) {
    // SAFETY: `id` names a virtual joystick this module attached.
    assert!(unsafe { SDL_DetachVirtualJoystick(id) });
}

fn take(device: usize) -> Vec<(u16, u16)> {
    std::mem::take(&mut MOTORS[device].lock().unwrap())
}

fn run(player: &mut Player, tick: &mut u64, phase: Phase, motors: [bool; gamepad::PORTS]) {
    *tick += 1;
    {
        let mut output = player.exchange.output.lock().unwrap();
        output.phase = phase;
        output.guest_ticks = *tick;
        output.rumble_motors = motors;
    }
    player.poll(true, |_| {});
}

pub(super) fn check_seat_rumble(io: DesktopIo) -> DesktopIo {
    extern "C" fn no_wake(_: *mut c_void) {}

    let mut player = Player::new(FrameReady {
        context: std::ptr::null_mut(),
        notify: no_wake,
    })
    .unwrap();
    player.sdl = Some(io);
    // A disconnect may ask the worker to pause. Keep that request here.
    let (send, _requests) = mpsc::channel();
    let worker = player.requests.replace(send);
    player.set_pause_on_disconnect(false);
    player.exchange.output.lock().unwrap().active_presence = [Presence::Connected; gamepad::PORTS];
    player.set_keys(0, true, true);
    for device in 0..DEVICES {
        take(device);
    }

    let mut ids: Vec<_> = (0..gamepad::PORTS).map(attach).collect();
    let mut tick = 0;
    run(
        &mut player,
        &mut tick,
        Phase::Playing,
        [false; gamepad::PORTS],
    );
    {
        let pads = player.sdl.as_ref().unwrap().gamepads.as_ref().unwrap();
        for (port, id) in ids.iter().enumerate() {
            assert_eq!(pads.port_of(JoystickId::from(*id)), Some(port));
        }
    }

    // Each seat's motor drives only its own device, renews without another
    // transition, and stops when play pauses.
    for seat in 0..gamepad::PORTS {
        let motors = std::array::from_fn(|port| port == seat);
        run(&mut player, &mut tick, Phase::Playing, motors);
        run(&mut player, &mut tick, Phase::Playing, motors);
        run(&mut player, &mut tick, Phase::Paused, motors);
        for device in 0..gamepad::PORTS {
            let expected = if device == seat {
                vec![ON, OFF]
            } else {
                vec![]
            };
            assert_eq!(take(device), expected, "seat {} device {device}", seat + 1);
        }
    }

    // All four can run together; losing window focus stops every one.
    run(
        &mut player,
        &mut tick,
        Phase::Playing,
        [true; gamepad::PORTS],
    );
    player.set_keys(0, false, false);
    player.poll(true, |_| {});
    for device in 0..gamepad::PORTS {
        assert_eq!(take(device), [ON, OFF], "focus loss, device {device}");
    }
    player.set_keys(0, true, true);

    // Detach seat 4's device while its motor runs. The seat stays reserved,
    // so a new device is not driven, and the other seats keep their own.
    run(
        &mut player,
        &mut tick,
        Phase::Playing,
        [false, false, false, true],
    );
    assert_eq!(take(3), [ON]);
    detach(ids.pop().unwrap());
    let spare = attach(gamepad::PORTS);
    for _ in 0..3 {
        run(
            &mut player,
            &mut tick,
            Phase::Playing,
            [false, true, false, true],
        );
    }
    assert_eq!(player.sdl.as_ref().unwrap().missing, 1 << 3);
    let spare_port = player
        .sdl
        .as_ref()
        .unwrap()
        .gamepads
        .as_ref()
        .unwrap()
        .port_of(JoystickId::from(spare));
    assert_eq!(
        spare_port, None,
        "a new device does not take a reserved seat"
    );
    assert!(
        take(gamepad::PORTS).iter().all(|&motor| motor == OFF),
        "the unassigned device never vibrates"
    );
    assert_eq!(take(1), [ON]);
    assert_eq!(take(0), []);
    assert_eq!(take(2), []);
    run(
        &mut player,
        &mut tick,
        Phase::Paused,
        [false, true, false, true],
    );
    assert_eq!(take(1), [OFF]);

    detach(spare);
    for id in ids {
        detach(id);
    }
    player.exchange.output.lock().unwrap().phase = Phase::Home;
    player.poll(true, |_| {});
    player.requests = worker;
    player.sdl.take().unwrap()
}
