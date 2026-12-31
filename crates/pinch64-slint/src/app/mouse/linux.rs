// SPDX-License-Identifier: GPL-3.0-or-later

use super::{Duration, Input, Mutex, Result, thread};
use x11rb::{
    CURRENT_TIME, NONE,
    connection::Connection,
    protocol::{
        Event,
        xinput::{self, ConnectionExt as _, XIEventMask},
        xproto::{ConnectionExt as _, EventMask, GrabMode, GrabStatus, KeyButMask},
    },
};

pub(super) fn capture(window: u32, input: &Mutex<Input>) -> Result {
    if std::env::var_os("WAYLAND_DISPLAY").is_some()
        || std::env::var_os("SSH_CONNECTION").is_some()
        || !std::env::var("DISPLAY").is_ok_and(|name| name.starts_with(':'))
    {
        return Err("needs local X11".into());
    }
    // Closing this private connection releases the server grab even when
    // the toolkit connection is stuck. Never grab the keyboard.
    let (x, screen) = x11rb::connect(None)?;
    let setup = x.setup();
    let root = setup.roots[screen].root;
    let mapping = x
        .get_keyboard_mapping(setup.min_keycode, setup.max_keycode - setup.min_keycode + 1)?
        .reply()?;
    let escape = mapping
        .keysyms
        .chunks(usize::from(mapping.keysyms_per_keycode))
        .position(|keys| keys.contains(&0xff1b))
        .ok_or("no Escape")?
        + usize::from(setup.min_keycode);
    x.xinput_xi_query_version(2, 1)?.reply()?;
    // Absolute devices (including some remote desktops) also send XI raw
    // events. Never interpret their coordinates as relative movement.
    let sources: Vec<_> = x.xinput_xi_query_device(0u16)?.reply()?.infos.into_iter()
        .filter(|device| device.enabled && device.type_ == xinput::DeviceType::SLAVE_POINTER &&
            (0..2).all(|axis| device.classes.iter().any(|class| matches!(&class.data,
                xinput::DeviceClassData::Valuator(v) if v.number == axis && v.mode == xinput::ValuatorMode::RELATIVE))))
        .map(|device| device.deviceid).collect();
    if sources.is_empty() {
        return Err("no relative pointer".into());
    }
    if x.get_input_focus()?.reply()?.focus != window || !input.lock().unwrap().alive() {
        return Ok(());
    }
    // Escape can also resume play. Wait for that key-up before grabbing.
    while x.query_keymap()?.reply()?.keys[escape / 8] & (1 << (escape % 8)) != 0 {
        if !input.lock().unwrap().alive() || x.get_input_focus()?.reply()?.focus != window {
            return Ok(());
        }
        thread::sleep(Duration::from_millis(4));
    }
    let grab = x
        .grab_pointer(
            false,
            window,
            EventMask::BUTTON_PRESS | EventMask::BUTTON_RELEASE,
            GrabMode::ASYNC,
            GrabMode::ASYNC,
            window,
            NONE,
            CURRENT_TIME,
        )?
        .reply()?;
    if grab.status != GrabStatus::SUCCESS {
        return Err("grab unavailable".into());
    }
    x.xinput_xi_select_events(
        root,
        &[
            xinput::EventMask {
                deviceid: 1, // XIAllMasterDevices, never count both slave and master
                mask: vec![XIEventMask::RAW_MOTION],
            },
            xinput::EventMask {
                deviceid: 0, // Stop on device changes, including unplug.
                mask: vec![XIEventMask::HIERARCHY],
            },
        ],
    )?
    .check()?;
    let mut remainder = [0.0; 2];
    loop {
        if !input.lock().unwrap().alive()
            || x.get_input_focus()?.reply()?.focus != window
            || x.query_keymap()?.reply()?.keys[escape / 8] & (1 << (escape % 8)) != 0
        {
            return Ok(());
        }
        let pointer = x.query_pointer(window)?.reply()?;
        let buttons = pointer.mask;
        // Keep the pointer away from edges even on X servers where a
        // synthetic jump can cross the confinement rectangle. Warps don't
        // generate XI raw motion, so never subtract them from guest input.
        let geometry = x.get_geometry(window)?.reply()?;
        let center = ((geometry.width / 2) as i16, (geometry.height / 2) as i16);
        if (pointer.win_x, pointer.win_y) != center {
            x.warp_pointer(NONE, window, 0, 0, 0, 0, center.0, center.1)?
                .check()?;
        }
        // Drain and publish one bounded, nonblocking batch atomically
        // with respect to release. Keep X round trips outside this lock.
        let mut state = input.lock().unwrap();
        if !state.alive() {
            return Ok(());
        }
        for _ in 0..512 {
            let Some(event) = x.poll_for_event()? else {
                break;
            };
            if matches!(event, Event::XinputHierarchy(_)) {
                return Ok(());
            }
            if let Event::XinputRawMotion(event) = event {
                if !sources.contains(&event.sourceid) {
                    return Err("absolute pointer".into());
                }
                let mask = event.valuator_mask.first().copied().unwrap_or(0);
                let mut values = event.axisvalues_raw.iter();
                for (axis, sum) in remainder.iter_mut().enumerate() {
                    if mask & (1 << axis) != 0
                        && let Some(value) = values.next()
                    {
                        *sum += f64::from(value.integral) + f64::from(value.frac) / 4294967296.;
                    }
                }
            }
        }
        let [dx, dy] = remainder.map(|v| v as i32);
        remainder[0] -= f64::from(dx);
        remainder[1] -= f64::from(dy);
        state.add(
            dx,
            dy,
            buttons.contains(KeyButMask::BUTTON1),
            buttons.contains(KeyButMask::BUTTON3),
        );
        drop(state);
        thread::sleep(Duration::from_millis(4));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use x11rb::protocol::{xproto::*, xtest::ConnectionExt as _};

    #[test]
    #[ignore = "run only on an isolated Xvfb display"]
    fn xvfb_mouse_grab_motion_buttons_and_release() {
        assert_eq!(
            std::env::var("PINCH64_TEST_XVFB").unwrap(),
            std::env::var("DISPLAY").unwrap()
        );
        let (x, screen) = x11rb::connect(None).unwrap();
        let root = x.setup().roots[screen].root;
        let win = x.generate_id().unwrap();
        x.create_window(
            0,
            win,
            root,
            20,
            20,
            320,
            240,
            0,
            WindowClass::INPUT_OUTPUT,
            0,
            &Default::default(),
        )
        .unwrap();
        x.map_window(win).unwrap();
        x.set_input_focus(InputFocus::PARENT, win, CURRENT_TIME)
            .unwrap();
        x.warp_pointer(NONE, win, 0, 0, 0, 0, 100, 100).unwrap();
        let grab = || {
            x.grab_pointer(
                false,
                win,
                EventMask::BUTTON_PRESS,
                GrabMode::ASYNC,
                GrabMode::ASYNC,
                NONE,
                NONE,
                CURRENT_TIME,
            )
            .unwrap()
            .reply()
            .unwrap()
            .status
        };
        let fake = |kind, detail, dx, dy| {
            x.xtest_fake_input(kind, detail, 0, NONE, dx, dy, 0)
                .unwrap()
                .check()
                .unwrap()
        };
        let wait = |done: &dyn Fn() -> bool| {
            for _ in 0..100 {
                if done() {
                    return;
                }
                thread::sleep(Duration::from_millis(5));
            }
            panic!("Xvfb input did not settle");
        };
        for mode in 0..4 {
            x.set_input_focus(InputFocus::PARENT, win, CURRENT_TIME)
                .unwrap()
                .check()
                .unwrap();
            let state = Arc::new(Mutex::new(Input::default()));
            state.lock().unwrap().update(1);
            let input = state.clone();
            let worker = thread::spawn(move || capture(win, &input).unwrap());
            wait(&|| state.lock().unwrap().ready);
            assert_eq!(grab(), GrabStatus::ALREADY_GRABBED);
            if mode == 0 {
                fake(MOTION_NOTIFY_EVENT, 1, 17, -7);
                fake(BUTTON_PRESS_EVENT, 1, 0, 0);
                fake(BUTTON_PRESS_EVENT, 3, 0, 0);
                wait(&|| {
                    let s = state.lock().unwrap();
                    s.left && s.right
                });
                {
                    let s = state.lock().unwrap();
                    assert_eq!((s.dx, s.dy), (17, -7));
                }
                fake(BUTTON_RELEASE_EVENT, 1, 0, 0);
                fake(BUTTON_RELEASE_EVENT, 3, 0, 0);
                fake(MOTION_NOTIFY_EVENT, 1, 800, 0);
                wait(&|| state.lock().unwrap().dx == 817);
                wait(&|| x.query_pointer(win).unwrap().reply().unwrap().win_x == 160);
                assert_eq!(state.lock().unwrap().dx, 817);
                assert_eq!(grab(), GrabStatus::ALREADY_GRABBED);
                fake(KEY_PRESS_EVENT, 9, 0, 0); // Escape on Xvfb
            } else if mode == 1 {
                x.set_input_focus(InputFocus::PARENT, root, CURRENT_TIME)
                    .unwrap()
                    .check()
                    .unwrap();
            } else if mode == 2 {
                state.lock().unwrap().heartbeat = None;
            } // Otherwise stop refreshing the UI heartbeat.
            worker.join().unwrap();
            if mode == 0 {
                fake(KEY_RELEASE_EVENT, 9, 0, 0);
            }
            assert_eq!(grab(), GrabStatus::SUCCESS);
            x.ungrab_pointer(CURRENT_TIME).unwrap().check().unwrap();
        }
    }
}
