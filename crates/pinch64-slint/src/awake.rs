// SPDX-License-Identifier: GPL-3.0-or-later

//! Keep the screen on while a game plays. Computers don't count a gamepad as
//! activity, so they would dim or lock the screen in the middle of a game,
//! and leave it dark when a gamepad goes on from the pause menu.
//! Every request ends with the player, however it ends.

#[cfg(target_os = "linux")]
mod linux;
#[cfg(windows)]
mod windows;

use std::time::{Duration, Instant};

#[cfg(target_os = "linux")]
use linux::{Request, wake};
#[cfg(windows)]
use windows::{Request, wake};

#[cfg(not(any(target_os = "linux", windows)))]
struct Request;

#[cfg(not(any(target_os = "linux", windows)))]
impl Request {
    fn new() -> Self {
        Self
    }
}

#[cfg(not(any(target_os = "linux", windows)))]
fn wake() {}

/// Holding a direction moves through a menu many times a second.
const ENOUGH: Duration = Duration::from_secs(1);

#[derive(Default)]
pub struct Awake {
    request: Option<Request>,
    woken: Option<Instant>,
}

impl Awake {
    /// Cheap when nothing changes, so it can follow every observation.
    pub fn set(&mut self, on: bool) {
        if on != self.request.is_some() {
            self.request = on.then(Request::new);
        }
    }

    /// Report a gamepad's use in a menu, as the system does for a keyboard.
    /// A screen that it finds dark comes back, unless it is locked.
    pub fn gamepad_used(&mut self) {
        let now = Instant::now();
        if self
            .woken
            .is_none_or(|last| now.duration_since(last) >= ENOUGH)
        {
            self.woken = Some(now);
            wake();
        }
    }
}
