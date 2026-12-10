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

// Safety contract for all exports: one Qt GUI thread owns the opaque handle.
// It is initialized by create and destroyed exactly once via destroy. Only the
// two path calls borrow incoming byte buffers. Views borrow data only for the
// synchronous callback, which may copy it and must not reenter this API.
#[unsafe(no_mangle)]
extern "C" fn pinch_player_create() -> *mut Player {
    match Player::new() {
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
    player.request(Action::Open(path, profile))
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
extern "C" fn pinch_player_keys(player: &mut Player, keys: u32, active: bool) {
    player.set_keys(keys, active);
}

#[unsafe(no_mangle)]
extern "C" fn pinch_player_poll(
    player: &mut Player,
    context: *mut c_void,
    receive: extern "C" fn(*mut c_void, &View),
) {
    player.poll(|view| receive(context, view));
}
