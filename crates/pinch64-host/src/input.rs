// SPDX-License-Identifier: GPL-3.0-or-later

use pinch64_core::ControllerState;

/// Shape signed-byte host stick samples for cartridge gameplay, then
/// combine digital keyboard directions. Pass a neutral keyboard when
/// the frontend already combines devices. Never rescale recorded guest
/// samples or diagnostic inputs. See the Qt player guide for the
/// approximate OEM range and the chosen radial dead zone.
pub fn gameplay_input(pad: ControllerState, keyboard: ControllerState) -> ControllerState {
    StickTravel::default().gameplay(pad, keyboard)
}

/// The supported radial dead zone and full-travel thresholds in signed stick units.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct StickTravel {
    dead: u8,
    full: u8,
}

impl Default for StickTravel {
    fn default() -> Self {
        Self {
            dead: 12,
            full: 127,
        }
    }
}

impl StickTravel {
    pub fn new(dead: u8, full: u8) -> Option<Self> {
        (matches!(dead, 0 | 12 | 24) && matches!(full, 95 | 111 | 127))
            .then_some(Self { dead, full })
    }

    pub fn limits(self) -> [u8; 2] {
        [self.dead, self.full]
    }

    /// Shape the analog stick and combine digital directions at guest radius 85.
    pub fn gameplay(self, mut pad: ControllerState, keyboard: ControllerState) -> ControllerState {
        const MAX: f64 = 85.0;
        let dead = f64::from(self.dead);
        let full = f64::from(self.full);

        // Treat both signed-byte extremes as equal travel before scaling the
        // radius. Preserve the analog stick angle without axial snapping.
        let x = f64::from(pad.x.max(-127));
        let y = f64::from(pad.y.max(-127));
        let radius = (x * x + y * y).sqrt();
        let gain = if radius <= dead {
            0.0
        } else {
            MAX * (radius.min(full) - dead) / ((full - dead) * radius)
        };
        // Keyboard directions keep their full strength on held axes before
        // the combined stick is limited to the same circle.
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
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_curve_keeps_the_existing_dead_zone_and_range() {
        for ([x, y], [guest_x, guest_y]) in [
            ([0, 12], [0, 0]),
            // A 9-12-15 triangle leaves 3 units beyond the dead zone.
            ([9, 12], [1, 2]),
            ([-128, 0], [-85, 0]),
            ([127, 0], [85, 0]),
            ([127, -128], [60, -60]),
        ] {
            let pad = ControllerState {
                buttons: 0x8000,
                x,
                y,
            };
            assert_eq!(
                gameplay_input(pad, ControllerState::default()),
                ControllerState {
                    buttons: 0x8000,
                    x: guest_x,
                    y: guest_y
                },
            );
        }
    }

    #[test]
    fn tuned_curve_applies_radial_thresholds() {
        let travel = StickTravel::new(24, 95).unwrap();
        for ([x, y], [guest_x, guest_y]) in [
            ([24, 0], [0, 0]),
            ([25, 0], [1, 0]),
            // The 30-40-50 triangle leaves 26 of the 71 effective units.
            ([30, 40], [19, 25]),
            // Both triangles have the same angle and reach full travel.
            ([57, -76], [51, -68]),
            ([60, -80], [51, -68]),
        ] {
            let pad = ControllerState { buttons: 0, x, y };
            let output = travel.gameplay(pad, ControllerState::default());
            assert_eq!([output.x, output.y], [guest_x, guest_y]);
        }
    }
}
