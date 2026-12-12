// SPDX-License-Identifier: GPL-3.0-or-later

//! SDL gamepads → controller ports 1–4.
//!
//! Each gamepad takes the lowest free port when SDL reports it and keeps that
//! port until it is removed. Port 1 also takes the keyboard (see
//! [`crate::input`]); ports 2–4 are empty without a gamepad. The mapping
//! follows the libretro adapter's RetroPad button layout: south → A, west → B,
//! left trigger → Z, shoulders → L and R, the left
//! stick → the analog stick, and the right stick past half deflection → the
//! C buttons.

use pinch64_core::ControllerState;
use sdl3::GamepadSubsystem;
use sdl3::event::Event;
use sdl3::gamepad::{Axis, Button, Gamepad};
use sdl3::joystick::JoystickId;

/// Controller ports.
pub const PORTS: usize = 4;

/// Gamepad buttons and the controller bits they drive.
pub const BUTTONS: [(Button, u16, &str); 9] = [
    (Button::South, 0x8000, "A"),
    (Button::West, 0x4000, "B"),
    (Button::Start, 0x1000, "Start"),
    (Button::DPadUp, 0x0800, "D-Up"),
    (Button::DPadDown, 0x0400, "D-Down"),
    (Button::DPadLeft, 0x0200, "D-Left"),
    (Button::DPadRight, 0x0100, "D-Right"),
    (Button::LeftShoulder, 0x0020, "L"),
    (Button::RightShoulder, 0x0010, "R"),
];

/// Trigger travel and right-stick deflection beyond which Z or a C button is
/// pressed: half of SDL's 0..=32767 range.
const THRESHOLD: i16 = 0x4000;

/// The controller state for a gamepad's buttons and axes. SDL reports down
/// as positive Y; the controller reports up as positive.
pub fn controller(pressed: impl Fn(Button) -> bool, axis: impl Fn(Axis) -> i16) -> ControllerState {
    let mut buttons = BUTTONS
        .iter()
        .filter(|(button, _, _)| pressed(*button))
        .fold(0, |bits, (_, bit, _)| bits | bit);
    let (right_x, right_y) = (axis(Axis::RightX), axis(Axis::RightY));
    for (held, bit) in [
        (axis(Axis::TriggerLeft) > THRESHOLD, 0x2000),
        (right_y < -THRESHOLD, 0x0008),
        (right_y > THRESHOLD, 0x0004),
        (right_x < -THRESHOLD, 0x0002),
        (right_x > THRESHOLD, 0x0001),
    ] {
        if held {
            buttons |= bit;
        }
    }
    ControllerState {
        buttons,
        x: stick(axis(Axis::LeftX)),
        y: stick(axis(Axis::LeftY).saturating_neg()),
    }
}

/// SDL's -32768..=32767 as the signed stick byte, as libretro maps it.
fn stick(value: i16) -> i8 {
    (value >> 8) as i8
}

/// Port 1's state from the keyboard and its gamepad together: buttons
/// combine, and a keyboard stick direction wins over the pad's stick.
pub fn combine(keyboard: ControllerState, pad: Option<ControllerState>) -> ControllerState {
    let Some(pad) = pad else {
        return keyboard;
    };
    let either = |key: i8, pad: i8| if key == 0 { pad } else { key };
    ControllerState {
        buttons: keyboard.buttons | pad.buttons,
        x: either(keyboard.x, pad.x),
        y: either(keyboard.y, pad.y),
    }
}

/// Standalone gameplay policy, applied once after sampling. Keep the SDL
/// diagnostic, menu identification and guest recordings in their own domains.
/// The documented OEM target is approximate (see the Qt player guide).
pub fn gameplay(mut pad: ControllerState, keyboard: ControllerState) -> ControllerState {
    const DEAD_ZONE: f64 = 12.0;
    const MAX: f64 = 85.0;

    // The raw SDL diagnostic uses signed bytes. Treat both extremes as
    // full travel, then rescale the remaining radius without axial snapping.
    let x = f64::from(pad.x.max(-127));
    let y = f64::from(pad.y.max(-127));
    let radius = (x * x + y * y).sqrt();
    let gain = if radius <= DEAD_ZONE {
        0.0
    } else {
        MAX * (radius.min(127.0) - DEAD_ZONE) / ((127.0 - DEAD_ZONE) * radius)
    };
    // Override only the held keyboard axes. A drifting pad must not
    // introduce a second direction when a single arrow is held.
    let axis = |key: i8, analog: f64| {
        if key == 0 {
            analog * gain
        } else {
            f64::from(key.signum()) * MAX
        }
    };
    let x = axis(keyboard.x, x);
    let y = axis(keyboard.y, y);
    let scale = MAX / (x * x + y * y).sqrt().max(MAX);
    pad.x = (x * scale).round() as i8;
    pad.y = (y * scale).round() as i8;
    pad.buttons |= keyboard.buttons;
    pad
}

