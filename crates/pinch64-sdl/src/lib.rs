// SPDX-License-Identifier: GPL-3.0-or-later

//! SDL input mapping and audio output shared by the diagnostic and standalone player.

#![forbid(unsafe_code)]

pub mod appearance;
mod bindings;
pub mod display;
pub mod favorites;
pub mod game_ports;
pub mod gamepad;
pub mod input;
pub mod keyboard;
pub mod launch;
pub mod layouts;
pub mod library;
pub mod pad_bindings;
pub mod pad_order;
mod portable;
pub mod recent;
pub mod setup;
mod sound;
pub mod speed;
pub mod stick_settings;
pub mod text_size;
pub mod toggles;
pub mod volume;
pub mod wider_view;
pub mod window;

pub use bindings::Unusable;
pub use portable::{PORTABLE_PROFILE, adopt, settle};
pub use sound::{AudioPressure, HostAudio, QueuePlan, Sound};

/// Write a diagnostic line to stderr when it is available.
/// A write error must not interrupt gameplay, persistence, or shutdown.
#[macro_export]
macro_rules! diagnostic {
    ($($arg:tt)+) => {{
        use ::std::io::Write as _;
        let _ = ::std::writeln!(::std::io::stderr().lock(), $($arg)+);
    }};
}
