// SPDX-License-Identifier: GPL-3.0-or-later

//! Guest motors reach only their own seat's device and stop on pause and
//! focus loss. Detaching a running seat's device keeps the seat reserved
//! without redirecting its motor. SDL's virtual driver cannot report a stop
//! to a detached device, so that stays physical-device evidence.
//!
//! SDL calls a device's `Rumble` only when the requested strength changes,
//! so each device records transitions, not renewals (SDL re-sends a held
//! strength every 2 s, beyond these checks' timescale). SDL also stops a motor
//! once a request's 250 ms duration passes without renewal, so exact
//! sequences hold only while consecutive polls stay well inside that.

use std::ffi::c_void;
use std::time::Instant;

use sdl3::sys::joystick::{
    SDL_AttachVirtualJoystick, SDL_DetachVirtualJoystick, SDL_JOYSTICK_TYPE_GAMEPAD,
    SDL_JoystickID, SDL_VirtualJoystickDesc,
};

use super::*;

pub(super) const DEVICES: usize = gamepad::PORTS + 1;
pub(super) const ON: (u16, u16) = (0xffff, 0xffff);
pub(super) const OFF: (u16, u16) = (0, 0);
/// Well inside the player's 250 ms motor request, so no request expires.
const EXPIRY_MARGIN: Duration = Duration::from_millis(150);

static MOTORS: [Mutex<Vec<(u16, u16)>>; DEVICES] = [const { Mutex::new(Vec::new()) }; DEVICES];

unsafe extern "C" fn record(device: *mut c_void, low: u16, high: u16) -> bool {
    MOTORS[device as usize].lock().unwrap().push((low, high));
    true
}

// The safe builder leaves the motor callback unset, so attach directly.
pub(super) fn attach(device: usize) -> SDL_JoystickID {
    let mut desc = SDL_VirtualJoystickDesc::new();
    desc.r#type = SDL_JOYSTICK_TYPE_GAMEPAD.0 as u16;
    desc.nbuttons = 2;
    desc.button_mask = (1u32 << Button::South.to_ll().0) | (1u32 << Button::Start.to_ll().0);
    desc.name = c"Pinch64 seat motor test".as_ptr();
    desc.userdata = device as *mut c_void;
    desc.Rumble = Some(record);
    // SAFETY: `desc` is initialized for this SDL version and outlives the
    // call, which copies it. `record` matches the callback signature.
    let id = unsafe { SDL_AttachVirtualJoystick(&desc) };
    assert_ne!(id.0, 0, "attach a virtual pad with a motor");
    id
}

pub(super) fn detach(id: SDL_JoystickID) {
    // SAFETY: `id` names a virtual joystick this module attached.
    assert!(unsafe { SDL_DetachVirtualJoystick(id) });
}

pub(super) fn take(device: usize) -> Vec<(u16, u16)> {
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
    player.observe(true);
}

fn port_of(player: &Player, id: SDL_JoystickID) -> Option<usize> {
    let pads = player.sdl.as_ref().unwrap().gamepads.as_ref().unwrap();
    pads.port_of(JoystickId::from(id))
}

/// Pads connected before a launch are present on Auto ports from the
/// guest's first field, even when no GUI poll ran first. The launch
/// publishes them where it creates SDL on a first launch, so an injected
/// device without a prior poll stands for that case.
pub(super) fn check_launch_presence(io: DesktopIo) -> DesktopIo {
    let mut player = Player::new(|| {}).unwrap();
    player.sdl = Some(io);
    let (send, requests) = mpsc::channel();
    let worker = player.requests.replace(send);
    let ids: Vec<_> = (0..2).map(attach).collect();
    assert!(player.open(
        PathBuf::from("game.z64"),
        PathBuf::from("profile"),
        false,
        false,
    ));
    let Ok(Action::Open(open)) = requests.try_recv() else {
        panic!("the launch was requested");
    };
    let (input, _) = player.exchange.input.lock().unwrap().pickup();
    let ports = input.gameplay(open.presence);
    assert_eq!(open.presence[1], Presence::Auto);
    assert_eq!(ports.map(|port| port.is_some()), [true, true, false, false]);
    assert_eq!(ports[1], Some(ControllerState::default()), "a neutral pad");

    // Keep the open request pending while identical pads return in reverse
    // order. Neither may claim a seat by arriving first.
    for id in ids {
        detach(id);
    }
    player.observe(true);
    let returning = [attach(1), attach(0)];
    let opening = player.observe(true);
    assert_eq!(opening.pending, Pending::Opening);
    assert_eq!(opening.missing_gamepads, 0b11);
    for id in returning {
        let candidates = &player.sdl.as_ref().unwrap().unassigned;
        assert!(candidates.iter().any(|pad| pad.id == JoystickId::from(id)));
        assert_eq!(port_of(&player, id), None);
        detach(id);
    }
    take(0);
    take(1);
    {
        let mut output = player.exchange.output.lock().unwrap();
        output.phase = Phase::Home;
        output.pending = Pending::None;
    }
    player.observe(true);
    player.requests = worker;
    player.sdl.take().unwrap()
}