/// How long one vibration request lasts; each field renews it while the
/// motor runs. Because it expires, SDL stops the pad when it is closed, on an
/// error exit too. SDL enforces the expiry only when the adapter pumps
/// events, so a stall inside a field does not stop the pad.
const RUMBLE_MS: u32 = 250;

/// The SDL request, `(strength, milliseconds)` for both motors, that moves a
/// pad last asked to vibrate (`rumbling`) or not to `on`: a renewal while on,
/// a stop once, and nothing for a pad already stopped.
fn rumble_request(rumbling: bool, on: bool) -> Option<(u16, u32)> {
    match (rumbling, on) {
        (_, true) => Some((u16::MAX, RUMBLE_MS)),
        (true, false) => Some((0, 0)),
        (false, false) => None,
    }
}

/// The open gamepads, by controller port.
pub struct Gamepads {
    subsystem: GamepadSubsystem,
    ports: [Option<Gamepad>; PORTS],
    /// Ports whose pad was last asked to vibrate.
    rumbling: [bool; PORTS],
    /// Ports whose pad refused the last vibration request sent to it.
    refused: [bool; PORTS],
    /// Whether a pad that cannot vibrate was reported.
    no_rumble_reported: bool,
}

impl Gamepads {
    pub fn new(subsystem: GamepadSubsystem) -> Self {
        Self {
            subsystem,
            ports: Default::default(),
            rumbling: [false; PORTS],
            refused: [false; PORTS],
            no_rumble_reported: false,
        }
    }

    /// Vibrate `port`'s pad (0 for port 1) at full strength or stop it. A
    /// running motor is renewed on each call; a stopped one is sent once.
    /// Returns whether `port` has a pad; without one this does nothing.
    pub fn rumble(&mut self, port: usize, on: bool) -> bool {
        let Some(pad) = self.ports[port].as_mut() else {
            return false;
        };
        let Some((strength, duration)) = rumble_request(self.rumbling[port], on) else {
            return true;
        };
        self.rumbling[port] = on;
        let result = pad.set_rumble(strength, strength, duration);
        self.refused[port] = result.is_err();
        if let Err(e) = result
            && on
            && !std::mem::replace(&mut self.no_rumble_reported, true)
        {
            eprintln!("controller {}'s gamepad cannot vibrate: {e}", port + 1);
        }
        true
    }

    /// Whether `port`'s pad was last asked to vibrate, and whether SDL
    /// refused the last request sent to it: what the adapter asked of SDL,
    /// not whether a motor turned.
    pub fn rumble_state(&self, port: usize) -> (bool, bool) {
        (self.rumbling[port], self.refused[port])
    }

    /// Stop every pad this asked to vibrate.
    pub fn stop_rumble(&mut self) {
        for port in 0..PORTS {
            self.rumble(port, false);
        }
    }

    /// Open a gamepad SDL reports added, in the lowest free port. Returns
    /// the port (0 for port 1), or `None` when all ports are taken, it was
    /// already open, or SDL cannot open it.
    pub fn add(&mut self, id: JoystickId) -> Option<usize> {
        let port = self.ports.iter().position(Option::is_none)?;
        self.attach(port, self.open(id)?).ok()?;
        Some(port)
    }

    /// Open an input source without assigning it a guest port.
    pub fn open(&self, id: JoystickId) -> Option<Gamepad> {
        if self.port_of(id).is_some() {
            return None;
        }
        self.subsystem.open(id).ok()
    }

    /// Assign an open source to an empty port, returning it if assignment fails.
    pub fn attach(&mut self, port: usize, pad: Gamepad) -> Result<(), Gamepad> {
        if !pad.connected() || pad.id().ok().is_none_or(|id| self.port_of(id).is_some()) {
            return Err(pad);
        }
        let Some(slot) = self.ports.get_mut(port) else {
            return Err(pad);
        };
        if slot.is_some() {
            return Err(pad);
        }
        // Pads with player lights show the controller number; SDL counts from 0.
        let _ = pad.set_player_index(port as u16);
        *slot = Some(pad);
        Ok(())
    }

