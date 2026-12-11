// SPDX-License-Identifier: GPL-3.0-or-later

#![cfg(feature = "player")]
#![deny(unsafe_op_in_unsafe_fn)]

mod audio;
mod player;
mod progress;

use std::ffi::c_void;
use std::path::PathBuf;
use std::slice;
use std::str;

use player::{Action, Player, View};

#[repr(C)]
struct Text {
    data: *const u8,
    size: usize,
}

impl Text {
    // The caller keeps this many UTF-8 bytes alive for the duration of the call.
    unsafe fn path(&self) -> Option<PathBuf> {
        if self.size == 0 {
            return None;
        }
        let bytes = unsafe { slice::from_raw_parts(self.data, self.size) };
        str::from_utf8(bytes).ok().map(PathBuf::from)
    }
}

struct FrameReady {
    context: *mut c_void,
    notify: extern "C" fn(*mut c_void),
}

// The GUI keeps the context alive through destroy, which joins the only
// worker that invokes this callback. The callback can post work to Qt.
unsafe impl Send for FrameReady {}

impl FrameReady {
    fn notify(&self) {
        (self.notify)(self.context);
    }
}

// Safety contract for all exports: one Qt GUI thread owns the opaque handle.
// It is initialized by create and destroyed exactly once via destroy. Only the
// path arguments borrow incoming byte buffers. Names and views borrow data only for the
// synchronous callback, which may copy it and must not reenter this API.
#[unsafe(no_mangle)]
extern "C" fn pinch_player_create(
    context: *mut c_void,
    notify: extern "C" fn(*mut c_void),
) -> *mut Player {
    match Player::new(FrameReady { context, notify }) {
        Ok(player) => Box::into_raw(Box::new(player)),
        Err(error) => {
            eprintln!("could not start the session worker: {error}");
            std::ptr::null_mut()
        }
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn pinch_player_destroy(player: *mut Player) {
    drop(unsafe { Box::from_raw(player) });
}

#[unsafe(no_mangle)]
unsafe extern "C" fn pinch_player_open(player: &mut Player, path: Text, profile: Text) -> bool {
    let (Some(path), Some(profile)) = (unsafe { path.path() }, unsafe { profile.path() }) else {
        return false;
    };
    player.open(path, profile)
}

#[unsafe(no_mangle)]
extern "C" fn pinch_player_select_game(player: &mut Player, row: usize) -> bool {
    player.request(Action::Select(row))
}

#[unsafe(no_mangle)]
extern "C" fn pinch_player_cancel_open(player: &mut Player) -> bool {
    player.cancel_open()
}

#[unsafe(no_mangle)]
extern "C" fn pinch_player_archive_labels(
    player: &Player,
    context: *mut c_void,
    receive: extern "C" fn(*mut c_void, Text),
) {
    player.archive_labels(|label| {
        receive(
            context,
            Text {
                data: label.as_ptr(),
                size: label.len(),
            },
        );
    });
}

#[unsafe(no_mangle)]
extern "C" fn pinch_player_expansion_pak(player: &mut Player, requested: bool) {
    player.set_expansion_pak(requested);
}

#[unsafe(no_mangle)]
extern "C" fn pinch_player_pak(player: &mut Player, requested: u32) {
    let requested = match requested {
        0 => player::PakChoice::NoPak,
        1 => player::PakChoice::Controller,
        2 => player::PakChoice::Rumble,
        _ => return,
    };
    player.set_pak(requested);
}

#[unsafe(no_mangle)]
extern "C" fn pinch_player_gamepad_name(
    player: &Player,
    port: usize,
    context: *mut c_void,
    receive: extern "C" fn(*mut c_void, Text),
) -> bool {
    let Some(name) = player.gamepad_name(port) else {
        return false;
    };
    receive(
        context,
        Text {
            data: name.as_ptr(),
            size: name.len(),
        },
    );
    true
}

#[unsafe(no_mangle)]
extern "C" fn pinch_player_swap_gamepads(
    player: &mut Player,
    first: usize,
    second: usize,
    revision: u32,
) -> bool {
    player.swap_gamepads(first, second, revision)
}

#[unsafe(no_mangle)]
extern "C" fn pinch_player_reconnect_gamepad(
    player: &mut Player,
    port: i32,
    revision: u32,
) -> bool {
    player.reconnect_gamepad(usize::try_from(port).ok(), revision)
}

#[unsafe(no_mangle)]
extern "C" fn pinch_player_pause(player: &mut Player) -> bool {
    player.request(Action::Pause)
}

#[unsafe(no_mangle)]
extern "C" fn pinch_player_resume(player: &mut Player) -> bool {
    player.request(Action::Resume)
}

#[unsafe(no_mangle)]
extern "C" fn pinch_player_return(player: &mut Player) -> bool {
    player.request(Action::Return)
}

#[unsafe(no_mangle)]
extern "C" fn pinch_player_capture_state(player: &mut Player) -> bool {
    player.request(Action::CaptureState)
}

#[unsafe(no_mangle)]
extern "C" fn pinch_player_load_state(player: &mut Player) -> bool {
    player.request(Action::LoadState)
}

#[unsafe(no_mangle)]
extern "C" fn pinch_player_keys(
    player: &mut Player,
    keys: u32,
    active: bool,
    window_focused: bool,
) {
    player.set_keys(keys, active, window_focused);
}

#[unsafe(no_mangle)]
extern "C" fn pinch_player_poll(
    player: &mut Player,
    service_io: bool,
    context: *mut c_void,
    receive: extern "C" fn(*mut c_void, &View),
) {
    player.poll(service_io, |view| receive(context, view));
}
