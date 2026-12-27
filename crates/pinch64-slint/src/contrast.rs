// SPDX-License-Identifier: GPL-3.0-or-later

//! Reflect the desktop's preferred contrast in the player, and on Windows
//! its text size. On X11 a desktop's text size is already part of the
//! window's scale. Keep the platform listeners with the window, outside the
//! emulated session.

#[cfg(target_os = "linux")]
mod portal;

#[cfg(windows)]
mod system;

#[cfg(target_os = "linux")]
pub use portal::watch;
#[cfg(windows)]
pub use system::watch;

#[cfg(not(any(target_os = "linux", windows)))]
pub fn watch(_: &crate::AppWindow) -> Option<()> {
    None
}
