// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;

// SDL instance IDs identify a connection, including across moves and swaps.
// A reconnect gets a new ID even if both controllers have the same name.
#[derive(Default)]
pub(super) struct Calibration {
    pads: Vec<(JoystickId, Correction)>,
    sweep: Option<Sweep>,
}

#[derive(Default, Clone, Copy)]
struct Correction {
    center: Option<[i8; 2]>,
    travel: Option<Travel>,
}

// Signed endpoints in gameplay axis order. A zeroed travel is an empty sweep.
#[derive(Default, Clone, Copy)]
struct Travel {
    x: [i8; 2],
    y: [i8; 2],
}

struct Sweep {
    id: JoystickId,
    port: usize,
    revision: u32,
    travel: Travel,
}

impl Travel {
    fn observe(&mut self, state: ControllerState) {
        for (ends, value) in [(&mut self.x, state.x), (&mut self.y, state.y)] {
            ends[0] = ends[0].min(value.max(-127));
            ends[1] = ends[1].max(value);
        }
    }

    // Require deliberate half-tilt in every direction. Even after a later
    // recenter (at most 24 units), each measured side has positive span.
    fn missing(self) -> u8 {
        u8::from(self.x[0] > -64)
            | (u8::from(self.x[1] < 64) << 1)
            | (u8::from(self.y[0] > -64) << 2)
            | (u8::from(self.y[1] < 64) << 3)
    }
}

impl Calibration {
    pub(super) fn remove(&mut self, id: JoystickId) {
        self.pads.retain(|(other, _)| *other != id);
        if self.sweep.as_ref().is_some_and(|s| s.id == id) {
            self.sweep = None;
        }
    }

    fn get(&self, pad: &Gamepad) -> Option<Correction> {
        if self.pads.is_empty() {
            return None;
        }
        let id = pad.id().ok()?;
        self.pads
            .iter()
            .find_map(|(other, setting)| (*other == id).then_some(*setting))
    }

    fn update(&mut self, id: JoystickId, edit: impl FnOnce(&mut Correction)) {
        let mut setting = self
            .pads
            .iter()
            .find(|(key, _)| *key == id)
            .map(|(_, c)| *c)
            .unwrap_or_default();
        self.remove(id);
        edit(&mut setting);
        if setting.center.is_some() || setting.travel.is_some() {
            self.pads.push((id, setting));
        }
    }

    pub(super) fn correct(&self, pad: &Gamepad, state: &mut ControllerState) {
        if let Some(c) = self.get(pad) {
            let [x, y] = c.center.unwrap_or_default();
            let travel = c.travel.unwrap_or(Travel {
                x: [-127, 127],
                y: [-127, 127],
            });
            state.x = axis(state.x, x, travel.x);
            state.y = axis(state.y, y, travel.y);
        }
    }
}

impl DesktopIo {
    pub(super) fn sample_travel(&mut self, ports: &Ports, paused: bool, focused: bool) {
        let Some(sweep) = &mut self.calibration.sweep else {
            return;
        };
        if !paused || sweep.revision != self.gamepad_revision {
            self.calibration.sweep = None;
        } else if focused && let Some(state) = ports[sweep.port] {
            sweep.travel.observe(state);
        }
    }
}

// Scale each side of rest independently before the port's radial response.
// StickTravel treats -128 and -127 alike. Preserve untouched samples exactly.
fn axis(raw: i8, center: i8, [min, max]: [i8; 2]) -> i8 {
    if center == 0 && min == -127 && max == 127 {
        return raw;
    }
    let offset = i32::from(center);
    let delta = i32::from(raw.clamp(min, max)) - offset;
    let span = if delta < 0 {
        offset - i32::from(min)
    } else {
        i32::from(max) - offset
    };
    (delta.signum() * ((delta.abs() * 127 + span / 2) / span)) as i8
}

fn left_stick(pad: &Gamepad) -> bool {
    use sdl3::gamepad::Axis;
    pad.connected() && pad.has_axis(Axis::LeftX) && pad.has_axis(Axis::LeftY)
}

impl Player {
    pub(crate) fn has_left_stick(&self, port: usize) -> bool {
        port < gamepad::PORTS
            && self
                .sdl
                .as_ref()
                .and_then(|io| io.gamepads.as_ref())
                .and_then(|pads| pads.pad(port))
                .is_some_and(left_stick)
    }

    fn correction(&self, port: usize) -> Option<Correction> {
        let io = self.sdl.as_ref()?;
        if port >= gamepad::PORTS {
            return None;
        }
        let pad = io.gamepads.as_ref()?.pad(port)?;
        if !pad.connected() {
            return None;
        }
        io.calibration.get(pad)
    }

    pub(crate) fn has_stick_center(&self, port: usize) -> bool {
        self.correction(port).is_some_and(|c| c.center.is_some())
    }

