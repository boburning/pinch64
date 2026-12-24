// SPDX-License-Identifier: GPL-3.0-or-later

//! Keep the screen on while a game plays. Computers don't count a gamepad as
//! activity, so they would dim or lock the screen in the middle of a game.
//! Every request ends with the player, however it ends.

#[cfg(target_os = "linux")]
mod linux;
#[cfg(windows)]
mod windows;

#[cfg(target_os = "linux")]
use linux::Request;
#[cfg(windows)]
use windows::Request;

#[cfg(not(any(target_os = "linux", windows)))]
struct Request;

#[cfg(not(any(target_os = "linux", windows)))]
impl Request {
    fn new() -> Self {
        Self
    }
}

#[derive(Default)]
pub struct Awake(Option<Request>);

impl Awake {
    /// Cheap when nothing changes, so it can follow every observation.
    pub fn set(&mut self, on: bool) {
        if on != self.0.is_some() {
            self.0 = on.then(Request::new);
        }
    }
}