    /// Adopt an unassigned source in the lowest free port.
    pub fn attach_first_free(&mut self, pad: Gamepad) -> Option<usize> {
        let port = self.ports.iter().position(Option::is_none)?;
        self.attach(port, pad).ok()?;
        Some(port)
    }

    /// Close a gamepad SDL reports removed. Returns the port it had.
    pub fn remove(&mut self, id: JoystickId) -> Option<usize> {
        let port = self.port_of(id)?;
        self.ports[port] = None;
        self.rumbling[port] = false;
        self.refused[port] = false;
        Some(port)
    }

    /// Swap two live pads while keeping both guest-facing slots occupied.
    pub fn swap_connected(&mut self, first: usize, second: usize) -> bool {
        if first == second
            || ![first, second].into_iter().all(|port| {
                self.ports
                    .get(port)
                    .and_then(Option::as_ref)
                    .is_some_and(Gamepad::connected)
            })
        {
            return false;
        }
        for port in [first, second] {
            self.rumble(port, false);
            self.refused[port] = false;
        }
        self.ports.swap(first, second);
        for port in [first, second] {
            let _ = self.ports[port]
                .as_ref()
                .unwrap()
                .set_player_index(port as u16);
        }
        true
    }

    /// The port of the open gamepad `id` (0 for port 1).
    pub fn port_of(&self, id: JoystickId) -> Option<usize> {
        self.ports
            .iter()
            .position(|pad| pad.as_ref().and_then(|pad| pad.id().ok()) == Some(id))
    }

    /// Open or close a gamepad SDL reports added or removed. Returns whether
    /// an assignment changed.
    /// SDL reports the gamepads already connected at startup as added.
    pub fn event(&mut self, event: &Event) -> bool {
        match *event {
            Event::GamepadAdded { which, .. } => {
                let name = self
                    .subsystem
                    .name_for_id(which)
                    .unwrap_or_else(|_| "a gamepad".to_owned());
                let open = self.port_of(which).is_some();
                match self.add(which) {
                    Some(port) => {
                        eprintln!("{name} is controller {}", port + 1);
                        return true;
                    }
                    None if open => {}
                    None if self.ports.iter().all(Option::is_some) => eprintln!(
                        "{name} is not used: all four controller ports have a gamepad; reconnect it when one is free"
                    ),
                    None => eprintln!("{name} is not used: SDL cannot open it"),
                }
            }
            Event::GamepadRemoved { which, .. } => {
                if let Some(port) = self.remove(which) {
                    eprintln!("controller {} was disconnected", port + 1);
                    return true;
                }
            }
            _ => {}
        }
        false
    }

    /// The gamepad open in `port`, as SDL reports it.
    pub fn pad(&self, port: usize) -> Option<&Gamepad> {
        self.ports[port].as_ref()
    }

    /// The state of each port's gamepad, `None` for a port without one.
    pub fn states(&self) -> [Option<ControllerState>; PORTS] {
        self.ports.each_ref().map(|pad| {
            pad.as_ref()
                .map(|pad| controller(|button| pad.button(button), |axis| pad.axis(axis)))
        })
    }
}

