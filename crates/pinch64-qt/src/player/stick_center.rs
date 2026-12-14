// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;

// SDL instance IDs identify a connection, including across moves and swaps.
// A reconnect gets a new ID even if both controllers have the same name.
#[derive(Default)]
pub(super) struct Centers(Vec<(JoystickId, [i8; 2])>);

impl Centers {
    pub(super) fn remove(&mut self, id: JoystickId) {
        self.0.retain(|(other, _)| *other != id);
    }

    fn get(&self, pad: &Gamepad) -> Option<[i8; 2]> {
        if self.0.is_empty() {
            return None;
        }
        let id = pad.id().ok()?;
        self.0
            .iter()
            .find_map(|(other, center)| (*other == id).then_some(*center))
    }

    pub(super) fn correct(&self, pad: &Gamepad, state: &mut ControllerState) {
        if let Some([x, y]) = self.get(pad) {
            state.x = axis(state.x, x);
            state.y = axis(state.y, y);
        }
    }
}

// Stretch each side of rest to the original endpoint. StickTravel treats
// -128 and -127 alike and applies the port's radial response afterwards.
fn axis(raw: i8, center: i8) -> i8 {
    if center == 0 {
        return raw;
    }
    let offset = i32::from(center);
    let delta = i32::from(raw.max(-127)) - offset;
    let span = 127 - delta.signum() * offset;
    (delta.signum() * ((delta.abs() * 127 + span / 2) / span)) as i8
}

impl Player {
    pub(crate) fn has_stick_center(&self, port: usize) -> bool {
        port < gamepad::PORTS
            && self.sdl.as_ref().is_some_and(|io| {
                io.gamepads
                    .as_ref()
                    .and_then(|pads| pads.pad(port))
                    .is_some_and(|pad| pad.connected() && io.centers.get(pad).is_some())
            })
    }

    pub(crate) fn center_stick(&mut self, port: usize, revision: u32, reset: bool) -> bool {
        if port >= gamepad::PORTS || !self.window_focused {
            return false;
        }
        let output = self.exchange.output.lock().unwrap();
        if output.phase != Phase::Paused || output.pending != Pending::None {
            return false;
        }
        drop(output);
        let Some(io) = self.sdl.as_mut() else {
            return false;
        };
        io.pump_events(None, true);
        self.sampled_menu = None;
        if revision != io.gamepad_revision || io.missing & (1 << port) != 0 {
            return false;
        }
        let Some(pads) = io.gamepads.as_ref() else {
            return false;
        };
        let Some(pad) = pads.pad(port) else {
            return false;
        };
        let Ok(id) = pad.id() else { return false };
        let Some(ControllerState { x, y, .. }) = pads.states()[port] else {
            return false;
        };
        // Bound each offset to the largest supported dead zone. Reject a
        // held direction without losing the previous correction.
        if !pad.connected() || (!reset && x.unsigned_abs().max(y.unsigned_abs()) > 24) {
            return false;
        }
        io.centers.remove(id);
        if !reset {
            io.centers.0.push((id, [x, y]));
        }
        true
    }
}