    pub(crate) fn has_stick_travel(&self, port: usize) -> bool {
        self.correction(port).is_some_and(|c| c.travel.is_some())
    }

    fn calibration_target(
        &mut self,
        port: usize,
        revision: u32,
    ) -> Option<(&mut Calibration, JoystickId, ControllerState)> {
        if port >= gamepad::PORTS || !self.window_focused {
            return None;
        }
        let output = self.exchange.output.lock().unwrap();
        if output.phase != Phase::Paused || output.pending != Pending::None {
            return None;
        }
        drop(output);
        let io = self.sdl.as_mut()?;
        io.pump_events(None, true);
        self.sampled_menu = None;
        if revision != io.gamepad_revision || io.missing & (1 << port) != 0 {
            return None;
        }
        let pads = io.gamepads.as_ref()?;
        let pad = pads.pad(port)?;
        let id = pad.id().ok()?;
        let state = pads.states()[port]?;
        left_stick(pad).then_some((&mut io.calibration, id, state))
    }

    pub(crate) fn center_stick(&mut self, port: usize, revision: u32, reset: bool) -> bool {
        let Some((settings, id, ControllerState { x, y, .. })) =
            self.calibration_target(port, revision)
        else {
            return false;
        };
        if !reset && x.unsigned_abs().max(y.unsigned_abs()) > 24 {
            return false;
        }
        settings.update(id, |c| c.center = (!reset).then_some([x, y]));
        true
    }

    pub(crate) fn begin_stick_travel(&mut self, port: usize, revision: u32) -> bool {
        let Some((settings, id, _)) = self.calibration_target(port, revision) else {
            return false;
        };
        settings.sweep = Some(Sweep {
            id,
            port,
            revision,
            travel: Travel::default(),
        });
        true
    }

    pub(crate) fn cancel_stick_travel(&mut self) {
        if let Some(io) = &mut self.sdl {
            io.calibration.sweep = None;
        }
    }

    pub(crate) fn clear_stick_travel(&mut self, port: usize, revision: u32) -> bool {
        let Some((settings, id, _)) = self.calibration_target(port, revision) else {
            return false;
        };
        settings.update(id, |c| c.travel = None);
        true
    }

    pub(crate) fn apply_stick_travel(&mut self, port: usize, revision: u32) -> u8 {
        let Some((settings, id, state)) = self.calibration_target(port, revision) else {
            return u8::MAX;
        };
        let Some(sweep) = &mut settings.sweep else {
            return u8::MAX;
        };
        if (sweep.id, sweep.port, sweep.revision) != (id, port, revision) {
            return u8::MAX;
        }
        sweep.travel.observe(state);
        let travel = sweep.travel;
        let missing = travel.missing();
        if missing == 0 {
            settings.update(id, |c| c.travel = Some(travel));
        }
        missing
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn measured_travel_scales_each_side_and_saturates() {
        for ends in [[-64, 127], [-113, 82], [-127, 64]] {
            for center in -24..=24 {
                let corrected = |raw| axis(raw, center, ends);
                assert_eq!(corrected(center), 0);
                assert_eq!(corrected(ends[0]), -127);
                assert_eq!(corrected(ends[1]), 127);
                for raw in i8::MIN..i8::MAX {
                    assert!(corrected(raw) <= corrected(raw + 1));
                }
            }
        }
        assert_eq!(axis(-30, 20, [-80, 64]), -64);
        assert_eq!(axis(42, 20, [-80, 64]), 64);
    }

    #[test]
    fn off_center_axes_preserve_both_endpoints_before_port_response() {
        let axis = |v, center| axis(v, center, [-127, 127]);
        for raw in i8::MIN..=i8::MAX {
            assert_eq!(axis(raw, 0), raw);
        }
        for center in -24..=24 {
            assert_eq!(axis(center, center), 0);
            assert_eq!(axis(-127, center), -127);
            assert_eq!(axis(127, center), 127);
            for raw in i8::MIN..i8::MAX {
                assert!(axis(raw, center) <= axis(raw + 1, center));
            }
        }
        let guest = |x, y| {
            let pad = ControllerState {
                x: axis(x, 19),
                y: axis(y, -19),
                buttons: 0,
            };
            let state = StickSettings::default().gameplay(0, pad, ControllerState::default());
            [state.x, state.y]
        };
        assert_eq!(guest(19, -19), [0, 0]);
        // Half of either remaining span rounds to 64 before the 12-unit dead zone.
        assert_eq!(guest(73, -19), [38, 0]);
        assert_eq!(guest(-54, -19), [-38, 0]);
        assert_eq!(guest(19, i8::MIN), [0, -85]);
        assert_eq!(guest(127, -128), [60, -60]);
        assert_eq!(guest(-128, 127), [-60, 60]);
    }
}
