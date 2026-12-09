// SPDX-License-Identifier: GPL-3.0-or-later

//! SDL gamepads → controller ports 1–4.
//!
//! Each gamepad takes the lowest free port when SDL reports it and keeps that
//! port until it is removed. Port 1 also takes the keyboard (see
//! [`crate::input`]); ports 2–4 are empty without a gamepad. The mapping
//! follows the libretro adapter's RetroPad mapping, so a pad plays the same in
//! both: south → A, west → B, left trigger → Z, shoulders → L and R, the left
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

/// The open gamepads, by controller port.
pub struct Gamepads {
    subsystem: GamepadSubsystem,
    ports: [Option<Gamepad>; PORTS],
}

impl Gamepads {
    pub fn new(subsystem: GamepadSubsystem) -> Self {
        Self {
            subsystem,
            ports: Default::default(),
        }
    }

    /// Open a gamepad SDL reports added, in the lowest free port. Returns
    /// the port (0 for port 1), or `None` when all ports are taken, it was
    /// already open, or SDL cannot open it.
    pub fn add(&mut self, id: JoystickId) -> Option<usize> {
        if self.port_of(id).is_some() {
            return None;
        }
        let port = self.ports.iter().position(Option::is_none)?;
        self.ports[port] = Some(self.subsystem.open(id).ok()?);
        Some(port)
    }

    /// Close a gamepad SDL reports removed. Returns the port it had.
    pub fn remove(&mut self, id: JoystickId) -> Option<usize> {
        let port = self.port_of(id)?;
        self.ports[port] = None;
        Some(port)
    }

    fn port_of(&self, id: JoystickId) -> Option<usize> {
        self.ports
            .iter()
            .position(|pad| pad.as_ref().and_then(|pad| pad.id().ok()) == Some(id))
    }

    /// Open or close a gamepad SDL reports added or removed, and say so.
    /// SDL reports the gamepads already connected at startup as added.
    pub fn event(&mut self, event: &Event) {
        match *event {
            Event::GamepadAdded { which, .. } => {
                let name = self
                    .subsystem
                    .name_for_id(which)
                    .unwrap_or_else(|_| "a gamepad".to_owned());
                match self.add(which) {
                    Some(port) => eprintln!("{name} is controller {}", port + 1),
                    None if self.ports.iter().all(Option::is_some) => {
                        eprintln!("{name} is not used: all four controller ports have a gamepad")
                    }
                    None => {}
                }
            }
            Event::GamepadRemoved { which, .. } => {
                if let Some(port) = self.remove(which) {
                    eprintln!("controller {} was disconnected", port + 1);
                }
            }
            _ => {}
        }
    }

    /// The state of each port's gamepad, `None` for a port without one.
    pub fn states(&self) -> [Option<ControllerState>; PORTS] {
        self.ports.each_ref().map(|pad| {
            pad.as_ref()
                .map(|pad| controller(|button| pad.button(button), |axis| pad.axis(axis)))
        })
    }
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
        let subsystem = sdl.gamepad().unwrap();
        let mut pads = Gamepads::new(subsystem.clone());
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
        let connections: Vec<_> = (0..5).map(|_| attach()).collect();
        let ids: Vec<_> = connections.iter().map(|pad| pad.id()).collect();
        for (port, id) in ids[..4].iter().enumerate() {
            assert_eq!(pads.add(*id), Some(port));
        }
        assert_eq!(pads.add(ids[0]), None, "already open");
        assert_eq!(pads.add(ids[4]), None, "every port is taken");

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
        subsystem.update();
        let states = pads.states();
        assert_eq!(
            states[1],
            Some(ControllerState {
                buttons: 0xa000,
                x: 127,
                y: 0
            })
        );
        assert_eq!(states[0], Some(ControllerState::default()));

        // A removed pad frees its port for the next one.
        assert_eq!(pads.remove(ids[0]), Some(0));
        assert_eq!(pads.remove(ids[0]), None);
        assert_eq!(pads.states()[0], None);
        assert_eq!(pads.add(ids[4]), Some(0));
    }
}
