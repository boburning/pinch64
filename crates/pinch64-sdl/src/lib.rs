// SPDX-License-Identifier: GPL-3.0-or-later

//! SDL input mapping and audio output shared by the diagnostic and Qt player.

#![forbid(unsafe_code)]

mod bindings;
pub mod game_ports;
pub mod gamepad;
pub mod input;
pub mod keyboard;
pub mod pad_bindings;
pub mod setup;
mod sound;
pub mod stick_settings;

pub use sound::{HostAudio, QueuePlan, Sound};