/// One field's controller input: port 1's state and ports 2–4.
///
/// A playing script supplies all four ports. Otherwise port 1 is the
/// keyboard combined with port 1's pad, and ports 2–4 are their pads.
pub fn field_input(
    script: Option<(ControllerState, [Option<ControllerState>; PORTS - 1])>,
    keyboard: ControllerState,
    pads: [Option<ControllerState>; PORTS],
) -> (ControllerState, [Option<ControllerState>; PORTS - 1]) {
    script.unwrap_or_else(|| (combine(keyboard, pads[0]), [pads[1], pads[2], pads[3]]))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn held(buttons: &[Button], axes: &[(Axis, i16)]) -> ControllerState {
        controller(
            |button| buttons.contains(&button),
            |axis| {
                axes.iter()
                    .find(|(held, _)| *held == axis)
                    .map_or(0, |(_, value)| *value)
            },
        )
    }

    #[test]
    fn buttons_map_as_the_retropad_does() {
        let all: Vec<_> = BUTTONS.iter().map(|(button, _, _)| *button).collect();
        assert_eq!(held(&all, &[]).buttons, 0xdf30);
        assert_eq!(
            held(&[Button::East, Button::North, Button::Back], &[]).buttons,
            0
        );
        let z = held(&[], &[(Axis::TriggerLeft, 0x4001)]);
        assert_eq!(z.buttons, 0x2000);
        assert_eq!(held(&[], &[(Axis::TriggerLeft, 0x4000)]).buttons, 0);
        assert_eq!(held(&[], &[(Axis::TriggerRight, i16::MAX)]).buttons, 0);
    }

    #[test]
    fn the_right_stick_presses_c_buttons_past_half_deflection() {
        for (axis, value, bit) in [
            (Axis::RightY, -0x4001, 0x0008),
            (Axis::RightY, 0x4001, 0x0004),
            (Axis::RightX, -0x4001, 0x0002),
            (Axis::RightX, 0x4001, 0x0001),
        ] {
            assert_eq!(held(&[], &[(axis, value)]).buttons, bit);
            assert_eq!(held(&[], &[(axis, value.signum() * 0x4000)]).buttons, 0);
        }
    }

    #[test]
    fn the_left_stick_is_the_signed_stick_byte_with_up_positive() {
        let full = held(&[], &[(Axis::LeftX, i16::MAX), (Axis::LeftY, i16::MIN)]);
        assert_eq!((full.x, full.y), (127, 127));
        let other = held(&[], &[(Axis::LeftX, i16::MIN), (Axis::LeftY, i16::MAX)]);
        assert_eq!((other.x, other.y), (-128, -128));
        let small = held(&[], &[(Axis::LeftX, 0x2080), (Axis::LeftY, 0x1000)]);
        assert_eq!((small.x, small.y), (0x20, -0x10));
    }

    #[test]
    fn gameplay_rescales_radially_and_limits_combined_directions() {
        let sample = |x, y, key_x, key_y| {
            let state = gameplay(
                ControllerState {
                    x,
                    y,
                    buttons: 0x4000,
                },
                ControllerState {
                    x: key_x,
                    y: key_y,
                    buttons: 0x8000,
                },
            );
            assert_eq!(state.buttons, 0xc000);
            (state.x, state.y)
        };
        assert_eq!(sample(12, 0, 0, 0), (0, 0));
        assert_eq!(sample(13, 0, 0, 0), (1, 0));
        assert_eq!(sample(9, 12, 0, 0), (1, 2));
        assert_eq!(sample(0, -81, 0, 0), (0, -51));
        assert_eq!(sample(-128, 127, 0, 0), (-60, 60));
        assert_eq!(sample(90, -90, 0, 0), (60, -60));
        assert_eq!(sample(3, -4, -127, 0), (-85, 0));
        assert_eq!(sample(-128, 0, 0, 127), (-60, 60));
        assert_eq!(sample(0, 0, 127, 127), (60, 60));
    }

    #[test]
    fn the_keyboard_and_port_1_pad_combine() {
        let keyboard = ControllerState {
            buttons: 0x8000,
            x: 127,
            y: 0,
        };
        let pad = ControllerState {
            buttons: 0x0010,
            x: -40,
            y: 30,
        };
        assert_eq!(combine(keyboard, None), keyboard);
        assert_eq!(
            combine(keyboard, Some(pad)),
            ControllerState {
                buttons: 0x8010,
                x: 127,
                y: 30
            }
        );
    }

    #[test]
    fn a_script_supplies_all_four_ports() {
        let state = |buttons| ControllerState {
            buttons,
            x: 0,
            y: 0,
        };
        let keyboard = state(0x8000);
        let pads = [
            Some(state(0x0010)),
            Some(state(0x0020)),
            None,
            Some(state(0x1000)),
        ];
        assert_eq!(
            field_input(None, keyboard, pads),
            (
                state(0x8010),
                [Some(state(0x0020)), None, Some(state(0x1000))]
            )
        );
        // A script replaces every port, keyboard and pads alike.
        let scripted = (state(0x0001), [None, Some(state(0x0002)), None]);
        assert_eq!(field_input(Some(scripted), keyboard, pads), scripted);
    }

    #[test]
    fn a_running_motor_renews_and_a_stop_is_sent_once() {
        // A nonzero duration makes SDL stop the pad when it is closed.
        assert_eq!(rumble_request(false, true), Some((u16::MAX, 250)));
        assert_eq!(rumble_request(true, true), Some((u16::MAX, 250)));
        assert_eq!(rumble_request(true, false), Some((0, 0)));
        assert_eq!(rumble_request(false, false), None);
    }

    #[test]
    fn sdl_gamepads_take_the_lowest_free_port_and_report_their_state() {
        use sdl3::joystick::{JoystickType, VirtualJoystickDescription};
        // Every gamepad button and axis, so virtual indices are SDL's codes.
        const ALL_BUTTONS: [Button; 15] = [
            Button::South,
            Button::East,
            Button::West,
            Button::North,
            Button::Back,
            Button::Guide,
            Button::Start,
            Button::LeftStick,
            Button::RightStick,
            Button::LeftShoulder,
            Button::RightShoulder,
            Button::DPadUp,
            Button::DPadDown,
            Button::DPadLeft,
            Button::DPadRight,
        ];
        const ALL_AXES: [Axis; 6] = [
            Axis::LeftX,
            Axis::LeftY,
            Axis::RightX,
            Axis::RightY,
            Axis::TriggerLeft,
            Axis::TriggerRight,
        ];
        let sdl = sdl3::init().unwrap();
        let joysticks = sdl.joystick().unwrap();
        let mut pads = Gamepads::new(sdl.gamepad().unwrap());
        let mut pump = sdl.event_pump().unwrap();
        // As the adapter's loops do: handle every event, then read states.
        let mut poll = |pads: &mut Gamepads| {
            for event in pump.poll_iter() {
                pads.event(&event);
            }
            pads.states()
        };
        let attach = || {
            joysticks
                .attach_virtual_joystick(
                    VirtualJoystickDescription::new()
                        .name("virtual pad")
                        .joystick_type(JoystickType::Gamepad)
                        .with_buttons(ALL_BUTTONS)
                        .with_axes(ALL_AXES),
                )
                .unwrap()
        };
        let mut connections: Vec<_> = (0..5).map(|_| Some(attach())).collect();
        let ids: Vec<_> = connections
            .iter()
            .map(|pad| pad.as_ref().unwrap().id())
            .collect();
        assert_eq!(poll(&mut pads), [Some(ControllerState::default()); PORTS]);
        for (port, id) in ids[..4].iter().enumerate() {
            assert_eq!(pads.port_of(*id), Some(port));
        }
        assert_eq!(pads.port_of(ids[4]), None, "every port is taken");

        let second = joysticks.open(ids[1]).unwrap();
        second
            .set_virtual_button(Button::South.to_ll().0 as u32, true)
            .unwrap();
        second
            .set_virtual_axis(Axis::LeftX.to_ll().0 as u32, i16::MAX)
            .unwrap();
        second
            .set_virtual_axis(Axis::TriggerLeft.to_ll().0 as u32, i16::MAX)
            .unwrap();
        let states = poll(&mut pads);
        assert_eq!(
            states[1],
            Some(ControllerState {
                buttons: 0xa000,
                x: 127,
                y: 0
            })
        );
        assert_eq!(states[0], Some(ControllerState::default()));

        // A virtual pad has no motors: SDL refuses, the adapter reports it
        // once and carries on. A stop follows a start, and an emptied port
        // forgets it.
        assert!(pads.rumble(0, true));
        assert!(pads.no_rumble_reported);
        assert_eq!(pads.rumbling, [true, false, false, false]);
        pads.stop_rumble();
        assert_eq!(pads.rumbling, [false; PORTS]);
        assert!(pads.rumble(0, true));

        // A disconnected pad frees its port; a refused pad waits for a
        // reconnect, and the next pad takes the lowest free port.
        connections[0] = None;
        assert_eq!(poll(&mut pads)[0], None);
        assert_eq!(pads.rumbling, [false; PORTS]);
        // With port 1 free, an open pad still keeps its own port.
        assert_eq!(pads.add(ids[1]), None, "already open");
        assert_eq!(pads.port_of(ids[1]), Some(1));
        assert_eq!(pads.port_of(ids[4]), None);
        let sixth = attach();
        poll(&mut pads);
        assert_eq!(pads.port_of(sixth.id()), Some(0));
    }
}
