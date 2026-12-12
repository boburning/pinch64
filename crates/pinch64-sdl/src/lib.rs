// SPDX-License-Identifier: GPL-3.0-or-later

//! SDL input mapping and audio output shared by the diagnostic and Qt player.

#![forbid(unsafe_code)]

pub mod gamepad;
pub mod input;
pub mod keyboard;
mod sound;

pub use sound::{HostAudio, QueuePlan, Sound};
