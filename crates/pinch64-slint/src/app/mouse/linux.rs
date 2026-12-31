// SPDX-License-Identifier: GPL-3.0-or-later

use super::{Duration, Input, Mutex, Result, thread};
use x11rb::{CURRENT_TIME, NONE, connection::Connection, protocol::{
    Event, xinput::{self, ConnectionExt as _, XIEventMask},
    xproto::{ConnectionExt as _, EventMask, GrabMode, GrabStatus, KeyButMask},
}};

pub(super) fn capture(window: u32, input: &Mutex<Input>) -> Result {
    if std::env::var_os("WAYLAND_DISPLAY").is_some()
        || std::env::var_os("SSH_CONNECTION").is_some()
        || !std::env::var("DISPLAY").is_ok_and(|name| name.starts_with(':')) {
        return Err("needs local X11".into());
    }
    // Closing this private connection releases the server grab even when
    // the toolkit connection is stuck. Never grab the keyboard.
    let (x, screen) = x11rb::connect(None)?;
    let setup = x.setup();
    let root = setup.roots[screen].root;
    let mapping = x.get_keyboard_mapping(setup.min_keycode, setup.max_keycode - setup.min_keycode + 1)?.reply()?;
    let escape = mapping.keysyms.chunks(usize::from(mapping.keysyms_per_keycode))
        .position(|keys| keys.contains(&0xff1b)).ok_or("no Escape")? + usize::from(setup.min_keycode);
    x.xinput_xi_query_version(2, 1)?.reply()?;
    if x.get_input_focus()?.reply()?.focus != window || !input.lock().unwrap().alive() {
        return Ok(());
    }
    let grab = x.grab_pointer(false, window, EventMask::BUTTON_PRESS | EventMask::BUTTON_RELEASE,
        GrabMode::ASYNC, GrabMode::ASYNC, window, NONE, CURRENT_TIME)?.reply()?;
    if grab.status != GrabStatus::SUCCESS { return Err("grab unavailable".into()); }
    x.xinput_xi_select_events(root, &[xinput::EventMask {
        deviceid: 1, // XIAllMasterDevices, never count both slave and master
        mask: vec![XIEventMask::RAW_MOTION],
    }])?.check()?;
    let mut remainder = [0.0; 2];
    loop {
        if !input.lock().unwrap().alive() || x.get_input_focus()?.reply()?.focus != window
            || x.query_keymap()?.reply()?.keys[escape / 8] & (1 << (escape % 8)) != 0 {
            return Ok(());
        }
        let buttons = x.query_pointer(window)?.reply()?.mask;
        // Bound each batch so even continuous input cannot starve Escape.
        for _ in 0..512 {
            let Some(event) = x.poll_for_event()? else { break };
            if let Event::XinputRawMotion(event) = event {
                let mask = event.valuator_mask.first().copied().unwrap_or(0);
                let mut values = event.axisvalues_raw.iter();
                for (axis, sum) in remainder.iter_mut().enumerate() {
                    if mask & (1 << axis) != 0 && let Some(value) = values.next() {
                        *sum += f64::from(value.integral) + f64::from(value.frac) / 4294967296.;
                    }
                }
            }
        }
        let [dx, dy] = remainder.map(|v| v as i32);
        remainder[0] -= f64::from(dx);
        remainder[1] -= f64::from(dy);
        input.lock().unwrap().add(dx, dy, buttons.contains(KeyButMask::BUTTON1), buttons.contains(KeyButMask::BUTTON3));
        thread::sleep(Duration::from_millis(4));
    }
}