pub(super) fn check_seat_rumble(io: DesktopIo) -> DesktopIo {
    let mut player = Player::new(|| {}).unwrap();
    player.sdl = Some(io);
    // Pausing on disconnect is off. This only guards the real worker.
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
    let idle = [false; gamepad::PORTS];
    run(&mut player, &mut tick, Phase::Playing, idle);
    for (port, id) in ids.iter().enumerate() {
        assert_eq!(port_of(&player, *id), Some(port));
    }

    // Each seat's motor drives only its own device, renews without another
    // transition, and stops when play pauses.
    for seat in 0..gamepad::PORTS {
        let motors = std::array::from_fn(|port| port == seat);
        // Retry a section that a stalled runner let expire.
        let fast = (0..3).any(|_| {
            for device in 0..gamepad::PORTS {
                take(device);
            }
            let start = Instant::now();
            run(&mut player, &mut tick, Phase::Playing, motors);
            run(&mut player, &mut tick, Phase::Playing, motors);
            run(&mut player, &mut tick, Phase::Paused, motors);
            start.elapsed() < EXPIRY_MARGIN
        });
        assert!(
            fast,
            "the runner stalled past SDL's motor expiry three times"
        );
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
    let all = [true; gamepad::PORTS];
    run(&mut player, &mut tick, Phase::Playing, all);
    player.set_keys(0, false, false);
    for device in 0..gamepad::PORTS {
        assert_eq!(take(device), [ON, OFF], "focus loss, device {device}");
    }
    player.observe(true);
    for device in 0..gamepad::PORTS {
        assert_eq!(
            take(device),
            [],
            "no motor after focus loss, device {device}"
        );
    }
    player.set_keys(0, true, true);

    // Detach seat 4's device while its motor runs. The seat stays reserved,
    // a new device is not driven, and the other seats keep their own motors.
    run(
        &mut player,
        &mut tick,
        Phase::Playing,
        [false, false, false, true],
    );
    assert_eq!(take(3), [ON]);
    detach(ids.pop().unwrap());
    let spare = attach(gamepad::PORTS);
    let seats_2_and_4 = [false, true, false, true];
    for _ in 0..3 {
        run(&mut player, &mut tick, Phase::Playing, seats_2_and_4);
    }
    assert_eq!(player.sdl.as_ref().unwrap().missing, 1 << 3);
    assert_eq!(
        port_of(&player, spare),
        None,
        "a new device takes no reserved seat"
    );
    assert_eq!(
        take(gamepad::PORTS),
        [],
        "the unassigned device never vibrates"
    );
    // An expiry on a stalled runner can add OFF and ON after the first ON.
    assert_eq!(take(1).first(), Some(&ON));
    assert_eq!(take(0), []);
    assert_eq!(take(2), []);
    run(&mut player, &mut tick, Phase::Paused, seats_2_and_4);
    assert!(!take(1).contains(&ON));
    let pads = player.sdl.as_ref().unwrap().gamepads.as_ref().unwrap();
    assert_eq!(pads.rumble_state(1), (false, false), "seat 2 stopped");
    assert_eq!(pads.rumble_state(3), (false, false), "no device on seat 4");

    detach(spare);
    for id in ids {
        detach(id);
    }
    player.exchange.output.lock().unwrap().phase = Phase::Home;
    player.observe(true);
    player.requests = worker;
    let mut io = player.sdl.take().unwrap();
    // Leave no motor tick behind for the next check.
    io.rumble_tick = None;
    io
}
