// SPDX-License-Identifier: GPL-3.0-or-later

use pinch64_core::ControllerState;

/// Shape signed-byte host stick samples for cartridge gameplay, then
/// combine digital keyboard directions. Pass a neutral keyboard when
/// the frontend already combines devices. Never rescale recorded guest
/// samples or diagnostic inputs. See the Qt player guide for the
/// approximate OEM range and the chosen radial dead zone.
pub fn gameplay_input(mut pad: ControllerState, keyboard: ControllerState) -> ControllerState {
    const DEAD_ZONE: f64 = 12.0;
    const MAX: f64 = 85.0;

    // The adapters sample signed bytes. Treat both extremes as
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
