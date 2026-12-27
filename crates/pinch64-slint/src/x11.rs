// SPDX-License-Identifier: GPL-3.0-or-later

use x11rb::xcb_ffi::{XCBConnection, load_libxcb};

/// Use the window system's libxcb transport, including abstract sockets where
/// it supports them. Give each caller its own connection and event queue.
pub fn connect() -> Result<(XCBConnection, usize), Box<dyn std::error::Error>> {
    // A failed lazy load would panic. Both callers can do without X11.
    load_libxcb()?;
    Ok(XCBConnection::connect(None)?)
}
